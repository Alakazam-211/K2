//! The `--skin` sites' browser helpers (`k2-daemon --skin-gateway ...
//! --app <service id>`) follow the daemon's lifecycle (0.47.6).
//!
//! A helper is started detached (its own session) on purpose: a guest's
//! sign-in lives only in its memory, so it outlives a daemon restart (on
//! Linux the unit's `KillMode=process`, which k2-ptyd needs anyway; on a
//! Mac launchd ends only the daemon's own process group) and the next daemon
//! re-adopts it by pid + port. Before this, that re-adoption took any live
//! helper whatever binary it ran, so a helper from a binary an update had
//! deleted kept serving its site through every later restart and update.
//!
//! **Start** ([`boot_sweep`], the first step of
//! `publish_runtime::boot_desired_running`): every helper of this uid whose
//! `--app` is a service in this daemon's database is checked, and stopped
//! when it
//! - belongs to a site that no longer runs (stopped, or not a `--skin` site);
//! - isn't the site's recorded helper, or listens on another port than the
//!   site's (an orphan: it would hold the port against the real one);
//! - runs another binary than the one this daemon starts helpers from (on
//!   Linux `/proc/<pid>/exe` is deleted or another file; on a Mac its path
//!   differs, or the file changed on disk after the helper started);
//! - forwards to another port than this daemon listens on.
//!
//! The boot then starts each site that should run from this daemon's binary,
//! after its port has closed, so there are never two on one port. A helper
//! from this binary that is the site's own is kept: a plain restart keeps
//! guests signed in. A helper whose `--app` isn't in this database is
//! another daemon's (tests, a second home): it is left alone and logged.
//!
//! **Stop** ([`stop_skin_helpers_on_quit`], from `daemon_stop::on_shutdown`):
//! a quit (the daemon isn't coming back on its own: `k2 daemon stop`, a
//! systemd stop job, the menu's Quit) stops this daemon's helpers too; their
//! rows keep `desired=running`, so the next start starts them again. A
//! restart, an update, a crash and a `--keep-agents` maintenance stop leave
//! them running for the next daemon's [`boot_sweep`] to keep or replace.
//! Windows helpers sit in a job object that ends with the daemon either way.

use super::*;

/// One `k2-daemon --skin-gateway` process of this uid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayProc {
    pub pid: i32,
    pub argv: Vec<String>,
    /// `--app`: the service id it serves.
    pub app: Option<String>,
    /// `--listen 127.0.0.1:N`.
    pub listen_port: Option<u16>,
    /// `--upstream http://127.0.0.1:N`: the daemon it forwards to.
    pub upstream_port: Option<u16>,
    /// Linux: its cgroup (logged, so a leftover outside the unit shows).
    pub cgroup: Option<String>,
}

/// A flag's value in a helper's argv (`--flag value` or `--flag=value`).
pub fn flag_value(argv: &[String], name: &str) -> Option<String> {
    let eq = format!("{name}=");
    argv.iter().enumerate().find_map(|(i, a)| {
        if a == name {
            argv.get(i + 1).cloned()
        } else {
            a.strip_prefix(&eq).map(str::to_string)
        }
    })
}

/// Is this argv a skin helper's? The mode flag counts only before a `--`
/// (after it come another program's arguments, as `daemon_main` reads it).
pub fn is_gateway_argv(argv: &[String]) -> bool {
    argv.iter().skip(1).take_while(|a| a.as_str() != "--").any(|a| a == "--skin-gateway")
}

/// The port of `127.0.0.1:N` or `http://127.0.0.1:N[/]`.
pub fn port_of(addr: &str) -> Option<u16> {
    addr.trim().trim_end_matches('/').rsplit_once(':')?.1.parse().ok()
}

/// The helper `argv` describes, or `None` when it isn't one.
pub fn gateway_of(pid: i32, argv: Vec<String>, cgroup: Option<String>) -> Option<GatewayProc> {
    if !is_gateway_argv(&argv) {
        return None;
    }
    Some(GatewayProc {
        pid,
        app: flag_value(&argv, "--app"),
        listen_port: flag_value(&argv, "--listen").as_deref().and_then(port_of),
        upstream_port: flag_value(&argv, "--upstream").as_deref().and_then(port_of),
        argv,
        cgroup,
    })
}

