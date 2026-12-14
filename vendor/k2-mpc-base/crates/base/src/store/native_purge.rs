//! A native doc's purge, written whole (feature `native`): the engine's purge returns its own
//! record (at the end of the doc's records), every earlier record that held the erased content
//! with new bytes, in index order, and one or more markers after its record. The host writes
//! them with its own rows in **one** transaction ([`super::DocStore::commit_native_purge`]):
//!
//! 1. the pending records up to the purge's own, in order;
//! 2. the rewrites, in index order, over the records the store holds (each replaces its row;
//!    the generation's bytes follow; an index past the generation is refused);
//! 3. the marker(s) after the purge's record (and any record after them);
//! 4. the kit's rows: the log and change rows of the pending changes (the purge's own among
//!    them), the purge of the kit's tables ([`super::DocPurge`]: a native doc's log rows are
//!    counted, never redacted, and it gets no snapshot) and the blob references;
//! 5. the commit.
//!
//! This is the engine's purge contract for a transactional host: the purge's new generation (its
//! record, rewrites and markers) written in place inside ONE transaction, never in place outside
//! one. The transaction is begun as a barrier, so it is durable at its commit; only then does the
//! doc release the purge's store switch (`NativeDoc::committed`), and until then the engine
//! refuses the doc's head-changing calls (`MPCE-E584`): no change can join a generation that
//! isn't durable yet. A commit that fails leaves the switch with the doc's engine, which the
//! host drops (the session loads the doc again from its store, which opens ready for edits).
//!
//! A process stopped before the commit leaves every row as it was: the engine refuses a store holding a
//! marker without its rewrites, or rewrites without their marker past a record's first rewrite,
//! so the store backend must make them atomic, and redb's one transaction does.
//!
//! The purge is refused while a live instance other than the purging one holds the doc open
//! ([`StoreError::PurgeDocOpen`], nothing written): that instance would still hold the purged
//! content in memory. Each live instance's record source holds the doc's
//! [`super::OpenMark`], and a copy of its records shares it; the check runs under the lock the
//! marks are given out under, held until the commit, so an instance opened meanwhile reads the
//! purged store.

use std::sync::Arc;

use redb::ReadableTable;

use super::blob::PurgedBlob;
use super::history::NewChange;
use super::native::{
    dec_gen, enc_gen, planted, put_record, GensKey, NativeGen, NativePlant, OpenMark, NATIVE_GENS,
    NATIVE_RECORDS,
};
use super::purge::{purge_in, PurgeCounts};
use super::{DocId, DocPurge, DocStore, LogEntry, Seq, StoreError, Wtx};

/// What a native doc's purge writes ([`DocStore::commit_native_purge`]).
pub(crate) struct NativePurgeWrite<'a> {
    /// The log rows of the pending change records, the purge's own among them: one entry per
    /// change record, naming its apply position.
    pub entries: &'a [LogEntry],
    /// Each entry's change row.
    pub changes: &'a [NewChange],
    /// Every pending record, in order: the records up to the purge's own, then its marker(s)
    /// (and any record after them).
    pub records: &'a [&'a [u8]],
    /// Where the purge's marker(s) start in `records` (the purge's own record is just before).
    pub split: usize,
    /// The earlier records the store holds, with their new bytes, by index, in index order.
    pub rewrites: &'a [(u64, &'a [u8])],
    /// The purge of the kit's tables.
    pub purge: &'a DocPurge<'a>,
    /// The purging instance's hold on the doc: the purge is refused while another holds it.
    pub hold: &'a Arc<OpenMark>,
    /// The key the doc's generation row is sealed with.
    pub key: &'a GensKey,
    /// The generation the purging instance last saw the store hold: the purge's records and
    /// rewrites are made on it. A generation row that moved since refuses the purge inside its
    /// transaction, nothing written ([`StoreError::LogMoved`] at the record counts).
    pub expected: &'a NativeGen,
}

/// What a native doc's purge wrote.
pub(crate) struct NativePurged {
    /// The log positions of the entries.
    pub seqs: Vec<Seq>,
    /// The generation the store now holds.
    pub gen: NativeGen,
    /// What the purge of the kit's tables did.
    pub counts: PurgeCounts,
    /// The blobs no record of the doc names any more ([`DocStore::purge_doc`]'s).
    pub released: Vec<PurgedBlob>,
}

