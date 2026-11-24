//! The K5 bridge's stop at boot (K5 plan, Amendment 3; the home marker
//! note, sections 2, 8 and 9): when K5's takeover marker says another
//! program owns this home, or a newer version moved it, the daemon logs one
//! line, takes itself out of its supervisor and exits
//! [`k2_core::takeover_marker::EXIT_K5_OWNS_HOME`] (77), before it writes
//! anything.
//!
//! Leaving the supervisor, because a unit or plist line only reaches
//! installs that got the new file:
//! - macOS: when launchd started it under the daemon's label
//!   (`XPC_SERVICE_NAME`), `launchctl bootout gui/<uid>/dev.k2.daemon`. Never
//!   for any other label: a daemon started by hand from a terminal inherits
//!   the terminal's own service name.
//! - Linux: when it runs in the daemon's own user unit ([`DAEMON_UNIT`],
//!   its cgroup under `user@<uid>`), `systemctl --user stop --no-block` it
//!   (a stop is not a failure, so `Restart=always` does not fire). Never
//!   another unit: a daemon started inside some other service (a compute
//!   job, a test) must not stop that service. A system unit can't be stopped from
//!   inside; its `RestartPreventExitStatus=77` line does it.
//! - Windows: the supervisor is ours, and 77 ends its loop (`keep_alive`).

use k2_core::takeover_marker;

/// The daemon's systemd unit, as every unit file K2 writes names it.
pub const DAEMON_UNIT: &str = "k2-daemon.service";

/// The check, and the stop when it says so: `Some(77)` to exit with.
pub fn stop_if_k5_owns_home() -> Option<i32> {
    let owner = takeover_marker::check_this_process(env!("CARGO_PKG_VERSION"));
    if let Some(line) = owner.log_line() {
        eprintln!("[daemon/boot] {line}");
    }
    if !owner.stops() {
        return None;
    }
    Some(stop_for_good())
}

/// Leave the supervisor and answer the exit code for "stopped for good"
/// (77): also for a database a newer build refused (a floor migration).
pub fn stop_for_good() -> i32 {
    leave_supervisor();
    takeover_marker::EXIT_K5_OWNS_HOME
}

fn leave_supervisor() {
    #[cfg(target_os = "macos")]
    {
        let label = std::env::var("XPC_SERVICE_NAME").ok();
        if label.as_deref() == Some(k2_core::daemon_lifecycle::DAEMON_LAUNCH_AGENT_LABEL) {
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            let args = k2_core::daemon_lifecycle::launchctl_bootout_args(uid);
            eprintln!("[daemon/boot] [k5-marker] launchctl {}", args.join(" "));
            // launchd ends this process as part of the bootout; spawn, so
            // the exit below is ours whichever comes first.
            let _ = std::process::Command::new("/bin/launchctl").args(&args).spawn();
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    #[cfg(target_os = "linux")]
    {
        let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        if let Some(unit) = user_unit_from_cgroup(&cgroup).filter(|u| u == DAEMON_UNIT) {
            eprintln!("[daemon/boot] [k5-marker] systemctl --user stop --no-block {unit}");
            let _ = std::process::Command::new("systemctl").args(["--user", "stop", "--no-block", &unit]).status();
        }
    }
}

/// The user unit this process runs in, from `/proc/self/cgroup`: the last
/// `*.service` part of a path under `user@<uid>.service` (the user's own
/// systemd), never that manager itself. `None` for a system unit, a login
/// session (a person ran it by hand) or no systemd.
pub fn user_unit_from_cgroup(text: &str) -> Option<String> {
    let path = text.lines().find_map(|l| l.strip_prefix("0::")).or_else(|| text.lines().find_map(|l| l.split_once(":name=systemd:").map(|(_, p)| p)))?;
    let parts: Vec<&str> = path.split('/').collect();
    let manager = parts.iter().position(|p| p.starts_with("user@") && p.ends_with(".service"))?;
    let unit = parts[manager + 1..].iter().rev().find(|p| p.ends_with(".service"))?;
    Some((*unit).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_unit_comes_from_the_cgroup_path() {
        let unit = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/k2-daemon.service\n";
        assert_eq!(user_unit_from_cgroup(unit).as_deref(), Some("k2-daemon.service"));
        let v1 = "12:cpu:/x\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/k2-daemon.service\n";
        assert_eq!(user_unit_from_cgroup(v1).as_deref(), Some("k2-daemon.service"));
        for none in [
            "0::/system.slice/k2-daemon.service\n",
            "0::/user.slice/user-1000.slice/session-3.scope\n",
            "0::/user.slice/user-1000.slice/user@1000.service/init.scope\n",
            "0::/\n",
            "",
        ] {
            assert_eq!(user_unit_from_cgroup(none), None, "{none:?}");
        }
    }

    /// Every systemd unit K2 writes for the daemon carries the stop's code,
    /// the same number the daemon exits with, so systemd never starts it
    /// again; and each still restarts after a clean exit (updates use it).
    #[test]
    fn every_daemon_unit_prevents_a_restart_after_the_k5_stop() {
        let want = format!("RestartPreventExitStatus={}", takeover_marker::EXIT_K5_OWNS_HOME);
        let files: [(&str, &str); 6] = [
            ("packaging/arch/k2-daemon.service", include_str!("../../../packaging/arch/k2-daemon.service")),
            ("scripts/package-daemon-deb.sh", include_str!("../../../scripts/package-daemon-deb.sh")),
            ("cli/src/daemon-install.sh", include_str!("../../../cli/src/daemon-install.sh")),
            ("scripts/install-daemon.sh", include_str!("../../../scripts/install-daemon.sh")),
            ("scripts/provision-k2-server.sh", include_str!("../../../scripts/provision-k2-server.sh")),
            ("scripts/bootstrap-k2-dedicated.sh", include_str!("../../../scripts/bootstrap-k2-dedicated.sh")),
        ];
        for (name, text) in files {
            assert_eq!(text.lines().filter(|l| l.trim() == want).count(), 1, "{name} carries {want} once");
            assert!(text.lines().any(|l| l.trim() == "Restart=always"), "{name} still restarts");
            assert!(!text.lines().any(|l| l.trim().starts_with("RestartPreventExitStatus=") && l.trim().split('=').nth(1).is_some_and(|v| v.split_whitespace().any(|c| c == "0"))), "{name}: 0 must restart");
        }
    }
}
