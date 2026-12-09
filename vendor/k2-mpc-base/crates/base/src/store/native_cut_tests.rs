//! Rows of a native doc's cut (`native_cut.rs` and the adapter's `cut.rs`, feature `native`):
//! the kit's cut writes one new generation and drops the old one in one transaction, its S
//! record the engine's cut's; a stop before the commit leaves the old generation; a cut waits
//! for pending changes (`MPC-E524`) and for the doc's other live instances (`MPC-E525`); every
//! stored doc starts cut; a store after a cut opens from its checkpoint and the records after
//! it, under its writer's config; a cut keeps what the session's undo reads; and the cadence:
//! the document budget held at a runner's shape, the threshold, the hard trigger, a large uncut
//! store cut at idle (never on an edit's path), the cut on a clean unload. Then the first cut's
//! sizing at 100k changes (not of record, run by name).
//!
//! Plants, each caught by its row at a `row:` assert: `MPC_NATIVE_PLANT` `cut-keeps-old-rows`,
//! `cut-split-after-new-records`, `cut-drops-kit-rows`, `trim-drops-newest`, `cut-drops-writer`,
//! `cut-open-check-skipped`; `MPC_ADAPTER_PLANT` (the adapter's) `cut-drops-s-record`,
//! `cut-ignores-pending`, `new-store-uncut`, `cadence-off`, `threshold-without-floor`,
//! `hard-trigger-off`, `live-cut-of-uncut-store`, `no-cut-on-unload`, `read-per-record`,
//! `cut-skips-s-owner-check`.
//!
//! The rope-leaf row (a cut keeps the engine's text leaves bounded) waits for the engine's
//! `Meter::text_leaves`, which the native engine (kessel-crdt 0.0.1) doesn't have.

use super::native::{read_txns, under, NativePlant};
use super::native_cut::{CutStep, CUT_INTERRUPT, CUT_RETAIN};
use super::native_doc_tests::{rb_rows_at, rb_same};
use super::native_tests::{
    commit_pending, entry_positions, gk, keys, kind_of, native_meta, secret, stored, stored_with,
    text, TmpDir, KEY, S,
};
use super::*;
use crate::doc::DocError;
use crate::engine::adapter_plant::{load_sample, under as under_adapter, AdapterPlant};
use crate::engine::{
    cut_every, CutError, EngineDoc, NativeDoc, StoredRecords, WriterConfig, WRITEBACK_SAMPLE_SOAK,
};
use crate::errors::Refusal as _;
use crate::session::{CutCadence, CutDue};
use kessel_crdt::codec::format::RecordKind;
use std::sync::Arc;

/// Three edits by three clients, committed with their log rows.
fn three_edits(t: &TmpDir) -> (Arc<DocStore>, DocId, NativeDoc) {
    three_edits_with(t, 0)
}

/// [`three_edits`], the doc under `keys(n)`.
fn three_edits_with(t: &TmpDir, n: u8) -> (Arc<DocStore>, DocId, NativeDoc) {
    let (s, id, mut d) = stored_with(t, n);
    for (c, at, w) in [(2, 0, "one "), (3, 4, "two "), (4, 8, "three")] {
        d.edit_as(c, &text(at, at, w)).unwrap();
    }
    commit_pending(&s, id, &mut d);
    (s, id, d)
}

/// The records' kinds of doc `id`'s generation `gen`, in index order.
fn kinds(s: &DocStore, id: DocId, gen: u64) -> Vec<(RecordKind, Option<u64>)> {
    s.native_rows(id, gen)
        .unwrap()
        .iter()
        .map(|(_, b)| kind_of(b))
        .collect()
}

/// The store nonce a header record holds, by the engine's decoder.
fn nonce_of(bytes: &[u8]) -> [u8; 16] {
    use kessel_crdt::codec::Door as _;
    let rs = kessel_crdt::codec::Codec::decode_records(
        kessel_crdt::codec::Untrusted(bytes),
        &kessel_crdt::DEFAULT_LIMITS,
    )
    .expect("a header decodes");
    match rs.as_slice() {
        [r] => match &r.body {
            kessel_crdt::codec::RecordBody::Header(h) => h.nonce,
            _ => panic!("not a header record"),
        },
        _ => panic!("not one record"),
    }
}

/// Doc `id`'s current generation.
fn gen_of(s: &DocStore, id: DocId) -> NativeGen {
    s.native_gen(&gk(), id).unwrap().expect("an engine store")
}

/// The cut queue's job for a doc found due while editing goes on: a cut when it is due at its
/// cadence or forced; a large uncut store waits for the host to be idle (`CutDue::LargeUncut`),
/// so it isn't cut here. No cut runs on an edit's path: the session's check queues the
/// doc.
fn cut_if_due(d: &mut NativeDoc) -> Option<NativeGen> {
    match d.due_for_cut()? {
        CutDue::LargeUncut => None,
        _ => Some(d.cut().unwrap()),
    }
}

/// How many change rows doc `id` holds.
fn change_rows_of(s: &DocStore, id: DocId) -> usize {
    let mut n = 0;
    s.scan_changes(id, |_| {
        n += 1;
        true
    })
    .unwrap();
    n
}

/// A stored doc whose records are written under a document budget of `budget` content bytes.
fn budgeted(t: &TmpDir, budget: usize) -> (Arc<DocStore>, DocId, NativeDoc) {
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let id = s.create(&native_meta("a.txt")).unwrap();
    let limits = kessel_crdt::codec::Limits::default().with_live_doc_bytes(budget);
    let d =
        NativeDoc::new_stored_limited_for_tests(&S, KEY, secret(), s.clone(), id, limits).unwrap();
    (s, id, d)
}

/// The kit's cut writes the next generation and drops the old one: its base is the cut's
/// position (the doc's changes), record 0 the doc's header (its own nonce) and record 1 the
/// checkpoint; every row of the old generation is gone; the doc reads the new generation with
/// nothing pending, and an edit after the cut joins it. Across the cut and a reload the doc's
/// changes are kept, a position above the cut names the same change, and one at or below it is
/// folded into the checkpoint (the engine refuses it).
/// `MPC_NATIVE_PLANT=cut-keeps-old-rows` fails at the old generation's rows.
#[test]
fn cut_switches_to_one_new_generation() {
    under(NativePlant::CutKeepsOldRows, || {
        let t = TmpDir::new("cut-switch");
        let (s, id, mut d) = three_edits(&t);
        let before = gen_of(&s, id);
        let header = s.native_record(id, before.gen, 0).unwrap().unwrap();
        let n = d.changes();
        assert_eq!(n, 3, "control: three changes");
        let gen = d.cut().unwrap();
        assert_eq!(gen.gen, before.gen + 1, "row: the next generation");
        assert_eq!(gen_of(&s, id), gen, "row: the store holds it");
        assert_eq!(gen.base, n, "row: its base is the cut's position");
        assert!(
            s.native_rows(id, before.gen).unwrap().is_empty(),
            "row: the old generation's rows are gone"
        );
        let rows = s.native_rows(id, gen.gen).unwrap();
        assert_eq!(rows.len() as u64, gen.count, "row: one row per record");
        assert_eq!(
            nonce_of(&rows[0].1),
            nonce_of(&header),
            "row: record 0 is the doc's header, its own nonce"
        );
        assert_eq!(
            kind_of(&rows[1].1).0,
            RecordKind::Checkpoint,
            "row: record 1 is the checkpoint"
        );
        assert!(
            d.pending_records().is_empty(),
            "row: nothing pending after the cut"
        );
        assert_eq!(d.changes_since_cut(), 0, "row: no change since the cut");
        let r = d.edit_as(2, &text(0, 0, ">"));
        assert!(r.is_ok(), "row: an edit after the cut lands: {:?}", r.err());
        commit_pending(&s, id, &mut d);
        let after = gen_of(&s, id);
        assert_eq!(
            (after.gen, after.count),
            (gen.gen, gen.count + 2),
            "row: its record and its S record join the new generation"
        );
        let above = *entry_positions(&s, id).last().unwrap();
        assert_eq!(above, n + 1, "control: the edit's position");
        let ids = d.change_ids_at(above).unwrap();
        let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        assert_eq!(
            back.text("t").unwrap(),
            d.text("t").unwrap(),
            "row: the reload's text"
        );
        assert_eq!(back.changes(), n + 1, "row: the doc's changes are kept");
        assert_eq!(
            back.change_ids_at(above).unwrap(),
            ids,
            "row: a position above the cut names the same change"
        );
        let r = back.change_ids_at(1);
        assert!(
            matches!(
                &r,
                Err(DocError::Engine {
                    code: "MPCE-E262",
                    ..
                })
            ),
            "row: a position at or below the cut is folded into the checkpoint: {r:?}"
        );
    });
}

