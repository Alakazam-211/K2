//! Move back (PRD 12.3.5, v2.4): the one person-confirmed exception to
//! "only K5's engine moves the home". It turns a moved but unconfirmed
//! home (`~/.k2` a link into `~/.k5`, no valid commit marker) back into
//! K2's own folder.
//!
//! **Conditions, all under the move lock** (`~/.k2-move.lock`, beside the
//! home folders: `home_move::MOVE_LOCK_NAME`; every daemon takes it at boot
//! before `daemon.lock`, so none starts while it is held):
//! - nothing holds `daemon.lock` (opened through the link, so it is the
//!   lock K5's engine and K5's daemon take): taken and let go again before
//!   the person is asked and again before the first step, never held across
//!   a rename (Windows can't rename a folder with a file open inside it);
//! - `~/.k5` is a real folder (not a link), this user's, not writable by
//!   the group or others;
//! - `~/.k2` is a link whose target, read once, is exactly that `~/.k5`;
//! - no valid commit marker in `~/.k5`;
//! - no `dev.k5.vault` item under any account (attributes only);
//! - K5's handoff file doesn't say `committed` (it can only add a refusal);
//! - the person confirms at this computer;
//! - the stored paths: K5's stored-path journal is rolled back first; then
//!   no stored row of K2's names a path under `~/.k5` (with the journal
//!   missing or unreadable, rows found mean K5's own undo is the way back).
//!
//! **Steps**, each followed by an fsync of the home folder, each rename
//! tried for about three seconds while another program's open file stops
//! it (`home_move::retry_rename`):
//! - (a) rename the link `~/.k2` to `~/.k2.k5link-<unix seconds>`, a name
//!   that must not exist (`RENAME_EXCL` / `RENAME_NOREPLACE` /
//!   `MoveFileEx` without replacing);
//! - (b) rename `~/.k5` to `~/.k2` (the same way: `~/.k2` must not exist);
//! - (c) remove the link file.
//!
//! **A rename that still fails:** when (b) fails after (a), (a) is undone
//! (the link file is renamed back to `~/.k2`), so the home is as it was
//! and the screen can offer Move back again. The stored paths stay rolled
//! back to `~/.k2`, which the link keeps working (the PRD's accepted
//! "stopped between the rollback and (a)" state; K5's next boot rewrites
//! them again).
//!
//! **After a crash:** after (a) there is no `~/.k2`, a real `~/.k5` and
//! one link file pointing at it ([`Layout::AfterA`]): the next Move back
//! re-checks every fact under the lock, asks the person again, and does
//! (b) and (c). After (b) the link file dangles ([`Layout::AfterB`]): K2's
//! next start removes it ([`clean_stray`]); nothing live changes.

use std::path::{Path, PathBuf};

use super::keychain::Keychain;
use super::peer::{developer_id_requirement, CodeCheck, K5_DAEMON_ID};

/// The link file's name before its unix seconds.
pub const LINK_PREFIX: &str = ".k2.k5link-";

/// Where a move back stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    /// `~/.k2` is a link to exactly `~/.k5`: nothing done yet.
    Linked,
    /// No `~/.k2`; exactly one link file to exactly `~/.k5`: (a) done.
    AfterA { link_file: PathBuf },
    /// `~/.k2` a real folder, no `~/.k5`; these link files to `~/.k5`
    /// are left: (b) done.
    AfterB { stray: Vec<PathBuf> },
    /// Nothing of a move back here.
    NotMoved,
}

fn k5_spellings(real_home: &Path) -> Vec<PathBuf> {
    let k5 = crate::paths::k5_home_in(real_home);
    let mut out = vec![k5.clone()];
    if let Ok(c) = std::fs::canonicalize(real_home) {
        let c = crate::paths::k5_home_in(&c);
        if c != k5 {
            out.push(c);
        }
    }
    out
}

