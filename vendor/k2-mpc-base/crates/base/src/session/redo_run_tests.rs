//! A redo right after its own undo (undo spec v1.20, U17's run): when the doc has changed, since
//! a step was undone, only by the person's own undos of later steps and the redos that put them
//! back, newest last, the redo merges against its regions as its undo left them, and applies.
//! Before v1.20 each redo region was carried through that run like any change, and a line the
//! run put back right at a region's edge was pulled inside it (U8): the redo then met it at its
//! own place and conflicted (O5), or at the doc's end put its line after it.
//!
//! Every row runs on each engine a doc can be made on (the columns, [`cols`]):
//!
//! - [`a_redo_right_after_its_own_undo_applies`]: one person, two lines in mid-text, in reading
//!   order or each above the last, one by one and as one request.
//! - [`at_the_end_each_line_comes_back_in_its_place`]: the same at the end of the doc.
//! - [`every_typing_order_redoes_what_it_undid`]: two people type lines at the top in each order
//!   class (block, interleaved by one, interleaved by more); one undoes all of theirs and redoes
//!   them all.
//! - [`anything_else_between_keeps_the_rules_before_the_run`]: another person's edit before or
//!   between the redos, the same person's new edit, and a dropped redo step: the rules as before.
//!
//! The oracle's rows of the same names are in `crates/spec-undo/src/model/tests.rs`.
//!
//! Plants (`MPC_BETA_PLANT`, `crate::beta_plant`), one per run, each caught at its rows' asserts:
//! `redo-run-ignored` (the run's regions never read) fails the first three rows (mid-text and
//! the orders at a redo's assert, the end at its text's); `redo-run-ignored-at-the-end` (not read
//! where the carried region ends at the doc's end) fails the end's row alone, at its text's.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore};
use crate::text::diff::Hunk;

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

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

/// The host's keys (a build with the native engine): per doc, two values derived from its id.
#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _doc: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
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

/// `m` with the host's native keys ([`Keys`]) in a build with the native engine.
#[cfg(feature = "native")]
fn with_keys(m: SessionManager) -> SessionManager {
    m.with_native_keys(Arc::new(Keys))
}

/// `m` as it is: a build without the native engine has no keys to give.
#[cfg(not(feature = "native"))]
fn with_keys(m: SessionManager) -> SessionManager {
    m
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

/// A store and a manager of their own, and doc `a.md` made from `seed` on `col`'s engine.
fn doc(tag: &str, seed: &str, col: Col) -> (Fx, Arc<Session>) {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-redo-run-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let mgr = with_keys(SessionManager::new(store, host, config()));
    let key = DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    };
    let s = mgr
        .open_with(Arc::new(MD), &key, Some(seed.as_bytes()), &col.opts())
        .unwrap();
    (Fx { dir, mgr }, s)
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

/// `c` types `t` at byte `at`.
fn typed(s: &Session, c: ConnId, at: usize, t: &str) {
    let e = Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk {
            start: at,
            end: at,
            insert: t.into(),
        }],
    };
    s.edit(c, vec![e], None).unwrap();
}

/// `c` undoes one step, which applies.
fn undone(s: &Session, c: ConnId, what: &str) {
    let o = s.undo(c, 1).unwrap();
    assert!(
        matches!(o, UndoOutcome::Applied { .. }),
        "{what}: undo: {o:?}"
    );
}

/// `c` redoes `n` steps one at a time: each applies (U17's run).
fn redone_one_by_one(s: &Session, c: ConnId, n: usize, what: &str) {
    for i in 0..n {
        let o = s.redo(c, 1).unwrap();
        assert!(
            matches!(o, UndoOutcome::Applied { steps: 1, .. }),
            "row: {what}: redo {i} of {n}, right after its own undo, applies: {o:?}"
        );
    }
}

/// One person's two lines at `at` in `seed`, both undone and redone, one by one and as one
/// request (`steps`): every redo applies and the text is back as typed. Returns the cases run.
fn two_lines(cases: &[(&str, &str, [usize; 2])]) -> usize {
    let mut ran = 0;
    for col in cols() {
        for &(what, seed, at) in cases {
            for steps in [1usize, 2] {
                let what = format!("{col:?}, {what}, {steps} step(s) a request");
                let (_f, s) = doc("two", seed, col);
                let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
                typed(&s, cy, at[0], "a\n");
                typed(&s, cy, at[1], "b\n");
                let as_typed = text(&s, cy);
                if steps == 1 {
                    undone(&s, cy, &what);
                    undone(&s, cy, &what);
                    redone_one_by_one(&s, cy, 2, &what);
                } else {
                    let o = s.undo(cy, 2).unwrap();
                    assert!(
                        matches!(o, UndoOutcome::Applied { steps: 2, .. }),
                        "{what}: {o:?}"
                    );
                    let o = s.redo(cy, 2).unwrap();
                    assert!(
                        matches!(o, UndoOutcome::Applied { steps: 2, .. }),
                        "row: {what}: the redo of both, right after their undo, applies: {o:?}"
                    );
                }
                assert_eq!(
                    text(&s, cy),
                    as_typed,
                    "row: {what}: the text is back as typed"
                );
                ran += 1;
            }
        }
    }
    ran
}

