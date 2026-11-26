//! Files under a document root are opened without following a link at any component: a link
//! anywhere below the root is refused, never followed, whether it points inside the root or out
//! of it, and a folder swapped for a link between a check of the path and its use can't
//! redirect a read or a write. The deterministic rows swap the folder at the test hook between
//! the check and the open (`disk::hook`); the race row swaps it in a loop from another thread.
//! Unix only: the rows make symlinks.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use super::disk::hook::{self, Use};
use super::error::Result;
use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::store::{DocKey, DocStore};

struct H {
    now: AtomicU64,
    /// Where conflict copies go (`Host::conflict_dir`); `None`: beside the file.
    conflicts: std::sync::Mutex<Option<PathBuf>>,
}
impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
    fn conflict_dir(&self, _: &Path) -> Option<PathBuf> {
        self.conflicts.lock().unwrap().clone()
    }
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const INSIDE: &[u8] = b"inside\n";
const OUTSIDE: &[u8] = b"OUTSIDE\n";

/// A workspace `ws` (the root) holding `sub/x.md`, and a folder `outside` beside it (outside
/// the root) holding `sub/x.md` and `x.md` with other bytes.
struct Fx {
    dir: PathBuf,
    ws: PathBuf,
    outside: PathBuf,
    host: Arc<H>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        // the premise: which path this row's calls took
        eprintln!("{}", beneath::taken::line());
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-beneath-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws/sub")).unwrap();
    fs::create_dir_all(dir.join("outside/sub")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let (ws, outside) = (dir.join("ws"), dir.join("outside"));
    fs::write(ws.join("sub/x.md"), INSIDE).unwrap();
    fs::write(outside.join("sub/x.md"), OUTSIDE).unwrap();
    fs::write(outside.join("x.md"), OUTSIDE).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000),
        conflicts: std::sync::Mutex::new(None),
    });
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.now_ms()),
    )
    .unwrap();
    // no edit rate limit: the race row edits in a loop
    let config = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        ..Config::default()
    };
    let mgr = SessionManager::new(store, host.clone(), config).with_blob_store(Arc::new(blobs));
    Fx {
        dir,
        ws,
        outside,
        host,
        mgr,
    }
}

fn key(p: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: p.into(),
    }
}

fn agent() -> Participant {
    Participant::new("agent", "A", "#000", ParticipantKind::Agent, "cli")
}

/// `ws/sub` becomes a link to `outside/sub` (the real folder is kept as `ws/sub.real`).
fn swap_in_link(ws: &Path, outside: &Path) {
    fs::rename(ws.join("sub"), ws.join("sub.real")).unwrap();
    std::os::unix::fs::symlink(outside.join("sub"), ws.join("sub")).unwrap();
}

/// `ws/sub` is the real folder again.
fn swap_back(ws: &Path) {
    fs::remove_file(ws.join("sub")).unwrap();
    fs::rename(ws.join("sub.real"), ws.join("sub")).unwrap();
}

impl Fx {
    fn file(&self) -> PathBuf {
        self.ws.join("sub/x.md")
    }

    /// The hook swaps `ws/sub` for a link just before the next `at`; the flag says it ran.
    fn swap_before(&self, at: Use) -> Arc<AtomicBool> {
        let ran = Arc::new(AtomicBool::new(false));
        let (ws, outside, r) = (self.ws.clone(), self.outside.clone(), ran.clone());
        hook::before(at, move || {
            swap_in_link(&ws, &outside);
            r.store(true, Ordering::SeqCst);
        });
        ran
    }

