//! The re-mint's rows (`remint.rs`): a doc's live text rebuilt on the other engine with its
//! blame kept, both ways, for plain, Unicode and many-author docs made through real sessions
//! (people and agents editing, undo and revert putting text back); the decode check refusing a
//! corrupted target; and a revert's carry of the edits made since a switch.
//!
//! Each row compares, per live character, what blame resolves it to through the rows (the
//! author, the root's change, the restorer and the restoring change: `remint::attribution`,
//! blame's own rule, checked against the session's blame on each source), and per revert
//! record root, its change and whether it is live (`remint::record_roots`).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

use super::remint::{
    attribution, carry, decode_check, drop_last_char, record_roots, remint, roots_in, Attr, Check,
    Fresh, Mismatch, Reminted, Target,
};
use super::*;
use crate::session::{Participant, ParticipantKind, SessionManager, Stay, TextFilePack};
use crate::store::{BlameRows, ChangeInfo};

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 22);
const ROOT: &str = TextFilePack::ROOT;

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

struct Tmp(std::path::PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "k2mb-remint-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

/// The host's keys for native session docs: per doc, from its native id under a fixed master.
#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl crate::session::NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &[u8]| {
            let mut m = b"remint rows master ".to_vec();
            m.extend_from_slice(label);
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at(b"digest"), at(b"secret")))
    }
}

/// A switch's keys for its native target (the host's for the doc).
#[cfg(feature = "native")]
fn target_keys() -> crate::NativeKeys {
    crate::NativeKeys::new([0x3c; 32], [0x5a; 32])
}

fn mgr(s: &Arc<DocStore>) -> SessionManager {
    let host = Arc::new(H {
        now: AtomicU64::new(1_900_000_000_000),
    });
    #[cfg(feature = "native")]
    let c = Config {
        native_beta: true,
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        ..Config::default()
    };
    #[cfg(not(feature = "native"))]
    let c = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        ..Config::default()
    };
    with_keys(SessionManager::new(s.clone(), host, c))
}

/// `m` with the host's native keys ([`Keys`]) in a build with the native engine; `m` as it is
/// without it.
#[cfg(feature = "native")]
fn with_keys(m: SessionManager) -> SessionManager {
    m.with_native_keys(Arc::new(Keys))
}

/// `m` as it is: a build without the native engine has no keys to give.
#[cfg(not(feature = "native"))]
fn with_keys(m: SessionManager) -> SessionManager {
    m
}

fn who(pid: &str, kind: ParticipantKind) -> Participant {
    Participant::new(pid, pid, "#123456", kind, "tab")
}

/// A doc made through a session: `script` edits it as the people and agents it joins.
struct Worked {
    _tmp: Tmp,
    store: Arc<DocStore>,
    _mgr: SessionManager,
    s: Arc<Session>,
    id: DocId,
    reader: ConnId,
}

fn worked(
    tag: &str,
    native: bool,
    first: &str,
    script: impl FnOnce(&Session, &dyn Fn(&str, ParticipantKind) -> ConnId),
) -> Worked {
    let tmp = Tmp::new(tag);
    let store = Arc::new(DocStore::open(tmp.0.join("docs.redb")).unwrap());
    let m = mgr(&store);
    #[cfg(feature = "native")]
    let opts = crate::session::OpenOptions::new().engine(if native {
        crate::session::DocEngine::Native
    } else {
        crate::session::DocEngine::Standard
    });
    #[cfg(not(feature = "native"))]
    let opts = {
        assert!(!native, "a native source needs the native engine");
        crate::session::OpenOptions::new()
    };
    let s = m
        .open_with(Arc::new(MD), &key("d.md"), Some(first.as_bytes()), &opts)
        .unwrap();
    assert_eq!(
        s.is_native_for_tests().unwrap(),
        native,
        "{tag}: its engine"
    );
    let join = |pid: &str, kind: ParticipantKind| s.join(who(pid, kind), Stay::Held).unwrap().conn;
    script(&s, &join);
    let reader = join("reader", ParticipantKind::Person);
    let id = store.find(&key("d.md")).unwrap().unwrap();
    Worked {
        _tmp: tmp,
        store,
        _mgr: m,
        s,
        id,
        reader,
    }
}

