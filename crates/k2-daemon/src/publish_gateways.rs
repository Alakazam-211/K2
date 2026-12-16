//! The `--skin` sites' browser helpers (`k2-daemon --skin-gateway ...
//! --app <service id>`) follow the daemon's lifecycle (0.47.6).
//!
//! A helper is started detached (its own session) on purpose: a guest's
//! sign-in lives only in its memory, so it outlives a daemon restart (on
//! Linux the unit's `KillMode=process`, which k2-ptyd needs anyway; on a
//! Mac launchd ends only the daemon's own process group) and the next daemon
//! re-adopts it. Before this, the re-adoption took any live recorded pid
//! whose port answered, whatever it ran, so a helper from a binary an update
//! had deleted kept serving its site through every later restart and update.
//!
//! **Only a process that is positively this home's helper is ever stopped
//! or adopted** ([`verify`]). All of these must hold:
//! - it runs as this user, isn't a zombie, and isn't inside an agent scope;
//! - its argv is a helper's, read with the helper's own grammar
//!   (`skin_gateway::helper_identity`: the mode flag once, no flag twice,
//!   `--listen`, `--upstream` and `--app` present and valid);
//! - its binary is the daemon's: the current file (Linux: the same device
//!   and inode), or a daemon binary since deleted or replaced;
//! - its `--app` is a service in this home's database;
//! - it is this home's: its `--home-id` stamp (from 0.47.6, a hash of this
//!   home's path, so a copied or restored home differs) is ours. A helper
//!   from before the stamp counts only when it forwards to this daemon's own
//!   port; one forwarding anywhere else may be another home's (whose daemon
//!   may only be restarting), so it is left alone and its site reports a
//!   bind clash.
//!
//! Each signal is sent only after checking the pid is still that process
//! (its start time and argv), so a recycled pid is never signalled. A stop
//! that can't show the helper ended is an error: the site keeps its pid and
//! says "couldn't stop the old gateway", and nothing adopts that helper or
//! starts a second one beside it.
//!
//! **Start** ([`boot_sweep`], the first step of
//! `publish_runtime::boot_desired_running`): a verified helper is stopped
//! when its site no longer runs (stopped, or not a `--skin` site), when it
//! isn't the site's recorded helper or listens on another port, when it
//! runs another binary than this daemon starts helpers from (Linux:
//! `/proc/<pid>/exe`; a Mac: its path, and the `--exe-id DEV:INO` stamp it
//! was started with; an unstamped one there is from an older build), or
//! when it forwards to another port than this daemon's. The boot then starts
//! each site that should run from this binary, after its port has closed,
//! so there are never two on one port. The site's own helper from this
//! binary is kept: a plain restart keeps guests signed in. After the sweep
//! the boot adopts a recorded pid only when it verifies as that site's
//! helper; anything else on the port is a bind clash, and is left alone.
//!
//! **Stop** ([`stop_skin_helpers_on_quit`], from `daemon_stop::on_shutdown`):
//! a quit (the daemon isn't coming back on its own: `k2 daemon stop`, a
//! systemd stop job, the menu's Quit) stops this home's helpers too; their
//! rows keep `desired=running`, so the next start starts them again. A
//! restart, an update, a crash and a `--keep-agents` maintenance stop leave
//! them running for the next daemon's [`boot_sweep`] to keep or replace.
//! Windows helpers sit in a job object that ends with the daemon either way.

use std::collections::HashSet;

use super::*;
use crate::skin_gateway::{helper_identity, HelperIdentity};

/// One process whose argv is a helper's (not yet verified as ours).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayProc {
    pub pid: i32,
    pub ident: HelperIdentity,
    /// argv[0] (a Mac whose kernel no longer names a deleted binary).
    pub argv0: String,
    /// Its start (Linux: clock ticks since boot; a Mac: microseconds since
    /// the epoch): with argv, how a later signal knows it's the same process.
    pub start: u64,
    /// Linux: its cgroup (logged).
    pub cgroup: Option<String>,
    #[cfg_attr(not(unix), allow(dead_code))]
    argv: Vec<String>,
}

impl GatewayProc {
    pub fn app(&self) -> &str {
        &self.ident.app
    }
}

/// What the kernel says about a process of this user.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcFacts {
    argv: Vec<String>,
    start: u64,
    cgroup: Option<String>,
}