    /// Whether the folder outside the root holds exactly what it was made with.
    fn outside_untouched(&self) -> bool {
        let names: Vec<_> = fs::read_dir(self.outside.join("sub"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.len() == 1 && fs::read(self.outside.join("sub/x.md")).unwrap() == OUTSIDE
    }

    fn open_text(&self, name: &str, path: &Path) -> Result<Arc<Session>> {
        self.mgr.open_file(Arc::new(MD), &key(name), path, &self.ws)
    }

    fn open_blob(&self, name: &str, path: &Path) -> Result<Arc<BlobSession>> {
        self.mgr
            .open_blob_file(Arc::new(AnyFile), &key(name), path, &self.ws)
    }
}

fn text_of(s: &Session) -> String {
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.read(c).unwrap().text_by_root.remove(0).1
}

fn bytes_of(s: &BlobSession) -> Vec<u8> {
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    let mut b = Vec::new();
    s.read(c).unwrap().reader.read_to_end(&mut b).unwrap();
    b
}

fn has_outside(b: &[u8]) -> bool {
    b.windows(OUTSIDE.len()).any(|w| w == OUTSIDE)
}

// ---------- a folder swapped for a link between the check and the use ----------

#[test]
fn a_folder_swapped_for_a_link_before_the_first_read_is_refused() {
    let f = fx("first-read");
    let ran = f.swap_before(Use::Read);
    let got = f.open_text("sub/x.md", &f.file());
    assert!(ran.load(Ordering::SeqCst), "the swap ran before the read");
    let read = got.as_ref().ok().map(|s| text_of(s));
    assert!(
        !read.as_deref().is_some_and(|t| has_outside(t.as_bytes())),
        "an outside byte was read: the first read followed a folder swapped for a link"
    );
    assert!(
        matches!(got, Err(SessionError::BadPath(_))),
        "the typed refusal (MPC-E411): {:?}",
        got.map(|_| ())
    );
}

#[test]
fn a_folder_swapped_for_a_link_before_a_reconcile_read_is_refused() {
    let f = fx("reconcile");
    let s = f.open_text("sub/x.md", &f.file()).unwrap();
    assert_eq!(text_of(&s), "inside\n");
    let ran = f.swap_before(Use::Read);
    let got = s.file_changed();
    assert!(ran.load(Ordering::SeqCst), "the swap ran before the read");
    assert!(
        !has_outside(text_of(&s).as_bytes()),
        "an outside byte was read: the reconcile followed a folder swapped for a link"
    );
    assert_eq!(got.unwrap(), DiskCheck::Missing, "the typed refusal: gone");
}

#[test]
fn a_folder_swapped_for_a_link_before_a_write_back_never_writes_outside() {
    let f = fx("write");
    let s = f.open_text("sub/x.md", &f.file()).unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "edited\n").unwrap();
    let ran = f.swap_before(Use::Write);
    let got = s.flush(c).unwrap();
    assert!(ran.load(Ordering::SeqCst), "the swap ran before the write");
    assert!(
        f.outside_untouched(),
        "the save wrote outside the root through a folder swapped for a link"
    );
    assert!(!got.written, "nothing written: {got:?}");
    assert_eq!(
        got.disk,
        Some(DiskState::Missing),
        "the typed refusal: gone"
    );
    // the folder back: the edit is written where it belongs
    swap_back(&f.ws);
    assert!(s.flush(c).unwrap().written);
    assert_eq!(fs::read(f.file()).unwrap(), b"edited\n");
}

#[test]
fn a_folder_swapped_for_a_link_before_a_blob_first_read_is_refused() {
    let f = fx("blob-first-read");
    let ran = f.swap_before(Use::Read);
    let got = f.open_blob("sub/x.md", &f.file());
    assert!(ran.load(Ordering::SeqCst), "the swap ran before the read");
    let read = got.as_ref().ok().map(|s| bytes_of(s));
    assert!(
        !read.as_deref().is_some_and(has_outside),
        "an outside byte was read: the blob doc's first read followed a folder swapped for a link"
    );
    assert!(
        matches!(got, Err(SessionError::BadPath(_))),
        "the typed refusal (MPC-E411): {:?}",
        got.map(|_| ())
    );
}

#[test]
fn a_folder_swapped_for_a_link_before_a_blob_reconcile_read_is_refused() {
    let f = fx("blob-reconcile");
    let s = f.open_blob("sub/x.md", &f.file()).unwrap();
    assert_eq!(bytes_of(&s), INSIDE);
    let ran = f.swap_before(Use::Read);
    let got = s.file_changed();
    assert!(ran.load(Ordering::SeqCst), "the swap ran before the read");
    assert!(
        !has_outside(&bytes_of(&s)),
        "an outside byte was read: the blob reconcile followed a folder swapped for a link"
    );
    assert_eq!(got.unwrap(), DiskCheck::Missing, "the typed refusal: gone");
}

#[test]
fn a_folder_swapped_for_a_link_before_a_blob_write_back_never_writes_outside() {
    let f = fx("blob-write");
    let s = f.open_blob("sub/x.md", &f.file()).unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    let ran = f.swap_before(Use::Write);
    let base = s.status().unwrap().version;
    s.write_bytes(c, b"edited\n", base).unwrap();
    let got = s.flush(c).unwrap();
    assert!(ran.load(Ordering::SeqCst), "the swap ran before the write");
    assert!(
        f.outside_untouched(),
        "the blob save wrote outside the root through a folder swapped for a link"
    );
    assert!(!got.written, "nothing written: {got:?}");
    assert_eq!(
        got.disk,
        Some(DiskState::Missing),
        "the typed refusal: gone"
    );
    swap_back(&f.ws);
    assert!(s.flush(c).unwrap().written);
    assert_eq!(fs::read(f.file()).unwrap(), b"edited\n");
}

#[test]
fn a_hard_link_made_after_the_check_is_refused_at_open() {
    let f = fx("hard-after");
    let file = f.ws.join("h.md");
    fs::write(&file, INSIDE).unwrap();
    let ran = Arc::new(AtomicBool::new(false));
    let (a, b, r) = (file.clone(), f.ws.join("h2.md"), ran.clone());
    hook::before(Use::Read, move || {
        fs::hard_link(&a, &b).unwrap();
        r.store(true, Ordering::SeqCst);
    });
    let got = f.open_text("h.md", &file);
    assert!(
        ran.load(Ordering::SeqCst),
        "the link was made before the read"
    );
    assert!(
        matches!(&got, Err(SessionError::Declined(d)) if d.code == "hard_linked"),
        "the file was opened with two names: its handle's own link count must refuse it \
         (MPC-E412): {:?}",
        got.map(|_| ())
    );
}

// ---------- links standing on the path ----------

#[test]
fn a_link_at_the_last_component_is_refused_even_to_a_file_inside() {
    let f = fx("last-inside");
    std::os::unix::fs::symlink(f.file(), f.ws.join("link.md")).unwrap();
    let text = f.open_text("link.md", &f.ws.join("link.md"));
    assert!(
        matches!(text, Err(SessionError::BadPath(_))),
        "a link to a file inside the root is refused (MPC-E411), never followed: {:?}",
        text.map(|_| ())
    );
    let blob = f.open_blob("link.md", &f.ws.join("link.md"));
    assert!(
        matches!(blob, Err(SessionError::BadPath(_))),
        "a link to a file inside the root is refused (MPC-E411), never followed: {:?}",
        blob.map(|_| ())
    );
}

#[test]
fn a_link_at_a_middle_component_is_refused_even_to_a_folder_inside() {
    let f = fx("middle-inside");
    std::os::unix::fs::symlink(f.ws.join("sub"), f.ws.join("lnk")).unwrap();
    let path = f.ws.join("lnk/x.md");
    let text = f.open_text("lnk/x.md", &path);
    assert!(
        matches!(text, Err(SessionError::BadPath(_))),
        "a folder link inside the root is refused (MPC-E411), never followed: {:?}",
        text.map(|_| ())
    );
    let blob = f.open_blob("lnk/x.md", &path);
    assert!(
        matches!(blob, Err(SessionError::BadPath(_))),
        "a folder link inside the root is refused (MPC-E411), never followed: {:?}",
        blob.map(|_| ())
    );
}

#[test]
fn a_link_out_of_the_root_is_refused_at_the_last_and_a_middle_component() {
    let f = fx("outside-links");
    std::os::unix::fs::symlink(f.outside.join("x.md"), f.ws.join("out.md")).unwrap();
    std::os::unix::fs::symlink(f.outside.join("sub"), f.ws.join("outdir")).unwrap();
    for name in ["out.md", "outdir/x.md"] {
        let path = f.ws.join(name);
        let text = f.open_text(name, &path);
        assert!(
            matches!(text, Err(SessionError::BadPath(_))),
            "{name}: {:?}",
            text.map(|_| ())
        );
        let blob = f.open_blob(name, &path);
        assert!(
            matches!(blob, Err(SessionError::BadPath(_))),
            "{name}: {:?}",
            blob.map(|_| ())
        );
    }
}

#[test]
fn a_hard_link_is_refused_as_before() {
    let f = fx("hard");
    fs::hard_link(f.file(), f.ws.join("again.md")).unwrap();
    let got = f.open_text("sub/x.md", &f.file());
    assert!(
        matches!(&got, Err(SessionError::Declined(d)) if d.code == "hard_linked"),
        "{:?}",
        got.map(|_| ())
    );
    let got = f.open_blob("sub/x.md", &f.file());
    assert!(
        matches!(&got, Err(SessionError::Declined(d)) if d.code == "hard_linked"),
        "{:?}",
        got.map(|_| ())
    );
}

// ---------- the race ----------

/// The thread that swaps `ws/sub` for a link and back until stopped; stopped and joined when
/// dropped (a failed row too), leaving the real folder in place.
struct Swapper {
    stop: Arc<AtomicBool>,
    swaps: Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
    ws: PathBuf,
}

impl Swapper {
    fn start(ws: &Path, outside: &Path) -> Swapper {
        let stop = Arc::new(AtomicBool::new(false));
        let swaps = Arc::new(AtomicU64::new(0));
        let thread = {
            let (ws, outside) = (ws.to_owned(), outside.to_owned());
            let (stop, swaps) = (stop.clone(), swaps.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    if fs::rename(ws.join("sub"), ws.join("sub.real")).is_err() {
                        continue;
                    }
                    let _ = std::os::unix::fs::symlink(outside.join("sub"), ws.join("sub"));
                    std::thread::yield_now();
                    let _ = fs::remove_file(ws.join("sub"));
                    while fs::rename(ws.join("sub.real"), ws.join("sub")).is_err() {
                        std::thread::yield_now();
                    }
                    swaps.fetch_add(1, Ordering::SeqCst);
                    // the real folder most of the time: reads get through, and each look is
                    // followed by a swap soon enough to land between it and the read
                    std::thread::sleep(std::time::Duration::from_micros(20));
                }
            })
        };
        Swapper {
            stop,
            swaps,
            thread: Some(thread),
            ws: ws.to_owned(),
        }
    }

    /// Stop and join; the swaps made.
    fn stop(&mut self) -> u64 {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        assert!(self.ws.join("sub").is_dir(), "the real folder is back");
        self.swaps.load(Ordering::SeqCst)
    }
}

