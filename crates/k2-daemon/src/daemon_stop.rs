//! Stop vs restart (PRD prd-k2-ptyd-v1 §7.6; the L1–L3, L5).
//!
//! **Quitting the daemon ends agents. Restarting it (update, crash,
//! `kickstart -k`, `systemctl restart`) keeps them.** At shutdown the
//! daemon decides, in order:
//!
//! 1. the stop flag set by `POST /cli/daemon/stop` (or
//!    `/cli/daemon/restart?end_agents=1`) → end;
//! 2. a fresh stop intent `<K2 home>/run/stop-intent.json` (written by the
//!    menu-bar "Quit daemon", `k2 daemon stop`, the desktop red button…;
//!    honoured for 120 s, deleted on read) → end;
//! 3. a fresh keep intent `<K2 home>/run/keep-intent.json` (written by
//!    `k2 daemon stop --keep-agents` on Linux: a maintenance stop, then a
//!    start; same window, deleted on read) → keep, though it is a stop;
//! 4. Linux under systemd: the unit's queued job is a `stop` → end;
//! 5. anything else (SIGTERM with no stop intent, a crash) → keep (L5).
//!
//! A kept agent outlives a stop only because the unit runs with
//! `KillMode=process` (ptyd is never in-process otherwise, P46): systemd
//! then signals the daemon alone, and the next daemon adopts the sessions
//! as after a restart. Until it starts, the agents run with no daemon to
//! answer their `k2` calls.
//!
//! **End**: every ptyd session's token is revoked and the session is
//! unregistered (its vault dir goes), then ptyd ends whatever is left and
//! exits (`shutdown{end_sessions:true}`, which also releases the listeners
//! it held). **Keep**: every ptyd session is detached (K2's IO loop stops;
//! the agent keeps running in ptyd for the next daemon to adopt).
//! In-process sessions die with the process either way, as before.
//!
//! None of this runs unless this daemon talked to a ptyd: with the switch
//! off and no ptyd, shutdown is unchanged.
//!
//! **Quit vs end agents.** A quit (`POST /cli/daemon/stop`, a stop intent,
//! a systemd stop job) ends agents and the daemon. `restart?end_agents=1`
//! ends agents but is a restart. On a Mac, a quit by the launchd daemon
//! also unloads the menu-bar helper's `dev.k2.menubar` job, so its icon
//! goes with the daemon; a restart (update, `kickstart -k`, a crash, a
//! downgrade rollback) leaves the icon. Opening K2 loads both again.
//!
//! S6 hook: the update-apply paths are restarts and need nothing here; a
//! downgrade guard (P62) calls [`end_all_ptyd_sessions`].

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use k2_core::log_debug;

/// The stop-intent file's freshness window (S-7: same-uid processes can
/// already SIGTERM the daemon; the file is no privilege).
pub const INTENT_MAX_AGE_SECS: u64 = 120;

static STOP_FLAG: AtomicBool = AtomicBool::new(false);
/// `POST /cli/daemon/stop`: this shutdown is a quit, not a restart.
static QUIT_FLAG: AtomicBool = AtomicBool::new(false);

/// The launchd label of this Mac's daemon.
pub const DAEMON_LAUNCHD_LABEL: &str = k2_core::brand::ids::LAUNCHD_DAEMON;
/// The menu-bar helper's LaunchAgent label (written by the desktop app).
pub const MENU_BAR_HELPER_LABEL: &str = k2_core::brand::ids::LAUNCHD_MENUBAR;

/// Windows: the shutdown decision said quit.
#[cfg(windows)]
static WINDOWS_QUIT: AtomicBool = AtomicBool::new(false);

/// Windows: the daemon's exit code for the keep-alive supervisor: quit
/// (a stop, or a stop intent) or start me again.
#[cfg(windows)]
pub fn windows_exit_code() -> i32 {
    if WINDOWS_QUIT.load(Ordering::SeqCst) {
        crate::keep_alive::EXIT_QUIT
    } else {
        crate::keep_alive::EXIT_RESTART
    }
}

/// `POST /cli/daemon/stop` (and `restart?end_agents=1`): this shutdown
/// ends agents.
pub fn request_end_agents() {
    STOP_FLAG.store(true, Ordering::SeqCst);
}

/// `POST /cli/daemon/stop`: end agents AND treat this shutdown as a quit.
pub fn request_quit() {
    STOP_FLAG.store(true, Ordering::SeqCst);
    QUIT_FLAG.store(true, Ordering::SeqCst);
}