/// One person, two lines in mid-text, in reading order or each above the last, both undone and
/// redone: one by one and as one request. Before v1.20 the second redo met the first's line at
/// its own place and conflicted (O5).
#[test]
fn a_redo_right_after_its_own_undo_applies() {
    let cases = [
        ("mid-text, in reading order", "x\ny\n", [2, 4]),
        ("mid-text, each above the last", "x\ny\n", [2, 2]),
    ];
    assert_eq!(two_lines(&cases), cols().len() * 4, "every case ran");
}

/// The same at the end of the doc: each line comes back in its place. Before v1.20 the second
/// redo of two lines typed each above the last applied, and put its line after the first's
/// (O5 at the doc's end: theirs first), a wrong text with no word said.
#[test]
fn at_the_end_each_line_comes_back_in_its_place() {
    let cases = [
        ("at the end, each above the last", "x\n", [2, 2]),
        ("at the end, in reading order", "x\n", [2, 4]),
    ];
    assert_eq!(two_lines(&cases), cols().len() * 4, "every case ran");
}

/// The typing orders of two people, `cy` and `dee`, each typing `n` lines: true is cy's turn.
/// Block (all of one's, then the other's), interleaved by one (alternating), and interleaved by
/// more (seeded draws). The oracle's row draws the same.
fn typing_orders(n: usize, draws: u64) -> Vec<(String, Vec<bool>)> {
    let mut out: Vec<(String, Vec<bool>)> = vec![
        (
            "block, cy's first".into(),
            (0..2 * n).map(|i| i < n).collect(),
        ),
        (
            "block, dee's first".into(),
            (0..2 * n).map(|i| i >= n).collect(),
        ),
        (
            "interleaved by one, cy first".into(),
            (0..2 * n).map(|i| i % 2 == 0).collect(),
        ),
        (
            "interleaved by one, dee first".into(),
            (0..2 * n).map(|i| i % 2 == 1).collect(),
        ),
    ];
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    for seed in 0..draws {
        let (mut c, mut d) = (n, n);
        let mut o = Vec::with_capacity(2 * n);
        while c + d > 0 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let cy = d == 0 || (c > 0 && x % 2 == 0);
            if cy {
                c -= 1;
            } else {
                d -= 1;
            }
            o.push(cy);
        }
        out.push((format!("interleaved by more, draw {seed}"), o));
    }
    out
}

/// Two people type lines at the top in every order class; cy undoes all of theirs one by one,
/// then redoes them one by one: each redo applies and the text is back as typed. Before v1.20
/// only the orders interleaved by one redid them all (a line of dee's between each two of
/// cy's).
#[test]
fn every_typing_order_redoes_what_it_undid() {
    const N: usize = 13;
    let mut ran = 0;
    for col in cols() {
        for (name, order) in typing_orders(N, 8) {
            let what = format!("{col:?}, {name}");
            let (_f, s) = doc("orders", "# T\n", col);
            let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
            let dee = s.join(person("dee"), Stay::Held).unwrap().conn;
            let (mut kc, mut kd) = (0, 0);
            for &turn in &order {
                if turn {
                    typed(&s, cy, 0, &format!("cy {kc}\n"));
                    kc += 1;
                } else {
                    typed(&s, dee, 0, &format!("dee {kd}\n"));
                    kd += 1;
                }
            }
            let as_typed = text(&s, cy);
            for _ in 0..N {
                undone(&s, cy, &what);
            }
            assert!(!text(&s, cy).contains("cy "), "{what}: cy's lines undone");
            redone_one_by_one(&s, cy, N, &what);
            assert_eq!(
                text(&s, cy),
                as_typed,
                "row: {what}: the text is back as typed"
            );
            ran += 1;
        }
    }
    assert_eq!(ran, cols().len() * (4 + 8), "every order ran");
}

