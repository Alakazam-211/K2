//! Rows of the native adapter's list and map roots (feature `native`;
//! `docs/design/native-list-map.md`).
//!
//! A host opens no such doc on the native engine yet (`MPC-E162`, which stays on). These rows
//! reach one through the adapter's test-only structured constructor
//! (`NativeDoc::new_stored_structured_for_tests`) and, for the kit's own paths, a `Doc` on it
//! (`Doc::on_engine_for_tests`), and hold it to the Yrs adapter's behaviour on the same script.
//! The engine's own answers are read through the adapter's test helpers, which give them in the
//! kit's terms: no row here names the engine's list and map surface (the guard row below holds
//! every file but the adapter's one module to that).
//!
//! Plants, each caught by its rows at a `row:` assert (`MPC_ADAPTER_PLANT`, the adapter's):
//! `no-op-entries-dropped` (the parity row), `structured-before-text` (the mixed change),
//! `winner-unmasked` (the winner contract and the parity row), `check-runs-skips-structured`
//! (the check's own row).

use std::collections::{BTreeMap, HashMap};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::native_tests::{native_meta, secret, TmpDir, KEY};
use super::*;
use crate::doc::{ClientId, Doc, DocError, Edit};
use crate::elem::{
    Anchor, Applied, Edited, Effect, ElemState, Facet, Key, KeyError, ListOp, ListOpKind, MapOp,
    MapOpKind, OpRefusal, Value, WriteId,
};
use crate::engine::adapter_plant::{under as under_adapter, AdapterPlant};
use crate::engine::{Engine, EngineDoc, NativeDoc};
use crate::schema::{Kind, Schema};
use crate::text::diff::Hunk;

/// Two text roots, a movable-list root and a map root.
const SL: Schema = Schema {
    name: "t",
    roots: &[
        ("t", Kind::Text),
        ("u", Kind::Text),
        ("l", Kind::MovableList),
        ("m", Kind::Map),
    ],
};

const C: ClientId = 2;

fn k(s: &str) -> Key {
    Key::new(s).expect("a list key")
}

fn s(v: &str) -> Value {
    Value::Str(v.into())
}

fn ins(key: &str, at: Anchor) -> ListOp {
    ListOp::Insert {
        key: k(key),
        at,
        value: s(key),
    }
}

fn mv(key: &str, to: Anchor) -> ListOp {
    ListOp::Move { key: k(key), to }
}

fn set(key: &str, v: &str) -> ListOp {
    ListOp::Set {
        key: k(key),
        value: s(v),
    }
}

fn del(key: &str) -> ListOp {
    ListOp::Delete { key: k(key) }
}

fn res(key: &str) -> ListOp {
    ListOp::Restore { key: k(key) }
}

fn drp(key: &str) -> ListOp {
    ListOp::Drop { key: k(key) }
}

fn after(key: &str) -> Anchor {
    Anchor::After(k(key))
}

fn before(key: &str) -> Anchor {
    Anchor::Before(k(key))
}

fn mset(key: &str, v: &str) -> MapOp {
    MapOp::Set {
        key: key.into(),
        value: s(v),
    }
}

fn mdel(key: &str) -> MapOp {
    MapOp::Delete { key: key.into() }
}

fn list(ops: Vec<ListOp>) -> Edit {
    Edit::List {
        root: "l".into(),
        ops,
    }
}

fn map(ops: Vec<MapOp>) -> Edit {
    Edit::Map {
        root: "m".into(),
        ops,
    }
}

fn text(root: &str, at: usize, insert: &str) -> Edit {
    Edit::Text {
        root: root.into(),
        hunks: vec![Hunk {
            start: at,
            end: at,
            insert: insert.into(),
        }],
    }
}

/// A native doc under the structured root rule, on its own store.
struct Native {
    d: NativeDoc,
    _s: Arc<DocStore>,
    _t: TmpDir,
}

fn native(tag: &str) -> Native {
    let t = TmpDir::new(tag);
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let id = s.create(&native_meta("a.json")).unwrap();
    let d = NativeDoc::new_stored_structured_for_tests(&SL, KEY, secret(), s.clone(), id, None)
        .unwrap();
    Native { d, _s: s, _t: t }
}

/// The same schema on both engines, each a `Doc`.
struct Pair {
    yrs: Doc,
    nat: Doc,
    _s: Arc<DocStore>,
    _t: TmpDir,
}

