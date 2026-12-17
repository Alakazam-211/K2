//! Canonical-session ensurance — proactive spawn + DB row registration
//! when a workspace has a primary agent declared but no live session yet.
//!
//! ## The race this solves
//!
//! Pre-0.37.2, the only path that spawned a workspace's canonical PTY
//! was `DaemonWakeProvider::wake` (when a wake signal arrived) or the
//! renderer's AgentChatPane mount (when the user opened a chat tab).
//! For automation deployments (an SMS bridge that opens workspaces and
//! messages them, say) a fresh workspace flow is:
//!
//!   k2 workspace open <path>
//!   k2so settings --mode custom
//!   # write .k2/agent/AGENT.md
//!   <webhook fires k2 msg <ws> --wake within ~150ms>
//!
//! The daemon knows the workspace has a primary agent the moment
//! AGENT.md is written, but no canonical PTY exists and no
//! `workspace_sessions` row is registered yet. The webhook's `--wake`
//! falls into the smart-launch cascade's `fresh_fire` branch, which
//! spawns a session — but the spawn registers the SQL row as a side
//! effect rather than being preceded by it. Two symptoms:
//!
//! 1. The renderer's pinned-tab attach can race against `--wake`'s
//!    spawn and end up subscribing to a different session than the
//!    one the inject lands in. Same "blank pinned tab" class as the
//!    pre-0.37 blank-tab bug.
//! 2. The first inject's audit row buckets to `_orphan` because the
//!    workspace+agent pair isn't registered when the egress path
//!    runs. Self-corrects on next spawn but leaves an audit gap.
//!
//! ## What this module does
//!
//! `ensure_canonical_session(project_path)` is the single, idempotent
//! entry point that:
//!
//! 1. Resolves the workspace's primary agent via
//!    `find_primary_agent` (post-unification: read
//!    `.k2/agent/AGENT.md`'s `name:` field).
//! 2. Single-flight check: if a v2 session is already registered
//!    under canonical key `<project_id>:<agent>`, return early as
//!    `reused: true`.
//! 3. Loads the agent's launch profile (`.k2/agent/AGENT.md`'s
//!    `launch:` YAML block) or falls back to the default profile
//!    (`claude --dangerously-skip-permissions` at project root).
//! 4. Spawns via `spawn_agent_session_v2_blocking` under the
//!    canonical key — guaranteed to register in `v2_session_map`
//!    before this function returns.
//! 5. Persists the workspace_sessions row via `k2_agents_lock`,
//!    setting `terminal_id` to the v2 session id and marking the
//!    row `running` with `owner=system`.
//!
//! Called from:
//!
//! - `/cli/mode` set handler: when the operator/script sets the
//!   workspace's `agent_mode` to a bot mode (`custom`, `manager`,
//!   `k2so`), proactively ensure the canonical session exists.
//! - `/cli/workspace/ensure-canonical-session` HTTP endpoint:
//!   explicit caller-driven path. Replaces the SMS bridge's
//!   `agents launch <name>` workaround with a more semantically
//!   correct call that returns the canonical IDs the caller can
//!   use for follow-up inject/wake operations.
//! - Daemon boot sweep: **does not spawn**. Canonical chats stay
//!   dead until a need. The function remains as a no-op chokepoint
//!   so boot and tests share one entry.
//! - `DaemonWakeProvider::wake` auto-launch path: refactored to
//!   call this helper rather than duplicating the spawn-and-register
//!   logic. Wake and proactive ensure converge on the same code.

use k2_core::log_debug;
use k2_core::workspace::launch_profile::{resolve_cwd, resolve_cwd_inside, LaunchProfile};

use crate::spawn::{spawn_agent_session_v2_blocking, SpawnWorkspaceSessionRequest};

/// Build the canonical `v2_session_map` key for a workspace.
///
/// **0.37.5 contract:** the canonical session for a workspace is keyed
/// purely on `project_id`. The agent's name is metadata about the
/// session (display label, persona file, launch profile owner) — not
/// part of its address.
///
/// Pre-0.37.5 the key was `<project_id>:<agent_name>`. That suffix
/// was vestigial — pre-unification when multiple agents lived per
/// workspace it was needed for disambiguation, but post-0.37.0
/// unification there's at most one agent per workspace and the
/// suffix only created opportunities for the renderer to compute
/// the wrong name (see C3PO `5c80bef1`: pinned-tab open hardcoded
/// `__lead__` for `mode custom`, missed the `<pid>:scout` slot,
/// spawned a duplicate PTY, orphaned scout).
///
/// Every consumer (`v2_session_map::register`, `lookup_by_agent_name`,
/// `pending_live` queue dirs, `workspace_sessions.terminal_id`) goes
/// through this helper to get the canonical key. One chokepoint, one
/// shape, no string assembly scattered across the codebase.
pub fn canonical_key_for(project_id: &str) -> String {
    project_id.to_string()
}

