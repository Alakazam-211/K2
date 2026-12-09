//! `undo --steps N` and `redo --steps N` as **one change** (`hist.undo_atomic`;
//! undo spec U13): one engine change across every root the request touches, one log entry,
//! one version, one change record attributed to the undoer, still one redo (or undo) entry
//! per step. Every row runs on each engine a doc can be made on (the columns, [`cols`]).
//!
//! - [`undo_and_redo_steps_are_one_change`]: the change, its record, its blame and its
//!   revert, and the stacks it leaves.
//! - [`merged_change_matches_steps_one_by_one`] (the differential row): over seeded
//!   histories (conflicts, `--partial`, a blocked step, an insertion a later step deletes,
//!   both roots), the request's one change leaves the text, the file's bytes, every
//!   character's writer and provenance root, and every stack exactly as its steps applied one
//!   by one in a twin session do (`undo::with_steps_applied_separately`).
//! - [`a_request_over_a_pre_format_5_revert_is_one_change`]: a request whose older step undoes
//!   a revert of a record written before store format 5 (whose regions' roots are unknown) and
//!   whose newer step is of known roots, in one hunk of the change.
//!
//! A step of unknown roots never reaches a request in a session: a revert of such a record
//! puts back fresh elements, but its own undo entry is built from the change it applied, whose
//! roots are known. The merge's fresh pieces (a hunk mixing restored and fresh characters) are
//! the planner's and the provenance map's rows:
//! `undo::tests::merge_keeps_fresh_pieces_beside_restored` and
//! `prov::tests::a_fresh_piece_is_its_own_root`.
//!
//! Plants (`MPC_BETA_PLANT`, `crate::beta_plant`), one per run, each caught at its row's
//! assertion: `steps-applied-separately` (every row's one-change assert), `merge-drops-hunk`
//! (the differential row), `merge-wrong-root` (the first row's roots, the differential row and
//! the third row's comparison). `apply-runs-insert-before-remove` is the provenance map's
//! (`prov::tests::a_change_moving_a_root_right_keeps_i1`).

use std::borrow::Cow;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};

use super::undo::with_steps_applied_separately;
use super::*;
use crate::differential::{with_side, Path, Side};
use crate::doc::{Edit, Neutral};
use crate::schema::{Kind, Schema};
use crate::store::{DocKey, DocStore};
use crate::text::diff::Hunk;
use crate::text::lines::Tokens;

struct H {
    now: AtomicU64,
}

impl Host for H {
    /// Everyone an owner: a revert of someone else's change needs it (the mixed row).
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

const ROOTS: [&str; 2] = ["r0", "r1"];
/// Separates the two roots in the pack's file bytes.
const SEP: char = '\u{1e}';

/// A pack with two text roots: the file is the two texts joined by [`SEP`].
struct TwoRoots;

impl Pack for TwoRoots {
    fn schema(&self) -> Schema {
        Schema {
            name: "undo-atomic-two-roots",
            roots: &[("r0", Kind::Text), ("r1", Kind::Text)],
        }
    }

    fn decode(&self, bytes: &[u8]) -> std::result::Result<PackContent, Declined> {
        let declined = |m: &str| Declined {
            code: "not_two_roots",
            message: m.into(),
        };
        let s = std::str::from_utf8(bytes).map_err(|_| declined("not UTF-8"))?;
        let (a, b) = s.split_once(SEP).ok_or_else(|| declined("no separator"))?;
        Ok(PackContent {
            roots: vec![
                (ROOTS[0].into(), Neutral::Text(a.into())),
                (ROOTS[1].into(), Neutral::Text(b.into())),
            ],
            codec: Vec::new(),
        })
    }

    fn encode(
        &self,
        content: &[(String, Neutral)],
        _codec: &[u8],
    ) -> std::result::Result<Vec<u8>, PackError> {
        let text = |name: &str| {
            content
                .iter()
                .find(|(r, _)| r == name)
                .and_then(|(_, n)| n.as_text())
                .map(str::to_owned)
                .ok_or_else(|| PackError(format!("no root {name}")))
        };
        Ok(format!("{}{SEP}{}", text(ROOTS[0])?, text(ROOTS[1])?).into_bytes())
    }

    fn tokens(&self) -> Tokens {
        Tokens::Words
    }

    fn normalize_input<'a>(&self, _root: &str, text: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(text)
    }
}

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

