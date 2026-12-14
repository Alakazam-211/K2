//! Persistence: one redb file holding every doc's snapshot, update log, attribution and
//! versions.
//!
//! - **Durable acks.** [`DocStore::append`] commits one write transaction (redb's default,
//!   immediate durability) before it returns, so a caller may ack once it returns. Batch
//!   the updates of one tick into one call.
//! - **Only kit-made bytes.** The log holds updates the kit encoded itself (agent edits
//!   today; re-encoded client updates once the strict decoder lands). Never raw client bytes.
//! - **Engine-neutral versions.** A version stores each root's plain content (text for text
//!   roots), not engine state, so versions survive an engine change.
//! - **Format stamps.** The store has a format number, and each doc records its pack,
//!   engine and engine-format, so a later release can re-encode on upgrade. A session
//!   refuses to load a doc another engine wrote (v0.10.1, `SessionError::EngineMismatch`).
//! - **Erasure.** Records can hold redactions instead of content (format 3); a purge redacts
//!   a doc in one transaction (`DocStore::purge_doc`, for sessions), then
//!   [`DocStore::rewrite_file`] leaves no byte of it in the file, which
//!   [`DocStore::scan_for`] checks. No plain content hash is stored: sync hashes are keyed
//!   per doc, blob ids per space.
//!
//! The host chooses the file path and calls [`DocStore::open_with_retry`] across its own
//! process hand-offs (redb holds an exclusive lock while open).

mod annot;
mod author_kinds;
mod blob;
mod blob_refs;
mod blob_struct;
mod chunks;
#[cfg(test)]
pub(crate) mod damage;
mod delete;
mod demoted;
pub(crate) mod enc;
mod engine_switch;
mod features;
mod group;
mod history;
#[cfg(feature = "native")]
mod incarnation;
mod live_carrier;
mod live_copies;
mod lives;
mod native;
#[cfg(feature = "native")]
mod native_cut;
#[cfg(feature = "native")]
mod native_purge;
mod opened;
#[cfg(test)]
pub(crate) mod power_loss;
mod promote;
mod purge;
mod rewrite;
mod scan;
mod seq_floor;
mod settings;
mod structured;
mod turns;
mod verb_logs;
mod verbs;

pub(crate) use annot::{AnnotFail, Committed, Observed};
pub use author_kinds::AuthorKind;
pub use blob::{BlobReason, BlobVersion, Revert, RevertStep, BLOB_DOC_PACK};
pub(crate) use blob::{BlobSync, PurgedBlob, SpaceKey};
pub(crate) use blob_refs::BlobRefScan;
pub(crate) use blob_struct::{StructCommitted, StructPut};
pub(crate) use chunks::{
    apply_in, chunk_id, enc_entries, plan_in, read_at_file, read_entries, segment_dir,
    segment_path, BlobLink, ChunkCommit, ChunkId, ChunkKey, ChunkRead, Compaction, EntriesError,
    SegmentList, Select, SEGMENTS,
};
pub(crate) use demoted::DemoteRows;
pub use demoted::DemotedChange;
pub use engine_switch::SwitchCheck;
pub(crate) use verb_logs::LogRefused;
pub use verb_logs::{LoggedCall, VerbLog, VerbLogEntry, VERB_LOG_CALLS_MAX, VERB_LOG_MAX_BYTES};
// the session layer's API (`engine_switch.rs`): its rows use part of it until the session layer
// does
#[cfg(feature = "native")]
pub(crate) use engine_switch::parked_native;
#[cfg(all(test, feature = "native"))]
pub(crate) use engine_switch::SWITCH_FLIP_ROW;
#[allow(unused_imports)]
pub(crate) use engine_switch::{
    parked_loaded, parked_meta, Differs, Marker, Mismatch, RowKey, Stamp, SwitchCommitted,
    SwitchConfirmed, SwitchPlan, SwitchRestored, SwitchRow, PENDING_SLOT, SWITCH_VERSION_NAME,
    SYNCED_SLOT,
};
pub(crate) use features::feature_names;
pub use features::{
    FEATURE_CHUNKED, FEATURE_NATIVE, FEATURE_SEQ_FLOOR, STORE_FORMAT_FEATURES,
    STORE_FORMAT_NEVER_WRITTEN,
};
pub(crate) use history::switch_rows::BlameRows;
pub use history::Redaction;
pub(crate) use history::RevertStats;
pub(crate) use history::{
    window_plan, Carry, ClockSpan, HunkRoots, NewChange, ProvRow, RecordHunk, RecordRoot,
    Retention, RevertRecord, RevertWindow, RootRuns, RootShape, SpanOf,
};
pub use history::{ChangeInfo, ChangeKind, RootHunks, VersionInfo};
#[cfg(test)]
pub(crate) use history::{CommitInterrupt, INTERRUPT_COMMIT};
/// Test builds: what a commit refused by a full disk says.
#[cfg(test)]
pub(crate) const FULL: &str = "I/O error: No space left on device (os error 28)";
#[cfg(all(test, feature = "native"))]
pub(crate) use incarnation::Rotation;
#[cfg(feature = "native")]
pub(crate) use incarnation::{store_device_key, Incarnation};
pub(crate) use live_carrier::{Released, LIVE_SLOT};
pub use live_copies::LiveCopyRow;
pub(crate) use lives::NewLife;
#[cfg(all(test, feature = "native"))]
pub(crate) use native::{under as under_native_plant, NativePlant};
#[cfg(feature = "native")]
pub(crate) use native::{GensKey, NativeGen, NativeSnapshot, OpenMark, NATIVE_LOG_KEPT};
#[cfg(all(test, feature = "native"))]
pub(crate) use rewrite::REWRITE_INTERRUPT;

/// A native doc's first engine records, as the native import writes them with the doc
/// ([`DocStore::create_imported_native`]): its records in order (record 0 its header), the
/// writer's engine config (the native adapter's encoding), the position its cut stands for,
/// and the key its generation row is sealed with.
#[cfg(feature = "native")]
pub(crate) struct NativeFirst<'a> {
    /// The doc's id, reserved before its keys were asked for ([`DocStore::reserve_doc_id`]: a
    /// native doc's keys are derived from it).
    pub id: DocId,
    pub key: &'a GensKey,
    pub records: &'a [&'a [u8]],
    /// How many of `records`, from the first, are the doc's cut (the records after them its
    /// tail: the import's change).
    pub cut: usize,
    pub writer: &'a [u8],
    pub base: u64,
}
pub(crate) use group::Clock as StoreClock;
#[cfg(feature = "native")]
pub(crate) use native_cut::NativeCutWrite;
// the traces the adapter's switch releases join (test builds only)
#[cfg(all(test, feature = "native"))]
pub(crate) use native_cut::{CutWritten, CUT_TRACE};
#[cfg(feature = "native")]
pub(crate) use native_purge::NativePurgeWrite;
#[cfg(all(test, feature = "native"))]
pub(crate) use native_purge::{Written as PurgeWritten, PURGE_TRACE};
pub(crate) use opened::OpenedRec;
pub(crate) use promote::PromoteRows;
#[cfg(test)]
pub(crate) use promote::FAIL_BEFORE_COMMIT as FAIL_PROMOTE_BEFORE_COMMIT;
pub use purge::PurgeCounts;
pub(crate) use purge::{DocPurge, ElemPick, Pick};
pub use rewrite::RewriteReport;
pub(crate) use scan::Needles;
pub use scan::{scan_bytes, scan_file, Finding, MIN_MATCH};
pub use settings::{CommitDurability, StoreSettings, StoreSettingsError};
pub use structured::ElemCounts;
pub(crate) use structured::{
    ElemFacet, ElemOpKind, ElemOpRecord, ElemRoot, ElemWrite, StoredEffect,
};

use std::path::{Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

use redb::{Database, ReadableTable, TableDefinition};

use crate::doc::{ClientId, Neutral};
use enc::{R, W};

/// Version of this store's layout. Bumped on incompatible changes; older stores are migrated.
///
/// - 1: first layout.
/// - 2: log records v2 (`on_behalf_of`), approvals, the host table. A format-1 store opens
///   as is (its records still decode) and is stamped 2; a build reading only format 1
///   refuses it with [`StoreError::Newer`] instead of misreading v2 log records.
/// - 3: erasure. A per-doc hash key (`doc_keys`) and keyed sync hashes (HMAC-SHA256, 33
///   bytes: a tag byte, then the MAC); redacted records: log entries v3 (`redacted {byte
///   length}` in place of the update), versions v2 (purged spans cut out, their ranges
///   kept), blob versions v2 (a purged version keeps its entry, not its blob). A format-2
///   store opens as is and is stamped 3: its records still decode, and a doc's plain
///   SHA-256 sync hash is read once, when its file is next read, and replaced by a keyed one
///   (a purge replaces it too). A format-2 build refuses a format-3 store
///   ([`StoreError::Newer`]).
///
///   v0.3.0 adds one table, `change_clocks` (blame's index from engine clocks to changes),
///   **without a format bump** (N−1 reads): a v0.2.0 build reads and writes such a
///   store as before (its changes get no clock rows; blame shows their text by client
///   owner, without a change id), and only its `rewrite_file` refuses the table it doesn't
///   know (an error, never a silent drop).
/// - 4: approvals of on-behalf blob versions, in a new table `blob_approvals` keyed
///   `(doc, version)`: the same record as a text change's approval, kept apart from
///   `approvals` (keyed `(doc, seq)`) so a blob version and a text change can never be taken
///   for each other. A format-3 store opens as is and is stamped 4 **in place**, in the
///   open's own transaction: the table is created, and every on-behalf blob version it holds
///   gets the `Pending` approval it would have had. **No downgrade:** a format-3 build
///   refuses a format-4 store ([`StoreError::Newer`]) instead of writing on-behalf blob
///   versions without approvals, leaving their rows behind on a delete, or refusing the
///   table in `rewrite_file` mid-purge.
/// - 5: provenance of restored text (undo spec v1.8, U23). A new table, `provenance`, keyed
///   `(doc, client, first clock)`: for each run of elements an undo, redo or revert put
///   back, the root it restores (element IDs only, no content), written in the change's own
///   transaction; and revert records version 2, with the roots of each hunk's inserted and
///   deleted elements (version-1 records still decode, with unknown roots, and are reverted
///   as before). A format-4 store opens as is and is stamped 5 **in place**, in the open's
///   own transaction: the table is created, and nothing is backfilled (every element made
///   before has no provenance row, so it is its own root, which is what it is). **No
///   downgrade:** a format-4 build refuses a format-5 store ([`StoreError::Newer`]) instead
///   of writing changes without their provenance rows (a later build would then read text
///   restored by them as fresh), reading version-2 records as damaged, or refusing the
///   table in `rewrite_file` mid-purge.
/// - 6: structured docs (`structured.rs`): typed versions (version record 3), revert
///   records version 3 (ops by key), change summaries version 2 (element counts), and a new
///   table, `elem_writes`. **Lazy and one-way** (approved exception): a store is
///   stamped 6 only in the transaction that writes its first structured doc. A store that
///   never holds one stays at 5 ([`STORE_FORMAT_BASE`]) byte for byte, so the previous
///   release reads and writes it as before. A format-5 build refuses a format-6 store with
///   one line ([`StoreError::Newer`]: "store is format 6; this build reads up to 5").
///
///   v0.9.7 adds one table (on the format-5 line), `authored` (the hunks the author wrote, for a change D1
///   widened; `store/history.rs`), **without a format bump**: the revert record keeps its
///   version, and a store without the table (or without a change's row) reads as "authored
///   = the record's hunks", exact for every change made before. A v0.9.5 or v0.9.6 build
///   reads and writes such a store as before (its changes get no rows), but leaves the rows
///   behind where v0.9.7 drops them (a doc delete, records leaving the window), and its
///   `rewrite_file`, and so a purge, refuses the table before changing anything
///   ([`StoreError::NewerData`], `MPC-E502`; never a silent drop).
///
///   After v0.10.2 one more table on the same terms, `client_kinds` (what each client ID an
///   agent or an own-replica participant joined with was minted for),
///   **without a format bump**: created lazily, by the first join that mints such an ID. A
///   store without it (or without a client's row) reads as "kind unknown", and an ID of
///   unknown kind is never reused, so an owner record an older kit wrote is safe. An older
///   build reads and writes such a store as before (its joins add no rows, so their IDs are
///   never reused here), and refuses a rewrite, and so a purge, before changing anything
///   ([`StoreError::NewerData`], `MPC-E502`), as for `authored`: nothing is lost, and a build
///   that knows the table rewrites the store again. Its doc delete isn't refused and can't
///   erase rows of a table it doesn't know; every open here removes what it left.
///
///   v0.14.0 adds a third kind to that table, still **without a format bump**: kind 2, a
///   person's writer on one device ([`PersonWriterRow`], person-writer reuse), a longer row.
///   A kit from v0.10.2 to v0.13.x reuses only rows equal to the agent kind's one byte and
///   draws fresh IDs only where no owner row is, so it never hands out such an ID; it copies
///   the rows as bytes on a rewrite and erases them with their doc.
///
///   Two more on the same terms (after v0.14.0), `change_turns` and `blob_turns` (the
///   host-given turn of a live change and of a tier-0 version; `turns.rs`), created lazily by
///   the first change with a turn. A store without them reads as "no turn". An older kit's
///   changes get no rows; it refuses a rewrite, and so a purge or an erasure, before changing
///   anything, and leaves a deleted doc's rows, which every open here removes.
///
///   One more on the same terms (after v0.14.0), `change_verbs` (the pack verb that made a live
///   change; `verbs.rs`), created lazily by the first change a pack verb made.
///
///   One more on the same terms, `blob_verbs` (the verb the kit ran to make a tier-0 version, and
///   a batch's calls; `verbs.rs`), created lazily by the first version a verb made.
///
///   One more on the same terms, `blob_verb_logs` (a file type's verb log of a tier-0 version:
///   its calls **with their arguments**, the nodes each read and wrote, its base and the version
///   it ran on; `verb_logs.rs`), created lazily by the first log a pack that keeps one
///   records. Its rows hold content, so they go with the version's content: a purge removes the
///   version's row in its own transaction, as do an erasure (their versions) and retention,
///   and every open removes a row whose version is gone or purged (an older kit's retention
///   leaves them) and asks for the file's rewrite when one went. An older kit refuses a
///   rewrite, and so a purge or an erasure, naming the table (`MPC-E502`), before changing
///   anything.
///
///   Two more on the same terms (after v0.24.0), `change_author_kinds` and
///   `demoted_author_kinds` (the kind of participant that made a live change, and the same for
///   a demoted doc's live log; `author_kinds.rs`). This kit reads them, copies them on a
///   rewrite, erases them with their doc and carries them through a demotion; a session writes
///   them only with its internal switch on (off by default), so a store this build writes by
///   default has neither. A store without them reads as "kind unknown".
///
///   One more on the same terms, `doc_blob_refs` (the blobs a doc's values name; `blob_refs.rs`),
///   created lazily by the first name. Its counts are in `blobs`, so an older kit's blob GC
///   honours them. An older kit's own writes take none (`docs/SESSIONS.md`, "Blob references").
/// - 7: **retired, never written.** Declared (v0.10.1) for the native engine's stores; no
///   shipped host turned that engine on, so no format-7 store exists in the field. Kits
///   v0.10.1 to v0.18.0 read it; this build refuses it at open, before anything reads it, as a
///   format no kit writes ([`StoreError::NeverWritten`], `MPC-E503`), its bytes unchanged.
/// - 8: **the required-features word** (`features.rs`; `docs/design/version-storage-r2.md`,
///   section 10). The store's `meta` holds a word of required features ([`FEATURE_CHUNKED`],
///   [`FEATURE_NATIVE`]); a kit refuses a word naming a feature it doesn't know, by name,
///   at open ([`StoreError::UnknownFeatures`], `MPC-E502`). From 8 on, a new on-disk
///   capability is a feature, not a format number. **Written by this build**, lazily: the
///   transaction that writes a store's first chunked version (`chunks.rs`; on only with
///   `BlobConfig::chunked_versions`) stamps 8 with [`FEATURE_CHUNKED`] and creates the four
///   chunk tables (`doc_chunk_keys`, `doc_chunks`, `doc_manifests`, `doc_segments`). Never
///   lowered: a structured doc's upgrade keeps a format-8 store at 8. A format-8 store opens,
///   is swept and is rewritten (with its meta, so its word) as any store this build writes.
///   Kits v0.14.0 to v0.18.0 refuse a format-8 store at open ([`StoreError::Newer`]: "store is
///   format 8; this build reads up to 7"), its bytes unchanged, so a host turns chunked
///   versions on only once the release it would roll back to reads format 8 (v0.19.0 on).
///
/// The format a store with no opt-in feature is stamped: 6, the highest a store reaches with
/// text and structured docs ([`STORE_FORMAT_STRUCTURED`]; a store of text docs only stays at
/// [`STORE_FORMAT_BASE`]). A store's first chunked version, an opt-in feature
/// (`BlobConfig::chunked_versions`), stamps [`STORE_FORMAT_CHUNKED`]. This build reads up to
/// [`STORE_FORMAT_READ`] and refuses a store above that ([`StoreError::Newer`]): a host's own
/// "reads up to" message names that one.
pub const STORE_FORMAT: u64 = 6;

/// The highest store format this build **reads**: format 8, the required-features word, which
/// it also writes ([`STORE_FORMAT_CHUNKED`]). Format 7 is below it and still refused
/// ([`STORE_FORMAT_NEVER_WRITTEN`]).
pub const STORE_FORMAT_READ: u64 = 8;

/// The highest format this build stamps. A store above it that this build still reads would
/// be read as it is and never rewritten here ([`StoreError::RewriteNewer`]); none is now, as
/// this build stamps every format it reads.
pub(super) const STORE_FORMAT_WRITTEN: u64 = STORE_FORMAT_CHUNKED;

/// The format of a store without structured docs: a new store starts here, an older one is
/// stamped here when opened, and both stay here until their first structured doc.
pub const STORE_FORMAT_BASE: u64 = 5;

/// The format a store's first structured doc stamps (a store already at a higher format keeps
/// it).
pub const STORE_FORMAT_STRUCTURED: u64 = 6;

/// The format a store's first chunked version stamps (`chunks.rs`): format 8 with the chunked
/// feature in its required-features word. Never lowered.
pub const STORE_FORMAT_CHUNKED: u64 = 8;

pub type DocId = u64;
/// Position in a doc's update log (1-based, increasing, never reused).
pub type Seq = u64;
pub type VersionId = u64;

const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
/// `meta` key: an open's sweep removed rows and the file is still to be rewritten (v0.9.7).
const REWRITE_PENDING: &str = "rewrite_pending";
/// `meta` key: the open-time sweep of `authored` ran on this store (v0.10.1); later opens
/// skip it. Older kits read `meta` by key and copy it whole on a rewrite.
const AUTHORED_SWEPT: &str = "authored_swept";
const DOCS: TableDefinition<u64, &[u8]> = TableDefinition::new("docs");
const PATHS: TableDefinition<&str, u64> = TableDefinition::new("paths");
const SNAPSHOTS: TableDefinition<u64, &[u8]> = TableDefinition::new("snapshots");
const UPDATES: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("updates");
const CLIENTS: TableDefinition<(u64, u64), &str> = TableDefinition::new("clients");
/// `(doc, client)` → one byte, what the client ID was minted for (after v0.10.2, no format
/// bump): [`KIND_AGENT`] (an agent that edits through the session alone: its ID may be
/// handed to its next connection, `Config::reuse_agent_clients`) or [`KIND_OWN_REPLICA`] (a
/// participant with its own replica, which may still write as the ID: never handed to
/// another connection). Written with the client's owner row, in its transaction
/// ([`DocStore::set_client_kind`]).
///
/// Reuse needs a positive proof: only an ID with a [`KIND_AGENT`] row is reused. An owner
/// row without a kind row (an older kit's join, a person's, the outside editor's, a
/// promotion's) is of unknown kind and never reused, which is what makes a store an older
/// kit wrote (before or between this kit's opens) safe without a "complete since" record.
///
/// **Created lazily**, by the first join that mints such an ID: a store none reached has no
/// such table. Every reader takes a missing table as empty. Rows of a doc an older kit deleted
/// are removed at the next open ([`sweep_orphans`]).
const CLIENT_KINDS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("client_kinds");
/// [`CLIENT_KINDS`]: an agent editing through the session alone (reusable).
const KIND_AGENT: u8 = 0;
/// [`CLIENT_KINDS`]: a participant with its own replica (never reused).
const KIND_OWN_REPLICA: u8 = 1;
/// [`CLIENT_KINDS`]: a person's writer on one device (person-writer reuse,
/// `Config::reuse_person_writers`, v0.14.0): a longer row, [`PersonWriterRow`], still without
/// a format bump. An older kit (v0.10.2 on) reuses only rows equal to `[KIND_AGENT]`, so it
/// never reuses one of these, and its `fresh_client` skips every ID with an owner row, so it
/// never hands one out either; it copies and erases the rows as bytes.
const KIND_PERSON_DEVICE: u8 = 2;
/// [`KIND_PERSON_DEVICE`] rows' layout version: a row of another version (a later kit's) is
/// read as unknown, never reused. 2 since a writer's later connections go by ids of their own
/// (`lives.rs`): the same layout as 1, which an older kit wrote and this one still takes, so an
/// older kit never hands out a writer this one leased (it would mark no connection of its own).
const PERSON_ROW_VERSION: u8 = 2;
/// [`KIND_PERSON_DEVICE`] rows' length: kind, version, state, device tag (16), token, ended
/// token, ended version, ended time (8 each).
const PERSON_ROW_LEN: usize = 3 + 16 + 8 * 4;

/// One person-device writer's row (`client_kinds`, kind 2; person-writer reuse,
/// `Config::reuse_person_writers`): the device it belongs to (a keyed tag, never the host's
/// key), whether a lease holds it, and when the last lease that ended without a release ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct PersonWriterRow {
    /// A lease holds it (held, or parked when no connection does): only that lease's token
    /// takes it back. `false`: free for the same person and device.
    pub leased: bool,
    /// The device's tag: HMAC-SHA256 of the host's device key under the doc's hash key, first
    /// 16 bytes. A purge rotates the key, so tags written before it match nothing after it.
    pub device: [u8; 16],
    /// The lease's token while `leased` (0 when free).
    pub token: u64,
    /// The token of the last lease that ended without a release (0: none recorded).
    pub ended_token: u64,
    /// The doc's version when that lease ended: no change of that lease lands after it.
    pub ended_seq: Seq,
    /// When it ended (the host's clock), for the park expiry.
    pub ended_ms: u64,
    /// Retired: never let again, to any connection (a recovery, or an open whose writer
    /// incarnation rotated: `seq_floor.rs`'s `retire_reusable_writers`, a native doc's only; a
    /// standard doc's row has it from an older kit). The rest of the row
    /// stays, so a late reclaim of its last lease is still told when that lease ended.
    pub retired: bool,
}

