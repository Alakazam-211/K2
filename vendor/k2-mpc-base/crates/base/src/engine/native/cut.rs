//! The kit's cut of a native doc, and when it runs (the cadence).
//!
//! **The cut** ([`NativeDoc::cut`]) is the engine's host flow (`Engine::adopt_cut`'s docs), run by
//! the kit on its own path, never inside an edit call:
//! 1. S at the doc's head (S = F), so the cut folds every change it holds. A doc a store holds
//!    runs in the engine's single-writer mode, where S already is at the head after every commit
//!    and every open, each S record written with its change or before the open returns (the
//!    engine refuses a cut otherwise, `MPCE-E1013`); a doc built in memory by a relay sets it
//!    here, `set_stable` to its version, the S record it returns kept as the next record
//!    ([`NativeDoc::keep_stable_record`]);
//! 2. a twin, `fork(None, nonce)`, with a fresh kit nonce (a twin uses none; the engine asks
//!    for one anyway, so no caller reuses a parent's out of habit);
//! 3. the twin's `cut` over the doc's records;
//! 4. the doc's `adopt_cut` of it, the twin and the cut dropped after it;
//! 5. the new generation, [`Cut::records`] then [`CutAdopted::resealed`] as the engine gives
//!    them (the S record among them is the one the engine's cut keeps: the twin's latest, which
//!    step 1 made), written by the store in one transaction that drops the old generation's rows
//!    ([`crate::store::DocStore::commit_native_cut`]); the doc's records then read the new
//!    generation, its pending tail empty;
//! 6. the adoption's store switch (`CutAdopted::switch`) released (`Engine::generation_switched`)
//!    once that transaction, begun as a barrier, has committed: from the adoption until then the
//!    engine refuses the doc's edits (`MPCE-E584`), so no change can join a generation that isn't
//!    durable yet (`native.rs`'s module docs: store switches). A new stored doc releases its
//!    first cut's after its first generation's write; a doc whose records stay in memory, at once.
//!
//! Its rules:
//! - **The host owns S.** In the single-writer mode the engine keeps S at the head; outside it
//!   the cut sets S itself (step 1). Either is right only while the host is
//!   the daemon's only engine writer: no Replica peer whose S can differ is attached. Neither the
//!   engine nor the kit can see such a peer (the engine refuses peer admission outside itself:
//!   `Admission::Peer` can't be built, and its test-only feature is refused in every build), so
//!   the doc carries the fact: `NativeDoc::take_s_from_sync_layer`, which the session's wiring calls
//!   when it admits Replica peers, marks the sync layer as S's owner, and the cut asserts in debug
//!   builds that it isn't (`s_by_sync_layer`). Once Replica peers are admitted, a cut must use the
//!   sync layer's S, not the head.
//! - **One read transaction.** The whole cut reads a stored doc's records through one snapshot
//!   of its store (`Pinned`): its S step's settling, the twin's cut and the adoption read the
//!   generation the doc holds, from one read transaction, as a load does.
//! - **Pending changes are committed first.** A change the doc took whose record is still in
//!   its pending tail (or a pending purge) would be folded into the checkpoint without its log
//!   row, so a cut then is refused before anything changes: `MPC-E524` `cut_pending_records`.
//!   In the single-writer mode no S record is ever pending alone at a cut (each is written with
//!   its change, and an open's before the open returns): debug builds assert it. Outside the
//!   mode an S record alone may be pending: the cut keeps the latest S, its own step's, in the
//!   new generation, so an S record set before it needn't be written to the old one.
//! - **No other live instance.** A cut replaces the generation another instance of the doc (or
//!   a copy of its records) reads: refused before anything changes, `MPC-E525` `cut_doc_open`,
//!   and again in the store's transaction.
//! - **A store error after the adoption** leaves the store as it was (one transaction), while
//!   the doc's index is already the new generation's: the doc is reopened from its old
//!   generation ([`NativeDoc::reopen`]) and the error returned.
//! - Every stored doc starts cut ([`NativeDoc::new_stored`]: its store's record 1 a checkpoint).
//!
//! **The cadence** lives here, on the doc, as the questions and the cuts its session asks for
//! (`session/live/native_cut.rs`): the due check after each commit (O(1); it cuts nothing, and
//! a due doc joins the manager's cut queue), the idle cut when the queue runs the doc's cut, the
//! unload cut on a clean unload. No cut runs on an edit's
//! path. With `n` the doc's
//! changes in total ([`NativeDoc::changes`]: its apply position, `ReadText::applied_through`,
//! every change it took in its life, its own edits and the ones it applied; a cut and a reload
//! keep it) and the changes since the last cut `n − base` (the generation's base, the position
//! its cut stands for):
//! - **due** once the changes since the last cut reach [`cut_every`]`(n)` under the
//!   doc's cadence (`crate::session::CutCadence`, the host's `Config::native_cut_cadence`),
//!   `min(200, max(100, n / 30))` by default; above the cadence's `bytes_from_changes` (30,000
//!   by default) changes in total, only once the bytes of the records the store holds since the
//!   cut also reach the checkpoint's bytes / `bytes_divisor` (40 by default), never before the
//!   change count. Both byte figures are the kit's own counts of what it wrote, kept in the
//!   generation row (`NativeGen::cut_bytes`, the records the cut wrote, and its total less
//!   them), never the engine's meter. The whole rule is `CutCadence::due`, which
//!   the due check asks; the doc is **forced** (cut while editing goes on) at twice the
//!   rule that governs;
//! - a **hard trigger**: the engine's `Meter::doc_bytes_above_budget` non-zero (the content
//!   bytes the doc holds, live and deleted, past `Limits::live_doc_bytes`) with a change since
//!   the last cut makes the doc forced (or, past the large-uncut bound, a large uncut one). A
//!   cut re-bases the count to the content the checkpoint holds;
//! - a **large uncut store** (a store written before cuts, or one whose host skipped the
//!   checks), more than the cadence's `live_cut_most` (twice its ceiling) changes since its last
//!   cut or, above `bytes_from_changes` changes in total, twice the forced threshold in both
//!   figures (more than `4·T(n)` changes and a tail of more than checkpoint/10 bytes, so forced
//!   stays live there), is never forced: its first cut is O(its history) (about 10 s and 300 MB
//!   transient for a million changes), so the due check answers `CutDue::LargeUncut`, and
//!   the queue runs it only when the host is idle (or the unload cuts it). An edit is admitted
//!   without waiting for any cut;
//! - the **queue's cut** (the idle cut) and a **clean unload** cut whenever there is a
//!   change since the last cut.
//!
//! **Undo across a cut needs no kit rule.** The session's undo, redo and revert read the live
//! text, the live elements' IDs (blame runs, from the engine's steady state, which a cut keeps:
//! the checkpoint holds every live element with its ID) and the kit's own state and rows (the
//! undo stacks in memory, each region keeping its own text before and after; the provenance
//! rows; the revert records); none reads the engine's history (`History`, an anchor on deleted
//! text). So a cut can't take what an undo needs, whatever its depth; the row
//! `a_cut_keeps_what_undo_reads` holds what undo reads across a cut. What a cut does fold is
//! the engine's own history below it: a log row's position at or below the cut resolves
//! (`NativeDoc::change_ids_at`) to the engine's history-compacted refusal, as a peer's catch-up
//! from before it does.

