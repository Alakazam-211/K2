//! A file or a folder gets a new name: its documents go with it. The one road
//! for the file list's rename and move (`fs_routes`, an App guest's too) and
//! for `doc mv` ([`super::routes`]).
//!
//! The store keeps a document (history, named versions, comments, approvals)
//! under `{workspace id, relative path}`, and a file share names a path too,
//! so each has to be told. [`rename`], in order:
//! 1. the changes of open documents not on disk yet are written; when that
//!    fails the rename is refused, with the file and the document as they were;
//! 2. the file or folder is renamed on disk;
//! 3. every document in it is rekeyed and its tabs are told
//!    (`Runtime::rekey`, the session's `file_moved`); one that can't be puts
//!    everything back, the name on disk too;
//! 4. the file shares follow;
//! 5. all of it waits for the disk once ([`durable`]), before the answer.
//!
//! **A file that isn't a document never waits for the store:** with the store
//! closed, off or damaged the rename goes through, with a WARN line.
//!
//! **Reusing a path starts a fresh history.** An existing store entry at the
//! new name is set aside whole ([`shelf`]), with a log line; entries are never
//! merged or overwritten.
//!
//! **A damaged history never holds a name:** the file or folder is renamed all
//! the same and opens as a new document; its history is set aside, untouched,
//! for repair. Only when the document's own row is the damaged one can't it be
//! set aside (the kit reads that row to move it): it stays under the old name,
//! where a new file can't open live until it is repaired.
//!
//! **What can't come along stays under the old name**, with a log line:
//! another workspace (an any-file document's bytes are stored under its
//! workspace's own key) and another kind of document (`.md` to `.txt`). The
//! file's new place is noted ([`LEFT_NS`]), so the way back, an undo, finds
//! the history again instead of setting it aside.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use k2_core::fs_commands as fsc;
use k2_core::log_debug;
use k2_mpc_base::blob::BlobError;
use k2_mpc_base::session::{DiskState, SessionError, Stay};
use k2_mpc_base::store::{DocKey, DocStore, HostOp, StoreError, BLOB_DOC_PACK};

use super::caller::{self, DocCaller};
use super::host::key_label;
use super::{live, shares, target, Runtime};

/// Host-table namespace: where a file is now (`<workspace id>\0<path>`) to
/// where its history stayed (the same form).
const LEFT_NS: &str = "k2.docs.left";

/// Most files looked up in one renamed folder; documents past it stay under
/// their old names (and the log says so). About 4 s at the limit: 100,000 files
/// take 0.41 s. It goes away once the kit lists the documents under a path,
/// and no file has to be asked about.
const WALK_MAX: usize = 1_000_000;

/// Why a rename didn't happen.
#[derive(Debug)]
pub enum Failed {
    /// The disk refused it.
    Disk(String),
    /// An open document's last changes aren't in its file yet: refused before
    /// anything was renamed. Its path, and why.
    Unsaved(String, SessionError),
    /// A document's history couldn't go along, so the name stayed.
    Docs(SessionError),
}

/// What the file list shows, to a person or an App guest: plain words, never
/// the store's own (those go to the log, [`Failed::log`]).
impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::Disk(e) => f.write_str(e),
            Failed::Unsaved(path, _) => {
                write!(f, "Nothing was renamed, because the last changes in {path} aren't saved to the file yet. They are still in the open document: try again in a moment.")
            }
            Failed::Docs(_) => {
                f.write_str("Nothing was renamed, because the document's saved history couldn't go along just now. Your file is safe and unchanged: try again in a moment.")
            }
        }
    }
}

impl Failed {
    /// The reason in full, for the log.
    fn log(&self, old: &Path) {
        match self {
            Failed::Disk(_) => {}
            Failed::Unsaved(_, e) | Failed::Docs(e) => log_debug!("[docs] WARN: {} keeps its name: {e}", old.display()),
        }
    }
}