fn pair(tag: &str) -> Pair {
    let n = native(tag);
    Pair {
        yrs: Doc::new(SL).unwrap(),
        nat: Doc::on_engine_for_tests(SL, Engine::Native(n.d)),
        _s: n._s,
        _t: n._t,
    }
}

impl Pair {
    /// One change on both, both applying.
    fn both(&mut self, edits: &[Edit]) {
        self.yrs
            .edit_applied(C, edits)
            .expect("the Yrs change applies");
        self.nat
            .edit_applied(C, edits)
            .expect("the native change applies");
    }
}

/// The live keys of `l`.
fn live(d: &Doc) -> Vec<String> {
    d.list("l")
        .unwrap()
        .iter()
        .map(|(k, _)| k.as_str().to_owned())
        .collect()
}

/// Writes named by their place in the script: (change, entry) of each write, in the order the
/// script made them, so the two engines' identities compare.
#[derive(Default)]
struct Names {
    of: HashMap<WriteId, (usize, usize)>,
    changes: usize,
}

/// A list entry shown: kind, key, indices, values and its write named.
type ShownListOp = (
    ListOpKind,
    String,
    Option<usize>,
    Option<usize>,
    Option<Value>,
    Option<Value>,
    String,
);

/// A map entry shown: kind, key, values and its write named.
type ShownMapOp = (MapOpKind, String, Option<Value>, Option<Value>, String);

/// A key read back: its state, its value and its left chain at two caps.
type ElemRead = (String, ElemState, Option<Value>, Vec<String>, Vec<String>);

/// A list or map entry with its writes named.
#[derive(Debug, PartialEq, Eq)]
enum Shown {
    Text(String),
    List(String, Vec<ShownListOp>),
    Map(String, Vec<ShownMapOp>),
}

impl Names {
    fn name(&self, w: &WriteId) -> (usize, usize) {
        *self
            .of
            .get(w)
            .unwrap_or_else(|| panic!("row: a holder names a write the script never made: {w:?}"))
    }

    fn effect(&self, e: &Effect) -> String {
        match e {
            Effect::Visible => "visible".into(),
            Effect::Hidden => "hidden".into(),
            Effect::None { winner } => format!("none {:?}", winner.as_ref().map(|w| self.name(w))),
        }
    }

    /// A change's entries, its writes named (each write that wrote gets its name first).
    fn shown(&mut self, ed: &Edited) -> Vec<Shown> {
        let c = self.changes;
        self.changes += 1;
        let mut i = 0;
        for a in &ed.applied {
            match a {
                Applied::List { ops, .. } => {
                    for o in ops {
                        if !matches!(o.effect, Effect::None { .. }) {
                            self.of.insert(o.write, (c, i));
                        }
                        i += 1;
                    }
                }
                Applied::Map { ops, .. } => {
                    for o in ops {
                        if !matches!(o.effect, Effect::None { .. }) {
                            self.of.insert(o.write, (c, i));
                        }
                        i += 1;
                    }
                }
                Applied::Text { .. } => {}
            }
        }
        ed.applied
            .iter()
            .map(|a| match a {
                Applied::Text { root, hunks } => Shown::Text(format!("{root} {hunks:?}")),
                Applied::List { root, ops } => Shown::List(
                    root.clone(),
                    ops.iter()
                        .map(|o| {
                            (
                                o.kind,
                                o.key.as_str().to_owned(),
                                o.index_before,
                                o.index_after,
                                o.value_before.clone(),
                                o.value_after.clone(),
                                self.effect(&o.effect),
                            )
                        })
                        .collect(),
                ),
                Applied::Map { root, ops } => Shown::Map(
                    root.clone(),
                    ops.iter()
                        .map(|o| {
                            (
                                o.kind,
                                o.key.clone(),
                                o.before.clone(),
                                o.after.clone(),
                                self.effect(&o.effect),
                            )
                        })
                        .collect(),
                ),
            })
            .collect()
    }

    fn holder(&self, w: Option<WriteId>) -> Option<(usize, usize)> {
        w.map(|w| self.name(&w))
    }
}

/// What a doc reads of `l` and `m`, for `keys` and `mkeys`.
#[derive(Debug, PartialEq, Eq)]
struct Reads {
    list: Vec<(Key, Value)>,
    places: Vec<Key>,
    map: BTreeMap<String, Value>,
    elems: Vec<ElemRead>,
    mget: Vec<(String, Option<Value>)>,
}

