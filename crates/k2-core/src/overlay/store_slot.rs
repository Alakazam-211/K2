//! The process's one handle on the Thread store's redb file, and what
//! happens when the disk under it fails.
//!
//! redb refuses every call on a handle after its first I/O error (a full
//! disk, a failed sync) until the file is closed and opened again. So:
//!
//! 1. **The failed write is undone.** [`WatchedFile`] sits between redb and
//!    the file. When a write or sync fails it puts the file's last synced
//!    header back, so the commit that answered an error is never there
//!    after the reopen, whichever of its pages reached the disk.
//! 2. **The handle is retired.** The call that saw the error drops it
//!    ([`StoreHandle`]'s drop); every later call is refused at once with
//!    [`Fault::refusal`]. Nobody waits for the reopen.
//! 3. **One thread, the keeper, opens the file again**, only once the old
//!    handle is closed (so there is never a second one), at most one try at
//!    a time, with a wait between tries ([`MAX_GAP`] at most) and no lock
//!    held while it waits or opens.
//! 4. **The trouble ends with a write that worked**, not with the reopen:
//!    a full disk still reads. Until then [`StoreSlot::trouble`] says so.
//!    The keeper writes one small row itself once there is room, so this
//!    needs no traffic.
//!
//! A reopen never creates a file: one that is empty or that redb can't read
//! is kept as it is, and the store stays refused ([`Phase::Damaged`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

use redb::backends::FileBackend;
use redb::{Database, DatabaseError, StorageBackend, StorageError, TableDefinition};

use crate::brand::PRODUCT_NAME;

/// The refusal after [`StoreSlot::release`].
pub const RELEASED: &str =
    "overlay store released: this daemon handed off to its successor, which owns the Thread store";

/// The longest wait between two tries of the keeper (reopen, or the write
/// that shows the disk takes writes again).
const MAX_GAP: Duration = Duration::from_secs(5);
/// How often the keeper looks whether the old handle is closed.
const CLOSE_POLL: Duration = Duration::from_millis(10);
/// The keeper tries its own write only with this much free on the disk.
const ROOM_BYTES: u64 = 1 << 20;
/// redb's words for a call on a handle that failed earlier.
const REDB_PREVIOUS_IO: &str = "Previous I/O error occurred. Please close and re-open the database.";

/// The row the keeper writes to see that writes work again.
const CHECK_TABLE: TableDefinition<&str, &str> = TableDefinition::new("meta");
const CHECK_KEY: &str = "write_check";

fn nothing_saved() -> String {
    format!("Nothing was saved; {PRODUCT_NAME} opens its Thread store again by itself.")
}

/// `e` with redb's advice to "close and re-open the database" (what a call
/// gets that was running when another one met the disk's failure) in words
/// for whoever made the call. Any other text as it is.
pub fn plain_words(e: String) -> String {
    if !e.contains(REDB_PREVIOUS_IO) {
        return e;
    }
    e.replace(REDB_PREVIOUS_IO, &format!("the server's disk failed a moment ago. {}", nothing_saved()))
}

// ── the file under redb ────────────────────────────────────────────────

/// What became of one open file. Shared by the file, its handle and the
/// slot, so it outlives the file.
#[derive(Debug, Default)]
struct FileState {
    /// Handed out by the slot (errors while opening are the opener's).
    live: AtomicBool,
    failed: AtomicBool,
    cause: Mutex<Option<Cause>>,
    /// The failed write could not be undone: it may be there after a reopen.
    unsure: AtomicBool,
    /// Reopened after a failure, no write has worked yet.
    proving: AtomicBool,
    /// A commit reached the disk since the slot handed the file out.
    synced: AtomicBool,
    closed: AtomicBool,
}

#[derive(Debug, Clone)]
struct Cause {
    kind: std::io::ErrorKind,
    text: String,
}

impl Cause {
    fn is_full(&self) -> bool {
        use std::io::ErrorKind as K;
        matches!(self.kind, K::StorageFull | K::QuotaExceeded)
    }
    /// The disk's fault, not what the file holds (past its end, not redb).
    fn is_disk(&self) -> bool {
        use std::io::ErrorKind as K;
        !matches!(self.kind, K::UnexpectedEof | K::InvalidData)
    }
}

