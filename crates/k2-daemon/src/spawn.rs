//! Shared session-spawn helper used by every code path that launches
//! a daemon-owned PTY session.
//!
//! In 0.39.0 the legacy v1 (`SessionStreamSession` / Kessel-T0) path
//! was retired along with `/cli/sessions/spawn`. What remains is the
//! Kessel helper (`spawn_agent_session_v2_blocking`) which is
//! called from `/cli/sessions/v2/spawn`, `DaemonWakeProvider::wake`,
//! and other daemon-internal launchers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use k2_core::log_debug;
use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use parking_lot::Mutex;

use crate::pending_live;
use crate::signal_format;
use crate::v2_session_map;

/// Per-canonical-key single-flight for mismatch-kill + resume-spawn (R17).
/// Shared by `ensure_pinned_chat` (including forceRespawn), this helper,
/// and `v2_spawn::spawn_session` so a second waiter reuses the resume PTY
/// instead of exec'ing a second `--session-id` or minting a shell.
static CANONICAL_SPAWN_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

pub(crate) fn canonical_spawn_lock(key: &str) -> Arc<Mutex<()>> {
    let map = CANONICAL_SPAWN_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock();
    guard
        .entry(key.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Basename of a spawn program (`/opt/homebrew/bin/claude` → `claude`).
pub(crate) fn program_basename(program: &str) -> &str {
    let trimmed = program.trim();
    std::path::Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed)
}

/// Whether `live.program` is acceptable for a spawn whose expected command
/// is `expected`. `expected = None` means the caller is not a harness spawn
/// (empty-command tab / remote shell) — any live child reuses.
///
/// Canonical resume/fresh always passes `Some(resolved.command)`. `None` /
/// login-shell / `$SHELL` / `zsh`/`bash`/`sh`/`cmd.exe`/`pwsh` / a different
/// binary is a mismatch against a harness (R4 / R15).
pub(crate) fn live_program_matches(live: Option<&str>, expected: Option<&str>) -> bool {
    let Some(expected) = expected.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Some(live) = live.map(str::trim).filter(|s| !s.is_empty()) else {
        // `program: None` is alacritty's login shell — never a harness.
        return false;
    };
    if live == "$SHELL" {
        return false;
    }
    program_basename(live).eq_ignore_ascii_case(program_basename(expected))
}

/// Resolve a workspace's filesystem path from its project_id.
/// Used by the v2 spawn helper to seed the session label from the
/// agent display name (Phase B). `None` if the row is gone.
fn project_path_for_id(project_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT path FROM projects WHERE id = ?1",
        rusqlite::params![project_id],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

/// Input shape for a spawn. Shared by the HTTP handler
/// (`/cli/sessions/v2/spawn`) and the scheduler-wake path
/// (`DaemonWakeProvider`).
///
/// 0.37.0 canonicalization: every spawn carries `project_id` so the
/// v2 spawn helper can register under the canonical bare-`<project_id>`
/// key. Pre-0.37.0, callers passed bare `agent_name` and registered
/// under the bare key — `agents launch` and `--wake`'s auto-launch
/// path then ended up writing to different slots in the same map
/// (bare vs prefixed) and accumulating duplicate sessions per
/// workspace. With `project_id` set, both paths converge on the same
/// key and the canonical-session invariant holds.
///
/// `project_id` remains `Option<String>` for the rare bare-name
/// caller (no workspace context available). v2 callers that DO have
/// workspace context should always set it.
#[derive(Debug, Clone, Default)]
pub struct SpawnWorkspaceSessionRequest {
    pub agent_name: String,
    pub project_id: Option<String>,
    pub cwd: String,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub cols: u16,
    pub rows: u16,
    /// 0.37.8 — explicit canonical_key override. When `Some`, the v2
    /// spawn registers under THIS key in `v2_session_map` instead of
    /// the default `canonical_key_for(project_id)`. Used by heartbeat
    /// fires (`<project_id>:hb:<heartbeat_name>`) so they don't
    /// collide with the workspace's pinned chat session at the bare
    /// `<project_id>` slot. Default `None` = use the project_id-derived
    /// canonical key (the chat-tab lane).
    pub canonical_key: Option<String>,
    /// W2 (0.40.30): environment overrides for the child — the resolved
    /// preset's env map (migration 0070) and/or AGENT.md launch-block
    /// env, already merged by the caller (launch-block wins). Applied
    /// as `DaemonPtyConfig.env`, i.e. OVER inherited shell env where
    /// set, and UNDER any K2-internal injections. Values must never be
    /// logged. Empty = no overrides (byte-identical legacy spawn).
    pub env: HashMap<String, String>,
    /// R8 (prd-env-to-vault-v1): `env` was set by an Owner or Admin (an
    /// agent preset's env, migration 0070), so a `k2v://` reference in it
    /// resolves as the owner's choice. `false` (the default) for env an
    /// agent can write (an AGENT.md `launch:` block): its references
    /// resolve only for secrets this session may have (its own, or granted).
    pub env_owner_set: bool,
    /// Fire-once trailing interactive user message (k2 msg wake / same
    /// grammar as host-session launch-param). Applied AFTER identity splice
    /// onto ephemeral exec argv only. Never logged. None = today's spawn.
    pub launch_prompt: Option<String>,
    /// k2 sidecar SC30: the locked tab label. `None` = the workspace's
    /// agent display name (the canonical / heartbeat lanes). Sidecar
    /// spawns and sidecar wakes pass the chat's display name.
    pub label: Option<String>,
}

/// Output shape returned by the spawn helper. The caller needs the
/// session id (unique across the daemon), the agent name it ended up
/// registered as, and how many pending-live signals were drained on
/// boot. The owning `Arc` lives in `v2_session_map`.
///
/// `reused = true` when the v2 spawn helper found an existing
/// session under the canonical `<project_id>` key and returned it
/// instead of spawning a duplicate (idempotent `agents launch`).
/// When `reused` is true, `pending_drained` is 0 (the session was
/// already alive; any pending-live signals were drained on its
/// original spawn).
#[derive(Clone, Debug)]
pub struct SpawnWorkspaceSessionOutcome {
    pub session_id: SessionId,
    // Asserted via the LIB target by canonical_session_integration; never
    // read in the bin compile (main.rs builds this module privately).
    #[allow(dead_code)]
    pub agent_name: String,
    pub pending_drained: usize,
    pub reused: bool,
    /// True when `launch_prompt` was appended to ephemeral exec argv.
    /// False on reuse (session already live — caller injects) and when
    /// the provider/ARG_MAX path cannot attach (caller paste-falls-back).
    pub launch_prompt_attached: bool,
}

/// Kessel spawn helper. Takes a `SpawnWorkspaceSessionRequest`
/// and returns a `SpawnWorkspaceSessionOutcome`; the produced session
/// is a `DaemonPtySession` registered in `v2_session_map`.
///
/// 0.37.0 canonicalization: when `req.project_id` is set, the session
/// registers under the prefixed key `<project_id>:<agent_name>` and
/// the function performs an **idempotency check** first — if a session
/// is already registered under that key and its child PID is still
/// alive, return the existing session_id with `reused=true` instead
/// of spawning a duplicate. This is what makes `agents launch`
/// idempotent end-to-end and closes Bixby's "session A vs B
/// accumulating" bug class.
///
/// When `req.project_id` is None (legacy bare-name callers, vanishingly
/// rare post-0.37.0), registration falls back to the bare agent_name
/// — the function works but the canonicalization invariant doesn't
/// apply. Production daemon callers always set project_id.
///
/// Synchronous: alacritty's IO thread is started in the background
/// by `DaemonPtySession::spawn`; this fn returns as soon as the PTY
/// is open and the Term + event loop are wired. No grow-then-shrink
/// dance is needed (v2 doesn't have the replay-ring seeding the
/// legacy path requires).
pub fn spawn_agent_session_v2_blocking(
    req: SpawnWorkspaceSessionRequest,
) -> Result<SpawnWorkspaceSessionOutcome, String> {
    spawn_agent_session_v2_with(req, SpawnOpts::default())
}

/// How a find-or-spawn treats a live session already under its key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpawnOpts {
    /// Evict (unregister + kill) a live session under the key instead of
    /// reusing it, so the new spawn runs the login pick (0.46.9: a stale
    /// heartbeat session, `hb_stale`).
    pub replace: bool,
    /// The role file has another launch block now, which this start doesn't
    /// use yet ([`crate::role_launch`]): said once it runs.
    pub held_back: bool,
    /// The role file's `cwd:` leads outside the project of a fenced agent,
    /// so it starts in its project folder: said once it runs.
    pub cwd_left_out: bool,
}

/// [`spawn_agent_session_v2_blocking`] with [`SpawnOpts`].
pub fn spawn_agent_session_v2_with(
    req: SpawnWorkspaceSessionRequest,
    opts: SpawnOpts,
) -> Result<SpawnWorkspaceSessionOutcome, String> {
    let canonical_key = canonical_key_for_request(&req);
    let lock = canonical_spawn_lock(&canonical_key);
    let _g = lock.lock();
    spawn_agent_session_v2_with_inner(req, opts)
}

/// Map key this request will occupy. Heartbeat overrides stay on
/// `{project_id}:hb:{name}`; chat is bare `project_id`.
pub(crate) fn canonical_key_for_request(req: &SpawnWorkspaceSessionRequest) -> String {
    match req.canonical_key.as_deref() {
        Some(k) if !k.is_empty() => k.to_string(),
        _ => match req.project_id.as_deref() {
            Some(pid) if !pid.is_empty() => crate::canonical_session::canonical_key_for(pid),
            _ => req.agent_name.clone(),
        },
    }
}

/// Find-or-spawn under `canonical_key`. Caller MUST hold
/// [`canonical_spawn_lock`] for that key (R17). Public helper takes
/// the lock; `ensure_pinned_chat` forceRespawn holds it across kill +
/// this inner so a concurrent empty v2/spawn cannot mint a shell in
/// the gap.
pub(crate) fn spawn_agent_session_v2_blocking_inner(
    req: SpawnWorkspaceSessionRequest,
) -> Result<SpawnWorkspaceSessionOutcome, String> {
    spawn_agent_session_v2_with_inner(req, SpawnOpts::default())
}

/// The find-or-spawn body. Caller MUST hold [`canonical_spawn_lock`].
fn spawn_agent_session_v2_with_inner(
    req: SpawnWorkspaceSessionRequest,
    opts: SpawnOpts,
) -> Result<SpawnWorkspaceSessionOutcome, String> {
    if req.agent_name.is_empty() {
        return Err("agent_name required".into());
    }

    // Canonical key construction.
    //
    // **0.37.5 contract:** every workspace has exactly one canonical
    // slot in v2_session_map, keyed on `project_id` alone. The agent's
    // name is metadata about the session (display label, persona file,
    // launch profile owner) — not part of the address. Pre-0.37.5 the
    // key was `<project_id>:<agent_name>`; the suffix was vestigial
    // post-0.37.0 unification (one agent per workspace) and caused
    // the renderer to compute the wrong key when its mode→name
    // mapping disagreed with AGENT.md's `name:` field. See
    // `canonical_session::canonical_key_for` for the full rationale.
    //
    // Project_id-less callers (delegated worktrees via
    // `/cli/agents/delegate`, legacy bare-name spawns) still register
    // under the bare agent_name — those don't represent canonical
    // workspace sessions and don't go through this code's
    // workspace-aware paths.
    // 0.37.8 — explicit canonical_key override takes precedence so
    // heartbeat fires can stay in their own per-heartbeat lane
    // (`<project_id>:hb:<name>`) without colliding with the chat tab's
    // bare-`<project_id>` slot. Default falls through to the
    // project_id-derived canonical key.
    let canonical_key = canonical_key_for_request(&req);
    let trust_home = trust_home(&req);

    // Idempotency: if a session is already registered under the
    // canonical key AND its child PID is alive AND its program matches
    // the requested harness (R4 / R15), return it. A live login shell
    // (`program: None`) or the wrong binary is NOT reusable — kill it
    // and fall through to resume-spawn. The map is normally kept
    // authoritative by the child-exit observer
    // (`v2_spawn::spawn_child_exit_observer`), but the `is_child_alive`
    // double-check closes the small race window between ChildExit
    // and unregister — and gracefully handles the rare case where
    // the observer task panicked or the broadcast channel closed
    // before ChildExit landed.
    if let Some(existing) = v2_session_map::lookup_by_agent_name(&canonical_key) {
        if !opts.replace
            && existing.is_child_alive()
            && live_program_matches(existing.program.as_deref(), req.command.as_deref())
        {
            // Folder trust (review A-M1): a live session is reused only
            // while its folder still passes the gate. A change that held
            // the folder again (or "Don't trust") stops it instead of
            // handing it more work.
            let live_cwd = existing.cwd.as_ref().map(|c| c.to_string_lossy().to_string()).unwrap_or_else(|| req.cwd.clone());
            if let Err(r) = crate::folder_trust::gate_live(
                &canonical_key,
                existing.program.as_deref(),
                &existing.args,
                &req.env,
                &live_cwd,
                trust_home.as_deref(),
                req.project_id.as_deref(),
                "spawn",
            ) {
                log_debug!(
                    "[daemon/spawn] not reusing session={} canonical_key={}: {} (stopped)",
                    existing.session_id,
                    canonical_key,
                    r.error
                );
                v2_session_map::unregister(&canonical_key);
                existing.kill();
                if r.error == k2_core::cli_folder_trust::gate::PENDING {
                    crate::folder_trust::hold_spawn(&r.scope, &req);
                }
                return Err(r.to_error_string());
            }
            log_debug!(
                "[daemon/spawn] v2 reuse session={} canonical_key={} program={:?}",
                existing.session_id,
                canonical_key,
                existing.program,
            );
            return Ok(SpawnWorkspaceSessionOutcome {
                session_id: existing.session_id,
                agent_name: req.agent_name,
                pending_drained: 0,
                reused: true,
                launch_prompt_attached: false,
            });
        }
        // Stale (child exited) OR program mismatch (shell / wrong
        // binary occupying the canonical slot). Unregister + kill
        // then spawn the requested harness.
        log_debug!(
            "[daemon/spawn] evicting v2 entry under canonical_key={} \
             alive={} live_program={:?} expected={:?} replace={}",
            canonical_key,
            existing.is_child_alive(),
            existing.program,
            req.command,
            opts.replace,
        );
        v2_session_map::unregister(&canonical_key);
        existing.kill();
    }

    // One runner per conversation (prd-workspace-sessions-cli-v1 WS-O13):
    // a `tab-*` spawn (k2 sidecar new, k2 sessions open, the k2 msg
    // sidecar wake) never resumes a conversation the workspace's pinned
    // chat owns or another live runner already holds. The same seam
    // `/cli/sessions/v2/spawn` asks; the doors map the prefix to a 409.
    // A Codex tab saved on one of Codex's own subagents' ids launches the
    // conversation that started it (past the reuse above; the check below
    // sees it, and registering the launch stamps it on the row).
    let mut req = req;
    if let Some(args) = req.args.as_mut() {
        crate::v2_spawn::resume_codex_root(&canonical_key, &req.cwd, req.command.as_deref(), args);
    }
    if k2_core::workspace_session_handles::is_tab_agent_name(&canonical_key) {
        let resumes = crate::v2_spawn::conversation_id_from_args(
            req.command.as_deref(),
            req.args.as_deref().unwrap_or(&[]),
        );
        if let Some(refused) = crate::conversation_owner::duplicate_refusal(
            &canonical_key,
            req.project_id.as_deref(),
            resumes.as_deref(),
        ) {
            return Err(crate::conversation_owner::spawn_refusal_text(&refused));
        }
    }

    // Folder-trust gate (prd-security-sweep-0464-v1 SS11). Every spawn but
    // a plain shell (canonical, heartbeat, wake, sidecar, agents launch,
    // terminal; `claude -p`, wrappers and launch-block commands included,
    // review A-H2) asks first, BEFORE the login slot home is prepared or any
    // grant is written. Held (a card is waiting): the request is queued and
    // retried once when the person trusts the folder. Denied: no harness.
    if let Err(r) = crate::folder_trust::gate_spawn(
        req.command.as_deref(),
        req.args.as_deref().unwrap_or(&[]),
        &req.env,
        &req.cwd,
        trust_home.as_deref(),
        req.project_id.as_deref(),
        "spawn",
    ) {
        if r.error == k2_core::cli_folder_trust::gate::PENDING {
            crate::folder_trust::hold_spawn(&r.scope, &req);
        }
        return Err(r.to_error_string());
    }
    crate::folder_trust::note_spawn(&canonical_key, req.command.as_deref(), req.args.as_deref().unwrap_or(&[]), &req.env);
    // An exempt shell named bare (`zsh`) starts as the login shell's
    // absolute path, never through the child's PATH (review round 3).
    let exempt_program = if k2_core::cli_folder_trust::needs_gate(req.command.as_deref(), req.args.as_deref().unwrap_or(&[]), &req.env) {
        None
    } else {
        k2_core::cli_folder_trust::exempt_shell_path(req.command.as_deref())
    };

    // Phase B: seed the session's label with the workspace's
    // primary-agent display name and LOCK it. This is the
    // canonical workspace+agent session — its tab label should be
    // the friendly agent name (per the agent-display-name PRD),
    // never `claude --resume`'s "Claude Code" PTY title. Locked
    // means PTY title events still drive activity-marker
    // detection but cannot mutate the visible label.
    //
    // Resolving the label needs a project_path; we have project_id.
    // Look the path up via the agents-display helper's caching
    // resolver — falls back to the agent name when no project
    // row exists (legacy bare-name path) so the label still has
    // SOMETHING readable.
    let label_seed = if let Some(label) = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        label.to_string()
    } else if let Some(pid) = req.project_id.as_deref() {
        if !pid.is_empty() {
            project_path_for_id(pid)
                .map(|p| k2_core::workspace::display::agent_display_name(&p))
                .unwrap_or_else(|| req.agent_name.clone())
        } else {
            req.agent_name.clone()
        }
    } else {
        req.agent_name.clone()
    };

    // Convert the request shape into DaemonPtyConfig. v2 takes its
    // working directory as `Option<PathBuf>` rather than a String,
    // and stores `program: Option<String>` (vs legacy `command`),
    // but the wire shape is otherwise identical.
    let session_id = SessionId::new();
    let mut spawn_args = req.args.clone().unwrap_or_default();
    // k2-ptyd S3 (PRD §7.5 meta): what a restarted daemon needs to adopt
    // this session. Identity only (P72).
    let mut ptyd_meta = serde_json::Map::new();
    // Agent Isolation M1 (set with the passport below).
    let spawn_isolation;
    // The session's workspace: the one its caller names, else the one whose
    // folder it starts in, exactly. One value for the whole spawn: the
    // passport is made from it and Claude's bypass consent is read by it
    // (plan 4b v6). So an accept follows the session's own workspace, not
    // the folder it runs in: a sidecar in a worktree is its workspace's.
    let workspace_uuid = req.project_id.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &req.cwd).unwrap_or_default()
    });
    // The part of the environment a person set. A preset an
    // agent chose is never the owner's (`agent_runtime_choice`): its vault
    // references need a grant.
    let owner_env = crate::agent_runtime_choice::owner_env(&workspace_uuid, req.env_owner_set, &req.env);
    let mut env = req.env.clone();
    let left_out = crate::start_env::keep_out_for(&mut env, &owner_env, !req.env_owner_set, &workspace_uuid, &req.cwd);
    let set_names = env.clone();

    // COMPAT-58 (#58 Phase 1 / PR-A) — real passport at every agent spawn
    // path (wake / heartbeat / canonical / agents launch). Same seam as
    // `v2_spawn::spawn_session`: mint scoped token (default ON) and NEVER
    // leave the owner token in child env. Bare-PTY only here (no microVM).
    {
        let pane_id = session_id.to_string();
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: workspace_uuid.clone(),
            agent_address: req.agent_name.clone(),
        };
        let owner = k2_core::hook_config::get_token();
        let minted = crate::session_token::prepare_agent_spawn_env(
            &mut env,
            &session_id,
            &pane_id,
            principal,
            crate::session_token::CredMode::ApiKey,
            crate::session_token::Provider::Anthropic,
            None, // bare-PTY — never stage workspace API keys
            owner,
        );
        // Agent Isolation M1: the agent's own cgroup (and fence, when its
        // owner turned it on); the passport is bound to that cgroup.
        let mut iso = crate::agent_isolation::for_spawn(&session_id, &workspace_uuid, &req.cwd, true, minted);
        // K2 vault (KV19): this session's file/env secrets. References in
        // owner-set env resolve as the owner's; others need a grant (R8).
        let refs_from = crate::vault::spawn::SpawnRefs { owner_env: owner_env.clone(), ..Default::default() };
        let delivered = crate::vault::spawn::materialize(&mut env, &workspace_uuid, &session_id.to_string(), false, &refs_from);
        // As v2_spawn (secrets-view review V2): the fence opens the folder
        // the vault made for this session (a heartbeat's, a wake's), never
        // one a caller named in `env`.
        if let (Some(dir), Some(i)) = (delivered.dir.as_ref(), iso.as_mut()) {
            i.secrets_dir = Some(dir.clone());
        }
        spawn_isolation = iso;
        ptyd_meta.insert("workspace_uuid".into(), workspace_uuid.clone().into());
        if let Some(dir) = delivered.dir {
            ptyd_meta.insert("secrets_dir".into(), dir.to_string_lossy().into_owned().into());
        }
        if minted {
            log_debug!(
                "[hook-scoped] spawn.rs injected scoped K2_HOOK_TOKEN + K2_HOOK_SOCK for session={}",
                session_id
            );
        }
        // Identity env (K2_CELL / handle / primary / session). No PTY inject.
        let map_key = req
            .canonical_key
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                req.project_id
                    .clone()
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| req.agent_name.clone())
            });
        if let Some(id) = crate::cell_identity::apply_spawn_identity(
            &mut env,
            workspace_uuid.trim(),
            &map_key,
            req.command.as_deref(),
            &spawn_args,
            &session_id.to_string(),
            &map_key,
        ) {
            let brief = crate::cell_identity::identity_system_brief(&id);
            crate::cell_identity::splice_identity_brief(
                req.command.as_deref(),
                &mut spawn_args,
                &brief,
            );
        }
    }

    // Workspace default model (K2-direct). After identity, before launch-param.
    if let Some(cmd) = req.command.as_deref() {
        if !cmd.trim().is_empty() {
            let resume =
                k2_core::workspace::model_splice::args_look_like_dead_resume(cmd, &spawn_args);
            k2_core::workspace::model_splice::splice_model_for_workspace_spawn(
                &req.cwd,
                cmd,
                &mut spawn_args,
                resume,
            );
        }
    }

    // Fire-once launch-param AFTER identity splice so the positional
    // user prompt stays last (Claude argv). Durable args stay identity-only.
    let identity = spawn_args;
    let (exec, attached) = match req
        .launch_prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(prompt) => {
            match k2_core::workspace::provider_launch_prompt::append_interactive_prompt(
                req.command.as_deref().unwrap_or(""),
                &identity,
                prompt,
            ) {
                Some(exec) => (exec, true),
                None => (identity.clone(), false),
            }
        }
        None => (identity.clone(), false),
    };
    let log_args = k2_core::workspace::provider_launch_prompt::redact_launch_prompt_args(
        &exec,
        req.launch_prompt.as_deref().unwrap_or(""),
    );
    log_debug!(
        "[daemon/spawn] v2 exec canonical_key={} command={:?} args={:?} launch_prompt_attached={}",
        canonical_key,
        req.command,
        log_args,
        attached,
    );
    // Plan 4b v6: the accept of Claude's bypass-permissions question by the
    // session's own workspace (`workspace_uuid`, as its passport says)
    // adds `--settings <const>` to the exec argv only; the durable
    // argv (recovery, adoption) stays without it. Added after the log line
    // above, so no log carries the pair (`apply_to_spawn` logs the flag's
    // name only).
    let mut exec = exec;
    let consent = k2_core::cli_folder_trust::bypass_consent::apply_to_spawn(
        Some(workspace_uuid.as_str()),
        exempt_program.as_deref().or(req.command.as_deref()),
        &mut exec,
    );

    let cfg = DaemonPtyConfig {
        session_id,
        cols: req.cols,
        rows: req.rows,
        cwd: Some(PathBuf::from(&req.cwd)),
        program: exempt_program.or_else(|| req.command.clone()),
        args: exec,
        durable_args: if attached || consent { Some(identity) } else { None },
        env,
        drain_on_exit: true,
        label: label_seed,
        label_source: k2_core::terminal::LabelSource::Locked,
        // Daemon-internal spawns (heartbeat / canonical / wake) are never
        // sandboxed in P1 — the seam is present but always Passthrough here.
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        // P4-H6: daemon-internal spawns are never microVM-backed, so no
        // per-session uid is allocated for them.
        cell_uid: None,
        overlay: None,
        // k2-ptyd (PRD P76): canonical pinned chats, heartbeats, agents
        // routes and providers may be ptyd-hosted (on by default since
        // 0.46.5). Remote-session grant shells never are (security review
        // F1: their grant binding is memory-only), nor `api-*` host
        // sessions (N8).
        survive: k2_core::workspace_session_handles::may_survive_restart(&req.agent_name),
        ptyd_meta: None,
        isolation: spawn_isolation,
    };
    let session_id = cfg.session_id;
    let mut cfg = cfg;

    // LLM login wallet: pins / recorded login for this session key.
    let llm_login = {
        let args_for_login = cfg.durable_args.clone().unwrap_or_else(|| cfg.args.clone());
        crate::llm_accounts_runtime::apply_spawn_login(
            cfg.program.as_deref(),
            &args_for_login,
            &mut cfg.env,
            &canonical_key,
            req.project_id.as_deref(),
            cfg.cwd.as_deref(),
        )
        .map_err(|e| format!("LLM token: {e}"))?
    };
    crate::agent_isolation::give(cfg.isolation.as_mut(), &owner_env, llm_login.as_ref().map(|g| g.login.env.as_slice()));
    // 0.46.9 (hb_stale): what a heartbeat session starts on, so a later
    // fire can tell when the token a new start would pick has changed.
    let hb_started_on = if canonical_key.contains(":hb:") {
        crate::hb_stale::started_on_for_spawn(cfg.program.as_deref(), llm_login.as_ref().map(|g| &g.login))
    } else {
        None
    };
    if let Some(s) = &hb_started_on {
        ptyd_meta.insert("hb_started_on".into(), s.to_json());
    }
    ptyd_meta.insert(
        crate::session_origin::META_KEY.into(),
        crate::session_origin::SessionOrigin::Agent.as_str().into(),
    );
    {
        let args_for_id = cfg.durable_args.clone().unwrap_or_else(|| cfg.args.clone());
        cfg.ptyd_meta = Some(crate::ptyd_adopt::spawn_meta(
            ptyd_meta,
            &canonical_key,
            "spawn",
            req.project_id.as_deref(),
            cfg.program.as_deref(),
            &args_for_id,
            llm_login.as_ref().map(|g| g.ptyd_meta()),
        ));
    }
    let (home_program, home_env) = (cfg.program.clone(), cfg.env.clone());
    let started_fenced = cfg.isolation.as_ref().is_some_and(|i| i.fence);
    let session = DaemonPtySession::spawn(cfg).map_err(|e| format!("v2 spawn failed: {e}"))?;
    // 0.46.18: every session this helper starts is K2's, for an agent
    // (pinned chat, heartbeat, wake, sidecar, hire, `k2 terminal spawn`,
    // remote-session shell), whatever its command (`bash`, `npx`, a
    // wrapper): never a person's own shell tab.
    crate::session_origin::record(session.session_id, crate::session_origin::SessionOrigin::Agent);
    // C-3.4: whether it started fenced.
    crate::session_fence::record(session.session_id, started_fenced);
    crate::session_model::note_spawn_home(&session.session_id, home_program.as_deref(), &home_env);
    if let Some(s) = hb_started_on {
        crate::hb_stale::note_started_on(&session.session_id, s);
    }
    if let Some(g) = llm_login {
        g.spawned(session.child_pid());
    }
    // Seed last-claimer dims at create (attach-size PR2) so a grid
    // pre-snap has the body fit before the first SetActive.
    {
        use std::sync::atomic::Ordering;
        session
            .active_cols
            .store(req.cols.max(1), Ordering::Relaxed);
        session
            .active_rows
            .store(req.rows.max(1), Ordering::Relaxed);
    }

    // COMPAT-58 — bind per-cell UDS after PTY open (bare-PTY → no chown).
    crate::session_token::activate_cell_uds_for(&session);

    v2_session_map::register(canonical_key.clone(), session.clone());

    // Wire the child-exit observer so the v2_session_map slot
    // releases when the child PID dies — keeps the idempotency
    // check above accurate without a separate liveness probe.
    // No ephemeral workspace here (this is the canonical pinned-chat spawn, not
    // a `/v1/sandboxes` API session) → `None` for the teardown dir AND `None`
    // for the P4-H4 quota principal (no concurrent-cell slot was acquired).
    // Child-exit also revokes the scoped token + removes the UDS (flag-gated
    // inside the observer).
    crate::v2_spawn::spawn_child_exit_observer(
        canonical_key.clone(),
        session.clone(),
        None,
        None,
        None,
        // P4-H6: daemon-internal spawns are never microVM-backed → no per-session
        // uid was allocated → nothing to free.
        None,
        // Plan 4b v6: the workspace whose accept put the pair on, if one did.
        consent.then_some(workspace_uuid.clone()),
    );
    crate::start_record::note(&crate::start_record::Started {
        workspace_id: &workspace_uuid,
        project_path: project_path_for_id(&workspace_uuid).as_deref(),
        key: &canonical_key,
        session_id: &session_id,
        source: start_source(&req),
        program: home_program.as_deref(),
        env: &set_names,
        left_out: &left_out,
        held_back: opts.held_back,
        cwd_left_out: opts.cwd_left_out,
        asks_trust: trust_home.is_none() && req.env.contains_key("HOME"),
    });

    // Drain any pending-live signals queued for this canonical key
    // so they become input to the fresh session. Awareness bus
    // enqueues under the prefixed key (post-0.36.15); this drain
    // matches that. Without this, signals enqueued by
    // `DaemonWakeProvider::wake` while the agent was offline get
    // silently dropped on v2 boot.
    let pending = pending_live::drain_for_agent(&canonical_key);
    let pending_drained = pending.len();
    for signal in pending {
        let bytes = signal_format::inject_bytes(&signal);
        session.write(bytes.into_bytes());
    }

    log_debug!(
        "[daemon/spawn] v2 session={} canonical_key={} pending_drained={}",
        session_id,
        canonical_key,
        pending_drained,
    );

    Ok(SpawnWorkspaceSessionOutcome {
        session_id,
        agent_name: req.agent_name,
        pending_drained,
        reused: false,
        launch_prompt_attached: attached,
    })
}