/// What shutdown does with ptyd sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitPlan {
    EndAgents(String),
    KeepAgents(String),
}

/// The shutdown decision: what happens to agents, and whether this is a
/// quit (the daemon is not coming back on its own) rather than a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub plan: ExitPlan,
    pub quit: bool,
}

/// `<K2 home>/run/stop-intent.json` (P88: from the K2 home).
pub fn intent_path() -> PathBuf {
    k2_core::paths::k2_home().join("run").join("stop-intent.json")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Write a stop intent (0600, temp + rename) for `by` (`cli`, `menubar`,
/// `app`, `tray`).
#[cfg(unix)]
pub fn write_intent(by: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = intent_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let nonce = k2_ptyd::auth::hex(&k2_ptyd::auth::random_bytes::<8>()?);
    let body = serde_json::json!({"by": by, "at": now_secs(), "nonce": nonce}).to_string();
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path)
}

/// Read and delete the stop intent; `Some(by)` when it is fresh.
pub fn take_intent() -> Option<String> {
    take_intent_at(&intent_path())
}

/// `<K2 home>/run/keep-intent.json`: the next stop keeps agents running
/// (`k2 daemon stop --keep-agents`).
pub fn keep_intent_path() -> PathBuf {
    k2_core::paths::k2_home().join("run").join("keep-intent.json")
}

/// Read and delete the keep intent; `Some(by)` when it is fresh.
pub fn take_keep_intent() -> Option<String> {
    take_intent_at(&keep_intent_path())
}

fn take_intent_at(path: &std::path::Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let _ = std::fs::remove_file(path);
    intent_fresh(&raw, now_secs())
}

/// Pure part of [`take_intent`]: `Some(by)` when `raw` parses and `at` is
/// within the window (a clock a little ahead is tolerated).
pub fn intent_fresh(raw: &str, now: u64) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let at = v.get("at")?.as_u64()?;
    let by = v.get("by").and_then(|b| b.as_str()).unwrap_or("unknown").to_string();
    if at > now + 5 || now.saturating_sub(at) > INTENT_MAX_AGE_SECS {
        return None;
    }
    Some(by)
}

/// Linux under systemd: the queued job type for this daemon's unit
/// (`stop`, `restart`, …), from `systemctl [--user] list-jobs`.
#[cfg(target_os = "linux")]
fn systemd_job_type() -> Option<String> {
    std::env::var_os("INVOCATION_ID")?;
    let (_user, unit, scope) = crate::root_helper::own_unit();
    let mut cmd = k2_core::bg_proc::command("systemctl");
    if scope == "user" {
        cmd.arg("--user");
    }
    let out = cmd.args(["list-jobs", "--no-legend", "--plain", &unit]).output().ok()?;
    job_type_from_list_jobs(&String::from_utf8_lossy(&out.stdout), &unit)
}

/// `123 k2-daemon.service stop running` → `stop`.
pub fn job_type_from_list_jobs(out: &str, unit: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let cols: Vec<&str> = l.split_whitespace().collect();
        (cols.len() >= 3 && cols[1] == unit).then(|| cols[2].to_string())
    })
}

