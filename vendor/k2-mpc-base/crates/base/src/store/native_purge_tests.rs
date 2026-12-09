//! Rows of a native doc's purge (`native_purge.rs`, feature `native`): the engine's purge
//! through the adapter ([`NativeDoc::purge`]: its record in the pending tail, the rewrites of
//! earlier records in the overlay, the markers after its record), and the store's one
//! transaction ([`DocStore::commit_native_purge`]): the records up to the purge's, the
//! rewrites in index order, the markers, the kit's rows, the commit; nothing of it when the
//! process stops before the commit; a native doc's log rows counted, never redacted, and no snapshot;
//! refused, with nothing written, while any live instance other than the purging one holds the
//! doc open.
//!
//! Plants, each caught by its row(s) at a `row:` assert: `MPC_NATIVE_PLANT`
//! `purge-split-after-record`, `purge-split-after-rewrites`, `purge-split-after-markers`,
//! `purge-split-after-kit-rows` (a split commit at that point: every row interrupted at or
//! after it sees the first part written). The split plants nest by design: each names exactly
//! the rows at or after its point (4, 3, 2 and 1 rows). Then `marker-before-rewrites`,
//! `native-rows-redacted`, `native-snapshot-written`, `open-check-skipped`; `MPC_ADAPTER_PLANT`
//! (the adapter's) `overlay-ignored`. `MPC_BETA_PLANT` `native-append-ignores-gen` (each
//! append's check of the generation the commit names) and `committed-count-unchecked` (the
//! adapter's check of the generation a commit wrote), each caught by its row's refusal.

use super::native::{under, NativePlant};
use super::native_purge::{
    NativePurgeWrite, NativePurged, PurgeStep, Written, PURGE_INTERRUPT, PURGE_TRACE,
};
use super::native_tests::{
    change_rows, commit_pending, gk, keys, secret, stored, text, TmpDir, KEY, S,
};
use super::*;
use crate::engine::adapter_plant::{
    drop_next_s_record, lifts, under as under_adapter, AdapterPlant,
};
use crate::engine::{EngineDoc, NativeDoc};
use crate::errors::Refusal as _;
use std::sync::Arc;

/// The text once `SECRET` is purged.
const WANT: &str = "keep  keep\nmore\n";

/// A stored native doc with two edits by two clients committed, the first holding `SECRET`.
fn purge_ready(t: &TmpDir) -> (Arc<DocStore>, DocId, NativeDoc) {
    let (s, id, mut d) = stored(t);
    d.edit_as(2, &text(0, 0, "keep SECRET keep\n")).unwrap();
    d.edit_as(3, &text(17, 17, "more\n")).unwrap();
    commit_pending(&s, id, &mut d);
    (s, id, d)
}

/// Purge the live span `SECRET` as client 4.
fn purge_secret(d: &mut NativeDoc) {
    let at = d.text("t").unwrap().find("SECRET").unwrap();
    d.purge(4, &[("t", at..at + "SECRET".len())]).unwrap();
}

/// The pending purge's rewrites (index, new bytes) and where its markers start.
fn staged(d: &NativeDoc) -> (Vec<(u64, Vec<u8>)>, usize) {
    let p = d.pending_purge().expect("control: a purge pending");
    (
        p.rewrites.iter().map(|(i, b)| (*i, b.to_vec())).collect(),
        p.split,
    )
}

/// The position of doc `id`'s last log row (0 for none).
fn log_head(s: &DocStore, id: DocId) -> u64 {
    s.load(id)
        .unwrap()
        .updates
        .last()
        .map_or(0, |(seq, _)| *seq)
}

/// The kit's part of a native purge: no change or version taken whole, no needle that matches,
/// a new hash key, nothing else.
fn kit_purge<'a>(s: &DocStore, id: DocId, needles: &'a Needles) -> DocPurge<'a> {
    DocPurge {
        head: log_head(s, id),
        state: &[],
        changes: Pick::None,
        versions: Pick::None,
        needles,
        sync: None,
        key: [7; 32],
        erase: None,
        elems: None,
        ref_roots: &[],
        live_refs: Default::default(),
        now: 0,
    }
}

