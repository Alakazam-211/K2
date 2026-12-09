//! What one takeover acts on: the old app's install (K2, as fielded) and
//! this app's (the successor), as plain paths and labels.
//!
//! **The predecessor's names are facts, not brand values.** K2 shipped
//! with `dev.k2.app`, `~/.k2`, the `dev.k2.*` LaunchAgents (and the
//! `k2-daemon` user unit on Linux) and the `k2` links, and every install in
//! the field has exactly those. They are spelled here once
//! ([`predecessor`]) and never come from the brand file: a k5 build must
//! find K2's things even though its own brand says k5.
//!
//! **The homes are found exactly as K2 finds them** (PRD 12.3.7 MUST 4):
//! the user home from the user record (`k5_bridge::real_home`, never
//! `HOME`), K2's home `<it>/.k2`, K5's `<it>/.k5`
//! (`paths::K5_HOME_DIR_NAME`, whatever the brand's `machine.home` says),
//! and K5's journal folder from `k5_bridge::handoff::journal_dir`, the one
//! function K2 reads the handoff file through.
//!
//! **This app's names come from the brand** (L1's per-brand ids: the
//! bundle id and labels), through [`Plan::for_this_mac`] and its caller.

use std::path::{Path, PathBuf};

use super::os::Job;

/// K2 as installed in the field (0.40 to the bridge).
pub mod predecessor {
    /// The app's bundle id.
    pub const BUNDLE_ID: &str = "dev.k2.app";
    /// The app, where the installer and the in-app updater put it.
    pub const APP_PATH: &str = "/Applications/K2.app";
    /// The data home's folder name under the person's home.
    pub const HOME_DIR: &str = ".k2";
    /// The command's names K2 links (`~/.local/bin`, `/usr/local/bin`).
    pub const CLI_NAMES: [&str; 3] = ["k2", "k5", "k2so"];
    /// The person's LaunchAgents K2 installs, the daemon first. (The power
    /// helper is a root LaunchDaemon, `/Library/LaunchDaemons`, and is the
    /// root helper's business, never the takeover's.)
    pub const LAUNCH_AGENTS: [&str; 5] = [
        "dev.k2.daemon",
        "dev.k2.menubar",
        "dev.k2.heartbeat",
        "dev.k2.deskd",
        "dev.k2.claude-auth",
    ];
    /// The Linux desktop's user unit (the AppImage's daemon).
    pub const LINUX_UNIT: &str = "k2-daemon.service";
    /// The bridge: the oldest K2 that refuses while a takeover is pending
    /// (PRD 6.9 step 1). One file holds it (`brand/k2-bridge-version.txt`).
    pub fn bridge_version() -> &'static str {
        crate::takeover_marker::bridge_version()
    }
}

/// A command link the takeover re-points at this app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliLink {
    /// The link (`~/.local/bin/k2`).
    pub link: PathBuf,
    /// What it should run after the takeover (inside this app).
    pub target: PathBuf,
    /// Create it when it is missing (the next name, `k5`); otherwise a
    /// missing link is left missing.
    pub create: bool,
    /// A link every account on this computer reaches (`/usr/local/bin`):
    /// left alone while another account still uses K2 (PRD 14).
    pub shared: bool,
}

/// Everything the engine needs. Built by [`Plan::for_this_mac`] /
/// [`Plan::for_this_linux`] in the product and by hand in tests and the rig.
#[derive(Debug, Clone)]
pub struct Plan {
    /// The person's home, from the user record.
    pub user_home: PathBuf,
    /// The old data home (`~/.k2`).
    pub old_home: PathBuf,
    /// The new data home (`~/.k5`).
    pub new_home: PathBuf,
    /// The old app bundle, when there is one to quit and to Trash.
    pub old_app: Option<PathBuf>,
    /// This app's bundle (or the rig's stand-in).
    pub new_app: PathBuf,
    /// The old app's jobs, the daemon first.
    pub old_jobs: Vec<Job>,
    /// This app's jobs, the daemon first. May have the same labels as
    /// `old_jobs` (then only the program inside the file differs).
    pub new_jobs: Vec<Job>,
    /// The new daemon job's file (a LaunchAgent plist), written by
    /// `start-new` and removed by its undo. `None`: the job needs no file
    /// or the caller wrote it.
    pub new_daemon_file: Option<Vec<u8>>,
    /// The folder the new job's logs go to, outside both homes: made 0700
    /// by `start-new` before the job starts, never left to launchd (0.47.3).
    /// `None`: the job logs elsewhere (the journal).
    pub new_log_dir: Option<PathBuf>,
    pub cli_links: Vec<CliLink>,
    /// The progress record, in K5's journal folder: outside both homes,
    /// so it survives a move in either direction.
    pub journal: PathBuf,
    /// What the marker names as the owner (M4): K5's daemon program.
    pub owner_binary: PathBuf,
    pub owner_kind: String,
    pub owner_id: String,
    pub by_version: String,
    /// Seconds to wait for the old app to quit, the old daemon to stop
    /// and the new one to answer.
    pub quit_secs: u64,
    pub stop_secs: u64,
    pub ready_secs: u64,
}

