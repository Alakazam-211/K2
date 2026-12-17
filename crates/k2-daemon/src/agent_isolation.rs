//! Agent Isolation M1, the daemon's half (`plan-agent-isolation-build-v1`
//! §3; owner decisions 2026-11-21). The kernel half (per-agent cgroups,
//! the exec helper, the Landlock fence) is `k2_core::agent_cgroup` and
//! `k2_core::agent_fence`.
//!
//! - **Spawn** ([`for_spawn`]): every terminal session of an agent runs in
//!   `agents/a-<workspace-id>/` when the box has the identity, and its
//!   passport is bound to that cgroup (`session_token`'s record).
//! - **Session socket** ([`check_socket_peer`]): a bound passport is
//!   accepted only from a process in its own agent's cgroup. Anything
//!   else: 403 `passport_wrong_cgroup` and an audit row naming both the
//!   passport's agent and the cgroup's.
//! - **Loopback TCP** ([`tcp_refusal`]): a TCP connection carries no peer
//!   process, so a bound passport is refused there (403
//!   `passport_needs_socket`, audit row), unless the request is the session
//!   socket's own forward ([`forward_to_tcp`]): the `k2` CLI in a session
//!   sends every passport request over the socket, marking the ones it
//!   used to send over TCP (`X-K2-Via-Tcp: 1`); the socket checks the
//!   cgroup, then hands the request to the TCP dispatcher, its head rebuilt
//!   around the one passport it validated, from a source port it recorded
//!   for that session ([`is_forward_from`]: no secret in any header). The
//!   same route code and guards as TCP, for every route.
//! - **whois** ([`handle_whois`], `GET /cli/agent-whois?pid=N`, owner
//!   only): which agent owns a process.
//! - **The fence switch** (`POST /cli/agent-access/set {toggle: "fence"}`,
//!   owner; an Admin may only turn it on): per agent, off by default.
//!
//! The claim is "labelled by agent" ([`k2_core::agent_cgroup::CLAIM`]),
//! with what a fenced agent can still reach said beside it: unless the
//! Unix-socket block enforces (the default where the kernel supports it), systemd's buses and the owner's tmux (kernel rows
//! 4, P2, P7). Never "cannot be forged" while that holds.

use std::path::{Path, PathBuf};

// `Decision` is read by the Unix-only paths below.
#[cfg_attr(windows, allow(unused_imports))]
use k2_core::agent_cgroup::{self, Decision, PeerAgent, SessionIsolation};
use k2_core::log_debug;
use k2_core::session::SessionId;

/// The owner-only whois route.
pub const WHOIS_ROUTE: &str = "/cli/agent-whois";
/// The CLI's mark on a request it used to send over loopback TCP.
pub const VIA_TCP_HEADER: &str = "x-k2-via-tcp";

// ── git a fenced agent asks K2 to run ───────────────────────

/// The refusal code when a fenced agent's passport asks K2 to run git in
/// its workspace (a write, a worktree, the commit context). It can't be
/// requested: the agent runs git itself, in its own terminal, inside its
/// fence.
pub const FENCED_GIT: &str = "fenced_agent_git";

/// The words of [`FENCED_GIT`] for `what` (`stage`, `a worktree` …).
pub fn fenced_git_hint(what: &str) -> String {
    format!(
        "this agent's folder fence is on, so {} doesn't run git for it ({what}); run git in the agent's own terminal, inside its fence",
        k2_core::brand::PRODUCT_NAME
    )
}

/// Does any workspace have its folder fence on? An unreadable table counts
/// as yes (as [`workspace_and_fence`] reads a fence).
pub fn any_fenced() -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM projects WHERE TRIM(isolation_mode) != 'off'", [], |r| r.get::<_, i64>(0)).map_or(true, |n| n > 0)
}

/// Is `ws` (a passport's workspace) fenced? An unreadable fence counts as
/// fenced ([`workspace_and_fence`]).
pub fn is_fenced(ws: &str) -> bool {
    workspace_and_fence(ws).1
}

/// The cell socket's git routes K2 answers by running git in the
/// workspace: every write (stage, unstage, stage-all, commit, discard,
/// init). Reads (snapshot, diff) are gix; notes and open-changes run no git.
pub const AGENT_GIT_WRITES: &[&str] =
    &["/cli/git/stage", "/cli/git/unstage", "/cli/git/stage-all", "/cli/git/commit", "/cli/git/discard", "/cli/git/init"];

/// 403 [`FENCED_GIT`] when a fenced agent's passport (workspace `ws`)
/// asks for one of [`AGENT_GIT_WRITES`]; `None` otherwise.
pub fn fenced_git_write_refusal(path: &str, ws: &str) -> Option<crate::cli_response::CliResponse> {
    if !AGENT_GIT_WRITES.contains(&path) || !is_fenced(ws) {
        return None;
    }
    let what = path.trim_start_matches("/cli/git/");
    Some(fenced_git_response(what))
}

/// 403 [`FENCED_GIT`] when this request carries a fenced agent's passport
/// (the request-bound principal, else the server's stamp on `params`):
/// for routes a person reaches but a passport might too (the commit
/// context, the create-worktree route, the work-item delegate). `None`:
/// a person's request, or an unfenced agent's.
pub fn fenced_passport_refusal(params: Option<&std::collections::HashMap<String, String>>, what: &str) -> Option<crate::cli_response::CliResponse> {
    let ws = crate::caller_workspace::request_principal().map(|p| p.workspace_uuid).or_else(|| {
        params
            .filter(|p| p.contains_key(crate::caller_workspace::PRINCIPAL_BOUND_KEY))
            .and_then(|p| p.get("project_id").cloned())
    })?;
    is_fenced(&ws).then(|| fenced_git_response(what))
}

/// The 403 body for [`FENCED_GIT`].
pub fn fenced_git_response(what: &str) -> crate::cli_response::CliResponse {
    crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": fenced_git_hint(what), "code": FENCED_GIT }).to_string(),
    }
}

// ── spawn ─────────────────────────────────────────────────────────────

/// The agent's workspace folder and whether its owner turned the folder
/// fence on (`projects.isolation_mode`, migration 0323).
pub fn workspace_and_fence(ws: &str) -> (Option<PathBuf>, bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row = conn.query_row("SELECT path, isolation_mode FROM projects WHERE id = ?1", [ws], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)));
    match row {
        // M2 review L2: anything but `off` is fenced (a later mode name is never
        // read as no fence).
        Ok((path, mode)) => (Some(PathBuf::from(path)), mode.trim() != "off"),
        Err(rusqlite::Error::QueryReturnedNoRows) => (None, false),
        // A database error never reads as "no fence".
        Err(e) => {
            log_debug!("[agents] WARN workspace {ws}: its fence can't be read ({e}); treated as fenced");
            (None, true)
        }
    }
}

// ── what the daemon reads for an agent (M2, v2 §1.5 S0) ──────────────

/// Agent `ws`'s reach: its home, K2's home, workspace, temp dir and
/// whether its fence is on. No home folder: refused (review L1, never open).
struct Reach {
    home: PathBuf,
    k2_home: PathBuf,
    workspace: PathBuf,
    tmp: Option<PathBuf>,
    fenced: bool,
}

impl Reach {
    fn of(ws: &str, what: &str) -> Result<Reach, crate::cli_response::CliResponse> {
        let ws = ws.trim();
        let (workspace, fenced) = workspace_and_fence(ws);
        let Some(home) = k2_core::paths::home_dir() else {
            return Err(out_of_reach_response(ws, what, None, "this server has no home folder to check the path against".into()));
        };
        let k2_home = k2_core::paths::k2_home();
        let tmp = agent_cgroup::valid_ws(ws).then(|| k2_home.join("agents").join(ws).join("tmp"));
        // No row for the caller's workspace: nothing is its own.
        let workspace = workspace.unwrap_or_else(|| PathBuf::from("/nonexistent-k2-workspace"));
        Ok(Reach { home, k2_home, workspace, tmp, fenced })
    }

    fn view(&self) -> k2_core::agent_fence::AgentReach<'_> {
        k2_core::agent_fence::AgentReach {
            home: &self.home,
            k2_home: &self.k2_home,
            workspace: &self.workspace,
            tmp_dir: self.tmp.as_deref(),
            fenced: self.fenced,
        }
    }
}

/// 403 `path_out_of_reach` (audited).
fn out_of_reach_response(ws: &str, what: &str, path: Option<&Path>, why: String) -> crate::cli_response::CliResponse {
    let shown = path.map(|p| p.display().to_string()).unwrap_or_else(|| "-".into());
    audit_refusal("agent.path_out_of_reach", ws, "-", &format!("{what}: {shown}"), "daemon");
    crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": {
                "code": "path_out_of_reach",
                "hint": format!("{why}, so {} won't {what} it for an agent. Copy what you mean to share into your workspace first. It can't be requested.", k2_core::brand::PRODUCT_NAME),
                "path": shown,
            },
        })
        .to_string(),
    }
}

/// The refusal when the daemon would read `paths` for agent `ws` (to hand
/// them to an inbox, publish or ship them) and one is outside the agent's
/// reach ([`k2_core::agent_fence::reach_refusal`]): 403 `path_out_of_reach`
/// naming the path, audited. `None`: every path is the agent's to read.
pub fn reach_refusal(ws: &str, paths: &[PathBuf], what: &str) -> Option<crate::cli_response::CliResponse> {
    let reach = match Reach::of(ws, what) {
        Ok(r) => r,
        Err(resp) => return Some(resp),
    };
    let v = reach.view();
    let (path, why) = paths.iter().find_map(|p| k2_core::agent_fence::reach_refusal(&v, p).map(|w| (p, w)))?;
    Some(out_of_reach_response(ws.trim(), what, Some(path), why))
}

/// Files the daemon read for an agent, each from the handle it checked
/// (review F3), copied into a folder only the daemon writes
/// (`~/.k2/run/agent-reads/<uuid>/<n>/<file name>`, 0700). The copies keep
/// the files' names; the folder goes when this is dropped.
pub struct AgentSnapshot {
    dir: PathBuf,
    pub paths: Vec<PathBuf>,
}

impl Drop for AgentSnapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Open each of `paths` once for agent `ws`, check the file it opened
/// ([`k2_core::agent_fence::open_for_agent`]) and copy it from that handle
/// into an [`AgentSnapshot`]: whatever the daemon then reads is what was
/// checked, whatever the agent does to the names afterwards.
#[cfg(unix)]
pub fn snapshot_for_agent(ws: &str, paths: &[PathBuf], what: &str) -> Result<AgentSnapshot, crate::cli_response::CliResponse> {
    use std::os::unix::fs::DirBuilderExt;
    let reach = Reach::of(ws, what)?;
    let v = reach.view();
    let dir = reach.k2_home.join("run").join("agent-reads").join(uuid::Uuid::new_v4().to_string());
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| crate::cli_response::CliResponse::internal_error(format!("the daemon's read folder: {e}")))?;
    let mut snap = AgentSnapshot { dir, paths: Vec::with_capacity(paths.len()) };
    for (n, p) in paths.iter().enumerate() {
        let (mut f, _real) = k2_core::agent_fence::open_for_agent(&v, p).map_err(|why| out_of_reach_response(ws.trim(), what, Some(p), why))?;
        let name = p.file_name().map(|s| s.to_os_string()).unwrap_or_else(|| "attachment".into());
        let slot = snap.dir.join(n.to_string());
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&slot)
            .map_err(|e| crate::cli_response::CliResponse::internal_error(format!("the daemon's read folder: {e}")))?;
        let copy = slot.join(name);
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&copy)
            .map_err(|e| crate::cli_response::CliResponse::internal_error(format!("copy {}: {e}", p.display())))?;
        std::io::copy(&mut f, &mut out).map_err(|e| crate::cli_response::CliResponse::internal_error(format!("copy {}: {e}", p.display())))?;
        snap.paths.push(copy);
    }
    Ok(snap)
}

/// Windows has no fence: the reach check by name, and the files as given.
#[cfg(not(unix))]
pub fn snapshot_for_agent(ws: &str, paths: &[PathBuf], what: &str) -> Result<AgentSnapshot, crate::cli_response::CliResponse> {
    if let Some(resp) = reach_refusal(ws, paths, what) {
        return Err(resp);
    }
    Ok(AgentSnapshot { dir: PathBuf::new(), paths: paths.to_vec() })
}

/// The isolation for a new terminal session of workspace `ws` (`cwd` when
/// the workspace has no row), binding its passport to the agent's cgroup
/// when the session gets the identity and has a passport (`minted`).
pub fn for_spawn(sid: &SessionId, ws: &str, cwd: &str, passthrough: bool, minted: bool) -> Option<SessionIsolation> {
    let ws = ws.trim();
    if ws.is_empty() {
        return None;
    }
    let (path, fence) = workspace_and_fence(ws);
    let workspace = path.unwrap_or_else(|| PathBuf::from(cwd));
    let iso = agent_cgroup::intent(ws, passthrough, fence, Some(Path::new(&workspace)))?;
    // The agents table: a session start checks it, at most once a minute
    // (review F1).
    crate::agent_isolation_nft::poke_limited("a session started");
    if iso.identity && minted && !crate::session_token::bind_agent_cgroup(sid, &iso.ws, iso.root_placed, iso.scope.is_some()) {
        log_debug!("[agents] session={sid}: no passport record to bind to agent {}", iso.ws);
    }
    Some(iso)
}