/// Every skin helper running as this uid (this process excluded). Empty
/// where processes can't be listed (Windows: its helpers end with the
/// daemon's job object).
pub fn gateway_processes() -> Vec<GatewayProc> {
    let me = std::process::id() as i32;
    let mut out = Vec::new();
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no failure mode.
        let uid = unsafe { libc::geteuid() };
        let Ok(procs) = fs::read_dir("/proc") else { return out };
        for p in procs.flatten() {
            let Some(pid) = p.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
            if pid == me || !fs::metadata(p.path()).is_ok_and(|m| m.uid() == uid) {
                continue;
            }
            let Ok(raw) = fs::read(p.path().join("cmdline")) else { continue };
            let argv: Vec<String> = raw.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
            if !is_gateway_argv(&argv) {
                continue;
            }
            let cgroup = fs::read_to_string(p.path().join("cgroup")).ok().and_then(|s| s.lines().next().map(|l| l.rsplit(':').next().unwrap_or(l).to_string()));
            out.extend(gateway_of(pid, argv, cgroup));
        }
    }
    #[cfg(target_os = "macos")]
    {
        for pid in k2_core::mac_proc::all_pids().unwrap_or_default() {
            if pid == me {
                continue;
            }
            // Another uid's process answers OtherUser and is skipped.
            if let Ok(argv) = k2_core::mac_proc::argv(pid) {
                out.extend(gateway_of(pid, argv, None));
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = me;
    out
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

/// What [`ExeState`] `pid` is in, against `current` (the binary
/// `resolve_skin_gateway_exe` names).
pub fn exe_state(pid: i32, current: &Path) -> ExeState {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let link = format!("/proc/{pid}/exe");
        let Ok(target) = fs::read_link(&link) else {
            return ExeState::Unknown(format!("{link} can't be read"));
        };
        let shown = target.to_string_lossy().into_owned();
        if shown.ends_with(" (deleted)") {
            return ExeState::Other(format!("it runs {shown}, a binary since replaced on disk"));
        }
        // The magic link opens the very file it runs, deleted or not.
        let (Ok(running), Ok(ours)) = (fs::metadata(&link), fs::metadata(current)) else {
            return ExeState::Unknown(format!("couldn't compare {shown} with {}", current.display()));
        };
        if (running.dev(), running.ino()) != (ours.dev(), ours.ino()) {
            return ExeState::Other(format!("it runs {shown}, not {}", current.display()));
        }
        ExeState::Current
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        // The kernel may not name a binary deleted since it started.
        let path = k2_core::terminal::ptyd::client::exe_of(pid);
        let canon = |p: &Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if let Some(path) = path.as_deref().filter(|p| canon(p) != canon(current)) {
            return ExeState::Other(format!("it runs {}, not {}", path.display(), current.display()));
        }
        // Same path (or none): an update puts a new file there. Changed
        // after the helper started = it runs the file that was there before.
        let (Some(info), Ok(meta)) = (k2_core::mac_proc::bsd_info(pid), fs::metadata(current)) else {
            return ExeState::Unknown(format!("couldn't compare pid {pid}'s start with {}", current.display()));
        };
        let changed = meta.mtime().max(meta.ctime());
        if changed > 0 && (changed as u64) > info.start_sec {
            return ExeState::Other(format!("{} changed on disk after it started", current.display()));
        }
        if path.is_none() {
            return ExeState::Unknown(format!("pid {pid}'s binary can't be read"));
        }
        ExeState::Current
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (pid, current);
        ExeState::Unknown("this OS doesn't say which binary a process runs".into())
    }
}

/// What the start does with one helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The site's own helper, from this binary: kept (guests stay signed in).
    Keep,
    /// Stopped; the boot starts the site again when it should run.
    Stop(String),
    /// Its `--app` isn't a service of this daemon: left alone.
    NotOurs,
}

/// The rule (pure): `row` is the service the helper's `--app` names in
/// this daemon's database, `daemon_port` this daemon's loopback port (0 =
/// unknown, not checked).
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
    if g.listen_port != Some(row.port as u16) {
        return Verdict::Stop(format!("it listens on {:?}, the site's port is {}", g.listen_port, row.port));
    }
    if let ExeState::Other(why) = exe {
        return Verdict::Stop(why.clone());
    }
    if daemon_port != 0 && g.upstream_port != Some(daemon_port) {
        return Verdict::Stop(format!("it forwards to {:?}, this daemon listens on {daemon_port}", g.upstream_port));
    }
    Verdict::Keep
}

/// The longest the start waits for a stopped helper's port to close.
const PORT_FREE_WAIT: Duration = Duration::from_secs(5);