/// `/proc/<pid>/cmdline` as argv: NUL-separated, one trailing NUL, empty
/// arguments kept in place.
pub fn split_cmdline(raw: &[u8]) -> Vec<String> {
    let raw = raw.strip_suffix(&[0]).unwrap_or(raw);
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(|b| *b == 0).map(|s| String::from_utf8_lossy(s).into_owned()).collect()
}

/// Field 22 (`starttime`) of `/proc/<pid>/stat`, and whether it's a zombie.
pub fn stat_start(stat: &str) -> Option<(u64, bool)> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut f = rest.split_whitespace();
    let state = f.next()?;
    // After the state come fields 4..: starttime is field 22, the 19th here.
    let start = f.nth(18)?.parse().ok()?;
    Some((start, state == "Z"))
}

/// The facts of `pid`, or `None`: gone, a zombie, or another user's.
fn proc_facts(pid: i32) -> Option<ProcFacts> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let dir = PathBuf::from(format!("/proc/{pid}"));
        // SAFETY: geteuid has no failure mode.
        if fs::metadata(&dir).ok()?.uid() != unsafe { libc::geteuid() } {
            return None;
        }
        let (start, zombie) = stat_start(&fs::read_to_string(dir.join("stat")).ok()?)?;
        if zombie {
            return None;
        }
        let argv = split_cmdline(&fs::read(dir.join("cmdline")).ok()?);
        let cgroup = fs::read_to_string(dir.join("cgroup")).ok().and_then(|s| s.lines().next().map(|l| l.rsplit(':').next().unwrap_or(l).to_string()));
        Some(ProcFacts { argv, start, cgroup })
    }
    #[cfg(target_os = "macos")]
    {
        let info = k2_core::mac_proc::bsd_info(pid)?;
        // SAFETY: geteuid has no failure mode.
        if info.zombie || info.uid != unsafe { libc::geteuid() } {
            return None;
        }
        let argv = k2_core::mac_proc::argv(pid).ok()?;
        let start = info.start_sec.saturating_mul(1_000_000).saturating_add(info.start_usec);
        Some(ProcFacts { argv, start, cgroup: None })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

fn all_pids() -> Vec<i32> {
    #[cfg(target_os = "linux")]
    {
        fs::read_dir("/proc")
            .map(|d| d.flatten().filter_map(|e| e.file_name().to_str().and_then(|s| s.parse().ok())).collect())
            .unwrap_or_default()
    }
    #[cfg(target_os = "macos")]
    {
        k2_core::mac_proc::all_pids().unwrap_or_default()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Vec::new()
    }
}

/// `pid` as a helper by its argv, or `None`.
fn gateway_at(pid: i32) -> Option<GatewayProc> {
    let f = proc_facts(pid)?;
    if !f.argv.iter().any(|a| a == "--skin-gateway") {
        return None;
    }
    let ident = helper_identity(&f.argv).ok()?;
    Some(GatewayProc { pid, ident, argv0: f.argv.first().cloned().unwrap_or_default(), start: f.start, cgroup: f.cgroup, argv: f.argv })
}

/// Every process of this user whose argv is a helper's (this process
/// excluded). Not proof it's ours: see [`verify`]. Empty where processes
/// can't be listed (Windows: its helpers end with the daemon's job object).
pub fn gateway_processes() -> Vec<GatewayProc> {
    let me = std::process::id() as i32;
    all_pids().into_iter().filter(|p| *p != me).filter_map(gateway_at).collect()
}

/// Is `pid` still exactly the process `g` was (not gone, not recycled)?
#[cfg(unix)]
fn still(g: &GatewayProc) -> bool {
    proc_facts(g.pid).is_some_and(|f| f.start == g.start && f.argv == g.argv)
}

/// This home's identity for `--home-id`: a hash of its canonical path, so
/// a copied or restored-beside home differs.
pub fn home_id() -> String {
    use sha2::{Digest, Sha256};
    let home = k2_core::paths::k2_home();
    let home = dunce::canonicalize(&home).unwrap_or(home);
    let digest = Sha256::digest(home.to_string_lossy().as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// `DEV:INO` of a file, the `--exe-id` stamp.
pub fn exe_id_of(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).ok().map(|m| format!("{:x}:{:x}", m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// The stamps a helper started from `exe` carries (after `helper_argv`).
pub fn stamp_args(exe: &Path) -> Vec<String> {
    let mut v = vec!["--home-id".to_string(), home_id()];
    if let Some(id) = exe_id_of(exe) {
        v.push("--exe-id".into());
        v.push(id);
    }
    v
}

/// Whether a helper runs the binary this daemon starts helpers from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExeState {
    Current,
    /// Another binary, or this path's file was replaced since it started.
    Other(String),
    /// Couldn't tell (logged; the helper is kept).
    Unknown(String),
}

/// What a helper's binary is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binary {
    /// A daemon binary; `old` = deleted or replaced since it started.
    Daemon { state: ExeState, old: bool },
    /// Not the daemon's binary: never ours.
    NotDaemon(String),
}

#[cfg_attr(not(unix), allow(dead_code))]
fn file_name(p: &str) -> &str {
    let p = p.trim_end_matches(" (deleted)");
    p.rsplit('/').next().unwrap_or(p)
}

/// The daemon binary's file name: `current`'s, or `k2-daemon`.
#[cfg_attr(not(unix), allow(dead_code))]
fn is_daemon_name(name: &str, current: &Path) -> bool {
    name == "k2-daemon" || current.file_name().and_then(|n| n.to_str()) == Some(name)
}

/// What binary `g` runs, against `current` (the binary
/// `resolve_skin_gateway_exe` names).
pub fn binary_of(g: &GatewayProc, current: &Path) -> Binary {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let link = format!("/proc/{}/exe", g.pid);
        let Ok(target) = fs::read_link(&link) else {
            return Binary::NotDaemon(format!("{link} can't be read"));
        };
        let shown = target.to_string_lossy().into_owned();
        if !is_daemon_name(file_name(&shown), current) {
            return Binary::NotDaemon(format!("it runs {shown}"));
        }
        let deleted = shown.ends_with(" (deleted)");
        // The magic link opens the very file it runs, deleted or not.
        let same = match (fs::metadata(&link), fs::metadata(current)) {
            (Ok(r), Ok(c)) => (r.dev(), r.ino()) == (c.dev(), c.ino()),
            _ => false,
        };
        if same && !deleted {
            return Binary::Daemon { state: ExeState::Current, old: false };
        }
        let why = if deleted { format!("it runs {shown}, a binary since replaced on disk") } else { format!("it runs {shown}, not {}", current.display()) };
        Binary::Daemon { state: ExeState::Other(why), old: deleted }
    }
    #[cfg(target_os = "macos")]
    {
        let canon = |p: &Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let stamp = |current_id: Option<String>| match (&g.ident.exe_id, current_id) {
            (Some(had), Some(now)) if *had == now => ExeState::Current,
            (Some(_), Some(_)) => ExeState::Other(format!("{} was replaced since it started", current.display())),
            (Some(_), None) => ExeState::Unknown(format!("{} can't be read", current.display())),
            (None, _) => ExeState::Other("it was started by a build without the binary stamp".into()),
        };
        match k2_core::terminal::ptyd::client::exe_of(g.pid) {
            Some(path) => {
                let shown = path.to_string_lossy().into_owned();
                if !is_daemon_name(file_name(&shown), current) {
                    return Binary::NotDaemon(format!("it runs {shown}"));
                }
                if canon(&path) != canon(current) {
                    // A bundle the update moved away (Trash, a backup) or
                    // deleted: `old` only when its file is gone.
                    return Binary::Daemon { state: ExeState::Other(format!("it runs {shown}, not {}", current.display())), old: !path.exists() };
                }
                let state = stamp(exe_id_of(current));
                let old = matches!(state, ExeState::Other(_));
                Binary::Daemon { state, old }
            }
            // The kernel no longer names it (deleted): one started as the
            // daemon binary counts as an old one; `owner_check` still asks
            // for this home's stamp or this daemon's upstream.
            None if is_daemon_name(file_name(&g.argv0), current) => {
                let state = match stamp(exe_id_of(current)) {
                    ExeState::Current => ExeState::Unknown("its binary can't be named".into()),
                    s => s,
                };
                Binary::Daemon { state, old: true }
            }
            None => Binary::NotDaemon("its binary can't be named".into()),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (g, current);
        Binary::NotDaemon("this OS doesn't say which binary a process runs".into())
    }
}

/// What the start and the quit know about this home.
pub struct Home {
    pub current: Option<PathBuf>,
    pub home_id: String,
    pub daemon_port: u16,
    /// Every service id in this home's database.
    pub ids: HashSet<String>,
}

impl Home {
    pub fn now(rows: &[ps::PublishedService]) -> Home {
        Home {
            current: resolve_skin_gateway_exe().ok(),
            home_id: home_id(),
            daemon_port: loopback_port(),
            ids: rows.iter().map(|r| r.id.clone()).collect(),
        }
    }
}

/// A helper verified as this home's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub g: GatewayProc,
    pub exe: ExeState,
}

/// The ownership rule (pure): `Err` says why `g` isn't positively this
/// home's helper.
pub fn owner_check(g: &GatewayProc, bin: &Binary, home: &Home) -> Result<ExeState, String> {
    let state = match bin {
        Binary::NotDaemon(why) => return Err(format!("not the daemon binary: {why}")),
        Binary::Daemon { state, old } => {
            if g.ident.home_id.is_none() && !old && *state != ExeState::Current && g.ident.upstream_port != home.daemon_port {
                // An unstamped helper of a daemon binary still on disk
                // elsewhere that doesn't forward to this daemon: another
                // install's, as far as anyone can tell. (One forwarding here
                // is this home's, from an install the update moved aside.)
                return Err("an unstamped helper of another daemon binary".into());
            }
            state.clone()
        }
    };
    if !home.ids.contains(g.app()) {
        return Err("its --app is not a service of this home".into());
    }
    match &g.ident.home_id {
        Some(h) if *h == home.home_id => Ok(state),
        Some(h) => Err(format!("another home's helper (--home-id {h})")),
        // Unstamped (before 0.47.6): only one forwarding to this very daemon
        // is provably ours. A dead upstream proves nothing: another home's
        // daemon may just be restarting.
        None if home.daemon_port != 0 && g.ident.upstream_port == home.daemon_port => Ok(state),
        None => Err(format!("an unstamped helper forwarding to port {}, not this daemon's", g.ident.upstream_port)),
    }
}

/// [`owner_check`] on a live process, plus the agent-scope rule.
pub fn verify(g: GatewayProc, home: &Home) -> Result<Verified, String> {
    #[cfg(unix)]
    if k2_core::agent_scope::scope_of_pid(g.pid as u32).is_some() {
        return Err("it runs inside an agent scope".into());
    }
    let Some(current) = home.current.as_deref() else {
        return Err("this daemon's binary can't be resolved".into());
    };
    let bin = binary_of(&g, current);
    let exe = owner_check(&g, &bin, home)?;
    Ok(Verified { g, exe })
}

/// May the boot or a start adopt recorded `pid` as `row`'s helper? Only
/// when it is positively that site's helper and the start would keep it
/// (this binary, this daemon's port): never a stale one a stop failed on.
pub fn is_sites_helper(pid: i32, row: &ps::PublishedService) -> bool {
    let Some(v) = sites_helper(pid, row) else { return false };
    // As a running site: a start adopts before it marks the row running.
    let mut running = row.clone();
    running.desired = DESIRED_RUNNING.into();
    running.pid = Some(i64::from(pid));
    verdict(&v.g, Some(&running), &v.exe, loopback_port()) == Verdict::Keep
}

fn sites_helper(pid: i32, row: &ps::PublishedService) -> Option<Verified> {
    let g = gateway_at(pid)?;
    if g.app() != row.id || i64::from(g.ident.listen_port) != row.port {
        return None;
    }
    verify(g, &Home::now(std::slice::from_ref(row))).ok()
}

/// Stop `pid` only if it verifies as `row`'s helper (a recorded pid that
/// may have been recycled since). `Ok(true)`: stopped; `Ok(false)`: not its
/// helper (an unrelated process, or gone), not signalled; `Err`: its helper,
/// which couldn't be shown to have ended ([`stop_failed`] has the words).
pub fn stop_sites_helper(pid: i32, row: &ps::PublishedService) -> Result<bool, String> {
    match sites_helper(pid, row) {
        Some(v) => stop_verified(&v).map(|()| true),
        None => {
            log_debug!("[publish] {}/{}: recorded pid {pid} is not its helper; not signalled", row.project_id, row.name);
            Ok(false)
        }
    }
}

/// The site's state when a stop of its verified helper failed: what the row
/// says (it keeps the pid) and the caller reports.
pub fn stop_failed(pid: i32, why: &str) -> String {
    format!("couldn't stop the old gateway (pid {pid}): {why}")
}

/// Test builds only: `K2_TEST_GATEWAY_SIGNALS=off` sends no signal to a
/// verified helper, so a stop that fails can be tested. A shipped build
/// can't honour it: `k2_core::test_hooks` is a constant `false` unless
/// `cfg(test)` or k2-core's `test-util` feature (dev-dependencies only).
fn signals_off() -> bool {
    k2_core::test_hooks::gateway_signals_off()
}

/// What the start does with one verified helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The site's own helper, from this binary: kept (guests stay signed in).
    Keep,
    /// Stopped; the boot starts the site again when it should run.
    Stop(String),
    /// Its `--app` isn't a service of this daemon: left alone.
    NotOurs,
}

/// The rule (pure) for a verified helper: `row` is the service its `--app`
/// names, `daemon_port` this daemon's loopback port (0 = unknown).
pub fn verdict(g: &GatewayProc, row: Option<&ps::PublishedService>, exe: &ExeState, daemon_port: u16) -> Verdict {
    let Some(row) = row else { return Verdict::NotOurs };
    if row.kind != KIND_SKIN {
        return Verdict::Stop("its service is not a --skin site".into());
    }
    if row.desired != DESIRED_RUNNING {
        return Verdict::Stop("its site is stopped".into());
    }
    if row.pid != Some(i64::from(g.pid)) {
        let rec = row.pid.map_or_else(|| "none".to_string(), |p| p.to_string());
        return Verdict::Stop(format!("it isn't the site's recorded helper (pid {rec})"));
    }
    if i64::from(g.ident.listen_port) != row.port {
        return Verdict::Stop(format!("it listens on {}, the site's port is {}", g.ident.listen_port, row.port));
    }
    if let ExeState::Other(why) = exe {
        return Verdict::Stop(why.clone());
    }
    if daemon_port != 0 && g.ident.upstream_port != daemon_port {
        return Verdict::Stop(format!("it forwards to {}, this daemon listens on {daemon_port}", g.ident.upstream_port));
    }
    Verdict::Keep
}

/// How long a helper gets to end on TERM, and its port to close after.
#[cfg(unix)]
const TERM_GRACE: Duration = Duration::from_secs(2);
const PORT_FREE_WAIT: Duration = Duration::from_secs(5);

/// Signal `v` (its group when it leads one), checking before each signal
/// that the pid is still that process; TERM, then KILL if it outlives the
/// grace. Then wait for its port to close. `Err` unless the process is
/// shown to have ended and its port closed.
pub fn stop_verified(v: &Verified) -> Result<(), String> {
    #[cfg(unix)]
    {
        let pid = v.g.pid;
        let send = |sig: libc::c_int| {
            if !still(&v.g) {
                return false;
            }
            if signals_off() {
                return true;
            }
            // SAFETY: plain signal calls on a pid just checked to be the helper.
            unsafe {
                if libc::getpgid(pid) == pid {
                    libc::killpg(pid, sig);
                } else {
                    libc::kill(pid, sig);
                }
            }
            true
        };
        if send(libc::SIGTERM) {
            let deadline = Instant::now() + TERM_GRACE;
            while still(&v.g) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(50));
            }
            if send(libc::SIGKILL) {
                let deadline = Instant::now() + TERM_GRACE;
                while still(&v.g) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
        if still(&v.g) {
            return Err("it still runs after TERM and KILL".into());
        }
    }
    #[cfg(not(unix))]
    let _ = signals_off();
    let port = v.g.ident.listen_port;
    let deadline = Instant::now() + PORT_FREE_WAIT;
    while port_accepts(port) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    if port_accepts(port) {
        return Err(format!("127.0.0.1:{port} still answers after it ended"));
    }
    Ok(())
}

fn load_by_id(id: &str) -> Option<ps::PublishedService> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ps::get_by_id(&conn, id).ok().flatten()
}

