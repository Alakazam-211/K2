//! The native engine's single-writer mode as the kit runs it: every doc a store holds is in it
//! (S at the doc's head after every change and every open), a relay-built doc never is. Each row
//! runs under both commit settings, `Immediate` (the kit's default) and grouped as a host sets it
//! (`CommitDurability::grouped(32, 100)`), on the test storage layer that can lose power
//! (`power_loss.rs`), and prints `MODE-ROW row=... arm=... ok` per arm.
//!
//! Plants (`MPC_ADAPTER_PLANT`), each caught alone by its row in the plants part
//! (`tools/tests/full.sh`): `commit-s-record-dropped`, `purge-s-before-marker`,
//! `cut-sets-stable`, `open-stable-not-written` and `lift-ignores-moved-gen`.

use std::path::PathBuf;
use std::sync::Arc;

use super::native_tests::{commit_pending, kind_of, native_meta, secret, text, TmpDir, KEY, S};
use super::power_loss::PowerLoss;
use super::*;
use crate::engine::adapter_plant::{
    before_lift_write, drop_next_s_record, lifts, under as under_adapter, AdapterPlant,
};
use crate::engine::{EngineDoc, NativeDoc};
use kessel_crdt::codec::format::RecordKind;

#[derive(Clone, Copy, Debug)]
enum Arm {
    Immediate,
    Grouped,
}

const ARMS: [Arm; 2] = [Arm::Immediate, Arm::Grouped];

fn settings(arm: Arm) -> StoreSettings {
    match arm {
        Arm::Immediate => StoreSettings::DEFAULT,
        Arm::Grouped => StoreSettings::DEFAULT
            .with_commit_durability(CommitDurability::grouped(32, 100).unwrap()),
    }
}

/// A store on the storage layer that can lose power, under `arm`'s commit setting.
struct Disk {
    layer: PowerLoss,
    path: PathBuf,
    arm: Arm,
    store: Arc<DocStore>,
}

impl Disk {
    fn new(t: &TmpDir, arm: Arm) -> Self {
        let layer = PowerLoss::default();
        let path = t.db();
        let store = Arc::new(
            DocStore::open_on_backend_for_tests(layer.clone(), path.clone(), settings(arm))
                .unwrap(),
        );
        Disk {
            layer,
            path,
            arm,
            store,
        }
    }

    /// The store reopened on what the disk holds after losing power with every write since the
    /// last sync lost.
    fn after_power_loss(self) -> Self {
        let image = self.layer.lose_power(0, true);
        drop(self.store);
        let layer = PowerLoss::from_image(image);
        let store = Arc::new(
            DocStore::open_on_backend_for_tests(
                layer.clone(),
                self.path.clone(),
                settings(self.arm),
            )
            .unwrap(),
        );
        Disk {
            layer,
            path: self.path,
            arm: self.arm,
            store,
        }
    }
}

/// A new native doc in the disk's store, made as a session makes one.
fn new_doc(d: &Disk) -> (DocId, NativeDoc) {
    let id = d.store.create(&native_meta("m.txt")).unwrap();
    let doc = NativeDoc::new_stored(&S, KEY, secret(), d.store.clone(), id).unwrap();
    (id, doc)
}

fn open(d: &Disk, id: DocId) -> Result<NativeDoc, crate::doc::DocError> {
    NativeDoc::from_store(&S, KEY, secret(), d.store.clone(), id)
}

fn gen_of(d: &Disk, id: DocId) -> NativeGen {
    d.store
        .native_gen(&crate::engine::native_gens_key(&KEY), id)
        .unwrap()
        .expect("an engine store")
}

/// The kinds of the store's records from `from` on, by the engine's decoder.
fn kinds_from(d: &Disk, id: DocId, from: u64) -> Vec<RecordKind> {
    let g = gen_of(d, id);
    (from..g.count)
        .map(|i| kind_of(&d.store.native_record(id, g.gen, i).unwrap().unwrap()).0)
        .collect()
}