impl FileState {
    fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
    fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
    fn cause(&self) -> Option<Cause> {
        self.cause.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// `e` plus what it means for the call that gets it.
    fn told(&self, e: std::io::Error) -> std::io::Error {
        if !self.live.load(Ordering::Acquire) {
            return e;
        }
        let means = if self.unsure.load(Ordering::Acquire) {
            "It may or may not have been saved: look before you send it again.".to_string()
        } else {
            nothing_saved()
        };
        std::io::Error::new(e.kind(), format!("{e}. {means}"))
    }

    /// The failure that retired the file, for a call that came after it.
    fn first_error(&self) -> std::io::Error {
        match self.cause() {
            Some(c) => std::io::Error::new(c.kind, c.text),
            None => std::io::Error::other("the disk failed"),
        }
    }
}

/// redb's header, always written whole at offset 0: the last one that was
/// synced, and one written since.
#[derive(Debug, Default)]
struct Header {
    synced: Option<Vec<u8>>,
    written: Option<Vec<u8>>,
}

/// The file redb reads and writes, watched for its first failure.
#[derive(Debug)]
struct WatchedFile {
    /// `None` only while dropping.
    file: Option<FileBackend>,
    state: Arc<FileState>,
    /// A reopen: an empty file is an error. redb makes a new store in one,
    /// and this is the length it decides by.
    never_empty: bool,
    /// Held across each write and sync: a read that fails meanwhile undoes
    /// the commit either before its sync (the sync then fails too) or after
    /// it (nothing is left to undo).
    header: Mutex<Header>,
    #[cfg(any(test, feature = "test-util"))]
    disk: Arc<TestDisk>,
}

impl WatchedFile {
    fn file(&self) -> &FileBackend {
        self.file.as_ref().expect("the file is open until drop")
    }

    fn lock(&self) -> MutexGuard<'_, Header> {
        self.header.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Record the first failure and undo the unsynced commit, if any.
    /// Returns what redb hands to the caller.
    fn fail(&self, header: &mut Header, e: std::io::Error) -> std::io::Error {
        if !self.state.failed() {
            *self.state.cause.lock().unwrap_or_else(|p| p.into_inner()) =
                Some(Cause { kind: e.kind(), text: e.to_string() });
            if let (Some(_), Some(synced)) = (&header.written, &header.synced) {
                if let Err(undo) = self.put_back(synced) {
                    self.state.unsure.store(true, Ordering::Release);
                    crate::log_debug!("[overlay] WARN: Thread store: the failed write could not be undone: {undo}");
                }
            }
            self.state.failed.store(true, Ordering::Release);
        }
        self.state.told(e)
    }

    /// The synced header again. In place, so it needs no room.
    fn put_back(&self, synced: &[u8]) -> std::io::Result<()> {
        #[cfg(any(test, feature = "test-util"))]
        self.disk.alive()?;
        self.file().write(0, synced)?;
        self.file().sync_data(false)
    }

    fn change(&self, op: impl FnOnce(&FileBackend, &mut Header) -> std::io::Result<()>) -> std::io::Result<()> {
        let mut header = self.lock();
        if self.state.failed() {
            return Err(self.state.told(self.state.first_error()));
        }
        op(self.file(), &mut header).map_err(|e| self.fail(&mut header, e))
    }
}

impl StorageBackend for WatchedFile {
    fn len(&self) -> std::io::Result<u64> {
        let len = self.file().len().and_then(|len| {
            if len == 0 && self.never_empty {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the file is empty"));
            }
            Ok(len)
        });
        len.map_err(|e| self.fail(&mut self.lock(), e))
    }

    fn read(&self, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
        #[cfg(any(test, feature = "test-util"))]
        self.disk.alive().map_err(|e| self.fail(&mut self.lock(), e))?;
        self.file().read(offset, len).map_err(|e| self.fail(&mut self.lock(), e))
    }

    fn set_len(&self, len: u64) -> std::io::Result<()> {
        self.change(|f, _| {
            let cut = f.len().is_ok_and(|now| len < now);
            #[cfg(any(test, feature = "test-util"))]
            let done = self.disk.alive().and_then(|()| f.set_len(len));
            #[cfg(not(any(test, feature = "test-util")))]
            let done = f.set_len(len);
            match done {
                // redb cuts the file once a commit is synced. The commit
                // stands, and the next open takes the longer file.
                Err(e) if cut => {
                    crate::log_debug!("[overlay] WARN: Thread store: the file could not be made shorter: {e}");
                    Ok(())
                }
                done => done,
            }
        })
    }

    fn sync_data(&self, eventual: bool) -> std::io::Result<()> {
        self.change(|f, header| {
            #[cfg(any(test, feature = "test-util"))]
            self.disk.sync()?;
            f.sync_data(eventual)?;
            if let Some(h) = header.written.take() {
                header.synced = Some(h);
            }
            if self.state.live.load(Ordering::Acquire) {
                self.state.synced.store(true, Ordering::Release);
            }
            Ok(())
        })
    }

