//! A write-back never brings a deleted file back, and never writes over another program's file
//! put in its place (v0.28.4). The rows change the file inside the save, between its look and
//! its rename (`beneath::hook::Step::Rename`) or just before the write's own look
//! (`disk::hook::Use::Write`), for a live doc and a tier-0 doc, through the swap (Linux, macOS)
//! and through the look again (`beneath::force_recheck`). Each prints which way its write-backs
//! took (`WRITEBACK-PATH`).
//!
//! - A delete in the gap: the file stays deleted, the save gives up as missing (the write in
//!   flight cleared, the doc and its history kept, nothing left beside it), and the session
//!   reports exactly what it reports for a delete before the save.
//! - An app's rename-save in the gap: the app's file is kept (its bytes and its inode); the
//!   next save takes it in first.
//! - A normal save lands; a delete before the save stays deleted.
//!
//! The plants: `writeback-creates-missing` fails the delete-in-the-gap rows at "a deleted file
//! came back"; `writeback-skips-identity` fails the app rows at "the app's file was lost".
//! Unix only: the rows read inodes.

use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::beneath::{self, hook::Step};
use super::disk::hook::{self, Use};
use super::error::Result;
use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::store::{DocKey, DocStore};

struct H {
    now: AtomicU64,
    events: Mutex<Vec<AuditEvent>>,
}
impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        self.events.lock().unwrap().push(e.clone());
    }
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const NAME: &str = "sub/x.md";

/// A workspace `ws` (the root) holding `sub/x.md` with `content`.
struct Fx {
    dir: PathBuf,
    ws: PathBuf,
    host: Arc<H>,
    store: Arc<DocStore>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        // the premise: which way this row's write-backs took
        eprintln!("{}", beneath::swapped::line());
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str, content: &[u8]) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-wbmissing-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws/sub")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let ws = dir.join("ws");
    fs::write(ws.join(NAME), content).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000),
        events: Mutex::new(Vec::new()),
    });
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.now_ms()),
    )
    .unwrap();
    let mgr = SessionManager::new(store.clone(), host.clone(), Config::default())
        .with_blob_store(Arc::new(blobs));
    Fx {
        dir,
        ws,
        host,
        store,
        mgr,
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: NAME.into(),
    }
}

fn agent() -> Participant {
    Participant::new("agent", "A", "#000", ParticipantKind::Agent, "cli")
}

/// The device and inode of the file at `p`.
fn id(p: &Path) -> (u64, u64) {
    let m = fs::metadata(p).unwrap();
    (m.dev(), m.ino())
}

impl Fx {
    fn file(&self) -> PathBuf {
        self.ws.join(NAME)
    }

    fn open_text(&self) -> Result<Arc<Session>> {
        self.mgr
            .open_file(Arc::new(MD), &key(), &self.file(), &self.ws)
    }

    fn open_blob(&self) -> Result<Arc<BlobSession>> {
        self.mgr
            .open_blob_file(Arc::new(AnyFile), &key(), &self.file(), &self.ws)
    }