fn manager(store: &Arc<DocStore>, host: &Arc<H>) -> SessionManager {
    with_keys(SessionManager::new(store.clone(), host.clone(), config()))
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

struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    host: Arc<H>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-undo1-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let mgr = manager(&store, &host);
    Fx {
        dir,
        store,
        host,
        mgr,
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "two.txt".into(),
    }
}

impl Fx {
    fn make(&self, r0: &str, r1: &str, col: Col) -> Arc<Session> {
        let bytes = format!("{r0}{SEP}{r1}");
        self.mgr
            .open_with(
                Arc::new(TwoRoots),
                &key(),
                Some(bytes.as_bytes()),
                &col.opts(),
            )
            .unwrap()
    }

    /// Close every session and open the store with a new manager (a restart), then the doc.
    fn reopen(&mut self, col: Col) -> Arc<Session> {
        let _ = self.mgr.release();
        self.mgr = manager(&self.store, &self.host);
        self.mgr
            .open_with(Arc::new(TwoRoots), &key(), None, &col.opts())
            .unwrap()
    }

    fn id(&self) -> u64 {
        self.store.find(&key()).unwrap().expect("the doc is stored")
    }

    /// The changes after `v`, oldest first: (seq, kind, author, roots its record names).
    fn changes_after(&self, v: u64) -> Vec<(u64, ChangeKind, String, Vec<String>)> {
        let id = self.id();
        let mut out = Vec::new();
        self.store
            .scan_changes(id, |c| {
                if c.seq > v {
                    out.push((c.seq, c.kind, c.author.clone(), Vec::new()));
                }
                c.seq > v
            })
            .unwrap();
        out.reverse();
        for c in &mut out {
            c.3 = self
                .store
                .change_hunks(id, c.0)
                .unwrap()
                .unwrap_or_default()
                .into_iter()
                .map(|(r, _)| r)
                .collect();
        }
        out
    }