/// The cut keeps its S record as the engine's cut keeps it: S at the head, the new generation
/// holds the header, the checkpoint, then the S record, and the next change names it (its own S
/// record after it, the single-writer mode's); a reload restores S from them.
/// `MPC_ADAPTER_PLANT=cut-drops-s-record` fails at the generation's kinds.
#[test]
fn cut_keeps_its_s_record() {
    under_adapter(AdapterPlant::CutDropsSRecord, || {
        let t = TmpDir::new("cut-s");
        let (s, id, mut d) = three_edits(&t);
        let gen = d.cut().unwrap();
        assert_eq!(
            d.stable_for_tests(),
            d.head_for_tests(),
            "row: S at the head after the cut"
        );
        assert_eq!(
            kinds(&s, id, gen.gen),
            vec![
                (RecordKind::Header, None),
                (RecordKind::Checkpoint, None),
                (RecordKind::Stable, None),
            ],
            "row: the cut keeps its S record after the checkpoint"
        );
        let r = d.edit_as(3, &text(0, 0, ">"));
        assert!(r.is_ok(), "row: the next edit is admitted: {:?}", r.err());
        commit_pending(&s, id, &mut d);
        let k = kinds(&s, id, gen.gen);
        assert_eq!(
            k[k.len() - 2..],
            [
                (RecordKind::StampedLog, Some(2)),
                (RecordKind::Stable, None)
            ],
            "row: the next change names the cut's S record, its own S record after it"
        );
        let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        assert_eq!(
            back.stable_for_tests(),
            d.stable_for_tests(),
            "row: a reload restores S"
        );
    });
}

/// A cut stopped at the end of any step of its write (its transaction dropped, as a stop there)
/// leaves the store as it was: the generation row and every old row byte for byte, no row of
/// the new generation. The doc goes back to its old generation (reopened from it), takes an edit,
/// and cuts again.
/// `MPC_NATIVE_PLANT=cut-split-after-new-records` (the new records committed on their own)
/// fails at the new generation's rows.
#[test]
fn cut_interrupted_leaves_the_old_generation() {
    under(NativePlant::CutSplitAfterNewRecords, || {
        for (k, step) in [CutStep::NewRecords, CutStep::OldRows, CutStep::Switch]
            .into_iter()
            .enumerate()
        {
            // a store per pass, each its doc's own keys
            let n = u8::try_from(k).unwrap();
            let (key, store_secret) = keys(n);
            let t = TmpDir::new(&format!("cut-stop-{k}"));
            let (s, id, mut d) = three_edits_with(&t, n);
            let gens = crate::engine::native_gens_key(&key);
            let gen_of = || s.native_gen(&gens, id).unwrap().expect("an engine store");
            let before = gen_of();
            let rows = s.native_rows(id, before.gen).unwrap();
            let log = entry_positions(&s, id);
            CUT_INTERRUPT.with(|c| c.set(Some(step)));
            let r = d.cut();
            CUT_INTERRUPT.with(|c| c.set(None));
            assert!(r.is_err(), "row: the cut stops at {step:?}");
            assert_eq!(
                gen_of(),
                before,
                "row: {step:?}: the generation row as before"
            );
            assert!(
                s.native_rows(id, before.gen + 1).unwrap().is_empty(),
                "row: {step:?}: no row of the new generation"
            );
            assert_eq!(
                s.native_rows(id, before.gen).unwrap(),
                rows,
                "row: {step:?}: the old generation's rows as before"
            );
            assert_eq!(entry_positions(&s, id), log, "row: {step:?}: the log rows");
            assert_eq!(
                d.reopens(),
                1,
                "row: {step:?}: the doc went back to its old generation"
            );
            let r = d.edit_as(2, &text(0, 0, ">"));
            assert!(r.is_ok(), "row: {step:?}: an edit lands: {:?}", r.err());
            commit_pending(&s, id, &mut d);
            let back = NativeDoc::from_store(&S, key, store_secret, s.clone(), id).unwrap();
            assert_eq!(
                back.text("t").unwrap(),
                ">one two three",
                "row: {step:?}: the store loads"
            );
            drop(back);
            let g = d.cut();
            assert!(
                g.is_ok(),
                "row: {step:?}: the cut runs again: {:?}",
                g.err()
            );
        }
    });
}

/// A cut waits for the doc's pending changes: with a change not yet committed it is refused,
/// `MPC-E524` `cut_pending_records` naming the doc and the change, with nothing changed (the
/// generation, the pending records, S); so is one with a purge pending. In the single-writer
/// mode no S record is ever pending alone (each is written with its change): after the purge's
/// commit nothing is pending, and the cut goes ahead.
/// `MPC_ADAPTER_PLANT=cut-ignores-pending` fails at the first refusal.
#[test]
fn cut_with_pending_changes_is_refused() {
    under_adapter(AdapterPlant::CutIgnoresPending, || {
        let t = TmpDir::new("cut-pending");
        let (s, id, mut d) = three_edits(&t);
        d.edit_as(2, &text(0, 0, ">")).unwrap();
        let before = gen_of(&s, id);
        let pending = d.pending_records();
        let stable = d.stable_for_tests();
        let r = d.cut();
        match &r {
            Err(CutError::Store(StoreError::CutPendingRecords { doc, changes }))
                if (*doc, *changes) == (id, 1) => {}
            other => panic!("row: a cut with a change pending is refused, MPC-E524: {other:?}"),
        }
        assert_eq!(
            r.unwrap_err().report().id(),
            "MPC-E524",
            "row: cut_pending_records"
        );
        assert_eq!(gen_of(&s, id), before, "row: nothing written");
        assert_eq!(
            d.pending_records(),
            pending,
            "row: the pending records as they were"
        );
        assert_eq!(d.stable_for_tests(), stable, "row: S as it was");
        commit_pending(&s, id, &mut d);
        // a purge pending
        d.purge(4, &[("t", 1..4)]).unwrap();
        let r = d.cut();
        assert!(
            matches!(
                &r,
                Err(CutError::Store(StoreError::CutPendingRecords { .. }))
            ),
            "row: a cut with a purge pending is refused: {r:?}"
        );
        // its commit, its S record with it: nothing pending alone
        super::native_purge_tests::commit_purge(&s, id, &mut d).unwrap();
        assert!(
            d.pending_records().is_empty(),
            "row: no S record pending alone after the purge's commit"
        );
        let r = d.cut();
        assert!(
            r.is_ok(),
            "row: the cut after the purge's commit: {:?}",
            r.err()
        );
    });
}