    /// The names beside the file (its folder's), sorted: no temp file may be left.
    fn beside(&self) -> Vec<String> {
        let mut n: Vec<String> = fs::read_dir(self.ws.join("sub"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        n.sort();
        n
    }

    /// Whether a live doc's write-back is still recorded in flight in the store.
    fn text_pending(&self) -> bool {
        let id = self.store.find(&key()).unwrap().unwrap();
        self.store.sync_states(id).unwrap().1.is_some()
    }

    /// Whether a tier-0 doc's write-back is still recorded in flight in the store.
    fn blob_pending(&self) -> bool {
        let id = self.store.find(&key()).unwrap().unwrap();
        self.store.blob_sync_states(id).unwrap().1.is_some()
    }

    /// The host's events from the `from`th on.
    fn events_from(&self, from: usize) -> Vec<AuditEvent> {
        self.host.events.lock().unwrap()[from..].to_vec()
    }

    fn events_len(&self) -> usize {
        self.host.events.lock().unwrap().len()
    }
}

/// Where a row changes the file: just before the write's own look, or between the look and
/// the rename.
#[derive(Debug, Clone, Copy)]
enum Gap {
    BeforeTheLook,
    BeforeTheRename,
}

/// `f` run once at `gap` of this thread's next write-back.
fn at_gap(gap: Gap, f: impl FnOnce() + 'static) {
    match gap {
        Gap::BeforeTheLook => hook::before(Use::Write, f),
        Gap::BeforeTheRename => beneath::hook::before(Step::Rename, f),
    }
}

/// Every way a row runs: each gap, through the swap and through the look again.
fn every_way(row: impl Fn(&str, Gap)) {
    for gap in [Gap::BeforeTheLook, Gap::BeforeTheRename] {
        row(&format!("swap, {gap:?}"), gap);
        beneath::force_recheck::with(|| row(&format!("look again, {gap:?}"), gap));
    }
}

/// The swap ran where the platform has one (the rows above ran both ways on this thread).
fn swap_ran() {
    let (swaps, again) = beneath::swapped::counts();
    assert!(
        again > 0,
        "the look again never ran: {}",
        beneath::swapped::line()
    );
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert!(
            swaps > 0,
            "the swap never ran here (the file system refused it): {}",
            beneath::swapped::line()
        );
    }
}

fn text_of(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root.remove(0).1
}

fn bytes_of(s: &BlobSession, c: ConnId) -> Vec<u8> {
    let mut b = Vec::new();
    s.read(c).unwrap().reader.read_to_end(&mut b).unwrap();
    b
}

// ---------- a live doc ----------

#[test]
fn a_delete_in_the_save_gap_stays_deleted() {
    every_way(|way, gap| {
        let f = fx("live-delete-gap", b"inside\n");
        let s = f.open_text().unwrap();
        let c = s.join(agent(), Stay::Held).unwrap().conn;
        s.replace_text(c, TextFilePack::ROOT, "edited\n").unwrap();
        let versions = s.versions(c).unwrap().len();
        let file = f.file();
        at_gap(gap, move || fs::remove_file(&file).unwrap());
        let o = s.flush(c).unwrap();
        assert!(!f.file().exists(), "{way}: a deleted file came back");
        assert!(!o.written, "{way}: nothing written: {o:?}");
        assert_eq!(o.disk, Some(DiskState::Missing), "{way}: gone");
        assert!(
            f.beside().is_empty(),
            "{way}: left beside it: {:?}",
            f.beside()
        );
        assert!(!f.text_pending(), "{way}: the write in flight is cleared");
        assert_eq!(text_of(&s, c), "edited\n", "{way}: the doc is kept");
        assert_eq!(
            s.versions(c).unwrap().len(),
            versions,
            "{way}: history kept"
        );
        // the name is free: another program makes the file at it
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(f.file())
            .unwrap_or_else(|e| panic!("{way}: the name isn't free: {e}"));
    });
    swap_ran();
}

#[test]
fn an_app_rename_in_the_save_gap_is_kept() {
    every_way(|way, gap| {
        let f = fx("live-app-gap", b"one\ntwo\nthree\n");
        let s = f.open_text().unwrap();
        let c = s.join(agent(), Stay::Held).unwrap().conn;
        s.replace_text(c, TextFilePack::ROOT, "ONE\ntwo\nthree\n")
            .unwrap();
        let (app, file) = (f.ws.join("sub/.app-save"), f.file());
        fs::write(&app, b"one\ntwo\nTHREE\n").unwrap();
        let app_id = id(&app);
        at_gap(gap, move || fs::rename(&app, &file).unwrap());
        let o = s.flush(c).unwrap();
        assert_eq!(
            fs::read(f.file()).unwrap(),
            b"one\ntwo\nTHREE\n",
            "{way}: the app's file was lost"
        );
        assert_eq!(id(&f.file()), app_id, "{way}: the app's file was lost");
        assert!(!o.written, "{way}: nothing written: {o:?}");
        assert!(
            !matches!(o.disk, Some(DiskState::Missing | DiskState::Clean)),
            "{way}: the doc is still unwritten: {o:?}"
        );
        assert_eq!(f.beside(), ["x.md"], "{way}: nothing left beside it");
        assert!(!f.text_pending(), "{way}: the write in flight is cleared");
        assert_eq!(
            text_of(&s, c),
            "ONE\ntwo\nthree\n",
            "{way}: the doc is kept"
        );
        // the next save takes the app's file in first, then writes both changes
        let o = s.flush(c).unwrap();
        assert!(o.written, "{way}: the next save is written: {o:?}");
        assert_eq!(
            fs::read(f.file()).unwrap(),
            b"ONE\ntwo\nTHREE\n",
            "{way}: the app's save taken in, then the doc written"
        );
    });
    swap_ran();
}

#[test]
fn a_normal_save_lands() {
    for way in ["swap", "look again"] {
        let run = || {
            let f = fx("live-normal", b"inside\n");
            let s = f.open_text().unwrap();
            let c = s.join(agent(), Stay::Held).unwrap().conn;
            s.replace_text(c, TextFilePack::ROOT, "edited\n").unwrap();
            let before = id(&f.file());
            let o = s.flush(c).unwrap();
            assert!(o.written, "{way}: written: {o:?}");
            assert_eq!(o.disk, Some(DiskState::Clean), "{way}");
            assert_eq!(fs::read(f.file()).unwrap(), b"edited\n", "{way}");
            assert_ne!(id(&f.file()), before, "{way}: a new file took its place");
            assert_eq!(f.beside(), ["x.md"], "{way}: nothing left beside it");
            assert!(!f.text_pending(), "{way}: the write in flight is promoted");
        };
        match way {
            "swap" => run(),
            _ => beneath::force_recheck::with(run),
        }
    }
    swap_ran();
}

#[test]
fn a_delete_before_the_save_stays_deleted() {
    let f = fx("live-delete-before", b"inside\n");
    let s = f.open_text().unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "edited\n").unwrap();
    fs::remove_file(f.file()).unwrap();
    let o = s.flush(c).unwrap();
    assert!(!f.file().exists(), "a deleted file came back");
    assert!(!o.written, "nothing written: {o:?}");
    assert_eq!(o.disk, Some(DiskState::Missing));
    assert!(f.beside().is_empty(), "left beside it: {:?}", f.beside());
    assert_eq!(text_of(&s, c), "edited\n", "the doc is kept");
}

