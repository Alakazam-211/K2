//! Disk sync: the file I/O. The kit reads and writes the file itself but never watches it:
//! the host reports events ([`super::Session::file_changed`]) and drives a stat backup
//! ([`super::SessionManager::tick`]). The merge logic is in `live.rs`.

use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::store::Seq;

use super::beneath::{self, Beneath, Kind, Refusal};
use super::pack::Declined;

/// Where the file stands with the doc. Part of [`super::Status`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DiskState {
    /// The file holds the doc.
    Clean,
    /// The doc has changes not yet written; the first came at `since_ms`.
    Dirty { since_ms: u64 },
    /// The file is gone (deleted, replaced by a folder, or a symlink now pointing outside the
    /// root). Nothing is written; the doc and its edits are kept. The host decides the grace
    /// period and what happens after it.
    Missing,
    /// The file stopped being decodable (binary, not UTF-8, too large, mixed line endings).
    /// Nothing is written and edits are refused until it decodes again.
    Declined(String),
}

/// What a disk check found ([`super::Session::file_changed`], [`super::Session::check_disk`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DiskCheck {
    /// Nothing changed (or the session has no file).
    Unchanged,
    /// The file holds one of the kit's own recent writes (an echo). Nothing was ingested.
    OwnWrite,
    /// An outside edit was merged in as [`super::EXTERNAL_PID`]; the doc is now at `version`.
    Ingested { version: Seq },
    /// The file is gone.
    Missing,
    /// The file can't be a live doc any more.
    Declined(Declined),
    /// Tier 0: another program saved the file while the lease was held, or while the doc
    /// had a version the file didn't have yet. The file's content is now version `version`;
    /// what was current before is version `kept` and was written to the conflict copy `copy`
    /// (beside the file; `None` if that failed). Nothing is lost.
    ///
    /// Also a live keyed doc that isn't a table, when the kit wrote the file since the last
    /// outside save: the save is the doc's change `version` (a doc version, as
    /// [`DiskCheck::Ingested`]'s) and `kept` is the id of the stored version holding the kit's
    /// version, which the copy holds too.
    Conflict {
        version: Seq,
        kept: Seq,
        copy: Option<PathBuf>,
    },
    /// Tier 0.5: such a save was merged by the pack; the merge is version `version` (and is
    /// written back to the file).
    Merged { version: Seq },
}

/// Returned by [`super::Session::flush`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FlushOutcome {
    /// Whether the file was written (false when it already held the doc).
    pub written: bool,
    /// HMAC-SHA256 (lowercase hex) of the doc's bytes now, under the doc's own key: what the
    /// file holds when `disk` is [`DiskState::Clean`]. Compare it only with this doc's
    /// hashes; a purge replaces the key. For a tier-0 blob doc, the current blob's id (its
    /// keyed hash).
    pub hash: String,
    /// `None` for a session without a file.
    pub disk: Option<DiskState>,
}

/// A file's identity on its file system: its device and inode. Two paths
/// with one identity are one file (a hard link, or the same file reached two ways): a host
/// keys sessions by it as well as by the path, so one file never has two live docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FileIdentity {
    pub dev: u64,
    pub ino: u64,
}

/// The identity of the file at `path` (symlinks followed): `Ok(None)` where the platform
/// has no device and inode numbers (not Unix).
pub fn file_identity(path: &Path) -> io::Result<Option<FileIdentity>> {
    Ok(FileStat::of(&fs::metadata(path)?).identity())
}

/// The identity of the file a session syncs with, looked at beneath its root (no link followed):
/// `None` when it isn't a regular file there, or where the platform has none.
pub(crate) fn identity_beneath(path: &Path, root: &Path) -> Option<FileIdentity> {
    match probe(path, root) {
        Ok(Probe::File { stat, .. }) => stat.identity(),
        _ => None,
    }
}