    fn write(&self, offset: u64, data: &[u8]) -> std::io::Result<()> {
        let done = self.change(|f, header| {
            if offset == 0 {
                header.written = Some(data.to_vec());
            }
            #[cfg(any(test, feature = "test-util"))]
            self.disk.write(offset, data.len())?;
            f.write(offset, data)
        });
        #[cfg(any(test, feature = "test-util"))]
        if offset == 0 {
            self.disk.header_written();
        }
        done
    }
}

impl Drop for WatchedFile {
    fn drop(&mut self) {
        #[cfg(any(test, feature = "test-util"))]
        self.disk.closing();
        // Closed and unlocked first, then said so.
        drop(self.file.take());
        #[cfg(any(test, feature = "test-util"))]
        self.disk.open_files.fetch_sub(1, Ordering::AcqRel);
        self.state.closed.store(true, Ordering::Release);
    }
}

// ── opening ────────────────────────────────────────────────────────────

/// Which file this is, whatever its name. `None` where the system doesn't
/// say (Windows).
fn file_id(m: &std::fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        None
    }
}

struct OpenStore {
    db: Database,
    file: Arc<FileState>,
}

enum OpenError {
    /// Worth another try: the disk, or another process's lock.
    Retry(String),
    /// What the file holds is the problem. It was not replaced.
    Damaged(String),
}

impl Core {
    /// Open the store at `path`. `create`: a missing or empty file becomes
    /// a new store (the first open only). A file locked by another process
    /// (`DatabaseAlreadyOpen`) is tried for up to `already_open_wait`.
    fn open_file(&self, path: &Path, create: bool) -> Result<OpenStore, OpenError> {
        use OpenError::{Damaged, Retry};
        let verb = if create { "create" } else { "open" };
        let at = || format!("overlay redb {verb} {}", path.display());
        if create {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| Retry(format!("overlay redb mkdir {}: {e}", parent.display())))?;
            }
        }
        let deadline = Instant::now() + self.already_open_wait;
        let (file, id) = loop {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(create)
                .truncate(false)
                .open(path)
                .map_err(|e| Retry(format!("{}: I/O error: {e}", at())))?;
            let id = file.metadata().ok().and_then(|m| file_id(&m));
            match FileBackend::new(file) {
                Ok(f) => break (f, id),
                Err(DatabaseError::DatabaseAlreadyOpen) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e @ DatabaseError::DatabaseAlreadyOpen) => {
                    return Err(Retry(format!(
                        "{}: {e} (another process holds the file: an old daemon \
                         still draining after a hand-off, or a second daemon on the same {PRODUCT_NAME} home)",
                        at()
                    )));
                }
                Err(e) => return Err(Retry(format!("{}: {e}", at()))),
            }
        };
        let state = Arc::new(FileState::default());
        #[cfg(any(test, feature = "test-util"))]
        self.disk.opened();
        let watched = WatchedFile {
            file: Some(file),
            state: state.clone(),
            never_empty: !create,
            header: Mutex::default(),
            #[cfg(any(test, feature = "test-util"))]
            disk: self.disk.clone(),
        };
        // redb asserts on some damage (a file shorter than its header says).
        let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            redb::Builder::new().create_with_backend(watched)
        }));
        let disk_failed = state.cause().is_some_and(|c| c.is_disk());
        let (damaged, why) = match opened {
            Ok(Ok(db)) => {
                // Thread message bodies: owner-only (redb is one file, no WAL).
                if let Err(e) = crate::private_home::restrict_path(path) {
                    crate::log_debug!("[overlay] WARN {e}");
                }
                #[cfg(any(test, feature = "test-util"))]
                self.disk.hold_open();
                // Someone moved the file away or put another in its place
                // while this one was being opened (a person restoring a
                // copy): messages must not go into a file that is no longer
                // the store. The next try takes what is there then.
                if !create && id != std::fs::metadata(path).ok().and_then(|m| file_id(&m)) {
                    drop(db);
                    return Err(Retry(format!("{}: the file was replaced while it was being opened", at())));
                }
                return Ok(OpenStore { db, file: state });
            }
            Ok(Err(e)) => {
                use std::io::ErrorKind as K;
                let damaged = match &e {
                    DatabaseError::Storage(StorageError::Corrupted(_)) | DatabaseError::UpgradeRequired(_) => true,
                    DatabaseError::Storage(StorageError::Io(io)) => {
                        matches!(io.kind(), K::InvalidData | K::UnexpectedEof)
                    }
                    _ => false,
                };
                (damaged, e.to_string())
            }
            // The panic's own words went to the log.
            Err(_) => (true, "its layout doesn't add up".to_string()),
        };
        if damaged && !disk_failed {
            return Err(Damaged(why));
        }
        Err(Retry(format!("{}: {why}", at())))
    }
}