/// The §7.6 decision, in order.
pub fn decide() -> Decision {
    let systemd_job = || {
        #[cfg(target_os = "linux")]
        {
            systemd_job_type()
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    };
    decide_from(STOP_FLAG.load(Ordering::SeqCst), QUIT_FLAG.load(Ordering::SeqCst), take_intent, take_keep_intent, systemd_job)
}

/// Pure part of [`decide`]. The intents and the systemd job are only
/// looked up when what comes before hasn't decided (reading an intent
/// deletes it).
pub fn decide_from(
    stop_flag: bool,
    quit_flag: bool,
    intent: impl FnOnce() -> Option<String>,
    keep_intent: impl FnOnce() -> Option<String>,
    systemd_job: impl FnOnce() -> Option<String>,
) -> Decision {
    if stop_flag {
        let why = if quit_flag { "stop requested" } else { "restart ending agents" };
        return Decision { plan: ExitPlan::EndAgents(why.into()), quit: quit_flag };
    }
    if let Some(by) = intent() {
        return Decision { plan: ExitPlan::EndAgents(format!("stop intent ({by})")), quit: true };
    }
    if let Some(by) = keep_intent() {
        // A maintenance stop: the daemon goes, its agents stay for the next one.
        return Decision { plan: ExitPlan::KeepAgents(format!("stop keeping agents ({by})")), quit: true };
    }
    if let Some(job) = systemd_job() {
        if job == "stop" {
            return Decision { plan: ExitPlan::EndAgents("systemd stop job".into()), quit: true };
        }
        return Decision { plan: ExitPlan::KeepAgents(format!("systemd {job} job")), quit: false };
    }
    Decision { plan: ExitPlan::KeepAgents("restart (no stop intent)".into()), quit: false }
}

/// Shutdown (daemon_main, after the shutdown broadcast, before the tunnel
/// stop): apply the §7.6 decision to ptyd sessions. Not after a hand-off
/// (quiesce already detached them).
pub fn on_shutdown() {
    // Windows (no ptyd yet): the same decision picks the exit code the
    // keep-alive supervisor reads: a stop quits, anything else restarts.
    #[cfg(windows)]
    {
        let plan = decide().plan;
        log_debug!("[daemon] shutdown: {plan:?}");
        WINDOWS_QUIT.store(matches!(plan, ExitPlan::EndAgents(_)), Ordering::SeqCst);
    }
    #[cfg(unix)]
    {
        let owner = k2_core::terminal::ptyd::client::global().current_owner();
        // A Mac decides even without ptyd: a quit takes the menu-bar icon
        // too. So does a daemon holding `--skin` helpers: a quit stops them.
        if owner.is_none() && !cfg!(target_os = "macos") && !crate::publish_runtime::gateways::has_live_skin_helpers() {
            return; // this daemon never used ptyd: today's exit
        }
        let decision = decide();
        if decision.quit {
            retire_menu_bar_helper();
        }
        if let Some(owner) = owner {
            match &decision.plan {
                ExitPlan::EndAgents(why) => {
                    let n = end_all_ptyd_sessions(&owner);
                    log_debug!("[daemon] shutdown: ended {n} ptyd agent session(s): {why}");
                }
                ExitPlan::KeepAgents(why) => {
                    crate::session_token::save_for_next_daemon();
                    let n = detach_all();
                    log_debug!("[daemon] shutdown: kept {n} ptyd agent session(s) running for the next daemon: {why}");
                }
            }
        }
        if stops_gateways(&decision) {
            let n = crate::publish_runtime::gateways::stop_skin_helpers_on_quit();
            log_debug!("[daemon] shutdown: stopped {n} skin gateway(s) with the daemon (a quit)");
        }
    }
}

/// Does this shutdown stop the `--skin` sites' helpers? Only a quit that
/// ends agents: the daemon isn't coming back on its own, so nothing would
/// answer their sites' calls. A restart, an update, a crash and a
/// `--keep-agents` maintenance stop keep them (guests stay signed in); the
/// next daemon's start keeps each or replaces it from its own binary
/// (`publish_runtime::gateways::boot_sweep`).
pub fn stops_gateways(d: &Decision) -> bool {
    d.quit && matches!(d.plan, ExitPlan::EndAgents(_))
}

/// The longest one shutdown step (docs release, agent sessions, tunnel,
/// Caddy) may take before the daemon goes on without it.
pub const SHUTDOWN_STEP_LIMIT: std::time::Duration = std::time::Duration::from_secs(8);

/// After the main task ends: how long blocking work still running (a
/// request handler waiting on the database, a keychain read) may go on
/// before the process exits anyway.
pub const RUNTIME_DRAIN_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Run one shutdown step on the blocking pool, waiting at most `limit`.
/// `None`: it failed or didn't finish (logged); the daemon goes on and
/// still quits. A step left running is dropped with the runtime
/// ([`finish_runtime`]).
pub async fn bounded_step<T: Send + 'static>(
    name: &str,
    limit: std::time::Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    match tokio::time::timeout(limit, tokio::task::spawn_blocking(f)).await {
        Ok(Ok(v)) => Some(v),
        Ok(Err(e)) => {
            log_debug!("[daemon] shutdown: {name} failed: {e}");
            None
        }
        Err(_) => {
            log_debug!("[daemon] shutdown: {name} did not finish within {} s; quitting without it", limit.as_secs());
            None
        }
    }
}

