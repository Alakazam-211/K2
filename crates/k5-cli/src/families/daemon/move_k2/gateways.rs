//! The move and the move back, and the skin gateways (`k2-daemon
//! --skin-gateway ... --app <id>`): the loopback helper a published `--skin`
//! site runs. The daemon starts each one detached (its own session and
//! process group) so it outlives restarts and updates (the unit's
//! `KillMode=process`), and a daemon that boots re-adopts a helper whose pid
//! is alive and whose port answers, whatever binary it runs. So a plain
//! binary swap and restart would leave K2's old helper (a deleted binary)
//! serving the site under K5, and K5's under K2 on the way back.
//!
//! What the move does: right before the restart it scans again and stops
//! every such helper that runs the unit's daemon path as the daemon user
//! (its process group, as that user; each pid checked again just before
//! each signal, so a pid used again by another process is never
//! signalled), so the daemon that boots finds the pid gone and the port
//! free and starts the helper again from its own binary (the
//! `published_services` row says it should run); after the daemon is ready
//! it checks every helper it stopped runs again, from the binary now at
//! ExecStart (not a deleted one). move.json records each helper's argv. The
//! move back does the same the other way, waiting only for the helpers
//! running right before it: an App stopped or removed since the move has
//! none to wait for. Guests of such a site sign in again (their sessions
//! live in the helper's memory).
//!
//! Processes are real wherever the move runs, so the scan is /proc itself
//! (also under the test stand-in).

use super::{as_user, jstr, Ctx, User};
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

/// One skin gateway found running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Gateway {
    pub(super) pid: u32,
    pub(super) app: String,
    pub(super) listen: String,
    pub(super) argv: Vec<String>,
}

/// A flag's value in `argv` (`--flag value` or `--flag=value`).
fn flag(argv: &[String], name: &str) -> Option<String> {
    let eq = format!("{name}=");
    argv.iter().enumerate().find_map(|(i, a)| if a == name { argv.get(i + 1).cloned() } else { a.strip_prefix(&eq).map(str::to_string) })
}

/// The gateway a process's argv says it is, when it is the unit's daemon
/// binary (`argv[0]` is `exec`) in `--skin-gateway` mode with an `--app`.
pub(super) fn gateway_of(pid: u32, argv: &[String], exec: &str) -> Option<Gateway> {
    if argv.first().map(String::as_str) != Some(exec) || !argv.iter().any(|a| a == "--skin-gateway") {
        return None;
    }
    let app = flag(argv, "--app")?;
    let listen = flag(argv, "--listen").unwrap_or_default();
    Some(Gateway { pid, app, listen, argv: argv.to_vec() })
}

/// Every skin gateway of the unit's daemon (`exec`) running as `uid`.
pub(super) fn find(exec: &str, uid: u32) -> Vec<Gateway> {
    let mut out = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else { return out };
    for p in procs.flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        if !std::fs::metadata(p.path()).is_ok_and(|m| m.uid() == uid) {
            continue;
        }
        let Ok(raw) = std::fs::read(p.path().join("cmdline")) else { continue };
        let argv: Vec<String> = raw.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        if let Some(g) = gateway_of(pid, &argv, exec) {
            out.push(g);
        }
    }
    out.sort_by(|a, b| a.app.cmp(&b.app));
    out
}

/// The binary a process runs, as /proc says (` (deleted)` when it was
/// replaced on disk since it started).
fn exe_of(pid: u32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().into_owned())
}

/// A process's state letter and process group, from `/proc/<pid>/stat`
/// (the fields after the name's closing parenthesis).
fn stat_of(pid: u32) -> Option<(char, u32)> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut f = raw.get(raw.rfind(')')? + 1..)?.split_whitespace();
    let state = f.next()?.chars().next()?;
    let _ppid = f.next()?;
    let pgrp = f.next()?.parse().ok()?;
    Some((state, pgrp))
}

