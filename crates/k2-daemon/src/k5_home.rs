//! "Stopped for good": the daemon takes itself out of its supervisor and
//! exits 77 (`daemon_lifecycle::EXIT_STOPPED_FOR_GOOD`), before it writes
//! anything. Every brand uses it for a database a newer build moved past
//! (a floor migration); K2 also uses it once its home moved to K5 and the
//! facts agree (`k5_handover::boot`), and K5 beside K2's undecided home on
//! a computer that isn't a server (`daemon_main::server_hold_line` logs
//! which desktop app file or display variable decided it).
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

use k2_core::daemon_lifecycle::EXIT_STOPPED_FOR_GOOD;

/// The daemon's systemd unit, as every unit file K2 writes names it.
pub const DAEMON_UNIT: &str = "k2-daemon.service";

/// Leave the supervisor and answer the exit code for "stopped for good"
/// (77): also for a database a newer build refused (a floor migration).
pub fn stop_for_good() -> i32 {
    leave_supervisor();
    EXIT_STOPPED_FOR_GOOD
}

fn leave_supervisor() {
    #[cfg(target_os = "macos")]
    {
        let label = std::env::var("XPC_SERVICE_NAME").ok();
        if label.as_deref() == Some(k2_core::daemon_lifecycle::DAEMON_LAUNCH_AGENT_LABEL) {
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            let args = k2_core::daemon_lifecycle::launchctl_bootout_args(uid);
            eprintln!("[daemon/boot] stopped for good: launchctl {}", args.join(" "));
            // launchd ends this process as part of the bootout; spawn, so
            // the exit below is ours whichever comes first.
            let _ = k2_core::bg_proc::command("/bin/launchctl").args(&args).spawn();
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    #[cfg(target_os = "linux")]
    {
        let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        if let Some(unit) = user_unit_from_cgroup(&cgroup).filter(|u| u == DAEMON_UNIT) {
            eprintln!("[daemon/boot] stopped for good: systemctl --user stop --no-block {unit}");
            let _ = k2_core::bg_proc::command("systemctl").args(["--user", "stop", "--no-block", &unit]).status();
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
        let want = format!("RestartPreventExitStatus={}", EXIT_STOPPED_FOR_GOOD);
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
        // K5's packages are built from those files (packaging/linux-brand.py
        // changes descriptions and names only, never the stop's line).
        assert!(!include_str!("../../../packaging/linux-brand.py").contains("RestartPreventExitStatus"), "the brand pass leaves the stop's line alone");
    }

    /// Every unit K5 writes or expects carries the stop's code (0.47.3): a
    /// K5 daemon on a computer that isn't a server exits 77 beside K2's
    /// undecided home. The files above (its packages), the switch's own
    /// user unit here, and the k5 program's `daemon install` unit (its own
    /// test: k5-cli's `the_unit_and_the_plist_are_the_shell_s`, every brand).
    #[cfg(all(unix, k2_bridge_receive))]
    #[test]
    fn the_switchs_own_unit_prevents_a_restart_after_the_stop() {
        let want = format!("RestartPreventExitStatus={}", EXIT_STOPPED_FOR_GOOD);
        let unit = k2_core::takeover::plan::linux_unit("K5 daemon", std::path::Path::new("/usr/bin/k2-daemon"));
        assert_eq!(unit.lines().filter(|l| *l == want).count(), 1, "{unit}");
        assert!(unit.lines().any(|l| l.starts_with("Restart=")), "{unit}");
    }
}