/// The steps of a native purge's write, each one's end a point a test may interrupt it at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum PurgeStep {
    /// The pending records up to the purge's own.
    Records,
    /// The rewrites of earlier records.
    Rewrites,
    /// The marker(s).
    Markers,
    /// The kit's rows (the last step before the commit).
    KitRows,
}

/// One write of a native purge's transaction, in a test build's trace of it.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written {
    /// A pending record at its index (the purge's own among them).
    Record(u64),
    /// An earlier record's new bytes at its index.
    Rewrite(u64),
    /// A marker (or a record after it) at its index.
    Marker(u64),
    /// The kit's rows.
    KitRows,
    /// The commit.
    Commit,
    /// The doc released the engine's store switch for the purge (the adapter's step, after
    /// the commit: `NativeDoc::committed`).
    Switched,
}

#[cfg(test)]
thread_local! {
    /// Test builds only: the writes of this thread's native purges, in order.
    pub(crate) static PURGE_TRACE: std::cell::RefCell<Vec<Written>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Test builds only: interrupt this thread's next native purge at the end of this step (an
    /// error, the transaction dropped), as a process stopped there would.
    pub(crate) static PURGE_INTERRUPT: std::cell::Cell<Option<PurgeStep>> =
        const { std::cell::Cell::new(None) };
}

/// Note a write in this thread's trace (test builds only).
#[cfg(test)]
fn wrote(w: Written) {
    PURGE_TRACE.with(|t| t.borrow_mut().push(w));
}

impl DocStore {
    /// Doc `id`'s purge, as `p` says, in one transaction (module docs). Refused with
    /// [`StoreError::PurgeDocOpen`] while a live instance other than the purging one holds the
    /// doc, before anything is written; refused as damage when the doc holds no engine store,
    /// when a rewrite isn't of a record the store holds or the rewrites aren't in index order,
    /// and when the split isn't inside the records.
    pub(crate) fn commit_native_purge(
        &self,
        id: DocId,
        p: &NativePurgeWrite<'_>,
    ) -> Result<NativePurged, StoreError> {
        // held until the commit: an instance that opens the doc meanwhile waits for its mark,
        // then reads the purged store
        let open = self
            .native_open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let held = open.get(&id).and_then(std::sync::Weak::upgrade);
        if !held.as_ref().is_some_and(|m| Arc::ptr_eq(m, p.hold)) {
            return Err(StoreError::Corrupt(
                "a native purge by an instance that doesn't hold the doc",
            ));
        }
        drop(held);
        // the purging instance's own hold is one
        if Arc::strong_count(p.hold) > 1 && !planted(NativePlant::OpenCheckSkipped) {
            return Err(StoreError::PurgeDocOpen { doc: id });
        }
        if p.split == 0 || p.split > p.records.len() {
            return Err(StoreError::Corrupt(
                "a native purge's split outside its records",
            ));
        }
        // a full barrier (grouped commits, `group.rs`)
        let mut w = self.begin_barrier("purge")?;
        let mut g = match w.open_table(NATIVE_GENS)?.get(id)? {
            Some(v) => dec_gen(p.key, id, v.value())?,
            None => {
                return Err(StoreError::Corrupt(
                    "a native purge of a doc with no engine store",
                ))
            }
        };
        if *p.expected != g && !crate::beta_plant::planted("native-append-ignores-gen") {
            return Err(StoreError::LogMoved(id, p.expected.count, g.count));
        }
        let held_count = g.count;
        let (upto, after) = p.records.split_at(p.split);
        put_records(&w, id, &mut g, upto, false)?;
        w = self.purge_step(w, PurgeStep::Records)?;
        let order = if planted(NativePlant::MarkerBeforeRewrites) {
            [PurgeStep::Markers, PurgeStep::Rewrites]
        } else {
            [PurgeStep::Rewrites, PurgeStep::Markers]
        };
        for step in order {
            match step {
                PurgeStep::Rewrites => put_rewrites(&w, id, &mut g, held_count, p.rewrites)?,
                _ => put_records(&w, id, &mut g, after, true)?,
            }
            w = self.purge_step(w, step)?;
        }
        w.open_table(NATIVE_GENS)?
            .insert(id, enc_gen(p.key, id, &g).as_slice())?;
        let seqs = self.kit_rows_in(&w, id, p.entries, p.changes, &[], &[], None)?;
        let counts = purge_in(&w, id, p.purge)?;
        let released = super::blob_refs::recompute_in(
            &w,
            id,
            p.purge.ref_roots,
            &p.purge.live_refs,
            p.purge.now,
        )?;
        #[cfg(test)]
        wrote(Written::KitRows);
        w = self.purge_step(w, PurgeStep::KitRows)?;
        w.commit()?;
        #[cfg(test)]
        wrote(Written::Commit);
        drop(open);
        Ok(NativePurged {
            seqs,
            gen: g,
            counts,
            released,
        })
    }