// ── the slot ───────────────────────────────────────────────────────────

/// Where the store is while it isn't simply working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// The first open of this process failed; a later call tries again.
    NotOpen,
    /// The disk failed: nothing is read or written until the keeper has
    /// the file open again.
    Closed,
    /// Open again and reading; no write has worked yet.
    Unproven,
    /// The file can't be read (why). Kept as it is, refused for good.
    Damaged(String),
}

/// Why the Thread store isn't simply working ([`StoreSlot::trouble`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub phase: Phase,
    /// Unix milliseconds of the first failure.
    pub since_ms: i64,
    /// What failed, in the system's words.
    pub cause: String,
    pub disk_full: bool,
}

impl Fault {
    fn new(phase: Phase, cause: Cause) -> Fault {
        let disk_full = cause.is_full();
        Fault { phase, since_ms: chrono::Utc::now().timestamp_millis(), cause: cause.text, disk_full }
    }

    /// One word for status answers.
    pub fn state(&self) -> &'static str {
        match self.phase {
            Phase::NotOpen => "not_open",
            Phase::Closed => "closed",
            Phase::Unproven => "read_only",
            Phase::Damaged(_) => "damaged",
        }
    }

    /// What a status answer says about it.
    pub fn sentence(&self) -> String {
        match &self.phase {
            Phase::NotOpen => format!(
                "Threads are off: {PRODUCT_NAME}'s Thread store did not open. {PRODUCT_NAME} tries again at the \
                 next call; its log has the reason."
            ),
            Phase::Unproven => format!(
                "Threads can be read, but no write has worked since the disk failed ({}). {PRODUCT_NAME} tries by \
                 itself.",
                self.cause
            ),
            Phase::Closed | Phase::Damaged(_) => self.refusal(),
        }
    }

    /// The answer to a call the store can't take now. No path in it: an
    /// App's guests read it too.
    pub fn refusal(&self) -> String {
        match &self.phase {
            Phase::Damaged(why) => format!(
                "Threads are off: {PRODUCT_NAME}'s Thread store can't be read ({why}). The file was kept as it is \
                 and no new one was made. Nothing was saved. The server's owner can put a good copy back and \
                 restart {PRODUCT_NAME}."
            ),
            _ if self.disk_full => format!(
                "Threads are paused: the server's disk is full ({}). Nothing was saved. {PRODUCT_NAME} opens \
                 them again by itself once there is room.",
                self.cause
            ),
            _ => format!(
                "Threads are paused after a disk error ({}). Nothing was saved. {PRODUCT_NAME} tries \
                 again by itself every few seconds.",
                self.cause
            ),
        }
    }
}

/// A lazily opened redb that never caches a failed open and opens its file
/// again after a disk failure (see the module's words).
///
/// The path of a working store is one uncontended `RwLock` read plus two
/// `Arc` clones. A failed first open is returned, logged, and tried again
/// on a later call (at most one attempt per `retry_gap`), so a transient
/// lock (a daemon hand-off, where the old process still holds the file for
/// a moment) heals without a restart.
pub(crate) struct StoreSlot {
    core: OnceLock<Arc<Core>>,
    retry_gap: Duration,
    already_open_wait: Duration,
}

struct Core {
    db: RwLock<Option<Arc<OpenStore>>>,
    state: Mutex<State>,
    changed: Condvar,
    retry_gap: Duration,
    already_open_wait: Duration,
    #[cfg(any(test, feature = "test-util"))]
    disk: Arc<TestDisk>,
}

#[derive(Default)]
struct State {
    last_attempt: Option<Instant>,
    last_err: Option<String>,
    released: bool,
    /// The file of this process's store, once it has been open.
    path: Option<PathBuf>,
    /// An open is running (never two).
    opening: bool,
    /// The keeper thread is alive (never two).
    keeper: bool,
    /// The retired handle's file, until it is closed.
    old: Option<Arc<FileState>>,
    fault: Option<Fault>,
}

impl StoreSlot {
    pub(crate) const fn new(retry_gap: Duration, already_open_wait: Duration) -> StoreSlot {
        StoreSlot { core: OnceLock::new(), retry_gap, already_open_wait }
    }

    fn core(&self) -> &Arc<Core> {
        self.core.get_or_init(|| {
            Arc::new(Core {
                db: RwLock::new(None),
                state: Mutex::default(),
                changed: Condvar::new(),
                retry_gap: self.retry_gap,
                already_open_wait: self.already_open_wait,
                #[cfg(any(test, feature = "test-util"))]
                disk: Arc::default(),
            })
        })
    }

