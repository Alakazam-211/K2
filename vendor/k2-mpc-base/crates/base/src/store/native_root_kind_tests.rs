//! Rows of list and map roots on a native store (feature `native`): the kit's store and cut carry
//! a doc whose schema holds a movable-list root and a map root beside its text root, and the
//! history reads after the cut read it back.
//!
//! A host opens no such doc on the native engine yet (`MPC-E162`, which stays on). These rows
//! reach one through the adapter's test-only structured constructors
//! (`NativeDoc::new_stored_structured_for_tests`, `NativeDoc::from_store_structured_for_tests`),
//! which give the engine the schema's list and map roots as its own kinds, and make their edits
//! straight on the engine's doc (`NativeDoc::edit_engine_for_tests`: none of the adapter's own
//! edit path). Everything after the edits is the kit's own path: the commit of the changes'
//! records, the kit's cut (`NativeDoc::cut`), the store's new generation, the reload from it,
//! and the reads through the adapter.
//!
//! Plant, caught by its row at a `row:` assert (`MPC_ADAPTER_PLANT`, the adapter's):
//! `cut-drops-checkpoint-parts` (the kit's cut writes record 1 of a checkpoint that takes
//! several records and drops its parts).

use std::sync::Arc;

use kessel_crdt::codec::format::RecordKind;
use kessel_crdt::codec::id::Version;
use kessel_crdt::codec::Limits;

use super::native_tests::{commit_pending, kind_of, native_meta, secret, TmpDir, KEY};
use super::*;
use crate::doc::{DocError, Edit};
use crate::elem::{Anchor, Key, ListOp, MapOp, Value};
use crate::engine::adapter_plant::{under as under_adapter, AdapterPlant};
use crate::engine::{EngineDoc, NativeDoc};
use crate::schema::{Kind, Schema};
use crate::text::diff::Hunk;

/// A text root, a movable-list root and a map root.
const SL: Schema = Schema {
    name: "t",
    roots: &[
        ("t", Kind::Text),
        ("l", Kind::MovableList),
        ("m", Kind::Map),
    ],
};

/// Each large value's bytes: twelve of them (six list elements, six map keys) make a checkpoint
/// over the least part size, so it takes several records.
const BIG: usize = 200_000;

/// The row's limits: ops up to 256 KiB, so every entry fits the least part size (1 MiB), and
/// the checkpoint is cut at that least part size.
fn limits() -> Limits {
    Limits::default()
        .with_string_bytes_per_op(256 << 10)
        .with_checkpoint_part_bytes(1 << 20)
}

fn key(k: &str) -> Key {
    Key::new(k).expect("a list key")
}

fn big(c: char) -> Value {
    Value::Str(c.to_string().repeat(BIG))
}

fn small(s: &str) -> Value {
    Value::Str(s.into())
}

fn text_edit(start: usize, end: usize, insert: &str) -> Edit {
    Edit::Text {
        root: "t".into(),
        hunks: vec![Hunk {
            start,
            end,
            insert: insert.into(),
        }],
    }
}

/// One value as (bytes, first char): the large values are too long to print.
fn value_shape(v: &Value) -> (usize, Option<char>) {
    match v {
        Value::Str(s) => (s.len(), s.chars().next()),
        _ => (0, None),
    }
}

/// Root `l`'s live entries, each as (key, bytes, first char).
fn list_of(d: &NativeDoc) -> Vec<(String, usize, Option<char>)> {
    d.list("l")
        .expect("the list root reads")
        .iter()
        .map(|(k, v)| {
            let (n, c) = value_shape(v);
            (k.as_str().to_owned(), n, c)
        })
        .collect()
}

/// Root `m`'s entries, each as (key, bytes, first char).
fn map_of(d: &NativeDoc) -> Vec<(String, usize, Option<char>)> {
    d.map("m")
        .expect("the map root reads")
        .iter()
        .map(|(k, v)| {
            let (n, c) = value_shape(v);
            (k.clone(), n, c)
        })
        .collect()
}