/// Shut the main runtime down, waiting at most `limit` for blocking work
/// still running. Dropping a runtime waits for every blocking task with no
/// limit, so one stuck task (a handler waiting on the database that a
/// stuck keychain read held) kept the daemon from ever quitting.
pub fn finish_runtime(rt: tokio::runtime::Runtime, limit: std::time::Duration) {
    rt.shutdown_timeout(limit);
}

/// `KeepAgents` / hand-off quiesce: detach every ptyd session. Returns how
/// many.
pub fn detach_all() -> usize {
    crate::v2_session_map::snapshot().into_iter().filter(|(_, s)| keep_for_next_daemon(s)).count()
}

/// Let go of one session for the next daemon: carry its activity row
/// (P37), then detach it. `false` (nothing done) for an in-process
/// session, which dies with this daemon.
pub fn keep_for_next_daemon(s: &std::sync::Arc<k2_core::terminal::DaemonPtySession>) -> bool {
    if s.backend_name() != "ptyd" || s.is_detached() {
        return s.is_detached();
    }
    let sid = s.session_id.to_string();
    if let Err(e) = crate::activity_store::save_for_restart(&sid) {
        log_debug!("[daemon] activity row for {sid} not carried: {e}");
    }
    s.detach()
}

/// `EndAgents`: revoke, unregister (kills through ptyd, removes the vault
/// dir), then end everything else ptyd holds and let it exit. Returns how
/// many registered sessions were ended.
#[cfg(unix)]
pub fn end_all_ptyd_sessions(owner: &k2_core::terminal::ptyd::client::Owner) -> usize {
    let mut n = 0;
    for (key, s) in crate::v2_session_map::snapshot() {
        if s.backend_name() != "ptyd" {
            continue;
        }
        crate::session_token::revoke_session(&s.session_id);
        let _ = std::fs::remove_file(crate::cell_uds::cell_socket_path(&s.session_id));
        crate::v2_session_map::unregister(&key);
        n += 1;
    }
    // Sessions B1 hadn't settled, and the held listeners: ptyd ends them
    // and exits. Its exit closes every terminal it holds, so each fenced
    // scope is emptied first; one that isn't leaves ptyd running.
    match k2_core::terminal::ptyd::empty_held_before_shutdown(owner) {
        Ok(_) => match owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true }) {
            Ok(k2_ptyd::proto::Reply::Ok) => {}
            other => log_debug!("[daemon] ptyd shutdown: {other:?}"),
        },
        Err(why) => log_debug!("[daemon] WARN ptyd left running, holding its terminals: {why}"),
    }
    // S4 / S-5: every ptyd session just ended, so no saved screen is
    // needed (the IO loops may not see their exit before this daemon does).
    k2_core::terminal::ptyd::snapshot::sweep(&std::collections::HashSet::new());
    n
}

/// P58: the update-apply response's `agents_restart`. An update is a
/// restart, so ptyd-hosted agents keep running (the new daemon adopts
/// them; ptyd itself is never replaced by an update before S7's exec
/// upgrade). In-process sessions die with the daemon and are resumed, so
/// any of them means "agents will restart". `None` when this daemon never
/// used ptyd: the response stays as before.
pub fn agents_restart_on_update() -> Option<bool> {
    #[cfg(unix)]
    {
        k2_core::terminal::ptyd::client::global().current_owner()?;
        Some(crate::v2_session_map::snapshot().iter().any(|(_, s)| s.backend_name() != "ptyd"))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The first release whose daemon adopts k2-ptyd sessions (S3).
pub const FIRST_ADOPTING_VERSION: (u64, u64, u64) = (0, 46, 4);

/// P62: is `version` (the binary a rollback would restore) older than the
/// first adopting release? `None` = armed by a daemon too old to record
/// its version = pre-adoption. An unparseable version counts as
/// pre-adoption too (ending agents is the safe side).
pub fn is_pre_adoption(version: Option<&str>) -> bool {
    let Some(v) = version else { return true };
    let mut parts = v.trim().trim_start_matches('v').split(|c: char| c == '.' || c == '-').map(|p| p.parse::<u64>());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(a)), Some(Ok(b)), Some(Ok(c))) => (a, b, c) < FIRST_ADOPTING_VERSION,
        _ => true,
    }
}