/// The file list's rename of `old` to `new_name` in its folder; the new path.
pub fn rename_entry(old: &str, new_name: &str) -> Result<String, String> {
    let Some(folder) = Path::new(old).parent() else { return fsc::rename(old, new_name) };
    let mut path = String::new();
    rename(&caller::owner(), Path::new(old), &folder.join(new_name), || fsc::rename(old, new_name).map(|p| path = p))
        .map_err(|e| e.to_string())?;
    Ok(path)
}

/// The file list's move of `sources` into `destination` (`no_follow`: an App
/// guest's, [`fsc::move_files_no_follow`]).
pub fn move_entries(sources: &[String], destination: &str, no_follow: bool) -> Result<(), String> {
    fsc::move_files_each(sources, destination, no_follow, &mut |from, to, go| {
        rename(&caller::owner(), from, to, go).map(|_| ()).map_err(|e| e.to_string())
    })
}

/// `old` becomes `new` (absolute, a file or a folder) by `on_disk`, documents
/// and file shares included. `who` is present in an open document for the
/// write of its last changes. Answers how many shares moved.
pub fn rename(who: &DocCaller, old: &Path, new: &Path, on_disk: impl FnOnce() -> Result<(), String>) -> Result<usize, Failed> {
    let done = Carry::plan(who, old, new).and_then(|plan| {
        on_disk().map_err(Failed::Disk)?;
        let Some(c) = plan else { return Ok(0) };
        let (store, before) = (c.store.clone(), c.store.commits());
        let moved = c.settle();
        durable(&store, before);
        moved
    });
    done.inspect_err(|e| e.log(old))
}

/// A file or folder was just made at `path` (created, copied, uploaded,
/// extracted, zipped, exported): an existing store entry there is set aside, so
/// the new file starts a fresh history.
pub fn made_new(path: &Path) {
    let Some((rt, store)) = open_store(path) else { return };
    let Some(at) = dunce::canonicalize(path).ok().and_then(Place::of) else { return };
    let before = store.commits();
    let one = |sub: &str, left: &HashMap<String, Vec<u8>>| -> Result<(), SessionError> {
        let (key, abs) = at.file(sub);
        // No history stayed elsewhere for this file either.
        if left.contains_key(&row(&key)) {
            store.host_delete(LEFT_NS, &row(&key))?;
        }
        if store.find(&key)?.is_some() {
            set_aside(&rt, &key, &at.root, &abs)?;
        }
        Ok(())
    };
    let subs = if at.abs.is_dir() { files_in(&at.abs) } else { vec![String::new()] };
    let done = left_rows(&store, &at.space).map_err(SessionError::from).and_then(|left| subs.iter().try_for_each(|sub| one(sub, &left)));
    if let Err(e) = done {
        log_debug!("[docs] WARN: {} is new; its existing store entry isn't set aside: {e}", at.rel);
    }
    durable(&store, before);
}

/// The store returns from a change before it is on disk (grouped commits), and
/// the new name is there already: a power cut in between would leave a history
/// under the old one. So anything changed since `before` is flushed, once for
/// the whole file or folder. A failure is the log's: the changes stand.
fn durable(store: &DocStore, before: u64) {
    if store.commits() == before {
        return;
    }
    if let Err(e) = store.flush() {
        log_debug!("[docs] WARN: a rename's histories wait for the next flush: {e}");
    }
}

/// The running docs runtime and its store; without them, a line saying that
/// `path`'s name changes unseen. Quiet when this server never had a document.
fn open_store(path: &Path) -> Option<(Arc<Runtime>, Arc<DocStore>)> {
    match super::runtime().map(|rt| (rt.store(), rt)) {
        Ok((Some(store), rt)) => Some((rt, store)),
        r => {
            if k2_core::docs_store::store_path().exists() {
                let why = r.err().unwrap_or(super::Unavailable::Released).message();
                log_debug!("[docs] WARN: the document store can't follow the new name {}, if it has a document: {why}", path.display());
            }
            None
        }
    }
}