/// The coarsest modification-time granularity the kit allows for: FAT and exFAT keep 2 s,
/// HFS+ 1 s, network shares whatever their server keeps (ext4 and XFS a kernel tick, APFS
/// ns). Two writes inside it can leave the same mtime.
pub(crate) const RACY_NS: u128 = 2_000_000_000;

/// The wall clock in ns since the Unix epoch: what a file's mtime is measured on (never the
/// host's clock).
pub(crate) fn wall_ns() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

/// A file as last seen: its stat, and whether that stat can vouch for its content (git's
/// "racy clean" rule). A stat taken within [`RACY_NS`] of its own mtime (or with an mtime
/// in the future, or none) is **racy**: a same-size write in place within the same mtime
/// tick would leave it equal. An equal racy stat proves nothing, so the file is read and
/// hashed; the mark clears when it is seen again after mtime + [`RACY_NS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    pub stat: FileStat,
    pub racy: bool,
}

impl Seen {
    /// `stat`, just taken.
    pub(crate) fn now(stat: FileStat) -> Self {
        Self::at(stat, wall_ns())
    }

    pub(crate) fn at(stat: FileStat, wall_ns: u128) -> Self {
        let racy = stat
            .mtime_ns
            .map_or(true, |m| wall_ns < m.saturating_add(RACY_NS));
        Seen { stat, racy }
    }

    /// Whether `now` (a stat just taken) is surely the same content: equal, and not racy.
    pub(crate) fn vouches_for(&self, now: FileStat) -> bool {
        !self.racy && self.stat == now
    }

    /// What to keep in the store: only a stat that can vouch for the content. A racy one
    /// is not kept (`None`: the next open hashes the file), so a reopen honours the rule
    /// with no change to the record's format.
    pub(crate) fn persisted(&self) -> Option<Vec<u8>> {
        (!self.racy).then(|| self.stat.to_bytes())
    }

    /// A stat read back from the store: the kit keeps only non-racy ones; one kept by an
    /// older kit is racy when its mtime is still within [`RACY_NS`] of now.
    pub(crate) fn loaded(stat: FileStat) -> Self {
        Self::now(stat)
    }
}

/// What identifies one state of a file cheaply: a rename-save changes the inode, an
/// in-place save the size or mtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStat {
    len: u64,
    mtime_ns: Option<u128>,
    ino: u64,
    dev: u64,
}

impl FileStat {
    /// The file's identity, where the platform gives one.
    pub(crate) fn identity(&self) -> Option<FileIdentity> {
        (cfg!(unix)).then_some(FileIdentity {
            dev: self.dev,
            ino: self.ino,
        })
    }

    /// A stable encoding, to keep in the store (tier 0 skips re-hashing an unchanged file).
    pub(crate) fn to_bytes(self) -> Vec<u8> {
        let mut b = Vec::with_capacity(41);
        b.extend_from_slice(&self.len.to_le_bytes());
        match self.mtime_ns {
            None => b.push(0),
            Some(t) => {
                b.push(1);
                b.extend_from_slice(&t.to_le_bytes());
            }
        }
        b.extend_from_slice(&self.ino.to_le_bytes());
        b.extend_from_slice(&self.dev.to_le_bytes());
        b
    }

    pub(crate) fn from_bytes(b: &[u8]) -> Option<Self> {
        let u64_at = |i: usize| -> Option<u64> {
            Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
        };
        let len = u64_at(0)?;
        let (mtime_ns, at) = match *b.get(8)? {
            0 => (None, 9),
            1 => (
                Some(u128::from_le_bytes(b.get(9..25)?.try_into().ok()?)),
                25,
            ),
            _ => return None,
        };
        let s = Self {
            len,
            mtime_ns,
            ino: u64_at(at)?,
            dev: u64_at(at + 8)?,
        };
        (b.len() == at + 16).then_some(s)
    }

    /// The size in bytes.
    pub(crate) fn size(&self) -> u64 {
        self.len
    }

