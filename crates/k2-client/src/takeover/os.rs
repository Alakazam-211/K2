//! What the takeover asks of the machine, as one trait, so every step's
//! preconditions and rollback can be tested against a fake
//! (`fake::FakeOs`) and the real thing ([`super::real_os::RealOs`]) stays
//! a thin shell over syscalls, `launchctl` and `systemctl --user`.
//!
//! Every method answers `Result<_, String>`; the text is for the journal
//! and the log, never shown raw to the person.

use std::path::{Path, PathBuf};

/// What is at a path, without following a final link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Missing,
    Dir,
    File,
    /// A symbolic link, with its target as written (not resolved).
    Link(PathBuf),
}

/// One service-manager job of an app: its label and the file that defines
/// it (a LaunchAgent plist on macOS, a user unit on Linux).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub label: String,
    pub file: PathBuf,
}

/// Another account on this computer that may still use K2 (PRD 14, S4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherUser {
    pub name: String,
    /// `has-k2` (a `~/.k2` not taken over) or `unreadable` (EACCES or any
    /// other error: assumed in use, fail closed).
    pub why: String,
}

pub trait Os {
    // ── files ────────────────────────────────────────────────────────
    fn kind(&self, path: &Path) -> Kind;
    /// [`Os::kind`], failing closed: `Err` for anything but "not there"
    /// (EACCES, EIO, ELOOP on the path or a parent, an unreadable link).
    /// The commit check reads through this (the Steward's round-2 fix 1).
    fn kind_checked(&self, path: &Path) -> Result<Kind, String>;
    fn read(&self, path: &Path) -> Result<Vec<u8>, String>;
    /// Write through a temporary file in the same folder, flushed, then
    /// renamed over `path` (a reader sees the old file or the new one).
    fn write_atomic(&self, path: &Path, bytes: &[u8], mode: u32) -> Result<(), String>;
    fn create_dir_all(&self, path: &Path) -> Result<(), String>;
    /// K5's journal folder (PRD 12.3.3): made 0700 when missing; when there
    /// already (K5's app made it), it must be a real folder of this user,
    /// and is tightened to 0700. A link or another owner refuses the
    /// takeover (a denial of service, never a leak).
    fn ensure_private_dir(&self, dir: &Path) -> Result<(), String>;
    fn rename(&self, from: &Path, to: &Path) -> Result<(), String>;
    fn symlink(&self, target: &Path, link: &Path) -> Result<(), String>;
    /// Remove a file or a link (never a folder).
    fn remove_file(&self, path: &Path) -> Result<(), String>;
    /// May this process create and remove entries in `dir`?
    fn dir_writable(&self, dir: &Path) -> bool;
    /// A real folder holding nothing of a home (D4: K5's move sets it
    /// aside; `home_move::is_unused_leftover`).
    fn is_unused_leftover(&self, dir: &Path) -> bool;

    // ── the service manager ──────────────────────────────────────────
    /// Is a job of this label loaded in the person's session?
    fn job_loaded(&self, label: &str) -> bool;
    /// Stop a job THE WAY AN UPDATE DOES: launchd `bootout` (a SIGTERM
    /// with no stop intent, which the daemon reads as "keep agents").
    fn job_stop(&self, job: &Job) -> Result<(), String>;
    /// Load (and so start) a job from its file.
    fn job_start(&self, job: &Job) -> Result<(), String>;
    /// Can this job be started again (the undo of a stop)? launchd needs
    /// its file.
    fn job_startable(&self, job: &Job) -> bool {
        self.kind(&job.file) == Kind::File
    }

    // ── daemons and apps ─────────────────────────────────────────────
    /// A daemon answers `/boot-status` ready on the port file in `home`.
    fn daemon_ready(&self, home: &Path) -> bool;
    /// The version a daemon answering on `home` reports, if one answers.
    fn daemon_version(&self, home: &Path) -> Option<String>;
    /// The version an app bundle carries (`CFBundleShortVersionString`).
    fn app_version(&self, app: &Path) -> Option<String>;
    /// Some process holds `<home>/daemon.lock`.
    fn lock_held(&self, home: &Path) -> bool;
    /// Take `<home>/daemon.lock` for the engine (created 0600, never
    /// through a link, close-on-exec), waiting up to `secs` for its holder
    /// to let go; then hold it until [`Os::release_lock`]. `Ok(false)`:
    /// still held by another process after the wait.
    fn take_lock(&self, home: &Path, secs: u64) -> Result<bool, String>;
    /// Close the engine's copy of `daemon.lock` (a no-op without one).
    fn release_lock(&self);
    /// The engine's process's open files under any of `dirs` (resolved
    /// through links). The takeover's D3 proof: before K5's daemon starts
    /// and moves the home, this must be empty.
    fn open_handles_under(&self, dirs: &[PathBuf]) -> Result<Vec<PathBuf>, String>;
    /// Pids of the person's processes running the app bundle at `app`.
    fn app_pids(&self, app: &Path) -> Vec<i32>;
    /// Ask a process to end (SIGTERM).
    fn terminate(&self, pid: i32) -> Result<(), String>;
    fn pid_alive(&self, pid: i32) -> bool;
    /// Open an app bundle for the person (the undo of a quit).
    fn open_app(&self, app: &Path) -> Result<(), String>;
    /// Move to the Trash (never delete).
    fn trash(&self, path: &Path) -> Result<(), String>;
    /// Run a program and wait; `Ok(())` on exit 0, else its stderr.
    fn run(&self, program: &Path, args: &[&str]) -> Result<(), String>;