    /// The end of a native purge's `step`: a test build's interruption there, and the planted
    /// split commits.
    fn purge_step<'s>(&'s self, w: Wtx<'s>, step: PurgeStep) -> Result<Wtx<'s>, StoreError> {
        let split = match step {
            PurgeStep::Records => NativePlant::PurgeSplitAfterRecord,
            PurgeStep::Rewrites => NativePlant::PurgeSplitAfterRewrites,
            PurgeStep::Markers => NativePlant::PurgeSplitAfterMarkers,
            PurgeStep::KitRows => NativePlant::PurgeSplitAfterKitRows,
        };
        let w = if planted(split) {
            // the plant: what is written so far commits on its own
            w.commit()?;
            self.begin_write()?
        } else {
            w
        };
        #[cfg(test)]
        if PURGE_INTERRUPT.with(std::cell::Cell::get) == Some(step) {
            return Err(StoreError::Corrupt("test: a native purge interrupted"));
        }
        Ok(w)
    }
}

/// Append `records` to generation `g` of doc `id`, in order (its count and bytes with them);
/// `markers`: the purge's marker(s) and any record after them (a test build's trace tells them
/// apart).
#[cfg_attr(not(test), allow(unused_variables))]
fn put_records(
    w: &redb::WriteTransaction,
    id: DocId,
    g: &mut NativeGen,
    records: &[&[u8]],
    markers: bool,
) -> Result<(), StoreError> {
    for r in records {
        put_record(w, id, g.gen, g.count, r)?;
        #[cfg(test)]
        wrote(if markers {
            Written::Marker(g.count)
        } else {
            Written::Record(g.count)
        });
        g.count += 1;
        g.bytes += r.len() as u64;
    }
    Ok(())
}

/// Replace records of generation `g` of doc `id` by their new bytes, in index order (its bytes
/// with them, and its cut bytes for a record its first write held): each must be one of the
/// `held` records the store held before the purge.
fn put_rewrites(
    w: &redb::WriteTransaction,
    id: DocId,
    g: &mut NativeGen,
    held: u64,
    rewrites: &[(u64, &[u8])],
) -> Result<(), StoreError> {
    let mut last = None;
    for &(i, bytes) in rewrites {
        if i >= held {
            return Err(StoreError::Corrupt(
                "a native purge's rewrite past the engine store's generation",
            ));
        }
        if last.is_some_and(|l| l >= i) {
            return Err(StoreError::Corrupt(
                "a native purge's rewrites out of index order",
            ));
        }
        last = Some(i);
        let old = {
            let t = w.open_table(NATIVE_RECORDS)?;
            let v = t.get((id, g.gen, i))?;
            v.map(|v| v.value().len() as u64)
        };
        let old = old.ok_or(StoreError::Corrupt(
            "a native purge's rewrite of a record the store doesn't hold",
        ))?;
        put_record(w, id, g.gen, i, bytes)?;
        #[cfg(test)]
        wrote(Written::Rewrite(i));
        g.bytes = g.bytes.saturating_sub(old) + bytes.len() as u64;
        if i < g.cut_count {
            // a record the generation's first write held: the cut figures follow its bytes
            g.cut_bytes = g.cut_bytes.saturating_sub(old) + bytes.len() as u64;
        }
    }
    Ok(())
}
