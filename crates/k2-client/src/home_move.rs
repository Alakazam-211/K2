//! K5's home move (debut row I3): at K5's first boot the data home
//! `~/.k2` is renamed to `~/.k5`, and the old name is left as a link to
//! the new one, so every running session, hook, script and older program
//! that names `~/.k2` still reaches the same files.
//!
//! **Dark.** Only a build whose [`HomeNames::moves_home`] says so moves
//! anything: [`BrandHomeNames`] says yes for the k5 brand only. A k2 build
//! never touches the home here (a test proves it).
//!
//! The move, in order (design note 7.2):
//! 1. Preconditions, all checked before anything changes: `~/.k2` is a
//!    real folder, `~/.k5` does not exist, both are on one volume, there
//!    is room for the rewrite, and no daemon holds `~/.k2/daemon.lock`
//!    (the move takes that lock itself and hands it back to the caller,
//!    so nothing can start on the home until the stored-path rewrite is
//!    done).
//! 2. The journal `<home>/run/k5-move/move.json` says `planned`.
//! 3. `rename(~/.k2, ~/.k5)`: one system call on one volume. The journal
//!    is inside the home, so it moves with it.
//! 4. The journal says `renamed`; then the link `~/.k2 -> ~/.k5` (a
//!    symlink on Unix, a directory junction on Windows, which needs no
//!    admin rights); then the journal says `linked`.
//! 5. The caller rewrites stored paths (row I4, `k2_core::home_rewrite`),
//!    sets `rewritten`, writes the marker ([`HomeMarker`]) and sets `done`.
//!
//! A crash anywhere leaves a layout the next run recognises and finishes
//! (the journal says how far it got; a `~/.k5` with no `~/.k2` beside it
//! only needs its link). [`rollback_move_at`] undoes it: remove the link,
//! rename back, and keep the journal as `rolled-back-<ms>.json`.
//!
//! Never: move while a daemon holds the home, pick a side when both are
//! real folders, or follow a `~/.k2` that links somewhere else (then
//! `~/.k5` becomes a link to the same place and nothing moves).
//!
//! Fresh installs get what upgrades get (the 0.40.33 lesson): a new
//! `~/.k5` and the `~/.k2` link.
//!
//! The home names and the marker are the shared home resolver's (lane
//! L3, rows I1/I2); until it lands they are the two traits here.
//!
//! **The move lock** (the Steward's shape A, 12-02): Windows can't rename
//! a folder while any file inside it is open, so no mover may hold
//! `daemon.lock` (a file INSIDE the home) across a rename. Every mover (this
//! move, its undo [`rollback_move_at`], K2's Move back) holds
//! [`MOVE_LOCK_NAME`] instead, a file BESIDE the home folders, across its
//! renames, the link and the journal steps. It proves no daemon runs by
//! taking `daemon.lock` and closing it again before anything is renamed.
//! Every daemon (K2 0.46.20 and later, K5) takes the move lock at boot
//! before it opens `daemon.lock` and the home, so none starts on a
//! half-moved home. A rename that still fails (an antivirus scan, the
//! search indexer, an Explorer window) is tried again for about three
//! seconds ([`retry_rename`]), then the step is undone: the home is left as
//! it was, never half-way.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Room the move asks for beyond the main database's size: the rewrite
/// journal, SQLite's write-ahead log for the rewrite and the redb
/// write transactions.
pub const MIN_FREE_BYTES: u64 = 256 * 1024 * 1024;

/// The journal's schema.
pub const SCHEMA: u32 = 1;

/// `<home>/run/k5-move`: the move's journal and the rewrite's journal.
pub fn move_dir(home: &Path) -> PathBuf {
    home.join("run").join("k5-move")
}

/// `<home>/run/k5-move/move.json`.
pub fn journal_path(home: &Path) -> PathBuf {
    move_dir(home).join("move.json")
}

/// The move lock's file name, in the user home BESIDE the home folders
/// (never inside one: see the module docs). One fixed name for every brand,
/// so a K5 mover and a K2 daemon (or a K2 mover and a K5 daemon) agree.
/// Never deleted or replaced (a holder's lock is on the file itself), so
/// removing K2 leaves it behind: an empty file, by design. The contract is
/// in the K5 handover PRD (11.3a).
pub const MOVE_LOCK_NAME: &str = ".k2-move.lock";

/// `<user home>/.k2-move.lock`.
pub fn move_lock_path(user_home: &Path) -> PathBuf {
    user_home.join(MOVE_LOCK_NAME)
}

/// How long a mover waits for the move lock (a daemon that is starting
/// holds it only until it has `daemon.lock`).
pub const MOVER_WAIT: Duration = Duration::from_secs(5);

/// The move lock, held until dropped. Taking it again in the same process
/// shares the first take (a K5 daemon holds it from its boot through its
/// own home move), so a process never waits on itself.
#[derive(Debug, Clone)]
pub struct MoveLock {
    _file: Option<Arc<fs::File>>,
}

impl MoveLock {
    /// A lock that holds nothing (tests).
    pub fn none() -> MoveLock {
        MoveLock { _file: None }
    }
}

/// The move locks this process holds, by their file's path.
static HELD_MOVE_LOCKS: Mutex<Vec<(PathBuf, Weak<fs::File>)>> = Mutex::new(Vec::new());

/// The lock file's path, one spelling per folder (the boot and a mover may
/// name the user home differently).
fn move_lock_key(user_home: &Path) -> PathBuf {
    let home = dunce::canonicalize(user_home).unwrap_or_else(|_| user_home.to_path_buf());
    let p = move_lock_path(&home);
    if cfg!(windows) {
        PathBuf::from(p.to_string_lossy().to_lowercase())
    } else {
        p
    }
}

/// Why the move lock wasn't taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveLockError {
    /// Another process holds it (a move, or a daemon that is starting),
    /// still after the wait.
    Held(String),
    /// The lock file can't be opened or locked: a folder or a link at its
    /// name, or a file this user can't write (left by `sudo`, say). No move
    /// may run through it; a daemon's boot goes on (the Steward's M1).
    Unusable(String),
}

impl std::fmt::Display for MoveLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MoveLockError::Held(w) | MoveLockError::Unusable(w) => f.write_str(w),
        }
    }
}

