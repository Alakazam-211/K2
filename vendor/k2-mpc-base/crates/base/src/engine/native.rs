//! The native engine's adapter (feature `native`): [`NativeDoc`], a native document (the
//! engine's text document, text roots only) behind the kit's seam ([`EngineDoc`]). Each seam
//! method maps onto the engine's interface; this module is that map.
//!
//! - **Records.** The engine keeps an index of its records, never their content: what it
//!   encodes after a load reads the records back (`Engine::encode_*_from`), and the encoders
//!   without `_from` refuse once the history isn't resident. The adapter keeps the records in
//!   memory ([`Records`]: record 0, the header, then every change's record), shared
//!   copy-on-write with any doc loaded from them, so it never meets that refusal. No live doc
//!   keeps its history resident: a new doc drops it at once, as a loaded one starts.
//! - **The digest key and the store secret** are inputs, never printed or sent: the caller's
//!   ([`crate::doc::EngineChoice::Native`]; a doc can't be made without both). The digest key
//!   (the equivocation digest) and the store secret are both per doc: the host's, made by
//!   it and kept outside the kit's store ([`crate::NativeKeys`]; the kit makes neither). Tests
//!   pass explicit ones. Every doc's engine config comes from one place ([`config`]), which
//!   always sets the secret. Each new store gets the kit's own fresh nonce ([`new_store_nonce`]:
//!   a new doc, the relay-based load, the empty replica after a failed reopen), never reused.
//! - **Loading bytes** ([`NativeDoc::load_keyed`], beside the store's record load): a new
//!   doc admits the state (`encode_state`'s canonical update) as a relay. O(state), and it
//!   strips the engine's provenance stamps (relays carry none): nothing may rely on them (the
//!   kit keeps its own provenance rows). A doc loaded from records ([`NativeDoc::reload`]) is the
//!   real load.
//! - **IDs.** One element and one seq per Unicode scalar ([`Units::Scalars`]); a change's IDs
//!   are contiguous from the agent's next seq, in edit, hunk, scalar order, deletes included
//!   ([`IdOrder::Native`]). [`Made::firsts`] are read that way and checked against the
//!   change's own IDs and its applied runs.
//! - **Errors**: every refusal becomes [`DocError::Engine`] with the engine's own code
//!   (`Refusal::code`, as `MPCE-E199`), and the kit's own error where one means the same.
//! - **Text roots only** for every doc a host opens ([`RootRule::TextOnly`]): a schema with a
//!   structured root is refused (`MPC-E162`). Test builds also make stored docs whose list and
//!   map roots are the engine's own kinds ([`RootRule::Structured`]); the adapter edits and
//!   reads them through the one module that uses the engine's list and map surface
//!   (`structured.rs`), which the rows reach only through those docs.
//! - **Hardening: a refused apply leaves no trace; the replica is reopened on an apply error.**
//!   A refused check changes nothing (the engine checks before it applies). An apply that
//!   errs after its check passed drops the replica: it is reopened from its records (the
//!   adapter's [`Records`], or the store's) and never reused ([`NativeDoc::finish_apply`]).
//!   If even that load fails, the doc holds nothing and refuses everything after as
//!   [`DocError::Pending`] (reload it from the store).
//! - **Cuts** (`cut.rs`): a stored doc's store is cut by the kit (S at the head, the engine's
//!   cut of a twin, its adoption, the new generation written whole), starts cut, and is cut
//!   again by the cadence: after a commit, at idle and on a clean unload, never inside an edit.
//! - **Store switches** (a purge or a cut that leaves the previous store openable if the process
//!   stops part-way): a purge (`Engine::purge`), a
//!   relayed purge's rewrite (a non-empty `Engine::rewrite_after`) and a cut's adoption
//!   (`Engine::adopt_cut`) each open a store switch, and the engine refuses every head-changing
//!   call (`MPCE-E584`) until the host releases its one-use token (`Engine::generation_switched`)
//!   once the new generation is durable. The kit's store is a transactional one: it writes a
//!   purge's record, rewrites and markers, or a cut's new generation with the old one dropped, in
//!   ONE redb transaction begun as a barrier (durable at its commit:
//!   [`crate::store::DocStore::commit_native_purge`], [`crate::store::DocStore::commit_native_cut`]),
//!   the form of the engine's contract for such a host. So the adapter releases ([`NativeDoc`]'s
//!   `release_switch`): a stored doc's purge switch when the host reports that commit
//!   ([`NativeDoc::committed`], held in the doc until then); a cut's after
//!   `commit_native_cut` returned, as the doc moves to the new generation; a new stored doc's
//!   after its first generation's write. A doc whose records are in memory (no store holds
//!   them) releases at once: its records are replaced in place, and the host writes them whole
//!   (a new doc's first generation, in the one transaction that makes it), so no earlier store of
//!   it can be left torn. A failed commit drops the doc's engine with its token (the cut's
//!   reopen, the session's reload): the reloaded doc opens ready for edits. So no flow of the
//!   kit leaves a doc refusing `MPCE-E584` after it returns. Both switch codes have their own
//!   entries in the kit's table (`MPCE-E584`, and `MPCE-E585`, a token that isn't the doc's), each
//!   naming the kit bug that alone could leave it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

// the codec's one decoder is the `Door` trait's (`Codec::decode_update`)
use kessel_crdt::admit::{DigestKey, StoreNonce, StoreSecret};
use kessel_crdt::api::{Config, Engine as _, ReadText};
use kessel_crdt::change::{Applied as NApplied, Change, Edit as NEdit, EditOptions};
use kessel_crdt::codec::format::RecordIndex;
use kessel_crdt::codec::Door as _;
use kessel_crdt::engine::Doc as NDoc;
use kessel_crdt::erase::SwitchPending;
use kessel_crdt::history::RecordSource;
use kessel_crdt::refusal::Refusal;
use kessel_crdt::schema::{Root, RootKind, Schema as NSchema};
use kessel_crdt::text::Hunk as NHunk;
use kessel_crdt::{AgentId, Untrusted};

use super::{missing_deps, BlameRun, EngineDoc, IdOrder, Made, Units};
use crate::doc::{ClientId, DocError, Edit, UpdateInfo};
use crate::elem::{Applied, Edited, ElemState, Facet, Key, Value, WriteId};
use crate::schema::{Kind, Schema};
use crate::text::diff::HunkError;

use std::borrow::Cow;
use std::collections::BTreeMap;

#[cfg(test)]
mod copy_test_hooks;
mod cut;
mod structured;
#[cfg(test)]
pub(crate) use copy_test_hooks::{CopyKeys, COPY_KEYS, COPY_LOADS};
#[cfg(test)]
pub(crate) use cut::cut_every;
pub(crate) use cut::CutError;

/// The largest seq the engine makes (2^53 − 1).
const MAX_SEQ: u64 = (1 << 53) - 1;

/// A doc's records, as the store holds them: record 0 (the header), then each
/// change's record in apply order. Copy-on-write: a doc loaded from them shares them.
#[derive(Clone, Default)]
pub(crate) struct Records(Arc<Vec<Arc<[u8]>>>);

impl Records {
    fn push(&mut self, record: &[u8]) {
        Arc::make_mut(&mut self.0).push(Arc::from(record));
    }
}

impl RecordSource for Records {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn byte_len(&self) -> u64 {
        self.0.iter().map(|r| r.len() as u64).sum()
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn read(&self, at: RecordIndex) -> Option<Vec<u8>> {
        let i = usize::try_from(at.0).ok()?;
        self.0.get(i).map(|r| r.to_vec())
    }

    /// Lent: every record is in memory, so none is copied.
    fn read_cow(&self, at: RecordIndex) -> Option<Cow<'_, [u8]>> {
        if planted(AdapterPlant::ReadCowDefaultOnRecords) {
            return self.read(at).map(Cow::Owned);
        }
        let i = usize::try_from(at.0).ok()?;
        self.0.get(i).map(|r| Cow::Borrowed(&r[..]))
    }
}

/// A doc's records as the kit's store holds them: the doc's current generation in the store
/// (the store's native record rows, read on demand), then a pending tail of records the engine
/// returned that aren't committed yet, so the engine's next call reads them in the same tick.
/// Lengths are O(1) (the generation's own count and bytes). A store error reading a record
/// reads as a missing record: the engine refuses typed (`MPCE-E561`), never guesses.
#[derive(Clone)]
pub(crate) struct StoredRecords {
    store: Arc<crate::store::DocStore>,
    id: crate::store::DocId,
    gen: crate::store::NativeGen,
    /// The key the doc's generation row is sealed with (`super::native_gens_key`).
    gens: crate::store::GensKey,
    tail: Vec<Arc<[u8]>>,
    /// For each record of the tail, the apply position of the change it records
    /// (`Change::at`), `None` for an S record or a purge's marker: what the host's log row for
    /// that change names ([`NativeDoc::pending_positions`]).
    tail_at: Vec<Option<u64>>,
    /// A pending purge's rewrites of records the store holds, by index: [`RecordSource::read`]
    /// gives these bytes for them until the host's commit writes them ([`NativeDoc::purge`]).
    overlay: BTreeMap<u64, Arc<[u8]>>,
    /// The overlay's bytes less those of the records it replaces (the lengths stay O(1)).
    overlay_delta: i64,
    /// Where a pending purge's marker(s) start in the tail (its own record just before).
    split: Option<usize>,
    /// This instance's hold on the doc in the store: a purge is refused while another live
    /// instance holds it (a copy of these records shares it).
    hold: Arc<crate::store::OpenMark>,
}

impl StoredRecords {
    /// Test builds only: doc `id`'s current generation in `store`, with no pending tail; `None`
    /// when the doc holds no engine records.
    #[cfg(test)]
    pub(crate) fn of(
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        gens: &crate::store::GensKey,
    ) -> Result<Option<Self>, crate::store::StoreError> {
        // the hold first: a purge that commits after it counts this instance
        let hold = store.hold_native(id);
        Ok(store
            .native_gen(gens, id)?
            .map(|gen| StoredRecords::held(store, id, gen, hold, gens.clone())))
    }

    /// Doc `id`'s generation `gen` in `store`, read under `hold` (taken before `gen` was
    /// read), with no pending tail.
    fn held(
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        gen: crate::store::NativeGen,
        hold: Arc<crate::store::OpenMark>,
        gens: crate::store::GensKey,
    ) -> Self {
        StoredRecords {
            store,
            id,
            gen,
            gens,
            tail: Vec::new(),
            tail_at: Vec::new(),
            overlay: BTreeMap::new(),
            overlay_delta: 0,
            split: None,
            hold,
        }
    }

    /// Keep a purge's `rewrite` (the engine's, after the purge's own record joined the tail):
    /// an earlier record the store holds goes to the overlay, one in the tail is replaced there,
    /// and a marker (the next index) joins the tail.
    fn stage_purge(&mut self, rewrite: &[(RecordIndex, kessel_crdt::Canonical)]) {
        if self.split.is_none() {
            self.split = Some(self.tail.len());
        }
        for (at, bytes) in rewrite {
            let new: Arc<[u8]> = Arc::from(bytes.as_bytes());
            if at.0 < self.gen.count {
                let old = match self.overlay.get(&at.0) {
                    Some(r) => r.len(),
                    None => self
                        .store
                        .native_record(self.id, self.gen.gen, at.0)
                        .ok()
                        .flatten()
                        .map_or(0, |r| r.len()),
                };
                self.overlay_delta += new.len() as i64 - old as i64;
                self.overlay.insert(at.0, new);
                continue;
            }
            let i = usize::try_from(at.0 - self.gen.count).unwrap_or(usize::MAX);
            if let Some(r) = self.tail.get_mut(i) {
                *r = new;
            } else {
                debug_assert_eq!(at.0, self.len(), "the engine's markers follow its record");
                self.tail.push(new);
                self.tail_at.push(None);
            }
        }
    }
}

impl RecordSource for StoredRecords {
    fn len(&self) -> u64 {
        self.gen.count + self.tail.len() as u64
    }

    fn byte_len(&self) -> u64 {
        self.gen.bytes.saturating_add_signed(self.overlay_delta)
            + self.tail.iter().map(|r| r.len() as u64).sum::<u64>()
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn read(&self, at: RecordIndex) -> Option<Vec<u8>> {
        self.lent(at).map(Cow::into_owned)
    }

    /// Lent where the records are in memory (a pending purge's rewrites and the pending tail);
    /// a record the store holds is read from it, owned (the store's read lives only as long as
    /// its own transaction).
    fn read_cow(&self, at: RecordIndex) -> Option<Cow<'_, [u8]>> {
        if planted(AdapterPlant::ReadCowDefaultOnStoredRecords) {
            return self.read(at).map(Cow::Owned);
        }
        self.lent(at)
    }
}

impl StoredRecords {
    /// Record `at` as [`StoredRecords::read_with`] gives it, the store's own in a read
    /// transaction of its own.
    fn lent(&self, at: RecordIndex) -> Option<Cow<'_, [u8]>> {
        self.read_with(at, |i| {
            self.store
                .native_record(self.id, self.gen.gen, i)
                .ok()
                .flatten()
        })
    }

    /// Record `at`: a pending purge's rewrite of it or the pending tail's, lent; else the
    /// generation's record as `stored` reads it (by index), owned.
    fn read_with(
        &self,
        at: RecordIndex,
        stored: impl FnOnce(u64) -> Option<Vec<u8>>,
    ) -> Option<Cow<'_, [u8]>> {
        if at.0 < self.gen.count {
            if let Some(r) = self.overlay.get(&at.0) {
                if !planted(AdapterPlant::OverlayIgnored) {
                    return Some(Cow::Borrowed(r));
                }
            }
            return stored(at.0).map(Cow::Owned);
        }
        if planted(AdapterPlant::NoPendingTail) {
            return None;
        }
        let i = usize::try_from(at.0 - self.gen.count).ok()?;
        self.tail.get(i).map(|r| Cow::Borrowed(&r[..]))
    }
}

/// A doc's records as a load or a cut reads them: a stored doc's generation through one snapshot
/// of the store ([`crate::store::NativeSnapshot`], one read transaction for the whole call, so it
/// sees one generation whole), its overlay and pending tail as [`StoredRecords`] gives them; a
/// doc no store holds, its records in memory. Other calls (an edit's check of its S record, an
/// encoder) read a stored record in a transaction of its own.
struct Pinned<'a, 's> {
    records: &'a Backing,
    snap: Option<&'a crate::store::NativeSnapshot<'s>>,
}

impl RecordSource for Pinned<'_, '_> {
    fn len(&self) -> u64 {
        self.records.len()
    }

    fn byte_len(&self) -> u64 {
        self.records.byte_len()
    }

    fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    fn read(&self, at: RecordIndex) -> Option<Vec<u8>> {
        self.lent(at).map(Cow::into_owned)
    }

    /// Lent where the records are in memory (a doc no store holds; a stored doc's pending
    /// purge rewrites and pending tail); a record the store holds is read through the snapshot,
    /// owned (the store's read lives only as long as its own lookup).
    fn read_cow(&self, at: RecordIndex) -> Option<Cow<'_, [u8]>> {
        if planted(AdapterPlant::ReadCowDefaultOnPinned) {
            return self.read(at).map(Cow::Owned);
        }
        self.lent(at)
    }
}

impl Pinned<'_, '_> {
    /// Record `at`: a stored doc's through the snapshot, [`StoredRecords::read_with`]'s way;
    /// else the records' own.
    fn lent(&self, at: RecordIndex) -> Option<Cow<'_, [u8]>> {
        match (self.records, self.snap) {
            (Backing::Stored(s), Some(snap)) => s.read_with(at, |i| {
                if planted(AdapterPlant::ReadPerRecord) {
                    // the plant: a read transaction of its own for each record
                    s.store.native_record(s.id, s.gen.gen, i).ok().flatten()
                } else {
                    snap.record(i)
                }
            }),
            _ => self.records.read_cow(at),
        }
    }
}

/// The snapshot a stored doc's load or cut reads through (`s`'s store's): its generation must be
/// the one `s` reads. It is, while `s`'s instance holds the doc: another instance's cut is refused
/// then, and this instance's own commits move `s` with the store.
fn snapshot_of<'s>(
    store: &'s crate::store::DocStore,
    s: &StoredRecords,
) -> Result<crate::store::NativeSnapshot<'s>, DocError> {
    let snap = store
        .native_snapshot(&s.gens, s.id)
        .map_err(|e| DocError::Load(e.to_string()))?
        .ok_or_else(|| DocError::Load("the doc holds no engine records".into()))?;
    if *snap.gen() != s.gen {
        return Err(DocError::Load(
            "the store's engine generation isn't the one this instance reads".into(),
        ));
    }
    Ok(snap)
}

/// Where a native doc's records are: in memory (a doc no store holds: the conformance suite's,
/// a relay-loaded one), or the kit's store with the pending tail ([`StoredRecords`]). The stored
/// variant is kept inline, not boxed: every record read on the edit path goes through it.
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
enum Backing {
    Memory(Records),
    Stored(StoredRecords),
}

impl Backing {
    /// Keep a record the engine returned: the in-memory store's, or the pending tail with the
    /// apply position of the change it records (`None`: an S record).
    fn push(&mut self, record: &[u8], at: Option<u64>) {
        match self {
            Backing::Memory(r) => r.push(record),
            Backing::Stored(s) => {
                s.tail.push(Arc::from(record));
                s.tail_at.push(at);
            }
        }
    }
}

impl Backing {
    /// Keep a purge's `rewrite` after its own record: the in-memory store's records replaced
    /// (or, the markers, appended) at once; a stored doc's overlay and pending tail
    /// ([`StoredRecords`]), for the host's commit.
    fn stage_purge(&mut self, rewrite: &[(RecordIndex, kessel_crdt::Canonical)]) {
        match self {
            Backing::Memory(r) => {
                let recs = Arc::make_mut(&mut r.0);
                for (at, bytes) in rewrite {
                    let i = usize::try_from(at.0).unwrap_or(usize::MAX);
                    if let Some(old) = recs.get_mut(i) {
                        *old = Arc::from(bytes.as_bytes());
                    } else {
                        debug_assert_eq!(i, recs.len(), "the engine's markers follow its record");
                        recs.push(Arc::from(bytes.as_bytes()));
                    }
                }
            }
            Backing::Stored(s) => s.stage_purge(rewrite),
        }
    }
}

impl RecordSource for Backing {
    fn len(&self) -> u64 {
        match self {
            Backing::Memory(r) => r.len(),
            Backing::Stored(s) => s.len(),
        }
    }