impl PersonWriterRow {
    /// A row for `device`, leased with `token`.
    pub fn leased(device: [u8; 16], token: u64) -> Self {
        Self {
            leased: true,
            device,
            token,
            ..Self::default()
        }
    }
}

fn enc_person_row(r: &PersonWriterRow) -> [u8; PERSON_ROW_LEN] {
    let mut b = [0u8; PERSON_ROW_LEN];
    b[0] = KIND_PERSON_DEVICE;
    // the plant (N-1, `tools/n1/n1.sh node-retired`): as before connection ids, so an older kit hands
    // this one's writers out
    let before = crate::beta_plant::planted("person-row-as-before");
    b[1] = PERSON_ROW_VERSION - u8::from(before);
    // the state: bit 0 leased, bit 1 retired (a kit before the retired bit reads a row with
    // it set as unknown: never reused)
    // the plant (N-1, `tools/n1/n1.sh node-retired`): the retired bit dropped on write
    let retired = r.retired && !crate::beta_plant::planted("retired-bit-dropped");
    b[2] = u8::from(r.leased) | (u8::from(retired) << 1);
    b[3..19].copy_from_slice(&r.device);
    b[19..27].copy_from_slice(&r.token.to_le_bytes());
    b[27..35].copy_from_slice(&r.ended_token.to_le_bytes());
    b[35..43].copy_from_slice(&r.ended_seq.to_le_bytes());
    b[43..51].copy_from_slice(&r.ended_ms.to_le_bytes());
    b
}

/// A kind-2 row, or `None` for any other kind, another layout version or a damaged row (read
/// as unknown: never reused).
fn dec_person_row(b: &[u8]) -> Option<PersonWriterRow> {
    if b.len() != PERSON_ROW_LEN
        || b[0] != KIND_PERSON_DEVICE
        || !(1..=PERSON_ROW_VERSION).contains(&b[1])
    {
        return None;
    }
    let u = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().expect("8 bytes"));
    if b[2] > 3 {
        return None;
    }
    Some(PersonWriterRow {
        leased: b[2] & 1 == 1,
        retired: b[2] & 2 == 2,
        device: b[3..19].try_into().expect("16 bytes"),
        token: u(19),
        ended_token: u(27),
        ended_seq: u(35),
        ended_ms: u(43),
    })
}

/// Write person-writer rows in `w` (the transaction of a change, or a session close's): each
/// one's kind row, and its owner row when it has none (a row already there stays: a
/// participant purge may have renamed it).
fn put_person_writers_in(
    w: &redb::WriteTransaction,
    id: DocId,
    rows: &[(ClientId, String, PersonWriterRow)],
) -> Result<(), StoreError> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut owners = w.open_table(CLIENTS)?;
    let mut kinds = w.open_table(CLIENT_KINDS)?;
    for (client, owner, row) in rows {
        if owners.get((id, *client))?.is_none() {
            owners.insert((id, *client), owner.as_str())?;
        }
        kinds.insert((id, *client), enc_person_row(row).as_slice())?;
    }
    Ok(())
}

/// [`Additive::on_orphan`].
pub(super) type OnOrphan = fn(&redb::WriteTransaction, DocId) -> Result<(), StoreError>;

/// One additive per-doc table (added without a format bump): an older kit's doc delete erases
/// the tables it knows, so it leaves this one's rows, and every open removes them
/// ([`sweep_orphans`]). Every entry is in [`DOC_TABLES`] too.
#[derive(Clone, Copy)]
pub(super) struct Additive {
    pub rows: DocRows,
    /// What goes with a deleted doc's rows, run just before they are erased.
    pub on_orphan: Option<OnOrphan>,
}

/// The tables [`sweep_orphans`] walks at every open. A new additive per-doc table registers
/// here, with no sweep of its own.
pub(super) const ADDITIVE_TABLES: &[Additive] = &[
    Additive {
        rows: DocRows::Pair(CLIENT_KINDS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(live_copies::LIVE_COPIES),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(turns::CHANGE_TURNS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(turns::BLOB_TURNS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(verbs::CHANGE_VERBS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(verbs::BLOB_VERBS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(verb_logs::BLOB_VERB_LOGS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::One(live_carrier::LIVE_CARRIERS),
        on_orphan: Some(live_carrier::release_orphan),
    },
    Additive {
        rows: DocRows::Pair(live_carrier::VERSION_CARRIERS),
        on_orphan: Some(live_carrier::release_orphan_versions),
    },
    Additive {
        rows: DocRows::Pair(live_carrier::CARRIER_PAIRINGS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Named(blob_refs::DOC_BLOB_REFS),
        on_orphan: Some(blob_refs::release_orphan),
    },
    Additive {
        rows: DocRows::Pair(blob_struct::BLOB_STRUCT_KEYS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::One(blob_struct::BLOB_MINT_FLOOR),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(annot::ANNOT_THREADS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Clock(annot::ANNOT_COMMENTS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(annot::ANNOT_LOG),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Clock(annot::ANNOT_THREAD_LOG),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(annot::ANNOT_CHANGED),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(author_kinds::CHANGE_AUTHOR_KINDS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(author_kinds::DEMOTED_AUTHOR_KINDS),
        on_orphan: None,
    },
    Additive {
        rows: DocRows::Pair(demoted::DEMOTED_CHANGES),
        on_orphan: None,
    },
    // a pending engine switch's marker and parked rows (`engine_switch.rs`); the table goes with
    // its last row
    Additive {
        rows: DocRows::Pair(engine_switch::ENGINE_SWITCH),
        on_orphan: None,
    },
];

/// Remove the rows of docs that have been deleted from each of `tables`. Run by **every** open,
/// in its transaction, with no once-per-store marker: a marker set by one open says nothing
/// about an older kit that runs after it (a downgrade, then this build again), and an older kit
/// can't clear it. Cheap enough for that: per table, one seek and one doc lookup per doc holding
/// rows, never a row of the docs' other tables or a read of every row. Leaves a missing table
/// missing. As a delete does, it leaves the rows' old bytes in freed pages until they are
/// reused.
pub(super) fn sweep_orphans(
    w: &redb::WriteTransaction,
    tables: &[Additive],
) -> Result<(), StoreError> {
    use redb::TableHandle;
    #[cfg(any(test, feature = "differential"))]
    if crate::differential::client_mutant()
        == Some(crate::differential::ClientMutant::NoOrphanSweep)
    {
        return Ok(());
    }
    let walked = if planted_sweep_skips_table() {
        &tables[..tables.len().saturating_sub(1)]
    } else {
        tables
    };
    for table in walked {
        if !history::has_table(w, table.rows.name())? {
            continue;
        }
        // the plant `switch-table-not-additive`: the switch's table off the list
        if table.rows.name() == engine_switch::ENGINE_SWITCH.name()
            && engine_switch::sweep_skips_table()
        {
            continue;
        }
        let mut from: u64 = 0;
        while let Some(id) = table.rows.first_doc_from(w, from)? {
            if w.open_table(DOCS)?.get(id)?.is_none() {
                if let Some(f) = table.on_orphan {
                    f(w, id)?;
                }
                table.rows.erase(w, id)?;
            }
            let Some(after) = id.checked_add(1) else {
                break;
            };
            from = after;
        }
    }
    // a store with no pending engine switch holds no such table (`engine_switch.rs`)
    engine_switch::drop_table_if_empty(w)?;
    Ok(())
}

/// The planted fault [`crate::differential::BlobRefMutant::SweepSkipsTable`]: the sweep leaves
/// the last table on its list.
fn planted_sweep_skips_table() -> bool {
    plant_on!(
        crate::differential::blob_ref_mutant()
            == Some(crate::differential::BlobRefMutant::SweepSkipsTable)
    )
}

const VERSIONS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("versions");
const APPROVALS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("approvals");
const HOST: TableDefinition<(&str, &str), &[u8]> = TableDefinition::new("host");
/// Disk sync: `(doc, 0)` is the synced state, `(doc, 1)` a write-back in flight, `(doc, 2)`
/// what the doc is known to render as ([`Rendered`]; an added row: an older kit reads
/// slots 0 and 1 only, and moves, copies and deletes a doc's rows by range).
const SYNC: TableDefinition<(u64, u8), &[u8]> = TableDefinition::new("sync");
/// Doc → its hash key: the key of its keyed sync hashes (format 3). A purge replaces it.
const DOC_KEYS: TableDefinition<u64, &[u8]> = TableDefinition::new("doc_keys");
const SYNCED: u8 = 0;
const PENDING: u8 = 1;
const RENDERED: u8 = 2;

/// How a per-doc table is keyed: the doc id first, so a doc's rows are one key range.
#[derive(Clone, Copy)]
pub(super) enum DocRows {
    /// `doc` → record.
    One(TableDefinition<'static, u64, &'static [u8]>),
    /// `(doc, n)` → record.
    Pair(TableDefinition<'static, (u64, u64), &'static [u8]>),
    /// `(doc, client)` → owner (`clients`).
    Owner(TableDefinition<'static, (u64, u64), &'static str>),
    /// `(doc, slot)` → record (the sync tables).
    Slot(TableDefinition<'static, (u64, u8), &'static [u8]>),
    /// `(doc, client, clock)` → record.
    Clock(TableDefinition<'static, (u64, u64, u64), &'static [u8]>),
    /// `(doc, root, key, facet)` → write (`elem_writes`, format 6: a structured doc's last
    /// write per element facet).
    Elem(TableDefinition<'static, (u64, &'static str, &'static str, u8), &'static [u8]>),
    /// `(doc, name)` → record (`row_marks`, format 6: by row key).
    Named(TableDefinition<'static, (u64, &'static str), &'static [u8]>),
    /// `(doc, id bytes)` → record (`doc_chunks`, `doc_manifests`, format 8: by chunk or file
    /// id).
    Bytes(TableDefinition<'static, (u64, &'static [u8]), &'static [u8]>),
}

/// How a doc delete erases a per-doc table's rows of the doc.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Erase {
    /// The doc's key range, as is.
    Range,
    /// By `blob::delete_rows`, which first releases each blob version's reference on its
    /// blob (tier 0), and each reference the doc's values took (`doc_blob_refs`).
    Blob,
}

/// Every table keyed by doc id, with how a delete erases it (v0.9.7): the one list a doc
/// delete erases, a store rewrite copies and the delete tests check, so a per-doc table
/// added later is in all three or in none (and a rewrite refuses a table in no list).
/// Tables not keyed by doc are [`SHARED_TABLES`].
pub(super) const DOC_TABLES: &[(DocRows, Erase)] = &[
    (DocRows::One(DOCS), Erase::Range),
    (DocRows::One(SNAPSHOTS), Erase::Range),
    (DocRows::One(DOC_KEYS), Erase::Range),
    (DocRows::Pair(UPDATES), Erase::Range),
    (DocRows::Owner(CLIENTS), Erase::Range),
    (DocRows::Pair(CLIENT_KINDS), Erase::Range),
    (DocRows::Pair(VERSIONS), Erase::Range),
    (DocRows::Pair(APPROVALS), Erase::Range),
    (DocRows::Slot(SYNC), Erase::Range),
    (DocRows::Pair(history::CHANGES), Erase::Range),
    (DocRows::Pair(history::REVERTS), Erase::Range),
    (DocRows::Pair(history::REVERT_INDEX), Erase::Range),
    (DocRows::Pair(history::REVERT_CARRY), Erase::Range),
    (DocRows::One(history::REVERT_STATS), Erase::Range),
    (DocRows::Pair(history::AUTHORED), Erase::Range),
    (DocRows::Clock(history::CHANGE_CLOCKS), Erase::Range),
    (DocRows::Clock(history::PROVENANCE), Erase::Range),
    (DocRows::Elem(structured::ELEM_WRITES), Erase::Range),
    (DocRows::Named(structured::ROW_MARKS), Erase::Range),
    (DocRows::Named(structured::OVERWRITE_NOTES), Erase::Range),
    (DocRows::Pair(blob::BLOB_VERSIONS), Erase::Blob),
    (DocRows::Slot(blob::BLOB_SYNC), Erase::Blob),
    (DocRows::Pair(blob::BLOB_APPROVALS), Erase::Blob),
    (DocRows::Named(blob_refs::DOC_BLOB_REFS), Erase::Blob),
    (DocRows::Pair(blob_struct::BLOB_STRUCT_KEYS), Erase::Range),
    (DocRows::One(blob_struct::BLOB_MINT_FLOOR), Erase::Range),
    (DocRows::Pair(annot::ANNOT_THREADS), Erase::Range),
    (DocRows::Clock(annot::ANNOT_COMMENTS), Erase::Range),
    (DocRows::Pair(annot::ANNOT_LOG), Erase::Range),
    (DocRows::Clock(annot::ANNOT_THREAD_LOG), Erase::Range),
    (DocRows::Pair(annot::ANNOT_CHANGED), Erase::Range),
    (DocRows::Pair(live_copies::LIVE_COPIES), Erase::Range),
    (DocRows::Pair(turns::CHANGE_TURNS), Erase::Range),
    (DocRows::Pair(turns::BLOB_TURNS), Erase::Range),
    (DocRows::Pair(verbs::CHANGE_VERBS), Erase::Range),
    (DocRows::Pair(verbs::BLOB_VERBS), Erase::Range),
    (DocRows::Pair(verb_logs::BLOB_VERB_LOGS), Erase::Range),
    (DocRows::One(live_carrier::LIVE_CARRIERS), Erase::Blob),
    (DocRows::Pair(live_carrier::VERSION_CARRIERS), Erase::Blob),
    (DocRows::Pair(live_carrier::CARRIER_PAIRINGS), Erase::Range),
    (DocRows::Pair(demoted::DEMOTED_CHANGES), Erase::Range),
    (
        DocRows::Pair(author_kinds::CHANGE_AUTHOR_KINDS),
        Erase::Range,
    ),
    (
        DocRows::Pair(author_kinds::DEMOTED_AUTHOR_KINDS),
        Erase::Range,
    ),
    // a native doc's engine store (`native.rs`): written only by a build with the native engine
    (DocRows::Clock(native::NATIVE_RECORDS), Erase::Range),
    (DocRows::One(native::NATIVE_GENS), Erase::Range),
    // format 8's chunked versions (`chunks.rs`): erased by `blob::delete_rows`, after it has
    // told the doc's chunked versions from its whole-file ones
    (chunks::CHUNK_TABLES[0], Erase::Blob),
    (chunks::CHUNK_TABLES[1], Erase::Blob),
    (chunks::CHUNK_TABLES[2], Erase::Blob),
    (chunks::CHUNK_TABLES[3], Erase::Blob),
    (chunks::CHUNK_TABLES[4], Erase::Blob),
    // a pending engine switch's marker and the old engine's rows (`engine_switch.rs`): erased
    // with the doc, the table with its last row
    (DocRows::Pair(engine_switch::ENGINE_SWITCH), Erase::Range),
];

/// The tables not keyed by doc id: `meta` (the store's own), `paths` (key → doc: a delete
/// removes the doc's entry by its key), `host` (opaque to the kit), and the blob spaces and
/// blobs (per space). A rewrite copies them; a doc delete leaves them (but `paths`) alone.
pub(super) const SHARED_TABLES: &[&str] = &[
    "meta",
    // every store nonce of the store's engine stores (`native.rs`), kept after a doc's delete
    "native_nonces",
    "paths",
    "host",
    "blob_spaces",
    "blobs",
    "blob_struct",
];

impl DocRows {
    pub(super) fn name(&self) -> &str {
        use redb::TableHandle;
        match self {
            Self::One(t) => t.name(),
            Self::Pair(t) => t.name(),
            Self::Owner(t) => t.name(),
            Self::Slot(t) => t.name(),
            Self::Clock(t) => t.name(),
            Self::Elem(t) => t.name(),
            Self::Named(t) => t.name(),
            Self::Bytes(t) => t.name(),
        }
    }

    /// Erase doc `id`'s rows in `w`. A table the store doesn't have (a lazily created one,
    /// [`history::AUTHORED`], [`CLIENT_KINDS`]) has none, and stays absent.
    pub(super) fn erase(self, w: &redb::WriteTransaction, id: DocId) -> Result<(), StoreError> {
        if !history::has_table(w, self.name())? {
            return Ok(());
        }
        match self {
            Self::One(t) => {
                w.open_table(t)?.remove(id)?;
            }
            Self::Pair(t) => w
                .open_table(t)?
                .retain_in((id, 0)..=(id, u64::MAX), |_, _| false)?,
            Self::Owner(t) => w
                .open_table(t)?
                .retain_in((id, 0)..=(id, u64::MAX), |_, _| false)?,
            Self::Slot(t) => w
                .open_table(t)?
                .retain_in((id, 0)..=(id, u8::MAX), |_, _| false)?,
            Self::Clock(t) => w
                .open_table(t)?
                .retain_in((id, 0, 0)..=(id, u64::MAX, u64::MAX), |_, _| false)?,
            Self::Elem(t) => w
                .open_table(t)?
                .retain_in((id, "", "", 0u8)..(id + 1, "", "", 0u8), |_, _| false)?,
            Self::Named(t) => w
                .open_table(t)?
                .retain_in((id, "")..(id + 1, ""), |_, _| false)?,
            Self::Bytes(t) => w
                .open_table(t)?
                .retain_in((id, [].as_slice())..(id + 1, [].as_slice()), |_, _| false)?,
        }
        Ok(())
    }

    /// The first doc at or after `from` holding a row here (one seek).
    pub(super) fn first_doc_from(
        self,
        w: &redb::WriteTransaction,
        from: DocId,
    ) -> Result<Option<DocId>, StoreError> {
        Ok(match self {
            Self::One(t) => w
                .open_table(t)?
                .range(from..)?
                .next()
                .transpose()?
                .map(|(k, _)| k.value()),
            Self::Pair(t) => w
                .open_table(t)?
                .range((from, 0u64)..)?
                .next()
                .transpose()?
                .map(|(k, _)| k.value().0),
            Self::Owner(t) => w
                .open_table(t)?
                .range((from, 0u64)..)?
                .next()
                .transpose()?
                .map(|(k, _)| k.value().0),
            Self::Slot(t) => w
                .open_table(t)?
                .range((from, 0u8)..)?
                .next()
                .transpose()?
                .map(|(k, _)| k.value().0),
            Self::Clock(t) => w
                .open_table(t)?
                .range((from, 0u64, 0u64)..)?
                .next()
                .transpose()?
                .map(|(k, _)| k.value().0),
            Self::Elem(t) => w
                .open_table(t)?
                .range((from, "", "", 0u8)..)?
                .next()
                .transpose()?
                .map(|(k, _)| k.value().0),
            Self::Named(t) => w
                .open_table(t)?
                .range((from, "")..)?
                .next()
                .transpose()?
                .map(|(k, _)| k.value().0),
            Self::Bytes(t) => w
                .open_table(t)?
                .range((from, [].as_slice())..)?
                .next()
                .transpose()?
                .map(|(k, _)| k.value().0),
        })
    }

    /// Whether the table holds a row of doc `id` (the delete tests).
    #[cfg(test)]
    pub(super) fn holds(self, r: &redb::ReadTransaction, id: DocId) -> Result<bool, StoreError> {
        Ok(match self {
            Self::One(t) => r.open_table(t)?.get(id)?.is_some(),
            Self::Pair(t) => r
                .open_table(t)?
                .range((id, 0)..=(id, u64::MAX))?
                .next()
                .is_some(),
            Self::Owner(t) => r
                .open_table(t)?
                .range((id, 0)..=(id, u64::MAX))?
                .next()
                .is_some(),
            Self::Slot(t) => r
                .open_table(t)?
                .range((id, 0)..=(id, u8::MAX))?
                .next()
                .is_some(),
            Self::Clock(t) => r
                .open_table(t)?
                .range((id, 0, 0)..=(id, u64::MAX, u64::MAX))?
                .next()
                .is_some(),
            Self::Elem(t) => r
                .open_table(t)?
                .range((id, "", "", 0u8)..(id + 1, "", "", 0u8))?
                .next()
                .is_some(),
            Self::Named(t) => r
                .open_table(t)?
                .range((id, "")..(id + 1, ""))?
                .next()
                .is_some(),
            Self::Bytes(t) => r
                .open_table(t)?
                .range((id, [].as_slice())..(id + 1, [].as_slice()))?
                .next()
                .is_some(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    #[error("store: {0}")]
    Db(String),
    #[error("store is format {found}; this build reads up to {STORE_FORMAT_READ}")]
    Newer { found: u64 },
    /// A store stamped with a format no kit writes (format 7: declared for the native
    /// engine's stores and retired unwritten): refused at open, before anything reads it, and
    /// its bytes are left as they are. `MPC-E503` `store_corrupt`. Exit 6.
    #[error("store is format {found}, which no kit writes")]
    NeverWritten { found: u64 },
    /// A format-8 store whose required-features word names a feature this build doesn't know
    /// (`features.rs`): refused at open, before anything reads it, each unknown bit by name.
    /// `MPC-E502` `store_newer`. Exit 6.
    #[error("{}", features::unknown_features_message(*found, *unknown))]
    UnknownFeatures { found: u64, unknown: u64 },
    /// A format-8 store sets the native feature but holds no engine store: refused at open,
    /// before anything reads it, by every build (the delete of a store's last engine store
    /// clears the bit, so no kit leaves one). It is `MPC-E502` `store_newer` (details.features
    /// names `native`), the code a kit before per-doc refusal gives any store with the bit.
    /// Exit 6.
    #[error("store sets the native feature but holds no engine store: use the newer build")]
    NativeWithoutEngine,
    /// A store of a format this build reads but doesn't write can't be rewritten here: a
    /// rewrite would copy tables it doesn't know, or drop them. So [`DocStore::rewrite_file`],
    /// a purge (which rewrites the file), and an open that finds a rewrite a newer build left
    /// pending are refused before anything changes (v0.10.1). This build stamps every format
    /// it reads (up to [`STORE_FORMAT_READ`]), so no store reaches it now; the variant stays
    /// for a later build's. `MPC-E502` `store_newer`. Exit 6.
    #[error(
        "store is format {found}; this build reads it but rewrites only up to format \
         {STORE_FORMAT_READ}: use the newer build"
    )]
    RewriteNewer { found: u64 },
    /// A doc another engine wrote (its stamp is one this build's engine doesn't read, and
    /// not a tier-0 doc's): its rows can't all be known here, so deleting or purging it is
    /// refused, nothing changed (v0.10.1). `MPC-E520` `engine_mismatch`, as on open. Exit 6.
    #[error(
        "this doc was written by engine {stored} (format {stored_format}); this kit runs \
         engine {} (format {})",
        crate::engine::ENGINE_NAME,
        crate::engine::ENGINE_FORMAT
    )]
    ForeignEngine { stored: String, stored_format: u32 },
    /// A native doc, in a build without the native engine: that doc alone is refused (its
    /// load, delete and purge), nothing of it read or changed, while the store and its other
    /// docs work. A session gives it as [`crate::session::SessionError::NativeEngineMissing`].
    /// `MPC-E169` `native_engine_missing`. Exit 6.
    #[error(
        "this doc is on the native engine (format {stored_format}), which this build \
         doesn't have"
    )]
    NativeEngineMissing { stored: String, stored_format: u32 },
    /// A new engine store's nonce is one an engine store of this store already used (a doc's,
    /// kept after its delete): a nonce is never reused within one store, so two engine stores
    /// under the same keys never verify each other's records. Refused before anything is
    /// written, and at open for a store that holds two (`MPC-E522` `store_nonce_reused`).
    /// Exit 6.
    #[error(
        "the engine store's nonce is already doc {doc}'s in this store; a store nonce is \
         never reused, so nothing was written"
    )]
    NonceReused { doc: u64 },
    /// A native doc's purge is refused, with nothing written, while any live instance other
    /// than the purging one holds the doc open: that instance (another session's load of the
    /// doc, or a copy of its records) would still hold the purged content in memory (`MPC-E523`
    /// `purge_doc_open`). Exit 6.
    #[error(
        "doc {doc} is open in another live instance; a native doc is purged only while the \
         purging instance alone holds it, so nothing was written"
    )]
    PurgeDocOpen { doc: u64 },
    /// A native doc's cut asked while changes the doc took aren't committed yet (their records
    /// in its pending tail, or a pending purge): the cut would fold a change in without its log
    /// row, so it is refused before anything changes (`MPC-E524` `cut_pending_records`). Commit
    /// first, then cut. Exit 6.
    #[error(
        "doc {doc} holds {changes} changes not yet committed; a native doc is cut only once \
         its changes are in the store, so nothing was cut"
    )]
    CutPendingRecords { doc: u64, changes: u64 },
    /// A native doc's cut while any live instance other than the cutting one holds the doc
    /// open (another session's load of it, or a copy of its records): that instance reads the
    /// generation the cut replaces, so the cut is refused before anything is written
    /// (`MPC-E525` `cut_doc_open`). Exit 6.
    #[error(
        "doc {doc} is open in another live instance; a native doc is cut only while the \
         cutting instance alone holds it, so nothing was cut"
    )]
    CutDocOpen { doc: u64 },
    /// A native doc (its stamp is the native engine's) at a store format the vendored engine
    /// doesn't read: refused whole before any of its records is read. `MPC-E520`
    /// `engine_mismatch`, as another engine's doc; the details name the doc's format and the
    /// formats this build reads. Exit 6.
    #[error(
        "this doc was written by the native engine at store format {found}; this build reads \
         formats {oldest} to {newest}"
    )]
    NativeFormatUnread {
        stored: String,
        found: u32,
        oldest: u32,
        newest: u32,
    },
    /// A snapshot asked for a native doc ([`DocStore::compact`]), with the native engine: a
    /// native doc's state is its engine's records, never a snapshot, so nothing is written.
    /// `MPC-E520` `engine_mismatch` (a snapshot is the kit's own engine state, not the native
    /// engine's). Exit 6.
    #[error(
        "doc {doc} is on the native engine: its state is its engine's records, so it takes no \
         snapshot; nothing was written"
    )]
    NativeSnapshotRefused {
        doc: u64,
        stored: String,
        stored_format: u32,
    },
    /// A log entry of another engine than its doc's, given to a store write that logs it (an
    /// append, a commit, an import's create, a promotion): refused before anything is written,
    /// the log as it was. A native doc logs only native entries and every other doc only Yrs
    /// ones; a load refuses a log that mixes them as damage (`Corrupt("log entry engine")`), so
    /// the store never writes one. `entry` names the entry's engine. `MPC-E527`
    /// `entry_engine_refused` (a writer's bug, not a doc another build wrote). Exit 6.
    #[error(
        "a log entry of {entry} can't go in doc {doc}'s log: the doc is on engine {stored} \
         (format {stored_format}); nothing was written"
    )]
    EntryEngineRefused {
        doc: u64,
        entry: &'static str,
        stored: String,
        stored_format: u32,
    },
    /// A doc's metadata replaced with an engine stamp of the other entry engine (a native doc's,
    /// or every other doc's) while the doc holds rows of its own engine (log rows, or a
    /// snapshot): its log would then mix engines and its next load refuse it as damage, so
    /// nothing is written. Every write that replaces a doc's metadata checks it (`put_meta`, a
    /// disk commit, a write-back's synced state). `entry` names the engine of the doc's rows.
    /// `MPC-E527` `entry_engine_refused`. Exit 6.
    #[error(
        "doc {doc}'s log holds entries of {entry}; its engine stamp can't change to {asked} \
         (format {asked_format}) while they're there; nothing was written"
    )]
    EngineStampRefused {
        doc: u64,
        entry: &'static str,
        asked: String,
        asked_format: u32,
    },
    /// A structured doc's row marks can't be read (`row_marks` is missing): a base can't be
    /// vouched for, so a keyed write naming one is refused as expired (fail closed).
    #[error("doc {0}: the row marks are missing; read the doc again and retry")]
    MarksLost(u64),
    /// The store holds a table this kit doesn't know: data a newer kit added without a
    /// format bump. Reading and editing still work; a rewrite (and so a
    /// purge) is refused before anything changes (v0.9.5). In the error registry this is
    /// `MPC-E502` `store_newer`, with details `{table}`; its message is the guidance. Exit 6.
    #[error("{}", newer_data_guidance(table))]
    NewerData { table: String },
    #[error("store record is damaged: {0}")]
    Corrupt(&'static str),
    /// A revert record's root run holds a units or clock value over `u32::MAX`, which its
    /// stored layout (u32, unchanged since format 5) can't hold: the change is refused at
    /// encode, before anything is written, never stored truncated (v0.10.1). A Yrs doc
    /// never reaches it (Yrs clocks are u32). In the error registry this is `MPC-E501`
    /// `store_failed`. Exit 6.
    #[error("store: refused at encode: revert record clock {0} is over u32")]
    ClockOverflow(u64),
    #[error("no doc {0}")]
    NoDoc(DocId),
    #[error("path already has a doc: {0:?}")]
    KeyTaken(DocKey),
    #[error("no version {1} for doc {0}")]
    NoVersion(DocId, VersionId),
    /// Another opener holds the store: the store library's exclusive lock on the store file,
    /// held for a [`DocStore`]'s life and dropped by the OS when its process exits (however it
    /// ends). Refused before anything is read or written; [`DocStore::open_with_retry`]
    /// waits for it instead, up to a deadline.
    #[error("Another process has this document open: its store is held by another opener")]
    Locked,
    /// Grouped commits ([`CommitDurability::Grouped`]): a commit failed at the disk, and the
    /// store is being reopened at its durable state, with every live doc reloaded from it
    /// (`group.rs`). Until then nothing of the store is read or written, so no one acts on
    /// changes the reopen drops. `MPC-E526` `store_recovering`, exit 1: retry.
    #[error(
        "the store is recovering after a commit failed at the disk; retry: the doc is reloaded at \
         its durable state"
    )]
    Recovering,
    #[error("version {1} of doc {0} is named; retention never deletes named versions")]
    NamedVersion(DocId, VersionId),
    #[error("put_meta can't change a doc's key; use rekey")]
    KeyChange,
    #[error("no approval for change {1} of doc {0}")]
    NoApproval(DocId, Seq),
    #[error("doc {0}'s log moved under the session: expected position {1}, found {2}")]
    LogMoved(DocId, Seq, Seq),
    /// Tier 0: the space has no blob key (never used, or purged).
    #[error("no blob key for this space (never used, or purged)")]
    NoBlobSpace,
    /// Tier 0: no index row for this blob (hex id).
    #[error("no blob {0}")]
    NoBlob(String),
    /// A connection's edit names a blob (hex id) the doc's space doesn't hold, found in the
    /// change's own transaction: blob GC removed it after the session checked. Nothing is
    /// stored. `MPC-E720` `blob_ref_unknown`. Exit 4.
    #[error("no blob {0} in this doc's space")]
    BlobRefUnknown(String),
    /// Tier 0: version {1} of blob doc {0} is its current content and can't be deleted.
    #[error("version {1} of doc {0} is its current content")]
    CurrentVersion(DocId, VersionId),
    /// No randomness source for a new key (the OS generator: `/dev/urandom`, or `RtlGenRandom` on Windows).
    #[error("no randomness source: {0}")]
    NoRandom(String),
    /// Tier 0: version {1} of blob doc {0} was purged; its content is gone.
    #[error("version {1} of doc {0} was purged")]
    PurgedVersion(DocId, VersionId),
    /// A chunked write found, in its own transaction, that a chunk it reuses (or the doc's
    /// chunk key it chunked with) is gone: the whole write is refused, nothing referenced
    /// (fail closed). Write again. `MPC-E501` `store_failed`. Exit 6.
    #[error("a chunk this write reuses is gone; nothing was stored: write again")]
    ChunkGone,
    /// A purge reached a chunked version: this build doesn't purge chunked versions yet. The
    /// purge is refused before anything changes. `MPC-E501` `store_failed`. Exit 6.
    #[error("this build doesn't purge chunked versions; nothing was purged")]
    ChunkedPurge,
    /// An engine switch of doc `doc` while its last one is pending (`engine_switch.rs`: its
    /// marker row is there): refused before anything is written. A session gives it as
    /// [`crate::session::SessionError::EngineSwitchPending`]. `MPC-E193`
    /// `engine_switch_pending`. Exit 2.
    #[error(
        "doc {doc}'s last engine switch isn't confirmed yet: confirm it or revert it first; \
         nothing was written"
    )]
    SwitchPending { doc: u64 },
    /// A restore or revert of doc `doc`'s engine switch with none pending (no marker row):
    /// nothing is written. A session gives it as
    /// [`crate::session::SessionError::EngineSwitchNonePending`]. `MPC-E194`
    /// `engine_switch_none_pending`. Exit 2.
    #[error("doc {doc} has no engine switch to revert; nothing was written")]
    SwitchNonePending { doc: u64 },
    /// A restore or revert of doc `doc`'s engine switch whose old copy is on the native
    /// engine (`stored`, format `stored_format`), on a build without it: nothing is read or
    /// written (a confirm works here). A session gives it as
    /// [`crate::session::SessionError::EngineSwitchNeedsEngine`]. `MPC-E195`
    /// `engine_switch_needs_engine`. Exit 6.
    #[error(
        "doc {doc}'s old copy is on the native engine (format {stored_format}), which this \
         build doesn't have: it can't be reverted here; nothing was written"
    )]
    SwitchNeedsEngine {
        doc: u64,
        stored: String,
        stored_format: u32,
    },
    /// An engine switch of doc `doc` to the native engine on a store that had no native id
    /// salt when the switch made one for the doc's keys, and has one at its commit (another
    /// doc's first native open, or a parallel switch, made it meanwhile): the switch's
    /// transaction is dropped, nothing written. A session gives it as
    /// [`crate::session::SessionError::EngineSwitchBusy`]; the retry reads that salt.
    /// `MPC-E191` `engine_switch_busy`. Exit 1.
    #[error(
        "doc {doc}'s engine switch was refused: the store's native id salt was made while it \
         ran; switch again; nothing was written"
    )]
    SwitchSaltMade { doc: u64 },
}