/// Every stored native doc starts cut: a new stored doc's store is generation 0, its base 0
/// (the empty doc's), record 0 its header and record 1 its checkpoint, and nothing more; it
/// takes edits and loads. The adapter's product code makes an engine store in one place, the
/// new stored doc's.
/// `MPC_ADAPTER_PLANT=new-store-uncut` (the store begins with its header alone) fails at the
/// kinds.
#[test]
fn every_new_stored_doc_starts_cut() {
    under_adapter(AdapterPlant::NewStoreUncut, || {
        let t = TmpDir::new("starts-cut");
        let (s, id, mut d) = stored(&t);
        let g = gen_of(&s, id);
        assert_eq!((g.gen, g.base), (0, 0), "row: generation 0, base 0");
        assert_eq!(
            kinds(&s, id, 0),
            vec![(RecordKind::Header, None), (RecordKind::Checkpoint, None)],
            "row: the store begins as a cut, record 1 its checkpoint"
        );
        assert!(d.pending_records().is_empty(), "row: nothing pending");
        d.edit_as(2, &text(0, 0, "abc")).unwrap();
        commit_pending(&s, id, &mut d);
        let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        assert_eq!(back.text("t").unwrap(), "abc", "row: it loads");
        let src = include_str!("../engine/native.rs");
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        let calls: Vec<_> = code.match_indices(".put_native_store(").collect();
        assert_eq!(
            calls.len(),
            1,
            "row: one product call makes an engine store"
        );
        let before = &code[..calls[0].0];
        let f = before.rfind("fn ").map(|i| &before[i..]).unwrap();
        assert!(
            f.starts_with("fn new_stored_under("),
            "row: it is the new stored doc's: {}",
            &f[..f.find('(').unwrap_or(f.len())]
        );
        assert!(
            !include_str!("../engine/native/cut.rs").contains(".put_native_store("),
            "row: the cut module makes none"
        );
    });
}

/// A store after a cut opens from its checkpoint and the records after it: a doc under a
/// budget of its own (its writer's config not the defaults), cut, then three edits; the new
/// generation keeps the writer's config, record 1 is the checkpoint and the edits' records follow
/// the cut's S record; the engine's load of the generation reads every record and gives the
/// text, and the kit's load runs with the write-back sample's rate, so its sampled check can run
/// on the checkpoint.
/// `MPC_NATIVE_PLANT=cut-drops-writer` fails at the writer's config.
#[test]
fn open_after_a_cut_is_checkpoint_and_tail() {
    under(NativePlant::CutDropsWriter, || {
        let t = TmpDir::new("cut-open");
        let (s, id, mut d) = budgeted(&t, 1 << 20);
        d.edit_as(2, &text(0, 0, "one two three\n")).unwrap();
        commit_pending(&s, id, &mut d);
        let writer = WriterConfig::decode(&gen_of(&s, id).writer).expect("control: the writer");
        assert_ne!(
            writer.limits,
            kessel_crdt::codec::Limits::default(),
            "control: the writer's limits aren't the defaults"
        );
        d.cut().unwrap();
        for (c, at) in [(3, 0), (4, 1), (2, 2)] {
            d.edit_as(c, &text(at, at, ">")).unwrap();
        }
        commit_pending(&s, id, &mut d);
        let g = gen_of(&s, id);
        assert_eq!(
            WriterConfig::decode(&g.writer),
            Some(writer.clone()),
            "row: the new generation keeps the writer's config"
        );
        let k = kinds(&s, id, g.gen);
        assert_eq!(
            k[1].0,
            RecordKind::Checkpoint,
            "row: record 1 is the checkpoint"
        );
        assert_eq!(
            k[2..],
            [
                (RecordKind::Stable, None),
                (RecordKind::StampedLog, Some(2)),
                (RecordKind::Stable, None),
                (RecordKind::StampedLog, Some(4)),
                (RecordKind::Stable, None),
                (RecordKind::StampedLog, Some(6)),
                (RecordKind::Stable, None),
            ],
            "row: the tail after it, each edit naming the S record before it, its own after it"
        );
        let source = StoredRecords::of(s.clone(), id, &gk()).unwrap().unwrap();
        let (loaded, records) = d.load_source_for_tests(&source, &writer).unwrap();
        drop(source);
        assert_eq!(records, g.count, "row: the load read every record");
        assert_eq!(loaded, d.text("t").unwrap(), "row: the load's text");
        let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id)
            .unwrap_or_else(|e| panic!("row: the kit's load of the cut store: {e:?}"));
        assert_eq!(
            load_sample(),
            Some(WRITEBACK_SAMPLE_SOAK),
            "row: the load ran with the write-back sample's rate"
        );
        assert_eq!(
            back.text("t").unwrap(),
            d.text("t").unwrap(),
            "row: the text"
        );
    });
}

/// A cut keeps what the session's undo reads, so the kit needs no undo-depth rule. Session undo,
/// redo and revert read only the live text, the live elements' IDs (blame runs, which the
/// checkpoint keeps) and the kit's own rows and state, never the engine's history below S:
/// - undo and redo: `crates/base/src/session/live.rs:3583` (`undo_redo`), whose plan at
///   `live.rs:3646` (`undo::plan(&st.texts, prov, ..)`) takes the live texts, the provenance map
///   and the person's undo stack (in memory, each region keeping its own text before and after);
/// - the provenance map: `live.rs:4786` (`prov_from`), the engine's blame runs at `live.rs:4797`
///   (`doc.blame_runs(root)`, from its steady state) and the store's provenance rows;
/// - revert: `crates/base/src/session/live/history.rs:611` (`store.revert_record`) and `:648`
///   (`store.change_shapes`), the kit's rows, then `:682` (`undo::revert_regions`) and `:691`
///   (`undo::plan`);
/// - the adapter's one reader of the engine's history, `NativeDoc::change_ids_at`
///   (`crates/base/src/engine/native.rs`, `History::change_at`), is called by nothing in
///   `crates/base/src/session/`.
///
/// Across a cut and a reload the kit's log and change rows stay and
/// the blame runs (each live element's ID, what undo's provenance map is built from) are as
/// before; the undo of a deletion made before the cut (its own text put back at its live offset,
/// by its author, as the session's undo makes it) lands after the cut and gives the text before
/// the deletion.
/// `MPC_NATIVE_PLANT=cut-drops-kit-rows` (the cut also drops the doc's log rows) fails at the
/// log rows.
#[test]
fn a_cut_keeps_what_undo_reads() {
    under(NativePlant::CutDropsKitRows, || {
        let t = TmpDir::new("cut-undo");
        let (s, id, mut d) = stored(&t);
        d.edit_as(2, &text(0, 0, "alpha beta gamma\n")).unwrap();
        d.edit_as(3, &text(6, 11, "")).unwrap();
        commit_pending(&s, id, &mut d);
        assert_eq!(
            d.text("t").unwrap(),
            "alpha gamma\n",
            "control: the deletion"
        );
        let log = entry_positions(&s, id);
        let changes = change_rows_of(&s, id);
        let blame = d.blame_runs("t").unwrap();
        let before = gen_of(&s, id);
        let gen = d.cut().unwrap();
        assert_eq!(
            gen.gen,
            before.gen + 1,
            "row: the cut made the next generation"
        );
        assert_eq!(entry_positions(&s, id), log, "row: the kit's log rows stay");
        assert_eq!(
            change_rows_of(&s, id),
            changes,
            "row: the kit's change rows stay"
        );
        assert_eq!(
            d.blame_runs("t").unwrap(),
            blame,
            "row: the live elements' IDs as before"
        );
        let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        assert_eq!(
            back.blame_runs("t").unwrap(),
            blame,
            "row: and after a reload"
        );
        drop(back);
        let r = d.edit_as(3, &text(6, 6, "beta "));
        assert!(
            r.is_ok(),
            "row: the undo's edit lands after the cut: {:?}",
            r.err()
        );
        assert_eq!(
            d.text("t").unwrap(),
            "alpha beta gamma\n",
            "row: the text before the undone deletion"
        );
    });
}

/// One line of the runner's shape: 39 digits and a newline, 40 bytes.
fn line(i: u64) -> String {
    format!("{i:039}\n")
}