/// Result of `ensure_canonical_session`. Returned to callers (CLI,
/// boot sweep, wake provider) so they can log + take follow-up
/// action with the canonical IDs.
#[derive(Debug, Clone)]
pub struct EnsureOutcome {
    /// v2 PTY session id (UUID string). The renderer's
    /// `attachAgentName=<project_id>:<agent>` path resolves to this
    /// session on subsequent attaches.
    pub session_id: String,
    /// Workspace's primary agent name (read from AGENT.md frontmatter).
    pub agent_name: String,
    /// `projects.id` for the workspace.
    pub project_id: String,
    /// `true` if the canonical session was already alive — no spawn
    /// happened, the existing entry was returned. `false` on a fresh
    /// spawn.
    pub reused: bool,
    /// Number of pending-live signals drained into the freshly-spawned
    /// session. Always 0 on `reused: true`.
    pub pending_drained: usize,
}

/// Idempotent: spawn the workspace's canonical PTY and register
/// `workspace_sessions` if not already done. Skipped (returns
/// `reused: true`) when an entry exists in `v2_session_map` under
/// `<project_id>:<agent>`. See module doc for the full flow.
///
/// Errors:
/// - `"project not registered"` — `project_path` doesn't match any
///   `projects.path` row. Caller should register the workspace first.
/// - `"no primary agent in workspace"` — `find_primary_agent`
///   returned None (no AGENT.md, malformed AGENT.md, etc.).
/// - `"launch profile parse failed: ..."` — AGENT.md's `launch:`
///   block had invalid YAML. Use the default profile by removing
///   the block.
/// - `"spawn failed: ..."` — the underlying PTY spawn failed (bad
///   command, permission denied, etc.).
pub fn ensure_canonical_session(project_path: &str) -> Result<EnsureOutcome, String> {
    // 1. Resolve project_id + primary agent.
    let project_id = lookup_project_id(project_path)
        .ok_or_else(|| format!("project not registered: {project_path}"))?;
    // #70: DB-canonical name (persona file `name:` → workspace basename when
    // the workspace is configured but has no AGENT.md) so the explicit
    // ensure-canonical-session path works for fileless configured workspaces.
    let agent_name = k2_core::workspace::agent_identity::resolve_agent_name(project_path)
        .ok_or_else(|| "no primary agent in workspace".to_string())?;

    // 2. Reuse is program-aware inside spawn_agent_session_v2_blocking
    //    (R4/R23): a live matching harness still reused:true; a shell
    //    or wrong binary is killed then resume-spawned. Boot sweep
    //    stays a no-op below.

    // 3. Resolve the launch profile (agent-degeneralization S2):
    //    AGENT.md `launch:` block → projects.default_agent → global
    //    AppSettings.default_agent → literal claude. Replaces the
    //    hardcoded default_launch_profile() so workspace/global
    //    defaults govern the canonical fresh spawn.
    let mut profile = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match k2_core::workspace::agent_resolve::resolve_launch_profile(
            &conn,
            project_path,
            &agent_name,
        ) {
            Ok(p) => p,
            Err(e) => return Err(format!("launch profile parse failed: {e}")),
        }
    };

    // 3b. Resume-aware canonical chat. A bare profile command spawned
    //     here on a daemon restart / boot-sweep starts a FRESH
    //     conversation; because this PTY registers under the canonical
    //     key FIRST, a later `ensure-pinned-chat` finds it live and
    //     reuses it (`reused=true`), never reaching its own resume
    //     resolver — so the workspace's selected session only came back
    //     on a manual reload (force_respawn). Resolve the resume args
    //     HERE, the SAME way the interactive pinned-chat path does, so
    //     the boot/restart respawn restores the selected session. We
    //     pass explicit_selection=TRUE to make this NON-DESTRUCTIVE: a
    //     valid saved session is resumed, but a saved-but-unresolvable
    //     one returns Err (we fall back to the bare profile and spawn
    //     fresh) WITHOUT overwriting workspace_sessions.session_id — so
    //     a proactive boot spawn can never clobber the user's
    //     pinned-chat pick with a throwaway mint. (The interactive
    //     reload force-respawns with explicit=false to converge to the
    //     newest conversation for continuity when the user asks.) Cold
    //     workspaces with no saved session still get a stable pinned id.
    //
    //     Slice 3: gated on the profile command mapping to a
    //     ProviderResume adapter (was claude-only) — custom launch
    //     commands (AGENT.md `launch:` bash etc.) keep their profile
    //     args untouched.
    //
    //     Slice 3b — COMMAND OWNERSHIP RECONCILED: the resolver picks
    //     its OWN command (the stored `workspace_sessions.harness` wins
    //     for an existing canonical session, sourcing that provider's
    //     command from the enabled preset roster). When it disagrees
    //     with the profile command, the HARNESS WINS for the
    //     canonical/pinned key — e.g. a claude-default profile over a
    //     grok-harness canonical session respawns GROK resuming the
    //     grok conversation, instead of 3a's degraded bare-claude
    //     spawn. The guard survives as the fallback: when the resolver
    //     CAN'T produce a launch (unknown harness / saved-but-missing
    //     explicit session → Err), we spawn the profile bare and leave
    //     the saved identity untouched (non-destructive, see above).
    let profile_is_resumable = profile
        .command
        .as_deref()
        .map(|c| k2_core::workspace::provider_resume::provider_resume_for_command(c).is_some())
        .unwrap_or(false);
    if profile_is_resumable {
        match k2_core::workspace::resume_chat::resolve_resume_chat_args_ex(project_path, true) {
            Ok(resolved) => {
                let same_command = profile
                    .command
                    .as_deref()
                    .and_then(|c| c.rsplit('/').next())
                    == resolved.command.rsplit('/').next();
                if same_command {
                    log_debug!(
                        "[daemon/canonical] resume-aware spawn for {project_path}: \
                         provider={} session={} resumed_existing={}",
                        resolved.provider,
                        resolved.resume_session,
                        resolved.resumed_existing,
                    );
                    profile.args = Some(resolved.args);
                } else {
                    log_debug!(
                        "[daemon/canonical] canonical session's harness ({}) overrides \
                         the launch profile command {:?} for {project_path}: \
                         spawning {} session={} resumed_existing={}",
                        resolved.provider,
                        profile.command,
                        resolved.command,
                        resolved.resume_session,
                        resolved.resumed_existing,
                    );
                    profile.command = Some(resolved.command.clone());
                    profile.args = Some(resolved.args);
                    // W2: the harness's preset governs the spawn now —
                    // carry ITS env (resume_chat resolved it from the
                    // same preset row), never the outrun profile's.
                    profile.env = resolved.env;
                    profile.env_owner_set = true;
                }
                // Self-minting provider on a fresh spawn: adopt the id
                // it creates on disk (stamps session_id + harness).
                if resolved.pending_session_discovery {
                    k2_core::workspace::provider_resume::defer_adopt_discovered_session(
                        resolved.provider.clone(),
                        project_path.to_string(),
                    );
                }
            }
            // The pinned chat can't be found: stop, never a bare spawn
            // that would look like the main chat with its memory gone.
            Err(e) if k2_core::workspace::resume_chat::is_main_chat_missing(&e) => {
                log_debug!("[daemon/canonical] {project_path}: {e}");
                return Err(e);
            }
            Err(e) => log_debug!(
                "[daemon/canonical] resume resolve failed for {project_path}, \
                 using profile args as-is: {e}"
            ),
        }
    } else {
        // GL44: a custom preset spawns its profile bare (no grammar to
        // add), but its pinned Thread still needs a conversation id so
        // `k2 thread <agent>` resolves. Kept across restarts.
        let _ = k2_core::workspace::resume_chat::ensure_custom_thread_pin(project_path);
    }

    // 4. Spawn via the canonical-keyed v2 helper.
    let req = launch_request_for(&agent_name, &project_id, project_path, &profile);
    let outcome = spawn_agent_session_v2_blocking(req).map_err(|e| format!("spawn failed: {e}"))?;

    // 5. Persist workspace_sessions row. Best-effort — the PTY is
    //    alive regardless. Mirrors what `try_auto_launch` and the
    //    `/cli/agents/launch` handler do.
    let _ = k2_core::workspace::session::k2_agents_lock(
        project_path.to_string(),
        agent_name.clone(),
        Some(outcome.session_id.to_string()),
        Some("system".to_string()),
    );

    // Point active_terminal_id at the freshly-spawned canonical PTY so the
    // companion's isMainChat (and a later attach) resolve to THIS live PTY
    // after a restart — the boot-sweep path previously skipped this, leaving a
    // stale pointer to the dead pre-restart PTY (pinned chat lost its identity).
    stamp_active_terminal_id(&project_id, &outcome.session_id.to_string());

    log_debug!(
        "[daemon/canonical] ensured session={} agent={} workspace={} \
         pending_drained={} reused={}",
        outcome.session_id,
        agent_name,
        project_id,
        outcome.pending_drained,
        outcome.reused,
    );

    Ok(EnsureOutcome {
        session_id: outcome.session_id.to_string(),
        agent_name,
        project_id,
        reused: outcome.reused,
        pending_drained: outcome.pending_drained,
    })
}