use std::sync::Arc;

use kessel_crdt::admit::StoreNonce;
use kessel_crdt::api::{Engine as _, ReadText as _};
use kessel_crdt::erase::SwitchPending;
use kessel_crdt::history::{Cut, CutAdopted};

use super::{
    new_store_nonce, planted, snapshot_of, stable_for_cut, AdapterPlant, Backing, NativeDoc,
    Pinned, StoredRecords, SwitchOf,
};
use crate::doc::DocError;
use crate::session::{CutCadence, CutDue};
use crate::store::{NativeCutWrite, NativeGen, StoreError};

/// The changes since the last cut at which a doc of `n` changes in
/// total under cadence `c`: `min(ceiling, max(floor, n / divisor))` ([`CutCadence::every`]).
pub(crate) fn cut_every(c: &CutCadence, n: u64) -> u64 {
    if planted(AdapterPlant::ThresholdWithoutFloor) {
        // the plant: the floor dropped
        return (n / c.divisor()).min(c.ceiling());
    }
    c.every(n)
}

/// A cut's refusal: the engine's or the doc's ([`DocError`]), or the store's
/// ([`StoreError`]: `MPC-E524`, `MPC-E525`, or the store failing).
#[derive(Debug, thiserror::Error)]
pub(crate) enum CutError {
    #[error(transparent)]
    Doc(#[from] DocError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// A cut's refusal as the doc's error, for a caller that reports only those (the conformance
/// suite's store after a cut): the doc's as it is, the store's as a load error naming it.
impl From<CutError> for DocError {
    fn from(e: CutError) -> Self {
        match e {
            CutError::Doc(d) => d,
            CutError::Store(s) => DocError::Load(s.to_string()),
        }
    }
}

impl crate::errors::Refusal for CutError {
    fn report(&self) -> crate::errors::ErrorReport {
        match self {
            CutError::Doc(e) => crate::errors::Refusal::report(e),
            CutError::Store(e) => crate::errors::Refusal::report(e),
        }
    }
}

/// A new generation's first records, the position its cut stands for, and the adoption's store
/// switch ([`NativeDoc::cut_records`]).
type FirstCut = (Vec<Vec<u8>>, u64, Option<SwitchPending>);

/// A cut the doc adopted, before the store writes it: the engine's cut, what its adoption
/// sealed again, and the store switch it opened.
struct Adopted {
    cut: Cut,
    /// The records the adoption sealed again (`CutAdopted::resealed`).
    resealed: Vec<kessel_crdt::Canonical>,
    /// The adoption's store switch (`CutAdopted::switch`), released once the new generation is
    /// written ([`NativeDoc::cut`], [`NativeDoc::new_stored`]); `None` once released (a doc whose
    /// records are in memory, or the plant `cut-switch-released-before-commit`).
    switch: Option<SwitchPending>,
    /// The places among the cut's records a plant drops (test builds only): the S record's
    /// (`cut-drops-s-record`), or the checkpoint's parts' (`cut-drops-checkpoint-parts`).
    /// Empty without a plant.
    dropped: Vec<usize>,
}

impl Adopted {
    /// The new generation's records, in order: the cut's, then the re-sealed ones.
    fn records(&self) -> Vec<&[u8]> {
        let cut = self.cut.records().unwrap_or_default();
        cut.iter()
            .enumerate()
            .filter(|(i, _)| !self.dropped.contains(i))
            .map(|(_, c)| c.as_bytes())
            .chain(self.resealed.iter().map(|c| c.as_bytes()))
            .collect()
    }

    /// The apply position the cut stands for: the new generation's base.
    fn base(&self) -> u64 {
        self.cut.at().get()
    }
}

impl NativeDoc {
    /// The doc's changes in total: its apply position (`ReadText::applied_through`), every
    /// change it took in its life (its own edits and the changes it applied). A cut and a
    /// reload keep it.
    pub(crate) fn changes(&self) -> u64 {
        self.doc.applied_through().get()
    }

    /// The changes since the last cut its store holds: [`NativeDoc::changes`] less its
    /// generation's base.
    pub(crate) fn changes_since_cut(&self) -> u64 {
        self.changes().saturating_sub(self.base)
    }

    /// The checkpoint's size, as the cadence reads it: the bytes of the records its store's
    /// generation held when its cut wrote it (`NativeGen::cut_bytes`), from the kit's own count of
    /// what it wrote. 0 for a doc no store holds.
    pub(crate) fn checkpoint_bytes(&self) -> u64 {
        match &self.records {
            Backing::Stored(s) => s.gen.cut_bytes,
            Backing::Memory(_) => 0,
        }
    }

    /// The tail's size, as the cadence reads it: the bytes of the records its store holds that
    /// were written since its last cut (the generation's bytes less the cut's). The pending tail,
    /// not yet committed, isn't in it. 0 for a doc no store holds.
    pub(crate) fn tail_record_bytes(&self) -> u64 {
        match &self.records {
            Backing::Stored(s) => s.gen.bytes.saturating_sub(s.gen.cut_bytes),
            Backing::Memory(_) => 0,
        }
    }

    /// Whether the doc is due a cut, and why (the queue's question after each commit, O(1)):
    /// the doc's cadence ([`CutCadence::due`]) over its changes, the changes and record bytes
    /// since its last cut and its checkpoint's bytes; and the hard trigger (the doc's bytes past
    /// its budget with a change since the last cut), which makes a due doc forced and a doc not
    /// yet due forced too, or, past the large-uncut bound, a large uncut one. `None` when
    /// nothing is due. It decides whether and why, never when: it cuts nothing.
    pub(crate) fn due_for_cut(&self) -> Option<CutDue> {
        // the plant: never due
        if planted(AdapterPlant::CadenceOff) {
            return None;
        }
        match self.due_by_rule() {
            // the plant: a large uncut store cut while editing goes on
            Some(CutDue::LargeUncut) if planted(AdapterPlant::LiveCutOfUncutStore) => {
                Some(CutDue::Forced)
            }
            due => due,
        }
    }

    /// The due check's rule.
    fn due_by_rule(&self) -> Option<CutDue> {
        let since = self.changes_since_cut();
        if since == 0 {
            return None;
        }
        let n = self.changes();
        let (tail, ckpt) = (self.tail_record_bytes(), self.checkpoint_bytes());
        let over = !planted(AdapterPlant::HardTriggerOff) && self.doc_bytes_above_budget() > 0;
        let t = cut_every(&self.cadence, n);
        match self.cadence.due_at(t, n, since, tail, ckpt) {
            Some(CutDue::Cadence) if over => Some(CutDue::Forced),
            Some(due) => Some(due),
            None if !over => None,
            None if self.cadence.past_large_uncut(t, n, since, tail, ckpt) => {
                Some(CutDue::LargeUncut)
            }
            None => Some(CutDue::Forced),
        }
    }

    /// The engine's heap figure for the doc (`Meter::heap_bytes`).
    #[cfg(test)]
    pub(crate) fn heap_bytes(&self) -> u64 {
        self.doc.meter().heap_bytes
    }

    /// The content bytes the doc holds, live and deleted (the engine's `doc_bytes`).
    // read by the rows today; the session's native wiring (with the sync daemon) reads it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn doc_bytes(&self) -> u64 {
        self.doc.doc_bytes()
    }

    /// The content bytes past the doc's budget (`Meter::doc_bytes_above_budget`; 0 at or
    /// under it).
    pub(crate) fn doc_bytes_above_budget(&self) -> u64 {
        self.doc.meter().doc_bytes_above_budget
    }

    /// The kit's cut of this stored doc (module docs): the generation the store now holds,
    /// whose base is the cut's position. Refused, with nothing changed, while the doc holds
    /// changes not yet committed (`MPC-E524`) or another live instance holds it
    /// (`MPC-E525`); a refusal of the engine's before the adoption changes nothing but S (its
    /// record pending, as any S record). A doc no store holds has no generation to cut.
    pub(crate) fn cut(&mut self) -> Result<NativeGen, CutError> {
        self.usable()?;
        let (store, id, from) = match &self.records {
            Backing::Stored(s) => {
                let changes = s.tail_at.iter().filter(|at| at.is_some()).count() as u64;
                if (changes > 0 || s.split.is_some()) && !planted(AdapterPlant::CutIgnoresPending) {
                    return Err(StoreError::CutPendingRecords { doc: s.id, changes }.into());
                }
                if s.store.native_open_elsewhere(s.id, &s.hold) {
                    return Err(StoreError::CutDocOpen { doc: s.id }.into());
                }
                // the single-writer mode writes each S record in the transaction of its change,
                // and an open's S record before the open returns: none is ever pending alone
                debug_assert!(
                    !self.single || s.tail.is_empty() || planted(AdapterPlant::CutIgnoresPending),
                    "an S record pending alone at a cut of a single-writer doc ({} records)",
                    s.tail.len()
                );
                (s.store.clone(), s.id, s.gen.clone())
            }
            Backing::Memory(_) => {
                return Err(DocError::Malformed(
                    "a doc no store holds has no generation to cut".into(),
                )
                .into())
            }
        };
        let made = self.cut_and_adopt()?;
        let Backing::Stored(s) = &self.records else {
            unreachable!("a stored doc stays stored")
        };
        let written = {
            let records = made.records();
            store.commit_native_cut(
                id,
                &NativeCutWrite {
                    from: &from,
                    records: &records,
                    base: made.base(),
                    hold: &s.hold,
                    key: &s.gens,
                },
            )
        };
        match written {
            Ok(gen) => {
                let hold = Arc::clone(&s.hold);
                self.base = made.base();
                let gens = s.gens.clone();
                self.records =
                    Backing::Stored(StoredRecords::held(store, id, gen.clone(), hold, gens));
                // the new generation is durable (one transaction begun as a barrier): the
                // adoption's switch is released, and the doc takes edits again
                self.release_cut_switch(made.switch)?;
                Ok(gen)
            }
            Err(e) => {
                // the doc's index is the new generation's, which the store doesn't hold: the
                // old generation is as it was, and the doc goes back to it. A failed cut is
                // recovered here, by the adapter, not by the session's reload: the cut changed
                // no text, so the session's texts and versions stand. One difference from a
                // failed change's commit: if the old generation can't be loaded either, the doc
                // is poisoned (every later call refused, `DocError::Pending`) where the session
                // would close with `Recovered`. A grouped commit that fails at the disk here
                // goes through the store's rollback all the same (`store/group.rs`). The
                // adoption's switch goes with the dropped engine: the reopened one owes none
                self.reopen();
                Err(e.into())
            }
        }
    }

    /// The first records of a new generation for this doc's store, the position its cut stands
    /// for, and the adoption's store switch (`None` when a plant released it already): S at the
    /// head, a twin's cut, its adoption (the module docs' steps 1 to 4). A new stored doc's first
    /// records are these ([`NativeDoc::new_stored`]: it releases the switch after their write); a
    /// doc whose records stay in memory releases it at once (`native.rs`'s module docs: store
    /// switches).
    pub(super) fn cut_records(&mut self) -> Result<FirstCut, DocError> {
        let made = self.cut_and_adopt()?;
        let records = made.records().into_iter().map(<[u8]>::to_vec).collect();
        Ok((records, made.base(), made.switch))
    }

    /// [`NativeDoc::cut_records`] for a doc whose records stay in memory: the switch released
    /// at once (its records are replaced in place, and the host writes them whole).
    pub(super) fn cut_records_in_memory(&mut self) -> Result<(Vec<Vec<u8>>, u64), DocError> {
        let (records, base, switch) = self.cut_records()?;
        self.release_cut_switch(switch)?;
        Ok((records, base))
    }

    /// Steps 1 to 4 (module docs): S at the head, a twin, its cut over this doc's records, and
    /// the doc's adoption of it. Whole or nothing from the adoption on: a refusal before it
    /// leaves the doc as it was but for S.
    fn cut_and_adopt(&mut self) -> Result<Adopted, DocError> {
        debug_assert!(
            !self.s_by_sync_layer || planted(AdapterPlant::CutSkipsSOwnerCheck),
            "the kit's cut sets S at the doc's head, which only the host may do: the sync layer \
             owns its S (Replica peers are admitted)"
        );
        // every read of a stored doc's records below is one snapshot of its store: one read
        // transaction for the whole cut (`Pinned`)
        let store = match &self.records {
            Backing::Stored(s) => Some(Arc::clone(&s.store)),
            Backing::Memory(_) => None,
        };
        let snap = match (&store, &self.records) {
            (Some(store), Backing::Stored(s)) => Some(snapshot_of(store, s)?),
            _ => None,
        };
        // step 1, S at the head: in the single-writer mode it already is, after every commit and
        // every open (the engine refuses a cut otherwise, `MPCE-E1013`, and its `set_stable`
        // with `MPCE-E1008`); outside it (a doc a relay built), the host sets it
        let srec = if self.single && !planted(AdapterPlant::CutSetsStable) {
            None
        } else {
            // only a doc outside the mode (the replica side's) or the plant: S set by the host
            let source = Pinned {
                records: &self.records,
                snap: snap.as_ref(),
            };
            stable_for_cut(&mut self.doc, &self.schema, &source)?
        };
        if let Some(r) = srec {
            self.keep_stable_record(r.as_bytes());
        }
        let twin = self
            .doc
            .fork(None, StoreNonce::from_bytes(new_store_nonce()))
            .map_err(|r| self.err(None, r))?;
        let source = Pinned {
            records: &self.records,
            snap: snap.as_ref(),
        };
        let mut cut = twin.cut(&source).map_err(|r| self.err(None, r))?;
        if cut.records().is_none() {
            return Err(DocError::Malformed(
                "the engine's cut came without its records".into(),
            ));
        }
        let adopted = self
            .doc
            .adopt_cut(&mut cut, &source)
            .map_err(|r| self.err(None, r))?;
        // the engine's step 6: the twin goes after the adoption
        drop(twin);
        drop(snap);
        let dropped = if planted(AdapterPlant::CutDropsSRecord) {
            s_record_at(&cut).into_iter().collect()
        } else if planted(AdapterPlant::CutDropsCheckpointParts) {
            // the plant: the new generation keeps record 1 and drops the checkpoint's parts
            parts_at(&cut)
        } else {
            Vec::new()
        };
        let CutAdopted {
            resealed, switch, ..
        } = adopted;
        let switch = if planted(AdapterPlant::CutSwitchReleasedBeforeCommit) {
            // the plant: the switch released at the adoption, before the new generation is
            // written
            self.release_switch(switch, SwitchOf::Cut)?;
            None
        } else {
            Some(switch)
        };
        Ok(Adopted {
            cut,
            resealed,
            switch,
            dropped,
        })
    }

    /// Release a cut's store switch once its new generation is written (module docs, and
    /// `native.rs`'s: store switches); nothing when it was released already.
    pub(super) fn release_cut_switch(
        &mut self,
        switch: Option<SwitchPending>,
    ) -> Result<(), DocError> {
        match switch {
            Some(s) => self.release_switch(s, SwitchOf::Cut),
            None => Ok(()),
        }
    }

    /// The doc's cut cadence (module docs): the host's `Config::native_cut_cadence`, given at
    /// each open; [`CutCadence::BETA`] until then.
    pub(crate) fn set_cut_cadence(&mut self, c: CutCadence) {
        self.cadence = c;
    }

    /// The doc's cut cadence ([`NativeDoc::set_cut_cadence`]).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cut_cadence(&self) -> CutCadence {
        self.cadence
    }

