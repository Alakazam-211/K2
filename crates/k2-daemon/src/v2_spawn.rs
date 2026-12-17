//! HTTP handlers for Kessel session spawn + close.
//!
//! Endpoints (registered in main.rs):
//!   - `POST /cli/sessions/v2/spawn` — find-or-spawn by agent_name.
//!   - `POST /cli/sessions/v2/close` — explicit session teardown.
//!   - `POST /cli/sessions/v2/refresh` — kill + resume the same provider session.
//!
//! Parallel to `awareness_ws::handle_sessions_spawn` /
//! `handle_sessions_close` which handle v1 / Kessel-T0's
//! `SessionStreamSession`. Kept separate so the two renderer paths
//! don't step on each other; v1's handlers stay untouched during
//! the v2 transition.
//!
//! Find-or-spawn semantics: the client (Tauri) calls this on every
//! tab mount. If a session already exists for the requested
//! `agent_name` (`tab-<terminalId>`), we return its existing
//! `{sessionId, cols, rows}` with `reused: true`. Otherwise we
//! spawn a fresh `DaemonPtySession` and register it. Tauri always
//! calls the same endpoint whether it's a cold launch or a reattach
//! after workspace swap / app quit. See `.k2so/prds/alacritty-v2.md`
//! phase A4.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use k2_core::log_debug;
use k2_core::session::SessionId;
use k2_core::terminal::sandbox::WorkspaceMountSpec;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession, LabelSource};

use crate::awareness_ws::HandlerResult;
use crate::pending_live;
use crate::signal_format;
use crate::spawn::{canonical_spawn_lock, live_program_matches};
use crate::v2_session_map;
use k2_core::workspace::resume_chat::{resolve_resume_chat_args_ex, ResumeChatArgs};

/// Cheap UUID-shape probe: 36 chars, hyphens at the canonical
/// positions (8-4-4-4-12). Used to distinguish a bare `project_id`
/// canonical key (post-0.37.5) from legacy `<pid>:<agent>` strings
/// or ad-hoc tab keys (`tab-XXX`). Doesn't validate the hex digits
/// — fast path for the spawn helper's stamping logic.
fn is_uuid_shape(s: &str) -> bool {
    s.len() == 36
        && s.as_bytes()[8] == b'-'
        && s.as_bytes()[13] == b'-'
        && s.as_bytes()[18] == b'-'
        && s.as_bytes()[23] == b'-'
}

/// Resolve the `workspace_uuid` (`projects.id`) for a spawned cell's scoped
/// principal (#58 Phase 1). A bare-UUID `agent_name` IS the project id
/// (post-0.37.5 canonical key); otherwise resolve from the cwd. Best-effort:
/// the principal is attribution metadata, never a trust input — an empty
/// string is acceptable when the project can't be resolved. Only called when
/// scoped hooks are ON.
fn scoped_principal_workspace(agent_name: &str, cwd: &str) -> String {
    if is_uuid_shape(agent_name) {
        return agent_name.to_string();
    }
    project_id_for_cwd(cwd).unwrap_or_default()
}

/// The `agent_address` a v2 spawn stamps into a passport (also the re-mint
/// at adoption, `ptyd_adopt`). Chat attribution (`[from …]`) reads it, and a
/// canonical session's `agent_name` is a bare project UUID, so: the human
/// display name (persona / projects.name / folder basename) when there is
/// one, else the session key, else the folder name.
pub(crate) fn passport_agent_address(agent_name: &str, cwd: &str) -> String {
    let display = k2_core::workspace::display::agent_display_name(cwd);
    if !display.trim().is_empty() && !is_uuid_shape(display.trim()) {
        display
    } else if !agent_name.is_empty() && !is_uuid_shape(agent_name) {
        agent_name.to_string()
    } else {
        Path::new(cwd)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.trim().is_empty() && !is_uuid_shape(s.trim()))
            .unwrap_or_else(|| "agent".to_string())
    }
}

/// A pure read on a read-only connection, so a session start does not wait
/// behind a slow writer for its first step (speed pass P8).
fn project_id_for_cwd(cwd: &str) -> Option<String> {
    k2_core::db::read(|conn| k2_core::workspace::agent_identity::resolve_project_id(conn, cwd))
}

/// Handler for `POST /cli/sessions/v2/spawn`.
///
/// **Client labels (0.47.5, `/boot-status` `features` key
/// [`crate::client_label::FEATURE`] = `sidecarSpawnAddress`):** a person's
/// client (owner token or a login) that sends an agent CLI `command`
/// under a plain label of its own (`"agent_name": "1"`: not `tab-*`, not
/// the workspace id, not any other K2 key; see
/// [`crate::client_label::is_client_label`]) for a registered workspace
/// gets a sidecar, as `k2 sidecar new` makes one: a fresh
/// `tab-<pane group>` key, the next free sidecar number, its identity env,
/// and for codex / hermes the conversation adoption watch. The answer then
/// also carries:
///
/// - `agentName`: the real key, `"tab-<pane group>"` (use it for later
///   calls; the label keeps working for this client while the session is
///   live);
/// - `address`: the sidecar's full Thread address, e.g. `"k2/39"` (what
///   `k5 whoami` inside it prints; never `<ws>/<label>`: an all-digit
///   handle is a sidecar number);
/// - `label`: the label the client sent;
/// - `reused`: as for any spawn.
///
/// A later spawn with the same label in the same workspace returns that
/// session (`reused: true`, the same three fields) while it is live and
/// runs the same CLI; once it closed or exited, or for another CLI, the
/// label starts a new sidecar. `attach_only` with a label reaches only
/// the label's live session.
///
/// Request body (JSON):
/// ```json
/// {
///   "agent_name": "tab-<terminalId>",
///   "cwd": "/optional/path",
///   "command": "optional program",
///   "args": ["optional", "args"],
///   "cols": 120,
///   "rows": 40,
///   "env": { "KEY": "val" }
/// }
/// ```
///
/// Response body (JSON):
/// ```json
/// {
///   "sessionId": "<uuid>",
///   "agentName": "tab-<terminalId>",
///   "cols": 120,
///   "rows": 40,
///   "reused": false
/// }
/// ```
///
/// `reused: true` means the caller's `agent_name` already had a
/// live session; we returned its handle instead of spawning.
/// Tauri's attach path treats reused and fresh identically.
/// The host-trusted spawn request consumed by [`spawn_session`]. Public within
/// the crate so the P3b policy-resolver (`v1_sandboxes::policy`) can build one
/// HOST-SIDE for an external `/v1/sandboxes` caller. The wire schema IS the v2
/// spawn body; the non-wire `ephemeral_cwd` is `#[serde(skip)]` so the
/// deserialized shape — and thus every existing v2 caller — is byte-identical.
#[derive(serde::Deserialize)]
pub struct SpawnRequest {
    pub agent_name: String,
    #[serde(default = "default_cwd")]
    pub cwd: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    /// Fire-once launch prompt (host-sessions): when `Some`, these are the
    /// **ephemeral exec** argv (identity + trailing interactive prompt).
    /// [`Self::args`] stays identity-only and is what lands on
    /// `DaemonPtySession.args` / `args_json` / recovery. `#[serde(skip)]` —
    /// never off the wire. `None` ⇒ exec uses `args` (every non-host-session
    /// caller).
    #[serde(skip)]
    pub exec_args: Option<Vec<String>>,
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
    /// Phase B: caller-supplied initial label. Sent to the
    /// first WS subscriber as `LabelInitial`. Empty/absent ⇒
    /// no seed; `Pty` source means PTY title events fill it.
    #[serde(default)]
    pub label: Option<String>,
    /// Phase B: lock the label so future PTY title events
    /// (e.g. claude --resume emitting "Claude Code") cannot
    /// overwrite it. Common cases: canonical workspace+agent
    /// session, heartbeat fire sessions, restored chat-history
    /// tabs whose label is the session-derived friendly name.
    #[serde(default)]
    pub label_locked: Option<bool>,
    /// Opt-in request to sandbox this session. `true` on a daemon that can't
    /// run a sandbox ([`can_sandbox`] false) is refused with 409 and nothing
    /// is spawned (0.46.17; before, it ran unsandboxed). `false` asks for the
    /// plain spawn and echoes `"sandbox":"passthrough"`. Absent ⇒ default
    /// path (response unchanged, no `sandbox` field).
    #[serde(default)]
    pub sandbox: Option<bool>,
    /// P3b: a daemon-provisioned EPHEMERAL workspace dir to remove on
    /// ChildExit (the `/v1/sandboxes` per-session cwd). `#[serde(skip)]` so it
    /// NEVER arrives off the wire — a caller can NEVER ask the daemon to delete
    /// an arbitrary path. `None` for every v2 caller (no teardown); `Some` only
    /// when the P3b policy-resolver provisioned a throwaway dir for an API
    /// session, in which case the child-exit observer removes it.
    #[serde(skip)]
    pub ephemeral_cwd: Option<PathBuf>,
    /// P4-H4: the `/v1/sandboxes` principal whose concurrent-cell quota slot
    /// this session HOLDS. `#[serde(skip)]` so it NEVER arrives off the wire (a
    /// caller can't spoof another principal's quota key). `None` for EVERY
    /// non-API caller (normal v2/spawn + cockpit) → no acquire, no release, exact
    /// default-OFF parity. `Some(<display_id>)` only when the P4-H4 spawn door
    /// already `try_acquire`d a slot; the child-exit observer `release`s it on
    /// teardown (the single authoritative point that fires on clean exit AND on
    /// crash/OOM/kill-9, so the counter can never leak).
    #[serde(skip)]
    pub principal_key: Option<String>,
    /// Quota workspace path when the slot was acquired with a per-workspace
    /// ceiling (host-sessions). `#[serde(skip)]`. Paired with `principal_key`
    /// on ChildExit release so workspace counts never leak.
    #[serde(skip)]
    pub quota_workspace: Option<String>,
    /// Sandbox v2 — the WORKSPACE-SCOPED **MIRROR** mount spec produced by the
    /// policy-resolver ([`crate::v1_sandboxes::policy::resolve_workspace_session`]).
    /// `#[serde(skip)]` so it NEVER arrives off the wire (a caller can never
    /// hand the daemon arbitrary host mount paths). `None` for EVERY v2/cockpit
    /// + ephemeral `/v1/sandboxes` caller → default-OFF parity. When `Some`, the
    /// spawn door chowns the RW sandbox-home + `/work` dirs to the per-session
    /// cell uid (P4-H6) and threads the spec into [`DaemonPtyConfig`] → the worker.
    #[serde(skip)]
    pub overlay: Option<WorkspaceMountSpec>,
    /// Sandbox v2 — a HOST-DECIDED session id the spawn MUST use instead of
    /// minting a fresh one. `#[serde(skip)]` (never off the wire). This is what
    /// makes the returned/addressable `sessionId` EQUAL the key of the persistent
    /// overlay layer (`~/.k2/sandbox-overlays/<ws>/<sid>/`), so a later
    /// resume can re-find the same layer. `None` for every other caller → the
    /// historical `SessionId::new()` mint (byte-identical). Only the
    /// workspace-scoped door sets it (to the id it provisioned the layer under).
    #[serde(skip)]
    pub forced_session_id: Option<SessionId>,
    /// Home M4: a view-only remote room ATTACHES to a live session and never
    /// spawns, evicts, recovers or resizes one. `true` => a live session for
    /// `agent_name` is returned as-is (`reused: true`, its current size);
    /// anything else is `404 {"error":"session_not_live"}`. Absent / false =>
    /// the find-or-spawn path, byte-identical.
    #[serde(default)]
    pub attach_only: bool,
    /// 0.47.5 (`crate::client_label`): reuse a live session only. With
    /// nothing live under `agent_name` running the requested program the
    /// answer is `404 session_not_live`, and nothing is spawned, stopped or
    /// recovered; a live one is reused as the find-or-spawn path reuses it
    /// (fit, label, folder trust, the Member check). `#[serde(skip)]`.
    #[serde(skip)]
    pub reuse_only: bool,
    /// R8 (prd-env-to-vault-v1): the part of `env` an Owner or Admin set
    /// (the owner-token `/cli/sessions/v2/spawn` body, an agent preset's
    /// env). A `k2v://` reference resolves as the owner's choice only when
    /// the same key holds the same reference here; any other reference (a
    /// `/v1` caller's prompt, say) needs the secret to be the session's own
    /// or granted to it. `#[serde(skip)]`: never off the wire. Empty for
    /// every host-curated door (`/v1/sandboxes`).
    #[serde(skip)]
    pub owner_env: HashMap<String, String>,
    /// Who sent `env`, when a person's client did: `owner` or
    /// `login:<name>` ([`crate::secret_env_gate::start`]). `#[serde(skip)]`.
    #[serde(skip)]
    pub opener: Option<String>,
    /// Review fix 2: every non-owner value in `env` is data, never a
    /// `k2v://` reference (a `/v1` caller's prompt, host-curated `/v1`
    /// env). `#[serde(skip)]`; set by the `/v1` doors only.
    #[serde(skip)]
    pub env_refs_are_data: bool,
    /// Review fix 10: `v1:<principal>` when an external `/v1` caller
    /// drives this cell; its vault deliveries are audited under that
    /// label too. `#[serde(skip)]`; set by the `/v1` doors only.
    #[serde(skip)]
    pub audit_via: Option<String>,
    /// 0.46.18: a person's K2 client asked for this spawn (the
    /// `/cli/sessions/v2/spawn` route with the owner token or a Connect
    /// login, [`handle_v2_spawn_person`]). Only such a spawn can be a
    /// person's own shell tab ([`crate::session_origin`]); every in-daemon
    /// caller of this door (`k2 terminal spawn --sandbox`, `/v1`) leaves it
    /// false, so its session is an agent's. `#[serde(skip)]`: never off the
    /// wire.
    #[serde(skip)]
    pub opened_by_person: bool,
    /// 0.46.20: that person is a Member login. A Member never opens a new
    /// shell tab ([`SHELL_TAB_NEEDS_ADMIN`]): a shell tab is the daemon's OS
    /// user. Their LLM tabs and their existing shell tabs (reattach, adopt)
    /// are unchanged. `#[serde(skip)]`: never off the wire.
    #[serde(skip)]
    pub opened_by_member: bool,
    /// 0.46.20: the Member's username when `opened_by_member` (`""` when
    /// the door couldn't name it: fail closed). A Member reattaches or
    /// replaces only a session it may use and owns ([`member_live_check`]).
    /// `#[serde(skip)]`: never off the wire.
    #[serde(skip)]
    pub member_login: Option<String>,
}

/// A Member login asked for a new plain shell tab (0.46.20).
pub const SHELL_TAB_NEEDS_ADMIN: &str = "shell_tab_needs_admin";

/// The words of [`SHELL_TAB_NEEDS_ADMIN`]: what to do instead.
pub const SHELL_TAB_NEEDS_ADMIN_WORDS: &str = "opening a shell tab, or typing into a session you didn't open, needs an Admin or Owner login on this \
     server (a shell runs as the server's own user). Ask an Admin or the owner to do it for you, or to raise your role. Your Chat \
     and LLM tabs work as before.";

fn shell_tab_needs_admin_body() -> String {
    serde_json::json!({ "error": SHELL_TAB_NEEDS_ADMIN_WORDS, "code": SHELL_TAB_NEEDS_ADMIN }).to_string()
}

/// The Member check on a live session under the requested key, before
/// v2 spawn reattaches it or stops it to start another: a Member may
/// reattach only a session it may use (its own, or an agent session), and
/// replace (stop) one only to start a program it may start (`requested`,
/// an agent CLI: an agent tab after a harness switch respawns). `None`:
/// not a Member, nothing live, or allowed.
pub(crate) fn member_live_check(
    req: &SpawnRequest,
    existing: &DaemonPtySession,
    alive: bool,
    matches: bool,
    requested: Option<&str>,
) -> Option<HandlerResult> {
    let user = req.member_login.as_deref().filter(|_| req.opened_by_member)?;
    if !alive {
        return None;
    }
    let may_use = crate::session_origin::member_may_type(user, &existing.session_id, existing.program.as_deref());
    let may_replace = matches || crate::session_origin::member_may_start(requested, false);
    if may_use && may_replace {
        return None;
    }
    log_debug!("[v2-spawn] refused agent={}: a Member names a live session it may not use", req.agent_name);
    Some(shell_tab_needs_admin())
}