    fn byte_len(&self) -> u64 {
        match self {
            Backing::Memory(r) => r.byte_len(),
            Backing::Stored(s) => s.byte_len(),
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn read(&self, at: RecordIndex) -> Option<Vec<u8>> {
        match self {
            Backing::Memory(r) => r.read(at),
            Backing::Stored(s) => s.read(at),
        }
    }

    /// The variant's own: lent wherever it lends.
    fn read_cow(&self, at: RecordIndex) -> Option<Cow<'_, [u8]>> {
        if planted(AdapterPlant::ReadCowDefaultOnBacking) {
            return self.read(at).map(Cow::Owned);
        }
        match self {
            Backing::Memory(r) => r.read_cow(at),
            Backing::Stored(s) => s.read_cow(at),
        }
    }
}

/// Test builds only: which of a doc's record sources [`NativeDoc::lent_for_tests`] reads.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LentVia {
    /// The in-memory records of a doc no store holds ([`Records`]).
    Records,
    /// A stored doc's records ([`StoredRecords`]).
    StoredRecords,
    /// A load's or a cut's records ([`Pinned`]).
    Pinned,
    /// The doc's records as every other call reads them ([`Backing`]).
    Backing,
}

/// Test builds only: one record as a source gave it ([`NativeDoc::lent_for_tests`]).
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct Lent {
    /// The lent read came lent (not a copy).
    pub lent: bool,
    /// Lent from where the doc holds the record in memory (the same address).
    pub in_place: bool,
    /// The doc holds the record in memory (the in-memory records, a pending tail's or a
    /// pending purge's): the record a source can lend.
    pub held: bool,
    /// The lent read's bytes.
    pub bytes: Vec<u8>,
    /// The copied read's bytes.
    pub read: Vec<u8>,
    /// For a source that reads through another: whether that one lends the record.
    pub inner: Option<bool>,
}

/// Planted faults of the native adapter (test builds, and the conformance suite's build: feature
/// `conformance`), each caught by its row: installed per thread by the row from
/// `MPC_ADAPTER_PLANT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum AdapterPlant {
    /// The pending tail isn't readable before the commit (`no-pending-tail`).
    NoPendingTail,
    /// An S record the engine returned isn't kept (`kit-drops-s-record`).
    DropsSRecord,
    /// A doc's load replays its records as relays into a new doc instead of the engine's
    /// record load (`load-by-replay`).
    LoadByReplay,
    /// A reload sets S again after the engine's load (`set-s-on-reload`).
    SetSOnReload,
    /// The load runs under the build's limits, not the writer's (`load-with-build-limits`).
    LoadWithBuildLimits,
    /// The reopen after an apply error keeps the replica it should drop
    /// (`reopen-keeps-replica`).
    ReopenKeepsReplica,
    /// The writer config's encoding writes the frame limit as the default
    /// (`writer-drops-field`).
    WriterDropsField,
    /// The adapter's debug check of an edit's inserted runs runs with hunks off too
    /// (`check-runs-without-hunks`).
    CheckRunsWithoutHunks,
    /// A pending change record's position names the change before it
    /// (`native-ref-off-by-one`).
    NativeRefOffByOne,
    /// A load's engine config drops the write-back sample's rate (`writeback-sample-dropped`).
    WritebackSampleDropped,
    /// A load is refused when its metered walk (`Meter::work_units`) passes a kit limit
    /// (`limit-on-metered-walk`; the limit is the row's, [`PLANTED_LOAD_UNITS`]).
    LimitOnMeteredWalk,
    /// A pending purge's rewrites aren't read before the commit: the store's old bytes are
    /// (`overlay-ignored`).
    OverlayIgnored,
    /// The host's count of the load checks' engine bugs leaves out the write-back disagreements
    /// (`p0-ignores-disagreements`; its row is `p0_counts_both_kinds_of_engine_bug`, below).
    P0IgnoresDisagreements,
    /// The kit's cut writes the cut's records without the S record the engine's cut keeps
    /// (`cut-drops-s-record`).
    CutDropsSRecord,
    /// The kit's cut writes record 1 of a checkpoint that takes several records and drops its
    /// parts (`cut-drops-checkpoint-parts`).
    CutDropsCheckpointParts,
    /// The list and map entries of a change leave out the ops that wrote nothing
    /// (`no-op-entries-dropped`).
    NoOpEntriesDropped,
    /// A change's list and map edits go to the engine before its text edits
    /// (`structured-before-text`).
    StructuredBeforeText,
    /// The existence holder of a live list element is reported (`winner-unmasked`).
    WinnerUnmasked,
    /// The adapter's check of a change skips its list and map entries
    /// (`check-runs-skips-structured`).
    CheckRunsSkipsStructured,
    /// A cut is made with changes still pending (`cut-ignores-pending`).
    CutIgnoresPending,
    /// A new stored doc's store begins with its header alone, not a cut (`new-store-uncut`).
    NewStoreUncut,
    /// A session's purge erases no deleted element (`purge-leaves-deleted`).
    PurgeLeavesDeleted,
    /// A doc is never due a cut (`cadence-off`).
    CadenceOff,
    /// The cadence's threshold drops its floor: `min(ceiling, n / divisor)`
    /// (`threshold-without-floor`).
    ThresholdWithoutFloor,
    /// The due check doesn't read the doc's bytes above its budget (`hard-trigger-off`).
    HardTriggerOff,
    /// A large uncut store is due forced, cut while editing goes on, not at idle
    /// (`live-cut-of-uncut-store`).
    LiveCutOfUncutStore,
    /// A clean unload doesn't cut (`no-cut-on-unload`).
    NoCutOnUnload,
    /// A load or a cut reads its stored records in a read transaction each, not in one
    /// (`read-per-record`).
    ReadPerRecord,
    /// The cut skips its debug assertion that the host owns S (`cut-skips-s-owner-check`).
    CutSkipsSOwnerCheck,
    /// A catch-up answer's parts are each checked and applied alone, not as one request
    /// (`catchup-per-part-check`).
    CatchupPerPartCheck,
    /// Each part of an answer is a sub-request of its own, whatever its size
    /// (`sub-request-per-part`).
    SubRequestPerPart,
    /// An answer over the sub-request budget goes as one request
    /// (`one-request-over-record-bytes`).
    OneRequestOverRecordBytes,
    /// Another change is let in between the version vector's capture and the re-cut
    /// (`edit-between-capture-and-recut`).
    EditBetweenCaptureAndRecut,
    /// The answer's merged update is relayed as it is, not re-cut (`relay-merged-update`).
    RelayMergedUpdate,
    /// The re-cut's version vector is captured after the apply (`recut-from-current-vv`).
    RecutFromCurrentVv,
    /// A relayed purge's record rewrites aren't taken (`answer-skips-rewrite`).
    AnswerSkipsRewrite,
    /// A multi-run answer is encoded as one frame (`single-frame-multi-run`).
    SingleFrameMultiRun,
    /// A part's index is reported without its sub-request's offset (`part-offset-dropped`).
    PartOffsetDropped,
    /// A one-part sub-request's decode refusal names no part (`one-part-unnamed`).
    OnePartUnnamed,
    /// A merged body's decode refusal names the sub-request's first part
    /// (`merged-body-gets-a-part`).
    MergedBodyGetsAPart,
    /// A group of parts refused for its size isn't split (`size-refusal-not-split`).
    SizeRefusalNotSplit,
    /// An edit's seqs are placed from a read of each edited root's whole text again, not from
    /// its hunks' ranges alone (`firsts-read-whole-text`).
    FirstsReadWholeText,
    /// An edit's hunks are checked against a read of each edited root's whole text again, not
    /// by its length and a bounded read at each hunk's ends (`check-hunks-read-whole-text`).
    CheckHunksReadWholeText,
    /// The hunk check takes every offset within the text as a character boundary
    /// (`hunk-boundary-unchecked`).
    HunkBoundaryUnchecked,
    /// The kit's hunk check is skipped on the native path (`hunk-check-skipped`): the hunks
    /// reach the engine unchecked, so only the engine's own check (and the adapter's backstop
    /// naming its refusals) is left.
    HunkCheckSkipped,
    /// The in-memory records ([`Records`]) copy every record they give the engine, as a source
    /// that doesn't lend does (`read-cow-default-on-records`).
    ReadCowDefaultOnRecords,
    /// A stored doc's records ([`StoredRecords`]) copy their pending tail and purge rewrites
    /// (`read-cow-default-on-stored-records`).
    ReadCowDefaultOnStoredRecords,
    /// A load's or a cut's records ([`Pinned`]) copy what they hold in memory
    /// (`read-cow-default-on-pinned`).
    ReadCowDefaultOnPinned,
    /// A doc's records ([`Backing`]) copy what their variant would lend
    /// (`read-cow-default-on-backing`).
    ReadCowDefaultOnBacking,
    /// In the single-writer mode, a change's S record isn't kept after its record
    /// (`commit-s-record-dropped`).
    CommitSRecordDropped,
    /// A load that lifted S doesn't write the S record it took (`open-stable-not-written`).
    OpenStableNotWritten,
    /// The cut sets S itself again, as before the single-writer mode (`cut-sets-stable`).
    CutSetsStable,
    /// The open's S-record write skips its check that the store's generation is the one the
    /// load read (`lift-ignores-moved-gen`).
    LiftIgnoresMovedGen,
    /// A purge's S record is kept before its rewrites and markers (`purge-s-before-marker`).
    PurgeSBeforeMarker,
    /// The copy blame's sampled check makes is the live doc's twin (`Engine::fork` at its
    /// version), sharing its memory, not a load of its records (`copy-as-twin`).
    CopyAsTwin,
    /// A purge's store switch is dropped, never released: the doc refuses every edit after it
    /// (`purge-switch-never-released`).
    PurgeSwitchNeverReleased,
    /// A stored doc's purge switch is released when the purge is staged, before the host's
    /// commit of it (`purge-switch-released-at-stage`).
    PurgeSwitchReleasedAtStage,
    /// A cut's store switch is dropped, never released: the doc refuses every edit after it
    /// (`cut-switch-never-released`).
    CutSwitchNeverReleased,
    /// A cut's store switch is released at its adoption, before the store's commit of the new
    /// generation (`cut-switch-released-before-commit`).
    CutSwitchReleasedBeforeCommit,
}

#[cfg(any(test, feature = "conformance"))]
pub(crate) use adapter_plant::planted;
#[cfg(test)]
pub(crate) use adapter_plant::under;
#[cfg(feature = "conformance")]
pub(crate) use adapter_plant::under_named;

#[cfg(not(any(test, feature = "conformance")))]
fn planted(_: AdapterPlant) -> bool {
    false
}

#[cfg(any(test, feature = "conformance"))]
mod adapter_plant {
    use super::AdapterPlant;
    use std::cell::Cell;

    impl AdapterPlant {
        fn named(name: &str) -> Option<Self> {
            Some(match name {
                "no-pending-tail" => AdapterPlant::NoPendingTail,
                "kit-drops-s-record" => AdapterPlant::DropsSRecord,
                "load-by-replay" => AdapterPlant::LoadByReplay,
                "set-s-on-reload" => AdapterPlant::SetSOnReload,
                "load-with-build-limits" => AdapterPlant::LoadWithBuildLimits,
                "reopen-keeps-replica" => AdapterPlant::ReopenKeepsReplica,
                "writer-drops-field" => AdapterPlant::WriterDropsField,
                "check-runs-without-hunks" => AdapterPlant::CheckRunsWithoutHunks,
                "native-ref-off-by-one" => AdapterPlant::NativeRefOffByOne,
                "writeback-sample-dropped" => AdapterPlant::WritebackSampleDropped,
                "limit-on-metered-walk" => AdapterPlant::LimitOnMeteredWalk,
                "overlay-ignored" => AdapterPlant::OverlayIgnored,
                "p0-ignores-disagreements" => AdapterPlant::P0IgnoresDisagreements,
                "cut-drops-s-record" => AdapterPlant::CutDropsSRecord,
                "cut-drops-checkpoint-parts" => AdapterPlant::CutDropsCheckpointParts,
                "no-op-entries-dropped" => AdapterPlant::NoOpEntriesDropped,
                "structured-before-text" => AdapterPlant::StructuredBeforeText,
                "winner-unmasked" => AdapterPlant::WinnerUnmasked,
                "check-runs-skips-structured" => AdapterPlant::CheckRunsSkipsStructured,
                "cut-ignores-pending" => AdapterPlant::CutIgnoresPending,
                "new-store-uncut" => AdapterPlant::NewStoreUncut,
                "purge-leaves-deleted" => AdapterPlant::PurgeLeavesDeleted,
                "cadence-off" => AdapterPlant::CadenceOff,
                "threshold-without-floor" => AdapterPlant::ThresholdWithoutFloor,
                "hard-trigger-off" => AdapterPlant::HardTriggerOff,
                "live-cut-of-uncut-store" => AdapterPlant::LiveCutOfUncutStore,
                "no-cut-on-unload" => AdapterPlant::NoCutOnUnload,
                "read-per-record" => AdapterPlant::ReadPerRecord,
                "cut-skips-s-owner-check" => AdapterPlant::CutSkipsSOwnerCheck,
                "catchup-per-part-check" => AdapterPlant::CatchupPerPartCheck,
                "sub-request-per-part" => AdapterPlant::SubRequestPerPart,
                "one-request-over-record-bytes" => AdapterPlant::OneRequestOverRecordBytes,
                "edit-between-capture-and-recut" => AdapterPlant::EditBetweenCaptureAndRecut,
                "relay-merged-update" => AdapterPlant::RelayMergedUpdate,
                "recut-from-current-vv" => AdapterPlant::RecutFromCurrentVv,
                "answer-skips-rewrite" => AdapterPlant::AnswerSkipsRewrite,
                "single-frame-multi-run" => AdapterPlant::SingleFrameMultiRun,
                "part-offset-dropped" => AdapterPlant::PartOffsetDropped,
                "one-part-unnamed" => AdapterPlant::OnePartUnnamed,
                "merged-body-gets-a-part" => AdapterPlant::MergedBodyGetsAPart,
                "size-refusal-not-split" => AdapterPlant::SizeRefusalNotSplit,
                "firsts-read-whole-text" => AdapterPlant::FirstsReadWholeText,
                "check-hunks-read-whole-text" => AdapterPlant::CheckHunksReadWholeText,
                "hunk-boundary-unchecked" => AdapterPlant::HunkBoundaryUnchecked,
                "hunk-check-skipped" => AdapterPlant::HunkCheckSkipped,
                "read-cow-default-on-records" => AdapterPlant::ReadCowDefaultOnRecords,
                "read-cow-default-on-stored-records" => AdapterPlant::ReadCowDefaultOnStoredRecords,
                "read-cow-default-on-pinned" => AdapterPlant::ReadCowDefaultOnPinned,
                "read-cow-default-on-backing" => AdapterPlant::ReadCowDefaultOnBacking,
                "commit-s-record-dropped" => AdapterPlant::CommitSRecordDropped,
                "open-stable-not-written" => AdapterPlant::OpenStableNotWritten,
                "cut-sets-stable" => AdapterPlant::CutSetsStable,
                "lift-ignores-moved-gen" => AdapterPlant::LiftIgnoresMovedGen,
                "purge-s-before-marker" => AdapterPlant::PurgeSBeforeMarker,
                "copy-as-twin" => AdapterPlant::CopyAsTwin,
                "purge-switch-never-released" => AdapterPlant::PurgeSwitchNeverReleased,
                "purge-switch-released-at-stage" => AdapterPlant::PurgeSwitchReleasedAtStage,
                "cut-switch-never-released" => AdapterPlant::CutSwitchNeverReleased,
                "cut-switch-released-before-commit" => AdapterPlant::CutSwitchReleasedBeforeCommit,
                _ => return None,
            })
        }
    }

    thread_local! {
        static PLANT: Cell<Option<AdapterPlant>> = const { Cell::new(None) };
    }

    /// Whether `p` is planted on this thread.
    pub(crate) fn planted(p: AdapterPlant) -> bool {
        PLANT.with(|c| c.get() == Some(p))
    }

    /// Run `f` with `p` planted on this thread when `MPC_ADAPTER_PLANT` names it (printed either
    /// way: a job's record shows the variable's name, not its value; a comma list may name
    /// several, each planted only in its own row); any other name is refused, so a misspelt
    /// plant can't pass as a clean run.
    pub(crate) fn under<R>(p: AdapterPlant, f: impl FnOnce() -> R) -> R {
        let v = std::env::var("MPC_ADAPTER_PLANT");
        println!("MPC_ADAPTER_PLANT={}", v.as_deref().unwrap_or("(unset)"));
        let on = v.as_deref().is_ok_and(|names| {
            names
                .split(',')
                .any(|name| match AdapterPlant::named(name) {
                    Some(named) => named == p,
                    None => unreachable!("MPC_ADAPTER_PLANT={name}: no such plant"),
                })
        });
        if !on {
            return f();
        }
        PLANT.with(|c| c.set(Some(p)));
        let r = f();
        PLANT.with(|c| c.set(None));
        r
    }

    /// [`under`] for the plant named `name`, for the conformance suite's rows (which can't name
    /// [`AdapterPlant`]); a name that is no plant is refused, as `MPC_ADAPTER_PLANT`'s are.
    #[cfg(feature = "conformance")]
    pub(crate) fn under_named<R>(name: &str, f: impl FnOnce() -> R) -> R {
        match AdapterPlant::named(name) {
            Some(p) => under(p, f),
            None => panic!("{name}: no such plant"),
        }
    }
}

/// The writer's engine config, as the store keeps it with each generation: the codec limits
/// the records were written under and the compaction switch, which the records' load must use
/// (a load under other limits could refuse records its writer admitted). Encoded as a version
/// byte (1), the compaction switch, the number of limit fields, then each as a u64 in the
/// order of [`limit_fields`]. A limit the engine adds later is absent from older rows and takes
/// the engine's default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WriterConfig {
    pub limits: kessel_crdt::codec::Limits,
    pub compaction: bool,
}

/// The limits' fields in their stored order (each as u64). `agents_per_client_update` is not
/// among them: the engine doesn't enforce it (deprecated), so a load can't depend on it.
fn limit_fields(l: &kessel_crdt::codec::Limits) -> [u64; 15] {
    [
        u64::from(l.agents_per_relay),
        l.alloc_per_input_byte as u64,
        l.alloc_slack as u64,
        l.base_age_runs,
        l.base_age_secs,
        l.checkpoint_part_bytes as u64,
        u64::from(l.events_per_update),
        l.frame_bytes as u64,
        l.live_doc_bytes as u64,
        u64::from(l.nesting_depth),
        u64::from(l.parents_per_event),
        l.record_bytes as u64,
        l.root_name_bytes as u64,
        l.string_bytes_per_op as u64,
        l.vv_part_bytes as u64,
    ]
}