/// Tables a newer kit adds without a format bump, with the kit that adds them (none known
/// now: v0.9.7's `authored`, listed here by v0.9.5, is this kit's own, in [`DOC_TABLES`]).
const FUTURE_TABLES: &[(&str, &str)] = &[];

/// [`StoreError::NewerData`]'s message: what holds the store, and what to upgrade to.
fn newer_data_guidance(table: &str) -> String {
    let kit = FUTURE_TABLES
        .iter()
        .find(|(t, _)| *t == table)
        .map_or_else(|| "a newer kit".to_owned(), |(_, v)| format!("kit ≥ {v}"));
    format!(
        "This store holds data from a newer kit (table \"{table}\"). Upgrade K2 to a version \
         with {kit} to purge or rewrite it; reading and editing still work."
    )
}

/// Disk sync: the doc state the file on disk corresponds to. Its text is the file's text
/// (decoded), so an outside edit can be diffed against it and merged into the live doc as a
/// change made from that state. Kept per doc so a restart can still merge correctly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SyncState {
    /// The keyed hash of the file's bytes (`hash::file_hash`, under the doc's key). Empty
    /// after a purge that couldn't read the file: it then matches nothing, so the file is
    /// read and compared with the replica's text on the next check. A format-2 store may
    /// hold a plain SHA-256 (32 bytes) until the file is next read.
    pub hash: Vec<u8>,
    /// Log position the file corresponds to.
    pub seq: Seq,
    /// Engine state whose text is the file's text.
    pub state: Vec<u8>,
}

/// Algorithm of a doc's hash key: 1 = HMAC-SHA256.
const ALG_HMAC_SHA256: u8 = 1;

fn enc_doc_key(k: &[u8; 32]) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u8(ALG_HMAC_SHA256).bytes(k);
    w.0
}

fn dec_doc_key(b: &[u8]) -> Result<[u8; 32], StoreError> {
    let mut r = R::new(b, "doc key");
    if r.u8()? != 1 || r.u8()? != ALG_HMAC_SHA256 {
        return Err(StoreError::Corrupt("doc key version"));
    }
    let k = r
        .bytes()?
        .try_into()
        .map_err(|_| StoreError::Corrupt("doc key"))?;
    r.end()?;
    Ok(k)
}

/// Test builds only: the plant `store-lock-untyped` (`MPC_STORE_PLANT`): the store library's
/// refusal of a second opener passed through untyped, as before it was typed.
#[cfg(test)]
fn lock_untyped() -> bool {
    std::env::var("MPC_STORE_PLANT").as_deref() == Ok("store-lock-untyped")
}

/// Outside test builds: nothing is planted.
#[cfg(not(test))]
fn lock_untyped() -> bool {
    false
}

/// Test builds only: the plant `retry-probe-then-open` (`MPC_STORE_PLANT`): the open with a wait
/// lets the store it found free go, then opens it again, as before (another opener can take it
/// in between).
#[cfg(test)]
fn probe_then_open() -> bool {
    std::env::var("MPC_STORE_PLANT").as_deref() == Ok("retry-probe-then-open")
}

/// Outside test builds: nothing is planted.
#[cfg(not(test))]
fn probe_then_open() -> bool {
    false
}

#[cfg(test)]
thread_local! {
    /// `set_open_gap_hook`'s hook, taken by the next `open_gap` on this thread.
    static OPEN_GAP_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test builds only: run `f` once, at the next `open_gap` on this thread (a rival opener
/// trying the store there, in `lock_tests.rs`).
#[cfg(test)]
fn set_open_gap_hook(f: impl FnOnce() + 'static) {
    OPEN_GAP_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

/// The point in [`DocStore::open_with_retry_with`] between finding the store free and setting
/// it up: a test's hook runs here (`set_open_gap_hook`); nothing outside test builds.
fn open_gap() {
    #[cfg(test)]
    if let Some(f) = OPEN_GAP_HOOK.with(|h| h.borrow_mut().take()) {
        f();
    }
}

/// A fresh random key.
pub(crate) fn fresh_key() -> Result<[u8; 32], StoreError> {
    crate::hash::random32().map_err(|e| StoreError::NoRandom(e.to_string()))
}

/// A write-back in flight as [`DocStore::set_pending_sync`] stored it (its encoded row).
#[derive(Debug)]
pub(crate) struct PendingSync(Vec<u8>);

/// Disk sync: what the doc is known to render as, so opening its file needn't render it to
/// compare: the doc at log position `seq`, with codec settings `codec` (spliced into the bytes
/// `hash` names, for a pack that keeps a carrier), renders as the bytes whose keyed hash is
/// `hash`. Recorded where the kit learns it (a write-back, which rendered the doc and wrote
/// it; an open that rendered it to compare; a carrier pack's import); a fact about a log
/// position, so it stays true however the sync point moves after (a purge, which rewrites the
/// log, replaces the hash key: the old hash then names nothing). An older kit leaves it as it
/// was; a reader compares it with the synced state and renders when they differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rendered {
    pub seq: Seq,
    pub hash: Vec<u8>,
    pub codec: Vec<u8>,
}

/// [`Rendered`], record version 1: `u8 1 | u64 seq | bytes hash | bytes codec`.
fn enc_rendered(x: &Rendered) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u64(x.seq).bytes(&x.hash).bytes(&x.codec);
    w.0
}

/// A [`Rendered`] row; `None` for one this kit can't read (a newer record: no fact).
fn dec_rendered(b: &[u8]) -> Option<Rendered> {
    let mut r = R::new(b, "rendered");
    if r.u8().ok()? != 1 {
        return None;
    }
    let x = Rendered {
        seq: r.u64().ok()?,
        hash: r.bytes().ok()?,
        codec: r.bytes().ok()?,
    };
    r.end().ok()?;
    Some(x)
}

/// A write-back's [`Rendered`] fact: the doc at the synced position renders as the bytes it
/// wrote (`meta`'s synced hash), with `meta`'s codec settings.
fn rendered_of(meta: &DocMeta) -> Option<Rendered> {
    meta.synced_hash.as_ref().map(|h| Rendered {
        seq: meta.synced_seq,
        hash: h.clone(),
        codec: meta.codec.clone(),
    })
}

fn enc_sync(s: &SyncState) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).bytes(&s.hash).u64(s.seq).bytes(&s.state);
    w.0
}

fn dec_sync(b: &[u8]) -> Result<SyncState, StoreError> {
    let mut r = R::new(b, "sync state");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("sync state version"));
    }
    let s = SyncState {
        hash: r.bytes()?,
        seq: r.u64()?,
        state: r.bytes()?,
    };
    r.end()?;
    Ok(s)
}