/// Moves the existing entry at `key`, whole, to its set-aside name ([`shelf`]),
/// which it answers.
fn set_aside(rt: &Runtime, key: &DocKey, root: &Path, abs: &Path) -> Result<DocKey, SessionError> {
    let aside = DocKey { space: key.space.clone(), path: shelf(&key.path) };
    let_go(rt, key, abs)?;
    rt.rekey(key, &aside, &root.join(&aside.path))?;
    log_debug!("[docs] WARN: {} had an existing store entry; it is kept as {}", key_label(key), aside.path);
    Ok(aside)
}

/// A path as the store names it.
struct Place {
    space: String,
    root: PathBuf,
    rel: String,
    abs: PathBuf,
}

impl Place {
    fn of(abs: PathBuf) -> Option<Place> {
        let (space, root) = target::workspace_holding(&abs).ok()?;
        let rel = target::rel_string(&root, &abs).ok()?;
        Some(Place { space, root, rel, abs })
    }

    /// The file `sub` in this folder (`""`: this file itself).
    fn file(&self, sub: &str) -> (DocKey, PathBuf) {
        let (path, abs) = match sub {
            "" => (self.rel.clone(), self.abs.clone()),
            _ => (format!("{}/{sub}", self.rel), self.abs.join(sub)),
        };
        (DocKey { space: self.space.clone(), path }, abs)
    }
}

/// One file with something in the store, under its old or its new name.
struct Doc {
    old: (DocKey, PathBuf),
    new: Option<(DocKey, PathBuf)>,
    /// It has a document.
    has: bool,
    /// That document goes with it.
    comes: bool,
    /// Why its history is damaged.
    damaged: Option<SessionError>,
    /// The history at the new name is this file's own, left there before.
    home: bool,
}

struct Carry<'a> {
    who: &'a DocCaller,
    rt: Arc<Runtime>,
    store: Arc<DocStore>,
    from: Place,
    to: Option<Place>,
    folder: bool,
    docs: Vec<Doc>,
    /// [`LEFT_NS`] of the old workspace.
    left: HashMap<String, Vec<u8>>,
}