/// The refusal a Member gets for a new shell (any session door) or for
/// typing into a session it didn't open.
pub(crate) fn shell_tab_needs_admin() -> HandlerResult {
    HandlerResult { status: "403 Forbidden", body: shell_tab_needs_admin_body() }
}

/// [`shell_tab_needs_admin`] for the routes that answer a `CliResponse`.
pub(crate) fn shell_tab_needs_admin_response() -> crate::cli_response::CliResponse {
    crate::cli_response::CliResponse { status: "403 Forbidden", content_type: "application/json", body: shell_tab_needs_admin_body() }
}

/// Default session cwd when the client omits one.
/// Prefer the real home dir; never fall back to Unix-only `/tmp` on
/// Windows (that path does not exist and breaks spawn).
fn default_cwd() -> String {
    if let Some(home) = k2_core::paths::home_dir() {
        return home.to_string_lossy().into_owned();
    }
    if let Ok(up) = std::env::var("USERPROFILE") {
        if !up.is_empty() {
            return up;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return home;
        }
    }
    std::env::temp_dir().to_string_lossy().into_owned()
}
fn default_cols() -> u16 {
    80
}
fn default_rows() -> u16 {
    24
}

/// P4-H6: `chown(path, uid, uid)` — set BOTH owner and group to the per-session
/// uid, mode untouched. The worker drops to `uid:uid` (per-session uid == gid),
/// so the ephemeral workspace must be owned `uid:uid` for the priv-dropped VMM
/// to mount + write it. Mirrors `cell_uds::set_cell_socket_owner`'s libc call but
/// also sets the group (the socket leaves the group as `-1`; here we want the
/// per-session gid so a future per-cell group bit can't leak access to another
/// cell). Only ever called on a daemon-MINTED ephemeral path, never a caller one.
/// A link there has its own owner changed, never its target.
#[cfg(unix)]
fn chown_path_to_uid(path: &std::path::Path, uid: u32) -> std::io::Result<()> {
    crate::nofollow_chown::chown_entry(path, uid, uid)
}

/// SLICE 4 (resume/fork): re-own an EXISTING per-session layer to the cell uid,
/// so files written under a PRIOR session's uid (the restored `<id>.jsonl`,
/// memory, /work) become readable+writable by this respawn's cell. The walk
/// never follows a link (see `nofollow_chown`): a link the previous cell left in
/// the tree has its own owner changed, and its target is untouched.
#[cfg(unix)]
fn chown_tree_to_uid(path: &std::path::Path, uid: u32) -> std::io::Result<()> {
    crate::nofollow_chown::chown_tree_to(path, uid, uid)
}

/// Whether THIS daemon can deliver a real microVM-isolated cell: a Linux build
/// compiled with `sandbox-microvm` AND with `K2_SANDBOX` enabled at runtime —
/// the EXACT condition under which [`resolve_sandbox`] resolves `Microvm` (this
/// is the single source of truth; both consult the same compile-gate + runtime
/// flag, so they can never diverge). Surfaced so the PUBLIC `/v1/sandboxes`
/// route can REFUSE (409) rather than silently degrade to an unsandboxed
/// passthrough cell. On macOS / any feature-off build → `false` (always 409).
pub fn can_sandbox() -> bool {
    #[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
    {
        return k2_sandbox_enabled();
    }
    #[cfg(not(all(target_os = "linux", feature = "sandbox-microvm")))]
    {
        false
    }
}

/// Machine code on every "can't sandbox here" refusal.
pub const SANDBOX_UNAVAILABLE_CODE: &str = "sandbox_unavailable";

/// The one line a refused sandbox request answers with. `ask` names how the
/// caller asked (`--sandbox` for the CLI, `"sandbox": true` for a route body).
pub fn sandbox_unavailable_line(ask: &str) -> String {
    format!("this computer can't run a sandboxed session. Run it without {ask}, knowing it runs as you.")
}

/// 409 JSON body for a sandbox request this daemon can't honour. Nothing may
/// have been spawned or provisioned when a caller returns this.
pub fn sandbox_unavailable_body(ask: &str) -> String {
    serde_json::json!({ "error": sandbox_unavailable_line(ask), "code": SANDBOX_UNAVAILABLE_CODE }).to_string()
}

/// 0.38.5 restart-recovery, extracted from `spawn_session` (Slice 3b) so the
/// command/args resolution is unit-testable without a real PTY spawn.
///
/// When a spawn request arrives with NO command (the v2 default for terminal
/// items) after a daemon restart, substitute the persisted launch so we re-run
/// e.g. `claude --resume <id>` instead of dropping the user into a bare shell:
///
/// - **API host-sessions** (`api-*`) never recover here (0.40.105).
/// - **Canonical chat** (`agent_name == project_id`) stays dead until a
///   need — empty-command leftover argv must not revive it.
/// - **Extra GUI tabs** (`tab-*`) recover on visit when the tab-session
///   row is a known harness + provider session id. Missing / shell /
///   empty / unknown command / no session id still mint a shell so
///   Cmd+T stays a login shell. Visit is the need; do not mass-revive
///   leftover `tab-*` at boot.
/// - Other leftover tab-rows (non-canonical, non-tab, non-api keys)
///   still replay saved command + splice the session id via the
///   ProviderResume adapter when one exists.
///
/// Returns `None` for an unregistered cwd or when nothing is recoverable
/// (spawn falls through to a bare shell, as before).
pub(crate) fn recovered_launch(agent_name: &str, cwd: &str) -> Option<(String, Vec<String>)> {
    recovered_launch_ex(agent_name, cwd).map(|r| (r.command, r.args))
}

/// [`recovered_launch`] plus an optional fire-once first turn (k2 sidecar:
/// a codex / hermes sidecar whose conversation id was never discovered
/// comes back as a fresh session of its harness that re-reads BRIEF.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecoveredLaunch {
    pub command: String,
    pub args: Vec<String>,
    pub launch_prompt: Option<String>,
}

pub(crate) fn recovered_launch_ex(agent_name: &str, cwd: &str) -> Option<RecoveredLaunch> {
    use k2_core::workspace::provider_resume::provider_resume_for_command;
    use k2_core::workspace_session_handles::{
        is_api_agent_name, is_harness_command, is_tab_agent_name,
    };

    // API host-sessions are dead-resumed only via POST /v1 host-sessions
    // (capped). GUI restart-recovery must not relaunch every leftover
    // from_api row after a reboot (Scout interview tabs, 2026-08-21).
    if is_api_agent_name(agent_name) {
        return None;
    }

    // Scoped lock: the resolver below takes its own DB lock, so every
    // read happens in this block and the lock is dropped before it runs.
    let (project_id, tab_pg, tab_cmd, tab_args_json, tab_session_id, cli_sidecar) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let project_id = k2_core::workspace::agent_identity::resolve_project_id(&conn, cwd)?;
        let tab_row = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(
            &conn,
            &project_id,
            agent_name,
        )
        .ok()
        .flatten();
        // k2 sidecar: CLI-made sidecars carry `created_by` (migration 0132).
        let cli_sidecar = tab_row
            .as_ref()
            .and_then(|r| k2_core::sidecar::meta(&conn, &project_id, &r.pane_group_id))
            .is_some_and(|m| m.created_by.is_some());
        (
            project_id,
            tab_row.as_ref().map(|r| r.pane_group_id.clone()),
            tab_row.as_ref().and_then(|r| r.command.clone()),
            tab_row.as_ref().and_then(|r| r.args_json.clone()),
            tab_row.as_ref().and_then(|r| r.session_id.clone()),
            cli_sidecar,
        )
    };
    // Canonical chat stays dead until a need (deliver_live / heartbeat
    // / activate / ensure-canonical). Empty-command leftover argv must
    // not revive it on GUI restart-recovery.
    if agent_name == project_id {
        log_debug!(
            "[v2-spawn] restart-recovery: skip canonical chat project={project_id} (dead until need)"
        );
        return None;
    }

    // Extra `tab-*` visit: only splice resume when the row is a known
    // harness with a provider session id. Cmd+T (no row / shell /
    // unknown / empty session id) still falls through to a login shell.
    let sid = tab_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if is_tab_agent_name(agent_name) {
        if !is_harness_command(tab_cmd.as_deref()) {
            return None;
        }
        if sid.is_none() {
            // k2 sidecar: a CLI sidecar of a harness that mints its own
            // id (codex / hermes / agy) may still be waiting for it.
            // It comes back as its own harness (discovered and resumed,
            // or fresh and re-reading BRIEF.md) — never as a shell. App
            // tabs with no id keep today's rule (a login shell).
            let (Some(pg), Some(cmd)) = (tab_pg.as_deref(), tab_cmd.as_deref()) else {
                return None;
            };
            let saved: Vec<String> = tab_args_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            let plan = crate::sidecar_routes::relaunch_plan(&project_id, pg, cwd, cmd, &saved, None)?;
            log_debug!(
                "[v2-spawn] restart-recovery: sidecar without conversation id agent={} command={} args={:?} prompt={}",
                agent_name,
                cmd,
                plan.args,
                plan.launch_prompt.is_some()
            );
            return Some(RecoveredLaunch {
                command: cmd.to_string(),
                args: plan.args,
                launch_prompt: plan.launch_prompt,
            });
        }
    }

    // Tab-row path for leftover non-canonical, non-api keys (named
    // sidecars, and `tab-*` that passed the harness+session-id gate).
    // Replay the saved command; the session id is spliced in the
    // command's own grammar by the ONE shared helper
    // (`k2_core::sidecar::resume_argv`, SC48) — it drops a stored
    // `--session-id` premint and resumes instead.
    if let Some(saved_cmd) = tab_cmd {
        let mut saved_args: Vec<String> = tab_args_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| vec!["--dangerously-skip-permissions".to_string()]);
        if let Some(sid) = sid {
            match provider_resume_for_command(&saved_cmd) {
                Some(_) => {
                    // A CLI sidecar checks the harness's disk (a sidecar
                    // stopped before its first turn re-mints its id); app
                    // tabs keep the always-resume contract.
                    saved_args = k2_core::sidecar::resume_argv_with(
                        &saved_cmd,
                        &saved_args,
                        sid,
                        cwd,
                        cli_sidecar,
                    );
                }
                None => {
                    log_debug!(
                        "[v2-spawn] restart-recovery: command {:?} maps to no resume adapter; \
                         replaying saved args without a resume splice",
                        saved_cmd
                    );
                }
            }
        }
        log_debug!(
            "[v2-spawn] restart-recovery: project={} agent={} resume_source=workspace_tab_sessions replayed command={} args={:?}",
            project_id,
            agent_name,
            saved_cmd,
            saved_args
        );
        return Some(RecoveredLaunch {
            command: saved_cmd,
            args: saved_args,
            launch_prompt: None,
        });
    }
    None
}

/// 0.38.8 — Cmd+T session continuity, Slice-3b generalized. When the spawn
/// command maps to a PREMINT-capable provider (claude + grok — the adapter
/// table's premint column) and argv carries NO session identity in that
/// provider's grammar, mint a fresh UUID and inject the provider's premint
/// flag (`--session-id <uuid>`) so the agent persists its conversation to a
/// known-id record. The `v2_session_map::register` hook reads the injected
/// flag and stamps `workspace_tab_sessions.session_id`, which makes
/// restart-recovery splice a resume on the next daemon restart. Self-minting
/// providers (pi/codex/gemini/cursor) and unknown commands are untouched —
/// no invented flags.
///
/// Command gating is basename-aware via the adapter lookup (a
/// path-qualified `~/bin/claude` premints too; the pre-3b literal
/// `== "claude"` compare missed it).
pub(crate) fn autoinject_premint_session_id(
    command: Option<&str>,
    args: &mut Vec<String>,
    agent_name: &str,
    cwd: &str,
) {
    let Some(adapter) =
        command.and_then(k2_core::workspace::provider_resume::provider_resume_for_command)
    else {
        return;
    };
    let Some(flag) = adapter.premint_flag() else {
        return;
    };
    if adapter.argv_carries_session_identity(args) {
        return;
    }
    // Grok-specific identity spellings the shared check doesn't cover:
    // `-s` (short premint), `-c/--continue` (resume-most-recent),
    // `--fork-session` — all already decide the session, so injecting a
    // premint would conflict (study §CLI grammar). Claude's token set is
    // unchanged (byte-identical gate: --session-id / --resume / -r).
    if adapter.provider == "grok"
        && args
            .iter()
            .any(|a| a == "-s" || a == "-c" || a == "--continue" || a == "--fork-session")
    {
        return;
    }
    let new_sid = uuid::Uuid::new_v4().to_string();
    log_debug!(
        "[v2-spawn] auto-injected {}={} for agent={} cwd={}",
        flag,
        new_sid,
        agent_name,
        cwd
    );
    args.push(flag.to_string());
    args.push(new_sid);
}

/// Provider conversation uuid from post-inject argv (`--session-id` /
/// `--resume` / provider grammar). Never the Kessel PTY id.
/// A `tab-*` Codex launch whose argv resumes one of Codex's own
/// subagents' ids (a tab a follower before 0.47.6 moved onto one) resumes
/// the conversation at the top of it instead (`codex_subagent::root_of_id`). Call it only for a real
/// launch, after the live-session reuse and before the duplicate check.
/// Returns that conversation when the argv changed.
pub(crate) fn resume_codex_root(agent_name: &str, cwd: &str, command: Option<&str>, args: &mut [String]) -> Option<String> {
    if !k2_core::workspace_session_handles::is_tab_agent_name(agent_name) {
        return None;
    }
    let cmd = command?;
    if k2_core::workspace::provider_resume::provider_resume_for_command(cmd)?.provider != "codex" {
        return None;
    }
    let id = conversation_id_from_args(Some(cmd), args)?;
    let at = args.windows(2).position(|w| w[0] == "resume" && w[1].trim() == id)? + 1;
    let root = k2_core::codex_subagent::root_of_id(&id, cwd)?;
    log_debug!("[v2-spawn] {agent_name}: {id} is a Codex subagent's; resuming {}, the conversation that started it", root.id);
    args[at] = root.id.clone();
    Some(root.id)
}

pub(crate) fn conversation_id_from_args(command: Option<&str>, args: &[String]) -> Option<String> {
    k2_core::workspace::provider_resume::session_id_from_spawn_argv(command.unwrap_or(""), args)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Premint / resume uuid for a live cell: argv first, then the tab /
/// pinned SSOT row. Never the PTY `session_id`.
pub(crate) fn conversation_id_for_agent(
    agent_name: &str,
    cwd: &str,
    command: Option<&str>,
    args: &[String],
) -> Option<String> {
    if let Some(id) = conversation_id_from_args(command, args) {
        return Some(id);
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let project_id = k2_core::workspace::agent_identity::resolve_project_id(&conn, cwd)?;
    if is_uuid_shape(agent_name) && agent_name == project_id {
        if let Ok(Some(row)) = k2_core::db::schema::WorkspaceSession::get(&conn, &project_id) {
            if let Some(sid) = row.session_id.filter(|s| !s.trim().is_empty()) {
                return Some(sid);
            }
        }
    }
    if let Ok(Some(tab)) =
        k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &project_id, agent_name)
    {
        if let Some(sid) = tab
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(sid.to_string());
        }
    }
    None
}

/// The sentence a refused duplicate of the pinned Chat shows in its pane.
pub(crate) const CONVERSATION_IS_CANONICAL_MESSAGE: &str =
    "This is the agent's own conversation, so open it from the agent's Chat tab instead of a new tab.";
/// The sentence when another (non-canonical) live tab already resumes it.
pub(crate) const CONVERSATION_ALREADY_OPEN_MESSAGE: &str =
    "This conversation is already running in another tab, so switch to that tab instead of opening a second copy.";

/// 409 `conversation_is_canonical` when a non-canonical spawn would resume
/// `conversation_id` while the workspace's pinned Chat owns it
/// (`workspace_sessions.session_id`) or another live session already
/// resumes it. `None` lets the spawn proceed. The question is the one
/// shared seam every door asks (`conversation_owner`, WS-O13).
fn conversation_owned_refusal(
    agent_name: &str,
    project_id: Option<&str>,
    conversation_id: Option<&str>,
) -> Option<HandlerResult> {
    let refused = crate::conversation_owner::duplicate_refusal(agent_name, project_id, conversation_id)?;
    let id = refused.conversation_id;
    let message = if refused.canonical_owns {
        CONVERSATION_IS_CANONICAL_MESSAGE
    } else {
        CONVERSATION_ALREADY_OPEN_MESSAGE
    };
    Some(HandlerResult {
        status: "409 Conflict",
        body: serde_json::json!({
            "error": "conversation_is_canonical",
            "message": message,
            "agent_name": agent_name,
            "conversationId": id,
        })
        .to_string(),
    })
}