/// The version of [`WriterConfig`]'s encoding.
const WRITER_CONFIG: u8 = 1;

impl WriterConfig {
    /// The config a doc's [`config`] sets: the engine's defaults today.
    fn of(c: &Config) -> Self {
        WriterConfig {
            limits: c.limits,
            compaction: c.compaction,
        }
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut fields = limit_fields(&self.limits);
        if planted(AdapterPlant::WriterDropsField) {
            fields[7] = kessel_crdt::codec::Limits::default().frame_bytes as u64;
        }
        let mut out = vec![WRITER_CONFIG, u8::from(self.compaction), fields.len() as u8];
        for f in fields {
            out.extend_from_slice(&f.to_le_bytes());
        }
        out
    }

    /// The config a stored encoding names; `None` when it isn't one (a stored row this build
    /// can't read is damage, the caller's to report).
    pub(crate) fn decode(b: &[u8]) -> Option<Self> {
        let (head, rest) = b.split_first_chunk::<3>()?;
        let [version, compaction, n] = *head;
        if version != WRITER_CONFIG || compaction > 1 || rest.len() != usize::from(n) * 8 {
            return None;
        }
        let v: Vec<u64> = rest
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().expect("8 bytes")))
            .collect();
        let get = |i: usize| v.get(i).copied();
        let mut l = kessel_crdt::codec::Limits::default();
        macro_rules! set {
            ($i:expr, $with:ident, $t:ty) => {
                if let Some(x) = get($i) {
                    l = l.$with(<$t>::try_from(x).ok()?);
                }
            };
            ($i:expr, $with:ident) => {
                if let Some(x) = get($i) {
                    l = l.$with(x);
                }
            };
        }
        set!(0, with_agents_per_relay, u32);
        set!(1, with_alloc_per_input_byte, usize);
        set!(2, with_alloc_slack, usize);
        set!(3, with_base_age_runs);
        set!(4, with_base_age_secs);
        set!(5, with_checkpoint_part_bytes, usize);
        set!(6, with_events_per_update, u32);
        set!(7, with_frame_bytes, usize);
        set!(8, with_live_doc_bytes, usize);
        set!(9, with_nesting_depth, u32);
        set!(10, with_parents_per_event, u32);
        set!(11, with_record_bytes, usize);
        set!(12, with_root_name_bytes, usize);
        set!(13, with_string_bytes_per_op, usize);
        set!(14, with_vv_part_bytes, usize);
        Some(WriterConfig {
            limits: l,
            compaction: compaction == 1,
        })
    }
}

/// The engine's load of `records` under `config`, with the writer's limits and compaction when a
/// store holds them (the plant `load-with-build-limits`: the build's) and the write-back
/// sample's rate `sample` (`Config::writeback_sample`), the planted shortcut installed again.
/// The schema's roots go to the engine under `rule` ([`native_schema`]).
fn load(
    schema: &Schema,
    rule: RootRule,
    config: Config,
    writer: Option<&WriterConfig>,
    sample: u32,
    records: &dyn RecordSource,
) -> Result<(NDoc, kessel_crdt::erase::LoadReport), DocError> {
    let config = match writer {
        Some(w) if !planted(AdapterPlant::LoadWithBuildLimits) => {
            config.with_limits(w.limits).with_compaction(w.compaction)
        }
        _ => config,
    };
    let config = if planted(AdapterPlant::WritebackSampleDropped) {
        config
    } else {
        config.with_writeback_sample(sample)
    };
    #[cfg(test)]
    LOAD_SAMPLE.with(|c| c.set(Some(config.writeback_sample)));
    let (doc, report) = NDoc::load(native_schema(schema, rule)?, config, records)
        .map_err(|f| err(schema, None, f.refusal))?;
    Ok((doc, report))
}

/// The nonce record 0 of `records` holds (its store header's), by the engine's decoder.
fn header_nonce(records: &dyn RecordSource) -> Option<[u8; 16]> {
    let first = records.read(RecordIndex(0))?;
    let rs =
        kessel_crdt::codec::Codec::decode_records(Untrusted(&first), &kessel_crdt::DEFAULT_LIMITS)
            .ok()?;
    match rs.as_slice() {
        [one] => match &one.body {
            kessel_crdt::codec::RecordBody::Header(h) => Some(h.nonce),
            _ => None,
        },
        _ => None,
    }
}

/// The write-back sample's rate a doc's loads run with unless the host gives its own
/// ([`NativeDoc::from_store_sampled`]): one streaming text load of a store in 8 also runs the
/// engine's old write-back check beside its in-stream one, failing closed on a disagreement and
/// counting it ([`native_load_checks`]). The default rate; a host may lower it (one in 64, say)
/// and keep it on.
pub(crate) const WRITEBACK_SAMPLE_SOAK: u32 = 8;

/// The native engine's load checks in this process, for the host's status. A load that met a
/// write-back disagreement or a failed build check was refused, the engine's own error
/// (nothing opened); a nonzero [`NativeLoadChecks::p0`] says the engine is wrong: a serious bug
/// to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct NativeLoadChecks {
    /// Streaming text loads that ran the write-back sample (release builds: a debug build
    /// cross-checks every load instead, and this stays as it was there whatever the rate).
    pub writeback_samples: u64,
    /// Loads where the sampled old check (in a debug build, every load's) disagreed with the
    /// in-stream one.
    pub writeback_disagreements: u64,
    /// Loads refused because the engine's bulk build failed its own self-check.
    pub build_check_failures: u64,
}

impl NativeLoadChecks {
    /// The engine bugs these checks met: write-back disagreements plus build-check failures.
    /// Zero is healthy; any other count is a serious bug to report. Samples alone are not.
    pub fn p0(&self) -> u64 {
        let disagreements = if planted(AdapterPlant::P0IgnoresDisagreements) {
            0
        } else {
            self.writeback_disagreements
        };
        disagreements.saturating_add(self.build_check_failures)
    }
}

/// The native engine's load checks in this process so far (the engine's own meter, field for
/// field), for the host's status: [`NativeLoadChecks::p0`] nonzero is a serious engine bug to report.
pub fn native_load_checks() -> NativeLoadChecks {
    let m = kessel_crdt::engine::load_check_meter();
    NativeLoadChecks {
        writeback_samples: m.writeback_samples,
        writeback_disagreements: m.writeback_disagreements,
        build_check_failures: m.build_check_failures,
    }
}

#[cfg(test)]
thread_local! {
    /// Test builds only: the write-back sample's rate the last load on this thread passed the
    /// engine (`Config::writeback_sample`).
    pub(crate) static LOAD_SAMPLE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// Test builds only: the plant `limit-on-metered-walk`'s limit, the row's.
    pub(crate) static PLANTED_LOAD_UNITS: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
    /// Test builds only: loads from the kit's store through the engine's record load.
    pub(crate) static RECORD_LOADS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Test builds only: run once, just before a load writes the S record it took (the open's
    /// lift): the rows' other writer, and their kill point (`true`: the open stops there, failed,
    /// nothing written).
    #[allow(clippy::type_complexity)]
    pub(crate) static BEFORE_LIFT_WRITE: std::cell::RefCell<Option<Box<dyn FnOnce() -> bool>>> = const { std::cell::RefCell::new(None) };
    /// Test builds only: loads that lifted S (took an S record to write), on this thread.
    pub(crate) static LIFTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Test builds only: the next change's S record isn't kept, as a process stopped between a
    /// change's record and its S record would leave the store.
    pub(crate) static DROP_NEXT_S: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Test builds only: the next purges on this thread read the doc's records through
    /// [`HideEarlier`] (every record but the last two hidden), so the engine refuses the erasure
    /// of a record it must rewrite.
    pub(crate) static PURGE_READS_HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Test builds only: reads of a root's whole text by this adapter on this thread (each
    /// walks every leaf of the engine's rope: O(the text)).
    pub(crate) static WHOLE_TEXT_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Test builds only: the next change's first list or map entry is made wrong before the
    /// adapter's check reads it (the row of that check).
    pub(crate) static WRONG_NEXT_ENTRY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test builds only: make the first list or map entry of `applied` wrong (a live index after it
/// that no read gives).
#[cfg(test)]
fn wrong_entry(applied: &mut [Applied]) {
    for a in applied {
        match a {
            Applied::List { ops, .. } if !ops.is_empty() => {
                ops[0].index_after = Some(ops[0].index_after.map_or(usize::MAX, |i| i + 1000));
                return;
            }
            Applied::Map { ops, .. } if !ops.is_empty() => {
                ops[0].after = Some(Value::Str("a value no read gives".into()));
                return;
            }
            _ => {}
        }
    }
}

/// Which flow opened a store switch the adapter releases (module docs: store switches): a purge
/// (the doc's own, or a relayed purge's rewrite), or a cut's adoption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwitchOf {
    Purge,
    Cut,
}

/// A pending purge's part of the host's commit ([`NativeDoc::pending_purge`]).
// read by the rows today; the session's native wiring (with the sync daemon) reads it
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct PendingPurge<'a> {
    /// The earlier records the store holds, with their new bytes, by index, in index order.
    pub rewrites: Vec<(u64, &'a [u8])>,
    /// Where the purge's marker(s) start among the pending records.
    pub split: usize,
    /// This instance's hold on the doc in the store.
    pub hold: &'a Arc<crate::store::OpenMark>,
    /// The generation this instance last saw its store hold: the purge's records are made on
    /// it, and the store refuses them once its row moved ([`crate::store::NativePurgeWrite`]).
    pub from: &'a crate::store::NativeGen,
}

/// A copy maker for one native doc ([`NativeDoc::copier`]), taken under the session's lock: the
/// doc's records as they stand then (a stored doc's generation read through one snapshot of its
/// store, with its overlay and pending tail; a doc no store holds, its in-memory records), its
/// keys (digest key, store secret, its store's nonce) and its writer config. The copy itself
/// is loaded off the lock ([`NativeCopier::load`]: blame's sampled check). Never printed (no
/// `Debug`).
pub(crate) struct NativeCopier {
    schema: Schema,
    rule: RootRule,
    key: [u8; 32],
    store_secret: StoreSecret,
    store_nonce: [u8; 16],
    writer: Option<WriterConfig>,
    writeback_sample: u32,
    records: Records,
    /// The plant `copy-as-twin` only (test and conformance builds): the copy is the live doc's
    /// twin (`Engine::fork` at its version), which shares its memory.
    twin: Option<NDoc>,
}

impl NativeCopier {
    /// The copy: the engine's own load of the records [`NativeDoc::copier`] took, in the
    /// single-writer mode, under the doc's keys and writer config. It is rebuilt from the record
    /// bytes (the checkpoint, checked under the store's MAC, then each later record through the
    /// store's check), sharing no memory with the live doc. Below the doc's last checkpoint its
    /// blame comes from the checkpoint's stored runs; only the changes since are recomputed. So a
    /// check on it compares the live doc's memory with what the store holds, not a full
    /// re-derivation. The load's S record (a lift, when the store's latest S record is behind its
    /// head) is dropped: the copy writes nothing, and holds no store to write to.
    pub(crate) fn load(self) -> Result<NativeCopy, DocError> {
        if let Some(doc) = self.twin {
            return Ok(NativeCopy {
                doc,
                schema: self.schema,
            });
        }
        #[allow(unused_mut)] // the test builds' key hooks change it
        let mut config = config(self.key, &self.store_secret, self.store_nonce, true);
        #[cfg(test)]
        copy_test_hooks::keys_for_copy(&mut config);
        let (doc, _lift) = load(
            &self.schema,
            self.rule,
            config,
            self.writer.as_ref(),
            self.writeback_sample,
            &self.records,
        )?;
        #[cfg(test)]
        COPY_LOADS.with(|n| n.set(n.get() + 1));
        Ok(NativeCopy {
            doc,
            schema: self.schema,
        })
    }
}

/// What a new doc under one native doc's keys needs ([`NativeDoc::keyed`]): its schema and
/// keys, for the engine switch's docs made in memory. Never printed (no `Debug`).
pub(crate) struct NativeKeyed {
    schema: Schema,
    rule: RootRule,
    key: [u8; 32],
    store_secret: StoreSecret,
}

impl NativeKeyed {
    /// A new, empty doc under these keys and root rule, cut from the start, its records in
    /// memory ([`NativeDoc::new_detached`]), with the position its cut stands for.
    pub(crate) fn new_detached(&self) -> Result<(NativeDoc, u64), DocError> {
        NativeDoc::new_detached_under(&self.schema, self.rule, self.key, self.store_secret.clone())
    }

    /// A doc under these keys and root rule from its records in memory
    /// ([`NativeDoc::load_detached`]).
    pub(crate) fn load_records(
        &self,
        records: &[Vec<u8>],
        writer: &[u8],
        base: u64,
        cut: usize,
    ) -> Result<NativeDoc, DocError> {
        NativeDoc::load_detached_under(
            &self.schema,
            self.rule,
            self.key,
            self.store_secret.clone(),
            records,
            writer,
            base,
            cut,
        )
    }
}

/// A copy of a native doc ([`NativeCopier::load`]), read-only by construction: it holds the
/// engine's doc and nothing to write with (no records, no store, no hold on the doc), and reads
/// only blame's runs. Never printed (no `Debug`).
pub(crate) struct NativeCopy {
    doc: NDoc,
    schema: Schema,
}

impl NativeCopy {
    /// Root `root`'s blame runs, as [`EngineDoc::blame_runs`] reads them from a live doc.
    pub(crate) fn blame_runs(&self, root: &str) -> Result<Vec<BlameRun>, DocError> {
        blame_runs_of(&self.doc, root).map_err(|r| err(&self.schema, None, r))
    }

    /// What the copy's clocks count: Unicode scalars.
    pub(crate) fn units(&self) -> Units {
        Units::Scalars
    }

    /// The largest clock the engine makes.
    pub(crate) fn max_clock(&self) -> u64 {
        MAX_SEQ
    }
}

/// `doc`'s blame runs of `root`, in the kit's form.
fn blame_runs_of(doc: &NDoc, root: &str) -> Result<Vec<BlameRun>, Refusal> {
    Ok(doc
        .blame_runs(root)?
        .into_iter()
        .map(|r| BlameRun {
            bytes: r.bytes,
            client: r.inserted.agent.get(),
            clock: r.inserted.seq.get(),
        })
        .collect())
}

/// A native doc (module docs).
pub(crate) struct NativeDoc {
    doc: NDoc,
    records: Backing,
    /// The writer config of a stored doc's generation (its load runs under it); `None` for a
    /// doc no store holds made under the defaults ([`config`]'s).
    writer: Option<WriterConfig>,
    /// The write-back sample's rate this doc's loads run with (`Config::writeback_sample`;
    /// [`WRITEBACK_SAMPLE_SOAK`] unless the host gave its own).
    writeback_sample: u32,
    /// The apply position of the last cut its store holds (its generation's base: the changes
    /// up to it are folded into the checkpoint); 0 for a doc no store holds. The cadence counts
    /// the changes since it (`cut.rs`).
    base: u64,
    /// The sync layer owns this doc's S: Replica peers are admitted, whose S can differ from
    /// the host's. Off (the host owns S, as the daemon's only engine writer) unless the session's
    /// wiring calls [`NativeDoc::take_s_from_sync_layer`]; the kit's cut, which sets S itself, then
    /// doesn't run (`cut.rs`).
    s_by_sync_layer: bool,
    /// Whether the doc's own edits ask the engine for their hunks (`Change::applied`). On by
    /// default; off, edits go through `Engine::edit_without_hunks` and the change carries none
    /// (the kit's applied report is built from the edits themselves either way).
    hunks: bool,
    /// When the doc is due a cut (`cut.rs`): the host's `Config::native_cut_cadence`.
    cadence: crate::session::CutCadence,
    /// A doc made by [`NativeDoc::new_detached`]: how many of its first records, from the first,
    /// are its cut (its records after them are its changes since, the tail of the generation
    /// the host writes). 0 for any other doc.
    first_cut: usize,
    /// The digest key: kept to load this doc's records again ([`NativeDoc::reopen`],
    /// [`NativeDoc::reload`]; the store's record load). Never printed (no `Debug`), never written
    /// anywhere.
    key: [u8; 32],
    /// The doc's store secret: kept to load its records again, as the digest key is. The
    /// host's, per doc, kept outside the kit's store ([`crate::NativeKeys`]). Never printed
    /// (no `Debug`), never sent, never written anywhere by this adapter.
    store_secret: StoreSecret,
    /// The nonce of this doc's store (its record 0's): the kit's, made for each new store and
    /// never reused ([`new_store_nonce`]). Kept with the keys; not secret, but never printed.
    store_nonce: [u8; 16],
    schema: Schema,
    /// Which of the schema's roots the engine is given ([`RootRule`]): every load of this doc
    /// (its reloads, its reopen, its copies) runs under the one it was made with.
    rule: RootRule,
    /// Its replica was dropped after an apply error and couldn't be reopened from its records:
    /// everything after is refused ([`DocError::Pending`]).
    poisoned: bool,
    /// Whether it runs in the engine's single-writer mode ([`config`]): every doc a store holds
    /// or a session opens; never a doc built in memory by a relay. Its reloads and reopens keep it.
    single: bool,
    /// The store switch a stored doc's staged purge opened (its own, or a relayed purge's
    /// rewrite), held until the host's commit of the purge (module docs: store switches);
    /// `None` when none is owed. Dropped with the engine that opened it ([`NativeDoc::reopen`]).
    switch: Option<SwitchPending>,
    /// Test builds and the conformance suite only: the next apply errs after the engine
    /// applied it ([`NativeDoc::fail_next_apply`]), and how many times the replica was reopened.
    #[cfg(any(test, feature = "conformance"))]
    test: TestHooks,
}

/// The test hooks' state (test builds and the `conformance` feature only).
#[cfg(any(test, feature = "conformance"))]
#[derive(Default)]
struct TestHooks {
    reopens: u32,
}

/// The kit's rule for the native engine: text roots only. A file type with a list or map root
/// isn't switched to it until lists get the engine's placement rules: its first such root is
/// refused ([`DocError::RootKindNotNative`]). Checked where the engine is chosen
/// (`Doc::new_on`, `Doc::load_on`) and again by [`native_schema`].
pub(crate) fn native_roots(schema: &Schema) -> Result<(), DocError> {
    match schema.roots.iter().find(|(_, kind)| *kind != Kind::Text) {
        Some((root, kind)) => Err(DocError::RootKindNotNative {
            root: (*root).to_owned(),
            kind: *kind,
        }),
        None => Ok(()),
    }
}

/// Test builds only: a change's identities as `(client, first seq, seqs)`, one per author's run
/// ([`NativeDoc::change_ids_at`]'s form).
#[cfg(test)]
pub(crate) type ChangeIds = Vec<(ClientId, u64, u64)>;

/// Which of a kit schema's roots a native doc gives the engine. Every doc a host opens is
/// [`RootRule::TextOnly`]; the doc keeps its rule, so its reloads, reopens and copies load
/// under the one it was made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootRule {
    /// Text roots only ([`native_roots`]): a list or map root is refused.
    TextOnly,
    /// Text, movable-list and map roots, each as the engine's own kind ([`native_kind`]).
    /// Test builds only make such a doc (the rows of list and map roots on a native store).
    #[cfg_attr(not(test), allow(dead_code))]
    Structured,
}

/// The engine's root kind for a kit kind: text, movable list and map are the engine's own (the
/// last two from [`structured::root_kind`]); every other kind is `Unsupported`, as
/// `check_schema` answers it first on every real path: the engine has no rich text, plain list
/// or tree root, and the kit implements those on no engine.
fn native_kind(kind: Kind) -> Result<RootKind, DocError> {
    match kind {
        Kind::Text => Ok(RootKind::Text),
        k => structured::root_kind(k).ok_or(DocError::Unsupported(k)),
    }
}

/// The engine's schema for a kit schema under `rule`: with [`RootRule::TextOnly`], text roots
/// only ([`native_roots`]); each root then as its engine kind ([`native_kind`]).
fn native_schema(schema: &Schema, rule: RootRule) -> Result<NSchema, DocError> {
    if rule == RootRule::TextOnly {
        native_roots(schema)?;
    }
    let roots = schema
        .roots
        .iter()
        .map(|(name, kind)| native_kind(*kind).map(|k| Root::new(*name, k)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(NSchema::default().with_roots(roots))
}

/// How many store nonces this process has made: one input to each, so no two inputs are the
/// same.
static NONCES_MADE: AtomicU64 = AtomicU64::new(0);

/// A fresh nonce for a new store. The engine takes no randomness: a new store's record 0
/// carries the caller's 16 bytes (`MPCE-E582 store_nonce_invalid` without them, or all zero,
/// or equal to a key), and they must never be reused, so two stores under the same keys never
/// verify each other's records. Every path that makes a store calls this: a new doc, the
/// relay-based load (a new store holding a state), and the empty replica after a failed reopen.
///
/// The generator (the kit's, with no new dependency): the first 16 bytes of SHA-256 over two
/// draws of std's `RandomState` (keys seeded from the OS, a new pair per draw), the time in
/// nanoseconds, the process id and a process-wide counter. Never all zero.
fn new_store_nonce() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    loop {
        let n = NONCES_MADE.fetch_add(1, Ordering::Relaxed);
        let mut input = Vec::with_capacity(48);
        for draw in 0..2u64 {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(n);
            h.write_u64(draw);
            input.extend_from_slice(&h.finish().to_le_bytes());
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        input.extend_from_slice(&nanos.to_le_bytes());
        input.extend_from_slice(&std::process::id().to_le_bytes());
        input.extend_from_slice(&n.to_le_bytes());
        let digest = crate::hash::sha256(&input);
        let mut nonce = [0u8; 16];
        nonce.copy_from_slice(&digest[..16]);
        if nonce != [0; 16] {
            return nonce;
        }
    }
}

/// Test builds only: a doc's records with every record before `keep_from` unreadable (a
/// store that lost them), for the row of a purge the engine refuses partway
/// ([`PURGE_READS_HIDDEN`]).
#[cfg(test)]
struct HideEarlier<'a> {
    records: &'a Backing,
    keep_from: u64,
}

#[cfg(test)]
impl RecordSource for HideEarlier<'_> {
    fn len(&self) -> u64 {
        self.records.len()
    }

    fn byte_len(&self) -> u64 {
        self.records.byte_len()
    }

    fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    fn read(&self, at: RecordIndex) -> Option<Vec<u8>> {
        (at.0 >= self.keep_from)
            .then(|| self.records.read(at))
            .flatten()
    }

    fn read_cow(&self, at: RecordIndex) -> Option<Cow<'_, [u8]>> {
        (at.0 >= self.keep_from)
            .then(|| self.records.read_cow(at))
            .flatten()
    }
}