impl<'a> Carry<'a> {
    /// What there is to carry, and step 1. `None`: nothing to do with the
    /// store, or the store can't say (logged).
    fn plan(who: &'a DocCaller, old: &Path, new: &Path) -> Result<Option<Carry<'a>>, Failed> {
        // A link isn't the document, the file behind it is, and that one stays.
        let Ok(meta) = std::fs::symlink_metadata(old) else { return Ok(None) };
        if old == new || meta.file_type().is_symlink() {
            return Ok(None);
        }
        let Some((rt, store)) = open_store(new) else { return Ok(None) };
        // The disk's own spelling of the old name; the new one as it is given.
        let Some(from) = dunce::canonicalize(old).ok().and_then(Place::of) else { return Ok(None) };
        let to = new.parent().and_then(|p| dunce::canonicalize(p).ok()).zip(new.file_name()).and_then(|(dir, name)| Place::of(dir.join(name)));
        let mut c = Carry { who, rt, store, from, to, folder: meta.is_dir(), docs: Vec::new(), left: HashMap::new() };
        if let Err(e) = c.find_docs() {
            // An open document must not lose its history; any other file goes on.
            let loaded = c.rt.manager.loaded_keys();
            if loaded.iter().any(|k| k.space == c.from.space && under(&k.path, &c.from.rel).is_some()) {
                return Err(Failed::Docs(e.into()));
            }
            log_debug!("[docs] WARN: {} gets a new name without its document's history, if it has one: {e}", old.display());
            return Ok(None);
        }
        for d in &c.docs {
            if d.has {
                write_now(&c.rt, &d.old.0, who).map_err(|e| Failed::Unsaved(d.old.0.path.clone(), e))?;
            }
            // A tab still open at the new name ends first.
            if let Some((key, abs)) = d.new.as_ref().filter(|(_, abs)| !d.home && std::fs::symlink_metadata(abs).is_err()) {
                if let Err(e) = let_go(&c.rt, key, abs) {
                    log_debug!("[docs] WARN: {} is still open: {e}", key_label(key));
                }
            }
        }
        Ok(Some(c))
    }

    fn find_docs(&mut self) -> Result<(), StoreError> {
        self.left = left_rows(&self.store, &self.from.space)?;
        let subs = if self.folder { files_in(&self.from.abs) } else { vec![String::new()] };
        for sub in subs {
            let old = self.from.file(&sub);
            let new = self.to.as_ref().map(|t| t.file(&sub));
            let has = self.store.find(&old.0)?.is_some();
            let taken = match &new {
                Some((k, _)) => self.store.find(k)?.is_some(),
                None => false,
            };
            let left = self.left.get(&row(&old.0));
            if !(has || taken || left.is_some()) {
                continue;
            }
            let damaged = if has { self.damage(&old.0) } else { None };
            let comes = has
                && damaged.is_none()
                && new.as_ref().is_some_and(|(k, _)| {
                    k.space == old.0.space && target::tier_now(&k.path).same_kind(target::tier_now(&old.0.path))
                });
            let home = !comes && new.as_ref().is_some_and(|(k, _)| left.is_some_and(|l| *l == row(k).into_bytes()));
            self.docs.push(Doc { old, new, has, comes, damaged, home });
        }
        Ok(())
    }

    /// Whether the document at `key` is damaged where opening it reads (an open
    /// one isn't).
    fn damage(&self, key: &DocKey) -> Option<SessionError> {
        if self.rt.get(key).is_some() || self.rt.get_blob(key).is_some() {
            return None;
        }
        let read = || -> Result<(), StoreError> {
            let Some(id) = self.store.find(key)? else { return Ok(()) };
            match self.store.meta(id)?.pack.as_str() {
                BLOB_DOC_PACK => self.store.blob_versions(id).map(|_| ()),
                _ => self.store.load(id).map(|_| ()),
            }
        };
        read().err().map(SessionError::from).filter(is_damage)
    }

    /// Steps 3 and 4: the name on disk is the new one.
    fn settle(self) -> Result<usize, Failed> {
        let mut done: Vec<(DocKey, DocKey, PathBuf)> = Vec::new();
        let mut rows: Vec<(String, Option<Vec<u8>>)> = Vec::new();
        for d in &self.docs {
            let Some((key, abs)) = &d.new else {
                if d.has {
                    log_debug!("[docs] {} left its workspace; its history stays under the old name", key_label(&d.old.0));
                }
                continue;
            };
            if let Some(why) = &d.damaged {
                log_debug!("[docs] WARN: {} is renamed without its history, which is damaged: {why}", key_label(&d.old.0));
                if let Err(e) = set_aside(&self.rt, &d.old.0, &self.from.root, &d.old.1) {
                    log_debug!("[docs] WARN: it can't be set aside, so it stays under that name and a new file there won't open live until it is repaired: {e}");
                }
            }
            let mut comes = d.comes;
            if let Err(e) = self.settle_one(d, key, abs, &mut done) {
                if d.comes && !is_damage(&e) {
                    return self.put_back(done, e);
                }
                comes = false;
                log_debug!("[docs] WARN: the existing entry at {} isn't set aside: {e}", key_label(key));
            }
            let left = self.left.get(&row(&d.old.0)).filter(|_| !d.home);
            if d.home {
                rows.push((row(&d.old.0), None));
            }
            if d.has && !comes && d.damaged.is_none() {
                log_debug!(
                    "[docs] {} is now {}, where its history can't follow (another workspace, another kind of document, or a damaged one there); it stays under the old name",
                    key_label(&d.old.0),
                    key_label(key)
                );
                rows.push((row(key), Some(row(&d.old.0).into_bytes())));
            } else if let Some(l) = left {
                rows.push((row(&d.old.0), None));
                rows.push((row(key), Some(l.clone())));
            }
        }
        let ops: Vec<HostOp<'_>> = rows
            .iter()
            .map(|(key, v)| match v {
                Some(value) => HostOp::Put { ns: LEFT_NS, key, value },
                None => HostOp::Delete { ns: LEFT_NS, key },
            })
            .collect();
        if !ops.is_empty() {
            if let Err(e) = self.store.host_batch(&ops) {
                log_debug!("[docs] WARN: where {}'s history stayed isn't noted: {e}", self.from.rel);
            }
        }
        Ok(self.move_shares().unwrap_or_else(|e| {
            log_debug!("[docs] WARN: the shares of {}: {e}", self.from.rel);
            0
        }))
    }

    fn settle_one(&self, d: &Doc, key: &DocKey, abs: &Path, done: &mut Vec<(DocKey, DocKey, PathBuf)>) -> Result<(), SessionError> {
        if !d.home && self.store.find(key)?.is_some() {
            let root = &self.to.as_ref().expect("a new name has a place").root;
            let aside = set_aside(&self.rt, key, root, abs)?;
            done.push((key.clone(), aside, abs.to_path_buf()));
        }
        if d.comes {
            self.rt.rekey(&d.old.0, key, abs)?;
            done.push((d.old.0.clone(), key.clone(), d.old.1.clone()));
            file_moved(&self.rt, key, abs);
            // Typed between the first write and the rename: in the file now,
            // not only at the next write-back.
            if let Err(e) = write_now(&self.rt, key, self.who) {
                log_debug!("[docs] WARN: {} has changes its renamed file waits for: {e}", key_label(key));
            }
        }
        Ok(())
    }

    /// A document couldn't be rekeyed: the old name again, on disk and for
    /// every document already done. When the disk doesn't take it back, the
    /// new name stands, with what moved.
    fn put_back(&self, done: Vec<(DocKey, DocKey, PathBuf)>, e: SessionError) -> Result<usize, Failed> {
        let to = &self.to.as_ref().expect("a document only moves inside a workspace").abs;
        if let Err(back) = std::fs::rename(to, &self.from.abs) {
            log_debug!("[docs] WARN: {} keeps its new name ({back}) without every history: {e}", self.from.rel);
            return Ok(0);
        }
        for (was, is, abs) in done.into_iter().rev() {
            match self.rt.rekey(&is, &was, &abs) {
                Ok(()) => file_moved(&self.rt, &was, &abs),
                Err(e) => log_debug!("[docs] WARN: {} is still stored as {}: {e}", key_label(&was), is.path),
            }
        }
        Err(Failed::Docs(e))
    }

    /// Shares of the old name name the new one; shares already at the
    /// destination end.
    fn move_shares(&self) -> Result<usize, StoreError> {
        let Some(to) = self.to.as_ref().filter(|t| t.space == self.from.space) else { return Ok(0) };
        let list = shares::list(&self.store, Some(&self.from.space), None)?;
        let moves = |sh: &shares::Share| under(&sh.path, &self.from.rel).filter(|_| self.folder || !sh.folder).map(str::to_string);
        for sh in &list {
            let taken = self.docs.iter().any(|d| d.comes && d.new.as_ref().is_some_and(|(k, _)| k.path == sh.path));
            if taken && !sh.folder && moves(sh).is_none() {
                shares::remove(&self.store, &sh.owner, &sh.sharee, &sh.path)?;
                log_debug!("[docs] WARN: the share already at {} with {} ended: another document took the path", sh.path, sh.sharee);
            }
        }
        let mut n = 0;
        for sh in list {
            let Some(rest) = moves(&sh) else { continue };
            shares::remove(&self.store, &sh.owner, &sh.sharee, &sh.path)?;
            let (was, with) = (sh.path.clone(), sh.sharee.clone());
            match follow_move(sh, format!("{}{rest}", to.rel)) {
                Some(moved) => {
                    shares::put(&self.store, &moved)?;
                    n += 1;
                }
                None => log_debug!("[docs] the share of {was} with {with} ended: its new path is never shared"),
            }
        }
        Ok(n)
    }
}

/// A share whose file or folder moved to `path`: the share route's walls
/// hold after a move too. It ends on a path no
/// share reaches (`shares::never_shared`); an agent's write share that
/// lands in a private folder (its setup) keeps read only
/// (`share_route::setup_write_blocked`). Otherwise it names `path`.
pub(crate) fn follow_move(sh: shares::Share, path: String) -> Option<shares::Share> {
    if shares::never_shared(&path) {
        return None;
    }
    let write = sh.write && !(sh.by.starts_with(super::host::AGENT_PREFIX) && super::share_route::setup_write_blocked(&path));
    Some(shares::Share { path, write, ..sh })
}

/// A row the kit can't read, as opposed to a store that can't answer now.
fn is_damage(e: &SessionError) -> bool {
    matches!(e, SessionError::Store(StoreError::Corrupt(_)) | SessionError::Blob(BlobError::Store(StoreError::Corrupt(_))))
}

/// What follows `rel` in `path`: `""` for itself, `/…` for something in it.
fn under<'a>(path: &'a str, rel: &str) -> Option<&'a str> {
    path.strip_prefix(rel).filter(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// [`LEFT_NS`] of one workspace: where its files are now, to where each one's
/// history is.
fn left_rows(store: &DocStore, space: &str) -> Result<HashMap<String, Vec<u8>>, StoreError> {
    Ok(store.host_scan(LEFT_NS, &format!("{space}\u{0}"))?.into_iter().collect())
}

fn row(k: &DocKey) -> String {
    format!("{}\u{0}{}", k.space, k.path)
}

/// The set-aside name for an existing entry at `rel`: the same folder and
/// ending, and a unique part.
fn shelf(rel: &str) -> String {
    let at = rel.rfind('/').map_or(0, |i| i + 1);
    let dot = rel[at..].rfind('.').filter(|i| *i > 0).map_or(rel.len(), |i| at + i);
    format!("{} (earlier history {}){}", &rel[..dot], uuid::Uuid::new_v4().simple(), &rel[dot..])
}

/// Whether `rel` is a name [`shelf`] made: a document only the workspace itself
/// may open.
pub(super) fn is_shelf(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.split_once(" (earlier history ").and_then(|(_, rest)| rest.split_once(')')).is_some_and(|(id, _)| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Every file under `dir`, `/`-joined and relative to it. Links are not
/// followed; git's own folders hold no documents.
fn files_in(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((at, rel)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            log_debug!("[docs] WARN: {} can't be read; documents in it stay under their old names", at.display());
            continue;
        };
        for e in entries.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if kind.is_dir() && name != ".git" {
                stack.push((e.path(), sub));
            } else if kind.is_file() {
                if out.len() == WALK_MAX {
                    log_debug!("[docs] WARN: {} holds more than {WALK_MAX} files; documents past them stay under their old names", dir.display());
                    return out;
                }
                out.push(sub);
            }
        }
    }
    out
}

/// Writes what an open document's file doesn't hold yet. `Ok` only when the
/// file holds all of it (or can't hold this document at all: it stopped being
/// text, and its tabs say so).
fn write_now(rt: &Runtime, key: &DocKey, who: &DocCaller) -> Result<(), SessionError> {
    let settled = |d: &Option<DiskState>| matches!(d, None | Some(DiskState::Clean | DiskState::Declined(_)));
    macro_rules! save {
        ($s:expr) => {
            $s.status().and_then(|st| {
                if settled(&st.disk) {
                    return Ok(());
                }
                let conn = $s.join(who.participant(None), Stay::Held)?.conn;
                let out = $s.flush(conn);
                let _ = $s.leave(conn);
                match out?.disk {
                    d if settled(&d) => Ok(()),
                    Some(DiskState::Missing) => Err(SessionError::Disk("the file is gone".into())),
                    _ => Err(SessionError::Disk("another program is reading the file".into())),
                }
            })
        };
    }
    let r = match (rt.get(key), rt.get_blob(key)) {
        (Some(s), _) => save!(s),
        (None, Some(b)) => save!(b),
        (None, None) => Ok(()),
    };
    match r {
        // It left memory meanwhile, which writes it.
        Err(SessionError::Unloaded | SessionError::Closed { .. }) => Ok(()),
        r => r,
    }
}

/// An open document whose path another file takes ends, its tabs told.
fn let_go(rt: &Runtime, key: &DocKey, abs: &Path) -> Result<(), SessionError> {
    live::doc_moved(key, key);
    if rt.manager.close(key, "name_taken")? {
        log_debug!("[docs] {} was still open; another file takes the path {}", key_label(key), abs.display());
    }
    Ok(())
}

fn file_moved(rt: &Runtime, key: &DocKey, abs: &Path) {
    let r = match (rt.get(key), rt.get_blob(key)) {
        (Some(s), _) => s.file_moved(abs).map(|_| ()),
        (None, Some(b)) => b.file_moved(abs).map(|_| ()),
        (None, None) => Ok(()),
    };
    if let Err(e) = r {
        log_debug!("[docs] WARN: file_moved after a rename to {}: {e}", key.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moving a file keeps the share route's walls.
    /// An agent's write share of notes/temp.md moved onto .k2/agent/ROLE.md
    /// keeps read only; a person's keeps write (people aren't held to the
    /// agent rule); a share moved onto a secret path ends; any other move
    /// keeps the share as it was, under the new name.
    #[test]
    fn a_moved_share_keeps_the_share_routes_walls() {
        let share = |by: &str, path: &str, folder: bool| shares::Share {
            owner: "a".into(),
            sharee: "b".into(),
            path: path.into(),
            folder,
            write: true,
            history: true,
            comment: false,
            by: by.into(),
            at_ms: 1,
        };
        let moved = follow_move(share("agent:a", "notes/temp.md", false), ".k2/agent/ROLE.md".into()).expect("it stays, read only");
        assert_eq!((moved.path.as_str(), moved.write, moved.history), (".k2/agent/ROLE.md", false, true), "{moved:?}");
        let moved = follow_move(share("agent:a", "notes", true), "sub/.k5/skills".into()).expect("a folder too");
        assert!(!moved.write, "a private folder at any depth: {moved:?}");
        let moved = follow_move(share("person:owner", "notes/temp.md", false), ".k2/agent/ROLE.md".into()).expect("a person's");
        assert!(moved.write, "a person's share keeps write: {moved:?}");
        for secret in [".k2/secrets/token.txt", ".ssh/config", ".env", ".ssh", ".k2/vault/k"] {
            assert_eq!(follow_move(share("person:owner", "notes/temp.md", false), secret.into()), None, "{secret}: a person's ends");
            assert_eq!(follow_move(share("agent:a", "notes/temp.md", false), secret.into()), None, "{secret}: an agent's ends");
        }
        let moved = follow_move(share("agent:a", "notes/temp.md", false), "notes/final.md".into()).expect("an ordinary move");
        assert_eq!((moved.path.as_str(), moved.write), ("notes/final.md", true));
    }

    #[test]
    fn a_shelf_keeps_the_folder_and_the_ending() {
        for (rel, start, end) in [("a/b.md", "a/b (earlier history ", ").md"), ("a.b/Makefile", "a.b/Makefile (", ")"), (".env", ".env (", ")")] {
            let s = shelf(rel);
            assert!(s.starts_with(start) && s.ends_with(end), "{rel}: {s}");
        }
        assert_ne!(shelf("a.md"), shelf("a.md"));
        for rel in ["a/b.md", "Makefile", "x (copy).tar.gz"] {
            assert!(is_shelf(&shelf(rel)) && !is_shelf(rel), "{rel}");
        }
        assert!(!is_shelf("notes (earlier history of the house).md"), "a person's own name");
    }

    #[test]
    fn a_folder_holds_only_what_is_in_it() {
        assert_eq!(under("site/a.md", "site"), Some("/a.md"));
        assert_eq!(under("site", "site"), Some(""));
        assert_eq!(under("site-old/a.md", "site"), None);
    }
}