    /// The modification time in ms since the Unix epoch.
    pub(crate) fn mtime_ms(&self) -> Option<u64> {
        self.mtime_ns.map(|n| (n / 1_000_000) as u64)
    }

    /// A stat taken beneath a root (`beneath.rs`): the same fields as [`FileStat::of`]'s.
    pub(crate) fn of_stat(s: &beneath::Stat) -> Self {
        Self {
            len: s.len,
            mtime_ns: s.mtime_ns,
            ino: s.ino,
            dev: s.dev,
        }
    }

    pub(crate) fn of(m: &Metadata) -> Self {
        #[cfg(unix)]
        let (ino, dev) = {
            use std::os::unix::fs::MetadataExt;
            (m.ino(), m.dev())
        };
        #[cfg(not(unix))]
        let (ino, dev) = (0, 0);
        Self {
            len: m.len(),
            mtime_ns: m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos()),
            ino,
            dev,
        }
    }
}

/// What is at a session's path now, looked at beneath its root (`beneath.rs`: no link
/// followed, nothing opened).
pub(crate) enum Probe {
    /// A regular file, at `real` inside the root (the root joined with the names below it:
    /// no link on the way), with its number of names (hard links).
    File {
        real: PathBuf,
        stat: FileStat,
        links: u64,
    },
    /// Nothing there (or a folder on the way is missing).
    Missing,
    /// Something that isn't a regular file (a folder, a device, a pipe), or a folder on the way
    /// that isn't one.
    NotFile,
    /// A link (a symlink; on Windows any reparse point) at a component below the root, wherever
    /// it points: never followed.
    Link,
    /// Not under the root.
    Outside,
}

impl From<Refusal> for Probe {
    fn from(r: Refusal) -> Self {
        match r {
            Refusal::Missing => Probe::Missing,
            Refusal::NotFile => Probe::NotFile,
            Refusal::Link => Probe::Link,
            Refusal::Outside => Probe::Outside,
        }
    }
}

/// `path` under `root` (canonical), or what refuses it.
fn beneath_of(path: &Path, root: &Path) -> Result<Beneath, Probe> {
    Beneath::new(root, path).map_err(Probe::from)
}

/// Look at `path` without opening it. `root` must be canonical.
pub(crate) fn probe(path: &Path, root: &Path) -> io::Result<Probe> {
    let at = match beneath_of(path, root) {
        Ok(at) => at,
        Err(p) => return Ok(p),
    };
    Ok(match beneath::stat(&at)? {
        Err(r) => r.into(),
        Ok(s) if s.kind == Kind::Link => Probe::Link,
        Ok(s) if s.kind != Kind::File => Probe::NotFile,
        Ok(s) => Probe::File {
            real: at.path(),
            stat: FileStat::of_stat(&s),
            links: s.nlink,
        },
    })
}

/// A file opened for reading beneath its root: the handle, the handle's own stat and number
/// of names, and its path (`Probe::File`'s `real`).
pub(crate) struct Opened {
    pub file: File,
    pub stat: FileStat,
    pub links: u64,
    pub real: PathBuf,
}

/// Open the file at `path` for reading, beneath `root` (canonical): no link followed at any
/// component, a link anywhere below the root refused (`Probe::Link`), anything but a regular
/// file refused unopened. Everything after (the read, the stat, the hash) goes through the
/// handle, so the file can't be swapped under it.
pub(crate) fn open(path: &Path, root: &Path) -> io::Result<Result<Opened, Probe>> {
    #[cfg(test)]
    hook::fire(hook::Use::Read);
    let at = match beneath_of(path, root) {
        Ok(at) => at,
        Err(p) => return Ok(Err(p)),
    };
    Ok(open_at(&at)?.map(|(file, s)| Opened {
        file,
        stat: FileStat::of_stat(&s),
        links: s.nlink,
        real: at.path(),
    }))
}

