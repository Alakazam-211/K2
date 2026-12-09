//! The pool of loaded sessions: open, find, rename, unload within a memory budget.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard};

use super::awareness::Note;
use super::config::Config;
use super::disk::{self, DiskCheck, Probe, ReadFile};
use super::error::{Result, SessionError};
use super::host::{AuditEvent, Host};
use super::live::{
    planted_merges_by_line, probe_error, DemoteFile, Demotion, RightsChange, Session,
};
use super::pack::{Declined, Pack};
use super::participant::ConnId;
use super::roster::RosterEvent;
use super::tier0::{AnyFile, BlobPack, BlobSession, PackHints, Promotion};
use crate::blob::{BlobError, BlobStore, CheapSet, LockWait, VersionPut};
use crate::store::{DocKey, DocStore, Seq, VersionId, BLOB_DOC_PACK};

/// The type of [`BETWEEN_REOPEN_AND_RELOAD`]'s call.
#[cfg(test)]
type BetweenHook = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(test)]
thread_local! {
    /// Test builds only: a call the next rollback on this thread makes once its store is
    /// reopened and before it reloads the live docs ([`SessionManager::tick`]'s `roll_back`).
    pub(crate) static BETWEEN_REOPEN_AND_RELOAD: BetweenHook = const { std::cell::RefCell::new(None) };
}

/// The engine a new doc is made on ([`OpenOptions::engine`]). A doc's engine is chosen once,
/// when it is made: opening a stored doc loads it on the engine its stamp names, whatever the
/// options say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum DocEngine {
    /// The standard engine (Yrs). The default.
    #[default]
    Standard,
    /// The native engine, a Beta (feature `native`): text file types only, one replica (the
    /// host's), made only while [`super::Config::native_beta`] is on (`MPC-E167` otherwise).
    /// Its keys come from the manager's [`super::NativeKeysFor`]
    /// ([`SessionManager::with_native_keys`]).
    #[cfg(feature = "native")]
    Native,
}

/// How [`SessionManager::open_with`] and [`SessionManager::open_file_with`] open a doc. Start
/// from [`OpenOptions::new`] (the same as [`SessionManager::open`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenOptions {
    /// The engine a doc made by this open runs on; ignored when the doc exists.
    pub engine: DocEngine,
}

impl OpenOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The engine a doc made by this open runs on ([`DocEngine`]).
    pub fn engine(mut self, engine: DocEngine) -> Self {
        self.engine = engine;
        self
    }
}

/// Returned by [`SessionManager::stats`] (for the host's doctor/status).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PoolStats {
    pub loaded: usize,
    /// Sum of the loaded sessions' estimates.
    pub estimated_bytes: u64,
    pub budget_bytes: u64,
    /// Sessions unloaded since the manager started (idle or over budget).
    pub unloaded_total: u64,
    /// Tier 0: loaded blob docs (not in `loaded`; a few KiB each, outside the budget).
    pub blob_sessions: usize,
    /// Tier 0: blobs and their bytes in the blob store (0 without one), and the bytes no
    /// version references (collectable after the grace period).
    pub blob_count: u64,
    pub blob_bytes: u64,
    pub blob_unreferenced_bytes: u64,
}

/// Returned by [`SessionManager::tick`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct TickReport {
    /// Connections closed for being idle (as [`SessionManager::expire_idle`]).
    pub left: Vec<(DocKey, ConnId, String)>,
    /// Docs whose file was written back.
    pub written: Vec<DocKey>,
    /// Docs that merged an outside edit found by the stat backup, at that version (for a
    /// tier-0 blob doc: the version the save, or its merge, became).
    pub ingested: Vec<(DocKey, Seq)>,
    /// Sessions unloaded (as [`SessionManager::unload_idle`]).
    pub unloaded: usize,
    /// Per-doc failures (a disk error: write-back retries on the next tick).
    pub errors: Vec<(DocKey, SessionError)>,
    /// Tier 0: leases that ran out, with their holder.
    pub leases_expired: Vec<(DocKey, String)>,
    /// Tier 0, and a live keyed doc that isn't a table: outside saves that conflicted (doc,
    /// the new current version, the conflict copy written, if any).
    pub conflicts: Vec<(DocKey, Seq, Option<PathBuf>)>,
    /// Versions cut after quiet following edits.
    pub versions_cut: Vec<(DocKey, VersionId)>,
    /// Versions removed by retention, over every doc.
    pub versions_thinned: usize,
    /// Revert records that left the revert window, over every doc.
    pub reverts_dropped: u64,
    /// Tier 0, and a live keyed doc that isn't a table: conflict copies deleted after
    /// [`super::Config::conflict_copy_keep_ms`]: only copies the kit recorded,
    /// still holding exactly their version's bytes, whose version isn't named.
    pub conflict_copies_removed: Vec<(DocKey, PathBuf)>,
    /// Native docs (feature `native`): the engine's cuts this tick ran, at most one from the
    /// cut queue and any a clean unload made ([`Config::native_cut_queue`]). Not the history's
    /// versions ([`TickReport::versions_cut`]).
    pub native_cuts: Vec<NativeCut>,
    /// Native docs due a cut that waits: not idle yet, inside the duty gap after the last cut,
    /// or behind the one cut a tick runs.
    pub native_cuts_deferred: usize,
    /// What returning freed memory to the OS did, right after this tick's queued cut (`None`:
    /// no cut was made): the host's release ([`Config::release`]) when it set one, else the
    /// kit's own. An unload's cut reports its own ([`NativeCut::released`]).
    pub memory_released: Option<super::MemoryRelease>,
    /// What returning freed memory to the OS did after this tick wrote a doc back (v0.24,
    /// [`Config::release_after_write_ms`]): `None` when it wrote nothing, when this tick's
    /// cut already released, or inside the interval since the last such release.
    pub memory_released_after_write: Option<super::MemoryRelease>,
}

/// Why a native doc's cut ran ([`NativeCut`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeCutWhy {
    /// Its changes since its last cut reached its cadence ([`super::CutCadence::due`]), or it
    /// is a large uncut doc: run when the host was idle.
    Cadence,
    /// A clean unload, or a host's close ([`SessionManager::close`]): the doc was leaving
    /// memory.
    Unload,
    /// Forced (twice its cadence, or its bytes past the engine's budget): run while editing
    /// went on, within the duty.
    Forced,
}

/// How a native doc's cut ended ([`NativeCut`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeCutOutcome {
    /// Cut: the store holds its new generation.
    Done,
    /// Refused for now (changes not yet committed, `MPC-E524`, or another live instance of the
    /// doc, `MPC-E525`): it stays queued and is tried again after the duty gap.
    Refused,
}

#[cfg(feature = "native")]
impl NativeCutWhy {
    fn of(w: super::cut_queue::CutWhy) -> Self {
        use super::cut_queue::CutWhy;
        match w {
            CutWhy::Cadence => NativeCutWhy::Cadence,
            CutWhy::Unload => NativeCutWhy::Unload,
            CutWhy::Forced => NativeCutWhy::Forced,
        }
    }
}

#[cfg(feature = "native")]
impl NativeCutOutcome {
    fn of(o: super::cut_queue::CutOutcome) -> Self {
        use super::cut_queue::CutOutcome;
        match o {
            CutOutcome::Done => NativeCutOutcome::Done,
            CutOutcome::Refused => NativeCutOutcome::Refused,
        }
    }
}

/// A native doc's cut, as a tick reports it ([`TickReport::native_cuts`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NativeCut {
    /// The doc.
    pub key: DocKey,
    /// Its measured wall time, ms.
    pub ms: u64,
    /// Its changes since its last cut when it ran.
    pub tail: u64,
    /// Why it ran.
    pub why: NativeCutWhy,
    /// How it ended.
    pub outcome: NativeCutOutcome,
    /// Over [`super::CutQueueSettings::slow_ms`] (also an [`AuditEvent::NativeCutSlow`]).
    pub slow: bool,
    /// What returning freed memory to the OS did after the cut ([`Config::release`], else the
    /// kit's own): a queued cut's right after it, an unload's once the unloaded doc was
    /// dropped. `None` for a cut that wasn't made.
    pub released: Option<super::MemoryRelease>,
}

struct Pool {
    store: Option<Arc<DocStore>>,
    sessions: HashMap<DocKey, Arc<Session>>,
    blob_sessions: HashMap<DocKey, Arc<BlobSession>>,
    unloaded_total: u64,
    /// Notes waiting when a session unloaded, text included, for its next session
    /// ([`Session::adopt_notes`]: a purge goes through a session, which adopts them first, so it
    /// reaches them; delivery checks read access and the hold). Bounded: per doc as any waiting
    /// notes, [`PARKED_TEXT_MAX`] of text in all, [`PARKED_DOCS_MAX`] docs. Gone at a restart.
    parked: HashMap<DocKey, HashMap<String, Vec<Note>>>,
    /// The host-wide cut queue ([`super::cut_queue`], [`Config::native_cut_queue`]): one per
    /// manager, and a host runs one manager per process, so one native cut runs at a time on
    /// the host. Keyed by the doc's store id, which a rename keeps.
    cut_queue: super::cut_queue::CutQueue<crate::store::DocId>,
    /// Cuts clean unloads made since the last tick, and the unloads' cut errors, for its
    /// report.
    unload_cuts: Vec<NativeCut>,
    unload_cut_errors: Vec<(DocKey, SessionError)>,
}

/// The most docs [`Pool::parked`] keeps notes for; past it the doc whose latest note is oldest
/// goes, with an [`AuditEvent::OutsideOverride`] (`notes_dropped`).
const PARKED_DOCS_MAX: usize = 1024;
/// The most note text [`Pool::parked`] holds, all docs together: a quarter of the default memory
/// budget, for sessions that are otherwise gone. Past it the oldest notes lose their text (the
/// fact stays, and says so).
const PARKED_TEXT_MAX: usize = 64 << 20;