/// The ids of this build (from the brand, through the caller).
#[derive(Debug, Clone)]
pub struct OwnIds<'a> {
    /// This app's bundle id (`dev.k5.app`).
    pub bundle_id: &'a str,
    /// This build's LaunchAgent labels, the daemon first.
    pub launch_agents: &'a [&'a str],
    /// This build's command names, linked at the bundle's CLI.
    pub cli_names: &'a [&'a str],
    pub version: &'a str,
}

/// The journal's file name in K5's journal folder.
pub const JOURNAL_FILE: &str = "takeover-progress.json";

impl Plan {
    /// The journal folder (K5's, where the handoff file and the takeover
    /// socket live too).
    pub fn journal_dir(&self) -> PathBuf {
        self.journal.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    fn links(user_home: &Path, cli_target: &Path, own: &OwnIds<'_>, system_bin: bool) -> Vec<CliLink> {
        let mut cli_links = Vec::new();
        let user_bin = crate::cli_install::user_bin_dir(user_home);
        let mut dirs = vec![user_bin.clone()];
        if system_bin {
            dirs.push(PathBuf::from(crate::cli_install::SYSTEM_BIN));
        }
        for dir in dirs {
            for name in predecessor::CLI_NAMES {
                let ours = own.cli_names.contains(&name);
                cli_links.push(CliLink {
                    link: dir.join(name),
                    target: cli_target.to_path_buf(),
                    // Only this build's own names are created; K2's other
                    // names are re-pointed only where they exist.
                    create: ours && dir == user_bin,
                    shared: dir != user_bin,
                });
            }
        }
        cli_links
    }

    /// The plan on a Mac: the person's home (from the user record),
    /// `/Applications/K2.app`, `~/Library/LaunchAgents`, `~/.local/bin`
    /// and `/usr/local/bin`, with this app at `new_app` and its daemon at
    /// `owner_binary`. `None` when the journal folder can't be named.
    #[cfg(unix)]
    pub fn for_this_mac(user_home: &Path, new_app: &Path, owner_binary: &Path, cli_target: &Path, own: &OwnIds<'_>) -> Option<Plan> {
        let agents = user_home.join("Library").join("LaunchAgents");
        let job = |label: &str| Job { label: label.to_string(), file: agents.join(format!("{label}.plist")) };
        let (old_home, new_home) = (user_home.join(predecessor::HOME_DIR), crate::paths::k5_home_in(user_home));
        let log_dir = crate::wake::launchd_log_dir_in(user_home);
        Some(Plan {
            user_home: user_home.to_path_buf(),
            // Made by start-new only when it's outside both homes.
            new_log_dir: (!log_dir.starts_with(&old_home) && !log_dir.starts_with(&new_home)).then(|| log_dir.clone()),
            old_home,
            new_home,
            old_app: Some(PathBuf::from(predecessor::APP_PATH)),
            new_app: new_app.to_path_buf(),
            old_jobs: predecessor::LAUNCH_AGENTS.iter().map(|l| job(l)).collect(),
            new_jobs: own.launch_agents.iter().map(|l| job(l)).collect(),
            // The daemon plist the app's own install writes (its label and
            // AssociatedBundleIdentifiers are the brand's, L1), its logs
            // outside both homes (`wake::launchd_log_dir_in`): launchd
            // opens them at the spawn, before K5's daemon moves the home,
            // and a log under ~/.k5 made the move refuse (0.47.2, 12-09).
            new_daemon_file: Some(
                crate::wake::DaemonPlist::canonical_logs_in(owner_binary.to_path_buf(), log_dir).to_xml().into_bytes(),
            ),
            cli_links: Self::links(user_home, cli_target, own, true),
            journal: crate::k5_bridge::handoff::journal_dir(user_home)?.join(JOURNAL_FILE),
            owner_binary: owner_binary.to_path_buf(),
            owner_kind: "macos-app".to_string(),
            owner_id: own.bundle_id.to_string(),
            by_version: own.version.to_string(),
            quit_secs: 20,
            stop_secs: 30,
            ready_secs: 90,
        })
    }

    /// The plan on a Linux desktop running K2's AppImage (runbook 4.3, E2):
    /// K2's daemon is the `k2-daemon.service` user unit; K5's is the unit
    /// `new_unit` the plan writes (`new_unit_file`, pointing at K5's
    /// daemon). There is no app bundle to quit or Trash: K2's AppImage is a
    /// file the person keeps or deletes. The CLI links are `~/.local/bin`'s
    /// only (`/usr/local/bin` is the packages').
    #[cfg(unix)]
    #[allow(clippy::too_many_arguments)]
    pub fn for_this_linux(
        user_home: &Path,
        new_app: &Path,
        owner_binary: &Path,
        cli_target: &Path,
        new_unit: &str,
        new_unit_file: Vec<u8>,
        own: &OwnIds<'_>,
    ) -> Option<Plan> {
        let units = user_home.join(".config").join("systemd").join("user");
        let job = |label: &str| Job { label: label.to_string(), file: units.join(label) };
        Some(Plan {
            user_home: user_home.to_path_buf(),
            old_home: user_home.join(predecessor::HOME_DIR),
            new_home: crate::paths::k5_home_in(user_home),
            old_app: None,
            new_app: new_app.to_path_buf(),
            old_jobs: vec![job(predecessor::LINUX_UNIT)],
            new_jobs: vec![job(new_unit)],
            new_daemon_file: Some(new_unit_file),
            new_log_dir: None,
            cli_links: Self::links(user_home, cli_target, own, false),
            journal: crate::k5_bridge::handoff::journal_dir(user_home)?.join(JOURNAL_FILE),
            owner_binary: owner_binary.to_path_buf(),
            owner_kind: "systemd-user".to_string(),
            owner_id: new_unit.to_string(),
            by_version: own.version.to_string(),
            quit_secs: 20,
            stop_secs: 30,
            ready_secs: 90,
        })
    }

    /// Where the old jobs' files wait while the takeover runs (beside the
    /// journal, so an undo after a crash still finds them).
    pub fn backup_dir(&self) -> PathBuf {
        let mut p = self.journal.clone().into_os_string();
        p.push(".d");
        PathBuf::from(p)
    }

    /// The pending flag (PRD 11.2) in K2's home.
    pub fn pending_flag(&self) -> PathBuf {
        self.old_home.join(crate::k5_bridge::pending::PENDING_FILE)
    }
}

/// Where systemd keeps *system* units (relative to `/`): the admin's, the
/// runtime's, and the packages' folders.
pub const SYSTEM_UNIT_DIRS: &[&str] = &["etc/systemd/system", "run/systemd/system", "usr/local/lib/systemd/system", "usr/lib/systemd/system", "lib/systemd/system"];

/// A system unit named `unit` under `root` (`/` for real): the first of
/// [`SYSTEM_UNIT_DIRS`] that has one. A link counts (dangling or not, a
/// masked unit is a link to /dev/null), and so does a name that can't be
/// looked at (fail closed): `None` only when every folder answers "not
/// there".
pub fn system_unit_named(root: &Path, unit: &str) -> Option<PathBuf> {
    SYSTEM_UNIT_DIRS.iter().map(|d| root.join(d).join(unit)).find(|p| match std::fs::symlink_metadata(p) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    })
}

