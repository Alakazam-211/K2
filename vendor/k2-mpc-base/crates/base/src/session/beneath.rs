//! Files and folders under a document root, opened **without following a link at any
//! component**: the only way the kit opens, reads, stats, writes, renames, removes or lists
//! anything under a doc root (`docs/SESSIONS.md`, "Paths under the root").
//!
//! Each component below the root is reached from its parent's handle, and a link at any
//! component of the path below the root (a symlink; on Windows any reparse point, junctions
//! included) is refused, never followed, whether it points inside the root or out of it. What
//! is read, stat'ed or written goes through the handle that was opened, so a folder swapped for
//! a link between a check of the path and its use can't redirect a read or a write.
//!
//! - **Linux, and every Unix but macOS:** the walk: each folder opened with
//!   `O_DIRECTORY | O_NOFOLLOW` from its parent's handle. Linux has a faster call
//!   (`openat2` with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`) and the kit doesn't use it, on
//!   purpose: one tested path over an untested faster one. The machines that run the kit's
//!   tests refuse `openat2` (`ENOSYS`, a sandbox's call filter), so a path through it would
//!   ship having never run; the walk is the path every test run takes. The rows print which
//!   path they took (`BENEATH-PATH`).
//! - **macOS:** `openat` with `O_NOFOLLOW_ANY` (Darwin 20, macOS 11, on); before it, the walk.
//! - Then the last component, within that parent's handle: stat'ed without following
//!   (`fstatat(AT_SYMLINK_NOFOLLOW)`) and opened with `O_NOFOLLOW` (and `O_NONBLOCK`, so a pipe
//!   never blocks the look); a temp file created with `O_EXCL | O_NOFOLLOW`, put in place within
//!   the folder's handle (a write-back swaps it with the file, `renameat2(RENAME_EXCHANGE)` or
//!   `renameatx_np(RENAME_SWAP)`, and never makes the file: [`write_atomic`]; a write meant to
//!   create renames it with `renameat`) and the folder fsync'ed through its handle; a file
//!   removed with `unlinkat`; a folder listed through its handle.
//! - **Windows:** a walk that opens each component with `FILE_FLAG_OPEN_REPARSE_POINT`, refuses a
//!   reparse point, and holds every folder from the root down open without delete sharing for
//!   the whole call, so none of them can be renamed or replaced under it (Windows has no
//!   `openat`: the last component is then opened, created, renamed or removed by its path, whose
//!   every folder is held). std, and two kernel32 calls for a write-back (`ReplaceFileW`, which
//!   fails when the file isn't there, and `GetFileInformationByHandle` for a file's id).
//!
//! Every error a swap or a link can cause on the way is a [`Refusal`], whatever is there by
//! the time the call looks again (`sys::refusal` and `sys::changed_since`; on Windows `said`
//! and `typed`): a race never surfaces as a raw error. An error no swap or link causes (a
//! permission, a sharing violation, the disk's, out of handles) stays an I/O error. Only the
//! path from the root to the named file is checked: what else the folders on the way hold (a
//! host's own links among them) is never looked at, and the temp cleanup takes only the
//! regular files its caller names.
//!
//! The root is the host's: canonical (the kit resolved it once), and a link above it is the
//! host's business. A path names something under its root lexically, or under one of its own
//! ancestors that resolves to the root exactly (a host passing `/var/…` for a root resolved to
//! `/private/var/…`); a `..`, or a path under neither, is [`Refusal::Outside`].
//!
//! The plant `beneath-follows-links` (`MPC_BETA_PLANT`, test builds) opens with link-following
//! instead (the folders resolved by plain `openat`, the last component without `O_NOFOLLOW`),
//! to prove the rows that swap a folder for a link catch it; the plant
//! `beneath-refuses-folder-links` checks the whole folder instead of the path (a link anywhere
//! in it refusing the call), to prove the row with a host's own links in the root catches it.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Why a path under a root can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// A component isn't there.
    Missing,
    /// The last component isn't what the call needs (a folder or a device for a file, a file
    /// for a folder), or a middle one isn't a folder.
    NotFile,
    /// A link (a symlink; on Windows a reparse point) at some component.
    Link,
    /// Not under the root (or holding `..`).
    Outside,
}

/// What a call found: the thing, or why not.
pub(crate) type Found<T> = std::result::Result<T, Refusal>;

/// What a component is, never followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Dir,
    Link,
    /// A device, a pipe, a socket.
    Other,
}

/// A component's stat, never followed: from the open handle when the call opened it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stat {
    pub kind: Kind,
    pub len: u64,
    /// The modification time, ns since the Unix epoch (`None` before it).
    pub mtime_ns: Option<u128>,
    /// The device and inode (0 where the platform has none: Windows).
    pub dev: u64,
    pub ino: u64,
    /// Its number of names (hard links; 1 where the platform doesn't say).
    pub nlink: u64,
    /// The permission bits (Unix), or the attributes (Windows).
    pub mode: u32,
}

/// A file or folder under a document root: the root (canonical, the host's) and the names
/// below it (none of them empty, `.` or `..`; none for the root itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Beneath {
    root: PathBuf,
    names: Vec<OsString>,
}

impl Beneath {
    /// `path` under `root` (canonical): lexically, or under an ancestor of `path` that resolves
    /// to `root` exactly. A relative `path` is taken from the working folder.
    pub(crate) fn new(root: &Path, path: &Path) -> Found<Beneath> {
        let abs;
        let path = if path.is_relative() {
            abs = match std::env::current_dir() {
                Ok(d) => d.join(path),
                Err(_) => return Err(Refusal::Outside),
            };
            abs.as_path()
        } else {
            path
        };
        let rest = match path.strip_prefix(root) {
            Ok(rest) => rest,
            // the shortest ancestor that resolves to the root (a link above the root is the
            // host's); never a longer one, so a link below the root is never resolved here
            Err(_) => {
                let mut ancestors: Vec<&Path> = path.ancestors().skip(1).collect();
                ancestors.reverse();
                let Some(a) = ancestors
                    .into_iter()
                    .find(|a| std::fs::canonicalize(a).is_ok_and(|c| c == root))
                else {
                    return Err(Refusal::Outside);
                };
                path.strip_prefix(a).map_err(|_| Refusal::Outside)?
            }
        };
        let mut names = Vec::new();
        for c in rest.components() {
            match c {
                Component::Normal(n) => names.push(n.to_owned()),
                Component::CurDir => {}
                _ => return Err(Refusal::Outside),
            }
        }
        Ok(Beneath {
            root: root.to_owned(),
            names,
        })
    }

    /// The folder `folder` itself, taken as a root: a folder the host keeps outside every doc
    /// root (its conflict-copy folder, made and resolved as the host gave it). What is below it
    /// is opened beneath it.
    pub(crate) fn at_root(folder: &Path) -> Beneath {
        Beneath {
            root: folder.to_owned(),
            names: Vec::new(),
        }
    }

    /// The root it is under.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Its path: the root joined with the names (no link below the root, so this is the real
    /// path when the call that gave it succeeded).
    pub(crate) fn path(&self) -> PathBuf {
        let mut p = self.root.clone();
        p.extend(&self.names);
        p
    }

    /// Its folder (the root for the root itself).
    pub(crate) fn parent(&self) -> Beneath {
        let mut names = self.names.clone();
        names.pop();
        Beneath {
            root: self.root.clone(),
            names,
        }
    }

    /// The entry `name` in this folder.
    pub(crate) fn child(&self, name: &OsStr) -> Beneath {
        let mut names = self.names.clone();
        names.push(name.to_owned());
        Beneath {
            root: self.root.clone(),
            names,
        }
    }

    /// The last name (`None` for the root itself).
    pub(crate) fn name(&self) -> Option<&OsStr> {
        self.names.last().map(OsString::as_os_str)
    }
}

impl Refusal {
    /// In words, for a disk error's message.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Refusal::Missing => "not there",
            Refusal::NotFile => "not a regular file or folder",
            Refusal::Link => "a link on its path (links under the root are never followed)",
            Refusal::Outside => "outside the root",
        }
    }
}

/// The last component's stat, never followed (a link there is [`Kind::Link`], not refused);
/// a link above it is [`Refusal::Link`].
pub(crate) fn stat(at: &Beneath) -> io::Result<Found<Stat>> {
    sys::stat(at)
}

/// The regular file at `at`, opened for reading, with its handle's own stat. A link at the last
/// component is [`Refusal::Link`]; anything but a regular file is [`Refusal::NotFile`] (never
/// opened: a pipe or a device is only looked at).
pub(crate) fn open_file(at: &Beneath) -> io::Result<Found<(File, Stat)>> {
    sys::open_file(at)
}