/// The host's commit of a pending purge: every pending record, a log row per change record (the
/// purge's own among them) naming its apply position, the purge's rewrites, the kit's purge of
/// its tables; on success the doc is told the generation.
pub(super) fn commit_purge(
    s: &DocStore,
    id: DocId,
    d: &mut NativeDoc,
) -> Result<NativePurged, StoreError> {
    let pending = d.pending_records();
    let positions = d.pending_positions();
    let mut entries = Vec::new();
    let mut changes = Vec::new();
    for at in positions.iter().flatten() {
        let (e, c) = change_rows(4, *at);
        entries.push(e);
        changes.push(c);
    }
    let refs: Vec<&[u8]> = pending.iter().map(Vec::as_slice).collect();
    let needles = Needles::new([&b"nothing-here"[..]], false);
    let purge = kit_purge(s, id, &needles);
    let r = {
        let p = d.pending_purge().expect("control: a purge pending");
        s.commit_native_purge(
            id,
            &NativePurgeWrite {
                entries: &entries,
                changes: &changes,
                records: &refs,
                split: p.split,
                rewrites: &p.rewrites,
                purge: &purge,
                hold: p.hold,
                key: &gk(),
                expected: p.from,
            },
        )
    };
    if let Ok(done) = &r {
        d.committed(done.gen.clone()).unwrap();
    }
    r
}

/// Every row of doc `id` a purge writes: its engine records and generation, its log, change and
/// revert rows, its metadata, hash key and snapshot.
#[derive(Debug, PartialEq)]
struct Held {
    engine: Vec<(u64, Vec<u8>)>,
    gen: Option<NativeGen>,
    log: Vec<((u64, u64), Vec<u8>)>,
    changes: Vec<((u64, u64), Vec<u8>)>,
    reverts: Vec<((u64, u64), Vec<u8>)>,
    meta: Option<Vec<u8>>,
    key: Option<Vec<u8>>,
    snapshot: Option<Vec<u8>>,
}

fn held(s: &DocStore, id: DocId) -> Held {
    let engine = s.native_rows(id, 0).unwrap();
    let gen = s.native_gen(&gk(), id).unwrap();
    let r = s.begin_read().unwrap();
    Held {
        engine,
        gen,
        log: pairs(&r, UPDATES, id),
        changes: pairs(&r, super::history::CHANGES, id),
        reverts: pairs(&r, super::history::REVERTS, id),
        meta: one(&r, DOCS, id),
        key: one(&r, DOC_KEYS, id),
        snapshot: one(&r, SNAPSHOTS, id),
    }
}

/// Doc `id`'s rows of a `(doc, n)` table (none when the table doesn't exist).
fn pairs(
    r: &redb::ReadTransaction,
    t: TableDefinition<'static, (u64, u64), &'static [u8]>,
    id: DocId,
) -> Vec<((u64, u64), Vec<u8>)> {
    match r.open_table(t) {
        Ok(t) => t
            .range((id, 0)..=(id, u64::MAX))
            .unwrap()
            .map(|kv| {
                let (k, v) = kv.unwrap();
                (k.value(), v.value().to_vec())
            })
            .collect(),
        Err(redb::TableError::TableDoesNotExist(_)) => Vec::new(),
        Err(e) => panic!("{e}"),
    }
}