/// The engine config of a native doc: the one place one is made, always with the store's
/// secret and the nonce of the store it makes or reads (a test holds this file to one), and
/// never a raise of the engine's load ceiling (`load_walk_per_record`: none; a record's walk at
/// load is bounded by its own ceiling, and only the host's keeping S advancing shortens it).
///
/// `single`: the engine's single-writer mode (the module docs' "One writer, S at the head"),
/// on for every doc a store holds or a session opens ([`stored_mode`]); off only for the docs
/// built in memory by relaying another doc's state (feature `native-replicas`), which no store
/// holds and nothing writes.
fn config(
    key: [u8; 32],
    store_secret: &StoreSecret,
    store_nonce: [u8; 16],
    single: bool,
) -> Config {
    in_mode(
        Config::new(DigestKey::from_bytes(key))
            .with_store_secret(store_secret.clone())
            .with_store_nonce(StoreNonce::from_bytes(store_nonce))
            .with_load_walk_per_record(None),
        single,
    )
}

/// `config` in the single-writer mode: every doc, without feature `native-replicas`. The engine
/// starts every config in the mode (`Config::new`), and its setter is behind its unstable
/// multi-writer feature, which only `native-replicas` turns on: nothing to set here.
fn in_mode(config: Config, single: bool) -> Config {
    debug_assert!(
        single,
        "a doc outside the single-writer mode is the replica side's"
    );
    let _ = single;
    config
}

/// The cut's S step when the doc doesn't keep S at its head itself (`cut.rs`): only a doc
/// outside the single-writer mode, which the replica side alone makes (`cut_sets_stable`,
/// feature `native-replicas`), or the plant `cut-sets-stable`. Without the feature every doc is
/// in the mode, so the step is never needed: refused.
fn stable_for_cut(
    doc: &mut NDoc,
    schema: &Schema,
    source: &dyn RecordSource,
) -> Result<Option<kessel_crdt::Canonical>, DocError> {
    {
        let _ = (doc, schema, source);
        Err(DocError::NativeOneReplica)
    }
}

/// Whether a doc a store holds (made, imported, loaded, reloaded or reopened) runs in the
/// engine's single-writer mode: always, but in the replica side's rows that relay between
/// stored docs (`plain_stored_docs_for_tests`, feature `native-replicas`).
fn stored_mode() -> bool {
    !plain_stored_for_tests()
}

/// Test builds only: whether the replica side's `plain_stored_docs_for_tests` is in force on
/// this thread (never, without feature `native-replicas`).
#[cfg(test)]
fn plain_stored_for_tests() -> bool {
    PLAIN_STORED_FOR_TESTS.with(std::cell::Cell::get)
}

/// Outside test builds: never.
#[cfg(not(test))]
fn plain_stored_for_tests() -> bool {
    false
}