fn held_pids() -> HashSet<i32> {
    live_children().into_iter().map(|(_, _, pid)| pid).collect()
}

/// What the start's check did: how many it stopped, and the sites whose
/// verified stale helper it couldn't stop (service id → the row's error).
#[derive(Debug, Default)]
pub struct Sweep {
    pub stopped: usize,
    pub failed: HashMap<String, String>,
}

/// The start's check of every running helper (see the module doc). Runs
/// before the boot re-adopts or starts any.
pub fn boot_sweep() -> Sweep {
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match ps::list_all(&conn) {
            Ok(rows) => rows,
            Err(e) => {
                log_debug!("[publish] gateway check skipped: published services: {e}");
                return Sweep::default();
            }
        }
    };
    if rows.is_empty() {
        return Sweep::default(); // no service here: no helper of ours to look for
    }
    let home = Home::now(&rows);
    let mut sweep = Sweep::default();
    for g in gateway_processes() {
        if held_pids().contains(&g.pid) {
            continue; // this daemon's own (a start racing the boot)
        }
        let (pid, app, cg) = (g.pid, g.app().to_string(), g.cgroup.as_deref().map(|c| format!(" cgroup={c}")).unwrap_or_default());
        let v = match verify(g, &home) {
            Ok(v) => v,
            Err(why) => {
                log_debug!("[publish] gateway pid={pid} (--app {app}){cg} left running: {why}");
                continue;
            }
        };
        let row = rows.iter().find(|r| r.id == app);
        let Verdict::Stop(_) = verdict(&v.g, row, &v.exe, home.daemon_port) else {
            if let ExeState::Unknown(why) = &v.exe {
                log_debug!("[publish] gateway pid={pid} kept; its binary is unchecked: {why}");
            }
            continue;
        };
        // Right before acting: a start since the snapshot may have made it
        // the site's own helper, held by this daemon.
        if held_pids().contains(&pid) {
            continue;
        }
        let fresh = load_by_id(&app);
        let Verdict::Stop(why) = verdict(&v.g, fresh.as_ref(), &v.exe, home.daemon_port) else { continue };
        let name = fresh.as_ref().map(|r| format!("{}/{}", r.project_id, r.name)).unwrap_or_default();
        let outcome = stop_verified(&v);
        log_debug!(
            "[publish] gateway {name} pid={pid} (--app {app} --listen {} --upstream {}{}){cg} {} at start: {why}",
            v.g.ident.listen_port,
            v.g.ident.upstream_port,
            if v.g.ident.home_id.is_some() { " stamped" } else { " unstamped" },
            match &outcome {
                Ok(()) => "stopped".to_string(),
                Err(e) => format!("NOT stopped ({e})"),
            }
        );
        match outcome {
            Ok(()) => sweep.stopped += 1,
            Err(e) => {
                sweep.failed.insert(app, stop_failed(pid, &e));
            }
        }
    }
    sweep
}