/// Doc `id`'s row of a `doc` table (none when the table doesn't exist).
fn one(
    r: &redb::ReadTransaction,
    t: TableDefinition<'static, u64, &'static [u8]>,
    id: DocId,
) -> Option<Vec<u8>> {
    match r.open_table(t) {
        Ok(t) => t.get(id).unwrap().map(|v| v.value().to_vec()),
        Err(redb::TableError::TableDoesNotExist(_)) => None,
        Err(e) => panic!("{e}"),
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Run `f` under each of `plants` (each planted only when `MPC_NATIVE_PLANT` names it).
fn under_each(plants: &[NativePlant], f: impl FnOnce()) {
    match plants {
        [] => f(),
        [p, rest @ ..] => under(*p, || under_each(rest, f)),
    }
}

/// A stored native doc, two edits committed, the span `SECRET` purged and committed in one
/// transaction: the store holds n + 1 + markers records (n before the purge), the purge's
/// rewrites byte for byte the engine's at their indexes, the pending records at theirs, the
/// generation's bytes its rows'; the doc's pending tail and overlay are empty after the commit;
/// a new store handle's record load gives the text without the span, and no record holds it.
#[test]
fn purge_commits_whole_and_reloads() {
    let t = TmpDir::new("purge-control");
    let (s, id, mut d) = purge_ready(&t);
    let before = s.native_gen(&gk(), id).unwrap().unwrap();
    purge_secret(&mut d);
    let pending = d.pending_records();
    let (rewrites, split) = staged(&d);
    assert!(
        !rewrites.is_empty(),
        "row: the purge's rewrites are pending"
    );
    assert_eq!(split, 1, "row: the purge's record just before its markers");
    let markers = pending.len() - split;
    assert!(markers >= 1, "row: a marker after the purge's record");
    let out = commit_purge(&s, id, &mut d).expect("row: the purge commits");
    assert_eq!(
        out.seqs,
        vec![3],
        "row: one log row, the purge's, after the two"
    );
    assert_eq!(
        out.counts.native_log_rows, 2,
        "row: the kit's purge counted the two log rows before it"
    );
    assert!(out.released.is_empty(), "row: no blob released");
    assert_eq!(
        out.gen.count,
        before.count + 1 + markers as u64,
        "row: n + 1 + markers records"
    );
    let rows = s.native_rows(id, 0).unwrap();
    assert_eq!(rows.len() as u64, out.gen.count, "row: one row per record");
    for (i, b) in &rewrites {
        assert_eq!(
            &rows[*i as usize].1, b,
            "row: record {i} holds the engine's new bytes"
        );
    }
    for (k, r) in pending.iter().enumerate() {
        let i = before.count as usize + k;
        assert_eq!(&rows[i].1, r, "row: record {i} as the engine returned it");
    }
    assert_eq!(
        out.gen.bytes,
        rows.iter().map(|(_, b)| b.len() as u64).sum::<u64>(),
        "row: the generation's bytes are its rows'"
    );
    assert_eq!(
        s.native_gen(&gk(), id).unwrap().as_ref(),
        Some(&out.gen),
        "row: the stored generation"
    );
    assert!(
        d.pending_records().is_empty(),
        "row: the pending tail is empty after the commit"
    );
    assert!(
        d.pending_purge().is_none(),
        "row: no purge pending after the commit"
    );
    drop(d);
    drop(s);
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id);
    assert!(
        back.is_ok(),
        "row: the purged store loads: {:?}",
        back.as_ref().err()
    );
    assert_eq!(
        back.unwrap().text("t").unwrap(),
        WANT,
        "row: the text without the purged span"
    );
    assert!(
        !s.native_rows(id, 0)
            .unwrap()
            .iter()
            .any(|(_, b)| contains(b, b"SECRET")),
        "row: no record holds the purged span"
    );
}

/// Before the commit, the doc's records read a rewritten index as its new bytes (the overlay)
/// while the store still holds the old ones, and the doc encodes its state from them.
/// `MPC_ADAPTER_PLANT=overlay-ignored` (the store's old bytes read instead) fails at the read.
#[test]
fn purge_rewrites_read_from_the_overlay_before_the_commit() {
    under_adapter(AdapterPlant::OverlayIgnored, || {
        let t = TmpDir::new("purge-overlay");
        let (s, id, mut d) = purge_ready(&t);
        let old = s.native_rows(id, 0).unwrap();
        purge_secret(&mut d);
        let (rewrites, _) = staged(&d);
        assert!(
            !rewrites.is_empty(),
            "row: the purge's rewrites are pending"
        );
        let read = d.records_for_tests();
        for (i, b) in &rewrites {
            assert_ne!(&old[*i as usize].1, b, "control: record {i} changed");
            assert_eq!(
                &read[*i as usize], b,
                "row: record {i} reads as its new bytes before the commit"
            );
        }
        assert_eq!(
            s.native_rows(id, 0).unwrap(),
            old,
            "row: the store holds the old bytes until the commit"
        );
        let state = d.encode_state();
        assert!(
            state.is_ok(),
            "row: the doc encodes from its records before the commit: {:?}",
            state.err()
        );
    });
}

/// A purge interrupted at the end of `at` (its transaction dropped, as a process stopped there): a new
/// store handle holds every engine row, the generation row and the kit's rows byte for byte as
/// before the purge, and the doc loads to the text before it.
fn interrupted_row(tag: &str, at: PurgeStep) {
    let t = TmpDir::new(tag);
    let (s, id, mut d) = purge_ready(&t);
    let pre = held(&s, id);
    let pre_text = d.text("t").unwrap();
    purge_secret(&mut d);
    PURGE_INTERRUPT.set(Some(at));
    let r = commit_purge(&s, id, &mut d);
    PURGE_INTERRUPT.set(None);
    drop(d);
    drop(s);
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let post = held(&s, id);
    assert_eq!(
        post.engine, pre.engine,
        "row: every engine row as before the purge"
    );
    assert_eq!(
        post.gen, pre.gen,
        "row: the generation row as before the purge"
    );
    assert_eq!(post.log, pre.log, "row: the log rows as before the purge");
    assert_eq!(
        post.changes, pre.changes,
        "row: the change rows as before the purge"
    );
    assert_eq!(post, pre, "row: every row of the doc as before the purge");
    assert!(
        r.is_err(),
        "row: the interrupted purge is an error: {:?}",
        r.as_ref().map(|p| &p.gen)
    );
    let back = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id);
    assert!(
        back.is_ok(),
        "row: the doc loads: {:?}",
        back.as_ref().err()
    );
    assert_eq!(
        back.unwrap().text("t").unwrap(),
        pre_text,
        "row: the text before the purge"
    );
}