/// P62 (§7.11 downgrade guard): end every session a running k2-ptyd holds
/// and let it exit, before a crash-loop rollback restores a daemon that
/// can't adopt them. Runs early in boot (nothing is registered yet):
/// connects to an EXISTING ptyd only, revokes each session's hook token,
/// then `shutdown{end_sessions:true}`. Returns how many sessions ptyd
/// listed (0 with no ptyd).
pub fn end_ptyd_sessions_for_downgrade() -> usize {
    #[cfg(unix)]
    {
        let ptyd = k2_core::terminal::ptyd::client::global();
        let Ok(owner) = ptyd.connect_existing() else { return 0 };
        let scan = k2_core::terminal::ptyd::adopt::list(&owner);
        let n = scan.running.len() + scan.exited.len();
        for s in scan.running.iter().chain(scan.exited.iter()) {
            if let Some(id) = k2_core::session::SessionId::parse(&s.sid) {
                crate::session_token::revoke_session(&id);
                let _ = std::fs::remove_file(crate::cell_uds::cell_socket_path(&id));
            }
        }
        // The fenced scopes emptied first (the shutdown closes every
        // terminal ptyd holds); one that isn't leaves ptyd running.
        match k2_core::terminal::ptyd::empty_held_before_shutdown(&owner) {
            Ok(_) => match owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true }) {
                Ok(k2_ptyd::proto::Reply::Ok) => {}
                other => log_debug!("[daemon] downgrade guard: ptyd shutdown: {other:?}"),
            },
            Err(why) => log_debug!("[daemon] WARN downgrade guard: ptyd left running, holding its terminals: {why}"),
        }
        k2_core::terminal::ptyd::snapshot::sweep(&std::collections::HashSet::new());
        n
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// After `POST /cli/daemon/stop` answered: stop the supervisor's job so it
/// doesn't respawn us (launchd `unload -w` from a detached helper, systemd
/// `stop --no-block`), or shut down directly with no supervisor.
pub fn stop_via_supervisor(shutdown_tx: tokio::sync::broadcast::Sender<()>) {
    if let Some(label) = launchd_label() {
        let plist = k2_core::paths::home_dir().unwrap_or_default().join("Library/LaunchAgents").join(format!("{label}.plist"));
        if plist.is_file() && spawn_detached("launchctl", &["unload", "-w", &plist.to_string_lossy()]) {
            log_debug!("[daemon] stop: launchctl unload -w {}", plist.display());
            return;
        }
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("INVOCATION_ID").is_some() {
        let (_user, unit, scope) = crate::root_helper::own_unit();
        let mut args = vec![];
        if scope == "user" {
            args.push("--user");
        }
        args.extend(["stop", "--no-block", unit.as_str()]);
        if spawn_detached("systemctl", &args) {
            log_debug!("[daemon] stop: systemctl {}", args.join(" "));
            return;
        }
    }
    let _ = shutdown_tx.send(());
}

fn launchd_label() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    std::env::var("XPC_SERVICE_NAME").ok().filter(|v| !v.is_empty() && v != "0" && v.contains("k2"))
}

/// `~/Library/LaunchAgents/dev.k2.menubar.plist` under `home`.
pub fn menu_bar_helper_plist(home: &std::path::Path) -> PathBuf {
    home.join("Library/LaunchAgents").join(format!("{MENU_BAR_HELPER_LABEL}.plist"))
}

/// `launchctl unload -w <helper plist>`: stops the icon and keeps login
/// from starting it. The desktop app's open runs `launchctl load -w` on it.
pub fn menu_bar_unload_args(plist: &std::path::Path) -> Vec<String> {
    vec!["unload".into(), "-w".into(), plist.to_string_lossy().into_owned()]
}

/// Quit only: unload the menu-bar helper so its icon goes with the daemon.
/// Only the launchd `dev.k2.daemon` does this (a dev daemon or a test
/// daemon leaves the icon alone; `launchd_label` is `None` off macOS), and
/// only when the desktop app installed the helper. Detached, in its own
/// session: launchd ends this daemon's process group as it exits. The
/// helper's own Quit daemon unloads it too; the second unload is a no-op.
#[cfg(unix)]
fn retire_menu_bar_helper() {
    if launchd_label().as_deref() != Some(DAEMON_LAUNCHD_LABEL) {
        return;
    }
    let Some(home) = k2_core::paths::home_dir() else { return };
    let plist = menu_bar_helper_plist(&home);
    if !plist.is_file() {
        return;
    }
    let args = menu_bar_unload_args(&plist);
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    if spawn_detached("launchctl", &argv) {
        log_debug!("[daemon] quit: launchctl unload -w {}", plist.display());
    } else {
        log_debug!("[daemon] quit: could not run launchctl to unload {}", plist.display());
    }
}