/// A doc with one change committed whole and a second committed without its S record (a torn
/// commit's store, as a process stopped between the two records leaves it): its text and record count.
fn torn(d: &Disk) -> (DocId, String, u64) {
    let (id, mut doc) = new_doc(d);
    doc.edit_as(2, &text(0, 0, "one ")).unwrap();
    commit_pending(&d.store, id, &mut doc);
    drop_next_s_record();
    doc.edit_as(3, &text(4, 4, "two")).unwrap();
    commit_pending(&d.store, id, &mut doc);
    d.store.flush().unwrap();
    let t = doc.text("t").unwrap();
    drop(doc);
    (id, t, gen_of(d, id).count)
}

fn ok(row: &str, arm: Arm) {
    println!("MODE-ROW row={row} arm={arm:?} ok");
}

/// Every doc a store holds runs in the single-writer mode: made, loaded and reloaded; a doc a
/// relay builds in memory doesn't (the control).
#[test]
fn stored_docs_run_in_the_single_writer_mode() {
    for arm in ARMS {
        let t = TmpDir::new("mode-on");
        let d = Disk::new(&t, arm);
        let (id, mut doc) = new_doc(&d);
        assert!(doc.single_writer(), "row: a new stored doc ({arm:?})");
        doc.edit_as(2, &text(0, 0, "a")).unwrap();
        commit_pending(&d.store, id, &mut doc);
        drop(doc);
        let back = open(&d, id).unwrap();
        assert!(back.single_writer(), "row: a loaded doc ({arm:?})");
        assert!(
            back.reload().unwrap().single_writer(),
            "row: a reloaded doc ({arm:?})"
        );
        ok("stored_docs_run_in_the_single_writer_mode", arm);
    }
}

/// Each change's commit writes its record and its S record in the one transaction, so the store
/// holds S at the head after every commit; a power loss keeps whole commits only, so the reload
/// finds no torn commit to lift. `MPC_ADAPTER_PLANT=commit-s-record-dropped` fails at the count.
#[test]
fn every_commit_writes_its_s_record_with_it() {
    under_adapter(AdapterPlant::CommitSRecordDropped, || {
        for arm in ARMS {
            let t = TmpDir::new("commit-s");
            let d = Disk::new(&t, arm);
            let (id, mut doc) = new_doc(&d);
            d.store.flush().unwrap();
            for i in 0..15u64 {
                let before = gen_of(&d, id).count;
                let at = doc.text("t").unwrap().len();
                doc.edit_as(2 + i % 3, &text(at, at, "x")).unwrap();
                commit_pending(&d.store, id, &mut doc);
                assert_eq!(
                    gen_of(&d, id).count,
                    before + 2,
                    "row: the commit wrote the change and its S record ({arm:?}, commit {i})"
                );
                assert_eq!(
                    kinds_from(&d, id, before),
                    vec![RecordKind::StampedLog, RecordKind::Stable],
                    "row: the change's record, then its S record ({arm:?}, commit {i})"
                );
                assert_eq!(
                    doc.stable_for_tests(),
                    doc.head_for_tests(),
                    "row: S at the head after the commit ({arm:?}, commit {i})"
                );
            }
            drop(doc);
            let lifted = lifts();
            let d = d.after_power_loss();
            let back = open(&d, id).unwrap();
            assert_eq!(
                lifts() - lifted,
                0,
                "row: no torn commit after a power loss ({arm:?})"
            );
            assert_eq!(
                back.stable_for_tests(),
                back.head_for_tests(),
                "row: S at the head"
            );
            ok("every_commit_writes_its_s_record_with_it", arm);
        }
    });
}

/// A purge's S record follows its own record, rewrites and markers: last among the records it
/// leaves for the commit. `MPC_ADAPTER_PLANT=purge-s-before-marker` (kept before the markers, where
/// the marker is then written over it) fails at its count.
#[test]
fn a_purge_keeps_its_s_record_after_its_markers() {
    under_adapter(AdapterPlant::PurgeSBeforeMarker, || {
        for arm in ARMS {
            let t = TmpDir::new("purge-s");
            let d = Disk::new(&t, arm);
            let (id, mut doc) = new_doc(&d);
            doc.edit_as(2, &text(0, 0, "keep drop keep")).unwrap();
            commit_pending(&d.store, id, &mut doc);
            doc.edit_as(2, &text(5, 10, "")).unwrap();
            commit_pending(&d.store, id, &mut doc);
            assert!(doc.erase_deleted(2).unwrap(), "control: something to purge");
            let kinds: Vec<RecordKind> =
                doc.pending_records().iter().map(|r| kind_of(r).0).collect();
            assert!(
                kinds.len() >= 2,
                "control: the purge left its records ({kinds:?})"
            );
            assert_eq!(
                kinds.iter().filter(|k| **k == RecordKind::Stable).count(),
                1,
                "row: one S record for the purge ({arm:?}: {kinds:?})"
            );
            assert_eq!(
                kinds.last(),
                Some(&RecordKind::Stable),
                "row: the purge's S record is last, after its markers ({arm:?}: {kinds:?})"
            );
            ok("a_purge_keeps_its_s_record_after_its_markers", arm);
        }
    });
}

