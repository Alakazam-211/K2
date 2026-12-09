//! A native doc's cut, written whole (feature `native`): the engine's cut of the doc gives the
//! records of a new generation (its header, its checkpoint and the checkpoint's parts, the S
//! record the cut keeps, then the records the doc took since its fork, sealed again for their
//! new indices), and the store switches the doc to it in **one** transaction
//! ([`super::DocStore::commit_native_cut`]):
//!
//! 1. the new generation's records, at indices from 0, under the next generation number;
//! 2. the old generation's rows removed, every one of them, and the kit's log of the doc
//!    trimmed to its newest [`NATIVE_LOG_KEPT`] rows (its positions and authors are all a
//!    session reads of it: a native doc's history and blame read its change rows, which stay);
//! 3. the generation row switched to the new one (its count, bytes, the cut's position, its cut
//!    figures (every record so far is the cut's, so the count and bytes again) and the writer's
//!    config, which the cut keeps);
//! 4. the commit.
//!
//! A stop before the commit leaves every row as it was: the doc loads from its old generation,
//! which holds the same changes. The kit's other rows (the change rows, provenance, the
//! revert records) are never touched: a cut folds only the engine's records and the log's
//! older rows.
//!
//! The cut is refused while a live instance other than the cutting one holds the doc open
//! ([`StoreError::CutDocOpen`], nothing written): that instance reads the old generation's rows.
//! The check runs under the lock the marks are given out under, held until the commit, so an
//! instance opened meanwhile reads the new generation.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use redb::ReadableTable;

use super::native::{
    dec_gen, enc_gen, header_nonce, planted, put_record, GensKey, NativeGen, NativePlant, OpenMark,
    NATIVE_GENS, NATIVE_LOG_KEPT, NATIVE_NONCES, NATIVE_RECORDS, NO_HEADER,
};
use super::{DocId, DocStore, StoreError, Wtx};

/// What a native doc's cut writes ([`DocStore::commit_native_cut`]).
pub(crate) struct NativeCutWrite<'a> {
    /// The generation the cut was made from, as the cutting instance read it: the store's must
    /// still be this one.
    pub from: &'a NativeGen,
    /// The new generation's records, in order: the engine's `Cut::records`, then the records
    /// its adoption sealed again (`CutAdopted::resealed`).
    pub records: &'a [&'a [u8]],
    /// The apply position the cut stands for (`Cut::at`).
    pub base: u64,
    /// The cutting instance's hold on the doc: the cut is refused while another holds it.
    pub hold: &'a Arc<OpenMark>,
    /// The key the doc's generation row is sealed with.
    pub key: &'a GensKey,
}

/// The steps of a native cut's write, each one's end a point a test may interrupt it at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum CutStep {
    /// The new generation's records.
    NewRecords,
    /// The old generation's rows removed.
    OldRows,
    /// The generation row switched (the last step before the commit).
    Switch,
}

/// One step of a native cut's switch, in a test build's trace of it ([`CUT_TRACE`]): the store's
/// commit of the new generation, and the doc's release of the engine's store switch after it.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CutWritten {
    /// A new doc's first generation committed ([`DocStore::put_native_store`]).
    FirstGeneration,
    /// A cut's new generation committed ([`DocStore::commit_native_cut`]).
    Commit,
    /// The doc released the engine's store switch for the cut (the adapter's step, after the
    /// commit: `NativeDoc::cut`, `NativeDoc::new_stored`).
    Switched,
}

