//! The watcher behind the kit's disk sync (vs-live MI13). The kit never
//! watches: K2 tells a loaded doc its file changed (`file_changed()`), and
//! the kit's 250 ms `tick()` stat-checks every loaded file as a backup.
//!
//! Two sources, both debounced (150 ms of quiet; a watcher can fire
//! mid-write and the kit merges what it reads):
//! - **`FsChanged`** from `fs_live` (every registered workspace, recursive,
//!   `.k2/` excluded): a path that is a loaded doc's file → `file_changed()`;
//!   a folder that holds one → `check_disk()` (cheap stat). A lagged
//!   receiver polls every loaded file (`poll_disk`).
//! - **Its own non-recursive watch** on the folder of every loaded doc under
//!   `.k2/` (`.k2/wiki/**`, `.k2/prds/**`, …), which `fs_live` skips.
//!   Folders are watched while a doc in them is loaded (reference counted).
//!
//! The kit's own temp files (`.<name>.~mp<pid>-<n>.tmp`, `is_write_temp`)
//! are ignored. Markdown and tier-0 docs share this path: for a tier-0
//! doc an outside save is a new version (or, under someone's lease, a
//! conflict copy beside the file), told to every client
//! ([`super::versions`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::Mutex;
use std::time::Duration;

use notify::{Event, EventHandler, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use k2_core::log_debug;
use k2_mpc_base::session::is_write_temp;

const NOTIFY_CHANNEL_BOUND: usize = 256;

struct DroppingHandler {
    tx: SyncSender<notify::Result<Event>>,
    dropped: AtomicUsize,
}

impl DroppingHandler {
    fn new(tx: SyncSender<notify::Result<Event>>) -> Self {
        Self { tx, dropped: AtomicUsize::new(0) }
    }
}

impl EventHandler for DroppingHandler {
    fn handle_event(&mut self, event: notify::Result<Event>) {
        match self.tx.try_send(event) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                let n = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
                if n == 1 || n.is_power_of_two() {
                    log_debug!("[docs/notify] dropped {n} events (channel full)");
                }
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

fn should_observe(kind: EventKind) -> bool {
    match kind {
        EventKind::Access(_) | EventKind::Other => false,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(_) | EventKind::Any => true,
    }
}

/// Quiet period before a burst of events is handled.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// The `.k2/` folder watch.
pub struct Watch {
    inner: Mutex<Option<Inner>>,
}

struct Inner {
    watcher: RecommendedWatcher,
    /// Watched folder → loaded docs in it.
    dirs: HashMap<PathBuf, usize>,
}

impl Watch {
    /// Start the `.k2/` watcher and its event thread. A watcher that fails to
    /// start leaves `.k2/` docs to the kit's stat backup (logged).
    pub fn start() -> Watch {
        let (tx, rx) = mpsc::sync_channel::<notify::Result<Event>>(NOTIFY_CHANNEL_BOUND);
        let inner = match RecommendedWatcher::new(DroppingHandler::new(tx), notify::Config::default()) {
            Ok(w) => Some(Inner { watcher: w, dirs: HashMap::new() }),
            Err(e) => {
                log_debug!("[docs] WARN: .k2/ watcher failed to start ({e}); the stat backup covers .k2/ docs");
                None
            }
        };
        let _ = std::thread::Builder::new().name("k2-docs-watch".into()).spawn(move || loop {
            let first = match rx.recv() {
                Ok(ev) => ev,
                Err(_) => return,
            };
            let mut paths: HashSet<PathBuf> = HashSet::new();
            let mut take = |ev: notify::Result<Event>| {
                if let Ok(ev) = ev {
                    if should_observe(ev.kind) {
                        paths.extend(ev.paths);
                    }
                }
            };
            take(first);
            loop {
                match rx.recv_timeout(DEBOUNCE) {
                    Ok(ev) => take(ev),
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            changed(paths.iter().map(PathBuf::as_path));
        });
        Watch { inner: Mutex::new(inner) }
    }

    /// A doc under `.k2/` was loaded: watch its folder.
    pub fn watch_k2_file(&self, file: &Path) {
        let Some(dir) = file.parent() else { return };
        let mut g = self.inner.lock().expect("docs watch");
        let Some(inner) = g.as_mut() else { return };
        let n = inner.dirs.entry(dir.to_path_buf()).or_insert(0);
        *n += 1;
        if *n == 1 {
            if let Err(e) = inner.watcher.watch(dir, RecursiveMode::NonRecursive) {
                log_debug!("[docs] WARN: can't watch {} ({e}); the stat backup covers it", dir.display());
            }
        }
    }

    /// A doc under `.k2/` unloaded: drop its folder's watch when it was the
    /// last one there.
    pub fn unwatch_k2_file(&self, file: &Path) {
        let Some(dir) = file.parent() else { return };
        let mut g = self.inner.lock().expect("docs watch");
        let Some(inner) = g.as_mut() else { return };
        if let Some(n) = inner.dirs.get_mut(dir) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                inner.dirs.remove(dir);
                let _ = inner.watcher.unwatch(dir);
            }
        }
    }

    /// Release: drop the watcher (its event thread ends).
    pub fn stop(&self) {
        self.inner.lock().expect("docs watch").take();
    }
}

/// The path as the docs index holds it (canonical), also for a file that
/// is gone (its folder canonicalised).
fn canonical(p: &Path) -> Option<PathBuf> {
    // dunce, as every docs path (`target`, `carry`): `\\?\C:\…` and `C:\…`
    // are never equal, and a loaded doc's path is dunce's.
    if let Ok(c) = dunce::canonicalize(p) {
        return Some(c);
    }
    let dir = dunce::canonicalize(p.parent()?).ok()?;
    Some(dir.join(p.file_name()?))
}

/// Tell the loaded docs at these paths that their files changed.
pub(crate) fn changed<'a>(paths: impl Iterator<Item = &'a Path>) {
    let Ok(rt) = super::runtime() else { return };
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for p in paths {
        if p.file_name().and_then(|n| n.to_str()).is_some_and(is_write_temp) {
            continue;
        }
        let Some(c) = canonical(p) else { continue };
        for (key, is_file) in rt.docs_at(&c) {
            if !seen.insert((key.space.clone(), key.path.clone())) {
                continue;
            }
            // A Markdown doc or a tier-0 doc: the same disk sync (an outside
            // save becomes an attributed change, or a new version).
            let r = if let Some(s) = rt.get(&key) {
                if is_file { s.file_changed() } else { s.check_disk() }
            } else if let Some(b) = rt.get_blob(&key) {
                // A tier-0 save that became a version: open tabs re-read it.
                let r = if is_file { b.file_changed() } else { b.check_disk() };
                if let Some(v) = r.as_ref().ok().and_then(super::versions::disk_version) {
                    super::versions::announce(&key, v);
                }
                r
            } else {
                continue;
            };
            if let Err(e) = r {
                log_debug!("[docs] WARN: disk check of {} failed: {e}", super::host::key_label(&key));
            }
        }
    }
}

/// Feed `FsChanged` (outside `.k2/`) to the loaded docs via the daemon host.
pub fn spawn_fs_changed_listener() {
    crate::host_bridge::host().spawn_fs_changed_listener();
}

/// Whether the docs runtime has been released (stops the FS listener thread).
pub fn is_released() -> bool {
    matches!(super::runtime(), Err(super::Unavailable::Released))
}

/// Feed a batch of changed paths from the daemon's FS watcher into loaded docs.
pub fn notify_fs_changed(paths: &[String]) {
    changed(paths.iter().map(Path::new));
}

/// Handle a lagged FS event receiver by stat-checking every loaded file.
pub fn on_fs_lagged(n: u64) {
    log_debug!("[docs] fs events lagged by {n}; checking every loaded file");
    if let Ok(rt) = super::runtime() {
        rt.poll_disk();
    }
}

impl super::Runtime {
    /// Stat-check every loaded file now (a lagged watcher).
    pub(crate) fn poll_disk(&self) {
        match self.manager.poll_disk() {
            Ok(rows) => {
                for (k, r) in rows {
                    if let Err(e) = r {
                        log_debug!("[docs] WARN: disk check of {} failed: {e}", super::host::key_label(&k));
                    }
                }
            }
            Err(e) => log_debug!("[docs] WARN: poll_disk: {e}"),
        }
        // Tier-0 docs (the kit's `poll_disk` covers text sessions).
        let keys: Vec<k2_mpc_base::store::DocKey> = self.opened.lock().expect("docs opened set").keys().cloned().collect();
        for k in keys {
            if let Some(b) = self.get_blob(&k) {
                match b.check_disk() {
                    Ok(check) => {
                        if let Some(v) = super::versions::disk_version(&check) {
                            super::versions::announce(&k, v);
                        }
                    }
                    Err(e) => log_debug!("[docs] WARN: disk check of {} failed: {e}", super::host::key_label(&k)),
                }
            }
        }
    }
}