/// The source as a re-mint reads it: the doc's texts and its rows.
fn rows_of(w: &Worked) -> BlameRows {
    let st = w.s.lock().unwrap();
    w.store.blame_rows(w.id, st.doc.max_clock()).unwrap()
}

fn texts_of_doc(d: &Doc) -> Vec<(&'static str, String)> {
    d.schema()
        .roots
        .iter()
        .map(|(r, _)| (*r, d.text(r).unwrap()))
        .collect()
}

/// The rows a store holds after writing `r` over `before`: the rebuilt tables replaced, the
/// fresh clients beside the doc's other clients.
fn after(before: &BlameRows, r: &Reminted) -> BlameRows {
    let mut owners = before.owners.clone();
    owners.extend(r.rows.owners.clone());
    BlameRows {
        owners,
        ..r.rows.clone()
    }
}

type Attrs = Vec<(&'static str, Vec<Attr>)>;

/// A line's blame: `(change, author, restored by, restored in)`.
type Line = (Option<Seq>, String, Option<String>, Option<Seq>);

/// Per line of each root, blame's choice among its characters (the rule on `BlameLine`), as
/// `(change, author, restored by, restored in)`.
fn lines(text: &str, attrs: &[Attr]) -> Vec<Line> {
    let mut out = Vec::new();
    let mut k = 0usize;
    for line in text.split_inclusive('\n') {
        let n = line.chars().count();
        let rank = |a: &Attr| {
            let restored = a.restored.as_ref().map(|r| r.1);
            (a.change.is_some(), a.change.unwrap_or(0), restored)
        };
        let mut best: Option<&Attr> = None;
        for a in &attrs[k..k + n] {
            if best.map_or(true, |b| rank(a) > rank(b)) {
                best = Some(a);
            }
        }
        let b = best.expect("a line has characters");
        out.push((
            b.change,
            b.author.clone(),
            b.restored.as_ref().map(|r| r.0.clone()),
            b.restored.as_ref().and_then(|r| r.1),
        ));
        k += n;
    }
    out
}

/// A change's summary from `w`'s store (the kept table: the same before and after a switch).
fn infos(w: &Worked) -> impl Fn(Seq) -> Option<ChangeInfo> + '_ {
    move |seq| w.store.change(w.id, seq).unwrap()
}

/// The source's attribution, checked line by line against the session's own blame (so the
/// rows' rule is blame's), with at least one restored character when `restored`.
fn source_attrs(w: &Worked, what: &str, restored: bool) -> Attrs {
    let rows = rows_of(w);
    let a = {
        let st = w.s.lock().unwrap();
        attribution(&st.doc, &rows, &infos(w)).unwrap()
    };
    let text = w.s.read(w.reader).unwrap().text_by_root[0].1.clone();
    let blame = w.s.blame(w.reader, ROOT, None).unwrap();
    let got: Vec<_> = blame
        .lines
        .iter()
        .map(|l| {
            (
                l.change,
                l.author.clone(),
                l.restored_by.clone(),
                l.restored_in,
            )
        })
        .collect();
    assert_eq!(
        lines(&text, &a[0].1),
        got,
        "{what}: the rows' attribution is the session's blame, line by line"
    );
    if restored {
        assert!(
            a[0].1.iter().any(|x| x.restored.is_some()),
            "{what}: the source holds restored text (the vacuous-pass guard)"
        );
    }
    a
}

/// The engines a round trip goes through from a doc on `native`: the other engine, then back.
fn hops(native: bool) -> Vec<bool> {
    if crate::engine::NATIVE_BUILD {
        vec![!native, native]
    } else {
        vec![false, false]
    }
}

fn target(native: bool) -> Target {
    #[cfg(feature = "native")]
    if native {
        return Target::Native(target_keys());
    }
    assert!(!native);
    Target::Standard
}