fn reads(d: &Doc, keys: &[&str], mkeys: &[&str]) -> Reads {
    Reads {
        list: d.list("l").unwrap(),
        places: d.places("l").unwrap(),
        map: d.map("m").unwrap(),
        elems: keys
            .iter()
            .map(|key| {
                (
                    (*key).to_owned(),
                    d.elem("l", &k(key)).unwrap(),
                    d.elem_value("l", &k(key)).unwrap(),
                    d.left_chain("l", &k(key), 2).unwrap(),
                    d.left_chain("l", &k(key), 20).unwrap(),
                )
            })
            .collect(),
        mget: mkeys
            .iter()
            .map(|key| ((*key).to_owned(), d.map_get("m", key).unwrap()))
            .collect(),
    }
}

type Holders = Vec<(String, Facet, Option<(usize, usize)>)>;

fn holders(d: &Doc, names: &Names, keys: &[&str], mkeys: &[&str]) -> Holders {
    let mut out = Vec::new();
    for key in keys {
        for f in [Facet::Value, Facet::Position, Facet::Existence] {
            out.push((
                format!("l/{key}"),
                f,
                names.holder(d.winner("l", key, f).unwrap()),
            ));
        }
    }
    for key in mkeys {
        for f in [Facet::Value, Facet::Position, Facet::Existence] {
            out.push((
                format!("m/{key}"),
                f,
                names.holder(d.winner("m", key, f).unwrap()),
            ));
        }
    }
    out
}

/// One script of list and map changes on both engines: after each change, the applied entries
/// (writes named by their place in the script), the reads of every key the script names (state,
/// value, left chains of 2 and of 20, the live order, the places, the map) and every register's
/// holder match. The script holds every op, each no-op (a delete of a deleted element, a
/// restore of a live one, a delete of an absent map key; one between two writes of its key in
/// one change), moves to every anchor, deletes and restores across changes, a drop, an insert
/// with no value and a set of no value.
/// `MPC_ADAPTER_PLANT=no-op-entries-dropped` fails at the applied entries;
/// `MPC_ADAPTER_PLANT=winner-unmasked` at the holders.
#[test]
fn list_and_map_edits_and_reads_match_yrs() {
    under_adapter(AdapterPlant::NoOpEntriesDropped, || {
        under_adapter(AdapterPlant::WinnerUnmasked, || {
            let mut p = pair("parity");
            let null = |key: &str, at| ListOp::Insert {
                key: k(key),
                at,
                value: Value::Null,
            };
            let script: Vec<Vec<Edit>> = vec![
                vec![list(vec![
                    ins("a", Anchor::End),
                    ins("b", Anchor::End),
                    ins("c", Anchor::Start),
                    ins("d", after("a")),
                    ins("e", before("c")),
                    null("n", Anchor::End),
                ])],
                vec![map(vec![mset("k1", "1"), mset("k2", "2"), mdel("zz")])],
                vec![list(vec![
                    set("a", "a2"),
                    mv("b", Anchor::Start),
                    mv("c", after("d")),
                ])],
                vec![list(vec![mv("e", before("a")), mv("d", Anchor::End)])],
                vec![
                    list(vec![del("b"), del("c")]),
                    map(vec![mset("k1", "1b"), mdel("k2")]),
                ],
                vec![list(vec![
                    del("b"),
                    res("a"),
                    set("b", "b2"),
                    mv("c", Anchor::Start),
                ])],
                vec![list(vec![res("b"), del("b"), del("b"), res("b"), res("b")])],
                vec![map(vec![
                    mdel("k2"),
                    mset("k2", "again"),
                    mdel("k2"),
                    mdel("k2"),
                ])],
                vec![list(vec![del("e"), drp("e")])],
                vec![list(vec![ListOp::Set {
                    key: k("n"),
                    value: Value::Null,
                }])],
                vec![list(vec![
                    ins("f", after("c")),
                    mv("f", before("d")),
                    del("f"),
                ])],
            ];
            let keys = ["a", "b", "c", "d", "e", "f", "n", "zz"];
            let mkeys = ["k1", "k2", "zz"];
            let (mut ny, mut nn) = (Names::default(), Names::default());
            for (i, edits) in script.iter().enumerate() {
                let ey = p.yrs.edit_applied(C, edits);
                let en = p.nat.edit_applied(C, edits);
                assert!(
                    ey.is_ok() && en.is_ok(),
                    "premise: change #{i} applies on both: {ey:?} / {en:?}"
                );
                let (sy, sn) = (ny.shown(&ey.unwrap()), nn.shown(&en.unwrap()));
                assert_eq!(sn, sy, "row: the applied entries of change #{i} match Yrs");
                assert_eq!(
                    reads(&p.nat, &keys, &mkeys),
                    reads(&p.yrs, &keys, &mkeys),
                    "row: the reads after change #{i} match Yrs"
                );
                assert_eq!(
                    holders(&p.nat, &nn, &keys, &mkeys),
                    holders(&p.yrs, &ny, &keys, &mkeys),
                    "row: winners after change #{i} match Yrs"
                );
            }
            assert_eq!(nn.changes, script.len(), "premise: every change ran");
        })
    });
}