/// Whether the link at `link` has exactly `~/.k5` as its target (read once,
/// never followed further).
fn points_at_k5(link: &Path, real_home: &Path) -> bool {
    let Ok(target) = std::fs::read_link(link) else { return false };
    #[cfg(windows)]
    let target = {
        let s = target.to_string_lossy().into_owned();
        PathBuf::from(s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s))
    };
    k5_spellings(real_home).contains(&target)
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// The link files (`~/.k2.k5link-<digits>`, links) that point at `~/.k5`.
pub(crate) fn link_files(real_home: &Path) -> Result<Vec<PathBuf>, String> {
    let rd = std::fs::read_dir(real_home).map_err(|e| format!("can't list {} ({e})", real_home.display()))?;
    let mut out = Vec::new();
    for e in rd {
        let e = e.map_err(|e| format!("can't list {} ({e})", real_home.display()))?;
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(ts) = name.strip_prefix(LINK_PREFIX) else { continue };
        if ts.is_empty() || !ts.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let p = e.path();
        if is_link(&p) && points_at_k5(&p, real_home) {
            out.push(p);
        }
    }
    out.sort();
    Ok(out)
}

enum Kind {
    Missing,
    Link,
    Dir,
    Other,
}

fn kind(p: &Path) -> Result<Kind, String> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => Ok(Kind::Link),
        Ok(m) if m.is_dir() => Ok(Kind::Dir),
        Ok(_) => Ok(Kind::Other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kind::Missing),
        Err(e) => Err(format!("can't look at {} ({e})", p.display())),
    }
}

/// Where a move back stands for a real home folder.
pub fn layout(real_home: &Path) -> Result<Layout, String> {
    let k2 = crate::paths::k2_home_in(real_home);
    let k5 = crate::paths::k5_home_in(real_home);
    match (kind(&k2)?, kind(&k5)?) {
        (Kind::Link, _) if points_at_k5(&k2, real_home) => Ok(Layout::Linked),
        (Kind::Missing, Kind::Dir) => {
            let files = link_files(real_home)?;
            match files.as_slice() {
                [one] => Ok(Layout::AfterA { link_file: one.clone() }),
                [] => Ok(Layout::NotMoved),
                many => Err(format!("{} link files point at {}; expected one", many.len(), k5.display())),
            }
        }
        (Kind::Dir, Kind::Missing) => {
            let stray = link_files(real_home)?;
            Ok(if stray.is_empty() { Layout::NotMoved } else { Layout::AfterB { stray } })
        }
        _ => Ok(Layout::NotMoved),
    }
}

/// Whether a valid commit marker is in `~/.k5` (its owner K5's daemon).
/// Fail closed (the Steward's v2.4 review): only "no file there" is "not
/// committed"; a marker that can't be read, or whose owner can't be
/// checked, refuses.
fn committed(real_home: &Path, code: &dyn CodeCheck) -> Result<bool, String> {
    let path = crate::paths::k5_home_in(real_home).join(crate::takeover_marker::MARKER_FILE);
    match crate::takeover_marker::read_marker_at(&path) {
        Ok(None) => Ok(false),
        Err(e) => Err(format!("{} can't be read ({e})", path.display())),
        Ok(Some(m)) => code.satisfies(Path::new(&m.owner_binary), &developer_id_requirement(K5_DAEMON_ID)),
    }
}

/// Whether K5's own home-move journal (`~/.k5/run/k5-move/move.json`)
/// says the move finished. On Linux a K5 a person installed in their home
/// is never K5's daemon by the marker's rule (root's, not writable by
/// others), so a finished switch shows here instead. No journal is "not
/// finished"; one that can't be read refuses.
fn k5_move_finished(real_home: &Path) -> Result<bool, String> {
    match crate::home_move::read_record(&crate::paths::k5_home_in(real_home)) {
        Ok(None) => Ok(false),
        Ok(Some(r)) => Ok(r.phase == crate::home_move::Phase::Done),
        Err(e) => Err(format!("K5's move journal can't be read ({e})")),
    }
}

/// The facts (all but the lock, which [`run`] holds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub layout: Result<Layout, String>,
    /// `~/.k5` a real, private folder of this user's.
    pub k5_folder: Result<(), String>,
    /// A valid commit marker.
    pub committed: Result<bool, String>,
    /// K5's move journal says its move finished.
    pub k5_move_finished: Result<bool, String>,
    /// How many `dev.k5.vault` items exist.
    pub k5_vault_items: Result<usize, String>,
    /// K5's handoff file says `committed`.
    pub handoff_committed: bool,
}