/// Tell a session's fence what its view takes by name
/// ([`SessionIsolation::given`]): the `PATH` and login homes of `owner_env`
/// (the environment a person set, [`crate::agent_runtime_choice`]) and of the
/// login K2 chose for the start. Both spawn doors call it right before the
/// session starts; without it the view has the server's own names only.
pub fn give(iso: Option<&mut SessionIsolation>, owner_env: &std::collections::HashMap<String, String>, login: Option<&[(String, String)]>) {
    let Some(iso) = iso else { return };
    let homes = k2_core::agent_fence::login_home_vars();
    let named = |k: &str| k == "PATH" || homes.contains(&k);
    iso.given = owner_env.iter().filter(|(k, _)| named(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    for (k, v) in login.unwrap_or(&[]).iter().filter(|(k, _)| homes.contains(&k.as_str())) {
        iso.given.insert(k.clone(), v.clone());
    }
}

/// Review F1: a `k2 job` run of workspace `ws` (selector `run_sid`) gets
/// what the agent's terminals get: its processes start through the exec
/// helper (the agent's cgroup; the fence when on), and when the box has the
/// identity its passport is bound to that cgroup and it gets a session
/// socket of its own (`K2_HOOK_SOCK` into `env`), since a bound passport
/// never works over TCP. `Ok(None)`: as before (no identity, no fence).
/// `Err`: the run doesn't start (never a job outside what was promised).
#[cfg(unix)]
pub fn for_job(run_sid: &str, ws: &str, root: &Path, env: &mut std::collections::HashMap<String, String>) -> Result<Option<SessionIsolation>, String> {
    let ws = ws.trim();
    let (path, fence) = workspace_and_fence(ws);
    let workspace = path.unwrap_or_else(|| root.to_path_buf());
    let Some(iso) = agent_cgroup::intent(ws, true, fence, Some(&workspace)) else { return Ok(None) };
    if iso.identity {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::cell_uds::cells_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("the job's session socket folder: {e}"))?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("the job's session socket folder: {e}"))?;
        let sock = job_socket(run_sid);
        let _ = std::fs::remove_file(&sock);
        let listener = std::os::unix::net::UnixListener::bind(&sock).map_err(|e| format!("the job's session socket: {e}"))?;
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("the job's session socket: {e}"))?;
        // The kernel checks: the run's new socket is listed for its agent
        // before the run starts (no-op while they aren't in use).
        crate::agent_isolation_kernel::allow_hook_for(ws, run_sid);
        let rt = crate::rt::handle().ok_or("no runtime for the job's session socket")?;
        let _g = rt.enter();
        crate::cell_server::serve_cell_at(run_sid.to_string(), sock.clone(), listener, None);
        env.insert("K2_HOOK_SOCK".into(), sock.to_string_lossy().into_owned());
        if !crate::session_token::bind_agent_cgroup_sid(run_sid, ws, iso.root_placed, iso.scope.is_some()) {
            return Err("the job's passport is gone".into());
        }
    }
    Ok(Some(iso))
}

/// Review F10: bind a re-minted passport (adoption after the store was
/// lost) when the session's process is in its own agent's cgroup now.
pub fn bind_from_live_cgroup(sid: &SessionId, pid: u32, ws: Option<&str>) {
    let (Some(ws), Ok(a)) = (ws.map(str::trim).filter(|w| !w.is_empty()), agent_cgroup::availability()) else { return };
    match agent_cgroup::cgroup_of_pid(pid).map(|p| agent_cgroup::with_owner(a.classify(&p), pid)) {
        Ok(peer) if peer.ws() == Some(ws) => {
            // M1b: a root-owned cgroup means the root helper placed it.
            let root_owned = matches!(peer, PeerAgent::Agent { root_owned: true, .. });
            let scoped = matches!(&peer, PeerAgent::Agent { cgroup, .. } if k2_core::agent_scope::classify_scope(cgroup).is_some());
            if crate::session_token::bind_agent_cgroup(sid, ws, root_owned, scoped) {
                log_debug!("[agents] session={sid}: the re-minted passport is bound to agent {ws} (its live cgroup)");
            }
        }
        Ok(peer) => log_debug!("[agents] session={sid}: re-minted passport left unbound: the session is in {}", peer.describe()),
        Err(e) => log_debug!("[agents] session={sid}: re-minted passport left unbound: {e}"),
    }
}

/// Why a live session's `k2` calls can't work any more: its passport is
/// bound to its agent's cgroup, but the session's program is not where that
/// passport counts from (it was moved out, by the root helper or anything
/// else). `None` when they work, or when it can't be told (identity off,
/// no binding, the process gone). A heartbeat's session is started again
/// rather than woken into a session whose every call is refused.
pub fn identity_lost(session: &k2_core::terminal::DaemonPtySession) -> Option<String> {
    // Record mode refuses none of its calls: nothing is lost.
    if k2_core::agent_walls::recording() {
        return None;
    }
    let (ws, root_placed, scoped) = crate::session_token::agent_binding_of_session(&session.session_id.to_string())?;
    let a = agent_cgroup::availability().ok()?;
    let pid = u32::try_from(session.child_pid()?).ok()?;
    let peer = agent_cgroup::with_owner(a.classify(&agent_cgroup::cgroup_of_pid(pid).ok()?), pid);
    identity_lost_for(&ws, root_placed, scoped, &peer)
}

/// [`identity_lost`]'s decision (pure, for tests).
pub fn identity_lost_for(ws: &str, root_placed: bool, scoped: bool, peer: &PeerAgent) -> Option<String> {
    if matches!(peer, PeerAgent::Unknown { .. }) {
        return None;
    }
    match agent_cgroup::decide(Some(agent_cgroup::Bound { ws, root_placed, scoped }), peer) {
        Decision::Allow => None,
        Decision::Refuse { detail } => Some(detail),
    }
}

/// Review F1: a workspace's published `--cmd` service runs in its agent's
/// cgroup and under its fence (no passport: services don't call the daemon).
pub fn for_service(ws: &str, cwd: &Path) -> Option<SessionIsolation> {
    let (path, fence) = workspace_and_fence(ws.trim());
    let workspace = path.unwrap_or_else(|| cwd.to_path_buf());
    agent_cgroup::intent(ws, true, fence, Some(&workspace))
}

/// M1b, at boot: the root helper places agent sessions in root-owned
/// cgroups when it serves `agents place` (protocol 19 and
/// `namespaces.agentcg`). Otherwise the reason, shown in `/boot-status`:
/// the daemon places them itself (traceable only, identity unavailable).
pub fn register_root_placement() {
    // Held terminals are freed through the root helper's `agents empty`.
    k2_core::agent_pty_hold::set_empty(empty_scope);
    register_root_placement_inner();
    // Fenced sessions' terminal devices follow the placement just decided.
    refresh_terminal_devices(&crate::root_helper::state());
}

fn register_root_placement_inner() {
    if agent_cgroup::switch_off() {
        agent_cgroup::set_no_placer(format!("the emergency off-switch ({}=0)", agent_cgroup::ENV_SWITCH));
        return;
    }
    // B4 first: a scope per session when the helper serves it and its
    // slices are set up (`agents layout`). Else M1b as before.
    let scopes_off = match register_scope_placement() {
        Ok(()) => return,
        Err(why) => {
            log_debug!("[agents] agent scopes not used: {why}");
            why
        }
    };
    if let Err(why) = agent_cgroup::availability() {
        // Scope mode leaves the unit undelegated (no agents' leaf): say why
        // the scopes aren't placed, not why there is no leaf.
        let why = if k2_core::agents_leaf::scope_mode() {
            format!("agent scopes are not placed ({scopes_off}); with scopes turned on the daemon's unit is not delegated, so there is no agents' leaf to fall back to")
        } else {
            why
        };
        agent_cgroup::set_no_placer(why);
        return;
    }
    let st = crate::root_helper::state();
    if !agentcg_ok(&st) {
        let why = crate::root_helper::helper_needed(
            "placing agent sessions in root-owned cgroups (agent identity)",
            k2_root_proto::version::AGENTCG_MIN_PROTOCOL,
            &st,
        );
        log_debug!("[agents] identity unavailable: {why}");
        agent_cgroup::set_no_placer(why);
        return;
    }
    // The helper must take this daemon for the box's registered one (its
    // unit's main process, a system unit, the agents' leaf delegated).
    if let Err(e) = crate::root_helper::call(&["agents".to_string(), "check".to_string()], None) {
        let why = format!("the root helper won't place this daemon's sessions: {e}");
        log_debug!("[agents] identity unavailable: {why}");
        agent_cgroup::set_no_placer(why);
        return;
    }
    agent_cgroup::set_placer(Box::new(|ws: &str, pid: u32, start: u64| {
        let argv = vec!["agents".to_string(), "place".to_string(), ws.to_string(), pid.to_string(), start.to_string()];
        let out = crate::root_helper::call(&argv, None)?;
        let v: serde_json::Value = serde_json::from_slice(&out).map_err(|e| format!("agents place: not JSON: {e}"))?;
        v["cgroup"].as_str().map(str::to_string).ok_or_else(|| format!("agents place: no cgroup in {v}"))
    }));
    log_debug!("[agents] identity on: the root helper places agent sessions in root-owned cgroups");
    rehome_self_placed_survivors();
}

/// M1b, at a start where the root helper places sessions: sessions an
/// earlier start placed itself (no root helper then; their passports bound
/// to their agent) lived through the restart in K2-user-owned `a-<ws>`
/// cgroups. The helper empties such a cgroup into the shared leaf at that
/// agent's next placed start, and from there every `k2` call of those
/// sessions was refused ("presented from no agent cgroup"): a heartbeat's
/// own session, woken in place at every fire, failed every fire. They move
/// aside into `s-<ws>` first, still their agent's (see
/// `agent_cgroup::SURVIVOR_PREFIX`), before any spawn.
fn rehome_self_placed_survivors() {
    let s = k2_core::agents_leaf::rehome_self_placed();
    if !s.moved.is_empty() {
        let detail = format!("{} process(es) of sessions placed without the root helper moved aside into their agents' s-<ws> cgroups", s.moved.len());
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("agent.survivors_moved_aside", "daemon", detail.clone(), "boot", "-", "cli"));
        log_debug!("[agents] {detail}: {:?}", s.moved);
    }
    if !s.failed.is_empty() {
        // Said loudly: the root helper will empty these into the shared
        // leaf, and those sessions' passports stop working.
        eprintln!("k2-daemon: WARNING: agent sessions placed without the root helper could not be moved aside ({:?}); restart them", s.failed);
        log_debug!("[agents] WARN survivors not moved aside: {:?}", s.failed);
    }
}

/// B4: the root helper serves `agents scope` (protocol 19 and
/// `namespaces.agentscope`) and `agents layout` says the slices and
/// anchors are ready (and a transient unit of the server user's own is
/// refused, P1). Then every isolated process gets its own scope.
fn register_scope_placement() -> Result<(), String> {
    let mut state = k2_core::agent_scope::BoxState::default();
    let r = scope_placement_inner(&mut state);
    if let Err(why) = &r {
        state.why_off = Some(why.clone());
        k2_core::agent_walls::set_mode(k2_core::agent_walls::Mode::Off, Some(why.clone()));
    }
    // R4: the reason, the P1 answer and the old-layout sessions go to
    // `/boot-status` and the doctor, not only the debug log.
    k2_core::agent_scope::set_box_state(state);
    r
}

fn scope_placement_inner(state: &mut k2_core::agent_scope::BoxState) -> Result<(), String> {
    // The owner turns scopes on (`k2 agent isolation layout on`, with this
    // computer's owner check); never on by itself.
    match k2_core::agent_scope::owner_choice() {
        k2_core::agent_scope::OwnerChoice::On => {}
        k2_core::agent_scope::OwnerChoice::Off => {
            teardown_at_boot();
            return Err(WHY_OFF_BY_OWNER.to_string());
        }
        // 0.47.1 walls: record mode where our provisioning's marker is and
        // the root helper serves record scopes; otherwise off as before.
        k2_core::agent_scope::OwnerChoice::NotSet => {
            let v = crate::agent_walls_record::start_with(&crate::agent_walls_record::Live)
                .map_err(|why| format!("{} (record mode: {why})", why_off_not_turned_on()))?;
            note_layout(state, &v);
            k2_core::agent_walls::set_mode(k2_core::agent_walls::Mode::Record, None);
            install_scope_caller();
            log_debug!("[agents] walls record mode: every agent session gets its own scope; what the walls would refuse is recorded, nothing is refused");
            state.old_layout = running_in_old_layout(&v);
            *PENDING_ADOPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
            return Ok(());
        }
    }
    let st = crate::root_helper::state();
    if !agentscope_ok(&st) {
        return Err(scope_helper_needed(&st));
    }
    let v = layout_now()?;
    note_layout(state, &v);
    layout_ready(&v)?;
    k2_core::agent_walls::set_mode(k2_core::agent_walls::Mode::Enforce, None);
    install_scope_caller();
    log_debug!("[agents] identity on: the root helper places each agent session, job run and service in its own scope");
    // The box-run adopt rows (2026-11-24): this runs before the main
    // database opens, and an agent's fence is read from it. So the
    // survivors are recognised in the old layout until the database is up,
    // and adopted then ([`adopt_after_db`]), each by the fence it really has.
    state.old_layout = running_in_old_layout(&v);
    *PENDING_ADOPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
    Ok(())
}