/// The kit's holder contract on both engines: no holder for the existence of a live element,
/// for an absent map key, for a map key's other facets, or for a value no write set since an
/// insert that gave none; a holder for a hidden element's existence and a set value.
/// `MPC_ADAPTER_PLANT=winner-unmasked` fails at the live element's existence.
#[test]
fn winner_keeps_the_kits_contract() {
    under_adapter(AdapterPlant::WinnerUnmasked, || {
        let mut p = pair("winner");
        p.both(&[
            list(vec![
                ins("a", Anchor::End),
                ListOp::Insert {
                    key: k("n"),
                    at: Anchor::End,
                    value: Value::Null,
                },
                ins("h", Anchor::End),
            ]),
            map(vec![mset("k", "v"), mset("gone", "x")]),
        ]);
        p.both(&[list(vec![del("h")]), map(vec![mdel("gone")])]);
        for (name, d) in [("Yrs", &p.yrs), ("native", &p.nat)] {
            let w = |root: &str, key: &str, f: Facet| d.winner(root, key, f).unwrap();
            assert_eq!(
                w("l", "a", Facet::Existence),
                None,
                "row: winner of a live element's existence is none ({name})"
            );
            assert_eq!(
                w("m", "gone", Facet::Value),
                None,
                "row: winner of an absent map key is none ({name})"
            );
            assert_eq!(
                (w("m", "k", Facet::Position), w("m", "k", Facet::Existence)),
                (None, None),
                "row: winner of a map key's other facets is none ({name})"
            );
            assert_eq!(
                w("l", "n", Facet::Value),
                None,
                "row: winner of a value no write set is none ({name})"
            );
            assert!(
                w("l", "h", Facet::Existence).is_some()
                    && w("l", "a", Facet::Value).is_some()
                    && w("m", "k", Facet::Value).is_some(),
                "row: winner of a hidden element's existence, a set value and a map value is a \
                 write ({name})"
            );
        }
    });
}

/// A change that mixes text and list and map edits, in the caller's order list, text, map,
/// text: on the native engine its text takes the first seqs (as if alone: the predicted firsts
/// and the text roots' IDs agree) and its list and map writes the seqs after them; it reads as
/// the same change on Yrs (the texts, the list, the map, the applied entries).
/// `MPC_ADAPTER_PLANT=structured-before-text` fails at the change.
#[test]
fn a_change_mixing_text_and_list_edits_reads_as_on_yrs() {
    under_adapter(AdapterPlant::StructuredBeforeText, || {
        let mut p = pair("mixed");
        p.both(&[list(vec![ins("a", Anchor::End)])]);
        let edits = vec![
            list(vec![ins("x", Anchor::End), mv("a", Anchor::End)]),
            text("t", 0, "ab"),
            map(vec![mset("k", "v")]),
            text("u", 0, "cd"),
        ];
        let c0 = p.nat.native().unwrap().clock_of(C);
        let made = catch_unwind(AssertUnwindSafe(|| p.nat.edit_made(C, &edits)));
        assert!(
            matches!(made, Ok(Ok(_))),
            "row: the mixed change applies with its seqs in the adapter's order"
        );
        let made = made.unwrap().unwrap();
        assert_eq!(
            made.firsts,
            vec![vec![], vec![c0], vec![], vec![c0 + 2]],
            "row: the text takes the first seqs, in the caller's order"
        );
        let runs = |root: &str| -> Vec<(ClientId, u64, usize)> {
            p.nat
                .blame_runs(root)
                .unwrap()
                .iter()
                .map(|r| (r.client, r.clock, r.bytes))
                .collect()
        };
        assert_eq!(
            (runs("t"), runs("u")),
            (vec![(C, c0, 2)], vec![(C, c0 + 2, 2)]),
            "row: the text roots' IDs are the predicted firsts"
        );
        assert_eq!(
            p.nat.native().unwrap().clock_of(C),
            c0 + 4 + 3,
            "row: the list and map writes take the seqs after the text"
        );
        let yrs = p.yrs.edit_applied(C, &edits).unwrap();
        let (mut ny, mut nn) = (Names::default(), Names::default());
        assert_eq!(
            nn.shown(&made.edited),
            ny.shown(&yrs),
            "row: the applied entries are the Yrs change's, in the caller's order"
        );
        for root in ["t", "u"] {
            assert_eq!(
                p.nat.text(root).unwrap(),
                p.yrs.text(root).unwrap(),
                "row: text root {root} reads as on Yrs"
            );
        }
        assert_eq!(
            (live(&p.nat), p.nat.map("m").unwrap()),
            (live(&p.yrs), p.yrs.map("m").unwrap()),
            "row: the list and the map read as on Yrs"
        );
    });
}