/// The cut of a doc a store holds takes no S step of its own: S is at the head before it, the
/// cut succeeds, and the reopened doc has nothing to lift. `MPC_ADAPTER_PLANT=cut-sets-stable`
/// (the old step 1, refused in the mode) fails at the cut.
#[test]
fn a_cut_of_a_single_writer_doc_takes_no_s_step() {
    for arm in ARMS {
        let t = TmpDir::new("cut-no-s");
        let d = Disk::new(&t, arm);
        let (id, mut doc) = new_doc(&d);
        for (c, w) in [(2, "one "), (3, "two "), (4, "three")] {
            let at = doc.text("t").unwrap().len();
            doc.edit_as(c, &text(at, at, w)).unwrap();
            commit_pending(&d.store, id, &mut doc);
        }
        assert_eq!(
            doc.stable_for_tests(),
            doc.head_for_tests(),
            "row: S at the head before the cut ({arm:?})"
        );
        // the plant (the old S step, refused in the mode) on this cut alone: the doc is
        // made by a cut too
        let gen = match under_adapter(AdapterPlant::CutSetsStable, || doc.cut()) {
            Ok(g) => g,
            Err(e) => panic!("row: the cut of a single-writer doc ({arm:?}): {e:?}"),
        };
        assert!(
            doc.pending_records().is_empty(),
            "row: the cut left nothing pending"
        );
        assert_eq!(
            gen_of(&d, id),
            gen,
            "row: the store holds the cut's generation"
        );
        let t0 = doc.text("t").unwrap();
        drop(doc);
        let lifted = lifts();
        let back = open(&d, id).unwrap();
        assert_eq!(
            lifts() - lifted,
            0,
            "row: nothing to lift after the cut ({arm:?})"
        );
        assert_eq!(back.text("t").unwrap(), t0, "row: the text");
        ok("a_cut_of_a_single_writer_doc_takes_no_s_step", arm);
    }
}

/// A doc whose S is behind its head (a torn commit) is never cut silently: the engine refuses
/// the cut typed and the store keeps its generation.
#[test]
fn a_cut_with_s_behind_the_head_is_refused_typed() {
    for arm in ARMS {
        let t = TmpDir::new("cut-behind");
        let d = Disk::new(&t, arm);
        let (id, mut doc) = new_doc(&d);
        doc.edit_as(2, &text(0, 0, "a")).unwrap();
        commit_pending(&d.store, id, &mut doc);
        drop_next_s_record();
        doc.edit_as(2, &text(1, 1, "b")).unwrap();
        commit_pending(&d.store, id, &mut doc);
        let before = gen_of(&d, id);
        let refused = doc.cut().expect_err("row: the cut is refused");
        let said = format!("{refused:?}");
        println!("MODE-ROW row=a_cut_with_s_behind_the_head_is_refused_typed arm={arm:?} refused: {said}");
        assert!(
            ["MPCE-E1013", "MPCE-E580", "MPCE-E1018", "MPCE-E563"]
                .iter()
                .any(|c| said.contains(c)),
            "row: refused typed: S behind the head, or the store lacking a record the doc wrote \
             ({arm:?}): {said}"
        );
        assert_eq!(
            gen_of(&d, id),
            before,
            "row: the store keeps its generation"
        );
        ok("a_cut_with_s_behind_the_head_is_refused_typed", arm);
    }
}