/// The cadence holds the document budget at a runner's shape: 200 lines of 40 bytes, then 1,600
/// changes each rewriting one line (every rewrite's deleted bytes stay counted until a cut),
/// committed ten at a time, each commit checked and the doc cut when due ([`cut_if_due`]): the
/// doc's content bytes stay within its budget (32 KiB) at every check, and it was cut along the
/// way. Without cuts the same changes hold about 72 KiB.
/// `MPC_ADAPTER_PLANT=cadence-off` (never due) fails at the budget.
#[test]
fn cadence_keeps_doc_bytes_within_the_budget() {
    under_adapter(AdapterPlant::CadenceOff, || {
        const BUDGET: usize = 32 << 10;
        let t = TmpDir::new("cadence-budget");
        let (s, id, mut d) = budgeted(&t, BUDGET);
        let body: String = (0..200).map(line).collect();
        d.edit_as(2, &text(0, 0, &body)).unwrap();
        commit_pending(&s, id, &mut d);
        let mut cuts = 0;
        let mut most = 0;
        for k in 0..1_600u64 {
            let i = (k * 7) % 200;
            let at = i as usize * 40;
            d.edit_as(2 + k % 3, &text(at, at + 40, &line(1_000_000 + k)))
                .unwrap();
            if k % 10 == 9 {
                commit_pending(&s, id, &mut d);
                if cut_if_due(&mut d).is_some() {
                    cuts += 1;
                }
                most = most.max(d.doc_bytes());
                assert!(
                    d.doc_bytes() <= BUDGET as u64,
                    "row: the doc's bytes within the budget after change {k}: {} > {BUDGET} ({cuts} cuts)",
                    d.doc_bytes()
                );
                assert_eq!(d.doc_bytes_above_budget(), 0, "row: nothing above it");
            }
        }
        println!(
            "CADENCE-BUDGET changes={} cuts={cuts} most_doc_bytes={most} budget={BUDGET}",
            d.changes()
        );
        assert!(cuts > 0, "control: the doc was cut when due");
        assert_eq!(d.text("t").unwrap().len(), 200 * 40, "control: 200 lines");
    });
}

/// The cadence's threshold is, by default (the Beta's cadence), `min(200, max(100, n / 30))` of
/// the doc's `n` changes in total, and the doc is due exactly there ([`cut_if_due`]): none
/// before the 100th change since the last cut of a small doc, one at it, and again 100 changes
/// after.
/// `MPC_ADAPTER_PLANT=threshold-without-floor` fails at the threshold's first value.
#[test]
fn cadence_cuts_at_its_threshold() {
    under_adapter(AdapterPlant::ThresholdWithoutFloor, || {
        let beta = CutCadence::BETA;
        for (n, want) in [
            (0, 100),
            (2_999, 100),
            (3_000, 100),
            (3_030, 101),
            (6_000, 200),
            (6_030, 200),
            (9_000, 200),
            (1_000_000, 200),
        ] {
            assert_eq!(
                cut_every(&beta, n),
                want,
                "row: the threshold at {n} changes"
            );
        }
        let t = TmpDir::new("cadence-threshold");
        let (s, id, mut d) = stored(&t);
        let mut cut_at = Vec::new();
        for k in 1..=200u64 {
            d.edit_as(2, &text(0, 0, "x")).unwrap();
            commit_pending(&s, id, &mut d);
            if cut_if_due(&mut d).is_some() {
                cut_at.push(k);
            }
        }
        assert_eq!(
            cut_at,
            vec![100, 200],
            "row: a cut at the 100th change and the 200th"
        );
    });
}

/// The hard trigger: a doc whose content bytes pass its budget with a change since the last cut
/// is due forced (cut while editing goes on), though the cadence's count is far off (three
/// changes): 40 KiB inserted, deleted, and 30 KiB inserted hold 70 KiB against a 64 KiB budget;
/// the doc is due forced, and its cut re-bases the count to the content its checkpoint holds.
/// `MPC_ADAPTER_PLANT=hard-trigger-off` fails at the forced assert.
#[test]
fn hard_trigger_cuts_at_the_next_step() {
    under_adapter(AdapterPlant::HardTriggerOff, || {
        const BUDGET: usize = 64 << 10;
        let t = TmpDir::new("hard-trigger");
        let (s, id, mut d) = budgeted(&t, BUDGET);
        d.edit_as(2, &text(0, 0, &"a".repeat(40 << 10))).unwrap();
        commit_pending(&s, id, &mut d);
        assert_eq!(
            d.due_for_cut(),
            None,
            "control: within the budget, nothing is due"
        );
        d.edit_as(2, &text(0, 40 << 10, "")).unwrap();
        d.edit_as(3, &text(0, 0, &"b".repeat(30 << 10))).unwrap();
        commit_pending(&s, id, &mut d);
        assert!(
            d.doc_bytes_above_budget() > 0,
            "control: past the budget: {}",
            d.doc_bytes()
        );
        assert_eq!(
            d.changes_since_cut(),
            3,
            "control: three changes since the cut"
        );
        assert_eq!(
            d.due_for_cut(),
            Some(CutDue::Forced),
            "row: the doc past its budget is due forced"
        );
        let r = d.cut();
        assert!(r.is_ok(), "row: its cut: {:?}", r.err());
        assert_eq!(d.doc_bytes_above_budget(), 0, "row: back within the budget");
        assert_eq!(
            d.doc_bytes(),
            30 << 10,
            "row: the cut re-bases the count to the live content"
        );
    });
}

/// A large uncut store (more changes since its last cut than a doc is forced at: a store written
/// with no check since its first records) opens; an edit is admitted and its call does no cut;
/// the doc is due as a large uncut one (left to the queue's idle slot, never forced); the
/// queue's cut (the adapter's idle cut) cuts it.
/// `MPC_ADAPTER_PLANT=live-cut-of-uncut-store` fails at the due assert.
#[test]
fn large_uncut_store_is_cut_at_idle() {
    under_adapter(AdapterPlant::LiveCutOfUncutStore, || {
        let t = TmpDir::new("uncut-idle");
        let (s, id, mut d) = stored(&t);
        for _ in 0..21 {
            for _ in 0..100 {
                d.edit_as(2, &text(0, 0, "x")).unwrap();
            }
            commit_pending(&s, id, &mut d);
        }
        drop(d);
        let mut d = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        assert!(
            d.changes_since_cut() > CutCadence::BETA.live_cut_most(),
            "control: a large uncut store: {} changes since its cut",
            d.changes_since_cut()
        );
        let g0 = gen_of(&s, id);
        let r = d.edit_as(3, &text(0, 0, "y"));
        assert!(r.is_ok(), "row: the edit is admitted: {:?}", r.err());
        assert_eq!(gen_of(&s, id), g0, "row: the edit's call does no cut");
        commit_pending(&s, id, &mut d);
        let g1 = gen_of(&s, id);
        assert_eq!(
            d.due_for_cut(),
            Some(CutDue::LargeUncut),
            "row: a large uncut store is left to the idle slot, never forced"
        );
        assert_eq!(gen_of(&s, id), g1, "row: no cut on the edit's path");
        let g = d.cut_at_idle().unwrap();
        assert_eq!(
            g.map(|g| g.gen),
            Some(g0.gen + 1),
            "row: the idle tick cuts it"
        );
        assert_eq!(d.changes_since_cut(), 0, "row: nothing since the cut");
        assert_eq!(d.due_for_cut(), None, "row: then nothing is due");
    });
}