/// Build a `SpawnWorkspaceSessionRequest` from a `LaunchProfile`.
/// Defaults applied here match `POST /cli/sessions/spawn` for
/// consistency with the explicit-spawn path.
pub fn launch_request_for(
    agent: &str,
    workspace_id: &str,
    project_path: &str,
    profile: &LaunchProfile,
) -> SpawnWorkspaceSessionRequest {
    let project_root = std::path::Path::new(project_path);
    let cwd = start_folder(workspace_id, project_root, profile).to_string_lossy().into_owned();
    SpawnWorkspaceSessionRequest {
        agent_name: agent.to_string(),
        project_id: Some(workspace_id.to_string()),
        cwd,
        command: profile.command.clone(),
        args: profile.args.clone(),
        cols: profile.cols.unwrap_or(80),
        rows: profile.rows.unwrap_or(24),
        canonical_key: None,
        // W2: profile env (AGENT.md launch-block env, or the resolved
        // preset's migration-0070 env via to_launch_profile) rides into
        // the child env. Values never logged.
        env: profile
            .env
            .clone()
            .map(|m| m.into_iter().collect())
            .unwrap_or_default(),
        // an AGENT.md launch block isn't owner-set; a preset's env is (R8)
        env_owner_set: profile.env_owner_set,
        launch_prompt: None,
        label: None,
    }
}