    /// The bytes the changes after `v` inserted, summed.
    fn inserted_after(&self, v: u64, to: u64) -> usize {
        let id = self.id();
        (v + 1..=to)
            .map(|s| {
                self.store
                    .change_hunks(id, s)
                    .unwrap()
                    .unwrap_or_default()
                    .iter()
                    .flat_map(|(_, hs)| hs.iter().map(|h| h.insert.len()))
                    .sum::<usize>()
            })
            .sum()
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn agent(pid: &str) -> Participant {
    Participant::new(pid, pid, "#654321", ParticipantKind::Agent, "cli")
}

fn texts(s: &Session, c: ConnId) -> [String; 2] {
    let r = s.read(c).unwrap();
    [r.text_by_root[0].1.clone(), r.text_by_root[1].1.clone()]
}

fn version(s: &Session) -> u64 {
    s.status().unwrap().version
}

fn rep(root: usize, start: usize, end: usize, insert: &str) -> Edit {
    Edit::Text {
        root: ROOTS[root].into(),
        hunks: vec![Hunk {
            start,
            end,
            insert: insert.into(),
        }],
    }
}

/// `old` -> `new` in root `root` (first occurrence), as `c`.
fn swap(s: &Session, c: ConnId, root: usize, old: &str, new: &str) -> u64 {
    let t = &texts(s, c)[root];
    let at = t
        .find(old)
        .unwrap_or_else(|| panic!("{old:?} not in root {root}: {t:?}"));
    s.edit(c, vec![rep(root, at, at + old.len(), new)], None)
        .unwrap()
        .version
}

/// Each character's writer, its root's writer, and its root (`None`: its own root), per root.
type CharRoot = (char, Option<String>, Option<String>, Option<(u64, u64)>);

fn blame(s: &Session) -> Vec<Vec<CharRoot>> {
    ROOTS
        .iter()
        .map(|r| {
            s.char_blame(r)
                .unwrap()
                .into_iter()
                .map(|b| {
                    let own = (b.root_client, b.root_clock) == (b.client, b.clock);
                    (
                        b.ch,
                        b.pid,
                        b.root_pid,
                        (!own).then_some((b.root_client, b.root_clock)),
                    )
                })
                .collect()
        })
        .collect()
}

/// The change each restored character of `root` names: (char, change).
fn changes_of(s: &Session, root: usize) -> Vec<(char, Option<u64>)> {
    s.char_blame(ROOTS[root])
        .unwrap()
        .into_iter()
        .map(|b| (b.ch, b.change))
        .collect()
}

/// Root `root`'s characters `range`: each one's element ID.
fn ids_of(s: &Session, root: usize, range: std::ops::Range<usize>) -> Vec<(u64, u64)> {
    s.char_blame(ROOTS[root]).unwrap()[range]
        .iter()
        .map(|b| (b.client, b.clock))
        .collect()
}

/// Root `root`'s characters `range`: each one's provenance root.
fn roots_of(s: &Session, root: usize, range: std::ops::Range<usize>) -> Vec<(u64, u64)> {
    s.char_blame(ROOTS[root]).unwrap()[range]
        .iter()
        .map(|b| (b.root_client, b.root_clock))
        .collect()
}

/// The two rows' start: `ann` changes root 0's `two` and root 1's `one`, two changes.
fn two_steps(s: &Session, c: ConnId) {
    swap(s, c, 0, "two", "2");
    swap(s, c, 1, "one", "1");
    assert_eq!(texts(s, c), ["r0 one\nr0 2\n", "r1 1\nr1 two\n"]);
}

#[test]
fn undo_and_redo_steps_are_one_change() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("one");
        let s = f.make("r0 one\nr0 two\n", "r1 one\nr1 two\n", col);
        let p = s.join(person("ann"), Stay::Held).unwrap().conn;
        let originals = [ids_of(&s, 0, 10..13), ids_of(&s, 1, 3..6)];
        two_steps(&s, p);
        let v = version(&s);
        // undo --steps 2: one change over both roots, by the undoer
        match s.undo(p, 2).unwrap() {
            UndoOutcome::Applied { steps: 2, .. } => {}
            o => panic!("row {col:?}: undo --steps 2: {o:?}"),
        }
        assert_eq!(
            version(&s),
            v + 1,
            "row {col:?}: undo --steps 2 is one change (one version)"
        );
        assert_eq!(
            f.changes_after(v),
            [(
                v + 1,
                ChangeKind::Undo,
                "ann".to_owned(),
                vec!["r0".to_owned(), "r1".to_owned()]
            )],
            "row {col:?}: undo --steps 2 is one change (one log entry, both roots, the undoer's)"
        );
        assert_eq!(
            texts(&s, p),
            ["r0 one\nr0 two\n", "r1 one\nr1 two\n"],
            "row {col:?}"
        );
        assert_eq!(
            [roots_of(&s, 0, 10..13), roots_of(&s, 1, 3..6)],
            originals,
            "row {col:?}: a restored character's root differs from the element it put back"
        );
        // every character it put back names that change
        for (root, word) in [(0, 10..13), (1, 3..6)] {
            let named = changes_of(&s, root);
            assert!(
                named[word.clone()].iter().all(|(_, c)| *c == Some(v + 1)),
                "row {col:?}: root {root}'s restored text names the undo's change: {named:?}"
            );
        }
        assert_eq!(
            s.undo_depths("ann").unwrap(),
            (0, 2),
            "row {col:?}: two redo entries"
        );
        // redo --steps 2: one change too
        match s.redo(p, 2).unwrap() {
            UndoOutcome::Applied { steps: 2, .. } => {}
            o => panic!("row {col:?}: redo --steps 2: {o:?}"),
        }
        assert_eq!(
            f.changes_after(v + 1),
            [(
                v + 2,
                ChangeKind::Redo,
                "ann".to_owned(),
                vec!["r0".to_owned(), "r1".to_owned()]
            )],
            "row {col:?}: redo --steps 2 is one change"
        );
        assert_eq!(
            texts(&s, p),
            ["r0 one\nr0 2\n", "r1 1\nr1 two\n"],
            "row {col:?}"
        );
        assert_eq!(
            s.undo_depths("ann").unwrap(),
            (2, 0),
            "row {col:?}: two undo entries"
        );
        // the entries stay one per step: undo both, redo one (the newest undone: root 0's)
        s.undo(p, 2).unwrap();
        let u = version(&s);
        match s.redo(p, 1).unwrap() {
            UndoOutcome::Applied { steps: 1, .. } => {}
            o => panic!("row {col:?}: redo 1: {o:?}"),
        }
        assert_eq!(
            texts(&s, p),
            ["r0 one\nr0 2\n", "r1 one\nr1 two\n"],
            "row {col:?}: redo 1 redoes one step of the two"
        );
        s.redo(p, 1).unwrap();
        assert_eq!(
            texts(&s, p),
            ["r0 one\nr0 2\n", "r1 1\nr1 two\n"],
            "row {col:?}"
        );
        // a revert of the undo's change turns back the whole request
        s.undo(p, 2).unwrap();
        let w = version(&s);
        assert!(w > u, "row {col:?}");
        match s.revert(p, w, false).unwrap() {
            UndoOutcome::Applied { .. } => {}
            o => panic!("row {col:?}: revert of the undo's change: {o:?}"),
        }
        assert_eq!(
            texts(&s, p),
            ["r0 one\nr0 2\n", "r1 1\nr1 two\n"],
            "row {col:?}: the revert turns back both steps"
        );
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "every column ran");
}