    // ── K5's daemon checking in (PRD 11.3) ────────────────────────────
    /// Listen on the takeover socket in `dir` (K5's journal folder),
    /// before K5's daemon starts.
    fn gate_open(&self, dir: &Path) -> Result<(), String>;
    /// Wait up to `secs` for K5's daemon (`daemon` is the program the plan
    /// starts) to check in; answer it "go" only when its peer passes.
    /// `Ok(refused)`: it checked in (and the peers refused on the way).
    fn gate_await(&self, daemon: &Path, secs: u64) -> Result<Vec<String>, String>;
    /// Stop listening (removes the socket).
    fn gate_close(&self);

    // ── the commit and the undo never cross (M1, `commit_gate`) ───────
    /// Before any undo step: under `commit.lock` in `dir`, `undo-begun`;
    /// from then on K5's daemon writes no marker (a commit in flight
    /// finishes first).
    fn veto_commit(&self, dir: &Path) -> Result<(), String>;
    /// A new run: K5's daemon may commit again.
    fn clear_veto(&self, dir: &Path) -> Result<(), String>;

    // ── one run at a time ─────────────────────────────────────────────
    /// The engine's own lock in `dir` (K5's journal folder) for a whole
    /// `run`, `recover` or `undo`; let go when the returned value drops
    /// (or the process dies). `Err` when another run holds it.
    fn run_lock(&self, dir: &Path) -> Result<Box<dyn std::any::Any>, String>;

    // ── this computer's other accounts ──────────────────────────────
    /// Other accounts whose home has a `.k2` not taken over, or whose home
    /// can't be read (S4: fail closed). Homes from the directory service.
    fn other_users_with_k2(&self) -> Result<Vec<OtherUser>, String>;

    // ── time ─────────────────────────────────────────────────────────
    fn now_secs(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
}

/// Poll `cond` every `step_ms` until it holds or `secs` have passed (on the
/// [`Os`] clock, so a fake moves time instead of waiting).
pub fn wait_until(os: &dyn Os, secs: u64, step_ms: u64, mut cond: impl FnMut() -> bool) -> bool {
    let polls = (secs * 1000).div_ceil(step_ms.max(1)).max(1);
    for _ in 0..polls {
        if cond() {
            return true;
        }
        os.sleep_ms(step_ms);
    }
    cond()
}

/// A home in the multi-user guard: K2 is in use there unless `~/.k2` is
/// missing, or a link that a takeover left (its target is that home's own
/// `~/.k5`, compared canonically: the rule `home_choice` holds a K5 home
/// to). Any other link (K2's home on another disk, say) is K2 in use.
/// `Err` = unreadable (assume in use).
pub fn home_uses_k2(home: &Path) -> Result<bool, String> {
    let k2 = home.join(super::plan::predecessor::HOME_DIR);
    match std::fs::symlink_metadata(&k2) {
        // Switched only when the link resolves to that account's own
        // ~/.k5 and that ~/.k5 is a real folder (M3; N1: a ~/.k5 that is
        // itself a link counts as K2 in use).
        Ok(m) if m.file_type().is_symlink() => {
            let taken_over = crate::k5_bridge::home_choice::links_into_k5(&k2, home);
            Ok(!taken_over)
        }
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // A home we can't list at all is unreadable, not "no K2".
            std::fs::read_dir(home).map(|_| false).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// The guard's rule over (account, home) pairs from the directory service:
/// every account but `own_home`'s, whose home exists as a folder and
/// either uses K2 or can't be read. System accounts (macOS `_name`, root,
/// daemon, nobody) never run K2's desktop app and don't count; nor does a
/// home that is missing or not a folder (`/dev/null`, `/nonexistent`).
/// Decided by the account, never by where its home is: a person's home may
/// live anywhere.
pub fn guard_from_homes(own_home: &Path, homes: &[(String, PathBuf)], uses: &dyn Fn(&Path) -> Result<bool, String>) -> Vec<OtherUser> {
    let mut out = Vec::new();
    for (name, home) in homes {
        if home == own_home || !home.is_absolute() || name.starts_with('_') || ["root", "daemon", "nobody"].contains(&name.as_str()) {
            continue;
        }
        match std::fs::symlink_metadata(home) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                out.push(OtherUser { name: name.clone(), why: "unreadable".into() });
                continue;
            }
        }
        match uses(home) {
            Ok(true) => out.push(OtherUser { name: name.clone(), why: "has-k2".into() }),
            Ok(false) => {}
            Err(_) => out.push(OtherUser { name: name.clone(), why: "unreadable".into() }),
        }
    }
    out
}

/// `dscl . -list /Users NFSHomeDirectory` output → (name, home) pairs.
pub fn parse_dscl_homes(text: &str) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let name = it.next()?;
            let home: Vec<&str> = it.collect();
            (!home.is_empty()).then(|| (name.to_string(), PathBuf::from(home.join(" "))))
        })
        .collect()
}

/// `/etc/passwd`-format text → (name, home) pairs for login accounts
/// (uid 1000 and up, as desktop accounts are; root and system accounts
/// never run K2's desktop app).
pub fn parse_passwd_homes(text: &str) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            (f.len() >= 6 && uid >= 1000 && uid != 65534).then(|| (f[0].to_string(), PathBuf::from(f[5])))
        })
        .collect()
}