fn put_conversation_id(out: &mut serde_json::Value, conversation_id: Option<String>) {
    if let Some(id) = conversation_id {
        out["conversationId"] = serde_json::Value::String(id);
    }
}

/// Handler for `POST /cli/sessions/v2/spawn` — parse the wire body then defer to
/// [`spawn_session`]. Thin wrapper: ALL spawn plumbing lives in `spawn_session`
/// so `/v1/sandboxes` reuses it verbatim with a host-trusted request, and the v2
/// path stays behavior-identical (parse error → the same 400 as before).
///
/// The body's env is NOT treated as owner-set here (R8): a `k2v://`
/// reference in it resolves only for a secret the session may have. The
/// route calls [`handle_v2_spawn_as`] with the caller's role.
pub fn handle_v2_spawn(body: &[u8]) -> HandlerResult {
    handle_v2_spawn_as(body, false)
}

/// [`handle_v2_spawn`] for a caller whose role is known: `owner_set_env` is
/// true only for the owner token or an Owner/Admin login (R8,
/// prd-env-to-vault-v1). A Member login may spawn, but a reference in its
/// env never resolves as the owner's choice.
pub fn handle_v2_spawn_as(body: &[u8], owner_set_env: bool) -> HandlerResult {
    spawn_from_body(body, owner_set_env, false, None, None)
}

/// The `/cli/sessions/v2/spawn` route: [`handle_v2_spawn_as`] for a
/// person's K2 client (the owner token or a Connect login), so a plain
/// shell tab it opens is that person's shell tab ([`crate::session_origin`]).
/// `admin_or_owner`: the owner token or an Owner or Admin login; anyone
/// else (a Member) opens no new shell tab ([`shell_tab_needs_admin`]).
pub fn handle_v2_spawn_person(body: &[u8], owner_set_env: bool, admin_or_owner: bool) -> HandlerResult {
    handle_v2_spawn_login(body, owner_set_env, (!admin_or_owner).then(String::new))
}

/// [`handle_v2_spawn_person`] naming the Member: `member_login` is the
/// username of a login below Admin (`None`: the owner token or an Owner or
/// Admin login).
pub fn handle_v2_spawn_login(body: &[u8], owner_set_env: bool, member_login: Option<String>) -> HandlerResult {
    spawn_from_body(body, owner_set_env, true, member_login, None)
}

/// [`handle_v2_spawn_login`] naming who opened it (`owner` or
/// `login:<user>`, [`crate::session_origin::opener_of`]): a client label's
/// sidecar records it as its `createdBy`.
pub fn handle_v2_spawn_opened(body: &[u8], owner_set_env: bool, member_login: Option<String>, opener: Option<String>) -> HandlerResult {
    spawn_from_body(body, owner_set_env, true, member_login, opener)
}