/// The layout whose survivors wait for [`adopt_after_db`].
static PENDING_ADOPT: std::sync::Mutex<Option<serde_json::Value>> = std::sync::Mutex::new(None);

/// Boot, right after the main database opens: adopt the survivors the
/// layout listed at [`register_root_placement`]; the agents left in the old
/// layout (and why) replace the boot list.
pub fn adopt_after_db() {
    // 0.47.1 walls: record mode's one owner notice needs the database.
    crate::agent_walls_record::notice_after_db();
    let Some(v) = PENDING_ADOPT.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let left = adopt_survivors(&v);
    if let Some(mut st) = k2_core::agent_scope::box_state() {
        st.old_layout = left;
        k2_core::agent_scope::set_box_state(st);
    }
}

/// An agent's fence for adoption: read from the database, and fenced when
/// it can't be read (a fenced slice only narrows the port rules; reading
/// an agent as open by mistake would widen them).
fn fence_for_adopt(ws: &str) -> bool {
    let Some(db) = k2_core::db::try_shared() else {
        log_debug!("[agents] WARN adopt {ws}: the database isn't open; adopted as fenced");
        return true;
    };
    let conn = db.lock();
    match conn.query_row("SELECT isolation_mode FROM projects WHERE id = ?1", [ws], |r| r.get::<_, String>(0)) {
        Ok(mode) => mode.trim() != "off",
        Err(e) => {
            log_debug!("[agents] WARN adopt {ws}: its fence can't be read ({e}); adopted as fenced");
            true
        }
    }
}

/// Why scopes are off when the owner turned them off.
pub const WHY_OFF_BY_OWNER: &str = "turned off by the owner";

/// Why scopes are off when the owner never turned them on.
pub fn why_off_not_turned_on() -> String {
    format!("not turned on ({} agent isolation layout on)", k2_core::brand::CLI_NAME)
}

/// The helper is too old (or missing) for scopes: the words for it.
pub fn scope_helper_needed(st: &crate::root_helper::RootHelperState) -> String {
    crate::root_helper::helper_needed("a root-owned scope per agent session", k2_root_proto::version::AGENTSCOPE_MIN_PROTOCOL, st)
}

/// `agents layout` now (report only).
pub fn layout_now() -> Result<serde_json::Value, String> {
    let out = crate::root_helper::call(&["agents".to_string(), "layout".to_string()], None)?;
    serde_json::from_slice(&out).map_err(|e| format!("agents layout: not JSON: {e}"))
}

/// The layout's P1 answer and `kernel.pid_max`, for `/boot-status`.
pub fn note_layout(state: &mut k2_core::agent_scope::BoxState, v: &serde_json::Value) {
    state.p1 = v["p1"].as_str().map(str::to_string);
    state.pid_max = v["pidMax"].as_u64();
    let err = probe_error(v);
    if let Some(e) = &err {
        log_debug!("[agents] WARN the terminal device program doesn't load here ({e}): fenced sessions get the shared mode");
    }
    *DEVICE_PROBE_ERR.lock().unwrap_or_else(|e| e.into_inner()) = err;
}

/// Every isolated process gets its own scope from now on (boot, or the
/// owner's `k2 agent isolation layout on`).
pub fn install_scope_caller() {
    k2_core::agent_scope::set_caller(Box::new(|argv: &[String]| {
        let out = crate::root_helper::call(argv, None)?;
        serde_json::from_slice(&out).map_err(|e| format!("agents {}: not JSON: {e}", argv.get(1).map(String::as_str).unwrap_or("")))
    }));
}

/// Pure: when the owner turns scopes on while the server runs, the agents
/// whose sessions are running in the old layout (`agents layout`'s
/// `survivors`): they keep their place, and are recognised there, until
/// they end; their next start gets a scope. Nothing is adopted.
pub fn running_in_old_layout(layout: &serde_json::Value) -> Vec<(String, String)> {
    layout["survivors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["ws"].as_str())
        .map(|ws| (ws.to_string(), "running since before scopes were turned on; it gets a scope at its next start".to_string()))
        .collect()
}

/// Pure: the owner's setting is off and `agents layout` shows slices or
/// anchors `agents setup` made, with no scope live: time for `agents
/// teardown`.
pub fn teardown_due(layout: &serde_json::Value) -> bool {
    let set_up = |key: &str, field: &str| layout[key].as_object().is_some_and(|m| m.values().any(|x| x[field].as_bool() == Some(true)));
    let live = layout["scopes"].as_array().map_or(0, Vec::len);
    (set_up("slices", "present") || set_up("anchors", "active")) && live == 0
}

/// Boot with the owner's setting off: the slices are removed once no scope
/// is live (`k2 agent isolation layout off` leaves them while unfenced
/// sessions still run in scopes). Logged; never stops the boot.
fn teardown_at_boot() {
    let st = crate::root_helper::state();
    if !agentscope_ok(&st) {
        return;
    }
    let v = match layout_now() {
        Ok(v) => v,
        Err(e) => {
            log_debug!("[agents] scopes are off (the owner's setting); agents layout: {e}");
            return;
        }
    };
    if !teardown_due(&v) {
        return;
    }
    match crate::root_helper::call(&["agents".to_string(), "teardown".to_string()], None) {
        Ok(out) => log_debug!("[agents] scopes are off (the owner's setting) and none is live: agents teardown: {}", String::from_utf8_lossy(&out)),
        Err(e) => log_debug!("[agents] WARN scopes are off (the owner's setting); agents teardown: {e} (tried again at the next start)"),
    }
}

/// M4 (review R1): sessions that lived through an update in a root-owned
/// old-layout cgroup (`<unit>/agents/a-<ws>`, placed by the M1b helper)
/// move into one new scope per agent; the helper refuses a cgroup the
/// server user owns (a process could have been put there). The kind is the
/// agent's fence now: a slice only narrows the port rules, it never means
/// "this process is fenced". Returns the agents whose sessions stay in the
/// old layout ("old layout, not adopted": they keep running where they are
/// and get a scope at their next start), with why.
fn adopt_survivors(layout: &serde_json::Value) -> Vec<(String, String)> {
    let mut left = Vec::new();
    for s in layout["survivors"].as_array().into_iter().flatten() {
        let Some(ws) = s["ws"].as_str() else { continue };
        if s["adoptable"].as_bool() != Some(true) {
            left.push((ws.to_string(), format!("its old cgroup is not root's (owner uid {})", s["owner"])));
            continue;
        }
        let fenced = fence_for_adopt(ws);
        let plan = match k2_core::agent_scope::ScopePlan::new(fenced) {
            Ok(p) => p,
            Err(e) => {
                left.push((ws.to_string(), e));
                continue;
            }
        };
        let kind = plan.kind().as_str().to_string();
        match crate::root_helper::call(&["agents".into(), "adopt".into(), ws.to_string(), plan.id.clone(), kind], None) {
            Ok(out) => {
                log_debug!("[agents] survivors of agent {ws} adopted into a scope: {}", String::from_utf8_lossy(&out));
                // N4: what wasn't moved keeps running outside a scope; listed,
                // so its sessions don't lose their identity with no line.
                if let Some(why) = partly_adopted(&out) {
                    left.push((ws.to_string(), why));
                }
            }
            Err(e) => {
                log_debug!("[agents] survivors of agent {ws} not adopted (they stay in the old layout): {e}");
                left.push((ws.to_string(), e));
            }
        }
    }
    left
}

/// Pure: `agents adopt`'s answer, when it left processes behind
/// (`notMoved`, `left`): the line for `/boot-status`.
pub fn partly_adopted(out: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(out).ok()?;
    let not_moved = v["notMoved"].as_array().map_or(0, Vec::len);
    let left = v["left"].as_u64().unwrap_or(0) as usize;
    (not_moved + left > 0).then(|| format!("partly adopted: {} left in the old layout", not_moved + left))
}

/// Pure: whether `agents layout`'s answer lets scope placement start.
pub fn layout_ready(v: &serde_json::Value) -> Result<(), String> {
    if v["p1"].as_str() != Some("refused") {
        return Err(format!("the server user's own transient unit in an agents slice was not refused (p1: {})", v["p1"]));
    }
    if v["ready"].as_bool() != Some(true) {
        // The bus policy, the unit's drop-in and its delegation first
        // (kernel rows 1c, 2, P4), then the slices.
        return Err(crate::agent_isolation_delegation::not_ready_reason(v));
    }
    Ok(())
}

/// Pure: protocol >= 19 and `namespaces.agentscope == true`.
pub fn agentscope_ok(st: &crate::root_helper::RootHelperState) -> bool {
    let ns = st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/agentscope")).and_then(serde_json::Value::as_bool) == Some(true);
    st.usable(k2_root_proto::version::AGENTSCOPE_MIN_PROTOCOL) && ns
}

/// Pure: protocol >= 22 and `namespaces.agentttys == true` (the device
/// program on every fenced scope, and `agents empty`). Never the number
/// alone.
pub fn agentttys_ok(st: &crate::root_helper::RootHelperState) -> bool {
    let flag = format!("/namespaces/{}", k2_root_proto::agent_devices::NAMESPACE);
    let ns = st.version_json.as_ref().and_then(|v| v.pointer(&flag)).and_then(serde_json::Value::as_bool) == Some(true);
    st.usable(k2_root_proto::agent_devices::MIN_PROTOCOL) && ns
}

/// Pure: (the helper serves `agents empty`, fenced sessions get the device
/// mode) from the helper's answer, whether scopes are placed now, and
/// whether the device program loads on this box (`agents layout`'s
/// `devicesProbe`; where it doesn't, every fenced scope would be refused).
pub fn terminal_devices(st: &crate::root_helper::RootHelperState, placing: bool, loads: bool) -> (bool, bool) {
    let served = agentttys_ok(st);
    (served, served && placing && loads)
}

/// `agents layout`'s `devicesProbe` when it wasn't `ok` (the last layout
/// read: boot, `layout on`, status).
static DEVICE_PROBE_ERR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn device_probe_err() -> Option<String> {
    DEVICE_PROBE_ERR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Pure: the layout's probe answer → why the program doesn't load, if it
/// doesn't. A helper below 22 sends none: nothing to say.
pub fn probe_error(layout: &serde_json::Value) -> Option<String> {
    match layout["devicesProbe"].as_str() {
        None | Some("ok") => None,
        Some(e) => Some(e.to_string()),
    }
}

/// Fenced sessions' terminal devices follow the root helper's answer and
/// the scope placement: at boot, on every fresh helper probe, and when the
/// owner turns scopes on or off.
pub fn refresh_terminal_devices(st: &crate::root_helper::RootHelperState) {
    let (served, device) = terminal_devices(st, k2_core::agent_walls::enforcing_scopes(), device_probe_err().is_none());
    k2_core::agent_scope::set_empty_served(served);
    let was = k2_core::agent_terminals::device_rule_available();
    k2_core::agent_terminals::set_device_rule_available(device);
    if was != device {
        log_debug!(
            "[agents] fenced sessions' terminals: {}",
            if device { "the device rule on their scopes" } else { "the shared mode (no device rule here)" }
        );
    }
}

/// Boot, after k2-ptyd's sessions are adopted (B1) and before `ready`:
/// every fenced terminal scope recorded before this start that no ptyd
/// session claims (a crash freed its terminal) is emptied before the first
/// new spawn (`agent_pty_hold::boot_sweep`).
pub fn sweep_terminal_scopes_at_boot() {
    #[cfg(unix)]
    let claimed = claimed_keys(&k2_core::terminal::ptyd::adopt::running(), &k2_core::terminal::ptyd::adopt::exited(), &k2_core::agent_scope::scope_of_pid);
    #[cfg(not(unix))]
    let claimed = Vec::new();
    let n = k2_core::agent_pty_hold::boot_sweep(&claimed);
    if n > 0 {
        log_debug!("[agents] boot: {n} fenced terminal scope(s) left from before this start emptied");
    }
}

/// Pure: the scopes whose terminal k2-ptyd still holds, which the boot
/// sweep leaves alone: a running session's scope (`scope_of`: its pid's
/// scope), and an exited session's whose meta names a hold (ptyd keeps its
/// terminal until the sweeper's release, as `ptyd_adopt` hands it over).
/// Without the second, such a scope that isn't confirmed empty at boot is
/// unsettled with its number in ptyd's hands, so it can't be kept out of
/// use and the spawn gate refuses every new terminal.
pub fn claimed_keys(
    running: &[k2_ptyd::proto::SessionInfo],
    exited: &[k2_ptyd::proto::SessionInfo],
    scope_of: &dyn Fn(u32) -> Option<(String, String)>,
) -> Vec<k2_core::agent_pty_hold::HoldKey> {
    let mut v: Vec<k2_core::agent_pty_hold::HoldKey> = running
        .iter()
        .filter_map(|s| u32::try_from(s.pid).ok())
        .filter_map(scope_of)
        .map(|(ws, id)| k2_core::agent_pty_hold::HoldKey { ws, id })
        .collect();
    v.extend(exited.iter().filter_map(|s| k2_core::agent_pty_hold::from_meta(&s.meta)));
    v.sort();
    v.dedup();
    v
}

/// The root helper's `agents empty` for the held-terminal sweeper.
fn empty_scope(k: &k2_core::agent_pty_hold::HoldKey) -> Result<bool, String> {
    k2_core::agent_scope::empty(&k.ws, &k.id)
}

/// What the terminals row says.
#[derive(Debug, Clone, Default)]
pub struct TerminalsFacts {
    /// The device rule is on fenced sessions' scopes here.
    pub device: bool,
    /// The running k2-ptyd's version when it can't hold a terminal.
    pub ptyd_cannot_hold: Option<String>,
    /// A fenced session ran in the daemon (k2-ptyd off or unavailable).
    pub in_process_shared: bool,
    /// Terminals held now: (still asked, no longer asked).
    pub held: (usize, usize),
    /// Scopes whose terminal may be free and aren't confirmed empty.
    pub unsettled: usize,
    /// Terminal numbers kept out of use for those scopes.
    pub burned: usize,
    /// Of those scopes, the ones whose number isn't kept out of use: while
    /// there is one, new terminals are refused.
    pub refusing: usize,
    /// Live fenced scopes without the device program (made before
    /// protocol 22, or adopted).
    pub unruled: usize,
    /// Why the device program doesn't load here, if it doesn't.
    pub probe_error: Option<String>,
    /// This kernel's Landlock ABI (`None`: no Landlock).
    pub landlock_abi: Option<i64>,
}

/// Pure: live fenced scopes in `agents layout` with no device program
/// (`devices: 0`; a helper below 22 reports none, so nothing is counted).
pub fn unruled_fenced(layout: Option<&serde_json::Value>) -> usize {
    layout
        .and_then(|l| l["scopes"].as_array())
        .map_or(0, |a| a.iter().filter(|s| s["kind"] == "fenced" && s["devices"].as_u64() == Some(0)).count())
}

/// The Landlock ABI below which a fenced session can still signal other
/// processes of the same user (scoped signals: ABI 6, Linux 6.12).
pub const SIGNAL_SCOPE_ABI: i64 = 6;

/// Pure: `k2 agent isolation layout status`'s terminals row.
pub fn terminals_status(f: &TerminalsFacts) -> serde_json::Value {
    let mut v = if f.device {
        serde_json::json!({
            "state": "device",
            "level": "ok",
            "message": format!("a fenced agent can't open another session's terminal while {}'s server and k2-ptyd are running; terminals it makes itself work", k2_core::brand::PRODUCT_NAME),
        })
    } else if let Some(e) = &f.probe_error {
        serde_json::json!({
            "state": "shared",
            "level": "warn",
            "message": format!("fenced sessions open only their own terminal, and terminals made inside them (tmux, script) don't open here: the terminal device program doesn't load on this server ({e})"),
        })
    } else {
        serde_json::json!({
            "state": "shared",
            "level": "warn",
            "message": format!(
                "fenced sessions open only their own terminal, and terminals made inside them (tmux, script) don't open here: turn on agent scopes ({} agent isolation layout on) with a root helper at protocol {}",
                k2_core::brand::CLI_NAME,
                k2_root_proto::agent_devices::MIN_PROTOCOL
            ),
        })
    };
    let mut notes: Vec<String> = Vec::new();
    if f.device {
        if let Some(ver) = &f.ptyd_cannot_hold {
            v["ptydCannotHold"] = ver.as_str().into();
            notes.push(format!(
                "the running k2-ptyd (v{ver}) can't keep a fenced session's terminal open past its exit, so fenced sessions get the shared mode until k2-ptyd is v{} or newer (the daemon updates it in place at its next start)",
                k2_ptyd::proto::HOLD_PTY_SINCE
            ));
        }
        if f.in_process_shared {
            notes.push("fenced sessions that run inside the daemon (k2-ptyd off or unavailable) get the shared mode".into());
        }
        // MUST 5: below scoped signals, a fenced session can end the daemon
        // or k2-ptyd, which frees the terminals they hold.
        if f.landlock_abi.is_none_or(|a| a < SIGNAL_SCOPE_ABI) {
            v["signalScoped"] = false.into();
            notes.push(format!(
                "this kernel's Landlock ABI is {}. On kernels before Linux 6.12 (Landlock ABI below {SIGNAL_SCOPE_ABI}), a fenced session can itself send signals to the server and k2-ptyd; on newer kernels it can't",
                f.landlock_abi.map_or("none".to_string(), |a| a.to_string())
            ));
        } else {
            v["signalScoped"] = true.into();
        }
        if f.unruled > 0 {
            v["unruled"] = f.unruled.into();
            notes.push(format!("{} fenced session(s) started before this rule run without it: restart them to get it", f.unruled));
        }
    }
    v["held"] = f.held.0.into();
    if f.held.1 > 0 {
        v["heldStuck"] = f.held.1.into();
        notes.push(format!(
            "{} terminal(s) of ended fenced sessions stay held: their scopes weren't confirmed empty within {}s",
            f.held.1,
            k2_core::agent_pty_hold::RETRY_FOR.as_secs()
        ));
    }
    if f.unsettled > 0 {
        v["unsettled"] = f.unsettled.into();
        notes.push(format!("{} fenced session scope(s) whose terminal was freed early aren't confirmed empty yet", f.unsettled));
    }
    if f.burned > 0 {
        v["burned"] = f.burned.into();
        notes.push(format!(
            "{} terminal number(s) kept out of use until their fenced session's scope is confirmed empty (agents empty isn't confirming it: check the root helper)",
            f.burned
        ));
    }
    if f.refusing > 0 {
        v["refusing"] = f.refusing.into();
        notes.push(format!(
            "{} of those scope(s) have no terminal number kept out of use: new terminals are refused until they are confirmed empty",
            f.refusing
        ));
    }
    if !notes.is_empty() {
        v["level"] = "warn".into();
        v["notes"] = notes.into();
    }
    v
}

/// The row now (`layout`: `agents layout`'s answer, when read).
pub fn terminals_status_now(layout: Option<&serde_json::Value>) -> serde_json::Value {
    terminals_status(&TerminalsFacts {
        device: k2_core::agent_terminals::device_rule_available(),
        ptyd_cannot_hold: k2_core::agent_pty_hold::ptyd_cannot_hold(),
        in_process_shared: k2_core::agent_pty_hold::in_process_shared(),
        held: k2_core::agent_pty_hold::status(),
        unsettled: k2_core::agent_pty_hold::unsettled(),
        burned: k2_core::agent_pty_hold::burned(),
        refusing: k2_core::agent_pty_hold::unsettled_unburned(),
        unruled: unruled_fenced(layout),
        probe_error: layout.and_then(probe_error).or_else(device_probe_err),
        landlock_abi: k2_core::agent_fence::landlock_abi().ok(),
    })
}

/// Pure: protocol >= 19 and `namespaces.agentcg == true`.
pub fn agentcg_ok(st: &crate::root_helper::RootHelperState) -> bool {
    let ns = st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/agentcg")).and_then(serde_json::Value::as_bool) == Some(true);
    st.usable(k2_root_proto::version::AGENTCG_MIN_PROTOCOL) && ns
}

/// A job run's session socket.
#[cfg(unix)]
pub fn job_socket(run_sid: &str) -> PathBuf {
    crate::cell_uds::cells_dir().join(format!("{run_sid}.sock"))
}

// ── audit ─────────────────────────────────────────────────────────────

/// One audit row for a refused passport: the passport's agent, where it
/// was presented from, and how.
pub fn audit_refusal(event: &str, passport_ws: &str, sid: &str, detail: &str, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        event,
        &format!("agent:{passport_ws}"),
        format!("refused: {detail} (session {sid})"),
        ingress,
        "-",
        "cli",
    ));
    log_debug!("[agents] {event}: {detail} (session {sid}, {ingress})");
}