/// Anything else between the undo and its redo keeps the rules as before v1.20: another
/// person's edit (before the run's redos, or between them), and the redo conflicts where the
/// step put back before it stands at its place; the same person's new edit empties their redo
/// stack (U7); a dropped redo step leaves the next one carried, not as its undo left it.
#[test]
fn anything_else_between_keeps_the_rules_before_the_run() {
    let mut ran = 0;
    for col in cols() {
        for between in ["before the redos", "between the redos"] {
            let what = format!("{col:?}, another person's edit {between}");
            let (_f, s) = doc("between", "x\ny\n", col);
            let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
            let dee = s.join(person("dee"), Stay::Held).unwrap().conn;
            typed(&s, cy, 2, "a\n");
            typed(&s, cy, 4, "b\n");
            undone(&s, cy, &what);
            undone(&s, cy, &what);
            if between == "before the redos" {
                typed(&s, dee, 4, "z\n");
            }
            let o = s.redo(cy, 1).unwrap();
            assert!(matches!(o, UndoOutcome::Applied { .. }), "{what}: {o:?}");
            if between == "between the redos" {
                typed(&s, dee, 6, "z\n");
            }
            let o = s.redo(cy, 1).unwrap();
            assert!(
                matches!(o, UndoOutcome::Conflicts { step: 1, .. }),
                "row: {what}: the redo conflicts where the step put back before it stands: {o:?}"
            );
            ran += 1;
        }
        // the same person's new edit: the redo stack is emptied (U7)
        let what = format!("{col:?}, the same person's new edit");
        let (_f, s) = doc("own-edit", "x\ny\n", col);
        let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
        typed(&s, cy, 2, "a\n");
        typed(&s, cy, 4, "b\n");
        undone(&s, cy, &what);
        undone(&s, cy, &what);
        typed(&s, cy, 4, "n\n");
        let o = s.redo(cy, 1).unwrap();
        assert!(
            matches!(o, UndoOutcome::Nothing),
            "row: {what}: empties their redo stack: {o:?}"
        );
        // a dropped redo step: the next is carried through the undo that dropped one made
        let what = format!("{col:?}, a dropped redo step");
        let (_f, s) = doc("drop", "x\ny\n", col);
        let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
        typed(&s, cy, 2, "a\n");
        typed(&s, cy, 4, "b\n");
        undone(&s, cy, &what);
        undone(&s, cy, &what);
        let drop = UndoRequest {
            mode: UndoMode::Drop,
            ..UndoRequest::default()
        };
        let o = s.redo_with(cy, &drop).unwrap();
        assert!(matches!(o, UndoOutcome::Dropped { .. }), "{what}: {o:?}");
        let o = s.redo(cy, 1).unwrap();
        assert!(matches!(o, UndoOutcome::Applied { .. }), "{what}: {o:?}");
        assert_eq!(
            text(&s, cy),
            "x\nb\ny\n",
            "row: {what}: the next lands where it is carried, not where its undo left it"
        );
        ran += 2;
    }
    assert_eq!(ran, cols().len() * 4, "every case ran");
}

/// One person changes the same word twice, then undoes both and redoes both, one by one and as
/// one request. The redo of the first change puts back elements of its own (new elements, the
/// roots they had) inside the window the second change's undo left: the run's regions read it by
/// root, where it stands as the undo left it, and the second redo applies.
#[test]
fn a_run_through_the_same_text_redoes_both_changes() {
    let mut ran = 0;
    for col in cols() {
        for steps in [1usize, 2] {
            let what = format!("{col:?}, the same word changed twice, {steps} step(s) a request");
            let (_f, s) = doc("same", "x two y\n", col);
            let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
            let replace = |at: usize, end: usize, t: &str| {
                let e = Edit::Text {
                    root: ROOT.into(),
                    hunks: vec![Hunk {
                        start: at,
                        end,
                        insert: t.into(),
                    }],
                };
                s.edit(cy, vec![e], None).unwrap();
            };
            replace(2, 5, "2");
            replace(2, 3, "II");
            let as_typed = text(&s, cy);
            assert_eq!(as_typed, "x II y\n", "{what}: as typed");
            if steps == 1 {
                undone(&s, cy, &what);
                undone(&s, cy, &what);
                assert_eq!(text(&s, cy), "x two y\n", "{what}: both undone");
                redone_one_by_one(&s, cy, 2, &what);
            } else {
                let o = s.undo(cy, 2).unwrap();
                assert!(
                    matches!(o, UndoOutcome::Applied { steps: 2, .. }),
                    "{what}: {o:?}"
                );
                let o = s.redo(cy, 2).unwrap();
                assert!(
                    matches!(o, UndoOutcome::Applied { steps: 2, .. }),
                    "row: {what}: the redo of both, right after their undo, applies: {o:?}"
                );
            }
            assert_eq!(
                text(&s, cy),
                as_typed,
                "row: {what}: the text is back as typed"
            );
            ran += 1;
        }
    }
    assert_eq!(ran, cols().len() * 2, "every case ran");
}
