//! The engine switch's session rows (`engine_switch.rs`), through real sessions and the
//! manager's verbs: round trips both ways (plain, Unicode with a BOM and CRLF, many authors),
//! identity, the checks before and after the commit and their restores, busy and live sessions
//! (the lock held through the check), the gate and the limits, the native engine's row at the
//! head, the old copy (revert, carry, confirm), erasure while a switch is pending and after it
//! is confirmed, and an open's restore of a switch that wasn't verified.
//!
//! Each row's own asserts say `row:`; a plant (`MPC_BETA_PLANT`) fails the rows
//! `tools/tests/full.sh` names, each at such an assert.

// a build without the native engine runs one row of these (the switch needs the engine), so
// some helpers and imports serve the native build alone
#![allow(dead_code, unused_imports)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::session::{
    DocEngine, LogQuery, Participant, ParticipantKind, SessionManager, Stay, SwitchOptions,
    Switched, TextFilePack,
};
use crate::store::{DocKey, DocStore};

/// The text pack, its file limit above the native engine's live-text cap (so the cap, not the
/// pack, is what a doc meets).
const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

struct H {
    now: AtomicU64,
    events: Mutex<Vec<AuditEvent>>,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        self.events.lock().unwrap().push(e.clone());
    }
}

struct Fx {
    dir: std::path::PathBuf,
    store: Arc<DocStore>,
    host: Arc<H>,
    mgr: Option<SessionManager>,
    beta: bool,
    with_keys: bool,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if let Some(m) = self.mgr.take() {
            let _ = m.release();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn config(beta: bool) -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: beta,
        ..Config::default()
    }
}

impl Fx {
    fn new(tag: &str) -> Fx {
        Fx::with(tag, true, true)
    }

    fn with(tag: &str, beta: bool, with_keys: bool) -> Fx {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "k2mb-switch-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let host = Arc::new(H {
            now: AtomicU64::new(1_900_000_000_000),
            events: Mutex::new(Vec::new()),
        });
        let mut fx = Fx {
            dir,
            store,
            host,
            mgr: None,
            beta,
            with_keys,
        };
        fx.restart();
        fx
    }

    /// Close every session and open the store with a new manager (a restart).
    fn restart(&mut self) {
        if let Some(m) = self.mgr.take() {
            let _ = m.release();
        }
        let m = SessionManager::new(self.store.clone(), self.host.clone(), config(self.beta));
        self.mgr = Some(m);
    }

    fn m(&self) -> &SessionManager {
        self.mgr.as_ref().expect("a manager")
    }

    fn make(&self, k: &DocKey, bytes: &[u8], native: bool) -> Arc<Session> {
        let opts = {
            assert!(!native);
            crate::session::OpenOptions::new()
        };
        let s = self
            .m()
            .open_with(Arc::new(MD), k, Some(bytes), &opts)
            .unwrap();
        assert_eq!(s.is_native_for_tests().unwrap(), native, "its engine");
        s
    }

    fn open(&self, k: &DocKey) -> Arc<Session> {
        self.m().open(Arc::new(MD), k, None).unwrap()
    }

    fn id(&self, k: &DocKey) -> DocId {
        self.store.find(k).unwrap().expect("the doc is stored")
    }

    /// The store file's bytes, hashed: "nothing written" compares them.
    fn file_sha(&self) -> [u8; 32] {
        crate::hash::sha256(&std::fs::read(self.dir.join("docs.redb")).unwrap())
    }

    fn events(&self) -> Vec<AuditEvent> {
        self.host.events.lock().unwrap().clone()
    }
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

fn who(pid: &str, kind: ParticipantKind) -> Participant {
    Participant::new(pid, pid, "#123456", kind, "tab")
}

fn join(s: &Session, pid: &str, kind: ParticipantKind) -> ConnId {
    s.join(who(pid, kind), Stay::Held).unwrap().conn
}

fn native_bit(s: &DocStore) -> bool {
    s.required_features().unwrap() & crate::store::FEATURE_NATIVE != 0
}

fn engine(native: bool) -> DocEngine {
    assert!(!native);
    DocEngine::Standard
}

/// Switch doc `k` to `to_native`'s engine, by `ada`.
fn switch(fx: &Fx, k: &DocKey, to_native: bool) -> Result<Switched> {
    let opts = SwitchOptions::new();
    if to_native {
        return fx.m().switch_to_native(Arc::new(MD), k, "ada", &opts);
    }
    fx.m().switch_to_standard(Arc::new(MD), k, "ada", &opts)
}