/// What the host held at one point: the text root's text, the list and the map.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    text: String,
    list: Vec<(String, usize, Option<char>)>,
    map: Vec<(String, usize, Option<char>)>,
}

fn held(d: &NativeDoc) -> Held {
    Held {
        text: d.text("t").expect("the text root reads"),
        list: list_of(d),
        map: map_of(d),
    }
}

/// One change after the cut as the host made it: its apply position, its identities, and the
/// doc's head and text root's text right after it.
struct Made {
    at: u64,
    ids: Vec<(u64, u64, u64)>,
    version: Version,
    text: String,
}

/// The history reads of `d` after the cut, against what the host held: each change after the
/// cut by its position, the text root's text at the cut's version and after each change, and
/// each change before the cut refused as compacted history (the engine's code, typed).
fn reads_after_the_cut(
    who: &str,
    d: &NativeDoc,
    before: &[u64],
    at_cut: &(Version, String),
    after: &[Made],
) {
    for (i, m) in after.iter().enumerate() {
        let got = d.change_ids_at(m.at).map_err(|e| e.to_string());
        assert_eq!(
            got,
            Ok(m.ids.clone()),
            "row: {who}: the change at position {} (after the cut, #{i}) is the host's",
            m.at
        );
    }
    let got = d
        .text_at_for_tests("t", &at_cut.0)
        .map_err(|e| e.to_string());
    assert_eq!(
        got,
        Ok(at_cut.1.clone()),
        "row: {who}: the text root at the cut's version is the host's"
    );
    for (i, m) in after.iter().enumerate() {
        let got = d
            .text_at_for_tests("t", &m.version)
            .map_err(|e| e.to_string());
        assert_eq!(
            got,
            Ok(m.text.clone()),
            "row: {who}: the text root after change #{i} past the cut is the host's"
        );
    }
    for at in before {
        let r = d.change_ids_at(*at);
        assert!(
            matches!(
                &r,
                Err(DocError::Engine {
                    code: "MPCE-E262",
                    ..
                })
            ),
            "row: {who}: the change at position {at} (before the cut) is folded into the \
             checkpoint, refused as compacted history: {r:?}"
        );
    }
}