/// Gather the facts for a real home folder; `uid` is this user's.
pub fn facts(real_home: &Path, uid: u32, code: &dyn CodeCheck, keychain: &dyn Keychain) -> Facts {
    let handoff = super::handoff::read(real_home, uid);
    Facts {
        layout: layout(real_home),
        k5_folder: super::moved::private_folder(&crate::paths::k5_home_in(real_home), uid),
        committed: committed(real_home, code),
        k5_move_finished: k5_move_finished(real_home),
        k5_vault_items: keychain.accounts(super::restore::K5_VAULT_SERVICE).map(|a| a.len()).map_err(|e| e.to_string()),
        handoff_committed: matches!(handoff, super::handoff::Handoff::Present { state: super::handoff::State::Committed, .. }),
    }
}

/// Why Move back can't run on these facts (empty: it can).
pub fn why_not(f: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    match &f.layout {
        Ok(Layout::Linked) | Ok(Layout::AfterA { .. }) => {}
        Ok(Layout::AfterB { .. }) => out.push("the move back is done; only a leftover link file remains".into()),
        Ok(Layout::NotMoved) => out.push("~/.k2 isn't a link to ~/.k5".into()),
        Err(e) => out.push(e.clone()),
    }
    if let Err(e) = &f.k5_folder {
        out.push(e.clone());
    }
    match &f.committed {
        Ok(false) => {}
        Ok(true) => out.push("K5 committed the switch".into()),
        Err(e) => out.push(format!("the commit marker can't be checked ({e})")),
    }
    match &f.k5_move_finished {
        Ok(false) => {}
        Ok(true) => out.push("K5's move journal says the switch finished".into()),
        Err(e) => out.push(e.clone()),
    }
    match &f.k5_vault_items {
        Ok(0) => {}
        Ok(n) => out.push(format!("{n} item(s) of {} exist", super::restore::K5_VAULT_SERVICE)),
        Err(e) => out.push(format!("can't list {} ({e})", super::restore::K5_VAULT_SERVICE)),
    }
    if f.handoff_committed {
        out.push("K5's handoff file says the switch was committed".into());
    }
    out
}

/// The daemons' lock a move back proves free: `daemon.lock` in `~/.k5`
/// (where `~/.k2` leads). Taken and let go, never held across a rename.
pub fn lock_path(real_home: &Path) -> PathBuf {
    crate::paths::k5_home_in(real_home).join("daemon.lock")
}

/// What the unconfirmed-move screen offers: Move back, or why not.
pub fn offer(real_home: &Path, uid: u32, code: &dyn CodeCheck, keychain: &dyn Keychain) -> Result<(), Vec<String>> {
    let mut why = why_not(&facts(real_home, uid, code, keychain));
    match super::restore::lock_held(&lock_path(real_home)) {
        Ok(false) => {}
        Ok(true) => why.push("K5 is running on this computer".into()),
        Err(e) => why.push(e),
    }
    if why.is_empty() {
        Ok(())
    } else {
        Err(why)
    }
}

/// The stored-path journal's rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Journal {
    /// K5's journal was there and every change it holds is undone.
    RolledBack,
    /// No journal.
    NoJournal,
    /// A journal that can't be read, or a rollback that failed.
    Unreadable(String),
}

/// K2's stored paths (K2's daemon implements it with K5's stored-path
/// rewrite code, which ships dark in K2 0.46.20).
pub trait StoredPaths {
    /// Roll K5's stored-path journal in `k5` back.
    fn rollback(&self, k5: &Path) -> Journal;
    /// How many of K2's stored rows in `k5` name a path under `~/.k5`.
    fn rows_under_k5(&self, k5: &Path) -> Result<usize, String>;
}

/// The steps, for the crash rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    A,
    B,
    /// (c), the link file's removal (only [`Crash::rename_error`] uses it).
    C,
}

/// The crash rows' hook (`Err`: the process stops right after `step`).
pub trait Crash {
    fn after(&self, _step: Step) -> Result<(), String> {
        Ok(())
    }
    /// Tests only: make the rename of `step` fail with this error, every
    /// try (as another program's open file would on Windows).
    fn rename_error(&self, _step: Step) -> Option<std::io::Error> {
        None
    }
}

/// No crash.
pub struct NoCrash;
impl Crash for NoCrash {}

/// What [`run`] needs.
pub struct Deps<'a> {
    pub real_home: &'a Path,
    pub uid: u32,
    pub code: &'a dyn CodeCheck,
    pub keychain: &'a dyn Keychain,
    pub stored: &'a dyn StoredPaths,
    /// The person's step (Touch ID or the password, Windows Hello, the
    /// login password); `Err` with the reason when not confirmed.
    pub confirm: &'a dyn Fn() -> Result<(), String>,
    pub crash: &'a dyn Crash,
    /// Unix seconds, for the link file's name.
    pub now: u64,
}

