//! A live doc never grows past its pack's live size limit ([`Pack::max_file_bytes`], the cap
//! the pack's decode applies when the file opens): a change that would make the file the doc
//! writes back larger is refused with the cap's own code ([`SessionError::LiveFileCap`],
//! `MPC-E910`, exit 2), nothing applied and nothing dropped, on every write path and on either
//! engine (the columns, [`cols`]). The size is the write-back's bytes for this doc (its own
//! byte-order mark and line endings), never its text's; every row asserts it before and after,
//! as [`Session::read`]'s `bytes` give it (the file the write-back writes).
//!
//! Plants (`MPC_BETA_PLANT`, `crate::beta_plant`), one per run, each caught at its rows'
//! asserts: `live-cap-skipped` (the check bypassed), `live-cap-measures-text` (the size counted
//! as the text's bytes alone), `live-cap-at-the-cap-refused` (a doc at exactly the cap counted
//! as past it).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore};
use crate::text::diff::Hunk;
use crate::tools::session_exit;

type R<T> = std::result::Result<T, SessionError>;

/// The cap the rows' pack opens files up to, in bytes on disk.
const CAP: usize = 64;
/// The kit's plain-text pack under that cap.
const PACK: TextFilePack = TextFilePack::new("markdown", CAP);
const ROOT: &str = TextFilePack::ROOT;
const BOM: &[u8] = b"\xEF\xBB\xBF";

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

/// The host's keys (a stand-in for a host's key service): per doc, from its id.
#[cfg(feature = "native")]
#[derive(Default)]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &str| {
            let mut m = b"host master".to_vec();
            m.extend_from_slice(label.as_bytes());
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at("digest"), at("secret")))
    }
}

/// An engine column: the same row on each engine a doc can be made on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Yrs,
    #[cfg(feature = "native")]
    Native,
}

/// Every column this build has: Yrs, and with feature `native` the native engine.
fn cols() -> Vec<Col> {
    let yrs = [Col::Yrs];
    #[cfg(feature = "native")]
    return yrs.into_iter().chain([Col::Native]).collect();
    #[cfg(not(feature = "native"))]
    yrs.to_vec()
}

impl Col {
    fn opts(self) -> OpenOptions {
        #[cfg(feature = "native")]
        if self == Col::Native {
            return OpenOptions::new().engine(DocEngine::Native);
        }
        OpenOptions::new()
    }
}

fn config() -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        ..Config::default()
    }
}

struct Fx {
    dir: PathBuf,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A store and a manager in a folder of their own; `ws` is the files' folder.
fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-livecap-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let mgr = SessionManager::new(store, host, config());
    #[cfg(feature = "native")]
    let mgr = mgr.with_native_keys(Arc::new(Keys));
    Fx { dir, mgr }
}

impl Fx {
    fn ws(&self) -> PathBuf {
        self.dir.join("ws")
    }