/// A doc with a text root, a movable-list root and a map root, on a native store: changes to all
/// three (twelve values of 200 KB, so the checkpoint takes record 1 and its parts), committed;
/// the kit's cut; a reload of the new generation, which holds what the host held; changes after
/// the cut that move, set, delete and insert beside what the cut holds (and overwrite and delete
/// map keys it holds); then, on the cutting doc and on a reload of the store, each change after
/// the cut read back by its position as the host made it, the text root's text at the cut's
/// version and after each change as the host held it, each change before the cut refused as
/// compacted history (the engine's code, typed), and the list and map as the host holds them.
/// Last, the generation holds the header, record 1 and its parts (the row's shape, never
/// vacuous).
/// `MPC_ADAPTER_PLANT=cut-drops-checkpoint-parts` fails at the reload after the cut.
#[test]
fn list_and_map_roots_read_back_after_the_kits_cut() {
    under_adapter(AdapterPlant::CutDropsCheckpointParts, || {
        let t = TmpDir::new("root-kinds");
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        let id = s.create(&native_meta("a.json")).unwrap();
        let mut d = NativeDoc::new_stored_structured_for_tests(
            &SL,
            KEY,
            secret(),
            s.clone(),
            id,
            Some(limits()),
        )
        .unwrap();
        // before the cut: the text, six list elements and six map keys
        let inserts = (0..6u8)
            .map(|i| ListOp::Insert {
                key: key(&format!("e{i}")),
                at: Anchor::End,
                value: big(char::from(b'a' + i)),
            })
            .collect();
        let sets = (0..6u8)
            .map(|i| MapOp::Set {
                key: format!("k{i}"),
                value: big(char::from(b'g' + i)),
            })
            .collect();
        let mut before = Vec::new();
        for e in [
            text_edit(0, 0, "x"),
            Edit::List {
                root: "l".into(),
                ops: inserts,
            },
            Edit::Map {
                root: "m".into(),
                ops: sets,
            },
        ] {
            before.push(d.edit_engine_for_tests(2, &[e]).unwrap().0);
        }
        commit_pending(&s, id, &mut d);
        let at_cut = (d.head_for_tests(), d.text("t").unwrap());
        let held_at_cut = held(&d);
        assert_eq!(
            (held_at_cut.list.len(), held_at_cut.map.len()),
            (6, 6),
            "premise: the host holds six list elements and six map keys"
        );
        let cut = d.cut();
        assert!(cut.is_ok(), "row: the kit's cut commits: {:?}", cut.err());
        let gen = cut.unwrap();
        assert_eq!(
            gen.base,
            before.len() as u64,
            "row: the cut folds every change"
        );
        let back = NativeDoc::from_store_structured_for_tests(&SL, KEY, secret(), s.clone(), id);
        assert!(
            back.is_ok(),
            "row: the cut store reloads: {:?}",
            back.as_ref().err()
        );
        let back = back.unwrap();
        assert_eq!(
            held(&back),
            held_at_cut,
            "row: the reload after the cut holds what the host held"
        );
        drop(back);
        // after the cut: a text insert, then a list change and a map change on what the cut holds
        let mut after = Vec::new();
        for e in [
            text_edit(1, 1, "y"),
            Edit::List {
                root: "l".into(),
                ops: vec![
                    ListOp::Move {
                        key: key("e2"),
                        to: Anchor::Start,
                    },
                    ListOp::Set {
                        key: key("e3"),
                        value: small("set"),
                    },
                    ListOp::Delete { key: key("e4") },
                    ListOp::Insert {
                        key: key("n1"),
                        at: Anchor::After(key("e1")),
                        value: small("new"),
                    },
                ],
            },
            Edit::Map {
                root: "m".into(),
                ops: vec![
                    MapOp::Set {
                        key: "k2".into(),
                        value: small("over"),
                    },
                    MapOp::Delete { key: "k3".into() },
                    MapOp::Set {
                        key: "j".into(),
                        value: small("u"),
                    },
                ],
            },
        ] {
            let (at, ids) = d.edit_engine_for_tests(2, &[e]).unwrap();
            after.push(Made {
                at,
                ids,
                version: d.head_for_tests(),
                text: d.text("t").unwrap(),
            });
        }
        commit_pending(&s, id, &mut d);
        let held_now = held(&d);
        assert_eq!(
            held_now.list.first().map(|e| e.0.as_str()),
            Some("e2"),
            "premise: the move after the cut took effect"
        );
        reads_after_the_cut("the cutting doc", &d, &before, &at_cut, &after);
        let again = NativeDoc::from_store_structured_for_tests(&SL, KEY, secret(), s.clone(), id);
        assert!(
            again.is_ok(),
            "row: the store after the cut and its changes reloads: {:?}",
            again.as_ref().err()
        );
        let again = again.unwrap();
        reads_after_the_cut("the reload", &again, &before, &at_cut, &after);
        assert_eq!(
            held(&again),
            held_now,
            "row: the reload holds what the host holds"
        );
        let kinds: Vec<RecordKind> = s
            .native_rows(id, gen.gen)
            .unwrap()
            .iter()
            .map(|(_, b)| kind_of(b).0)
            .collect();
        let parts = kinds
            .iter()
            .skip(2)
            .take_while(|k| **k == RecordKind::CheckpointPart)
            .count();
        assert!(
            kinds.len() > 2
                && kinds[0] == RecordKind::Header
                && kinds[1] == RecordKind::Checkpoint
                && parts >= 1,
            "row: the generation holds the header, record 1 and its parts: {kinds:?}"
        );
    });
}