/// Interrupted after the records up to the purge's own: nothing written.
/// `MPC_NATIVE_PLANT=purge-split-after-record` fails at the engine rows.
#[test]
fn purge_interrupted_after_its_record_leaves_nothing() {
    under(NativePlant::PurgeSplitAfterRecord, || {
        interrupted_row("purge-cut-record", PurgeStep::Records);
    });
}

/// Interrupted after the rewrites: nothing written. `MPC_NATIVE_PLANT=purge-split-after-record`
/// and `purge-split-after-rewrites` fail at the engine rows.
#[test]
fn purge_interrupted_after_the_rewrites_leaves_nothing() {
    under_each(
        &[
            NativePlant::PurgeSplitAfterRecord,
            NativePlant::PurgeSplitAfterRewrites,
        ],
        || interrupted_row("purge-cut-rewrites", PurgeStep::Rewrites),
    );
}

/// Interrupted after the markers: nothing written. `MPC_NATIVE_PLANT=purge-split-after-record`,
/// `purge-split-after-rewrites` and `purge-split-after-markers` fail at the engine rows.
#[test]
fn purge_interrupted_after_the_markers_leaves_nothing() {
    under_each(
        &[
            NativePlant::PurgeSplitAfterRecord,
            NativePlant::PurgeSplitAfterRewrites,
            NativePlant::PurgeSplitAfterMarkers,
        ],
        || interrupted_row("purge-cut-markers", PurgeStep::Markers),
    );
}

/// Interrupted after the kit's rows, before the commit: nothing written.
/// `MPC_NATIVE_PLANT=purge-split-after-record`, `purge-split-after-rewrites`,
/// `purge-split-after-markers` and `purge-split-after-kit-rows` fail at the engine rows.
#[test]
fn purge_interrupted_before_the_commit_leaves_nothing() {
    under_each(
        &[
            NativePlant::PurgeSplitAfterRecord,
            NativePlant::PurgeSplitAfterRewrites,
            NativePlant::PurgeSplitAfterMarkers,
            NativePlant::PurgeSplitAfterKitRows,
        ],
        || interrupted_row("purge-cut-commit", PurgeStep::KitRows),
    );
}

/// The purge's one transaction writes in the required order: the pending records up to the purge's
/// own (an edit still pending, then the purge's record), the rewrites in index order, the
/// marker(s), the kit's rows, then the commit; then the doc's release of the purge's store switch
/// (restated for the native engine 0.0.5: the trace was `[.., KitRows, Commit]`).
/// `MPC_NATIVE_PLANT=marker-before-rewrites` fails at the order.
#[test]
fn purge_writes_in_the_ruled_order() {
    under(NativePlant::MarkerBeforeRewrites, || {
        let t = TmpDir::new("purge-order");
        let (s, id, mut d) = purge_ready(&t);
        let n = s.native_gen(&gk(), id).unwrap().unwrap().count;
        d.edit_as(2, &text(0, 0, ">")).unwrap();
        purge_secret(&mut d);
        let pending = d.pending_records().len() as u64;
        let (rewrites, split) = staged(&d);
        let split = split as u64;
        PURGE_TRACE.take();
        let r = commit_purge(&s, id, &mut d);
        let trace = PURGE_TRACE.take();
        let mut want: Vec<Written> = (n..n + split).map(Written::Record).collect();
        want.extend(rewrites.iter().map(|(i, _)| Written::Rewrite(*i)));
        want.extend((n + split..n + pending).map(Written::Marker));
        want.extend([Written::KitRows, Written::Commit, Written::Switched]);
        assert_eq!(trace, want, "row: the purge's writes in the required order");
        assert!(r.is_ok(), "row: the purge commits: {:?}", r.err());
    });
}