/// Open the lock file: a regular file of its own, never through a link
/// (`O_NOFOLLOW` on Unix; on Windows opened as the name itself and refused
/// when that is a reparse point), made owner-only on Unix.
fn open_move_lock(path: &Path) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Never through a link at the lock's name; not into children.
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link as itself, not its target.
        opts.custom_flags(0x0020_0000);
    }
    let file = opts.open(path)?;
    let m = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT
        if m.file_attributes() & 0x400 != 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "it is a link"));
        }
    }
    if !m.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "it is not a regular file"));
    }
    Ok(file)
}

/// Take the move lock in `user_home` (exclusive: `flock` on Unix,
/// `LockFileEx` on Windows, the whole file), waiting up to `wait` while
/// another process holds it.
pub fn lock_move(user_home: &Path, wait: Duration) -> Result<MoveLock, MoveLockError> {
    let key = move_lock_key(user_home);
    let path = move_lock_path(user_home);
    let deadline = Instant::now() + wait;
    loop {
        {
            let mut held = HELD_MOVE_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
            held.retain(|(_, w)| w.strong_count() > 0);
            if let Some(f) = held.iter().find(|(k, _)| *k == key).and_then(|(_, w)| w.upgrade()) {
                return Ok(MoveLock { _file: Some(f) });
            }
            let file = open_move_lock(&path).map_err(|e| MoveLockError::Unusable(format!("the move lock {} can't be opened ({e})", path.display())))?;
            match file.try_lock() {
                Ok(()) => {
                    let f = Arc::new(file);
                    held.push((key, Arc::downgrade(&f)));
                    return Ok(MoveLock { _file: Some(f) });
                }
                Err(fs::TryLockError::WouldBlock) => {}
                Err(fs::TryLockError::Error(e)) => return Err(MoveLockError::Unusable(format!("the move lock {} can't be locked ({e})", path.display()))),
            }
        }
        if Instant::now() >= deadline {
            return Err(MoveLockError::Held(format!("a home move or a starting daemon holds {}", path.display())));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The waits between a rename's tries (about three seconds in all): an
/// antivirus scan, the search indexer or an Explorer window may hold a file
/// in the folder for a moment, and Windows refuses the rename meanwhile.
pub const RENAME_RETRY_DELAYS_MS: [u64; 6] = [50, 100, 200, 400, 800, 1600];

/// How many times [`retry_rename`] tries.
pub const RENAME_TRIES: usize = RENAME_RETRY_DELAYS_MS.len() + 1;

/// An error another program's open file can cause (worth another try).
/// On Unix an open file never stops a rename, and a permission error
/// stays one: only "busy" is tried again there.
fn retryable(e: &io::Error) -> bool {
    #[cfg(windows)]
    {
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
        matches!(e.raw_os_error(), Some(5 | 32 | 33)) || e.kind() == io::ErrorKind::PermissionDenied
    }
    #[cfg(not(windows))]
    {
        e.kind() == io::ErrorKind::ResourceBusy
    }
}

/// Run a rename, and again after each of [`RENAME_RETRY_DELAYS_MS`] while
/// it fails with an error another program's open file can cause.
pub fn retry_rename(mut op: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut last = match op() {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    for ms in RENAME_RETRY_DELAYS_MS {
        if !retryable(&last) {
            return Err(last);
        }
        std::thread::sleep(Duration::from_millis(ms));
        match op() {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The takeover marker's file name in a home (L3's `takeover_marker`), in a
/// build with the bridge (brand k2 and k5). A build without it (a partner
/// brand) has no marker, so an undo has none to keep or put back.
pub fn marker_file_name() -> Option<&'static str> {
    #[cfg(any(k2_bridge_serve, k2_bridge_receive))]
    {
        Some(crate::takeover_marker::MARKER_FILE)
    }
    #[cfg(not(any(k2_bridge_serve, k2_bridge_receive)))]
    {
        None
    }
}

/// Put back a marker file's bytes (a temp file beside it, renamed over).
/// The undo of a removed marker when a later step fails.
pub fn put_back_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("restore.tmp");
    {
        use std::io::Write;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// The home names a build moves between. The shared home resolver (lane
/// L3) implements this; [`BrandHomeNames`] stands in until it does.
pub trait HomeNames {
    /// Whether this build moves the data home at first boot.
    fn moves_home(&self) -> bool;
    /// The home folder's new name under the user home (`.k5`).
    fn new_name(&self) -> &str;
    /// The name it moves from (`.k2`), left as a link.
    fn old_name(&self) -> &str;
}

/// The brand's answer: the k5 brand moves `.k2` to `.k5`; every other
/// brand moves nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct BrandHomeNames;

impl HomeNames for BrandHomeNames {
    fn moves_home(&self) -> bool {
        crate::brand::BRAND_ID == k2_brand::bridge::RECEIVE_BRAND
    }
    fn new_name(&self) -> &str {
        ".k5"
    }
    fn old_name(&self) -> &str {
        ".k2"
    }
}

/// Explicit names, for tests and rigs.
#[derive(Debug, Clone)]
pub struct FixedHomeNames {
    pub moves: bool,
    pub new: String,
    pub old: String,
}

impl HomeNames for FixedHomeNames {
    fn moves_home(&self) -> bool {
        self.moves
    }
    fn new_name(&self) -> &str {
        &self.new
    }
    fn old_name(&self) -> &str {
        &self.old
    }
}

/// The marker that says "this computer runs K5 now" (row I2, lane L3:
/// `k2_client::takeover_marker`, in the resolved real folder, naming its
/// owner). Written LAST: once K5's daemon answers ready and no update is
/// pending ([`finish_after_ready`]). Removed FIRST by a rollback, or the K2
/// the home goes back to stops with exit 77.
pub trait HomeMarker {
    /// L3: `takeover_marker::write_marker` (atomic, 0600).
    fn write_moved(&self, real_home: &Path, record: &MoveRecord) -> io::Result<()>;
    /// L3: `takeover_marker::remove_marker`. No marker is not an error.
    fn remove(&self, real_home: &Path) -> io::Result<()>;
}

/// No marker yet (L3's marker is not on this branch).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoMarker;

impl HomeMarker for NoMarker {
    fn write_moved(&self, _real_home: &Path, _record: &MoveRecord) -> io::Result<()> {
        Ok(())
    }
    fn remove(&self, _real_home: &Path) -> io::Result<()> {
        Ok(())
    }
}

/// How far a move got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Preconditions held; nothing renamed yet.
    Planned,
    /// The folder has its new name; no link yet.
    Renamed,
    /// The old name links to the new folder. The rewrite is next.
    Linked,
    /// Stored paths rewritten (row I4).
    Rewritten,
    /// Marker written: finished.
    Done,
    /// Undone: the folder has its old name again.
    RolledBack,
}

/// The journal: what was done, from where to where, by which build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveRecord {
    pub schema: u32,
    pub phase: Phase,
    /// The old home's path (`<user home>/.k2`), as the link now spells it.
    pub from: PathBuf,
    /// The new home (`<user home>/.k5`).
    pub to: PathBuf,
    /// The build that moved it (`K5 0.46.20`).
    pub by: String,
    pub started_ms: u64,
    pub updated_ms: u64,
    /// True for a fresh install (nothing moved; the link was made).
    #[serde(default)]
    pub fresh: bool,
}

/// The points a move passes, for the crash tests ([`MoveEnv::checkpoint`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveStep {
    /// The journal says `planned`; not renamed.
    Planned,
    /// Renamed; the journal still says `planned`.
    Renamed,
    /// The journal says `renamed`; no link.
    RenamedRecorded,
    /// Linked; the journal still says `renamed`.
    Linked,
    /// The journal says `linked`.
    LinkedRecorded,
}

impl MoveStep {
    pub const ALL: [MoveStep; 5] =
        [MoveStep::Planned, MoveStep::Renamed, MoveStep::RenamedRecorded, MoveStep::Linked, MoveStep::LinkedRecorded];
}

/// Which kind of directory link the old name becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkStyle {
    /// A symbolic link (Unix).
    Symlink,
    /// An NTFS directory junction (Windows: no admin rights needed).
    Junction,
}

impl LinkStyle {
    /// This platform's style.
    pub fn native() -> LinkStyle {
        if cfg!(windows) {
            LinkStyle::Junction
        } else {
            LinkStyle::Symlink
        }
    }
}

/// The daemon's lock on a home, held by the move (see the module docs).
/// Dropping it releases it.
#[derive(Debug)]
pub struct DaemonLock {
    _file: Option<fs::File>,
}

impl DaemonLock {
    /// A lock that holds nothing (tests).
    pub fn none() -> DaemonLock {
        DaemonLock { _file: None }
    }
}

/// What the move asks of the machine. [`SystemEnv`] is the real one.
pub trait MoveEnv {
    /// Take `<home>/daemon.lock` (the daemon's singleton lock). `Err`
    /// names who holds it. A mover takes it only to prove no daemon runs,
    /// and closes it before anything is renamed.
    fn lock_daemon(&self, home: &Path) -> Result<DaemonLock, String>;
    /// Take the move lock in `user_home` ([`lock_move`]).
    fn lock_move(&self, user_home: &Path) -> Result<MoveLock, MoveLockError> {
        lock_move(user_home, MOVER_WAIT)
    }
    /// Rename a home folder (one try; the caller retries).
    fn rename_dir(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
    /// Bytes free to this user in the volume that holds `dir`.
    fn free_bytes(&self, dir: &Path) -> io::Result<u64>;
    /// Whether `a` and `b` are on one volume (a rename between them is
    /// one system call).
    fn same_volume(&self, a: &Path, b: &Path) -> io::Result<bool>;
    /// The link style this machine makes.
    fn link_style(&self) -> LinkStyle {
        LinkStyle::native()
    }
    /// Make `link` a directory link to `target` (absolute) in `style`.
    fn link_dir(&self, target: &Path, link: &Path, style: LinkStyle) -> io::Result<()> {
        make_dir_link(target, link, style)
    }
    /// Remove the directory link `link` (never what it points at).
    fn unlink_dir(&self, link: &Path) -> io::Result<()> {
        remove_dir_link(link)
    }
    /// The crash tests stop here (`Err` = the process died at `step`).
    fn checkpoint(&self, _step: MoveStep) -> Result<(), MoveError> {
        Ok(())
    }
}

/// The real machine.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemEnv;

impl MoveEnv for SystemEnv {
    fn lock_daemon(&self, home: &Path) -> Result<DaemonLock, String> {
        lock_daemon_file(home)
    }
    fn free_bytes(&self, dir: &Path) -> io::Result<u64> {
        free_bytes(dir)
    }
    fn same_volume(&self, a: &Path, b: &Path) -> io::Result<bool> {
        same_volume(a, b)
    }
}

/// An undo's proof that no daemon runs on `home`: take `daemon.lock`, let
/// it go at once, and remove the empty file when the proof made it (0.47.3:
/// the undo left an empty `~/.k5/daemon.lock` behind, 12-09). `Err` names
/// the holder. The caller holds the move lock, so no daemon opens the file
/// meanwhile.
pub fn prove_no_daemon(env: &dyn MoveEnv, home: &Path) -> Result<(), String> {
    let lock = home.join("daemon.lock");
    let was_there = fs::symlink_metadata(&lock).is_ok();
    drop(env.lock_daemon(home)?);
    if !was_there && fs::symlink_metadata(&lock).is_ok_and(|m| m.is_file() && m.len() == 0) {
        let _ = fs::remove_file(&lock);
    }
    Ok(())
}

/// Take `<home>/daemon.lock` the way the daemon does (an exclusive,
/// non-blocking lock on the file: `flock` on Unix, `LockFileEx` on
/// Windows), so a running daemon and the move exclude each other.
pub fn lock_daemon_file(home: &Path) -> Result<DaemonLock, String> {
    let path = home.join("daemon.lock");
    let file = open_daemon_lock(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(DaemonLock { _file: Some(file) }),
        Err(fs::TryLockError::WouldBlock) => {
            let pid = fs::read_to_string(&path).unwrap_or_default();
            let pid = pid.trim();
            Err(if pid.is_empty() { format!("a daemon (lock {})", path.display()) } else { format!("pid {pid} (lock {})", path.display()) })
        }
        Err(fs::TryLockError::Error(e)) => Err(format!("lock {}: {e}", path.display())),
    }
}

/// Open (or make) `daemon.lock` the one way every holder does (D6): made
/// 0600, the user's alone; never through a link at its name; not inherited
/// by children; a file left 0644 by an older build is tightened to 0600.
/// Read-write, not truncated (the holder's pid is in it).
pub fn open_daemon_lock(path: &Path) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o077 != 0 {
            // A file another user owns (a `sudo` start left it) can't be
            // tightened here; the lock still works, so say so and go on.
            if let Err(e) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                eprintln!("[daemon.lock] {} stays readable by others: {e}", path.display());
            }
        }
    }
    Ok(file)
}