macro_rules! db_err {
    ($($t:ty),*) => {$(impl From<$t> for StoreError { fn from(e: $t) -> Self { StoreError::Db(e.to_string()) } })*};
}
db_err!(
    redb::Error,
    redb::DatabaseError,
    redb::TransactionError,
    redb::TableError,
    redb::StorageError,
    redb::CommitError
);

/// Where a doc lives: an opaque space (e.g. a workspace id) and a normalised relative path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DocKey {
    pub space: String,
    pub path: String,
}

impl DocKey {
    fn index(&self) -> String {
        format!("{}\u{0}{}", self.space, self.path)
    }
}

/// Per-doc metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocMeta {
    pub key: DocKey,
    /// The pack's schema name (e.g. "markdown").
    pub pack: String,
    /// Engine identity and its encoding version, e.g. "yrs-0.28" / 2 (v2 updates). A session
    /// loads the doc only when the engine's family (the name up to its first `-`) and the
    /// format are its own, or the name is empty (unstamped); otherwise
    /// `SessionError::EngineMismatch` (v0.10.1).
    pub engine: String,
    pub engine_format: u32,
    /// The pack codec's own settings for this file (e.g. BOM and line endings), opaque here.
    pub codec: Vec<u8>,
    pub created_ms: u64,
    /// Disk sync: the keyed hash (HMAC-SHA256 under the doc's own key, never a plain content
    /// hash; format 3) of the bytes last written to or read from the file, and the log
    /// position they correspond to. Opaque to hosts; meaningless after a purge rotates the
    /// key.
    pub synced_hash: Option<Vec<u8>>,
    pub synced_seq: Seq,
    /// Why live editing is off for this doc, if it is.
    pub declined: Option<String>,
}

/// One logged change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// Participant reference (opaque to the kit; the host's stable id for who it was).
    pub author: String,
    pub client: ClientId,
    pub at_ms: u64,
    /// Surface it came through, e.g. "cli", "tab", "app", "disk", "restore".
    pub via: String,
    /// The change itself: a Yrs update (kit-made), or a reference to a native engine
    /// change. Every entry of a doc's log is of its doc's engine: [`DocStore::load`]
    /// refuses a log that mixes them.
    pub body: EntryBody,
    /// The person an assistant agent made this change for (`author` is the agent). An
    /// entry with this set gets a `Pending` [`Approval`] in the same transaction it is
    /// appended in. Record version 2; version-1 records decode with `None`.
    pub on_behalf_of: Option<String>,
}

impl LogEntry {
    /// An entry holding a Yrs update (`body` is [`EntryBody::Yrs`]): every entry a doc on
    /// Yrs logs.
    pub fn yrs(
        author: String,
        client: ClientId,
        at_ms: u64,
        via: String,
        update: Vec<u8>,
        on_behalf_of: Option<String>,
    ) -> Self {
        Self {
            author,
            client,
            at_ms,
            via,
            body: EntryBody::Yrs(update),
            on_behalf_of,
        }
    }
}

/// What a [`LogEntry`] holds of its change, by the doc's engine.
///
/// A [`EntryBody::Native`] body has no bytes: the change's content is the native engine's
/// own record, so the only update bytes an entry ever gives are a [`EntryBody::Yrs`] body's,
/// and a replay takes them only through [`Loaded::yrs_updates`]. A native body can't be
/// handed to a byte path:
///
/// ```compile_fail,E0308
/// use k2_mpc_base::store::{EntryBody, LogEntry, NativeRef};
/// fn replay(_update: &[u8]) {}
/// let e = LogEntry {
///     author: "p".into(), client: 7, at_ms: 0, via: "cli".into(),
///     body: EntryBody::Native(NativeRef { at: 1 }), on_behalf_of: None,
/// };
/// if let EntryBody::Native(r) = &e.body {
///     replay(r); // a NativeRef is not bytes
/// }
/// ```
///
/// Its twin through the Yrs arm compiles, so the one above fails for the reason it states:
///
/// ```
/// use k2_mpc_base::store::{EntryBody, LogEntry};
/// fn replay(_update: &[u8]) {}
/// let e = LogEntry::yrs("p".into(), 7, 0, "cli".into(), vec![1, 2], None);
/// if let EntryBody::Yrs(u) = &e.body {
///     replay(u);
/// }
/// ```
///
/// Nor does a native body convert to bytes:
///
/// ```compile_fail,E0277
/// use k2_mpc_base::store::NativeRef;
/// let r = NativeRef { at: 1 };
/// let _bytes: Vec<u8> = r.into();
/// ```
///
/// ```
/// use k2_mpc_base::store::NativeRef;
/// let r = NativeRef { at: 1 };
/// let _at: u64 = r.at;
/// ```
///
/// The entry's old `update` field is gone, so a reader written against it doesn't build:
///
/// ```compile_fail,E0609
/// use k2_mpc_base::store::LogEntry;
/// let e = LogEntry::yrs("p".into(), 7, 0, "cli".into(), vec![1, 2], None);
/// let _ = e.update.len();
/// ```
///
/// ```
/// use k2_mpc_base::store::LogEntry;
/// let e = LogEntry::yrs("p".into(), 7, 0, "cli".into(), vec![1, 2], None);
/// assert_eq!(e.body.yrs_len(), 2);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryBody {
    /// A doc on Yrs: the change's update (kit-made bytes). Empty for an entry a purge
    /// redacted (its byte length is kept beside it).
    Yrs(Vec<u8>),
    /// A doc on the native engine: the change, by its apply position. No bytes: the
    /// content is the engine's record.
    Native(NativeRef),
}

impl EntryBody {
    /// The Yrs update's length in bytes; 0 for a native body (its content is the engine's
    /// record, not the kit's log).
    pub fn yrs_len(&self) -> u64 {
        match self {
            EntryBody::Yrs(u) => u.len() as u64,
            EntryBody::Native(_) => 0,
        }
    }
}

/// A native engine change, named by its apply position: strictly increasing per doc, one per
/// change, and the same in every generation of the doc's records (a cut moves records, never
/// positions). It gives no bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NativeRef {
    /// The change's apply position.
    pub at: u64,
}

/// Where an on-behalf change stands with the person it was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApprovalState {
    Pending,
    Approved,
    Declined,
}

impl ApprovalState {
    fn from_u8(v: u8) -> Result<Self, StoreError> {
        Ok(match v {
            0 => Self::Pending,
            1 => Self::Approved,
            2 => Self::Declined,
            _ => return Err(StoreError::Corrupt("approval state")),
        })
    }
    fn to_u8(self) -> u8 {
        match self {
            Self::Pending => 0,
            Self::Approved => 1,
            Self::Declined => 2,
        }
    }
}

/// The approval record of one on-behalf change, keyed `(doc, seq)`. It survives compaction
/// (the log entry may not).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Approval {
    pub state: ApprovalState,
    /// Who settled it (always the `on_behalf_of` person); `None` while pending.
    pub by: Option<String>,
    /// When it was settled, on the host's clock; `None` while pending.
    pub at_ms: Option<u64>,
    /// The agent that made the change.
    pub author: String,
    /// The person it was made for: the only one who may settle it.
    pub on_behalf_of: String,
}

impl Approval {
    /// A new pending approval for a change by `author` on behalf of `on_behalf_of`.
    pub fn pending(author: impl Into<String>, on_behalf_of: impl Into<String>) -> Self {
        Self {
            state: ApprovalState::Pending,
            by: None,
            at_ms: None,
            author: author.into(),
            on_behalf_of: on_behalf_of.into(),
        }
    }

    /// This approval settled as `state` by `by` at `at_ms`.
    pub fn settled(&self, state: ApprovalState, by: impl Into<String>, at_ms: u64) -> Self {
        Self {
            state,
            by: Some(by.into()),
            at_ms: Some(at_ms),
            ..self.clone()
        }
    }
}

/// One write in [`DocStore::host_batch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOp<'a> {
    Put {
        ns: &'a str,
        key: &'a str,
        value: &'a [u8],
    },
    Delete {
        ns: &'a str,
        key: &'a str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionReason {
    Import = 1,
    Idle = 2,
    BeforeExternal = 3,
    External = 4,
    BeforeAgent = 5,
    BeforeRestore = 6,
    Named = 7,
    /// Cut by `rows drop-deleted` just before it removes deleted rows and columns: its cell map
    /// still holds their cells (a version's lists hold live elements only).
    BeforeDrop = 8,
}

impl VersionReason {
    fn from_u8(v: u8) -> Result<Self, StoreError> {
        Ok(match v {
            1 => Self::Import,
            2 => Self::Idle,
            3 => Self::BeforeExternal,
            4 => Self::External,
            5 => Self::BeforeAgent,
            6 => Self::BeforeRestore,
            7 => Self::Named,
            8 => Self::BeforeDrop,
            _ => return Err(StoreError::Corrupt("version reason")),
        })
    }
}

/// A whole-doc checkpoint, engine-neutral.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// Log position this version reflects.
    pub seq: Seq,
    pub at_ms: u64,
    pub reason: VersionReason,
    pub name: Option<String>,
    /// Participants whose changes are in this version since the previous one.
    pub authors: Vec<String>,
    pub content: Vec<(String, Neutral)>,
    /// The codec settings when it was cut (a structured doc's dialect can change through
    /// outside edits; format 6). `None` for a text doc's version, which never stored them.
    pub codec: Option<Vec<u8>>,
}

/// What a session needs to rebuild a doc: the latest snapshot and the log after it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Loaded {
    pub snapshot: Option<(Seq, Vec<u8>)>,
    pub updates: Vec<(Seq, LogEntry)>,
}

impl Loaded {
    /// The log's Yrs updates, in order: what a Yrs replay applies, and its only way to the
    /// log's bytes. All or nothing: any native entry is `Corrupt("log entry engine")`
    /// before a single update is given (a native doc loads from its engine's records, never
    /// by a Yrs replay).
    pub fn yrs_updates(&self) -> Result<Vec<&[u8]>, StoreError> {
        #[cfg(test)]
        if plant::planted(plant::EntryPlant::NativeViaYrsReplay) {
            // the plant: a native entry is skipped instead of refused
            return Ok(self
                .updates
                .iter()
                .filter_map(|(_, e)| match &e.body {
                    EntryBody::Yrs(u) => Some(u.as_slice()),
                    EntryBody::Native(_) => None,
                })
                .collect());
        }
        self.updates
            .iter()
            .map(|(_, e)| match &e.body {
                EntryBody::Yrs(u) => Ok(u.as_slice()),
                EntryBody::Native(_) => Err(StoreError::Corrupt(LOG_ENTRY_ENGINE)),
            })
            .collect()
    }
}

/// The plant `native-stamp-not-owned` (test builds only): a native doc refused as another
/// engine's, as before a native doc could be deleted.
#[cfg(all(test, feature = "native"))]
fn native_not_owned(meta: &DocMeta) -> bool {
    native::planted(native::NativePlant::NativeStampNotOwned)
        && crate::engine::native_stamp(&meta.engine)
}

/// The corruption a log entry of another engine than its doc's is (a mixed log).
pub(crate) const LOG_ENTRY_ENGINE: &str = "log entry engine";

/// The engine a doc's log entries are of, by its stamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryEngine {
    Yrs,
    /// A native doc's (feature `native`: its stamp is the native engine's).
    #[cfg_attr(not(test), allow(dead_code))]
    Native,
}

impl EntryEngine {
    /// The engine of the entries of a doc stamped as `meta` is: a doc this build owns
    /// ([`DocStore::check_owned`]: Yrs's, an unstamped one, or a tier-0 one) logs Yrs
    /// entries. Another engine's doc is refused whole ([`StoreError::ForeignEngine`]),
    /// before any of its entries is decoded.
    /// With the native engine, a native doc logs native entries, at a store format the
    /// vendored engine reads ([`crate::engine::NATIVE_FORMATS_READ`]), else
    /// [`StoreError::NativeFormatUnread`].
    pub(crate) fn of(meta: &DocMeta) -> Result<Self, StoreError> {
        #[cfg(feature = "native")]
        if crate::engine::native_stamp(&meta.engine) {
            let (oldest, newest) = crate::engine::NATIVE_FORMATS_READ;
            #[cfg(test)]
            let unchecked = native::planted(native::NativePlant::RangeUnchecked);
            #[cfg(not(test))]
            let unchecked = false;
            if !unchecked && !(oldest..=newest).contains(&meta.engine_format) {
                return Err(StoreError::NativeFormatUnread {
                    stored: meta.engine.clone(),
                    found: meta.engine_format,
                    oldest,
                    newest,
                });
            }
            return Ok(EntryEngine::Native);
        }
        DocStore::check_owned(meta)?;
        Ok(EntryEngine::Yrs)
    }

    /// `Corrupt("log entry engine")` unless `body` is of this engine.
    pub(crate) fn check(self, body: &EntryBody) -> Result<(), StoreError> {
        match (self, body) {
            (EntryEngine::Yrs, EntryBody::Yrs(_)) | (EntryEngine::Native, EntryBody::Native(_)) => {
                Ok(())
            }
            _ => Err(StoreError::Corrupt(LOG_ENTRY_ENGINE)),
        }
    }

    /// The engine of the entries a write may add to the log of a doc stamped as `meta` is: a
    /// native doc's are native, every other doc's Yrs (whether this build may load the doc
    /// stays its load's question). Without the native engine, a native doc is refused whole
    /// ([`StoreError::NativeEngineMissing`]), as its load, delete and purge are.
    pub(crate) fn of_write(meta: &DocMeta) -> Result<Self, StoreError> {
        if crate::engine::native_stamp(&meta.engine) {
            #[cfg(not(feature = "native"))]
            return Err(StoreError::NativeEngineMissing {
                stored: meta.engine.clone(),
                stored_format: meta.engine_format,
            });
            #[cfg(feature = "native")]
            return Ok(EntryEngine::Native);
        }
        Ok(EntryEngine::Yrs)
    }

    /// [`StoreError::EntryEngineRefused`] unless `body`, to be written to doc `id`'s log (its
    /// stamp `meta`), is of this engine. The plant `append-engine-check-skipped` (test builds
    /// only) lets any entry through, as before the store checked it.
    fn check_write(self, id: DocId, meta: &DocMeta, body: &EntryBody) -> Result<(), StoreError> {
        if self.check(body).is_ok() || crate::beta_plant::planted("append-engine-check-skipped") {
            return Ok(());
        }
        Err(StoreError::EntryEngineRefused {
            doc: id,
            entry: match body {
                EntryBody::Yrs(_) => "Yrs",
                EntryBody::Native(_) => "the native engine",
            },
            stored: meta.engine.clone(),
            stored_format: meta.engine_format,
        })
    }
}

pub struct DocStore {
    /// Every transaction holds a read guard for its whole life; [`DocStore::rewrite_file`]
    /// takes the write guard to swap in the rewritten file, so no transaction ever spans
    /// the swap.
    db: RwLock<Database>,
    path: PathBuf,
    /// What the store was opened with ([`DocStore::open_with`]); a rewrite's fresh file is
    /// opened with it too. Its commit durability is the open's: the one in effect is
    /// `commit_now`.
    settings: StoreSettings,
    /// When the store's commits reach the disk now ([`DocStore::set_commit_durability`]).
    /// Changed only by a commit holding `commit_gate`, so every write transaction runs under one
    /// setting from its begin to its commit.
    commit_now: RwLock<CommitDurability>,
    /// The store's writer turn: held by every write transaction ([`Wtx`]) from before it asks
    /// the store library for its one writer until it commits or drops; a change of `commit_now`
    /// holds it too, through its own commit, so no transaction begins between that commit and
    /// the change. Every waiting write's wait is bounded, and a person's (or the tick's) goes
    /// ahead of agents' (`fair.rs`): the store library's own writer lock lets in whoever takes it
    /// first, so a flood of writers on other docs could pass over one doc's writer without
    /// bound; under the turn it is only ever asked by one.
    commit_gate: crate::fair::FairMutex<()>,
    /// What the store keeps of the [`crate::blob::BlobStore`] over it, if one is open: its
    /// folder (where a chunked version's manifest is read when the store drops it), its lock
    /// and its writes' waiting marks (`chunks.rs`).
    blob_link: std::sync::Mutex<Option<chunks::BlobLink>>,
    /// The native docs live instances hold open: each one's [`native::OpenMark`], shared by
    /// every record source over the doc's engine store (`native_purge.rs`).
    #[cfg(feature = "native")]
    native_open: native::OpenDocs,
    /// The store's writer incarnation, taken at the open (`incarnation.rs`): `None` for a
    /// store opened read-only (a newer format), which records nothing.
    #[cfg(feature = "native")]
    incarnation: std::sync::Mutex<Option<Incarnation>>,
    /// Test builds only: the next drop skips the clean close, as an abrupt stop would
    /// ([`DocStore::drop_unclean_for_tests`]).
    #[cfg(all(test, feature = "native"))]
    unclean_drop: std::sync::atomic::AtomicBool,
    /// Commits skip the sync to disk ([`DocStore::unsynced_for_tests`]).
    #[cfg(any(feature = "conformance", feature = "differential"))]
    unsynced: std::sync::atomic::AtomicBool,
    /// Test builds: how a store on a test storage layer opens its database again
    /// ([`DocStore::open_on_backend_for_tests`], [`DocStore::reopen_in_place`]).
    #[cfg(test)]
    reopen_backend: Option<ReopenBackend>,
    /// The commits made since the open, how many are durable ([`DocStore::commits`]), and the
    /// group not yet durable (`group.rs`).
    commit_count: group::Commits,
    /// The last recovery after a lost group, at the open or in place (`seq_floor.rs`).
    recovered: std::sync::Mutex<Option<seq_floor::Recovered>>,
    /// Test builds: docs' mint floors kept here, never in the store, under the planted fault
    /// `floor-not-persisted` (`blob_struct.rs`).
    #[cfg(any(test, feature = "differential"))]
    floor_mem: std::sync::Mutex<std::collections::HashMap<DocId, u64>>,
}

/// A clean close: the group not yet durable is made durable (grouped commits, `group.rs`), and
/// (feature `native`) the writer incarnation's open mark is cleared in that same commit, so the
/// next open keeps the incarnation (it finds the store closed cleanly). Best effort: a close
/// that can't write leaves the mark set, and the next open rotates (the safe direction).
impl Drop for DocStore {
    fn drop(&mut self) {
        #[cfg(all(test, feature = "native"))]
        if self.unclean_drop.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let grouped = matches!(self.commit_durability(), CommitDurability::Grouped { .. });
        #[cfg(feature = "native")]
        let inc = self.incarnation().is_some();
        #[cfg(not(feature = "native"))]
        let inc = false;
        if !inc && !grouped {
            let _ = self.flush();
            return;
        }
        if let Ok(mut w) = self.begin_write_durable() {
            // The close commit saves the store library's allocator state (redb's quick repair),
            // so redb's own drop finds it current and commits nothing. Without it, redb 2.6.4's
            // `Database::drop` makes one more commit to save that state
            // (`ensure_allocator_state_table`, db.rs:1050-1078): a value sized by the region's
            // capacity, not the file (a 1 MiB block), which after this commit found no free
            // block, so a small store's file swung by 1-2 MiB at every open and close.
            w.tx.set_quick_repair(true);
            #[cfg(feature = "native")]
            let closed = !inc || incarnation::close(&w).is_ok();
            #[cfg(not(feature = "native"))]
            let closed = true;
            if closed && (!grouped || seq_floor::close(&w).is_ok()) {
                let _committed = w.commit().is_ok();
                #[cfg(test)]
                if _committed {
                    AFTER_CLOSE_COMMIT.with(|h| {
                        if let Some(f) = h.take() {
                            f()
                        }
                    });
                }
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Test builds only: run once on this thread right after a close's commit, before the
    /// store library's own drop (a native-mode row: the disk's image at that point, as a
    /// sudden power loss there leaves it).
    pub(crate) static AFTER_CLOSE_COMMIT: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::Cell::new(None) };
}

/// A write transaction with the store's read guard held until it commits or drops.
pub(crate) struct Wtx<'a> {
    tx: redb::WriteTransaction,
    _g: RwLockReadGuard<'a, Database>,
    count: &'a group::Commits,
    /// This commit waits for the disk (every one at `Immediate`; grouped, the group's last).
    durable: bool,
    /// The host's clock when it began (grouped commits).
    now: Option<u64>,
    /// The store groups its commits (a failure at the disk then loses the group: `group.rs`).
    grouped: bool,
    /// The store's writer turn; the store's durability can't change while this transaction
    /// lives (`commit_gate`). Declared after `tx`, so the store library's writer is let go
    /// before the turn passes on.
    gate: crate::fair::FairGuard<'a, ()>,
}

/// Test builds: a test storage layer's database opened again ([`DocStore::reopen_in_place`]).
#[cfg(test)]
type ReopenBackend =
    Box<dyn Fn(&StoreSettings) -> Result<Database, redb::DatabaseError> + Send + Sync>;

/// A failure at the disk, now or at an earlier call (the store library then refuses every
/// call): what makes a grouped store wait to be reopened (`group.rs`).
fn io_failed(e: &redb::StorageError) -> bool {
    matches!(
        e,
        redb::StorageError::Io(_) | redb::StorageError::PreviousIo
    )
}

impl Wtx<'_> {
    pub(crate) fn commit(self) -> Result<(), redb::CommitError> {
        self.commit_then(|| {})
    }