impl Drop for Swapper {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Rounds of the race row: each a first read (a new doc), a forced reconcile of an open doc,
/// and every fourth a write-back, while another thread swaps `ws/sub` for a link and back.
const RACE_ROUNDS: u64 = 600;

#[test]
fn a_folder_swapped_for_a_link_in_a_loop_never_yields_an_outside_byte() {
    let f = fx("race");
    let s = f.open_text("sub/x.md", &f.file()).unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    let mut swapper = Swapper::start(&f.ws, &f.outside);
    let (mut reads, mut refused, mut outside_reads, mut outside_writes) = (0u64, 0u64, 0u64, 0u64);
    let mut other = Vec::new();
    for i in 0..RACE_ROUNDS {
        // a first read
        match f.open_text(&format!("r{i}.md"), &f.file()) {
            Ok(n) => {
                reads += 1;
                if has_outside(text_of(&n).as_bytes()) {
                    outside_reads += 1;
                }
            }
            Err(SessionError::BadPath(_) | SessionError::NotFound(_)) => refused += 1,
            Err(e) => other.push(format!("first read: {e}")),
        }
        // a reconcile read
        match s.file_changed() {
            Ok(DiskCheck::Missing) => refused += 1,
            Ok(_) => reads += 1,
            Err(e) => other.push(format!("reconcile: {e}")),
        }
        if has_outside(text_of(&s).as_bytes()) {
            outside_reads += 1;
        }
        // a write-back
        if i % 4 == 0 {
            if let Err(e) = s.replace_text(c, TextFilePack::ROOT, &format!("inside {i}\n")) {
                other.push(format!("edit: {e}"));
            }
            if let Err(e) = s.flush(c) {
                other.push(format!("write-back: {e}"));
            }
            if !f.outside_untouched() {
                outside_writes += 1;
                for e in fs::read_dir(f.outside.join("sub")).unwrap() {
                    let _ = fs::remove_file(e.unwrap().path());
                }
                fs::write(f.outside.join("sub/x.md"), OUTSIDE).unwrap();
            }
        }
    }
    let swaps = swapper.stop();
    eprintln!(
        "race: {RACE_ROUNDS} rounds, {swaps} swaps, {reads} reads, {refused} typed refusals, \
         {outside_reads} outside reads, {outside_writes} outside writes, {} other errors",
        other.len()
    );
    assert!(
        swaps > 0 && reads > 0,
        "the race ran: {swaps} swaps, {reads} reads"
    );
    assert_eq!(
        outside_reads, 0,
        "an outside byte was read {outside_reads} times through a folder swapped for a link"
    );
    assert_eq!(
        outside_writes, 0,
        "a save wrote outside the root {outside_writes} times through a folder swapped for a link"
    );
    assert!(
        other.is_empty(),
        "every failed read is the typed refusal: {other:?}"
    );
}

// ---------- a swap met inside a call: the typed refusal, never a raw disk error ----------

/// `ws/sub` becomes a regular file (the real folder is kept as `ws/sub.real`).
fn swap_in_file(ws: &Path) {
    fs::rename(ws.join("sub"), ws.join("sub.real")).unwrap();
    fs::write(ws.join("sub"), b"a file now").unwrap();
}

impl Fx {
    /// Just before the next `at`, `ws/sub` becomes a file; once opening it as a folder has
    /// failed, and before the call looks at what is there, the real folder is back: the look
    /// finds a folder where the open found none (the race a walk can meet). The flag says both
    /// steps ran.
    fn file_then_folder(&self, at: Use) -> Arc<AtomicBool> {
        let ran = Arc::new(AtomicBool::new(false));
        let (ws, r) = (self.ws.clone(), ran.clone());
        hook::before(at, move || {
            swap_in_file(&ws);
            beneath::hook::before(beneath::hook::Step::Classify, move || {
                swap_back(&ws);
                r.store(true, Ordering::SeqCst);
            });
        });
        ran
    }