/// A doc as people read it, through a reader's connection.
#[derive(Debug, Clone, PartialEq, Eq)]
struct View {
    texts: Vec<(String, String)>,
    file: Vec<u8>,
    porcelain: String,
    lines: Vec<String>,
    /// The log (changes and versions), the switch's own version left out.
    log: Vec<String>,
    approvals: Vec<String>,
    version: Seq,
}

fn view(s: &Session, reader: ConnId) -> View {
    let r = s.read(reader).unwrap();
    let blame = s.blame(reader, ROOT, None).unwrap();
    let log = s
        .log(reader, &LogQuery::default())
        .unwrap()
        .into_iter()
        .map(|i| format!("{i:?}"))
        .filter(|i| !i.contains(crate::store::SWITCH_VERSION_NAME))
        .collect();
    View {
        texts: r.text_by_root.clone(),
        file: r.bytes.clone(),
        porcelain: blame.porcelain(),
        lines: blame.lines.iter().map(unnumbered).collect(),
        log,
        approvals: s
            .approvals(reader)
            .unwrap()
            .into_iter()
            .map(|a| format!("{a:?}"))
            .collect(),
        version: r.version,
    }
}

/// A blame line without its number (an edit above it moves it).
fn unnumbered(l: &crate::session::BlameLine) -> String {
    let mut l = l.clone();
    l.line = 0;
    format!("{l:?}")
}

type Script = fn(&Session, &dyn Fn(&str, ParticipantKind) -> ConnId);

/// A doc made on `native`'s engine from `first`, worked by `script` through a session.
fn worked(fx: &Fx, k: &DocKey, native: bool, first: &str, script: Script) {
    let s = fx.make(k, first.as_bytes(), native);
    let j = |pid: &str, kind: ParticipantKind| join(&s, pid, kind);
    script(&s, &j);
}

/// Doc `k` through a switch to the other engine and back, each hop through the manager's
/// verbs and real sessions: at each, the text and the file equal, blame's porcelain equal,
/// the log, versions and approvals equal, the head unchanged; then the next edit is at the head
/// plus one and blames only its own line. Each hop's switch is confirmed before the next.
fn round_trip(fx: &Fx, k: &DocKey, what: &str) -> u64 {
    let start = fx.open(k).is_native_for_tests().unwrap();
    let mut hops = 0;
    for to in [!start, start] {
        let s = fx.open(k);
        let r = join(&s, "reader", ParticipantKind::Person);
        let before = view(&s, r);
        assert!(
            before.lines.len() > 2 && before.version > 2,
            "{what}: a worked doc (the vacuous-pass guard)"
        );
        let sw = switch(fx, k, to)
            .unwrap_or_else(|e| panic!("row: {what}: hop {hops}: the switch failed: {e:?}"));
        assert!(
            !sw.already,
            "row: {what}: hop {hops}: a switch, not a no-op"
        );
        assert_eq!(sw.to, engine(to), "row: {what}: hop {hops}: its target");
        println!(
            "{what}: hop {hops} to {:?}: runs {}, clients {}, roots live {} stand-in {} cleared {}, \
             parked rows {} bytes {}, lock {} ms",
            sw.to,
            sw.runs,
            sw.clients_minted,
            sw.roots_live,
            sw.roots_stand_in,
            sw.roots_cleared,
            sw.parked_rows,
            sw.parked_bytes,
            sw.lock_ms
        );
        drop(s);
        let s = fx.open(k);
        assert_eq!(
            s.is_native_for_tests().unwrap(),
            to,
            "row: {what}: hop {hops}: the reopened doc is on the new engine"
        );
        let r = join(&s, "reader", ParticipantKind::Person);
        let after = view(&s, r);
        assert_eq!(
            after.texts, before.texts,
            "row: {what}: hop {hops}: the text"
        );
        assert_eq!(
            after.file, before.file,
            "row: {what}: hop {hops}: the file bytes"
        );
        assert_eq!(
            after.porcelain, before.porcelain,
            "row: {what}: hop {hops}: blame's porcelain"
        );
        assert_eq!(after.log, before.log, "row: {what}: hop {hops}: the log");
        assert_eq!(
            after.approvals, before.approvals,
            "row: {what}: hop {hops}: the approvals"
        );
        assert_eq!(
            after.version, before.version,
            "row: {what}: hop {hops}: the head (seqs unchanged)"
        );
        // the next edit: at the head plus one, and blamed alone
        let p = join(&s, "nia", ParticipantKind::Person);
        let e = s
            .edit(
                p,
                vec![Edit::Text {
                    root: ROOT.into(),
                    hunks: vec![Hunk {
                        start: 0,
                        end: 0,
                        insert: "the next line\n".into(),
                    }],
                }],
                None,
            )
            .unwrap();
        assert_eq!(
            e.version,
            before.version + 1,
            "row: {what}: hop {hops}: the next edit is at the head plus one"
        );
        let b = s.blame(r, ROOT, None).unwrap();
        assert_eq!(
            (b.lines[0].change, b.lines[0].author.as_str()),
            (Some(before.version + 1), "nia"),
            "row: {what}: hop {hops}: the next edit's line blames it"
        );
        let rest: Vec<String> = b.lines[1..].iter().map(unnumbered).collect();
        assert_eq!(
            rest, before.lines,
            "row: {what}: hop {hops}: every other line blames as before"
        );
        fx.m().confirm_switch(k, "ada").unwrap();
        hops += 1;
    }
    hops
}