/// What an open live session reports, from the save on.
#[derive(Debug, PartialEq)]
struct Report {
    /// The flush's outcome but its hash (the doc's own key's: another per doc)
    written: bool,
    flush_disk: Option<DiskState>,
    /// Whether the next flush reports the same hash (the doc as it was)
    same_hash: bool,
    events: Vec<AuditEvent>,
    version: crate::store::Seq,
    connections: usize,
    log_entries: u64,
    declined: Option<String>,
    disk: Option<DiskState>,
    pending: bool,
    text: String,
    versions: usize,
    /// A check of the file after the save.
    check: DiskCheck,
    /// The next save: written, and its disk state.
    again: (bool, Option<DiskState>),
}

/// A save given up in the gap (the file deleted between the look and the rename) and a save
/// after a delete report the same: the same flush outcome and events, the same status, no
/// write in flight, the doc and its history kept, the same next check and the same next save.
#[test]
fn a_given_up_save_reports_as_a_delete_before_it() {
    let report = |gap: bool| {
        let f = fx("live-report", b"inside\n");
        let s = f.open_text().unwrap();
        let c = s.join(agent(), Stay::Held).unwrap().conn;
        s.replace_text(c, TextFilePack::ROOT, "edited\n").unwrap();
        let file = f.file();
        if gap {
            at_gap(Gap::BeforeTheRename, move || {
                fs::remove_file(&file).unwrap()
            });
        } else {
            fs::remove_file(&file).unwrap();
        }
        let from = f.events_len();
        let flush = s.flush(c).unwrap();
        assert!(!f.file().exists(), "gap {gap}: a deleted file came back");
        let status = s.status().unwrap();
        let check = s.file_changed().unwrap();
        let again = s.flush(c).unwrap();
        Report {
            written: flush.written,
            flush_disk: flush.disk,
            same_hash: flush.hash == again.hash,
            events: f.events_from(from),
            version: status.version,
            connections: status.connections,
            log_entries: status.log_entries,
            declined: status.declined,
            disk: status.disk,
            pending: f.text_pending(),
            text: text_of(&s, c),
            versions: s.versions(c).unwrap().len(),
            check,
            again: (again.written, again.disk),
        }
    };
    let before = report(false);
    let gap = report(true);
    // the outcome both report: gone, nothing written, the edit kept
    assert_eq!(before.disk, Some(DiskState::Missing), "{before:?}");
    assert!(
        before.events.iter().any(|e| matches!(
            e,
            AuditEvent::FileMissing {
                unflushed: true,
                ..
            }
        )),
        "a delete before the save is reported missing, with an unwritten edit: {before:?}"
    );
    assert_eq!(
        gap, before,
        "a save given up in the gap reports as a delete before it"
    );
}

// ---------- a tier-0 doc ----------