/// End `pid` (its process group when it leads one) and wait until `port`
/// no longer answers. `false` when it still does.
fn stop_and_wait(pid: i32, port: Option<u16>) -> bool {
    kill_pid_tree(pid);
    let Some(port) = port else { return true };
    let deadline = Instant::now() + PORT_FREE_WAIT;
    while port_accepts(port) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    !port_accepts(port)
}

/// The start's check of every running helper (see the module doc). Runs
/// before the boot re-adopts or starts any. Returns how many it stopped.
pub fn boot_sweep() -> usize {
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match ps::list_all(&conn) {
            Ok(rows) => rows,
            Err(e) => {
                log_debug!("[publish] gateway check skipped: published services: {e}");
                return 0;
            }
        }
    };
    if !rows.iter().any(|r| r.kind == KIND_SKIN) {
        return 0; // no --skin site here: no helper of ours to look for
    }
    let current = resolve_skin_gateway_exe();
    let daemon_port = loopback_port();
    // This daemon's own helpers (a start racing the boot) are never touched.
    let own: Vec<i32> = live_children().into_iter().map(|(_, _, pid)| pid).collect();
    let mut stopped = 0;
    for g in gateway_processes().into_iter().filter(|g| !own.contains(&g.pid)) {
        let row = g.app.as_deref().and_then(|id| rows.iter().find(|r| r.id == id));
        let exe = match &current {
            Ok(c) => exe_state(g.pid, c),
            Err(e) => ExeState::Unknown(e.clone()),
        };
        let cg = g.cgroup.as_deref().map(|c| format!(" cgroup={c}")).unwrap_or_default();
        match verdict(&g, row, &exe, daemon_port) {
            Verdict::Keep => {
                if let ExeState::Unknown(why) = &exe {
                    log_debug!("[publish] gateway pid={} kept; its binary is unchecked: {why}", g.pid);
                }
            }
            Verdict::NotOurs => log_debug!(
                "[publish] gateway pid={} (--app {}){cg} is not this daemon's; left running",
                g.pid,
                g.app.as_deref().unwrap_or("none")
            ),
            Verdict::Stop(why) => {
                let name = row.map(|r| format!("{}/{}", r.project_id, r.name)).unwrap_or_default();
                let freed = stop_and_wait(g.pid, g.listen_port);
                log_debug!(
                    "[publish] gateway {name} pid={}{cg} stopped at start: {why}{} ({})",
                    g.pid,
                    if freed { "" } else { " (WARN: its port still answers)" },
                    g.argv.join(" ")
                );
                stopped += 1;
            }
        }
    }
    stopped
}

/// Does this daemon hold any `--skin` helper (started or re-adopted)?
pub fn has_live_skin_helpers() -> bool {
    !live_skin_keys().is_empty()
}

fn live_skin_keys() -> Vec<(String, String)> {
    let keys: Vec<(String, String)> = live().lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
    if keys.is_empty() {
        return keys;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    keys.into_iter()
        .filter(|(p, n)| ps::get_by_project_name(&conn, p, n).ok().flatten().is_some_and(|r| r.kind == KIND_SKIN))
        .collect()
}

/// A quit: stop every `--skin` helper this daemon holds, and any other
/// helper of one of its sites, at once. Rows are untouched
/// (`desired=running` stays), so the next start starts them. Returns how
/// many it stopped.
pub fn stop_skin_helpers_on_quit() -> usize {
    let entries: Vec<Arc<LiveChild>> = live_skin_keys().iter().filter_map(|(p, n)| live_remove(p, n)).collect();
    let mut n = entries.len();
    let held: Vec<i32> = entries.iter().map(|e| e.pid).collect();
    let threads: Vec<_> = entries.into_iter().map(|e| thread::spawn(move || kill_tree(&e))).collect();
    // Helpers of this daemon's sites it doesn't hold (one whose re-adoption
    // failed): the same quit ends them.
    let ids: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        ps::ids_of_kind(&conn, KIND_SKIN).unwrap_or_default()
    };
    if !ids.is_empty() {
        for g in gateway_processes() {
            if !held.contains(&g.pid) && g.app.as_ref().is_some_and(|a| ids.contains(a)) {
                kill_pid_tree(g.pid);
                n += 1;
            }
        }
    }
    for t in threads {
        let _ = t.join();
    }
    n
}

#[cfg(test)]
#[path = "publish_gateways_tests.rs"]
mod tests;