    fn advance(&self, ms: u64) {
        self.host.now.fetch_add(ms, Ordering::SeqCst);
    }
}

#[test]
fn a_folder_met_as_a_file_mid_walk_is_refused_at_first_read() {
    let f = fx("midwalk-first");
    let ran = f.file_then_folder(Use::Read);
    let got = beneath::force_walk::with(|| f.open_text("sub/x.md", &f.file()));
    assert!(ran.load(Ordering::SeqCst), "the swap and the swap back ran");
    assert!(
        matches!(got, Err(SessionError::BadPath(_))),
        "a swap met mid-walk is the typed refusal (MPC-E411), never a raw disk error: {:?}",
        got.map(|_| ())
    );
}

#[test]
fn a_folder_met_as_a_file_mid_walk_is_gone_at_reconcile() {
    let f = fx("midwalk-reconcile");
    let s = f.open_text("sub/x.md", &f.file()).unwrap();
    let ran = f.file_then_folder(Use::Read);
    let got = beneath::force_walk::with(|| s.file_changed());
    assert!(ran.load(Ordering::SeqCst), "the swap and the swap back ran");
    assert!(
        matches!(got, Ok(DiskCheck::Missing)),
        "a swap met mid-walk is the typed refusal (gone), never a raw disk error: {got:?}"
    );
}

#[test]
fn a_folder_met_as_a_file_mid_walk_writes_nothing_at_write_back() {
    let f = fx("midwalk-write");
    let s = f.open_text("sub/x.md", &f.file()).unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "edited\n").unwrap();
    let ran = f.file_then_folder(Use::Write);
    let got = beneath::force_walk::with(|| s.flush(c));
    assert!(ran.load(Ordering::SeqCst), "the swap and the swap back ran");
    assert!(
        matches!(&got, Ok(o) if !o.written && o.disk == Some(DiskState::Missing)),
        "a swap met mid-walk is the typed refusal (gone, nothing written), never a raw disk \
         error: {got:?}"
    );
    assert_eq!(fs::read(f.file()).unwrap(), INSIDE);
}