/// Bytes free to this user on the volume of `dir`. Windows: not measured
/// yet (answers `u64::MAX`; the Windows lane checks it on the box).
pub fn free_bytes(dir: &Path) -> io::Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(c.as_ptr(), &mut s) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        #[allow(clippy::unnecessary_cast)]
        let free = (s.f_bavail as u64).saturating_mul(s.f_frsize as u64);
        Ok(free)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(u64::MAX)
    }
}

/// Whether `a` and `b` are on one volume: the same device on Unix, the
/// same drive or share on Windows.
pub fn same_volume(a: &Path, b: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(fs::metadata(a)?.dev() == fs::metadata(b)?.dev())
    }
    #[cfg(not(unix))]
    {
        let prefix = |p: &Path| p.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
        Ok(prefix(a) == prefix(b))
    }
}

/// Make `link` a directory link to `target`.
pub fn make_dir_link(target: &Path, link: &Path, style: LinkStyle) -> io::Result<()> {
    match style {
        LinkStyle::Symlink => {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, link)
            }
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_dir(target, link)
            }
        }
        LinkStyle::Junction => make_junction(target, link),
    }
}

/// An NTFS directory junction `link -> target` (`mklink /J`: no admin
/// rights). The Windows lane (L7) may swap in its own tested helper.
#[cfg(windows)]
fn make_junction(target: &Path, link: &Path) -> io::Result<()> {
    let out = crate::bg_proc::command("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "mklink /J {} {}: {}",
            link.display(),
            target.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

#[cfg(not(windows))]
fn make_junction(_target: &Path, link: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, format!("{}: a junction is Windows only", link.display())))
}