/// Running: there, and not a zombie (one waits only for its parent).
fn alive(pid: u32) -> bool {
    stat_of(pid).is_some_and(|(state, _)| state != 'Z')
}

/// `g` is still what the scan found at its pid: the daemon user's process,
/// the same App's gateway of `exec` by its argv, running `exec` (or the
/// binary that was at `exec`, replaced since: ` (deleted)`). A pid that
/// ended and was used again by another process is none of these.
fn still(g: &Gateway, exec: &str, uid: u32) -> bool {
    let dir = format!("/proc/{}", g.pid);
    if !std::fs::metadata(&dir).is_ok_and(|m| m.uid() == uid) || !alive(g.pid) {
        return false;
    }
    let Ok(raw) = std::fs::read(format!("{dir}/cmdline")) else { return false };
    let argv: Vec<String> = raw.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
    if gateway_of(g.pid, &argv, exec).map(|now| now.app) != Some(g.app.clone()) {
        return false;
    }
    exe_of(g.pid).is_some_and(|e| e == exec || e == format!("{exec} (deleted)"))
}

/// Sends `sig` to `g` as the daemon user when it is still the gateway the
/// scan found: to its process group when it leads one (the daemon starts
/// each in its own session), else to the pid alone. False when it wasn't
/// (gone, or the pid is another process's now): nothing was sent.
fn signal(ctx: &Ctx, user: &User, exec: &str, g: &Gateway, sig: &str) -> bool {
    if !still(g, exec, user.uid) {
        return false;
    }
    let leads = stat_of(g.pid).is_some_and(|(_, pgrp)| pgrp == g.pid);
    let to = if leads { format!("-{}", g.pid) } else { g.pid.to_string() };
    let _ = as_user(ctx, user, "kill", &[sig, "--", to.as_str()]);
    true
}