/// Owns the loaded sessions of one store. One per process; thread-safe. A host runs one
/// manager per process: the native engine's cut queue ([`Config::native_cut_queue`]) is per
/// manager, so its one-cut-at-a-time rule holds for the host only then.
///
/// A session is **unloadable** when it has no connections and nobody else holds its
/// `Arc` (only the pool does). Unloading never loses anything: every change is already
/// durable (with grouped commits, [`crate::store::CommitDurability::Grouped`], an unload is a
/// barrier: it makes the group durable first). Unloadable sessions go when idle for [`Config::idle_unload_ms`]
/// ([`SessionManager::unload_idle`]) and, least recently used first, whenever the pool's
/// estimate is over [`Config::memory_budget_bytes`] (checked on every open).
///
/// Lock order: the pool, then a session. Opening holds the pool lock while it loads.
pub struct SessionManager {
    host: Arc<dyn Host>,
    config: Arc<Config>,
    pool: Mutex<Pool>,
    blobs: Option<Arc<BlobStore>>,
    /// Where native docs' keys come from (feature `native`; none: a native doc is refused,
    /// `MPCE-E566`).
    keys: super::live::KeysSource,
    /// What the sessions tell the cut queue: native commits and the docs they found due.
    cut_inbox: Arc<super::cut_queue::NativeCutInbox>,
    /// The host's clock, which the store holds weakly to bound a group's wait (grouped
    /// commits, [`crate::store::CommitDurability::Grouped`]).
    _clock: Arc<crate::store::StoreClock>,
    /// When the last release after a write-back ran (host clock; `None`: not yet), for
    /// [`Config::release_after_write_ms`].
    write_release_ms: Mutex<Option<u64>>,
}

impl SessionManager {
    /// A manager over `store`, with `config`. Its [`Config::store`] becomes `store`'s own
    /// settings ([`DocStore::settings`]): the store was opened with them, so that is what
    /// [`SessionManager::config`] (and `capabilities` from it) reports.
    pub fn new(store: Arc<DocStore>, host: Arc<dyn Host>, mut config: Config) -> Self {
        // what the store was opened with, whatever the config said (`Config::store`)
        config.store = store.settings();
        let cut_queue = super::cut_queue::CutQueue::new(config.native_cut_queue);
        let clock: Arc<crate::store::StoreClock> = {
            let host = host.clone();
            Arc::new(move || host.now_ms())
        };
        store.set_clock(Arc::downgrade(&clock));
        Self {
            host,
            config: Arc::new(config),
            pool: Mutex::new(Pool {
                cut_queue,
                unload_cuts: Vec::new(),
                unload_cut_errors: Vec::new(),
                parked: HashMap::new(),
                store: Some(store),
                sessions: HashMap::new(),
                blob_sessions: HashMap::new(),
                unloaded_total: 0,
            }),
            blobs: None,
            keys: super::live::KeysSource::default(),
            cut_inbox: Arc::default(),
            _clock: clock,
            write_release_ms: Mutex::new(None),
        }
    }

    /// Native docs' keys come from `keys` (feature `native`): asked when a native doc is made
    /// or loaded, per doc. Without it, every native doc is refused (`MPCE-E566`
    /// `store_secret_missing`) and nothing is written.
    #[cfg(feature = "native")]
    pub fn with_native_keys(mut self, keys: Arc<dyn super::NativeKeysFor>) -> Self {
        self.keys = super::live::KeysSource::new(keys);
        self
    }

    /// Tier 0: serve blob docs from `blobs` (whose index must be in this manager's store).
    pub fn with_blob_store(mut self, blobs: Arc<BlobStore>) -> Self {
        self.blobs = Some(blobs);
        self
    }

    /// The blob store, if one was given.
    pub fn blob_store(&self) -> Option<&Arc<BlobStore>> {
        self.blobs.as_ref()
    }

    /// The config the manager was made with, its store's settings as they were then
    /// ([`SessionManager::new`]). [`SessionManager::config_now`] has them as they are now.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// [`SessionManager::config`] with the store's settings as they are now
    /// ([`DocStore::settings`]: its commit durability after
    /// [`SessionManager::set_commit_durability`]), so `capabilities` from it lists the store as
    /// it runs. On a released manager, [`SessionManager::config`].
    pub fn config_now(&self) -> Config {
        let mut c = (*self.config).clone();
        if let Ok(pool) = self.pool() {
            if let Some(store) = &pool.store {
                c.store = store.settings();
            }
        }
        c
    }