/// What a write may do at the file's place: the caller says, it is never guessed from what is
/// there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Write {
    /// Make the file, or replace the regular file there: a write meant to create a file (a
    /// conflict copy, a new file).
    Create,
    /// A write-back: replace the file only while it is there and is still the file the caller
    /// looked at; **never make it**. Missing at the write's look or at its rename:
    /// [`Refusal::Missing`], nothing made, the temp file removed. Another file at its place
    /// (an app's rename-save in between): [`Wrote::Replaced`], that file left as it is.
    /// `seen`: the device and inode of the file the caller looked at (Unix), compared at the
    /// write's own look; `None` where the platform has none (the write's own look is then the
    /// file it must replace).
    Replace { seen: Option<(u64, u64)> },
}

/// A write that went ahead, or a write-back that gave up on a file that isn't its own.
#[derive(Debug)]
pub(crate) enum Wrote {
    /// In place: the new file's stat, and an error from the folder's fsync, if any (the file is
    /// in place by then: reported, not failed).
    Landed(Stat, Option<io::Error>),
    /// [`Write::Replace`] only: the file at its place is another file than the one the write
    /// looked at (another program put its own file there in between). That file is left as it
    /// is (put back, when the swap had taken it), nothing is written, the temp file is removed.
    Replaced,
}

