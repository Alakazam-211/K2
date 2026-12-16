//! The move and the move back, and the skin gateways (`k2-daemon
//! --skin-gateway ... --app <id>`): the loopback helper a published `--skin`
//! site runs. The daemon starts each one detached (its own session and
//! process group) so it outlives restarts and updates (the unit's
//! `KillMode=process`), and a daemon that boots re-adopts a helper whose pid
//! is alive and whose port answers, whatever binary it runs. So a plain
//! binary swap and restart would leave K2's old helper (a deleted binary)
//! serving the site under K5, and K5's under K2 on the way back.
//!
//! What the move does: before the restart it stops every such helper that
//! runs the unit's daemon path as the daemon user (its process group, as
//! that user), so the daemon that boots finds the pid gone and the port
//! free and starts the helper again from its own binary (the
//! `published_services` row says it should run); after the daemon is ready
//! it checks every helper it stopped runs again, from the binary now at
//! ExecStart (not a deleted one). move.json records each helper's argv. The
//! move back does the same the other way. Guests of such a site sign in
//! again (their sessions live in the helper's memory).
//!
//! Processes are real wherever the move runs, so the scan is /proc itself
//! (also under the test stand-in).

use super::{as_user, jstr, Ctx, User};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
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

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Stops each gateway (its process group, TERM then KILL, as the daemon
/// user) and waits until it is gone: the lines to say.
pub(super) fn stop(ctx: &Ctx, user: &User, gws: &[Gateway]) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for g in gws {
        let group = format!("-{}", g.pid);
        let _ = as_user(ctx, user, "kill", &["-TERM", "--", group.as_str()]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while alive(g.pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        if alive(g.pid) {
            let _ = as_user(ctx, user, "kill", &["-KILL", "--", group.as_str()]);
            let deadline = Instant::now() + Duration::from_secs(5);
            while alive(g.pid) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if alive(g.pid) {
            return Err(format!("the skin gateway for App {} (pid {}) didn't stop", g.app, g.pid));
        }
        lines.push(format!("Stopped the skin gateway for App {} (pid {}, {}): the daemon that starts next starts it again from its own binary.", g.app, g.pid, if g.listen.is_empty() { "no --listen" } else { g.listen.as_str() }));
    }
    Ok(lines)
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

/// The Apps in move.json's `skinGateways` (none in a backup made before).
pub(super) fn apps_in(v: Option<&crate::out::json::Value>) -> Vec<String> {
    use crate::out::json::Value;
    let Some(Value::Array(items)) = v else { return Vec::new() };
    items
        .iter()
        .filter_map(|it| match it {
            Value::Object(f) => super::str_field(f, "app"),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(apps_in(Some(&v)), vec!["u-1".to_string()]);
        assert!(apps_in(None).is_empty());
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