/// `purge_doc` on a native doc counts its log rows (`PurgeCounts::native_log_rows`), redacts
/// none (their bytes unchanged), leaves the engine's records to the engine's purge, and writes
/// no state snapshot. `MPC_NATIVE_PLANT=native-rows-redacted` fails at the count,
/// `native-snapshot-written` at the snapshot.
#[test]
fn purge_doc_counts_native_log_rows_and_writes_no_snapshot() {
    under_each(
        &[
            NativePlant::NativeRowsRedacted,
            NativePlant::NativeSnapshotWritten,
        ],
        || {
            let t = TmpDir::new("purge-doc");
            let (s, id, mut d) = purge_ready(&t);
            d.edit_as(3, &text(0, 0, ">")).unwrap();
            commit_pending(&s, id, &mut d);
            let before = held(&s, id);
            assert_eq!(before.log.len(), 3, "control: three native log rows");
            let needles = Needles::new([&b"nothing-here"[..]], false);
            let p = kit_purge(&s, id, &needles);
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.purge_doc(id, &p)));
            let c = match r {
                Ok(Ok((c, _))) => c,
                Ok(Err(e)) => panic!("row: purge_doc on a native doc: {e:?}"),
                Err(_) => panic!("row: purge_doc on a native doc failed outright"),
            };
            assert_eq!(c.native_log_rows, 3, "row: every native log row counted");
            assert_eq!(c.log_entries, 0, "row: no native log row redacted");
            let after = held(&s, id);
            assert_eq!(
                after.log, before.log,
                "row: the native log rows' bytes unchanged"
            );
            assert_eq!(
                after.engine, before.engine,
                "row: the engine's records untouched"
            );
            assert_eq!(
                after.snapshot, None,
                "row: no state snapshot for a native doc"
            );
        },
    );
}

/// A purge while another live instance holds the doc (a second load from the store, then a
/// copy of the purging instance's records) is refused, `MPC-E523` `purge_doc_open`, with nothing
/// written and the purge still pending; the purging instance alone then purges.
/// `MPC_NATIVE_PLANT=open-check-skipped` fails at the refusal.
#[test]
fn purge_of_a_doc_open_elsewhere_is_refused() {
    under(NativePlant::OpenCheckSkipped, || {
        let t = TmpDir::new("purge-open");
        let (s, id, mut d) = purge_ready(&t);
        let other = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).unwrap();
        purge_secret(&mut d);
        let before = held(&s, id);
        let e = commit_purge(&s, id, &mut d).err();
        assert_eq!(
            e,
            Some(StoreError::PurgeDocOpen { doc: id }),
            "row: refused while another instance holds the doc"
        );
        assert_eq!(e.unwrap().report().id(), "MPC-E523", "row: MPC-E523");
        assert_eq!(held(&s, id), before, "row: nothing written");
        assert!(d.pending_purge().is_some(), "row: the purge stays pending");
        drop(other);
        let copy = d.reload();
        assert!(
            copy.is_ok(),
            "row: a copy of the purging instance's records loads: {:?}",
            copy.as_ref().err()
        );
        let e = commit_purge(&s, id, &mut d).err();
        assert_eq!(
            e,
            Some(StoreError::PurgeDocOpen { doc: id }),
            "row: a copy of its records holds the doc too"
        );
        assert_eq!(held(&s, id), before, "row: nothing written");
        drop(copy);
        let r = commit_purge(&s, id, &mut d);
        assert!(
            r.is_ok(),
            "row: the purging instance alone purges: {:?}",
            r.err()
        );
        assert_eq!(d.text("t").unwrap(), WANT, "control: the purged text");
    });
}