/// A clean unload cuts a doc with changes since its last cut; with none since, neither the unload
/// nor the idle tick cuts; an unload with a change pending isn't clean, refused `MPC-E524`.
/// `MPC_ADAPTER_PLANT=no-cut-on-unload` fails at the unload's cut.
#[test]
fn clean_unload_cuts() {
    under_adapter(AdapterPlant::NoCutOnUnload, || {
        let t = TmpDir::new("unload");
        let (s, id, mut d) = three_edits(&t);
        let g = d.cut_on_unload().unwrap();
        assert_eq!(g.map(|g| g.gen), Some(1), "row: a clean unload cuts");
        assert_eq!(
            d.cut_on_unload().unwrap(),
            None,
            "row: nothing since the cut, no cut"
        );
        assert_eq!(d.cut_at_idle().unwrap(), None, "row: nor at the idle tick");
        d.edit_as(2, &text(0, 0, ">")).unwrap();
        let r = d.cut_on_unload();
        assert!(
            matches!(
                &r,
                Err(CutError::Store(StoreError::CutPendingRecords { .. }))
            ),
            "row: an unload with a change pending is refused: {r:?}"
        );
        commit_pending(&s, id, &mut d);
        assert_eq!(gen_of(&s, id).gen, 1, "control: one cut");
    });
}

/// A cut trims the kit's log of a native doc to its newest rows: 1,500 changes, each committed
/// with its log row, then a cut; the log keeps exactly its newest `NATIVE_LOG_KEPT` (1,024) rows,
/// each as it was, in the cut's transaction; the change rows (history and blame) all stay; and the
/// next commit takes the position after the newest row, none reused.
/// `MPC_NATIVE_PLANT=trim-drops-newest` (the trim drops the newest rows too) fails at the kept
/// rows.
#[test]
fn a_native_cut_trims_the_kit_log_to_its_newest_rows() {
    under(NativePlant::TrimDropsNewest, || {
        const N: usize = 1_500;
        let t = TmpDir::new("cut-trim");
        let (s, id, mut d) = stored(&t);
        for _ in 0..N {
            d.edit_as(2, &text(0, 0, "x")).unwrap();
            commit_pending(&s, id, &mut d);
        }
        let before = s.load(id).unwrap().updates;
        assert!(
            before.len() >= N,
            "control: a log row per change: {}",
            before.len()
        );
        let changes = change_rows_of(&s, id);
        assert!(changes >= N, "control: a change row per change: {changes}");
        d.cut().unwrap();
        let after = s.load(id).unwrap().updates;
        let kept = NATIVE_LOG_KEPT;
        assert_eq!(
            after.len(),
            kept,
            "row: the cut keeps the newest {kept} log rows of {}",
            before.len()
        );
        assert_eq!(
            after,
            before[before.len() - kept..].to_vec(),
            "row: the newest rows, each as it was"
        );
        assert_eq!(
            change_rows_of(&s, id),
            changes,
            "row: every change row stays (history and blame)"
        );
        let newest = after.last().unwrap().0;
        d.edit_as(3, &text(0, 0, "y")).unwrap();
        commit_pending(&s, id, &mut d);
        let next = s.load(id).unwrap().updates;
        assert_eq!(
            next.last().map(|(seq, _)| *seq),
            Some(newest + 1),
            "row: the next change takes the position after the newest row"
        );
        assert_eq!(next.len(), kept + 1, "control: one row more");
        println!(
            "CUT-TRIM changes={N} rows_before={} rows_after={} change_rows={changes} newest={newest}",
            before.len(),
            after.len()
        );
    });
}

/// A cut is refused while another live instance holds the doc (here another load of it), before
/// anything changes: `MPC-E525` `cut_doc_open`, the generation and S as they were; once that
/// instance is gone the cut runs.
/// `MPC_NATIVE_PLANT=cut-open-check-skipped` fails at the refusal.
#[test]
fn cut_of_a_doc_open_elsewhere_is_refused() {
    under(NativePlant::CutOpenCheckSkipped, || {
        let t = TmpDir::new("cut-open-elsewhere");
        let (s, id, mut d) = three_edits(&t);
        let other = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        let before = gen_of(&s, id);
        let stable = d.stable_for_tests();
        let r = d.cut();
        match &r {
            Err(CutError::Store(StoreError::CutDocOpen { doc })) if *doc == id => {}
            other => panic!("row: a cut of a doc open elsewhere is refused, MPC-E525: {other:?}"),
        }
        assert_eq!(
            r.unwrap_err().report().id(),
            "MPC-E525",
            "row: cut_doc_open"
        );
        assert_eq!(gen_of(&s, id), before, "row: nothing written");
        assert_eq!(d.stable_for_tests(), stable, "row: S as it was");
        drop(other);
        let r = d.cut();
        assert!(
            r.is_ok(),
            "row: the cut runs once the other instance is gone: {:?}",
            r.err()
        );
    });
}

/// An open of a stored doc reads its engine store in one read transaction: the generation row,
/// then record 0, the checkpoint and the records after it, from one snapshot of the store, so a
/// load sees one generation whole whatever commits meanwhile; a cut reads it in one too (its S
/// step, the twin's cut and the adoption). Counted by the store's test-only count of the read
/// transactions its native read path begins.
/// `MPC_ADAPTER_PLANT=read-per-record` (a read transaction per record) fails at the open's count.
#[test]
fn an_open_and_a_cut_each_read_in_one_transaction() {
    under_adapter(AdapterPlant::ReadPerRecord, || {
        let t = TmpDir::new("one-read");
        let (s, id, mut d) = three_edits(&t);
        d.cut().unwrap();
        for (c, at) in [(3, 0), (4, 1)] {
            d.edit_as(c, &text(at, at, ">")).unwrap();
        }
        commit_pending(&s, id, &mut d);
        let before = read_txns();
        let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        assert_eq!(
            read_txns() - before,
            1,
            "row: an open reads its store in one read transaction"
        );
        assert_eq!(
            back.text("t").unwrap(),
            d.text("t").unwrap(),
            "row: the text"
        );
        drop(back);
        d.edit_as(2, &text(0, 0, ">")).unwrap();
        commit_pending(&s, id, &mut d);
        let before = read_txns();
        d.cut().unwrap();
        assert_eq!(
            read_txns() - before,
            1,
            "row: a cut reads its store in one read transaction"
        );
    });
}

/// The kit's cut sets S at the doc's head, which the host may do only while it owns S (the
/// daemon's only engine writer, no Replica peer whose S can differ): on a doc whose S the sync
/// layer owns (`NativeDoc::take_s_from_sync_layer`) the cut's debug assertion trips before S moves.
/// A debug build's row: release builds don't assert.
/// `MPC_ADAPTER_PLANT=cut-skips-s-owner-check` fails at the assertion's row.
#[cfg(debug_assertions)]
#[test]
fn cut_asserts_the_host_owns_s() {
    under_adapter(AdapterPlant::CutSkipsSOwnerCheck, || {
        let t = TmpDir::new("s-owner");
        let (_s, _id, mut d) = three_edits(&t);
        d.take_s_from_sync_layer();
        let stable = d.stable_for_tests();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.cut()));
        let msg = match caught {
            Err(payload) => payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|m| m.to_string()))
                .unwrap_or_default(),
            Ok(r) => panic!(
                "row: a cut on a doc whose S the sync layer owns trips its debug assertion: {r:?}"
            ),
        };
        assert!(
            msg.contains("the sync layer owns its S"),
            "row: the assertion names why: {msg}"
        );
        assert_eq!(d.stable_for_tests(), stable, "row: S didn't move");
    });
}