/// Remove a directory link: `unlink(2)` on Unix, `RemoveDirectory` on
/// Windows (a junction or a directory symlink). Refuses anything that is
/// not a link, so it can never remove the data behind one.
pub fn remove_dir_link(link: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(link)?;
    if !m.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is not a link", link.display())));
    }
    #[cfg(windows)]
    {
        fs::remove_dir(link).or_else(|_| fs::remove_file(link))
    }
    #[cfg(not(windows))]
    {
        fs::remove_file(link)
    }
}

/// Why nothing was touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A daemon holds the home's lock.
    DaemonRunning { holder: String },
    /// Another move, or a daemon that is starting, holds the move lock.
    MoveLocked { holder: String },
    /// The move lock file can't be opened or locked (a folder or a link at
    /// its name, a file this user can't write): no move runs through it.
    MoveLockUnusable { why: String },
    /// Both names are real folders: never pick a side.
    BothReal { old: PathBuf, new: PathBuf },
    /// The new name is taken by something the move can't use (a file, a
    /// link elsewhere).
    NewHomeTaken { new: PathBuf },
    /// The old name is neither a folder nor a link.
    OldNotAFolder { old: PathBuf },
    /// The old home is on another volume than its parent (a rename would
    /// copy).
    OtherVolume { old: PathBuf },
    /// Not enough room for the rewrite.
    NotEnoughSpace { need: u64, free: u64 },
    /// The old name links to the new one, and the new one is gone.
    DanglingLink { old: PathBuf },
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::DaemonRunning { holder } => write!(f, "a daemon is running on the home ({holder})"),
            Refusal::MoveLocked { holder } => write!(f, "a home move or a starting daemon holds the move lock ({holder})"),
            Refusal::MoveLockUnusable { why } => write!(f, "{why}: no home move can run until it is a plain file this user can write"),
            Refusal::BothReal { old, new } => write!(f, "both {} and {} are real folders; nothing was moved", old.display(), new.display()),
            Refusal::NewHomeTaken { new } => write!(f, "{} exists and is not the moved home", new.display()),
            Refusal::OldNotAFolder { old } => write!(f, "{} is not a folder", old.display()),
            Refusal::OtherVolume { old } => write!(f, "{} is on another volume than its parent", old.display()),
            Refusal::NotEnoughSpace { need, free } => write!(f, "not enough free space: {free} bytes free, {need} needed"),
            Refusal::DanglingLink { old } => write!(f, "{} links to a home that does not exist", old.display()),
        }
    }
}

/// A move that stopped part way (a real error, or a test's crash).
#[derive(Debug)]
pub enum MoveError {
    Io { what: String, err: io::Error },
    /// A crash test stopped the move at this step.
    Crashed(MoveStep),
    /// Rollback: there is no move to undo.
    NothingToUndo,
    /// Rollback: the layout isn't one a rollback may touch.
    Refused(Refusal),
}

impl std::fmt::Display for MoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MoveError::Io { what, err } => write!(f, "{what}: {err}"),
            MoveError::Crashed(s) => write!(f, "stopped at {s:?}"),
            MoveError::NothingToUndo => write!(f, "no home move to undo"),
            MoveError::Refused(r) => write!(f, "{r}"),
        }
    }
}

impl std::error::Error for MoveError {}

fn io_err(what: impl Into<String>) -> impl FnOnce(io::Error) -> MoveError {
    let what = what.into();
    move |err| MoveError::Io { what, err }
}

/// What a run did.
#[derive(Debug, PartialEq, Eq)]
pub enum MoveOutcome {
    /// This build moves nothing (not the k5 brand), or the home override
    /// is set.
    NotThisBuild,
    /// Nothing was touched.
    Refused(Refusal),
    /// The home is moved and linked, and the rewrite is still to do: this
    /// run moved it, or finished a move that stopped part way.
    Moved(MoveRecord),
    /// A fresh machine: a new home and the old name's link.
    FreshInit(MoveRecord),
    /// Moved before (the journal says the rewrite ran, or there is none);
    /// a missing link was healed if needed.
    AlreadyMoved { home: PathBuf },
    /// The old name links to another folder: the new name now links to
    /// the same place, and nothing moved.
    LinkedElsewhere { target: PathBuf },
}

/// The refusal for a move lock that wasn't taken.
pub fn move_lock_refusal(e: MoveLockError) -> Refusal {
    match e {
        MoveLockError::Held(holder) => Refusal::MoveLocked { holder },
        MoveLockError::Unusable(why) => Refusal::MoveLockUnusable { why },
    }
}

/// A run's outcome, and the move lock when the caller has stored paths
/// to rewrite (hold it until the rewrite is done, then drop it: no daemon
/// starts meanwhile, since every daemon takes the move lock at boot).
#[derive(Debug)]
pub struct MoveRun {
    pub outcome: MoveOutcome,
    pub lock: Option<MoveLock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Missing,
    Dir,
    Link(PathBuf),
    Other,
}