/// The adapter's check of a change's list and map entries (debug builds) catches an entry that
/// the reads after the change contradict.
/// `MPC_ADAPTER_PLANT=check-runs-skips-structured` fails at the check.
#[cfg(debug_assertions)]
#[test]
fn a_wrong_list_entry_fails_the_adapters_check() {
    under_adapter(AdapterPlant::CheckRunsSkipsStructured, || {
        let mut p = pair("check");
        p.both(&[list(vec![ins("a", Anchor::End)])]);
        NativeDoc::wrong_next_entry_for_tests();
        let r = catch_unwind(AssertUnwindSafe(|| {
            p.nat.edit_applied(C, &[list(vec![ins("b", Anchor::End)])])
        }));
        let message = r.as_ref().err().map(|e| {
            e.downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|m| (*m).to_owned()))
                .unwrap_or_default()
        });
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("list and map entries")),
            "row: the adapter's check catches a wrong list entry: {message:?}"
        );
    });
}

/// A move of an element to where it already is and a set of the value it already holds, on a
/// live element, on a deleted one and on a map key. The engine writes each but reports the two
/// on the live element as showing nothing (its own write holding the register). Through the
/// kit, both engines report each as written (`Visible`, `Hidden` on the deleted element), and
/// its write holds the register.
#[test]
fn a_write_that_changes_nothing_reads_as_written_on_both_engines() {
    let setup = vec![
        list(vec![
            ins("a", Anchor::End),
            ins("b", Anchor::End),
            ins("c", Anchor::End),
        ]),
        map(vec![mset("k", "1")]),
    ];
    let unchanged = vec![
        list(vec![
            mv("b", after("a")),
            set("a", "a"),
            del("c"),
            mv("c", after("b")),
            set("c", "c"),
        ]),
        map(vec![mset("k", "1")]),
    ];
    let mut n = native("unchanged");
    n.d.edit_engine_for_tests(C, &setup).unwrap();
    assert_eq!(
        n.d.engine_effects_for_tests(C, &unchanged).unwrap(),
        [
            ("b", "none, own write"),
            ("a", "none, own write"),
            ("c", "visible"),
            ("c", "hidden"),
            ("c", "hidden"),
            ("k", "visible"),
        ]
        .map(|(key, e)| (key.to_owned(), e)),
        "premise: the engine reports the move and the set on the live element as showing \
         nothing, its own write holding, and the others as written"
    );
    let mut p = pair("unchanged-kit");
    p.both(&setup);
    for (name, d) in [("Yrs", &mut p.yrs), ("native", &mut p.nat)] {
        let ed = d.edit_applied(C, &unchanged).unwrap();
        let mut effects = Vec::new();
        let mut writes = Vec::new();
        for a in &ed.applied {
            match a {
                Applied::List { ops, .. } => {
                    for o in ops {
                        effects.push((o.key.as_str().to_owned(), o.effect));
                        writes.push(o.write);
                    }
                }
                Applied::Map { ops, .. } => {
                    for o in ops {
                        effects.push((o.key.clone(), o.effect));
                        writes.push(o.write);
                    }
                }
                Applied::Text { .. } => {}
            }
        }
        let want = [
            ("b", Effect::Visible),
            ("a", Effect::Visible),
            ("c", Effect::Visible),
            ("c", Effect::Hidden),
            ("c", Effect::Hidden),
            ("k", Effect::Visible),
        ]
        .map(|(key, e)| (key.to_owned(), e));
        assert_eq!(effects, want, "row: each op reads as written ({name})");
        assert_eq!(
            (
                d.winner("l", "b", Facet::Position).unwrap(),
                d.winner("l", "a", Facet::Value).unwrap(),
                d.winner("m", "k", Facet::Value).unwrap(),
            ),
            (Some(writes[0]), Some(writes[1]), Some(writes[5])),
            "row: each write holds its register ({name})"
        );
    }
}