/// Run `prog args` in its own session, stdio to /dev/null, not waited on.
fn spawn_detached(prog: &str, args: &[&str]) -> bool {
    let mut cmd = k2_core::bg_proc::command(prog);
    cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid in the forked child before exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    cmd.spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stuck_blocking_task_does_not_keep_the_daemon_from_quitting() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        // Stands for a request handler stuck on the database for good.
        rt.spawn_blocking(move || {
            let _ = release_rx.recv_timeout(std::time::Duration::from_secs(120));
        });
        // A shutdown step stuck the same way is left behind within its limit.
        let t0 = std::time::Instant::now();
        let step = rt.block_on(bounded_step("stuck step", std::time::Duration::from_millis(200), || {
            std::thread::sleep(std::time::Duration::from_secs(120));
        }));
        assert!(step.is_none(), "a stuck step reports it didn't finish");
        assert!(t0.elapsed() < std::time::Duration::from_secs(5), "a stuck step held shutdown {:?}", t0.elapsed());
        assert_eq!(rt.block_on(bounded_step("quick step", std::time::Duration::from_secs(5), || 7)), Some(7));

        let t1 = std::time::Instant::now();
        finish_runtime(rt, std::time::Duration::from_millis(300));
        let took = t1.elapsed();
        drop(release_tx);
        assert!(took < std::time::Duration::from_secs(5), "the runtime waited {took:?} for a stuck blocking task");
    }

    #[test]
    fn intent_is_honoured_only_while_fresh() {
        let raw = r#"{"by":"menubar","at":1000,"nonce":"ab"}"#;
        assert_eq!(intent_fresh(raw, 1000).as_deref(), Some("menubar"));
        assert_eq!(intent_fresh(raw, 1000 + INTENT_MAX_AGE_SECS).as_deref(), Some("menubar"));
        assert_eq!(intent_fresh(raw, 1000 + INTENT_MAX_AGE_SECS + 1), None, "stale");
        assert_eq!(intent_fresh(raw, 900), None, "from the future");
        assert_eq!(intent_fresh("not json", 1000), None);
        assert_eq!(intent_fresh(r#"{"by":"cli"}"#, 1000), None, "no time");
    }

    fn none() -> Option<String> {
        None
    }

    /// 0.47.6: only a quit that ends agents stops the `--skin` helpers; a
    /// restart, an update, a crash and a maintenance stop keep them for the
    /// next daemon's start to keep or replace.
    #[test]
    fn only_a_quit_ending_agents_stops_the_skin_gateways() {
        let quit = decide_from(true, true, none, none, none);
        assert!(stops_gateways(&quit), "{quit:?}");
        let intent = decide_from(false, false, || Some("cli".to_string()), none, none);
        assert!(stops_gateways(&intent), "{intent:?}");
        let systemd_stop = decide_from(false, false, none, none, || Some("stop".to_string()));
        assert!(stops_gateways(&systemd_stop), "{systemd_stop:?}");
        let restart_ending_agents = decide_from(true, false, none, none, none);
        assert!(!stops_gateways(&restart_ending_agents), "{restart_ending_agents:?}");
        let keep = decide_from(false, false, none, || Some("cli".to_string()), none);
        assert!(!stops_gateways(&keep), "a maintenance stop: {keep:?}");
        let systemd_restart = decide_from(false, false, none, none, || Some("restart".to_string()));
        assert!(!stops_gateways(&systemd_restart), "{systemd_restart:?}");
        let crash = decide_from(false, false, none, none, none);
        assert!(!stops_gateways(&crash), "{crash:?}");
    }

    #[test]
    fn stop_route_and_stop_intent_are_quits() {
        let d = decide_from(true, true, || panic!("flags decide first"), || panic!("flags decide first"), || panic!("flags decide first"));
        assert_eq!(d.plan, ExitPlan::EndAgents("stop requested".into()));
        assert!(d.quit);

        let d = decide_from(false, false, || Some("menubar".to_string()), || panic!("intent decides first"), || panic!("intent decides first"));
        assert_eq!(d.plan, ExitPlan::EndAgents("stop intent (menubar)".into()));
        assert!(d.quit);

        let d = decide_from(false, false, none, none, || Some("stop".to_string()));
        assert_eq!(d.plan, ExitPlan::EndAgents("systemd stop job".into()));
        assert!(d.quit);
    }

    /// `k2 daemon stop --keep-agents`: a quit that keeps agents, over the
    /// systemd stop job; a stop intent or the stop route still end them.
    #[test]
    fn a_keep_intent_keeps_agents_through_a_systemd_stop() {
        let d = decide_from(false, false, none, || Some("cli".to_string()), || panic!("the keep intent decides first"));
        assert_eq!(d.plan, ExitPlan::KeepAgents("stop keeping agents (cli)".into()));
        assert!(d.quit, "the daemon is not coming back on its own");
        let d = decide_from(false, false, || Some("cli".to_string()), || panic!("a stop intent decides first"), none);
        assert_eq!(d.plan, ExitPlan::EndAgents("stop intent (cli)".into()));
        let d = decide_from(true, true, || panic!("flags decide first"), || panic!("flags decide first"), none);
        assert_eq!(d.plan, ExitPlan::EndAgents("stop requested".into()));
        // No keep intent: a systemd stop still ends them.
        let d = decide_from(false, false, none, none, || Some("stop".to_string()));
        assert_eq!(d.plan, ExitPlan::EndAgents("systemd stop job".into()));
    }

    #[test]
    fn restarts_are_not_quits() {
        // `restart?end_agents=1` ends agents but the daemon comes back.
        let d = decide_from(true, false, || panic!("flags decide first"), || panic!("flags decide first"), || panic!("flags decide first"));
        assert_eq!(d.plan, ExitPlan::EndAgents("restart ending agents".into()));
        assert!(!d.quit);

        // kickstart -k, an update, a crash: SIGTERM with no stop intent.
        let d = decide_from(false, false, none, none, none);
        assert_eq!(d.plan, ExitPlan::KeepAgents("restart (no stop intent)".into()));
        assert!(!d.quit);

        let d = decide_from(false, false, none, none, || Some("restart".to_string()));
        assert_eq!(d.plan, ExitPlan::KeepAgents("systemd restart job".into()));
        assert!(!d.quit);
    }

    #[test]
    fn quit_unloads_only_the_menu_bar_helper_plist() {
        let plist = menu_bar_helper_plist(std::path::Path::new("/Users/example"));
        // The brand's label: dev.k2.menubar in ours, dev.k5.menubar in K5.
        assert_eq!(plist, PathBuf::from(format!("/Users/example/Library/LaunchAgents/{MENU_BAR_HELPER_LABEL}.plist")));
        if k2_core::brand::BRAND_ID == "k2" {
            assert_eq!(MENU_BAR_HELPER_LABEL, "dev.k2.menubar");
        }
        assert_eq!(
            menu_bar_unload_args(&plist),
            vec![
                "unload".to_string(),
                "-w".to_string(),
                // The plist checked above, spelled as this OS joins it.
                plist.to_string_lossy().into_owned(),
            ]
        );
        assert_ne!(MENU_BAR_HELPER_LABEL, DAEMON_LAUNCHD_LABEL);
    }

    #[test]
    fn rollback_targets_before_0_46_4_are_pre_adoption() {
        assert!(is_pre_adoption(None), "a marker from a daemon that didn't record its version");
        assert!(is_pre_adoption(Some("0.46.3")));
        assert!(is_pre_adoption(Some("0.45.9")));
        assert!(is_pre_adoption(Some("garbage")), "unparseable: the safe side");
        assert!(!is_pre_adoption(Some("0.46.4")));
        assert!(!is_pre_adoption(Some("v0.46.5")));
        assert!(!is_pre_adoption(Some("0.47.0-rc1")));
        assert!(!is_pre_adoption(Some("1.0.0")));
    }

    #[test]
    fn list_jobs_parsing_finds_our_unit_only() {
        let out = "17 other.service start waiting\n42 k2-daemon.service stop running\n";
        assert_eq!(job_type_from_list_jobs(out, "k2-daemon.service").as_deref(), Some("stop"));
        assert_eq!(job_type_from_list_jobs("43 k2-daemon.service restart running\n", "k2-daemon.service").as_deref(), Some("restart"));
        assert_eq!(job_type_from_list_jobs("", "k2-daemon.service"), None);
        assert_eq!(job_type_from_list_jobs(out, "k2so-daemon.service"), None);
    }
}