    pub(crate) fn get(&self, path: impl FnOnce() -> PathBuf) -> Result<StoreHandle, String> {
        Core::get(self.core(), path)
    }

    /// `None` while the store works (or was never needed, or was handed
    /// off).
    pub(crate) fn trouble(&self) -> Option<Fault> {
        let st = self.core().lock();
        st.fault.clone().filter(|_| !st.released)
    }

    /// Close the handle and refuse further opens. Waits up to `wait` for
    /// an open that is running and for in-flight holders of the handle;
    /// true when the file is closed.
    pub(crate) fn release(&self, wait: Duration) -> bool {
        let core = self.core();
        let deadline = Instant::now() + wait;
        let late = || {
            crate::log_debug!(
                "[overlay] WARN: Thread store still in use {} ms into the hand-off; it closes \
                 when the last transaction ends (the successor retries its open)",
                wait.as_millis()
            );
            false
        };
        let mut st = core.lock();
        st.released = true;
        core.changed.notify_all();
        while st.opening {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return late();
            }
            st = core.wait(st, left);
        }
        let taken = core.db.write().unwrap_or_else(|p| p.into_inner()).take();
        let file = taken.as_ref().map(|o| o.file.clone()).or_else(|| st.old.clone());
        drop(st);
        drop(taken);
        let Some(file) = file else { return true };
        while !file.closed() {
            if Instant::now() >= deadline {
                return late();
            }
            std::thread::sleep(CLOSE_POLL);
        }
        true
    }

    /// The disk a test gives this slot's files.
    #[cfg(any(test, feature = "test-util"))]
    pub(crate) fn test_disk(&self) -> Arc<TestDisk> {
        self.core().disk.clone()
    }
}