/// The folder a launch profile starts in. A fenced agent starts inside its
/// project: a `cwd:` that leads anywhere else is not used, and it starts in
/// the project folder.
fn start_folder(workspace_id: &str, project_root: &std::path::Path, profile: &LaunchProfile) -> std::path::PathBuf {
    if !crate::agent_isolation::is_fenced(workspace_id) {
        return resolve_cwd(project_root, profile.cwd.as_deref());
    }
    resolve_cwd_inside(project_root, profile.cwd.as_deref()).unwrap_or_else(|why| {
        log_debug!("[daemon/canonical] {}: the role file's cwd is not used ({why}); this agent's folder fence is on, so it starts in its project folder", project_root.display());
        project_root.to_path_buf()
    })
}

/// `projects.id` lookup by `projects.path`. Returns None when the
/// workspace isn't registered.
pub fn lookup_project_id(project_path: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT id FROM projects WHERE path = ?1",
        rusqlite::params![project_path],
        |row| row.get::<_, String>(0),
    )
    .ok()
}

/// Stamp `workspace_sessions.active_terminal_id` to the live canonical PTY.
/// The companion derives `isMainChat` by matching a session's PTY uuid
/// against this column; the boot-sweep spawn path historically skipped it
/// (only `pinned_chat.rs` set it), so after a restart it pointed at the dead
/// pre-restart PTY and the pinned chat lost its "main chat" identity.
/// Best-effort: a missing row no-ops (the fresh-spawn path's
/// `k2_agents_lock` creates the row first).
fn stamp_active_terminal_id(project_id: &str, terminal_id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = k2_core::db::schema::WorkspaceSession::save_active_terminal_id(
        &conn,
        project_id,
        terminal_id,
    );
}

/// Boot-time sweep — **no-op**. Daemon start does not spawn the
/// bot-mode fleet. Canonical chats stay dead until a need (`/cli/mode`
/// bot, explicit HTTP ensure-canonical, `deliver_live`, heartbeat fire,
/// `POST /cli/projects/activate`). Kept as a named entry so boot and
/// tests still call a single chokepoint.
pub fn boot_sweep_ensure_canonical_sessions() {
    log_debug!("[daemon/canonical] boot sweep skipped — no fleet spawn until a workspace need");
}