fn spawn_from_body(
    body: &[u8],
    owner_set_env: bool,
    opened_by_person: bool,
    member_login: Option<String>,
    opener: Option<String>,
) -> HandlerResult {
    let parse = || -> Result<SpawnRequest, HandlerResult> {
        let mut req: SpawnRequest = serde_json::from_slice(body).map_err(|e| HandlerResult {
            status: "400 Bad Request",
            body: format!(r#"{{"error":"parse v2 SpawnRequest: {}"}}"#, e.to_string().replace('"', "'")),
        })?;
        if owner_set_env {
            req.owner_env = req.env.clone().unwrap_or_default();
        }
        req.opener = opener.clone();
        req.opened_by_person = opened_by_person;
        req.opened_by_member = opened_by_person && member_login.is_some();
        req.member_login = if opened_by_person { member_login.clone() } else { None };
        Ok(req)
    };
    let req = match parse() {
        Ok(r) => r,
        Err(e) => return e,
    };
    if opened_by_person && !(req.sandbox == Some(true) && !can_sandbox()) {
        if let Some(project_id) = project_id_for_cwd(&req.cwd) {
            if crate::client_label::is_client_label(&req.agent_name, &project_id) {
                let created_by = opener.clone().unwrap_or_else(|| "owner".to_string());
                let fresh = || parse().unwrap_or_else(|_| unreachable!("the same body parsed once already"));
                if let Some(out) = spawn_plain_label(&project_id, &created_by, &fresh) {
                    return out;
                }
            }
        }
    }
    spawn_session(req)
}

/// A client label (`crate::client_label`) spawn: the label's live session
/// when it runs the requested CLI (or none was named), else a new sidecar
/// under a fresh `tab-<pane group>` key. `make_req` parses the request
/// again for each step. `None`: today's path (an `attach_only` with no live
/// session under the label, or a command that is no agent CLI: a shell
/// keeps its plain key).
fn spawn_plain_label(project_id: &str, created_by: &str, make_req: &dyn Fn() -> SpawnRequest) -> Option<HandlerResult> {
    let first = make_req();
    let label = first.agent_name.clone();
    let attach_only = first.attach_only;
    let requested = first.command.clone().filter(|c| !c.trim().is_empty());
    drop(first);
    let _label_guard = crate::client_label::lock(project_id, &label);
    if let Some((key, live)) = crate::client_label::live_key(project_id, &label) {
        if requested.is_none() || live_program_matches(live.program.as_deref(), requested.as_deref()) {
            let mut req = make_req();
            req.agent_name = key.clone();
            // Reuse only: if it ended since `live_key`, nothing comes back
            // under the old key; a new sidecar is made below.
            req.reuse_only = !req.attach_only;
            let out = spawn_session(req);
            if !is_session_not_live(&out) {
                return Some(label_answer(out, project_id, &label));
            }
            log_debug!("[v2-spawn] label={label}: {key} ended before it could be reused; a new sidecar");
            crate::client_label::forget_key(&key);
        } else {
            log_debug!(
                "[v2-spawn] label={label} maps to {key} running {:?}, not {:?}: a new sidecar (the running one is left alone)",
                live.program,
                requested
            );
        }
    }
    if attach_only {
        return None;
    }
    let command = requested.filter(|c| k2_core::workspace_session_handles::is_harness_command(Some(c.as_str())))?;
    let mut req = make_req();
    let pane_group_id = uuid::Uuid::new_v4().to_string();
    let key = format!("tab-{pane_group_id}");
    let cwd = req.cwd.clone();
    let discover = crate::sidecar_routes::label_discover(&command, req.args.as_deref().unwrap_or(&[]), &cwd);
    req.agent_name = key.clone();
    let out = {
        let _pending = crate::client_label::spawning(&key, &label);
        spawn_session(req)
    };
    if out.status != "200 OK" {
        return Some(out);
    }
    // A child that already ended has been unregistered: never map a dead key.
    if v2_session_map::lookup_by_agent_name(&key).is_some_and(|s| s.is_child_alive()) {
        crate::client_label::record(project_id, &label, &key);
    }
    let out = label_answer(out, project_id, &label);
    let address = serde_json::from_str::<serde_json::Value>(&out.body)
        .ok()
        .and_then(|v| v.get("address").and_then(|a| a.as_str()).map(str::to_string))
        .unwrap_or_default();
    if let Err(e) = crate::sidecar_routes::finish_label_sidecar(project_id, &cwd, &pane_group_id, &address, created_by, discover) {
        log_debug!("[v2-spawn] label={label} sidecar {key}: {e}");
    }
    log_debug!("[v2-spawn] label={label} project={project_id} → sidecar {key} address={address}");
    Some(out)
}

/// A client label's answer: the spawn's own body plus `address` (the
/// sidecar's Thread address, as `k5 whoami` names it) and `label`.
fn label_answer(out: HandlerResult, project_id: &str, label: &str) -> HandlerResult {
    if out.status != "200 OK" {
        return out;
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&out.body) else {
        return out;
    };
    let address = v
        .get("sessionId")
        .and_then(|s| s.as_str())
        .and_then(|sid| crate::cell_identity::sidecar_thread_addr(project_id, sid));
    v["address"] = address.map(serde_json::Value::String).unwrap_or(serde_json::Value::Null);
    v["label"] = serde_json::Value::String(label.to_string());
    HandlerResult { status: out.status, body: v.to_string() }
}

/// The PROVEN v2 spawn internals: find-or-spawn by `agent_name`, restart
/// recovery, #58 scoped token/UDS + B3a key-injection, the child-exit observer,
/// and microVM cgroup/dir teardown. Extracted UNCHANGED from `handle_v2_spawn`
/// (the only delta: it now takes an already-parsed [`SpawnRequest`] and honors
/// `ephemeral_cwd` teardown) so the existing v2 path is behavior-identical;
/// `/v1/sandboxes` calls it directly with a host-trusted request from the
/// policy-resolver.
pub fn spawn_session(req: SpawnRequest) -> HandlerResult {
    // Fail closed: a sandbox request this daemon can't honour spawns nothing,
    // attaches to nothing and provisions nothing (0.46.17).
    if req.sandbox == Some(true) && !can_sandbox() {
        log_debug!("[sandbox] refused agent={}: this build can't sandbox; nothing spawned", req.agent_name);
        return HandlerResult { status: "409 Conflict", body: sandbox_unavailable_body("\"sandbox\": true") };
    }
    if req.agent_name.is_empty() {
        return HandlerResult {
            status: "400 Bad Request",
            body: r#"{"error":"agent_name required"}"#.into(),
        };
    }
    // Not reentrant. Sidecar refresh holds this same lock across kill +
    // spawn and must call [`spawn_session_locked`], never this wrapper.
    let spawn_lock = canonical_spawn_lock(&req.agent_name);
    let _spawn_guard = spawn_lock.lock();
    spawn_session_locked(req)
}

/// Live child is owned by a different registered project than the request.
/// Either id missing (or a failed project load) is not a conflict — today's
/// reuse, including program-mismatch eviction, still applies. Ids come from
/// the same `projects_list()` rows and path-boundary longest prefix as
/// [`crate::session_events::cwd_matches_workspace`].
fn session_owned_elsewhere(live_cwd: &str, requested_cwd: &str) -> bool {
    let projects = match k2_core::projects_ops::projects_list() {
        Ok(rows) => rows,
        Err(e) => {
            log_debug!("[v2-spawn] projects_list failed ({e}); not refusing reuse");
            return false;
        }
    };
    let paths: Vec<String> = projects.iter().map(|p| p.path.clone()).collect();
    let live = crate::session_events::longest_registered_project_index(live_cwd, &paths);
    let requested = crate::session_events::longest_registered_project_index(requested_cwd, &paths);
    match (live, requested) {
        (Some(a), Some(b)) => projects[a].id != projects[b].id,
        _ => false,
    }
}

// ── Split-view V23: recently closed `tab-*` names ──────────────────────
//
// In memory only (never persisted). A user tab-close POSTs v2/close with
// `reason: "tab_close"`; a second window still holding that tab would
// otherwise re-mount it and an empty-command spawn would mint a fresh
// shell under the closed name. While the name is on this list (10 min),
// such a spawn gets 409 `tab_closed` and the renderer drops the pane.

/// How long a user-closed `tab-*` name refuses an empty-command spawn.
pub const CLOSED_TAB_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// Most closed names kept; the oldest is evicted past this.
pub const CLOSED_TAB_CAP: usize = 1024;

/// `agent_name` → when the user closed it. Clock is passed in so tests
/// can drive expiry without sleeping.
#[derive(Default)]
pub struct ClosedTabs {
    entries: HashMap<String, std::time::Instant>,
}

impl ClosedTabs {
    pub fn record(&mut self, agent_name: &str, now: std::time::Instant) {
        self.entries
            .retain(|_, at| now.saturating_duration_since(*at) < CLOSED_TAB_TTL);
        self.entries.insert(agent_name.to_string(), now);
        while self.entries.len() > CLOSED_TAB_CAP {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(name, _)| name.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    pub fn is_closed(&self, agent_name: &str, now: std::time::Instant) -> bool {
        self.entries
            .get(agent_name)
            .is_some_and(|at| now.saturating_duration_since(*at) < CLOSED_TAB_TTL)
    }

    pub fn clear(&mut self, agent_name: &str) {
        self.entries.remove(agent_name);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

static CLOSED_TABS: std::sync::LazyLock<parking_lot::Mutex<ClosedTabs>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(ClosedTabs::default()));

/// k2 sidecar SC41: `stop` puts the sidecar's `tab-*` name on the V23
/// closed list, so a stale window cannot respawn it as a shell.
pub(crate) fn record_closed_tab(agent_name: &str) {
    if agent_name.starts_with("tab-") {
        CLOSED_TABS.lock().record(agent_name, std::time::Instant::now());
    }
}

/// k2 sidecar: `new` on a stopped name brings the tab back on purpose.
pub(crate) fn clear_closed_tab(agent_name: &str) {
    CLOSED_TABS.lock().clear(agent_name);
}

/// The V23 refusal rule, pure: a `tab-*` name, an empty requested command,
/// no live child, and a live entry on the closed list.
pub fn closed_tab_refuses(
    closed: &ClosedTabs,
    agent_name: &str,
    requested_command: Option<&str>,
    live_child: bool,
    now: std::time::Instant,
) -> bool {
    agent_name.starts_with("tab-")
        && requested_command.is_none_or(|c| c.trim().is_empty())
        && !live_child
        && closed.is_closed(agent_name, now)
}

/// Spawn-side V23 gate. Returns the 409 to send, or `None` to proceed. A
/// spawn that carries a command clears the name's entry.
fn closed_tab_gate(req: &SpawnRequest) -> Option<HandlerResult> {
    if !req.agent_name.starts_with("tab-") {
        return None;
    }
    let requested = req.command.as_deref();
    if requested.is_some_and(|c| !c.trim().is_empty()) {
        CLOSED_TABS.lock().clear(&req.agent_name);
        return None;
    }
    let live_child = v2_session_map::lookup_by_agent_name(&req.agent_name)
        .is_some_and(|s| s.is_child_alive());
    let refused = closed_tab_refuses(
        &CLOSED_TABS.lock(),
        &req.agent_name,
        requested,
        live_child,
        std::time::Instant::now(),
    );
    if !refused {
        return None;
    }
    log_debug!(
        "[v2-spawn] refusing empty-command spawn agent={} — tab_closed",
        req.agent_name
    );
    Some(HandlerResult {
        status: "409 Conflict",
        body: serde_json::json!({
            "error": "tab_closed",
            "agent_name": req.agent_name,
        })
        .to_string(),
    })
}

/// `404 session_not_live`: nothing live under `agent_name` (attach-only and
/// reuse-only requests).
fn session_not_live(agent_name: &str) -> HandlerResult {
    HandlerResult {
        status: "404 Not Found",
        body: serde_json::json!({ "error": "session_not_live", "agent_name": agent_name }).to_string(),
    }
}

fn is_session_not_live(out: &HandlerResult) -> bool {
    out.status == "404 Not Found"
        && serde_json::from_str::<serde_json::Value>(&out.body).is_ok_and(|v| v["error"] == "session_not_live")
}

/// Body of [`spawn_session`]. Caller MUST already hold
/// [`canonical_spawn_lock`] for `req.agent_name`.
/// Home M4 — attach-only: hand back a live session for `agent_name`
/// without touching it (no spawn, no eviction, no recovery, no resize).
fn attach_only_session(req: &SpawnRequest) -> HandlerResult {
    let not_live = || session_not_live(&req.agent_name);
    let Some(existing) = v2_session_map::lookup_by_agent_name(&req.agent_name) else {
        return not_live();
    };
    if !existing.is_child_alive() {
        return not_live();
    }
    // 0.46.20: a login below Admin attaches only to a session it may type
    // into, as the find-or-spawn path checks ([`member_live_check`]).
    if let Some(user) = req.member_login.as_deref().filter(|_| req.opened_by_member) {
        if !crate::session_origin::member_may_type(user, &existing.session_id, existing.program.as_deref()) {
            return shell_tab_needs_admin();
        }
    }
    let live_cwd = existing
        .cwd
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if session_owned_elsewhere(&live_cwd, &req.cwd) {
        return HandlerResult {
            status: "409 Conflict",
            body: r#"{"error":"session_owned_elsewhere"}"#.to_string(),
        };
    }
    let (cols, rows) = current_dims(&existing);
    let mut out = serde_json::json!({
        "sessionId": existing.session_id.to_string(),
        "agentName": req.agent_name,
        "cols": cols,
        "rows": rows,
        "reused": true,
        "attachOnly": true,
    });
    put_conversation_id(
        &mut out,
        conversation_id_for_agent(
            &req.agent_name,
            &req.cwd,
            existing.program.as_deref(),
            &existing.args,
        ),
    );
    HandlerResult {
        status: "200 OK",
        body: out.to_string(),
    }
}

fn spawn_session_locked(req: SpawnRequest) -> HandlerResult {
    let __t_total = std::time::Instant::now();
    let mut steps = crate::spawn_steps::SpawnSteps::start();

    // `attach_only_supported` is false only under the debug-build harness
    // hook that simulates a released daemon (which ignores the field).
    if req.attach_only && crate::boot_status::attach_only_supported() {
        return attach_only_session(&req);
    }

    // 0.47.1: a `k2 terminal spawn` key runs once. Any later door may only
    // attach to its live process (`terminal_spawn_once`).
    let run_once = crate::terminal_spawn_once::gate(&req.agent_name);
    if run_once == crate::terminal_spawn_once::Gate::AlreadyRan {
        return crate::terminal_spawn_once::already_ran(&req.agent_name);
    }

    // Canonical chat key = bare project_id. Empty-command attach on that
    // key is a NEED (R5/R16), not leftover-argv recovery. `tab-*` visits
    // recover via `recovered_launch` only when the tab-session row is a
    // harness + provider session id; api-* and `{pid}:hb:{name}` stay
    // on their own lanes (R22).
    // Split-view V23: a user-closed `tab-*` does not come back through an
    // empty-command spawn (checked before `recovered_launch`).
    if let Some(refused) = closed_tab_gate(&req) {
        return refused;
    }

    let project_id = project_id_for_cwd(&req.cwd);
    let is_canonical = project_id.as_deref() == Some(req.agent_name.as_str());

    // 0.38.5 — restart-recovery: if the daemon was just restarted (app
    // update / launchctl kickstart / crash) the in-memory
    // v2_session_map is empty but `workspace_tab_sessions` still has
    // the prior spawn's command + args + (claude) session_id. When
    // the renderer's spawn request lands with empty command (which
    // v2 schema makes the default for terminal items), substitute
    // the persisted values so we re-run e.g. `claude --resume <id>`
    // instead of dropping the user into a bare shell. Renderer-side
    // command takes precedence on first spawn; only the empty case
    // consults the table. See `0045_workspace_tab_sessions.sql`.
    //
    // R16: `recovered_launch` still returns None for canonical (do not
    // mass-revive leftover tab-row argv). After that skip, this POST is
    // a need: resolve the same resume args ensure-pinned-chat uses.
    let mut command = req.command.clone();
    // Identity-only args (durable). Exec may use a fire-once superset
    // via `req.exec_args` (host-session launch-param prompt).
    let mut args = req.args.clone().unwrap_or_default();
    let mut canonical_resolved: Option<ResumeChatArgs> = None;
    // k2 sidecar: fire-once first turn for a fresh restart (never durable).
    let mut recovered_prompt: Option<String> = None;
    // Run-once attach: the live process's own program (never the client's
    // command, never the saved row's), so the reuse below never evicts it.
    let run_once_attach = match &run_once {
        crate::terminal_spawn_once::Gate::AttachLive(program) => {
            command = program.clone();
            true
        }
        _ => false,
    };
    if command.is_none() && is_canonical {
        match resolve_resume_chat_args_ex(&req.cwd, false) {
            Ok(resolved) => {
                log_debug!(
                    "[v2-spawn] canonical empty-command need: resume-spawn \
                     agent={} provider={} session={} resumed_existing={}",
                    req.agent_name,
                    resolved.provider,
                    resolved.resume_session,
                    resolved.resumed_existing,
                );
                command = Some(resolved.command.clone());
                args = resolved.args.clone();
                canonical_resolved = Some(resolved);
            }
            Err(e) => {
                log_debug!(
                    "[v2-spawn] canonical empty-command resolve failed for \
                     agent={}: {e} — refusing to mint a shell",
                    req.agent_name
                );
                return HandlerResult {
                    status: "409 Conflict",
                    body: serde_json::json!({
                        "error": "canonical_not_live",
                        "agent_name": req.agent_name,
                        "detail": e,
                    })
                    .to_string(),
                };
            }
        }
    } else if command.is_none() && !run_once_attach {
        if let Some(recovered) = recovered_launch_ex(&req.agent_name, &req.cwd) {
            command = Some(recovered.command);
            args = recovered.args;
            recovered_prompt = recovered.launch_prompt;
        }
    }

    // Find-or-spawn: existing live session wins IFF its program matches
    // the expected harness (R4 / R15). Client measure-first (PR1) posts
    // real pane cols/rows; on reuse we honor that fit immediately so
    // the first grid attach snapshot is already at the target size
    // (no 80×24 snap → claim-resize → reflow storm).
    steps.step("resume lookup");
    let __t_lookup = std::time::Instant::now();
    let existing = v2_session_map::lookup_by_agent_name(&req.agent_name);
    let lookup_ms = __t_lookup.elapsed().as_secs_f64() * 1000.0;
    // A reuse-only request (a client label's live session) never evicts,
    // recovers or spawns: it ended or runs something else, so the caller
    // starts a new sidecar instead.
    if req.reuse_only
        && !existing
            .as_ref()
            .is_some_and(|s| s.is_child_alive() && live_program_matches(s.program.as_deref(), command.as_deref()))
    {
        return session_not_live(&req.agent_name);
    }

    // A stale map entry whose child already exited must NOT be reused —
    // doing so would hand the caller a dead PTY. A live child whose
    // program does not match the resolved resume/fresh command (login
    // shell / $SHELL / wrong binary) is the post-update pinned-chat
    // trap: unregister + kill, then fall through to resume-spawn.
    //
    // A live child owned by a different registered project must not
    // reach that unregister. `clear_index` on v2/close deletes every
    // workspace_tab_sessions row for this agent_name.
    if let Some(existing) = existing.as_ref() {
        if existing.is_child_alive() {
            let live_cwd = existing
                .cwd
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if session_owned_elsewhere(&live_cwd, &req.cwd) {
                log_debug!(
                    "[v2-spawn] refusing reuse agent={} live_cwd={} requested_cwd={} \
                     — session_owned_elsewhere",
                    req.agent_name,
                    live_cwd,
                    req.cwd,
                );
                return HandlerResult {
                    status: "409 Conflict",
                    body: r#"{"error":"session_owned_elsewhere"}"#.to_string(),
                };
            }
        }
        let alive = existing.is_child_alive();
        let matches =
            alive && live_program_matches(existing.program.as_deref(), command.as_deref());
        // 0.46.20: a Member never reattaches, nor stops to replace, a live
        // session it may not use or doesn't own; checked before anything
        // under the key is touched.
        if let Some(refused) = member_live_check(&req, existing, alive, matches, command.as_deref()) {
            return refused;
        }
        if !matches {
            log_debug!(
                "[v2-spawn] evicting session for agent={} alive={} live_program={:?} expected={:?}",
                req.agent_name,
                alive,
                existing.program,
                command,
            );
            // unregister runs the DB/active-session cleanup chokepoint
            // and itself calls kill(); the explicit kill() here is
            // idempotent and guarantees teardown even if the key was
            // already removed by a racing unregister.
            v2_session_map::unregister(&req.agent_name);
            existing.kill();
        }
    }
    let existing = existing.filter(|s| {
        s.is_child_alive() && live_program_matches(s.program.as_deref(), command.as_deref())
    });

    if let Some(existing) = existing.as_ref() {
        // Folder trust (review A-M1): attaching to a live AI session is
        // refused, and the session stopped, once its folder no longer
        // passes the gate (a live change held it, or "Don't trust").
        let live_cwd = existing.cwd.as_ref().map(|c| c.to_string_lossy().to_string()).unwrap_or_else(|| req.cwd.clone());
        let env_home = req.env.as_ref().and_then(|e| e.get("HOME")).map(String::as_str);
        // The caller's env and the agent's launch-block env (review round 3).
        let mut live_env = req.env.clone().unwrap_or_default();
        if let Some(resolved_env) = canonical_resolved.as_ref().and_then(|r| r.env.as_ref()) {
            for (k, v) in resolved_env {
                live_env.insert(k.clone(), v.clone());
            }
        }
        if let Err(r) = crate::folder_trust::gate_live(&req.agent_name, existing.program.as_deref(), &existing.args, &live_env, &live_cwd, env_home, project_id.as_deref(), "v2_spawn") {
            v2_session_map::unregister(&req.agent_name);
            existing.kill();
            return HandlerResult { status: "409 Conflict", body: r.to_json().to_string() };
        }
    }
    if let Some(existing) = existing {
        // Sidecar refresh: a later v2/spawn may attach to this live PTY.
        // Do not evict a matching program because the body is the tab's
        // old launch argv (no session identity, or a premint the row
        // already replaced with resume). Argv is not a reason to re-exec.
        // N3 — spawn seed+lock from the caller's display name on reuse.
        // A locked session keeps its label (don't unlocked-write a harness
        // basename). An unlocked PTY label ("claude") is replaced when the
        // caller sends label_locked with a non-empty seed.
        if req.label_locked.unwrap_or(false) {
            let seed = req.label.as_deref().unwrap_or("").trim();
            if !seed.is_empty() {
                if !matches!(existing.label_source(), LabelSource::Locked) {
                    existing.set_label(seed.to_string(), true);
                }
            }
        }
        let (cols, rows) = apply_spawn_fit(&existing, req.cols, req.rows);
        let session_id_str = existing.session_id.to_string();
        let total_ms = __t_total.elapsed().as_secs_f64() * 1000.0;
        log_debug!(
            "[v2-perf] side=daemon SPAWN_SUMMARY session={} agent={} reused=true total_ms={:.3} lookup_ms={:.3} dpty_spawn_ms=0 cols={} rows={}",
            session_id_str, req.agent_name, total_ms, lookup_ms, cols, rows
        );
        let mut out = serde_json::json!({
            "sessionId": session_id_str,
            "agentName": req.agent_name,
            "cols": cols,
            "rows": rows,
            "reused": true,
        });
        put_conversation_id(
            &mut out,
            conversation_id_for_agent(
                &req.agent_name,
                &req.cwd,
                existing.program.as_deref(),
                &existing.args,
            ),
        );
        // A sandbox request never attaches to a session that isn't one.
        if req.sandbox == Some(true)
            && !matches!(existing.sandbox, k2_core::terminal::SandboxSpec::Microvm)
        {
            return HandlerResult {
                status: "409 Conflict",
                body: serde_json::json!({
                    "error": "the running session under this name isn't sandboxed. Close it first, or attach without \"sandbox\": true.",
                    "code": SANDBOX_UNAVAILABLE_CODE,
                })
                .to_string(),
            };
        }
        // A2/B3a — reuse-echo: echo the EXISTING session's resolved backend
        // name only when the caller sent `sandbox`. Absent ⇒ no field.
        if req.sandbox.is_some() {
            out["sandbox"] =
                serde_json::Value::String(existing.sandbox.backend().name().to_string());
        }
        return HandlerResult {
            status: "200 OK",
            body: out.to_string(),
        };
    }

    // Do not mint a bare shell under an api-* key when the cell is not
    // live. Integrator dead-resume is POST /v1/w/<ws>/host-sessions.
    if command.is_none() && k2_core::workspace_session_handles::is_api_agent_name(&req.agent_name) {
        log_debug!(
            "[v2-spawn] refusing empty-command recover for api cell agent={}",
            req.agent_name
        );
        return HandlerResult {
            status: "409 Conflict",
            body: serde_json::json!({
                "error": "api_session_not_live",
                "agent_name": req.agent_name,
            })
            .to_string(),
        };
    }
    // Run-once: past the reuse above, only the spawn route's first run
    // starts a process under a spawn key (its live child may have just
    // ended between the gate and the reuse).
    if crate::terminal_spawn_once::is_spawn_key(&req.agent_name)
        && run_once != crate::terminal_spawn_once::Gate::FirstRun
    {
        return crate::terminal_spawn_once::already_ran(&req.agent_name);
    }

    // 0.38.8 — Cmd+T session continuity, Slice-3b generalized to every
    // PREMINT-capable provider (claude + grok). See
    // `autoinject_premint_session_id`.
    autoinject_premint_session_id(command.as_deref(), &mut args, &req.agent_name, &req.cwd);

    // Workspace default model on durable identity args. Skip blank-shell
    // (no command) and unknown binaries (helper no-ops). Host-sessions
    // already spliced in policy — AlreadyPinnedSkipped keeps argv identical.
    if let Some(cmd) = command.as_deref() {
        if !cmd.trim().is_empty() {
            let resume = k2_core::workspace::model_splice::args_look_like_dead_resume(cmd, &args);
            k2_core::workspace::model_splice::splice_model_for_workspace_spawn(
                &req.cwd, cmd, &mut args, resume,
            );
        }
    }

    // A Codex tab saved on one of Codex's own subagents' ids launches the
    // conversation that started it. Here, past the live-session reuse: a
    // reattach never asks. The duplicate check below sees that
    // conversation, and registering the launch stamps it on the row.
    resume_codex_root(&req.agent_name, &req.cwd, command.as_deref(), &mut args);

    let conversation_id =
        conversation_id_for_agent(&req.agent_name, &req.cwd, command.as_deref(), &args);

    // One conversation, one writer. A non-canonical spawn (an extra tab, a
    // saved tab row, a sidecar refresh) must not resume the conversation
    // the workspace's pinned Chat owns, or one another live session
    // already resumes: two harness processes would write one transcript,
    // and messages would route to the duplicate. Argv only — a shell tab
    // with a stale row id is not a resume.
    if !is_canonical {
        if let Some(refused) = conversation_owned_refusal(
            &req.agent_name,
            project_id.as_deref(),
            conversation_id_from_args(command.as_deref(), &args).as_deref(),
        ) {
            return refused;
        }
    }

    // Ephemeral exec argv: launch-param path attaches the request-scoped
    // prompt here only. Recovery above rewrites identity `args` when
    // command was empty — never re-introduces a prior launch prompt
    // (args_json is identity-only by construction).
    let exec_args = req.exec_args.clone().unwrap_or_else(|| args.clone());
    // When exec_args was set before recovery rewrote identity args, keep
    // them only if the caller supplied a command (host-sessions always do).
    // If recovery ran (command was None), force exec = recovered identity.
    let exec_args = if req.command.is_none() {
        // k2 sidecar fresh restart: the brief pointer rides the exec argv
        // only (durable `args` stay identity-only).
        match (recovered_prompt.as_deref(), command.as_deref()) {
            (Some(prompt), Some(cmd)) => {
                k2_core::workspace::provider_launch_prompt::append_interactive_prompt(cmd, &args, prompt)
                    .unwrap_or_else(|| args.clone())
            }
            _ => args.clone(),
        }
    } else {
        exec_args
    };

    // 2026-07-02 PTY-leak breaker — refuse to HOLD unbounded abandoned
    // bare shells for one workspace. The split-pane restore re-mint loop
    // (client bug, fixed in b339c70; shipped broken since 0.39.39 so
    // released clients still carry it) minted a fresh `tab-<uuid>`
    // agent_name every layout-echo cycle; each landed here with no
    // command, became a bare login/zsh nothing ever attached to, and the
    // box eventually ran out of PTYs (kern.tty.ptmx_max). Defense in
    // depth: cap the number of live NEVER-ATTACHED bare-shell `tab-*`
    // sessions per cwd. Scope is deliberately the leak's exact shape —
    // ad-hoc `tab-*` spawns with NO command. Recovered/claude/heartbeat/
    // pinned spawns (command present) are untouched, and tabs a client
    // ever streamed (`ever_attached`) never count, so a user with many
    // idle-but-viewed terminals is unaffected. 4xx is surfaced
    // immediately by TerminalPane (no client retry loop).
    if command.is_none() && req.agent_name.starts_with("tab-") {
        let cap: usize = std::env::var("K2_V2_BARE_TAB_CAP")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(32);
        let req_cwd = std::path::PathBuf::from(&req.cwd);
        let unwatched_bare = v2_session_map::snapshot()
            .into_iter()
            .filter(|(key, s)| {
                key.starts_with("tab-")
                    && s.program.is_none()
                    && s.is_child_alive()
                    && !s.ever_attached.load(std::sync::atomic::Ordering::Relaxed)
                    && s.cwd.as_ref() == Some(&req_cwd)
            })
            .count();
        if unwatched_bare >= cap {
            log_debug!(
                "[v2-spawn] bare-tab cap: REFUSING fresh spawn agent={} cwd={} — {} live never-attached bare shells (cap {})",
                req.agent_name, req.cwd, unwatched_bare, cap
            );
            return HandlerResult {
                status: "429 Too Many Requests",
                body: format!(
                    r#"{{"error":"workspace already holds {} never-attached bare-shell sessions (cap {}) — refusing to spawn another; close or attach existing tabs","code":"bare_tab_cap"}}"#,
                    unwatched_bare, cap
                ),
            };
        }
    }

    // Spawn a fresh session.
    // Phase B: pick the label seed + source. Caller-supplied label
    // (with optional lock) takes priority; otherwise we leave the
    // label empty and let PTY title events fill it (the legacy
    // pre-Phase-B behavior). `label_locked: true` with no label
    // still locks (caller is saying "don't accept ANY PTY title").
    let seed_label = req.label.clone().unwrap_or_default();
    let label_locked_flag = req.label_locked.unwrap_or(false);
    let label_source = if label_locked_flag {
        k2_core::terminal::LabelSource::Locked
    } else if !seed_label.is_empty() {
        k2_core::terminal::LabelSource::Seed
    } else {
        k2_core::terminal::LabelSource::Pty
    };
    // `{"sandbox":true}` resolves to a real backend or is refused (fail
    // closed; `spawn_session` refuses first, this is the second lock). The
    // resolved NAME is echoed when the caller sent `sandbox`. When the
    // request omits it, `sandbox_echo` stays `None` (no field).
    let Some(sandbox_spec) = resolve_sandbox(req.sandbox.unwrap_or(false)) else {
        return HandlerResult { status: "409 Conflict", body: sandbox_unavailable_body("\"sandbox\": true") };
    };
    let sandbox_echo: Option<&'static str> = req.sandbox.map(|_| sandbox_spec.backend().name());
    let mut cfg = DaemonPtyConfig {
        // Sandbox v2: honor a HOST-DECIDED session id (workspace-scoped door) so
        // the returned/addressable id equals the persistent overlay-layer key;
        // every other caller mints a fresh one (byte-identical to pre-v2).
        session_id: req.forced_session_id.unwrap_or_else(SessionId::new),
        cols: req.cols,
        rows: req.rows,
        cwd: Some(PathBuf::from(&req.cwd)),
        program: command,
        // Ephemeral exec (may carry fire-once launch prompt).
        args: exec_args,
        // Identity-only for session.args / args_json / recovery.
        durable_args: Some(args),
        env: {
            let mut env = req.env.clone().unwrap_or_default();
            if let Some(resolved_env) = canonical_resolved.as_ref().and_then(|r| r.env.as_ref()) {
                for (k, v) in resolved_env {
                    env.insert(k.clone(), v.clone());
                }
            }
            env
        },
        drain_on_exit: true,
        label: seed_label,
        label_source,
        sandbox: sandbox_spec,
        // P4-H6: stamped below (the per-session uid the door allocates for a
        // microVM cell, threaded into the worker as the drop target). `None`
        // here; set just before `DaemonPtySession::spawn` for microVM cells only.
        cell_uid: None,
        // Sandbox v2 (PRD §B): the workspace-scoped overlay mount spec (RO base +
        // persistent upper/work + fs_mode). `None` for every non-workspace spawn.
        // Threaded into the worker by `daemon_pty`; chowned at the door below.
        overlay: req.overlay.clone(),
        // k2-ptyd (PRD P76): renderer/agent spawns may be ptyd-hosted (on by
        // default since 0.46.5); `/v1` host sessions (`api-*`, N8) and
        // remote-session grant shells (`remote-shell-*`, security review
        // F1) stay in-process.
        survive: k2_core::workspace_session_handles::may_survive_restart(&req.agent_name),
        // k2-ptyd S3: filled in just before `DaemonPtySession::spawn`.
        ptyd_meta: None,
        isolation: None,
    };
    // 0.46.20: a new shell needs an Admin or Owner login; a Member
    // or Voice & Chat login opens only agent tabs: a known agent CLI by its
    // bare name (or exactly where K2's own path finds it). Checked before a
    // passport is minted or the vault writes a secret; its live sessions
    // were found and reused above and keep running. Its own env never
    // reaches the child (PATH included): the agent CLI is found on K2's
    // path, and only the agent's launch block adds env.
    if req.opened_by_member {
        if !crate::session_origin::member_may_start(cfg.program.as_deref(), false) {
            log_debug!("[v2-spawn] refused agent={}: a Member login opens only agent tabs", req.agent_name);
            return shell_tab_needs_admin();
        }
        cfg.env = canonical_resolved.as_ref().and_then(|r| r.env.clone()).map(|m| m.into_iter().collect()).unwrap_or_default();
    }
    let session_id_for_response = cfg.session_id;
    // The env the caller and the agent's launch block set, before K2's own
    // injections: what the folder-trust gate judges (review round 2 H2).
    let gate_env = cfg.env.clone();
    // k2-ptyd S3 (PRD §7.5 meta): what a restarted daemon needs to adopt
    // this session. Identity only (P72).
    let mut ptyd_meta = serde_json::Map::new();
    // The workspace this session's passport names: one value, for the
    // passport and everything below that asks whose session this is.
    let workspace_uuid = scoped_principal_workspace(&req.agent_name, &req.cwd);
    // A vault secret this client's environment names: the Owner's, a saved
    // preset's, or one the workspace has a grant for.
    if let Some(refused) = req.opener.as_deref().filter(|_| req.opened_by_person && !req.opened_by_member).and_then(|o| {
        crate::secret_env_gate::start(Some(o), &workspace_uuid, req.command.as_deref(), req.args.as_deref().unwrap_or(&[]), req.env.as_ref().unwrap_or(&HashMap::new()))
    }) {
        return HandlerResult { status: refused.status, body: refused.body };
    }
    // The part of the environment a person set (R8): the request's owner
    // part plus the canonical preset's env (an Owner/Admin row), the latter
    // only when a person chose the preset
    // (`agent_runtime_choice`). Other vault references need a grant.
    let mut owner_env = req.owner_env.clone();
    if let Some(resolved_env) = canonical_resolved.as_ref().and_then(|r| r.env.as_ref()).filter(|_| crate::agent_runtime_choice::owner_chose(&workspace_uuid)) {
        for (k, v) in resolved_env {
            owner_env.insert(k.clone(), v.clone());
        }
    }
    let left_out = if matches!(cfg.sandbox, k2_core::terminal::SandboxSpec::Passthrough) {
        crate::start_env::keep_out_for(&mut cfg.env, &owner_env, false, &workspace_uuid, &req.cwd)
    } else {
        Vec::new()
    };
    let set_names = cfg.env.clone();
    let start_source = if canonical_resolved.is_some() || req.audit_via.is_some() {
        crate::start_record::PRESET
    } else if req.command.is_none() {
        crate::start_record::SAVED_TAB
    } else {
        crate::start_record::REQUEST
    };
    steps.step("session lookup and argv");

    // COMPAT-58 (#58 Phase 1 / PR-A) — per-cell scoped passport + UDS.
    // Default ON (`K2_HOOK_SCOPED`); opt out with `0`/`false`/`off`.
    // When ON we mint a per-cell scoped token (NOT the owner token) + the
    // deterministic per-cell socket path into K2_HOOK_TOKEN + K2_HOOK_SOCK.
    // ALWAYS strips any residual owner token from hook env keys — agent
    // children never receive the daemon owner credential in env. Owner is
    // still accepted over TCP for host/app (dual-accept); Phase 2 (owner
    // REJECTION) ships separately. Socket bound + served AFTER spawn below.
    {
        let pane_id = session_id_for_response.to_string();
        // Chat attribution (`[from …]`) reads agent_address via stamp.
        // Canonical sessions use bare project UUID as agent_name — that
        // must NOT become the chat label. Mint the human display name
        // (persona / projects.name / folder basename) when we can.
        let agent_address = passport_agent_address(&req.agent_name, &req.cwd);
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: workspace_uuid.clone(),
            agent_address,
        };
        // B3a — resolve the credential mode + per-workspace key HOST-SIDE.
        // The cell NEVER chooses its mode/key. ApiKey is the only built mode
        // (Subscription is a deferred no-op stub). The PER-WORKSPACE key is
        // staged ONLY for a microVM-backed cell (the jail that isolates it);
        // a non-microVM (passthrough) session resolves NO key.
        let cred_mode = crate::session_token::CredMode::ApiKey;
        let provider = crate::session_token::Provider::Anthropic;
        let microvm_backed = matches!(cfg.sandbox, k2_core::terminal::SandboxSpec::Microvm);
        let workspace_api_key: Option<String> = if microvm_backed {
            let key = k2_core::workspace::settings::get_workspace_api_key(&req.cwd);
            // NEVER log the key itself — only its presence.
            if key.is_some() {
                log_debug!(
                    "[hook-scoped] B3a: staging per-workspace ANTHROPIC_API_KEY into microVM cell for session={}",
                    session_id_for_response
                );
            } else {
                log_debug!(
                    "[hook-scoped] B3a: microVM session={} has NO per-workspace API key configured; cell will have no Anthropic cred",
                    session_id_for_response
                );
            }
            key
        } else {
            None
        };
        let owner = k2_core::hook_config::get_token();
        let minted = crate::session_token::prepare_agent_spawn_env(
            &mut cfg.env,
            &session_id_for_response,
            &pane_id,
            principal,
            cred_mode,
            provider,
            workspace_api_key.as_deref(),
            owner,
        );
        // Agent Isolation M1: the agent's own cgroup (and fence, when its
        // owner turned it on); the passport is bound to that cgroup.
        cfg.isolation = crate::agent_isolation::for_spawn(
            &session_id_for_response,
            &workspace_uuid,
            &req.cwd,
            matches!(cfg.sandbox, k2_core::terminal::SandboxSpec::Passthrough),
            minted,
        );
        // K2 vault (KV19): this session's file/env secrets (env only in a
        // sandboxed cell).
        steps.step("token mint");
        let refs_from = crate::vault::spawn::SpawnRefs {
            owner_env: owner_env.clone(),
            others_are_data: req.env_refs_are_data,
            via: req.audit_via.clone(),
        };
        let delivered = crate::vault::spawn::materialize(
            &mut cfg.env,
            &workspace_uuid,
            &session_id_for_response.to_string(),
            matches!(cfg.sandbox, k2_core::terminal::SandboxSpec::Microvm),
            &refs_from,
        );
        steps.step("vault secrets");
        // Agent Isolation (secrets-view review V2): the fence opens the
        // folder the vault made, never one a caller named in `env`.
        match delivered.dir.as_ref() {
            Some(dir) => {
                if let Some(iso) = cfg.isolation.as_mut() {
                    iso.secrets_dir = Some(dir.clone());
                }
            }
            None => {
                cfg.env.remove(k2_core::agent_fence::SECRETS_DIR_ENV);
            }
        }
        ptyd_meta.insert("workspace_uuid".into(), workspace_uuid.clone().into());
        if let Some(dir) = delivered.dir {
            ptyd_meta.insert("secrets_dir".into(), dir.to_string_lossy().into_owned().into());
        }
        if minted {
            log_debug!(
                "[hook-scoped] injected scoped K2_HOOK_TOKEN + K2_HOOK_SOCK for session={}",
                session_id_for_response
            );
        }
        // Identity env. Extra harness tabs → sidecar; pinned → canonical.
        // Blank shells omit identity. Zero PTY inject. Claude/Grok/Pi
        // also get a promote-safe whoami brief on argv (D19 — not SSOT).
        if let Some(id) = crate::cell_identity::apply_spawn_identity(
            &mut cfg.env,
            &workspace_uuid,
            &req.agent_name,
            cfg.program.as_deref(),
            &cfg.args,
            &session_id_for_response.to_string(),
            req.agent_name
                .strip_prefix("tab-")
                .unwrap_or(&req.agent_name),
        ) {
            let brief = crate::cell_identity::identity_system_brief(&id);
            crate::cell_identity::splice_identity_brief(
                cfg.program.as_deref(),
                &mut cfg.args,
                &brief,
            );
        }
    }

    steps.step("cell identity");
    // Folder-trust gate (prd-security-sweep-0464-v1 SS11): before the cell,
    // the login slot or any trust grant. A held folder (card waiting) or a
    // denied one starts no harness: 409 with the body that says how to
    // decide. A guest HOME that isn't on the host gets no host write.
    if let Err(r) = crate::folder_trust::gate_spawn(
        cfg.program.as_deref(),
        &cfg.args,
        &gate_env,
        &req.cwd,
        cfg.env.get("HOME").map(String::as_str),
        project_id.as_deref(),
        "v2_spawn",
    ) {
        return HandlerResult { status: "409 Conflict", body: r.to_json().to_string() };
    }
    crate::folder_trust::note_spawn(&req.agent_name, cfg.program.as_deref(), &cfg.args, &gate_env);
    // 0.46.18: how K2 started this session, decided here from the door and
    // the plain-shell rule the trust gate just used (never from a launch
    // block). Rides the k2-ptyd meta so an adopted session keeps it.
    let origin = crate::session_origin::for_spawn(
        req.opened_by_person,
        &req.agent_name,
        cfg.program.as_deref(),
        &cfg.args,
        &gate_env,
    );
    ptyd_meta.insert(crate::session_origin::META_KEY.into(), origin.as_str().into());
    // 0.47.5: a client label's sidecar keeps its label across an adoption.
    if let Some(label) = crate::client_label::pending(&req.agent_name) {
        ptyd_meta.insert(crate::client_label::META_KEY.into(), label.into());
    }
    // An exempt shell named bare (`zsh`) starts as the login shell's
    // absolute path, never through the child's PATH (review round 3).
    if !k2_core::cli_folder_trust::needs_gate(cfg.program.as_deref(), &cfg.args, &gate_env) {
        if let Some(p) = k2_core::cli_folder_trust::exempt_shell_path(cfg.program.as_deref()) {
            cfg.program = Some(p);
        }
    }

    steps.step("trust gate");
    // Plan 4b v6: the workspace's accept of Claude's bypass-permissions
    // question adds `--settings <const>` to the exec argv only (never the
    // durable argv a restart replays), read under the workspace's lock.
    // The caller names both the session (`agent_name`) and the folder here,
    // and nothing above says they are one workspace's. So the accept counts
    // only when the folder's workspace (its exact path) is the one the
    // passport names; when they differ, or either is unknown, there is no
    // pair and Claude asks.
    let consent_workspace = project_id.as_deref().filter(|folder| *folder == workspace_uuid);
    // The workspace whose accept put the pair on, for the exit observer.
    let bypass_workspace = if k2_core::cli_folder_trust::bypass_consent::apply_to_spawn(consent_workspace, cfg.program.as_deref(), &mut cfg.args) {
        consent_workspace.map(str::to_string)
    } else {
        None
    };
    // P4-H6 — PER-SESSION worker uid + fail-closed PER-SESSION egress, set up
    // BEFORE the cell boots. Each microVM cell now drops to its OWN distinct uid
    // (allocated here from the reserved range) instead of the shared `k2cell`, so
    // guest-written files are host-owned by a per-session uid (true multi-tenant
    // fs isolation) and the egress nft rule is per-tenant. Three steps, every one
    // fail-closed:
    //   (a) ALLOCATE a distinct uid — exhausted → 503 (a second concurrency bound
    //       on top of H4); we NEVER boot two cells under one uid.
    //   (b) hand the daemon-minted EPHEMERAL workspace to that uid (so the VMM can
    //       write it) — never a caller path; a chown failure frees the uid +
    //       refuses.
    //   (c) install THIS uid's per-session egress allowlist (default-DROP + only
    //       443/53) — a failure frees the uid + refuses.
    // Then thread the uid into the worker (drop target), the socket chown, the
    // peer-cred belt, and the authoritative teardown. `per_session_uid` is the
    // single carrier; `None` ⇒ no allocation happened (every non-microVM spawn) →
    // default-OFF parity. On Mac / feature-off builds `cfg.sandbox` is never
    // `Microvm`, so this whole block is dead there.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut per_session_uid: Option<u32> = None;
    #[cfg(unix)]
    if matches!(cfg.sandbox, k2_core::terminal::SandboxSpec::Microvm) {
        // (a) allocate a DISTINCT per-session uid.
        let cell_uid = match crate::cell_uid_pool::alloc() {
            Some(u) => u,
            None => {
                log_debug!(
                    "[sandbox] P4-H6: uid pool EXHAUSTED for session={}; REFUSING to boot (fail-closed)",
                    session_id_for_response
                );
                return HandlerResult {
                    status: "503 Service Unavailable",
                    body: r#"{"error":"sandbox uid pool exhausted; refusing to boot microVM cell","code":"uid-pool-exhausted"}"#
                        .to_string(),
                };
            }
        };

        // (b) hand the ephemeral workspace to THIS uid. Only the daemon-MINTED
        // ephemeral dir is chowned (never a caller path); a v2-cockpit microVM
        // cell has no ephemeral dir (`ephemeral_cwd` None) → skip, matching
        // pre-H6 (its real workspace is not chowned). Fail-closed.
        if let Some(ws) = req.ephemeral_cwd.as_ref() {
            if let Err(e) = chown_path_to_uid(ws, cell_uid) {
                crate::cell_uid_pool::free(cell_uid);
                log_debug!(
                    "[sandbox] P4-H6 chown ephemeral workspace {} to cell uid {cell_uid} FAILED for session={}: {e}; REFUSING (fail-closed)",
                    ws.display(),
                    session_id_for_response
                );
                return HandlerResult {
                    status: "500 Internal Server Error",
                    body: format!(
                        r#"{{"error":"could not hand ephemeral workspace to sandbox cell uid: {}"}}"#,
                        e.to_string().replace('"', "'")
                    ),
                };
            }
        }

        // (b2) Sandbox v2 (MIRROR model) — hand the two RW mirror dirs to THIS
        // uid: the per-WORKSPACE sandbox home (`~/.k2/sandbox-homes/<ws>/.claude`)
        // and the per-SESSION `/work` scratch
        // (`~/.k2/sandbox-overlays/<ws>/<sid>/work-scratch`). The RO workspace
        // MIRROR (`workspace_ro`) and the RO canonical memory (`canonical_memory_ro`)
        // are DELIBERATELY NOT chowned — they stay owned by the workspace / the
        // daemon and are remounted read-only, so the cell can never corrupt them.
        // The chown makes the RW dirs 0700-owned by the cell uid → cross-tenant
        // unreadable (P4-H6); the daemon audits/lists them host-side via its own
        // privilege (see the fs-mirror PRD §5/§ownership). Fail-closed: any chown
        // failure frees the uid + refuses.
        //
        // RESUME CONSISTENCY (SLICE 4): the pool uid may DIFFER on a later resume;
        // the model is to RE-CHOWN the RW dirs to the fresh uid on every
        // (re)spawn. Here (fresh session) the dirs are newly created — a shallow
        // chown of the dir inodes is sufficient. SLICE 4 (resume, non-empty
        // sandbox home / work) must upgrade this to a RECURSIVE chown so
        // pre-existing files re-own to the new uid. NOTE (flagged for on-box
        // review): the per-workspace sandbox home is SHARED across that
        // workspace's sessions; a single-uid chown makes it effectively
        // single-writer-at-a-time — concurrent same-workspace sessions need the
        // shared-group ownership model (deferred; see the report).
        if let Some(ov) = cfg.overlay.as_ref() {
            for dir in [&ov.sandbox_home_rw, &ov.work_rw] {
                if let Err(e) = chown_tree_to_uid(dir, cell_uid) {
                    crate::cell_uid_pool::free(cell_uid);
                    log_debug!(
                        "[sandbox] P4-H6 chown RW mirror dir {} to cell uid {cell_uid} FAILED for session={}: {e}; REFUSING (fail-closed)",
                        dir.display(),
                        session_id_for_response
                    );
                    return HandlerResult {
                        status: "500 Internal Server Error",
                        body: format!(
                            r#"{{"error":"could not hand RW mirror dir to sandbox cell uid: {}"}}"#,
                            e.to_string().replace('"', "'")
                        ),
                    };
                }
            }
        }

        // (c) install THIS uid's per-session fail-closed egress lockdown.
        if let Err(e) = crate::cell_egress::ensure_egress_policy(cell_uid) {
            crate::cell_uid_pool::free(cell_uid);
            log_debug!(
                "[sandbox] P4-H6 egress lockdown install FAILED for session={} uid={cell_uid}: {e}; REFUSING to boot cell (fail-closed)",
                session_id_for_response
            );
            return HandlerResult {
                status: "500 Internal Server Error",
                body: format!(
                    r#"{{"error":"egress lockdown install failed; refusing to boot microVM cell with open egress: {}"}}"#,
                    e.to_string().replace('"', "'")
                ),
            };
        }
        log_debug!(
            "[sandbox] P4-H6 per-session uid {cell_uid} allocated + egress allowlist installed (skuid {cell_uid}: default-DROP + 443/53) for session={}",
            session_id_for_response
        );

        // Thread the uid into the worker (drop target) + carry it forward.
        cfg.cell_uid = Some(cell_uid);
        per_session_uid = Some(cell_uid);
    }

    steps.step("sandbox");
    // LLM login wallet: a pinned session runs on its login (slot home or
    // API key), a resume on the login its conversation started under.
    let llm_login = {
        let args_for_login = cfg.durable_args.clone().unwrap_or_else(|| cfg.args.clone());
        match crate::llm_accounts_runtime::apply_spawn_login(
            cfg.program.as_deref(),
            &args_for_login,
            &mut cfg.env,
            &req.agent_name,
            project_id.as_deref(),
            cfg.cwd.as_deref(),
        ) {
            Ok(g) => g,
            Err(e) => {
                if let Some(uid) = per_session_uid {
                    let _ = crate::cell_egress::remove_egress_policy(uid);
                    crate::cell_uid_pool::free(uid);
                }
                return HandlerResult {
                    status: "409 Conflict",
                    body: serde_json::json!({ "error": format!("LLM token: {e}"), "code": e.code() }).to_string(),
                };
            }
        }
    };
    crate::agent_isolation::give(cfg.isolation.as_mut(), &owner_env, llm_login.as_ref().map(|g| g.login.env.as_slice()));
    {
        let args_for_id = cfg.durable_args.clone().unwrap_or_else(|| cfg.args.clone());
        cfg.ptyd_meta = Some(crate::ptyd_adopt::spawn_meta(
            ptyd_meta,
            &req.agent_name,
            "v2_spawn",
            project_id.as_deref(),
            cfg.program.as_deref(),
            &args_for_id,
            llm_login.as_ref().map(|g| g.ptyd_meta()),
        ));
    }
    steps.step("login step");
    let __t_spawn = std::time::Instant::now();
    // 0.46.13: which Claude home this session's CLI writes its settings to.
    let (home_program, home_env) = (cfg.program.clone(), cfg.env.clone());
    // C-3.4: whether this session itself starts fenced (the spawn refuses
    // rather than start one without the fence it was promised).
    let started_fenced = cfg.isolation.as_ref().is_some_and(|i| i.fence);
    let session = match DaemonPtySession::spawn(cfg) {
        Ok(s) => s,
        Err(e) => {
            // P4-H6: the cell never booted → free the per-session uid + tear down
            // its egress table HERE (no child-exit observer will fire). `None`
            // for every non-microVM spawn → no-op. Best-effort egress remove.
            if let Some(uid) = per_session_uid {
                let _ = crate::cell_egress::remove_egress_policy(uid);
                crate::cell_uid_pool::free(uid);
                log_debug!(
                    "[sandbox] P4-H6 spawn failed for session={}; freed per-session uid {uid} + removed egress",
                    session_id_for_response
                );
            }
            return HandlerResult {
                status: "500 Internal Server Error",
                body: format!(
                    r#"{{"error":"v2 spawn failed: {}"}}"#,
                    e.to_string().replace('"', "'")
                ),
            };
        }
    };
    crate::session_origin::record(session.session_id, origin);
    crate::session_fence::record(session.session_id, started_fenced);
    crate::session_model::note_spawn_home(&session.session_id, home_program.as_deref(), &home_env);
    if let Some(g) = llm_login {
        g.spawned(session.child_pid());
    }
    // Seed last-claimer dims at create so a grid attach before the first
    // SetActive/Resize still pre-snaps to the body fit (fresh PTY is already
    // at req.cols×rows — this only records the claimer size, no reflow).
    {
        use std::sync::atomic::Ordering;
        session
            .active_cols
            .store(req.cols.max(1), Ordering::Relaxed);
        session
            .active_rows
            .store(req.rows.max(1), Ordering::Relaxed);
    }
    let dpty_spawn_ms = __t_spawn.elapsed().as_secs_f64() * 1000.0;
    steps.step("pty spawn");

    // COMPAT-58 (#58 Phase 1 / PR-A) — per-cell UDS after PTY open.
    // Default ON; bind failure degrades to TCP dual-accept (non-fatal).
    // MicroVM cells chown the socket to their per-session uid (see
    // `activate_cell_uds`); bare-PTY stays daemon-only 0600.
    #[cfg(unix)]
    if crate::session_token::scoped_hooks_enabled() {
        // Keep the richer microVM chown logging inline; activate_cell_uds
        // covers the bare-PTY + common path used by spawn.rs.
        // k2-ptyd P44: a ptyd session's listener is held by ptyd (survives
        // a daemon restart); microVM cells are never ptyd sessions.
        match crate::cell_uds::bind_cell_socket_for(&session) {
            Ok(listener) => {
                // Sandbox B2 / P4-H6: per-session tier gating. A microVM-backed
                // cell additionally allows EXACTLY its per-session peer uid (the
                // VMM is the host-socket peer after priv-drop to that uid); a
                // bare-PTY cell does not → the allowed peer-uid set stays
                // `{daemon uid}`. `per_session_uid` is `Some` iff this is a
                // microVM cell the door allocated for.
                //
                // BLOCKER 2: the in-jail libkrun unix-proxy does the host-side
                // connect() AS the VMM's per-session uid (no guest→host idmap),
                // so a daemon-owned 0600 socket is EACCES → bytes silently
                // dropped. For a microVM cell, chown the socket inode to EXACTLY
                // that per-session uid (mode left 0600 → reachable by that uid +
                // root, never world). Fail-closed: if the uid is absent (no
                // allocation), leave it daemon-only + log. A bare-PTY cell never
                // enters this branch → socket stays 0600 daemon-only.
                if let Some(cell_uid) = per_session_uid {
                    if let Err(e) =
                        crate::cell_uds::set_cell_socket_owner(&session_id_for_response, cell_uid)
                    {
                        log_debug!(
                            "[hook-scoped] WARN chown cell sock to per-session uid {cell_uid} failed for session={}: {e}; socket stays daemon-only",
                            session_id_for_response
                        );
                    } else {
                        log_debug!(
                            "[hook-scoped] chowned cell sock to per-session uid {cell_uid} for microVM session={}",
                            session_id_for_response
                        );
                    }
                }
                // The peer-cred belt allows EXACTLY this cell's per-session uid
                // (None for a bare-PTY cell → `{daemon uid}` only).
                crate::cell_server::serve_cell(session_id_for_response, listener, per_session_uid);
                log_debug!(
                    "[hook-scoped] bound + serving per-cell UDS for session={}",
                    session_id_for_response
                );
            }
            Err(e) => log_debug!(
                "[hook-scoped] WARN per-cell UDS bind failed for session={}: {e}",
                session_id_for_response
            ),
        }
    }

    v2_session_map::register(req.agent_name.clone(), session.clone());

    // Stamp the agent_sessions row's `active_terminal_id` (migration
    // 0037). Best-effort: tab-keyed spawns (`tab-<id>`) won't have
    // a matching workspace_sessions row and the UPDATE no-ops;
    // workspace agent spawns do, and the column lets the next chat
    // tab mount re-attach without walking the in-memory
    // v2_session_map. Mirror of the heartbeat smart-launch stamp
    // (`heartbeat_launch.rs`) and the
    // `agent_heartbeats.active_terminal_id` cleanup hook in
    // `v2_session_map::unregister`.
    //
    // **0.37.5 keying:** the canonical `req.agent_name` is now bare
    // `<project_id>` (UUID). We accept three shapes for back-compat
    // during the cross-version transition window:
    //   1. Bare UUID: the project_id directly. (post-0.37.5 native)
    //   2. `<project_id>:<bare>`: legacy renderer form. Split, take
    //      the prefix.
    //   3. Anything else (tab-XXX, ad-hoc): resolve from cwd.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let project_id_opt = if is_uuid_shape(&req.agent_name) {
            // Native bare-pid canonical key.
            Some(req.agent_name.clone())
        } else if let Some((pid, _bare)) = req.agent_name.split_once(':') {
            // Legacy `<pid>:<agent>` shape from a 0.37.4 renderer.
            if pid.is_empty() {
                k2_core::workspace::agent_identity::resolve_project_id(&conn, &req.cwd)
            } else {
                Some(pid.to_string())
            }
        } else {
            k2_core::workspace::agent_identity::resolve_project_id(&conn, &req.cwd)
        };
        if let Some(project_id) = project_id_opt {
            // Symmetric session-id-keyed stamping — mirrors the
            // heartbeat update below. The pinned tab and any
            // heartbeats may share the same `<workspace>:<agent>`
            // claude session; whoever resumes that session gets
            // their `active_terminal_id` updated to the new PTY.
            // Walking `req.args` catches both `--resume <id>` and
            // `--session-id <id>`. Without keying on the actual
            // resume target, ad-hoc tab spawns (Cmd+T, AI editor)
            // would clobber the pinned tab's stamp on every spawn.
            let args = &session.args;
            let mut resumed_session: Option<&str> = None;
            let mut i = 0;
            while i + 1 < args.len() {
                if (args[i] == "--resume" || args[i] == "--session-id") && !args[i + 1].is_empty() {
                    resumed_session = Some(args[i + 1].as_str());
                    break;
                }
                i += 1;
            }
            if let Some(claude_sid) = resumed_session {
                let new_tid = session.session_id.to_string();

                // Pinned-tab pointer: workspace_sessions row whose
                // saved claude session_id matches what this PTY is
                // resuming. Tab spawns that aren't resuming the
                // pinned tab's session no-op.
                let _ = conn.execute(
                    "UPDATE workspace_sessions SET active_terminal_id = ?1 \
                     WHERE project_id = ?2 AND session_id = ?3",
                    rusqlite::params![&new_tid, &project_id, claude_sid],
                );

                // Heartbeat pointer: any heartbeat in this workspace
                // whose `last_session_id` matches what this PTY is
                // resuming. Multiple heartbeats can target the same
                // claude session (and the workspace's pinned chat),
                // so they all get stamped together.
                let _ = conn.execute(
                    "UPDATE workspace_heartbeats SET active_terminal_id = ?1 \
                     WHERE project_id = ?2 AND last_session_id = ?3",
                    rusqlite::params![&new_tid, &project_id, claude_sid],
                );
            }
        }
    }

    // Child-exit observer: subscribe to the session's alacritty event
    // broadcast and call v2_session_map::unregister when ChildExit
    // arrives. The unregister hook (in v2_session_map) is what nulls
    // any matching agent_heartbeats.active_terminal_id and flips
    // surfaced=0 on the agent_sessions row. Without this, claude
    // --print sessions exit cleanly and leave the column pointing at
    // a corpse — which the lazy cleanup on read would catch
    // eventually, but eventually-consistent stale data is the kind
    // of "feels haunted" UX we'd rather avoid. See
    // `heartbeat-active-session-tracking` PRD.
    spawn_child_exit_observer(
        req.agent_name.clone(),
        session.clone(),
        req.ephemeral_cwd.clone(),
        req.principal_key.clone(),
        req.quota_workspace.clone(),
        // P4-H6: the per-session uid this cell holds. The observer is the SINGLE
        // authoritative teardown — it frees the uid + removes the per-session
        // egress table on ChildExit (fires on clean exit AND crash/OOM/kill-9),
        // so neither the uid nor the nft rule can ever leak. `None` for every
        // non-microVM session → no-op.
        per_session_uid,
        bypass_workspace,
    );

    // Every agent start is written down; a person's own shell tab isn't one.
    if origin == crate::session_origin::SessionOrigin::Agent || home_program.as_deref().is_some_and(|p| k2_core::workspace_session_handles::is_harness_command(Some(p))) {
        crate::start_record::note(&crate::start_record::Started {
            workspace_id: &workspace_uuid,
            project_path: crate::vault::workspace_path(&workspace_uuid).as_deref(),
            key: &req.agent_name,
            session_id: &session_id_for_response,
            source: start_source,
            program: home_program.as_deref(),
            env: &set_names,
            left_out: &left_out,
            held_back: false,
            cwd_left_out: false,
            asks_trust: false,
        });
    }

    // Drain any pending-live signals that were queued while this
    // agent was offline so they become input to the fresh session.
    // Mirrors `crate::spawn::spawn_agent_session`'s legacy drain so
    // wake-queued signals to v2 agents aren't silently lost on boot.
    //
    // Two-phase write per signal — body, settle, `\r` — same pattern
    // `DaemonInjectProvider::inject` and `heartbeat_launch::run_inject`
    // use. A single combined write would be treated as a multi-line
    // paste by the TUI input widget and the queued message would land
    // typed-but-not-sent.
    //
    // 0.37.0: drain under the spawn's key only. The 0.36.14 dual-key
    // (prefixed + bare-name fallback) drain is retired now that every
    // awareness-bus enqueue carries workspace context via signal.to;
    // both ends of the queue use the same `<project_id>:<bare>` key.
    let pending = pending_live::drain_for_agent(&req.agent_name);
    let pending_drained = pending.len();
    for signal in pending {
        let line = signal_format::inject_bytes(&signal);
        if let Err(e) = crate::workspace_msg::type_signal(&crate::session_lookup::LiveSession(session.clone()), &line) {
            log_debug!("[v2_spawn] a queued signal for {} wasn't typed in: {e}", req.agent_name);
        }
    }

    steps.step("after spawn");
    steps.finish(&req.agent_name, &session_id_for_response.to_string());
    let total_ms = __t_total.elapsed().as_secs_f64() * 1000.0;
    log_debug!(
        "[v2-perf] side=daemon SPAWN_SUMMARY session={} agent={} reused=false total_ms={:.3} lookup_ms={:.3} dpty_spawn_ms={:.3} pending_drained={}",
        session_id_for_response,
        req.agent_name,
        total_ms,
        lookup_ms,
        dpty_spawn_ms,
        pending_drained
    );

    if let Some(resolved) = canonical_resolved.as_ref() {
        if resolved.pending_session_discovery {
            k2_core::workspace::provider_resume::defer_adopt_discovered_session(
                resolved.provider.clone(),
                req.cwd.clone(),
            );
        }
    }

    let mut out = serde_json::json!({
        "sessionId": session_id_for_response.to_string(),
        "agentName": req.agent_name,
        "cols": req.cols,
        "rows": req.rows,
        "reused": false,
    });
    put_conversation_id(&mut out, conversation_id);
    // Echo the resolved backend NAME only when the caller asked for a sandbox
    // (accept-and-mark). Absent ⇒ no field ⇒ response byte-identical to
    // pre-seam. The UI must render this literal name — it is NOT a bool, so
    // `passthrough` can't be mistaken for real isolation.
    if let Some(name) = sandbox_echo {
        out["sandbox"] = serde_json::Value::String(name.to_string());
    }
    HandlerResult {
        status: "200 OK",
        body: out.to_string(),
    }
}

/// Runtime check for the `K2_SANDBOX` opt-in flag. Only compiled on a Linux
/// build with the microVM backend feature — on every other build the sandbox is
/// unavailable regardless of the env, so the check would be dead code.
#[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
fn k2_sandbox_enabled() -> bool {
    std::env::var("K2_SANDBOX")
        .map(|v| {
            let v = v.trim();
            !v.is_empty()
                && v != "0"
                && !v.eq_ignore_ascii_case("false")
                && !v.eq_ignore_ascii_case("off")
        })
        .unwrap_or(false)
}

/// Sandbox selection. Maps a requested-bool to a [`SandboxSpec`], or `None`
/// when a sandbox was requested and this build can't deliver one.
///
/// The microVM jail only materializes on a Linux build compiled with
/// `sandbox-microvm` AND with the `K2_SANDBOX` env flag enabled at runtime.
/// Everywhere else a request resolves to `None` and the caller refuses
/// (409): a requested sandbox never degrades to an unsandboxed spawn.
fn resolve_sandbox(requested: bool) -> Option<k2_core::terminal::SandboxSpec> {
    use k2_core::terminal::SandboxSpec;

    if !requested {
        return Some(SandboxSpec::Passthrough);
    }

    #[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
    {
        if k2_sandbox_enabled() {
            return Some(SandboxSpec::Microvm);
        }
    }

    log_debug!("[sandbox] requested but unavailable on this build/platform → refused");
    None
}

/// Pure decision for whether `/cli/sessions/v2/close` is allowed to
/// tear a session down.
///
/// GH#22: a remote (or local) client attached over the grid-WS holds
/// a live `ViewerRegistration`, so `subscriber_count > 0` means
/// "someone is watching this session right now". (2026-07-02 Bug 2:
/// the count is the explicit viewer registry, NOT events-channel
/// receivers — internal observers like the child-exit task used to
/// inflate the receiver count so it never reached zero, which made
/// this guard refuse EVERY un-forced close.) The age-out reaper
/// drives `/cli/sessions/v2/close`; if we let it unregister an
/// attached session, the last-`Arc` drop SIGHUPs the child out from
/// under the watching client. So when subscribers are attached we
/// REFUSE — unless the caller explicitly passed `force` (the operator
/// / deliberate-teardown escape hatch).
///
/// Returns `true` when the close should proceed, `false` when it must
/// be refused as still-attached.
fn close_allowed(subscriber_count: usize, force: bool) -> bool {
    force || subscriber_count == 0
}

/// Handler for `POST /cli/sessions/v2/close`.
///
/// Request body: `{"agent_name": "tab-<terminalId>", "force": false,
/// "reason": "tab_close"}`. (`force` is optional, defaults to `false`;
/// `reason` is optional — `"tab_close"` puts a `tab-*` name on the V23
/// closed list.)
/// Response: `{"closed": true|false[, "reason": "..."]}`.
///
/// Unregisters the session from `v2_session_map`. The last `Arc`
/// drop triggers `DaemonPtySession::drop`, which closes the PTY
/// master channel; alacritty's IO thread then exits, the child
/// receives SIGHUP, and the session is cleaned up.
///
/// **GH#22 reaper guard.** Before unregistering, we check the v2
/// session's live viewer count (the grid-WS `ViewerRegistration`
/// registry — see `DaemonPtySession::subscriber_count` for why it is
/// NOT the events channel's receiver count). If a client is still attached
/// (`subscriber_count > 0`) we DO NOT kill the session — we return
/// `{"closed": false, "reason": "session still has attached clients"}`
/// instead. This is defense-in-depth so NO reaper path (the renderer's
/// age-out reaper or any other caller) can reap a session a client is
/// watching, which is exactly what killed remote PTY sessions over
/// K2 Connect. Deliberate teardown can bypass the guard with
/// `"force": true`.
///
/// Called on deliberate tab removal (see A6 wiring in
/// `src/renderer/stores/tabs.ts::removeTab`) and by the age-out
/// reaper. Component unmount does NOT call this; the session survives
/// workspace swap + Tauri restart.
pub fn handle_v2_close(body: &[u8]) -> HandlerResult {
    #[derive(serde::Deserialize)]
    struct CloseRequest {
        agent_name: String,
        #[serde(default)]
        force: bool,
        /// Delete the durable workspace_tab_sessions row so reboot
        /// restart-recovery cannot revive this cell.
        #[serde(default)]
        clear_index: bool,
        /// Split-view V23: `"tab_close"` marks a deliberate user tab
        /// close. Only then (and only for `tab-*`) is the name put on the
        /// closed list that refuses an empty-command respawn.
        #[serde(default)]
        reason: Option<String>,
        /// 0.47.5: the workspace folder a client label (`"1"`) belongs to
        /// (`crate::client_label`). Without it a label counts only when one
        /// workspace has it live.
        #[serde(default)]
        cwd: Option<String>,
    }

    let mut req: CloseRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => {
            return HandlerResult {
                status: "400 Bad Request",
                body: format!(
                    r#"{{"error":"parse v2 CloseRequest: {}"}}"#,
                    e.to_string().replace('"', "'")
                ),
            }
        }
    };

    // 0.47.5: a client's label closes the sidecar it maps to.
    let label_project = req.cwd.as_deref().filter(|c| !c.trim().is_empty()).and_then(project_id_for_cwd);
    if let Some(key) = crate::client_label::resolve_for_close(&req.agent_name, label_project.as_deref()) {
        log_debug!("[daemon/v2-close] label={} → {key}", req.agent_name);
        req.agent_name = key;
    }

    // GH#22 guard: refuse to reap a session a client is attached to.
    // Look up first (without unregistering) so we can read the live
    // subscriber count from the session's own broadcast channel.
    if let Some(session) = v2_session_map::lookup_by_agent_name(&req.agent_name) {
        let subscribers = session.subscriber_count();
        if !close_allowed(subscribers, req.force) {
            log_debug!(
                "[daemon/v2-close] REFUSED close for agent={} — {} attached subscriber(s), no force flag (GH#22 reaper guard)",
                req.agent_name,
                subscribers,
            );
            return HandlerResult {
                status: "200 OK",
                body: serde_json::json!({
                    "closed": false,
                    "reason": "session still has attached clients",
                    "subscriberCount": subscribers,
                })
                .to_string(),
            };
        }
    }

    // The last chance to pair an agy chat: once closed, nothing ties its
    // Thread and name to the conversation it leaves in Chats.
    if let Some(session) = v2_session_map::lookup_by_agent_name(&req.agent_name) {
        crate::agy_pairing::look_now(&session.session_id.to_string(), chrono::Utc::now().timestamp_millis());
    }

    let removed = v2_session_map::unregister(&req.agent_name).is_some();
    if req.reason.as_deref() == Some("tab_close") && req.agent_name.starts_with("tab-") {
        CLOSED_TABS
            .lock()
            .record(&req.agent_name, std::time::Instant::now());
    }
    if req.clear_index {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match conn.execute(
            "DELETE FROM workspace_tab_sessions WHERE agent_name = ?1",
            rusqlite::params![req.agent_name],
        ) {
            Ok(n) if n > 0 => {
                log_debug!(
                    "[daemon/v2-close] cleared {n} tab-index row(s) for agent={}",
                    req.agent_name
                );
            }
            Err(e) => {
                log_debug!(
                    "[daemon/v2-close] clear_index failed agent={}: {e}",
                    req.agent_name
                );
            }
            _ => {}
        }
    }
    HandlerResult {
        status: "200 OK",
        body: serde_json::json!({ "closed": removed, "indexCleared": req.clear_index }).to_string(),
    }
}