// ---- the engine's op refusals ----

/// The engine names a refused list or map op by its index in its own edit, not in the change:
/// a list op behind a text edit and three map ops, and a map op behind two list ops; nothing of
/// either change is written. Through the kit, both engines refuse the first with that index.
#[test]
fn the_engines_op_index_counts_within_its_edit() {
    let mut n = native("index");
    n.d.edit_engine_for_tests(C, &[list(vec![ins("a", Anchor::End)])])
        .unwrap();
    let first = vec![
        text("t", 0, "x"),
        map(vec![mset("k1", "1"), mset("k2", "2"), mset("k3", "3")]),
        list(vec![ins("e", Anchor::End), mv("zz", Anchor::Start)]),
    ];
    assert_eq!(
        n.d.edit_engine_refusal_for_tests(C, &first)
            .map_err(|e| e.to_string()),
        Ok(Some(("l".to_owned(), 1, "MPCE-E861"))),
        "row: the engine names the refused list op by its index in its edit (1)"
    );
    let second = vec![
        list(vec![ins("f", Anchor::End), ins("g", Anchor::End)]),
        map(vec![mset("k1", "1"), mset("bad\0key", "2")]),
    ];
    assert_eq!(
        n.d.edit_engine_refusal_for_tests(C, &second)
            .map_err(|e| e.to_string()),
        Ok(Some(("m".to_owned(), 1, "MPCE-E865"))),
        "row: the engine names the refused map op by its index in its edit (1)"
    );
    assert_eq!(
        (
            n.d.list("l").unwrap().len(),
            n.d.map("m").unwrap().len(),
            n.d.text("t").unwrap()
        ),
        (1, 0, String::new()),
        "row: a refused change writes nothing"
    );
    let mut p = pair("index-kit");
    p.both(&[list(vec![ins("a", Anchor::End)])]);
    for (name, d) in [("Yrs", &mut p.yrs), ("native", &mut p.nat)] {
        let r = d.edit_applied(C, &first);
        assert!(
            matches!(
                &r,
                Err(DocError::Op { root, index: 1, refusal: OpRefusal::UnknownKey(key) })
                    if root == "l" && key == "zz"
            ),
            "row: the kit refuses the op by its index in its edit ({name}): {r:?}"
        );
    }
}

/// Dropped element `b` (inserted, deleted, dropped in three changes).
fn with_dropped_b(edit: &mut dyn FnMut(&[Edit])) {
    edit(&[list(vec![
        ins("a", Anchor::End),
        ins("b", Anchor::End),
        ins("c", Anchor::End),
    ])]);
    edit(&[list(vec![del("b")])]);
    edit(&[list(vec![drp("b")])]);
}

/// Every op on a dropped element (move, set, delete, restore, drop), each behind a set of a live
/// element in its edit, is the engine's target-dropped refusal at index 1, nothing written;
/// through the kit, both engines refuse it as an unknown key at index 1.
#[test]
fn ops_on_a_dropped_element_are_refused_as_target_dropped() {
    let ops = || {
        vec![
            mv("b", Anchor::Start),
            set("b", "x"),
            del("b"),
            res("b"),
            drp("b"),
        ]
    };
    let mut n = native("target");
    with_dropped_b(&mut |e| {
        n.d.edit_engine_for_tests(C, e).unwrap();
    });
    for op in ops() {
        let edits = [list(vec![set("a", "y"), op.clone()])];
        assert_eq!(
            n.d.edit_engine_refusal_for_tests(C, &edits)
                .map_err(|e| e.to_string()),
            Ok(Some(("l".to_owned(), 1, "MPCE-E866"))),
            "row: an op on a dropped element is the engine's target-dropped refusal: {op:?}"
        );
    }
    assert_eq!(
        n.d.list("l").unwrap(),
        vec![(k("a"), s("a")), (k("c"), s("c"))],
        "row: the refused changes wrote nothing"
    );
    let mut p = pair("target-kit");
    with_dropped_b(&mut |e| p.both(e));
    for op in ops() {
        for (name, d) in [("Yrs", &mut p.yrs), ("native", &mut p.nat)] {
            let r = d.edit_applied(C, &[list(vec![set("a", "y"), op.clone()])]);
            assert!(
                matches!(
                    &r,
                    Err(DocError::Op { root, index: 1, refusal: OpRefusal::UnknownKey(key) })
                        if root == "l" && key == "b"
                ),
                "row: the kit reads the dropped element as an unknown key ({name}, {op:?}): {r:?}"
            );
        }
    }
}