    /// [`Wtx::commit`], and once it succeeded `then`, before any other transaction begins (the
    /// store's `commit_gate` is still held): how a durability change takes effect.
    fn commit_then(self, then: impl FnOnce()) -> Result<(), redb::CommitError> {
        let Wtx {
            mut tx,
            _g,
            count,
            mut durable,
            now,
            grouped,
            gate,
        } = self;
        // a doc's seq floor raised in this commit: on disk before a version past it is issued
        // (`seq_floor.rs`)
        if count.take_floor_raised() && !durable {
            tx.set_durability(redb::Durability::Immediate);
            durable = true;
        }
        let out = match tx.commit() {
            Ok(()) => {
                count.committed(durable, now);
                then();
                Ok(())
            }
            Err(e) => {
                if grouped && matches!(&e, redb::CommitError::Storage(s) if io_failed(s)) {
                    count.fail();
                }
                Err(e)
            }
        };
        drop(gate);
        out
    }
}

impl std::ops::Deref for Wtx<'_> {
    type Target = redb::WriteTransaction;
    fn deref(&self) -> &redb::WriteTransaction {
        &self.tx
    }
}

/// A read transaction with the store's read guard held.
pub(crate) struct Rtx<'a> {
    tx: redb::ReadTransaction,
    _g: RwLockReadGuard<'a, Database>,
}

impl std::ops::Deref for Rtx<'_> {
    type Target = redb::ReadTransaction;
    fn deref(&self) -> &redb::ReadTransaction {
        &self.tx
    }
}

fn enc_meta(m: &DocMeta) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1)
        .str(&m.key.space)
        .str(&m.key.path)
        .str(&m.pack)
        .str(&m.engine)
        .u32(m.engine_format)
        .bytes(&m.codec)
        .u64(m.created_ms)
        .opt_bytes(m.synced_hash.as_deref())
        .u64(m.synced_seq)
        .opt_str(m.declined.as_deref());
    w.0
}

fn dec_meta(b: &[u8]) -> Result<DocMeta, StoreError> {
    let mut r = R::new(b, "doc meta");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("doc meta version"));
    }
    let m = DocMeta {
        key: DocKey {
            space: r.str()?,
            path: r.str()?,
        },
        pack: r.str()?,
        engine: r.str()?,
        engine_format: r.u32()?,
        codec: r.bytes()?,
        created_ms: r.u64()?,
        synced_hash: r.opt_bytes()?,
        synced_seq: r.u64()?,
        declined: r.opt_str()?,
    };
    r.end()?;
    Ok(m)
}

/// Log record version 3 (a Yrs entry): version 2 with the update either present (`0`, its
/// bytes) or purged (`1`, its byte length only: the `redacted {byte length}`). Every
/// Yrs entry is written as version 3, byte for byte as before native entries existed, so a
/// store with no native doc is unchanged.
///
/// Log record version 4 (a native entry): `u8 4 | str author | u64 client | u64 at_ms |
/// str via | u8 2 | u64 at | opt_str on_behalf_of`. Body tag 2 is the change's apply
/// position ([`NativeRef`]); version 4 carries no other tag and versions 1-3 never carry it.
fn enc_entry(e: &LogEntry) -> Vec<u8> {
    enc_entry_as(e, None)
}

/// [`enc_entry`], or (`redacted: Some(n)`) the entry's metadata with `redacted {n}` in place
/// of its update. A native entry holds no content, so it is never redacted: `redacted` is
/// `None` for it.
fn enc_entry_as(e: &LogEntry, redacted: Option<u64>) -> Vec<u8> {
    #[cfg(test)]
    if plant::planted(plant::EntryPlant::YrsAsVersion4) {
        if let EntryBody::Yrs(u) = &e.body {
            // the plant: a Yrs entry written as version 4 (its update's length as the position)
            let body = EntryBody::Native(NativeRef { at: u.len() as u64 });
            return enc_entry_as(&LogEntry { body, ..e.clone() }, None);
        }
    }
    debug_assert!(
        matches!(e.body, EntryBody::Yrs(_)) || redacted.is_none(),
        "a native entry is never redacted"
    );
    let mut w = W::default();
    w.u8(match e.body {
        EntryBody::Yrs(_) => 3,
        EntryBody::Native(_) => 4,
    })
    .str(&e.author)
    .u64(e.client)
    .u64(e.at_ms)
    .str(&e.via);
    match (&e.body, redacted) {
        (EntryBody::Yrs(u), None) => w.u8(0).bytes(u),
        (EntryBody::Yrs(_), Some(n)) => w.u8(1).u64(n),
        (EntryBody::Native(r), _) => w.u8(2).u64(r.at),
    };
    w.opt_str(e.on_behalf_of.as_deref());
    w.0
}

/// Decodes log records version 1 to 4. A purged entry decodes with an empty update.
#[cfg(test)]
fn dec_entry(b: &[u8]) -> Result<LogEntry, StoreError> {
    Ok(dec_entry_full(b)?.0)
}

/// The entry, and the purged update's byte length when it was purged.
fn dec_entry_full(b: &[u8]) -> Result<(LogEntry, Option<u64>), StoreError> {
    let mut r = R::new(b, "log entry");
    let v = r.u8()?;
    if !(1..=4).contains(&v) {
        return Err(StoreError::Corrupt("log entry version"));
    }
    let (author, client, at_ms, via) = (r.str()?, r.u64()?, r.u64()?, r.str()?);
    let (body, redacted) = match (v, if v < 3 { None } else { Some(r.u8()?) }) {
        (1 | 2, None) => (EntryBody::Yrs(r.bytes()?), None),
        (3, Some(0)) => (EntryBody::Yrs(r.bytes()?), None),
        (3, Some(1)) => (EntryBody::Yrs(Vec::new()), Some(r.u64()?)),
        (4, Some(2)) => (EntryBody::Native(NativeRef { at: r.u64()? }), None),
        _ => return Err(StoreError::Corrupt("log entry")),
    };
    let e = LogEntry {
        author,
        client,
        at_ms,
        via,
        body,
        on_behalf_of: if v >= 2 { r.opt_str()? } else { None },
    };
    r.end()?;
    Ok((e, redacted))
}

fn enc_approval(a: &Approval) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1)
        .u8(a.state.to_u8())
        .opt_str(a.by.as_deref())
        .u8(u8::from(a.at_ms.is_some()))
        .u64(a.at_ms.unwrap_or(0))
        .str(&a.author)
        .str(&a.on_behalf_of);
    w.0
}

fn dec_approval(b: &[u8]) -> Result<Approval, StoreError> {
    let mut r = R::new(b, "approval");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("approval version"));
    }
    let state = ApprovalState::from_u8(r.u8()?)?;
    let by = r.opt_str()?;
    let has_at = r.u8()?;
    let at = r.u64()?;
    let a = Approval {
        state,
        by,
        at_ms: match has_at {
            0 => None,
            1 => Some(at),
            _ => return Err(StoreError::Corrupt("approval")),
        },
        author: r.str()?,
        on_behalf_of: r.str()?,
    };
    r.end()?;
    Ok(a)
}

/// Insert one log entry, and its pending approval when it was made on someone's behalf.
/// [`StoreError::EngineStampRefused`] when doc `id`'s metadata, `old`, is to be replaced by `new`,
/// which stamps it with the other entry engine (a native doc's, or every other doc's), while the
/// doc holds rows of its own engine (log rows, or a snapshot): its log would then mix engines and
/// its next load refuse it as damage. Every write that replaces a doc's metadata keeping its key
/// checks it in its own transaction. A stamp change within one engine (another library version or
/// format, an unstamped doc) is not one: its load decides. The plant
/// `restamp-engine-check-skipped` (test builds only) lets any restamp through, as before.
fn check_restamp(
    w: &redb::WriteTransaction,
    id: DocId,
    old: &DocMeta,
    new: &DocMeta,
) -> Result<(), StoreError> {
    let native = |m: &DocMeta| crate::engine::native_stamp(&m.engine);
    if native(old) == native(new) || crate::beta_plant::planted("restamp-engine-check-skipped") {
        return Ok(());
    }
    let holds_rows = w
        .open_table(UPDATES)?
        .range((id, 0)..=(id, u64::MAX))?
        .next()
        .is_some()
        || w.open_table(SNAPSHOTS)?.get(id)?.is_some();
    if !holds_rows {
        return Ok(());
    }
    Err(StoreError::EngineStampRefused {
        doc: id,
        entry: if native(old) {
            "the native engine"
        } else {
            "Yrs"
        },
        asked: new.engine.clone(),
        asked_format: new.engine_format,
    })
}

/// Log entry `e` at position `seq` of doc `id` (its stamp `meta`), with its `Pending` approval
/// when it has an `on_behalf_of`. Every write of a log entry goes through here, so an entry of
/// another engine than the doc's is refused ([`StoreError::EntryEngineRefused`]) before it is
/// written, whichever write gives it.
fn put_entry(
    w: &redb::WriteTransaction,
    meta: &DocMeta,
    id: DocId,
    seq: Seq,
    e: &LogEntry,
) -> Result<(), StoreError> {
    EntryEngine::of_write(meta)?.check_write(id, meta, &e.body)?;
    w.open_table(UPDATES)?
        .insert((id, seq), enc_entry(e).as_slice())?;
    if let Some(p) = &e.on_behalf_of {
        w.open_table(APPROVALS)?.insert(
            (id, seq),
            enc_approval(&Approval::pending(e.author.clone(), p.clone())).as_slice(),
        )?;
    }
    Ok(())
}

fn enc_version(v: &Version) -> Vec<u8> {
    enc_version_redacted(v, &[])
}

/// Version record 2: the header, the purged spans (`redacted`, in the coordinates of the
/// text before any purge), then each root's content with those spans cut out.
fn enc_version_redacted(v: &Version, redacted: &[Redaction]) -> Vec<u8> {
    let mut w = W::default();
    w.u8(2)
        .u64(v.seq)
        .u64(v.at_ms)
        .u8(v.reason as u8)
        .opt_str(v.name.as_deref())
        .strs(&v.authors);
    w.u32(redacted.len() as u32);
    for x in redacted {
        w.str(&x.root).u64(x.start).u64(x.len);
    }
    // record 3 only where needed: a text doc's versions stay record 2, readable by format 5
    let typed = is_typed(v);
    w.u32(v.content.len() as u32);
    for (root, n) in &v.content {
        w.str(root);
        match n {
            Neutral::Text(t) => {
                w.u8(1).str(t);
            }
            Neutral::List(items) => {
                w.u8(2).u32(items.len() as u32);
                for (k, x) in items {
                    w.str(k.as_str());
                    structured::enc_value(&mut w, x);
                }
            }
            Neutral::Map(m) => {
                w.u8(3).u32(m.len() as u32);
                for (k, x) in m {
                    w.str(k);
                    structured::enc_value(&mut w, x);
                }
            }
        }
    }
    if typed {
        w.opt_bytes(v.codec.as_deref());
        w.0[0] = 3;
    }
    w.0
}

/// A version that needs record 3 (format 6): structured content or codec settings.
fn is_typed(v: &Version) -> bool {
    v.codec.is_some() || v.content.iter().any(|(_, n)| n.as_text().is_none())
}

fn dec_version(b: &[u8]) -> Result<Version, StoreError> {
    Ok(dec_version_full(b)?.0)
}

/// A version record's spans, versions 1 and 2 (version 1 has none).
fn dec_redactions(r: &mut R<'_>, v: u8, total: usize) -> Result<Vec<Redaction>, StoreError> {
    if v < 2 {
        return Ok(Vec::new());
    }
    let n = r.u32()? as usize;
    if n > total {
        return Err(StoreError::Corrupt("version redactions"));
    }
    (0..n)
        .map(|_| {
            Ok(Redaction {
                root: r.str()?,
                start: r.u64()?,
                len: r.u64()?,
            })
        })
        .collect()
}

/// A version (its content as stored: purged spans cut out) and its purged spans.
fn dec_version_full(b: &[u8]) -> Result<(Version, Vec<Redaction>), StoreError> {
    let mut r = R::new(b, "version");
    let ver = r.u8()?;
    if !(1..=3).contains(&ver) {
        return Err(StoreError::Corrupt("version record version"));
    }
    let (seq, at_ms, reason, name, authors) = (
        r.u64()?,
        r.u64()?,
        VersionReason::from_u8(r.u8()?)?,
        r.opt_str()?,
        r.strs()?,
    );
    let redacted = dec_redactions(&mut r, ver, b.len())?;
    let n = r.u32()? as usize;
    if n > b.len() {
        return Err(StoreError::Corrupt("version roots"));
    }
    let mut content = Vec::with_capacity(n);
    for _ in 0..n {
        let root = r.str()?;
        let val = match r.u8()? {
            1 => Neutral::Text(r.str()?),
            2 if ver >= 3 => {
                let k = r.u32()? as usize;
                if k > b.len() {
                    return Err(StoreError::Corrupt("version list"));
                }
                let mut items = Vec::with_capacity(k);
                for _ in 0..k {
                    let key = crate::elem::Key::new(r.str()?)
                        .map_err(|_| StoreError::Corrupt("version list key"))?;
                    items.push((key, structured::dec_value(&mut r)?));
                }
                Neutral::List(items)
            }
            3 if ver >= 3 => {
                let k = r.u32()? as usize;
                if k > b.len() {
                    return Err(StoreError::Corrupt("version map"));
                }
                let mut m = std::collections::BTreeMap::new();
                for _ in 0..k {
                    let key = r.str()?;
                    m.insert(key, structured::dec_value(&mut r)?);
                }
                Neutral::Map(m)
            }
            _ => return Err(StoreError::Corrupt("version value kind")),
        };
        content.push((root, val));
    }
    let codec = if ver >= 3 { r.opt_bytes()? } else { None };
    r.end()?;
    Ok((
        Version {
            seq,
            at_ms,
            reason,
            name,
            authors,
            content,
            codec,
        },
        redacted,
    ))
}

/// Store `versions` (in order) after the doc's last version, in `w`.
fn put_versions(
    w: &redb::WriteTransaction,
    id: DocId,
    versions: &[Version],
) -> Result<(), StoreError> {
    if versions.is_empty() {
        return Ok(());
    }
    let mut t = w.open_table(VERSIONS)?;
    let mut last = t
        .range((id, 0)..=(id, u64::MAX))?
        .next_back()
        .transpose()?
        .map(|(k, _)| k.value().1)
        .unwrap_or(0);
    if versions.iter().any(is_typed) {
        structured::upgrade(w)?;
    }
    let mut new = Vec::with_capacity(versions.len());
    for v in versions {
        last += 1;
        t.insert((id, last), enc_version(v).as_slice())?;
        new.push((last, v.seq));
    }
    drop(t);
    // each takes the live carrier, if the doc has one
    live_carrier::carry_new_versions(w, id, &new)
}

fn enc_snapshot(seq: Seq, state: &[u8]) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u64(seq).bytes(state);
    w.0
}

fn dec_snapshot(b: &[u8]) -> Result<(Seq, Vec<u8>), StoreError> {
    let (seq, state) = dec_snapshot_ref(b)?;
    Ok((seq, state.to_vec()))
}

/// [`dec_snapshot`] without copying the state: the same checks, the state borrowed from `b`.
/// A commit needs only the snapshot's position (v0.9.8: copying a state of megabytes on every
/// commit was O(the doc's history) per change).
fn dec_snapshot_ref(b: &[u8]) -> Result<(Seq, &[u8]), StoreError> {
    let mut r = R::new(b, "snapshot");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("snapshot version"));
    }
    let v = (r.u64()?, r.bytes_ref()?);
    r.end()?;
    Ok(v)
}

/// Test builds: whether the barrier `name`'s plant is installed (`DocStore::begin_barrier`).
fn barrier_skipped(name: &str) -> bool {
    #[cfg(test)]
    {
        let plant = match name {
            "write-back" => "write-back-skips-barrier".to_owned(),
            // an engine switch's commit (`engine_switch.rs`)
            "switch" => "switch-no-barrier".to_owned(),
            _ => format!("barrier-skipped-{name}"),
        };
        // a purge's barrier is its commit and the rewrite after it; a demotion's, its commit
        // and its file's write-back after it
        crate::beta_plant::planted(&plant)
            || (name == "rewrite" && crate::beta_plant::planted("barrier-skipped-purge"))
            || (name == "blob-write-back" && crate::beta_plant::planted("barrier-skipped-demote"))
    }
    #[cfg(not(test))]
    {
        let _ = name;
        false
    }
}