/// A slot that goes away lets go of its file and ends its keeper.
impl Drop for StoreSlot {
    fn drop(&mut self) {
        if let Some(core) = self.core.get() {
            core.lock().released = true;
            core.changed.notify_all();
            let taken = core.db.write().unwrap_or_else(|p| p.into_inner()).take();
            drop(taken);
        }
    }
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn wait<'a>(&self, st: MutexGuard<'a, State>, at_most: Duration) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(st, at_most).unwrap_or_else(|p| p.into_inner()).0
    }

    fn current(&self) -> Option<Arc<OpenStore>> {
        self.db.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn publish(&self, open: OpenStore) -> Arc<OpenStore> {
        open.file.live.store(true, Ordering::Release);
        let open = Arc::new(open);
        *self.db.write().unwrap_or_else(|p| p.into_inner()) = Some(open.clone());
        open
    }

    fn get(self: &Arc<Self>, path: impl FnOnce() -> PathBuf) -> Result<StoreHandle, String> {
        if let Some(open) = self.current() {
            if !open.file.failed() {
                return Ok(StoreHandle { open, core: self.clone() });
            }
            self.retire(&open);
        }
        let mut st = self.lock();
        loop {
            if st.released {
                return Err(RELEASED.to_string());
            }
            // Another caller may have opened it while this one waited.
            if let Some(open) = self.current() {
                return Ok(StoreHandle { open, core: self.clone() });
            }
            if st.path.is_some() {
                // It was open before: the keeper's to open again.
                let refusal = st.fault.as_ref().map(Fault::refusal);
                self.start_keeper(&mut st);
                return Err(refusal.unwrap_or_else(|| RELEASED.to_string()));
            }
            if !st.opening {
                break;
            }
            st = self.changed.wait(st).unwrap_or_else(|p| p.into_inner());
        }
        if let (Some(at), Some(e)) = (st.last_attempt, st.last_err.as_ref()) {
            if at.elapsed() < self.retry_gap {
                return Err(e.clone());
            }
        }
        st.last_attempt = Some(Instant::now());
        let path = path();
        st.opening = true;
        drop(st);
        let opened = self.open_file(&path, true);
        let mut st = self.lock();
        st.opening = false;
        self.changed.notify_all();
        if st.released {
            // [`StoreSlot::release`] waits for this file to close too.
            st.old = opened.as_ref().ok().map(|o| o.file.clone());
            drop(st);
            drop(opened);
            return Err(RELEASED.to_string());
        }
        let (phase, e) = match opened {
            Ok(open) => {
                let open = self.publish(open);
                if st.last_err.take().is_some() {
                    crate::log_debug!(
                        "[overlay] Thread store {} opened after an earlier failure",
                        path.display()
                    );
                }
                st.fault = None;
                st.path = Some(path);
                drop(st);
                return Ok(StoreHandle { open, core: self.clone() });
            }
            Err(OpenError::Retry(e)) => (Phase::NotOpen, e),
            Err(OpenError::Damaged(why)) => {
                let e = format!(
                    "overlay redb create {}: {why} (the file was kept as it is and no new one was made)",
                    path.display()
                );
                (Phase::Damaged(why), e)
            }
        };
        crate::log_debug!(
            "[overlay] WARN: Thread store {} did not open (retrying on a later call, at \
             most every {} ms): {e}",
            path.display(),
            self.retry_gap.as_millis()
        );
        let since_ms = st.fault.as_ref().map(|f| f.since_ms);
        let mut fault = Fault::new(phase, Cause { kind: std::io::ErrorKind::Other, text: "it did not open".into() });
        fault.since_ms = since_ms.unwrap_or(fault.since_ms);
        st.fault = Some(fault);
        st.last_err = Some(e.clone());
        Err(e)
    }

    /// `open` failed at the disk: stop handing it out, and have the keeper
    /// open the file again. Nothing when that was done already.
    fn retire(self: &Arc<Self>, open: &Arc<OpenStore>) {
        let mut st = self.lock();
        if st.released {
            return;
        }
        let gone = {
            let mut db = self.db.write().unwrap_or_else(|p| p.into_inner());
            if !db.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, open)) {
                return;
            }
            db.take()
        };
        st.old = Some(open.file.clone());
        let cause = open.file.cause().unwrap_or(Cause { kind: std::io::ErrorKind::Other, text: "the disk failed".into() });
        match st.fault.as_mut() {
            // It failed again before a write worked: the same trouble.
            Some(f) => {
                f.phase = Phase::Closed;
                f.disk_full = cause.is_full();
                f.cause = cause.text;
            }
            None => {
                crate::log_debug!(
                    "[overlay] ERROR: Thread store {}: {}. Closing it and opening it again; Threads are refused \
                     until then",
                    st.path.as_deref().unwrap_or(Path::new("?")).display(),
                    cause.text
                );
                st.fault = Some(Fault::new(Phase::Closed, cause));
            }
        }
        self.start_keeper(&mut st);
        self.changed.notify_all();
        drop(st);
        // Its last holder closes the file; never under the slot's lock.
        drop(gone);
    }

    fn start_keeper(self: &Arc<Self>, st: &mut State) {
        let ends = matches!(st.fault.as_ref().map(|f| &f.phase), None | Some(Phase::Damaged(_)));
        if st.keeper || st.released || ends {
            return;
        }
        let core = self.clone();
        match std::thread::Builder::new().name("k2-thread-store".into()).spawn(move || core.keep()) {
            Ok(_) => st.keeper = true,
            // The next call tries again.
            Err(e) => crate::log_debug!("[overlay] WARN: Thread store: no thread to open it again: {e}"),
        }
    }

    /// The keeper: until a write works, the file is damaged, or the store
    /// is released. The slot's lock is let go for every wait, every open
    /// and every write.
    fn keep(self: Arc<Self>) {
        let mut gap = self.retry_gap.max(CLOSE_POLL);
        // The first reopen goes at once, the first write of its own after
        // a gap (a person's may well come first).
        let mut next = Instant::now();
        let mut st = self.lock();
        loop {
            if st.released {
                break;
            }
            let Some(phase) = st.fault.as_ref().map(|f| f.phase.clone()) else { break };
            match phase {
                Phase::NotOpen | Phase::Damaged(_) => break,
                Phase::Closed | Phase::Unproven => {}
            }
            let left = next.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                st = self.wait(st, left);
                continue;
            }
            if phase == Phase::Closed {
                if st.old.as_ref().is_some_and(|old| !old.closed()) {
                    st = self.wait(st, CLOSE_POLL);
                    continue;
                }
                st.old = None;
                let Some(path) = st.path.clone() else { break };
                st.opening = true;
                drop(st);
                let opened = self.open_file(&path, false);
                st = self.lock();
                st.opening = false;
                self.changed.notify_all();
                if st.released {
                    st.old = opened.as_ref().ok().map(|o| o.file.clone());
                    drop(st);
                    drop(opened);
                    st = self.lock();
                    break;
                }
                let phase = match opened {
                    Ok(open) => {
                        open.file.proving.store(true, Ordering::Release);
                        self.publish(open);
                        crate::log_debug!("[overlay] Thread store {} is open again", path.display());
                        Phase::Unproven
                    }
                    Err(OpenError::Retry(e)) => {
                        crate::log_debug!("[overlay] WARN: Thread store did not open again yet: {e}");
                        Phase::Closed
                    }
                    Err(OpenError::Damaged(why)) => {
                        crate::log_debug!(
                            "[overlay] ERROR: Thread store {} can't be read: {why}. The file is kept as it is, no \
                             new one is made, and Threads stay off until a good copy is there and the daemon restarts",
                            path.display()
                        );
                        Phase::Damaged(why)
                    }
                };
                if let Some(f) = st.fault.as_mut() {
                    f.phase = phase;
                }
            } else {
                let path = st.path.clone();
                drop(st);
                let room = path
                    .as_deref()
                    .and_then(crate::disk_guard::probe)
                    .is_none_or(|fs| fs.free_bytes >= ROOM_BYTES);
                if room {
                    if let Err(e) = self.check_write() {
                        crate::log_debug!("[overlay] WARN: Thread store still takes no writes: {e}");
                    }
                }
                st = self.lock();
            }
            next = Instant::now() + gap;
            gap = (gap * 2).min(MAX_GAP);
        }
        st.keeper = false;
    }

    /// One small write through the same door as everyone's.
    fn check_write(self: &Arc<Self>) -> Result<(), String> {
        let db = self.get(PathBuf::new)?;
        let txn = db.begin_write().map_err(|e| e.to_string())?;
        {
            let mut t = txn.open_table(CHECK_TABLE).map_err(|e| e.to_string())?;
            let now = chrono::Utc::now().timestamp_millis().to_string();
            t.insert(CHECK_KEY, now.as_str()).map_err(|e| e.to_string())?;
        }
        txn.commit().map_err(|e| e.to_string())
    }

    /// A write worked on the reopened file: the trouble is over.
    fn proven(&self, open: &Arc<OpenStore>) {
        let mut st = self.lock();
        if !self.current().is_some_and(|cur| Arc::ptr_eq(&cur, open)) {
            return;
        }
        open.file.proving.store(false, Ordering::Release);
        if let Some(f) = st.fault.take() {
            let secs = (chrono::Utc::now().timestamp_millis() - f.since_ms).max(0) / 1000;
            crate::log_debug!("[overlay] Thread store takes writes again, {secs} s after: {}", f.cause);
        }
        self.changed.notify_all();
    }
}