/// Sizing, not of record: the first cut of a 100k-change uncut store in the kit, its time and
/// the process's peak RSS around it (Linux: `VmHWM`, reset before the cut). Run it by name, in
/// release: `cargo nextest run -p k2-mpc-base --features native --lib --release
/// --run-ignored only first_cut_sizing --no-capture` (or `cargo test ... --release --lib
/// first_cut_sizing -- --ignored --nocapture`).
#[test]
#[ignore = "sizing, not of record: run by name: crates/base/src/store/native_cut_tests.rs (its doc)"]
fn first_cut_sizing() {
    const CHANGES: u64 = 100_000;
    let t = TmpDir::new("first-cut-sizing");
    let (s, id, mut d) = stored(&t);
    let made = std::time::Instant::now();
    for k in 0..CHANGES {
        let at = (k % 4_000) as usize;
        d.edit_as(2 + k % 5, &text(at, at, "x")).unwrap();
        if k % 1_000 == 999 {
            commit_pending(&s, id, &mut d);
        }
    }
    commit_pending(&s, id, &mut d);
    let made = made.elapsed();
    drop(d);
    let opened = std::time::Instant::now();
    let mut d = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
    let opened = opened.elapsed();
    let records = gen_of(&s, id).count;
    let rss = |key: &str| -> Option<u64> {
        let st = std::fs::read_to_string("/proc/self/status").ok()?;
        let l = st.lines().find(|l| l.starts_with(key))?;
        l.split_whitespace().nth(1)?.parse().ok()
    };
    // reset the peak to now (Linux 4.0 on), so VmHWM is the cut's own
    let _ = std::fs::write("/proc/self/clear_refs", "5");
    let before = rss("VmRSS:");
    let cut = std::time::Instant::now();
    let g = d.cut_at_idle().unwrap().expect("the first cut");
    let cut = cut.elapsed();
    let peak = rss("VmHWM:");
    let after = rss("VmRSS:");
    println!(
        "FIRST-CUT changes={CHANGES} records={records} new_records={} write_s={:.1} open_ms={} cut_ms={} rss_before_kb={before:?} peak_kb={peak:?} rss_after_kb={after:?}",
        g.count,
        made.as_secs_f64(),
        opened.as_millis(),
        cut.as_millis()
    );
    assert_eq!(d.changes_since_cut(), 0);
}

/// A stored generation row (`native_gens`) is sealed by its MAC: every single-bit flip of it,
/// and every byte inverted, must on reopen be refused (typed, at the open, at the row's decode
/// or at the doc's load) or read back as the same row. The doc is a stored one after a cut and
/// two more edits (generation 1, a base, records after the checkpoint). Each outcome is counted
/// and printed (`gens-flip:`), then the rule is asserted: a flip that reads as a different
/// valid row (another generation, count, bytes, base, cut figures or writer config) breaks it.
/// `MPC_NATIVE_PLANT=gens-mac-unchecked` (the row read without its MAC) fails at the rule.
#[test]
fn a_flipped_generation_row_is_refused_or_reads_the_same() {
    under(NativePlant::GensMacUnchecked, flipped_generation_rows);
}

fn flipped_generation_rows() {
    let t = TmpDir::new("gens-flip");
    let path = t.db();
    let (orig, id, text_before) = {
        let (s, id, mut d) = three_edits(&t);
        d.cut().unwrap();
        for (c, at, w) in [(2, 0, "four "), (3, 5, "five ")] {
            d.edit_as(c, &text(at, at, w)).unwrap();
        }
        commit_pending(&s, id, &mut d);
        let text_before = d.text("t").unwrap();
        let r = s.begin_read().unwrap();
        let orig = r
            .open_table(super::native::NATIVE_GENS)
            .unwrap()
            .get(id)
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        drop(r);
        drop(d);
        drop(s);
        (orig, id, text_before)
    };
    let g0 = super::native::dec_gen(&gk(), id, &orig).unwrap();
    assert!(
        g0.gen >= 1 && g0.base > 0 && g0.count > g0.cut_count && g0.cut_count >= 2,
        "control: a cut generation with records after it: {g0:?}"
    );
    let put = |row: &[u8]| put_gens_row(&path, id, row);
    // control: the row written back as it was reopens and loads the same text
    put(&orig);
    {
        let s = Arc::new(DocStore::open(&path).unwrap());
        let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        assert_eq!(
            back.text("t").unwrap(),
            text_before,
            "control: the row as it was loads"
        );
    }
    let mut flips: Vec<(usize, u8)> = Vec::new();
    for i in 0..orig.len() {
        for b in 0..8 {
            flips.push((i, 1u8 << b));
        }
        flips.push((i, 0xff));
    }
    let (mut at_open, mut at_row, mut same) = (0u64, 0u64, 0u64);
    let (mut diff_refused, mut diff_equal) = (0u64, 0u64);
    let (mut diff_other, mut unwound) = (0u64, 0u64);
    let mut fields: std::collections::BTreeMap<&'static str, u64> = Default::default();
    let mut breaks: Vec<String> = Vec::new();
    for (i, mask) in &flips {
        let mut row = orig.clone();
        row[*i] ^= mask;
        put(&row);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let s = match DocStore::open(&path) {
                Ok(s) => Arc::new(s),
                Err(_) => return "open",
            };
            let g = match s.native_gen(&gk(), id) {
                Err(_) => return "row",
                Ok(None) => return "row",
                Ok(Some(g)) => g,
            };
            if g == g0 {
                return "same";
            }
            match NativeDoc::from_store(&S, KEY, secret(), s.clone(), id) {
                Err(_) => "diff-refused",
                Ok(d) if d.text("t").ok().as_deref() == Some(text_before.as_str()) => "diff-equal",
                Ok(_) => "diff-other",
            }
        }));
        let o = outcome.unwrap_or("unwound");
        match o {
            "open" => at_open += 1,
            "row" => at_row += 1,
            "same" => same += 1,
            "diff-refused" => diff_refused += 1,
            "diff-equal" => diff_equal += 1,
            "diff-other" => diff_other += 1,
            _ => unwound += 1,
        }
        if o.starts_with("diff") {
            let g = super::native::dec_gen(&gk(), id, &row).unwrap();
            let f = if g.gen != g0.gen {
                "gen"
            } else if g.count != g0.count {
                "count"
            } else if g.bytes != g0.bytes {
                "bytes"
            } else if g.base != g0.base {
                "base"
            } else if g.cut_count != g0.cut_count {
                "cut_count"
            } else if g.cut_bytes != g0.cut_bytes {
                "cut_bytes"
            } else {
                "writer"
            };
            *fields.entry(f).or_default() += 1;
            if o != "diff-refused" {
                breaks.push(format!("byte {i} ^ {mask:#04x}: {f}, {o}"));
            }
        }
    }
    put(&orig);
    let n = flips.len();
    println!("gens-flip: row {} bytes, {n} flips", orig.len());
    println!("gens-flip: refused at open {at_open}, refused at the row {at_row}, same row {same}");
    println!(
        "gens-flip: different row refused at load {diff_refused}, loaded equal {diff_equal}, \
         loaded other {diff_other}, unwound {unwound}"
    );
    println!("gens-flip: different rows by field {fields:?}");
    for b in breaks.iter().take(40) {
        println!("gens-flip: break {b}");
    }
    assert_eq!(unwound, 0, "row: no flip unwinds");
    assert!(
        breaks.is_empty() && diff_refused == 0,
        "row: every flip is refused at the open or the row's decode, or reads the same row \
         ({} read as another row)",
        diff_refused + diff_equal + diff_other
    );
}

/// Doc `id`'s generation row written by redb alone (the kit's open refuses a store holding a
/// damaged one), as `row`.
fn put_gens_row(path: &std::path::Path, id: DocId, row: &[u8]) {
    let db = redb::Database::open(path).unwrap();
    let w = db.begin_write().unwrap();
    w.open_table(super::native::NATIVE_GENS)
        .unwrap()
        .insert(id, row)
        .unwrap();
    w.commit().unwrap();
}