/// A native commit naming a generation other than the store's (each of the three appends: a
/// change's commit, an outside save's, a purge's), as an instance out of step with its store
/// would (a grouped rollback dropped commits it counts): refused inside the transaction,
/// `MPC-E508` `log_moved` at the record counts; every row of the doc byte for byte as before;
/// and the same commit naming the generation the store holds lands. Plant
/// `native-append-ignores-gen` (`MPC_BETA_PLANT`) caught at the refusal.
#[test]
fn a_native_commit_on_a_stale_generation_is_refused() {
    let mut exercised = 0;
    for arm in ["changes", "disk", "purge"] {
        let t = TmpDir::new(&format!("stale-{arm}"));
        let (s, id, mut d) = stored(&t);
        let stale = d.stored_gen().expect("control: a stored doc");
        d.edit_as(2, &text(0, 0, "one\n")).unwrap();
        let moved = commit_pending(&s, id, &mut d);
        assert_ne!(
            moved, stale,
            "control: {arm}: the commit moved the store's generation"
        );
        // the next change, pending on `moved`
        if arm == "purge" {
            d.purge(4, &[("t", 0..3)]).unwrap();
        } else {
            d.edit_as(3, &text(4, 4, "two\n")).unwrap();
        }
        let pending = d.pending_records();
        let refs: Vec<&[u8]> = pending.iter().map(Vec::as_slice).collect();
        let mut entries = Vec::new();
        let mut changes = Vec::new();
        for at in d.pending_positions().into_iter().flatten() {
            let (e, c) = change_rows(4, at);
            entries.push(e);
            changes.push(c);
        }
        let before = held(&s, id);
        let commit = |expected: &NativeGen| -> Result<NativeGen, StoreError> {
            match arm {
                "changes" => s
                    .commit_native_changes(&gk(), id, expected, &entries, &changes, &[], &refs)
                    .map(|(_, g)| g),
                "disk" => {
                    let first = log_head(&s, id) + 1;
                    let synced = SyncState {
                        hash: vec![1; 32],
                        seq: first,
                        state: Vec::new(),
                    };
                    s.commit_disk_native(
                        id,
                        first,
                        &entries,
                        &changes,
                        &[],
                        &s.meta(id).unwrap(),
                        &synced,
                        &gk(),
                        expected,
                        &refs,
                    )
                    .map(|(_, g)| g.expect("control: the disk commit wrote records"))
                }
                _ => {
                    let needles = Needles::new([&b"nothing-here"[..]], false);
                    let purge = kit_purge(&s, id, &needles);
                    let p = d.pending_purge().expect("control: a purge pending");
                    s.commit_native_purge(
                        id,
                        &NativePurgeWrite {
                            entries: &entries,
                            changes: &changes,
                            records: &refs,
                            split: p.split,
                            rewrites: &p.rewrites,
                            purge: &purge,
                            hold: p.hold,
                            key: &gk(),
                            expected,
                        },
                    )
                    .map(|done| done.gen)
                }
            }
        };
        let r = commit(&stale);
        println!(
            "STALE-ROW {arm}: {:?}",
            r.as_ref()
                .map(|g| g.count)
                .map_err(|e| e.report().id().to_owned())
        );
        assert_eq!(
            r.as_ref().err(),
            Some(&StoreError::LogMoved(id, stale.count, moved.count)),
            "row: {arm}: a commit naming a stale generation is refused log_moved"
        );
        assert_eq!(
            r.unwrap_err().report().id(),
            "MPC-E508",
            "row: {arm}: MPC-E508"
        );
        assert_eq!(
            held(&s, id),
            before,
            "row: {arm}: every row of the doc is byte for byte as before"
        );
        let landed = commit(&moved);
        let gen = landed.unwrap_or_else(|e| {
            panic!("row: {arm}: the commit naming the store's generation lands: {e}")
        });
        assert_eq!(
            gen.count,
            moved.count + pending.len() as u64,
            "row: {arm}: it wrote every pending record"
        );
        d.committed(gen).unwrap();
        assert!(
            d.pending_records().is_empty(),
            "row: {arm}: the doc's tail is written"
        );
        exercised += 1;
    }
    assert_eq!(exercised, 3, "control: every arm ran");
}