impl DocStore {
    fn guard(&self) -> RwLockReadGuard<'_, Database> {
        self.db.read().unwrap_or_else(|p| p.into_inner())
    }

    /// A write transaction: committed means on disk at [`CommitDurability::Immediate`] (the
    /// store library's default durability); grouped, committed means applied and ordered, and
    /// on disk with its group (`group.rs`).
    pub(crate) fn begin_write(&self) -> Result<Wtx<'_>, StoreError> {
        self.begin_write_as(false)
    }

    /// A write transaction whose commit waits for the disk however the store groups its
    /// commits, making every commit before it durable too: a barrier, for a commit something
    /// outside the store depends on (`group.rs`).
    pub(crate) fn begin_write_durable(&self) -> Result<Wtx<'_>, StoreError> {
        self.begin_write_as(true)
    }

    /// [`DocStore::begin_write_durable`] for the barrier `name` (`group.rs`). Test builds: the
    /// plant `barrier-skipped-{name}` (`write-back-skips-barrier` for the write-back) makes it
    /// an ordinary commit.
    pub(crate) fn begin_barrier(&self, name: &str) -> Result<Wtx<'_>, StoreError> {
        if barrier_skipped(name) {
            return self.begin_write();
        }
        self.begin_write_durable()
    }

    /// [`DocStore::flush`] for the barrier `name` (as [`DocStore::begin_barrier`]).
    pub(crate) fn flush_barrier(&self, name: &str) -> Result<(), StoreError> {
        if barrier_skipped(name) {
            return Ok(());
        }
        self.flush()
    }

    fn begin_write_as(&self, barrier: bool) -> Result<Wtx<'_>, StoreError> {
        self.check_not_failed()?;
        let g = self.guard();
        // the store's writer turn, in the calling thread's lane (`fair.rs`); from here to its
        // commit the durability stays as it is now (`commit_gate`). A poisoned turn still holds
        // the turn: the data is `()`, so nothing is left half-changed
        let gate = match self.commit_gate.lock() {
            Ok(g) => g,
            Err(p) => p.into_guard(),
        };
        #[allow(unused_mut)]
        let mut tx = match g.begin_write() {
            Ok(tx) => tx,
            Err(e) => {
                let grouped = matches!(self.commit_durability(), CommitDurability::Grouped { .. });
                if grouped && matches!(&e, redb::TransactionError::Storage(s) if io_failed(s)) {
                    self.commit_count.fail();
                }
                return Err(e.into());
            }
        };
        let commit = self.commit_durability();
        let grouped = matches!(commit, CommitDurability::Grouped { .. });
        // a mark an earlier transaction left without committing is not this one's
        self.commit_count.take_floor_raised();
        // decided once the store library's one writer is this one: no other commit between
        let (durable, now) = self.commit_count.next(commit, barrier);
        if !durable {
            tx.set_durability(redb::Durability::None);
        }
        #[cfg(any(feature = "conformance", feature = "differential"))]
        if self.unsynced.load(std::sync::atomic::Ordering::Relaxed) {
            tx.set_durability(redb::Durability::None);
        }
        Ok(Wtx {
            tx,
            _g: g,
            count: &self.commit_count,
            durable,
            now,
            grouped,
            gate,
        })
    }

    /// Grouped commits: refused while the store waits to be reopened after a commit failed
    /// at the disk (`group.rs`).
    fn check_not_failed(&self) -> Result<(), StoreError> {
        if self.commit_count.failed() {
            return Err(StoreError::Recovering);
        }
        Ok(())
    }

    /// Whether a grouped commit failed at the disk and the store waits to be reopened
    /// (`group.rs`): every transaction is refused until [`DocStore::reopen_in_place`].
    pub(crate) fn rollback_pending(&self) -> bool {
        self.commit_count.failed()
    }

    /// The rollback epoch (`group.rs`): how many times a grouped commit failed at the disk
    /// since the store was opened. A live doc loaded at an earlier one is refused until it is
    /// loaded again, the store reopened or not.
    pub(crate) fn rollback_epoch(&self) -> u64 {
        self.commit_count.epoch()
    }

    /// The last recovery after a lost group of grouped commits, at the open or after a commit
    /// failed at the disk (`seq_floor.rs`): `None` when there was none. Read by the rows.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn recovered(&self) -> Option<seq_floor::Recovered> {
        *self
            .recovered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether version `seq` of doc `id` is one a lost group of grouped commits may have had
    /// (`seq_floor.rs`): never issued again, and refused as a base (`base_expired`). False in
    /// a store that never lost one.
    pub(crate) fn lost_seq(&self, id: DocId, seq: Seq) -> Result<bool, StoreError> {
        if !self.commit_count.lost_known() {
            return Ok(false);
        }
        let r = self.begin_read()?;
        let meta = r.open_table(META)?;
        seq_floor::is_lost(&meta, seq_floor::Space::Text, id, seq)
    }

    /// The last version of doc `id`'s newest lost range (`seq_floor.rs`; 0 when it has none):
    /// its next version is past it.
    pub(crate) fn lost_through(&self, id: DocId) -> Result<Seq, StoreError> {
        let r = self.begin_read()?;
        let meta = r.open_table(META)?;
        // looked for whatever the features word says: a range without the feature is damage too
        let lost = seq_floor::issued_through(&meta, seq_floor::Space::Text, id)?;
        if lost > 0 {
            self.commit_count.set_lost_known();
        }
        Ok(lost)
    }

    /// Whether tier-0 version `vid` of doc `id` is one a lost group of grouped commits may have
    /// had (`seq_floor.rs`, the blob space): never issued again, and refused as a base
    /// (`base_expired`). False in a store that never lost one.
    pub(crate) fn lost_blob_version(&self, id: DocId, vid: VersionId) -> Result<bool, StoreError> {
        Ok(self.lost_blob_range(id, vid)?.is_some())
    }

    /// The lost range of doc `id`'s tier-0 versions holding `vid` (its first and last), if any
    /// (`seq_floor.rs`): `None` in a store that never lost one.
    pub(crate) fn lost_blob_range(
        &self,
        id: DocId,
        vid: VersionId,
    ) -> Result<Option<(VersionId, VersionId)>, StoreError> {
        if !self.commit_count.lost_known() {
            return Ok(None);
        }
        let r = self.begin_read()?;
        let meta = r.open_table(META)?;
        seq_floor::lost_range_at(&meta, seq_floor::Space::Blob, id, vid)
    }

    /// The last version of doc `id`'s newest lost range of tier-0 versions (`seq_floor.rs`; 0
    /// when it has none): its next version is past it.
    pub(crate) fn blob_lost_through(&self, id: DocId) -> Result<VersionId, StoreError> {
        let r = self.begin_read()?;
        let meta = r.open_table(META)?;
        // looked for whatever the features word says: a range without the feature is damage too
        let lost = seq_floor::issued_through(&meta, seq_floor::Space::Blob, id)?;
        if lost > 0 {
            self.commit_count.set_lost_known();
        }
        Ok(lost)
    }

    /// The commits this store made since it was opened, in their one order: a change is the
    /// commit at its position (read right after its call returns).
    pub fn commits(&self) -> u64 {
        self.commit_count.made()
    }

    /// The commits, of [`DocStore::commits`], on disk: an abrupt stop or a power loss keeps at
    /// least these. Every commit at [`CommitDurability::Immediate`]; with grouped commits,
    /// those up to the last group made durable.
    pub fn durable_through(&self) -> u64 {
        // the plant: every commit claimed durable, made durable or not
        if crate::beta_plant::planted("durable-claimed-early") {
            return self.commits();
        }
        self.commit_count.durable()
    }

    /// Make every commit durable now ([`DocStore::durable_through`] then equals
    /// [`DocStore::commits`]): one commit that waits for the disk, when a group is waiting
    /// (nothing at [`CommitDurability::Immediate`]).
    pub fn flush(&self) -> Result<(), StoreError> {
        if self.commit_count.pending() == 0 {
            return Ok(());
        }
        let w = self.begin_write_durable()?;
        w.commit()?;
        Ok(())
    }

    /// Whether every commit so far is on disk: always at [`CommitDurability::Immediate`]
    /// (where a reader between a commit and its count must not see it otherwise).
    pub(crate) fn all_durable(&self) -> bool {
        match self.commit_durability() {
            CommitDurability::Grouped { .. } => self.durable_through() >= self.commits(),
            _ => true,
        }
    }

    /// The host's clock, which bounds a group's wait (grouped commits, `group.rs`): the
    /// session manager gives its host's. Held weakly: once the clock's owner is gone, only the
    /// count and the barriers bound a group.
    pub(crate) fn set_clock(&self, clock: std::sync::Weak<group::Clock>) {
        self.commit_count.set_clock(clock);
    }

    /// The group made durable when it has waited `max_ms` (grouped commits; the session
    /// manager's tick): a store with no commit waiting does nothing.
    pub(crate) fn tick_group(&self) -> Result<(), StoreError> {
        if self.commit_count.due_at_tick(self.commit_durability()) {
            self.flush()?;
        }
        Ok(())
    }

    /// Test builds only: the store on a test storage layer `backend` (the rows' power loss,
    /// `power_loss.rs`), under `settings`. `path` names it (a rewrite's temp file beside it).
    #[cfg(test)]
    pub(crate) fn open_on_backend_for_tests(
        backend: impl redb::StorageBackend + Clone,
        path: PathBuf,
        settings: StoreSettings,
    ) -> Result<Self, StoreError> {
        let db = settings::redb_builder(&settings).create_with_backend(backend.clone())?;
        let mut s = Self::open_db(db, path, settings)?;
        s.reopen_backend = Some(Box::new(move |settings: &StoreSettings| {
            settings::redb_builder(settings).create_with_backend(backend.clone())
        }));
        Ok(s)
    }

    /// Grouped commits, after a commit failed at the disk (`group.rs`): the store's database
    /// opened again on its file, which holds the durable prefix, in place (no transaction
    /// spans it: the write guard is held), with the writer incarnation taken again (an open
    /// whose last opener didn't close cleanly: it rotates). Everything the store then holds is
    /// durable, and it takes transactions again. The caller (the session manager) reloads every
    /// live doc from it. Nothing to do unless [`DocStore::rollback_pending`].
    pub(crate) fn reopen_in_place(&self) -> Result<(), StoreError> {
        if !self.rollback_pending() {
            return Ok(());
        }
        let mut g = self.db.write().unwrap_or_else(|p| p.into_inner());
        // the old database first (the file's lock is this process's: one opener at a time), in
        // the meantime an empty one in memory that no transaction reaches (refused: failed)
        let empty =
            redb::Builder::new().create_with_backend(redb::backends::InMemoryBackend::new())?;
        drop(std::mem::replace(&mut *g, empty));
        #[cfg(test)]
        let again = match &self.reopen_backend {
            Some(f) => f(&self.settings),
            None => settings::redb_builder(&self.settings).create(&self.path),
        };
        #[cfg(not(test))]
        let again = settings::redb_builder(&self.settings).create(&self.path);
        let db = again?;
        // the grouped mark is still set (no clean close): a recovery (`seq_floor.rs`); and the
        // incarnation's open mark too: taken again, it rotates
        let w = db.begin_write()?;
        let recovered = seq_floor::at_open(&w, &self.settings())?;
        #[cfg(feature = "native")]
        let inc = incarnation::take(&w, &self.path)?;
        w.commit()?;
        #[cfg(feature = "native")]
        {
            *self
                .incarnation
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(inc);
        }
        *self
            .recovered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = recovered.done;
        if recovered.lost_known {
            self.commit_count.set_lost_known();
        }
        *g = db;
        drop(g);
        self.commit_count.reopened();
        Ok(())
    }

    pub(crate) fn begin_read(&self) -> Result<Rtx<'_>, StoreError> {
        self.check_not_failed()?;
        let g = self.guard();
        Ok(Rtx {
            tx: g.begin_read()?,
            _g: g,
        })
    }

    /// The store file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The store's settings: those it was opened with ([`DocStore::open_with`]), with its
    /// commit durability as it is now ([`DocStore::set_commit_durability`]).
    pub fn settings(&self) -> StoreSettings {
        self.settings
            .with_commit_durability(self.commit_durability())
    }

    /// When the store's commits reach the disk now: the open's setting, or the last
    /// [`DocStore::set_commit_durability`].
    pub fn commit_durability(&self) -> CommitDurability {
        *self
            .commit_now
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Change when the store's commits reach the disk, now, with no reopen (`group.rs`). One
    /// commit that waits for the disk, as [`DocStore::flush`]'s: every commit before it is
    /// durable when this returns ([`DocStore::durable_through`] at least the
    /// [`DocStore::commits`] made before the call), and every commit after it is made under
    /// `commit`: at [`CommitDurability::Immediate`] each waits for the disk; grouped, the next
    /// one starts the first group under the new bounds. No transaction runs under two
    /// settings: the change waits for the one in flight, and the next begins once it took
    /// effect. It waits a bounded number of commits, whatever the writers do once it asked: the
    /// one holding the writer turn and the prompt calls already waiting (it takes the turn in
    /// the prompt lane, `fair.rs`). The same setting again is that one flush. The grouped open mark
    /// (`seq_floor.rs`) is set in that commit when the store starts grouping, so an abrupt stop
    /// after it is a recovery, and removed when it stops, as a clean close would. Refused
    /// [`StoreError::Recovering`] while a commit that failed at the disk waits for the reopen
    /// (`group.rs`), and with the store's error if its commit fails (the setting is then
    /// unchanged).
    pub fn set_commit_durability(&self, commit: CommitDurability) -> Result<(), StoreError> {
        self.check_not_failed()?;
        // the plant: the setting changed at once, with no flush and no writer held (a commit
        // in flight finishes under the new one)
        if crate::beta_plant::planted("durability-switch-mid-group") {
            *self
                .commit_now
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = commit;
            return Ok(());
        }
        // The switch takes the writer turn in the prompt lane (`fair.rs`): handed the turn ahead
        // of agents, and among prompt callers in arrival order, so it runs after at most the
        // commit holding the turn and the prompt calls already waiting when it asked, whatever
        // the writers do after. In its caller's lane (an agent's, as the host's calls usually
        // are) three people typing back to back keep a prompt waiter queued at every release,
        // and the switch waited without bound. The plant `durability-switch-agent-lane` takes
        // it in the caller's lane again.
        let switch = || -> Result<(), StoreError> {
            // the plant: an ordinary commit, the group left waiting
            let w = if crate::beta_plant::planted("durability-switch-skips-flush") {
                self.begin_write()?
            } else {
                self.begin_write_durable()?
            };
            seq_floor::switched(&w, self.commit_durability(), commit)?;
            w.commit_then(|| {
                *self
                    .commit_now
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = commit;
            })?;
            Ok(())
        };
        if crate::beta_plant::planted("durability-switch-agent-lane") {
            return switch();
        }
        crate::fair::in_prompt_lane(switch)
    }

    /// Open (or create) the store at `path`, with [`StoreSettings::DEFAULT`]
    /// ([`DocStore::open_with`]).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with(path, StoreSettings::DEFAULT)
    }

    /// Open (or create) the store at `path` with `settings` (its cache size: [`StoreSettings`]).
    /// One opener at a time: the store library takes an exclusive OS lock on the store file and
    /// holds it for the store's life (the OS drops it when the process exits, however it ends;
    /// no lock file is left). A store another opener holds, in this process or another, is
    /// refused [`StoreError::Locked`] (`MPC-E505`) before anything is read or written;
    /// [`DocStore::open_with_retry_with`] waits instead.
    pub fn open_with(path: impl AsRef<Path>, settings: StoreSettings) -> Result<Self, StoreError> {
        let path = path.as_ref().to_owned();
        let db = match settings::redb_builder(&settings).create(&path) {
            Ok(db) => db,
            Err(redb::DatabaseError::DatabaseAlreadyOpen) if !lock_untyped() => {
                return Err(StoreError::Locked)
            }
            Err(e) => return Err(e.into()),
        };
        Self::open_db(db, path, settings)
    }

    /// The rest of an open, on the database the caller opened (and holds) at `path`.
    fn open_db(db: Database, path: PathBuf, settings: StoreSettings) -> Result<Self, StoreError> {
        // an interrupted rewrite left its temp file: the store itself is whole (removed
        // only once this opener holds the store, so another's rewrite in flight is left alone)
        let _ = std::fs::remove_file(rewrite::temp_path(&path));
        // what the store says it is, checked from a read transaction before anything else
        // reads or writes it (`features.rs`): format 7 (never written), a format above what
        // this build reads, and format 8's features word. A format this build reads but
        // doesn't write (none now: this build writes 8): read as it is, never upgraded, swept
        // or rewritten here; opening it writes nothing
        if let Some(f) = features::check_stamp(&db)? {
            if f > STORE_FORMAT_WRITTEN {
                return Self::open_newer(db, path, settings, f);
            }
        }
        let w = db.begin_write()?;
        {
            let mut meta = w.open_table(META)?;
            let found = meta.get("store_format")?.map(|v| v.value());
            match found {
                None => {
                    meta.insert("store_format", STORE_FORMAT_BASE)?;
                }
                Some(f) if f > STORE_FORMAT_READ => return Err(StoreError::Newer { found: f }),
                // a format this build reads but doesn't write: handled above, read-only
                Some(f) if f > STORE_FORMAT_WRITTEN => return Err(StoreError::Newer { found: f }),
                // 1 -> 2 -> 3: nothing to rewrite (older records still decode); new tables
                // below. 3 -> 4: the blob approvals, backfilled below. 4 -> 5: the
                // provenance table (below), empty: every existing element is its own root.
                // 5 -> 6 never happens here: only a store's first structured doc does it, and
                // -> 8 only its first chunked version.
                Some(f) if f < STORE_FORMAT_BASE => {
                    meta.insert("store_format", STORE_FORMAT_BASE)?;
                }
                Some(_) => {}
            }
            w.open_table(DOCS)?;
            w.open_table(PATHS)?;
            w.open_table(SNAPSHOTS)?;
            w.open_table(UPDATES)?;
            w.open_table(CLIENTS)?;
            w.open_table(VERSIONS)?;
            w.open_table(APPROVALS)?;
            w.open_table(HOST)?;
            w.open_table(SYNC)?;
            w.open_table(DOC_KEYS)?;
            blob::create_tables(&w)?;
            history::create_tables(&w)?;
            if found.is_some_and(|f| f < 4) {
                blob::backfill_approvals(&w)?;
            }
            // what a kit <= v0.9.6 left in the authored table (v0.9.7, no format bump): the
            // file is rewritten below, here or at the next open if this one fails there. Once
            // per store (v0.10.1): it reads every row, and no shipped release ran a kit
            // <= v0.9.6, so the marker is set in this transaction whatever the sweep found
            if meta.get(AUTHORED_SWEPT)?.is_none() {
                if history::sweep_authored(&w)? {
                    meta.insert(REWRITE_PENDING, 1)?;
                }
                meta.insert(AUTHORED_SWEPT, 1)?;
            }
            sweep_orphans(&w, ADDITIVE_TABLES)?;
            // a verb log whose version is gone (an older kit's retention) or purged: it holds
            // content, so the file is rewritten once one went (`verb_logs.rs`)
            if verb_logs::sweep_stale(&w)? > 0 {
                meta.insert(REWRITE_PENDING, 1)?;
            }
        }
        lives::sweep_in(&w)?;
        // grouped commits: an open after a grouped opener's unclean close is a recovery, and
        // a grouped open sets the mark its clean close removes (`seq_floor.rs`)
        let recovered = seq_floor::at_open(&w, &settings)?;
        // the writer incarnation, under the lock this opener holds (`incarnation.rs`)
        #[cfg(feature = "native")]
        let inc = incarnation::take(&w, &path)?;
        w.commit()?;
        let s = Self {
            db: RwLock::new(db),
            path,
            settings,
            blob_link: std::sync::Mutex::new(None),
            #[cfg(feature = "native")]
            native_open: Default::default(),
            #[cfg(feature = "native")]
            incarnation: std::sync::Mutex::new(Some(inc)),
            #[cfg(all(test, feature = "native"))]
            unclean_drop: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(feature = "conformance", feature = "differential"))]
            unsynced: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            reopen_backend: None,
            commit_now: RwLock::new(settings.commit_durability()),
            commit_gate: crate::fair::FairMutex::store(()),
            commit_count: Default::default(),
            recovered: std::sync::Mutex::new(recovered.done),
            #[cfg(any(test, feature = "differential"))]
            floor_mem: Default::default(),
        };
        if recovered.lost_known {
            s.commit_count.set_lost_known();
        }
        s.finish_pending_rewrite()?;
        Ok(s)
    }

    /// [`StoreError::ForeignEngine`] unless this build may change doc `meta`'s rows: a
    /// tier-0 doc, one its engine reads, or, with the native engine, a native doc at a store
    /// format it reads ([`crate::engine::owns_stamp`]). Delete and purge check it in their own
    /// transaction (v0.10.1).
    /// Without the native engine, a native doc is [`StoreError::NativeEngineMissing`]: that
    /// doc alone is refused.
    pub(crate) fn check_owned(meta: &DocMeta) -> Result<(), StoreError> {
        let owned = crate::engine::owns_stamp(&meta.engine, meta.engine_format);
        #[cfg(all(test, feature = "native"))]
        let owned = owned && !native_not_owned(meta);
        if owned {
            return Ok(());
        }
        #[cfg(not(feature = "native"))]
        if crate::engine::native_stamp(&meta.engine) {
            return Err(StoreError::NativeEngineMissing {
                stored: meta.engine.clone(),
                stored_format: meta.engine_format,
            });
        }
        Err(StoreError::ForeignEngine {
            stored: meta.engine.clone(),
            stored_format: meta.engine_format,
        })
    }

    /// Open a store of a format this build reads but doesn't write (`found`, above
    /// [`STORE_FORMAT_WRITTEN`]): read-only at open. No table is created, nothing is swept, and a
    /// rewrite a newer build left pending isn't finished here: the open is refused
    /// ([`StoreError::RewriteNewer`]) and the file is left as it is.
    fn open_newer(
        db: Database,
        path: PathBuf,
        settings: StoreSettings,
        found: u64,
    ) -> Result<Self, StoreError> {
        {
            let r = db.begin_read()?;
            let meta = r.open_table(META)?;
            if meta.get(REWRITE_PENDING)?.is_some() {
                return Err(StoreError::RewriteNewer { found });
            }
        }
        Ok(Self {
            db: RwLock::new(db),
            path,
            settings,
            blob_link: std::sync::Mutex::new(None),
            #[cfg(feature = "native")]
            native_open: Default::default(),
            #[cfg(feature = "native")]
            incarnation: std::sync::Mutex::new(None),
            #[cfg(all(test, feature = "native"))]
            unclean_drop: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(feature = "conformance", feature = "differential"))]
            unsynced: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            reopen_backend: None,
            commit_now: RwLock::new(settings.commit_durability()),
            commit_gate: crate::fair::FairMutex::store(()),
            commit_count: Default::default(),
            recovered: std::sync::Mutex::new(None),
            #[cfg(any(test, feature = "differential"))]
            floor_mem: Default::default(),
        })
    }

    /// The writer incarnation this open took (`incarnation.rs`): its epoch, the implicit
    /// device of a native doc's join with no host device key, and why it was drawn. `None`
    /// for a store opened read-only.
    #[cfg(feature = "native")]
    pub(crate) fn incarnation(&self) -> Option<Incarnation> {
        *self
            .incarnation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Test builds only: drop the store as an abrupt stop would, with no clean close (the
    /// incarnation's open mark stays set).
    #[cfg(all(test, feature = "native"))]
    pub(crate) fn drop_unclean_for_tests(self) {
        self.unclean_drop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        drop(self);
    }

    /// The rewrite an open's sweep asked for ([`REWRITE_PENDING`]), so no freed page keeps
    /// a byte the sweep removed; the mark is cleared once it is done. A failed rewrite fails
    /// the open (loudly) and stays pending.
    fn finish_pending_rewrite(&self) -> Result<(), StoreError> {
        let pending = {
            let r = self.begin_read()?;
            let m = r.open_table(META)?;
            let v = m.get(REWRITE_PENDING)?.map(|v| v.value());
            v
        };
        if pending.is_none() {
            return Ok(());
        }
        self.rewrite_file()?;
        let w = self.begin_write()?;
        w.open_table(META)?.remove(REWRITE_PENDING)?;
        w.commit()?;
        Ok(())
    }

    /// Test-only (feature `conformance`, off by default): from now on, commit without
    /// syncing the store file to disk. Everything in this process sees every commit as
    /// before; only a crash or a reopen of the file may lose them. For long in-process test
    /// runs (the undo spec's trace test), where a sync per change is most of the time.
    #[cfg(any(feature = "conformance", feature = "differential"))]
    pub fn unsynced_for_tests(&self) {
        self.unsynced
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Test-only (feature `differential`; `tests/perf_kit.rs`, the store's cost as a doc's
    /// history grows): redb's statistics of this file, read in a write transaction that is
    /// dropped uncommitted (nothing is written).
    #[cfg(any(feature = "conformance", feature = "differential"))]
    #[doc(hidden)]
    pub fn redb_stats_for_tests(&self) -> Result<Vec<(&'static str, u64)>, StoreError> {
        let w = self.begin_write()?;
        let s = w.stats()?;
        Ok(vec![
            ("redb_tree_height", u64::from(s.tree_height())),
            ("redb_allocated_pages", s.allocated_pages()),
            ("redb_leaf_pages", s.leaf_pages()),
            ("redb_branch_pages", s.branch_pages()),
            ("redb_stored_bytes", s.stored_bytes()),
            ("redb_metadata_bytes", s.metadata_bytes()),
            ("redb_fragmented_bytes", s.fragmented_bytes()),
            ("redb_page_size", s.page_size() as u64),
        ])
    }

    /// [`DocStore::open_with_retry_with`] with [`StoreSettings::DEFAULT`].
    pub fn open_with_retry(path: impl AsRef<Path>, wait: Duration) -> Result<Self, StoreError> {
        Self::open_with_retry_with(path, wait, StoreSettings::DEFAULT)
    }

    /// [`DocStore::open_with`], waiting up to `wait` while another opener holds the store (a
    /// daemon handing off, say); past it, refused [`StoreError::Locked`] (`MPC-E505`). Each try
    /// is the open itself: the store it finds free it keeps, so another opener can't take it
    /// between the try and the open.
    pub fn open_with_retry_with(
        path: impl AsRef<Path>,
        wait: Duration,
        settings: StoreSettings,
    ) -> Result<Self, StoreError> {
        let path = path.as_ref().to_owned();
        let deadline = Instant::now() + wait;
        loop {
            match settings::redb_builder(&settings).create(&path) {
                Ok(db) if probe_then_open() => {
                    drop(db);
                    open_gap();
                    return Self::open_with(path, settings);
                }
                Ok(db) => {
                    open_gap();
                    return Self::open_db(db, path, settings);
                }
                Err(redb::DatabaseError::DatabaseAlreadyOpen) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(redb::DatabaseError::DatabaseAlreadyOpen) => return Err(StoreError::Locked),
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Find the doc at `key`.
    pub fn find(&self, key: &DocKey) -> Result<Option<DocId>, StoreError> {
        let r = self.begin_read()?;
        Ok(r.open_table(PATHS)?
            .get(key.index().as_str())?
            .map(|v| v.value()))
    }

    /// Create a doc. Fails if its key already has one.
    pub fn create(&self, meta: &DocMeta) -> Result<DocId, StoreError> {
        let w = self.begin_write()?;
        let id = {
            let mut paths = w.open_table(PATHS)?;
            let k = meta.key.index();
            if paths.get(k.as_str())?.is_some() {
                return Err(StoreError::KeyTaken(meta.key.clone()));
            }
            let mut m = w.open_table(META)?;
            let id = m.get("next_doc_id")?.map(|v| v.value()).unwrap_or(1);
            m.insert("next_doc_id", id + 1)?;
            paths.insert(k.as_str(), id)?;
            w.open_table(DOCS)?.insert(id, enc_meta(meta).as_slice())?;
            id
        };
        w.commit()?;
        Ok(id)
    }

    /// Create a doc with its first content, in one transaction: the metadata, the owner of
    /// the importing client, the import update (none for an empty file) and the import
    /// version. A crash leaves either all of it or none of it, so a doc never exists
    /// without the content it was created from.
    ///
    /// `version.seq` is set here to the import update's position (0 when there is none).
    /// Returns the doc, the update's position and the version id.
    pub fn create_imported(
        &self,
        meta: &DocMeta,
        client: ClientId,
        owner: &str,
        entry: Option<&LogEntry>,
        version: &Version,
    ) -> Result<(DocId, Option<Seq>, VersionId), StoreError> {
        self.create_imported_synced(meta, client, owner, entry, version, None, None)
    }

    /// [`DocStore::create_imported`], also recording the disk-sync state (its `seq` is set
    /// to the import's position) with the doc's hash `key` (its hash is keyed by it), and
    /// the import's change summary and revert record, in the same transaction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_imported_synced(
        &self,
        meta: &DocMeta,
        client: ClientId,
        owner: &str,
        entry: Option<&LogEntry>,
        version: &Version,
        sync: Option<(&SyncState, &[u8; 32])>,
        change: Option<&NewChange>,
    ) -> Result<(DocId, Option<Seq>, VersionId), StoreError> {
        let w = self.begin_write()?;
        let out =
            Self::create_imported_in(&w, meta, client, owner, entry, version, sync, change, None)?;
        w.commit()?;
        Ok(out)
    }

    /// [`DocStore::create_imported_synced`] for a doc on the native engine, in the same one
    /// transaction: the doc's first engine records too (`records`, its cut and the import's
    /// change record, in order, as generation 0, with the writer's config `writer` and the
    /// position its cut stands for, `base`), so an interrupted write leaves the doc whole or
    /// not at all.
    /// Returns the doc, the import's log position, the version id and the generation written.
    #[cfg(feature = "native")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_imported_native(
        &self,
        meta: &DocMeta,
        client: ClientId,
        owner: &str,
        entry: Option<&LogEntry>,
        version: &Version,
        sync: Option<(&SyncState, &[u8; 32])>,
        change: Option<&NewChange>,
        first: &NativeFirst<'_>,
    ) -> Result<(DocId, Option<Seq>, VersionId, NativeGen), StoreError> {
        let w = self.begin_write()?;
        let (id, seq, vid) = Self::create_imported_in(
            &w,
            meta,
            client,
            owner,
            entry,
            version,
            sync,
            change,
            Some(first.id),
        )?;
        let gen = native::put_native_in(
            &w,
            first.key,
            id,
            first.records,
            first.cut,
            first.writer,
            first.base,
        )?;
        w.commit()?;
        Ok((id, seq, vid, gen))
    }

    /// The rows of [`DocStore::create_imported_synced`] in `w`.
    #[allow(clippy::too_many_arguments)]
    fn create_imported_in(
        w: &redb::WriteTransaction,
        meta: &DocMeta,
        client: ClientId,
        owner: &str,
        entry: Option<&LogEntry>,
        version: &Version,
        sync: Option<(&SyncState, &[u8; 32])>,
        change: Option<&NewChange>,
        reserved: Option<DocId>,
    ) -> Result<(DocId, Option<Seq>, VersionId), StoreError> {
        let out = {
            let id = {
                let mut paths = w.open_table(PATHS)?;
                let k = meta.key.index();
                if paths.get(k.as_str())?.is_some() {
                    return Err(StoreError::KeyTaken(meta.key.clone()));
                }
                let id = match reserved {
                    // reserved earlier (`reserve_doc_id`): the counter is already past it
                    Some(id) => {
                        if w.open_table(DOCS)?.get(id)?.is_some() {
                            return Err(StoreError::Corrupt("a reserved doc id already in use"));
                        }
                        id
                    }
                    None => {
                        let mut m = w.open_table(META)?;
                        let id = m.get("next_doc_id")?.map(|v| v.value()).unwrap_or(1);
                        m.insert("next_doc_id", id + 1)?;
                        id
                    }
                };
                paths.insert(k.as_str(), id)?;
                id
            };
            w.open_table(DOCS)?.insert(id, enc_meta(meta).as_slice())?;
            w.open_table(CLIENTS)?.insert((id, client), owner)?;
            let seq = match entry {
                Some(e) => {
                    put_entry(w, meta, id, 1, e)?;
                    if let Some(c) = change {
                        history::put_changes(w, id, &[1], std::slice::from_ref(c))?;
                    }
                    Some(1)
                }
                None => None,
            };
            let mut v = version.clone();
            v.seq = seq.unwrap_or(0);
            if is_typed(&v) {
                structured::upgrade(w)?;
            }
            w.open_table(VERSIONS)?
                .insert((id, 1), enc_version(&v).as_slice())?;
            if let Some((sy, key)) = sync {
                let sy = SyncState {
                    seq: v.seq,
                    ..sy.clone()
                };
                w.open_table(SYNC)?
                    .insert((id, SYNCED), enc_sync(&sy).as_slice())?;
                w.open_table(DOC_KEYS)?
                    .insert(id, enc_doc_key(key).as_slice())?;
            }
            (id, seq, 1)
        };
        Ok(out)
    }

    pub fn meta(&self, id: DocId) -> Result<DocMeta, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(DOCS)?;
        let v = t.get(id)?.ok_or(StoreError::NoDoc(id))?;
        dec_meta(v.value())
    }

    /// Replace a doc's metadata. The key can't change here; use [`DocStore::rekey`]. Nor can
    /// the engine stamp move to the other entry engine (a native doc's, or every other doc's)
    /// while the doc holds rows of its own: [`StoreError::EngineStampRefused`], nothing written.
    pub fn put_meta(&self, id: DocId, meta: &DocMeta) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(DOCS)?;
            let old = dec_meta(t.get(id)?.ok_or(StoreError::NoDoc(id))?.value())?;
            if old.key != meta.key {
                return Err(StoreError::KeyChange);
            }
            check_restamp(&w, id, &old, meta)?;
            t.insert(id, enc_meta(meta).as_slice())?;
        }
        w.commit()?;
        Ok(())
    }

    /// Test builds and the `test-support` feature only: replace doc `id`'s metadata as stored,
    /// past every check [`DocStore::put_meta`] makes (its engine stamp included), as a build on
    /// another engine, or damage, leaves it. No host enables the feature.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn put_meta_unchecked(&self, id: DocId, meta: &DocMeta) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(DOCS)?;
            if t.get(id)?.is_none() {
                return Err(StoreError::NoDoc(id));
            }
            t.insert(id, enc_meta(meta).as_slice())?;
        }
        w.commit()?;
        Ok(())
    }

    /// Move a doc to a new key (a rename). Fails if the new key already has a doc.
    pub fn rekey(&self, id: DocId, new: DocKey) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut docs = w.open_table(DOCS)?;
            let mut meta = dec_meta(docs.get(id)?.ok_or(StoreError::NoDoc(id))?.value())?;
            let mut paths = w.open_table(PATHS)?;
            if paths.get(new.index().as_str())?.is_some() {
                return Err(StoreError::KeyTaken(new));
            }
            paths.remove(meta.key.index().as_str())?;
            paths.insert(new.index().as_str(), id)?;
            meta.key = new;
            docs.insert(id, enc_meta(&meta).as_slice())?;
        }
        w.commit()?;
        Ok(())
    }

    /// Append entries to a doc's log in one durable transaction; returns their positions.
    /// An entry with `on_behalf_of` gets a `Pending` [`Approval`] in the same transaction.
    /// Every entry must be of the doc's engine: an entry of another is refused
    /// ([`StoreError::EntryEngineRefused`]) and nothing is written. Without the native engine,
    /// a native doc is refused whole ([`StoreError::NativeEngineMissing`]).
    pub fn append(&self, id: DocId, entries: &[LogEntry]) -> Result<Vec<Seq>, StoreError> {
        let w = self.begin_write()?;
        let seqs = self.append_in(&w, id, entries)?;
        w.commit()?;
        Ok(seqs)
    }

    fn append_in(
        &self,
        w: &redb::WriteTransaction,
        id: DocId,
        entries: &[LogEntry],
    ) -> Result<Vec<Seq>, StoreError> {
        // the doc's stamp: each entry must be of its engine (`put_entry`)
        let meta = {
            let docs = w.open_table(DOCS)?;
            let m = docs.get(id)?.ok_or(StoreError::NoDoc(id))?;
            dec_meta(m.value())?
        };
        let mut next = {
            let t = w.open_table(UPDATES)?;
            self.last_seq_in(&t, id)? + 1
        };
        // after a compaction the log may be empty; never reuse a snapshot's position
        if let Some(v) = w.open_table(SNAPSHOTS)?.get(id)? {
            next = next.max(dec_snapshot_ref(v.value())?.0 + 1);
        }
        // never a version a lost group may have had (`seq_floor.rs`; the plant ignores them)
        if self.commit_count.lost_known() && !crate::beta_plant::planted("seq-floor-ignored") {
            let meta = w.open_table(META)?;
            next = next.max(seq_floor::issued_through(&meta, seq_floor::Space::Text, id)? + 1);
        }
        let mut seqs = Vec::with_capacity(entries.len());
        for e in entries {
            put_entry(w, &meta, id, next, e)?;
            seqs.push(next);
            next += 1;
        }
        // grouped: the floor is raised, durably, before a version at or past it is issued
        if let (CommitDurability::Grouped { max_changes, .. }, Some(&last)) =
            (self.commit_durability(), seqs.last())
        {
            let text = seq_floor::Space::Text;
            if last >= seq_floor::floor_in(w, text, id)? {
                seq_floor::set_floor_in(w, text, id, last + u64::from(max_changes) + 1)?;
                self.commit_count.raise_floor();
            }
        }
        Ok(seqs)
    }

    fn last_seq_in(
        &self,
        t: &impl ReadableTable<(u64, u64), &'static [u8]>,
        id: DocId,
    ) -> Result<Seq, StoreError> {
        Ok(t.range((id, 0)..=(id, u64::MAX))?
            .next_back()
            .transpose()?
            .map(|(k, _)| k.value().1)
            .unwrap_or(0))
    }

    /// The latest snapshot and every logged update after it, in order.
    ///
    /// A doc another engine stamped is refused whole ([`StoreError::ForeignEngine`]) before
    /// any of its entries is decoded. Every entry must be of the doc's engine: a log that
    /// mixes them is `Corrupt("log entry engine")`, and nothing is returned.
    pub fn load(&self, id: DocId) -> Result<Loaded, StoreError> {
        let r = self.begin_read()?;
        let meta = match r.open_table(DOCS)?.get(id)? {
            Some(m) => dec_meta(m.value())?,
            None => return Err(StoreError::NoDoc(id)),
        };
        let engine = EntryEngine::of(&meta)?;
        let snapshot = r
            .open_table(SNAPSHOTS)?
            .get(id)?
            .map(|v| dec_snapshot(v.value()))
            .transpose()?;
        let from = snapshot.as_ref().map(|(s, _)| s + 1).unwrap_or(1);
        let mut updates = Vec::new();
        for kv in r.open_table(UPDATES)?.range((id, from)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            updates.push((k.value().1, load_entry(&engine, v.value())?));
        }
        Ok(Loaded { snapshot, updates })
    }

    /// A native doc's log as its load reads it: [`DocStore::load`] with only the newest `most`
    /// rows after the snapshot, in order, each checked as `load` checks it (an older row was
    /// checked when it was written, and a purge checks every row). A native doc's state is its
    /// engine's records; its session reads only its version (the newest row's position) and its
    /// recent authors from its log, so an open reads a bounded tail whatever its history.
    #[cfg(feature = "native")]
    pub(crate) fn load_tail(&self, id: DocId, most: usize) -> Result<Loaded, StoreError> {
        let r = self.begin_read()?;
        let meta = match r.open_table(DOCS)?.get(id)? {
            Some(m) => dec_meta(m.value())?,
            None => return Err(StoreError::NoDoc(id)),
        };
        let engine = EntryEngine::of(&meta)?;
        let snapshot = r
            .open_table(SNAPSHOTS)?
            .get(id)?
            .map(|v| dec_snapshot(v.value()))
            .transpose()?;
        let from = snapshot.as_ref().map(|(s, _)| s + 1).unwrap_or(1);
        let mut updates = Vec::with_capacity(most.min(NATIVE_LOG_KEPT));
        for kv in r
            .open_table(UPDATES)?
            .range((id, from)..=(id, u64::MAX))?
            .rev()
            .take(most)
        {
            let (k, v) = kv?;
            updates.push((k.value().1, load_entry(&engine, v.value())?));
        }
        updates.reverse();
        Ok(Loaded { snapshot, updates })
    }

    /// Log size since the last snapshot: (entries, bytes). Drives compaction.
    pub fn log_size(&self, id: DocId) -> Result<(u64, u64), StoreError> {
        let l = self.load(id)?;
        Ok((
            l.updates.len() as u64,
            l.updates.iter().map(|(_, e)| e.body.yrs_len()).sum(),
        ))
    }

    /// Write `state` as the snapshot at position `upto` and drop log entries up to it, in one
    /// transaction. `state` must contain every update up to `upto`.
    ///
    /// A native doc takes no snapshot: its state is its engine's records, each checked by the
    /// engine (a checksum and a MAC), and a snapshot would put a bare engine frame on disk.
    /// Refused before anything is written: [`StoreError::NativeSnapshotRefused`] with the
    /// native engine, [`StoreError::NativeEngineMissing`] without it (that doc alone).
    pub fn compact(&self, id: DocId, upto: Seq, state: &[u8]) -> Result<(), StoreError> {
        self.compact_keeping(id, upto, state, 0)
    }

    /// [`Self::compact`] by a session whose live window is `window` changes: who made those still in
    /// it stays known ([`lives::runs_in`]).
    pub(crate) fn compact_keeping(
        &self,
        id: DocId,
        upto: Seq,
        state: &[u8],
        window: u64,
    ) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let meta = match w.open_table(DOCS)?.get(id)? {
                Some(m) => dec_meta(m.value())?,
                None => return Err(StoreError::NoDoc(id)),
            };
            #[cfg(test)]
            let unguarded = plant::planted(plant::EntryPlant::NativeSnapshotUnguarded);
            #[cfg(not(test))]
            let unguarded = false;
            if crate::engine::native_stamp(&meta.engine) && !unguarded {
                #[cfg(feature = "native")]
                return Err(StoreError::NativeSnapshotRefused {
                    doc: id,
                    stored: meta.engine,
                    stored_format: meta.engine_format,
                });
                #[cfg(not(feature = "native"))]
                return Err(StoreError::NativeEngineMissing {
                    stored: meta.engine,
                    stored_format: meta.engine_format,
                });
            }
            lives::runs_in(&w, id, upto, window)?;
            w.open_table(SNAPSHOTS)?
                .insert(id, enc_snapshot(upto, state).as_slice())?;
            let mut t = w.open_table(UPDATES)?;
            let old: Vec<u64> = t
                .range((id, 0)..=(id, upto))?
                .map(|kv| kv.map(|(k, _)| k.value().1))
                .collect::<Result<_, _>>()?;
            for s in old {
                t.remove((id, s))?;
            }
        }
        w.commit()?;
        Ok(())
    }

    /// Record which participant owns a CRDT client ID in this doc (attribution, blame).
    pub fn set_client(&self, id: DocId, client: ClientId, owner: &str) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        w.open_table(CLIENTS)?.insert((id, client), owner)?;
        w.commit()?;
        Ok(())
    }

    /// Record a client ID's owner (as [`Self::set_client`]) and what it was minted for (the
    /// `client_kinds` table, created on first use), in one transaction: `own_replica` for a participant with its own
    /// replica (never reused), otherwise an agent that edits through the session alone (its
    /// ID is then in [`Self::reusable_clients`]).
    pub fn set_client_kind(
        &self,
        id: DocId,
        client: ClientId,
        owner: &str,
        own_replica: bool,
    ) -> Result<(), StoreError> {
        let kind = if own_replica {
            KIND_OWN_REPLICA
        } else {
            KIND_AGENT
        };
        let w = self.begin_write()?;
        w.open_table(CLIENTS)?.insert((id, client), owner)?;
        w.open_table(CLIENT_KINDS)?
            .insert((id, client), [kind].as_slice())?;
        w.commit()?;
        Ok(())
    }

    /// The client IDs of doc `id` recorded (`client_kinds`) as an agent's that edits through
    /// the session alone: the only IDs agent reuse may take. Empty without the table; a row
    /// of another kind, or of a byte this kit doesn't know, is not listed (never reused).
    pub fn reusable_clients(
        &self,
        id: DocId,
    ) -> Result<std::collections::HashSet<ClientId>, StoreError> {
        let r = self.begin_read()?;
        let t = match r.open_table(CLIENT_KINDS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Default::default()),
            Err(e) => return Err(e.into()),
        };
        let mut out = std::collections::HashSet::new();
        for kv in t.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            if v.value() == [KIND_AGENT].as_slice() {
                out.insert(k.value().1);
            }
        }
        Ok(out)
    }

    /// The person-device writers of doc `id` (`client_kinds` kind 2, with their owner rows),
    /// in client order: what person-writer reuse may take (`Config::reuse_person_writers`).
    /// Empty without the table; a row of another kind or layout, or without an owner row, is
    /// not listed (never reused).
    pub fn person_writers(
        &self,
        id: DocId,
    ) -> Result<Vec<(ClientId, String, PersonWriterRow)>, StoreError> {
        let r = self.begin_read()?;
        let t = match r.open_table(CLIENT_KINDS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let owners = r.open_table(CLIENTS)?;
        let mut out = Vec::new();
        for kv in t.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            let Some(row) = dec_person_row(v.value()) else {
                continue;
            };
            let client = k.value().1;
            if let Some(o) = owners.get((id, client))? {
                out.push((client, o.value().to_owned(), row));
            }
        }
        Ok(out)
    }

    /// Write person-writer rows (and their owner rows where missing) in one transaction: a
    /// session's close writes those its connections changed since their last change landed.
    pub(crate) fn put_person_writers(
        &self,
        id: DocId,
        rows: &[(ClientId, String, PersonWriterRow)],
    ) -> Result<(), StoreError> {
        if rows.is_empty() {
            return Ok(());
        }
        let w = self.begin_write()?;
        put_person_writers_in(&w, id, rows)?;
        w.commit()?;
        Ok(())
    }

    /// Every client ID recorded for doc `id`, with its owner, in client order.
    pub fn clients_of(&self, id: DocId) -> Result<Vec<(ClientId, String)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(CLIENTS)?;
        let mut out = Vec::new();
        for e in t.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = e?;
            out.push((k.value().1, v.value().to_owned()));
        }
        Ok(out)
    }

    pub fn client_owner(&self, id: DocId, client: ClientId) -> Result<Option<String>, StoreError> {
        let r = self.begin_read()?;
        Ok(r.open_table(CLIENTS)?
            .get((id, client))?
            .map(|v| v.value().to_owned()))
    }

    /// Store a version; returns its id (increasing per doc).
    pub fn put_version(&self, id: DocId, v: &Version) -> Result<VersionId, StoreError> {
        let w = self.begin_write()?;
        let vid = {
            if w.open_table(DOCS)?.get(id)?.is_none() {
                return Err(StoreError::NoDoc(id));
            }
            if is_typed(v) {
                structured::upgrade(&w)?;
            }
            let mut t = w.open_table(VERSIONS)?;
            let last = t
                .range((id, 0)..=(id, u64::MAX))?
                .next_back()
                .transpose()?
                .map(|(k, _)| k.value().1)
                .unwrap_or(0);
            t.insert((id, last + 1), enc_version(v).as_slice())?;
            last + 1
        };
        live_carrier::carry_new_versions(&w, id, &[(vid, v.seq)])?;
        w.commit()?;
        Ok(vid)
    }

    /// All versions of a doc, oldest first.
    pub fn versions(&self, id: DocId) -> Result<Vec<(VersionId, Version)>, StoreError> {
        let r = self.begin_read()?;
        let mut out = Vec::new();
        for kv in r.open_table(VERSIONS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            out.push((k.value().1, dec_version(v.value())?));
        }
        Ok(out)
    }

    pub fn version(&self, id: DocId, vid: VersionId) -> Result<Version, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(VERSIONS)?;
        let v = t.get((id, vid))?.ok_or(StoreError::NoVersion(id, vid))?;
        dec_version(v.value())
    }

    /// Name (or rename) a version.
    pub fn name_version(&self, id: DocId, vid: VersionId, name: &str) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(VERSIONS)?;
            let mut v = dec_version(
                t.get((id, vid))?
                    .ok_or(StoreError::NoVersion(id, vid))?
                    .value(),
            )?;
            v.name = Some(name.to_owned());
            t.insert((id, vid), enc_version(&v).as_slice())?;
        }
        w.commit()?;
        Ok(())
    }

    /// Delete a version (retention thinning). Named versions are refused: retention never drops them.
    pub fn delete_version(&self, id: DocId, vid: VersionId) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(VERSIONS)?;
            let v = dec_version(
                t.get((id, vid))?
                    .ok_or(StoreError::NoVersion(id, vid))?
                    .value(),
            )?;
            if v.name.is_some() {
                return Err(StoreError::NamedVersion(id, vid));
            }
            t.remove((id, vid))?;
        }
        live_carrier::drop_versions_in(&w, id, &[vid], None)?;
        w.commit()?;
        Ok(())
    }
}