/// One request's result, as compared between the merged change and its steps one by one.
#[derive(Debug, PartialEq, Eq)]
struct Out {
    /// The outcome, without its version.
    outcome: String,
    texts: [String; 2],
    bytes: Vec<u8>,
    blame: Vec<Vec<CharRoot>>,
    depths: [(usize, usize); 2],
}

/// The classes a case hit (counted over the run).
#[derive(Debug, Default, Clone, Copy)]
struct Hit {
    applied2: bool,
    skipped: bool,
    blocked: bool,
    two_roots: bool,
    two_hunks: bool,
    cancelled: bool,
}

fn outcome_of(o: &UndoOutcome) -> String {
    match o {
        UndoOutcome::Applied {
            steps,
            skipped,
            blocked,
            ..
        } => format!("Applied {steps} skipped {skipped:?} blocked {blocked:?}"),
        o => format!("{o:?}"),
    }
}

const ALPHA: [&str; 6] = ["a", "b", "x", "\n", "é", "q "];

/// A random small replacement in a random root, by `c`.
fn random_edit(rng: &mut SmallRng, s: &Session, c: ConnId) {
    let root = rng.gen_range(0..2);
    let t = &texts(s, c)[root];
    let bounds: Vec<usize> = t.char_indices().map(|(i, _)| i).chain([t.len()]).collect();
    let a = rng.gen_range(0..bounds.len());
    let b = (a + rng.gen_range(0..4)).min(bounds.len() - 1);
    let insert: String = (0..rng.gen_range(0..3))
        .map(|_| ALPHA[rng.gen_range(0..ALPHA.len())])
        .collect();
    if a == b && insert.is_empty() {
        return;
    }
    s.edit(c, vec![rep(root, bounds[a], bounds[b], &insert)], None)
        .unwrap();
}