#[cfg(test)]
thread_local! {
    static PLAIN_STORED_FOR_TESTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl NativeDoc {
    /// [`NativeDoc::new_keyed`] under the root rule `rule` ([`RootRule`]), with these codec
    /// limits for its records (`None`: the engine's defaults, [`config`]'s); with `Some`, the
    /// doc keeps them as its writer's config, which its reloads use and a store keeps with its
    /// generations.
    fn new_keyed_under(
        schema: &Schema,
        rule: RootRule,
        key: [u8; 32],
        store_secret: StoreSecret,
        limits: Option<kessel_crdt::codec::Limits>,
        single: bool,
    ) -> Result<Self, DocError> {
        let store_nonce = new_store_nonce();
        let config = config(key, &store_secret, store_nonce, single);
        let writer = limits.map(|l| WriterConfig {
            limits: l,
            compaction: config.compaction,
        });
        let config = match &writer {
            Some(w) => config.with_limits(w.limits),
            None => config,
        };
        let mut doc =
            NDoc::new(native_schema(schema, rule)?, config).map_err(|r| err(schema, None, r))?;
        let mut records = Records::default();
        let header = doc.header_record().map_err(|r| err(schema, None, r))?;
        records.push(header.as_bytes());
        // no live native doc keeps its history in memory: the encoders read the records
        doc.evict_history();
        Ok(NativeDoc {
            doc,
            records: Backing::Memory(records),
            writer,
            writeback_sample: WRITEBACK_SAMPLE_SOAK,
            base: 0,
            s_by_sync_layer: false,
            hunks: true,
            cadence: crate::session::CutCadence::BETA,
            first_cut: 0,
            key,
            store_secret,
            store_nonce,
            schema: *schema,
            rule,
            poisoned: false,
            single,
            switch: None,
            #[cfg(any(test, feature = "conformance"))]
            test: TestHooks::default(),
        })
    }

    /// The same doc loaded from its records (the engine's own load: what a doc holds at
    /// rest), sharing them.
    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn reload(&self) -> Result<Self, DocError> {
        self.usable()?;
        Ok(NativeDoc {
            doc: self.load_records()?,
            records: self.records.clone(),
            writer: self.writer.clone(),
            writeback_sample: self.writeback_sample,
            base: self.base,
            s_by_sync_layer: self.s_by_sync_layer,
            hunks: self.hunks,
            cadence: self.cadence,
            first_cut: self.first_cut,
            key: self.key,
            store_secret: self.store_secret.clone(),
            store_nonce: self.store_nonce,
            schema: self.schema,
            rule: self.rule,
            poisoned: false,
            single: self.single,
            switch: None,
            test: TestHooks::default(),
        })
    }

    /// The engine's load of this doc's records (its store: record 0 holds its nonce), under
    /// its writer's config when a store holds it.
    fn load_records(&self) -> Result<NDoc, DocError> {
        self.load_records_reported().map(|(doc, _)| doc)
    }

    /// Refused once the replica couldn't be reopened ([`NativeDoc::reopen`]).
    fn usable(&self) -> Result<(), DocError> {
        if self.poisoned {
            Err(DocError::Pending)
        } else {
            Ok(())
        }
    }

    /// The codec limits this doc's records are written under (and its engine runs on): its
    /// writer's, or the engine's defaults for a doc made under them ([`config`]'s).
    pub(crate) fn limits(&self) -> kessel_crdt::codec::Limits {
        self.writer
            .as_ref()
            .map_or(kessel_crdt::DEFAULT_LIMITS, |w| w.limits)
    }

    /// Hardening: drop the replica and reopen it from its records. If that load fails, the
    /// doc keeps an empty replica (nothing of the dropped one) and refuses everything after.
    fn reopen(&mut self) {
        #[cfg(any(test, feature = "conformance"))]
        {
            self.test.reopens += 1;
        }
        if planted(AdapterPlant::ReopenKeepsReplica) {
            return;
        }
        // a switch the dropped engine opened goes with it: the reopened one owes none
        self.switch = None;
        match self.load_records() {
            Ok(doc) => self.doc = doc,
            Err(_) => {
                self.poisoned = true;
                // a new, empty store: its own nonce
                let store_nonce = new_store_nonce();
                let config = config(self.key, &self.store_secret, store_nonce, self.single);
                if let Ok(mut empty) = native_schema(&self.schema, self.rule)
                    .and_then(|s| NDoc::new(s, config).map_err(|r| err(&self.schema, None, r)))
                {
                    empty.evict_history();
                    self.doc = empty;
                    self.store_nonce = store_nonce;
                }
            }
        }
    }

    /// Test builds and the conformance suite only: make the next apply after a passed check
    /// (a relay, a client's update) err after the engine applied it, as an engine error would.
    /// Only the replica side (feature `native-replicas`) applies after a check; without it no
    /// such apply reaches a native doc, and this does nothing.
    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn fail_next_apply(&mut self) {
        // without the replica side, nothing (and no empty body left in a public cut)
        let _ = self;
    }

    /// Test builds and the conformance suite only: how many times the replica was reopened.
    #[cfg(any(test, feature = "conformance"))]
    pub(crate) fn reopens(&self) -> u32 {
        self.test.reopens
    }

    /// The conformance suite only: the engine's relative position at byte offset `at` of
    /// text root `root` (`ReadText::rel_pos`), stuck to the scalar after the offset (`after`)
    /// or before it. `None` when there is no scalar on that side (the engine's position at the
    /// root's start or end), as the Yrs hook answers.
    #[cfg(feature = "conformance")]
    pub(crate) fn rel_pos(
        &self,
        root: &str,
        at: usize,
        after: bool,
    ) -> Result<Option<kessel_crdt::text::RelPos>, DocError> {
        use kessel_crdt::text::Assoc;
        self.usable()?;
        let assoc = if after { Assoc::After } else { Assoc::Before };
        let pos = self
            .doc
            .rel_pos(root, at, assoc)
            .map_err(|r| self.err(None, r))?;
        Ok(pos.elem.is_some().then_some(pos))
    }

    /// The conformance suite only: where `pos` is now in text root `root`, as a byte offset
    /// (`ReadText::resolve`); `None` when its element isn't in this doc.
    #[cfg(feature = "conformance")]
    pub(crate) fn resolve_rel(
        &self,
        root: &str,
        pos: &kessel_crdt::text::RelPos,
    ) -> Result<Option<usize>, DocError> {
        self.usable()?;
        self.doc.resolve(root, pos).map_err(|r| self.err(None, r))
    }

    /// The conformance suite only: everything this doc keeps at rest, for a byte scan: every
    /// record (its in-memory records, or a stored doc's records with its pending tail and
    /// purge rewrites), then its encoded state.
    #[cfg(feature = "conformance")]
    pub(crate) fn kept_bytes(&self) -> Result<Vec<Vec<u8>>, DocError> {
        let n = self.records.len();
        let mut out = Vec::with_capacity(usize::try_from(n).unwrap_or(0) + 1);
        for i in 0..n {
            out.push(
                self.records
                    .read(RecordIndex(i))
                    .ok_or_else(|| DocError::Malformed(format!("record {i} of {n} unreadable")))?,
            );
        }
        out.push(self.encode_state()?);
        Ok(out)
    }

    fn err(&self, client: Option<ClientId>, r: Refusal) -> DocError {
        match r {
            Refusal::MissingDeps { missing } => {
                let have = self.doc.next_seq(missing.agent).get();
                missing_deps(missing.agent.get(), missing.seq.get(), have)
            }
            r => err(&self.schema, client, r),
        }
    }

    fn agent(client: ClientId) -> Result<AgentId, DocError> {
        AgentId::new(client).ok_or(DocError::BadClient(client))
    }

    /// Keep a change's record and, in the single-writer mode, its S record right after it: the
    /// host's commit writes both in the change's one transaction (the session's `commit_rows`).
    /// A purge's S record goes after its rewrites and markers instead ([`NativeDoc::purge_spans`]).
    fn took(&mut self, change: &Change) {
        self.took_record(change);
        self.took_stable(change);
    }

    /// Keep a change's own record (the store keeps its own copy too).
    fn took_record(&mut self, change: &Change) {
        if let Some(r) = &change.record {
            self.records.push(r.as_bytes(), Some(change.at.get()));
        }
    }

    /// Keep the S record a change took in the single-writer mode (S moved to the head), as the
    /// next record ([`NativeDoc::keep_stable_record`]). None outside the mode.
    fn took_stable(&mut self, change: &Change) {
        #[cfg(test)]
        if DROP_NEXT_S.with(|d| d.replace(false)) {
            return;
        }
        if let Some(r) = &change.stable_record {
            if planted(AdapterPlant::CommitSRecordDropped) {
                return;
            }
            self.keep_stable_record(r.as_bytes());
        }
    }

    /// A new, empty doc whose engine store is the kit's, **cut from the start**: S at its head
    /// (S = F, the empty version), then the kit's cut of it ([`NativeDoc::cut_records`]), so its
    /// store begins as a cut, record 0 its header and record 1 its checkpoint, as every store a
    /// cut writes. Those records, the writer's config and the cut's position go to doc `id` in
    /// `store` at once as its generation 0 ([`crate::store::DocStore::put_native_store`]: the
    /// store's first engine store stamps format 8 with the native bit), and every record after
    /// is read from there and the pending tail. The cut's store switch is released once that
    /// write commits (module docs: store switches). The one path that makes a stored native doc
    /// (no import or load from text makes one yet: [`NativeDoc::load_keyed`]'s doc is held in
    /// memory).
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new_stored(
        schema: &Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
    ) -> Result<Self, DocError> {
        Self::new_stored_under(
            schema,
            RootRule::TextOnly,
            key,
            store_secret,
            store,
            id,
            None,
        )
    }

    /// The limits [`NativeDoc::new_detached`] makes a doc under: `None`, the engine's defaults
    /// (the kit never changes them), but for the plant `beta-limits-changed`.
    fn new_doc_limits() -> Option<kessel_crdt::codec::Limits> {
        // the plant: the kit makes its native docs under limits of its own
        crate::beta_plant::planted("beta-limits-changed").then(|| {
            kessel_crdt::DEFAULT_LIMITS
                .with_string_bytes_per_op(kessel_crdt::DEFAULT_LIMITS.string_bytes_per_op / 2)
        })
    }

    /// The per-change string limit of a doc [`NativeDoc::new_detached`] makes (its live-text
    /// cap), known with no keys and no doc: what a switch to the native engine checks before it
    /// asks for the doc's keys.
    pub(crate) fn new_doc_string_bytes() -> usize {
        Self::new_doc_limits()
            .unwrap_or(kessel_crdt::DEFAULT_LIMITS)
            .string_bytes_per_op
    }

    /// A new, empty doc made as [`NativeDoc::new_stored`] makes one (its records begin cut: S at
    /// its head, the empty version, then the kit's cut), whose records stay in memory until the
    /// host writes them with the doc it makes: the native import's one transaction
    /// ([`crate::store::DocStore::create_imported_native`], with [`NativeDoc::first_records`]),
    /// after which [`NativeDoc::bind_store`] moves the doc onto the store. Under the engine's
    /// default limits ([`config`]'s): the kit never changes them. Returns the doc and the
    /// position its cut stands for.
    pub(crate) fn new_detached(
        schema: &Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
    ) -> Result<(Self, u64), DocError> {
        Self::new_detached_under(schema, RootRule::TextOnly, key, store_secret)
    }

    /// [`NativeDoc::new_detached`] under the root rule `rule` ([`RootRule`]).
    fn new_detached_under(
        schema: &Schema,
        rule: RootRule,
        key: [u8; 32],
        store_secret: StoreSecret,
    ) -> Result<(Self, u64), DocError> {
        let limits = Self::new_doc_limits();
        let mut d = Self::new_keyed_under(schema, rule, key, store_secret, limits, stored_mode())?;
        let writer = WriterConfig::decode(&d.writer_config()).expect("its own encoding");
        let (records, base) = d.cut_records_in_memory()?;
        d.records = Backing::Memory(Records(Arc::new(
            records.iter().map(|r| Arc::from(r.as_slice())).collect(),
        )));
        d.first_cut = records.len();
        d.writer = Some(writer);
        d.base = base;
        Ok((d, base))
    }

    /// Cut a doc whose records are in memory ([`NativeDoc::new_detached`]'s, or
    /// [`NativeDoc::load_detached`]'s) again, after the changes it took: its records become the
    /// cut alone (record 0 its header, then the checkpoint of its text), as a new stored doc's
    /// first generation is. Returns the position the cut stands for. A doc a store holds is cut
    /// by the store's own path ([`NativeDoc::cut`]): refused here, nothing changed.
    pub(crate) fn recut_detached(&mut self) -> Result<u64, DocError> {
        self.usable()?;
        if matches!(self.records, Backing::Stored(_)) {
            return Err(DocError::Malformed(
                "a stored native doc is cut through its store".into(),
            ));
        }
        let (records, base) = self.cut_records_in_memory()?;
        self.records = Backing::Memory(Records(Arc::new(
            records.iter().map(|r| Arc::from(r.as_slice())).collect(),
        )));
        self.first_cut = records.len();
        self.base = base;
        Ok(base)
    }

    /// A doc no store holds, from its records in memory (`records`, record 0 its header, as
    /// [`NativeDoc::first_records`] gives them or as a store held them): the engine's own record
    /// load of them under `writer` (the encoded writer's config they were written under), with
    /// these keys. `base` is the position their cut stands for and `cut` how many of them, from
    /// the first, are the cut. Nothing is read from or written to a store; an S record the load
    /// lifts is kept with the records, as a stored doc's open writes it.
    pub(crate) fn load_detached(
        schema: &Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
        records: &[Vec<u8>],
        writer: &[u8],
        base: u64,
        cut: usize,
    ) -> Result<Self, DocError> {
        Self::load_detached_under(
            schema,
            RootRule::TextOnly,
            key,
            store_secret,
            records,
            writer,
            base,
            cut,
        )
    }

    /// [`NativeDoc::load_detached`] under the root rule `rule` ([`RootRule`]).
    #[allow(clippy::too_many_arguments)]
    fn load_detached_under(
        schema: &Schema,
        rule: RootRule,
        key: [u8; 32],
        store_secret: StoreSecret,
        records: &[Vec<u8>],
        writer: &[u8],
        base: u64,
        cut: usize,
    ) -> Result<Self, DocError> {
        let writer = WriterConfig::decode(writer)
            .ok_or_else(|| DocError::Load("the writer config is unreadable".into()))?;
        let records = Backing::Memory(Records(Arc::new(
            records.iter().map(|r| Arc::from(r.as_slice())).collect(),
        )));
        let single = stored_mode();
        let (doc, report, store_nonce) = {
            let source = Pinned {
                records: &records,
                snap: None,
            };
            let store_nonce = header_nonce(&source)
                .ok_or_else(|| DocError::Load("the records' record 0 is unreadable".into()))?;
            let (doc, report) = load(
                schema,
                rule,
                config(key, &store_secret, store_nonce, single),
                Some(&writer),
                WRITEBACK_SAMPLE_SOAK,
                &source,
            )?;
            (doc, report, store_nonce)
        };
        if report.upgraded {
            return Err(DocError::Load(
                "the engine upgraded the records: a new generation is a cut's step".into(),
            ));
        }
        let mut d = NativeDoc {
            doc,
            records,
            writer: Some(writer),
            writeback_sample: WRITEBACK_SAMPLE_SOAK,
            base,
            s_by_sync_layer: false,
            hunks: true,
            cadence: crate::session::CutCadence::BETA,
            first_cut: cut,
            key,
            store_secret,
            store_nonce,
            schema: *schema,
            rule,
            poisoned: false,
            single,
            switch: None,
            #[cfg(any(test, feature = "conformance"))]
            test: TestHooks::default(),
        };
        if let Some(lifted) = report.stable_record {
            d.keep_stable_record(lifted.as_bytes());
        }
        Ok(d)
    }

    /// Every record a doc made by [`NativeDoc::new_detached`] holds, in order (its cut, then each
    /// change it took since): what the host writes as its first generation. Empty for a doc a
    /// store holds.
    pub(crate) fn first_records(&self) -> Vec<Vec<u8>> {
        match &self.records {
            Backing::Memory(r) => r.0.iter().map(|r| r.to_vec()).collect(),
            Backing::Stored(_) => Vec::new(),
        }
    }

    /// How many of [`NativeDoc::first_records`], from the first, are the doc's cut: the
    /// generation's cut figures when the host writes them.
    pub(crate) fn first_cut(&self) -> usize {
        self.first_cut
    }

    /// The host wrote this doc's records ([`NativeDoc::first_records`]) as doc `id`'s generation
    /// `gen` in `store`: the doc reads them from there from now on, its pending tail empty, under
    /// the hold every live instance takes.
    pub(crate) fn bind_store(
        &mut self,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        gen: crate::store::NativeGen,
    ) {
        let hold = store.hold_native(id);
        let gens = self.gens_key();
        self.records = Backing::Stored(StoredRecords::held(store, id, gen, hold, gens));
    }

    /// The engine's refusal of a native doc whose keys the host doesn't have (`MPCE-E566`
    /// `store_secret_missing`): nothing is read or written.
    pub(crate) fn keys_missing(schema: &Schema) -> DocError {
        err(schema, None, Refusal::StoreSecretMissing)
    }

    /// Check, then apply, a client's update (`untrusted-wire`'s client path, the conformance
    /// suite's hook): refused, a native doc keeps one replica ([`DocError::NativeOneReplica`],
    /// `MPC-E166`). With feature `native-replicas`: [`NativeDoc::peer_apply_client`].
    #[cfg(any(feature = "untrusted-wire", feature = "conformance"))]
    pub(crate) fn apply_client(
        &mut self,
        update: &[u8],
        allowed: ClientId,
    ) -> Result<UpdateInfo, DocError> {
        {
            let _ = (update, allowed);
            Err(DocError::NativeOneReplica)
        }
    }

    /// This doc's schema, root rule and keys, for a new doc under them ([`NativeKeyed`]: the
    /// engine switch's docs made in memory).
    pub(crate) fn keyed(&self) -> NativeKeyed {
        NativeKeyed {
            schema: self.schema,
            rule: self.rule,
            key: self.key,
            store_secret: self.store_secret.clone(),
        }
    }

    /// What a copy of this doc needs ([`NativeCopier`]), taken under the session's lock so the
    /// copy itself is loaded off it: its records as they stand (a stored doc's through one
    /// snapshot of its store, one read transaction, with its overlay and pending tail; a doc no
    /// store holds, its in-memory records, shared), its keys and its writer config. O(the
    /// records' bytes) for a stored doc. Nothing is written.
    pub(crate) fn copier(&self) -> Result<NativeCopier, DocError> {
        self.usable()?;
        let twin = if planted(AdapterPlant::CopyAsTwin) {
            // the plant: the copy is the live doc's twin, sharing its memory
            Some(
                self.doc
                    .fork(None, StoreNonce::from_bytes(new_store_nonce()))
                    .map_err(|r| self.err(None, r))?,
            )
        } else {
            None
        };
        let records = match &self.records {
            Backing::Memory(r) => r.clone(),
            Backing::Stored(s) => {
                let snap = snapshot_of(&s.store, s)?;
                let pinned = Pinned {
                    records: &self.records,
                    snap: Some(&snap),
                };
                let n = pinned.len();
                let mut all = Vec::with_capacity(usize::try_from(n).unwrap_or(0));
                for i in 0..n {
                    let r = pinned.read_cow(RecordIndex(i)).ok_or_else(|| {
                        DocError::Load(format!("the copy: record {i} of {n} unreadable"))
                    })?;
                    all.push(Arc::from(&r[..]));
                }
                Records(Arc::new(all))
            }
        };
        Ok(NativeCopier {
            schema: self.schema,
            rule: self.rule,
            key: self.key,
            store_secret: self.store_secret.clone(),
            store_nonce: self.store_nonce,
            writer: self.writer.clone(),
            writeback_sample: self.writeback_sample,
            records,
            twin,
        })
    }

    /// [`NativeDoc::new_stored`] under the root rule `rule` ([`RootRule`]), with these codec
    /// limits for its records (`None`: the engine's defaults, [`config`]'s). Test builds only
    /// take others: a row's smaller document budget, and the structured rule.
    fn new_stored_under(
        schema: &Schema,
        rule: RootRule,
        key: [u8; 32],
        store_secret: StoreSecret,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        limits: Option<kessel_crdt::codec::Limits>,
    ) -> Result<Self, DocError> {
        let mut d = Self::new_keyed_under(schema, rule, key, store_secret, limits, stored_mode())?;
        let writer = WriterConfig::decode(&d.writer_config()).expect("its own encoding");
        let (records, base, switch) = if planted(AdapterPlant::NewStoreUncut) {
            // the plant: the store begins with the header alone, as a store written before cuts
            (vec![d.header()], 0, None)
        } else {
            d.cut_records()?
        };
        let hold = store.hold_native(id);
        let gens = super::native_gens_key(&key);
        let refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
        let gen = store
            .put_native_store(&gens, id, &refs, &writer.encode(), base)
            .map_err(|e| DocError::Load(e.to_string()))?;
        d.records = Backing::Stored(StoredRecords::held(store, id, gen, hold, gens));
        d.writer = Some(writer);
        d.base = base;
        // its first generation is written (a new doc: no earlier generation to leave torn): the
        // first cut's switch is released, and the doc takes edits
        d.release_cut_switch(switch)?;
        Ok(d)
    }

    /// Doc `id` loaded from `store`: the engine's own record load of its current generation
    /// (`Engine::load`; no relay, no replay), under the writer's config the store keeps with
    /// the generation and the nonce its record 0 holds. S is what the records' last S record
    /// set (the engine restores it); this adapter sets no S on a load. A load the engine
    /// refuses is the engine's error, typed, and nothing is written: the store keeps every
    /// byte. A load that reports the records upgraded is refused: re-writing them as a new
    /// generation is a cut's step, which waits. The load runs the write-back sample at
    /// [`WRITEBACK_SAMPLE_SOAK`] ([`NativeDoc::from_store_sampled`] for the host's own rate).
    pub(crate) fn from_store(
        schema: &Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
    ) -> Result<Self, DocError> {
        Self::from_store_sampled(schema, key, store_secret, store, id, WRITEBACK_SAMPLE_SOAK)
    }

    /// As [`NativeDoc::from_store`], with the write-back sample's rate `sample` (one streaming
    /// text load of a store in `sample` also runs the engine's old write-back check; `0` off):
    /// this load's and every later load of the doc's (its reopen after an apply error).
    pub(crate) fn from_store_sampled(
        schema: &Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        sample: u32,
    ) -> Result<Self, DocError> {
        Self::from_store_under(
            schema,
            RootRule::TextOnly,
            key,
            store_secret,
            store,
            id,
            sample,
        )
    }

    /// [`NativeDoc::from_store_sampled`] under the root rule `rule` ([`RootRule`]).
    fn from_store_under(
        schema: &Schema,
        rule: RootRule,
        key: [u8; 32],
        store_secret: StoreSecret,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        sample: u32,
    ) -> Result<Self, DocError> {
        let single = stored_mode();
        // the hold first: a purge or a cut that commits after it counts this instance
        let hold = store.hold_native(id);
        let gens = super::native_gens_key(&key);
        // the generation row and every record the load reads: one read transaction
        let snap = store
            .native_snapshot(&gens, id)
            .map_err(|e| DocError::Load(e.to_string()))?
            .ok_or_else(|| DocError::Load("the doc holds no engine records".into()))?;
        let gen = snap.gen().clone();
        let read_gen = gen.clone();
        let writer = WriterConfig::decode(&gen.writer)
            .ok_or_else(|| DocError::Load("the stored writer config is unreadable".into()))?;
        let base = gen.base;
        let records = Backing::Stored(StoredRecords::held(store.clone(), id, gen, hold, gens));
        let (doc, report, store_nonce) = {
            let source = Pinned {
                records: &records,
                snap: Some(&snap),
            };
            let store_nonce = header_nonce(&source).ok_or_else(|| {
                DocError::Load("the engine store's record 0 is unreadable".into())
            })?;
            let (doc, report) = load(
                schema,
                rule,
                config(key, &store_secret, store_nonce, single),
                Some(&writer),
                sample,
                &source,
            )?;
            (doc, report, store_nonce)
        };
        drop(snap);
        if report.upgraded {
            return Err(DocError::Load(
                "the engine upgraded the stored records: a new generation is a cut's step".into(),
            ));
        }
        let mut d = NativeDoc {
            doc,
            records,
            writer: Some(writer),
            writeback_sample: sample,
            base,
            s_by_sync_layer: false,
            hunks: true,
            cadence: crate::session::CutCadence::BETA,
            first_cut: 0,
            key,
            store_secret,
            store_nonce,
            schema: *schema,
            rule,
            poisoned: false,
            single,
            switch: None,
            #[cfg(any(test, feature = "conformance"))]
            test: TestHooks::default(),
        };
        // the single-writer mode: S lifted to the head by the load (the store's latest S record
        // was behind it) is written before the doc is handed out, before any other record
        if let Some(lifted) = report.stable_record {
            d.write_lift(lifted.as_bytes(), &read_gen)?;
        }
        #[cfg(test)]
        if planted(AdapterPlant::LimitOnMeteredWalk)
            && d.doc.meter().work_units > PLANTED_LOAD_UNITS.with(std::cell::Cell::get)
        {
            // the plant: a host limit on the load's metered walk
            return Err(DocError::Load(
                "planted: the load's metered walk passed a kit limit".into(),
            ));
        }
        #[cfg(test)]
        RECORD_LOADS.with(|n| n.set(n.get() + 1));
        Ok(d)
    }

    /// Whether this doc runs in the engine's single-writer mode: one a store holds or a session
    /// opens; never one built in memory by a relay.
    pub(crate) fn single_writer(&self) -> bool {
        self.doc.is_single_replica()
    }

    /// The open's S record (the single-writer mode's lift; module docs): the S record the load
    /// took when the store's latest S record was behind its head, kept as the doc's next record
    /// and written in its own transaction while the store's generation is still `read`, the one
    /// the load read ([`crate::store::DocStore::commit_native_lift`]). On a refusal the open
    /// fails with nothing written; a lost write (an abrupt stop, grouped) is lifted again by the
    /// next load, to the same head.
    fn write_lift(
        &mut self,
        record: &[u8],
        read: &crate::store::NativeGen,
    ) -> Result<(), DocError> {
        #[cfg(test)]
        LIFTS.with(|n| n.set(n.get() + 1));
        if planted(AdapterPlant::OpenStableNotWritten) {
            return Ok(());
        }
        #[cfg(test)]
        {
            let hook = BEFORE_LIFT_WRITE.with(|h| h.borrow_mut().take());
            if hook.is_some_and(|f| f()) {
                return Err(DocError::Load(
                    "test kill point: S lifted, its record not yet written".into(),
                ));
            }
        }
        self.keep_stable_record(record);
        let Backing::Stored(s) = &self.records else {
            return Ok(());
        };
        let expected = (!planted(AdapterPlant::LiftIgnoresMovedGen)).then_some(read);
        let held = s.tail.len();
        let gen = match s.tail.last() {
            Some(r) if held == 1 => s
                .store
                .commit_native_lift(&s.gens, s.id, expected, &r[..])
                .map_err(|e| DocError::Load(e.to_string()))?,
            // the S record dropped (a plant): nothing to write
            _ => return Ok(()),
        };
        self.committed(gen)
    }

    /// The engine's load of this doc's records with its report, a stored doc's through one
    /// snapshot of its store ([`Pinned`]).
    fn load_records_reported(&self) -> Result<(NDoc, kessel_crdt::erase::LoadReport), DocError> {
        let snap = match &self.records {
            Backing::Stored(s) => Some(snapshot_of(&s.store, s)?),
            Backing::Memory(_) => None,
        };
        let source = Pinned {
            records: &self.records,
            snap: snap.as_ref(),
        };
        load(
            &self.schema,
            self.rule,
            config(self.key, &self.store_secret, self.store_nonce, self.single),
            self.writer.as_ref(),
            self.writeback_sample,
            &source,
        )
    }

    /// The records the engine returned that the kit's store doesn't hold yet, in order: what
    /// the host's commit writes in the transaction of its changes' log rows
    /// ([`crate::store::DocStore::commit_native_changes`]). Empty for a doc no store holds.
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn pending_records(&self) -> Vec<Vec<u8>> {
        match &self.records {
            Backing::Stored(s) => s.tail.iter().map(|r| r.to_vec()).collect(),
            Backing::Memory(_) => Vec::new(),
        }
    }

    /// For each pending record ([`NativeDoc::pending_records`], in the same order), the apply
    /// position of the change it records, from the engine's own `Change::at`: what the host's
    /// log row for that change keeps ([`crate::store::NativeRef`]); `None` for an S record,
    /// which has no log row. A stored position is resolved only by the engine
    /// ([`NativeDoc::change_ids_at`]), never as a record index.
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn pending_positions(&self) -> Vec<Option<u64>> {
        match &self.records {
            Backing::Stored(s) => s
                .tail_at
                .iter()
                .map(|at| {
                    at.map(|at| {
                        if planted(AdapterPlant::NativeRefOffByOne) {
                            at.saturating_sub(1)
                        } else {
                            at
                        }
                    })
                })
                .collect(),
            Backing::Memory(_) => Vec::new(),
        }
    }

    /// The change at stored apply position `at` (a native log row's [`crate::store::NativeRef`]),
    /// by the engine's lookup (`History::change_at`, reading the records after the kept
    /// history's base): its identities as `(client, first seq, seqs)`, one per author's change
    /// in a merged update. A position at or below what is kept is refused, as is one past the
    /// last change applied. Never resolved by a record index.
    // called by the rows today; the session's history readers (with the sync daemon) call it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn change_ids_at(&self, at: u64) -> Result<Vec<(ClientId, u64, u64)>, DocError> {
        use kessel_crdt::api::History as _;
        self.usable()?;
        let shape = self
            .doc
            .change_at(at, &self.records)
            .map_err(|r| self.err(None, r))?;
        Ok(shape
            .ids
            .iter()
            .map(|c| (c.agent.get(), c.run.start.seq.get(), c.run.len))
            .collect())
    }

    /// The generation this instance last saw its store hold (what its pending records are
    /// made on, and what the host's commit of them names as expected); `None` for a doc no
    /// store holds.
    pub(crate) fn stored_gen(&self) -> Option<crate::store::NativeGen> {
        match &self.records {
            Backing::Stored(s) => Some(s.gen.clone()),
            Backing::Memory(_) => None,
        }
    }

    /// The host's commit wrote the pending records: `gen` is the generation the store now holds
    /// (its count past the old one by the records written, which leave the tail). Every commit
    /// writes every pending record, in the same generation: a `gen` of another generation, or
    /// whose count isn't the old one's plus the pending records, says the store and this
    /// instance are out of step, and is refused with nothing changed (the host reloads the
    /// doc from its store). The plant `committed-count-unchecked` skips the check.
    ///
    /// A commit that wrote a staged purge (its record, rewrites and markers: one transaction
    /// begun as a barrier, durable at its commit) releases the purge's store switch, held since
    /// the purge (module docs: store switches); the doc then takes edits again. A refused release
    /// is the engine's error, typed (the host reloads the doc from its store).
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn committed(&mut self, gen: crate::store::NativeGen) -> Result<(), DocError> {
        let mut purge_written = false;
        if let Backing::Stored(s) = &mut self.records {
            let pending = s.tail.len() as u64;
            let in_step = gen.gen == s.gen.gen && gen.count == s.gen.count + pending;
            if !in_step && !crate::beta_plant::planted("committed-count-unchecked") {
                return Err(DocError::Malformed(format!(
                    "the store holds {} engine records of generation {} after a commit of {} \
                     pending on {} of generation {}: out of step with this instance",
                    gen.count, gen.gen, pending, s.gen.count, s.gen.gen
                )));
            }
            let written =
                usize::try_from(gen.count.saturating_sub(s.gen.count)).unwrap_or(usize::MAX);
            s.tail.drain(..written.min(s.tail.len()));
            s.tail_at.drain(..written.min(s.tail_at.len()));
            match s.split {
                // the purge's commit wrote its record, its rewrites and its markers
                Some(split) if written > split => {
                    s.overlay.clear();
                    s.overlay_delta = 0;
                    s.split = None;
                    purge_written = true;
                }
                Some(split) => s.split = Some(split - written),
                None => {}
            }
            s.gen = gen;
        }
        // the purge's new generation is durable: its switch is released
        if purge_written {
            if let Some(switch) = self.switch.take() {
                self.release_switch(switch, SwitchOf::Purge)?;
            }
        }
        Ok(())
    }

    /// A staged purge's store switch (its own, or a relayed purge's rewrite): a doc whose
    /// records are in memory has them replaced already, so it is released at once; a stored
    /// doc's is held until the host's commit of the purge ([`NativeDoc::committed`]). The plant
    /// `purge-switch-released-at-stage` releases a stored doc's here, before its commit.
    fn hold_purge_switch(&mut self, switch: SwitchPending) -> Result<(), DocError> {
        let at_once = matches!(self.records, Backing::Memory(_))
            || planted(AdapterPlant::PurgeSwitchReleasedAtStage);
        if at_once {
            return self.release_switch(switch, SwitchOf::Purge);
        }
        // the engine refuses a second purge while one's switch is out (MPCE-E584)
        debug_assert!(self.switch.is_none(), "a second purge switch held");
        self.switch = Some(switch);
        Ok(())
    }

    /// Release a store switch the engine opened (`Engine::generation_switched`; module docs:
    /// store switches), once the new generation it opened is durable: the doc takes
    /// head-changing calls again. A refusal (`MPCE-E585`: a token that isn't this doc's open
    /// window, a kit bug) is the engine's error, typed, and leaves the window open. The plants
    /// `purge-switch-never-released` and `cut-switch-never-released` drop the token unreleased.
    fn release_switch(&mut self, switch: SwitchPending, of: SwitchOf) -> Result<(), DocError> {
        let never = match of {
            SwitchOf::Purge => AdapterPlant::PurgeSwitchNeverReleased,
            SwitchOf::Cut => AdapterPlant::CutSwitchNeverReleased,
        };
        if planted(never) {
            // the plant: the token dropped unreleased (the engine refuses every head change)
            drop(switch);
            return Ok(());
        }
        self.doc
            .generation_switched(switch)
            .map_err(|r| self.err(None, r))?;
        #[cfg(test)]
        match of {
            SwitchOf::Purge => crate::store::PURGE_TRACE
                .with(|t| t.borrow_mut().push(crate::store::PurgeWritten::Switched)),
            SwitchOf::Cut => crate::store::CUT_TRACE
                .with(|t| t.borrow_mut().push(crate::store::CutWritten::Switched)),
        }
        Ok(())
    }

    /// Purge the live text `spans` (each a root and a byte range of its text) as `by`: the
    /// engine's purge (`Engine::purge`), one change and one record that delete what is live of
    /// the spans and erase their content everywhere the engine keeps it. Its records go where
    /// the next calls read them in the same tick: the purge's record to the pending tail with
    /// its apply position; every earlier record the engine rewrote, a stored one to the overlay
    /// and one still pending in the tail; then the marker(s) after the purge's record. The host
    /// writes them all with its rows in one transaction
    /// ([`crate::store::DocStore::commit_native_purge`], with [`NativeDoc::pending_records`],
    /// [`NativeDoc::pending_positions`] and [`NativeDoc::pending_purge`]); a doc no store holds
    /// replaces its in-memory records at once. A refusal is the engine's, typed, and changes
    /// nothing. Until the host's commit of a stored doc's purge is reported
    /// ([`NativeDoc::committed`]), the engine refuses the doc's head-changing calls (edits, a
    /// second purge, a cut's adoption) with `MPCE-E584`, nothing taken (module docs: store
    /// switches); a doc no store holds takes them at once.
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn purge(
        &mut self,
        by: ClientId,
        spans: &[(&str, std::ops::Range<usize>)],
    ) -> Result<(), DocError> {
        self.usable()?;
        let agent = Self::agent(by)?;
        let mut ps = Vec::with_capacity(spans.len());
        for (root, range) in spans {
            let runs = self
                .doc
                .span_ids(root, range.clone())
                .map_err(|r| self.err(Some(by), r))?;
            ps.push(kessel_crdt::erase::PurgeSpan::new(*root, runs));
        }
        self.purge_spans(by, agent, &ps)
    }

    /// The engine's purge of `spans` as `by` (`agent`), its records staged for the host's
    /// commit ([`NativeDoc::purge`], and the purge of every deleted element).
    fn purge_spans(
        &mut self,
        by: ClientId,
        agent: AgentId,
        spans: &[kessel_crdt::erase::PurgeSpan],
    ) -> Result<(), DocError> {
        #[cfg(test)]
        let hidden = PURGE_READS_HIDDEN
            .with(std::cell::Cell::get)
            .then(|| HideEarlier {
                records: &self.records,
                keep_from: self.records.len().saturating_sub(2),
            });
        #[cfg(test)]
        let source: &dyn RecordSource = match &hidden {
            Some(h) => h,
            None => &self.records,
        };
        #[cfg(not(test))]
        let source: &dyn RecordSource = &self.records;
        let purged = self
            .doc
            .purge(agent, spans, source)
            .map_err(|r| self.err(Some(by), r))?;
        self.took_record(&purged.change);
        // the plant: the S record kept before the rewrites and markers
        let s_first = planted(AdapterPlant::PurgeSBeforeMarker);
        if s_first {
            self.took_stable(&purged.change);
        }
        self.records.stage_purge(&purged.rewrite);
        // the S record after the purge's rewrites and markers (the engine's order)
        if !s_first {
            self.took_stable(&purged.change);
        }
        // the purge's store switch: held until the host's commit of it (a doc no store holds:
        // released at once)
        self.hold_purge_switch(purged.switch)
    }

    /// Erase every deleted element of the doc's text roots (a session's purge: the doc's
    /// history goes, its live text stays), as `by`: the engine's purge of the element runs each
    /// change since the kept history's base deleted (`History::changes_since`, in pages; a
    /// hunk whose deleted text a purge already erased is left out), one change and one record, staged as [`NativeDoc::purge`] stages its records. `Ok(false)` when
    /// nothing is deleted (no purge, nothing staged). A text root's elements a cut folded below
    /// the base aren't listed by any change: the host checks the doc holds no deleted bytes
    /// after ([`NativeDoc::doc_bytes`] against its live text).
    pub(crate) fn erase_deleted(&mut self, by: ClientId) -> Result<bool, DocError> {
        use kessel_crdt::api::History as _;
        use kessel_crdt::erase::PurgeSpan;
        use kessel_crdt::{ApplyPos, IdRun};
        const PAGE: usize = 1_024;
        self.usable()?;
        let agent = Self::agent(by)?;
        let mut since = ApplyPos::ZERO;
        for _ in 0..self.base {
            since = since.checked_next().ok_or_else(|| {
                DocError::Malformed("a native doc's base past its positions".into())
            })?;
        }
        let mut runs: BTreeMap<String, Vec<IdRun>> = BTreeMap::new();
        loop {
            let page = self
                .doc
                .changes_since(since, PAGE, &self.records)
                .map_err(|r| self.err(None, r))?;
            for shape in &page {
                // the text hunks in order, each with what it deleted as history holds it
                // (`None`: a purge already erased it, so there is nothing left to erase)
                let mut k = 0;
                for a in &shape.applied {
                    if let NApplied::Text { root, hunks } = a {
                        for h in hunks {
                            let erased = matches!(shape.deleted_text.get(k), Some(None));
                            k += 1;
                            if !erased {
                                runs.entry(root.clone())
                                    .or_default()
                                    .extend(h.deleted.iter().map(|d| d.run));
                            }
                        }
                    }
                }
            }
            match page.last() {
                Some(last) if page.len() == PAGE => since = last.at,
                _ => break,
            }
        }
        if planted(AdapterPlant::PurgeLeavesDeleted) {
            runs.clear();
        }
        let spans: Vec<PurgeSpan> = runs
            .into_iter()
            .filter(|(_, r)| !r.is_empty())
            .map(|(root, r)| PurgeSpan::new(root, r))
            .collect();
        if spans.is_empty() {
            return Ok(false);
        }
        self.purge_spans(by, agent, &spans)?;
        Ok(true)
    }

    /// Whether a live instance other than this one holds this doc open in its store (its cut or
    /// purge may be running there); `false` for a doc no store holds.
    pub(crate) fn open_elsewhere(&self) -> bool {
        match &self.records {
            Backing::Stored(s) => s.store.native_open_elsewhere(s.id, &s.hold),
            Backing::Memory(_) => false,
        }
    }

    /// A pending purge's part of the host's commit ([`NativeDoc::purge`]), beside the pending
    /// records: `None` when no purge is pending (and for a doc no store holds).
    pub(crate) fn pending_purge(&self) -> Option<PendingPurge<'_>> {
        match &self.records {
            Backing::Stored(s) => s.split.map(|split| PendingPurge {
                rewrites: s.overlay.iter().map(|(i, r)| (*i, &r[..])).collect(),
                split,
                hold: &s.hold,
                from: &s.gen,
            }),
            Backing::Memory(_) => None,
        }
    }

    /// Whether this doc's edits ask the engine for their hunks (on by default). The sync
    /// daemon's parity rows run with them off.
    // called by the replica side's rows today; the session's native wiring (with the sync
    // daemon) calls it
    #[allow(dead_code)]
    pub(crate) fn set_hunks(&mut self, on: bool) {
        self.hunks = on;
    }

    /// Keep the S record `set_stable` returned, as the next record: the host writes it next,
    /// before any later record (the engine refuses `MPCE-E580` at its next check otherwise).
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn keep_stable_record(&mut self, record: &[u8]) {
        if planted(AdapterPlant::DropsSRecord) {
            return;
        }
        self.records.push(record, None);
    }

    /// The doc's record 0, its engine store's header record: what the kit's store writes first
    /// ([`crate::store::DocStore::put_native_store`]).
    pub(crate) fn header(&self) -> Vec<u8> {
        self.records
            .read(RecordIndex(0))
            .expect("a native doc's record 0 is its header")
    }

    /// The key this doc's generation row is sealed with in its store (derived from its digest
    /// key, `super::native_gens_key`): what a host's commit of its records passes the store.
    pub(crate) fn gens_key(&self) -> crate::store::GensKey {
        super::native_gens_key(&self.key)
    }

    /// The engine config this doc's records are written under, encoded for the store: its
    /// writer's when it has one, else the defaults [`config`] makes.
    pub(crate) fn writer_config(&self) -> Vec<u8> {
        match &self.writer {
            Some(w) => w.encode(),
            None => WriterConfig::of(&config(
                self.key,
                &self.store_secret,
                self.store_nonce,
                self.single,
            ))
            .encode(),
        }
    }

    /// Test builds only: the live replica's memory takes a change its records never get: root
    /// `root`'s whole text deleted and inserted again by `by` (the same text, other authors),
    /// made against a throwaway copy of the records and its record dropped. The doc's memory
    /// and its store then disagree on blame (blame's sampled check must see it), and its next
    /// commit is refused (the engine's stale-store check): the row ends with the doc.
    #[cfg(test)]
    pub(crate) fn rewrite_unrecorded_for_tests(
        &mut self,
        root: &str,
        by: ClientId,
    ) -> Result<(), DocError> {
        let text = self.whole_text(root)?;
        let scratch = self.copier()?.records;
        let edit = NEdit::Text {
            root: root.to_owned(),
            hunks: vec![NHunk {
                start: 0,
                end: text.len(),
                insert: text,
            }],
        };
        self.doc
            .edit_as(Self::agent(by)?, &[edit], &EditOptions::default(), &scratch)
            .map_err(|r| self.err(Some(by), r))?;
        Ok(())
    }

    /// Test builds only: every record the doc's in-memory store holds, in order.
    #[cfg(test)]
    pub(crate) fn records_for_tests(&self) -> Vec<Vec<u8>> {
        (0..self.records.len())
            .map(|i| self.records.read(RecordIndex(i)).expect("a record"))
            .collect()
    }

    /// Test builds only: record `at` as `via` lends it to the engine (its lent read), beside its
    /// copied read; `None` past the end. A stored doc's [`LentVia::Pinned`] reads through a
    /// snapshot of the store, as a load or a cut does.
    #[cfg(test)]
    pub(crate) fn lent_for_tests(&self, via: LentVia, at: u64) -> Option<Lent> {
        let at = RecordIndex(at);
        // the address of the record's bytes where the doc holds them in memory
        let held = || -> Option<*const u8> {
            match &self.records {
                Backing::Memory(r) => r.0.get(usize::try_from(at.0).ok()?).map(|b| b.as_ptr()),
                Backing::Stored(s) if at.0 < s.gen.count => {
                    s.overlay.get(&at.0).map(|b| b.as_ptr())
                }
                Backing::Stored(s) => s
                    .tail
                    .get(usize::try_from(at.0 - s.gen.count).ok()?)
                    .map(|b| b.as_ptr()),
            }
        };
        let probe = |src: &dyn RecordSource, inner: Option<bool>| {
            let read = src.read(at)?;
            let cow = src.read_cow(at)?;
            let lent = matches!(cow, Cow::Borrowed(_));
            Some(Lent {
                lent,
                in_place: lent && held() == Some(cow.as_ptr()),
                bytes: cow.into_owned(),
                read,
                inner,
                held: held().is_some(),
            })
        };
        let lends =
            |src: &dyn RecordSource| src.read_cow(at).map(|c| matches!(c, Cow::Borrowed(_)));
        match via {
            LentVia::Records => match &self.records {
                Backing::Memory(r) => probe(r, None),
                Backing::Stored(_) => panic!("a stored doc's records are the store's"),
            },
            LentVia::StoredRecords => match &self.records {
                Backing::Stored(s) => probe(s, None),
                Backing::Memory(_) => panic!("a doc no store holds has no stored records"),
            },
            LentVia::Backing => {
                let inner = match &self.records {
                    Backing::Memory(r) => lends(r),
                    Backing::Stored(s) => lends(s),
                };
                probe(&self.records, inner)
            }
            LentVia::Pinned => match &self.records {
                Backing::Stored(s) => {
                    let snap = snapshot_of(&s.store, s).expect("control: the store's snapshot");
                    let pinned = Pinned {
                        records: &self.records,
                        snap: Some(&snap),
                    };
                    probe(&pinned, None)
                }
                Backing::Memory(_) => {
                    let pinned = Pinned {
                        records: &self.records,
                        snap: None,
                    };
                    probe(&pinned, lends(&self.records))
                }
            },
        }
    }

    /// Test builds only: the doc's S.
    #[cfg(test)]
    pub(crate) fn stable_for_tests(&self) -> kessel_crdt::codec::id::Version {
        self.doc.stable()
    }

    /// Test builds only: the doc's head.
    #[cfg(test)]
    pub(crate) fn head_for_tests(&self) -> kessel_crdt::codec::id::Version {
        self.doc.version()
    }

    /// Test builds only: [`NativeDoc::new_stored`] under the structured root rule
    /// ([`RootRule::Structured`]: the schema's list and map roots given to the engine as its own
    /// kinds, the text-only check not asked), its records written under `limits` (`None`: the
    /// engine's defaults). The rows of list and map roots on a native store reach the engine
    /// through it; every doc a host opens stays text-only (`MPC-E162`).
    #[cfg(test)]
    pub(crate) fn new_stored_structured_for_tests(
        schema: &Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
        limits: Option<kessel_crdt::codec::Limits>,
    ) -> Result<Self, DocError> {
        Self::new_stored_under(
            schema,
            RootRule::Structured,
            key,
            store_secret,
            store,
            id,
            limits,
        )
    }

    /// Test builds only: [`NativeDoc::from_store`] under the structured root rule, as
    /// [`NativeDoc::new_stored_structured_for_tests`] made the doc.
    #[cfg(test)]
    pub(crate) fn from_store_structured_for_tests(
        schema: &Schema,
        key: [u8; 32],
        store_secret: StoreSecret,
        store: Arc<crate::store::DocStore>,
        id: crate::store::DocId,
    ) -> Result<Self, DocError> {
        Self::from_store_under(
            schema,
            RootRule::Structured,
            key,
            store_secret,
            store,
            id,
            WRITEBACK_SAMPLE_SOAK,
        )
    }

    /// Test builds only: one change of `edits` by `client`, each edit given to the engine as it
    /// is, in the caller's order, straight on the engine's doc (none of the adapter's order,
    /// applied report or checks), its record and its S record kept as [`EngineDoc::edit_as`]
    /// keeps them. Returns the change's apply position and its identities as
    /// `(client, first seq, seqs)`, the form [`NativeDoc::change_ids_at`] gives.
    #[cfg(test)]
    pub(crate) fn edit_engine_for_tests(
        &mut self,
        client: ClientId,
        edits: &[Edit],
    ) -> Result<(u64, ChangeIds), DocError> {
        self.usable()?;
        let agent = Self::agent(client)?;
        let native = Self::engine_edits_for_tests(edits)?;
        let change = self
            .doc
            .edit_as(agent, &native, &EditOptions::default(), &self.records)
            .map_err(|r| self.err(Some(client), r))?;
        self.took(&change);
        let ids = change
            .ids
            .iter()
            .map(|c| (c.agent.get(), c.run.start.seq.get(), c.run.len))
            .collect();
        Ok((change.at.get(), ids))
    }

    /// Test builds only: `edits` as the engine's, in the caller's order.
    #[cfg(test)]
    fn engine_edits_for_tests(edits: &[Edit]) -> Result<Vec<NEdit>, DocError> {
        let mut native = Vec::with_capacity(edits.len());
        for e in edits {
            match e {
                Edit::Text { root, hunks } => native.push(NEdit::Text {
                    root: root.clone(),
                    hunks: hunks
                        .iter()
                        .map(|h| NHunk {
                            start: h.start,
                            end: h.end,
                            insert: h.insert.clone(),
                        })
                        .collect(),
                }),
                _ => native.extend(structured::edit_out(e)?),
            }
        }
        Ok(native)
    }

    /// Test builds only: [`NativeDoc::edit_engine_for_tests`]'s change, its list and map
    /// entries' effects as the engine reports them, in apply order (`(key, effect)`; the effect
    /// `"visible"`, `"hidden"`, `"none, own write"` or `"none"`).
    #[cfg(test)]
    pub(crate) fn engine_effects_for_tests(
        &mut self,
        client: ClientId,
        edits: &[Edit],
    ) -> Result<Vec<(String, &'static str)>, DocError> {
        self.usable()?;
        let agent = Self::agent(client)?;
        let native = Self::engine_edits_for_tests(edits)?;
        let change = self
            .doc
            .edit_as(agent, &native, &EditOptions::default(), &self.records)
            .map_err(|r| self.err(Some(client), r))?;
        self.took(&change);
        Ok(structured::effects_for_tests(&change))
    }

    /// Test builds only: [`NativeDoc::edit_engine_for_tests`]'s change, refused: a list or map
    /// op's refusal as the engine gave it, `(root, the op's index, code)`; `Ok(None)` when the
    /// change applied (it is kept), and any other refusal as the adapter's error.
    #[cfg(test)]
    pub(crate) fn edit_engine_refusal_for_tests(
        &mut self,
        client: ClientId,
        edits: &[Edit],
    ) -> Result<Option<(String, usize, &'static str)>, DocError> {
        self.usable()?;
        let agent = Self::agent(client)?;
        let native = Self::engine_edits_for_tests(edits)?;
        match self
            .doc
            .edit_as(agent, &native, &EditOptions::default(), &self.records)
        {
            Ok(change) => {
                self.took(&change);
                Ok(None)
            }
            Err(r) => match structured::op_refusal_parts(&r) {
                Some(parts) => Ok(Some(parts)),
                None => Err(self.err(Some(client), r)),
            },
        }
    }

    /// Test builds only: the kit's refusal for an engine refusal of op `index` on `root` with
    /// `code`, the change's list and map edits being `edits` (the adapter's mapping by code;
    /// `None`: not one it maps). Read against this doc's state.
    #[cfg(test)]
    pub(crate) fn op_refusal_for_tests(
        &self,
        root: &str,
        index: usize,
        code: &'static str,
        edits: &[Edit],
    ) -> Option<DocError> {
        let r = Refusal::op(root, index, kessel_crdt::refusal::Code(code));
        let edits: Vec<&Edit> = edits.iter().collect();
        structured::op_refusal(&self.doc, &r, &edits)
    }

    /// Test builds only: the next change's first list or map entry is made wrong before the
    /// adapter's check reads it.
    #[cfg(test)]
    pub(crate) fn wrong_next_entry_for_tests() {
        WRONG_NEXT_ENTRY.with(|w| w.set(true));
    }

    /// Test builds only: root `root`'s text at version `at`, read from the history
    /// (`History::text_at`: the store's checkpoint and the records after it).
    #[cfg(test)]
    pub(crate) fn text_at_for_tests(
        &self,
        root: &str,
        at: &kessel_crdt::codec::id::Version,
    ) -> Result<String, DocError> {
        use kessel_crdt::api::History as _;
        self.usable()?;
        self.doc
            .text_at(root, at, &self.records)
            .map_err(|r| self.err(None, r))
    }

    /// Test builds only: the engine's own load of `source` under this doc's keys and the given
    /// writer config, with the load's record count.
    #[cfg(test)]
    pub(crate) fn load_source_for_tests(
        &self,
        source: &dyn RecordSource,
        writer: &WriterConfig,
    ) -> Result<(String, u64), DocError> {
        let config = config(self.key, &self.store_secret, self.store_nonce, self.single)
            .with_limits(writer.limits)
            .with_compaction(writer.compaction);
        let (doc, report) = NDoc::load(native_schema(&self.schema, self.rule)?, config, source)
            .map_err(|f| err(&self.schema, None, f.refusal))?;
        let root = self.schema.roots[0].0;
        let text = doc.text(root).map_err(|r| err(&self.schema, None, r))?;
        Ok((text, report.records))
    }

    /// The version vector as sorted `(client, next seq)` pairs (conformance).
    #[cfg(feature = "conformance")]
    pub(crate) fn state_clocks(&self) -> Vec<(ClientId, u64)> {
        self.doc
            .version_vector()
            .as_slice()
            .iter()
            .map(|(a, s)| (a.get(), s.get()))
            .collect()
    }

    /// The same content as `other`: equal versions (the engine's rule: equal `Version` ⇒ equal
    /// content, layout-free).
    pub(crate) fn same_content(&self, other: &NativeDoc) -> bool {
        self.doc.version() == other.doc.version()
    }

    /// The same events as `other` (version vectors).
    pub(crate) fn same_state_vector(&self, other: &NativeDoc) -> bool {
        self.doc.version_vector() == other.doc.version_vector()
    }

    // The kit's checks beside the seam (`Engine`'s): the native engine has one edit path and
    // no pending state, so the canary, the text cache's check and the position index's
    // shadow check (all Yrs's) have nothing to check here; its own audit is off
    // until the kit reports it.

    pub(crate) fn unresolved(&self) -> bool {
        false
    }

    pub(crate) fn take_checks(&mut self) -> Vec<super::EngineCheck> {
        Vec::new()
    }

    pub(crate) fn on_fallback(&self) -> bool {
        false
    }

    pub(crate) fn set_check_every(&mut self, _every: u32) {}

    pub(crate) fn set_check_scale(&mut self, _units: u64) {}

    pub(crate) fn set_position_every(&mut self, _every: u32) {}

    /// Debug builds: the IDs `change` inserted are exactly those [`Made::firsts`] predict,
    /// edit by edit: every inserted run lies inside the union of the edit's predicted insert
    /// ranges `[first, first + scalars)`, and the runs' total length equals the ranges'
    /// (no predicted ID missing). Runs, not hunks: the engine's applied stream coalesces
    /// touching hunks, so one run may span two predicted ranges. The order is the engine's,
    /// fixed by its interface.
    fn check_runs(&self, change: &Change, edits: &[Edit], firsts: &[Vec<u64>]) {
        let mut inserted: Vec<u64> = vec![0; edits.len()];
        for a in &change.applied {
            let NApplied::Text { root, hunks } = a else {
                continue;
            };
            let Some((k, Edit::Text { hunks: kh, .. })) = edits
                .iter()
                .enumerate()
                .find(|(_, e)| e.root() == root.as_str())
            else {
                debug_assert!(false, "an applied root that wasn't edited: {root}");
                continue;
            };
            let ranges: Vec<(u64, u64)> = firsts[k]
                .iter()
                .zip(kh)
                .map(|(f, h)| (*f, *f + Units::Scalars.of(&h.insert)))
                .collect();
            for run in hunks.iter().flat_map(|h| &h.inserted) {
                let (s, n) = (run.run.start.seq.get(), run.run.len);
                let covered: u64 = ranges
                    .iter()
                    .map(|&(a, b)| b.min(s + n).saturating_sub(a.max(s)))
                    .sum();
                debug_assert_eq!(
                    covered, n,
                    "an inserted run {s}+{n} outside the predicted insert ranges {ranges:?}"
                );
                inserted[k] += n;
            }
        }
        for (k, e) in edits.iter().enumerate() {
            if let Edit::Text { hunks, .. } = e {
                let predicted: u64 = hunks.iter().map(|h| Units::Scalars.of(&h.insert)).sum();
                debug_assert_eq!(
                    inserted[k], predicted,
                    "edit {k}: {} inserted, {predicted} predicted",
                    inserted[k]
                );
            }
        }
    }

    /// Root `root`'s whole text: the engine's `ReadText::text`, O(the text) (it walks every leaf
    /// holding live text). Counted in test builds ([`WHOLE_TEXT_READS`]): an edit takes none
    /// (its hunks are checked, and its seqs placed, from bounded reads of their ranges).
    fn whole_text(&self, root: &str) -> Result<String, DocError> {
        #[cfg(test)]
        WHOLE_TEXT_READS.with(|c| c.set(c.get() + 1));
        self.doc.text(root).map_err(|r| self.err(None, r))
    }

    /// Each text hunk's first inserted seq for `edits` by `agent` from its next seq `clock`
    /// ([`IdOrder::Native`]): its deleted scalars are the **live** scalars of its range in the
    /// text before the change (each takes a seq), then its inserted ones. Read from the text
    /// of each hunk's range (`ReadText::text_slice`: O(the range), never the whole text), not
    /// `ReadText::span_ids`, whose runs also cover the tombstones inside a range.
    fn firsts(&self, clock: u64, edits: &[Edit]) -> Result<(Vec<Vec<u64>>, u64), DocError> {
        let mut next = clock;
        let mut out = Vec::with_capacity(edits.len());
        for e in edits {
            let Edit::Text { root, hunks } = e else {
                out.push(Vec::new());
                continue;
            };
            let whole = if planted(AdapterPlant::FirstsReadWholeText) {
                Some(self.whole_text(root)?)
            } else {
                None
            };
            let mut f = Vec::with_capacity(hunks.len());
            for h in hunks {
                let deleted = match &whole {
                    Some(text) => text
                        .get(h.start..h.end)
                        .ok_or_else(|| self.edit_refused(None, edits, Refusal::BadHunks))?
                        .to_owned(),
                    None => self
                        .doc
                        .text_slice(root, h.start..h.end)
                        .map_err(|r| self.edit_refused(None, edits, r))?,
                };
                next += Units::Scalars.of(&deleted);
                f.push(next);
                next += Units::Scalars.of(&h.insert);
            }
            out.push(f);
        }
        Ok((out, next))
    }

    /// The kit's hunk check ([`crate::text::diff::validate`]'s rules and errors) on root
    /// `root` without its whole text: [`EngineDoc::check_hunks`]'s body, and the backstop's
    /// ([`Self::edit_refused`]).
    fn kit_hunk_check(
        &self,
        root: &str,
        hunks: &[crate::text::diff::Hunk],
    ) -> Result<(), DocError> {
        if planted(AdapterPlant::CheckHunksReadWholeText) {
            let text = self.whole_text(root)?;
            crate::text::diff::validate(&text, hunks)?;
            return Ok(());
        }
        let len = self.doc.text_len(root).map_err(|r| self.err(None, r))?;
        crate::text::diff::validate_by(
            len,
            |at| {
                if at == 0 || at == len || planted(AdapterPlant::HunkBoundaryUnchecked) {
                    return Ok(true);
                }
                match self.doc.text_slice(root, at..at) {
                    Ok(_) => Ok(true),
                    Err(Refusal::BadOffset { .. }) => Ok(false),
                    Err(r) => Err(self.err(None, r)),
                }
            },
            hunks,
        )
    }

    /// The backstop for an edit's hunks the engine refuses (`BadHunks`, `BadOffset`, which
    /// name no hunk): the kit's own error for them, as the kit's check names it (its kind,
    /// order, range or empty, and its hunk index), from the first text edit that check refuses.
    /// Every kit entry checks the hunks before the engine ([`crate::Doc`]'s edits), so this
    /// runs only if one ever doesn't. The doc is as it was: a refused change applies nothing.
    /// Any other refusal, or one the kit's check finds nothing in, maps as [`Self::err`] maps
    /// it.
    fn edit_refused(&self, client: Option<ClientId>, edits: &[Edit], r: Refusal) -> DocError {
        if matches!(r, Refusal::BadHunks | Refusal::BadOffset { .. }) {
            for e in edits {
                if let Edit::Text { root, hunks } = e {
                    if let Err(found @ DocError::Hunk(_)) = self.kit_hunk_check(root, hunks) {
                        return found;
                    }
                }
            }
        }
        self.err(client, r)
    }
}