/// A relay to a doc a store holds is refused, nothing changed: the host's session verbs are its
/// only writers. The kit refuses it before the engine (`MPC-E166`: a native doc keeps one
/// replica); with the replica side built (feature `native-replicas`) the relay reaches the
/// engine, whose mode refuses it (`MPCE-E1008`).
#[test]
fn a_relay_to_a_single_writer_doc_is_refused() {
    for arm in ARMS {
        let t = TmpDir::new("relay-refused");
        let d = Disk::new(&t, arm);
        let (id, mut doc) = new_doc(&d);
        doc.edit_as(2, &text(0, 0, "host")).unwrap();
        commit_pending(&d.store, id, &mut doc);
        let mut other = NativeDoc::new_detached(&S, [3; 32], secret()).unwrap().0;
        let update = other
            .edit_as(5, &text(0, 0, "peer"))
            .unwrap()
            .edited
            .update
            .expect("an update");
        let said = format!(
            "{:?}",
            doc.apply_trusted(&update).expect_err("row: refused")
        );
        let refusal = "NativeOneReplica";
        assert!(
            said.contains(refusal),
            "row: refused, {refusal} ({arm:?}): {said}"
        );
        assert_eq!(doc.text("t").unwrap(), "host", "row: nothing changed");
        assert!(doc.pending_records().is_empty(), "row: nothing to write");
        ok("a_relay_to_a_single_writer_doc_is_refused", arm);
    }
}

/// A doc a store holds keeps one copy, the host's: its sync vectors are refused typed
/// (`MPC-E166`), and the deprecated infallible one gives no vector a peer could take as what the
/// doc has (the engine's wire tag alone, which every receiver refuses), and it never fails. A doc
/// built in memory for a relay (feature `native-replicas`) still gives its vector (the control).
#[test]
fn a_single_writer_docs_sync_vectors_are_refused() {
    use crate::doc::{Doc, DocError, EngineChoice};
    for arm in ARMS {
        let t = TmpDir::new("vectors");
        let d = Disk::new(&t, arm);
        let (id, mut doc) = new_doc(&d);
        doc.edit_as(2, &text(0, 0, "a")).unwrap();
        commit_pending(&d.store, id, &mut doc);
        drop(doc);
        let choice = EngineChoice::Native {
            digest_key: KEY,
            store_secret: secret(),
        };
        let held = Doc::from_native_store(S, choice.clone(), d.store.clone(), id).unwrap();
        assert!(
            matches!(held.try_state_vector(), Err(DocError::NativeOneReplica)),
            "row: try_state_vector refused, MPC-E166 ({arm:?})"
        );
        assert!(
            matches!(held.state_vector_parts(), Err(DocError::NativeOneReplica)),
            "row: state_vector_parts refused, MPC-E166 ({arm:?})"
        );
        #[allow(deprecated)]
        let v = held.state_vector();
        assert_eq!(
            v,
            kessel_crdt::codec::format::WIRE_MAGIC.to_vec(),
            "row: the deprecated vector is the wire tag alone ({arm:?})"
        );
        let peer = NativeDoc::new_detached(&S, KEY, secret()).unwrap().0;
        assert!(
            peer.encode_diff(&v).is_err(),
            "row: a native receiver refuses it as a vector"
        );
        ok("a_single_writer_docs_sync_vectors_are_refused", arm);
    }
}

/// The open of a doc whose last commit lost its S record lifts S to the head and writes the S
/// record it took before it returns; a second open has nothing to lift and reads the same text.
/// `MPC_ADAPTER_PLANT=open-stable-not-written` fails at the store's count.
#[test]
fn an_open_that_lifts_s_writes_it_before_returning() {
    under_adapter(AdapterPlant::OpenStableNotWritten, || {
        for arm in ARMS {
            let t = TmpDir::new("lift");
            let d = Disk::new(&t, arm);
            let (id, t0, c0) = torn(&d);
            let lifted = lifts();
            let first = open(&d, id).unwrap();
            assert_eq!(lifts() - lifted, 1, "row: the open lifted S ({arm:?})");
            assert_eq!(
                gen_of(&d, id).count,
                c0 + 1,
                "row: the store holds the lifted S record ({arm:?})"
            );
            assert_eq!(
                kinds_from(&d, id, c0),
                vec![RecordKind::Stable],
                "row: the S record is the store's next record"
            );
            assert_eq!(
                first.stable_for_tests(),
                first.head_for_tests(),
                "row: S at the head"
            );
            assert!(
                first.pending_records().is_empty(),
                "row: nothing pending after the open"
            );
            drop(first);
            let again = lifts();
            let second = open(&d, id).unwrap();
            assert_eq!(
                lifts() - again,
                0,
                "row: the second open has nothing to lift"
            );
            assert_eq!(gen_of(&d, id).count, c0 + 1, "row: and writes nothing");
            assert_eq!(second.text("t").unwrap(), t0, "row: the same text");
            ok("an_open_that_lifts_s_writes_it_before_returning", arm);
        }
    });
}