/// `w`'s doc through `hops`, each hop a re-mint: at each, the decode check passes, the text and
/// every character's attribution are the source's, and every record root names the same change
/// and is live as on the source. Returns the runs the first hop inserted.
fn round_trip(w: &Worked, what: &str, restored: bool) -> u64 {
    let native = w.s.is_native_for_tests().unwrap();
    let a0 = source_attrs(w, what, restored);
    let mut rows = rows_of(w);
    let (mut doc_texts, roots0) = {
        let st = w.s.lock().unwrap();
        (texts_of_doc(&st.doc), record_roots(&st.doc, &rows).unwrap())
    };
    assert!(
        roots0.iter().any(|(_, c)| c.iter().any(|x| !x.1)),
        "{what}: the source's records name roots not live now (the vacuous-pass guard)"
    );
    let codec = w.store.meta(w.id).unwrap().codec;
    let mut prev: Option<Reminted> = None;
    let mut first_runs = 0;
    for (n, to) in hops(native).into_iter().enumerate() {
        let r = {
            let st = w.s.lock().unwrap();
            let src: &Doc = prev.as_ref().map_or(&st.doc, |p| &p.doc);
            let taken = |c: ClientId| rows.owners.contains_key(&c);
            remint(src, &rows, target(to), Fresh::Mint(&taken))
                .unwrap_or_else(|e| panic!("row: {what}: hop {n}: the re-mint failed: {e:?}"))
        };
        assert_eq!(
            r.doc.is_native(),
            to,
            "{what}: hop {n}: the target's engine"
        );
        #[cfg(feature = "native")]
        if let super::remint::Built::Native {
            gens, cut, records, ..
        } = &r.state
        {
            assert_eq!(
                gens.0,
                r.doc.native_gens_key().unwrap().0,
                "{what}: hop {n}: its key"
            );
            assert_eq!(
                *cut,
                records.len(),
                "{what}: hop {n}: its records are its cut"
            );
        }
        assert_eq!(
            super::remint::ClientMap::decode(&r.clients.encode()).unwrap(),
            r.clients,
            "{what}: hop {n}: the clients the marker keeps read back"
        );
        assert!(r.counts.runs > 0, "{what}: hop {n}: runs were re-minted");
        if n == 0 {
            first_runs = r.counts.runs;
        }
        assert_eq!(
            decode_check(&r, &doc_texts, &MD, &codec).unwrap(),
            None,
            "row: {what}: hop {n}: the decode check passes"
        );
        let rows_t = after(&rows, &r);
        let a = attribution(&r.doc, &rows_t, &infos(w)).unwrap();
        assert_eq!(texts_of_doc(&r.doc), doc_texts, "{what}: hop {n}: the text");
        for ((root, want), (_, got)) in a0.iter().zip(&a) {
            if let Some(k) = want.iter().zip(got).position(|(x, y)| x != y) {
                panic!(
                    "row: {what}: hop {n}: attribution differs on root {root} at character {k}: \
                     source {:?}, target {:?}",
                    want[k], got[k]
                );
            }
            assert_eq!(
                want.len(),
                got.len(),
                "row: {what}: hop {n}: attribution covers the text"
            );
        }
        assert_eq!(
            record_roots(&r.doc, &rows_t).unwrap(),
            roots0,
            "row: {what}: hop {n}: attribution of the records' roots (change, live) is the source's"
        );
        doc_texts = texts_of_doc(&r.doc);
        rows = rows_t;
        prev = Some(r);
    }
    first_runs
}