/// What a person reads when they refresh a chat whose conversation K2
/// doesn't know yet (agy, Codex and others make it with the first message).
pub(crate) const REFRESH_NOT_YET: &str = concat!(
    "This chat can't be restarted yet: ",
    k2_core::product_name!(),
    " doesn't know its conversation. Send it a message, wait a minute and try again. It is still running."
);

/// Handler for `POST /cli/sessions/v2/refresh`.
///
/// One call, under [`canonical_spawn_lock`] for the sidecar key: kill the
/// live PTY, then spawn resume args from the `workspace_tab_sessions` row
/// ([`recovered_launch`]: strip a stored premint pair, splice resume of
/// `session_id`). Does not re-exec `--session-id`, does not mint a new
/// provider id, does not clear the tab row, and does not call
/// [`spawn_session`] (that lock is not reentrant). Pinned chat is a
/// different door.
pub fn handle_v2_refresh(body: &[u8]) -> HandlerResult {
    #[derive(serde::Deserialize)]
    struct RefreshRequest {
        agent_name: String,
        #[serde(default)]
        cwd: String,
        #[serde(default)]
        cols: Option<u16>,
        #[serde(default)]
        rows: Option<u16>,
    }

    let req: RefreshRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => {
            return HandlerResult {
                status: "400 Bad Request",
                body: format!(
                    r#"{{"error":"parse v2 RefreshRequest: {}"}}"#,
                    e.to_string().replace('"', "'")
                ),
            }
        }
    };
    if req.agent_name.is_empty() {
        return HandlerResult {
            status: "400 Bad Request",
            body: r#"{"error":"agent_name required"}"#.into(),
        };
    }

    // 0.47.1: a `k2 terminal spawn` key is never killed and re-run.
    if crate::terminal_spawn_once::is_spawn_key(&req.agent_name) {
        return crate::terminal_spawn_once::already_ran(&req.agent_name);
    }

    let spawn_lock = canonical_spawn_lock(&req.agent_name);
    let _spawn_guard = spawn_lock.lock();

    let existing = v2_session_map::lookup_by_agent_name(&req.agent_name);
    let cwd = if req.cwd.trim().is_empty() {
        existing
            .as_ref()
            .and_then(|s| s.cwd.as_ref())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        req.cwd.clone()
    };
    if cwd.trim().is_empty() {
        return HandlerResult {
            status: "400 Bad Request",
            body: r#"{"error":"cwd required"}"#.into(),
        };
    }

    // An agy chat K2 hasn't paired yet: its process may know by now.
    if let Some(session) = existing.as_ref() {
        crate::agy_pairing::look_now(&session.session_id.to_string(), chrono::Utc::now().timestamp_millis());
    }
    // An agent chat whose conversation K2 doesn't know: a restart would
    // begin an empty one, so it goes on running and the person is told.
    let unknown_conversation = existing.as_ref().and_then(|s| s.program.as_deref()).is_some_and(|p| {
        k2_core::workspace::provider_resume::provider_resume_for_command(p).is_some()
    });
    let not_yet = || HandlerResult {
        status: "409 Conflict",
        body: serde_json::json!({ "error": REFRESH_NOT_YET, "agent_name": req.agent_name }).to_string(),
    };

    // Resolve BEFORE kill. A missing row must not leave the cell dead,
    // and must not fall through to premint.
    let Some((cmd, args)) = recovered_launch(&req.agent_name, &cwd) else {
        if unknown_conversation {
            return not_yet();
        }
        return HandlerResult {
            status: "409 Conflict",
            body: serde_json::json!({
                "error": "sidecar refresh has no resumable session",
                "agent_name": req.agent_name,
            })
            .to_string(),
        };
    };
    let Some(provider_sid) = conversation_id_from_args(Some(&cmd), &args) else {
        if unknown_conversation {
            return not_yet();
        }
        return HandlerResult {
            status: "409 Conflict",
            body: serde_json::json!({
                "error": "sidecar refresh has no provider session id",
                "agent_name": req.agent_name,
            })
            .to_string(),
        };
    };
    // Premint (`--session-id`) starts a new conversation. Resume grammar
    // only. Refuse rather than re-exec a stored premint pair.
    if args.iter().any(|a| a == "--session-id") {
        return HandlerResult {
            status: "409 Conflict",
            body: serde_json::json!({
                "error": "sidecar refresh would re-exec --session-id",
                "agent_name": req.agent_name,
            })
            .to_string(),
        };
    }

    let (cols, rows) = match (req.cols.filter(|c| *c > 0), req.rows.filter(|r| *r > 0)) {
        (Some(c), Some(r)) => (c, r),
        _ => existing
            .as_ref()
            .map(|session| current_dims(session))
            .unwrap_or((default_cols(), default_rows())),
    };
    let (label, label_locked) = if let Some(session) = existing.as_ref() {
        let text = session.label();
        let locked = session.label_source() == k2_core::terminal::LabelSource::Locked;
        let empty = text.is_empty();
        (
            if empty { None } else { Some(text) },
            if empty && !locked { None } else { Some(locked) },
        )
    } else {
        (None, None)
    };

    if let Some(session) = existing {
        log_debug!(
            "[v2-refresh] kill agent={} pty={} resume={}",
            req.agent_name,
            session.session_id,
            provider_sid,
        );
        v2_session_map::unregister(&req.agent_name);
        session.kill();
    }

    // Command is set, so spawn will not call recovered_launch again and
    // will not call resolve_resume_chat_args_ex. Resume identity is
    // already on argv, so autoinject_premint_session_id does not mint.
    spawn_session_locked(SpawnRequest {
        agent_name: req.agent_name,
        cwd,
        command: Some(cmd),
        args: Some(args),
        exec_args: None,
        cols,
        rows,
        env: None,
        label,
        label_locked,
        sandbox: None,
        ephemeral_cwd: None,
        principal_key: None,
        quota_workspace: None,
        overlay: None,
        forced_session_id: None,
        attach_only: false,
        reuse_only: false,
        owner_env: HashMap::new(),
        opener: None,
        env_refs_are_data: false,
        audit_via: None,
        opened_by_person: false,
        opened_by_member: false,
        member_login: None,
    })
}