/// Run case `seed` on `col` and make its request, its steps committing as one change, or
/// (`separately`) one each. Returns its result, the classes it hit and the bytes it inserted.
fn run_case(seed: u64, col: Col, separately: bool) -> (Out, Hit, usize) {
    let f = fx("diff");
    let mut side = Side::new(Path::MainDoc).with_client_seed(seed);
    with_side(&mut side, || {
        let s = f.make("r0 one\nr0 two\nr0 three\n", "r1 one\nr1 two\n", col);
        let p = s.join(person("ann"), Stay::Held).unwrap().conn;
        let q = s.join(agent("bot"), Stay::Held).unwrap().conn;
        let mut rng = SmallRng::seed_from_u64(seed);
        // a little noise first: the agent appends to a root's end
        for _ in 0..rng.gen_range(0..3) {
            let root = rng.gen_range(0..2);
            let end = texts(&s, q)[root].len();
            s.edit(q, vec![rep(root, end, end, "q\n")], None).unwrap();
        }
        let shape = seed % 8;
        // (who, redo, steps, mode) of the request
        let req: (ConnId, bool, usize, UndoMode) = match shape {
            // an insertion a later step deletes: the merged change never makes it
            0 => {
                let root = rng.gen_range(0..2);
                let at = texts(&s, p)[root].find('\n').unwrap();
                s.edit(p, vec![rep(root, at, at, "X")], None).unwrap();
                s.edit(p, vec![rep(root, at, at + 1, "")], None).unwrap();
                (p, false, 2, UndoMode::All)
            }
            // --partial: two steps apply, the third is blocked (bot edited inside it)
            1 => {
                swap(&s, p, 0, "one", "ONE");
                swap(&s, q, 0, "N", "NN");
                swap(&s, p, 1, "two", "2");
                swap(&s, p, 0, "three", "3");
                (p, false, 3, UndoMode::Partial)
            }
            // --partial: a step over both roots with a region bot edited inside (skipped)
            2 => {
                let t = texts(&s, p);
                let one = t[0].find("one").unwrap();
                let two = t[0].find("two").unwrap();
                s.edit(
                    p,
                    vec![
                        Edit::Text {
                            root: ROOTS[0].into(),
                            hunks: vec![
                                Hunk {
                                    start: one,
                                    end: one + 3,
                                    insert: "ONE".into(),
                                },
                                Hunk {
                                    start: two,
                                    end: two + 3,
                                    insert: "TWO".into(),
                                },
                            ],
                        },
                        rep(1, 3, 6, "UNO"),
                    ],
                    None,
                )
                .unwrap();
                swap(&s, q, 0, "W", "xW");
                swap(&s, p, 1, "two", "2");
                (p, false, 2, UndoMode::Partial)
            }
            // two hunks on one root, undone (a step at a time, so only the request is merged
            // in either session) and redone together
            3 => {
                swap(&s, p, 0, "one", "1");
                swap(&s, p, 0, "three", "3");
                with_steps_applied_separately(|| s.undo(p, 2)).unwrap();
                (p, true, 2, UndoMode::All)
            }
            // a random history of both participants
            _ => {
                for _ in 0..rng.gen_range(4..14) {
                    let c = if rng.gen_bool(0.6) { p } else { q };
                    match rng.gen_range(0..10) {
                        0..=5 => random_edit(&mut rng, &s, c),
                        6 | 7 => {
                            let mode = if rng.gen_bool(0.3) {
                                UndoMode::Partial
                            } else {
                                UndoMode::All
                            };
                            let _ = s.undo_with(c, &UndoRequest::steps(1).mode(mode));
                        }
                        8 => {
                            let _ = s.redo(c, 1);
                        }
                        _ => {
                            let v = version(&s);
                            let _ = s.revert(p, rng.gen_range(1..=v), false);
                        }
                    }
                }
                let c = if rng.gen_bool(0.7) { p } else { q };
                let mode = if rng.gen_bool(0.3) {
                    UndoMode::Partial
                } else {
                    UndoMode::All
                };
                (c, rng.gen_bool(0.3), rng.gen_range(2..=4), mode)
            }
        };
        let (c, redo, steps, mode) = req;
        let v = version(&s);
        let r = UndoRequest::steps(steps).mode(mode);
        let go = || {
            if redo {
                s.redo_with(c, &r)
            } else {
                s.undo_with(c, &r)
            }
        };
        let o = match separately {
            true => with_steps_applied_separately(go),
            false => go(),
        }
        .unwrap();
        let to = version(&s);
        let mut hit = Hit::default();
        if let UndoOutcome::Applied {
            steps,
            skipped,
            blocked,
            ..
        } = &o
        {
            hit.applied2 = *steps >= 2;
            hit.skipped = *steps >= 2 && !skipped.is_empty();
            hit.blocked = *steps >= 2 && blocked.is_some();
        }
        let after = f.changes_after(v);
        hit.two_roots = hit.applied2 && after.iter().any(|c| c.3.len() == 2);
        hit.two_hunks = hit.applied2
            && !separately
            && after.iter().any(|c| {
                f.store
                    .change_hunks(f.id(), c.0)
                    .unwrap()
                    .unwrap_or_default()
                    .iter()
                    .any(|(_, hs)| hs.len() >= 2)
            });
        let out = Out {
            outcome: outcome_of(&o),
            texts: texts(&s, p),
            bytes: s.read(p).unwrap().bytes,
            blame: blame(&s),
            depths: [s.undo_depths("ann").unwrap(), s.undo_depths("bot").unwrap()],
        };
        // the bytes the request's change (or changes) inserted
        (out, hit, f.inserted_after(v, to))
    })
}