/// A stop between the lift and its write (the kill point) leaves the store as it was; the next
/// open lifts again, once, and the doc takes edits after it.
#[test]
fn a_stop_between_the_lift_and_its_write_lifts_again() {
    for arm in ARMS {
        let t = TmpDir::new("lift-stop");
        let d = Disk::new(&t, arm);
        let (id, t0, c0) = torn(&d);
        before_lift_write(|| true);
        assert!(
            open(&d, id).is_err(),
            "row: the kill point stops the open ({arm:?})"
        );
        assert_eq!(gen_of(&d, id).count, c0, "row: nothing written at the stop");
        let lifted = lifts();
        let mut back = open(&d, id).unwrap();
        assert_eq!(
            lifts() - lifted,
            1,
            "row: the next open lifts again ({arm:?})"
        );
        assert_eq!(
            gen_of(&d, id).count,
            c0 + 1,
            "row: one S record, written once"
        );
        assert_eq!(back.text("t").unwrap(), t0, "row: no loss");
        back.edit_as(2, &text(0, 0, ">")).unwrap();
        commit_pending(&d.store, id, &mut back);
        assert_eq!(
            kinds_from(&d, id, c0),
            vec![
                RecordKind::Stable,
                RecordKind::StampedLog,
                RecordKind::Stable
            ],
            "row: the next edit and its S record follow the lifted one"
        );
        ok("a_stop_between_the_lift_and_its_write_lifts_again", arm);
    }
}

/// Grouped, the open's S record is durable with its group: a power loss before the group's end
/// loses it with every later commit of the group, and the next open lifts again; after a flush
/// nothing is left to lift. Immediate: durable at the open.
#[test]
fn under_grouped_saves_a_lost_lift_is_lifted_again() {
    for arm in ARMS {
        for flushed in [false, true] {
            let t = TmpDir::new("lift-grouped");
            let d = Disk::new(&t, arm);
            let (id, t0, _) = torn(&d);
            let mut first = open(&d, id).unwrap();
            for w in ["a", "b", "c"] {
                first.edit_as(2, &text(0, 0, w)).unwrap();
                commit_pending(&d.store, id, &mut first);
            }
            let t3 = first.text("t").unwrap();
            drop(first);
            if flushed {
                d.store.flush().unwrap();
            }
            let d = d.after_power_loss();
            let lifted = lifts();
            let back = open(&d, id).unwrap();
            let again = lifts() - lifted;
            match (arm, flushed) {
                (Arm::Grouped, false) => {
                    assert_eq!(again, 1, "row: the lost lift is lifted again");
                    assert_eq!(
                        back.text("t").unwrap(),
                        t0,
                        "row: the group's edits went with it"
                    );
                }
                _ => {
                    assert_eq!(
                        again, 0,
                        "row: nothing to lift ({arm:?}, flushed {flushed})"
                    );
                    assert_eq!(back.text("t").unwrap(), t3, "row: every edit kept");
                }
            }
            assert_eq!(
                back.stable_for_tests(),
                back.head_for_tests(),
                "row: S at the head"
            );
            println!("MODE-ROW row=under_grouped_saves_a_lost_lift_is_lifted_again arm={arm:?} flushed={flushed} ok");
        }
    }
}