impl DocStore {
    // ----- disk sync (crate-private: sessions keep these consistent) -----

    /// The synced state, and the write-back in flight if a crash interrupted one.
    pub(crate) fn sync_states(
        &self,
        id: DocId,
    ) -> Result<(Option<SyncState>, Option<SyncState>), StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(SYNC)?;
        let get = |slot| -> Result<Option<SyncState>, StoreError> {
            t.get((id, slot))?.map(|v| dec_sync(v.value())).transpose()
        };
        Ok((get(SYNCED)?, get(PENDING)?))
    }

    /// One transaction for a change that came from disk (or only moves the sync point):
    /// append `entries` (their first position must be `expect_first`, so the records below
    /// can name it) with their change summaries and revert records (`changes`), store
    /// `versions`, replace the doc's metadata, set the synced state and clear any write-back
    /// in flight.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_disk(
        &self,
        id: DocId,
        expect_first: Seq,
        entries: &[LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        meta: &DocMeta,
        synced: &SyncState,
    ) -> Result<Vec<Seq>, StoreError> {
        self.commit_disk_in(
            id,
            expect_first,
            entries,
            changes,
            versions,
            meta,
            synced,
            None,
        )
        .map(|(seqs, _)| seqs)
    }

    /// [`DocStore::commit_disk`] for a native doc: the engine records the change returned
    /// (`records`, in order) appended to its engine store in the same transaction as its log
    /// row, while its generation row is still `expected` (the one the committing instance last
    /// saw the store hold; else refused inside the transaction, nothing written,
    /// [`StoreError::LogMoved`]). Returns the positions and the generation the store now holds
    /// (`None` when `records` is empty: a commit that only moves the sync point).
    #[cfg(feature = "native")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_disk_native(
        &self,
        id: DocId,
        expect_first: Seq,
        entries: &[LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        meta: &DocMeta,
        synced: &SyncState,
        key: &GensKey,
        expected: &NativeGen,
        records: &[&[u8]],
    ) -> Result<(Vec<Seq>, Option<NativeGen>), StoreError> {
        self.commit_disk_in(
            id,
            expect_first,
            entries,
            changes,
            versions,
            meta,
            synced,
            Some((key, expected, records)),
        )
    }

    /// The one disk commit transaction (a native doc's engine records too).
    #[allow(clippy::too_many_arguments)]
    fn commit_disk_in(
        &self,
        id: DocId,
        expect_first: Seq,
        entries: &[LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        meta: &DocMeta,
        synced: &SyncState,
        native: Option<(&history::GensKeyOf, &history::NativeGenOf, &[&[u8]])>,
    ) -> Result<(Vec<Seq>, Option<history::NativeGenOf>), StoreError> {
        let w = self.begin_write()?;
        let seqs = self.append_in(&w, id, entries)?;
        if let Some(&first) = seqs.first() {
            if first != expect_first {
                return Err(StoreError::LogMoved(id, expect_first, first));
            }
        }
        history::put_changes(&w, id, &seqs, changes)?;
        {
            let mut docs = w.open_table(DOCS)?;
            let old = dec_meta(docs.get(id)?.ok_or(StoreError::NoDoc(id))?.value())?;
            if old.key != meta.key {
                return Err(StoreError::KeyChange);
            }
            check_restamp(&w, id, &old, meta)?;
            docs.insert(id, enc_meta(meta).as_slice())?;
        }
        put_versions(&w, id, versions)?;
        {
            let mut t = w.open_table(SYNC)?;
            t.insert((id, SYNCED), enc_sync(synced).as_slice())?;
            t.remove((id, PENDING))?;
        }
        #[cfg(feature = "native")]
        let gen = match native {
            Some((key, expected, records)) if !records.is_empty() => Some(
                native::append_native_in(&w, key, id, Some(expected), records)?,
            ),
            _ => None,
        };
        #[cfg(not(feature = "native"))]
        let gen = {
            debug_assert!(native.is_none(), "engine records without the native engine");
            None
        };
        // test builds: refused as a full disk refuses it, the store whole
        #[cfg(test)]
        if INTERRUPT_COMMIT.with(std::cell::Cell::get) == Some(CommitInterrupt::Before) {
            return Err(StoreError::Db(FULL.into()));
        }
        w.commit()?;
        Ok((seqs, gen))
    }

    /// Record a write-back about to happen (before the file is renamed into place), so a
    /// crash right after the rename can still tell the file is the kit's own write.
    /// Returns the bytes written, for [`DocStore::promote_written_sync`].
    pub(crate) fn set_pending_sync(
        &self,
        id: DocId,
        s: &SyncState,
    ) -> Result<PendingSync, StoreError> {
        let b = enc_sync(s);
        // a barrier: the store is durable before the file is written, so the file is never
        // ahead of it (grouped commits, `group.rs`)
        let w = self.begin_barrier("write-back")?;
        w.open_table(SYNC)?.insert((id, PENDING), b.as_slice())?;
        w.commit()?;
        Ok(PendingSync(b))
    }

    /// [`DocStore::promote_pending_sync`] of the write-back this session just recorded
    /// (`p`, what [`DocStore::set_pending_sync`] wrote, under the same session lock): the same
    /// rows result, but the synced row is written from `p` instead of reading the pending
    /// row back and copying it (v0.9.8: a whole engine state read and copied per write-back).
    pub(crate) fn promote_written_sync(
        &self,
        id: DocId,
        meta: &DocMeta,
        p: &PendingSync,
    ) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(SYNC)?;
            if t.remove((id, PENDING))?.is_none() {
                return Err(StoreError::Corrupt("no write-back in flight"));
            }
            t.insert((id, SYNCED), p.0.as_slice())?;
            // the kit wrote the doc's rendering at that position: what it renders as
            if let Some(x) = rendered_of(meta) {
                t.insert((id, RENDERED), enc_rendered(&x).as_slice())?;
            }
            let mut docs = w.open_table(DOCS)?;
            let old = dec_meta(docs.get(id)?.ok_or(StoreError::NoDoc(id))?.value())?;
            if old.key != meta.key {
                return Err(StoreError::KeyChange);
            }
            check_restamp(&w, id, &old, meta)?;
            docs.insert(id, enc_meta(meta).as_slice())?;
        }
        w.commit()?;
        Ok(())
    }

    /// What the doc is known to render as ([`Rendered`]), if a kit recorded it.
    pub(crate) fn rendered(&self, id: DocId) -> Result<Option<Rendered>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(SYNC)?;
        let x = t.get((id, RENDERED))?;
        Ok(x.and_then(|v| dec_rendered(v.value())))
    }

    /// Record what the doc is known to render as ([`Rendered`]).
    pub(crate) fn set_rendered(&self, id: DocId, x: &Rendered) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        if w.open_table(DOCS)?.get(id)?.is_none() {
            return Err(StoreError::NoDoc(id));
        }
        w.open_table(SYNC)?
            .insert((id, RENDERED), enc_rendered(x).as_slice())?;
        w.commit()?;
        Ok(())
    }

    /// The write-back in flight landed: it becomes the synced state, and `meta` (with the
    /// new synced hash and position) is stored, in one transaction, with the fact that the
    /// doc at that position renders as those bytes ([`Rendered`]: the kit wrote them).
    pub(crate) fn promote_pending_sync(&self, id: DocId, meta: &DocMeta) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(SYNC)?;
            let p = t
                .remove((id, PENDING))?
                .ok_or(StoreError::Corrupt("no write-back in flight"))?
                .value()
                .to_vec();
            t.insert((id, SYNCED), p.as_slice())?;
            if let Some(x) = rendered_of(meta) {
                t.insert((id, RENDERED), enc_rendered(&x).as_slice())?;
            }
            let mut docs = w.open_table(DOCS)?;
            let old = dec_meta(docs.get(id)?.ok_or(StoreError::NoDoc(id))?.value())?;
            if old.key != meta.key {
                return Err(StoreError::KeyChange);
            }
            check_restamp(&w, id, &old, meta)?;
            docs.insert(id, enc_meta(meta).as_slice())?;
        }
        w.commit()?;
        Ok(())
    }

    /// Forget a write-back in flight that didn't land.
    pub(crate) fn clear_pending_sync(&self, id: DocId) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        w.open_table(SYNC)?.remove((id, PENDING))?;
        w.commit()?;
        Ok(())
    }

    /// The doc's hash key (format 3), created at random if it has none yet (a doc from a
    /// format-2 store, or one created without a file). A purge replaces it.
    pub(crate) fn doc_key(&self, id: DocId) -> Result<[u8; 32], StoreError> {
        {
            let r = self.begin_read()?;
            if let Some(v) = r.open_table(DOC_KEYS)?.get(id)? {
                return dec_doc_key(v.value());
            }
        }
        let fresh = fresh_key()?;
        let w = self.begin_write()?;
        let k = {
            if w.open_table(DOCS)?.get(id)?.is_none() {
                return Err(StoreError::NoDoc(id));
            }
            let mut t = w.open_table(DOC_KEYS)?;
            let found = t.get(id)?.map(|v| dec_doc_key(v.value())).transpose()?;
            match found {
                Some(k) => k,
                None => {
                    t.insert(id, enc_doc_key(&fresh).as_slice())?;
                    fresh
                }
            }
        };
        w.commit()?;
        Ok(k)
    }

    /// Replace the synced state and metadata, clearing any write-back in flight. One
    /// transaction. (Tests: stage a format-2 plain hash.)
    #[cfg(test)]
    pub(crate) fn rekey_sync(
        &self,
        id: DocId,
        meta: &DocMeta,
        synced: &SyncState,
    ) -> Result<(), StoreError> {
        self.commit_disk(id, Seq::MAX, &[], &[], &[], meta, synced)
            .map(|_| ())
    }

    /// The client ID owned by `owner` in this doc, if any (the lowest, if several).
    pub fn client_owned_by(&self, id: DocId, owner: &str) -> Result<Option<ClientId>, StoreError> {
        let r = self.begin_read()?;
        for kv in r.open_table(CLIENTS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            if v.value() == owner {
                return Ok(Some(k.value().1));
            }
        }
        Ok(None)
    }

    /// The newest version of a doc.
    pub fn last_version(&self, id: DocId) -> Result<Option<(VersionId, Version)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(VERSIONS)?;
        let last = t.range((id, 0)..=(id, u64::MAX))?.next_back().transpose()?;
        last.map(|(k, v)| Ok((k.value().1, dec_version(v.value())?)))
            .transpose()
    }

    // ----- approvals (on-behalf changes) -----

    /// The approval record of change `seq`, if it was made on someone's behalf.
    pub fn approval(&self, id: DocId, seq: Seq) -> Result<Option<Approval>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(APPROVALS)?;
        let v = t.get((id, seq))?;
        v.map(|v| dec_approval(v.value())).transpose()
    }

    /// The approval states of those of changes `seqs` made on someone's behalf, in one read
    /// (blame's lookup: O(seqs), never the doc's whole approval table).
    pub(crate) fn approvals_of(
        &self,
        id: DocId,
        seqs: &std::collections::BTreeSet<Seq>,
    ) -> Result<std::collections::HashMap<Seq, ApprovalState>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(APPROVALS)?;
        let mut out = std::collections::HashMap::new();
        for &seq in seqs {
            if let Some(v) = t.get((id, seq))? {
                out.insert(seq, dec_approval(v.value())?.state);
            }
        }
        Ok(out)
    }

    /// Every approval record of a doc, oldest change first.
    pub fn approvals(&self, id: DocId) -> Result<Vec<(Seq, Approval)>, StoreError> {
        let r = self.begin_read()?;
        let mut out = Vec::new();
        for kv in r.open_table(APPROVALS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            out.push((k.value().1, dec_approval(v.value())?));
        }
        Ok(out)
    }

    /// Replace an existing approval record. The store doesn't check who may do it: sessions
    /// do ([`crate::session::Session::set_approval`]).
    pub fn set_approval(&self, id: DocId, seq: Seq, a: &Approval) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        let settles = {
            let mut t = w.open_table(APPROVALS)?;
            let Some(old) = t
                .get((id, seq))?
                .map(|v| dec_approval(v.value()))
                .transpose()?
            else {
                return Err(StoreError::NoApproval(id, seq));
            };
            t.insert((id, seq), enc_approval(a).as_slice())?;
            old.state == ApprovalState::Pending && a.state != ApprovalState::Pending
        };
        if settles {
            history::settle_pending(&w, id, seq)?;
        }
        w.commit()?;
        Ok(())
    }

    // ----- the host's own table -----
    //
    // A small key-value table for the host's own records next to the docs (so they share
    // the store's transactions, hand-off and backups). Namespaces and keys are opaque: the
    // kit never reads, interprets or erases these rows. Erasing them (a person's data, a
    // deleted workspace) is the host's job.

    /// Set `ns`/`key` to `value`, in one durable transaction.
    pub fn host_put(&self, ns: &str, key: &str, value: &[u8]) -> Result<(), StoreError> {
        self.host_batch(&[HostOp::Put { ns, key, value }])
    }

    /// The value at `ns`/`key`.
    pub fn host_get(&self, ns: &str, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(HOST)?;
        let v = t.get((ns, key))?;
        Ok(v.map(|v| v.value().to_vec()))
    }

    /// Delete `ns`/`key`; returns whether it existed. One durable transaction.
    pub fn host_delete(&self, ns: &str, key: &str) -> Result<bool, StoreError> {
        let w = self.begin_write()?;
        let existed = w.open_table(HOST)?.remove((ns, key))?.is_some();
        w.commit()?;
        Ok(existed)
    }

    /// Every `(key, value)` in `ns` whose key starts with `prefix` (`""` for all), in key
    /// order, from one consistent read.
    pub fn host_scan(&self, ns: &str, prefix: &str) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(HOST)?;
        let mut out = Vec::new();
        for kv in t.range((ns, prefix)..)? {
            let (k, v) = kv?;
            let (kns, kkey) = k.value();
            if kns != ns || !kkey.starts_with(prefix) {
                break;
            }
            out.push((kkey.to_owned(), v.value().to_vec()));
        }
        Ok(out)
    }

    /// Apply several puts and deletes in **one** durable transaction: all or none.
    pub fn host_batch(&self, ops: &[HostOp<'_>]) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(HOST)?;
            for op in ops {
                match *op {
                    HostOp::Put { ns, key, value } => {
                        t.insert((ns, key), value)?;
                    }
                    HostOp::Delete { ns, key } => {
                        t.remove((ns, key))?;
                    }
                }
            }
        }
        w.commit()?;
        Ok(())
    }
}