fn round_trips(tag: &str, first: &str, script: Script) {
    for native in [false, true] {
        let fx = Fx::new(tag);
        let k = key("d.md");
        worked(&fx, &k, native, first, script);
        let what = format!("{tag} from {:?}", engine(native));
        let hops = round_trip(&fx, &k, &what);
        assert_eq!(hops, 2, "row: {what}: both hops ran");
        println!("{what}: round trip equal at both hops");
    }
}

// ------------------------------------------------------------------------------- round trips

// ------------------------------------------------------------------------------ the checks

// ------------------------------------------------------------------------- busy and live

/// A pack with a structured root beside its text (the native engine takes text roots only).
struct Mixed;

impl Pack for Mixed {
    fn schema(&self) -> Schema {
        Schema {
            name: "mixed",
            roots: &[("body", Kind::Text), ("meta", Kind::Map)],
        }
    }
    fn decode(&self, b: &[u8]) -> std::result::Result<crate::session::PackContent, Declined> {
        Ok(crate::session::PackContent {
            roots: vec![
                (
                    "body".into(),
                    Neutral::Text(String::from_utf8_lossy(b).into_owned()),
                ),
                ("meta".into(), Neutral::Map(Default::default())),
            ],
            codec: Vec::new(),
        })
    }
    fn encode(&self, c: &[(String, Neutral)], _: &[u8]) -> std::result::Result<Vec<u8>, PackError> {
        match &c[0].1 {
            Neutral::Text(t) => Ok(t.clone().into_bytes()),
            _ => Ok(Vec::new()),
        }
    }
}

// ------------------------------------------------------- refused means nothing written

/// The store file is byte for byte what it was (`sha`): a refused call wrote nothing.
#[track_caller]
fn unchanged(fx: &Fx, sha: [u8; 32], what: &str) {
    assert!(
        fx.file_sha() == sha,
        "row: {what}: refused, and the store file changed"
    );
}

/// The id of a refused call's error.
#[track_caller]
fn refused_id<T: std::fmt::Debug>(r: Result<T>, what: &str) -> &'static str {
    match r {
        Ok(v) => panic!("row: {what}: not refused: {v:?}"),
        Err(e) => e.report().id(),
    }
}

/// Doc `name` made on `native`'s engine through its file in the fixture's `ws` (from `first`).
fn make_file(fx: &Fx, name: &str, native: bool, first: &str) -> Arc<Session> {
    let ws = fx.dir.join("ws");
    std::fs::write(ws.join(name), first).unwrap();
    let opts = crate::session::OpenOptions::new().engine(engine(native));
    let s = fx
        .m()
        .open_file_with(Arc::new(MD), &key(name), &ws.join(name), &ws, &opts)
        .unwrap();
    assert_eq!(s.is_native_for_tests().unwrap(), native);
    s
}

/// Stored doc `name` through its file in the fixture's `ws`.
fn open_file(fx: &Fx, name: &str) -> Arc<Session> {
    let ws = fx.dir.join("ws");
    fx.m()
        .open_file(Arc::new(MD), &key(name), &ws.join(name), &ws)
        .unwrap()
}