/// The store, for one call. Dropping it reports what the call met: a disk
/// failure retires the handle, a write that worked ends the trouble.
pub(crate) struct StoreHandle {
    open: Arc<OpenStore>,
    core: Arc<Core>,
}

impl StoreHandle {
    /// redb's `begin_write`, which waits for the writer before this one.
    /// When that one failed at the disk this one is refused here: redb
    /// would let it run and panic at its commit.
    // redb's own error type; it is built only when the disk failed.
    #[allow(clippy::result_large_err)]
    pub(crate) fn begin_write(&self) -> Result<StoreWrite, redb::TransactionError> {
        let txn = self.open.db.begin_write();
        if !self.open.file.failed() {
            return txn.map(|txn| StoreWrite { txn, file: self.open.file.clone() });
        }
        drop(txn);
        let cause = self.open.file.cause().map(|c| c.text).unwrap_or_default();
        let e = std::io::Error::other(format!("{cause}. {}", nothing_saved()));
        Err(redb::TransactionError::Storage(StorageError::Io(e)))
    }

    #[cfg(test)]
    pub(crate) fn same(&self, other: &StoreHandle) -> bool {
        Arc::ptr_eq(&self.open, &other.open)
    }
}

/// redb's write transaction, whose commit says what became of the write.
pub(crate) struct StoreWrite {
    txn: redb::WriteTransaction,
    file: Arc<FileState>,
}

impl StoreWrite {
    /// A read that meets the disk's failure while this commit is on its way
    /// undoes the commit, and redb tells this caller only that there was an
    /// earlier error. The answer is then the file's: undone, or unsure.
    pub(crate) fn commit(self) -> Result<(), redb::CommitError> {
        self.txn.commit().map_err(|e| match e {
            redb::CommitError::Storage(StorageError::PreviousIo) => {
                redb::CommitError::Storage(StorageError::Io(self.file.told(self.file.first_error())))
            }
            e => e,
        })
    }

    pub(crate) fn abort(self) -> Result<(), StorageError> {
        self.txn.abort()
    }
}

impl std::ops::Deref for StoreWrite {
    type Target = redb::WriteTransaction;
    fn deref(&self) -> &redb::WriteTransaction {
        &self.txn
    }
}

impl std::ops::Deref for StoreHandle {
    type Target = Database;
    fn deref(&self) -> &Database {
        &self.open.db
    }
}

impl Drop for StoreHandle {
    fn drop(&mut self) {
        let file = &self.open.file;
        if file.failed() {
            self.core.retire(&self.open);
        } else if file.proving.load(Ordering::Acquire) && file.synced.load(Ordering::Acquire) {
            self.core.proven(&self.open);
        }
    }
}