/// Every anchor on a dropped element (an insert or a move, after or before it), each behind a
/// set of a live element in its edit, is the engine's anchor-dropped refusal at index 1;
/// through the kit, both engines refuse it as an unknown key (the anchor) at index 1.
#[test]
fn anchors_on_a_dropped_element_are_refused_as_anchor_dropped() {
    let ops = || {
        vec![
            ins("n", after("b")),
            ins("n", before("b")),
            mv("a", after("b")),
            mv("a", before("b")),
        ]
    };
    let mut n = native("anchor");
    with_dropped_b(&mut |e| {
        n.d.edit_engine_for_tests(C, e).unwrap();
    });
    for op in ops() {
        let edits = [list(vec![set("c", "y"), op.clone()])];
        assert_eq!(
            n.d.edit_engine_refusal_for_tests(C, &edits)
                .map_err(|e| e.to_string()),
            Ok(Some(("l".to_owned(), 1, "MPCE-E862"))),
            "row: an anchor on a dropped element is the engine's anchor-dropped refusal: {op:?}"
        );
    }
    let mut p = pair("anchor-kit");
    with_dropped_b(&mut |e| p.both(e));
    for op in ops() {
        for (name, d) in [("Yrs", &mut p.yrs), ("native", &mut p.nat)] {
            let r = d.edit_applied(C, &[list(vec![set("c", "y"), op.clone()])]);
            assert!(
                matches!(
                    &r,
                    Err(DocError::Op { root, index: 1, refusal: OpRefusal::UnknownKey(key) })
                        if root == "l" && key == "b"
                ),
                "row: the kit reads the dropped anchor as an unknown key ({name}, {op:?}): {r:?}"
            );
        }
    }
}

/// The adapter maps each list and map op refusal of the engine by its code, never its text:
/// key reused, unknown key (an insert's anchor, a move's target, a move's anchor, an anchor an
/// earlier op of the change inserted), anchor dropped and beside it the re-based anchor removed
/// concurrently, self anchor, drop of a live element, bad map key, target dropped, and the
/// re-based key reused concurrently; the two concurrent ones are their own kit refusals, never
/// the author's (unknown key, key exists), with their own problem words. A code it doesn't map,
/// or one whose op has no anchor to name, is left to the adapter's own mapping.
#[test]
fn each_op_refusal_code_maps_to_its_kit_refusal() {
    let mut n = native("codes");
    n.d.edit_engine_for_tests(
        C,
        &[list(vec![ins("a", Anchor::End), ins("b", Anchor::End)])],
    )
    .unwrap();
    let kit = |index: usize, code: &'static str, edits: &[Edit]| {
        let root = edits[0].root().to_owned();
        match n.d.op_refusal_for_tests(&root, index, code, edits) {
            Some(DocError::Op {
                root: r,
                index: i,
                refusal,
            }) if r == root && i == index => Some(refusal),
            Some(other) => panic!("row: not the op's own refusal: {other:?}"),
            None => None,
        }
    };
    let unknown = |key: &str| Some(OpRefusal::UnknownKey(key.into()));
    let rows: Vec<(&str, Option<OpRefusal>, Option<OpRefusal>)> = vec![
        (
            "key reused",
            kit(0, "MPCE-E860", &[list(vec![ins("a", Anchor::End)])]),
            Some(OpRefusal::KeyExists("a".into())),
        ),
        (
            "unknown anchor of an insert",
            kit(0, "MPCE-E861", &[list(vec![ins("n", after("zz"))])]),
            unknown("zz"),
        ),
        (
            "unknown target of a move",
            kit(0, "MPCE-E861", &[list(vec![mv("zz", after("a"))])]),
            unknown("zz"),
        ),
        (
            "unknown anchor of a move",
            kit(0, "MPCE-E861", &[list(vec![mv("a", after("zz"))])]),
            unknown("zz"),
        ),
        (
            "unknown anchor of a move of an element the change inserted",
            kit(
                1,
                "MPCE-E861",
                &[list(vec![ins("q", Anchor::End), mv("q", after("zz"))])],
            ),
            unknown("zz"),
        ),
        (
            "anchor dropped",
            kit(0, "MPCE-E862", &[list(vec![mv("a", after("b"))])]),
            unknown("b"),
        ),
        (
            "anchor removed concurrently",
            kit(0, "MPCE-E868", &[list(vec![mv("a", after("b"))])]),
            Some(OpRefusal::AnchorRemovedConcurrently("b".into())),
        ),
        (
            "self anchor",
            kit(0, "MPCE-E863", &[list(vec![mv("a", after("a"))])]),
            Some(OpRefusal::SelfAnchor("a".into())),
        ),
        (
            "drop of a live element",
            kit(0, "MPCE-E864", &[list(vec![drp("a")])]),
            Some(OpRefusal::NotDeleted("a".into())),
        ),
        (
            "bad map key",
            kit(0, "MPCE-E865", &[map(vec![mset("bad\0", "v")])]),
            Some(OpRefusal::BadMapKey(KeyError::BadByte { at: 3, byte: 0 })),
        ),
        (
            "target dropped",
            kit(0, "MPCE-E866", &[list(vec![set("b", "x")])]),
            unknown("b"),
        ),
        (
            "key reused concurrently",
            kit(0, "MPCE-E867", &[list(vec![ins("a", Anchor::End)])]),
            Some(OpRefusal::KeyReusedConcurrently("a".into())),
        ),
        (
            "a code the adapter maps by its own rule",
            kit(0, "MPCE-E869", &[list(vec![res("a")])]),
            None,
        ),
        (
            "anchor dropped on an op with no anchor",
            kit(0, "MPCE-E862", &[list(vec![set("a", "x")])]),
            None,
        ),
    ];
    for (what, got, want) in rows {
        assert_eq!(got, want, "row: {what}");
    }
    use crate::errors::Refusal as _;
    for (refusal, word) in [
        (
            OpRefusal::KeyReusedConcurrently("a".into()),
            "key_reused_concurrently",
        ),
        (
            OpRefusal::AnchorRemovedConcurrently("b".into()),
            "anchor_removed_concurrently",
        ),
    ] {
        let report = DocError::Op {
            root: "l".into(),
            index: 0,
            refusal,
        }
        .report();
        let problem = format!("{:?}", report.detail("problem"));
        assert!(
            problem.contains(word),
            "row: a concurrent refusal has its own problem word {word}: {problem}"
        );
    }
}

