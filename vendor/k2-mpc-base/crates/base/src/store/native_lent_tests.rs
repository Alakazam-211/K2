//! Rows of the lent record reads (feature `native`): each of the adapter's record sources gives
//! the native engine the records it holds in memory lent, without a copy, and the same bytes as
//! its copied read; a record only the store holds is read from the store, owned. The engine
//! reads a doc's last record this way on every edit, so a source that lends spares that copy.
//!
//! Plants (`MPC_ADAPTER_PLANT`, the adapter's), each a source that copies as one that doesn't lend
//! does, caught alone by its own row at its `row:` assert:
//! - `read-cow-default-on-records`: the in-memory records' row;
//! - `read-cow-default-on-stored-records`: the stored records' row;
//! - `read-cow-default-on-pinned`: the load's and cut's records' row;
//! - `read-cow-default-on-backing`: the doc's records' row.
//!
//! The sources that read through another (a load's and a cut's records, and the doc's) are held
//! to lend wherever the one they read through lends, so each plant fails only its own row.

use super::native_tests::{commit_pending, single, stored, text, TmpDir};
use crate::engine::adapter_plant::{under as under_adapter, AdapterPlant};
use crate::engine::EngineDoc as _;
use crate::engine::{Lent, LentVia, NativeDoc};

/// A doc no store holds, with three edits.
fn in_memory() -> NativeDoc {
    let mut d = single(0);
    d.edit_as(2, &text(0, 0, "keep SECRET keep\n")).unwrap();
    d.edit_as(3, &text(17, 17, "more\n")).unwrap();
    d.edit_as(2, &text(0, 0, "top\n")).unwrap();
    d
}

/// A stored doc with two edits committed, then an edit and a purge pending: its records are the
/// store's generation, a pending purge's rewrites of some of them, and a pending tail.
fn stored_pending(t: &TmpDir) -> NativeDoc {
    let (s, id, mut d) = stored(t);
    d.edit_as(2, &text(0, 0, "keep SECRET keep\n")).unwrap();
    d.edit_as(3, &text(17, 17, "more\n")).unwrap();
    commit_pending(&s, id, &mut d);
    d.edit_as(2, &text(0, 0, "top\n")).unwrap();
    let at = d.text("t").unwrap().find("SECRET").unwrap();
    d.purge(4, &[("t", at..at + "SECRET".len())]).unwrap();
    d
}

/// Every record of `d` as `via` gives it, each with the same bytes on both reads.
fn every(d: &NativeDoc, via: LentVia) -> Vec<Lent> {
    let mut out = Vec::new();
    while let Some(l) = d.lent_for_tests(via, out.len() as u64) {
        assert_eq!(
            l.bytes,
            l.read,
            "row: record {} reads the same bytes lent and copied ({via:?})",
            out.len()
        );
        out.push(l);
    }
    assert!(
        out.len() >= 4,
        "control: the doc has records ({via:?}: {})",
        out.len()
    );
    out
}

/// The shape a stored doc's records must have for its rows to say anything: some records only
/// the store holds, some a pending purge's rewrite, some the pending tail's.
fn control_stored(d: &NativeDoc, got: &[Lent]) {
    let count = d.stored_gen().expect("control: a stored doc").count;
    let rewrites = d
        .pending_purge()
        .expect("control: a purge pending")
        .rewrites
        .len();
    assert!(rewrites > 0, "control: the purge rewrote a stored record");
    assert!(
        (got.len() as u64) > count,
        "control: a pending tail ({} records, {count} stored)",
        got.len()
    );
    let only_stored = got.iter().filter(|l| !l.held).count();
    assert!(only_stored > 0, "control: records only the store holds");
}

/// The in-memory records lend every record, from where they hold it. With
/// `MPC_ADAPTER_PLANT=read-cow-default-on-records` they copy each: the row fails at its lent assert.
#[test]
fn in_memory_records_lend_every_record() {
    under_adapter(AdapterPlant::ReadCowDefaultOnRecords, || {
        let d = in_memory();
        for (i, l) in every(&d, LentVia::Records).iter().enumerate() {
            assert!(l.held, "control: record {i} is in memory");
            assert!(
                l.lent && l.in_place,
                "row: record {i} is lent in place, not copied: {l:?}"
            );
        }
    });
}

/// A stored doc's records lend its pending tail and a pending purge's rewrites, from where
/// they hold them, and read a record only the store holds from the store. With
/// `MPC_ADAPTER_PLANT=read-cow-default-on-stored-records` they copy the ones they hold: the row
/// fails at its lent assert.
#[test]
fn stored_records_lend_their_pending_tail_and_rewrites() {
    under_adapter(AdapterPlant::ReadCowDefaultOnStoredRecords, || {
        let t = TmpDir::new("lent-stored");
        let d = stored_pending(&t);
        let got = every(&d, LentVia::StoredRecords);
        control_stored(&d, &got);
        for (i, l) in got.iter().enumerate() {
            if l.held {
                assert!(
                    l.lent && l.in_place,
                    "row: record {i}, held in memory, is lent in place: {l:?}"
                );
            } else {
                assert!(
                    !l.lent,
                    "control: record {i}, only the store's, is read owned"
                );
            }
        }
    });
}

/// A load's or a cut's records lend what the doc holds in memory: a stored doc's pending tail and
/// rewrites read through the store's snapshot, and a doc no store holds as its records lend
/// them. With `MPC_ADAPTER_PLANT=read-cow-default-on-pinned` they copy them: the row fails at its
/// lent assert.
#[test]
fn a_loads_records_lend_what_the_doc_holds_in_memory() {
    under_adapter(AdapterPlant::ReadCowDefaultOnPinned, || {
        let t = TmpDir::new("lent-pinned");
        let d = stored_pending(&t);
        let got = every(&d, LentVia::Pinned);
        control_stored(&d, &got);
        for (i, l) in got.iter().enumerate() {
            if l.held {
                assert!(
                    l.lent && l.in_place,
                    "row: stored doc record {i}, held in memory, is lent in place: {l:?}"
                );
            } else {
                assert!(
                    !l.lent,
                    "control: stored doc record {i}, only the store's, is read owned"
                );
            }
        }
        let m = in_memory();
        for (i, l) in every(&m, LentVia::Pinned).iter().enumerate() {
            let inner = l.inner.expect("control: the doc's records were read");
            assert!(
                l.lent == inner && (!l.lent || l.in_place),
                "row: in-memory doc record {i} is lent as the doc's records lend it: {l:?}"
            );
        }
    });
}

/// A doc's records lend a record wherever their variant (in memory, or the store's with its
/// pending records) lends it, from the same place. With
/// `MPC_ADAPTER_PLANT=read-cow-default-on-backing` they copy it: the row fails at its lent assert.
#[test]
fn a_docs_records_lend_what_their_variant_lends() {
    under_adapter(AdapterPlant::ReadCowDefaultOnBacking, || {
        let t = TmpDir::new("lent-backing");
        let s = stored_pending(&t);
        let m = in_memory();
        for (what, d) in [("stored", &s), ("in-memory", &m)] {
            let got = every(d, LentVia::Backing);
            assert!(
                got.iter().any(|l| l.held),
                "control: the {what} doc holds records in memory"
            );
            for (i, l) in got.iter().enumerate() {
                let inner = l.inner.expect("control: the variant was read");
                assert!(
                    l.lent == inner && (!l.lent || l.in_place),
                    "row: {what} doc record {i} is lent as its variant lends it: {l:?}"
                );
            }
        }
    });
}