/// Why the Linux switch refuses (the Kessel Steward, 0.47.3): K5's daemon
/// on a desktop is the user unit `unit` the plan writes
/// (`~/.config/systemd/user/<unit>`), and a system unit of the same name
/// (`found`: a server's provisioning, `provision-k2-server.sh`, or a
/// package's) already runs a daemon for this computer. Two units of one
/// name would be two daemons on one home, and `systemctl` would name
/// either. The switch never writes the competing user unit; it doesn't
/// adopt the system one either (that needs root, and a server keeps its
/// home in place without a switch: `k5_bridge::server_home`).
pub fn system_unit_refusal(product: &str, unit: &str, found: &Path) -> String {
    format!(
        "this computer runs its daemon as the system service {unit} ({}), so {product} won't add a user service of the same name beside it (one daemon only). A server moves to {product} by updating that daemon in place, keeping its home; to switch this desktop instead, remove the system service first (sudo systemctl disable --now {unit}, then delete {}).",
        found.display(),
        found.display()
    )
}

/// A systemd user unit for K5's daemon on a Linux desktop (the AppImage's
/// daemon, `ExecStart` the program inside the AppImage's mount or its
/// extracted copy). Exit 77 means "stopped for good" there too.
pub fn linux_unit(description: &str, program: &Path) -> String {
    format!(
        "[Unit]\nDescription={description}\nAfter=default.target\n\n[Service]\nType=simple\nExecStart=\"{}\"\nRestart=on-failure\nRestartSec=3\nRestartPreventExitStatus=77\n\n[Install]\nWantedBy=default.target\n",
        program.display()
    )
}