    /// Open the file `name` (written first with `bytes`, unless `None`) on `col`'s engine.
    fn open(&self, name: &str, bytes: Option<&[u8]>, col: Col) -> R<Arc<Session>> {
        let p = self.ws().join(name);
        if let Some(b) = bytes {
            fs::write(&p, b).unwrap();
        }
        self.mgr
            .open_file_with(Arc::new(PACK), &key(name), &p, &self.ws(), &col.opts())
    }
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn agent(pid: &str) -> Participant {
    Participant::new(pid, pid, "#654321", ParticipantKind::Agent, "cli")
}

/// The file the doc writes back, as the write-back writes it.
fn file_bytes(s: &Session, c: ConnId) -> Vec<u8> {
    s.read(c).unwrap().bytes
}

fn size(s: &Session, c: ConnId) -> usize {
    file_bytes(s, c).len()
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

fn ins(at: usize, t: &str) -> Hunk {
    Hunk {
        start: at,
        end: at,
        insert: t.into(),
    }
}

fn put(s: &Session, c: ConnId, hunks: Vec<Hunk>) -> R<EditResult> {
    s.edit(
        c,
        vec![Edit::Text {
            root: ROOT.into(),
            hunks,
        }],
        None,
    )
}

/// `e` is the cap's refusal: `MPC-E910`, exit 2, at `limit` [`CAP`], what it would have made.
fn is_cap(e: &SessionError, would_be: usize) -> bool {
    matches!(e, SessionError::LiveFileCap { limit, would_be: w } if *limit == CAP && *w == would_be)
        && e.report().id() == "MPC-E910"
        && session_exit(e) == 2
}

/// A file of exactly [`CAP`] bytes, LF, no BOM.
fn lf_at_cap() -> Vec<u8> {
    let mut b = b"abcdefghi\n".repeat(6);
    b.extend_from_slice(b"wxyz");
    assert_eq!(b.len(), CAP);
    b
}

/// A file of exactly [`CAP`] bytes, CRLF with a BOM: 56 bytes of text (five line breaks, each
/// two bytes in the file, and the BOM's three).
fn crlf_bom_at_cap() -> Vec<u8> {
    let mut b = BOM.to_vec();
    b.extend_from_slice(&b"abcdefghij\r\n".repeat(5));
    b.push(b'x');
    assert_eq!(b.len(), CAP);
    b
}

// ---------------------------------------------------------------------------------------------
// The boundary, LF with no BOM: the file is the text

/// (a) A change landing an LF doc at exactly the cap is applied.
#[test]
fn lf_a_change_to_exactly_the_cap_is_applied() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("lf-at");
        let s = f.open("a.md", Some(b"one\n"), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        assert_eq!(size(&s, p), 4, "row {col:?}: the size before");
        put(&s, p, vec![ins(4, &"x".repeat(CAP - 4))])
            .unwrap_or_else(|e| panic!("row {col:?}: applied at exactly the cap: {e:?}"));
        assert_eq!(size(&s, p), CAP, "row {col:?}: applied at exactly the cap");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// (a) One byte over the cap is refused: nothing applied, nothing dropped.
#[test]
fn lf_a_change_one_byte_over_the_cap_is_refused() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("lf-over");
        let s = f.open("a.md", Some(&lf_at_cap()), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        let (v, before) = (s.read(p).unwrap().version, file_bytes(&s, p));
        assert_eq!(before.len(), CAP, "row {col:?}: the size before");
        match put(&s, p, vec![ins(0, "!")]) {
            Err(e) => assert!(
                is_cap(&e, CAP + 1),
                "row {col:?}: refused past the cap: {e:?}"
            ),
            Ok(_) => panic!("row {col:?}: refused past the cap, but it applied"),
        }
        assert_eq!(
            s.read(p).unwrap().version,
            v,
            "row {col:?}: nothing applied"
        );
        assert_eq!(file_bytes(&s, p), before, "row {col:?}: nothing dropped");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

// ---------------------------------------------------------------------------------------------
// The boundary, CRLF with a BOM: the file is larger than the text (the look-alike's row)

/// (b) A change landing a CRLF doc with a BOM at exactly the cap is applied: its line breaks
/// count two bytes each, and the BOM three.
#[test]
fn crlf_bom_a_change_to_exactly_the_cap_is_applied() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("crlf-at");
        let mut file = BOM.to_vec();
        file.extend_from_slice(b"one\r\n");
        let s = f.open("a.md", Some(&file), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        assert_eq!(size(&s, p), 8, "row {col:?}: the size before");
        // 44 bytes of text with four breaks (48 in the file), then 8: the file at 64
        let add = format!("{}12345678", "abcdefghij\n".repeat(4));
        put(&s, p, vec![ins(4, &add)])
            .unwrap_or_else(|e| panic!("row {col:?}: applied at exactly the cap: {e:?}"));
        assert_eq!(size(&s, p), CAP, "row {col:?}: applied at exactly the cap");
        assert_eq!(
            text(&s, p).len(),
            56,
            "row {col:?}: the text is smaller than the file"
        );
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// (b) One byte over the cap is refused on a CRLF doc with a BOM, though its text (56 bytes)
/// is well under it: the file is what is measured.
#[test]
fn crlf_bom_a_change_one_byte_over_the_cap_is_refused() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("crlf-over");
        let s = f.open("a.md", Some(&crlf_bom_at_cap()), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        let (v, before) = (s.read(p).unwrap().version, file_bytes(&s, p));
        assert_eq!(before.len(), CAP, "row {col:?}: the size before");
        assert_eq!(text(&s, p).len(), 56, "row {col:?}: the text before");
        match put(&s, p, vec![ins(0, "z")]) {
            Err(e) => assert!(
                is_cap(&e, CAP + 1),
                "row {col:?}: refused past the cap: {e:?}"
            ),
            Ok(_) => panic!("row {col:?}: refused past the cap, but it applied"),
        }
        assert_eq!(
            s.read(p).unwrap().version,
            v,
            "row {col:?}: nothing applied"
        );
        assert_eq!(file_bytes(&s, p), before, "row {col:?}: nothing dropped");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

// ---------------------------------------------------------------------------------------------
// (c) The direct check of the look-alike: filled to the cap by the check itself, written back,
// closed and opened again, the doc opens live and its file is exactly the cap

/// Fill the doc one byte at a time until the cap refuses one, write it back and close it, then
/// open the file again on the same store and on a new one (the open check, the pack's decode):
/// both live, the file exactly [`CAP`] bytes.
fn filled_reopens_live(row: &str, start: &[u8]) {
    let mut exercised = 0;
    for col in cols() {
        let f = fx(row);
        let s = f.open("a.md", Some(start), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        assert_eq!(
            size(&s, p),
            start.len(),
            "row {row} {col:?}: the size before"
        );
        let mut refused = None;
        for _ in 0..4 * CAP {
            let at = text(&s, p).len();
            if let Err(e) = put(&s, p, vec![ins(at, "x")]) {
                refused = Some(e);
                break;
            }
        }
        let Some(e) = refused else {
            panic!("row {row} {col:?}: the fill was never refused past the cap");
        };
        let at = size(&s, p);
        assert!(
            is_cap(&e, at + 1),
            "row {row} {col:?}: refused past the cap: {e:?}"
        );
        assert_eq!(at, CAP, "row {row} {col:?}: filled to exactly the cap");
        // written back, then closed
        s.flush(p).unwrap();
        let live = file_bytes(&s, p);
        drop(s);
        assert!(f.mgr.close(&key("a.md"), "row").unwrap());
        let on_disk = fs::read(f.ws().join("a.md")).unwrap();
        assert_eq!(
            on_disk.len(),
            CAP,
            "row {row} {col:?}: the file at exactly the cap"
        );
        assert_eq!(on_disk, live, "row {row} {col:?}: the file is the doc");
        // opened again on the same store: live, the file as it was
        let s = f
            .open("a.md", None, col)
            .unwrap_or_else(|e| panic!("row {row} {col:?}: reopens live: {e:?}"));
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        assert_eq!(
            s.status().unwrap().declined,
            None,
            "row {row} {col:?}: reopens live"
        );
        assert_eq!(
            size(&s, p),
            CAP,
            "row {row} {col:?}: the size after the reopen"
        );
        // and on a new store, where the pack's decode is the open check
        let g = fx(row);
        fs::write(g.ws().join("a.md"), &on_disk).unwrap();
        let t = g
            .open("a.md", None, col)
            .unwrap_or_else(|e| panic!("row {row} {col:?}: opens live at the open check: {e:?}"));
        let q = t.join(person("q"), Stay::Held).unwrap().conn;
        assert_eq!(
            t.status().unwrap().declined,
            None,
            "row {row} {col:?}: opens live"
        );
        assert_eq!(
            file_bytes(&t, q),
            on_disk,
            "row {row} {col:?}: the same file"
        );
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// (c) for (a): LF, no BOM.
#[test]
fn lf_filled_to_the_cap_reopens_live_with_its_file_at_the_cap() {
    filled_reopens_live("lf-fill", b"one\n");
}

/// (c) for (b): CRLF with a BOM; counting the text alone would let it fill past the file's cap.
#[test]
fn crlf_bom_filled_to_the_cap_reopens_live_with_its_file_at_the_cap() {
    let mut start = BOM.to_vec();
    start.extend_from_slice(b"one\r\ntwo\r\n");
    filled_reopens_live("crlf-fill", &start);
}

// ---------------------------------------------------------------------------------------------
// Every write path reaches the check

/// `edit_at_base` (the client's hunk channel): refused with the cap's report, nothing applied.
#[test]
fn edit_at_base_past_the_cap_is_refused() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("at-base");
        let s = f.open("a.md", Some(&lf_at_cap()), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        let (v, before) = (s.read(p).unwrap().version, file_bytes(&s, p));
        assert_eq!(before.len(), CAP, "row {col:?}: the size before");
        match s.edit_at_base(p, ROOT, v, vec![ins(0, "ab")], &EditOptions::default()) {
            Err(r) => assert!(
                r.id() == "MPC-E910" && r.exit() == 2,
                "row {col:?}: refused past the cap: {r:?}"
            ),
            Ok(_) => panic!("row {col:?}: refused past the cap, but it applied"),
        }
        assert_eq!(
            s.read(p).unwrap().version,
            v,
            "row {col:?}: nothing applied"
        );
        assert_eq!(file_bytes(&s, p), before, "row {col:?}: the size after");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// An agent's edit verb (`append`): refused with the cap's report and exit, nothing applied.
#[test]
fn an_agent_verb_past_the_cap_is_refused() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("verb");
        let s = f.open("a.md", Some(&lf_at_cap()), col).unwrap();
        let a = s.join(agent("bot"), Stay::Held).unwrap().conn;
        let (v, before) = (s.read(a).unwrap().version, file_bytes(&s, a));
        assert_eq!(before.len(), CAP, "row {col:?}: the size before");
        match s.run_tool(a, ROOT, &["append".to_owned()], b"more\n") {
            Err(e) => {
                let r = crate::errors::Refusal::report(&e);
                assert!(
                    r.id() == "MPC-E910" && e.exit() == 2,
                    "row {col:?}: refused past the cap: {r:?}"
                );
            }
            Ok(o) => panic!("row {col:?}: refused past the cap, but it ran: {o:?}"),
        }
        assert_eq!(
            s.read(a).unwrap().version,
            v,
            "row {col:?}: nothing applied"
        );
        assert_eq!(file_bytes(&s, a), before, "row {col:?}: the size after");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// `write --base`'s merge: refused with the cap's refusal, nothing applied.
#[test]
fn a_write_base_merge_past_the_cap_is_refused() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("write-base");
        let s = f.open("a.md", Some(&lf_at_cap()), col).unwrap();
        let a = s.join(agent("bot"), Stay::Held).unwrap().conn;
        let (v, before) = (s.read(a).unwrap().version, file_bytes(&s, a));
        assert_eq!(before.len(), CAP, "row {col:?}: the size before");
        let mut new = text(&s, a);
        new.push_str("\nmore\n");
        match s.write_base(a, ROOT, v, &new) {
            Err(e) => assert!(
                is_cap(&e, CAP + 6),
                "row {col:?}: refused past the cap: {e:?}"
            ),
            Ok(o) => panic!("row {col:?}: refused past the cap, but: {o:?}"),
        }
        assert_eq!(
            s.read(a).unwrap().version,
            v,
            "row {col:?}: nothing applied"
        );
        assert_eq!(file_bytes(&s, a), before, "row {col:?}: the size after");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// An undo that would put text back past the cap (someone else filled the room it left): refused
/// with the cap's refusal, nothing applied.
#[test]
fn an_undo_past_the_cap_is_refused() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("undo");
        let s = f.open("a.md", Some(&lf_at_cap()), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        let q = s.join(person("q"), Stay::Held).unwrap().conn;
        assert_eq!(size(&s, p), CAP, "row {col:?}: the size before");
        // p deletes three bytes; q fills two of them
        put(
            &s,
            p,
            vec![Hunk {
                start: 0,
                end: 3,
                insert: String::new(),
            }],
        )
        .unwrap();
        put(&s, q, vec![ins(10, "XY")]).unwrap();
        let (v, before) = (s.read(p).unwrap().version, file_bytes(&s, p));
        assert_eq!(
            before.len(),
            CAP - 1,
            "row {col:?}: the size before the undo"
        );
        match s.undo(p, 1) {
            Err(e) => assert!(
                is_cap(&e, CAP + 2),
                "row {col:?}: refused past the cap: {e:?}"
            ),
            Ok(o) => panic!("row {col:?}: refused past the cap, but: {o:?}"),
        }
        assert_eq!(
            s.read(p).unwrap().version,
            v,
            "row {col:?}: nothing applied"
        );
        assert_eq!(file_bytes(&s, p), before, "row {col:?}: the size after");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

// ---------------------------------------------------------------------------------------------
// Outside saves: the person's file, never refused here

/// An outside save past the cap is declined `too_large` by the pack's decode, as at open (the
/// host's tier decision): the doc as it was, the person's file kept as they saved it, and a new
/// open of it declined the same way. Today's behaviour, unchanged by the live check.
#[test]
fn an_outside_save_past_the_cap_is_declined_as_at_open() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("save-over");
        let s = f.open("a.md", Some(b"one\n"), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        assert_eq!(size(&s, p), 4, "row {col:?}: the size before");
        let saved = "y".repeat(CAP + 36);
        fs::write(f.ws().join("a.md"), &saved).unwrap();
        match s.check_disk().unwrap() {
            DiskCheck::Declined(d) => assert_eq!(d.code, "too_large", "row {col:?}"),
            o => panic!("row {col:?}: the save is declined as at open: {o:?}"),
        }
        assert_eq!(text(&s, p), "one\n", "row {col:?}: the doc as it was");
        assert_eq!(size(&s, p), 4, "row {col:?}: the size after");
        let on_disk = fs::read(f.ws().join("a.md")).unwrap();
        assert_eq!(
            on_disk,
            saved.as_bytes(),
            "row {col:?}: the person's file is kept"
        );
        // a new open of it: declined at the open check, as before
        let g = fx("save-over-open");
        match g.open("a.md", Some(saved.as_bytes()), col) {
            Err(SessionError::Declined(d)) => assert_eq!(d.code, "too_large", "row {col:?}"),
            Err(e) => panic!("row {col:?}: declined too_large at open: {e:?}"),
            Ok(_) => panic!("row {col:?}: declined too_large at open, but it opened"),
        }
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// An outside save within the cap, merged with live edits, can make the doc larger than the cap:
/// it is taken (never refused). The doc then keeps what it holds: a delete applies, a change of
/// the same size applies, and only a change that grows it is refused.
#[test]
fn a_doc_over_the_cap_keeps_what_it_holds_and_can_shrink() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("over");
        let s = f.open("a.md", Some(b"one\n"), col).unwrap();
        let p = s.join(person("p"), Stay::Held).unwrap().conn;
        assert_eq!(size(&s, p), 4, "row {col:?}: the size before");
        // a live line (not written back yet), then the person's save of another line
        let live = format!("{}\n", "a".repeat(19));
        put(&s, p, vec![ins(4, &live)]).unwrap();
        assert_eq!(size(&s, p), 24, "row {col:?}: the live doc");
        let saved = format!("one\n{}\n", "b".repeat(49));
        assert!(saved.len() <= CAP, "the save itself is within the cap");
        fs::write(f.ws().join("a.md"), &saved).unwrap();
        match s.check_disk().unwrap() {
            DiskCheck::Ingested { .. } => {}
            o => panic!("row {col:?}: the save is merged, never refused: {o:?}"),
        }
        let over = size(&s, p);
        assert_eq!(over, 74, "row {col:?}: both lines kept, past the cap");
        let t = text(&s, p);
        // a delete applies
        put(
            &s,
            p,
            vec![Hunk {
                start: 0,
                end: 4,
                insert: String::new(),
            }],
        )
        .unwrap_or_else(|e| panic!("row {col:?}: a delete applies over the cap: {e:?}"));
        assert_eq!(
            size(&s, p),
            over - 4,
            "row {col:?}: the size after the delete"
        );
        // a change of the same size applies
        put(
            &s,
            p,
            vec![Hunk {
                start: 0,
                end: 1,
                insert: "A".into(),
            }],
        )
        .unwrap_or_else(|e| panic!("row {col:?}: a same-size change applies: {e:?}"));
        assert_eq!(
            size(&s, p),
            over - 4,
            "row {col:?}: the size after the same-size change"
        );
        // a change that grows it is refused, nothing dropped
        let (v, before) = (s.read(p).unwrap().version, file_bytes(&s, p));
        match put(&s, p, vec![ins(0, "+")]) {
            Err(e) => assert!(
                is_cap(&e, over - 4 + 1),
                "row {col:?}: refused past the cap: {e:?}"
            ),
            Ok(_) => panic!("row {col:?}: refused past the cap, but it applied"),
        }
        assert_eq!(
            s.read(p).unwrap().version,
            v,
            "row {col:?}: nothing applied"
        );
        assert_eq!(file_bytes(&s, p), before, "row {col:?}: nothing dropped");
        assert_ne!(
            t,
            text(&s, p),
            "row {col:?}: the doc moved on from the merge"
        );
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}