/// A generation row sealed by the right key but naming another record count or byte total than
/// the generation's rows is refused at the load ([`super::native::GEN_COUNT`],
/// [`super::native::GEN_BYTES`]), and so is one naming another count or byte total for the
/// records its cut wrote, or a cut past the generation ([`super::native::GEN_CUT`]), the
/// store's records untouched; a row of the previous, unsealed version, and one sealed for
/// another doc, are refused at its MAC ([`super::native::GEN_MAC`]); a row of the version
/// before the cut figures (3), sealed, is refused at its version.
/// `MPC_NATIVE_PLANT=gens-cross-check-skipped` (the load takes the row's count and total on
/// trust) fails at the count's refusal.
#[test]
fn a_generation_row_unlike_its_records_is_refused() {
    under(NativePlant::GensCrossCheckSkipped, || {
        let t = TmpDir::new("gens-cross");
        let path = t.db();
        let (id, g0, row0) = {
            let (s, id, mut d) = three_edits(&t);
            d.cut().unwrap();
            d.edit_as(2, &text(0, 0, "four ")).unwrap();
            commit_pending(&s, id, &mut d);
            let g0 = gen_of(&s, id);
            let row0 = super::native::enc_gen(&gk(), id, &g0);
            (id, g0, row0)
        };
        let load = |row: &[u8]| {
            put_gens_row(&path, id, row);
            let s = Arc::new(DocStore::open(&path).unwrap());
            let snap = s
                .native_snapshot(&gk(), id)
                .map(|o| o.map(|n| n.gen().clone()));
            let doc = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).map(|_| ());
            (snap, doc)
        };
        let control = load(&row0);
        assert_eq!(
            control.0,
            Ok(Some(g0.clone())),
            "control: the row as written loads"
        );
        assert!(control.1.is_ok(), "control: the doc loads");
        let sealed = |f: &dyn Fn(&mut NativeGen)| {
            let mut g = g0.clone();
            f(&mut g);
            super::native::enc_gen(&gk(), id, &g)
        };
        for (what, row, want) in [
            (
                "count + 1",
                sealed(&|g| g.count += 1),
                super::native::GEN_COUNT,
            ),
            (
                "count - 1",
                sealed(&|g| g.count -= 1),
                super::native::GEN_COUNT,
            ),
            (
                "bytes + 1",
                sealed(&|g| g.bytes += 1),
                super::native::GEN_BYTES,
            ),
            (
                "bytes - 1",
                sealed(&|g| g.bytes -= 1),
                super::native::GEN_BYTES,
            ),
            (
                "cut count + 1",
                sealed(&|g| g.cut_count += 1),
                super::native::GEN_CUT,
            ),
            (
                "cut count - 1",
                sealed(&|g| g.cut_count = g.cut_count.saturating_sub(1)),
                super::native::GEN_CUT,
            ),
            (
                "cut bytes + 1",
                sealed(&|g| g.cut_bytes += 1),
                super::native::GEN_CUT,
            ),
            (
                "cut bytes - 1",
                sealed(&|g| g.cut_bytes = g.cut_bytes.saturating_sub(1)),
                super::native::GEN_CUT,
            ),
            (
                "a cut past the generation",
                sealed(&|g| {
                    g.cut_count = g.count + 1;
                    g.cut_bytes = g.bytes + 1;
                }),
                super::native::GEN_CUT,
            ),
        ] {
            let (snap, doc) = load(&row);
            assert_eq!(
                snap.err(),
                Some(StoreError::Corrupt(want)),
                "row: {what} is refused"
            );
            assert!(doc.is_err(), "row: {what}: the doc doesn't load");
            assert_eq!(StoreError::Corrupt(want).report().id(), "MPC-E503");
        }
        // the previous row version: the same fields, no MAC
        let mut old = row0[..row0.len() - super::native::GEN_MAC_BYTES].to_vec();
        old[0] = 2;
        // a row sealed for another doc of the same key
        let other = super::native::enc_gen(&gk(), id + 1, &g0);
        for (what, row) in [("the unsealed version 2", old), ("another doc's", other)] {
            let (snap, doc) = load(&row);
            let mac = Some(StoreError::Corrupt(super::native::GEN_MAC));
            assert_eq!(snap.err(), mac, "row: {what} row is refused at its MAC");
            assert!(doc.is_err(), "row: {what} row: the doc doesn't load");
        }
        // the version before the cut figures: version 3's fields, sealed by the right key
        let v3 = {
            let mut w = super::enc::W(Vec::new());
            w.u8(3)
                .u64(g0.gen)
                .u64(g0.count)
                .u64(g0.bytes)
                .u64(g0.base)
                .bytes(&g0.writer);
            super::native::seal_gen_for_tests(&gk(), id, w.0)
        };
        let (snap, doc) = load(&v3);
        assert_eq!(
            snap.err(),
            Some(StoreError::Corrupt("native generation version")),
            "row: a version 3 row is refused at its version"
        );
        assert!(doc.is_err(), "row: a version 3 row: the doc doesn't load");
        let back = load(&row0);
        assert_eq!(
            back.0,
            Ok(Some(g0)),
            "control: the row restored loads again"
        );
    });
}

/// The byte rule reads the store's own counts. A stored doc takes a 2 MiB text, then 30,050
/// one-byte edits (past 30,000 changes in total) committed in batches with no cut. On both sides
/// of a cut (generation 0 as its first records made it and with its tail; then the cut's
/// generation as the cut wrote it, after a reload, and with edits since), the checkpoint's bytes
/// and the tail's, as the cadence reads them (`NativeDoc::checkpoint_bytes`,
/// `NativeDoc::tail_record_bytes`), equal the sums of the store's own record rows: the rows the
/// generation's first write held, counted when it was written, and every row after them.
/// Before the cut the doc is a large uncut one. After it, one edit per commit, the doc is due
/// exactly from the first change with both `T(n)` changes since the cut and a tail
/// of the checkpoint's bytes / 40 by the rows' sums, which comes after `T(n)` changes (the byte
/// rule binds), and the doc is cut there.
/// `MPC_BETA_PLANT=bytes-rule-ignored` fails at the `T(n)`th change's assert.
#[test]
fn the_byte_rule_is_read_from_the_store() {
    let t = TmpDir::new("byte-rule");
    let (s, id, mut d) = stored(&t);
    // the rows of generation `gen` below `first` (its first write's) and from it on, summed
    let sums = |gen: u64, first: u64| -> (u64, u64) {
        let rows = s.native_rows(id, gen).unwrap();
        let size = |keep: &dyn Fn(u64) -> bool| -> u64 {
            rows.iter()
                .filter(|(i, _)| keep(*i))
                .map(|(_, b)| b.len() as u64)
                .sum()
        };
        (size(&|i| i < first), size(&|i| i >= first))
    };
    let check = |what: &str, d: &NativeDoc, gen: u64, first: u64| -> (u64, u64) {
        let (head, tail) = sums(gen, first);
        assert_eq!(
            d.checkpoint_bytes(),
            head,
            "row: {what}: the checkpoint's bytes are the first write's rows"
        );
        assert_eq!(
            d.tail_record_bytes(),
            tail,
            "row: {what}: the tail's bytes are the rows after them"
        );
        (head, tail)
    };
    // generation 0 as made: every row is its first write's
    let first0 = s.native_rows(id, 0).unwrap().len() as u64;
    let (_, tail) = check("generation 0 as made", &d, 0, first0);
    assert_eq!(tail, 0, "control: nothing written since");
    let big: String = (0..32_768u64).map(|i| format!("{i:063}\n")).collect();
    assert_eq!(big.len(), 2 << 20, "control: a 2 MiB text");
    d.edit_as(2, &text(0, 0, &big)).unwrap();
    commit_pending(&s, id, &mut d);
    for k in 0..30_050u64 {
        let at = ((k * 4_099) % (2 << 20)) as usize;
        d.edit_as(2 + k % 3, &text(at, at, "x")).unwrap();
        if k % 1_000 == 999 {
            commit_pending(&s, id, &mut d);
        }
    }
    commit_pending(&s, id, &mut d);
    assert!(
        d.changes() > 30_000,
        "control: past 30,000 changes: {}",
        d.changes()
    );
    let (_, tail) = check("generation 0 with its tail", &d, 0, first0);
    assert!(tail > 2 << 20, "control: the tail holds the text: {tail}");
    assert_eq!(
        d.due_for_cut(),
        Some(CutDue::LargeUncut),
        "row: uncut past 30,000 changes, a large uncut doc"
    );
    let g1 = d.cut().unwrap();
    let first1 = s.native_rows(id, g1.gen).unwrap().len() as u64;
    let k1 = kinds(&s, id, g1.gen);
    assert_eq!(
        (k1[0].0, k1[1].0),
        (RecordKind::Header, RecordKind::Checkpoint),
        "control: the cut wrote its header and checkpoint first"
    );
    let (ckpt, tail) = check("the cut's generation as written", &d, g1.gen, first1);
    assert_eq!(tail, 0, "row: nothing written since the cut");
    assert!(
        ckpt > 2 << 20,
        "control: the checkpoint holds the text: {ckpt}"
    );
    drop(d);
    let mut d = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
    check("the cut's generation, reloaded", &d, g1.gen, first1);
    let beta = CutCadence::BETA;
    let mut due_at = None;
    for k in 1..=4_000u64 {
        let at = ((k * 7_919) % (2 << 20)) as usize;
        d.edit_as(2, &text(at, at, "y")).unwrap();
        commit_pending(&s, id, &mut d);
        let (head, tail) = check("the cut's generation with its tail", &d, g1.gen, first1);
        let since = d.changes_since_cut();
        assert_eq!(since, k, "control: one change per commit");
        let n = d.changes();
        let want = since >= beta.every(n) && tail * beta.bytes_divisor() >= head;
        assert_eq!(
            d.due_for_cut().is_some(),
            want,
            "row: change {k} since the cut ({n} in total, {tail} tail bytes of a {head}-byte \
             checkpoint): due iff T(n) changes and checkpoint/40 bytes"
        );
        if want {
            due_at = Some((k, beta.every(n)));
            break;
        }
    }
    let (k, t) = due_at.expect("control: due within 4,000 changes");
    assert!(
        k > t,
        "control: the byte rule binds: due at change {k}, T(n) = {t}"
    );
    let r = d.cut();
    assert!(
        r.is_ok(),
        "row: the doc is cut where it is due: {:?}",
        r.err()
    );
    let g2 = gen_of(&s, id);
    let first2 = s.native_rows(id, g2.gen).unwrap().len() as u64;
    let (_, tail) = check("the next cut's generation", &d, g2.gen, first2);
    assert_eq!(tail, 0, "row: nothing written since the next cut");
    println!(
        "BYTE-RULE changes={} due_at={k} t={t} checkpoint_bytes={ckpt} next_checkpoint_bytes={}",
        d.changes(),
        d.checkpoint_bytes()
    );
}