/// A refusal as the kit's error: the code, the engine's message (IDs, offsets and
/// counts), and the kit's own error where one means the same.
fn err(schema: &Schema, client: Option<ClientId>, r: Refusal) -> DocError {
    let code = r.code().0;
    let message = format!("{r:?}");
    let kit = match &r {
        Refusal::Decode(_) => Some(DocError::Decode(message.clone())),
        Refusal::ForeignAgent { allowed, found } => Some(DocError::ForeignClient {
            allowed: allowed.get(),
            found: found.get(),
        }),
        Refusal::BadAgent => client.map(DocError::BadClient),
        Refusal::NoRoot { root } => Some(DocError::NoRoot {
            schema: schema.name,
            root: root.clone(),
        }),
        Refusal::WrongKind { root } => {
            schema
                .roots
                .iter()
                .find(|(n, _)| n == root)
                .map(|(_, k)| DocError::WrongKind {
                    root: root.clone(),
                    wanted: Kind::Text,
                    actual: *k,
                })
        }
        // with no hunks at hand to name one (an edit's refusal is named by the kit's own check:
        // `NativeDoc::edit_refused`)
        Refusal::BadOffset { .. } | Refusal::BadHunks => {
            Some(DocError::Hunk(HunkError::Range { index: 0 }))
        }
        // a merge that isn't a fold, relayed by the host (no client): this replica is behind
        // the host's engine (from a peer it is malformed or forged: the engine's own entry)
        Refusal::MergeNotAFold { .. } if client.is_none() => Some(DocError::ReplicaLagging),
        // a version vector past one frame: it goes in parts (the kit's own error)
        Refusal::VvTooLarge { entries } => Some(DocError::VectorNeedsParts { entries: *entries }),
        // a peer's history compacted past what this doc holds: a state transfer, not a diff
        Refusal::HistoryCompacted => Some(DocError::NeedsStateTransfer),
        // a writer's line continued from an older point: the kit's own id, the engine's code
        // beside it
        Refusal::Equivocation { event } => Some(DocError::NativeEquivocation {
            agent: event.agent.get(),
            seq: event.seq.get(),
        }),
        // one part of a request failed the door: the door's refusal (the part's index in the
        // whole answer is the answer's door's to add, `answer.rs`)
        Refusal::PartDecode { .. } => Some(DocError::Decode(message.clone())),
        // MPCE-E561 store_corrupt is its own entry (restore from another copy)
        Refusal::StoreNewer { .. }
        | Refusal::StoreNewerFeatures { .. }
        | Refusal::StoreTorn { .. }
        | Refusal::LoadCheck { .. } => Some(DocError::Load(message.clone())),
        Refusal::Invariant { .. } => Some(DocError::Panic),
        _ => None,
    };
    DocError::Engine {
        code,
        message,
        kit: kit.map(Box::new),
        next_step: r.next_step(),
        details: details(&r),
    }
}