/// Stops each gateway (its process group, TERM then KILL, as the daemon
/// user, each checked again just before each signal) and waits until it is
/// gone: the lines to say.
pub(super) fn stop(ctx: &Ctx, user: &User, exec: &str, gws: &[Gateway]) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for g in gws {
        if !signal(ctx, user, exec, g, "-TERM") {
            lines.push(format!("The skin gateway for App {} (pid {}) had already stopped.", g.app, g.pid));
            continue;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while still(g, exec, user.uid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        if signal(ctx, user, exec, g, "-KILL") {
            let deadline = Instant::now() + Duration::from_secs(5);
            while still(g, exec, user.uid) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if still(g, exec, user.uid) {
            return Err(format!("the skin gateway for App {} (pid {}) didn't stop", g.app, g.pid));
        }
        lines.push(format!("Stopped the skin gateway for App {} (pid {}, {}): the daemon that starts next starts it again from its own binary.", g.app, g.pid, if g.listen.is_empty() { "no --listen" } else { g.listen.as_str() }));
    }
    Ok(lines)
}

/// What to say of the Apps move.json recorded a gateway for that had none
/// running right before the move back (stopped or removed while on the
/// other product): nothing was waited for; one line each, as `now` (a scan
/// after the restart) finds it.
pub(super) fn not_waited(recorded: &[String], waited: &[String], now: &[Gateway], exec: &str) -> Vec<String> {
    recorded
        .iter()
        .filter(|app| !waited.contains(app))
        .map(|app| match now.iter().find(|g| &g.app == app && exe_of(g.pid).as_deref() == Some(exec)) {
            Some(g) => format!("The skin gateway for App {app} runs again from {exec} (pid {}).", g.pid),
            None => format!("The skin gateway for App {app} ran before the move and wasn't running before going back (the App was stopped or removed since): not waited for."),
        })
        .collect()
}

/// Waits until every App in `apps` has a gateway running from `exec` itself
/// (not a deleted binary): the lines to say, or which didn't come back.
pub(super) fn wait_back(exec: &str, uid: u32, apps: &[String], secs: u64) -> Result<Vec<String>, String> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let now = find(exec, uid);
        let mut missing = Vec::new();
        let mut lines = Vec::new();
        for app in apps {
            match now.iter().find(|g| &g.app == app && exe_of(g.pid).as_deref() == Some(exec)) {
                Some(g) => lines.push(format!("The skin gateway for App {app} runs again from {exec} (pid {}).", g.pid)),
                None => missing.push(app.clone()),
            }
        }
        if missing.is_empty() {
            return Ok(lines);
        }
        if Instant::now() >= deadline {
            return Err(format!("the skin gateway for App {} isn't running again from {exec} after {secs} s", missing.join(", ")));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// move.json's `skinGateways`.
pub(super) fn json(gws: &[Gateway]) -> String {
    let items: Vec<String> = gws
        .iter()
        .map(|g| {
            let argv: Vec<String> = g.argv.iter().map(|a| jstr(a)).collect();
            format!("{{\"app\":{},\"listen\":{},\"pid\":{},\"argv\":[{}]}}", jstr(&g.app), jstr(&g.listen), g.pid, argv.join(","))
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// The Apps in move.json's `skinGateways` (none in a backup made before
/// the move recorded them); anything but a list of entries with an `app`
/// is refused.
pub(super) fn apps_in(v: Option<&crate::out::json::Value>) -> Result<Vec<String>, String> {
    use crate::out::json::Value;
    let bad = || "The backup's move.json has a skinGateways that isn't a list of gateways. Nothing was changed.".to_string();
    match v {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|it| match it {
                Value::Object(f) => super::str_field(f, "app").ok_or_else(bad),
                _ => Err(bad()),
            })
            .collect(),
        Some(_) => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_gateway_is_the_units_binary_in_skin_gateway_mode_with_an_app() {
        let exec = "/home/k2/.local/bin/k2-daemon";
        let g = gateway_of(7, &a(&[exec, "--skin-gateway", "--listen", "127.0.0.1:8788", "--upstream", "http://127.0.0.1:20100", "--app", "u-1", "--root", "/home/k2/ai/x-skin/web"]), exec).expect("a gateway");
        assert_eq!((g.pid, g.app.as_str(), g.listen.as_str()), (7, "u-1", "127.0.0.1:8788"));
        let eq = gateway_of(8, &a(&[exec, "--skin-gateway", "--listen=127.0.0.1:9", "--app=u-2"]), exec).expect("--flag=value");
        assert_eq!((eq.app.as_str(), eq.listen.as_str()), ("u-2", "127.0.0.1:9"));
        assert_eq!(gateway_of(9, &a(&[exec]), exec), None, "the daemon itself");
        assert_eq!(gateway_of(9, &a(&["/opt/other/k2-daemon", "--skin-gateway", "--app", "u"]), exec), None, "another binary");
        assert_eq!(gateway_of(9, &a(&[exec, "--skin-gateway", "--listen", "127.0.0.1:1"]), exec), None, "no --app");
        let j = json(&[g]);
        let v = crate::out::pylib::json::loads(&j).expect("json");
        assert_eq!(apps_in(Some(&v)), Ok(vec!["u-1".to_string()]));
        assert_eq!(apps_in(None), Ok(Vec::new()));
        for bad in ["\"corrupt\"", "[1]", "[{\"listen\":\"x\"}]", "{}"] {
            let v = crate::out::pylib::json::loads(bad).expect("json");
            assert!(apps_in(Some(&v)).is_err(), "{bad} was taken as a skinGateways list");
        }
    }

    fn spawn_gateway(exe: &Path, app: &str) -> std::process::Child {
        // A shell that waits, with a gateway's words after its script (its
        // positional arguments, never read), in a session of its own as the
        // daemon starts each gateway.
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new(exe);
        c.args(["-c", "sleep 30; true", "--skin-gateway", "--app", app, "--listen", "127.0.0.1:1"]);
        // SAFETY: setsid is async-signal-safe and has no preconditions.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        c.spawn().unwrap_or_else(|e| panic!("spawn {}: {e}", exe.display()))
    }

    fn test_ctx() -> (Ctx, User) {
        // SAFETY: geteuid and getegid have no preconditions.
        let (me, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let ctx = Ctx { root: std::path::PathBuf::from("/"), test: true, me, path: super::super::FIXED_PATH.into() };
        (ctx, User { name: "me".into(), uid: me, gid, home: std::env::temp_dir() })
    }

    /// The stop checks each pid again just before signalling it: a pid the
    /// scan saw as a gateway that is another process now (a pid used again)
    /// is never signalled, and a gateway still there is stopped.
    #[test]
    fn the_stop_signals_only_a_pid_that_is_still_the_gateway() {
        let (ctx, user) = test_ctx();
        if ctx.me == 0 {
            // as_user goes through runuser as root; this test runs as the
            // daemon user itself.
            panic!("run this test as a user, not root");
        }
        let exe = std::fs::canonicalize("/bin/sh").expect("sh");
        let exe_s = exe.to_string_lossy().into_owned();
        let mut gw = spawn_gateway(&exe, "u-stop");
        let mut other = std::process::Command::new(&exe).args(["-c", "sleep 30; true"]).spawn().expect("spawn other");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found = Vec::new();
        while Instant::now() < deadline && found.is_empty() {
            found = find(&exe_s, user.uid).into_iter().filter(|g| g.pid == gw.id()).collect();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(found.len(), 1, "the scan didn't find pid {}", gw.id());
        // The pid the scan saw, now another process's (as a pid used again
        // after the gateway ended would be).
        let reused = Gateway { pid: other.id(), ..found[0].clone() };
        let lines = stop(&ctx, &user, &exe_s, &[reused, found[0].clone()]).expect("stop");
        let other_alive = other.try_wait().expect("try_wait other").is_none();
        let gw_status = gw.wait().expect("wait gateway");
        let _ = other.kill();
        let _ = other.wait();
        assert!(other_alive, "the stop signalled pid {}, which isn't a gateway: {lines:?}", other.id());
        assert!(!gw_status.success(), "the gateway wasn't signalled: {lines:?}");
        assert!(lines[0].contains("had already stopped"), "{lines:?}");
        assert!(lines[1].starts_with("Stopped the skin gateway for App u-stop"), "{lines:?}");
    }

    /// The move back waits only for gateways running right before it; an App
    /// recorded at the move with none running now gets one line, no wait.
    #[test]
    fn an_app_recorded_but_not_running_is_said_not_waited_for() {
        let rec = vec!["u-gone".to_string(), "u-here".to_string()];
        let lines = not_waited(&rec, &["u-here".to_string()], &[], "/x/k2-daemon");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("The skin gateway for App u-gone ran before the move and wasn't running before going back"), "{lines:?}");
    }

    /// The scan finds a real process by its argv (this test's own child).
    #[test]
    fn the_scan_finds_a_running_gateway() {
        // A shell that waits, with a gateway's words after its script (they
        // are its positional arguments, never read).
        let exe = std::fs::canonicalize("/bin/sh").expect("sh");
        let exe_s = exe.to_string_lossy().into_owned();
        let mut child = std::process::Command::new(&exe).args(["-c", "sleep 30; true", "--skin-gateway", "--app", "u-scan", "--listen", "127.0.0.1:1"]).spawn();
        let Ok(c) = child.as_mut() else { panic!("spawn {exe_s}") };
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found = Vec::new();
        while Instant::now() < deadline {
            found = find(&exe_s, me).into_iter().filter(|g| g.pid == c.id()).collect();
            if !found.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = c.kill();
        let _ = c.wait();
        assert_eq!(found.len(), 1, "the scan didn't find pid {}", c.id());
        assert_eq!(found[0].app, "u-scan");
    }
}