/// Planted faults of the log entry's body (test builds only), each caught by its row in
/// `tests.rs`: installed per thread, for one call, by the row from `MPC_ENTRY_PLANT`.
#[cfg(test)]
pub(crate) mod plant {
    use std::cell::Cell;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum EntryPlant {
        /// A Yrs entry is written as version 4 (`yrs-as-version-4`).
        YrsAsVersion4,
        /// [`super::DocStore::load`] skips the entries' engine check
        /// (`load-skips-engine-check`).
        LoadSkipsEngineCheck,
        /// [`super::Loaded::yrs_updates`] skips a native entry instead of refusing the log
        /// (`native-via-yrs-replay`).
        NativeViaYrsReplay,
        /// [`super::DocStore::compact`] writes a native doc's snapshot instead of refusing it
        /// (`native-snapshot-unguarded`).
        NativeSnapshotUnguarded,
    }

    impl EntryPlant {
        fn named(name: &str) -> Option<Self> {
            Some(match name {
                "yrs-as-version-4" => EntryPlant::YrsAsVersion4,
                "load-skips-engine-check" => EntryPlant::LoadSkipsEngineCheck,
                "native-via-yrs-replay" => EntryPlant::NativeViaYrsReplay,
                "native-snapshot-unguarded" => EntryPlant::NativeSnapshotUnguarded,
                _ => return None,
            })
        }
    }

    thread_local! {
        static PLANT: Cell<Option<EntryPlant>> = const { Cell::new(None) };
    }

    /// Whether `p` is planted on this thread.
    pub(crate) fn planted(p: EntryPlant) -> bool {
        PLANT.with(|c| c.get() == Some(p))
    }

    /// Run `f` with `p` planted on this thread when `MPC_ENTRY_PLANT` names it (printed
    /// either way, since a job's record shows the variable's name, not its value); any other
    /// value is refused, so a misspelt plant can't pass as a clean run.
    pub(crate) fn under<R>(p: EntryPlant, f: impl FnOnce() -> R) -> R {
        let v = std::env::var("MPC_ENTRY_PLANT");
        println!("MPC_ENTRY_PLANT={}", v.as_deref().unwrap_or("(unset)"));
        let on = match v.as_deref() {
            Ok(name) => match EntryPlant::named(name) {
                Some(named) => named == p,
                None => unreachable!("MPC_ENTRY_PLANT={name}: no such plant"),
            },
            Err(_) => false,
        };
        if !on {
            return f();
        }
        PLANT.with(|c| c.set(Some(p)));
        let r = f();
        PLANT.with(|c| c.set(None));
        r
    }
}

#[cfg(test)]
mod cache_tests;
#[cfg(test)]
pub(crate) mod engine_switch_tests;
#[cfg(test)]
mod features_tests;
#[cfg(test)]
mod lock_tests;

/// A log row as a load reads it: decoded, refused when a purge left it redacted past the
/// snapshot, and of the doc's engine (`engine`).
fn load_entry(engine: &EntryEngine, bytes: &[u8]) -> Result<LogEntry, StoreError> {
    #[cfg(test)]
    LOG_ROWS_DECODED.with(|n| n.set(n.get() + 1));
    let (e, redacted) = dec_entry_full(bytes)?;
    if redacted.is_some() {
        // a purge snapshots past every entry it redacts
        return Err(StoreError::Corrupt("purged log entry after the snapshot"));
    }
    #[cfg(test)]
    let skip = plant::planted(plant::EntryPlant::LoadSkipsEngineCheck);
    #[cfg(not(test))]
    let skip = false;
    if !skip {
        engine.check(&e.body)?;
    }
    Ok(e)
}

#[cfg(test)]
thread_local! {
    /// Test builds only: the log rows this thread's loads decoded ([`load_entry`]).
    pub(crate) static LOG_ROWS_DECODED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[cfg(not(feature = "native"))]
mod native_absent_tests;
#[cfg(all(test, feature = "native"))]
mod native_cut_tests;
#[cfg(all(test, feature = "native"))]
pub(crate) mod native_doc_tests;
#[cfg(all(test, feature = "native"))]
mod native_lent_tests;
#[cfg(all(test, feature = "native"))]
mod native_mode_tests;
#[cfg(all(test, feature = "native"))]
mod native_purge_tests;
#[cfg(all(test, feature = "native"))]
mod native_root_kind_tests;
#[cfg(all(test, feature = "native"))]
mod native_structured_tests;
#[cfg(all(test, feature = "native"))]
mod native_switch_tests;
#[cfg(all(test, feature = "native"))]
mod native_tests;
#[cfg(test)]
mod tests;