/// A person's and an agent's edits, an undo putting deleted text back, a revert, a version
/// restored: text of four authors, some of it restored.
pub(super) fn plain_script(s: &Session, join: &dyn Fn(&str, ParticipantKind) -> ConnId) {
    let p = join("ada", ParticipantKind::Person);
    let a = join("agent-a", ParticipantKind::Agent);
    let b = join("bo", ParticipantKind::Person);
    s.replace_text(p, ROOT, "# Plan\n\nalpha beta gamma\ndelta\n")
        .unwrap();
    s.replace_text(a, ROOT, "# Plan\n\nalpha gamma\ndelta\nby the agent\n")
        .unwrap();
    // the agent's undo puts "beta " back: restored by the agent, rooted in ada's change
    assert!(matches!(
        s.undo(a, 1).unwrap(),
        crate::session::UndoOutcome::Applied { .. }
    ));
    let v = s.name_version(p, "kept", None).unwrap();
    let cut = s
        .replace_text(b, ROOT, "# Plan\n\nalpha beta gamma\nbo's line\n")
        .unwrap()
        .version;
    // ada reverts bo's change: "delta" back, rooted in ada's change, restored by ada
    assert!(matches!(
        s.revert(p, cut, false).unwrap(),
        crate::session::UndoOutcome::Applied { .. }
    ));
    s.replace_text(b, ROOT, "# Plan\n\nalpha beta gamma\ndelta\nend\n")
        .unwrap();
    s.restore(p, v).unwrap();
    s.replace_text(
        a,
        ROOT,
        "# Plan\n\nalpha beta gamma\ndelta\nby the agent\ntail\n",
    )
    .unwrap();
}

pub(super) fn unicode_script(s: &Session, join: &dyn Fn(&str, ParticipantKind) -> ConnId) {
    let p = join("ada", ParticipantKind::Person);
    let a = join("agent-a", ParticipantKind::Agent);
    let b = join("bo", ParticipantKind::Person);
    let t1 = "# 🎉 Plan\n\nfamily 👩\u{200d}👩\u{200d}👧 here\ncafe\u{301} na\u{308}ive\n";
    s.replace_text(p, ROOT, t1).unwrap();
    let t2 = format!("{t1}漢字かなカナ 𝄞 notes\nשלום עולם مرحبا\n");
    s.replace_text(a, ROOT, &t2).unwrap();
    // bo cuts into the family line and the CJK line
    let t3 = t2
        .replace("family 👩\u{200d}👩\u{200d}👧 here", "family 🚀 here")
        .replace("漢字かなカナ", "漢字🎈");
    s.replace_text(b, ROOT, &t3).unwrap();
    // bo's undo puts the ZWJ sequence and the kana back
    assert!(matches!(
        s.undo(b, 1).unwrap(),
        crate::session::UndoOutcome::Applied { .. }
    ));
    let t4 = format!("{}🐍𝔘𝔫𝔦 end\n", s.read(p).unwrap().text_by_root[0].1);
    s.replace_text(a, ROOT, &t4).unwrap();
    let t5 = t4.replace("שלום", "שָׁלוֹם");
    s.replace_text(p, ROOT, &t5).unwrap();
}

/// Text from many authors, interleaved: eight participants inserting words at seeded places,
/// deleting spans, and undoing.
pub(super) fn large_script(s: &Session, join: &dyn Fn(&str, ParticipantKind) -> ConnId) {
    let conns: Vec<ConnId> = (0..8)
        .map(|i| {
            let kind = if i % 2 == 0 {
                ParticipantKind::Person
            } else {
                ParticipantKind::Agent
            };
            join(&format!("author-{i}"), kind)
        })
        .collect();
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as usize
    };
    let words = [
        "lorem",
        "ipsum",
        "dolor",
        "sit",
        "amet",
        "consectetur",
        "elit",
    ];
    for step in 0..480 {
        let c = conns[next(conns.len())];
        let text = s.read(c).unwrap().text_by_root[0].1.clone();
        let op = next(10);
        let hunk = if op < 6 || text.len() < 40 {
            let at = next(text.len() + 1);
            let w = words[next(words.len())];
            let ins = if step % 5 == 0 {
                format!("{w} {step}\n")
            } else {
                format!("{w}{step} ")
            };
            crate::text::diff::Hunk {
                start: at,
                end: at,
                insert: ins,
            }
        } else if op < 9 {
            let at = next(text.len() - 8);
            crate::text::diff::Hunk {
                start: at,
                end: at + 1 + next(6),
                insert: String::new(),
            }
        } else {
            let _ = s.undo(c, 1);
            continue;
        };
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
}

// ------------------------------------------------------------------------------------- rows