#[test]
fn a_file_swapped_for_a_folder_before_the_rename_writes_nothing() {
    let f = fx("rename-onto-folder");
    let s = f.open_text("sub/x.md", &f.file()).unwrap();
    let c = s.join(agent(), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, "edited\n").unwrap();
    let ran = Arc::new(AtomicBool::new(false));
    let (file, r) = (f.file(), ran.clone());
    beneath::hook::before(beneath::hook::Step::Rename, move || {
        fs::rename(&file, file.with_extension("md.real")).unwrap();
        fs::create_dir(&file).unwrap();
        r.store(true, Ordering::SeqCst);
    });
    let got = s.flush(c);
    assert!(ran.load(Ordering::SeqCst), "the swap ran before the rename");
    assert!(
        matches!(&got, Ok(o) if !o.written && o.disk == Some(DiskState::Missing)),
        "a folder met at the rename is the typed refusal (gone, nothing written), never a raw \
         disk error: {got:?}"
    );
    assert!(f.file().is_dir(), "the folder is left as it is");
    let names: Vec<_> = fs::read_dir(f.ws.join("sub"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "no temp file left: {names:?}");
}

/// A link loop on the path: refused like any link, through the fast call and the walk.
#[test]
fn a_link_loop_on_the_path_is_refused() {
    let f = fx("loop");
    std::os::unix::fs::symlink(f.ws.join("l2"), f.ws.join("l1")).unwrap();
    std::os::unix::fs::symlink(f.ws.join("l1"), f.ws.join("l2")).unwrap();
    let path = f.ws.join("l1/x.md");
    for walk in [false, true] {
        let open = || {
            let t = f.open_text("l1/x.md", &path).map(|_| ());
            let b = f.open_blob("l1/x.md", &path).map(|_| ());
            (t, b)
        };
        let (t, b) = if walk {
            beneath::force_walk::with(open)
        } else {
            open()
        };
        assert!(
            matches!(t, Err(SessionError::BadPath(_))),
            "walk {walk}: a link loop is the typed refusal (MPC-E411): {t:?}"
        );
        assert!(
            matches!(b, Err(SessionError::BadPath(_))),
            "walk {walk}: a link loop is the typed refusal (MPC-E411): {b:?}"
        );
    }
}

// ---------- links elsewhere in the root are none of a document's business ----------

/// A workspace root holding a host's own links, as K2's do: file links at the root
/// (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, `AGENT.md` into `.k2/`), a folder of links
/// (`.claude/skills/*/SKILL.md` into `.k2/skills`), a link to a folder (`.k2so`), a link beside
/// a document in a subfolder, and a link named like one of the kit's temp files. Only the path
/// from the root to the named file is checked, never the whole root: documents at the root and
/// in a subfolder open, read, reconcile, write back, get conflict copies (in the host's folder
/// under `.k2/`) and have their stale temp files cleaned, with no refusal from those links; the
/// cleanup removes only its own temp files and never follows or removes a link.
#[test]
fn unrelated_links_in_the_root_refuse_no_document() {
    let f = fx("host-links");
    let ws = f.ws.clone();
    let link = |target: &str, at: &str| {
        std::os::unix::fs::symlink(ws.join(target), ws.join(at)).unwrap();
    };
    fs::create_dir_all(ws.join(".k2/skills/a")).unwrap();
    fs::create_dir_all(ws.join(".claude/skills/a")).unwrap();
    fs::write(ws.join(".k2/AGENTS.md"), b"agents\n").unwrap();
    fs::write(ws.join(".k2/skills/a/SKILL.md"), b"skill\n").unwrap();
    for n in ["CLAUDE.md", "AGENTS.md", "GEMINI.md", "AGENT.md"] {
        link(".k2/AGENTS.md", n);
    }
    link(".k2/skills/a/SKILL.md", ".claude/skills/a/SKILL.md");
    link(".k2", ".k2so");
    link(".k2/AGENTS.md", "sub/CLAUDE.md");
    *f.host.conflicts.lock().unwrap() = Some(ws.join(".k2/conflicts"));
    let links = [
        "CLAUDE.md",
        "AGENTS.md",
        "GEMINI.md",
        "AGENT.md",
        ".claude/skills/a/SKILL.md",
        ".k2so",
        "sub/CLAUDE.md",
    ];

    for (name, folder) in [("notes.md", ""), ("sub/x.md", "sub/")] {
        let path = ws.join(name);
        fs::write(&path, INSIDE).unwrap();
        let base = path.file_name().unwrap().to_str().unwrap().to_owned();
        // a temp file an interrupted write left, and a link named like one
        let stale = ws.join(format!("{folder}.{base}.~mp1-1.tmp"));
        fs::write(&stale, b"stale").unwrap();
        let temp_link = format!("{folder}.{base}.~mp1-2.tmp");
        link(".k2/AGENTS.md", &temp_link);

        let s = f
            .open_text(name, &path)
            .unwrap_or_else(|e| panic!("{name}: refused by a link elsewhere in the root: {e}"));
        let c = s.join(agent(), Stay::Held).unwrap().conn;
        assert_eq!(text_of(&s), "inside\n", "{name}: read");
        assert!(!stale.exists(), "{name}: the stale temp file is cleaned");
        assert!(
            fs::symlink_metadata(ws.join(&temp_link))
                .unwrap()
                .is_symlink(),
            "{name}: a link with a temp's name is skipped, never removed"
        );
        fs::write(&path, b"saved outside\n").unwrap();
        assert!(
            matches!(s.file_changed(), Ok(DiskCheck::Ingested { .. })),
            "{name}: reconcile"
        );
        s.replace_text(c, TextFilePack::ROOT, "written back\n")
            .unwrap();
        let out = s.flush(c).unwrap();
        assert!(out.written, "{name}: write-back: {out:?}");
        assert_eq!(fs::read(&path).unwrap(), b"written back\n", "{name}");
        assert_eq!(out.disk, Some(DiskState::Clean), "{name}");
    }

    // tier 0: a conflict copy in the host's folder under `.k2/`
    for (name, folder) in [("a.bin", ""), ("sub/b.bin", "sub/")] {
        let path = ws.join(name);
        fs::write(&path, b"v1").unwrap();
        let base = path.file_name().unwrap().to_str().unwrap().to_owned();
        let stale = ws.join(format!("{folder}.{base}.~mp1-1.tmp"));
        fs::write(&stale, b"stale").unwrap();
        let s = f
            .open_blob(name, &path)
            .unwrap_or_else(|e| panic!("{name}: refused by a link elsewhere in the root: {e}"));
        assert!(!stale.exists(), "{name}: the stale temp file is cleaned");
        let c = s.join(agent(), Stay::Held).unwrap().conn;
        assert_eq!(bytes_of(&s), b"v1", "{name}: read");
        let v = s.status().unwrap().version;
        s.acquire_lease(c, None).unwrap();
        let w = s.write_bytes(c, b"ours", v).unwrap();
        assert!(w.written, "{name}: write-back");
        f.advance(1_000);
        let tmp = path.with_file_name(".app-save");
        fs::write(&tmp, b"theirs").unwrap();
        fs::rename(&tmp, &path).unwrap();
        let out = s.file_changed().unwrap();
        let DiskCheck::Conflict {
            copy: Some(copy), ..
        } = out
        else {
            panic!("{name}: a conflict copy is placed: {out:?}");
        };
        assert!(
            copy.starts_with(ws.join(".k2/conflicts")),
            "{name}: {copy:?}"
        );
        assert_eq!(fs::read(&copy).unwrap(), b"ours", "{name}: the copy");
        s.release_lease(c).unwrap();
    }

    // every link is still a link, and what it points to is untouched
    for l in links {
        assert!(
            fs::symlink_metadata(ws.join(l)).unwrap().is_symlink(),
            "{l} is still a link"
        );
    }
    assert_eq!(fs::read(ws.join(".k2/AGENTS.md")).unwrap(), b"agents\n");
    assert_eq!(
        fs::read(ws.join(".k2/skills/a/SKILL.md")).unwrap(),
        b"skill\n"
    );
}