// ── a disk that fails on request (tests) ───────────────────────────────

/// How a test's disk behaves.
#[cfg(any(test, feature = "test-util"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskMode {
    Works,
    /// No room: a block never written before can't be, what is there can be
    /// read and rewritten, and the file may still grow (it stays sparse),
    /// as on ext4 and APFS.
    Full,
    /// Every write lands, then the sync fails: the one failure after which
    /// the whole commit may be in the file.
    SyncFails,
    /// As [`DiskMode::SyncFails`], and [`DiskMode::Dead`] from there on.
    DiesAtSync,
    /// Nothing can be read, written or synced.
    Dead,
}

/// The disk under a test's store: its mode, a count of open files, and
/// places to stop at.
#[cfg(any(test, feature = "test-util"))]
pub struct TestDisk {
    mode: Mutex<DiskMode>,
    /// While set, an open that is done doesn't return yet.
    pub(crate) hold: AtomicBool,
    /// An open is held now.
    pub(crate) held: AtomicBool,
    /// How long a close takes.
    pub(crate) close_takes: Mutex<Duration>,
    /// Run once, right after redb wrote its header.
    pub(crate) on_header: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The 4 KiB blocks written so far: what a full disk still takes.
    blocks: Mutex<std::collections::HashSet<u64>>,
    pub(crate) open_files: std::sync::atomic::AtomicUsize,
    pub(crate) most_open_files: std::sync::atomic::AtomicUsize,
    pub(crate) opens: std::sync::atomic::AtomicUsize,
}

#[cfg(any(test, feature = "test-util"))]
impl Default for TestDisk {
    fn default() -> Self {
        TestDisk {
            mode: Mutex::new(DiskMode::Works),
            hold: AtomicBool::new(false),
            held: AtomicBool::new(false),
            close_takes: Mutex::new(Duration::ZERO),
            on_header: Mutex::new(None),
            blocks: Mutex::default(),
            open_files: Default::default(),
            most_open_files: Default::default(),
            opens: Default::default(),
        }
    }
}

#[cfg(any(test, feature = "test-util"))]
impl std::fmt::Debug for TestDisk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestDisk").field("mode", &self.mode()).finish_non_exhaustive()
    }
}

#[cfg(any(test, feature = "test-util"))]
impl TestDisk {
    fn hold_open(&self) {
        while self.hold.load(Ordering::Acquire) {
            self.held.store(true, Ordering::Release);
            std::thread::sleep(CLOSE_POLL);
        }
        self.held.store(false, Ordering::Release);
    }

    fn closing(&self) {
        let takes = *self.close_takes.lock().unwrap_or_else(|p| p.into_inner());
        std::thread::sleep(takes);
    }

    fn header_written(&self) {
        let run = self.on_header.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(run) = run {
            run();
        }
    }

    pub fn set(&self, mode: DiskMode) {
        *self.mode.lock().unwrap_or_else(|p| p.into_inner()) = mode;
    }

    fn mode(&self) -> DiskMode {
        *self.mode.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn opened(&self) {
        self.opens.fetch_add(1, Ordering::AcqRel);
        let now = self.open_files.fetch_add(1, Ordering::AcqRel) + 1;
        self.most_open_files.fetch_max(now, Ordering::AcqRel);
    }

    fn full() -> std::io::Error {
        // "No space left on device (os error 28)", as Linux and macOS say it.
        std::io::Error::new(std::io::ErrorKind::StorageFull, "No space left on device (os error 28)")
    }

    fn broken() -> std::io::Error {
        std::io::Error::other("Input/output error (os error 5)")
    }

    fn alive(&self) -> std::io::Result<()> {
        if self.mode() == DiskMode::Dead { Err(Self::broken()) } else { Ok(()) }
    }

    fn write(&self, offset: u64, len: usize) -> std::io::Result<()> {
        self.alive()?;
        let full = self.mode() == DiskMode::Full;
        let mut blocks = self.blocks.lock().unwrap_or_else(|p| p.into_inner());
        for block in offset / 4096..(offset + len as u64).div_ceil(4096) {
            if full && !blocks.contains(&block) {
                return Err(Self::full());
            }
            blocks.insert(block);
        }
        Ok(())
    }

    fn sync(&self) -> std::io::Result<()> {
        match self.mode() {
            DiskMode::DiesAtSync => {
                self.set(DiskMode::Dead);
                Err(Self::broken())
            }
            DiskMode::SyncFails | DiskMode::Dead => Err(Self::broken()),
            _ => Ok(()),
        }
    }
}