/// Read the current `{cols, rows}` from a session's alacritty Term.
/// Used to populate the response for a reused session so the caller
/// knows the actual dimensions after any pre-snap resize.
fn current_dims(session: &DaemonPtySession) -> (u16, u16) {
    use k2_core::terminal::Dimensions;
    let term_mutex = session.term();
    let term = term_mutex.lock();
    let cols = term.columns() as u16;
    let rows = term.screen_lines() as u16;
    (cols, rows)
}

/// Honor a spawn body's cols/rows against a live session (reuse path).
///
/// When the requested fit differs from the live PTY, store claimer
/// dims and apply via [`DaemonPtySession::apply_resize_now`] (sync:
/// pin clamp + same-dims skip, **no** trailing debounce) so the spawn
/// response and the next grid attach's initial snapshot are already
/// at the target size — even if a resize landed in the last ~120ms.
///
/// Serde defaults omit → 80×24. On **reuse**, applying that default
/// would shrink a measured live session when older/headless callers
/// re-POST without cols; so a body that is exactly VT 80×24 keeps the
/// live size when it differs. Fresh spawn still opens at 80×24 as the
/// true last-resort. Explicit non-default body always wins.
fn apply_spawn_fit(session: &std::sync::Arc<DaemonPtySession>, cols: u16, rows: u16) -> (u16, u16) {
    use std::sync::atomic::Ordering;

    let cols = cols.max(1);
    let rows = rows.max(1);
    let (cur_c, cur_r) = current_dims(session);

    // Omit / serde default on reuse: keep live geometry (do not
    // clobber a measured pane with VT last-resort).
    let is_vt_default = cols == default_cols() && rows == default_rows();
    if is_vt_default && (cur_c, cur_r) != (cols, rows) {
        if session.active_cols.load(Ordering::Relaxed) == 0
            || session.active_rows.load(Ordering::Relaxed) == 0
        {
            session.active_cols.store(cur_c, Ordering::Relaxed);
            session.active_rows.store(cur_r, Ordering::Relaxed);
        }
        log_debug!(
            "[v2-spawn] reuse keep-live (body is VT default 80×24) session={} live={}x{}",
            session.session_id,
            cur_c,
            cur_r,
        );
        return (cur_c, cur_r);
    }

    if (cols, rows) != (cur_c, cur_r) {
        // Intent first; apply_resize_now returns pin-clamped reality.
        session.active_cols.store(cols, Ordering::Relaxed);
        session.active_rows.store(rows, Ordering::Relaxed);
        let live = DaemonPtySession::apply_resize_now(session, cols, rows);
        // Refresh claimer dims from post-apply reality so a later
        // attach pre-snap does not re-target a pin-blocked size.
        session.active_cols.store(live.0, Ordering::Relaxed);
        session.active_rows.store(live.1, Ordering::Relaxed);
        log_debug!(
            "[v2-spawn] reuse pre-snap resize session={} {}x{} → {}x{} (live={}x{})",
            session.session_id,
            cur_c,
            cur_r,
            cols,
            rows,
            live.0,
            live.1,
        );
        return live;
    }
    if session.active_cols.load(Ordering::Relaxed) == 0
        || session.active_rows.load(Ordering::Relaxed) == 0
    {
        // Seed claimer dims so a subsequent grid attach pre-snap
        // has something to work with even when size was already correct.
        session.active_cols.store(cols, Ordering::Relaxed);
        session.active_rows.store(rows, Ordering::Relaxed);
    }
    current_dims(session)
}