/// An open whose store moved between its load and the S record's write (another writer's
/// record) writes nothing and fails; the store holds only the other write.
/// `MPC_ADAPTER_PLANT=lift-ignores-moved-gen` (the lift's commit doesn't check the generation)
/// fails at "only the other write is stored": the lift's record is written on the moved store.
/// The open is still refused then, by the doc's own check of what a commit wrote
/// (`NativeDoc::committed`: one record past the generation it loaded is not what the store
/// reports), so the refusal alone doesn't tell the plant apart; what the lift's check keeps
/// is the store's, and that is the row's assert.
#[test]
fn an_open_whose_store_moved_writes_nothing() {
    under_adapter(AdapterPlant::LiftIgnoresMovedGen, || {
        for arm in ARMS {
            let t = TmpDir::new("lift-moved");
            let d = Disk::new(&t, arm);
            let (id, _, c0) = torn(&d);
            let g = gen_of(&d, id);
            let last = d
                .store
                .native_record(id, g.gen, g.count - 1)
                .unwrap()
                .unwrap();
            let (store, gens) = (d.store.clone(), crate::engine::native_gens_key(&KEY));
            before_lift_write(move || {
                store
                    .append_native_records(&gens, id, &[last.as_slice()])
                    .unwrap();
                false
            });
            assert!(open(&d, id).is_err(), "row: the open is refused ({arm:?})");
            assert_eq!(
                gen_of(&d, id).count,
                c0 + 1,
                "row: only the other write is stored"
            );
            ok("an_open_whose_store_moved_writes_nothing", arm);
        }
    });
}

// ---------- the power lost right after a close's commit ----------

/// A Yrs doc's metadata.
fn ymeta(path: &str) -> DocMeta {
    DocMeta {
        key: DocKey {
            space: "ws-1".into(),
            path: path.into(),
        },
        pack: "test".into(),
        engine: "yrs-0.28".into(),
        engine_format: 2,
        codec: vec![1, 0],
        created_ms: 1_000,
        synced_hash: None,
        synced_seq: 0,
        declined: None,
    }
}

const YS: crate::schema::Schema = crate::schema::Schema {
    name: "test",
    roots: &[("source", crate::schema::Kind::Text)],
};

fn yrs_text(s: &DocStore, id: DocId) -> String {
    crate::Doc::from_store(YS, &s.load(id).unwrap())
        .unwrap()
        .text("source")
        .unwrap()
}

/// `n` lines of `tag` appended to Yrs doc `id`, one change each.
fn yrs_append(s: &DocStore, id: DocId, tag: &str, n: usize) {
    let mut d = crate::Doc::from_store(YS, &s.load(id).unwrap()).unwrap();
    for i in 0..n {
        let at = d.text("source").unwrap().len();
        let line = format!("{tag} {i} {}\n", "y".repeat(500));
        let u = d
            .edit_as(
                7,
                &[crate::doc::Edit::Text {
                    root: "source".into(),
                    hunks: vec![crate::text::diff::Hunk {
                        start: at,
                        end: at,
                        insert: line,
                    }],
                }],
            )
            .unwrap()
            .unwrap();
        s.append(
            id,
            &[LogEntry::yrs("w".into(), 7, 5, "cli".into(), u, None)],
        )
        .unwrap();
    }
}

fn new_yrs(s: &DocStore, path: &str) -> DocId {
    let id = s.create(&ymeta(path)).unwrap();
    s.set_client(id, 7, "w").unwrap();
    id
}

/// Native doc `id` (keys `n`) loaded from the store.
fn native_open(s: &Arc<DocStore>, id: DocId, n: u8) -> NativeDoc {
    let (key, secret) = super::native_tests::keys(n);
    NativeDoc::from_store(&S, key, secret, s.clone(), id).unwrap()
}

fn native_text(s: &Arc<DocStore>, id: DocId, n: u8) -> String {
    native_open(s, id, n).text("t").unwrap()
}

/// `count` lines of `tag` appended to native doc `id` (keys `n`), each change committed.
fn native_append(s: &Arc<DocStore>, id: DocId, n: u8, tag: &str, count: usize) {
    let mut d = native_open(s, id, n);
    for i in 0..count {
        let at = d.text("t").unwrap().len();
        d.edit_as(
            2 + i as u64 % 3,
            &text(at, at, &format!("{tag} {i} native line\n")),
        )
        .unwrap();
        commit_pending(s, id, &mut d);
    }
}

fn new_native(s: &Arc<DocStore>, path: &str, n: u8) -> DocId {
    let id = s.create(&native_meta(path)).unwrap();
    let (key, secret) = super::native_tests::keys(n);
    drop(NativeDoc::new_stored(&S, key, secret, s.clone(), id).unwrap());
    id
}