/// Write the file at `at` atomically: a temp file in its folder (named by `temp(n)` for
/// n = 0, 1, …, until one is free; created through the folder's handle, never over anything),
/// filled by `fill`, given the old file's permissions, fsync'ed, put in the file's place within
/// the same folder handle, then the folder fsync'ed. A link at the last component is
/// [`Refusal::Link`] (never written through), a folder there [`Refusal::NotFile`]; nothing is
/// written then. An error from `fill` removes the temp file and leaves the file untouched.
///
/// How the temp file takes the file's place depends on `how` ([`Write`]):
/// - [`Write::Create`]: renamed over the file (`renameat`; on Windows a rename), which makes it
///   when nothing is there.
/// - [`Write::Replace`] (a write-back): **swapped** with the file in one step where the platform
///   can (Linux `renameat2(RENAME_EXCHANGE)`, macOS `renameatx_np(RENAME_SWAP)`, both within the
///   folder's handle; Windows `ReplaceFileW`), which fails when the file isn't there, so a file
///   deleted while the write was under way stays deleted. The file swapped out is then checked
///   to be the one the write looked at (device and inode; on Windows the volume and file id):
///   another file (an app's rename-save in the gap) is put back and the write gives up
///   ([`Wrote::Replaced`]). Where the file system can't swap (`EINVAL`, `ENOTSUP`, `ENOSYS`;
///   every other Unix), the file is looked at again just before a plain rename: a delete or a
///   replacement **between that look and the rename** is the gap left there
///   (`docs/SESSIONS.md`, "Write-back").
///
/// The plants (test builds, `MPC_BETA_PLANT`): `writeback-creates-missing` lets a write-back
/// make a missing file again (the rename over nothing, as before v0.28.4), and
/// `writeback-skips-identity` skips the check of the file swapped out (and of the file the
/// caller looked at), to prove the write-back rows catch each.
pub(crate) fn write_atomic(
    at: &Beneath,
    how: Write,
    temp: &dyn Fn(u64) -> OsString,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<Found<Wrote>> {
    sys::write_atomic(at, how, temp, fill)
}

/// Whether the plant `writeback-creates-missing` is in (test builds).
fn planted_creates_missing() -> bool {
    crate::beta_plant::planted("writeback-creates-missing")
}

/// Whether `(dev, ino)` names the file `s` describes (the plant `writeback-skips-identity`:
/// always).
#[cfg_attr(windows, allow(dead_code))]
fn same_file(s: &Stat, id: (u64, u64)) -> bool {
    crate::beta_plant::planted("writeback-skips-identity") || (s.dev, s.ino) == id
}

/// Remove the file at `at` when it is a regular file and, given `same`, still the file `same`
/// describes (its device, inode, size and mtime): `Ok(Ok(false))` when it isn't there or is
/// another file. A link there is [`Refusal::Link`], a folder [`Refusal::NotFile`]: never removed.
pub(crate) fn remove_file(at: &Beneath, same: Option<&Stat>) -> io::Result<Found<bool>> {
    sys::remove_file(at, same)
}

/// Remove the regular files in the folder `dir` whose names `pick` chooses, through the folder's
/// handle; returns how many. Best effort past the open: an entry that can't be removed is
/// skipped, and a listing error ends the listing.
pub(crate) fn remove_matching(
    dir: &Beneath,
    pick: &dyn Fn(&OsStr) -> bool,
) -> io::Result<Found<u64>> {
    sys::remove_matching(dir, pick)
}

/// Make the folder `dir` and any missing folder above it (below the root), none through a link.
pub(crate) fn create_dirs(dir: &Beneath) -> io::Result<Found<()>> {
    sys::create_dirs(dir)
}

/// Whether the walk is used even where the faster call exists (test builds: the walk's rows on
/// a Mac with `O_NOFOLLOW_ANY`; elsewhere the walk is the only way).
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod force_walk {
    use std::cell::Cell;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    /// Run `f` with the walk forced on this thread.
    pub(crate) fn with<T>(f: impl FnOnce() -> T) -> T {
        ON.with(|o| o.set(true));
        let out = f();
        ON.with(|o| o.set(false));
        out
    }

    pub(crate) fn on() -> bool {
        ON.with(Cell::get)
    }
}

/// Test builds only: which way the folders on a path were opened on this thread (the faster
/// call where the platform has one, or the walk), counted for the rows' premise line
/// (`BENEATH-PATH`), so a path no row took can't go unseen.
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod taken {
    use std::cell::Cell;

    thread_local! {
        static N: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    }

    /// One path resolved: by the faster call (`fast`) or the walk.
    pub(crate) fn note(fast: bool) {
        N.with(|n| {
            let (f, w) = n.get();
            n.set(if fast { (f + 1, w) } else { (f, w + 1) });
        });
    }

    /// The premise line for this thread's calls so far:
    /// `BENEATH-PATH <os>: <faster call> <n>, walk <m>`.
    pub(crate) fn line() -> String {
        let (f, w) = N.with(Cell::get);
        let fast = if cfg!(target_os = "macos") {
            "O_NOFOLLOW_ANY"
        } else {
            "no faster call"
        };
        format!(
            "BENEATH-PATH {}: {fast} {f}, walk {w}",
            std::env::consts::OS
        )
    }
}

/// Test builds only: a write-back's rename by the look again and a plain rename, even where the
/// file system can swap (the rows of that path on Linux and macOS).
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod force_recheck {
    use std::cell::Cell;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    /// Run `f` with the swap turned off on this thread.
    pub(crate) fn with<T>(f: impl FnOnce() -> T) -> T {
        ON.with(|o| o.set(true));
        let out = f();
        ON.with(|o| o.set(false));
        out
    }

    pub(crate) fn on() -> bool {
        ON.with(Cell::get)
    }
}

/// Test builds only: how this thread's write-backs took the file's place (the swap, or the
/// look again and a plain rename), counted for the rows' premise line (`WRITEBACK-PATH`), so a
/// path no row took can't go unseen.
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod swapped {
    use std::cell::Cell;

    thread_local! {
        static N: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    }

    /// One write-back's rename: by the swap (`swap`) or by the look again.
    pub(crate) fn note(swap: bool) {
        N.with(|n| {
            let (s, r) = n.get();
            n.set(if swap { (s + 1, r) } else { (s, r + 1) });
        });
    }

    /// `(swaps, looks again)` on this thread so far.
    pub(crate) fn counts() -> (u64, u64) {
        N.with(Cell::get)
    }

    /// The premise line: `WRITEBACK-PATH <os>: swap <n>, look again <m>`.
    pub(crate) fn line() -> String {
        let (s, r) = counts();
        format!(
            "WRITEBACK-PATH {}: swap {s}, look again {r}",
            std::env::consts::OS
        )
    }
}

/// Test builds only: a hook that runs once, on this thread, between two steps of one call (the
/// rows that change the tree inside a call: `session/open_beneath_tests.rs`).
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod hook {
    use std::cell::RefCell;

    /// The step a hook waits for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Step {
        /// Opening a component failed; before the call looks at what is there.
        Classify,
        /// The write's temp file is filled; before it is renamed over the file.
        Rename,
        /// A removal looked at the file; before it is unlinked.
        Unlink,
    }

    type Hook = (Step, Box<dyn FnOnce()>);

    thread_local! {
        static NEXT: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// Run `f` once, at this thread's next `at`.
    pub(crate) fn before(at: Step, f: impl FnOnce() + 'static) {
        NEXT.with(|n| *n.borrow_mut() = Some((at, Box::new(f))));
    }

    /// Run the hook waiting for `at`, if there is one.
    pub(crate) fn fire(at: Step) {
        let f = NEXT.with(|n| {
            let mut n = n.borrow_mut();
            match n.take() {
                Some((s, f)) if s == at => Some(f),
                other => {
                    *n = other;
                    None
                }
            }
        });
        if let Some(f) = f {
            f();
        }
    }
}

/// Whether the plant `beneath-follows-links` is in (test builds).
fn planted_follows_links() -> bool {
    crate::beta_plant::planted("beneath-follows-links")
}

#[cfg(unix)]
#[allow(unsafe_code)] // the FFI calls below, each with its SAFETY note
mod sys {
    use super::{planted_follows_links, Beneath, Found, Kind, Refusal, Stat, Write, Wrote};
    use std::ffi::{CStr, CString, OsStr, OsString};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    /// An open folder.
    struct Dir(OwnedFd);

    impl Dir {
        fn fd(&self) -> RawFd {
            self.0.as_raw_fd()
        }
    }

    fn last_error() -> io::Error {
        io::Error::last_os_error()
    }

    fn cstr(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path name holds a NUL"))
    }

    fn errno(e: &io::Error) -> i32 {
        e.raw_os_error().unwrap_or(0)
    }

    /// `openat(dir, name, flags | O_CLOEXEC, mode)`.
    fn openat(
        dir: RawFd,
        name: &CStr,
        flags: libc::c_int,
        mode: libc::c_uint,
    ) -> io::Result<OwnedFd> {
        // SAFETY: `name` is NUL-terminated and outlives the call; `dir` is an open folder this
        // module holds for the call; the mode is passed as the variadic `unsigned int` openat
        // reads only with O_CREAT.
        let fd = unsafe { libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC, mode) };
        if fd < 0 {
            return Err(last_error());
        }
        // SAFETY: `fd` was just returned by openat: open, and owned by nothing else.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// `fstatat(dir, name, AT_SYMLINK_NOFOLLOW)`.
    fn fstatat(dir: RawFd, name: &CStr) -> io::Result<Stat> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `name` is NUL-terminated; `st` is a writable `struct stat` the call fills.
        let r = unsafe {
            libc::fstatat(
                dir,
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if r != 0 {
            return Err(last_error());
        }
        // SAFETY: fstatat returned 0, so it filled `st`.
        Ok(stat_of(&unsafe { st.assume_init() }))
    }

    /// `fstat(fd)`.
    fn fstat(fd: RawFd) -> io::Result<Stat> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `fd` is open; `st` is a writable `struct stat` the call fills.
        let r = unsafe { libc::fstat(fd, st.as_mut_ptr()) };
        if r != 0 {
            return Err(last_error());
        }
        // SAFETY: fstat returned 0, so it filled `st`.
        Ok(stat_of(&unsafe { st.assume_init() }))
    }

    // the stat fields' types differ by platform (dev_t is i32 on macOS, u64 on Linux, …)
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    fn stat_of(st: &libc::stat) -> Stat {
        let kind = match st.st_mode & libc::S_IFMT {
            libc::S_IFREG => Kind::File,
            libc::S_IFDIR => Kind::Dir,
            libc::S_IFLNK => Kind::Link,
            _ => Kind::Other,
        };
        let (secs, nsecs) = (st.st_mtime as i64, st.st_mtime_nsec as i64);
        let mtime_ns =
            (secs >= 0 && nsecs >= 0).then(|| secs as u128 * 1_000_000_000 + nsecs as u128);
        Stat {
            kind,
            len: st.st_size as u64,
            mtime_ns,
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
            nlink: st.st_nlink as u64,
            mode: (st.st_mode as u32) & 0o7777,
        }
    }

    fn renameat(dir: RawFd, from: &CStr, to: &CStr) -> io::Result<()> {
        // SAFETY: both names are NUL-terminated; `dir` is an open folder.
        if unsafe { libc::renameat(dir, from.as_ptr(), dir, to.as_ptr()) } != 0 {
            return Err(last_error());
        }
        Ok(())
    }

    fn unlinkat(dir: RawFd, name: &CStr) -> io::Result<()> {
        // SAFETY: `name` is NUL-terminated; `dir` is an open folder.
        if unsafe { libc::unlinkat(dir, name.as_ptr(), 0) } != 0 {
            return Err(last_error());
        }
        Ok(())
    }

    fn mkdirat(dir: RawFd, name: &CStr) -> io::Result<()> {
        // SAFETY: `name` is NUL-terminated; `dir` is an open folder.
        if unsafe { libc::mkdirat(dir, name.as_ptr(), 0o777) } != 0 {
            return Err(last_error());
        }
        Ok(())
    }

    /// The names in the folder `dir` (not `.` and `..`), through a duplicate of its handle. A
    /// listing error ends the listing.
    fn list(dir: &Dir) -> io::Result<Vec<OsString>> {
        let fd = dir.0.try_clone()?.into_raw_fd();
        // SAFETY: `fd` is an open folder handle we own; fdopendir takes it over on success.
        let d = unsafe { libc::fdopendir(fd) };
        if d.is_null() {
            let e = last_error();
            // SAFETY: fdopendir failed, so `fd` is still ours to close.
            drop(unsafe { OwnedFd::from_raw_fd(fd) });
            return Err(e);
        }
        let mut names = Vec::new();
        loop {
            // SAFETY: `d` is the open stream fdopendir returned, used on this thread only.
            let e = unsafe { libc::readdir(d) };
            if e.is_null() {
                break;
            }
            // SAFETY: readdir returned an entry whose `d_name` is NUL-terminated and valid
            // until the next readdir or closedir on `d`; it is copied out at once.
            let name = unsafe { CStr::from_ptr((*e).d_name.as_ptr()) }.to_bytes();
            if name != b"." && name != b".." {
                names.push(OsString::from_vec(name.to_vec()));
            }
        }
        // SAFETY: `d` is open and closed once (closing `fd` with it).
        unsafe { libc::closedir(d) };
        Ok(names)
    }

    fn open_root(root: &std::path::Path) -> io::Result<Dir> {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(root)?;
        Ok(Dir(OwnedFd::from(f)))
    }

    /// Why opening `name` in `dir` with O_NOFOLLOW failed, as a refusal where it is one.
    fn refusal(dir: RawFd, name: &CStr, e: io::Error) -> io::Result<Refusal> {
        #[cfg(test)]
        super::hook::fire(super::hook::Step::Classify);
        // what the open's own error says; the errors a swap or a link can cause are each a
        // refusal, whatever is there by the time it is looked at (the look below only
        // sharpens it), so a race never surfaces as a raw error
        let said = match errno(&e) {
            // gone, or a folder on the way gone (a swap's rename)
            libc::ENOENT => return Ok(Refusal::Missing),
            // O_NOFOLLOW met a link (EMLINK on the BSDs), or a link loop
            libc::ELOOP | libc::EMLINK => return Ok(Refusal::Link),
            // not a folder when opened as one: a file, or (O_DIRECTORY | O_NOFOLLOW on Linux)
            // a link; what the look finds may have been swapped back since
            libc::ENOTDIR => Refusal::NotFile,
            // a socket, a device or a folder put in a file's place since the look
            libc::ENXIO | libc::ENODEV | libc::EOPNOTSUPP | libc::EISDIR => Refusal::NotFile,
            // anything else is the disk's or the host's (a permission, a lost device, out of
            // handles): no swap or link causes it
            _ => return Err(e),
        };
        Ok(match fstatat(dir, name) {
            Ok(s) if s.kind == Kind::Link => Refusal::Link,
            Err(e2) if errno(&e2) == libc::ENOENT => Refusal::Missing,
            _ => said,
        })
    }

    /// After a write's rename or a removal's unlink failed: what is at the file's place now,
    /// when that is why (a link, a folder, nothing); `None` when a regular file is still there
    /// (the failure is the disk's, not a swap's).
    fn changed_since(dir: &Dir, name: &CStr) -> Option<Refusal> {
        match fstatat(dir.fd(), name) {
            Ok(s) if s.kind == Kind::Link => Some(Refusal::Link),
            Ok(s) if s.kind != Kind::File => Some(Refusal::NotFile),
            Ok(_) => None,
            Err(e) if errno(&e) == libc::ENOENT => Some(Refusal::Missing),
            Err(e) if errno(&e) == libc::ENOTDIR => Some(Refusal::NotFile),
            Err(_) => None,
        }
    }

    /// The folder `names` below `root`, each component opened from its parent's handle with
    /// O_NOFOLLOW.
    fn walk(root: Dir, names: &[OsString]) -> io::Result<Found<Dir>> {
        let mut cur = root;
        for n in names {
            let c = cstr(n)?;
            match openat(
                cur.fd(),
                &c,
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
                0,
            ) {
                Ok(fd) => cur = Dir(fd),
                Err(e) => return refusal(cur.fd(), &c, e).map(Err),
            }
        }
        Ok(Ok(cur))
    }

    /// `names` joined by `/`, as one relative path.
    fn joined(names: &[OsString]) -> io::Result<CString> {
        let mut b = Vec::new();
        for (i, n) in names.iter().enumerate() {
            if i > 0 {
                b.push(b'/');
            }
            b.extend_from_slice(n.as_bytes());
        }
        CString::new(b)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path name holds a NUL"))
    }

    /// The plant: the folders resolved by a plain openat, links followed.
    fn following(root: Dir, names: &[OsString]) -> io::Result<Found<Dir>> {
        match openat(
            root.fd(),
            &joined(names)?,
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        ) {
            Ok(fd) => Ok(Ok(Dir(fd))),
            Err(e) if errno(&e) == libc::ENOENT => Ok(Err(Refusal::Missing)),
            Err(e) if errno(&e) == libc::ENOTDIR => Ok(Err(Refusal::NotFile)),
            Err(e) => Err(e),
        }
    }

    #[cfg(target_os = "macos")]
    mod fast {
        use super::{errno, joined, openat, Dir, Found, Refusal};
        use std::ffi::OsString;
        use std::io;
        use std::sync::OnceLock;

        /// Whether the kernel has O_NOFOLLOW_ANY (Darwin 20, macOS 11, on): an older kernel
        /// would ignore the flag and follow.
        fn has_nofollow_any() -> bool {
            static HAS: OnceLock<bool> = OnceLock::new();
            *HAS.get_or_init(|| {
                let mut u = std::mem::MaybeUninit::<libc::utsname>::uninit();
                // SAFETY: `u` is a writable utsname the call fills.
                if unsafe { libc::uname(u.as_mut_ptr()) } != 0 {
                    return false;
                }
                // SAFETY: uname returned 0, so it filled `u`; `release` is NUL-terminated.
                let release =
                    unsafe { std::ffi::CStr::from_ptr(u.assume_init_ref().release.as_ptr()) };
                let major = release
                    .to_str()
                    .ok()
                    .and_then(|r| r.split('.').next())
                    .and_then(|m| m.parse::<u32>().ok());
                major.is_some_and(|m| m >= 20)
            })
        }

        /// The folder `names` below `root` by one openat with O_NOFOLLOW_ANY; `None` without it.
        pub(super) fn open_dirs(root: &Dir, names: &[OsString]) -> io::Result<Option<Found<Dir>>> {
            if !has_nofollow_any() {
                return Ok(None);
            }
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY;
            match openat(root.fd(), &joined(names)?, flags, 0) {
                Ok(fd) => Ok(Some(Ok(Dir(fd)))),
                Err(e) => match errno(&e) {
                    libc::ENOENT => Ok(Some(Err(Refusal::Missing))),
                    libc::ELOOP => Ok(Some(Err(Refusal::Link))),
                    libc::ENOTDIR => Ok(Some(Err(Refusal::NotFile))),
                    _ => Err(e),
                },
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    mod fast {
        use super::{Dir, Found};
        use std::ffi::OsString;
        use std::io;

        /// The walk only (Linux included: see the module doc).
        pub(super) fn open_dirs(_: &Dir, _: &[OsString]) -> io::Result<Option<Found<Dir>>> {
            Ok(None)
        }
    }

    /// The folder `names` below the root `root`, no link followed. Only the path to it is
    /// checked: what else the folders on the way hold (a host's own links among them) is none
    /// of its business.
    fn open_dirs(root: &std::path::Path, names: &[OsString]) -> io::Result<Found<Dir>> {
        let found = resolve_dirs(root, names)?;
        // the plant: the whole folder checked, a link anywhere in it refusing the call
        if let Ok(d) = &found {
            if crate::beta_plant::planted("beneath-refuses-folder-links") {
                for n in list(d)? {
                    if matches!(fstatat(d.fd(), &cstr(&n)?), Ok(s) if s.kind == Kind::Link) {
                        return Ok(Err(Refusal::Link));
                    }
                }
            }
        }
        Ok(found)
    }

    fn resolve_dirs(root: &std::path::Path, names: &[OsString]) -> io::Result<Found<Dir>> {
        let root = open_root(root)?;
        if names.is_empty() {
            return Ok(Ok(root));
        }
        if planted_follows_links() {
            return following(root, names);
        }
        #[cfg(test)]
        let forced = super::force_walk::on();
        #[cfg(not(test))]
        let forced = false;
        if !forced {
            if let Some(found) = fast::open_dirs(&root, names)? {
                #[cfg(test)]
                super::taken::note(true);
                return Ok(found);
            }
        }
        #[cfg(test)]
        super::taken::note(false);
        walk(root, names)
    }

    /// The folder holding `at`, and its last name; `None` for the root itself.
    fn parent_of(at: &Beneath) -> io::Result<Found<Option<(Dir, CString)>>> {
        let Some((last, above)) = at.names.split_last() else {
            return Ok(Ok(None));
        };
        let name = cstr(last)?;
        Ok(open_dirs(&at.root, above)?.map(|d| Some((d, name))))
    }

    /// The last component of `at` in `dir`, stat'ed without following.
    fn look(dir: &Dir, name: &CStr) -> io::Result<Found<Stat>> {
        match fstatat(dir.fd(), name) {
            Ok(s) => Ok(Ok(s)),
            Err(e) if errno(&e) == libc::ENOENT => Ok(Err(Refusal::Missing)),
            Err(e) if errno(&e) == libc::ENOTDIR => Ok(Err(Refusal::NotFile)),
            Err(e) => Err(e),
        }
    }

    pub(super) fn stat(at: &Beneath) -> io::Result<Found<Stat>> {
        match parent_of(at)? {
            Err(r) => Ok(Err(r)),
            Ok(None) => Ok(Ok(fstat(open_root(&at.root)?.fd())?)),
            Ok(Some((dir, name))) => look(&dir, &name),
        }
    }

    pub(super) fn open_file(at: &Beneath) -> io::Result<Found<(File, Stat)>> {
        let (dir, name) = match parent_of(at)? {
            Err(r) => return Ok(Err(r)),
            Ok(None) => return Ok(Err(Refusal::NotFile)),
            Ok(Some(x)) => x,
        };
        let follow = planted_follows_links();
        // look first: a link, a folder, a device or a pipe is never opened
        if !follow {
            match look(&dir, &name)? {
                Err(r) => return Ok(Err(r)),
                Ok(s) if s.kind == Kind::Link => return Ok(Err(Refusal::Link)),
                Ok(s) if s.kind != Kind::File => return Ok(Err(Refusal::NotFile)),
                Ok(_) => {}
            }
        }
        let mut flags = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOCTTY;
        if !follow {
            flags |= libc::O_NOFOLLOW;
        }
        let fd = match openat(dir.fd(), &name, flags, 0) {
            Ok(fd) => fd,
            Err(e) => return refusal(dir.fd(), &name, e).map(Err),
        };
        let st = fstat(fd.as_raw_fd())?;
        if st.kind != Kind::File {
            return Ok(Err(Refusal::NotFile));
        }
        Ok(Ok((File::from(fd), st)))
    }

    /// The names `a` and `b` in `dir` exchanged in one step, where the platform and the file
    /// system can: Linux `renameat2(RENAME_EXCHANGE)` (by its system call number, so no glibc
    /// version is needed), macOS `renameatx_np(RENAME_SWAP)`. `Ok(true)`: exchanged;
    /// `Ok(false)`: no exchange here (no such call, or the file system or a call filter refuses
    /// it: EINVAL, ENOTSUP, EOPNOTSUPP, ENOSYS); else the call's error (ENOENT: one of the two
    /// isn't there).
    fn exchange(dir: RawFd, a: &CStr, b: &CStr) -> io::Result<bool> {
        let Some(r) = exchange_call(dir, a, b) else {
            return Ok(false);
        };
        if r == 0 {
            return Ok(true);
        }
        let e = last_error();
        let no_swap = [libc::EINVAL, libc::ENOSYS, libc::ENOTSUP, libc::EOPNOTSUPP];
        if no_swap.contains(&errno(&e)) {
            return Ok(false);
        }
        Err(e)
    }

    #[cfg(target_os = "linux")]
    fn exchange_call(dir: RawFd, a: &CStr, b: &CStr) -> Option<libc::c_long> {
        const RENAME_EXCHANGE: libc::c_uint = 2;
        // SAFETY: both names are NUL-terminated and outlive the call; `dir` is an open folder;
        // renameat2 takes (int, const char *, int, const char *, unsigned int).
        Some(unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                dir,
                a.as_ptr(),
                dir,
                b.as_ptr(),
                RENAME_EXCHANGE,
            )
        })
    }

    #[cfg(target_os = "macos")]
    fn exchange_call(dir: RawFd, a: &CStr, b: &CStr) -> Option<libc::c_long> {
        let (a, b) = (a.as_ptr(), b.as_ptr());
        // SAFETY: both names are NUL-terminated and outlive the call; `dir` is an open folder.
        let r = unsafe { libc::renameatx_np(dir, a, dir, b, libc::RENAME_SWAP) };
        Some(libc::c_long::from(r))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn exchange_call(_: RawFd, _: &CStr, _: &CStr) -> Option<libc::c_long> {
        None
    }

    /// The temp file `tmp` renamed over `name` (made when nothing is there): `None` when it is
    /// in place, else the refusal a change at the file's place explains (the temp file
    /// removed).
    fn rename_over(dir: &Dir, tmp: &CStr, name: &CStr) -> io::Result<Option<Found<Wrote>>> {
        if let Err(e) = renameat(dir.fd(), tmp, name) {
            let _ = unlinkat(dir.fd(), tmp);
            // a folder (EISDIR, ENOTEMPTY, EEXIST) or anything else put at the file's place
            // since the look: the typed refusal; a regular file still there: the disk's error
            return match changed_since(dir, name) {
                Some(r) => Ok(Some(Err(r))),
                None => Err(e),
            };
        }
        Ok(None)
    }

    /// A write-back's rename: the temp file `tmp` (its stat `new`) takes the place of `name`,
    /// which must still be the file `old` the write looked at. Swapped in one step where the
    /// file system can, then the file swapped out checked; else looked at again just before a
    /// plain rename (the gap left: between that look and the rename). `None` when the new file
    /// is in place; else what the write found (the temp file removed, the file at the place as
    /// it was). `may_create`: the plant `writeback-creates-missing` (a missing file made).
    fn swap_in(
        dir: &Dir,
        tmp: &CStr,
        name: &CStr,
        old: &Stat,
        new: &Stat,
        may_create: bool,
    ) -> io::Result<Option<Found<Wrote>>> {
        #[cfg(test)]
        let swap = !super::force_recheck::on();
        #[cfg(not(test))]
        let swap = true;
        let exchanged = if swap {
            exchange(dir.fd(), tmp, name)
        } else {
            Ok(false)
        };
        match exchanged {
            Ok(true) => {
                #[cfg(test)]
                super::swapped::note(true);
                // `tmp` names what was at the file's place: the file looked at, or another
                let found = match fstatat(dir.fd(), tmp) {
                    Ok(s) if s.kind == Kind::File => {
                        if super::same_file(&s, (old.dev, old.ino)) {
                            let _ = unlinkat(dir.fd(), tmp);
                            return Ok(None);
                        }
                        Ok(Wrote::Replaced)
                    }
                    Ok(s) if s.kind == Kind::Link => Err(Refusal::Link),
                    Ok(_) => Err(Refusal::NotFile),
                    // gone from under the temp name the moment it was swapped out: what it was
                    // can't be told, and the new file is in place
                    Err(e) => return Err(e),
                };
                put_back(dir, tmp, name, new, found)
            }
            Ok(false) => {
                #[cfg(test)]
                super::swapped::note(false);
                // no swap here: looked at again just before the rename (the gap left)
                let gave_up = match look(dir, name)? {
                    Err(Refusal::Missing) if may_create => None,
                    Err(r) => Some(Err(r)),
                    Ok(s) if s.kind == Kind::Link => Some(Err(Refusal::Link)),
                    Ok(s) if s.kind != Kind::File => Some(Err(Refusal::NotFile)),
                    Ok(s) if !super::same_file(&s, (old.dev, old.ino)) => Some(Ok(Wrote::Replaced)),
                    Ok(_) => None,
                };
                if let Some(out) = gave_up {
                    let _ = unlinkat(dir.fd(), tmp);
                    return Ok(Some(out));
                }
                rename_over(dir, tmp, name)
            }
            Err(e) => {
                #[cfg(test)]
                super::swapped::note(true);
                match changed_since(dir, name) {
                    // the file is gone (ENOENT): a write-back never makes it (the plant does)
                    Some(Refusal::Missing) if may_create => rename_over(dir, tmp, name),
                    // gone, or a link or a folder there now: the typed refusal
                    Some(r) => {
                        let _ = unlinkat(dir.fd(), tmp);
                        Ok(Some(Err(r)))
                    }
                    // a regular file still there: the disk's error
                    None => {
                        let _ = unlinkat(dir.fd(), tmp);
                        Err(e)
                    }
                }
            }
        }
    }

    /// After a swap took a file that isn't the one the write looked at: put it back (swapped
    /// again), remove the new file (now at `tmp`, `new` its stat; only when it is still that
    /// file), and answer `found`. When it can't go back, it is renamed from the temp name to one
    /// no cleanup removes (`.tmp` becomes `.kept`), and the error says where it is: never
    /// removed.
    fn put_back(
        dir: &Dir,
        tmp: &CStr,
        name: &CStr,
        new: &Stat,
        found: Found<Wrote>,
    ) -> io::Result<Option<Found<Wrote>>> {
        match exchange(dir.fd(), tmp, name) {
            Ok(true) => {
                let left = fstatat(dir.fd(), tmp);
                if left.is_ok_and(|s| (s.dev, s.ino) == (new.dev, new.ino)) {
                    let _ = unlinkat(dir.fd(), tmp);
                }
                Ok(Some(found))
            }
            _ => {
                let mut kept = tmp.to_bytes().to_vec();
                if kept.ends_with(b".tmp") {
                    kept.truncate(kept.len() - 4);
                }
                kept.extend_from_slice(b".kept");
                let kept = cstr(OsStr::from_bytes(&kept))?;
                let at = match renameat(dir.fd(), tmp, &kept) {
                    Ok(()) => kept,
                    Err(_) => tmp.to_owned(),
                };
                Err(io::Error::other(format!(
                    "another file was put at the file's place during a write-back and could not \
                     be put back: it is kept beside it as {}",
                    at.to_string_lossy()
                )))
            }
        }
    }

    pub(super) fn write_atomic(
        at: &Beneath,
        how: Write,
        temp: &dyn Fn(u64) -> OsString,
        fill: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<Found<Wrote>> {
        let (dir, name) = match parent_of(at)? {
            Err(r) => return Ok(Err(r)),
            Ok(None) => return Ok(Err(Refusal::NotFile)),
            Ok(Some(x)) => x,
        };
        let replace = matches!(how, Write::Replace { .. });
        // a write-back never makes the file (the plant lets it)
        let may_create = !replace || super::planted_creates_missing();
        // the old file (its permissions, and for a write-back the file it must replace); a link
        // there is never written through, a folder never replaced
        let old = match look(&dir, &name)? {
            Err(Refusal::Missing) if may_create => None,
            Err(r) => return Ok(Err(r)),
            Ok(s) if s.kind == Kind::Link => return Ok(Err(Refusal::Link)),
            Ok(s) if s.kind != Kind::File => return Ok(Err(Refusal::NotFile)),
            Ok(s) => Some(s),
        };
        // a write-back: still the file its caller looked at, or another file took its place
        if let (Write::Replace { seen: Some(id) }, Some(s)) = (how, &old) {
            if !super::same_file(s, id) {
                return Ok(Ok(Wrote::Replaced));
            }
        }
        let mode = old.map(|s| s.mode);
        let mut n = 0u64;
        let (tmp, mut f) = loop {
            let tmp = cstr(&temp(n))?;
            n += 1;
            let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW;
            match openat(dir.fd(), &tmp, flags, 0o666) {
                Ok(fd) => break (tmp, File::from(fd)),
                Err(e) if errno(&e) == libc::EEXIST => continue,
                Err(e) => return Err(e),
            }
        };
        let filled = (|| {
            fill(&mut f)?;
            if let Some(m) = mode {
                f.set_permissions(std::fs::Permissions::from_mode(m))?;
            }
            f.sync_all()?;
            fstat(f.as_raw_fd())
        })();
        drop(f);
        let st = match filled {
            Ok(st) => st,
            Err(e) => {
                let _ = unlinkat(dir.fd(), &tmp);
                return Err(e);
            }
        };
        #[cfg(test)]
        super::hook::fire(super::hook::Step::Rename);
        let gave_up = match old {
            Some(old) if replace => swap_in(&dir, &tmp, &name, &old, &st, may_create)?,
            _ => rename_over(&dir, &tmp, &name)?,
        };
        if let Some(out) = gave_up {
            return Ok(out);
        }
        let dir_sync = File::from(dir.0).sync_all().err();
        Ok(Ok(Wrote::Landed(st, dir_sync)))
    }

    pub(super) fn remove_file(at: &Beneath, same: Option<&Stat>) -> io::Result<Found<bool>> {
        let (dir, name) = match parent_of(at)? {
            Err(Refusal::Missing) => return Ok(Ok(false)),
            Err(r) => return Ok(Err(r)),
            Ok(None) => return Ok(Err(Refusal::NotFile)),
            Ok(Some(x)) => x,
        };
        match look(&dir, &name)? {
            Err(Refusal::Missing) => Ok(Ok(false)),
            Err(r) => Ok(Err(r)),
            Ok(s) if s.kind == Kind::Link => Ok(Err(Refusal::Link)),
            Ok(s) if s.kind != Kind::File => Ok(Err(Refusal::NotFile)),
            Ok(s) if same.is_some_and(|w| *w != s) => Ok(Ok(false)),
            Ok(_) => {
                #[cfg(test)]
                super::hook::fire(super::hook::Step::Unlink);
                match unlinkat(dir.fd(), &name) {
                    Ok(()) => Ok(Ok(true)),
                    // a folder put at its place since the look (EISDIR; EPERM on macOS), a
                    // link, or nothing: the typed answer; a regular file still there: the
                    // disk's error
                    Err(e) => match changed_since(&dir, &name) {
                        Some(Refusal::Missing) => Ok(Ok(false)),
                        Some(r) => Ok(Err(r)),
                        None => Err(e),
                    },
                }
            }
        }
    }

    pub(super) fn remove_matching(
        at: &Beneath,
        pick: &dyn Fn(&OsStr) -> bool,
    ) -> io::Result<Found<u64>> {
        let dir = match open_dirs(&at.root, &at.names)? {
            Err(r) => return Ok(Err(r)),
            Ok(d) => d,
        };
        let mut removed = 0;
        for n in list(&dir)? {
            if !pick(&n) {
                continue;
            }
            let Ok(c) = cstr(&n) else { continue };
            if matches!(look(&dir, &c), Ok(Ok(s)) if s.kind == Kind::File)
                && unlinkat(dir.fd(), &c).is_ok()
            {
                removed += 1;
            }
        }
        Ok(Ok(removed))
    }

    pub(super) fn create_dirs(at: &Beneath) -> io::Result<Found<()>> {
        let mut cur = open_root(&at.root)?;
        for n in &at.names {
            let c = cstr(n)?;
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW;
            let fd = match openat(cur.fd(), &c, flags, 0) {
                Ok(fd) => fd,
                Err(e) if errno(&e) == libc::ENOENT => {
                    match mkdirat(cur.fd(), &c) {
                        Ok(()) => {}
                        Err(e) if errno(&e) == libc::EEXIST => {}
                        Err(e) if errno(&e) == libc::ENOENT => return Ok(Err(Refusal::Missing)),
                        Err(e) => return Err(e),
                    }
                    match openat(cur.fd(), &c, flags, 0) {
                        Ok(fd) => fd,
                        Err(e) => return refusal(cur.fd(), &c, e).map(Err),
                    }
                }
                Err(e) => return refusal(cur.fd(), &c, e).map(Err),
            };
            cur = Dir(fd);
        }
        Ok(Ok(()))
    }
}

#[cfg(windows)]
mod sys {
    use super::{planted_follows_links, Beneath, Found, Kind, Refusal, Stat, Write, Wrote};
    use std::ffi::{OsStr, OsString};
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_SHARE_DELETE: u32 = 0x4;
    /// ERROR_DIRECTORY: the name isn't a folder.
    const ERROR_DIRECTORY: i32 = 267;

    fn kind(m: &Metadata) -> Kind {
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            Kind::Link
        } else if m.is_dir() {
            Kind::Dir
        } else if m.is_file() {
            Kind::File
        } else {
            Kind::Other
        }
    }

    fn stat_of(m: &Metadata) -> Stat {
        Stat {
            kind: kind(m),
            len: m.len(),
            mtime_ns: m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos()),
            dev: 0,
            ino: 0,
            nlink: 1,
            mode: m.file_attributes(),
        }
    }

    /// The folders from the root down to `names`' last, each held open without delete
    /// sharing (none can be renamed, removed or replaced while held), and that folder's path.
    struct Held {
        _held: Vec<File>,
        path: PathBuf,
    }

    /// A folder opened to be held: its link itself if it is one (never followed).
    fn open_dir(p: &Path, follow: bool) -> io::Result<File> {
        let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
        if !follow {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(flags)
            .open(p)
    }

    fn not_found(e: &io::Error) -> bool {
        e.kind() == io::ErrorKind::NotFound
    }

    /// ERROR_DELETE_PENDING: the name is being removed (a swap's rename or delete in progress).
    const ERROR_DELETE_PENDING: i32 = 303;
    /// ERROR_STOPPED_ON_SYMLINK, ERROR_CANT_ACCESS_FILE, ERROR_CANT_RESOLVE_FILENAME: a reparse
    /// point met where the call doesn't take one.
    const LINK_ERRORS: [i32; 3] = [681, 1920, 1921];

    /// The refusal an open's own error means, for the errors a swap or a link can cause: a
    /// name gone or going (ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DELETE_PENDING), a
    /// file where a folder was wanted (ERROR_DIRECTORY), a reparse point (the three above).
    /// `None` for the rest (a permission, a sharing violation, the disk's).
    fn said(e: &io::Error) -> Option<Refusal> {
        if not_found(e) || e.raw_os_error() == Some(ERROR_DELETE_PENDING) {
            return Some(Refusal::Missing);
        }
        match e.raw_os_error() {
            Some(ERROR_DIRECTORY) => Some(Refusal::NotFile),
            Some(c) if LINK_ERRORS.contains(&c) => Some(Refusal::Link),
            _ => None,
        }
    }

    /// After a call on `p` failed with `e`: the refusal it means, or, for an error that names
    /// no cause (ERROR_ACCESS_DENIED, which a name pending deletion also gives), what is at `p`
    /// now when that explains it (gone, a link, not a regular file); else the raw error.
    fn typed(p: &Path, e: io::Error, want: Kind) -> io::Result<Refusal> {
        if let Some(r) = said(&e) {
            return Ok(r);
        }
        match look(p) {
            Ok(Err(r)) => Ok(r),
            Ok(Ok(s)) if s.kind == Kind::Link => Ok(Refusal::Link),
            Ok(Ok(s)) if s.kind != want => Ok(Refusal::NotFile),
            _ => Err(e),
        }
    }

    fn hold(root: &Path, names: &[OsString]) -> io::Result<Found<Held>> {
        // the root is the host's: resolved, then held
        let mut held = vec![open_dir(root, true)?];
        let follow = planted_follows_links();
        let mut path = root.to_owned();
        for n in names {
            path.push(n);
            let h = match open_dir(&path, follow) {
                Ok(h) => h,
                Err(e) => return typed(&path, e, Kind::Dir).map(Err),
            };
            match kind(&h.metadata()?) {
                Kind::Dir => held.push(h),
                Kind::Link if !follow => return Ok(Err(Refusal::Link)),
                Kind::Link => held.push(h),
                _ => return Ok(Err(Refusal::NotFile)),
            }
        }
        Ok(Ok(Held { _held: held, path }))
    }

    /// The folder holding `at` (held) and the last component's path; `None` for the root.
    fn parent_of(at: &Beneath) -> io::Result<Found<Option<(Held, PathBuf)>>> {
        let Some((last, above)) = at.names.split_last() else {
            return Ok(Ok(None));
        };
        Ok(hold(&at.root, above)?.map(|h| {
            let p = h.path.join(last);
            Some((h, p))
        }))
    }

    /// The component at `p` (its folder held), stat'ed without following.
    fn look(p: &Path) -> io::Result<Found<Stat>> {
        let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
        if !planted_follows_links() {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        let opened = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(flags)
            .open(p);
        match opened {
            Ok(f) => Ok(Ok(stat_of(&f.metadata()?))),
            Err(e) => match said(&e) {
                Some(r) => Ok(Err(r)),
                None => Err(e),
            },
        }
    }

    pub(super) fn stat(at: &Beneath) -> io::Result<Found<Stat>> {
        match parent_of(at)? {
            Err(r) => Ok(Err(r)),
            Ok(None) => look(&at.root),
            Ok(Some((_held, p))) => look(&p),
        }
    }

    pub(super) fn open_file(at: &Beneath) -> io::Result<Found<(File, Stat)>> {
        let (_held, p) = match parent_of(at)? {
            Err(r) => return Ok(Err(r)),
            Ok(None) => return Ok(Err(Refusal::NotFile)),
            Ok(Some(x)) => x,
        };
        match look(&p)? {
            Err(r) => return Ok(Err(r)),
            Ok(s) if s.kind == Kind::Link => return Ok(Err(Refusal::Link)),
            Ok(s) if s.kind != Kind::File => return Ok(Err(Refusal::NotFile)),
            Ok(_) => {}
        }
        let mut flags = 0;
        if !planted_follows_links() {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        let f = match OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(flags)
            .open(&p)
        {
            Ok(f) => f,
            Err(e) => return typed(&p, e, Kind::File).map(Err),
        };
        let st = stat_of(&f.metadata()?);
        match st.kind {
            Kind::File => Ok(Ok((f, st))),
            Kind::Link => Ok(Err(Refusal::Link)),
            _ => Ok(Err(Refusal::NotFile)),
        }
    }

    /// The two Win32 calls a write-back needs that std doesn't wrap, from kernel32 (which every
    /// Windows build links already): a file's volume and file id, and the replace that fails
    /// when the file to replace isn't there.
    #[allow(unsafe_code)] // the FFI calls below, each with its SAFETY note
    mod ffi {
        use std::ffi::c_void;
        use std::fs::File;
        use std::io;
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::AsRawHandle;
        use std::path::Path;

        /// FILETIME.
        #[repr(C)]
        #[allow(dead_code)] // filled by the call
        struct FileTime {
            low: u32,
            high: u32,
        }

        /// BY_HANDLE_FILE_INFORMATION.
        #[repr(C)]
        #[allow(dead_code)] // filled by the call; the volume and the index are read
        struct ByHandleFileInformation {
            attributes: u32,
            creation: FileTime,
            last_access: FileTime,
            last_write: FileTime,
            volume_serial: u32,
            size_high: u32,
            size_low: u32,
            links: u32,
            index_high: u32,
            index_low: u32,
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn GetFileInformationByHandle(
                file: *mut c_void,
                info: *mut ByHandleFileInformation,
            ) -> i32;
            fn ReplaceFileW(
                replaced: *const u16,
                replacement: *const u16,
                backup: *const u16,
                flags: u32,
                exclude: *mut c_void,
                reserved: *mut c_void,
            ) -> i32;
        }

        /// REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS: the old file's
        /// attributes and security are carried over where they can be, and a failure to carry
        /// them never fails the write (a plain rename carried none).
        const REPLACE_FLAGS: u32 = 0x2 | 0x4;

        /// The volume serial number and file index of the open file `f`: the same file,
        /// whatever name it has now.
        pub(super) fn id(f: &File) -> io::Result<(u32, u64)> {
            let mut info = std::mem::MaybeUninit::<ByHandleFileInformation>::uninit();
            let (h, out) = (f.as_raw_handle(), info.as_mut_ptr());
            // SAFETY: the handle is open for the call (borrowed from `f`); `info` is a writable
            // BY_HANDLE_FILE_INFORMATION the call fills.
            let ok = unsafe { GetFileInformationByHandle(h, out) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the call returned nonzero, so it filled `info`.
            let info = unsafe { info.assume_init() };
            let index = (u64::from(info.index_high) << 32) | u64::from(info.index_low);
            Ok((info.volume_serial, index))
        }

        fn wide(p: &Path) -> Vec<u16> {
            p.as_os_str().encode_wide().chain(Some(0)).collect()
        }

        /// `ReplaceFileW`: `replacement` takes the place of `replaced`, which is kept as
        /// `backup` when one is given (else removed). Fails when `replaced` isn't there.
        pub(super) fn replace(
            replaced: &Path,
            replacement: &Path,
            backup: Option<&Path>,
        ) -> io::Result<()> {
            let (a, b) = (wide(replaced), wide(replacement));
            let c = backup.map(wide);
            let (pa, pb) = (a.as_ptr(), b.as_ptr());
            let pc = c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            let none = std::ptr::null_mut();
            // SAFETY: the names are NUL-terminated wide strings that outlive the call (`pc` null
            // or `c`'s); both reserved pointers are null, as the call requires.
            let ok = unsafe { ReplaceFileW(pa, pb, pc, REPLACE_FLAGS, none, none) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    /// ERROR_UNABLE_TO_MOVE_REPLACEMENT_2: `ReplaceFileW` moved the old file to the backup
    /// name, and the new one couldn't take its place.
    const ERROR_UNABLE_TO_MOVE_REPLACEMENT_2: i32 = 1177;
    /// ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_INVALID_PARAMETER: the file system
    /// can't replace this way.
    const NO_REPLACE: [i32; 3] = [1, 50, 87];

    /// [`look`], with the file's volume and file id when it is a regular file.
    fn look_id(p: &Path) -> io::Result<Found<(Stat, Option<(u32, u64)>)>> {
        let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
        if !planted_follows_links() {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        let opened = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(flags)
            .open(p);
        match opened {
            Ok(f) => {
                let s = stat_of(&f.metadata()?);
                let id = match s.kind {
                    Kind::File => Some(ffi::id(&f)?),
                    _ => None,
                };
                Ok(Ok((s, id)))
            }
            Err(e) => match said(&e) {
                Some(r) => Ok(Err(r)),
                None => Err(e),
            },
        }
    }

    /// Whether the volume and file ids name one file (the plant `writeback-skips-identity`:
    /// always).
    fn same_id(a: (u32, u64), b: (u32, u64)) -> bool {
        crate::beta_plant::planted("writeback-skips-identity") || a == b
    }

    /// Whether the folder at `held.path` is still the folder held open (`ReplaceFileW` takes
    /// paths, so the folder it acts in is checked by its id around the call).
    fn still_held(held: &Held) -> io::Result<bool> {
        let Some(h) = held._held.last() else {
            return Ok(false);
        };
        let now = match open_dir(&held.path, false) {
            Ok(d) => d,
            Err(_) => return Ok(false),
        };
        Ok(ffi::id(h)? == ffi::id(&now)?)
    }

    /// After a call on the file's place `p` failed: what is there now, when that is why (a
    /// link, not a regular file, nothing); `None` when a regular file is still there (the
    /// failure is the disk's, not a swap's).
    fn changed_since(p: &Path) -> io::Result<Option<Refusal>> {
        Ok(match look(p)? {
            Err(r) => Some(r),
            Ok(s) if s.kind == Kind::Link => Some(Refusal::Link),
            Ok(s) if s.kind != Kind::File => Some(Refusal::NotFile),
            Ok(_) => None,
        })
    }

    /// The temp file `tmp` renamed over `p` (made when nothing is there): `None` when it is in
    /// place, else the refusal a change at the file's place explains (the temp file removed).
    fn rename_over(tmp: &Path, p: &Path) -> io::Result<Option<Found<Wrote>>> {
        if let Err(e) = std::fs::rename(tmp, p) {
            let _ = std::fs::remove_file(tmp);
            // a folder or a link put at the file's place since the look: the typed refusal
            return typed(p, e, Kind::File).map(|r| Some(Err(r)));
        }
        Ok(None)
    }

    /// A write-back's rename: the temp file `tmp` takes the place of `p`, which must still be
    /// the file `old` (its volume and file id) the write looked at. `ReplaceFileW`, the old file
    /// kept under a free temp name and checked; else (a file system that can't replace this
    /// way) looked at again just before a plain rename (the gap left: between that look and the
    /// rename). `None` when the new file is in place; else what the write found (the temp file
    /// removed, the file at the place as it was). `may_create`: the plant
    /// `writeback-creates-missing`.
    fn swap_in(
        held: &Held,
        p: &Path,
        tmp: &Path,
        old: (u32, u64),
        temp: &dyn Fn(u64) -> OsString,
        may_create: bool,
    ) -> io::Result<Option<Found<Wrote>>> {
        #[cfg(test)]
        let swap = !super::force_recheck::on();
        #[cfg(not(test))]
        let swap = true;
        if !still_held(held)? {
            let _ = std::fs::remove_file(tmp);
            return Ok(Some(Err(Refusal::NotFile)));
        }
        let mut n = 0u64;
        let bak = loop {
            let b = held.path.join(temp(n));
            n += 1;
            if let Err(Refusal::Missing) = look(&b)? {
                break b;
            }
        };
        let replaced = if swap {
            ffi::replace(p, tmp, Some(&bak))
        } else {
            Err(io::Error::from_raw_os_error(NO_REPLACE[1]))
        };
        match replaced {
            Ok(()) => {
                if !still_held(held)? {
                    return Err(io::Error::other(
                        "the file's folder changed during a write-back's replace",
                    ));
                }
                // `bak` is what was at the file's place: the file looked at, or another
                let found = match look_id(&bak)? {
                    Ok((s, Some(id))) if s.kind == Kind::File => {
                        if same_id(id, old) {
                            let _ = std::fs::remove_file(&bak);
                            return Ok(None);
                        }
                        Ok(Wrote::Replaced)
                    }
                    Ok((s, _)) if s.kind == Kind::Link => Err(Refusal::Link),
                    Ok(_) => Err(Refusal::NotFile),
                    // gone from under its backup name the moment it was replaced: what it was
                    // can't be told, and the new file is in place
                    Err(r) => return Err(io::Error::other(r.describe())),
                };
                put_back(p, &bak, found)
            }
            Err(e) if e.raw_os_error() == Some(ERROR_UNABLE_TO_MOVE_REPLACEMENT_2) => {
                // the old file is at `bak` and the new one couldn't take its place: back it goes
                let _ = std::fs::remove_file(tmp);
                match std::fs::rename(&bak, p) {
                    Ok(()) => Err(e),
                    Err(_) => Err(keep(&bak)),
                }
            }
            Err(e) if e.raw_os_error().is_some_and(|c| NO_REPLACE.contains(&c)) => {
                // no replace here: looked at again just before the rename (the gap left)
                let gave_up = match look_id(p)? {
                    Err(Refusal::Missing) if may_create => None,
                    Err(r) => Some(Err(r)),
                    Ok((s, _)) if s.kind == Kind::Link => Some(Err(Refusal::Link)),
                    Ok((s, _)) if s.kind != Kind::File => Some(Err(Refusal::NotFile)),
                    Ok((_, id)) if !id.is_some_and(|id| same_id(id, old)) => {
                        Some(Ok(Wrote::Replaced))
                    }
                    Ok(_) => None,
                };
                if let Some(out) = gave_up {
                    let _ = std::fs::remove_file(tmp);
                    return Ok(Some(out));
                }
                rename_over(tmp, p)
            }
            Err(e) => match changed_since(p)? {
                // the file is gone: a write-back never makes it (the plant does)
                Some(Refusal::Missing) if may_create => rename_over(tmp, p),
                // gone, or a link or a folder there now: the typed refusal
                Some(r) => {
                    let _ = std::fs::remove_file(tmp);
                    Ok(Some(Err(r)))
                }
                // a regular file still there: the disk's error
                None => {
                    let _ = std::fs::remove_file(tmp);
                    Err(e)
                }
            },
        }
    }

    /// After a replace took a file that isn't the one the write looked at: put it back (the
    /// new file removed by the same call) and answer `found`. When it can't go back, it is
    /// renamed from its temp name to one no cleanup removes (`.tmp` becomes `.kept`), and the
    /// error says where it is: never removed.
    fn put_back(p: &Path, bak: &Path, found: Found<Wrote>) -> io::Result<Option<Found<Wrote>>> {
        if ffi::replace(p, bak, None).is_ok() {
            return Ok(Some(found));
        }
        Err(keep(bak))
    }

    /// The file at the temp name `bak` that couldn't go back to its place: renamed to a name no
    /// cleanup removes (`.tmp` becomes `.kept`), and the error that says where it is.
    fn keep(bak: &Path) -> io::Error {
        let mut kept = bak.as_os_str().to_owned();
        if let Some(s) = bak.to_str().and_then(|s| s.strip_suffix(".tmp")) {
            kept = OsString::from(s);
        }
        kept.push(".kept");
        let kept = PathBuf::from(kept);
        let at = match std::fs::rename(bak, &kept) {
            Ok(()) => kept,
            Err(_) => bak.to_owned(),
        };
        io::Error::other(format!(
            "another file was put at the file's place during a write-back and could not be put \
             back: it is kept beside it as {}",
            at.display()
        ))
    }

    pub(super) fn write_atomic(
        at: &Beneath,
        how: Write,
        temp: &dyn Fn(u64) -> OsString,
        fill: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<Found<Wrote>> {
        let (held, p) = match parent_of(at)? {
            Err(r) => return Ok(Err(r)),
            Ok(None) => return Ok(Err(Refusal::NotFile)),
            Ok(Some(x)) => x,
        };
        // a write-back never makes the file (the plant lets it); the device and inode a caller
        // passes are Unix's (`Stat` has none here): the write's own look is the file to replace
        let replace = matches!(how, Write::Replace { .. });
        let may_create = !replace || super::planted_creates_missing();
        let looked = if replace {
            look_id(&p)?
        } else {
            look(&p)?.map(|s| (s, None))
        };
        let (readonly, old) = match looked {
            Err(Refusal::Missing) if may_create => (None, None),
            Err(r) => return Ok(Err(r)),
            Ok((s, _)) if s.kind == Kind::Link => return Ok(Err(Refusal::Link)),
            Ok((s, _)) if s.kind != Kind::File => return Ok(Err(Refusal::NotFile)),
            Ok((s, id)) => (Some(s.mode & FILE_ATTRIBUTE_READONLY != 0), id),
        };
        let mut n = 0u64;
        let (tmp, mut f) = loop {
            let tmp = held.path.join(temp(n));
            n += 1;
            let made = OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&tmp);
            match made {
                Ok(f) => break (tmp, f),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let filled = (|| {
            fill(&mut f)?;
            if let Some(ro) = readonly {
                let mut perms = f.metadata()?.permissions();
                perms.set_readonly(ro);
                f.set_permissions(perms)?;
            }
            f.sync_all()?;
            Ok(stat_of(&f.metadata()?))
        })();
        drop(f);
        let st = match filled {
            Ok(st) => st,
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        };
        #[cfg(test)]
        super::hook::fire(super::hook::Step::Rename);
        let gave_up = match old {
            Some(old) if replace => swap_in(&held, &p, &tmp, old, temp, may_create)?,
            _ => rename_over(&tmp, &p)?,
        };
        if let Some(out) = gave_up {
            return Ok(out);
        }
        // a replace gives the new file the old one's attributes: its stat as it is now
        let st = match look(&p)? {
            Ok(s) if replace && s.kind == Kind::File => s,
            _ => st,
        };
        // NTFS journals a folder's entries: no folder fsync (`hash::sync_dir`)
        Ok(Ok(Wrote::Landed(st, None)))
    }

    pub(super) fn remove_file(at: &Beneath, same: Option<&Stat>) -> io::Result<Found<bool>> {
        let (_held, p) = match parent_of(at)? {
            Err(Refusal::Missing) => return Ok(Ok(false)),
            Err(r) => return Ok(Err(r)),
            Ok(None) => return Ok(Err(Refusal::NotFile)),
            Ok(Some(x)) => x,
        };
        match look(&p)? {
            Err(Refusal::Missing) => Ok(Ok(false)),
            Err(r) => Ok(Err(r)),
            Ok(s) if s.kind == Kind::Link => Ok(Err(Refusal::Link)),
            Ok(s) if s.kind != Kind::File => Ok(Err(Refusal::NotFile)),
            Ok(s) if same.is_some_and(|w| *w != s) => Ok(Ok(false)),
            Ok(_) => {
                #[cfg(test)]
                super::hook::fire(super::hook::Step::Unlink);
                match std::fs::remove_file(&p) {
                    Ok(()) => Ok(Ok(true)),
                    Err(e) => match typed(&p, e, Kind::File) {
                        Ok(Refusal::Missing) => Ok(Ok(false)),
                        Ok(r) => Ok(Err(r)),
                        Err(e) => Err(e),
                    },
                }
            }
        }
    }

    pub(super) fn remove_matching(
        at: &Beneath,
        pick: &dyn Fn(&OsStr) -> bool,
    ) -> io::Result<Found<u64>> {
        let held = match hold(&at.root, &at.names)? {
            Err(r) => return Ok(Err(r)),
            Ok(h) => h,
        };
        let mut removed = 0;
        for e in std::fs::read_dir(&held.path)?.map_while(Result::ok) {
            let n = e.file_name();
            if !pick(&n) {
                continue;
            }
            let p = held.path.join(&n);
            if matches!(look(&p), Ok(Ok(s)) if s.kind == Kind::File)
                && std::fs::remove_file(&p).is_ok()
            {
                removed += 1;
            }
        }
        Ok(Ok(removed))
    }

    pub(super) fn create_dirs(at: &Beneath) -> io::Result<Found<()>> {
        let mut held = vec![open_dir(&at.root, true)?];
        let mut path = at.root.clone();
        for n in &at.names {
            path.push(n);
            let h = match open_dir(&path, false) {
                Ok(h) => h,
                Err(e) if not_found(&e) => {
                    match std::fs::create_dir(&path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(e) => return typed(&path, e, Kind::Dir).map(Err),
                    }
                    match open_dir(&path, false) {
                        Ok(h) => h,
                        Err(e) => return typed(&path, e, Kind::Dir).map(Err),
                    }
                }
                Err(e) => return typed(&path, e, Kind::Dir).map(Err),
            };
            match kind(&h.metadata()?) {
                Kind::Dir => held.push(h),
                Kind::Link => return Ok(Err(Refusal::Link)),
                _ => return Ok(Err(Refusal::NotFile)),
            }
        }
        Ok(Ok(()))
    }
}

#[cfg(all(test, unix))]
mod tests;