/// Drop the map entry for `agent_name` only when it is still `exited`.
/// A refresh reuses the name for a newer PTY; this ChildExit must not
/// kill that process. Returns whether unregister ran.
pub(crate) fn unregister_if_same_session(agent_name: &str, exited: SessionId) -> bool {
    match v2_session_map::lookup_by_agent_name(agent_name) {
        Some(current) if current.session_id == exited => {
            v2_session_map::unregister(agent_name);
            true
        }
        Some(current) => {
            log_debug!(
                "[daemon/v2-exit] ChildExit agent={} exited={} kept live session={}",
                agent_name,
                exited,
                current.session_id,
            );
            false
        }
        None => false,
    }
}

/// Subscribe to a freshly-spawned session's alacritty events on a
/// detached tokio task and unregister on ChildExit only when the map
/// entry is still that session ([`unregister_if_same_session`]). The
/// unregister hook is what handles the DB cleanup — see
/// `v2_session_map::unregister`. Detached because
/// we don't have a JoinHandle to track and the task is short-lived
/// (only runs until the child dies, which terminates the underlying
/// broadcast channel and ends our `recv()` loop).
///
/// Holds a Weak reference to the session so the observer task
/// doesn't keep the Arc alive past the last legitimate holder. If
/// every other holder drops first, `Weak::upgrade()` returns None
/// and we exit silently.
///
/// 2026-07-02 (PTY-leak Bug 2): the events receiver this task holds
/// for the session's whole life is an INTERNAL observer — it must
/// never count as an attached viewer. That's guaranteed structurally:
/// `subscriber_count()` counts `attach_viewer()` registrations, not
/// events-channel receivers, so this task (and any future internal
/// `subscribe_events()` caller) can't re-inflate the viewer signal.
pub fn spawn_child_exit_observer(
    agent_name: String,
    session: std::sync::Arc<DaemonPtySession>,
    ephemeral_cwd: Option<PathBuf>,
    principal_key: Option<String>,
    // Workspace path when quota was acquired with a per-workspace ceiling.
    quota_workspace: Option<String>,
    // P4-H6: the per-session worker uid this cell holds (`Some` only for a
    // microVM cell the door allocated for). Freed back to the pool + its
    // per-session egress table removed in the ChildExit arm — the SINGLE
    // authoritative teardown point (fires on clean exit AND crash/OOM/kill-9), so
    // the uid + nft rule can never leak. `None` for every non-microVM session.
    cell_uid: Option<u32>,
    // Plan 4b v6: the workspace whose accept put the bypass pair on this
    // spawn, as the spawn itself resolved it. `None`: the spawn had no pair,
    // or the session was adopted (it didn't start now).
    bypass_workspace: Option<String>,
) {
    use k2_core::terminal::AlacEvent;
    // Capture the session id BEFORE downgrading so the teardown path can
    // revoke the scoped token + remove the per-cell socket even if every
    // strong ref is gone by the time ChildExit lands (#58 Phase 1).
    let session_id = session.session_id;
    // A2/B3b: capture the backend tier too, so the authoritative microVM
    // cgroup/NEWROOT cleanup can run on ChildExit even if every strong ref
    // is gone by then. Inert for the default Passthrough path. The variable
    // is only read inside the linux+feature-gated cleanup block below, so
    // it's unused on every other build — silence the warning there.
    #[cfg_attr(
        not(all(target_os = "linux", feature = "sandbox-microvm")),
        allow(unused_variables)
    )]
    let is_microvm = matches!(session.sandbox, k2_core::terminal::SandboxSpec::Microvm);
    // Plan 4b v6: a Claude session started with the bypass pair that stops
    // at start is told on its Thread.
    let start_watch = crate::start_exit_notice::Watch::for_spawn(&agent_name, bypass_workspace.as_deref(), &session.args);
    let weak = std::sync::Arc::downgrade(&session);
    drop(session);
    tokio::spawn(async move {
        // Re-acquire briefly to grab a receiver. If the session was
        // already dropped, exit — nothing to observe.
        let mut rx = match weak.upgrade() {
            Some(s) => s.subscribe_events(),
            None => return,
        };
        // Drop the temporary strong reference so we don't keep the
        // Arc alive ourselves; the receiver alone is enough.
        loop {
            match rx.recv().await {
                Ok(AlacEvent::ChildExit(status)) => {
                    log_debug!(
                        "[daemon/v2-exit] ChildExit observed for agent={} code={:?}",
                        agent_name,
                        status.code(),
                    );
                    // Flip the session's child_exited flag so any
                    // subsequent lookup_by_agent_name caller (the
                    // spawn-helper idempotency check, the agents
                    // running reaping pass) sees the dead state
                    // immediately. Without this, the small window
                    // between ChildExit and unregister could surface
                    // a stale Arc as "live" to a fast-following
                    // lookup. Fix is cheap; race is rare; bug class
                    // is high-impact.
                    if let Some(s) = weak.upgrade() {
                        s.mark_child_exited();
                        // Before it leaves the live map: a sidecar's Thread
                        // is found through it.
                        if let Some(w) = start_watch.as_ref() {
                            crate::start_exit_notice::on_child_exit(&agent_name, session_id, status.code(), w);
                        }
                    }
                    // Host-session durable index: clear null-sid orphans always;
                    // clear full api-% row when Grace (--final / done) is armed
                    // so GUI residual tabs / workspace_tab_sessions ghosts do
                    // not survive TUI exit (ChildExit often races Grace tick).
                    crate::sandbox_reaper::on_api_host_child_exit(&session_id, &agent_name);
                    // Refresh reuses agent_name for a new PTY before this
                    // ChildExit is observed. Unregister only when the map
                    // entry is still this session.
                    unregister_if_same_session(&agent_name, session_id);

                    // P3b — drop any per-session STREAM token for this session so
                    // a torn-down API session's grid/bytes token stops
                    // authorizing immediately (in-memory no-op for the vast
                    // majority of sessions that never minted one).
                    crate::stream_token::revoke_for_session(&session_id);

                    // F2 (sandbox API) — evict this session's response log +
                    // ownership entry so the in-memory maps don't accrete a key
                    // per spawn for the daemon's lifetime. In-memory no-op for
                    // any session that never spawned a sandbox cell.
                    // `session_id` is a SessionId here; the F2 maps key on its
                    // canonical string form (the same `sessionId` string
                    // `record_owner` stored at create time — SessionId::Display).
                    crate::sandbox_responses::evict(&session_id.to_string());

                    // COMPAT-58 (#58 Phase 1) — flag-gated teardown. Revoke the
                    // cell's scoped token (epoch bump → next call 403, no
                    // restart) and remove its per-cell socket so the accept
                    // loop stops. Default OFF → skipped → zero behavior change
                    // (no hook-sessions.json write, no socket touch).
                    #[cfg(unix)]
                    if crate::session_token::scoped_hooks_enabled() {
                        crate::session_token::revoke_session(&session_id);
                        let _ =
                            std::fs::remove_file(crate::cell_uds::cell_socket_path(&session_id));
                        log_debug!(
                            "[hook-scoped] revoked scoped token + removed UDS for session={}",
                            session_id
                        );
                    }

                    // A2/B3b — authoritative microVM teardown. The daemon is
                    // the authority; the worker only cleans up best-effort as a
                    // backstop. `cgroup.kill` (cgroup v2, kernel ≥5.14) atomically
                    // kills any survivors = real crash-containment. Gated on
                    // `is_microvm` so normal (Passthrough) sessions never stat
                    // these paths on teardown (default-OFF parity). Best-effort /
                    // ENOENT-tolerant throughout.
                    #[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
                    if is_microvm {
                        // The worker names its cgroup leaf + NEWROOT with the
                        // bare session id (k2-vmm-worker.rs); match it EXACTLY.
                        let sid = session_id.to_string();
                        let cg = format!("/sys/fs/cgroup/k2cells/{sid}");
                        // Kill any survivors first (cgroup v2, kernel ≥5.14) =
                        // real crash-containment, then rmdir the leaf. NOTE:
                        // `remove_dir_all` does NOT work on a cgroup dir (it
                        // tries to unlink the virtual control files and fails);
                        // rmdir is the correct call, and it only succeeds once
                        // the cgroup is empty. After a crash (`kill -9`) the
                        // killed tasks vacate the cgroup ASYNCHRONOUSLY, so the
                        // first rmdir can race with EBUSY — retry briefly until
                        // it's empty (or already gone). Best-effort throughout.
                        let _ = std::fs::write(format!("{cg}/cgroup.kill"), "1");
                        for attempt in 0..20u32 {
                            match std::fs::remove_dir(&cg) {
                                Ok(_) => break,
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                                Err(_) => {
                                    // re-assert the kill in case a task was mid-fork
                                    let _ = std::fs::write(format!("{cg}/cgroup.kill"), "1");
                                    if attempt < 19 {
                                        tokio::time::sleep(std::time::Duration::from_millis(100))
                                            .await;
                                    }
                                }
                            }
                        }
                        let _ = std::fs::remove_dir(format!("/run/k2cell-{sid}"));
                    }

                    // P3b — ephemeral workspace teardown. The `/v1/sandboxes`
                    // policy-resolver provisions a throwaway per-session cwd
                    // (`~/.k2/sandbox-sessions/<uuid>`) and stamps it here via
                    // `SpawnRequest::ephemeral_cwd`; remove it now the cell has
                    // exited so per-session disk doesn't accumulate. `None` for
                    // EVERY v2 caller (no stat, default-OFF parity); the path is
                    // daemon-minted (NEVER caller-supplied — `#[serde(skip)]`),
                    // so this can only ever delete a dir the daemon created.
                    // Best-effort / ENOENT-tolerant.
                    if let Some(dir) = ephemeral_cwd.as_ref() {
                        match std::fs::remove_dir_all(dir) {
                            Ok(_) => log_debug!(
                                "[v1-sandbox] removed ephemeral workspace {} for session={}",
                                dir.display(),
                                session_id
                            ),
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) => log_debug!(
                                "[v1-sandbox] WARN remove ephemeral workspace {} for session={} failed: {e}",
                                dir.display(),
                                session_id
                            ),
                        }
                    }

                    // P4-H4 — return this session's concurrent-cell QUOTA slot.
                    // This is the SINGLE authoritative teardown point: it fires
                    // on clean exit AND on crash/OOM/kill-9 (ChildExit always
                    // arrives), so a counted slot can never leak. `None` for
                    // EVERY non-API caller (no acquire happened) → no-op,
                    // default-OFF parity. Saturating in `sandbox_quota::release`.
                    if let Some(pk) = principal_key.as_ref() {
                        crate::sandbox_quota::release_in_workspace(pk, quota_workspace.as_deref());
                        log_debug!(
                            "[v1-sandbox] released concurrent-cell quota slot for principal={} ws={:?} session={}",
                            pk,
                            quota_workspace,
                            session_id
                        );
                    }

                    // P4-H6 — FREE the per-session worker uid back to the pool +
                    // REMOVE its per-session egress table. SAME authoritative
                    // point as the quota release / cgroup kill above: fires on
                    // clean exit AND on crash/OOM/kill-9, so the uid + nft rule
                    // can never leak, and the freed uid is reusable by the next
                    // spawn. `None` for every non-microVM session → no-op. Both
                    // are idempotent/saturating (the pool free is range-checked;
                    // the egress remove is `add table; delete table`), so a
                    // double-fire is harmless. Egress remove is best-effort —
                    // never block teardown on it.
                    if let Some(uid) = cell_uid {
                        let _ = crate::cell_egress::remove_egress_policy(uid);
                        crate::cell_uid_pool::free(uid);
                        log_debug!(
                            "[sandbox] P4-H6 freed per-session uid {uid} + removed egress table for session={}",
                            session_id
                        );
                    }
                    return;
                }
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    });
}

#[cfg(test)]
#[path = "v2_spawn_tests.rs"]
mod tests;