/// What the report adds to a refusal's code, by name: an outbound frame's cause (`MPCE-E982`:
/// `frame_bytes`, or `causal` with the limit, the frame's count and the limit's value).
fn details(r: &Refusal) -> Vec<(&'static str, crate::errors::Value)> {
    use kessel_crdt::refusal::{CausalLimit, OutboundCause};
    match r {
        Refusal::OutboundFrameTooLarge {
            cause: OutboundCause::FrameBytes,
        } => vec![("cause", "frame_bytes".into())],
        Refusal::OutboundFrameTooLarge {
            cause: OutboundCause::Causal { limit, value, max },
        } => {
            let limit = match limit {
                CausalLimit::ExternalSets => "K",
                CausalLimit::TargetSweepOps => "L_T",
                CausalLimit::ExternalSetWork => "L_E",
                CausalLimit::PartExternalSets => "P",
                _ => "other",
            };
            vec![
                ("cause", "causal".into()),
                ("limit", limit.into()),
                ("value", (*value).into()),
                ("max", (*max).into()),
            ]
        }
        Refusal::OutboundFrameTooLarge { .. } => vec![("cause", "other".into())],
        _ => Vec::new(),
    }
}

impl EngineDoc for NativeDoc {
    /// A native doc needs its digest key and store secret: [`NativeDoc::new_keyed`] (through
    /// [`crate::doc::Doc::new_on`]).
    fn new(_schema: &Schema) -> Result<Self, DocError> {
        Err(DocError::Malformed(
            "a native doc is made with its digest key and store secret (Doc::new_on)".into(),
        ))
    }

    /// As [`EngineDoc::new`]: [`NativeDoc::load_keyed`].
    fn load(_schema: &Schema, _state: &[u8]) -> Result<Self, DocError> {
        Err(DocError::Malformed(
            "a native doc is loaded with its digest key and store secret (Doc::load_on)".into(),
        ))
    }

    fn text(&self, root: &str) -> Result<String, DocError> {
        self.usable()?;
        self.whole_text(root)
    }

    /// The hunk check without the whole text: the root's length (`ReadText::text_len`), and for
    /// each hunk end strictly inside the text, an empty read there (`ReadText::text_slice`),
    /// which the engine refuses off a scalar boundary. O(log) per hunk end.
    fn check_hunks(&self, root: &str, hunks: &[crate::text::diff::Hunk]) -> Result<(), DocError> {
        self.usable()?;
        if planted(AdapterPlant::HunkCheckSkipped) {
            return Ok(());
        }
        self.kit_hunk_check(root, hunks)
    }

    /// Never a version vector (a native doc keeps one replica): the engine's wire tag alone,
    /// which every receiver refuses (`crate::doc::Doc::state_vector`'s rule). With feature
    /// `native-replicas` (docs built in memory by relaying, outside the single-writer mode): the
    /// version vector as one frame, failing loudly past it (`MPC-E164`).
    fn state_vector(&self) -> Vec<u8> {
        kessel_crdt::codec::format::WIRE_MAGIC.to_vec()
    }