/// What a run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// (a), (b) and (c).
    MovedBack,
    /// (b) and (c) after a stop after (a).
    Resumed,
    /// Only leftover link files removed (after a stop after (b)).
    Cleaned(usize),
}

/// Why a run changed nothing (or stopped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Something holds `daemon.lock`: "K5 is running on this computer.
    /// Open K5."
    Held,
    /// Another home move, or a daemon that is starting, holds the move lock
    /// (`~/.k2-move.lock`): try again in a moment.
    Busy,
    /// The move lock file can't be opened or locked (a folder or a link at
    /// its name, a file this user can't write): no move runs through it.
    MoveLock(String),
    /// The facts don't allow it.
    Facts(Vec<String>),
    /// The person didn't confirm.
    NotConfirmed(String),
    /// Stored rows still name `~/.k5` and no journal could put them back:
    /// K5's own undo is the way (Open K5, or Download K5).
    StoredPaths(String),
    /// A step failed (or a crash row stopped it).
    Step(String),
}

fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// `rename(from, to)` that fails when `to` exists (never replaces).
#[cfg(target_os = "macos")]
pub fn rename_excl(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let f = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let t = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: two NUL-terminated paths that live for the call.
    if unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn rename_excl(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let f = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let t = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: two NUL-terminated paths that live for the call.
    let rc = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, f.as_ptr(), libc::AT_FDCWD, t.as_ptr(), libc::RENAME_NOREPLACE) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
pub fn rename_excl(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (f, t) = (wide(from), wide(to));
    // SAFETY: two NUL-terminated wide paths that live for the call. No
    // MOVEFILE_REPLACE_EXISTING: an existing `to` fails the call.
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(f.as_ptr(), t.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn rename_excl(_from: &Path, _to: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "no exclusive rename on this system"))
}

/// Remove a link file (a symbolic link; a directory junction on Windows).
fn remove_link(p: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(p) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(_) => std::fs::remove_dir(p),
        #[cfg(not(windows))]
        Err(e) => Err(e),
    }
}

/// Remove the link files a move back stopped after (b) left behind
/// (K2's start runs it; nothing live changes). How many were removed.
pub fn clean_stray(real_home: &Path) -> Result<usize, String> {
    let Layout::AfterB { stray } = layout(real_home)? else { return Ok(0) };
    for p in &stray {
        remove_link(p).map_err(|e| format!("can't remove {} ({e})", p.display()))?;
    }
    sync_dir(real_home);
    Ok(stray.len())
}

/// Nothing holds `daemon.lock` in `~/.k5`: taken, then let go at once.
fn daemon_lock_free(real_home: &Path) -> Result<(), Refusal> {
    super::restore::hold_lock(&lock_path(real_home)).map(drop).map_err(|_| Refusal::Held)
}