/// Close the store (its last handle) and return the disk's image right after the close's
/// commit, before the store library's own drop: what losing the power at that point leaves.
fn close_capturing(s: Arc<DocStore>, layer: &PowerLoss) -> Vec<u8> {
    let out = std::rc::Rc::new(std::cell::RefCell::new(None));
    let (l, o) = (layer.clone(), out.clone());
    super::AFTER_CLOSE_COMMIT.with(|h| {
        h.set(Some(Box::new(move || {
            *o.borrow_mut() = Some(l.lose_power(0, true));
        })))
    });
    assert_eq!(Arc::strong_count(&s), 1, "control: the store's last handle");
    drop(s);
    super::AFTER_CLOSE_COMMIT.with(|h| h.set(None));
    let img = out.borrow_mut().take();
    img.expect("control: the close committed and the image was taken right after it")
}

/// The saved allocator state's region values in a store image, as (offset, length): redb 2.6.4
/// `tree_store/page_store/buddy_allocator.rs` `to_vec` (max order u8, three zero bytes, the
/// region's page count u32, then the max order + 1 free ends and as many allocated ends, u32
/// each: offsets from the value's start, strictly increasing, the first just past them). A
/// region of 2^20 pages (redb's default) has max order 20.
fn allocator_values(img: &[u8]) -> Vec<(usize, usize)> {
    const M: usize = 20;
    let head = 8 + (M + 1) * 2 * 4;
    let u32at = |o: usize| u32::from_le_bytes(img[o..o + 4].try_into().unwrap()) as usize;
    let mut out = Vec::new();
    let mut i = 0;
    while i + head <= img.len() {
        if img[i] == M as u8 && img[i + 1..i + 4] == [0, 0, 0] {
            let ends: Vec<usize> = (0..2 * (M + 1)).map(|k| u32at(i + 8 + 4 * k)).collect();
            let len = ends[2 * M + 1];
            if ends[0] > head && ends.windows(2).all(|w| w[0] < w[1]) && i + len <= img.len() {
                out.push((i, len));
                i += len;
                continue;
            }
        }
        i += 1;
    }
    // the region's own header holds a copy in the same format (redb 2.6.4 `region.rs`,
    // `RegionHeader`: the file format 2 region allocator), from the file's header page to
    // the region's data: not the saved state
    let page = u32at(12);
    let header_end = page * (1 + u32at(16));
    println!("CLOSE-POWER-LOSS allocator values at {out:?}; region header below {header_end}");
    out.retain(|&(o, _)| o >= header_end);
    out
}

/// The plant `stale-allocator-state` (`MPC_STORE_PLANT`): the second close's image with its
/// saved allocator state replaced by the first close's (each region value's bitmaps; its page
/// count kept), so the state the next open loads marks free the pages the second open wrote.
fn plant_stale_state(img1: &[u8], img2: &[u8]) -> Vec<u8> {
    let v1 = allocator_values(img1);
    assert_eq!(
        v1.len(),
        1,
        "plant control: one saved allocator state in the first close's image"
    );
    let (o1, n1) = v1[0];
    let v2 = allocator_values(img2);
    assert!(
        !v2.is_empty(),
        "plant control: a saved allocator state in the second close's image"
    );
    let mut out = img2.to_vec();
    for &(o2, n2) in &v2 {
        assert_eq!(n1, n2, "plant control: region values of one length");
        let differ = (8..n1).filter(|&k| img1[o1 + k] != img2[o2 + k]).count();
        println!("CLOSE-POWER-LOSS plant: region value at {o2} ({n2} B) replaced; {differ} bitmap bytes differ");
        let pages = out[o2 + 4..o2 + 8].to_vec();
        out[o2..o2 + n2].copy_from_slice(&img1[o1..o1 + n1]);
        out[o2 + 4..o2 + 8].copy_from_slice(&pages);
    }
    out
}

