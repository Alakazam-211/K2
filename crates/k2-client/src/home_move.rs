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

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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
    /// names who holds it.
    fn lock_daemon(&self, home: &Path) -> Result<DaemonLock, String>;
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

/// Take `<home>/daemon.lock` the way the daemon does (an exclusive,
/// non-blocking lock on the file: `flock` on Unix, `LockFileEx` on
/// Windows), so a running daemon and the move exclude each other.
pub fn lock_daemon_file(home: &Path) -> Result<DaemonLock, String> {
    let path = home.join("daemon.lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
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
    let out = std::process::Command::new("cmd")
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

/// A run's outcome, and the home's lock when the caller has stored paths
/// to rewrite (hold it until the rewrite is done, then drop it).
#[derive(Debug)]
pub struct MoveRun {
    pub outcome: MoveOutcome,
    pub lock: Option<DaemonLock>,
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
    let old = user_home.join(names.old_name());
    let new = user_home.join(names.new_name());
    let ko = kind(&old).map_err(io_err(format!("read {}", old.display())))?;
    let kn = kind(&new).map_err(io_err(format!("read {}", new.display())))?;
    let refused = |r: Refusal| Ok(MoveRun { outcome: MoveOutcome::Refused(r), lock: None });
    match (ko, kn) {
        (Kind::Missing, Kind::Missing) => fresh_init(&old, &new, env, by),
        (Kind::Dir, Kind::Missing) => move_now(user_home, &old, &new, env, by),
        (Kind::Dir, Kind::Dir) => refused(Refusal::BothReal { old, new }),
        (Kind::Dir, _) => refused(Refusal::NewHomeTaken { new }),
        (Kind::Other, _) => refused(Refusal::OldNotAFolder { old }),
        // A move stopped between the rename and the link, or a person
        // removed the link: the link is all that is missing.
        (Kind::Missing, Kind::Dir) => resume(&old, &new, env, false),
        (Kind::Link(t), Kind::Dir) if points_at(&old, &t, &new) => resume(&old, &new, env, true),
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

fn fresh_init(old: &Path, new: &Path, env: &dyn MoveEnv, by: &str) -> Result<MoveRun, MoveError> {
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
    Ok(MoveRun { outcome: MoveOutcome::FreshInit(rec), lock: None })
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

fn move_now(user_home: &Path, old: &Path, new: &Path, env: &dyn MoveEnv, by: &str) -> Result<MoveRun, MoveError> {
    let lock = match env.lock_daemon(old) {
        Ok(l) => l,
        Err(holder) => return Ok(MoveRun { outcome: MoveOutcome::Refused(Refusal::DaemonRunning { holder }), lock: None }),
    };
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
    write_record(old, &rec).map_err(io_err("write the move journal"))?;
    env.checkpoint(MoveStep::Planned)?;
    fs::rename(old, new).map_err(io_err(format!("rename {} to {}", old.display(), new.display())))?;
    sync_dir(user_home);
    env.checkpoint(MoveStep::Renamed)?;
    rec.phase = Phase::Renamed;
    rec.updated_ms = now_ms();
    write_record(new, &rec).map_err(io_err("write the move journal"))?;
    env.checkpoint(MoveStep::RenamedRecorded)?;
    link_and_record(old, new, env, &mut rec)?;
    Ok(MoveRun { outcome: MoveOutcome::Moved(rec), lock: Some(lock) })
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
fn resume(old: &Path, new: &Path, env: &dyn MoveEnv, linked: bool) -> Result<MoveRun, MoveError> {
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
    let lock = match env.lock_daemon(new) {
        Ok(l) => l,
        Err(holder) => return Ok(MoveRun { outcome: MoveOutcome::Refused(Refusal::DaemonRunning { holder }), lock: None }),
    };
    if rec.phase < Phase::Linked {
        link_and_record(old, new, env, &mut rec)?;
    }
    Ok(MoveRun { outcome: MoveOutcome::Moved(rec), lock: Some(lock) })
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
    let _lock = env.lock_daemon(&new).map_err(|holder| MoveError::Refused(Refusal::DaemonRunning { holder }))?;
    if !matches!(&ko, Kind::Missing) && !matches!(&ko, Kind::Link(t) if points_at(&old, t, &new)) {
        return Err(MoveError::Refused(Refusal::BothReal { old, new }));
    }
    let real = dunce::canonicalize(&new).unwrap_or_else(|_| new.clone());
    marker.remove(&real).map_err(io_err("remove the K5 marker"))?;
    match ko {
        Kind::Link(t) if points_at(&old, &t, &new) => {
            env.unlink_dir(&old).map_err(io_err(format!("remove the link {}", old.display())))?;
        }
        Kind::Missing => {}
        _ => return Err(MoveError::Refused(Refusal::BothReal { old, new })),
    }
    if rec.fresh {
        // Nothing was moved: the new home stays, without the link.
        return keep_rolled_back(&new, rec);
    }
    fs::rename(&new, &old).map_err(io_err(format!("rename {} back to {}", new.display(), old.display())))?;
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