/// Doc `k`'s switch is pending (the setup of a revert's row formed).
#[track_caller]
fn pending(fx: &Fx, k: &DocKey) {
    assert!(
        fx.m().engine_info(k).unwrap().pending.is_some(),
        "row: the switch is pending"
    );
}

/// An edit through `s` that its file doesn't have yet (the write-back hasn't run).
fn unwritten_edit(s: &Session, line: &str) {
    let p = join(s, "ed", ParticipantKind::Person);
    let t = s.read(p).unwrap().text_by_root[0].1.clone();
    s.replace_text(p, ROOT, &format!("{t}{line}\n")).unwrap();
}

/// The salt the race's hook made, and the store file's hash right after it.
type Made = Arc<Mutex<Option<([u8; 16], [u8; 32])>>>;

/// Without the native engine, a revert of a switch from it (`MPC-E195`) writes nothing, the
/// doc unloaded first.
#[test]
fn revert_needs_the_engine_writes_nothing() {
    let mut fx = Fx::new("needs-engine");
    let k = key("d.md");
    fx.make(&k, b"# T\nfirst\n", false);
    let id = fx.id(&k);
    let head = fx.store.switch_head(id).unwrap();
    crate::store::engine_switch_tests::put_native_marker(&fx.store, id, head);
    fx.restart();
    let sha = fx.file_sha();
    let r = fx.m().revert_switch(Arc::new(MD), &k, "ada");
    assert_eq!(refused_id(r, "E195"), "MPC-E195");
    unchanged(&fx, sha, "a switch from the native engine (MPC-E195)");
}

// --------------------------------------------------------------------- the lock-time sweep

/// A seeded generator (xorshift): the sweep's docs are the same on every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// Words of the sweep's text: mostly ASCII, some accented, Greek, Cyrillic, CJK, Hangul, RTL
/// and emoji (a ZWJ sequence among them), so bytes, scalars and UTF-16 units all differ.
const SWEEP_WORDS: &[&str] = &[
    "the", "plan", "for", "review", "section", "draft", "notes", "team", "update", "budget",
    "design", "client", "meeting", "schedule", "item", "agreed", "follow", "next", "steps", "data",
    "report", "summary", "change", "with", "from", "about", "and", "to", "of", "a",
];
const SWEEP_WIDE: &[&str] = &[
    "café",
    "naïve",
    "Zürich",
    "façade",
    "São",
    "Ελληνικά",
    "Привет",
    "日本語",
    "漢字かな",
    "한국어",
    "مرحبا",
    "שלום",
    "👍",
    "🎉",
    "👩\u{200d}👩\u{200d}👧",
    "—",
    "…",
    "Straße",
];

/// About `chars` chars of the sweep's text (lines of words, some headings and bullets).
fn sweep_text(rng: &mut Rng, chars: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    let mut in_line = 0;
    while n < chars {
        if in_line == 0 {
            let lead = match rng.below(12) {
                0 => "# ",
                1 | 2 => "- ",
                _ => "",
            };
            out.push_str(lead);
            n += lead.len();
        }
        let w = match rng.below(12) {
            0 => SWEEP_WIDE[rng.below(SWEEP_WIDE.len())],
            _ => SWEEP_WORDS[rng.below(SWEEP_WORDS.len())],
        };
        out.push_str(w);
        n += w.chars().count();
        in_line += 1;
        if in_line >= 6 + rng.below(10) {
            out.push('\n');
            in_line = 0;
        } else {
            out.push(' ');
        }
        n += 1;
    }
    out
}

/// The first char boundary at or after `at` in `s`.
fn boundary(s: &str, mut at: usize) -> usize {
    while at < s.len() && !s.is_char_boundary(at) {
        at += 1;
    }
    at.min(s.len())
}

/// `s` cut to at most `bytes` bytes, on a char boundary.
fn cut_to(s: &mut String, bytes: usize) {
    let mut at = bytes.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    s.truncate(at);
}

/// How big a sweep doc grows: to about this many chars, or to just under this many bytes.
#[derive(Debug, Clone, Copy)]
enum SweepSize {
    Chars(usize),
    Bytes(usize),
}