/// Plain text, from a doc on the standard engine and from one on the native engine, both ways.
#[test]
fn remint_round_trip_plain() {
    for native in [false, true] {
        if native && !crate::engine::NATIVE_BUILD {
            continue;
        }
        let what = if native { "plain from native" } else { "plain" };
        let w = worked("plain", native, "# Plan\n\nfirst\n", plain_script);
        round_trip(&w, what, true);
        println!("{what}: round trip equal (text, attribution, record roots)");
    }
}

/// Astral emoji, ZWJ sequences, combining marks, CJK, RTL: clocks disagree between the engines
/// (UTF-16 units and scalars), attribution doesn't.
#[test]
fn remint_round_trip_unicode() {
    for native in [false, true] {
        if native && !crate::engine::NATIVE_BUILD {
            continue;
        }
        let what = if native {
            "unicode from native"
        } else {
            "unicode"
        };
        let w = worked("uni", native, "# Unicode\n", unicode_script);
        round_trip(&w, what, true);
        println!("{what}: round trip equal (text, attribution, record roots)");
    }
}

/// Many authors interleaved: many runs, each re-minted on its author's fresh client.
#[test]
fn remint_round_trip_large() {
    for native in [false, true] {
        if native && !crate::engine::NATIVE_BUILD {
            continue;
        }
        let what = if native { "large from native" } else { "large" };
        let w = worked("large", native, "# Many authors\n\nstart\n", large_script);
        let runs = round_trip(&w, what, false);
        assert!(runs >= 300, "{what}: many runs ({runs})");
        println!("{what}: round trip equal over {runs} runs");
    }
}

/// The decode check reads exactly the state to write: a target missing its last character is
/// refused as `text`, on the root it differs on.
#[test]
fn remint_decode_check_refuses_a_corrupted_target() {
    let w = worked("decode", false, "# Plan\n\nfirst\n", plain_script);
    let rows = rows_of(&w);
    let codec = w.store.meta(w.id).unwrap().codec;
    for to in hops(false) {
        let st = w.s.lock().unwrap();
        let texts = texts_of_doc(&st.doc);
        let taken = |c: ClientId| rows.owners.contains_key(&c);
        let mut r = remint(&st.doc, &rows, target(to), Fresh::Mint(&taken)).unwrap();
        assert_eq!(decode_check(&r, &texts, &MD, &codec).unwrap(), None);
        drop_last_char(&mut r, 4_242_424).unwrap();
        assert_eq!(
            decode_check(&r, &texts, &MD, &codec).unwrap(),
            Some(Mismatch {
                check: Check::Text,
                root: Some(ROOT)
            }),
            "row: the corrupted target (native: {to}) is refused as text"
        );
        assert_eq!(Check::Text.name(), "text", "the refusal's check detail");
        println!(
            "decode check: a target missing its last character refused as text (native: {to})"
        );
    }
}

/// A copy of `d` from its own bytes: a native doc from its records (the native old copies here
/// are made under the switch's target keys), a standard one from its encoded state.
fn copy(d: &Doc) -> Doc {
    #[cfg(feature = "native")]
    if d.is_native() {
        let (records, writer, base, cut) = (
            d.native_first_records().unwrap(),
            d.native_writer_config().unwrap(),
            d.native_changes().unwrap(),
            d.native_first_cut().unwrap(),
        );
        return Doc::native_from_records(*d.schema(), target_keys(), &records, &writer, base, cut)
            .unwrap();
    }
    Doc::load(*d.schema(), &d.encode_state().unwrap()).unwrap()
}

