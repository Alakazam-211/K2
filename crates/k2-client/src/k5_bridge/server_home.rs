//! Whether this computer is a server, for K5's home rule (Rosson's go,
//! 12-06: upgrading a server from K2 to K5 changes nothing).
//!
//! Beside K2's home with nothing chosen, K5's daemon starts nothing and
//! waits for the desktop app's first screen ("Switch from K2" or "Start
//! fresh", [`super::home_choice`]). A server has no desktop app, so nobody
//! can ever answer: the daemon would stay stopped for good. On a server
//! K5's daemon keeps K2's `~/.k2` as its home instead, in place, and
//! records that once ([`super::home_choice::keep_k2_home`]).
//!
//! **The rule.** A server is a Linux computer where all of these hold:
//!
//! 1. **No desktop app of K2 or K5 is installed**: none of the GUI programs
//!    their Linux packages put down (`/usr/lib/k2/k2-gui` for Arch,
//!    `/usr/bin/k2-gui`, K5's `/usr/bin/k5-app`) and none of their desktop
//!    entries in the system's or this user's application folders. This is
//!    the reason for the rule itself: with an app here the first screen can
//!    ask, so the switch stays the person's.
//! 2. **No graphical display in the daemon's own environment**
//!    (`DISPLAY`, `WAYLAND_DISPLAY`): a daemon the app or a desktop
//!    session started has one.
//! 3. **Started by K2's server unit, or no display manager**: the daemon
//!    is the main process of a systemd *system* unit named
//!    `k2-daemon*.service` (what K2's server provisioning writes:
//!    `provision-k2-server.sh`, `bootstrap-k2-dedicated.sh`; the desktop
//!    never installs one), or, for a headless box set up with the user
//!    unit (`install-daemon.sh`, the daemon-only package), the system has
//!    no display manager enabled (`/etc/systemd/system/display-manager.service`,
//!    Debian's `/etc/X11/default-display-manager`).
//!
//! The facts are files the packages and systemd put down and the daemon's
//! own cgroup, not a guess from load or hardware. Every test fails closed:
//! a fact that can't be read counts toward "desktop" (a file that can't be
//! looked at counts as there). macOS and Windows are never servers here:
//! K5 reaches them only as the desktop app, whose first screen asks.
//!
//! Debug builds only: `K2_TEST_SERVER_ROOT` (an absolute folder) stands in
//! for `/` when the files are looked up, so the daemon's tests can play a
//! server and a desktop on one machine. Release builds compile it out.

use std::path::{Path, PathBuf};

/// The GUI programs K2's and K5's Linux packages install (relative to `/`).
pub const DESKTOP_APP_PROGRAMS: &[&str] = &["usr/lib/k2/k2-gui", "usr/bin/k2-gui", "usr/bin/k5-app"];

/// The desktop entries K2's and K5's packages (and AppImage integrators)
/// install: the brands' desktop ids and product names, either case.
pub const DESKTOP_ENTRY_NAMES: &[&str] = &[
    "k2.desktop",
    "K2.desktop",
    "k2-gui.desktop",
    "dev.k2.app.desktop",
    "k5.desktop",
    "K5.desktop",
    "k5-app.desktop",
    "dev.k5.app.desktop",
];

/// The system's application folders (relative to `/`).
pub const SYSTEM_APP_DIRS: &[&str] = &["usr/share/applications", "usr/local/share/applications"];

/// The files an enabled display manager leaves (relative to `/`).
pub const DISPLAY_MANAGER_FILES: &[&str] = &["etc/systemd/system/display-manager.service", "etc/X11/default-display-manager"];

/// The test stand-in for `/` (debug builds only).
pub const TEST_ROOT_ENV: &str = "K2_TEST_SERVER_ROOT";