    /// The cut queue's cut (module docs): a cut when there is a change since the last one, the
    /// generation the store then holds; `None` when there is none. Refused as
    /// [`NativeDoc::cut`] is.
    pub(crate) fn cut_at_idle(&mut self) -> Result<Option<NativeGen>, CutError> {
        self.usable()?;
        if self.changes_since_cut() == 0 {
            return Ok(None);
        }
        self.cut().map(Some)
    }

    /// A clean unload's cut (module docs), before the doc is dropped: a cut when there is a
    /// change since the last one; `None` when there is none. Refused as [`NativeDoc::cut`] is: an
    /// unload with changes pending is not clean (`MPC-E524`: commit them first).
    pub(crate) fn cut_on_unload(&mut self) -> Result<Option<NativeGen>, CutError> {
        self.usable()?;
        if planted(AdapterPlant::NoCutOnUnload) || self.changes_since_cut() == 0 {
            return Ok(None);
        }
        self.cut().map(Some)
    }

    /// The sync layer owns this doc's S from now on (module docs): the session's wiring calls
    /// it when it admits Replica peers, whose S can differ from the host's.
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn take_s_from_sync_layer(&mut self) {
        self.s_by_sync_layer = true;
    }

    /// Test builds only: [`NativeDoc::new_stored`] whose records are written under `limits` (a
    /// row's smaller document budget), which its store keeps as the writer's config.
    #[cfg(test)]
    pub(crate) fn new_stored_limited_for_tests(
        schema: &crate::schema::Schema,
        key: [u8; 32],
        store_secret: kessel_crdt::admit::StoreSecret,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        limits: kessel_crdt::codec::Limits,
    ) -> Result<Self, DocError> {
        Self::new_stored_under(
            schema,
            super::RootRule::TextOnly,
            key,
            store_secret,
            store,
            id,
            Some(limits),
        )
    }
}