    fn pool(&self) -> Result<MutexGuard<'_, Pool>> {
        self.pool
            .lock()
            .map_err(|_| SessionError::Broken("session pool lock poisoned by a panic".into()))
    }

    /// The session for `key`: already loaded, loaded from the store, or (when the store has
    /// no doc there) created from `initial_bytes`, decoded by `pack` and imported as
    /// [`super::IMPORT_PID`] with an import version. Errors: [`SessionError::Declined`] for
    /// a file the pack declines (with the reason), [`SessionError::NotFound`] when there is
    /// neither a stored doc nor bytes, [`SessionError::PackMismatch`] when the stored doc
    /// belongs to another pack.
    pub fn open(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        initial_bytes: Option<&[u8]>,
    ) -> Result<Arc<Session>> {
        self.open_with(pack, key, initial_bytes, &OpenOptions::default())
    }

    /// [`SessionManager::open`] with options: a doc it makes (from `initial_bytes`) is made on
    /// `opts.engine`. A stored doc opens on the engine its stamp names, whatever `opts` says.
    /// `DocEngine::Native` (feature `native`) with [`Config::native_beta`] off is refused before anything is
    /// read or made ([`SessionError::NativeBetaOff`], `MPC-E167`).
    pub fn open_with(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        initial_bytes: Option<&[u8]>,
        opts: &OpenOptions,
    ) -> Result<Arc<Session>> {
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        if pool.blob_sessions.contains_key(key) {
            return Err(SessionError::PackMismatch {
                stored: BLOB_DOC_PACK.to_owned(),
                pack: pack.schema().name.to_owned(),
            });
        }
        if let Some(s) = pool.sessions.get(key) {
            let name = pack.schema().name;
            if s.schema_name() != name {
                return Err(SessionError::PackMismatch {
                    stored: s.schema_name().to_owned(),
                    pack: name.to_owned(),
                });
            }
            return Ok(s.clone());
        }
        let session = match store.find(key)? {
            Some(id) => Session::load(
                self.host.clone(),
                self.config.clone(),
                pack,
                store,
                id,
                &self.keys,
            )?,
            None => match initial_bytes {
                Some(b) => {
                    self.check_engine_choice(opts)?;
                    Session::import(
                        self.host.clone(),
                        self.config.clone(),
                        pack,
                        store,
                        key.clone(),
                        b,
                        &self.keys,
                        opts.engine,
                    )?
                }
                None => return Err(SessionError::NotFound(key.clone())),
            },
        };
        if let Some(b) = &self.blobs {
            session.set_blob_store(b.clone());
        }
        session.set_cut_inbox(self.cut_inbox.clone());
        let s = Arc::new(session);
        if let Some(notes) = pool.parked.remove(key) {
            s.adopt_notes(notes);
        }
        pool.sessions.insert(key.clone(), s.clone());
        self.enforce_budget(&mut pool, Some(key));
        Ok(s)
    }

    /// Like [`SessionManager::open`], for a doc that lives in a file, which the session then
    /// keeps in sync (see `docs/SESSIONS.md`, "Disk sync"). The host resolves and jails
    /// `path`; the kit checks again that it is a regular file (not a folder or a device)
    /// inside `root` with no link at any component below the root (links under the root are
    /// never followed, wherever they point; `docs/SESSIONS.md`, "Paths under the root"), and
    /// refuses it otherwise ([`SessionError::BadPath`]), with nothing read.
    ///
    /// - A doc not stored yet is imported from the file (it must exist).
    /// - A stored doc is loaded and reconciled: an edit made to the file while the doc
    ///   wasn't loaded is merged in as an outside edit, and changes the file never got (a
    ///   crash before write-back) are written soon. A file that is gone opens `Missing`.
    /// - Opening and closing an untouched file never writes it.
    pub fn open_file(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<Arc<Session>> {
        self.open_file_with(pack, key, path, root, &OpenOptions::default())
    }

    /// [`SessionManager::open_file`] with options: a doc it imports from the file is made on
    /// `opts.engine` ([`SessionManager::open_with`]'s rules).
    pub fn open_file_with(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
        opts: &OpenOptions,
    ) -> Result<Arc<Session>> {
        // An error's paths, as the host may show them (inside the root, relative)
        self.open_file_in(pack, key, path, root, opts)
            .map_err(|e| e.redacted(root))
    }

    /// The engine a create asks for, against the Beta switch: the native engine only while
    /// [`Config::native_beta`] is on ([`SessionError::NativeBetaOff`], `MPC-E167`, before
    /// anything is read or made).
    fn check_engine_choice(&self, opts: &OpenOptions) -> Result<()> {
        #[cfg(feature = "native")]
        if opts.engine == DocEngine::Native
            && !self.config.native_beta
            && !crate::beta_plant::planted("beta-gate-open")
        {
            return Err(SessionError::NativeBetaOff);
        }
        let _ = opts;
        Ok(())
    }

    fn open_file_in(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
        opts: &OpenOptions,
    ) -> Result<Arc<Session>> {
        let root = std::fs::canonicalize(root)
            .ok()
            .filter(|r| r.is_dir())
            .ok_or_else(|| {
                SessionError::BadPath(format!("root {} is not a folder", root.display()))
            })?;
        // opened beneath the root, no link followed at any component: the hard-link check and
        // the read go through this handle
        let mut opened = open_beneath(path, &root)?;
        let s = {
            let pool = self.pool()?;
            let store = pool.store.clone().ok_or(SessionError::Released)?;
            let loaded = pool.sessions.contains_key(key) || store.find(key)?.is_some();
            drop(pool);
            if loaded {
                drop(opened);
                self.open_with(pack, key, None, opts)?
            } else {
                // refused before the file is read
                self.check_engine_choice(opts)?;
                let Some(f) = opened.as_mut() else {
                    return Err(SessionError::NotFound(key.clone()));
                };
                let real = f.real.clone();
                let bytes = match disk::read(f, self.config.disk_read_max_bytes) {
                    Ok(ReadFile::Bytes(b, _)) => b,
                    Ok(ReadFile::TooLarge(n)) => {
                        return Err(SessionError::Declined(Declined {
                            code: "too_large",
                            message: format!(
                                "file is {n} bytes; live editing reads up to {}",
                                self.config.disk_read_max_bytes
                            ),
                        }))
                    }
                    Err(e) => return Err(SessionError::Disk(format!("{}: {e}", real.display()))),
                };
                self.open_with(pack, key, Some(&bytes), opts)?
            }
        };
        // outside the pool lock (file I/O); our handle keeps the session from unloading
        s.attach_file(path, &root)?;
        Ok(s)
    }

    /// The host's clock tick (every second or so): closes idle connections, runs the disk
    /// stat backup and due write-backs, and unloads idle sessions (writing back first).
    /// Time is [`super::Host::now_ms`], like every other timer in the kit.
    ///
    /// The tick's calls wait in the prompt lane: the docs' locks and the store's writer turn
    /// are handed to it ahead of agents (`fair.rs`).
    pub fn tick(&self) -> Result<TickReport> {
        crate::fair::in_prompt_lane(|| self.tick_steps())
    }

    fn tick_steps(&self) -> Result<TickReport> {
        timed!(Tick);
        // grouped commits: a store that failed at the disk is reopened, and every live doc
        // reloaded, before anything else runs
        self.roll_back()?;
        let mut rep = TickReport {
            left: self.expire_idle()?,
            ..TickReport::default()
        };
        self.flush_rosters();
        for (k, s) in self.loaded()? {
            let history = {
                timed!(TickHistory);
                s.history_tick()
            };
            match history {
                Ok(h) => {
                    if let Some(v) = h.cut {
                        rep.versions_cut.push((k.clone(), v));
                    }
                    rep.versions_thinned += h.thinned;
                    rep.reverts_dropped += h.reverts_dropped;
                }
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => rep.errors.push((k.clone(), e)),
            }
            let disk = {
                timed!(TickDisk);
                s.disk_tick()
            };
            match disk {
                Ok((check, written)) => {
                    match check {
                        Some(DiskCheck::Ingested { version }) => {
                            rep.ingested.push((k.clone(), version))
                        }
                        // a keyed doc's outside save over the kit's write: kept both
                        Some(DiskCheck::Conflict { version, copy, .. }) => {
                            rep.ingested.push((k.clone(), version));
                            rep.conflicts.push((k.clone(), version, copy));
                        }
                        _ => {}
                    }
                    if written {
                        rep.written.push(k.clone());
                    }
                }
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => rep.errors.push((k.clone(), e)),
            }
            // a keyed doc's conflict copies past their keep (as tier 0's below)
            match s.copies_tick() {
                Ok(removed) => {
                    for p in removed {
                        rep.conflict_copies_removed.push((k.clone(), p));
                    }
                }
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => rep.errors.push((k, e)),
            }
        }
        for (k, s) in self.loaded_blobs()? {
            match s.tick() {
                Ok(t) => {
                    match t.check {
                        Some(DiskCheck::Ingested { version } | DiskCheck::Merged { version }) => {
                            rep.ingested.push((k.clone(), version))
                        }
                        Some(DiskCheck::Conflict { version, copy, .. }) => {
                            rep.ingested.push((k.clone(), version));
                            rep.conflicts.push((k.clone(), version, copy));
                        }
                        _ => {}
                    }
                    if t.written {
                        rep.written.push(k.clone());
                    }
                    for p in t.copies_removed {
                        rep.conflict_copies_removed.push((k.clone(), p));
                    }
                    if let Some(pid) = t.expired {
                        rep.leases_expired.push((k, pid));
                    }
                }
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => rep.errors.push((k, e)),
            }
        }
        // the native cut queue: after everything else, before the idle unloads (whose clean
        // unload cuts a doc on its way out)
        #[cfg(feature = "native")]
        self.run_cut_queue(&mut rep)?;
        self.release_after_write(&mut rep);
        rep.unloaded = self.unload_idle()?;
        let mut pool = self.pool()?;
        rep.native_cuts.append(&mut pool.unload_cuts);
        rep.errors.append(&mut pool.unload_cut_errors);
        rep.native_cuts_deferred = pool.cut_queue.queued();
        // grouped commits: a group that has waited its time is made durable (`group.rs`)
        if let Some(store) = pool.store.clone() {
            drop(pool);
            store.tick_group()?;
        }
        Ok(rep)
    }

    /// The native cut queue's step in a tick ([`Config::native_cut_queue`]): the docs the
    /// sessions found due since the last tick join the queue, and at most one cut runs, when the
    /// queue hands one out (idle, or forced; outside the duty gap). The cut runs under its
    /// session's lock, not the pool's; its wall time is measured and reported, and after a cut
    /// the allocator is asked to return freed memory to the OS.
    #[cfg(feature = "native")]
    fn run_cut_queue(&self, rep: &mut TickReport) -> Result<()> {
        use super::cut_queue::CutOutcome;
        use super::live::CutRun;
        // the plant: the tick never runs the queue
        if crate::beta_plant::planted("tick-skips-queue") {
            return Ok(());
        }
        let now = self.host.now_ms();
        let (id, session) = {
            let mut pool = self.pool()?;
            for d in self.cut_inbox.take() {
                pool.cut_queue.enqueue(d.doc, d.why, d.tail, d.at_ms);
            }
            let Some(id) = pool.cut_queue.next(now, self.cut_inbox.last_commit_ms()) else {
                return Ok(());
            };
            let session = pool
                .sessions
                .iter()
                .find(|(_, s)| s.store_doc_id() == id)
                .map(|(k, s)| (k.clone(), s.clone()));
            (id, session)
        };
        let Some((key, s)) = session else {
            // not loaded: its unload cut it, or the doc is gone
            let mut pool = self.pool()?;
            pool.cut_queue.ran(id, 0, CutOutcome::Done);
            pool.cut_queue.forget(&id);
            return Ok(());
        };
        let started = std::time::Instant::now();
        let run = s.cut_now();
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let outcome = match run {
            CutRun::Refused { .. } => CutOutcome::Refused,
            _ => CutOutcome::Done,
        };
        let ran = self.pool()?.cut_queue.ran(id, ms, outcome);
        let tail = match run {
            CutRun::NothingSince => return Ok(()),
            CutRun::Failed { error } => {
                rep.errors.push((key, error));
                return Ok(());
            }
            CutRun::Cut { tail } | CutRun::Refused { tail } => tail,
        };
        let Some(ran) = ran else {
            return Ok(());
        };
        let released = (outcome == CutOutcome::Done)
            .then(|| crate::memory::release_with(self.config.release.as_ref()));
        rep.memory_released = released;
        let cut = NativeCut {
            key,
            ms,
            tail,
            why: NativeCutWhy::of(ran.why),
            outcome: NativeCutOutcome::of(ran.outcome),
            slow: ran.slow,
            released,
        };
        self.report_cut(rep, cut);
        Ok(())
    }

    /// A native cut in `rep`, and a slow one also as an audit event.
    #[cfg(feature = "native")]
    fn report_cut(&self, rep: &mut TickReport, cut: NativeCut) {
        if cut.slow {
            self.host.on_event(&AuditEvent::NativeCutSlow {
                key: cut.key.clone(),
                ms: cut.ms,
                tail: cut.tail,
            });
        }
        rep.native_cuts.push(cut);
    }

    /// A host's close of a native doc (`close`, `close_where`): its cut, as a clean unload's
    /// ([`SessionManager::unload_cut`]). Returns whether the cut was made.
    #[cfg(feature = "native")]
    fn close_cut(&self, pool: &mut Pool, key: &DocKey, s: &Session) -> bool {
        // the plant: a host's close doesn't cut
        if crate::beta_plant::planted("close-skips-cut") {
            return false;
        }
        self.unload_cut(pool, key, s)
    }

    /// After a doc left memory with its cut made (an unload, a host's close), once its session
    /// is out of the pool: the release of the memory it freed ([`Config::release`], else the
    /// kit's own), recorded on that cut ([`NativeCut::released`]).
    #[cfg(feature = "native")]
    fn release_after_leaving(&self, pool: &mut Pool) {
        // the plant: a cut on the way out releases nothing
        if crate::beta_plant::planted("unload-release-skipped") {
            return;
        }
        let r = crate::memory::release_with(self.config.release.as_ref());
        if let Some(c) = pool.unload_cuts.last_mut() {
            c.released = Some(r);
        }
    }

    /// A clean unload's cut of a native doc (`unload`): before its session closes, counted
    /// against the cut queue's duty, its entry dropped from the queue; reported at the next
    /// tick. Returns whether the cut was made (the caller releases the freed memory once the
    /// session is dropped).
    #[cfg(feature = "native")]
    fn unload_cut(&self, pool: &mut Pool, key: &DocKey, s: &Session) -> bool {
        use super::live::CutRun;
        // the plant: an unload doesn't cut
        if crate::beta_plant::planted("unload-skips-cut") {
            return false;
        }
        let started = std::time::Instant::now();
        let run = s.unload_cut();
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (tail, outcome) = match run {
            CutRun::NothingSince => return false,
            CutRun::Failed { error } => {
                pool.unload_cut_errors.push((key.clone(), error));
                return false;
            }
            CutRun::Cut { tail } => (tail, NativeCutOutcome::Done),
            CutRun::Refused { tail } => (tail, NativeCutOutcome::Refused),
        };
        pool.cut_queue.forget(&s.store_doc_id());
        pool.cut_queue.ran_outside(self.host.now_ms(), ms);
        let slow = ms > self.config.native_cut_queue.slow_ms();
        if slow {
            self.host.on_event(&AuditEvent::NativeCutSlow {
                key: key.clone(),
                ms,
                tail,
            });
        }
        pool.unload_cuts.push(NativeCut {
            key: key.clone(),
            ms,
            tail,
            why: NativeCutWhy::Unload,
            outcome,
            slow,
            released: None,
        });
        outcome == NativeCutOutcome::Done
    }

    fn loaded_blobs(&self) -> Result<Vec<(DocKey, Arc<BlobSession>)>> {
        Ok(self
            .pool()?
            .blob_sessions
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect())
    }

    // ----- tier 0: blob docs -----

    fn blobs(&self) -> Result<Arc<BlobStore>> {
        self.blobs.clone().ok_or(SessionError::NoBlobStore)
    }

    /// Tier 0: the blob doc at `key`, already loaded, loaded from the store, or (when the
    /// store has none) created from the bytes `initial` yields, streamed into the blob store
    /// (outside the pool lock) and imported as [`super::IMPORT_PID`]. Errors as
    /// [`SessionManager::open`]; a text doc at `key` is [`SessionError::PackMismatch`];
    /// [`SessionError::NoBlobStore`] without [`SessionManager::with_blob_store`].
    pub fn open_blob(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        initial: Option<&mut dyn Read>,
    ) -> Result<Arc<BlobSession>> {
        let blobs = self.blobs()?;
        if let Some(s) = self.loaded_or_stored_blob(&pack, key)? {
            return Ok(s);
        }
        let src = initial.ok_or_else(|| SessionError::NotFound(key.clone()))?;
        let put = blobs.put_version(
            &key.space,
            None,
            src,
            LockWait::Wait,
            &CheapSet::none(),
            &PackHints(&*pack),
        )?;
        let out = self.import_blob(pack, key, &put, None);
        // the put no longer waits: referenced by the doc's first version, or given up
        blobs.finish(&key.space, put);
        out
    }

    fn loaded_or_stored_blob(
        &self,
        pack: &Arc<dyn BlobPack>,
        key: &DocKey,
    ) -> Result<Option<Arc<BlobSession>>> {
        let blobs = self.blobs()?;
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        if let Some(s) = pool.blob_sessions.get(key) {
            return Ok(Some(s.clone()));
        }
        if let Some(s) = pool.sessions.get(key) {
            return Err(SessionError::PackMismatch {
                stored: s.schema_name().to_owned(),
                pack: BLOB_DOC_PACK.to_owned(),
            });
        }
        let Some(id) = store.find(key)? else {
            return Ok(None);
        };
        let s = Arc::new(BlobSession::load(
            self.host.clone(),
            self.config.clone(),
            blobs,
            pack.clone(),
            store,
            id,
        )?);
        pool.blob_sessions.insert(key.clone(), s.clone());
        Ok(Some(s))
    }

    fn import_blob(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        put: &VersionPut,
        from_file: Option<super::disk::FileStat>,
    ) -> Result<Arc<BlobSession>> {
        // someone may have created it while we uploaded: theirs wins, ours is collected
        if let Some(s) = self.loaded_or_stored_blob(&pack, key)? {
            return Ok(s);
        }
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        let s = Arc::new(BlobSession::import(
            self.host.clone(),
            self.config.clone(),
            self.blobs()?,
            pack,
            store,
            key.clone(),
            put,
            from_file,
        )?);
        pool.blob_sessions.insert(key.clone(), s.clone());
        Ok(s)
    }

    /// Tier 0: like [`SessionManager::open_blob`] for a file the session then keeps in sync
    /// (`docs/SESSIONS.md`, "Tier 0"). Path rules as [`SessionManager::open_file`]. A new
    /// doc is imported from the file (streamed; a file over the blob limit is
    /// `Declined { code: "too_large" }`); a stored doc is reconciled with the file.
    pub fn open_blob_file(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<Arc<BlobSession>> {
        // An error's paths, as the host may show them (inside the root, relative)
        self.open_blob_file_in(pack, key, path, root)
            .map_err(|e| e.redacted(root))
    }

    fn open_blob_file_in(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<Arc<BlobSession>> {
        let blobs = self.blobs()?;
        let root = std::fs::canonicalize(root)
            .ok()
            .filter(|r| r.is_dir())
            .ok_or_else(|| {
                SessionError::BadPath(format!("root {} is not a folder", root.display()))
            })?;
        // opened beneath the root, no link followed at any component: the hard-link check and
        // the import read go through this handle
        let opened = open_beneath(path, &root)?;
        let s = match self.loaded_or_stored_blob(&pack, key)? {
            Some(s) => s,
            None => {
                let Some(mut f) = opened else {
                    return Err(SessionError::NotFound(key.clone()));
                };
                let stat = f.stat;
                let put = match blobs.put_version(
                    &key.space,
                    None,
                    &mut f.file,
                    LockWait::Wait,
                    &CheapSet::none(),
                    &PackHints(&*pack),
                ) {
                    Ok(p) => p,
                    Err(BlobError::TooLarge { limit }) => {
                        return Err(SessionError::Declined(Declined {
                            code: "too_large",
                            message: format!("file is over the {limit}-byte blob limit"),
                        }))
                    }
                    Err(e) => return Err(e.into()),
                };
                let out = self.import_blob(pack, key, &put, Some(stat));
                // the put no longer waits: referenced by the doc's first version, or given up
                blobs.finish(&key.space, put);
                out?
            }
        };
        s.attach_file(path, &root)?;
        Ok(s)
    }

    /// **Tier 0 → text** (v0.9.2): the blob doc at `key`, whose file now reads as text,
    /// becomes a text doc of `pack` with the **same key and doc id**, keeping its history
    /// (`docs/SESSIONS.md`, "Tier 0 → text"). The host calls it when `open_file` with a
    /// text pack says [`SessionError::PackMismatch`] with `stored: "kit:blob"` and the file
    /// now decodes; rights are the host's to check first (as for
    /// [`SessionManager::delete_doc`]).
    ///
    /// The blob doc is loaded and reconciled with the file (path rules as
    /// [`SessionManager::open_blob_file`]: a save made since is a version first) and written
    /// back; then, under its lock, every version is decoded by `pack`, oldest first. Each
    /// one that decodes becomes a text version (an import chain: one change per version
    /// whose text differs from the one before, by its author at its time, `via` and
    /// `on_behalf_of` as recorded, the approval carried); one that doesn't, or that was
    /// purged, stays in the doc's **tier-0 history** ([`Session::tier0_log`]). One store
    /// transaction switches the doc: a crash before it leaves the blob doc as it was. Then
    /// the blob session closes ([`AuditEvent::Promoted`] names its connections) and the
    /// text session opens on the file. Returns it and what each version became.
    ///
    /// Errors (nothing changed): [`SessionError::NotFound`]; [`SessionError::NativeNoTier0`]
    /// when the doc at `key` is on the native engine (a Beta; exit 4, as `PackMismatch`);
    /// [`SessionError::PackMismatch`] when the doc at `key` isn't a blob doc; [`SessionError::Leased`] while anyone holds
    /// the lease; [`SessionError::Declined`] when the current version doesn't decode (the
    /// pack's reason); [`SessionError::Disk`] when the file can't be written back first;
    /// [`SessionError::NoBlobStore`].
    pub fn promote_blob_file(
        &self,
        pack: Arc<dyn super::Pack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<(Arc<Session>, Promotion)> {
        self.stored_blob_doc(key)?;
        let blob = self.open_blob_file(Arc::new(AnyFile), key, path, root)?;
        let done = self.promote_loaded(&pack, key, &blob)?;
        Ok((self.open_file(pack, key, path, root)?, done))
    }

    /// [`SessionManager::promote_blob_file`] for a blob doc without a file.
    pub fn promote_blob(
        &self,
        pack: Arc<dyn super::Pack>,
        key: &DocKey,
    ) -> Result<(Arc<Session>, Promotion)> {
        self.stored_blob_doc(key)?;
        let blob = self.open_blob(Arc::new(AnyFile), key, None)?;
        let done = self.promote_loaded(&pack, key, &blob)?;
        Ok((self.open(pack, key, None)?, done))
    }

    /// `NotFound` / `PackMismatch` unless the store holds a blob doc at `key`.
    fn stored_blob_doc(&self, key: &DocKey) -> Result<()> {
        self.blobs()?;
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        let meta = store.meta(id)?;
        // a native doc's key: in the Beta it doesn't move to or from tier 0
        if crate::engine::native_stamp(&meta.engine)
            && !crate::beta_plant::planted("native-promotes")
        {
            return Err(SessionError::NativeNoTier0 { verb: "promote" });
        }
        if meta.pack != BLOB_DOC_PACK {
            return Err(SessionError::PackMismatch {
                stored: meta.pack,
                pack: BLOB_DOC_PACK.to_owned(),
            });
        }
        Ok(())
    }

    /// Promote the loaded blob session `blob` and take it out of the pool. Holds the pool
    /// lock throughout (pool, then session: the lock order), so no `open_blob` hands out
    /// the closing session meanwhile.
    fn promote_loaded(
        &self,
        pack: &Arc<dyn super::Pack>,
        key: &DocKey,
        blob: &Arc<BlobSession>,
    ) -> Result<Promotion> {
        let mut pool = self.pool()?;
        let done = blob.promote(pack)?;
        if pool
            .blob_sessions
            .get(key)
            .is_some_and(|s| Arc::ptr_eq(s, blob))
        {
            pool.blob_sessions.remove(key);
        }
        Ok(done)
    }

    /// **Text → tier 0**: the live text doc at `key`, whose file the host now opens at tier 0
    /// (its pack moved the name to not-text, say), becomes a blob doc with the **same key and
    /// doc id**, keeping its history (`docs/SESSIONS.md`, "Text → tier 0"). The mirror of
    /// [`SessionManager::promote_blob_file`]. The host calls it when `open_blob_file` says
    /// [`SessionError::PackMismatch`] with `stored` a text pack; rights are the host's to check
    /// first (as for [`SessionManager::delete_doc`]). `pack` is the text doc's pack (to load it
    /// when it isn't loaded), `to` the blob pack the tier-0 doc opens with.
    ///
    /// Path rules as [`SessionManager::open_blob_file`]. The text doc is never taken through
    /// its own disk path, so an outside save is never merged by lines on the way out:
    ///
    /// - every text version becomes a tier-0 version holding exactly what its `file_at` gave,
    ///   and the live doc's final state becomes the current version (a change the file never
    ///   got, unwritten or left by a process that stopped before its write-back, included),
    ///   written to the file by the tier-0 session (`Demotion::written`; retried on `tick` when
    ///   the file can't be written);
    /// - when the file was saved from outside since the last sync, tier 0's keep-both rule:
    ///   its bytes are current, the live state a version and a conflict copy;
    /// - the change log is kept as the live log ([`BlobSession::live_log`]); the text doc's
    ///   other rows go, in the same store transaction (if the process stops before it, the text
    ///   doc is left as it was);
    /// - the text session closes ([`AuditEvent::Demoted`] names its connections, reason
    ///   [`super::DEMOTED`]), and the blob session opens on the file. Later opens are tier 0.
    ///
    /// A doc already tier 0 is a no-op (the returned `Demotion`'s `already`). Errors (nothing
    /// changed):
    /// [`SessionError::NotFound`]; [`SessionError::PackMismatch`] when the doc's pack isn't
    /// `pack`; [`SessionError::Declined`] `not_text` for a structured doc or a pack with a
    /// carrier, `too_large` for a file over the blob limit; [`SessionError::NoBlobStore`]; a
    /// disk or store error.
    pub fn demote_text_file(
        &self,
        pack: Arc<dyn Pack>,
        to: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<(Arc<BlobSession>, Demotion)> {
        // An error's paths, as the host may show them (inside the root, relative)
        self.demote_text_file_in(pack, to, key, path, root)
            .map_err(|e| e.redacted(root))
    }

    fn demote_text_file_in(
        &self,
        pack: Arc<dyn Pack>,
        to: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<(Arc<BlobSession>, Demotion)> {
        let blobs = self.blobs()?;
        if self.tier0_already(key)? {
            let s = self.open_blob_file_in(to, key, path, root)?;
            return Ok((s, Demotion::already(key.clone())));
        }
        let root_c = std::fs::canonicalize(root)
            .ok()
            .filter(|r| r.is_dir())
            .ok_or_else(|| {
                SessionError::BadPath(format!("root {} is not a folder", root.display()))
            })?;
        // refused before anything is opened, as `open_file` refuses it
        probe_beneath(path, &root_c)?;
        // the planted fault "demote merges by line": the file is taken in through the text
        // doc's own disk path first (an outside save merged by lines), then demoted
        let text = if planted_merges_by_line() {
            let s = self.open_file(pack, key, path, root)?;
            let _ = s.file_changed();
            s
        } else {
            self.open(pack, key, None)?
        };
        // the file as it is now, opened beneath the root: the demotion reads it through this
        // handle
        let file = DemoteFile {
            root: root_c.clone(),
            file: open_beneath(path, &root_c)?,
        };
        let mut done = self.demote_loaded(key, &text, &blobs, &*to, Some(&file))?;
        drop(file);
        drop(text);
        let blob = self.open_blob_file_in(to, key, path, root)?;
        // the live state, when the file doesn't hold it yet (a failure is the session's disk
        // error; its tick retries)
        done.written = blob.write_back_now().unwrap_or(false);
        Ok((blob, done))
    }

    /// [`SessionManager::demote_text_file`] for a text doc without a file (one that lives in
    /// a file is refused, [`SessionError::BadPath`]: demote it with its file).
    pub fn demote_text(
        &self,
        pack: Arc<dyn Pack>,
        to: Arc<dyn BlobPack>,
        key: &DocKey,
    ) -> Result<(Arc<BlobSession>, Demotion)> {
        let blobs = self.blobs()?;
        if self.tier0_already(key)? {
            return Ok((
                self.open_blob(to, key, None)?,
                Demotion::already(key.clone()),
            ));
        }
        let text = self.open(pack, key, None)?;
        let done = self.demote_loaded(key, &text, &blobs, &*to, None)?;
        drop(text);
        Ok((self.open_blob(to, key, None)?, done))
    }

    /// Whether the doc at `key` is tier 0 already (loaded or stored); `NotFound` without one.
    fn tier0_already(&self, key: &DocKey) -> Result<bool> {
        let pool = self.pool()?;
        if pool.blob_sessions.contains_key(key) {
            return Ok(true);
        }
        if pool.sessions.contains_key(key) {
            return Ok(false);
        }
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        drop(pool);
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        Ok(store.meta(id)?.pack == BLOB_DOC_PACK)
    }

    /// Demote the loaded text session `text` and take it out of the pool. Holds the pool lock
    /// throughout (pool, then session: the lock order), so no `open` hands out the closing
    /// session meanwhile.
    fn demote_loaded(
        &self,
        key: &DocKey,
        text: &Arc<Session>,
        blobs: &BlobStore,
        to: &dyn BlobPack,
        file: Option<&DemoteFile>,
    ) -> Result<Demotion> {
        let mut pool = self.pool()?;
        let done = text.demote(blobs, to, file)?;
        if pool.sessions.get(key).is_some_and(|s| Arc::ptr_eq(s, text)) {
            pool.sessions.remove(key);
        }
        // a text doc's waiting outside-save notes mean nothing at tier 0
        pool.parked.remove(key);
        Ok(done)
    }

    /// **Switch** the text doc at `key` to the standard engine (Yrs), by `by` (the acting pid,
    /// for attribution and audit). The kit doesn't check who asks: the host checks the owner
    /// first. The contract is in `docs/SESSIONS.md`, "Switching a doc's engine": under the
    /// doc's session lock (calls on the doc wait), the doc is rebuilt on the other engine with
    /// its history and blame kept, written in one store transaction with the old engine's copy
    /// kept, read back and checked through the ordinary load, then its session closes
    /// ([`super::ENGINE_SWITCHED`]; [`AuditEvent::EngineSwitched`]) and the next open loads the
    /// new engine. The old copy stays until [`SessionManager::confirm_switch`] or
    /// [`SessionManager::revert_switch`]. A doc on the standard engine already: a no-op
    /// ([`super::Switched`]'s `already`). Never gated by the Beta.
    ///
    /// Errors (nothing changed, the session open): [`SessionError::NotFound`];
    /// [`SessionError::PackMismatch`]; [`SessionError::Declined`] `not_text` for a tier-0 doc,
    /// a structured doc or a pack with a carrier; `MPC-E193` while a switch is pending;
    /// `MPCE-E566` without the doc's keys; `MPC-E191` while another live instance holds the doc
    /// or its file can't be written at its head; `MPC-E192` when the check found a difference
    /// (the doc restored, on its old engine). A doc on the native engine needs a build with it
    /// (`MPC-E169`).
    pub fn switch_to_standard(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        by: &str,
        opts: &super::SwitchOptions,
    ) -> Result<super::Switched> {
        self.switch_engine(pack, key, by, opts, false)
    }

    /// [`SessionManager::switch_to_standard`]'s mirror: **switch** the text doc at `key` to the
    /// native engine (a Beta), by `by`. Only while [`Config::native_beta`] is on (`MPC-E196`
    /// otherwise); text roots only (`MPC-E162`); its live text within the native engine's cap
    /// (`MPC-E909`). The doc keeps its id, so its keys are the ones the host gives for it. A
    /// build without the native engine has the Beta off: refused `MPC-E196`.
    pub fn switch_to_native(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        by: &str,
        opts: &super::SwitchOptions,
    ) -> Result<super::Switched> {
        self.switch_engine(pack, key, by, opts, true)
    }

    fn switch_engine(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        by: &str,
        opts: &super::SwitchOptions,
        to_native: bool,
    ) -> Result<super::Switched> {
        self.text_only(key)?;
        let s = self.open(pack, key, None)?;
        let done = s.switch_engine(to_native, by, opts)?;
        if !done.already {
            self.drop_switched(key, &s)?;
        }
        Ok(done)
    }

    /// **Revert** the pending engine switch of the text doc at `key`, by `by` (the host checks
    /// the owner): the doc goes back to its old engine, its old copy put back byte for byte
    /// when nothing changed since the switch, else with the changes made since carried onto it
    /// (their blame kept), checked as a switch is. Its session closes
    /// ([`super::ENGINE_SWITCHED`]; [`AuditEvent::EngineSwitchReverted`]) and the next open
    /// loads the old engine. Errors (nothing changed): `MPC-E194` with nothing pending;
    /// `MPC-E195` for an old copy on the native engine on a build without it; `MPC-E191`;
    /// `MPC-E192` (the doc still switched, its old copy still parked); as for a switch.
    pub fn revert_switch(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        by: &str,
    ) -> Result<super::Reverted> {
        self.text_only(key)?;
        let s = self.open(pack, key, None)?;
        let done = s.revert_engine_switch(by)?;
        self.drop_switched(key, &s)?;
        Ok(done)
    }

    /// **Confirm** the pending engine switch of the doc at `key`, by `by` (the host checks the
    /// owner): its old copy is dropped, in one store transaction. Needs no load and no keys,
    /// and works on a doc edited since the switch. A loaded doc's is done under its lock.
    /// Nothing pending: a no-op ([`super::Confirmed::already`]).
    /// [`SessionError::NotFound`] without a doc at `key`.
    pub fn confirm_switch(&self, key: &DocKey, by: &str) -> Result<super::Confirmed> {
        let pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        // the pool's lock is held while the doc isn't loaded: no open loads it meanwhile
        let c = match pool.sessions.get(key).cloned() {
            Some(s) => {
                drop(pool);
                s.confirm_engine_switch()?
            }
            None => store.switch_confirm(id)?,
        };
        if !c.already {
            self.host.on_event(&AuditEvent::EngineSwitchConfirmed {
                key: key.clone(),
                by: by.to_owned(),
                dropped_bytes: c.dropped_bytes,
            });
        }
        Ok(super::Confirmed {
            key: key.clone(),
            already: c.already,
            dropped_rows: c.dropped_rows,
            dropped_bytes: c.dropped_bytes,
        })
    }

    /// The engine of the doc at `key`, and its pending switch if any. No load: its meta and its
    /// switch's marker. [`SessionError::NotFound`] without a doc at `key`.
    pub fn engine_info(&self, key: &DocKey) -> Result<super::EngineInfo> {
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        let meta = store.meta(id)?;
        let pending = match store.switch_marker(id)? {
            None => None,
            Some(m) => {
                let mut changes_since = 0u64;
                store.scan_changes(id, |c| {
                    if c.seq > m.head {
                        changes_since += 1;
                    }
                    c.seq > m.head
                })?;
                Some(super::PendingSwitch {
                    from: super::live::engine_of(&m.from.engine, m.from.format),
                    at_ms: m.at_ms,
                    by: m.by,
                    head_at_switch: m.head,
                    changes_since,
                    parked_bytes: m.parked_bytes,
                    verified: m.verified,
                })
            }
        };
        Ok(super::EngineInfo {
            engine: super::live::engine_of(&meta.engine, meta.engine_format),
            pending,
        })
    }

    /// The keys of every doc with a pending engine switch (Settings; the rollback runbook:
    /// confirm or revert each before going back to an older release).
    pub fn pending_switches(&self) -> Result<Vec<DocKey>> {
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        Ok(store.pending_switches()?)
    }

    /// The doc at `key` is a text doc (a tier-0 doc is declined `not_text`, as a demotion of
    /// one is); [`SessionError::NotFound`] without one.
    fn text_only(&self, key: &DocKey) -> Result<()> {
        if self.tier0_already(key)? {
            return Err(SessionError::Declined(Declined {
                code: "not_text",
                message: "a tier-0 doc isn't live text: its engine isn't switched".into(),
            }));
        }
        Ok(())
    }

    /// After a switch or a revert closed `s`: out of the pool (the next open loads the doc
    /// again, on its engine now), and out of the cut queue.
    fn drop_switched(&self, key: &DocKey, s: &Arc<Session>) -> Result<()> {
        let mut pool = self.pool()?;
        if pool.sessions.get(key).is_some_and(|x| Arc::ptr_eq(x, s)) {
            pool.sessions.remove(key);
        }
        #[cfg(feature = "native")]
        pool.cut_queue.forget(&s.store_doc_id());
        Ok(())
    }

    /// The loaded blob doc for `key`, if any (never loads).
    pub fn get_blob(&self, key: &DocKey) -> Option<Arc<BlobSession>> {
        self.pool().ok()?.blob_sessions.get(key).cloned()
    }

    /// Run the stat check ([`Session::check_disk`]) on every loaded session with a file now,
    /// whatever the poll interval. Returns what each found.
    pub fn poll_disk(&self) -> Result<Vec<(DocKey, Result<DiskCheck>)>> {
        let mut out = Vec::new();
        for (k, s) in self.loaded()? {
            if matches!(s.file_path(), Ok(Some(_))) {
                out.push((k, s.check_disk()));
            }
        }
        Ok(out)
    }

    fn loaded(&self) -> Result<Vec<(DocKey, Arc<Session>)>> {
        Ok(self
            .pool()?
            .sessions
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect())
    }

    /// Push the roster of the doc `conn` is in to it ([`Session::subscribe_roster`]): a full
    /// snapshot first, then deltas. [`SessionError::NotJoined`] when no loaded doc has it.
    pub fn subscribe_roster(&self, conn: ConnId) -> Result<Receiver<RosterEvent>> {
        let s = self
            .loaded()?
            .into_iter()
            .map(|(_, s)| s)
            .find(|s| s.has_conn(conn))
            .ok_or(SessionError::NotJoined { conn })?;
        s.subscribe_roster(conn)
    }

    /// Deliver every loaded doc's roster events that are due
    /// ([`super::Config::roster_interval_ms`]). Cheap when nobody subscribes: call it on a
    /// timer at least that often (`tick` calls it too). Returns how many docs it looked at.
    /// After a tick that wrote a doc back ([`TickReport::written`]): the release of freed
    /// memory ([`Config::release`], else the kit's own), once per
    /// [`Config::release_after_write_ms`] at most, and not when this tick's cut already ran it
    /// (v0.24). A write-back encodes and renders the whole doc; a Yrs doc makes no cut, so
    /// without this nothing returns what it freed.
    fn release_after_write(&self, rep: &mut TickReport) {
        let every = self.config.release_after_write_ms;
        if every == 0 || rep.written.is_empty() || rep.memory_released.is_some() {
            return;
        }
        // the plant: a write-back's tick releases nothing
        if crate::beta_plant::planted("write-release-skipped") {
            return;
        }
        let now = self.host.now_ms();
        let mut last = self
            .write_release_ms
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| now.saturating_sub(t) < every) {
            return;
        }
        *last = Some(now);
        drop(last);
        rep.memory_released_after_write =
            Some(crate::memory::release_with(self.config.release.as_ref()));
    }

    pub fn flush_rosters(&self) -> usize {
        let Ok(sessions) = self.loaded() else {
            return 0;
        };
        let n = sessions.len();
        for (_, s) in sessions {
            // an unloaded or closed session has no subscribers left
            let _ = s.flush_roster();
        }
        n
    }

    /// The loaded session for `key`, if any (never loads).
    pub fn get(&self, key: &DocKey) -> Option<Arc<Session>> {
        self.pool().ok()?.sessions.get(key).cloned()
    }

    /// Rename a doc (`mv`): moves its store record, and the loaded session if there is one.
    pub fn rekey(&self, old: &DocKey, new: DocKey) -> Result<()> {
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        if let Some(s) = pool.blob_sessions.get(old).cloned() {
            s.rekey(new.clone())?;
            pool.blob_sessions.remove(old);
            pool.blob_sessions.insert(new, s);
            return Ok(());
        }
        if let Some(s) = pool.sessions.get(old).cloned() {
            s.rekey(new.clone())?;
            pool.sessions.remove(old);
            pool.sessions.insert(new, s);
            return Ok(());
        }
        if let Some(notes) = pool.parked.remove(old) {
            pool.parked.insert(new.clone(), notes);
        }
        let id = store
            .find(old)?
            .ok_or_else(|| SessionError::NotFound(old.clone()))?;
        store.rekey(id, new)?;
        Ok(())
    }

    /// The keys of every loaded doc, text and tier 0, sorted by space then path. Never
    /// loads anything. (Empty if the pool is broken, as after a panic inside it.)
    pub fn loaded_keys(&self) -> Vec<DocKey> {
        let Ok(pool) = self.pool() else {
            return Vec::new();
        };
        let mut keys: Vec<DocKey> = pool
            .sessions
            .keys()
            .chain(pool.blob_sessions.keys())
            .cloned()
            .collect();
        keys.sort_by(|a, b| (&a.space, &a.path).cmp(&(&b.space, &b.path)));
        keys
    }

    /// The host's periodic rights re-check over every loaded doc, text and tier
    /// 0: each session's `recheck_rights` ([`Session::recheck_rights`],
    /// [`BlobSession::recheck_rights`]), so participants who lost read leave. Returns each
    /// pid whose rights changed, with its doc, sorted by doc. A session that fails is
    /// skipped and reported as [`AuditEvent::RecheckFailed`]; one that closed meanwhile
    /// (unloaded, released, deleted) is simply skipped. Never loads anything.
    pub fn recheck_rights(&self) -> Vec<(DocKey, RightsChange)> {
        let (text, blobs) = match (self.loaded(), self.loaded_blobs()) {
            (Ok(t), Ok(b)) => (t, b),
            _ => return Vec::new(),
        };
        let mut done: Vec<(DocKey, Result<Vec<RightsChange>>)> = text
            .into_iter()
            .map(|(k, s)| (k, s.recheck_rights()))
            .chain(blobs.into_iter().map(|(k, s)| (k, s.recheck_rights())))
            .collect();
        done.sort_by(|a, b| (&a.0.space, &a.0.path).cmp(&(&b.0.space, &b.0.path)));
        let mut out = Vec::new();
        for (key, r) in done {
            match r {
                Ok(changes) => out.extend(changes.into_iter().map(|c| (key.clone(), c))),
                Err(
                    SessionError::Unloaded
                    | SessionError::Released
                    | SessionError::Deleted
                    | SessionError::Closed { .. },
                ) => {}
                Err(e) => self.host.on_event(&AuditEvent::RecheckFailed {
                    key,
                    error: e.to_string(),
                }),
            }
        }
        out
    }

    /// Close the live session of the doc at `key` (text or tier 0) now, **even with members**:
    /// the host switched its file type off, for instance. Nothing acknowledged is lost: a pending
    /// write-back is written first. Every roster subscription gets [`RosterEvent::Closed`] as its
    /// last event, the host gets [`AuditEvent::SessionClosed`] naming the connections, and every
    /// later call on the closed session, `file_changed` included, fails with
    /// [`SessionError::Closed`] (`reason`, the host's code). Outside saves are no longer merged:
    /// the session is out of the pool, so `tick` no longer reaches it; the next open takes a
    /// save made meanwhile in as an ordinary outside save. Waiting outside-save notes are kept
    /// for that open, as on an unload. A native doc with changes since its last cut is cut first,
    /// as on a clean unload (counted against the cut queue's duty, reported at the next tick).
    /// The kit doesn't remember the close: opening again is the host's decision. Returns whether
    /// a session was loaded.
    pub fn close(&self, key: &DocKey, reason: &'static str) -> Result<bool> {
        let mut pool = self.pool()?;
        if let Some(s) = pool.sessions.remove(key) {
            // a native doc leaving memory is cut first, as on a clean unload
            #[cfg(feature = "native")]
            let cut = self.close_cut(&mut pool, key, &s);
            let waiting = s.close_by_host(reason);
            self.park_notes(&mut pool, key, waiting);
            // then the release, as on a clean unload
            drop(s);
            #[cfg(feature = "native")]
            if cut {
                self.release_after_leaving(&mut pool);
            }
            Self::barrier(&pool, "close")?;
            return Ok(true);
        }
        if let Some(s) = pool.blob_sessions.remove(key) {
            s.close_by_host(reason);
            Self::barrier(&pool, "close")?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Make every change so far durable now ([`crate::store::CommitDurability::Grouped`]): one
    /// commit that waits for the disk when a group is waiting; nothing to do at
    /// [`crate::store::CommitDurability::Immediate`] (the default), where every change is
    /// durable when its call returns. What an agent that must know its change survived asks
    /// for.
    pub fn flush(&self) -> Result<()> {
        self.roll_back()?;
        let pool = self.pool()?;
        if pool.store.is_none() {
            return Err(SessionError::Released);
        }
        Self::barrier(&pool, "flush")
    }

    /// Change when the store's commits reach the disk, now, with no restart
    /// ([`crate::store::CommitDurability`]: a host's "every change on disk" or "grouped
    /// saves"). Every change before the call is made durable first, as by
    /// [`SessionManager::flush`], so [`SessionManager::durable_through`] is at least the
    /// store's commits before the call when it returns; every change after it is made under
    /// `commit`: at `Immediate` each is durable when its call returns
    /// ([`crate::session::EditResult::durable`]); grouped, they group under the new bounds from
    /// the next change. A change in flight on another thread commits wholly under the setting
    /// it began with; none commits under a half-made one. The same setting again is a flush.
    /// [`SessionManager::config_now`] (and `capabilities` from it) then lists the new setting.
    /// Refused [`SessionError::Released`] on a released manager, and `MPC-E526`
    /// `store_recovering` (exit 1: retry after the next [`SessionManager::tick`]) while a
    /// commit that failed at the disk waits for the store's reopen; on any refusal the setting
    /// is as it was.
    pub fn set_commit_durability(&self, commit: crate::store::CommitDurability) -> Result<()> {
        let pool = self.pool()?;
        let store = pool.store.as_ref().ok_or(SessionError::Released)?;
        store.set_commit_durability(commit)?;
        Ok(())
    }

    /// How many of the store's commits since its open are on disk
    /// ([`DocStore::durable_through`]): an abrupt stop or a power loss keeps at least these.
    /// Equal to [`DocStore::commits`] at [`crate::store::CommitDurability::Immediate`].
    pub fn durable_through(&self) -> Result<u64> {
        let pool = self.pool()?;
        let store = pool.store.as_ref().ok_or(SessionError::Released)?;
        Ok(store.durable_through())
    }

    /// Grouped commits, after a commit failed at the disk ([`DocStore::rollback_pending`]):
    /// the store reopened at its durable prefix, [`AuditEvent::StoreRolledBack`], and every
    /// live doc reloaded from it ([`AuditEvent::RolledBack`] each; a tier-0 doc is closed
    /// before the reopen and reloads at its next open). Until then the store refuses every transaction. Nothing to do
    /// otherwise.
    fn roll_back(&self) -> Result<()> {
        let mut pool = self.pool()?;
        let Some(store) = pool.store.clone() else {
            return Ok(());
        };
        if !store.rollback_pending() {
            return Ok(());
        }
        // the tier-0 sessions close first, while the store still refuses every transaction:
        // closed after the reopen, a call between the reopen and their close would read or
        // write a doc that holds what the store lost (a close's write-back is refused then too,
        // so no file is written from a lost version). The plant `rollback-closes-blobs-late`
        // closes them after the reloads
        let late = crate::beta_plant::planted("rollback-closes-blobs-late");
        if !late {
            Self::close_rolled_back_blobs(&mut pool);
        }
        store.reopen_in_place()?;
        self.host.on_event(&AuditEvent::StoreRolledBack {
            error: "a commit failed at the disk".into(),
        });
        // test builds: a call made between the reopen and the reloads (as another thread's
        // can be: the docs' calls don't take the pool lock), refused by each doc's rollback
        // epoch until its reload (`store/group.rs`)
        #[cfg(test)]
        if let Some(f) = BETWEEN_REOPEN_AND_RELOAD.with(|h| h.borrow_mut().take()) {
            f();
        }
        // the plant: the live docs keep what the store lost
        if !crate::beta_plant::planted("rollback-keeps-live-docs") {
            for s in pool.sessions.values() {
                s.reload_rolled_back();
            }
        }
        if late {
            Self::close_rolled_back_blobs(&mut pool);
        }
        Ok(())
    }

    /// Grouped commits, a commit failed at the disk ([`SessionManager::roll_back`]): every
    /// tier-0 session closes; its doc reloads at its next open.
    fn close_rolled_back_blobs(pool: &mut Pool) {
        for (_, s) in pool.blob_sessions.drain() {
            s.close(SessionError::Broken(
                "a commit failed at the disk; the doc reloads at its next open".into(),
            ));
        }
    }

    /// A barrier (grouped commits, [`crate::store::CommitDurability::Grouped`]): every commit
    /// so far made durable, before a doc leaves memory or the store is let go.
    fn barrier(pool: &Pool, name: &str) -> Result<()> {
        if let Some(store) = &pool.store {
            store.flush_barrier(name)?;
        }
        Ok(())
    }

    /// [`SessionManager::close`] for every loaded doc `pick` names, given its key and its pack
    /// (the text pack's schema name, or [`BLOB_DOC_PACK`] for a tier-0 doc). Returns the keys
    /// closed, sorted by space then path.
    pub fn close_where(
        &self,
        reason: &'static str,
        pick: impl Fn(&DocKey, &str) -> bool,
    ) -> Result<Vec<DocKey>> {
        let mut pool = self.pool()?;
        let mut keys: Vec<DocKey> = pool
            .sessions
            .iter()
            .filter(|(k, s)| pick(k, s.schema_name()))
            .map(|(k, _)| k.clone())
            .chain(
                pool.blob_sessions
                    .keys()
                    .filter(|k| pick(k, BLOB_DOC_PACK))
                    .cloned(),
            )
            .collect();
        keys.sort_by(|a, b| (&a.space, &a.path).cmp(&(&b.space, &b.path)));
        for k in &keys {
            if let Some(s) = pool.sessions.remove(k) {
                #[cfg(feature = "native")]
                let cut = self.close_cut(&mut pool, k, &s);
                let waiting = s.close_by_host(reason);
                self.park_notes(&mut pool, k, waiting);
                drop(s);
                #[cfg(feature = "native")]
                if cut {
                    self.release_after_leaving(&mut pool);
                }
            } else if let Some(s) = pool.blob_sessions.remove(k) {
                s.close_by_host(reason);
            }
        }
        if !keys.is_empty() {
            Self::barrier(&pool, "close")?;
        }
        Ok(keys)
    }

    /// Delete the doc at `key` (text or tier 0) for good: a loaded session is closed first
    /// (its participants get [`AuditEvent::DocDeleted`]; later calls on it fail with
    /// [`SessionError::Deleted`]), then every kit row of the doc is erased in one store
    /// transaction ([`DocStore::delete_doc`]: a blob doc's blob references are released,
    /// so blob GC removes unreferenced blobs after its grace). The file on disk, if any,
    /// and the host's table are the host's: the kit neither writes nor removes them.
    /// [`SessionError::NotFound`] when there is no doc at `key`. On a store error nothing is
    /// erased (the closed session reopens on the next `open`).
    pub fn delete_doc(&self, key: &DocKey) -> Result<()> {
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        // a doc another engine wrote is refused, as on open (MPC-E520), before anything
        // closes; the store checks again in its transaction (v0.10.1)
        DocStore::check_owned(&store.meta(id)?).map_err(engine_refusal)?;
        pool.parked.remove(key);
        if let Some(s) = pool.sessions.remove(key) {
            s.close_deleted();
        }
        if let Some(s) = pool.blob_sessions.remove(key) {
            s.close_deleted();
        }
        store
            .delete_doc(id, self.host.now_ms())
            .map_err(engine_refusal)?;
        // the doc's chunked versions' segments, once their rows are gone (a failure leaves
        // files no row names, which `gc` removes)
        if let Ok(blobs) = self.blobs() {
            let _ = blobs.remove_doc_segments(&key.space, id);
        }
        Ok(())
    }

    /// Delete every doc in `space`, as [`SessionManager::delete_doc`] does: loaded sessions
    /// close first, then one store transaction erases them all
    /// ([`DocStore::delete_space`]). The space's blob key stays
    /// ([`BlobStore::purge_space_key`] destroys it and every blob in the space at once).
    /// Returns the keys deleted.
    pub fn delete_space(&self, space: &str) -> Result<Vec<DocKey>> {
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        // a space holding a doc another engine wrote is refused whole (MPC-E520), before
        // anything closes; the store checks again in its transaction (v0.10.1)
        store.check_space_owned(space).map_err(engine_refusal)?;
        let in_space = |k: &DocKey| k.space == space;
        pool.parked.retain(|k, _| !in_space(k));
        let text: Vec<DocKey> = pool
            .sessions
            .keys()
            .filter(|k| in_space(k))
            .cloned()
            .collect();
        for k in text {
            if let Some(s) = pool.sessions.remove(&k) {
                s.close_deleted();
            }
        }
        let blobs: Vec<DocKey> = pool
            .blob_sessions
            .keys()
            .filter(|k| in_space(k))
            .cloned()
            .collect();
        for k in blobs {
            if let Some(s) = pool.blob_sessions.remove(&k) {
                s.close_deleted();
            }
        }
        let gone = store
            .delete_space_ids(space, self.host.now_ms())
            .map_err(engine_refusal)?;
        // the docs' chunked versions' segments, once their rows are gone, in the same step (a
        // failure leaves files no row names, which `gc` removes)
        if let Ok(blobs) = self.blobs() {
            if !planted_leaves_segments() {
                for (id, _) in &gone {
                    let _ = blobs.remove_doc_segments(space, *id);
                }
            }
        }
        Ok(gone.into_iter().map(|(_, k)| k).collect())
    }

    /// Close idle connections in every loaded session ([`Session::expire_idle`]).
    /// Returns the connections that left, with doc and pid. Driven by the host's clock.
    pub fn expire_idle(&self) -> Result<Vec<(DocKey, ConnId, String)>> {
        let sessions: Vec<(DocKey, Arc<Session>)> = self
            .pool()?
            .sessions
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect();
        let mut out = Vec::new();
        for (k, s) in sessions {
            match s.expire_idle() {
                Ok(gone) => out.extend(gone.into_iter().map(|(c, p)| (k.clone(), c, p))),
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => return Err(e),
            }
        }
        for (k, s) in self.loaded_blobs()? {
            match s.expire_idle() {
                Ok(gone) => out.extend(gone.into_iter().map(|(c, p)| (k.clone(), c, p))),
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    /// Unload sessions unused for [`Config::idle_unload_ms`] that are unloadable (no
    /// participants, no outside handle). Compacts a long log first. Returns how many went.
    pub fn unload_idle(&self) -> Result<usize> {
        let now = self.host.now_ms();
        let mut pool = self.pool()?;
        self.sweep_parked(&mut pool);
        let idle: Vec<DocKey> = pool
            .sessions
            .iter()
            .filter(|(_, s)| {
                Self::unloadable(s)
                    && now.saturating_sub(s.last_used_ms()) >= self.config.idle_unload_ms
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in &idle {
            self.unload(&mut pool, k);
        }
        let idle_blobs: Vec<DocKey> = pool
            .blob_sessions
            .iter()
            .filter(|(_, s)| {
                Arc::strong_count(s) == 1
                    && s.pool_info() == Some(0)
                    && now.saturating_sub(s.last_used_ms()) >= self.config.idle_unload_ms
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in &idle_blobs {
            if let Some(s) = pool.blob_sessions.remove(k) {
                s.close(SessionError::Unloaded);
                pool.unloaded_total += 1;
            }
        }
        Ok(idle.len() + idle_blobs.len())
    }

    /// The kit's production timers (process-wide, [`crate::timers`]): every path's count,
    /// times and p50/p95/p99. Off by default: [`crate::timers::set_enabled`].
    pub fn timers(&self) -> crate::timers::Snapshot {
        crate::timers::snapshot()
    }

    /// Pool totals, for the host's doctor/status.
    pub fn stats(&self) -> Result<PoolStats> {
        let blob = match &self.blobs {
            Some(b) => b.stats()?,
            None => Default::default(),
        };
        let pool = self.pool()?;
        Ok(PoolStats {
            blob_sessions: pool.blob_sessions.len(),
            blob_count: blob.blobs,
            blob_bytes: blob.bytes,
            blob_unreferenced_bytes: blob.unreferenced_bytes,
            loaded: pool.sessions.len(),
            estimated_bytes: pool
                .sessions
                .values()
                .filter_map(|s| s.pool_info())
                .map(|(_, b)| b)
                .sum(),
            budget_bytes: self.config.memory_budget_bytes,
            unloaded_total: pool.unloaded_total,
        })
    }

    /// Process hand-off: write back every file, close every session (handles the host
    /// still holds fail with [`SessionError::Released`]) and drop the kit's store handles. Once the host drops its
    /// own `Arc<DocStore>`, the store file is unlocked for the next process.
    pub fn release(&self) -> Result<()> {
        let mut pool = self.pool()?;
        for (_, s) in pool.sessions.drain() {
            s.close(SessionError::Released, false);
        }
        pool.parked.clear();
        for (_, s) in pool.blob_sessions.drain() {
            s.close(SessionError::Released);
        }
        // the store let go durable (grouped commits)
        let flushed = Self::barrier(&pool, "release");
        pool.store = None;
        flushed
    }

    fn unloadable(s: &Arc<Session>) -> bool {
        // only the pool holds it, and nobody is in it
        Arc::strong_count(s) == 1 && s.pool_info().is_some_and(|(n, _)| n == 0)
    }

    fn unload(&self, pool: &mut Pool, key: &DocKey) {
        if let Some(s) = pool.sessions.remove(key) {
            // a native doc's clean unload cuts it first (pool, then session: the lock order)
            #[cfg(feature = "native")]
            let cut = self.unload_cut(pool, key, &s);
            let waiting = s.close(SessionError::Unloaded, true);
            pool.unloaded_total += 1;
            self.park_notes(pool, key, waiting);
            // the doc's memory is freed once its session goes: then the release, as after a
            // queued cut
            drop(s);
            #[cfg(feature = "native")]
            if cut {
                self.release_after_leaving(pool);
            }
            // the doc leaves memory durable (grouped commits)
            if let Err(e) = Self::barrier(pool, "unload") {
                pool.unload_cut_errors.push((key.clone(), e));
            }
        }
    }

    /// The hold and the total: text past [`Config::outside_note_text_keep_ms`] goes, and the
    /// oldest text past [`PARKED_TEXT_MAX`]; a fact past the revert window goes too.
    fn sweep_parked(&self, pool: &mut Pool) {
        let now = self.host.now_ms();
        let (keep, facts) = (
            self.config.outside_note_text_keep_ms,
            self.config.revert_keep_ms,
        );
        let mut held: Vec<(u64, usize)> = Vec::new();
        let mut total = 0usize;
        for m in pool.parked.values_mut() {
            for q in m.values_mut() {
                q.retain(|n| {
                    n.overwrite
                        .as_ref()
                        .map_or(true, |o| now.saturating_sub(o.at_ms) <= facts)
                });
                for o in q.iter_mut().filter_map(|n| n.overwrite.as_mut()) {
                    if !o.withheld && now.saturating_sub(o.at_ms) > keep {
                        o.strip();
                    }
                    let b = o.text_bytes();
                    if b > 0 {
                        total += b;
                        held.push((o.at_ms, b));
                    }
                }
            }
            m.retain(|_, q| !q.is_empty());
        }
        pool.parked.retain(|_, m| !m.is_empty());
        if total <= PARKED_TEXT_MAX {
            return;
        }
        held.sort_unstable();
        let mut cutoff = 0;
        for (at, b) in held {
            if total <= PARKED_TEXT_MAX {
                break;
            }
            total -= b;
            cutoff = at;
        }
        for o in pool
            .parked
            .values_mut()
            .flat_map(HashMap::values_mut)
            .flatten()
            .filter_map(|n| n.overwrite.as_mut())
            .filter(|o| o.at_ms <= cutoff)
        {
            o.strip();
        }
    }

    /// Keep `waiting` for this doc's next session. Bounded; a drop is audited, never silent.
    fn park_notes(&self, pool: &mut Pool, key: &DocKey, mut waiting: HashMap<String, Vec<Note>>) {
        waiting.retain(|_, q| !q.is_empty());
        if waiting.is_empty() {
            return;
        }
        pool.parked.insert(key.clone(), waiting);
        self.sweep_parked(pool);
        while pool.parked.len() > PARKED_DOCS_MAX {
            let latest = |m: &HashMap<String, Vec<Note>>| {
                m.values()
                    .flatten()
                    .filter_map(|n| n.overwrite.as_ref())
                    .map(|o| o.at_ms)
                    .max()
                    .unwrap_or(0)
            };
            let Some(old) = pool
                .parked
                .iter()
                .min_by_key(|(_, m)| latest(m))
                .map(|(k, _)| k.clone())
            else {
                return;
            };
            let gone = pool
                .parked
                .remove(&old)
                .map_or(0, |m| m.values().map(Vec::len).sum::<usize>());
            self.host.on_event(&AuditEvent::OutsideOverride {
                key: old,
                change: 0,
                rule: "notes_dropped",
                region: format!("{gone} notes"),
                by: None,
                version: None,
            });
        }
    }

    /// While over budget, unload the least recently used unloadable session (never `keep`).
    fn enforce_budget(&self, pool: &mut Pool, keep: Option<&DocKey>) {
        loop {
            let total: u64 = pool
                .sessions
                .values()
                .filter_map(|s| s.pool_info())
                .map(|(_, b)| b)
                .sum();
            if total <= self.config.memory_budget_bytes {
                return;
            }
            let victim = pool
                .sessions
                .iter()
                .filter(|(k, s)| Some(*k) != keep && Self::unloadable(s))
                .min_by_key(|(_, s)| s.last_used_ms())
                .map(|(k, _)| k.clone());
            match victim {
                Some(k) => self.unload(pool, &k),
                None => return, // over budget, but everything loaded is in use
            }
        }
    }
}

/// A file with more than one name (a hard link) isn't opened live: edits
/// through one name would change the others unseen. [`Declined`] `hard_linked`
/// (`MPC-E412`).
fn hard_linked(links: u64) -> Result<()> {
    if links > 1 {
        return Err(SessionError::Declined(Declined {
            code: "hard_linked",
            message: format!(
                "the file has {links} names (hard links); live edits through one would change \
                 the others unseen"
            ),
        }));
    }
    Ok(())
}

/// The file at `path` opened for reading beneath `root` (`disk::open`: no link followed at any
/// component), checked as `open_file` checks it, on the handle: `None` when it is missing;
/// [`SessionError::BadPath`] (`MPC-E411`) for a link anywhere below the root, something that
/// isn't a regular file, or a path outside the root; `Declined` `hard_linked` (`MPC-E412`) when
/// the handle's own stat counts more than one name.
fn open_beneath(path: &Path, root: &Path) -> Result<Option<disk::Opened>> {
    let opened = disk::open(path, root)
        .map_err(|e| SessionError::Disk(format!("{}: {e}", path.display())))?;
    match opened {
        Ok(f) => {
            hard_linked(f.links)?;
            Ok(Some(f))
        }
        Err(Probe::Missing) => Ok(None),
        Err(p) => Err(probe_error(path, &p)),
    }
}

/// [`open_beneath`]'s checks without opening the file (`disk::probe`).
fn probe_beneath(path: &Path, root: &Path) -> Result<()> {
    let probed = disk::probe(path, root)
        .map_err(|e| SessionError::Disk(format!("{}: {e}", path.display())))?;
    match probed {
        Probe::File { links, .. } => hard_linked(links),
        Probe::Missing => Ok(()),
        p => Err(probe_error(path, &p)),
    }
}

/// Whether the planted fault [`crate::differential::ChunkPlant::DeleteSpaceLeavesSegments`] is
/// on (test builds only).
fn planted_leaves_segments() -> bool {
    plant_on!(
        crate::differential::chunk_plant()
            == Some(crate::differential::ChunkPlant::DeleteSpaceLeavesSegments)
    )
}

/// A store's refusal of another engine's doc ([`StoreError::ForeignEngine`]) as the
/// session's, the error opening it gives ([`SessionError::EngineMismatch`], `MPC-E520`); a
/// native doc's on a build without the native engine as its own variant
/// ([`SessionError::NativeEngineMissing`], `MPC-E169`).
fn engine_refusal(e: crate::store::StoreError) -> SessionError {
    match e {
        crate::store::StoreError::ForeignEngine {
            stored,
            stored_format,
        } => SessionError::EngineMismatch {
            stored,
            stored_format,
            engine: crate::engine::ENGINE_NAME.to_owned(),
            engine_format: crate::engine::ENGINE_FORMAT,
        },
        e => e.into(),
    }
}