/// What the rule looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFacts {
    /// Built for Linux.
    pub linux: bool,
    /// The first desktop-app file found (or that couldn't be looked at).
    pub desktop_app: Option<PathBuf>,
    /// The display variable set in the daemon's environment.
    pub display: Option<&'static str>,
    /// The first display-manager file found (or that couldn't be looked at).
    pub display_manager: Option<PathBuf>,
    /// The daemon's own system unit (`k2-daemon*.service` under
    /// `system.slice`), from its cgroup.
    pub system_unit: Option<String>,
}

impl ServerFacts {
    /// The rule (module doc).
    pub fn is_server(&self) -> bool {
        self.linux && self.desktop_app.is_none() && self.display.is_none() && (self.system_unit.is_some() || self.display_manager.is_none())
    }

    /// Why this is not a server, naming only the facts that decide it: the
    /// desktop app's file (or desktop entry), the display variable that is
    /// set, the display manager's file when no server unit started the
    /// daemon, or another OS. `None` when it is a server.
    pub fn why_not_server(&self) -> Option<String> {
        if self.is_server() {
            return None;
        }
        let mut v = Vec::new();
        if !self.linux {
            v.push("not Linux".to_string());
        }
        if let Some(p) = &self.desktop_app {
            v.push(format!("a desktop app at {}", p.display()));
        }
        if let Some(d) = self.display {
            v.push(format!("{d} is set in the daemon's environment"));
        }
        if self.system_unit.is_none() {
            if let Some(p) = &self.display_manager {
                v.push(format!("a display manager ({}) and no server unit started the daemon", p.display()));
            }
        }
        Some(v.join("; "))
    }

    /// One line for the daemon's log: what decided it.
    pub fn describe(&self) -> String {
        let mut v = Vec::new();
        if !self.linux {
            v.push("not Linux".to_string());
        }
        match &self.desktop_app {
            Some(p) => v.push(format!("a desktop app at {}", p.display())),
            None => v.push("no desktop app".into()),
        }
        if let Some(d) = self.display {
            v.push(format!("{d} is set"));
        }
        match (&self.system_unit, &self.display_manager) {
            (Some(u), _) => v.push(format!("started by the system unit {u}")),
            (None, Some(p)) => v.push(format!("a display manager ({})", p.display())),
            (None, None) => v.push("no display manager".into()),
        }
        v.join(", ")
    }
}

/// Whether anything is at `p` (a link counts, dangling or not). An error
/// other than "not there" counts as there (fail closed).
fn there(p: &Path) -> bool {
    match std::fs::symlink_metadata(p) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// The daemon's own system unit from its `/proc/self/cgroup` text: a
/// `<unit prefix>-daemon*.service` directly under `/system.slice/` (cgroup
/// v2's `0::` line, or v1's `name=systemd`). Never one under a user's
/// manager (`user@<uid>.service`), a login session or another service (a
/// compute job, a test).
pub fn system_unit_from_cgroup(text: &str) -> Option<String> {
    let path = text.lines().find_map(|l| l.strip_prefix("0::")).or_else(|| text.lines().find_map(|l| l.split_once(":name=systemd:").map(|(_, p)| p)))?;
    let rest = path.trim().strip_prefix("/system.slice/")?;
    let unit = rest.split('/').next()?;
    let prefix = format!("{}-daemon", k2_brand::machine::UNIT_PREFIX);
    (unit.starts_with(&prefix) && unit.ends_with(".service") && !unit.contains('@')).then(|| unit.to_string())
}

/// The facts under `root` (`/` for real), for the user home `user_home`,
/// with the daemon's environment read through `var` and its cgroup text.
pub fn facts_in(linux: bool, root: &Path, user_home: &Path, var: &dyn Fn(&str) -> Option<std::ffi::OsString>, cgroup: &str) -> ServerFacts {
    let user_apps = user_home.join(".local").join("share").join("applications");
    let entry_dirs: Vec<PathBuf> = SYSTEM_APP_DIRS.iter().map(|d| root.join(d)).chain(std::iter::once(user_apps)).collect();
    let desktop_app = DESKTOP_APP_PROGRAMS
        .iter()
        .map(|p| root.join(p))
        .chain(entry_dirs.iter().flat_map(|d| DESKTOP_ENTRY_NAMES.iter().map(move |n| d.join(n))))
        .find(|p| there(p));
    let display = ["WAYLAND_DISPLAY", "DISPLAY"].into_iter().find(|k| var(k).is_some_and(|v| !v.is_empty()));
    let display_manager = DISPLAY_MANAGER_FILES.iter().map(|p| root.join(p)).find(|p| there(p));
    ServerFacts { linux, desktop_app, display, display_manager, system_unit: system_unit_from_cgroup(cgroup) }
}

/// The root the files are looked up under: `/`, or in a debug build the
/// test stand-in when it is set (an absolute folder; anything else panics
/// with its name).
fn root() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(r) = std::env::var_os(TEST_ROOT_ENV) {
        let r = PathBuf::from(r);
        assert!(r.is_absolute(), "{TEST_ROOT_ENV} must be an absolute folder: {}", r.display());
        return r;
    }
    PathBuf::from("/")
}