/// [`open`] at `at`.
fn open_at(at: &Beneath) -> io::Result<Result<(File, beneath::Stat), Probe>> {
    Ok(beneath::open_file(at)?.map_err(Probe::from))
}

/// A file's bytes, with the stat taken from the open handle (so it matches what was read
/// unless the file was written in place during the read, which the hash then catches).
pub(crate) enum ReadFile {
    Bytes(Vec<u8>, FileStat),
    TooLarge(u64),
}

/// Read the opened file `f`, up to `max` bytes.
pub(crate) fn read(f: &mut Opened, max: u64) -> io::Result<ReadFile> {
    let stat = f.stat;
    if stat.len > max {
        return Ok(ReadFile::TooLarge(stat.len));
    }
    let mut buf = Vec::with_capacity(stat.len as usize);
    Read::by_ref(&mut f.file)
        .take(max + 1)
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Ok(ReadFile::TooLarge(buf.len() as u64));
    }
    Ok(ReadFile::Bytes(buf, stat))
}

/// [`open`], then [`read`]: the file's bytes, or what refused it.
pub(crate) fn open_read(path: &Path, root: &Path, max: u64) -> io::Result<Result<ReadFile, Probe>> {
    match open(path, root)? {
        Ok(mut f) => read(&mut f, max).map(Ok),
        Err(p) => Ok(Err(p)),
    }
}

const TEMP_MARK: &str = ".~mp";

/// Whether `file_name` is one of the kit's write-back temp files
/// (`.<name>.~mp<pid>-<n>.tmp`, beside the file). A host's watcher should ignore them.
pub fn is_write_temp(file_name: &str) -> bool {
    file_name.starts_with('.') && file_name.contains(TEMP_MARK) && file_name.ends_with(".tmp")
}

fn temp_prefix(name: &str) -> String {
    format!(".{name}{TEMP_MARK}")
}

/// Remove write-back temp files an interrupted write left beside the file at `path`, through
/// its folder's handle beneath `root`. Best effort.
pub(crate) fn clean_temps(path: &Path, root: &Path) {
    let Ok(at) = Beneath::new(root, path) else {
        return;
    };
    let Some(name) = at.name().and_then(|n| n.to_str()) else {
        return;
    };
    let prefix = temp_prefix(name);
    let _ = beneath::remove_matching(&at.parent(), &|n| {
        n.to_str()
            .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".tmp"))
    });
}

/// A write that landed: the new file's stat, and an error from the final folder fsync, if any
/// (the file is in place by then, so that is reported, not failed).
pub(crate) type Wrote = (FileStat, Option<io::Error>);

/// What a write may do at the file's place ([`beneath::Write`]): make it or replace it (a write
/// meant to create a file), or replace it only (a write-back, which never makes the file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// Make the file, or replace the regular file there: a conflict copy, a new file.
    Create,
    /// A write-back: replace the file only while it is there and is the file `seen` describes
    /// (the stat of the file the caller read or looked at: its identity, where the platform
    /// gives one); never make it.
    Replace { seen: FileStat },
}

/// Why a write put nothing in place (the temp file removed, the file at its place as it was).
pub(crate) enum NotWritten {
    /// The path is refused (a link, a folder at the file's place, outside the root), or, for a
    /// write-back, the file isn't there (at the write's look, or at its rename): what a look
    /// finds there.
    Refused(Probe),
    /// A write-back found another file at the file's place than the one its caller looked at
    /// (another program put its own file there in between): that file is left as it is. The
    /// next look at the file takes it in as an outside save.
    Replaced,
}

/// Write `bytes` to the file at `path` atomically, beneath `root` (canonical): a temp file in
/// the same folder, the old file's permissions, fsync, put in the file's place, fsync the
/// folder, all through the folder's handle (`beneath::write_atomic`). Readers see the old file
/// or the new one, never a partial file. A link at any component below the root, or a folder at
/// the file's place, refuses it: nothing is written. `place` says whether the write may make
/// the file ([`Place`]): a write-back never does.
pub(crate) fn atomic_write(
    path: &Path,
    root: &Path,
    place: Place,
    bytes: &[u8],
) -> io::Result<Result<Wrote, NotWritten>> {
    atomic_write_with(path, root, place, |f| f.write_all(bytes))
}