/// The adapter told a commit wrote a generation out of step with what it holds (another
/// generation, or a count other than the old one's plus its pending records): refused, typed,
/// with its tail and the generation it last saw unchanged; the generation the commit really
/// wrote is then taken. Plant `committed-count-unchecked` (`MPC_BETA_PLANT`) caught at the
/// refusal.
#[test]
fn an_out_of_step_commit_is_refused_by_the_doc() {
    let t = TmpDir::new("out-of-step");
    let (s, id, mut d) = stored(&t);
    d.edit_as(2, &text(0, 0, "one\n")).unwrap();
    let from = d.stored_gen().expect("control: a stored doc");
    let pending = d.pending_records().len() as u64;
    assert!(pending > 0, "control: the edit is pending");
    let mut exercised = 0;
    for (what, bogus) in [
        (
            "a count past the pending records",
            NativeGen {
                count: from.count + pending + 1,
                ..from.clone()
            },
        ),
        (
            "a count short of them",
            NativeGen {
                count: from.count + pending - 1,
                ..from.clone()
            },
        ),
        (
            "another generation",
            NativeGen {
                gen: from.gen + 1,
                count: from.count + pending,
                ..from.clone()
            },
        ),
    ] {
        let r = d.committed(bogus);
        assert!(
            matches!(&r, Err(crate::doc::DocError::Malformed(m)) if m.contains("out of step")),
            "row: {what}: refused, out of step: {r:?}"
        );
        assert_eq!(
            d.pending_records().len() as u64,
            pending,
            "row: {what}: the tail is kept"
        );
        assert_eq!(
            d.stored_gen().as_ref(),
            Some(&from),
            "row: {what}: the generation the doc last saw is kept"
        );
        exercised += 1;
    }
    assert_eq!(exercised, 3, "control: every arm ran");
    let gen = commit_pending(&s, id, &mut d);
    assert_eq!(
        gen.count,
        from.count + pending,
        "row: the commit's own generation is taken"
    );
}

/// A reloaded doc takes an edit and a purge, and reloads again, with no `MPCE-E580`: the record
/// a single-writer load returns for writing (the engine's `LoadReport::stable_record`, the S it
/// lifted when the store's latest stable-point record was behind its head) is written before any
/// other. Two arms, each a doc created and edited: reloaded as it is (nothing to lift), and
/// reloaded after a commit whose stable-point record wasn't kept (a torn commit: the reload
/// lifts S and writes its record). Each: the reload, an edit and its commit, a purge and its
/// commit, a reload; every step Ok and the text as written. Premise first: the reload lifts S
/// exactly in the torn arm. `MPC_ADAPTER_PLANT=open-stable-not-written` (the lift's record not
/// written) fails the torn arm at its edit.
#[test]
fn a_reloaded_doc_edits_purges_and_reloads_with_no_e580() {
    under_adapter(AdapterPlant::OpenStableNotWritten, || {
        for torn in [false, true] {
            let t = TmpDir::new(if torn { "reload-torn" } else { "reload-plain" });
            let (s, id, mut d) = purge_ready(&t);
            if torn {
                drop_next_s_record();
                let end = d.text("t").unwrap().len();
                d.edit_as(3, &text(end, end, "torn\n")).unwrap();
                commit_pending(&s, id, &mut d);
            }
            let written = d.text("t").unwrap();
            drop(d);
            let (key, store_secret) = keys(0);
            let lifted = lifts();
            let r = NativeDoc::from_store(&S, key, store_secret.clone(), s.clone(), id);
            let mut d = r.unwrap_or_else(|e| panic!("row: the reload opens (torn {torn}): {e:?}"));
            assert_eq!(
                lifts() - lifted,
                u64::from(torn),
                "premise: the reload lifts S exactly after the torn commit (torn {torn})"
            );
            assert_eq!(d.text("t").unwrap(), written, "row: the reloaded text");
            let end = written.len();
            let e = d.edit_as(2, &text(end, end, "tail\n"));
            assert!(
                e.is_ok(),
                "row: the edit after the reload is taken, no MPCE-E580 (torn {torn}): {e:?}"
            );
            commit_pending(&s, id, &mut d);
            let at = d.text("t").unwrap().find("SECRET").unwrap();
            let p = d.purge(4, &[("t", at..at + "SECRET".len())]);
            assert!(
                p.is_ok(),
                "row: the purge after the reload is taken, no MPCE-E580 (torn {torn}): {p:?}"
            );
            let c = commit_purge(&s, id, &mut d);
            assert!(
                c.is_ok(),
                "row: the purge commits (torn {torn}): {:?}",
                c.as_ref().err()
            );
            let want = d.text("t").unwrap();
            assert!(!want.contains("SECRET"), "row: the span is purged");
            drop(d);
            let back = NativeDoc::from_store(&S, key, store_secret, s.clone(), id);
            let back = back.unwrap_or_else(|e| {
                panic!("row: the reload after the purge opens (torn {torn}): {e:?}")
            });
            assert_eq!(
                back.text("t").unwrap(),
                want,
                "row: the text after the purge"
            );
            println!("RELOAD-ROW torn={torn} ok");
        }
    });
}