/// A revert's carry: the switch's target, edited since (an insert, a deletion of the switch's
/// text, that text put back as an undo would, a deletion of carried text, a record of the
/// insert), carried onto the old copy: the current text, each character blamed as now, each
/// record root naming the same change and live as now, the old copy's kept characters still
/// its own elements, and the switch replayed exactly from its clients.
#[test]
fn remint_carry_turns_the_restored_copy_into_the_current_text() {
    let w = worked("carry", false, "# Plan\n\nfirst\n", plain_script);
    let codec = w.store.meta(w.id).unwrap().codec;
    let old_rows0 = rows_of(&w);
    let head = w.s.lock().unwrap().version;
    // the old copies: the doc as stored (the standard engine) and, with the native engine,
    // the doc re-minted onto it (a native old copy)
    let mut cases: Vec<(Doc, BlameRows, &str)> = Vec::new();
    {
        let st = w.s.lock().unwrap();
        cases.push((
            Doc::load(*st.doc.schema(), &st.doc.encode_state().unwrap()).unwrap(),
            old_rows0.clone(),
            "carry to standard",
        ));
        #[cfg(feature = "native")]
        {
            let taken = |c: ClientId| old_rows0.owners.contains_key(&c);
            let n = remint(&st.doc, &old_rows0, target(true), Fresh::Mint(&taken)).unwrap();
            let rows = after(&old_rows0, &n);
            cases.push((n.doc, rows, "carry to native"));
        }
    }
    for (old, old_rows, what) in cases {
        // the switch (onto the other engine)
        let to = !old.is_native() && crate::engine::NATIVE_BUILD;
        let taken = |c: ClientId| old_rows.owners.contains_key(&c);
        let sw = remint(&old, &old_rows, target(to), Fresh::Mint(&taken)).unwrap();
        // its replay from its own clients is the same build
        let replay = remint(
            &copy(&old),
            &old_rows,
            target(to),
            Fresh::Given(&sw.clients),
        )
        .unwrap();
        assert_eq!(replay.map, sw.map, "{what}: the switch replays exactly");
        let mut cur_rows = after(&old_rows, &sw);
        let mut cur = sw.doc;
        let su = cur.units();
        let mut seq = head;
        let owners = |rows: &mut BlameRows, c: ClientId, pid: &str| {
            rows.owners.insert(c, pid.to_owned());
        };
        let (x1, x2, x3) = (9_100_001, 9_100_002, 9_100_003);
        owners(&mut cur_rows, x1, "cy");
        owners(&mut cur_rows, x2, "dee");
        owners(&mut cur_rows, x3, "eve");
        let hunk = |start, end, insert: &str| Edit::Text {
            root: ROOT.into(),
            hunks: vec![crate::text::diff::Hunk {
                start,
                end,
                insert: insert.into(),
            }],
        };
        // 1. cy inserts a line at the top
        seq += 1;
        let ins = "carried one\n";
        let c0 = cur.clock_of(x1);
        cur.edit_made(x1, &[hunk(0, 0, ins)]).unwrap();
        let c1 = cur.clock_of(x1);
        cur_rows.spans.insert((x1, c0), (c1, seq));
        let at_ms = 7;
        cur_rows.records.insert(
            seq,
            crate::store::RevertRecord {
                author: "cy".into(),
                on_behalf_of: None,
                at_ms,
                roots: vec![crate::store::RecordRoot {
                    root: ROOT.into(),
                    empty_after: false,
                    hunks: vec![crate::store::RecordHunk {
                        start: 0,
                        end: 0,
                        insert: ins.into(),
                        deleted: String::new(),
                        redacted: false,
                        roots: Some(crate::store::HunkRoots {
                            inserted: vec![(ins.len() as u32, su.of(ins), x1, c0)],
                            deleted: Vec::new(),
                        }),
                    }],
                }],
                elems: Vec::new(),
            },
        );
        cur_rows.index.insert(seq, (at_ms, 0));
        // 2. dee deletes the switch's "gamma"
        seq += 1;
        let text = cur.text(ROOT).unwrap();
        let lo = text.find("gamma").expect("gamma");
        let hi = lo + "gamma".len();
        let roots = roots_in(&cur, &cur_rows, ROOT, lo, hi).unwrap();
        cur.edit_made(x2, &[hunk(lo, hi, "")]).unwrap();
        // 3. eve puts it back as an undo would: fresh elements rooted in the deleted ones
        seq += 1;
        let e0 = cur.clock_of(x3);
        cur.edit_made(x3, &[hunk(lo, lo, "gamma")]).unwrap();
        let e1 = cur.clock_of(x3);
        cur_rows.spans.insert((x3, e0), (e1, seq));
        let mut k = e0;
        for (root, n) in roots {
            cur_rows
                .prov
                .insert((x3, k), (k + n, (root.client, root.clock)));
            k += n;
        }
        // 4. cy deletes "one" of its own line
        let text = cur.text(ROOT).unwrap();
        let lo = text.find("one").expect("one");
        cur.edit_made(x1, &[hunk(lo, lo + 3, "")]).unwrap();
        let cur_texts = texts_of_doc(&cur);
        let info = infos(&w);
        let want = attribution(&cur, &cur_rows, &info).unwrap();
        let want_roots = record_roots(&cur, &cur_rows).unwrap();
        let old_ids: BTreeSet<(ClientId, u64)> = old
            .blame_runs(ROOT)
            .unwrap()
            .iter()
            .map(|r| (r.client, r.clock))
            .collect();
        let fresh =
            |c: ClientId| cur_rows.owners.contains_key(&c) || old_rows.owners.contains_key(&c);
        let f = carry(
            copy(&old),
            &old_rows,
            &sw.clients,
            &cur,
            &cur_rows,
            head,
            &fresh,
        )
        .unwrap_or_else(|e| panic!("row: {what}: the carry failed: {e:?}"));
        assert_eq!(
            decode_check(&f, &cur_texts, &MD, &codec).unwrap(),
            None,
            "row: {what}: the carry's decode check passes"
        );
        assert_eq!(f.doc.is_native(), old.is_native(), "{what}: the old engine");
        assert!(
            f.counts.kept_bytes > 0 && f.counts.deleted_bytes > 0 && f.counts.runs >= 2,
            "{what}: kept, deleted and carried text (the vacuous-pass guard): {:?}",
            f.counts
        );
        let mut f_rows = f.rows.clone();
        f_rows.owners = old_rows.owners.clone();
        f_rows.owners.extend(f.rows.owners.clone());
        let got = attribution(&f.doc, &f_rows, &info).unwrap();
        for ((root, want), (_, got)) in want.iter().zip(&got) {
            if let Some(k) = want.iter().zip(got).position(|(x, y)| x != y) {
                panic!(
                    "row: {what}: attribution of the carried text differs on root {root} at \
                     character {k}: current {:?}, carried {:?}",
                    want[k], got[k]
                );
            }
            assert_eq!(
                want.len(),
                got.len(),
                "row: {what}: attribution covers the text"
            );
        }
        assert_eq!(
            record_roots(&f.doc, &f_rows).unwrap(),
            want_roots,
            "row: {what}: attribution of the records' roots (change, live) is the current doc's"
        );
        // the old copy's kept characters are still its own elements
        let text = f.doc.text(ROOT).unwrap();
        let mut kept = 0u64;
        let mut at = 0usize;
        for r in f.doc.blame_runs(ROOT).unwrap() {
            let piece = &text[at..at + r.bytes];
            let mut c = r.clock;
            for ch in piece.chars() {
                if old_ids_cover(&old, &old_ids, r.client, c) {
                    kept += ch.len_utf8() as u64;
                }
                c += f.doc.units().of_char(ch);
            }
            at += r.bytes;
        }
        assert_eq!(
            kept, f.counts.kept_bytes,
            "{what}: the kept text is the old copy's own elements"
        );
        println!(
            "{what}: carried {} runs, kept {} bytes, deleted {} bytes; text, attribution and record roots are the current doc's",
            f.counts.runs, f.counts.kept_bytes, f.counts.deleted_bytes
        );
    }
}

/// Whether `client`'s clock `clock` is one of `old`'s live elements (`ids`: its blame runs'
/// first IDs).
fn old_ids_cover(old: &Doc, ids: &BTreeSet<(ClientId, u64)>, client: ClientId, clock: u64) -> bool {
    let Some(&(c, s)) = ids.range(..=(client, clock)).next_back() else {
        return false;
    };
    if c != client {
        return false;
    }
    let text = old.text(ROOT).unwrap();
    let mut at = 0usize;
    for r in old.blame_runs(ROOT).unwrap() {
        if (r.client, r.clock) == (c, s) {
            let n = old.units().of(&text[at..at + r.bytes]);
            return clock < s + n;
        }
        at += r.bytes;
    }
    false
}