fn kind(p: &Path) -> io::Result<Kind> {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Kind::Missing),
        Err(e) => Err(e),
        Ok(m) if m.file_type().is_symlink() => Ok(Kind::Link(fs::read_link(p)?)),
        Ok(m) if m.is_dir() => Ok(Kind::Dir),
        Ok(_) => Ok(Kind::Other),
    }
}

/// A link's target as an absolute path (a relative target is read from
/// the link's folder).
fn absolute_target(link: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        target.to_path_buf()
    } else {
        link.parent().map(|p| p.join(target)).unwrap_or_else(|| target.to_path_buf())
    }
}

/// Whether the link target `t` (of `link`) is `want`: by spelling, or
/// both resolve to the same folder.
fn points_at(link: &Path, t: &Path, want: &Path) -> bool {
    let abs = absolute_target(link, t);
    if abs == want {
        return true;
    }
    match (dunce::canonicalize(&abs), dunce::canonicalize(want)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Read the journal in `home` (`None` when there is none).
pub fn read_record(home: &Path) -> io::Result<Option<MoveRecord>> {
    let p = journal_path(home);
    match fs::read(&p) {
        Ok(b) => serde_json::from_slice(&b)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", p.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Write the journal in `home` (a temp file, flushed, then renamed over).
pub fn write_record(home: &Path, rec: &MoveRecord) -> io::Result<()> {
    let dir = move_dir(home);
    fs::create_dir_all(&dir)?;
    let tmp = dir.join("move.json.tmp");
    {
        use std::io::Write;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(rec).map_err(io::Error::other)?)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, journal_path(home))?;
    sync_dir(&dir);
    Ok(())
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Set the journal's phase in `home` (the caller's steps: `rewritten`,
/// `done`). No journal: nothing to set (`Ok(false)`).
pub fn set_phase(home: &Path, phase: Phase) -> io::Result<bool> {
    let Some(mut rec) = read_record(home)? else { return Ok(false) };
    rec.phase = phase;
    rec.updated_ms = now_ms();
    write_record(home, &rec)?;
    Ok(true)
}

/// Finish a rewritten move: the marker (L3's), then `done`. Only from
/// `rewritten`: before the rewrite there is nothing to mark, and a done
/// move is marked already. `Ok(true)` when it wrote the marker.
pub fn finish(home: &Path, marker: &dyn HomeMarker) -> io::Result<bool> {
    let Some(rec) = read_record(home)? else { return Ok(false) };
    if rec.phase != Phase::Rewritten {
        return Ok(false);
    }
    let real = dunce::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    marker.write_moved(&real, &rec)?;
    set_phase(home, Phase::Done)
}

/// The daemon's call once it answers ready (`boot_status::set_ready`):
/// a rewritten move gets its marker, unless an update is still pending
/// (`<home>/update/pending.json`: a rollback to the old binary must find no
/// marker). Not yet: the next boot asks again. Nothing for a build that
/// moves no home.
pub fn finish_after_ready(names: &dyn HomeNames, marker: &dyn HomeMarker) -> io::Result<bool> {
    if !names.moves_home() || crate::paths::home_override().is_some() {
        return Ok(false);
    }
    let Some(user_home) = crate::paths::home_dir() else { return Ok(false) };
    finish_after_ready_at(&user_home.join(names.new_name()), marker)
}

/// [`finish_after_ready`] for an explicit home.
pub fn finish_after_ready_at(home: &Path, marker: &dyn HomeMarker) -> io::Result<bool> {
    if fs::symlink_metadata(home.join("update").join("pending.json")).is_ok() {
        return Ok(false);
    }
    finish(home, marker)
}

/// The homes the data lived at before a move (the journal's `from`), for
/// code that must find things named by the old path: ptyd's short socket
/// is under a hash of the home's path (`k2_ptyd::paths`).
pub fn previous_homes(home: &Path) -> Vec<PathBuf> {
    match read_record(home) {
        Ok(Some(rec)) if !rec.fresh && rec.phase >= Phase::Renamed && rec.phase != Phase::RolledBack && rec.from != home => {
            vec![rec.from]
        }
        _ => Vec::new(),
    }
}

/// Run the move against the real user home (see the module docs). With
/// the home override set the home is not under the user home: nothing to
/// move (`NotThisBuild`).
pub fn run_move(names: &dyn HomeNames, by: &str) -> Result<MoveRun, MoveError> {
    if !names.moves_home() || crate::paths::home_override().is_some() {
        return Ok(MoveRun { outcome: MoveOutcome::NotThisBuild, lock: None });
    }
    let user_home = crate::paths::home_dir().ok_or(MoveError::Io {
        what: "the user home".into(),
        err: io::Error::new(io::ErrorKind::NotFound, "no home directory"),
    })?;
    run_move_at(&user_home, names, &SystemEnv, by)
}

/// [`run_move`] over an explicit user home and machine.
pub fn run_move_at(user_home: &Path, names: &dyn HomeNames, env: &dyn MoveEnv, by: &str) -> Result<MoveRun, MoveError> {
    if !names.moves_home() {
        return Ok(MoveRun { outcome: MoveOutcome::NotThisBuild, lock: None });
    }
    // The move lock first, then the layout: no other mover changes it
    // meanwhile, and no daemon starts until the lock is let go.
    let move_lock = match env.lock_move(user_home) {
        Ok(l) => l,
        Err(e) => return Ok(MoveRun { outcome: MoveOutcome::Refused(move_lock_refusal(e)), lock: None }),
    };
    let old = user_home.join(names.old_name());
    let new = user_home.join(names.new_name());
    let ko = kind(&old).map_err(io_err(format!("read {}", old.display())))?;
    let kn = kind(&new).map_err(io_err(format!("read {}", new.display())))?;
    let refused = |r: Refusal| Ok(MoveRun { outcome: MoveOutcome::Refused(r), lock: None });
    match (ko, kn) {
        (Kind::Missing, Kind::Missing) => fresh_init(&old, &new, env, by, move_lock),
        (Kind::Dir, Kind::Missing) => move_now(user_home, &old, &new, env, by, move_lock),
        // D4: a `~/.k5` that holds nothing of a home (an earlier start that
        // made one after a failed move) is set aside, never deleted, and
        // the move goes on. Anything with content in it stays a refusal.
        (Kind::Dir, Kind::Dir) if is_unused_leftover(&new) => match set_aside(user_home, &new) {
            Ok(_) => move_now(user_home, &old, &new, env, by, move_lock),
            Err(_) => refused(Refusal::BothReal { old, new }),
        },
        (Kind::Dir, Kind::Dir) => refused(Refusal::BothReal { old, new }),
        (Kind::Dir, _) => refused(Refusal::NewHomeTaken { new }),
        (Kind::Other, _) => refused(Refusal::OldNotAFolder { old }),
        // A move stopped between the rename and the link, or a person
        // removed the link: the link is all that is missing.
        (Kind::Missing, Kind::Dir) => resume(&old, &new, env, false, move_lock),
        (Kind::Link(t), Kind::Dir) if points_at(&old, &t, &new) => resume(&old, &new, env, true, move_lock),
        (Kind::Link(_), Kind::Dir) => refused(Refusal::BothReal { old, new }),
        (Kind::Link(t), Kind::Missing) => {
            let target = absolute_target(&old, &t);
            if points_at(&old, &t, &new) || target == new {
                return refused(Refusal::DanglingLink { old });
            }
            // 7.3: never follow a ~/.k2 that links elsewhere. Link the
            // new name to the same place; move nothing.
            env.link_dir(&target, &new, env.link_style()).map_err(io_err(format!("link {}", new.display())))?;
            Ok(MoveRun { outcome: MoveOutcome::LinkedElsewhere { target }, lock: None })
        }
        (Kind::Link(t), Kind::Link(u)) => {
            let (a, b) = (absolute_target(&old, &t), absolute_target(&new, &u));
            if a == b || points_at(&old, &t, &b) || points_at(&old, &t, &new) {
                Ok(MoveRun { outcome: MoveOutcome::LinkedElsewhere { target: b }, lock: None })
            } else {
                refused(Refusal::NewHomeTaken { new })
            }
        }
        (Kind::Link(_), Kind::Other) | (Kind::Missing, Kind::Other) => refused(Refusal::NewHomeTaken { new }),
        (Kind::Missing, Kind::Link(_)) => {
            // ~/.k5 links elsewhere (a linked-elsewhere home whose ~/.k2
            // was removed): give the old name back, through ~/.k5.
            env.link_dir(&new, &old, env.link_style()).map_err(io_err(format!("link {}", old.display())))?;
            Ok(MoveRun { outcome: MoveOutcome::AlreadyMoved { home: new }, lock: None })
        }
    }
}

fn fresh_init(old: &Path, new: &Path, env: &dyn MoveEnv, by: &str, move_lock: MoveLock) -> Result<MoveRun, MoveError> {
    fs::create_dir_all(new).map_err(io_err(format!("create {}", new.display())))?;
    restrict_dir(new);
    env.link_dir(new, old, env.link_style()).map_err(io_err(format!("link {}", old.display())))?;
    let at = now_ms();
    let rec = MoveRecord {
        schema: SCHEMA,
        phase: Phase::Linked,
        from: old.to_path_buf(),
        to: new.to_path_buf(),
        by: by.to_string(),
        started_ms: at,
        updated_ms: at,
        fresh: true,
    };
    write_record(new, &rec).map_err(io_err("write the move journal"))?;
    Ok(MoveRun { outcome: MoveOutcome::FreshInit(rec), lock: Some(move_lock) })
}

fn restrict_dir(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = p;
}

/// The main database's size (the room its rewrite may need).
fn db_bytes(home: &Path) -> u64 {
    ["k2.db", "k2so.db"]
        .iter()
        .filter_map(|n| fs::symlink_metadata(home.join(n)).ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// The most entries a folder may hold and still count as unused.
const LEFTOVER_MAX_ENTRIES: usize = 64;

/// Whether `dir` is a real folder that holds nothing of a home (D4): only
/// folders and empty files (an empty `daemon.lock`, say), no link, at most
/// [`LEFTOVER_MAX_ENTRIES`] entries. What a start that made a fresh `~/.k5`
/// after a failed move, and stopped before writing anything, leaves.
/// Anything with a byte of content (a database, a vault, a marker, a move
/// journal) is not one.
pub fn is_unused_leftover(dir: &Path) -> bool {
    fn walk(dir: &Path, seen: &mut usize) -> bool {
        let Ok(rd) = fs::read_dir(dir) else { return false };
        for e in rd {
            let Ok(e) = e else { return false };
            *seen += 1;
            if *seen > LEFTOVER_MAX_ENTRIES {
                return false;
            }
            let Ok(m) = fs::symlink_metadata(e.path()) else { return false };
            if m.file_type().is_symlink() {
                return false;
            }
            if m.is_dir() {
                if !walk(&e.path(), seen) {
                    return false;
                }
            } else if !m.is_file() || m.len() != 0 {
                return false;
            }
        }
        true
    }
    let Ok(m) = fs::symlink_metadata(dir) else { return false };
    if m.file_type().is_symlink() || !m.is_dir() {
        return false;
    }
    walk(dir, &mut 0)
}

/// Rename an unused leftover `dir` beside itself
/// (`<name>.unused-<ms>`, never replacing anything); the new name.
fn set_aside(user_home: &Path, dir: &Path) -> io::Result<PathBuf> {
    let name = dir.file_name().ok_or_else(|| io::Error::other("no name"))?.to_string_lossy().into_owned();
    let to = user_home.join(format!("{name}.unused-{}", now_ms()));
    if fs::symlink_metadata(&to).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, to.display().to_string()));
    }
    retry_rename(|| fs::rename(dir, &to))?;
    sync_dir(user_home);
    Ok(to)
}

/// D4: a `planned` journal in the old home is a move that stopped before
/// its rename (nothing moved). It is kept as `rolled-back-<ms>.json`, so
/// the home is as it was before that move, whether this run moves or
/// refuses.
fn retire_stale_planned(old: &Path) {
    if let Ok(Some(rec)) = read_record(old) {
        if rec.phase == Phase::Planned {
            let _ = keep_rolled_back(old, rec);
        }
    }
}

fn move_now(user_home: &Path, old: &Path, new: &Path, env: &dyn MoveEnv, by: &str, move_lock: MoveLock) -> Result<MoveRun, MoveError> {
    retire_stale_planned(old);
    // No daemon runs on the home: take daemon.lock and let it go at once,
    // before anything is renamed (on Windows an open file inside the folder
    // stops its rename). Every daemon takes the move lock, held here, before
    // daemon.lock, so none can start meanwhile.
    let lock_file_was_there = fs::symlink_metadata(old.join("daemon.lock")).is_ok();
    match env.lock_daemon(old) {
        Ok(l) => drop(l),
        Err(holder) => return Ok(MoveRun { outcome: MoveOutcome::Refused(Refusal::DaemonRunning { holder }), lock: None }),
    }
    let refused = |r: Refusal| Ok(MoveRun { outcome: MoveOutcome::Refused(r), lock: None });
    if !env.same_volume(old, user_home).map_err(io_err("compare volumes"))? {
        return refused(Refusal::OtherVolume { old: old.to_path_buf() });
    }
    let need = MIN_FREE_BYTES.saturating_add(db_bytes(old));
    let free = env.free_bytes(user_home).map_err(io_err("free space"))?;
    if free < need {
        return refused(Refusal::NotEnoughSpace { need, free });
    }
    let at = now_ms();
    let mut rec = MoveRecord {
        schema: SCHEMA,
        phase: Phase::Planned,
        from: old.to_path_buf(),
        to: new.to_path_buf(),
        by: by.to_string(),
        started_ms: at,
        updated_ms: at,
        fresh: false,
    };
    let made = JournalDirs::before(old);
    if let Err(err) = write_record(old, &rec) {
        let undo = made.remove_journal(old, !lock_file_was_there);
        return Err(MoveError::Io { what: format!("write the move journal (nothing was moved{undo})"), err });
    }
    env.checkpoint(MoveStep::Planned)?;
    if let Err(err) = retry_rename(|| env.rename_dir(old, new)) {
        // Nothing moved: take the journal (and the empty lock file the
        // proof made) back out, so the home is exactly as it was and the
        // next boot starts fresh instead of finding a `planned` move.
        let undo = made.remove_journal(old, !lock_file_was_there);
        return Err(MoveError::Io {
            what: format!(
                "rename {} to {} (tried {RENAME_TRIES} times over about 3 seconds; nothing was moved{undo}; {} stays the home)",
                old.display(),
                new.display(),
                old.display()
            ),
            err,
        });
    }
    sync_dir(user_home);
    env.checkpoint(MoveStep::Renamed)?;
    rec.phase = Phase::Renamed;
    rec.updated_ms = now_ms();
    write_record(new, &rec)
        .map_err(io_err(format!("{} was renamed to {}, but its journal couldn't be updated; the next start links it", old.display(), new.display())))?;
    env.checkpoint(MoveStep::RenamedRecorded)?;
    match link_and_record(old, new, env, &mut rec) {
        Ok(()) => {}
        Err(MoveError::Crashed(step)) => return Err(MoveError::Crashed(step)),
        Err(e) if fs::symlink_metadata(old).is_err() => {
            // The link couldn't be made: rename the home back, so the old
            // name is the real folder again, and take the journal out.
            return Err(match retry_rename(|| env.rename_dir(new, old)) {
                Ok(()) => {
                    sync_dir(user_home);
                    let undo = made.remove_journal(old, !lock_file_was_there);
                    MoveError::Io { what: format!("{e}; renamed back, nothing was moved{undo}"), err: io::Error::other("the link failed") }
                }
                Err(back) => MoveError::Io {
                    what: format!("{e}; and renaming {} back to {} failed ({back}): the next start finishes the move", new.display(), old.display()),
                    err: back,
                },
            });
        }
        Err(MoveError::Io { what, err }) => {
            return Err(MoveError::Io { what: format!("the home moved to {} and {} links to it, but {what}; the next start finishes it", new.display(), old.display()), err })
        }
        Err(e) => return Err(e),
    }
    Ok(MoveRun { outcome: MoveOutcome::Moved(rec), lock: Some(move_lock) })
}

/// Which of the journal's folders were there before a move wrote it, so an
/// undone move removes only what it made.
struct JournalDirs {
    run: bool,
    k5_move: bool,
}

impl JournalDirs {
    fn before(home: &Path) -> JournalDirs {
        JournalDirs { run: home.join("run").is_dir(), k5_move: move_dir(home).is_dir() }
    }

    /// Remove the journal, the folders the move made for it, and (when
    /// `lock_file` is set) the empty `daemon.lock` the proof created. A note
    /// for the error, empty when all went.
    fn remove_journal(&self, home: &Path, lock_file: bool) -> String {
        let mut left = Vec::new();
        for p in [journal_path(home), move_dir(home).join("move.json.tmp")] {
            if let Err(e) = fs::remove_file(&p) {
                if e.kind() != io::ErrorKind::NotFound {
                    left.push(format!("{} ({e})", p.display()));
                }
            }
        }
        if !self.k5_move {
            let _ = fs::remove_dir(move_dir(home));
        }
        if !self.run {
            let _ = fs::remove_dir(home.join("run"));
        }
        if lock_file {
            let p = home.join("daemon.lock");
            if fs::metadata(&p).is_ok_and(|m| m.len() == 0) {
                let _ = fs::remove_file(&p);
            }
        }
        if left.is_empty() {
            "; the journal was removed".to_string()
        } else {
            format!("; left: {}", left.join(", "))
        }
    }
}

fn link_and_record(old: &Path, new: &Path, env: &dyn MoveEnv, rec: &mut MoveRecord) -> Result<(), MoveError> {
    if fs::symlink_metadata(old).is_err() {
        env.link_dir(new, old, env.link_style()).map_err(io_err(format!("link {}", old.display())))?;
    }
    env.checkpoint(MoveStep::Linked)?;
    rec.phase = Phase::Linked;
    rec.updated_ms = now_ms();
    write_record(new, rec).map_err(io_err("write the move journal"))?;
    env.checkpoint(MoveStep::LinkedRecorded)?;
    Ok(())
}

/// `new` is the real home; `old` is its link (`linked`) or missing.
fn resume(old: &Path, new: &Path, env: &dyn MoveEnv, linked: bool, move_lock: MoveLock) -> Result<MoveRun, MoveError> {
    let rec = read_record(new).map_err(io_err("read the move journal"))?;
    let pending = rec.as_ref().is_some_and(|r| r.phase < Phase::Rewritten);
    if !pending {
        // Moved and rewritten earlier, or a home with no journal (a K5
        // fresh install from before the journal): heal a missing link.
        if !linked {
            env.link_dir(new, old, env.link_style()).map_err(io_err(format!("link {}", old.display())))?;
        }
        return Ok(MoveRun { outcome: MoveOutcome::AlreadyMoved { home: new.to_path_buf() }, lock: None });
    }
    let mut rec = rec.expect("pending implies a journal");
    // No daemon runs on the home (proved, then let go; see move_now).
    match env.lock_daemon(new) {
        Ok(l) => drop(l),
        Err(holder) => return Ok(MoveRun { outcome: MoveOutcome::Refused(Refusal::DaemonRunning { holder }), lock: None }),
    }
    if rec.phase < Phase::Linked {
        link_and_record(old, new, env, &mut rec)?;
    }
    Ok(MoveRun { outcome: MoveOutcome::Moved(rec), lock: Some(move_lock) })
}

/// What a rollback did.
#[derive(Debug, PartialEq, Eq)]
pub struct Rollback {
    /// The home, back at its old name.
    pub home: PathBuf,
    /// Where the journal was kept (`rolled-back-<ms>.json`).
    pub journal: PathBuf,
}

/// Undo a move on the real user home ([`rollback_move_at`]).
pub fn rollback_move(names: &dyn HomeNames, marker: &dyn HomeMarker) -> Result<Rollback, MoveError> {
    let user_home = crate::paths::home_dir().ok_or(MoveError::NothingToUndo)?;
    rollback_move_at(&user_home, names, &SystemEnv, marker)
}

/// Undo the folder move: remove the link, rename the home back, keep the
/// journal as `rolled-back-<ms>.json` (so the next run starts fresh).
/// The stored-path rewrite is undone first, by its own journal
/// (`k2_core::home_rewrite::rollback`). Refused while a daemon holds the
/// home. The marker goes first (`marker.remove`): a K2 started on the home
/// handed back must not find it. If it can't be removed nothing else is
/// undone.
pub fn rollback_move_at(user_home: &Path, names: &dyn HomeNames, env: &dyn MoveEnv, marker: &dyn HomeMarker) -> Result<Rollback, MoveError> {
    // The move lock across the whole undo (see the module docs).
    let _move_lock = env.lock_move(user_home).map_err(|e| MoveError::Refused(move_lock_refusal(e)))?;
    let old = user_home.join(names.old_name());
    let new = user_home.join(names.new_name());
    let ko = kind(&old).map_err(io_err(format!("read {}", old.display())))?;
    let kn = kind(&new).map_err(io_err(format!("read {}", new.display())))?;
    // A crash after the journal said `planned`, before the rename: the
    // home never moved; only the journal goes.
    if ko == Kind::Dir && kn == Kind::Missing {
        return match read_record(&old).map_err(io_err("read the move journal"))? {
            Some(rec) => {
                let real = dunce::canonicalize(&old).unwrap_or_else(|_| old.clone());
                marker.remove(&real).map_err(io_err("remove the K5 marker"))?;
                keep_rolled_back(&old, rec)
            }
            None => Err(MoveError::NothingToUndo),
        };
    }
    if kn != Kind::Dir {
        return Err(MoveError::NothingToUndo);
    }
    let rec = read_record(&new).map_err(io_err("read the move journal"))?.ok_or(MoveError::NothingToUndo)?;
    // No daemon runs on the home: proved, then let go before the rename.
    prove_no_daemon(env, &new).map_err(|holder| MoveError::Refused(Refusal::DaemonRunning { holder }))?;
    if !matches!(&ko, Kind::Missing) && !matches!(&ko, Kind::Link(t) if points_at(&old, t, &new)) {
        return Err(MoveError::Refused(Refusal::BothReal { old, new }));
    }
    let real = dunce::canonicalize(&new).unwrap_or_else(|_| new.clone());
    // The marker's bytes, to put back if the rename below fails.
    let marker_path = marker_file_name().map(|name| real.join(name));
    let marker_bytes = marker_path.as_ref().and_then(|p| fs::read(p).ok());
    marker.remove(&real).map_err(io_err("remove the K5 marker"))?;
    let unlinked = match ko {
        Kind::Link(t) if points_at(&old, &t, &new) => {
            env.unlink_dir(&old).map_err(io_err(format!("remove the link {}", old.display())))?;
            true
        }
        Kind::Missing => false,
        _ => return Err(MoveError::Refused(Refusal::BothReal { old, new })),
    };
    if rec.fresh {
        // Nothing was moved: the new home stays, without the link.
        return keep_rolled_back(&new, rec);
    }
    if let Err(err) = retry_rename(|| env.rename_dir(&new, &old)) {
        // Put the home back as it was: the link, then the marker.
        let mut undo = Vec::new();
        if unlinked {
            match env.link_dir(&new, &old, env.link_style()) {
                Ok(()) => undo.push(format!("{} links to {} again", old.display(), new.display())),
                Err(e) => undo.push(format!("the link {} couldn't be made again ({e}): the next start heals it", old.display())),
            }
        }
        if let (Some(bytes), Some(marker_path)) = (&marker_bytes, &marker_path) {
            if fs::symlink_metadata(marker_path).is_err() {
                match put_back_file(marker_path, bytes) {
                    Ok(()) => undo.push("the marker is back".into()),
                    Err(e) => undo.push(format!("the marker couldn't be put back ({e})")),
                }
            }
        }
        return Err(MoveError::Io {
            what: format!(
                "the undo stopped: renaming {} back to {} failed {RENAME_TRIES} times over about 3 seconds, so the home stays moved{}{}",
                new.display(),
                old.display(),
                if undo.is_empty() { "" } else { "; put back as it was: " },
                undo.join(", ")
            ),
            err,
        });
    }
    sync_dir(user_home);
    keep_rolled_back(&old, rec)
}

fn keep_rolled_back(home: &Path, mut rec: MoveRecord) -> Result<Rollback, MoveError> {
    rec.phase = Phase::RolledBack;
    rec.updated_ms = now_ms();
    let kept = move_dir(home).join(format!("rolled-back-{}.json", rec.updated_ms));
    fs::write(&kept, serde_json::to_vec_pretty(&rec).map_err(|e| MoveError::Io { what: "journal".into(), err: io::Error::other(e) })?)
        .map_err(io_err(format!("write {}", kept.display())))?;
    fs::remove_file(journal_path(home)).map_err(io_err("remove the move journal"))?;
    Ok(Rollback { home: home.to_path_buf(), journal: kept })
}

// Unix: the tests make symlinks (the Windows lane runs the junction
// check on the Windows box).
#[cfg(all(test, unix))]
#[path = "home_move_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "home_move_win_tests.rs"]
mod win_tests;