/// [`atomic_write`], with the content written by `fill` (streamed: a tier-0 blob is copied
/// from the blob store, verified, without being held in memory). An error from `fill`
/// removes the temp file and leaves the file untouched.
pub(crate) fn atomic_write_with(
    path: &Path,
    root: &Path,
    place: Place,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<Result<Wrote, NotWritten>> {
    match beneath_of(path, root) {
        Ok(at) => atomic_write_at(&at, place, fill),
        Err(p) => Ok(Err(NotWritten::Refused(p))),
    }
}

/// [`atomic_write_with`] at `at` (a conflict copy: beneath the root, or in the host's own
/// folder).
pub(crate) fn atomic_write_at(
    at: &Beneath,
    place: Place,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<Result<Wrote, NotWritten>> {
    static N: AtomicU64 = AtomicU64::new(0);
    #[cfg(test)]
    hook::fire(hook::Use::Write);
    let name = at
        .name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no folder"))?
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file name is not UTF-8"))?;
    let prefix = temp_prefix(name);
    let temp = |_| {
        OsString::from(format!(
            "{prefix}{}-{}.tmp",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ))
    };
    let how = match place {
        Place::Create => beneath::Write::Create,
        Place::Replace { seen } => beneath::Write::Replace {
            seen: seen.identity().map(|i| (i.dev, i.ino)),
        },
    };
    Ok(match beneath::write_atomic(at, how, &temp, fill)? {
        Ok(beneath::Wrote::Landed(s, dir_sync)) => Ok((FileStat::of_stat(&s), dir_sync)),
        Ok(beneath::Wrote::Replaced) => Err(NotWritten::Replaced),
        Err(r) => Err(NotWritten::Refused(Probe::from(r))),
    })
}

/// Where a conflict copy at `path` is opened: beneath `root` when it is under it, else in the
/// host's own conflict folder (`Host::conflict_dir` outside the root), its folder taken as
/// given and only the copy's own name below it.
pub(crate) fn copy_at(path: &Path, root: &Path) -> Option<Beneath> {
    match Beneath::new(root, path) {
        Ok(at) => Some(at),
        Err(_) => Some(Beneath::at_root(path.parent()?).child(path.file_name()?)),
    }
}

/// The folder of the file at `path` as the kit addresses it beneath `root` (no link below the
/// root, so the real folder); conflict copies recorded on its versions resolve against it.
/// `None` when the path isn't under the root.
pub(crate) fn folder_of(path: &Path, root: &Path) -> Option<PathBuf> {
    Beneath::new(root, path).ok().map(|at| at.parent().path())
}

/// A recorded conflict copy as the kit finds it, never through a link.
pub(crate) enum CopyLook {
    /// Not there (or it can't be looked at).
    Gone,
    /// Something that isn't a regular file: a link (at its place or on its path), a folder.
    Other,
    /// A regular file: where it is, and its stat.
    File(Beneath, beneath::Stat),
}

/// Look at the conflict copy at `path` ([`copy_at`]: beneath `root`, or in the host's folder).
pub(crate) fn look_copy(path: &Path, root: &Path) -> CopyLook {
    let Some(at) = copy_at(path, root) else {
        return CopyLook::Gone;
    };
    match beneath::stat(&at) {
        Ok(Ok(s)) if s.kind == Kind::File => CopyLook::File(at, s),
        Ok(Err(Refusal::Missing)) | Err(_) => CopyLook::Gone,
        Ok(_) => CopyLook::Other,
    }
}

/// The copy at `at` opened for reading, when it is still the file `seen` describes (the same
/// file, unchanged since it was looked at).
pub(crate) fn open_copy(at: &Beneath, seen: &beneath::Stat) -> Option<File> {
    match beneath::open_file(at) {
        Ok(Ok((f, s))) if s == *seen => Some(f),
        _ => None,
    }
}

/// Remove the copy at `at` when it is still the file `seen` describes (never a link, never a
/// file that changed or replaced it since); whether it was removed.
pub(crate) fn remove_copy(at: &Beneath, seen: &beneath::Stat) -> bool {
    matches!(beneath::remove_file(at, Some(seen)), Ok(Ok(true)))
}

/// Test builds only: a hook that runs once, on this thread, just before the next read or write
/// of a file under a doc root that follows a check of its path (the rows that swap a folder for
/// a link between the check and the use: `session/open_beneath_tests.rs`).
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod hook {
    use std::cell::RefCell;

    /// The use a hook waits for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Use {
        /// Opening the file to read it.
        Read,
        /// Writing the file (its temp file and the rename).
        Write,
    }

    type Hook = (Use, Box<dyn FnOnce()>);

    thread_local! {
        static NEXT: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// Run `f` once, just before this thread's next `at`.
    pub(crate) fn before(at: Use, f: impl FnOnce() + 'static) {
        NEXT.with(|n| *n.borrow_mut() = Some((at, Box::new(f))));
    }

    /// Run the hook waiting for `at`, if there is one.
    pub(crate) fn fire(at: Use) {
        let f = NEXT.with(|n| {
            let mut n = n.borrow_mut();
            match n.take() {
                Some((u, f)) if u == at => Some(f),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn stat_at(mtime_ns: Option<u128>) -> FileStat {
        FileStat {
            len: 7,
            mtime_ns,
            ino: 1,
            dev: 2,
        }
    }

    /// Git's racy rule: a stat taken within RACY_NS of its mtime (or ahead of it, or with
    /// none) can't vouch for the content; one taken after mtime + RACY_NS can.
    #[test]
    fn a_stat_is_racy_until_its_mtime_is_older_than_the_granularity() {
        let m = 1_700_000_000_000_000_000u128;
        let s = stat_at(Some(m));
        assert!(Seen::at(s, m).racy, "taken in its own tick");
        assert!(Seen::at(s, m + RACY_NS - 1).racy);
        assert!(!Seen::at(s, m + RACY_NS).racy, "clears after mtime + G");
        assert!(Seen::at(s, m - 5).racy, "an mtime in the future");
        assert!(Seen::at(stat_at(None), m).racy, "no mtime");
        // an equal stat vouches only when not racy
        assert!(!Seen::at(s, m).vouches_for(s));
        assert!(Seen::at(s, m + RACY_NS).vouches_for(s));
        assert!(!Seen::at(s, m + RACY_NS).vouches_for(stat_at(Some(m + 1))));
        // only a stat that vouches is kept in the store
        assert_eq!(Seen::at(s, m).persisted(), None);
        assert_eq!(Seen::at(s, m + RACY_NS).persisted(), Some(s.to_bytes()));
    }

    #[test]
    fn file_stat_round_trips() {
        for mtime_ns in [None, Some(1_700_000_000_123_456_789u128)] {
            let s = FileStat {
                len: 42,
                mtime_ns,
                ino: 7,
                dev: 9,
            };
            assert_eq!(FileStat::from_bytes(&s.to_bytes()), Some(s));
        }
        assert_eq!(FileStat::from_bytes(&[1, 2, 3]), None);
    }

    #[test]
    fn temp_names_are_recognisable() {
        assert!(is_write_temp(".notes.md.~mp123-4.tmp"));
        assert!(!is_write_temp("notes.md"));
        assert!(!is_write_temp(".notes.md.swp"));
        assert!(!is_write_temp("x.~mp1-1.tmp"), "always a dotfile");
    }
}