// ----- the cut's deletes (v0.24): removed key by key, the rows as `retain_in` left them -----

/// The edits [`edited_store`] makes: past the log rows a cut keeps, so the cut trims the log
/// as well as dropping the old generation.
const DELETE_EDITS: usize = 1_500;

/// A native doc at `ws`/`a.txt` (the doc [`rb_rows_at`] reads) taking `n` one-character edits
/// from three clients, each committed on its own, with no cut; the store and the doc dropped,
/// so the file at `t` is closed. Returns the doc's id.
fn edited_store(t: &TmpDir, n: usize) -> DocId {
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let mut m = native_meta("a.txt");
    m.key.space = "ws".into();
    let id = s.create(&m).unwrap();
    let mut d = NativeDoc::new_stored(&S, KEY, secret(), s.clone(), id).unwrap();
    for i in 0..n {
        let c = 2 + (i % 3) as u64;
        d.edit_as(c, &text(0, 0, "x")).unwrap();
        commit_pending(&s, id, &mut d);
    }
    id
}

/// A copy of the closed store at `from`, in a directory of its own.
fn copy_of(from: &TmpDir, tag: &str) -> TmpDir {
    let t = TmpDir::new(tag);
    std::fs::copy(from.db(), t.db()).unwrap();
    t
}

/// Doc `id` of the closed store at `t` loaded and cut, deleting with `retain_in` when `retain`
/// (as the kit did before v0.24) and stopped at the end of `stop` when given; the store closed
/// again. Whether the cut committed.
fn cut_at(t: &TmpDir, id: DocId, retain: bool, stop: Option<CutStep>) -> bool {
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let mut d = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
    CUT_RETAIN.with(|c| c.set(retain));
    CUT_INTERRUPT.with(|c| c.set(stop));
    let r = d.cut();
    CUT_INTERRUPT.with(|c| c.set(None));
    CUT_RETAIN.with(|c| c.set(false));
    r.is_ok()
}

/// The cut deletes the old generation's rows and the log rows it trims key by key, in its one
/// transaction (v0.24; before, with the store library's `retain_in`): on the same doc, every
/// row of every table the doc has rows in (and the store's nonce rows) is the same, byte for
/// byte, after a cut either way.
#[test]
fn a_cut_by_removes_leaves_the_rows_retain_left() {
    let t = TmpDir::new("cut-same");
    let id = edited_store(&t, DELETE_EDITS);
    let before = rb_rows_at(&t.db(), "a.txt");
    let (a, b) = (
        copy_of(&t, "cut-same-retain"),
        copy_of(&t, "cut-same-removes"),
    );
    assert!(
        cut_at(&a, id, true, None),
        "control: the cut by retain_in commits"
    );
    assert!(
        cut_at(&b, id, false, None),
        "row: the cut by removes commits"
    );
    let (ra, rb) = (rb_rows_at(&a.db(), "a.txt"), rb_rows_at(&b.db(), "a.txt"));
    assert_ne!(ra, before, "control: the cut changed the doc's rows");
    rb_same(
        &ra,
        &rb,
        "row: the cut by removes against the cut by retain_in",
    );
    println!(
        "CUT-SAME edits={DELETE_EDITS} rows_before={} rows_after={} same={}",
        before.len(),
        rb.len(),
        ra == rb
    );
}

/// A cut stopped at the end of each of its steps (the transaction dropped, as a stop there
/// would) leaves every row as it was, the same either way it deletes; the doc then cuts, and
/// the rows again are the same either way.
#[test]
fn a_cut_stopped_by_removes_recovers_as_retain_did() {
    let t = TmpDir::new("cut-stop-same");
    let id = edited_store(&t, DELETE_EDITS);
    let before = rb_rows_at(&t.db(), "a.txt");
    for (k, step) in [CutStep::NewRecords, CutStep::OldRows, CutStep::Switch]
        .into_iter()
        .enumerate()
    {
        let a = copy_of(&t, &format!("cut-stop-retain-{k}"));
        let b = copy_of(&t, &format!("cut-stop-removes-{k}"));
        assert!(
            !cut_at(&a, id, true, Some(step)),
            "control: {step:?}: the cut by retain_in stops"
        );
        assert!(
            !cut_at(&b, id, false, Some(step)),
            "row: {step:?}: the cut by removes stops"
        );
        let (ra, rb) = (rb_rows_at(&a.db(), "a.txt"), rb_rows_at(&b.db(), "a.txt"));
        rb_same(
            &before,
            &ra,
            &format!("control: {step:?}: retain_in's stopped cut"),
        );
        rb_same(
            &before,
            &rb,
            &format!("row: {step:?}: the stopped cut by removes"),
        );
        assert!(
            cut_at(&a, id, true, None),
            "control: {step:?}: the cut by retain_in runs again"
        );
        assert!(
            cut_at(&b, id, false, None),
            "row: {step:?}: the cut by removes runs again"
        );
        let (ra, rb) = (rb_rows_at(&a.db(), "a.txt"), rb_rows_at(&b.db(), "a.txt"));
        rb_same(
            &ra,
            &rb,
            &format!("row: {step:?}: the cut after the stop, either way"),
        );
        println!(
            "CUT-STOP-SAME step={step:?} rows_before={} rows_after={}",
            before.len(),
            rb.len()
        );
    }
}