#[cfg(test)]
thread_local! {
    /// Test builds only: this thread's native cuts' commits and switch releases, in order.
    pub(crate) static CUT_TRACE: std::cell::RefCell<Vec<CutWritten>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Test builds only: interrupt this thread's next native cut at the end of this step (an
    /// error, the transaction dropped), as a stop there would.
    pub(crate) static CUT_INTERRUPT: std::cell::Cell<Option<CutStep>> =
        const { std::cell::Cell::new(None) };
    /// Test builds only: this thread's native cuts delete with the store library's `retain_in`,
    /// as the kit did before v0.24 (the rows comparing the two ways' rows).
    pub(crate) static CUT_RETAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl DocStore {
    /// Whether a live instance other than the one holding `hold` holds doc `id` open: `hold`
    /// is the asking instance's mark, the doc's one ([`DocStore::hold_native`]), and its other
    /// holders are the other live instances (and copies of their records). A `hold` that isn't
    /// the doc's mark counts as another's.
    pub(crate) fn native_open_elsewhere(&self, id: DocId, hold: &Arc<OpenMark>) -> bool {
        let open = self
            .native_open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        open_elsewhere(&open, id, hold)
    }

    /// Doc `id`'s cut, as `c` says, in one transaction (module docs); returns the generation
    /// the store now holds. Refused with [`StoreError::CutDocOpen`] while a live instance other
    /// than the cutting one holds the doc, before anything is written; refused as damage when
    /// the doc holds no engine store, when its generation isn't `c.from`, and when the new
    /// records don't begin with the engine's header of the doc's own nonce.
    pub(crate) fn commit_native_cut(
        &self,
        id: DocId,
        c: &NativeCutWrite<'_>,
    ) -> Result<NativeGen, StoreError> {
        // held until the commit: an instance that opens the doc meanwhile waits for its mark,
        // then reads the new generation
        let open = self
            .native_open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if open_elsewhere(&open, id, c.hold) {
            return Err(StoreError::CutDocOpen { doc: id });
        }
        let nonce = c
            .records
            .first()
            .and_then(|h| header_nonce(h))
            .ok_or(StoreError::Corrupt(NO_HEADER))?;
        // a barrier: the commits grouped before the cut are durable with it, and the old
        // generation's pages are freed by a commit that waits (grouped commits, `group.rs`)
        let mut w = self.begin_barrier("cut")?;
        let old = match w.open_table(NATIVE_GENS)?.get(id)? {
            Some(v) => dec_gen(c.key, id, v.value())?,
            None => {
                return Err(StoreError::Corrupt(
                    "a native cut of a doc with no engine store",
                ))
            }
        };
        if old != *c.from {
            return Err(StoreError::Corrupt(
                "a native cut of a generation other than the store's",
            ));
        }
        // the cut's header carries the doc's own nonce: the nonce table names this doc
        let owner = w
            .open_table(NATIVE_NONCES)?
            .get(nonce.as_slice())?
            .map(|v| v.value());
        if owner != Some(id) {
            return Err(StoreError::Corrupt(
                "a native cut whose header isn't the doc's own",
            ));
        }
        let mut new = NativeGen {
            gen: old.gen + 1,
            count: 0,
            bytes: 0,
            base: c.base,
            cut_count: 0,
            cut_bytes: 0,
            writer: old.writer.clone(),
        };
        for r in c.records {
            put_record(&w, id, new.gen, new.count, r)?;
            new.count += 1;
            new.bytes += r.len() as u64;
        }
        // every record of the new generation is the cut's: its cut figures
        (new.cut_count, new.cut_bytes) = (new.count, new.bytes);
        w = self.cut_step(w, CutStep::NewRecords)?;
        if !planted(NativePlant::CutKeepsOldRows) {
            // every row of the old generation, whatever its index
            let mut t = w.open_table(NATIVE_RECORDS)?;
            let range = (id, old.gen, 0)..=(id, old.gen, u64::MAX);
            if deletes_by_retain() {
                t.retain_in(range, |_, _| false)?;
            } else {
                // key by key (`deletes_by_retain`): the same rows go
                let indices = t
                    .range(range)?
                    .map(|kv| kv.map(|(k, _)| k.value().2))
                    .collect::<Result<Vec<u64>, _>>()?;
                for i in indices {
                    t.remove((id, old.gen, i))?;
                }
            }
        }
        if planted(NativePlant::CutDropsKitRows) {
            // the plant: the doc's log rows go with the engine's records
            w.open_table(super::UPDATES)?
                .retain_in((id, 0)..=(id, u64::MAX), |_, _| false)?;
        }
        trim_native_log(&w, id)?;
        w = self.cut_step(w, CutStep::OldRows)?;
        if planted(NativePlant::CutDropsWriter) {
            new.writer = Vec::new();
        }
        w.open_table(NATIVE_GENS)?
            .insert(id, enc_gen(c.key, id, &new).as_slice())?;
        w = self.cut_step(w, CutStep::Switch)?;
        w.commit()?;
        #[cfg(test)]
        CUT_TRACE.with(|t| t.borrow_mut().push(CutWritten::Commit));
        drop(open);
        Ok(new)
    }

    /// The end of a native cut's `step`: a test build's interruption there, and the planted
    /// split commit.
    fn cut_step<'s>(&'s self, w: Wtx<'s>, step: CutStep) -> Result<Wtx<'s>, StoreError> {
        let w = if step == CutStep::NewRecords && planted(NativePlant::CutSplitAfterNewRecords) {
            // the plant: what is written so far commits on its own
            w.commit()?;
            self.begin_write()?
        } else {
            w
        };
        #[cfg(test)]
        if CUT_INTERRUPT.with(std::cell::Cell::get) == Some(step) {
            return Err(StoreError::Corrupt("test: a native cut interrupted"));
        }
        Ok(w)
    }
}

/// The kit's log of doc `id`, trimmed in its cut's transaction (module docs): its newest
/// [`NATIVE_LOG_KEPT`] rows stay, each as it was, and every older one goes. The newest row is
/// always among them, so the next change's position (the newest row's plus one, as every kit
/// takes it) is never one a row had before.
fn trim_native_log(w: &Wtx<'_>, id: DocId) -> Result<(), StoreError> {
    let mut t = w.open_table(super::UPDATES)?;
    // the plant: the newest rows go too
    if planted(NativePlant::TrimDropsNewest) {
        t.retain_in((id, 0)..=(id, u64::MAX), |_, _| false)?;
        return Ok(());
    }
    let oldest_kept = {
        let mut newest_first = t.range((id, 0)..=(id, u64::MAX))?.rev();
        match newest_first.nth(NATIVE_LOG_KEPT - 1) {
            Some(kv) => kv?.0.value().1,
            // no more rows than it keeps: nothing to trim
            None => return Ok(()),
        }
    };
    if deletes_by_retain() {
        t.retain_in((id, 0)..(id, oldest_kept), |_, _| false)?;
        return Ok(());
    }
    // key by key (`deletes_by_retain`): the same rows go
    let seqs = t
        .range((id, 0)..(id, oldest_kept))?
        .map(|kv| kv.map(|(k, _)| k.value().1))
        .collect::<Result<Vec<u64>, _>>()?;
    for seq in seqs {
        t.remove((id, seq))?;
    }
    Ok(())
}

/// Whether a cut deletes its rows (the old generation's, and the log rows it trims) with the
/// store library's `retain_in`, as the kit did before v0.24: only under the plant feature
/// `planted-cut-uses-retain`, or a test's `CUT_RETAIN`. Otherwise the cut collects the keys and
/// removes them one by one, in the same transaction, so the same rows go. Why: redb 2.6.4's
/// `retain_in` deletes each key with a mutator that never changes a page in place, so every
/// deleted key copies its leaf page again (and the pages above it), even one this transaction
/// has already copied. In the kit's memory measurement that was about 1,400 page buffers per cut,
/// which the store library's cache then held; `Table::remove` changes a page this transaction
/// already holds in place, so a page is copied once.
fn deletes_by_retain() -> bool {
    #[cfg(test)]
    if CUT_RETAIN.with(std::cell::Cell::get) {
        return true;
    }
    cfg!(feature = "planted-cut-uses-retain")
}

/// Whether a live instance other than `hold`'s holds doc `id` open, from the marks `open` gives
/// out: `hold` must be the doc's mark, and the asking instance its only holder.
fn open_elsewhere(open: &HashMap<DocId, Weak<OpenMark>>, id: DocId, hold: &Arc<OpenMark>) -> bool {
    if planted(NativePlant::CutOpenCheckSkipped) {
        return false;
    }
    let ours = open
        .get(&id)
        .and_then(Weak::upgrade)
        .is_some_and(|m| Arc::ptr_eq(&m, hold));
    // the upgrade above is dropped: the asking instance's own hold is one
    !ours || Arc::strong_count(hold) > 1
}