/// Cases per column (`MPC_UNDO1_CASES` raises it on a node).
fn cases() -> u64 {
    std::env::var("MPC_UNDO1_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(96)
}

#[test]
fn merged_change_matches_steps_one_by_one() {
    for col in cols() {
        let n = cases();
        let (mut ran, mut failed) = (0u64, Vec::new());
        let mut counts = [0u64; 6];
        for seed in 0..n {
            // the reference first: its steps one by one, in a twin session
            let (want, _, made) = run_case(seed, col, true);
            let (got, mut hit, merged) = run_case(seed, col, false);
            // an insertion a later step deleted: the steps made it, the merged change didn't
            hit.cancelled = hit.applied2 && made > merged;
            ran += 1;
            if got != want {
                failed.push((seed, got, want));
                continue;
            }
            for (k, on) in [
                hit.applied2,
                hit.skipped,
                hit.blocked,
                hit.two_roots,
                hit.two_hunks,
                hit.cancelled,
            ]
            .into_iter()
            .enumerate()
            {
                counts[k] += u64::from(on);
            }
        }
        println!(
            "row {col:?}: {ran} cases; requests of 2+ steps applied {}, with skipped regions {}, \
             stopped at a blocked step {}, over both roots {}, with 2+ hunks on a root {}, \
             with an insertion a later step deleted {}",
            counts[0], counts[1], counts[2], counts[3], counts[4], counts[5]
        );
        let seeds: Vec<u64> = failed.iter().map(|f| f.0).collect();
        if let Some((seed, got, want)) = failed.first() {
            println!("row {col:?}: seed {seed}: merged {got:?}\nsteps one by one {want:?}");
        }
        assert!(
            failed.is_empty(),
            "row {col:?}: the merged change differs from the steps one by one at seeds {seeds:?}"
        );
        assert!(ran > 0, "row {col:?}: no case ran");
        // only a request that is one change leaves out an insertion a later step deleted
        assert!(
            counts[5] > 0,
            "row {col:?}: no request was one change leaving out an insertion a later step \
             deleted: {counts:?}"
        );
        assert!(
            counts.iter().all(|&k| k > 0),
            "row {col:?}: a class was never hit: {counts:?}"
        );
    }
}

/// A request over a revert of a record written before store format 5 (its regions' roots
/// unknown): ann's revert of bot's change puts back fresh text, ann's edit beside it is of known
/// roots, and `undo --steps 2` undoes both in one hunk of one change.
fn mixed_case(col: Col, separately: bool) -> (Out, u64, Vec<(String, Vec<Hunk>)>) {
    let mut f = fx("mixed");
    let mut side = Side::new(Path::MainDoc).with_client_seed(41);
    with_side(&mut side, || {
        let s = f.make("hello world\n", "r1\n", col);
        let q = s.join(agent("bot"), Stay::Held).unwrap().conn;
        let c = swap(&s, q, 0, "world", "WORLD");
        drop(s);
        // its record as a build before format 5 wrote it, then a restart
        f.store.strip_revert_roots(f.id(), c);
        let s = f.reopen(col);
        let p = s.join(person("ann"), Stay::Held).unwrap().conn;
        // ann's revert of it puts back fresh text (its regions' roots are unknown) ...
        match s.revert(p, c, false).unwrap() {
            UndoOutcome::Applied { .. } => {}
            o => panic!("row {col:?}: the revert: {o:?}"),
        }
        // ... and ann's edit beside it is of known roots
        swap(&s, p, 0, "hello ", "");
        assert_eq!(texts(&s, p)[0], "world\n", "row {col:?}");
        let v = version(&s);
        let go = || s.undo(p, 2);
        let o = match separately {
            true => with_steps_applied_separately(go),
            false => go(),
        }
        .unwrap();
        let to = version(&s);
        let hunks = f
            .store
            .change_hunks(f.id(), to)
            .unwrap()
            .unwrap_or_default();
        let out = Out {
            outcome: outcome_of(&o),
            texts: texts(&s, p),
            bytes: s.read(p).unwrap().bytes,
            blame: blame(&s),
            depths: [s.undo_depths("ann").unwrap(), s.undo_depths("bot").unwrap()],
        };
        (out, to - v, hunks)
    })
}

#[test]
fn a_request_over_a_pre_format_5_revert_is_one_change() {
    let mut exercised = 0;
    for col in cols() {
        let (want, _, _) = mixed_case(col, true);
        let (got, changes, hunks) = mixed_case(col, false);
        assert_eq!(got.texts[0], "hello WORLD\n", "row {col:?}");
        assert_eq!(
            changes, 1,
            "row {col:?}: the request over a pre-format-5 revert is one change"
        );
        assert_eq!(
            hunks,
            [(
                "r0".to_owned(),
                vec![Hunk {
                    start: 0,
                    end: 5,
                    insert: "hello WORLD".into(),
                }]
            )],
            "row {col:?}: one hunk, both steps' text together"
        );
        assert_eq!(
            got, want,
            "row {col:?}: the merged change differs from the steps one by one"
        );
        // `hello ` puts back the import's elements; `WORLD` bot's (the revert's change named
        // the roots of what it removed, so its undo puts them back)
        let b = &got.blame[0];
        assert!(
            b[..11].iter().all(|x| x.3.is_some())
                && b[6..11].iter().all(|x| x.2.as_deref() == Some("bot")),
            "row {col:?}: both steps' text restored: {b:?}"
        );
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "every column ran");
}