// ── the session socket ────────────────────────────────────────────────

/// A bound passport of another session presented on this session's
/// socket (a copied passport): an audit row naming both. Nothing for an
/// unbound or invalid credential.
pub fn audit_wrong_socket(presented: &str, this_sid: &str) {
    if let Some((sid, ws)) = crate::session_token::bound_agent_of_bearer(presented).filter(|(sid, _)| sid != this_sid) {
        audit_refusal("agent.passport_wrong_socket", &ws, &sid, &format!("the passport of agent {ws} was presented on another session's socket ({this_sid})"), "cell-socket");
    }
}

/// The refusal body for a passport presented from the wrong cgroup.
pub fn wrong_cgroup_body(detail: &str) -> String {
    serde_json::json!({
        "error": format!("this passport works only from its own agent's terminals: {detail}"),
        "code": "passport_wrong_cgroup",
        "hint": format!("run {} from the agent's own terminal; a passport copied to another shell doesn't work", k2_core::brand::CLI_NAME),
    })
    .to_string()
}

/// The cell socket's identity gate for an authorized passport: `Some(body)`
/// = 403. `fd` is the connection, `v` the validated passport.
#[cfg(unix)]
pub fn check_socket_peer(fd: std::os::fd::RawFd, v: &crate::session_token::ValidatedHook) -> Option<String> {
    let bound = v.agent_cgroup.as_deref()?;
    let a = match agent_cgroup::availability() {
        Ok(a) => a,
        Err(why) => {
            // Identity unavailable now (the off-switch, or the box lost its
            // delegated unit): passports as before. Without the switch that
            // is a box that lost what bound this passport: said loudly, once
            // per boot, with an audit row (review F12).
            if !agent_cgroup::switch_off() {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| {
                    audit_refusal("agent.identity_lost", bound, &v.session_id, &format!("accepted without the cgroup check: {why}"), "cell-socket");
                    eprintln!("k2-daemon: WARNING: agent cgroup identity is unavailable ({why}) while bound passports exist: they are accepted without the check");
                });
            }
            return None;
        }
    };
    #[cfg(target_os = "linux")]
    let (peer, pid, _pinned) = agent_cgroup::peer_of_socket(fd, &a);
    #[cfg(not(target_os = "linux"))]
    let (peer, pid) = {
        let _ = (fd, &a);
        (PeerAgent::Unknown { why: "no cgroups here".into() }, None::<u32>)
    };
    match agent_cgroup::decide(Some(agent_cgroup::Bound { ws: bound, root_placed: v.agent_root_placed, scoped: v.agent_scoped }), &peer) {
        Decision::Allow => None,
        Decision::Refuse { detail } => {
            let detail = match pid {
                Some(p) => format!("{detail}, pid {p}"),
                None => detail,
            };
            // Record mode: counted (never the detail: it names a pid), let through.
            crate::agent_walls_record::would_refuse(bound, k2_core::agent_walls::Kind::PassportPeer, "the session socket", ())?;
            audit_refusal("agent.passport_wrong_cgroup", bound, &v.session_id, &detail, "cell-socket");
            Some(wrong_cgroup_body(&detail))
        }
    }
}

fn ct_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

// ── the socket's forward to TCP (review F3, F5) ───────────────────────
//
// No secret travels in a header. The forwarder records the loopback source
// port of its own connection for the session before it writes a byte; the
// TCP gate accepts a bound passport only on a connection from a recorded
// port for that same session ([`is_forward_from`]), and the record goes when
// the forward ends. A route that logs or proxies the request learns nothing
// reusable. The forwarded head is rebuilt, never passed through: strict
// CRLF, the client's credentials (Authorization, Cookie, `token=` in the
// query or a form body) dropped, and the one passport the socket validated
// put back.

// Keyed by the forwarder's full local address (127.0.0.1 and the port),
// compared exactly: any local process may bind 127.0.0.2 with the same port
// (review R1), none can bind 127.0.0.1:<port> while the forward holds it
// (no SO_REUSEADDR or SO_REUSEPORT on it).
/// The forwarder's own source address: the daemon's loopback listener
/// sees every forward come from it.
const FORWARD_FROM: [u8; 4] = [127, 0, 0, 1];

static FORWARDS: std::sync::Mutex<Option<std::collections::HashMap<std::net::SocketAddr, String>>> = std::sync::Mutex::new(None);

// The forwarder runs on Unix only (the session socket's TCP forward).
#[cfg_attr(windows, allow(dead_code))]
struct ForwardRecord(std::net::SocketAddr);

impl ForwardRecord {
    #[cfg_attr(windows, allow(dead_code))]
    fn new(local: std::net::SocketAddr, sid: &str) -> Self {
        FORWARDS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(local, sid.to_string());
        ForwardRecord(local)
    }
}

impl Drop for ForwardRecord {
    fn drop(&mut self) {
        if let Some(m) = FORWARDS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            m.remove(&self.0);
        }
    }
}