/// The kind of one of a cut's records, by the codec (`None`: it doesn't decode as one record).
fn kind_of(bytes: &[u8]) -> Option<kessel_crdt::codec::format::RecordKind> {
    use kessel_crdt::codec::Door as _;
    let rs = kessel_crdt::codec::Codec::decode_records(
        kessel_crdt::codec::Untrusted(bytes),
        &kessel_crdt::DEFAULT_LIMITS,
    )
    .ok()?;
    match rs.as_slice() {
        [one] => Some(one.kind()),
        _ => None,
    }
}

/// The place of the S record among a cut's records (its last, of the S kind), if it keeps one:
/// what the plant `cut-drops-s-record` drops.
fn s_record_at(cut: &Cut) -> Option<usize> {
    let records = cut.records()?;
    let last = records.last()?;
    let is_s = kind_of(last.as_bytes()) == Some(kessel_crdt::codec::format::RecordKind::Stable);
    is_s.then_some(records.len() - 1)
}

/// The places of the checkpoint's parts among a cut's records (the records after record 1 of
/// the part kind): what the plant `cut-drops-checkpoint-parts` drops.
fn parts_at(cut: &Cut) -> Vec<usize> {
    let part = Some(kessel_crdt::codec::format::RecordKind::CheckpointPart);
    cut.records()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .filter(|(_, r)| kind_of(r.as_bytes()) == part)
        .map(|(i, _)| i)
        .collect()
}