// ---- the one module ----

/// Every `.rs` file under `dir`, build output and vendored crates aside.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !matches!(name.as_str(), "target" | "vendor" | ".git" | "node_modules") {
                rust_files(&p, out);
            }
        } else if name.ends_with(".rs") {
            out.push(p);
        }
    }
}

/// No kit source file but the adapter's one module names the native engine's list and map
/// surface (its list and map module, its reads of them, its list and map edits and applied
/// entries by the adapter's names or their paths, its list and map root kinds), so a change to
/// that surface is met in one file. The module itself names it (the guard is not vacuous), and
/// the scan reads the whole kit.
#[test]
fn only_the_adapters_one_module_names_the_engines_list_and_map_surface() {
    // spelled in parts, so this file holds none of them
    let names: Vec<String> = [
        ["kessel_crdt::", "structured"],
        ["Read", "Structured"],
        ["NEdit::", "List"],
        ["NEdit::", "Map"],
        ["NApplied::", "List"],
        ["NApplied::", "Map"],
        ["change::Edit::", "List"],
        ["change::Edit::", "Map"],
        ["change::Applied::", "List"],
        ["change::Applied::", "Map"],
        ["RootKind::", "MovableList"],
        ["RootKind::", "Map"],
    ]
    .iter()
    .map(|p| p.concat())
    .collect();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let module = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/engine/native/structured.rs");
    let mut files = Vec::new();
    rust_files(&repo, &mut files);
    let module_text = std::fs::read_to_string(&module).expect("the adapter's module");
    let mut found = Vec::new();
    for f in &files {
        if f.canonicalize().ok() == module.canonicalize().ok() {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(f) else {
            continue;
        };
        for (i, line) in body.lines().enumerate() {
            for n in &names {
                if line.contains(n.as_str()) {
                    found.push(format!("{}:{}: {n}", f.display(), i + 1));
                }
            }
        }
    }
    assert!(
        files.len() > 100,
        "premise: the scan reads the kit ({} files)",
        files.len()
    );
    for n in names.iter().filter(|n| !n.starts_with("change::")) {
        assert!(
            module_text.contains(n.as_str()),
            "premise: the adapter's module names {n}"
        );
    }
    assert!(
        found.is_empty(),
        "row: only the adapter's one module names the engine's list and map surface: {found:#?}"
    );
}