    /// Refused: a native doc keeps one replica ([`DocError::NativeOneReplica`], `MPC-E166`).
    /// With feature `native-replicas`: the version vector as one frame ([`NativeDoc::peer_vector`]).
    fn try_state_vector(&self) -> Result<Vec<u8>, DocError> {
        Err(DocError::NativeOneReplica)
    }

    fn encode_state(&self) -> Result<Vec<u8>, DocError> {
        self.usable()?;
        self.doc
            .encode_state_from(&self.records)
            .map(|c| c.into_vec())
            .map_err(|r| self.err(None, r))
    }

    /// Refused as [`EngineDoc::try_state_vector`] is. With feature `native-replicas`: the
    /// engine's diff ([`NativeDoc::peer_diff`]).
    fn encode_diff(&self, remote_sv: &[u8]) -> Result<Vec<u8>, DocError> {
        {
            let _ = remote_sv;
            Err(DocError::NativeOneReplica)
        }
    }

    /// Refused as [`EngineDoc::try_state_vector`] is: no update reaches a native doc. With
    /// feature `native-replicas`: the client's door ([`NativeDoc::peer_check`]).
    fn check_update(&self, update: &[u8], allowed: ClientId) -> Result<UpdateInfo, DocError> {
        {
            let _ = (update, allowed);
            Err(DocError::NativeOneReplica)
        }
    }

    /// Refused as [`EngineDoc::check_update`] is. With feature `native-replicas`: a relay
    /// through the answer's door ([`NativeDoc::admit_relayed`]).
    fn apply_trusted(&mut self, update: &[u8]) -> Result<(), DocError> {
        {
            let _ = update;
            Err(DocError::NativeOneReplica)
        }
    }

    /// One change of `edits` by `client`. The engine takes a change's text edits first and its
    /// list and map edits after them, each in the caller's order (lists and maps never share a
    /// root with text, so the order changes no result): the text seqs are then those
    /// [`IdOrder::Native`] predicts ([`Made::firsts`]), and each list or map op that writes
    /// takes the next seq. The applied report is in the caller's order, one entry per edit; a
    /// change with a list or map edit always asks the engine for its entries.
    fn edit_as(&mut self, client: ClientId, edits: &[Edit]) -> Result<Made, DocError> {
        self.usable()?;
        let agent = Self::agent(client)?;
        let text_first = !planted(AdapterPlant::StructuredBeforeText);
        fn is_text(e: &Edit) -> bool {
            matches!(e, Edit::Text { .. })
        }
        let order: Vec<&Edit> = edits
            .iter()
            .filter(|e| is_text(e) == text_first)
            .chain(edits.iter().filter(|e| is_text(e) != text_first))
            .collect();
        let mut native = Vec::with_capacity(edits.len());
        for e in &order {
            match e {
                Edit::Text { root, hunks } => native.push(NEdit::Text {
                    root: root.clone(),
                    hunks: hunks
                        .iter()
                        .map(|h| NHunk {
                            start: h.start,
                            end: h.end,
                            insert: h.insert.clone(),
                        })
                        .collect(),
                }),
                _ => native.extend(structured::edit_out(e)?),
            }
        }
        // the list and map edits, in the order the engine takes them (the caller's)
        let keyed: Vec<&Edit> = edits.iter().filter(|e| !is_text(e)).collect();
        let clock = self.doc.next_seq(agent).get();
        let (firsts, next) = self.firsts(clock, edits)?;
        let change = if self.hunks || !keyed.is_empty() {
            self.doc
                .edit_as(agent, &native, &EditOptions::default(), &self.records)
        } else {
            self.doc
                .edit_without_hunks(agent, &native, &EditOptions::default(), &self.records)
        };
        let change = match change {
            Ok(c) => c,
            Err(r) => {
                return Err(match structured::op_refusal(&self.doc, &r, &keyed) {
                    Some(e) => e,
                    None => self.edit_refused(Some(client), edits, r),
                })
            }
        };
        self.took(&change);
        // the order is the engine's (contiguous from the agent's next seq, edit → hunk →
        // scalar, deletes included, then one per list or map write): the change's IDs, its
        // applied runs and its list and map writes say so
        let took = self.doc.next_seq(agent).get();
        let writes = structured::write_seqs(&change);
        let mut sorted = writes.clone();
        sorted.sort_unstable();
        let in_order = took == next + writes.len() as u64 && sorted.iter().copied().eq(next..took);
        debug_assert!(
            in_order,
            "the native change's seqs: took {clock}..{took}, the order says {clock}..{next} \
             then the writes {writes:?}"
        );
        if !in_order {
            return Err(DocError::Engine {
                code: "MPCE-E990",
                message: format!(
                    "the change took seqs {clock}..{took}, the order says {clock}..{next} then \
                     {} list and map writes",
                    writes.len()
                ),
                kit: Some(Box::new(DocError::Panic)),
                next_step: None,
                details: Vec::new(),
            });
        }
        // the check reads the change's hunks: with hunks off there is nothing to check
        if cfg!(debug_assertions) && (self.hunks || planted(AdapterPlant::CheckRunsWithoutHunks)) {
            self.check_runs(&change, edits, &firsts);
        }
        let err = |r: Refusal| self.err(Some(client), r);
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut rebuilt = structured::applied(&self.doc, &err, &change, &keyed, client, clock)?;
        #[cfg(test)]
        if WRONG_NEXT_ENTRY.with(|w| w.replace(false)) {
            wrong_entry(&mut rebuilt);
        }
        if cfg!(debug_assertions) && !keyed.is_empty() {
            if let Err(m) = structured::check_entries(&self.doc, &err, &rebuilt) {
                panic!("the native change's list and map entries: {m}");
            }
        }
        let mut rebuilt = rebuilt.into_iter();
        let applied = edits
            .iter()
            .map(|e| match e {
                Edit::Text { root, hunks } => Ok(Applied::Text {
                    root: root.clone(),
                    hunks: hunks.clone(),
                }),
                Edit::List { .. } | Edit::Map { .. } => rebuilt
                    .next()
                    .ok_or_else(|| DocError::Malformed("an edit with no applied entry".into())),
            })
            .collect::<Result<_, _>>()?;
        Ok(Made {
            edited: Edited {
                update: change.update.map(|c| c.into_vec()),
                applied,
            },
            firsts,
        })
    }

    fn list(&self, root: &str) -> Result<Vec<(Key, Value)>, DocError> {
        self.usable()?;
        structured::list(&self.doc, root, &|r| self.err(None, r))
    }

    fn elem(&self, root: &str, key: &str) -> Result<ElemState, DocError> {
        self.usable()?;
        structured::elem(&self.doc, root, key, &|r| self.err(None, r))
    }

    fn elem_value(&self, root: &str, key: &str) -> Result<Option<Value>, DocError> {
        self.usable()?;
        structured::elem_value(&self.doc, root, key, &|r| self.err(None, r))
    }

    fn hidden(&self, root: &str) -> Result<BTreeMap<Key, Value>, DocError> {
        self.usable()?;
        structured::hidden(&self.doc, root, &|r| self.err(None, r))
    }

    fn places(&self, root: &str) -> Result<Vec<Key>, DocError> {
        self.usable()?;
        structured::places(&self.doc, root, &|r| self.err(None, r))
    }

    fn left_chain(&self, root: &str, key: &str, max: usize) -> Result<Vec<String>, DocError> {
        self.usable()?;
        structured::left_chain(&self.doc, root, key, max, &|r| self.err(None, r))
    }

    fn map(&self, root: &str) -> Result<BTreeMap<String, Value>, DocError> {
        self.usable()?;
        structured::map(&self.doc, root, &|r| self.err(None, r))
    }

    fn map_get(&self, root: &str, key: &str) -> Result<Option<Value>, DocError> {
        self.usable()?;
        structured::map_get(&self.doc, root, key, &|r| self.err(None, r))
    }

    fn winner(&self, root: &str, key: &str, facet: Facet) -> Result<Option<WriteId>, DocError> {
        self.usable()?;
        let Some(kind) = self.schema.kind_of(root) else {
            return Err(DocError::NoRoot {
                schema: self.schema.name,
                root: root.to_owned(),
            });
        };
        structured::winner(&self.doc, kind, root, key, facet, &|r| self.err(None, r))
    }

    fn clock_of(&self, client: ClientId) -> u64 {
        AgentId::new(client).map_or(0, |a| self.doc.next_seq(a).get())
    }

    fn units(&self) -> Units {
        Units::Scalars
    }

    fn id_order(&self) -> IdOrder {
        IdOrder::Native
    }

    fn max_clock(&self) -> u64 {
        MAX_SEQ
    }

    /// O(runs), from steady state (no replica).
    fn blame_runs(&self, root: &str) -> Result<Vec<BlameRun>, DocError> {
        blame_runs_of(&self.doc, root).map_err(|r| self.err(None, r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Schema = Schema {
        name: "t",
        roots: &[("t", Kind::Text)],
    };
    const KEY: [u8; 32] = [9; 32];

    /// The store secret the tests pass (a host's is generated once per store).
    fn secret() -> StoreSecret {
        StoreSecret::from_bytes([0x71; 32])
    }

    /// What a refusal becomes through the adapter's `err`: the engine's code.
    fn code_through_err(r: Refusal) -> &'static str {
        match err(&S, None, r) {
            DocError::Engine { code, .. } => code,
            other => panic!("not an engine error: {other:?}"),
        }
    }

    /// The store secret's and the checkpoint's refusals keep their codes through the adapter.
    #[test]
    fn the_store_secret_and_checkpoint_refusals_have_their_codes() {
        assert_eq!(code_through_err(Refusal::StoreSecretMissing), "MPCE-E566");
        let r = Refusal::CheckpointMac {
            record: RecordIndex(1),
        };
        assert_eq!(code_through_err(r), "MPCE-E567");
        assert_eq!(code_through_err(Refusal::CutPurgePending), "MPCE-E568");
    }

    /// A decode refusal and a structured op's keep theirs too.
    #[test]
    fn decode_and_structured_refusals_have_their_codes() {
        let r = Refusal::Decode(kessel_crdt::codec::DecodeRefusal::BadMagic);
        assert_eq!(code_through_err(r), "MPCE-E169");
        let r = Refusal::op("t", 0, kessel_crdt::refusal::codes::KEY_REUSED);
        assert_eq!(code_through_err(r), "MPCE-E860");
    }

    /// Every code the engine declares reaches a host through the kit's report: as itself if the
    /// kit's table lists it, else as `engine_unlisted` with the code in its details. Never lost.
    /// And the table lists nothing the engine doesn't declare.
    #[test]
    fn every_engine_code_reaches_the_kits_report() {
        use crate::errors::{ErrorReport, ENGINE};
        use kessel_crdt::refusal::codes::ALL;
        let codes: Vec<&str> = ALL.iter().map(|c| c.0).collect();
        assert!(codes.len() >= 64, "{} codes", codes.len());
        for needed in ["MPCE-E199", "MPCE-E566", "MPCE-E567", "MPCE-E568"] {
            assert!(codes.contains(&needed), "{needed} is not in codes::ALL");
        }
        let unique: std::collections::BTreeSet<&str> = codes.iter().copied().collect();
        assert_eq!(unique.len(), codes.len(), "a code appears twice");
        for c in &codes {
            let digits = c
                .strip_prefix(crate::errors::ENGINE_PREFIX)
                .unwrap_or_default();
            assert!(
                (3..=4).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()),
                "{c}: not the engine's prefix and 3 or 4 digits"
            );
            let report = ErrorReport::engine(c, "m");
            if report.id() != *c {
                assert_eq!(report.id(), "MPC-E161", "{c}");
                let kept = report.detail("code").and_then(|v| v.as_str());
                assert_eq!(kept, Some(*c), "{c}: the code was lost");
            }
        }
        for entry in ENGINE.iter() {
            assert!(
                codes.contains(&entry.id),
                "{}: in the kit's table, not in codes::ALL",
                entry.id
            );
        }
    }

    /// One place makes a native doc's engine config ([`config`]), so no path can build one
    /// without the store's secret. (The needle is split so this test doesn't count itself.)
    #[test]
    fn one_place_makes_the_engine_config() {
        let needle = concat!("Config::", "new(");
        assert_eq!(include_str!("native.rs").matches(needle).count(), 1);
    }

    /// Store nonces (the engine takes no randomness; the kit makes one per new store): 10,000
    /// made on 4 threads at once are all different, and none is all zero.
    #[test]
    fn store_nonces_are_distinct_across_threads() {
        let made: Vec<[u8; 16]> = std::thread::scope(|s| {
            let hands: Vec<_> = (0..4)
                .map(|_| s.spawn(|| (0..2_500).map(|_| new_store_nonce()).collect::<Vec<_>>()))
                .collect();
            hands.into_iter().flat_map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(made.len(), 10_000);
        assert!(made.iter().all(|n| *n != [0; 16]), "an all-zero nonce");
        let distinct: std::collections::HashSet<[u8; 16]> = made.into_iter().collect();
        assert_eq!(distinct.len(), 10_000, "store nonces repeat");
    }

    /// The engine codes a host handles differently have their own entries in the kit's table
    /// (by code and name), each with its next step: the store's (corrupt, the keys, the nonce
    /// and the records' checks), a peer's, the single-writer mode's sync refusal, a checkpoint
    /// over a limit, a cut with S behind the head and a single-replica store asked for multiple
    /// writers, a store switch left unreleased or released with another token (each only a kit
    /// bug leaves). The engine's retired or retracted codes are never in it.
    #[test]
    fn host_facing_engine_codes_have_their_own_entries() {
        use crate::errors::{ErrorReport, ENGINE};
        for (code, name) in [
            ("MPCE-E561", "native_store_corrupt"),
            ("MPCE-E563", "load_check"),
            ("MPCE-E571", "store_keys_wrong"),
            ("MPCE-E573", "stable_part_of_change"),
            ("MPCE-E580", "s_record_missing"),
            ("MPCE-E581", "checkpoint_drops_s_record"),
            ("MPCE-E582", "store_nonce_invalid"),
            ("MPCE-E584", "purge_switch_pending"),
            ("MPCE-E585", "switch_token_mismatch"),
            ("MPCE-E987", "part_cap_below_entry"),
            ("MPCE-E995", "merge_not_a_fold"),
            ("MPCE-E997", "causal_check_over_limit"),
            ("MPCE-E1000", "own_line_parents"),
            ("MPCE-E1008", "single_replica_mode"),
            ("MPCE-E1010", "checkpoint_over_limit"),
            ("MPCE-E1013", "stable_not_at_head"),
            ("MPCE-E1040", "single_replica_store"),
        ] {
            let r = ErrorReport::engine(code, "m");
            assert_eq!(r.id(), code, "{code}: not in the kit's table");
            assert_eq!(r.entry().name, name, "{code}");
            assert!(!r.next().is_empty(), "{code}: no next step");
        }
        for gone in ["MPCE-E998", "MPCE-E999", "MPCE-E161"] {
            assert!(
                ENGINE.iter().all(|e| e.id != gone),
                "{gone} is retired: never in the table"
            );
        }
    }

    /// `MPCE-E995` (a merge that isn't a fold) means two things by where it came from: from a
    /// peer (a client's update) it is malformed or forged (the engine's entry); from the host
    /// (a relay of the host's own frames) this replica is behind the host's engine: the kit's
    /// `MPC-E163 replica_lagging` (upgrade this replica), with the engine's code beside it.
    #[test]
    fn e995_from_the_host_is_a_lagging_replica() {
        use crate::errors::Refusal as _;
        let r = || Refusal::MergeNotAFold {
            event: kessel_crdt::codec::id::EventId {
                agent: AgentId::new(7).unwrap(),
                seq: kessel_crdt::codec::id::Seq::new(1),
            },
            why: kessel_crdt::refusal::NotAFold::NotFollowed,
            spent: kessel_crdt::refusal::WorkSpent::ZERO,
        };
        let peer = err(&S, Some(7), r()).report();
        assert_eq!(peer.id(), "MPCE-E995", "{}", peer.plain());
        let host = err(&S, None, r()).report();
        assert_eq!(host.id(), "MPC-E163", "{}", host.plain());
        assert_eq!(
            host.detail("engine_code").and_then(|v| v.as_str()),
            Some("MPCE-E995")
        );
    }

    /// A code the kit's table doesn't list still reaches a host with the engine's own next step
    /// (`MPC-E161 engine_unlisted`: the code and the engine's `next_step` in its details), so
    /// no engine refusal arrives without one.
    #[test]
    fn an_unlisted_engine_code_carries_the_engines_next_step() {
        use crate::errors::Refusal as _;
        let r = Refusal::SnapshotCap;
        let want = r
            .next_step()
            .expect("the engine gives every refusal a next step");
        let report = err(&S, None, r).report();
        assert_eq!(report.id(), "MPC-E161", "{}", report.plain());
        assert_eq!(
            report.detail("code").and_then(|v| v.as_str()),
            Some("MPCE-E962")
        );
        assert_eq!(
            report.detail("engine_next_step").and_then(|v| v.as_str()),
            Some(want)
        );
    }

    /// The kit never raises the engine's load ceiling: every config it makes sets
    /// `load_walk_per_record` to none, so a record's walk at load is bounded by the record's
    /// own ceiling.
    #[test]
    fn kit_never_raises_the_load_ceiling() {
        let c = config(KEY, &secret(), new_store_nonce(), true);
        assert_eq!(
            c.load_walk_per_record, None,
            "the kit raised the load ceiling"
        );
    }

    /// The count `NativeLoadChecks::p0` is both kinds of engine bug the load checks meet:
    /// write-back disagreements plus failed build checks; samples alone are none. (The
    /// conformance suite's load row checks a real load leaves the meter as it was; the published
    /// engine can't be made to disagree.)
    /// Plant: `MPC_ADAPTER_PLANT=p0-ignores-disagreements` fails at the sum.
    #[test]
    fn p0_counts_both_kinds_of_engine_bug() {
        let checks = NativeLoadChecks {
            writeback_samples: 5,
            writeback_disagreements: 1,
            build_check_failures: 2,
        };
        let samples_only = NativeLoadChecks {
            writeback_samples: 5,
            ..NativeLoadChecks::default()
        };
        under(AdapterPlant::P0IgnoresDisagreements, || {
            assert_eq!(samples_only.p0(), 0, "row: samples alone are no engine bug");
            assert_eq!(checks.p0(), 3, "row: the P0 count sums both kinds");
        });
    }
}