/// A sweep doc at `k` on `native`'s engine, through its file: `initial_pct` of its size
/// imported from the file, the rest typed by six writers (four people, two agents) in `edits`
/// changes at seeded places, about one in seven of them a deletion, so runs interleave. Returns
/// the doc's text (checked against the doc) and how long it took to make.
fn sweep_doc(
    fx: &Fx,
    k: &DocKey,
    native: bool,
    size: SweepSize,
    edits: usize,
    initial_pct: usize,
) -> (String, u128) {
    let started = std::time::Instant::now();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    // the text's bytes per char, for a size in bytes
    let goal = match size {
        SweepSize::Chars(c) => c,
        SweepSize::Bytes(b) => b * 10 / 12,
    };
    let mut text = sweep_text(&mut rng, goal * initial_pct / 100);
    if let SweepSize::Bytes(b) = size {
        cut_to(&mut text, b);
    }
    let ws = fx.dir.join("ws");
    let path = ws.join(&k.path);
    std::fs::write(&path, &text).unwrap();
    let opts = crate::session::OpenOptions::new().engine(engine(native));
    let s = fx
        .m()
        .open_file_with(Arc::new(MD), k, &path, &ws, &opts)
        .unwrap();
    assert_eq!(s.is_native_for_tests().unwrap(), native);
    let writers: Vec<ConnId> = (0..6)
        .map(|i| {
            let kind = match i % 3 {
                2 => ParticipantKind::Agent,
                _ => ParticipantKind::Person,
            };
            join(&s, &format!("writer-{i}"), kind)
        })
        .collect();
    let inserts = edits - edits / 7;
    let mut inserted = 0usize;
    for step in 0..edits {
        let c = writers[rng.below(writers.len())];
        let hunk = if step % 7 == 6 && text.len() > 200 {
            let start = boundary(&text, rng.below(text.len() - 80));
            let end = boundary(&text, start + 5 + rng.below(55));
            Hunk {
                start,
                end,
                insert: String::new(),
            }
        } else {
            let chars = text.chars().count();
            let left = inserts.saturating_sub(inserted).max(1);
            let want = match size {
                SweepSize::Chars(g) => g.saturating_sub(chars) / left,
                SweepSize::Bytes(b) => b.saturating_sub(text.len()) * 10 / 12 / left,
            };
            inserted += 1;
            let mut chunk = sweep_text(&mut rng, want.max(4));
            if let SweepSize::Bytes(b) = size {
                cut_to(&mut chunk, b.saturating_sub(text.len()));
            }
            if chunk.is_empty() {
                continue;
            }
            // at a word's start: after the next space or line end from a seeded place
            let at = boundary(&text, rng.below(text.len() + 1));
            let at = text[at..]
                .find([' ', '\n'])
                .filter(|d| *d < 64)
                .map_or(at, |d| at + d + 1);
            Hunk {
                start: at,
                end: at,
                insert: chunk,
            }
        };
        text.replace_range(hunk.start..hunk.end, &hunk.insert);
        s.edit(
            c,
            vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![hunk],
            }],
            None,
        )
        .unwrap();
    }
    let r = join(&s, "reader", ParticipantKind::Person);
    assert_eq!(
        s.read(r).unwrap().text_by_root[0].1,
        text,
        "the sweep doc's text"
    );
    (text, started.elapsed().as_millis())
}

// --------------------------------------------------------------------------- the old copy

// ------------------------------------------------------------------------------ erasure

// ------------------------------------------------------------------------ restore on open

/// Without the native engine: a switch to the standard engine is a no-op, a revert with
/// nothing pending `MPC-E194`, a confirm a no-op, and the engine info the standard engine.
#[test]
fn switch_without_the_native_engine() {
    let fx = Fx::new("no-native");
    let k = key("d.md");
    fx.make(&k, b"# T\nfirst\n", false);
    assert!(switch(&fx, &k, false).unwrap().already, "row: a no-op");
    let e = fx
        .m()
        .revert_switch(Arc::new(MD), &k, "ada")
        .expect_err("row: refused");
    assert_eq!(e.report().id(), "MPC-E194", "row: nothing to revert");
    assert!(fx.m().confirm_switch(&k, "ada").unwrap().already);
    let info = fx.m().engine_info(&k).unwrap();
    assert_eq!(info.engine, Some(DocEngine::Standard), "row: the engine");
    assert_eq!(info.pending, None);
    assert!(fx.m().pending_switches().unwrap().is_empty());
    let e = switch(&fx, &k, true).expect_err("row: refused");
    assert_eq!(
        e.report().id(),
        "MPC-E196",
        "row: no native engine: its Beta is off"
    );
}