/// The facts for this process and the user home `user_home`.
pub fn facts_here(user_home: &Path) -> ServerFacts {
    let root = root();
    let cgroup = std::fs::read_to_string(root.join("proc/self/cgroup")).unwrap_or_default();
    facts_in(cfg!(target_os = "linux"), &root, user_home, &|k| std::env::var_os(k), &cgroup)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        let d = std::env::temp_dir().join(format!("k5-server-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(d.join("home")).unwrap();
        d
    }

    fn put(root: &Path, rel: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"x").unwrap();
    }

    const SYSTEM: &str = "0::/system.slice/k2-daemon.service\n";
    const USER: &str = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/k2-daemon.service\n";
    fn none(_: &str) -> Option<std::ffi::OsString> {
        None
    }

    /// A bare Linux box (nothing of a desktop) is a server, under the
    /// system unit or the user unit.
    #[test]
    fn a_headless_linux_box_is_a_server() {
        let r = root();
        for cg in [SYSTEM, USER, ""] {
            let f = facts_in(true, &r, &r.join("home"), &none, cg);
            assert!(f.is_server(), "{cg:?}: {f:?}");
        }
        std::fs::remove_dir_all(&r).unwrap();
    }

    /// Any desktop app of K2 or K5 makes it a desktop, whatever else holds;
    /// so do a display in the environment and macOS / Windows.
    #[test]
    fn a_desktop_app_a_display_or_another_os_is_never_a_server() {
        let mut found = Vec::new();
        for rel in DESKTOP_APP_PROGRAMS.iter().map(|p| p.to_string()).chain(SYSTEM_APP_DIRS.iter().flat_map(|d| DESKTOP_ENTRY_NAMES.iter().map(move |n| format!("{d}/{n}")))) {
            let r = root();
            put(&r, &rel);
            let f = facts_in(true, &r, &r.join("home"), &none, SYSTEM);
            assert!(!f.is_server(), "{rel}: {f:?}");
            found.push(f.desktop_app.unwrap());
            std::fs::remove_dir_all(&r).unwrap();
        }
        assert_eq!(found.len(), DESKTOP_APP_PROGRAMS.len() + SYSTEM_APP_DIRS.len() * DESKTOP_ENTRY_NAMES.len());
        // This user's own desktop entry (an AppImage integrated by hand).
        let r = root();
        put(&r, "home/.local/share/applications/dev.k5.app.desktop");
        assert!(!facts_in(true, &r, &r.join("home"), &none, SYSTEM).is_server());
        std::fs::remove_dir_all(&r).unwrap();
        // A dangling link at a program's name still counts (fail closed).
        let r = root();
        std::fs::create_dir_all(r.join("usr/bin")).unwrap();
        std::os::unix::fs::symlink(r.join("gone"), r.join("usr/bin/k5-app")).unwrap();
        assert!(!facts_in(true, &r, &r.join("home"), &none, SYSTEM).is_server());
        std::fs::remove_dir_all(&r).unwrap();
        // A display in the daemon's environment.
        let r = root();
        for k in ["DISPLAY", "WAYLAND_DISPLAY"] {
            let var = move |n: &str| (n == k).then(|| std::ffi::OsString::from(":0"));
            assert!(!facts_in(true, &r, &r.join("home"), &var, SYSTEM).is_server(), "{k}");
        }
        // Not Linux.
        assert!(!facts_in(false, &r, &r.join("home"), &none, SYSTEM).is_server());
        std::fs::remove_dir_all(&r).unwrap();
    }

    /// A display manager makes it a desktop unless K2's server unit
    /// started the daemon (a server with a remote-desktop setup).
    #[test]
    fn a_display_manager_is_a_desktop_unless_the_server_unit_started_it() {
        for dm in DISPLAY_MANAGER_FILES {
            let r = root();
            put(&r, dm);
            assert!(!facts_in(true, &r, &r.join("home"), &none, USER).is_server(), "{dm} under the user unit");
            assert!(!facts_in(true, &r, &r.join("home"), &none, "").is_server(), "{dm} with no unit");
            assert!(facts_in(true, &r, &r.join("home"), &none, SYSTEM).is_server(), "{dm} under the server unit");
            std::fs::remove_dir_all(&r).unwrap();
        }
    }

    /// The daemon's exit-77 line (0.47.3) names what made it a desktop: the
    /// desktop app's file, the display variable, the display manager with
    /// no server unit; nothing for a server.
    #[test]
    fn why_not_a_server_names_the_deciding_facts() {
        let r = root();
        assert_eq!(facts_in(true, &r, &r.join("home"), &none, SYSTEM).why_not_server(), None, "a server");
        put(&r, "usr/bin/k5-app");
        let var = |n: &str| (n == "DISPLAY").then(|| std::ffi::OsString::from(":0"));
        let why = facts_in(true, &r, &r.join("home"), &var, SYSTEM).why_not_server().expect("a desktop");
        assert_eq!(why, format!("a desktop app at {}; DISPLAY is set in the daemon's environment", r.join("usr/bin/k5-app").display()));
        std::fs::remove_dir_all(&r).unwrap();
        let r = root();
        let var = |n: &str| (n == "WAYLAND_DISPLAY").then(|| std::ffi::OsString::from("wayland-0"));
        assert_eq!(facts_in(true, &r, &r.join("home"), &var, USER).why_not_server().as_deref(), Some("WAYLAND_DISPLAY is set in the daemon's environment"));
        put(&r, DISPLAY_MANAGER_FILES[0]);
        let why = facts_in(true, &r, &r.join("home"), &none, USER).why_not_server().expect("a display manager");
        assert_eq!(why, format!("a display manager ({}) and no server unit started the daemon", r.join(DISPLAY_MANAGER_FILES[0]).display()));
        assert_eq!(facts_in(false, &r, &r.join("home"), &none, SYSTEM).why_not_server().as_deref(), Some("not Linux"));
        std::fs::remove_dir_all(&r).unwrap();
    }

    #[test]
    fn only_the_daemons_own_system_unit_counts() {
        assert_eq!(system_unit_from_cgroup(SYSTEM).as_deref(), Some("k2-daemon.service"));
        assert_eq!(system_unit_from_cgroup("0::/system.slice/k2-daemon-std.service\n").as_deref(), Some("k2-daemon-std.service"));
        assert_eq!(system_unit_from_cgroup("12:cpu:/x\n1:name=systemd:/system.slice/k2-daemon.service\n").as_deref(), Some("k2-daemon.service"));
        for no in [
            USER,
            "0::/system.slice/k2-node.service/job-1\n",
            "0::/system.slice/sshd.service\n",
            "0::/system.slice/k2-daemon@x.service\n",
            "0::/user.slice/user-1000.slice/session-3.scope\n",
            "0::/\n",
            "",
        ] {
            assert_eq!(system_unit_from_cgroup(no), None, "{no:?}");
        }
    }
}