/// The HOME the folder-trust grant is written for, when it isn't the
/// daemon's: the start's own, and for a fenced agent only one a person set.
fn trust_home(req: &SpawnWorkspaceSessionRequest) -> Option<String> {
    let home = req.env.get("HOME")?;
    let fenced = req.project_id.as_deref().is_some_and(crate::agent_isolation::is_fenced);
    (req.env_owner_set || !fenced).then(|| home.clone())
}

/// Where a request's command came from ([`crate::start_record`]): a preset's
/// environment is a person's; a role file's isn't; a terminal or a saved tab
/// brings none.
fn start_source(req: &SpawnWorkspaceSessionRequest) -> &'static str {
    use crate::start_record::{PRESET, REQUEST, ROLE_FILE, SAVED_TAB};
    if req.env_owner_set {
        return PRESET;
    }
    match req.canonical_key.as_deref() {
        None => ROLE_FILE,
        Some(k) if k2_core::workspace_session_handles::is_tab_agent_name(k) || k2_core::workspace_session_handles::is_api_agent_name(k) => SAVED_TAB,
        Some(_) => REQUEST,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_program_matches_basename_and_rejects_shell() {
        assert!(live_program_matches(Some("claude"), Some("claude")));
        assert!(live_program_matches(
            Some("/opt/homebrew/bin/claude"),
            Some("claude")
        ));
        assert!(live_program_matches(
            Some("claude"),
            Some("/usr/local/bin/claude")
        ));
        assert!(!live_program_matches(None, Some("claude")));
        assert!(!live_program_matches(Some("$SHELL"), Some("claude")));
        assert!(!live_program_matches(Some("/bin/zsh"), Some("claude")));
        assert!(!live_program_matches(Some("zsh"), Some("claude")));
        assert!(!live_program_matches(Some("bash"), Some("claude")));
        assert!(!live_program_matches(Some("sh"), Some("claude")));
        assert!(!live_program_matches(Some("cmd.exe"), Some("claude")));
        assert!(!live_program_matches(Some("pwsh"), Some("claude")));
        assert!(!live_program_matches(Some("grok"), Some("claude")));
        // Empty-command tab / remote shell: no expected harness → reuse any.
        assert!(live_program_matches(None, None));
        assert!(live_program_matches(Some("/bin/zsh"), None));
    }
}