#[test]
fn a_blob_delete_in_the_save_gap_stays_deleted() {
    every_way(|way, gap| {
        let f = fx("blob-delete-gap", b"v1");
        let s = f.open_blob().unwrap();
        let c = s.join(agent(), Stay::Held).unwrap().conn;
        let versions = s.versions(c).unwrap().len();
        let file = f.file();
        at_gap(gap, move || fs::remove_file(&file).unwrap());
        let base = s.status().unwrap().version;
        let w = s.write_bytes(c, b"v2", base).unwrap();
        assert!(!f.file().exists(), "{way}: a deleted file came back");
        assert!(!w.written, "{way}: nothing written: {w:?}");
        assert!(w.changed, "{way}: the version is recorded: {w:?}");
        let o = s.flush(c).unwrap();
        assert!(!f.file().exists(), "{way}: a deleted file came back");
        assert_eq!(o.disk, Some(DiskState::Missing), "{way}: gone");
        assert!(
            f.beside().is_empty(),
            "{way}: left beside it: {:?}",
            f.beside()
        );
        assert!(!f.blob_pending(), "{way}: the write in flight is cleared");
        assert_eq!(
            s.status().unwrap().version,
            w.version,
            "{way}: current kept"
        );
        assert_eq!(bytes_of(&s, c), b"v2", "{way}: the version is kept");
        let now = s.versions(c).unwrap().len();
        assert_eq!(now, versions + 1, "{way}: history kept");
    });
    swap_ran();
}

#[test]
fn a_blob_app_rename_in_the_save_gap_is_kept() {
    every_way(|way, gap| {
        let f = fx("blob-app-gap", b"v1");
        let s = f.open_blob().unwrap();
        let c = s.join(agent(), Stay::Held).unwrap().conn;
        let (app, file) = (f.ws.join("sub/.app-save"), f.file());
        fs::write(&app, b"theirs").unwrap();
        let app_id = id(&app);
        at_gap(gap, move || fs::rename(&app, &file).unwrap());
        let base = s.status().unwrap().version;
        let w = s.write_bytes(c, b"ours", base).unwrap();
        assert_eq!(
            fs::read(f.file()).unwrap(),
            b"theirs",
            "{way}: the app's file was lost"
        );
        assert_eq!(id(&f.file()), app_id, "{way}: the app's file was lost");
        assert!(!w.written, "{way}: nothing written: {w:?}");
        assert_eq!(f.beside(), ["x.md"], "{way}: nothing left beside it");
        assert!(!f.blob_pending(), "{way}: the write in flight is cleared");
        let ours = s.versions(c).unwrap();
        assert!(
            ours.iter().any(|(v, _)| *v == w.version),
            "{way}: our version is kept: {ours:?}"
        );
        // the next look takes the app's file in; it is never written over
        let check = s.file_changed().unwrap();
        assert!(
            !matches!(check, DiskCheck::Missing),
            "{way}: the app's file is taken in: {check:?}"
        );
        s.flush(c).unwrap();
        assert_eq!(
            fs::read(f.file()).unwrap(),
            b"theirs",
            "{way}: the app's file was lost (written over after it was taken in)"
        );
    });
    swap_ran();
}

#[test]
fn a_blob_normal_save_lands() {
    for way in ["swap", "look again"] {
        let run = || {
            let f = fx("blob-normal", b"v1");
            let s = f.open_blob().unwrap();
            let c = s.join(agent(), Stay::Held).unwrap().conn;
            let before = id(&f.file());
            let base = s.status().unwrap().version;
            let w = s.write_bytes(c, b"v2", base).unwrap();
            assert!(w.written, "{way}: written: {w:?}");
            assert_eq!(fs::read(f.file()).unwrap(), b"v2", "{way}");
            assert_ne!(id(&f.file()), before, "{way}: a new file took its place");
            assert_eq!(f.beside(), ["x.md"], "{way}: nothing left beside it");
            assert!(!f.blob_pending(), "{way}: the write in flight is promoted");
        };
        match way {
            "swap" => run(),
            _ => beneath::force_recheck::with(run),
        }
    }
    swap_ran();
}

#[test]
fn a_blob_delete_before_the_save_stays_deleted() {
    let f = fx("blob-delete-before", b"v1");
    let s = f.open_blob().unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    fs::remove_file(f.file()).unwrap();
    let base = s.status().unwrap().version;
    let w = s.write_bytes(c, b"v2", base).unwrap();
    assert!(!f.file().exists(), "a deleted file came back");
    assert!(!w.written, "nothing written: {w:?}");
    let o = s.flush(c).unwrap();
    assert_eq!(o.disk, Some(DiskState::Missing));
    assert!(f.beside().is_empty(), "left beside it: {:?}", f.beside());
    assert_eq!(bytes_of(&s, c), b"v2", "the version is kept");
}