/// Move back (see the module docs).
pub fn run(d: &Deps<'_>) -> Result<Done, Refusal> {
    let home = d.real_home;
    match layout(home) {
        Ok(Layout::AfterB { .. }) => return clean_stray(home).map(Done::Cleaned).map_err(Refusal::Step),
        Ok(_) => {}
        Err(e) => return Err(Refusal::Facts(vec![e])),
    }
    let first = facts(home, d.uid, d.code, d.keychain);
    let why = why_not(&first);
    if !why.is_empty() {
        return Err(Refusal::Facts(why));
    }
    // Hold the move lock from here through the last step (taken only once
    // ~/.k5 checked out as a private, real folder): no daemon starts and
    // no other mover runs meanwhile. Then rule out a running daemon by
    // taking daemon.lock and letting it go (never held across a rename).
    let move_lock = crate::home_move::lock_move(home, crate::home_move::MOVER_WAIT).map_err(|e| match e {
        crate::home_move::MoveLockError::Held(_) => Refusal::Busy,
        crate::home_move::MoveLockError::Unusable(why) => Refusal::MoveLock(why),
    })?;
    daemon_lock_free(home)?;
    (d.confirm)().map_err(Refusal::NotConfirmed)?;
    // Every fact again, under the lock and after the person's step.
    let now = facts(home, d.uid, d.code, d.keychain);
    let why = why_not(&now);
    if !why.is_empty() || now.layout != first.layout {
        return Err(Refusal::Facts(if why.is_empty() { vec!["the home changed while the person was asked".into()] } else { why }));
    }
    daemon_lock_free(home)?;
    let k2 = crate::paths::k2_home_in(home);
    let k5 = crate::paths::k5_home_in(home);
    // The stored paths first: K5's journal rolled back; then no row of
    // K2's may still name ~/.k5.
    let journal = d.stored.rollback(&k5);
    match d.stored.rows_under_k5(&k5) {
        Ok(0) => {}
        Ok(n) => {
            let how = match journal {
                Journal::RolledBack => "after K5's stored-path journal was rolled back".to_string(),
                Journal::NoJournal => "and K5's stored-path journal is missing".to_string(),
                Journal::Unreadable(e) => format!("and K5's stored-path journal can't be rolled back ({e})"),
            };
            return Err(Refusal::StoredPaths(format!("{n} stored row(s) still name ~/.k5 {how}: open K5 to undo the switch, or download K5")));
        }
        Err(e) => return Err(Refusal::StoredPaths(format!("K2's stored rows can't be read ({e})"))),
    }
    let tries = crate::home_move::RENAME_TRIES;
    let rename = |step: Step, from: &Path, to: &Path| {
        crate::home_move::retry_rename(|| match d.crash.rename_error(step) {
            Some(e) => Err(e),
            None => rename_excl(from, to),
        })
    };
    let (link_file, resumed) = match &now.layout {
        Ok(Layout::Linked) => {
            let link_file = home.join(format!("{LINK_PREFIX}{}", d.now));
            rename(Step::A, k2.as_path(), link_file.as_path()).map_err(|e| {
                Refusal::Step(format!(
                    "(a) {} -> {}: {e} (tried {tries} times); the folders are as they were, and the stored paths stay rolled back (they reach the same files through the link)",
                    k2.display(),
                    link_file.display()
                ))
            })?;
            sync_dir(home);
            d.crash.after(Step::A).map_err(Refusal::Step)?;
            (link_file, false)
        }
        Ok(Layout::AfterA { link_file }) => (link_file.clone(), true),
        _ => unreachable!("why_not refuses every other layout"),
    };
    if let Err(e) = rename(Step::B, k5.as_path(), k2.as_path()) {
        let failed = format!("(b) {} -> {}: {e} (tried {tries} times)", k5.display(), k2.display());
        if resumed {
            return Err(Refusal::Step(format!("{failed}; the home is as this run found it ({} is still missing, the link file stays)", k2.display())));
        }
        // Undo (a): the link file becomes ~/.k2 again, so the home is as
        // it was. (The same rename as (a), backwards: a link, no open files.)
        return Err(Refusal::Step(match crate::home_move::retry_rename(|| rename_excl(&link_file, &k2)) {
            Ok(()) => {
                sync_dir(home);
                format!("{failed}; undone: {} links to {} again, so the home is as it was (the stored paths stay rolled back; they reach the same files through the link)", k2.display(), k5.display())
            }
            Err(back) if std::fs::symlink_metadata(&k2).is_ok() => format!(
                "{failed}; and (a) couldn't be undone ({back}): something made a new {} meanwhile. K2's data is in {}, and {} links to it; K2 won't start on this home until that is sorted out (its first check says why)",
                k2.display(),
                k5.display(),
                link_file.display()
            ),
            Err(back) => format!("{failed}; and (a) couldn't be undone ({back}): {} links to {}, and the next Move back finishes from there", link_file.display(), k5.display()),
        }));
    }
    sync_dir(home);
    d.crash.after(Step::B).map_err(Refusal::Step)?;
    // (c): a link file already gone is done (something else removed exactly
    // it meanwhile); any other error fails (c) as before.
    match crate::home_move::retry_rename(|| match d.crash.rename_error(Step::C) {
        Some(e) => Err(e),
        None => remove_link(&link_file),
    }) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => crate::log_debug!("[move-back] (c) {} already removed", link_file.display()),
        Err(e) => return Err(Refusal::Step(format!("(c) {}: {e} (the home is moved back; K2's next start removes the link file)", link_file.display()))),
    }
    sync_dir(home);
    drop(move_lock);
    Ok(if resumed { Done::Resumed } else { Done::MovedBack })
}

#[cfg(all(test, unix))]
#[path = "move_back_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "move_back_win_tests.rs"]
mod win_tests;