/// The power lost right after a close's commit (the store library's own drop never ran): the close
/// commit saved the allocator state (`DocStore`'s `Drop`, quick repair), so the next open loads
/// it instead of rebuilding it. The image taken at that point reopens with every doc as
/// written and the writer incarnation kept (as after a clean close); then edits to every doc and
/// a new doc of each engine, a clean close and a reopen read back exactly what was written: a
/// saved state that marked live pages free would hand them out again and lose a doc's rows.
/// A Yrs doc and a native doc, under both commit settings. Plant `MPC_STORE_PLANT=
/// stale-allocator-state` (`plant_stale_state`): the first close's saved state in the second
/// close's image. It fails at the reopen, inside redb 2.6.4, in both builds:
/// - debug: `buddy_allocator.rs:535:9: Attempted to free page 268, order 0, which is not
///   allocated`, in the reopen's own commit (`DocStore::open_db`'s `w.commit()`);
/// - release: `types.rs:476:35: called Result::unwrap() on an Err value: Utf8Error
///   { valid_up_to: 0, error_len: Some(1) }`, reading the meta table that commit overwrote
///   (`DocStore::finish_pending_rewrite`).
///
/// redb does not detect a stale saved allocator state whose transaction id matches, so the
/// close commit saves the state itself. The plant fails at the reopen.
#[test]
fn a_power_loss_right_after_the_close_commit_keeps_every_doc() {
    let plant = std::env::var("MPC_STORE_PLANT").as_deref() == Ok("stale-allocator-state");
    for arm in ARMS {
        let t = TmpDir::new("close-power-loss");
        let path = t.db();
        let layer = PowerLoss::default();
        let open = |l: &PowerLoss| {
            Arc::new(
                DocStore::open_on_backend_for_tests(l.clone(), path.clone(), settings(arm))
                    .unwrap(),
            )
        };
        // the first open: a Yrs doc and a native doc
        let s = open(&layer);
        let epoch = s.incarnation().unwrap().epoch;
        let y = new_yrs(&s, "y.md");
        yrs_append(&s, y, "one", 64);
        let n = new_native(&s, "n.txt", 1);
        native_append(&s, n, 1, "one", 40);
        let img1 = close_capturing(s, &layer);
        // the second open: more in both, on pages the first close's state shows free
        let s = open(&layer);
        yrs_append(&s, y, "two", 64);
        native_append(&s, n, 1, "two", 40);
        let (yt, nt) = (yrs_text(&s, y), native_text(&s, n, 1));
        let img2 = close_capturing(s, &layer);
        println!(
            "CLOSE-POWER-LOSS arm={arm:?} images: first close {} B, second close {} B",
            img1.len(),
            img2.len()
        );
        let img = if plant {
            plant_stale_state(&img1, &img2)
        } else {
            img2
        };
        // the power lost: reopen on that image alone
        let layer = PowerLoss::from_image(img);
        let s = open(&layer);
        let inc = s.incarnation().unwrap();
        assert_eq!(
            (inc.rotation, inc.epoch),
            (super::incarnation::Rotation::Kept, epoch),
            "row: the writer incarnation is kept, as after a clean close ({arm:?})"
        );
        assert_eq!(yrs_text(&s, y), yt, "row: the Yrs doc reads back ({arm:?})");
        assert_eq!(
            native_text(&s, n, 1),
            nt,
            "row: the native doc reads back ({arm:?})"
        );
        // writes after the power loss: edits to every doc and a new doc of each engine
        yrs_append(&s, y, "three", 64);
        native_append(&s, n, 1, "three", 40);
        let y2 = new_yrs(&s, "y2.md");
        yrs_append(&s, y2, "new", 32);
        let n2 = new_native(&s, "n2.txt", 2);
        native_append(&s, n2, 2, "new", 20);
        let want = [
            yrs_text(&s, y),
            native_text(&s, n, 1),
            yrs_text(&s, y2),
            native_text(&s, n2, 2),
        ];
        drop(s);
        let layer = PowerLoss::from_image(layer.lose_power(0, true));
        let s = open(&layer);
        let got = [
            yrs_text(&s, y),
            native_text(&s, n, 1),
            yrs_text(&s, y2),
            native_text(&s, n2, 2),
        ];
        for (k, name) in ["Yrs doc", "native doc", "new Yrs doc", "new native doc"]
            .iter()
            .enumerate()
        {
            assert_eq!(
                got[k], want[k],
                "row: the {name}'s content after the writes, a close and a reopen ({arm:?})"
            );
        }
        println!(
            "CLOSE-POWER-LOSS arm={arm:?} ok: texts {:?} B after the writes",
            want.iter().map(String::len).collect::<Vec<_>>()
        );
        ok(
            "a_power_loss_right_after_the_close_commit_keeps_every_doc",
            arm,
        );
    }
}