/// Does this daemon hold any `--skin` helper (started or re-adopted)?
pub fn has_live_skin_helpers() -> bool {
    !live_skin_entries().is_empty()
}

fn live_skin_entries() -> Vec<(Arc<LiveChild>, ps::PublishedService)> {
    let held: Vec<Arc<LiveChild>> = live().lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
    if held.is_empty() {
        return Vec::new();
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    held.into_iter()
        .filter_map(|e| {
            let row = ps::get_by_project_name(&conn, &e.project_id, &e.name).ok().flatten()?;
            (row.kind == KIND_SKIN).then_some((e, row))
        })
        .collect()
}

/// A quit: stop every `--skin` helper this daemon holds and every other
/// verified helper of this home, at once. Rows are untouched
/// (`desired=running` stays), so the next start starts them. Returns how
/// many it stopped.
pub fn stop_skin_helpers_on_quit() -> usize {
    let mut work: Vec<thread::JoinHandle<bool>> = Vec::new();
    let mut held = HashSet::new();
    for (entry, row) in live_skin_entries() {
        let Some(entry) = live_remove(&entry.project_id, &entry.name) else { continue };
        held.insert(entry.pid);
        let spawned = entry.child.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        if spawned {
            // This daemon's own child: its pid can't be reused before it's reaped.
            work.push(thread::spawn(move || {
                kill_tree(&entry);
                true
            }));
        } else {
            // Re-adopted: signalled only once verified again.
            entry.stop_requested.store(true, Ordering::SeqCst);
            let pid = entry.pid;
            work.push(thread::spawn(move || match stop_sites_helper(pid, &row) {
                Ok(stopped) => stopped,
                Err(e) => {
                    log_debug!("[publish] quit: {}/{}: {}", row.project_id, row.name, stop_failed(pid, &e));
                    false
                }
            }));
        }
    }
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        ps::list_all(&conn).unwrap_or_default()
    };
    if !rows.is_empty() {
        let home = Home::now(&rows);
        for g in gateway_processes().into_iter().filter(|g| !held.contains(&g.pid)) {
            if !rows.iter().any(|r| r.id == g.app() && r.kind == KIND_SKIN) {
                continue;
            }
            if let Ok(v) = verify(g, &home) {
                work.push(thread::spawn(move || match stop_verified(&v) {
                    Ok(()) => true,
                    Err(e) => {
                        log_debug!("[publish] quit: {}", stop_failed(v.g.pid, &e));
                        false
                    }
                }));
            }
        }
    }
    // How many it stopped (a helper that didn't verify again isn't counted).
    work.into_iter().map(|t| t.join().unwrap_or(false)).filter(|stopped| *stopped).count()
}

#[cfg(test)]
#[path = "publish_gateways_tests.rs"]
mod tests;