/// `true` when `peer` is one of this daemon's own forwards for `sid`: a
/// loopback connection from the source port the forwarder recorded.
pub fn is_forward_from(peer: Option<std::net::SocketAddr>, sid: &str) -> bool {
    let Some(p) = peer.filter(|p| p.ip() == std::net::IpAddr::from(FORWARD_FROM)) else { return false };
    FORWARDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&p)).is_some_and(|s| s == sid)
}

/// A query or form key as the parsers read it (`%XX`, `+`).
fn decoded_key(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()).ok_or(()) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `a=1&token=x&b=2` → `a=1&b=2`: every pair whose key reads `token`
/// (raw or decoded) dropped.
pub fn strip_token_pairs(qs: &str) -> String {
    qs.split('&')
        .filter(|p| !p.is_empty())
        .filter(|p| {
            let k = p.split('=').next().unwrap_or("");
            k != "token" && decoded_key(k).trim() != "token"
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// The request as the socket forwards it to TCP: `head` (up to, not
/// including, the blank line) and `body`, rebuilt around `passport`.
/// Refuses (400) a bare CR or LF, a folded or nameless header line, or a
/// request line that isn't `METHOD target HTTP/1.x`. The third value is
/// `true` for a WebSocket upgrade (a GET with `Upgrade: websocket`,
/// `Connection: upgrade` and no body): it is forwarded as an upgrade
/// (review R6), the frames then copied both ways.
pub fn rebuild_forward(head: &str, body: &[u8], passport: &str) -> Result<(String, Vec<u8>, bool), &'static str> {
    if head.replace("\r\n", "").contains(['\r', '\n']) {
        return Err("a bare CR or LF in the request head");
    }
    let mut lines = head.split("\r\n");
    let req = lines.next().ok_or("no request line")?;
    let parts: Vec<&str> = req.split(' ').collect();
    let [method, target, version] = parts[..] else { return Err("a malformed request line") };
    if !version.starts_with("HTTP/1.") || method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) || !target.starts_with('/') {
        return Err("a malformed request line");
    }
    let target = match target.split_once('?') {
        Some((p, q)) => {
            let q = strip_token_pairs(q);
            if q.is_empty() {
                p.to_string()
            } else {
                format!("{p}?{q}")
            }
        }
        None => target.to_string(),
    };
    let mut out = format!("{method} {target} {version}\r\n");
    let (mut upgrade_ws, mut connection_upgrade) = (false, false);
    for l in lines {
        if l.is_empty() || l.starts_with([' ', '\t']) {
            return Err("a folded or empty header line");
        }
        let (name, value) = l.split_once(':').ok_or("a header line without a name")?;
        let name = name.to_ascii_lowercase();
        match name.as_str() {
            "upgrade" => upgrade_ws = value.trim().eq_ignore_ascii_case("websocket"),
            "connection" => connection_upgrade = value.split(',').any(|t| t.trim().eq_ignore_ascii_case("upgrade")),
            _ => {}
        }
        if name.is_empty() || name.contains(|c: char| c.is_ascii_whitespace()) {
            return Err("a malformed header name");
        }
        if matches!(
            name.as_str(),
            "authorization" | "cookie" | "connection" | "proxy-connection" | "keep-alive" | "content-length" | "transfer-encoding" | "te" | "upgrade"
        ) || name == VIA_TCP_HEADER
            || name.starts_with("x-k2-cell-")
        {
            continue;
        }
        out.push_str(l);
        out.push_str("\r\n");
    }
    let form = !body.is_empty() && {
        let t = String::from_utf8_lossy(body);
        let t = t.trim_start();
        !t.starts_with('{') && !t.starts_with('[')
    };
    let body = if form {
        let s = std::str::from_utf8(body).map_err(|_| "a form body that isn't UTF-8")?;
        strip_token_pairs(s.trim_end_matches(['\r', '\n'])).into_bytes()
    } else {
        body.to_vec()
    };
    if upgrade_ws && connection_upgrade && method == "GET" && body.is_empty() {
        out.push_str(&format!("Authorization: Bearer {passport}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"));
        return Ok((out, body, true));
    }
    out.push_str(&format!("Authorization: Bearer {passport}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
    Ok((out, body, false))
}

/// Hand a request the CLI marked `X-K2-Via-Tcp` to the TCP dispatcher on
/// loopback, after the socket's checks (`passport` is the one the socket
/// validated for `sid`), and copy its answer back.
#[cfg(unix)]
pub async fn forward_to_tcp(stream: &mut tokio::net::UnixStream, head: &str, body: &[u8], sid: &str, passport: &str) {
    use tokio::io::AsyncWriteExt;
    let answer = |status: &str, msg: String| {
        let b = serde_json::json!({ "error": msg }).to_string();
        format!(
            "HTTP/1.1 {status}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            k2_core::frame_policy::CONNECT_HEADER_LINES,
            b.len()
        )
    };
    let (fwd, body, upgrade) = match rebuild_forward(head, body, passport) {
        Ok(x) => x,
        Err(why) => {
            let _ = stream.write_all(answer("400 Bad Request", format!("the session socket refused the request: {why}")).as_bytes()).await;
            let _ = stream.shutdown().await;
            return;
        }
    };
    let port = k2_core::hook_config::get_port();
    let sock = match tokio::net::TcpSocket::new_v4() {
        Ok(s) => s,
        Err(e) => {
            let _ = stream.write_all(answer("502 Bad Gateway", format!("the session socket couldn't open a socket: {e}")).as_bytes()).await;
            let _ = stream.shutdown().await;
            return;
        }
    };
    // Bind first, so the source port is known (and recorded) before the
    // daemon can read a byte from this connection.
    let local = sock
        .set_reuseaddr(false)
        .and_then(|_| sock.set_reuseport(false))
        .and_then(|_| sock.bind(std::net::SocketAddr::from((FORWARD_FROM, 0))))
        .and_then(|_| sock.local_addr());
    let record = match local {
        Ok(a) if a.ip() == std::net::IpAddr::from(FORWARD_FROM) => ForwardRecord::new(a, sid),
        Ok(a) => {
            let _ = stream.write_all(answer("502 Bad Gateway", format!("the session socket bound {a}, not {}", std::net::Ipv4Addr::from(FORWARD_FROM))).as_bytes()).await;
            let _ = stream.shutdown().await;
            return;
        }
        Err(e) => {
            let _ = stream.write_all(answer("502 Bad Gateway", format!("the session socket couldn't bind: {e}")).as_bytes()).await;
            let _ = stream.shutdown().await;
            return;
        }
    };
    let mut tcp = match sock.connect(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await {
        Ok(t) => t,
        Err(e) => {
            drop(record);
            let _ = stream.write_all(answer("502 Bad Gateway", format!("the session socket couldn't reach the daemon's own port: {e}")).as_bytes()).await;
            let _ = stream.shutdown().await;
            return;
        }
    };
    if tcp.write_all(fwd.as_bytes()).await.is_err() || tcp.write_all(&body).await.is_err() {
        // The record goes before the TCP socket closes (review R1).
        drop(record);
        drop(tcp);
        let _ = stream.shutdown().await;
        return;
    }
    if upgrade {
        // A WebSocket (review R6): only after the daemon's 101 do frames
        // flow both ways (until either side closes; the record lives as
        // long). Any other answer is an ordinary one: no second request
        // goes up this connection unrebuilt.
        use tokio::io::AsyncReadExt;
        let mut head = Vec::new();
        let mut b = [0u8; 4096];
        while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
            match tcp.read(&mut b).await {
                Ok(0) | Err(_) => break,
                Ok(n) => head.extend_from_slice(&b[..n]),
            }
        }
        // The status line's code is 101 (`HTTP/1.x 101 …`).
        let switched = head.starts_with(b"HTTP/1.") && head.get(8..13) == Some(&b" 101 "[..]);
        if stream.write_all(&head).await.is_err() {
            drop(record);
            drop(tcp);
            return;
        }
        if switched {
            let _ = tokio::io::copy_bidirectional(stream, &mut tcp).await;
        } else {
            let _ = tcp.shutdown().await;
            let _ = tokio::io::copy(&mut tcp, stream).await;
        }
    } else {
        // Answers stream (watch / tail -f): copy until the daemon closes.
        let _ = tokio::io::copy(&mut tcp, stream).await;
    }
    drop(record);
    drop(tcp);
    let _ = stream.shutdown().await;
}

// ── loopback TCP ──────────────────────────────────────────────────────

/// The refusal for a bound passport on TCP.
pub fn needs_socket_body() -> String {
    serde_json::json!({
        "error": format!(
            "this agent's passport works only on its own session socket, not over TCP ({} checks which agent's cgroup the caller is in, and a TCP connection doesn't say)",
            k2_core::brand::PRODUCT_NAME
        ),
        "code": "passport_needs_socket",
        "hint": format!("run {} from the agent's own terminal (it uses the session socket); a copied passport doesn't work elsewhere", k2_core::brand::CLI_NAME),
    })
    .to_string()
}

/// The TCP dispatcher's gate: `Some(body)` = 403 for a request carrying a
/// passport bound to an agent cgroup, unless it is the session socket's own
/// forward for that session ([`is_forward_from`]). It reads the credential
/// the routes will use: the dispatcher's own fold (Bearer, else `?token=`,
/// else the session cookie; review F4), and also a Bearer or query or
/// cookie passport that the fold would pass over (any bound one refuses).
/// Inert when identity is unavailable (the emergency off-switch included).
pub fn tcp_refusal(query: &str, head: &str, peer: Option<std::net::SocketAddr>, ingress: &str) -> Option<String> {
    agent_cgroup::availability().ok()?;
    // `secure: false`: the fold reads every session cookie name (the
    // `__Host-` one first); the check below sees all of them anyway.
    let (folded, _) = crate::routes::http::effective_auth_query(query, head, false);
    let mut seen: Vec<String> = Vec::new();
    seen.extend(crate::routes::http::extract_token(&folded).map(str::to_string));
    seen.extend(crate::routes::http::extract_token(query).map(str::to_string));
    seen.extend(crate::routes::http::extract_bearer(head).map(str::to_string));
    seen.extend(crate::routes::http::all_session_cookie_values(head).into_iter().map(str::to_string));
    for t in seen.iter().filter(|t| t.contains('.')) {
        let Some((sid, ws)) = crate::session_token::bound_agent_of_bearer(t) else { continue };
        if is_forward_from(peer, &sid) {
            continue;
        }
        // Record mode: counted by route (never the query), let through.
        let route = head.split_whitespace().nth(1).unwrap_or("-");
        crate::agent_walls_record::would_refuse(&ws, k2_core::agent_walls::Kind::PassportTcp, route, ())?;
        audit_refusal("agent.passport_needs_socket", &ws, &sid, "a bound passport was presented over TCP", ingress);
        return Some(needs_socket_body());
    }
    None
}

/// A form body's params for the routes that still take a body `token`
/// (`/cli/respond`, `/cli/session/complete`), minus a bound passport there
/// (refused with an audit row: a body never carries one past the TCP gate;
/// review F4).
pub fn form_body_without_bound_passport(body: &[u8]) -> std::collections::HashMap<String, String> {
    let mut m = crate::routes::http::parse_form_body(body);
    if m.get("token").is_some_and(|t| audit_body_passport(t, "a TCP form body")) {
        m.remove("token");
    }
    m
}

/// `true` (with an audit row) when `t`, found in a request body, is a
/// passport bound to its agent's cgroup while identity is on.
pub fn audit_body_passport(t: &str, place: &str) -> bool {
    if agent_cgroup::availability().is_err() {
        return false;
    }
    let Some((sid, ws)) = crate::session_token::bound_agent_of_bearer(t) else { return false };
    // Record mode: counted, and the body keeps its passport.
    if crate::agent_walls_record::would_refuse(&ws, k2_core::agent_walls::Kind::PassportTcp, place, ()).is_none() {
        return false;
    }
    audit_refusal("agent.passport_needs_socket", &ws, &sid, &format!("a bound passport was presented in {place}"), "tcp");
    true
}

// ── whois ─────────────────────────────────────────────────────────────

/// The request's token (`token=`, the dispatcher folds the Bearer into it)
/// is the owner token.
pub fn owner_in(params: &std::collections::HashMap<String, String>) -> bool {
    let owner = k2_core::hook_config::get_token();
    params.get("token").is_some_and(|t| !owner.is_empty() && ct_eq(t.trim(), owner))
}

/// Why agent `ws`'s next session couldn't be fenced (`default_view`'s
/// refusal), or `None`.
pub fn fence_problem(ws: &str, workspace: &Path) -> Option<String> {
    let home = k2_core::paths::home_dir()?;
    let k2_home = k2_core::paths::k2_home();
    let tmp = k2_home.join("agents").join(ws).join("tmp");
    let env = std::collections::BTreeMap::new();
    k2_core::agent_fence::default_view(&k2_core::agent_fence::ViewInputs { home: &home, k2_home: &k2_home, workspace, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: None }).err()
}

/// At boot: the daemon's copies of files it read for agents
/// (`~/.k2/run/agent-reads`) don't outlive a crash (M2 review N1).
pub fn sweep_agent_reads() {
    let dir = k2_core::paths::k2_home().join("run").join("agent-reads");
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => log_debug!("[agents] swept {}", dir.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log_debug!("[agents] WARN sweep {}: {e}", dir.display()),
    }
}

/// `GET /cli/agent-whois?pid=N` (owner only): which agent owns `pid`.
pub fn handle_whois(params: &std::collections::HashMap<String, String>, is_owner: bool, is_post: bool) -> crate::cli_response::CliResponse {
    use crate::cli_response::CliResponse;
    let answer = |status: &'static str, v: serde_json::Value| CliResponse { status, content_type: "application/json", body: v.to_string() };
    if is_post {
        return answer("405 Method Not Allowed", serde_json::json!({ "error": "GET only (a read)", "code": "method_not_allowed" }));
    }
    if !is_owner {
        return answer("403 Forbidden", serde_json::json!({ "error": "only the server's owner asks which agent owns a process", "code": "owner_only" }));
    }
    let Some(pid) = params.get("pid").and_then(|p| p.trim().parse::<u32>().ok()).filter(|p| *p > 0) else {
        return answer("400 Bad Request", serde_json::json!({ "error": "give pid=<process id>", "code": "bad_request" }));
    };
    let mut v = agent_cgroup::whois(pid);
    if let Some(ws) = v.get("workspaceId").and_then(|w| w.as_str()).map(str::to_string) {
        let (path, fence) = workspace_and_fence(&ws);
        v["workspace"] = serde_json::json!(path);
        v["fence"] = serde_json::json!(fence);
        // M2 review: a fenced agent whose next session can't be fenced (its
        // workspace's .git names a git folder outside it) says why here.
        if let (true, Some(p)) = (fence, path.as_ref()) {
            if let Some(why) = fence_problem(&ws, p) {
                v["fenceRefused"] = serde_json::json!(why);
            }
        }
    }
    answer("200 OK", v)
}

/// What `PeerAgent` a process is, for tests and the doctor.
pub fn describe(p: &PeerAgent) -> String {
    p.describe()
}

// ── the fence going on (Steward MUST 2) ─────────────────────────────
//
// The fence sets `no_new_privs` before Landlock, so a fenced process can't
// raise itself with a set-uid `sudo`. Both apply only to a process the
// exec helper starts: what was running before the switch went on keeps
// working as it did (a NOPASSWD rule still gives it root). So the switch
// ends those before it reports on: the workspace's terminals and its
// published `--cmd` services that run without `no_new_privs` (a service
// is started again, now fenced), and its `k2 job` runs in flight.

/// What the fence going on ended.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FenceEnded {
    /// The v2 session keys ended.
    pub sessions: Vec<String>,
    /// The job runs asked to stop (SIGTERM, then SIGKILL after 10 s).
    pub job_runs: Vec<String>,
    /// The published services started again (now fenced).
    pub services: Vec<String>,
    /// What couldn't be ended (`<what>: <why>`); never empty on failure.
    pub failed: Vec<String>,
}

/// Is the process `pid` under `no_new_privs`? `None`: it can't be told (no
/// pid, not Linux, its `/proc` status unreadable).
pub fn no_new_privs(pid: Option<i32>) -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string(format!("/proc/{}/status", pid?)).ok()?;
        match status.lines().find_map(|l| l.strip_prefix("NoNewPrivs:"))?.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// One live session, as [`sessions_to_end`] reads it.
#[derive(Debug, Clone)]
pub(crate) struct LiveEntry {
    pub key: String,
    pub cwd: Option<String>,
    /// The workspace its passport names.
    pub passport_ws: Option<String>,
    /// [`no_new_privs`] of its process.
    pub nnp: Option<bool>,
}

/// The sessions the fence going on ends (pure): every session of the
/// workspace (its canonical key, a cwd in its folder no nested workspace
/// owns, or a passport of the workspace) that isn't provably under
/// `no_new_privs`. Can't be told: ended (fail closed).
pub(crate) fn sessions_to_end(entries: &[LiveEntry], ws_id: &str, path: &str, project_paths: &[String]) -> Vec<String> {
    let by_cwd: Vec<(String, Option<String>)> = entries.iter().map(|e| (e.key.clone(), e.cwd.clone())).collect();
    let in_ws = crate::v2_session_map::select_workspace_session_keys(&by_cwd, ws_id, path, project_paths);
    entries
        .iter()
        .filter(|e| in_ws.contains(&e.key) || (!ws_id.is_empty() && e.passport_ws.as_deref() == Some(ws_id)))
        .filter(|e| e.nnp != Some(true))
        .map(|e| e.key.clone())
        .collect()
}

/// End what workspace `ws_id` (folder `path`) runs without the fence:
/// [`sessions_to_end`] of the live sessions, its `--cmd` services whose
/// process isn't under `no_new_privs` (stopped and started again), and,
/// with `jobs`, its job runs in flight. `nnp` reads a pid ([`no_new_privs`]
/// in the daemon; tests give their own).
pub fn end_unfenced(ws_id: &str, path: &str, by: &str, jobs: bool, nnp: &dyn Fn(Option<i32>) -> Option<bool>) -> FenceEnded {
    let mut out = FenceEnded::default();
    // An unreadable project list: every session in the folder, nested
    // workspaces' too (more, never fewer).
    let project_paths: Vec<String> = k2_core::projects_ops::projects_list()
        .map(|ps| ps.into_iter().map(|p| p.path).collect())
        .unwrap_or_else(|_| vec![path.to_string()]);
    let entries: Vec<LiveEntry> = crate::v2_session_map::snapshot()
        .into_iter()
        .map(|(key, s)| LiveEntry {
            cwd: s.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
            passport_ws: crate::session_token::workspace_for_session(&s.session_id.to_string()),
            nnp: nnp(s.child_pid()),
            key,
        })
        .collect();
    for key in sessions_to_end(&entries, ws_id, path, &project_paths) {
        if crate::v2_session_map::unregister(&key).is_some() {
            log_debug!("[agents] fence on for {ws_id}: ended session {key} (started without the fence)");
        }
        out.sessions.push(key);
    }
    if jobs {
        for job in crate::jobs::live_jobs_of(ws_id) {
            match crate::jobs::kill(&job, by) {
                Some(run) => out.job_runs.push(run),
                None => log_debug!("[agents] fence on for {ws_id}: job {job} had finished"),
            }
        }
    }
    // The workspace's own `--cmd` services (the agent's code; a skin helper
    // or an App runs K5's own program, started elsewhere).
    let cmd_services: Vec<String> = match crate::publish_runtime::list(ws_id) {
        Ok(list) => list
            .into_iter()
            .filter(|s| s.kind == k2_core::published_services::KIND_CMD && s.cmd != k2_core::published_services::CMD_SKIN_SENTINEL && s.cmd != k2_core::published_services::CMD_APP_SENTINEL)
            .map(|s| s.name)
            .collect(),
        Err(e) => {
            out.failed.push(format!("its published services: they couldn't be listed ({})", e.message));
            Vec::new()
        }
    };
    for (ws, name, pid) in crate::publish_runtime::live_children() {
        if ws != ws_id || !cmd_services.contains(&name) || nnp(Some(pid)) == Some(true) {
            continue;
        }
        match crate::publish_runtime::stop(ws_id, &name) {
            Err(e) => out.failed.push(format!("service {name}: it didn't stop ({})", e.message)),
            Ok(_) => match crate::publish_runtime::start(ws_id, &name) {
                Ok(_) => out.services.push(name),
                // Stopped is safe; the owner starts it again.
                Err(e) => out.failed.push(format!("service {name}: stopped, but it didn't start again ({})", e.message)),
            },
        }
    }
    out
}

/// The switch's follow-up passes: a spawn that read the fence as off just
/// before the switch, and registered after the first pass, is ended at the
/// next one. Each pass ends only what runs without `no_new_privs`, so the
/// workspace's new (fenced) sessions stay. Stops when the fence is off.
pub fn end_unfenced_later(ws_id: String, path: String, by: String) {
    let spawned = std::thread::Builder::new().name("fence-on-sweep".into()).spawn(move || {
        for secs in [5u64, 30] {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            if !is_fenced(&ws_id) {
                return;
            }
            let ended = end_unfenced(&ws_id, &path, &by, false, &no_new_privs);
            if !ended.sessions.is_empty() || !ended.services.is_empty() || !ended.failed.is_empty() {
                log_debug!("[agents] fence on for {ws_id}, later pass: {ended:?}");
            }
        }
    });
    if let Err(e) = spawned {
        log_debug!("[agents] fence on for the agent: no later pass ({e})");
    }
}

#[cfg(test)]
#[path = "agent_isolation_fence_on_tests.rs"]
mod fence_on_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn helper(protocol: u32, agentttys: Option<bool>) -> crate::root_helper::RootHelperState {
        let mut st = crate::root_helper::RootHelperState::missing();
        st.kind = crate::root_helper::Kind::Root;
        st.protocol = protocol;
        let mut ns = serde_json::json!({ "agentscope": true, "agentnft": true, "compliance": true });
        if let Some(b) = agentttys {
            ns["agentttys"] = b.into();
        }
        st.version_json = Some(serde_json::json!({ "protocol": protocol, "namespaces": ns }));
        st
    }

    /// Fenced sessions' terminal devices: protocol 22 AND
    /// `namespaces.agentttys`, never the number alone; a 21 helper is never
    /// sent `agents empty`, and the device rule needs scopes placed too.
    #[test]
    fn terminal_devices_need_protocol_22_its_flag_and_scope_placement() {
        assert_eq!(terminal_devices(&helper(22, Some(true)), true, true), (true, true));
        assert_eq!(terminal_devices(&helper(22, Some(true)), false, true), (true, false), "no scopes placed: the shared mode; agents empty still served for held terminals");
        assert_eq!(terminal_devices(&helper(22, Some(true)), true, false), (true, false), "the program doesn't load here: the shared mode (SHOULD 8)");
        for st in [helper(21, Some(true)), helper(21, None), helper(22, None), helper(22, Some(false)), crate::root_helper::RootHelperState::missing()] {
            assert_eq!(terminal_devices(&st, true, true), (false, false), "{:?} {:?}", st.protocol, st.version_json);
        }
        let mut not_root = helper(22, Some(true));
        not_root.kind = crate::root_helper::Kind::Missing;
        assert_eq!(terminal_devices(&not_root, true, true), (false, false));
    }

    /// MUST 2: every k2-ptyd shutdown that ends its sessions (EndAgents, the
    /// downgrade guard) first empties every fenced scope whose terminal it
    /// holds, and shuts it down only once that worked: ptyd's exit closes
    /// those terminals.
    #[test]
    fn every_ptyd_shutdown_empties_the_held_scopes_first() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut seen = 0;
        for f in ["daemon_stop.rs", "ptyd_adopt.rs"] {
            let text = std::fs::read_to_string(src.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            let prod = text.find("\n#[cfg(test)]\nmod tests {").map_or(text.as_str(), |i| &text[..i]);
            for (at, _) in prod.match_indices("Shutdown { end_sessions: true }") {
                seen += 1;
                let fn_start = prod[..at].rfind("\nfn ").into_iter().chain(prod[..at].rfind("\npub fn ")).max().expect("inside a fn");
                let body = &prod[fn_start..at];
                let empty = body.rfind("empty_held_before_shutdown(").unwrap_or_else(|| panic!("{f}: a shutdown ending ptyd's sessions without emptying the held scopes first"));
                assert!(body[empty..].contains("Ok(_) =>"), "{f}: the shutdown runs only once the scopes are empty");
            }
        }
        assert!(seen >= 2, "EndAgents and the downgrade guard: {seen}");
    }

    /// MUST 3: the boot sweep runs after k2-ptyd's sessions are adopted (so
    /// their scopes are claimed) and before the server is ready (so before
    /// any new spawn).
    #[test]
    fn the_terminal_scope_sweep_runs_after_adoption_and_before_ready() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let main = std::fs::read_to_string(src.join("daemon_main.rs")).unwrap();
        let at = |n: &str| main.find(n).unwrap_or_else(|| panic!("daemon_main.rs has no {n}"));
        let (b1, sweep, ready) = (at("crate::ptyd_adopt::b1();"), at("crate::agent_isolation::sweep_terminal_scopes_at_boot();"), at("boot_status::set_ready();"));
        assert!(b1 < sweep && sweep < ready, "b1 {b1} < sweep {sweep} < ready {ready}");
        // The sweep's own body only: this test's text names the call too.
        let iso = std::fs::read_to_string(src.join("agent_isolation.rs")).unwrap();
        let start = iso.find("pub fn sweep_terminal_scopes_at_boot() {").expect("the boot sweep");
        let body = &iso[start..start + iso[start..].find("\n}\n").expect("its end")];
        assert!(
            body.contains(concat!("claimed_keys(&k2_core::terminal::ptyd::adopt::running(), ", "&k2_core::terminal::ptyd::adopt::exited(),")),
            "the boot sweep claims ptyd's running sessions and its exited ones that still hold a terminal"
        );
    }

    /// NEW-1: the boot sweep leaves alone every scope whose terminal ptyd
    /// still holds: a running session's (by its pid's scope) and an exited
    /// session's whose meta names a hold. An exited session without a hold
    /// claims nothing (its terminal is free).
    #[test]
    fn an_exited_ptyd_session_that_still_holds_its_terminal_claims_its_scope() {
        use k2_core::agent_pty_hold::{to_meta, HoldKey, META_KEY};
        use k2_ptyd::proto::{SessionInfo, SessionState};
        let info = |sid: &str, pid: i32, state: SessionState, meta: serde_json::Value| SessionInfo {
            sid: sid.into(),
            pid,
            state,
            cols: 80,
            rows: 24,
            ring_start: 0,
            ring_end: 0,
            started_at: 0,
            meta,
        };
        let k = |ws: &str, id: &str| HoldKey { ws: ws.into(), id: id.into() };
        let exited = SessionState::Exited { code: Some(0), signal: None, at: 1 };
        let running = [info("r1", 4242, SessionState::Running, serde_json::json!({})), info("r2", 4343, SessionState::Running, serde_json::json!({}))];
        let mut held_meta = serde_json::json!({ "session_id": "e1" });
        held_meta[META_KEY] = to_meta(&k("ws-2", "1123456789abcdef"));
        let gone = [info("e1", 5000, exited.clone(), held_meta), info("e2", 5001, exited, serde_json::json!({ "session_id": "e2" }))];
        let scope_of = |pid: u32| (pid == 4242).then(|| ("ws-1".to_string(), "0123456789abcdef".to_string()));
        assert_eq!(claimed_keys(&running, &gone, &scope_of), vec![k("ws-1", "0123456789abcdef"), k("ws-2", "1123456789abcdef")]);
        assert_eq!(claimed_keys(&[], &gone[1..], &scope_of), Vec::<HoldKey>::new(), "an exited session without a hold claims nothing");
    }

    /// Where the helper doesn't serve it, `agents empty` is never sent:
    /// the refresh turns k2-core's gate off, and `empty` refuses before any
    /// call (k2-core's `agents_empty_is_sent_only_where_the_helper_serves_it`
    /// pins the call itself).
    #[test]
    fn a_21_helper_turns_agents_empty_and_the_device_rule_off() {
        refresh_terminal_devices(&helper(22, Some(true)));
        assert!(k2_core::agent_scope::empty_served());
        refresh_terminal_devices(&helper(21, Some(true)));
        assert!(!k2_core::agent_scope::empty_served(), "a 21 helper is never sent agents empty");
        assert!(!k2_core::agent_terminals::device_rule_available());
        let e = k2_core::agent_scope::empty("ws-1", "0123456789abcdef").unwrap_err();
        assert!(e.contains("protocol 22"), "{e}");
    }

    /// The box-run adopt rows (2026-11-24): boot adopted survivors before
    /// the main database opened, reading each agent's fence from it. On a
    /// test build `db::shared()` fell back to the in-memory test DB (a fenced
    /// agent was adopted into the open slice); on a release build it panics
    /// ("db::init_database must run before db::shared()"), at every start
    /// while the survivors live. The boot order, as written: the scope
    /// placement reads no agent's fence and opens no database; adoption runs
    /// after `init_home_database`.
    #[test]
    fn boot_reads_no_agent_fence_before_the_database_opens() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let main = std::fs::read_to_string(src.join("daemon_main.rs")).unwrap();
        let at = |needle: &str| main.find(needle).unwrap_or_else(|| panic!("daemon_main.rs has no {needle}"));
        let placement = at("crate::agent_isolation::register_root_placement();");
        let db = at("k2_core::db::init_home_database(");
        assert!(placement < db, "the placement is registered before the database opens (as today)");
        let adopt = main.find("crate::agent_isolation::adopt_after_db();").expect("boot adopts the survivors (adopt_after_db) once the database is open");
        assert!(adopt > db, "adoption runs after init_home_database, not before");
        let me = std::fs::read_to_string(src.join("agent_isolation.rs")).unwrap();
        let body = |name: &str| -> String {
            let i = me.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no fn {name}"));
            let end = me[i..].find("\n}\n").map(|e| i + e).expect("end of fn");
            me[i..end].to_string()
        };
        for f in ["register_root_placement", "register_root_placement_inner", "register_scope_placement", "scope_placement_inner"] {
            let b = body(f);
            for reads in ["adopt_survivors(", "workspace_and_fence(", "fence_for_adopt(", "db::shared(", "db::try_shared("] {
                assert!(!b.contains(reads), "{f} runs before the database opens and must not call {reads}");
            }
        }
    }

    /// A fenced agent's passport never gets K2's git: its git writes on the
    /// cell socket, the commit context (`/cli/commit`, before any card)
    /// are refused (`fenced_agent_git`); its reads are not. Unfenced, the
    /// same requests go on as before (the bite: the fence is what stops
    /// them).
    #[test]
    fn a_fenced_passport_gets_no_git_from_k2() {
        let _db = k2_core::db::scoped_for_test();
        let (off, on) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for (id, mode) in [(&off, "off"), (&on, "fence")] {
                conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, format!("git-{mode}"), format!("/fixture/{id}")]).unwrap();
                conn.execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![mode, id]).unwrap();
            }
        }
        for w in AGENT_GIT_WRITES {
            let r = fenced_git_write_refusal(w, &on).unwrap_or_else(|| panic!("{w}: a fenced passport's git write is refused"));
            assert_eq!(r.status, "403 Forbidden");
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(v["code"], FENCED_GIT, "{}", r.body);
            assert!(fenced_git_write_refusal(w, &off).is_none(), "{w}: unfenced goes on as before");
        }
        for read in ["/cli/git/snapshot", "/cli/git/diff-file", "/cli/git/open-changes", "/cli/git/notes/resolve"] {
            assert!(fenced_git_write_refusal(read, &on).is_none(), "{read} runs no git");
        }
    }

    /// A fence that can't be read is never "no fence": a database error
    /// reads as fenced.
    #[test]
    fn an_unreadable_fence_counts_as_fenced() {
        let _db = k2_core::db::scoped_for_test();
        let (off, on) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for (id, mode) in [(&off, "off"), (&on, "fence")] {
                conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, format!("adopt-{mode}"), format!("/fixture/{id}")]).unwrap();
                conn.execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![mode, id]).unwrap();
            }
        }
        assert!(!workspace_and_fence(&off).1 && workspace_and_fence(&on).1);
        assert_eq!(workspace_and_fence("no-such-workspace"), (None, false), "an unknown workspace has no fence to read");
        assert!(!fence_for_adopt(&off) && fence_for_adopt(&on), "adopt reads the fence the agent has");
        assert!(fence_for_adopt("no-such-workspace"), "adopt: a workspace it can't find is fenced (the narrower slice)");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute_batch("ALTER TABLE projects RENAME TO projects_away").unwrap();
        }
        assert_eq!(workspace_and_fence(&off), (None, true), "a database error reads as fenced");
        assert!(fence_for_adopt(&on) && fence_for_adopt(&off), "adopt: a database error is fenced");
    }

    /// B4 fix review N4 (test 3): an adopt that left processes behind is
    /// listed for `/boot-status`; a whole one isn't; layout_ready needs P1
    /// refused and the slices ready.
    #[test]
    fn a_partly_adopted_agent_is_listed() {
        assert_eq!(partly_adopted(br#"{"ok":true,"moved":3,"notMoved":[],"left":2}"#).as_deref(), Some("partly adopted: 2 left in the old layout"));
        assert_eq!(partly_adopted(br#"{"ok":true,"moved":1,"notMoved":[41],"left":0}"#).as_deref(), Some("partly adopted: 1 left in the old layout"));
        assert_eq!(partly_adopted(br#"{"ok":true,"moved":3,"notMoved":[],"left":0}"#), None);
        assert!(layout_ready(&serde_json::json!({"p1": "refused", "ready": true})).is_ok());
        for bad in [serde_json::json!({"p1": "ALLOWED", "ready": true}), serde_json::json!({"p1": "unknown", "ready": true}), serde_json::json!({"p1": "refused", "ready": false})] {
            assert!(layout_ready(&bad).is_err(), "{bad}");
        }
    }

    /// Review F3: the forward carries exactly the passport the socket
    /// validated. The client's own Authorization, Cookie and `token=` (query,
    /// form body, percent-encoded) go; a bare LF (smuggled header) refuses.
    #[test]
    fn the_forward_carries_only_the_validated_passport() {
        let head = "POST /cli/x?token=B.secret&a=1&%74oken=B2.x HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer B.secret\r\nCookie: k2_session=B.secret\r\nX-K2-Cell-Session: other\r\nX-K2-Via-Tcp: 1\r\nConnection: keep-alive\r\nContent-Length: 30\r\nContent-Type: application/x-www-form-urlencoded";
        let (f, body, _) = rebuild_forward(head, b"token=B.secret&message=hi", "A.mine").unwrap();
        assert!(f.starts_with("POST /cli/x?a=1 HTTP/1.1\r\n"), "{f}");
        for gone in ["B.secret", "B2.x", "other", "keep-alive", "Cookie", "X-K2-Via-Tcp"] {
            assert!(!f.contains(gone), "{gone} in {f}");
        }
        assert_eq!(f.matches("Authorization:").count(), 1, "{f}");
        assert!(f.contains("Authorization: Bearer A.mine\r\n") && f.ends_with("Connection: close\r\n\r\n"), "{f}");
        assert_eq!(body, b"message=hi".to_vec());
        assert!(f.contains(&format!("Content-Length: {}\r\n", body.len())), "{f}");
        // The smuggling shape: a bare LF inside a header value.
        let smuggled = "POST /cli/x HTTP/1.1\r\nFoo: x\nX-K2-Cell-Session: sid-B\r\nHost: k2";
        assert!(rebuild_forward(smuggled, b"", "A.mine").is_err());
        assert!(rebuild_forward("GET /x HTTP/1.1\r\nFoo: x\rBar: y", b"", "A.mine").is_err(), "a bare CR");
        assert!(rebuild_forward("GET /x HTTP/1.1\r\n folded", b"", "A.mine").is_err());
        assert!(rebuild_forward("GET x HTTP/1.1", b"", "A.mine").is_err());
        // A JSON body is left as it is (a JSON `token` never reaches a
        // route's params: routes::http::merge_json_object_params, review R3).
        let (f, j, up) = rebuild_forward("POST /x HTTP/1.1", br#"{"token":"x"}"#, "A.mine").unwrap();
        assert_eq!(j, br#"{"token":"x"}"#.to_vec());
        assert!(!up && !f.contains("Upgrade"), "{f}");
        // Review R6: a WebSocket upgrade is forwarded as one, still with
        // only the validated passport.
        let ws = "GET /cli/app/shell?app=x&token=B.secret HTTP/1.1\r\nHost: k2\r\nUpgrade: WebSocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: abc==\r\nSec-WebSocket-Version: 13\r\nAuthorization: Bearer B.secret\r\nX-K2-Via-Tcp: 1";
        let (f, body, up) = rebuild_forward(ws, b"", "A.mine").unwrap();
        assert!(up && body.is_empty(), "{f}");
        assert!(f.starts_with("GET /cli/app/shell?app=x HTTP/1.1\r\n") && !f.contains("B.secret") && !f.contains("keep-alive"), "{f}");
        assert!(f.contains("Sec-WebSocket-Key: abc==\r\n") && f.ends_with("Authorization: Bearer A.mine\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"), "{f}");
        assert!(!f.contains("Content-Length") && !f.contains("Connection: close"), "{f}");
        // Not an upgrade: a POST, a body, or only one of the two headers.
        assert!(!rebuild_forward("POST /x HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade", b"", "A.mine").unwrap().2);
        assert!(!rebuild_forward("GET /x HTTP/1.1\r\nUpgrade: websocket", b"", "A.mine").unwrap().2);
        assert!(!rebuild_forward("GET /x HTTP/1.1\r\nUpgrade: h2c\r\nConnection: Upgrade", b"", "A.mine").unwrap().2);
        assert_eq!(strip_token_pairs("token=a&x=1&%74%6Fken=b&tok%65n=c&token2=d"), "x=1&token2=d");
    }

    /// Review F5: the forward's proof is its own recorded source port, for
    /// one session, only while the forward lives.
    #[test]
    fn a_forward_is_recognised_by_its_full_recorded_address_only() {
        let peer = |p: u16| Some(std::net::SocketAddr::from(([127, 0, 0, 1], p)));
        assert!(!is_forward_from(peer(40001), "sid-1"));
        {
            let _r = ForwardRecord::new(std::net::SocketAddr::from(([127, 0, 0, 1], 40001)), "sid-1");
            // Review R1: the same port on another loopback address.
            assert!(!is_forward_from(Some(std::net::SocketAddr::from(([127, 0, 0, 2], 40001))), "sid-1"), "127.0.0.2, same port");
            assert!(!is_forward_from(Some("[::1]:40001".parse().unwrap()), "sid-1"), "::1, same port");
            assert!(is_forward_from(peer(40001), "sid-1"));
            assert!(!is_forward_from(peer(40001), "sid-2"), "the record names one session");
            assert!(!is_forward_from(peer(40002), "sid-1"), "another connection");
            assert!(!is_forward_from(Some(std::net::SocketAddr::from(([10, 0, 0, 5], 40001))), "sid-1"), "not loopback");
            assert!(!is_forward_from(None, "sid-1"));
        }
        assert!(!is_forward_from(peer(40001), "sid-1"), "the record goes with the forward");
    }

    /// Both terminal spawn paths give the fence the session's own secrets
    /// folder (review V2). spawn.rs (heartbeats, wakes, pinned chats) didn't,
    /// so a fenced agent's heartbeat session couldn't read its own secrets.
    /// And a start with the root helper moves aside the sessions an earlier
    /// start placed itself before anything spawns (the 2026-11-27 report).
    #[test]
    fn both_spawn_paths_open_the_sessions_secrets_and_placement_moves_survivors_aside() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let read = |f: &str| std::fs::read_to_string(src.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
        for f in ["v2_spawn.rs", "spawn.rs"] {
            assert!(read(f).contains(".secrets_dir = Some(dir.clone())"), "{f} doesn't give the fence the session's secrets folder");
        }
        let me = read("agent_isolation.rs");
        let body = &me[me.find("fn register_root_placement_inner()").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let placer = body.find("agent_cgroup::set_placer(").expect("the placer");
        let aside = body.find("rehome_self_placed_survivors();").expect("survivors moved aside when the root helper places");
        assert!(aside > placer, "moved aside once the root helper places (after set_placer)");
    }

    /// Review F1: every place the daemon starts an agent-supplied command
    /// for a workspace goes through the isolation (the exec helper, the
    /// agent's cgroup, its fence). A new spawn site that runs a workspace's
    /// command must be added here, or this fails.
    #[test]
    fn every_agent_command_spawn_site_goes_through_the_isolation() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let read = |f: &str| std::fs::read_to_string(src.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
        // Terminals: both spawn paths decide the isolation with the passport.
        for f in ["v2_spawn.rs", "spawn.rs"] {
            assert!(read(f).contains("agent_isolation::for_spawn("), "{f} spawns terminals without agent_isolation::for_spawn");
        }
        // `k2 job` runs and published `--cmd` services wrap their command.
        let jobs = read("jobs/runner.rs");
        assert!(jobs.contains("agent_isolation::for_job(") && jobs.contains("agent_cgroup::wrap("), "k2 job runs skip the isolation");
        let publish = read("publish_runtime.rs");
        assert!(publish.contains("agent_isolation::for_service(") && publish.contains("agent_cgroup::wrap("), "published services skip the isolation");
        // Terminals a passport can't open or drive at all.
        for p in ["/cli/terminal/create", "/cli/terminal/write", "/cli/terminal/kill", "/cli/sessions/v2/spawn"] {
            assert!(!crate::session_token::is_agent_verb(p), "{p} is an agent verb: a passport could start or drive a terminal outside the isolation");
        }
        // Review R4: every file of this crate that starts a process (outside
        // its `mod tests`) is named here, wrapped or not an agent's command,
        // with the reason. A new spawn site fails until someone decides.
        let named: std::collections::BTreeMap<&str, &str> = SPAWN_SITES.iter().copied().collect();
        let desktop_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-desktop/src");
        let sql_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-sql/src");
        let docs_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-docs/src");
        let ctx_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-daemon-ctx/src");
        let mut found = Vec::new();
        for (base, prefix) in [
            (&src, ""),
            (&sql_src, "k2-sql/"),
            (&desktop_src, ""),
            (&docs_src, "k2-docs/"),
            (&ctx_src, "k2-daemon-ctx/"),
        ] {
            let mut stack = vec![base.clone()];
            while let Some(dir) = stack.pop() {
                for e in std::fs::read_dir(&dir).unwrap().flatten() {
                    let p = e.path();
                    let name = p.file_name().unwrap().to_string_lossy().to_string();
                    if p.is_dir() {
                        if name != "tests" {
                            stack.push(p);
                        }
                        continue;
                    }
                    if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" {
                        continue;
                    }
                    let text = std::fs::read_to_string(&p).unwrap();
                    let prod = text.find("\n#[cfg(test)]\nmod tests {").map_or(text.as_str(), |i| &text[..i]);
                    if ["bg_proc::command(", "bg_proc::command_keeping_session(", "bg_proc::tokio_command(", "Command::new("].iter().any(|n| prod.contains(n)) {
                        let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                        found.push(format!("{prefix}{rel}"));
                    }
                }
            }
        }
        found.sort();
        let unnamed: Vec<&String> = found.iter().filter(|f| !named.contains_key(f.as_str())).collect();
        assert!(unnamed.is_empty(), "spawn sites not yet decided (wrapped, or not an agent's command, in SPAWN_SITES): {unnamed:?}");
        let stale: Vec<&&str> = named.keys().filter(|f| !found.iter().any(|x| x == *f)).collect();
        assert!(stale.is_empty(), "SPAWN_SITES names files that no longer start a process: {stale:?}");
        // The rows that say "test-only" stay test-only: the module that
        // starts the process is compiled for tests alone (its `mod` line
        // under `#[cfg(test)]`), so no shipped build carries the spawn.
        let compat = read("apps/compat/mod.rs");
        assert!(
            compat.contains("#[cfg(test)]\nmod storage_real_pg;"),
            "apps/compat/storage_real_pg.rs is listed as test-only, so apps/compat/mod.rs keeps `mod storage_real_pg;` under #[cfg(test)]"
        );
        assert!(
            read("apps/compat/rest_door.rs").contains("#[cfg(test)]\n#[path = \"rest_door_real_pg.rs\"]\nmod real_pg;"),
            "apps/compat/rest_door_real_pg.rs is listed as test-only, so apps/compat/rest_door.rs keeps its `mod real_pg;` under #[cfg(test)]"
        );
        for (f, why) in SPAWN_SITES {
            if why.starts_with("WRAPPED") {
                assert!(read(f).contains("agent_cgroup::wrap("), "{f} is named wrapped but never calls agent_cgroup::wrap");
            }
        }
    }

    /// Every file of this crate that starts a process, and why it is or
    /// isn't the isolation's business (review R4). `WRAPPED`: an agent's
    /// command, through the exec helper into its cgroup and fence.
    const SPAWN_SITES: &[(&str, &str)] = &[
        ("jobs/runner.rs", "WRAPPED: k2 job runs (for_job, own socket, bound passport)"),
        ("publish_runtime.rs", "WRAPPED: published --cmd services (for_service)"),
        ("vault/run.rs", "an agent's argv, run by `k2-daemon --vault-run`, which the CLI starts inside the caller's own session: same cgroup, same fence"),
        ("apps/process_engine.rs", "an App's Seed start argv, not a session's: the process engine is the owner's opt-in exception (SR1, §16 C9); App isolation is the App engine's (App exec passports are unbound, M2)"),
        ("apps/guarded.rs", "skopeo for the guarded container engine (K2's own program)"),
        ("apps/admission.rs", "sysctl reads for App admission (K2's own program)"),
        ("apps/box_prep.rs", "box preparation by the owner: systemctl and K2's own tools"),
        ("apps/db_connect_real_pg.rs", "an #[ignore] real-Postgres harness (node, psql), not daemon code"),
        ("apps/compat/storage_real_pg.rs", "test-only real-PG drill, not an agent command (#[cfg(test)] in apps/compat, psql and K2's own Postgres tools)"),
        ("apps/compat/rest_door_real_pg.rs", "test-only real-PG drill, not an agent command (#[cfg(test)] in apps/compat/rest_door.rs; node runs the SSR end-to-end script)"),
        ("apps/podman_install.rs", "package queries for the owner's Podman install (dpkg-query, rpm, pacman)"),
        ("apps/process_exception.rs", "systemctl for the owner's process-engine exception"),
        ("v1_sandboxes/policy.rs", "cp of sandbox policy files (K2's own program); sandbox commands run in microVM cells (unbound, M2)"),
        ("compute_local.rs", "the owner's 'make this computer a compute node' (k2-node install through the root helper / sudo), and hostname for the controller label (K2's own program); compute jobs run in k2-node's own sandbox"),
        ("compute_views.rs", "tmutil reads for the compute views (K2's own program)"),
        ("desktop/virtual_desktop.rs", "K2's own desktop programs (Xvfb, the window manager, systemd-run --user) in the k2-desktops slices; a program an agent shows on a desktop starts from its own terminal"),
        ("desktop/launch_agent.rs", "the macOS desktop helper's launch agent (K2's own program)"),
        ("desktop/deskd_link.rs", "K2's own deskd binary"),
        ("desktop/permission.rs", "`open` for a macOS privacy pane, asked by the person"),
        ("llm_accounts_runtime.rs", "harness sign-in runs (claude / codex login) a person starts from Settings, in the login slot"),
        ("subscription_usage.rs", "K2's own usage probes (codex, grok) and keychain reads"),
        ("subscription_usage_agy.rs", "K2's own usage probe: the person's agy (agy --version, agy usage --json) with fixed arguments, behind the Antigravity limits switch; not an agent's command"),
        ("claude_auth_host.rs", "K2's macOS sign-in host (crontab, launchctl, security)"),
        ("cell_egress.rs", "nft for cell egress rules (K2's own program)"),
        ("connect_device_routes.rs", "scutil for this computer's name (K2's own program)"),
        ("daemon_main.rs", "the daemon itself (current_exe)"),
        ("daemon_stop.rs", "systemctl and K2's own stop helper"),
        ("k5_home.rs", "the daemon stops its own service when the computer is K5's (launchctl bootout or systemctl --user stop of its own unit; K2's own supervisor, fixed arguments), not an agent's command"),
        ("front443/mod.rs", "systemctl for the box's :443 front (K2's own program)"),
        ("handoff/mod.rs", "the daemon's own handoff (systemctl, current_exe)"),
        ("handoff_setup.rs", "systemctl for the daemon's unit"),
        ("keep_alive.rs", "the daemon's own keep-alive helper (current_exe)"),
        ("publish_dev.rs", "systemd-run --user scopes for a published service's dev caps; never for an isolated service (publish_runtime skips them), and lsof"),
        ("mail/helper.rs", "the mail system user and units, through sudo (K2's own programs)"),
        ("mail/imap_listeners.rs", "the mail engine's listeners, through sudo"),
        ("mail/preflight.rs", "getent and ss reads before mail setup"),
        ("mail/routes_link_oauth.rs", "the browser opener for a person's mail sign-in"),
        ("mail/sieve_lockdown_live.rs", "a live Sieve lockdown check (bash, python3), owner-run"),
        ("mail/sysops.rs", "the mail engine's fixed system commands"),
        ("permission/actions/postal.rs", "`p5 k2 link`, the postal client, after a person approved the card"),
        ("k2-sql/host.rs", "sudo for the signed root helper (standalone fallback door)"),
        ("k2-sql/pg_stale.rs", "K2's own Postgres housekeeping commands"),
        ("power/helper.rs", "pmset through K2's power helper"),
        ("power/linux.rs", "systemd-inhibit (keep awake)"),
        ("power/macos.rs", "osascript and pmset (keep awake)"),
        ("root_helper/mod.rs", "sudo for the signed root helper"),
        ("root_helper_routes.rs", "the signed root helper's installer"),
        ("sew/box_backup.rs", "systemctl for Sew's backup unit"),
        ("sew/offbox.rs", "systemctl for Sew's off-box unit"),
        ("sew/ops.rs", "systemctl for Sew's units"),
        ("skin_hydra.rs", "kill for the App sign-in server K2 started"),
        ("k2-sql/pgmove/dual_k2.rs", "psql for a Postgres move (owner-run)"),
        ("k2-sql/pgmove/helper_ops.rs", "psql for a Postgres move (owner-run)"),
        ("k2-sql/pgmove/real_move.rs", "psql for a Postgres move (owner-run)"),
        ("k2-sql/sysops.rs", "Postgres system commands, through sudo"),
        ("update_routes.rs", "the owner's update helper and hostname"),
        ("update_verifications.rs", "codesign --verify on K2's own app at a new version's first start (K2's own program, fixed arguments)"),
        ("bin/k2-vmm-worker.rs", "the setuid VM worker asks systemctl for the daemon unit's main pid (absolute path, environment cleared); not an agent's command"),
        ("vault/keeper_client.rs", "sudo for the vault keeper (K2's own helper)"),
        ("vault/server_refs.rs", "ps reads for the vault's process checks"),
        ("vault/ssh_agent.rs", "the vault's ssh-agent is a socket in the daemon; it starts no program outside its test helpers"),
    ];

    #[test]
    fn whois_is_owner_only_and_get_only() {
        let mut p = std::collections::HashMap::new();
        p.insert("pid".to_string(), "1".to_string());
        assert_eq!(handle_whois(&p, false, false).status, "403 Forbidden");
        assert_eq!(handle_whois(&p, true, true).status, "405 Method Not Allowed");
        p.insert("pid".to_string(), "x".to_string());
        assert_eq!(handle_whois(&p, true, false).status, "400 Bad Request");
        // allow-56 (C-353): an agent asks whois for its own workspace's processes
        // only (`agent_allow`'s OwnProcess view; its tests hold that line).
        assert!(crate::session_token::is_agent_verb(WHOIS_ROUTE), "an agent asks whois (own processes only)");
    }
}
