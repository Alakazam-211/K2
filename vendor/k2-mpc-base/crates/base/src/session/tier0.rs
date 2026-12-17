//! Tier 0: multiplayer basics for **any** file (images, PDFs, office files, binaries) with
//! no type pack. A blob doc is a pointer to a blob ([`crate::blob`]); its versions are the
//! pointer's history. People and agents get presence, a lease, `write --base` with no
//! last-writer-wins, versions and restore. Desktop apps ignore leases, so a save that lands
//! under a lease (or over a version the file didn't have yet) is merged by a pack that can
//! (tier 0.5), and otherwise kept: the save becomes current, and what it replaced stays a
//! version **and** is written to a conflict copy (beside the file, or in the folder the host
//! chooses, [`Host::conflict_dir`]). Never lost.
//!
//! The contract is in `docs/SESSIONS.md`, "Tier 0".

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use super::beneath::{self, Beneath, Refusal};
use super::config::Config;
use super::disk::{self, DiskCheck, DiskState, FileStat, FlushOutcome, NotWritten, Probe};
use super::error::{Result, SessionError};
use super::host::{Action, AuditEvent, Host, LeaseEnd, LeaveReason, Need, PurgedScope};
use super::live::{probe_error, probe_problem, Joined, NotReached, PurgeOutcome};
use super::pack::Declined;
use super::participant::{
    ConnId, Participant, ParticipantKind, RosterEntry, Stay, EXTERNAL_PID, IMPORT_PID,
};
use super::presence::{self, Presence};
use super::ratelimit::Bucket;

mod annot;
mod base;
mod batch;
mod index_page;
mod index_read;
mod index_tool;
mod node_claims;
mod opened;
mod promote;
mod revert;
mod struct_index;
mod verb_log;
mod verbs;
use crate::anchor::{AnchorJudgment, AnchorRules, CandidateWhy};
use crate::blob::{
    BlobError, BlobId, BlobReader, BlobStore, CheapSet, HintSource, LockWait, VersionPut,
};
use crate::index::{Fingerprint, IndexDraft, IndexLimits, IndexNode, IndexRefused, IndexSpec};
use crate::store::{
    Approval, ApprovalState, BlobReason, BlobSync, BlobVersion, ChunkCommit, DocId, DocKey,
    DocMeta, DocStore, PurgeCounts, StoreError, VersionId, BLOB_DOC_PACK,
};
pub use batch::BatchCall;
pub use index_read::INDEX_ADDRS_MAX;
pub use node_claims::NODE_CLAIM_ROOT;
pub use promote::{Promoted, Promotion};
pub use revert::RevertWhat;
pub use struct_index::{IndexInput, IndexJob};
pub use verbs::{
    BlobPlan, BlobVerb, BlobVerbCtx, BlobVerbFn, BlobVerbKind, BlobVerbOut, BlobVerbRefused,
    MergeBound, Span, VerbInput, VerbMerge, BASE_REPLANS_MAX,
};

/// The participant a pack's merge of a conflicting save is attributed to (tier 0.5).
pub const MERGE_PID: &str = "kit:merge";

/// Longest view region ([`BlobSession::set_region`]), in bytes.
pub const REGION_MAX_BYTES: usize = 256;

/// What a pack's three-way byte merge produced ([`BlobPack::merge3_bytes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobMerge {
    /// The merged file.
    Merged(Vec<u8>),
    /// The changes overlap: keep both (the conflict copy).
    Conflict,
    /// This pack can't merge these bytes.
    Unsupported,
}

/// What the kit knows a save was made on ([`SaveMerge::base_is`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SaveBase {
    /// The host said the app opened this version ([`BlobSession::note_opened`]), and the pin
    /// checked out.
    Opened,
    /// The save's own stamp names this version as the one it was made on
    /// ([`BlobPack::save_lineage`]).
    Stamped,
    /// Not a save: the kit's revert of one version ([`BlobSession::run_revert`]), with `base`
    /// that version, `ours` head and `theirs` the version before it, so the merge takes that
    /// version's change away from head.
    Revert,
}

/// What a save's own stamp says ([`BlobPack::save_lineage`]): its id, and the id of the save it
/// was made on, as the format writes them (opaque to the kit, compared byte for byte).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Lineage {
    pub this: Vec<u8>,
    pub made_on: Option<Vec<u8>>,
}

impl Lineage {
    pub fn new(this: Vec<u8>, made_on: Option<Vec<u8>>) -> Self {
        Lineage { this, made_on }
    }
}

/// How many of a doc's latest versions the kit reads to find the one a save's stamp names
/// ([`BlobPack::save_lineage`]); a stamp naming none of them is another writer's line.
pub const LINEAGE_VERSIONS_READ: usize = 32;

/// An outside save to merge from a base the kit knows ([`BlobPack::merge3_known`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SaveMerge<'a> {
    /// The version the save was made on: what the app opened.
    pub base: &'a [u8],
    /// The doc's current version.
    pub ours: &'a [u8],
    /// The save.
    pub theirs: &'a [u8],
    pub base_is: SaveBase,
}

/// What a file type adds to tier 0. Every method has a default, so tier 0 for any file is
/// [`AnyFile`]; a later pack (tier 0.5) supplies [`BlobPack::merge3_bytes`] to turn
/// conflicting saves into merges.
pub trait BlobPack: Send + Sync {
    /// Whether [`BlobPack::merge3_bytes`] can do anything (the kit then reads base, ours and
    /// theirs into memory, up to [`Config::blob_merge_max_bytes`] each). Default: no.
    fn can_merge(&self) -> bool {
        false
    }

    /// Merge `ours` (the doc's current version) and `theirs` (what another program saved)
    /// from `base` (what the file held before). Called with the session locked: bounded, no
    /// I/O. Default: [`BlobMerge::Unsupported`].
    fn merge3_bytes(&self, base: &[u8], ours: &[u8], theirs: &[u8]) -> BlobMerge {
        let _ = (base, ours, theirs);
        BlobMerge::Unsupported
    }

    /// Merge a save whose base the kit knows ([`SaveMerge::base_is`]): the version the app
    /// opened ([`BlobSession::note_opened`]). The kit asks it even after it wrote the file
    /// since the last outside save, where it keeps both without asking
    /// [`BlobPack::merge3_bytes`]: the base predates its write. Called with the session locked:
    /// bounded, no I/O. Default: [`BlobPack::merge3_bytes`] on the known base.
    fn merge3_known(&self, m: &SaveMerge<'_>) -> BlobMerge {
        self.merge3_bytes(m.base, m.ours, m.theirs)
    }

    /// **What a save says it was made on**, from the format's own save stamp (an XMP
    /// `InstanceID` and the history entry naming the save before it, say): `None` when the
    /// bytes carry none. The kit asks it of an outside save (for a pack that can merge) and of
    /// the doc's latest versions ([`LINEAGE_VERSIONS_READ`]): when the save's `made_on` is a
    /// version's `this`, that version is the save's base ([`SaveBase::Stamped`]), ahead of a
    /// pin; when it is none of them, the save was made on another writer's line, and it keeps
    /// both. Bounded, no I/O. Default: `None`.
    fn save_lineage(&self, bytes: &[u8]) -> Option<Lineage> {
        let _ = bytes;
        None
    }

    /// The conflict copy's file name (in the conflict-copy folder: the file's own, or
    /// [`Host::conflict_dir`]'s) for the file `file_name`, made at `at_ms` (host clock, ms
    /// since the Unix epoch), holding `who`'s content. Default [`conflict_copy_name`]. A name
    /// with a path separator, or `.`/`..`, falls back to the default; an existing file is
    /// never overwritten (the kit adds ` 2`, ` 3`...).
    fn conflict_copy_name(&self, file_name: &str, at_ms: u64, who: &str) -> String {
        conflict_copy_name(file_name, at_ms, who)
    }

    /// `Some` turns the structure index on (`docs/SESSIONS.md`, "The structure index").
    /// Default `None`.
    fn index_spec(&self) -> Option<IndexSpec> {
        None
    }

    /// Read one version into nodes: forward only, it may stop early (the kit reads the rest
    /// and only records after a verified end). Called off the session lock, possibly in
    /// another process, on hostile bytes: bounded by `limits`. Default
    /// [`IndexRefused::Unsupported`].
    fn index(
        &self,
        src: &mut dyn Read,
        size: u64,
        limits: &IndexLimits,
    ) -> std::result::Result<IndexDraft, IndexRefused> {
        let _ = (src, size, limits);
        Err(IndexRefused::Unsupported)
    }

    /// The file-type half of an anchor's state (`docs/SESSIONS.md`, "Anchors"): `now` holds
    /// the anchor's key in a later version; is it still the node `was` describes? `hint` is
    /// what this pack put on the anchor. Bounded, no I/O: it runs once per anchor read, and
    /// inside a store transaction when an index is recorded. Default
    /// [`crate::anchor::judge_by_default`]: another kind is
    /// [`AnchorJudgment::KindChanged`]; renamed, moved past its old diagonal and with other
    /// content is [`AnchorJudgment::IdentityDoubt`]; a plain rename or move is the same node.
    /// `was` is the anchored version's node (its content hash included), so a judge never
    /// needs that version's index.
    fn judge_anchor(
        &self,
        was: &Fingerprint,
        hint: Option<&str>,
        now: &IndexNode,
    ) -> AnchorJudgment {
        let _ = hint;
        crate::anchor::judge_by_default(was, now)
    }

    /// The anchor's key is gone (or held by several nodes): is `node` a candidate a person
    /// may re-anchor to? Never taken by the kit. Bounded, no I/O. Default
    /// [`crate::anchor::candidate_by_default`]: the same kind, with a weak ID in common or the
    /// same name.
    fn anchor_candidate(
        &self,
        was: &Fingerprint,
        hint: Option<&str>,
        node: &IndexNode,
    ) -> Option<CandidateWhy> {
        let _ = hint;
        crate::anchor::candidate_by_default(was, node)
    }

    /// The pack's view schema, with its
    /// [`crate::view_index::BlobView`]: how a version's structure index maps to the view index
    /// ([`crate::view_index::ViewIndex::blob`], [`BlobSession::view_index`]). The same schema
    /// as the pack's live side ([`super::Pack::view_schema`]), so both tiers give one shape.
    /// Default `None`.
    fn view_schema(&self) -> Option<crate::view_index::ViewSchema> {
        None
    }

    /// As [`super::Pack::view_derive`], on the blob tier: `source` is the version's index
    /// ([`crate::view_index::ViewSource::Blob`]; no carrier: the blob tier reads no file bytes).
    fn view_derive(
        &self,
        source: crate::view_index::ViewSource<'_>,
        index: &mut crate::view_index::ViewIndex,
    ) {
        let _ = (source, index);
    }

    /// Whether an agent may `write` this type. Default [`AgentWrites::Allowed`]. A pack that
    /// never takes agent-written bytes returns [`AgentWrites::Refused`]: `write` and
    /// `expect_save` by a [`ParticipantKind::Agent`] are then refused (`MPC-E715`), its verbs
    /// too; [`AgentWrites::VerbsOnly`] refuses an agent's `write` and `expect_save` the same way
    /// and admits its verbs. A restore makes no new bytes and stays allowed.
    fn agent_writes(&self) -> AgentWrites {
        AgentWrites::Allowed
    }

    /// Where a chunked version of this type may be cut besides its content (`docs/SESSIONS.md`,
    /// "Chunked versions"): byte offsets from the file's own structure, such as a zip's member
    /// boundaries read from its central directory, in increasing order, each inside the file.
    /// **Allowed cut points, never required ones**: the kit checks them (one offset outside the
    /// file, or out of order, and it ignores them all, counted in
    /// [`crate::blob::BlobStats::chunk_hints_ignored`]), merges those closer than the chunk
    /// minimum (the first of a run kept), caps their number, and cuts by content between them,
    /// so a span longer than the chunk maximum is still cut at the maximum, and content cuts
    /// still happen inside spans. **Pure**: the offsets depend on `bytes` only (no state, no
    /// clock, no I/O), so the same bytes always cut the same way; nothing reads them back, and a
    /// version cut at hints reads through any pack. Asked only for a version of at most
    /// [`BlobPack::chunk_hints_up_to`] bytes, which the kit reads into memory for it, possibly
    /// with the session locked: bounded. Default: none.
    fn chunk_hints(&self, bytes: &[u8]) -> Vec<u64> {
        let _ = bytes;
        Vec::new()
    }

    /// The largest version the kit reads into memory to ask [`BlobPack::chunk_hints`]; a larger
    /// one is cut by content only. Default 0: never asked.
    fn chunk_hints_up_to(&self) -> u64 {
        0
    }

    /// **The file type's own verbs** (`docs/SESSIONS.md`, "Verbs on a blob doc"): each a pure
    /// function from a version's bytes and its arguments to a plan, the byte ranges to replace
    /// ([`BlobPlan`]); the kit applies the plan, checks the output with the pack's own index,
    /// and records one version. [`BlobSession::run_tool`] runs them;
    /// [`crate::parity::Registry::for_blob_pack`] lists them and checks them. Default: none.
    fn verbs(&self) -> &'static [BlobVerb] {
        &[]
    }

    /// **Whether this file type keeps a verb log per version** (`docs/SESSIONS.md`, "The verb
    /// log of a version"): the calls its verbs made a version with, their arguments included,
    /// which the pack records once the version is made ([`BlobSession::record_verb_log`]) and
    /// anyone with history reads back ([`BlobSession::verb_log`]). A log holds content (a
    /// call's arguments), so the kit removes it with a purge, an erasure and retention, as it
    /// removes the version's content. Default `false`: the kit refuses a log, and stores none.
    fn keeps_verb_log(&self) -> bool {
        false
    }

    /// **Whether an outside save keeps this file type's node keys** (`docs/SESSIONS.md`, "Across
    /// an outside save"): asked of each version another program saved (an outside save taken
    /// in, or one kept as a conflict) when a structure read crosses it, with the version's index
    /// and the index of the version before it ([`SaveFacts`]). [`SavePairing::Proven`]: the
    /// kit answers diffs and anchors across it plainly; [`SavePairing::Reissues`]: a diff
    /// across it is refused (`MPC-E722`) and an anchor across it is never attached;
    /// [`SavePairing::Unknown`]: the kit judges each key it pairs across the save, the node
    /// before against the node after ([`BlobPack::judge_across_save`]). Kit writes, verbs and
    /// merges aren't asked: the kit made them. Bounded, no I/O. Default: `Unknown`.
    fn save_pairing(&self, facts: &SaveFacts<'_>) -> SavePairing {
        let _ = facts;
        SavePairing::Unknown
    }

    /// Whether `now`, the node holding a key in an outside save, is the node `was` (the node
    /// holding it in the version just before the save) describes ([`BlobPack::save_pairing`]
    /// `Unknown`). Default: this pack's [`BlobPack::judge_anchor`], then, where it finds the same
    /// node, the kit's tighter rule across a save
    /// ([`crate::anchor::judge_across_save_by_default`]: renamed and either its content changed
    /// or it moved past its diagonal). A pack with a judge of its own that should stand alone
    /// across a save returns its own here. Bounded, no I/O.
    fn judge_across_save(
        &self,
        was: &Fingerprint,
        hint: Option<&str>,
        now: &IndexNode,
    ) -> AnchorJudgment {
        match self.judge_anchor(was, hint, now) {
            AnchorJudgment::Same | AnchorJudgment::HintOff => {
                crate::anchor::judge_across_save_by_default(was, now)
            }
            other => other,
        }
    }

    /// **How far a hold on a node of `kind` reaches** (`docs/SESSIONS.md`, "Claims on nodes"):
    /// under [`crate::session::ClaimPolicy::Respect`] an agent's verb that changes a node
    /// inside the reach of a node someone else holds is refused (`MPC-E301`), the reach read at
    /// the version the verb runs on. Bounded, no I/O. Default [`HoldReach::Node`].
    fn hold_reach(&self, kind: &str) -> HoldReach {
        let _ = kind;
        HoldReach::Node
    }

    /// The pack's own refusals, by id (`<PACK>-Ennn`, the index's pack name upper-cased), as
    /// [`super::Pack::errors`]: what its verbs return as [`BlobVerbRefused::pack`]. Default:
    /// none.
    fn errors(&self) -> &'static [crate::errors::ErrorEntry] {
        &[]
    }
}

/// How far a hold (a claim on nodes) on a node of one kind reaches ([`BlobPack::hold_reach`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HoldReach {
    /// The node itself.
    Node,
    /// The node and everything under it (a block: its definition).
    Subtree,
    /// The node and every node whose attribute `attr` is the node's key (a layer: each entity
    /// on it), at the version a verb runs on, so members added after the hold are covered.
    Members(&'static str),
}

/// Whether an outside save keeps a file type's node keys ([`BlobPack::save_pairing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SavePairing {
    /// The writer keeps every key's meaning: answers across the save are plain.
    Proven,
    /// Not known: each key paired across the save is judged, node before against node after.
    Unknown,
    /// The writer reissues keys (a key may name another thing after the save): diffs across it
    /// are refused, anchors across it are never attached.
    Reissues,
}

impl SavePairing {
    /// Its word: `proven`, `unknown`, `reissues`.
    pub const fn name(self) -> &'static str {
        match self {
            SavePairing::Proven => "proven",
            SavePairing::Unknown => "unknown",
            SavePairing::Reissues => "reissues",
        }
    }
}

/// What [`BlobPack::save_pairing`] judges an outside save by: the save's version and its index
/// (`after`, its root attributes in `after.attrs`), and the index of the version before it
/// (`before`), both read from the stored rows.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SaveFacts<'a> {
    pub version: VersionId,
    /// The save was kept as a conflict (the version it replaced went to a conflict copy).
    pub kept_conflict: bool,
    pub before: &'a crate::index::IndexView,
    pub after: &'a crate::index::IndexView,
}

/// A tier-0 pack's cut hints ([`BlobPack::chunk_hints`]), as the blob store takes them with a
/// chunked write.
pub(crate) struct PackHints<'a>(pub(crate) &'a dyn BlobPack);

impl HintSource for PackHints<'_> {
    fn up_to(&self) -> u64 {
        self.0.chunk_hints_up_to()
    }
    fn hints(&self, bytes: &[u8]) -> Vec<u64> {
        self.0.chunk_hints(bytes)
    }
}

/// Whether agents may write a blob type ([`BlobPack::agent_writes`]). A rule about the file
/// type, not a right a person can grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AgentWrites {
    /// Agents write as anyone with edit.
    Allowed,
    /// Agents can't write this type: they propose (a new file, a comment). Its verbs refuse
    /// them too.
    Refused,
    /// Agents change this type only through its verbs ([`BlobPack::verbs`]), which the kit
    /// checks: an agent's whole-file `write` and `expect_save` are refused (`MPC-E715`); its
    /// verbs run as anyone's.
    VerbsOnly,
}

/// A blob pack's anchor rules ([`BlobPack::judge_anchor`], [`BlobPack::anchor_candidate`]).
pub(crate) struct PackRules<'a>(pub &'a dyn BlobPack);

impl AnchorRules for PackRules<'_> {
    fn judge(&self, was: &Fingerprint, hint: Option<&str>, now: &IndexNode) -> AnchorJudgment {
        self.0.judge_anchor(was, hint, now)
    }

    fn candidate(
        &self,
        was: &Fingerprint,
        hint: Option<&str>,
        node: &IndexNode,
    ) -> Option<CandidateWhy> {
        self.0.anchor_candidate(was, hint, node)
    }
}

/// Whether the kit put `v`'s content in the file: a participant's write, a restore, a merge,
/// or a first version made from bytes (not read from the file). An outside save
/// (`External`) and a first version read from the file (`Import`, via `disk`) are the file's
/// own. Reads only persisted fields (the version's reason, via and author), so it holds
/// across a restart.
fn kit_wrote(v: &BlobVersion) -> bool {
    match v.reason {
        BlobReason::External => false,
        BlobReason::Import => v.via != "disk",
        BlobReason::Write | BlobReason::Restore | BlobReason::Merged => v.author != EXTERNAL_PID,
    }
}

/// What an outside save's own stamp says of its base ([`BlobPack::save_lineage`]).
enum Stamp {
    /// No stamp, or one naming no earlier save: as with none.
    None,
    /// The version (its blob) the stamp names.
    Base(BlobId),
    /// A stamp naming no version of the latest [`LINEAGE_VERSIONS_READ`]: another writer's.
    Unknown,
}

/// The planted fault [`crate::differential::OpenedMutant::StampIgnored`].
fn stamp_ignored() -> bool {
    plant_on!(
        crate::differential::opened_mutant()
            == Some(crate::differential::OpenedMutant::StampIgnored)
    )
}

/// The planted fault [`crate::differential::OpenedMutant::OpenedIgnored`]: a save merges as if
/// there were no pin.
fn opened_ignored() -> bool {
    plant_on!(
        crate::differential::opened_mutant()
            == Some(crate::differential::OpenedMutant::OpenedIgnored)
    )
}

/// The planted fault [`crate::differential::OpenedMutant::BaseIsAlwaysKnown`]: with no pin, a
/// save over the kit's write merges from the synced version as if it were known.
fn base_always_known() -> bool {
    plant_on!(
        crate::differential::opened_mutant()
            == Some(crate::differential::OpenedMutant::BaseIsAlwaysKnown)
    )
}

/// The planted fault [`crate::differential::Tier0Mutant::StaleAfterKitWriteIgnored`].
fn stale_after_kit_write_ignored() -> bool {
    plant_on!(
        crate::differential::tier0_mutant()
            == Some(crate::differential::Tier0Mutant::StaleAfterKitWriteIgnored)
    )
}

/// Tier 0 for any file: no merge, the default conflict-copy name.
#[derive(Debug, Clone, Copy, Default)]
pub struct AnyFile;

impl BlobPack for AnyFile {}

/// `name (conflict <who> YYYY-MM-DD HHMMSS).ext`, in UTC. `who` is made safe for a
/// file name (no separators or control characters, at most 64 characters; `someone` when
/// empty).
pub fn conflict_copy_name(file_name: &str, at_ms: u64, who: &str) -> String {
    let (stem, ext) = split_ext(file_name);
    let secs = at_ms / 1000;
    let (y, mo, d) = civil_from_days((secs / 86_400) as i64);
    let t = secs % 86_400;
    let who: String = who
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(64)
        .collect();
    let who = match who.trim() {
        "" => "someone",
        w => w,
    };
    format!(
        "{stem} (conflict {who} {y:04}-{mo:02}-{d:02} {:02}{:02}{:02}){ext}",
        t / 3600,
        t / 60 % 60,
        t % 60
    )
}

/// `("report", ".pdf")`; a leading dot is part of the stem (`.bashrc` has no extension).
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// Days since 1970-01-01 to a proleptic Gregorian date (H. Hinnant's algorithm).
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// The doc's lease, as [`BlobSession::lease`] and the status show it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LeaseInfo {
    /// The holder (a pid: any of its connections may write, renew or release).
    pub pid: String,
    pub name: String,
    pub acquired_ms: u64,
    pub expires_ms: u64,
    /// Taken automatically for the length of one write.
    pub auto: bool,
}

/// Returned by [`BlobSession::read`]. Leases never block reads.
#[non_exhaustive]
pub struct BlobRead {
    pub version: VersionId,
    pub info: BlobVersion,
    /// The bytes, verified as they stream: only a clean end means they are good.
    pub reader: BlobReader,
}

/// The host's choices for one tier-0 write ([`BlobSession::write_with`],
/// [`BlobSession::write_bytes_with`], [`BlobSession::expect_save_with`],
/// [`BlobSession::restore_with`]): the host-given turn, and what an agent's write does about
/// others' holds on nodes.
/// `#[non_exhaustive]`: start from [`BlobWriteOptions::default`] (or `new`) and use the
/// setters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlobWriteOptions {
    /// The host-given turn of this call ([`crate::turn`]; default `None`): stored with the
    /// version it records ([`BlobVersion::turn`]).
    pub turn: Option<crate::turn::Turn>,
    /// What an agent's whole-file write does about others' holds on nodes (default
    /// [`super::ClaimPolicy::Ignore`]). Under [`super::ClaimPolicy::Respect`], while others
    /// hold nodes, the write is read with the file type's index and refused when it changes a
    /// node inside a hold's reach (`MPC-E301`), or when its index can't be read within the
    /// limits (`MPC-E306`). A person's write is never refused.
    pub policy: super::ClaimPolicy,
}

impl BlobWriteOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The host-given turn of this call ([`crate::session::EditOptions::turn`]).
    pub fn turn(mut self, turn: crate::turn::Turn) -> Self {
        self.turn = Some(turn);
        self
    }

    /// What an agent's write does about others' holds ([`BlobWriteOptions::policy`]).
    pub fn policy(mut self, policy: super::ClaimPolicy) -> Self {
        self.policy = policy;
        self
    }
}

/// Returned by [`BlobSession::write`] and [`BlobSession::restore`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlobWriteResult {
    /// The current version after the call.
    pub version: VersionId,
    pub blob: BlobId,
    pub size: u64,
    /// False when the bytes equal the current version's (nothing new was recorded).
    pub changed: bool,
    /// Whether the file was written back (false without a file, when it is missing, or when
    /// the write-back failed: it retries on `tick`).
    pub written: bool,
    /// [`BlobSession::record_saved`]: why nothing was recorded although the ticket was a good
    /// one (`changed` is then false). A host may show "saved, not credited": the file's bytes
    /// come in as an outside save. `None` everywhere else.
    pub not_recorded: Option<NotRecorded>,
}

/// Why [`BlobSession::record_saved`] recorded nothing for a ticket it issued
/// ([`BlobWriteResult::not_recorded`]). Information, not an error: the host did nothing wrong,
/// and the save comes in as an outside save instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotRecorded {
    /// The ticket was open longer than [`super::Config::save_ticket_ms`].
    Lapsed,
    /// The same participant took a newer ticket on the doc.
    Replaced,
    /// The ticket is from an earlier load of the doc (it unloaded, or the process restarted).
    Reloaded,
}

/// A host's announcement of a save it is about to make ([`BlobSession::expect_save`]), handed
/// back to [`BlobSession::record_saved`]. Opaque: it names one open expectation of one
/// connection on one doc, and is never reused (ids are unique in the process).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveTicket {
    id: u64,
    doc: DocId,
    /// The load of the doc that issued it ([`BlobSession`]'s `load`).
    load: u64,
    expires_ms: u64,
}

impl SaveTicket {
    /// When it lapses (host clock): [`super::Config::save_ticket_ms`] after `expect_save`.
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
}

/// How a ticket ended, for telling a late `record_saved` what happened to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    Lapsed,
    Replaced,
    /// Recorded, or refused at its record: a second record is a host bug.
    Used,
}

/// How many ended tickets a doc remembers (per load); an older one reads as invalid.
pub const SAVE_TICKETS_KEPT: usize = 1024;

/// The doc's open save ticket (at most one).
#[derive(Debug, Clone)]
struct Expected {
    id: u64,
    conn: ConnId,
    pid: String,
    base: VersionId,
    blob: BlobId,
    size: u64,
    expires_ms: u64,
}

/// Returned by [`BlobSession::set_approval`]: the version's approval record and, when it was
/// declined, the way back (for tier 0). A declined version stays: blobs have no
/// `revert`, so the person reverses it **explicitly** with `restore --version restore_to`;
/// the kit never restores on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlobApproval {
    /// The version the approval is for.
    pub version: VersionId,
    pub approval: Approval,
    /// Declined: the version before it, whose content `restore` makes current again.
    /// `None` when approved, or when that version was purged (its content is gone).
    pub restore_to: Option<VersionId>,
    /// Declined: the versions written after it, oldest first (empty when approved). Blobs
    /// don't merge, so restoring `restore_to` also replaces **their** content as the current
    /// one; they stay versions (restorable), but say so before restoring.
    pub later: Vec<VersionId>,
}

/// One author of a blob doc's history, in [`BlobBlame::authors`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlobAuthor {
    /// A pid, the kit's own (`kit:import`, `kit:external`), or an erased participant's
    /// pseudonym.
    pub pid: String,
    /// How many versions they set.
    pub versions: usize,
    /// When they last set one (host clock, ms).
    pub last_ms: u64,
}

/// Returned by [`BlobSession::blame`]: tier 0's blame is the pointer's history (the blob
/// is one opaque unit, the "whole blob" grain). Metadata only, no content.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlobBlame {
    /// The current version.
    pub version: VersionId,
    /// Who set it, when, through what, why, for whom (`author`, `at_ms`, `via`, `reason`,
    /// `on_behalf_of`, `restored_from`...).
    pub current: BlobVersion,
    /// How many versions the history holds (purged ones included: their entries stay).
    pub versions: usize,
    /// Everyone who set a version, most recent first.
    pub authors: Vec<BlobAuthor>,
    /// The approval state of the current version, when an agent wrote it on someone's
    /// behalf (as text blame's [`super::BlameLine::approval`]).
    pub approval: Option<ApprovalState>,
}

/// What a blob version was, in [`BlobLogEntry::kind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BlobLogKind {
    /// The doc's first content (`kit:import`).
    Import,
    /// A participant's `write --base`.
    Write,
    /// A participant restored version [`BlobLogEntry::of`] (a forward change).
    Restore,
    /// Another program saved the file (`kit:external`).
    External,
    /// Another program's save that conflicted (under a lease, or over a version the file
    /// didn't have yet): it became current, and what it replaced (the previous version) was
    /// kept, also as [`BlobLogEntry::conflict_copy`]. A conflict whose copy couldn't be
    /// written logs as [`BlobLogKind::External`] (the store records the copy, not the
    /// conflict).
    ConflictKept,
    /// Tier 0.5: a pack merged a conflicting save (`kit:merge`; the save is the entry
    /// before it).
    Merged,
}

/// One entry of [`BlobSession::log`]: one version. Field names follow the text log's
/// (`ChangeInfo`, `VersionInfo`) where they mean the same. Metadata only.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlobLogEntry {
    /// The version.
    pub id: VersionId,
    pub kind: BlobLogKind,
    /// For a restore, the version restored.
    pub of: Option<u64>,
    /// Who set it: a pid, or the kit's own (`kit:import`, `kit:external`, `kit:merge`).
    pub author: String,
    /// Their display name then.
    pub author_name: String,
    /// Surface: `"cli"`, `"tab"`, `"disk"`...
    pub via: String,
    /// When (host clock, ms).
    pub at_ms: u64,
    /// The person an agent wrote it for, as recorded on the version.
    pub on_behalf_of: Option<String>,
    /// Its name, if it was named.
    pub name: Option<String>,
    /// Purged: the entry stays, its content is gone.
    pub redacted: bool,
    /// Its size in bytes.
    pub size: u64,
    /// The file's modification time, when the content came from disk.
    pub mtime_ms: Option<u64>,
    /// The conflict copy this save made (resolved against the file's folder; the record as
    /// stored when the session has no file), whether or not it still exists.
    pub conflict_copy: Option<PathBuf>,
    /// The approval state of a version an agent wrote on someone's behalf (`log --pending`
    /// lists the `Pending` ones; [`BlobSession::set_approval`] settles them).
    pub approval: Option<ApprovalState>,
    /// The host-given turn of the call that set it ([`BlobVersion::turn`]).
    pub turn: Option<crate::turn::Turn>,
    /// The verb the kit ran to make it ([`BlobVersion::verb`]): `None` for every version no
    /// verb made.
    pub verb: Option<String>,
    /// A batch's calls ([`BlobVersion::calls`]); empty otherwise.
    pub calls: Vec<String>,
    /// The version a revert, undo or redo took away ([`BlobVersion::revert`]); `None`
    /// otherwise.
    pub reverts: Option<VersionId>,
}

/// Returned by [`BlobSession::status`]. Metadata only.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlobStatus {
    pub key: DocKey,
    pub version: VersionId,
    /// The current pointer: blob, size, mtime and who set it.
    pub current: BlobVersion,
    pub participants: usize,
    pub connections: usize,
    pub lease: Option<LeaseInfo>,
    /// `None` without a file.
    pub disk: Option<DiskState>,
    /// The doc's conflict copies that exist now (recorded by the kit; oldest first).
    pub conflict_copies: Vec<ConflictCopy>,
    /// Where the current version's structure index stands ([`BlobSession::index_status`]);
    /// `None` for a type with no index ([`BlobPack::index_spec`]).
    pub index: Option<crate::index::IndexStatus>,
    /// The merge bound against the current version ([`MergeBound`]): for a type whose pack can
    /// merge an outside save ([`BlobPack::can_merge`]), whether the file is small enough for
    /// it ([`Config::blob_merge_max_bytes`]); `None` for a type that can't merge.
    pub merge: Option<MergeBound>,
}

/// A conflict copy the kit wrote and recorded ([`BlobStatus::conflict_copies`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConflictCopy {
    /// Where it is now: the record resolved against the file's folder.
    pub path: PathBuf,
    /// The outside save that made it (the version that records it).
    pub version: VersionId,
    /// The version whose content it holds (what that save replaced).
    pub kept: VersionId,
    /// When it was written (host clock, ms).
    pub at_ms: u64,
}

/// A recorded conflict copy (from the versions), cached per session.
#[derive(Debug, Clone)]
struct CopyRec {
    version: VersionId,
    kept: VersionId,
    at_ms: u64,
    /// As recorded: a path relative to the file's folder (a plain file name when beside it,
    /// as every copy written by v0.3.x and earlier is).
    rec: String,
}

/// One connection to a blob doc: the shared presence core plus an opaque view region.
struct BMember {
    pres: Presence,
    region: Option<String>,
}

impl std::ops::Deref for BMember {
    type Target = Presence;
    fn deref(&self) -> &Presence {
        &self.pres
    }
}

impl std::ops::DerefMut for BMember {
    fn deref_mut(&mut self) -> &mut Presence {
        &mut self.pres
    }
}

struct BDisk {
    path: PathBuf,
    /// Canonical; the file must resolve inside it.
    root: PathBuf,
    /// What the file holds (as the kit last saw or wrote it).
    synced: BlobId,
    /// Recent own writes: a file holding one of them is an echo, never an outside edit.
    /// Cleared by every outside save taken in (v0.9.5: a write of ours from before a
    /// person's save, back again, is that person's save).
    own: VecDeque<BlobId>,
    /// The file as last seen, with git's racy mark (`disk::Seen`).
    stat: Option<disk::Seen>,
    /// The file holds an outside save the last look couldn't record: `stat` isn't kept, so every
    /// look tries it again, and nothing is written to the file meanwhile.
    unrecorded: Option<Unrecorded>,
    missing: bool,
    /// Why the file can't be a blob doc now (too large); writes are refused.
    declined: Option<String>,
    dirty_since: Option<u64>,
    last_check_ms: u64,
    /// Write-backs wait until then (host clock): after a `FileNow` pin, so the app reads the
    /// pinned version ([`crate::session::Config::opened_hold_ms`]); cleared by an outside save.
    /// In memory only.
    hold_until: Option<u64>,
}

/// An outside save in the file that couldn't be recorded ([`BDisk::unrecorded`]).
struct Unrecorded {
    id: BlobId,
    /// What the host was told: once, and again when the cause changes.
    error: String,
    /// The tick tries again from `next_ms` on, waiting twice as long after each failure (up to
    /// [`UNRECORDED_WAIT_MAX_MS`]): a try reads and copies the whole file. Anything else tries at
    /// once.
    next_ms: u64,
    wait_ms: u64,
}

/// The longest the tick waits between two tries at a save it couldn't record.
const UNRECORDED_WAIT_MAX_MS: u64 = 60_000;

struct BState {
    key: DocKey,
    /// Every App viewer's handles in this doc.
    handles: super::handles::Handles,
    store: Option<Arc<DocStore>>,
    closed: Option<SessionError>,
    vid: VersionId,
    /// The last of the doc's lost versions (grouped commits, `store/seq_floor.rs`; 0: none),
    /// read at the load: the next version is past it ([`BState::next_vid`]). A rollback closes
    /// the session, and the next load reads it again.
    lost_through: VersionId,
    cur: BlobVersion,
    members: Vec<BMember>,
    joins: u64,
    lease: Option<LeaseInfo>,
    buckets: HashMap<String, Bucket>,
    disk: Option<BDisk>,
    /// The doc's recorded conflict copies (loaded from the versions on first use).
    copies: Option<Vec<CopyRec>>,
    /// Copies a person edited (their bytes no longer match their version), by path, at the
    /// stat they had: never deleted, and not re-hashed until they change.
    copies_edited: HashMap<PathBuf, disk::Seen>,
    /// When the conflict-copy cleanup last ran (host clock).
    last_cleanup_ms: Option<u64>,
    /// The open save ticket ([`BlobSession::expect_save`]); in memory only, so an unload
    /// drops it.
    expected: Option<Expected>,
    /// The open ticket's stored bytes (by ticket id), committed with its version: a chunked
    /// put holds its marks and the doc's lock until the ticket ends.
    ticket_put: Option<(u64, VersionPut)>,
    /// Tickets that ended this load, newest last, at most [`SAVE_TICKETS_KEPT`]: (id,
    /// connection, how).
    ended: VecDeque<(u64, ConnId, Ended)>,
    /// Live claims on index nodes ([`BlobSession::claim_nodes`]), oldest first; memory only.
    node_claims: Vec<node_claims::NodeClaim>,
    /// The pin when the plant `OpenedInMemory` keeps it in memory only (test-only use).
    opened_mem: Option<crate::store::OpenedRec>,
}

impl BState {
    /// The version the doc's next commit takes: past head and past its lost versions.
    fn next_vid(&self) -> VersionId {
        self.vid.max(self.lost_through) + 1
    }
}

const OWN_WRITES_KEPT: usize = 8;

/// Write a conflict copy of the file at `real` (its name `file_name`), filled by `fill`
/// (atomic, never over an existing file), beside the file or in [`Host::conflict_dir`]'s
/// folder (created if missing). Its name: the host's ([`Host::conflict_copy_name`]) first,
/// then `pack_name`'s, then the kit's ([`conflict_copy_name`]); a name with a path separator,
/// or `.`/`..`, is passed over, and ` 2`, ` 3`... are added while the name is taken. Tier 0
/// writes a blob version this way, and a keyed live doc the kit's version an outside save
/// replaced. Returns the copy's record (its path relative to the file's folder: a plain file
/// name when beside it), `None` when it wasn't written (no folder, no free name), or what
/// failed, for the caller's disk error.
///
/// `file` is the file beneath its root. The copy's folder, and the copy, are made beneath the
/// root (`beneath.rs`: never through a link, a link on the way refusing the copy) when the
/// folder is under it; a folder the host keeps outside the root is its own: made as given, and
/// only the copy's name is opened in it.
pub(super) fn place_conflict_copy(
    host: &dyn Host,
    pack_name: &dyn Fn(&str, u64, &str) -> String,
    file: &Beneath,
    file_name: &str,
    who: &str,
    now: u64,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> std::result::Result<Option<String>, (String, String)> {
    let real = file.path();
    let Some(base) = real.parent() else {
        return Ok(None);
    };
    let dir = match host.conflict_dir(&real) {
        None => file.parent(),
        Some(d) => {
            let what = || format!("the conflict-copy folder {}", d.display());
            match Beneath::new(file.root(), &d) {
                Ok(at) => match beneath::create_dirs(&at) {
                    Ok(Ok(())) => at,
                    Ok(Err(r)) => return Err((what(), r.describe().to_owned())),
                    Err(e) => return Err((what(), e.to_string())),
                },
                // the host's own folder, outside the root
                Err(_) => match fs::create_dir_all(&d).and_then(|()| fs::canonicalize(&d)) {
                    Ok(c) => Beneath::at_root(&c),
                    Err(e) => return Err((what(), e.to_string())),
                },
            }
        }
    };
    let usable = |n: &String| !(n.is_empty() || n == "." || n == ".." || n.contains(['/', '\\']));
    let name = match host.conflict_copy_name(file_name, now, who) {
        Some(n) if usable(&n) => n,
        _ => {
            let n = pack_name(file_name, now, who);
            if usable(&n) {
                n
            } else {
                conflict_copy_name(file_name, now, who)
            }
        }
    };
    let (stem, ext) = split_ext(&name);
    let mut chosen = None;
    for n in 1..=99 {
        let candidate = if n == 1 {
            name.clone()
        } else {
            format!("{stem} {n}{ext}")
        };
        let free = matches!(
            beneath::stat(&dir.child(OsStr::new(&candidate))),
            Ok(Err(Refusal::Missing))
        );
        if free {
            chosen = Some(candidate);
            break;
        }
    }
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let target = dir.child(OsStr::new(&chosen));
    let Some(rec) = relative_path(base, &target.path())
        .to_str()
        .map(str::to_owned)
    else {
        return Err((
            "the conflict copy's path".into(),
            "not UTF-8: not written".into(),
        ));
    };
    match disk::atomic_write_at(&target, disk::Place::Create, fill) {
        Ok(Ok(_)) => Ok(Some(rec)),
        Ok(Err(NotWritten::Refused(p))) => Err((
            "writing the conflict copy".into(),
            probe_problem(&target.path(), &p),
        )),
        // a write meant to create never gives up this way (only a write-back does)
        Ok(Err(NotWritten::Replaced)) => Err((
            "writing the conflict copy".into(),
            "another file took its place: not written".into(),
        )),
        Err(e) => Err(("writing the conflict copy".into(), e.to_string())),
    }
}

/// `target` relative to `base` (both absolute and canonical): `..` up to their common
/// prefix, then down.
fn relative_path(base: &Path, target: &Path) -> PathBuf {
    let b: Vec<Component<'_>> = base.components().collect();
    let t: Vec<Component<'_>> = target.components().collect();
    let common = b.iter().zip(&t).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c.as_os_str());
    }
    out
}

/// A recorded copy's path: `rec` joined to the file's folder `base`, `..` resolved lexically
/// (`base` is canonical). An absolute `rec` stands on its own.
pub(super) fn resolve_copy(base: &Path, rec: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for c in Path::new(rec).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A doc's blob versions as log entries, oldest first (a blob doc's `log`; a promoted
/// doc's tier-0 history). `base`: the file's folder, against which conflict copies resolve.
pub(super) fn blob_log(
    store: &DocStore,
    doc_id: DocId,
    base: Option<&Path>,
) -> Result<Vec<BlobLogEntry>> {
    let approvals: HashMap<VersionId, ApprovalState> = store
        .blob_approvals(doc_id)?
        .into_iter()
        .map(|(v, a)| (v, a.state))
        .collect();
    Ok(store
        .blob_versions(doc_id)?
        .into_iter()
        .map(|(id, v)| {
            let kind = match v.reason {
                BlobReason::Import => BlobLogKind::Import,
                BlobReason::Write => BlobLogKind::Write,
                BlobReason::Restore => BlobLogKind::Restore,
                BlobReason::External if v.conflict_copy.is_some() => BlobLogKind::ConflictKept,
                BlobReason::External => BlobLogKind::External,
                BlobReason::Merged => BlobLogKind::Merged,
            };
            let conflict_copy = v.conflict_copy.as_deref().map(|c| match base {
                Some(b) => resolve_copy(b, c),
                None => PathBuf::from(c),
            });
            BlobLogEntry {
                id,
                kind,
                of: v.restored_from,
                author: v.author,
                author_name: v.author_name,
                via: v.via,
                at_ms: v.at_ms,
                on_behalf_of: v.on_behalf_of,
                name: v.name,
                redacted: v.redacted,
                size: v.size,
                mtime_ms: v.mtime_ms,
                conflict_copy,
                approval: approvals.get(&id).copied(),
                turn: v.turn,
                verb: v.verb,
                calls: v.calls,
                reverts: v.revert.map(|r| r.version),
            }
        })
        .collect())
}

/// A loaded blob doc and the people and agents in it (tier 0). Thread-safe; every call
/// takes the session's lock, except a write's upload into the blob store. Get one from
/// [`super::SessionManager::open_blob`] or [`super::SessionManager::open_blob_file`].
///
/// Presence works as for text sessions (one roster entry per pid, connections, holds, away,
/// idle expiry, rights asked on every call); there are no carets, only an optional opaque
/// view region. The lease holder shows as an editor.
pub struct BlobSession {
    host: Arc<dyn Host>,
    config: Arc<Config>,
    blobs: Arc<BlobStore>,
    pack: Arc<dyn BlobPack>,
    doc_id: DocId,
    /// This load of the doc, unique across loads and processes (in practice): a ticket from
    /// an earlier load reads as [`NotRecorded::Reloaded`].
    load: u64,
    state: Mutex<BState>,
    last_used_ms: AtomicU64,
    index_flight: Arc<struct_index::InFlight>,
    /// Comment writes hold it shared from their admission to their commit; a participant's
    /// erasure holds it alone, so no comment admitted before an erasure commits after it.
    annot_gate: std::sync::RwLock<()>,
}

/// A value no other load of any doc has had: a per-process base from the wall clock, plus a
/// counter.
fn next_load() -> u64 {
    static BASE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    static N: AtomicU64 = AtomicU64::new(0);
    let base = *BASE.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64)
    });
    base.wrapping_add(
        N.fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15),
    )
}

/// Copy a verified read to `out`, to its clean end (where the blob's check completes).
fn copy_verified(mut r: BlobRead, out: &mut dyn io::Write) -> Result<super::FileCopy> {
    let mut buf = vec![0u8; 256 * 1024];
    let mut n: u64 = 0;
    loop {
        let k = match r.reader.read(&mut buf) {
            Ok(k) => k,
            Err(e) => return Err(r.reader.error(e).into()),
        };
        if k == 0 {
            break;
        }
        out.write_all(&buf[..k])
            .map_err(|e| BlobError::Io(format!("writing the copy: {e}")))?;
        n += k as u64;
    }
    out.flush()
        .map_err(|e| BlobError::Io(format!("writing the copy: {e}")))?;
    Ok(super::FileCopy {
        version: r.version,
        bytes: n,
        codec: super::FileCodec::Exact,
    })
}

/// The plant `merge-over-the-limit-fails` (test builds only): the look fails, as it did.
fn planted_merge_over_limit_fails() -> bool {
    crate::beta_plant::planted("merge-over-the-limit-fails")
}

/// What an outside save that couldn't be recorded is said to be: that the file is safe, what failed
/// (`cause`), and the way out. `failed`: a store or the disk failed.
fn unrecorded_text(cause: &str, failed: bool) -> String {
    let held = "the file holds a newer save that couldn't be recorded";
    let safe = "Nothing was written over it";
    // the stores keep the system's error as its text only
    let full: &[&str] = match cfg!(windows) {
        true => &["(os error 39)", "(os error 112)"],
        false => &["(os error 28)"],
    };
    if full.iter().any(|code| cause.contains(code)) {
        format!("{held}: the disk is full ({cause}). {safe}. Free some space, then try again")
    } else if failed {
        format!(
            "{held} ({cause}). {safe}. A full disk is the likely cause: free some space, then try \
             again"
        )
    } else {
        format!("{held} ({cause}). {safe}. Try again")
    }
}

/// `e`, which stopped an outside save from being recorded, saying so: the same kind of error.
fn unrecorded_error(e: SessionError) -> SessionError {
    let say = |m: &str| unrecorded_text(m, true);
    match e {
        SessionError::Store(StoreError::Db(m)) => SessionError::Store(StoreError::Db(say(&m))),
        SessionError::Blob(BlobError::Io(m)) => SessionError::Blob(BlobError::Io(say(&m))),
        SessionError::Blob(BlobError::Store(StoreError::Db(m))) => {
            SessionError::Blob(BlobError::Store(StoreError::Db(say(&m))))
        }
        e => e,
    }
}

fn blob_io(e: BlobError) -> io::Error {
    io::Error::other(e.to_string())
}

impl BlobSession {
    // ----- loading (crate-private; see SessionManager) -----

    #[allow(clippy::too_many_arguments)]
    fn build(
        host: Arc<dyn Host>,
        config: Arc<Config>,
        blobs: Arc<BlobStore>,
        pack: Arc<dyn BlobPack>,
        store: Arc<DocStore>,
        doc_id: DocId,
        key: DocKey,
        (vid, cur): (VersionId, BlobVersion),
        lost_through: VersionId,
    ) -> Self {
        let now = host.now_ms();
        Self {
            host,
            config,
            blobs,
            pack,
            doc_id,
            load: next_load(),
            last_used_ms: AtomicU64::new(now),
            state: Mutex::new(BState {
                key,
                store: Some(store),
                closed: None,
                vid,
                lost_through,
                cur,
                members: Vec::new(),
                joins: 0,
                lease: None,
                buckets: HashMap::new(),
                disk: None,
                copies: None,
                copies_edited: HashMap::new(),
                handles: Default::default(),
                last_cleanup_ms: None,
                expected: None,
                ended: VecDeque::new(),
                ticket_put: None,
                node_claims: Vec::new(),
                opened_mem: None,
            }),
            index_flight: Arc::default(),
            annot_gate: std::sync::RwLock::new(()),
        }
    }

    pub(crate) fn load(
        host: Arc<dyn Host>,
        config: Arc<Config>,
        blobs: Arc<BlobStore>,
        pack: Arc<dyn BlobPack>,
        store: Arc<DocStore>,
        doc_id: DocId,
    ) -> Result<Self> {
        let meta = store.meta(doc_id)?;
        if meta.pack != BLOB_DOC_PACK {
            return Err(SessionError::PackMismatch {
                stored: meta.pack,
                pack: BLOB_DOC_PACK.to_owned(),
            });
        }
        let current = store.blob_current(doc_id)?;
        let lost_through = store.blob_lost_through(doc_id)?;
        Ok(Self::build(
            host,
            config,
            blobs,
            pack,
            store,
            doc_id,
            meta.key,
            current,
            lost_through,
        ))
    }

    /// Create a blob doc at `key` whose first version is the stored blob `info` (by
    /// [`IMPORT_PID`]), with the file's sync state when it came from a file, in one
    /// transaction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn import(
        host: Arc<dyn Host>,
        config: Arc<Config>,
        blobs: Arc<BlobStore>,
        pack: Arc<dyn BlobPack>,
        store: Arc<DocStore>,
        key: DocKey,
        put: &VersionPut,
        from_file: Option<FileStat>,
    ) -> Result<Self> {
        let info = put.info();
        let now = host.now_ms();
        let meta = DocMeta {
            key: key.clone(),
            pack: BLOB_DOC_PACK.to_owned(),
            engine: crate::engine::NO_ENGINE.to_owned(),
            engine_format: 0,
            codec: Vec::new(),
            created_ms: now,
            synced_hash: None,
            synced_seq: 0,
            declined: None,
        };
        let via = if from_file.is_some() {
            "disk"
        } else {
            "import"
        };
        let mut first = BlobVersion::new(
            info.id,
            info.size,
            now,
            IMPORT_PID,
            "import",
            via,
            BlobReason::Import,
        );
        first.mtime_ms = from_file.and_then(|s| s.mtime_ms());
        let sync = from_file.map(|s| BlobSync {
            blob: info.id,
            stat: disk::Seen::now(s).persisted(),
        });
        let (doc_id, vid) =
            store.create_blob_doc_with(&meta, &first, sync.as_ref(), put.chunked())?;
        let for_index = (store.clone(), key.clone(), first.blob, first.size);
        let s = Self::build(
            host,
            config,
            blobs,
            pack,
            store,
            doc_id,
            key,
            (vid, first),
            0,
        );
        s.want_index_key(&for_index.0, &for_index.1, vid, for_index.2, for_index.3);
        Ok(s)
    }

    // ----- plumbing -----

    fn lock(&self) -> Result<MutexGuard<'_, BState>> {
        let g = self.lock_any()?;
        if let Some(e) = &g.closed {
            return Err(e.clone());
        }
        // grouped commits: refused until the session manager reopens the store after a commit
        // failed at the disk (as a text doc's session: `MPC-E526`, retry)
        if g.store.as_ref().is_some_and(|s| s.rollback_pending()) {
            return Err(crate::store::StoreError::Recovering.into());
        }
        Ok(g)
    }

    fn lock_any(&self) -> Result<MutexGuard<'_, BState>> {
        self.state
            .lock()
            .map_err(|_| SessionError::Broken("session lock poisoned by a panic".into()))
    }

    fn now(&self) -> u64 {
        let now = self.host.now_ms();
        self.last_used_ms.fetch_max(now, Ordering::Relaxed);
        now
    }

    fn store(st: &BState) -> Result<Arc<DocStore>> {
        st.store.clone().ok_or(SessionError::Unloaded)
    }

    fn emit(&self, ev: AuditEvent) {
        self.host.on_event(&ev);
    }

    fn member(st: &BState, conn: ConnId) -> Result<usize> {
        st.members
            .iter()
            .position(|m| m.conn == conn)
            .ok_or(SessionError::NotJoined { conn })
    }

    fn remove_member(&self, st: &mut BState, i: usize, reason: LeaveReason) {
        let conn = st.members[i].conn;
        self.end_node_claims_of(st, conn);
        let m = st.members.remove(i);
        self.emit(AuditEvent::Left {
            key: st.key.clone(),
            pid: m.pres.p.pid,
            conn: m.pres.conn,
            reason,
        });
    }

    /// Remove every connection of `pid` (kicked, or lost read): their lease ends too.
    fn remove_pid(&self, st: &mut BState, pid: &str, reason: LeaveReason) -> usize {
        let mut n = 0;
        while let Some(i) = st.members.iter().position(|m| m.p.pid == pid) {
            self.remove_member(st, i, reason);
            n += 1;
        }
        if st.lease.as_ref().is_some_and(|l| l.pid == pid) {
            self.end_lease(st, LeaseEnd::HolderRemoved);
        }
        n
    }

    fn admit(
        &self,
        st: &mut BState,
        conn: ConnId,
        need: Need,
        action: Action,
        now: u64,
    ) -> Result<usize> {
        let i = Self::member(st, conn)?;
        let rights = self.host.rights(&st.members[i].p, &st.key);
        let pid = st.members[i].p.pid.clone();
        for m in st.members.iter_mut().filter(|m| m.p.pid == pid) {
            m.rights = rights;
        }
        if let Some(n) = presence::refusal(rights, need) {
            self.emit(AuditEvent::Refused {
                key: st.key.clone(),
                pid: pid.clone(),
                action,
                need: n,
            });
            if n == Need::Read {
                self.remove_pid(st, &pid, LeaveReason::RightsLost);
            }
            return Err(SessionError::Forbidden { need: n });
        }
        st.members[i].last_active_ms = now;
        Ok(i)
    }

    /// The cheap set of a chunked write (`docs/SESSIONS.md`, "Chunked versions"): the versions
    /// whose chunks it may reuse, writing no byte. For connection `i`, from its rights as
    /// [`BlobSession::admit`] just resolved them (so a right the host dropped is gone at the
    /// next write): with the history right, every version's; without it, the current
    /// version's. A tier-0 write's base adds nothing: it must be the current version (any
    /// other is refused as stale before a byte is stored), which every reader of the doc may
    /// read. `None`, a write the kit makes for no connection (an outside save taken in, a
    /// merge): the current version's.
    fn cheap_set(st: &BState, i: Option<usize>) -> CheapSet {
        let history = i.is_some_and(|i| st.members[i].rights.history);
        if history || Self::cheap_set_ignores_history_right() {
            CheapSet::History
        } else {
            CheapSet::Versions(vec![st.cur.blob])
        }
    }

    /// The planted fault [`crate::differential::ChunkPlant::CheapSetIgnoresHistoryRight`].
    fn cheap_set_ignores_history_right() -> bool {
        plant_on!(
            crate::differential::chunk_plant()
                == Some(crate::differential::ChunkPlant::CheapSetIgnoresHistoryRight)
        )
    }

    /// [`BlobPack::agent_writes`]: an agent can't write a type that refuses it. Checked once
    /// edit rights are known: an agent without them is told that first.
    /// An agent's whole-file write (`write`, `expect_save`): refused under
    /// [`AgentWrites::Refused`] and [`AgentWrites::VerbsOnly`] (`MPC-E715`).
    fn check_agent_write(&self, st: &BState, i: usize) -> Result<()> {
        if st.members[i].p.kind == ParticipantKind::Agent
            && matches!(
                self.pack.agent_writes(),
                AgentWrites::Refused | AgentWrites::VerbsOnly
            )
        {
            return Err(SessionError::AgentWriteRefused);
        }
        Ok(())
    }

    /// An agent's verb: refused under [`AgentWrites::Refused`] only (`MPC-E715`); a
    /// [`AgentWrites::VerbsOnly`] pack admits it (the planted fault: refused there too).
    fn check_agent_verb(&self, st: &BState, i: usize) -> Result<()> {
        let refused = match self.pack.agent_writes() {
            AgentWrites::Refused => true,
            AgentWrites::VerbsOnly => plant_on!(
                crate::differential::tier0_verb_mutant()
                    == Some(crate::differential::Tier0VerbMutant::VerbsOnlyCheckInVerbPath)
            ),
            _ => false,
        };
        if st.members[i].p.kind == ParticipantKind::Agent && refused {
            return Err(SessionError::AgentWriteRefused);
        }
        Ok(())
    }

    /// Admit a write: edit rights, not declined, under the pid's rate limit.
    fn admit_write(
        &self,
        st: &mut BState,
        conn: ConnId,
        action: Action,
        now: u64,
    ) -> Result<usize> {
        let i = self.admit(st, conn, Need::Edit, action, now)?;
        #[cfg(any(test, feature = "differential"))]
        if crate::differential::index_mutant()
            == Some(crate::differential::IndexMutant::ClaimBlocksWrite)
            && Self::claimed_by_other(st, &st.members[i].p.pid)
        {
            return Err(SessionError::BadClaim(
                "planted: a node claim blocks".into(),
            ));
        }
        if let Some(reason) = st.disk.as_ref().and_then(|d| d.declined.clone()) {
            return Err(SessionError::Declined(Declined {
                code: "declined",
                message: reason,
            }));
        }
        let c = &self.config;
        let b = st
            .buckets
            .entry(st.members[i].p.pid.clone())
            .or_insert_with(|| Bucket::full(c.edit_burst, now));
        b.take(now, c.edit_rate_per_s, c.edit_burst)
            .map_err(|retry_after_ms| SessionError::RateLimited { retry_after_ms })?;
        // a save the last look couldn't record comes first: taken now, or the write is refused
        if st.disk.as_ref().is_some_and(|d| d.unrecorded.is_some()) {
            let look = self.disk_check(st, now, false);
            if st.disk.as_ref().is_some_and(|d| d.unrecorded.is_some()) {
                look?;
            }
        }
        Ok(i)
    }

    // ----- presence (as text sessions; see presence.rs) -----

    /// Open a new connection for `p`. Needs read. `Joined::client` is 0: a blob doc has no
    /// CRDT clients. `Joined::version` is the current version.
    pub fn join(&self, p: Participant, stay: Stay) -> Result<Joined> {
        self.join_impl(p, stay, false)
    }

    /// Like [`BlobSession::join`], reusing the pid's shared connection with the same `via`
    /// (one-shot verbs).
    pub fn join_shared(&self, p: Participant, stay: Stay) -> Result<Joined> {
        self.join_impl(p, stay, true)
    }

    fn join_impl(&self, p: Participant, stay: Stay, shared: bool) -> Result<Joined> {
        presence::check_participant(&p)?;
        let now = self.now();
        let mut st = self.lock()?;
        let st = &mut *st;
        let rights = self.host.rights(&p, &st.key);
        if !rights.read {
            self.emit(AuditEvent::Refused {
                key: st.key.clone(),
                pid: p.pid.clone(),
                action: Action::Join,
                need: Need::Read,
            });
            self.remove_pid(st, &p.pid, LeaveReason::RightsLost);
            return Err(SessionError::Forbidden { need: Need::Read });
        }
        for m in st.members.iter_mut().filter(|m| m.p.pid == p.pid) {
            m.rights = rights;
        }
        if shared {
            if let Some(m) = st.members.iter_mut().find(|m| m.shares_with(&p)) {
                m.p = p;
                m.last_active_ms = now;
                if stay == Stay::Held {
                    m.stay = Stay::Held;
                }
                return Ok(Joined {
                    conn: m.conn,
                    client: 0,
                    wire_id: 0,
                    version: st.vid,
                    replaced: None,
                    lease: None,
                    kept: false,
                    prev_ended: None,
                    writers_full: false,
                });
            }
        }
        st.joins += 1;
        let pres = Presence::new(p, shared, rights, stay, st.joins, now);
        let conn = pres.conn;
        self.emit(AuditEvent::Joined {
            key: st.key.clone(),
            pid: pres.p.pid.clone(),
            conn,
            client: 0,
        });
        if st.disk.is_some() {
            let _ = self.disk_check(st, now, false);
        }
        st.members.push(BMember { pres, region: None });
        Ok(Joined {
            conn,
            client: 0,
            wire_id: 0,
            version: st.vid,
            replaced: None,
            lease: None,
            kept: false,
            prev_ended: None,
            writers_full: false,
        })
    }

    /// Close one connection. The pid's lease (if any) stays until it expires or is
    /// released: a command-line agent leases in one call and writes in the next.
    pub fn leave(&self, conn: ConnId) -> Result<bool> {
        self.now();
        let mut st = self.lock()?;
        match Self::member(&st, conn) {
            Ok(i) => {
                self.remove_member(&mut st, i, LeaveReason::Left);
                Ok(true)
            }
            Err(_) => Ok(false),
        }
    }

    /// Remove every connection of `pid` (the host's say-so); their lease ends.
    pub fn kick(&self, pid: &str) -> Result<usize> {
        let mut st = self.lock()?;
        Ok(self.remove_pid(&mut st, pid, LeaveReason::Kicked))
    }

    /// Keep a connection present. Needs read.
    pub fn touch(&self, conn: ConnId) -> Result<()> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::Read, Action::Touch, now)?;
        Ok(())
    }

    pub fn set_stay(&self, conn: ConnId, stay: Stay) -> Result<()> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Touch, now)?;
        st.members[i].stay = stay;
        Ok(())
    }

    pub fn set_visible(&self, conn: ConnId, visible: bool) -> Result<()> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Read, Action::View, now)?;
        st.members[i].set_visible(visible, now);
        Ok(())
    }

    /// Set (or clear) what this connection is looking at: an opaque string the host's
    /// viewer chooses (`"page 3"`, `"slide 7"`), at most [`REGION_MAX_BYTES`]. Needs read.
    pub fn set_region(&self, conn: ConnId, region: Option<String>) -> Result<()> {
        if region.as_ref().is_some_and(|r| r.len() > REGION_MAX_BYTES) {
            return Err(SessionError::BadPosition(format!(
                "a view region is at most {REGION_MAX_BYTES} bytes"
            )));
        }
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Read, Action::View, now)?;
        st.members[i].region = region;
        Ok(())
    }

    /// `out` as `conn` may see it: an App viewer's goes through its handles (`f` for the
    /// value; a refusal naming someone else, as `Leased`'s holder, by handle). Anyone
    /// else's is unchanged.
    fn for_viewer<T>(
        &self,
        conn: ConnId,
        out: Result<T>,
        f: impl FnOnce(&mut super::handles::Lens<'_>, T) -> T,
    ) -> Result<T> {
        let Ok(mut st) = self.lock() else {
            return out;
        };
        let Some(v) = st
            .members
            .iter()
            .find(|m| m.conn == conn && m.p.kind == ParticipantKind::App)
            .map(|m| m.p.pid.clone())
        else {
            return out;
        };
        let mut lens = st.handles.lens(&v);
        match out {
            Ok(t) => Ok(f(&mut lens, t)),
            Err(e) => Err(lens.error(e)),
        }
    }

    /// Who is here, as for text docs: one entry per pid, editors (the lease holder among
    /// them) first, then viewers, then away. `region` and `holds_lease` are filled; there
    /// are no carets. Alone, it lists only the caller. Needs read.
    pub fn roster(&self, conn: ConnId) -> Result<Vec<RosterEntry>> {
        self.refresh_node_claims();
        let out = self.roster_inner(conn);
        self.for_viewer(conn, out, |l, v| {
            v.into_iter().map(|e| l.entry(e)).collect()
        })
    }

    fn roster_inner(&self, conn: ConnId) -> Result<Vec<RosterEntry>> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::Read, Action::Roster, now)?;
        self.expire_lease(&mut st, now);
        self.sweep_node_claims(&mut st, now);
        let holder = st.lease.as_ref().map(|l| l.pid.clone());
        let is_holder = |pid: &str| holder.as_deref() == Some(pid);
        let mut rows = presence::fold_roster(&st.members, now, &self.config, is_holder);
        for (conns, entry, _) in &mut rows {
            entry.region = conns.iter().find_map(|m| m.region.clone());
            entry.holds_lease = is_holder(&entry.participant.pid);
            entry.claims = Self::node_claims_of(&st, &entry.participant.pid, now);
        }
        Ok(presence::sort_roster(rows))
    }

    /// Close idle connections without a hold. Returns those that left.
    pub fn expire_idle(&self) -> Result<Vec<(ConnId, String)>> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        let mut gone = Vec::new();
        let mut i = 0;
        while i < st.members.len() {
            if st.members[i].is_idle(now, &self.config) {
                gone.push((st.members[i].conn, st.members[i].p.pid.clone()));
                self.remove_member(&mut st, i, LeaveReason::Idle);
            } else {
                i += 1;
            }
        }
        Ok(gone)
    }

    /// Re-resolve every participant's rights, once per pid; those without read are removed
    /// (and their lease ends). Returns the pids whose rights changed.
    pub fn recheck_rights(&self) -> Result<Vec<super::RightsChange>> {
        let mut st = self.lock()?;
        let st = &mut *st;
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        let mut i = 0;
        while i < st.members.len() {
            let pid = st.members[i].p.pid.clone();
            if seen.contains(&pid) {
                i += 1;
                continue;
            }
            seen.push(pid.clone());
            let r = self.host.rights(&st.members[i].p, &st.key);
            if r != st.members[i].rights {
                out.push(super::RightsChange {
                    pid: pid.clone(),
                    rights: r,
                });
            }
            for m in st.members.iter_mut().filter(|m| m.p.pid == pid) {
                m.rights = r;
            }
            if !r.read {
                self.remove_pid(st, &pid, LeaveReason::RightsLost);
            } else {
                i += 1;
            }
        }
        Ok(out)
    }

    // ----- the lease -----

    fn end_lease(&self, st: &mut BState, how: LeaseEnd) {
        if let Some(l) = st.lease.take() {
            self.emit(AuditEvent::LeaseEnded {
                key: st.key.clone(),
                pid: l.pid,
                how,
            });
        }
    }

    /// Drop the lease if it ran out on the host's clock. Returns its holder if it did.
    fn expire_lease(&self, st: &mut BState, now: u64) -> Option<String> {
        if st.lease.as_ref().is_some_and(|l| now >= l.expires_ms) {
            let pid = st.lease.as_ref().map(|l| l.pid.clone());
            self.end_lease(st, LeaseEnd::Expired);
            return pid;
        }
        None
    }

    /// `Leased` if someone other than `pid` holds the lease now.
    fn check_lease(&self, st: &mut BState, pid: &str, now: u64) -> Result<()> {
        self.expire_lease(st, now);
        match &st.lease {
            Some(l) if l.pid != pid => Err(SessionError::Leased {
                holder: l.pid.clone(),
                name: l.name.clone(),
                expires_ms: l.expires_ms,
            }),
            _ => Ok(()),
        }
    }

    fn ttl(&self, ttl_ms: Option<u64>) -> u64 {
        ttl_ms
            .unwrap_or(self.config.lease_default_ms)
            .clamp(1, self.config.lease_max_ms.max(1))
    }

    fn grant(&self, st: &mut BState, i: usize, ttl: u64, now: u64, auto: bool) -> LeaseInfo {
        let m = &mut st.members[i];
        if !auto {
            m.last_cursor_ms = Some(now);
        }
        let (pid, name) = (m.p.pid.clone(), m.p.name.clone());
        let acquired_ms = match &st.lease {
            Some(l) if l.pid == pid && !l.auto => l.acquired_ms,
            _ => now,
        };
        let l = LeaseInfo {
            pid,
            name,
            acquired_ms,
            expires_ms: now.saturating_add(ttl),
            auto,
        };
        st.lease = Some(l.clone());
        self.emit(AuditEvent::LeaseAcquired {
            key: st.key.clone(),
            pid: l.pid.clone(),
            expires_ms: l.expires_ms,
            auto,
        });
        l
    }

    /// Take the doc's lease for `ttl_ms` ([`Config::lease_default_ms`] when `None`, at most
    /// [`Config::lease_max_ms`]), or extend it if the caller's pid already holds it. Needs
    /// edit. Someone else holding it gives [`SessionError::Leased`] (exit 5) with the holder
    /// and expiry. Leases never block reads.
    pub fn acquire_lease(&self, conn: ConnId, ttl_ms: Option<u64>) -> Result<LeaseInfo> {
        let out = self.acquire_lease_inner(conn, ttl_ms);
        self.for_viewer(conn, out, |l, v| l.lease(v))
    }

    fn acquire_lease_inner(&self, conn: ConnId, ttl_ms: Option<u64>) -> Result<LeaseInfo> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Edit, Action::Lease, now)?;
        let pid = st.members[i].p.pid.clone();
        self.check_lease(&mut st, &pid, now)?;
        let ttl = self.ttl(ttl_ms);
        Ok(self.grant(&mut st, i, ttl, now, false))
    }

    /// Extend the caller's lease. [`SessionError::NoLease`] when nobody holds it,
    /// [`SessionError::Leased`] when someone else does.
    pub fn renew_lease(&self, conn: ConnId, ttl_ms: Option<u64>) -> Result<LeaseInfo> {
        let out = self.renew_lease_inner(conn, ttl_ms);
        self.for_viewer(conn, out, |l, v| l.lease(v))
    }

    fn renew_lease_inner(&self, conn: ConnId, ttl_ms: Option<u64>) -> Result<LeaseInfo> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Edit, Action::Lease, now)?;
        let pid = st.members[i].p.pid.clone();
        self.check_lease(&mut st, &pid, now)?;
        if st.lease.is_none() {
            return Err(SessionError::NoLease);
        }
        let ttl = self.ttl(ttl_ms);
        Ok(self.grant(&mut st, i, ttl, now, false))
    }

    /// Release the caller's lease. Needs read (someone who lost edit can still let go).
    /// Returns false when the caller's pid didn't hold it.
    pub fn release_lease(&self, conn: ConnId) -> Result<bool> {
        let out = self.release_lease_inner(conn);
        self.for_viewer(conn, out, |_, v| v)
    }

    fn release_lease_inner(&self, conn: ConnId) -> Result<bool> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Lease, now)?;
        self.expire_lease(&mut st, now);
        if st
            .lease
            .as_ref()
            .is_some_and(|l| l.pid == st.members[i].p.pid)
        {
            self.end_lease(&mut st, LeaseEnd::Released);
            return Ok(true);
        }
        Ok(false)
    }

    /// Break whoever's lease (an owner's override; the holder's next write names a base
    /// and is checked as usual). Needs [`super::Rights::owner`]; audited as
    /// [`AuditEvent::LeaseBroken`]. Returns the lease that was broken, if one was held.
    pub fn break_lease(&self, conn: ConnId) -> Result<Option<LeaseInfo>> {
        let out = self.break_lease_inner(conn);
        self.for_viewer(conn, out, |l, v| v.map(|x| l.lease(x)))
    }

    fn break_lease_inner(&self, conn: ConnId) -> Result<Option<LeaseInfo>> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Owner, Action::BreakLease, now)?;
        self.expire_lease(&mut st, now);
        let Some(l) = st.lease.clone() else {
            return Ok(None);
        };
        self.emit(AuditEvent::LeaseBroken {
            key: st.key.clone(),
            by: st.members[i].p.pid.clone(),
            holder: l.pid.clone(),
            expires_ms: l.expires_ms,
        });
        self.end_lease(&mut st, LeaseEnd::Broken);
        Ok(Some(l))
    }

    /// The lease, if one is held now. Metadata; no connection needed.
    pub fn lease(&self) -> Result<Option<LeaseInfo>> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.expire_lease(&mut st, now);
        Ok(st.lease.clone())
    }

    // ----- reading -----

    /// The current content, streaming and verified. Needs read; never blocked by a lease.
    pub fn read(&self, conn: ConnId) -> Result<BlobRead> {
        let out = self.read_inner(conn);
        self.for_viewer(conn, out, |l, mut r| {
            r.info = l.blob_version(r.info);
            r
        })
    }

    fn read_inner(&self, conn: ConnId) -> Result<BlobRead> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::Read, Action::Read, now)?;
        let reader = self
            .blobs
            .reader_of(&st.key.space, self.doc_id, &st.cur.blob)?;
        Ok(BlobRead {
            version: st.vid,
            info: st.cur.clone(),
            reader,
        })
    }

    /// Every version, oldest first (the pointer's history). Needs history.
    pub fn versions(&self, conn: ConnId) -> Result<Vec<(VersionId, BlobVersion)>> {
        let out = self.versions_inner(conn);
        self.for_viewer(conn, out, |l, v| {
            v.into_iter()
                .map(|(id, b)| (id, l.blob_version(b)))
                .collect()
        })
    }

    fn versions_inner(&self, conn: ConnId) -> Result<Vec<(VersionId, BlobVersion)>> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::History, Action::Versions, now)?;
        Ok(Self::store(&st)?.blob_versions(self.doc_id)?)
    }

    /// The history as a log (`log` for any file): one entry per version, **oldest first**:
    /// who and when, what it was (a write, a restore, an outside save, a conflicting save
    /// kept with a copy, a merge...), for whom, its name, whether it was purged, and its
    /// conflict copy. Built from the stored versions. Needs history, as
    /// [`BlobSession::versions`].
    pub fn log(&self, conn: ConnId) -> Result<Vec<BlobLogEntry>> {
        let out = self.log_inner(conn);
        self.for_viewer(conn, out, |l, v| {
            v.into_iter().map(|e| l.blob_log_entry(e)).collect()
        })
    }

    fn log_inner(&self, conn: ConnId) -> Result<Vec<BlobLogEntry>> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::History, Action::History, now)?;
        let base = Self::copy_base(&st);
        let store = Self::store(&st)?;
        blob_log(&store, self.doc_id, base.as_deref())
    }

    /// The doc's **live log** (`docs/SESSIONS.md`, "Text → tier 0"): every change it logged
    /// while it was a live text doc, as that doc's `log` listed them (newest first; changes
    /// only, its versions are this doc's versions now), each with its approval state. Empty
    /// for a doc never demoted. No content: who, when, how, lines added and removed, for whom,
    /// the turn and the pack verb. Needs history, as [`BlobSession::log`].
    pub fn live_log(&self, conn: ConnId) -> Result<Vec<super::LogItem>> {
        let out = self.live_log_inner(conn);
        self.for_viewer(conn, out, |l, items| {
            items.into_iter().map(|i| l.log_item(i)).collect()
        })
    }

    fn live_log_inner(&self, conn: ConnId) -> Result<Vec<super::LogItem>> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::History, Action::History, now)?;
        let store = Self::store(&st)?;
        let mut out: Vec<super::LogItem> = store
            .demoted_changes(self.doc_id)?
            .into_iter()
            .map(|c| super::LogItem::Change {
                approval: c.approval.map(|a| a.state),
                info: c.info,
            })
            .collect();
        out.reverse();
        Ok(out)
    }

    /// **Blame** for any file (tier 0): the current version's setter and a summary of
    /// the version history (how many versions, who set them, most recent first). Needs read
    /// and history.
    pub fn blame(&self, conn: ConnId) -> Result<BlobBlame> {
        let out = self.blame_inner(conn);
        self.for_viewer(conn, out, |l, b| l.blob_blame(b))
    }

    fn blame_inner(&self, conn: ConnId) -> Result<BlobBlame> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::Read, Action::Blame, now)?;
        self.admit(&mut st, conn, Need::History, Action::Blame, now)?;
        let store = Self::store(&st)?;
        let all = store.blob_versions(self.doc_id)?;
        let approval = store.blob_approval(self.doc_id, st.vid)?.map(|a| a.state);
        let mut authors: Vec<BlobAuthor> = Vec::new();
        for (_, v) in all.iter().rev() {
            match authors.iter_mut().find(|a| a.pid == v.author) {
                Some(a) => a.versions += 1,
                None => authors.push(BlobAuthor {
                    pid: v.author.clone(),
                    versions: 1,
                    last_ms: v.at_ms,
                }),
            }
        }
        Ok(BlobBlame {
            version: st.vid,
            current: st.cur.clone(),
            versions: all.len(),
            authors,
            approval,
        })
    }

    /// One version's content, streaming and verified. Needs history.
    pub fn read_version(&self, conn: ConnId, vid: VersionId) -> Result<BlobRead> {
        let out = self.read_version_inner(conn, vid);
        self.for_viewer(conn, out, |l, mut r| {
            r.info = l.blob_version(r.info);
            r
        })
    }

    fn read_version_inner(&self, conn: ConnId, vid: VersionId) -> Result<BlobRead> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::History, Action::Versions, now)?;
        let info = Self::store(&st)?.blob_version(self.doc_id, vid)?;
        if info.redacted {
            return Err(StoreError::PurgedVersion(self.doc_id, vid).into());
        }
        let reader = self
            .blobs
            .reader_of(&st.key.space, self.doc_id, &info.blob)?;
        Ok(BlobRead {
            version: vid,
            info,
            reader,
        })
    }

    /// **The file at version `vid`, copied to `out`** as it streams from the blob store, in
    /// bounded memory (exports and derivatives of big files). Needs history, as
    /// [`BlobSession::read_version`]. The bytes are verified as they stream and the check
    /// completes at the clean end: only `Ok` means the copy is good. On an error (a damaged
    /// blob: [`BlobError::Damaged`], exit 1; a failed write: [`BlobError::Io`]) the caller
    /// **must discard what was written** ([`super::FileCopy`]). The session lock is not held
    /// while copying.
    pub fn file_at_to(
        &self,
        conn: ConnId,
        vid: VersionId,
        out: &mut dyn io::Write,
    ) -> Result<super::FileCopy> {
        copy_verified(self.read_version(conn, vid)?, out)
    }

    /// The current file, copied to `out` as [`BlobSession::file_at_to`] copies a version.
    /// Needs read.
    pub fn file_now_to(&self, conn: ConnId, out: &mut dyn io::Write) -> Result<super::FileCopy> {
        copy_verified(self.read(conn)?, out)
    }

    /// Name (or rename) a version (`version --name`). Named versions are never removed by
    /// retention. Needs edit.
    pub fn name_version(&self, conn: ConnId, vid: VersionId, name: &str) -> Result<()> {
        let out = self.name_version_inner(conn, vid, name);
        self.for_viewer(conn, out, |_, v| v)
    }

    fn name_version_inner(&self, conn: ConnId, vid: VersionId, name: &str) -> Result<()> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::Edit, Action::Versions, now)?;
        Ok(Self::store(&st)?.name_blob_version(self.doc_id, vid, name)?)
    }

    /// Metadata only; no connection needed.
    pub fn status(&self) -> Result<BlobStatus> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.expire_lease(&mut st, now);
        let conflict_copies = self.existing_copies(&mut st)?;
        let index = match self.pack.index_spec() {
            Some(spec) => {
                let t = self.target_of(&st, None)?;
                Some(self.status_of(&t, &spec)?)
            }
            None => None,
        };
        Ok(BlobStatus {
            key: st.key.clone(),
            version: st.vid,
            current: st.cur.clone(),
            participants: presence::participants(&st.members),
            connections: st.members.len(),
            lease: st.lease.clone(),
            disk: Self::disk_state(&st),
            conflict_copies,
            index,
            merge: self.merge_bound(st.cur.size),
        })
    }

    pub fn key(&self) -> Result<DocKey> {
        Ok(self.lock()?.key.clone())
    }

    // ----- writing -----

    /// `write --base V`: replace the content with what `src` yields, streaming. Needs edit,
    /// and:
    /// - **the lease**: someone else holding it gives [`SessionError::Leased`] (exit 5),
    ///   nothing written. With no lease held, the write takes one for its own length
    ///   ([`Config::lease_auto_ms`] at most), so a second writer is told at once instead of
    ///   after uploading;
    /// - **a current base**: `base` must be the current version, else
    ///   [`SessionError::Stale`] `{ expected: base, actual }` (re-read and retry). Never
    ///   last-writer-wins. Checked before the upload and again at commit.
    ///
    /// The upload runs without the session lock. The new version is durable before this
    /// returns, then written to the file (atomic; echo-suppressed). Equal bytes record
    /// nothing (`changed: false`).
    pub fn write(
        &self,
        conn: ConnId,
        src: &mut dyn Read,
        base: VersionId,
    ) -> Result<BlobWriteResult> {
        self.write_with(conn, src, base, &BlobWriteOptions::new())
    }

    /// [`BlobSession::write`] with the host's [`BlobWriteOptions`]: the version it records
    /// carries the host-given turn.
    pub fn write_with(
        &self,
        conn: ConnId,
        src: &mut dyn Read,
        base: VersionId,
        opts: &BlobWriteOptions,
    ) -> Result<BlobWriteResult> {
        let out = self.write_inner(conn, src, base, opts);
        self.for_viewer(conn, out, |_, v| v)
    }

    fn write_inner(
        &self,
        conn: ConnId,
        src: &mut dyn Read,
        base: VersionId,
        opts: &BlobWriteOptions,
    ) -> Result<BlobWriteResult> {
        let now = self.now();
        let (space, pid, auto, cheap, respect, check) = {
            let mut st = self.lock()?;
            let i = self.admit_write(&mut st, conn, Action::WriteBase, now)?;
            self.check_agent_write(&st, i)?;
            let pid = st.members[i].p.pid.clone();
            self.check_lease(&mut st, &pid, now)?;
            if base != st.vid {
                return Err(SessionError::Stale {
                    expected: base,
                    actual: st.vid,
                });
            }
            let (respect, check) = self.hold_check(&mut st, i, opts, now)?;
            let auto = st.lease.is_none();
            if auto {
                self.grant(&mut st, i, self.config.lease_auto_ms.max(1), now, true);
            }
            (
                st.key.space.clone(),
                pid,
                auto,
                Self::cheap_set(&st, Some(i)),
                respect,
                check,
            )
        };
        // while others hold nodes: the source spooled, read with the file type's index for
        // what it reaches into, then stored from the spool; off the lock
        let mut reach = None;
        let put = match &check {
            None => self.blobs.put_version(
                &space,
                Some(self.doc_id),
                src,
                LockWait::Try,
                &cheap,
                &PackHints(&*self.pack),
            ),
            Some((holders, t)) => {
                let spooled = self.blobs.spool_source(src).map_err(SessionError::from);
                let checked = spooled.and_then(|mut f| {
                    let len = f.len();
                    let r = self.write_reach(t, &mut f, len, holders)?;
                    f.rewind()?;
                    Ok((f, r))
                });
                match checked {
                    Ok((mut f, r)) => {
                        reach = Some(r);
                        self.blobs.put_version(
                            &space,
                            Some(self.doc_id),
                            &mut f,
                            LockWait::Try,
                            &cheap,
                            &PackHints(&*self.pack),
                        )
                    }
                    Err(e) => {
                        self.end_auto_lease(auto, &pid);
                        return Err(e);
                    }
                }
            }
        };
        let now = self.now();
        let mut guard = self.lock()?;
        let st = &mut *guard;
        let holds = respect.then(|| reach.as_ref().map(|(r, _)| r));
        let out = match &put {
            Ok(p) => self.commit_write(st, conn, p, base, opts, holds, now),
            Err(e) => Err(e.clone().into()),
        };
        // the put no longer waits: referenced by the version, or given up
        if let Ok(p) = put {
            self.blobs.finish(&space, p);
        }
        if auto && st.lease.as_ref().is_some_and(|l| l.auto && l.pid == pid) {
            self.end_lease(st, LeaseEnd::Released);
        }
        drop(guard);
        // the check's read is the new version's index: recorded as an index job would
        if let (Ok(r), Some((_, draft))) = (&out, reach) {
            if r.changed {
                self.seed_index(r.version, draft);
            }
        }
        out
    }

    /// Whether an agent's whole-file write by member `i` is checked against others' holds
    /// ([`BlobWriteOptions::policy`]): `respect` (an agent's write under
    /// [`super::ClaimPolicy::Respect`], on a file type with an index), and, when others hold
    /// nodes now, who they are and the target (head) the write is read against.
    #[allow(clippy::type_complexity)]
    fn hold_check(
        &self,
        st: &mut BState,
        i: usize,
        opts: &BlobWriteOptions,
        now: u64,
    ) -> Result<(bool, Option<(Vec<String>, struct_index::Target)>)> {
        let respect = st.members[i].p.kind == ParticipantKind::Agent
            && opts.policy == super::ClaimPolicy::Respect
            && self.pack.index_spec().is_some();
        if !respect {
            return Ok((false, None));
        }
        let pid = st.members[i].p.pid.clone();
        let holders = self.holders_besides(st, &pid, now);
        if holders.is_empty() {
            return Ok((true, None));
        }
        Ok((true, Some((holders, self.target_of(st, None)?))))
    }

    /// The claim check of an agent's whole-file write at its commit, under the lock
    /// ([`BlobWriteOptions::policy`]): `holds` is `None` for a write not checked, `Some(None)`
    /// for one that found nobody holding a node when admitted (a hold taken since can't be
    /// judged, so it refuses), `Some(Some(reach))` for one read for its reach.
    fn check_write_holds(
        &self,
        st: &mut BState,
        pid: &str,
        holds: Option<Option<&BTreeSet<crate::index::NodeKey>>>,
        now: u64,
    ) -> Result<()> {
        // the planted faults: a checked write's reach not checked; a hold taken since
        // admission not judged
        let skipped = plant_on!(
            crate::differential::tier0_verb_mutant()
                == Some(crate::differential::Tier0VerbMutant::WholeWriteSkipsHolds)
        );
        let missed = plant_on!(
            crate::differential::tier0_verb_mutant()
                == Some(crate::differential::Tier0VerbMutant::HoldDuringUploadMissed)
        );
        let refused = match holds {
            None => None,
            Some(Some(_)) if skipped => None,
            Some(Some(reach)) => self.node_claim_against(st, pid, reach, now),
            Some(None) if missed => None,
            Some(None) => self.any_node_claim_against(st, pid, now),
        };
        refused.map_or(Ok(()), Err)
    }

    /// End a write's own lease (`auto`) when it is still `pid`'s.
    fn end_auto_lease(&self, auto: bool, pid: &str) {
        if !auto {
            return;
        }
        if let Ok(mut st) = self.lock() {
            if st.lease.as_ref().is_some_and(|l| l.auto && l.pid == pid) {
                self.end_lease(&mut st, LeaseEnd::Released);
            }
        }
    }

    /// [`BlobSession::write`] from memory.
    pub fn write_bytes(
        &self,
        conn: ConnId,
        bytes: &[u8],
        base: VersionId,
    ) -> Result<BlobWriteResult> {
        self.write_bytes_with(conn, bytes, base, &BlobWriteOptions::new())
    }

    /// [`BlobSession::write_bytes`] with the host's [`BlobWriteOptions`].
    pub fn write_bytes_with(
        &self,
        conn: ConnId,
        bytes: &[u8],
        base: VersionId,
        opts: &BlobWriteOptions,
    ) -> Result<BlobWriteResult> {
        let out = self.write_bytes_inner(conn, bytes, base, opts);
        self.for_viewer(conn, out, |_, v| v)
    }

    fn write_bytes_inner(
        &self,
        conn: ConnId,
        bytes: &[u8],
        base: VersionId,
        opts: &BlobWriteOptions,
    ) -> Result<BlobWriteResult> {
        self.write_with(conn, &mut &bytes[..], base, opts)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_write(
        &self,
        st: &mut BState,
        conn: ConnId,
        put: &VersionPut,
        base: VersionId,
        opts: &BlobWriteOptions,
        holds: Option<Option<&BTreeSet<crate::index::NodeKey>>>,
        now: u64,
    ) -> Result<BlobWriteResult> {
        let info = put.info();
        let i = self.admit(st, conn, Need::Edit, Action::WriteBase, now)?;
        let pid = st.members[i].p.pid.clone();
        self.check_lease(st, &pid, now)?;
        if base != st.vid {
            return Err(SessionError::Stale {
                expected: base,
                actual: st.vid,
            });
        }
        if info.id == st.cur.blob {
            return Ok(BlobWriteResult {
                version: st.vid,
                blob: info.id,
                size: info.size,
                changed: false,
                written: false,
                not_recorded: None,
            });
        }
        self.check_write_holds(st, &pid, holds, now)?;
        let p = &st.members[i].p;
        let mut v = BlobVersion::new(
            info.id,
            info.size,
            now,
            p.pid.clone(),
            p.name.clone(),
            p.via.clone(),
            BlobReason::Write,
        );
        v.on_behalf_of = p.on_behalf_of.clone();
        v.turn = opts.turn;
        self.commit_own(st, i, v, now, put.chunked())
    }

    /// Record a participant's version (with its chunked write, if it is one), then write it
    /// back.
    fn commit_own(
        &self,
        st: &mut BState,
        i: usize,
        v: BlobVersion,
        now: u64,
        chunked: Option<&ChunkCommit>,
    ) -> Result<BlobWriteResult> {
        let store = Self::store(st)?;
        let vid = store.commit_blob_versions_with(
            self.doc_id,
            &st.key.space,
            st.vid,
            std::slice::from_ref(&v),
            None,
            chunked.as_slice(),
        )?[0];
        st.vid = vid;
        st.cur = v;
        self.want_index(st, st.vid, st.cur.blob, st.cur.size);
        st.members[i].last_edit_ms = Some(now);
        Self::mark_dirty(st, now);
        // a failed write-back is reported as an event; tick retries
        let written = self.write_back(st, now).unwrap_or_default();
        Ok(BlobWriteResult {
            version: vid,
            blob: st.cur.blob,
            size: st.cur.size,
            changed: true,
            written,
            not_recorded: None,
        })
    }

    /// A save the host is about to make itself (a guarded temp write and rename), step one
    /// of two: checks what [`BlobSession::write_bytes`] checks, stores `bytes` in the blob
    /// store, and opens a [`SaveTicket`]. The host then writes the file and calls
    /// [`BlobSession::record_saved`]. **The kit never writes the file for it.** Needs edit, and:
    /// - **the lease**, as for a write: someone else holding it gives [`SessionError::Leased`].
    ///   With no lease held, the ticket takes one for its length (`auto`), so nobody else
    ///   writes, restores or opens a ticket meanwhile;
    /// - **a current base**: else [`SessionError::Stale`].
    ///
    /// One ticket per doc: a new one replaces the open one (only the same participant can
    /// take one: the lease rule). A doc with no file gives [`SessionError::BadPath`].
    ///
    /// While the ticket is open, a `file_changed`, `check_disk` or `tick` that finds the file
    /// holding **exactly** `bytes` waits for it (`Unchanged`, nothing recorded); other bytes are
    /// an outside save as always (a conflict: the ticket's lease is held). The kit's own
    /// write-back waits too, so it never writes over the host's save. The ticket lapses after
    /// [`super::Config::save_ticket_ms`] (host clock), when it is recorded, refused or
    /// replaced, and on unload (it is in memory only); bytes it was holding back then come in
    /// as an outside save at the next check (`file_changed`, or `tick`'s stat poll).
    pub fn expect_save(&self, conn: ConnId, base: VersionId, bytes: &[u8]) -> Result<SaveTicket> {
        self.expect_save_with(conn, base, bytes, &BlobWriteOptions::new())
    }

    /// [`BlobSession::expect_save`] with the host's [`BlobWriteOptions`] (its policy on
    /// others' holds, [`BlobWriteOptions::policy`]).
    pub fn expect_save_with(
        &self,
        conn: ConnId,
        base: VersionId,
        bytes: &[u8],
        opts: &BlobWriteOptions,
    ) -> Result<SaveTicket> {
        let out = self.expect_save_inner(conn, base, bytes, opts);
        self.for_viewer(conn, out, |_, v| v)
    }

    fn expect_save_inner(
        &self,
        conn: ConnId,
        base: VersionId,
        bytes: &[u8],
        opts: &BlobWriteOptions,
    ) -> Result<SaveTicket> {
        static IDS: AtomicU64 = AtomicU64::new(1);
        let now = self.now();
        let mut guard = self.lock()?;
        let st = &mut *guard;
        self.expire_ticket(st, now);
        let i = self.admit_write(st, conn, Action::WriteBase, now)?;
        self.check_agent_write(st, i)?;
        let pid = st.members[i].p.pid.clone();
        self.check_lease(st, &pid, now)?;
        if base != st.vid {
            return Err(SessionError::Stale {
                expected: base,
                actual: st.vid,
            });
        }
        if st.disk.is_none() {
            return Err(SessionError::BadPath("this session has no file".into()));
        }
        // while others hold nodes: the bytes read with the file type's index for what they
        // reach into, off the lock, then the call admitted again as it stands now (with no
        // holds when admitted, the lock is held throughout, so none can arrive)
        let (_, check) = self.hold_check(st, i, opts, now)?;
        let (mut guard, i) = match check {
            None => (guard, i),
            Some((holders, t)) => {
                drop(guard);
                let (reach, _) =
                    self.write_reach(&t, &mut &bytes[..], bytes.len() as u64, &holders)?;
                let now = self.now();
                let mut guard = self.lock()?;
                let st = &mut *guard;
                self.expire_ticket(st, now);
                let i = self.admit(st, conn, Need::Edit, Action::WriteBase, now)?;
                self.check_lease(st, &pid, now)?;
                if base != st.vid {
                    return Err(SessionError::Stale {
                        expected: base,
                        actual: st.vid,
                    });
                }
                self.check_write_holds(st, &pid, Some(Some(&reach)), now)?;
                (guard, i)
            }
        };
        let st = &mut *guard;
        let put = self.blobs.put_version_bytes(
            &st.key.space,
            Some(self.doc_id),
            bytes,
            LockWait::Try,
            &Self::cheap_set(st, Some(i)),
            &PackHints(&*self.pack),
        )?;
        let info = put.info();
        let ttl = self.config.save_ticket_ms.max(1);
        if st.lease.as_ref().map_or(true, |l| l.auto) {
            self.grant(st, i, ttl, now, true);
        }
        let t = Expected {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            conn,
            pid,
            base,
            blob: info.id,
            size: info.size,
            expires_ms: now.saturating_add(ttl),
        };
        let ticket = SaveTicket {
            id: t.id,
            doc: self.doc_id,
            load: self.load,
            expires_ms: t.expires_ms,
        };
        let id = t.id;
        if let Some(old) = st.expected.replace(t) {
            Self::remember(st, &old, Ended::Replaced);
        }
        if let Some((_, old)) = st.ticket_put.replace((id, put)) {
            self.blobs.finish(&st.key.space, old);
        }
        Ok(ticket)
    }

    /// Step two of a save the host made itself ([`BlobSession::expect_save`]): the host has
    /// written the file; record it as a version by `conn`'s participant, as `write_bytes`
    /// would have. **It never writes the file.** `conn` must be the connection that took the
    /// ticket, still joined and still with edit rights (asked again, as a write asks again at
    /// commit).
    ///
    /// **A good ticket that records nothing** returns `Ok` with `changed: false` and
    /// [`BlobWriteResult::not_recorded`] saying why: it lapsed, the same participant took a
    /// newer one, or it is from an earlier load of the doc ([`NotRecorded`]). The file's bytes
    /// come in as an outside save; a host may show "saved, not credited". The doc remembers
    /// its last [`SAVE_TICKETS_KEPT`] ended tickets per load; an older one reads as invalid.
    ///
    /// **Refusals** record nothing:
    /// - [`SessionError::SaveTicketInvalid`] (`MPC-E414`, exit 2), a host bug: the ticket was
    ///   already recorded (or refused), is another connection's, or isn't this doc's. An open
    ///   ticket stays open for its own connection.
    ///
    /// These end the ticket (the file's bytes then come in as an outside save), as does
    /// [`SessionError::Forbidden`] when the connection lost edit rights:
    /// - [`SessionError::Stale`]: the doc moved past the ticket's base (an outside save of other
    ///   bytes taken in meanwhile, or another connection of the same participant writing);
    /// - [`SessionError::SaveMismatch`] (`MPC-E413`, exit 1): the file doesn't hold the
    ///   ticket's bytes (hashed, no stat shortcut; keyed ids compared), no file included.
    ///
    /// The version is attributed as a write's: the participant's pid, name, `via` and
    /// `on_behalf_of` (an assistant's save on someone's behalf records a `Pending` approval),
    /// [`BlobReason::Write`], with the file's mtime. The file's sync state (these bytes, at the
    /// stat just read) commits in the same transaction, and the bytes join the kit's recent own
    /// writes, as a write-back's do. Bytes equal to the current version's record nothing
    /// (`changed: false`). `written` is always false: the kit wrote nothing. The ticket's own
    /// lease, if it took one, ends.
    pub fn record_saved(&self, conn: ConnId, ticket: SaveTicket) -> Result<BlobWriteResult> {
        let out = self.record_saved_inner(conn, ticket);
        let out = self.shown(out);
        self.for_viewer(conn, out, |_, v| v)
    }

    fn record_saved_inner(&self, conn: ConnId, ticket: SaveTicket) -> Result<BlobWriteResult> {
        let now = self.now();
        let mut st = self.lock()?;
        let st = &mut *st;
        self.expire_ticket(st, now);
        if ticket.doc != self.doc_id {
            return Err(SessionError::SaveTicketInvalid);
        }
        if ticket.load != self.load {
            return Ok(Self::not_recorded(st, NotRecorded::Reloaded));
        }
        self.admit(st, conn, Need::Read, Action::WriteBase, now)?;
        match st.expected.clone() {
            Some(t) if t.id == ticket.id => {
                if t.conn != conn {
                    return Err(SessionError::SaveTicketInvalid);
                }
                let out = self.record_ticket(st, conn, &t, now);
                self.end_ticket(st, &t, Ended::Used);
                out
            }
            _ => match st.ended.iter().find(|(id, _, _)| *id == ticket.id) {
                Some((_, c, Ended::Lapsed)) if *c == conn => {
                    Ok(Self::not_recorded(st, NotRecorded::Lapsed))
                }
                Some((_, c, Ended::Replaced)) if *c == conn => {
                    Ok(Self::not_recorded(st, NotRecorded::Replaced))
                }
                _ => Err(SessionError::SaveTicketInvalid),
            },
        }
    }

    /// A good ticket that recorded nothing: the doc as it is, and why.
    fn not_recorded(st: &BState, why: NotRecorded) -> BlobWriteResult {
        BlobWriteResult {
            version: st.vid,
            blob: st.cur.blob,
            size: st.cur.size,
            changed: false,
            written: false,
            not_recorded: Some(why),
        }
    }

    /// Remember how ticket `t` ended, for a later `record_saved` (at most
    /// [`SAVE_TICKETS_KEPT`]).
    fn remember(st: &mut BState, t: &Expected, how: Ended) {
        st.ended.push_back((t.id, t.conn, how));
        while st.ended.len() > SAVE_TICKETS_KEPT {
            st.ended.pop_front();
        }
    }

    fn record_ticket(
        &self,
        st: &mut BState,
        conn: ConnId,
        t: &Expected,
        now: u64,
    ) -> Result<BlobWriteResult> {
        let i = self.admit(st, conn, Need::Edit, Action::WriteBase, now)?;
        if t.base != st.vid {
            return Err(SessionError::Stale {
                expected: t.base,
                actual: st.vid,
            });
        }
        let d = st.disk.as_ref().expect("a ticket needs a file");
        let (path, root) = (d.path.clone(), d.root.clone());
        let space = st.key.space.clone();
        let size = t.size;
        // the file as it is now, hashed as an outside save is
        // (through a handle opened beneath the root: no link followed)
        let on_disk = match disk::open(&path, &root) {
            Ok(Ok(mut f)) => {
                let stat = f.stat;
                match self.blobs.id_of(&space, &mut f.file).map_err(blob_io) {
                    Ok((fid, fsize)) => Some((fid, fsize, stat)),
                    Err(e) => return Err(self.disk_error(st, &f.real.display().to_string(), e)),
                }
            }
            Ok(Err(_)) => None,
            Err(e) => return Err(self.disk_error(st, &path.display().to_string(), e)),
        };
        let stat = match on_disk {
            Some((fid, _, stat)) if fid == t.blob => stat,
            other => {
                return Err(SessionError::SaveMismatch {
                    size,
                    file_size: other.map(|(_, n, _)| n),
                })
            }
        };
        if t.blob == st.cur.blob {
            return Ok(BlobWriteResult {
                version: st.vid,
                blob: t.blob,
                size,
                changed: false,
                written: false,
                not_recorded: None,
            });
        }
        let p = &st.members[i].p;
        let mut v = BlobVersion::new(
            t.blob,
            size,
            now,
            p.pid.clone(),
            p.name.clone(),
            p.via.clone(),
            BlobReason::Write,
        );
        v.on_behalf_of = p.on_behalf_of.clone();
        v.mtime_ms = stat.mtime_ms();
        let seen = disk::Seen::now(stat);
        let sync = BlobSync {
            blob: t.blob,
            stat: seen.persisted(),
        };
        let put = match st.ticket_put.take() {
            Some((id, p)) if id == t.id => Some(p),
            other => {
                st.ticket_put = other;
                None
            }
        };
        let chunked = put.as_ref().and_then(VersionPut::chunked);
        let committed = Self::store(st)?.commit_blob_versions_with(
            self.doc_id,
            &space,
            st.vid,
            std::slice::from_ref(&v),
            Some(&sync),
            chunked.as_slice(),
        );
        // the ticket's put no longer waits: referenced by the save's version, or given up
        match put {
            Some(p) => self.blobs.finish(&space, p),
            None => self.blobs.settle(&space, &t.blob),
        }
        let vid = committed?[0];
        st.vid = vid;
        st.cur = v;
        self.want_index(st, st.vid, st.cur.blob, st.cur.size);
        st.members[i].last_edit_ms = Some(now);
        // the file holds these bytes, and they are the kit's own, as write_back records its
        // own writes: the save's change event, also one that comes in after a later version
        // the file lacks, is the kit's content
        let d = st.disk.as_mut().expect("has disk");
        d.synced = t.blob;
        d.unrecorded = None;
        d.stat = Some(seen);
        d.own.push_back(t.blob);
        while d.own.len() > OWN_WRITES_KEPT {
            d.own.pop_front();
        }
        d.dirty_since = None;
        Ok(BlobWriteResult {
            version: vid,
            blob: t.blob,
            size,
            changed: true,
            written: false,
            not_recorded: None,
        })
    }

    /// Close ticket `t` (recorded, refused or lapsed): its own lease ends with it.
    fn end_ticket(&self, st: &mut BState, t: &Expected, how: Ended) {
        if st.expected.as_ref().is_some_and(|x| x.id == t.id) {
            st.expected = None;
        }
        if st.ticket_put.as_ref().is_some_and(|(id, _)| *id == t.id) {
            if let Some((_, p)) = st.ticket_put.take() {
                self.blobs.finish(&st.key.space, p);
            }
        }
        Self::remember(st, t, how);
        if st.lease.as_ref().is_some_and(|l| l.auto && l.pid == t.pid) {
            self.end_lease(st, LeaseEnd::Released);
        }
    }

    /// Let the open ticket lapse if its time is up (host clock).
    fn expire_ticket(&self, st: &mut BState, now: u64) {
        if let Some(t) = st.expected.clone().filter(|t| now >= t.expires_ms) {
            self.end_ticket(st, &t, Ended::Lapsed);
        }
    }

    /// The open ticket expects the file to hold `id`.
    fn expects(st: &BState, id: &BlobId, now: u64) -> bool {
        st.expected
            .as_ref()
            .is_some_and(|t| now < t.expires_ms && t.blob == *id)
    }

    /// `restore --version V`: make version `vid`'s content current again, as a **new**
    /// version (a forward change; history is never rewritten), attributed to the caller with
    /// [`BlobReason::Restore`]. Needs edit and history; the lease rule applies as for a
    /// write (deliberate, so no base).
    pub fn restore(&self, conn: ConnId, vid: VersionId) -> Result<BlobWriteResult> {
        self.restore_with(conn, vid, &BlobWriteOptions::new())
    }

    /// [`BlobSession::restore`] with the host's [`BlobWriteOptions`]: the version it records
    /// carries the host-given turn.
    pub fn restore_with(
        &self,
        conn: ConnId,
        vid: VersionId,
        opts: &BlobWriteOptions,
    ) -> Result<BlobWriteResult> {
        let out = self.restore_inner(conn, vid, opts);
        self.for_viewer(conn, out, |_, v| v)
    }

    fn restore_inner(
        &self,
        conn: ConnId,
        vid: VersionId,
        opts: &BlobWriteOptions,
    ) -> Result<BlobWriteResult> {
        let now = self.now();
        let mut st = self.lock()?;
        let st = &mut *st;
        self.admit(st, conn, Need::History, Action::Restore, now)?;
        let i = self.admit_write(st, conn, Action::Restore, now)?;
        let pid = st.members[i].p.pid.clone();
        self.check_lease(st, &pid, now)?;
        let old = Self::store(st)?.blob_version(self.doc_id, vid)?;
        if old.redacted {
            return Err(StoreError::PurgedVersion(self.doc_id, vid).into());
        }
        if old.blob == st.cur.blob {
            return Ok(BlobWriteResult {
                version: st.vid,
                blob: old.blob,
                size: old.size,
                changed: false,
                written: false,
                not_recorded: None,
            });
        }
        let space = st.key.space.clone();
        let put = if self.blobs.is_chunked(self.doc_id, &old.blob)? {
            // a chunked version: its bytes read back through its chunks and written again
            // (a restore needs history, so its cheap set is every version's: nothing is
            // written twice)
            let mut r = self.blobs.reader_of(&space, self.doc_id, &old.blob)?;
            Some(self.blobs.put_version(
                &space,
                Some(self.doc_id),
                &mut r,
                LockWait::Try,
                &Self::cheap_set(st, Some(i)),
                &PackHints(&*self.pack),
            )?)
        } else {
            if self.blobs.info(&space, &old.blob)?.is_none() {
                return Err(BlobError::NotFound(old.blob.to_hex()).into());
            }
            None
        };
        let p = &st.members[i].p;
        let mut v = BlobVersion::new(
            old.blob,
            old.size,
            now,
            p.pid.clone(),
            p.name.clone(),
            p.via.clone(),
            BlobReason::Restore,
        );
        v.on_behalf_of = p.on_behalf_of.clone();
        v.restored_from = Some(vid);
        v.turn = opts.turn;
        let chunked = put.as_ref().and_then(VersionPut::chunked);
        let out = self.commit_own(st, i, v, now, chunked);
        if let Some(p) = put {
            self.blobs.finish(&space, p);
        }
        out
    }

    // ----- approvals of on-behalf writes -----

    /// Settle the approval of version `vid`, written (or restored) by an assistant agent on
    /// behalf of a person: `Approved` or `Declined`, once. The rules are the text doc's
    /// ([`super::Session::set_approval`]): only that person may do it; any other connection
    /// (the agent itself, another person, an owner) gets [`SessionError::Forbidden`] with
    /// [`Need::Approver`] and an [`AuditEvent::Refused`]. Needs read; the lease doesn't
    /// apply (nothing is written but the record). The version itself is never held or
    /// undone by this.
    ///
    /// A **declined** version stays (for tier 0): [`BlobApproval::restore_to`] is
    /// the version before it, which the person restores explicitly if they want it back,
    /// and [`BlobApproval::later`] lists the versions written since (a restore replaces
    /// their content too: blobs don't merge). The kit never restores on its own.
    ///
    /// Errors: [`SessionError::NoApproval`] (`seq` is the version) when `vid` wasn't written
    /// on anyone's behalf or doesn't exist; [`SessionError::BadApproval`] for `Pending`, or
    /// for a version already settled the other way. Settling it again the same way returns
    /// the record unchanged. Emits [`AuditEvent::Approval`] (`seq` is the version).
    pub fn set_approval(
        &self,
        conn: ConnId,
        vid: VersionId,
        state: ApprovalState,
    ) -> Result<BlobApproval> {
        let out = self.set_approval_inner(conn, vid, state);
        self.for_viewer(conn, out, |l, a| l.blob_approval(a))
    }

    fn set_approval_inner(
        &self,
        conn: ConnId,
        vid: VersionId,
        state: ApprovalState,
    ) -> Result<BlobApproval> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Approve, now)?;
        let pid = st.members[i].p.pid.clone();
        let store = Self::store(&st)?;
        let Some(cur) = store.blob_approval(self.doc_id, vid)? else {
            return Err(SessionError::NoApproval { seq: vid });
        };
        if cur.on_behalf_of != pid {
            self.emit(AuditEvent::Refused {
                key: st.key.clone(),
                pid,
                action: Action::Approve,
                need: Need::Approver,
            });
            return Err(SessionError::Forbidden {
                need: Need::Approver,
            });
        }
        if state == ApprovalState::Pending {
            return Err(SessionError::BadApproval(
                "an approval can only be settled as approved or declined".into(),
            ));
        }
        match cur.state {
            ApprovalState::Pending => {}
            s if s == state => return self.blob_approval_out(&store, vid, cur),
            s => {
                return Err(SessionError::BadApproval(format!(
                    "version {vid} was already settled as {s:?}"
                )))
            }
        }
        let new = cur.settled(state, pid.clone(), now);
        store.set_blob_approval(self.doc_id, vid, &new)?;
        self.emit(AuditEvent::Approval {
            key: st.key.clone(),
            seq: vid,
            pid,
            state,
        });
        self.blob_approval_out(&store, vid, new)
    }

    /// [`BlobApproval`] for `a`: a declined version's way back.
    fn blob_approval_out(
        &self,
        store: &DocStore,
        vid: VersionId,
        a: Approval,
    ) -> Result<BlobApproval> {
        let (mut restore_to, mut later) = (None, Vec::new());
        if a.state == ApprovalState::Declined {
            let all = store.blob_versions(self.doc_id)?;
            restore_to = all
                .iter()
                .rfind(|(id, _)| *id < vid)
                .filter(|(_, v)| !v.redacted)
                .map(|(id, _)| *id);
            later = all
                .iter()
                .filter(|(id, _)| *id > vid)
                .map(|(id, _)| *id)
                .collect();
        }
        Ok(BlobApproval {
            version: vid,
            approval: a,
            restore_to,
            later,
        })
    }

    /// The approval record of version `vid` (`None` when it wasn't written on anyone's
    /// behalf). Needs read; and [`super::Rights::history`] unless the caller is the agent
    /// that wrote it or the person it was written for (the text doc's rule,
    /// [`super::Session::approval`]).
    pub fn approval(&self, conn: ConnId, vid: VersionId) -> Result<Option<Approval>> {
        let out = self.approval_inner(conn, vid);
        self.for_viewer(conn, out, |l, v| v.map(|a| l.approval(a)))
    }

    fn approval_inner(&self, conn: ConnId, vid: VersionId) -> Result<Option<Approval>> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Read, Action::ReadApproval, now)?;
        let pid = st.members[i].p.pid.clone();
        let a = Self::store(&st)?.blob_approval(self.doc_id, vid)?;
        if a.as_ref()
            .is_some_and(|a| a.author == pid || a.on_behalf_of == pid)
        {
            return Ok(a);
        }
        self.admit(&mut st, conn, Need::History, Action::ReadApproval, now)?;
        Ok(a)
    }

    /// Approval records of this doc, oldest version first: the tab's "waiting for my
    /// approval" list is the `Pending` ones whose `on_behalf_of` is me (`log --pending
    /// --on-behalf-of me` on the agent side). With [`super::Rights::history`], all of them;
    /// without, only those where the caller is the agent or the person. Needs read.
    pub fn approvals(&self, conn: ConnId) -> Result<Vec<(VersionId, Approval)>> {
        let out = self.approvals_inner(conn);
        self.for_viewer(conn, out, |l, v| {
            v.into_iter().map(|(id, a)| (id, l.approval(a))).collect()
        })
    }

    fn approvals_inner(&self, conn: ConnId) -> Result<Vec<(VersionId, Approval)>> {
        let now = self.now();
        let mut st = self.lock()?;
        let i = self.admit(&mut st, conn, Need::Read, Action::ReadApproval, now)?;
        let (pid, history) = (st.members[i].p.pid.clone(), st.members[i].rights.history);
        let mut all = Self::store(&st)?.blob_approvals(self.doc_id)?;
        if !history {
            all.retain(|(_, a)| a.author == pid || a.on_behalf_of == pid);
        }
        Ok(all)
    }

    // ----- erasure (K-PURGE) -----

    /// **Purge** blob version `version` (`Some`; the current one is refused with
    /// [`StoreError::CurrentVersion`]: write or restore another first), or (`None`) the
    /// doc's whole history: every version but the current. Owner only (refused with
    /// [`Need::Owner`]). Each purged version keeps its entry (who, when, why, size) with
    /// [`BlobVersion::redacted`] set and the zero id (its keyed id is a digest of the
    /// content: it goes too); reading or restoring it fails with
    /// [`StoreError::PurgedVersion`].
    ///
    /// Then, at once (no GC grace): each released blob nothing else references is removed,
    /// index and file; one still referenced (the same bytes in another version or doc, or a
    /// pack's retain) stays and is counted as [`NotReached::SharedBlobs`]. The doc's
    /// recorded **conflict copies** (beside its file) are scanned: one whose bytes are a
    /// purged blob (compared by keyed id, never a plain hash) is deleted; others are left and
    /// counted ([`NotReached::ConflictCopies`]); copies in the host's folder
    /// ([`Host::conflict_dir`]) are found by their record too. The file is written back first, so it holds
    /// the current content; the store file is rewritten after. Audited as
    /// [`AuditEvent::Purged`]. The approval record of a purged on-behalf version is reached
    /// and kept, as its entry is: it is metadata only (agent, person, state, settler, time;
    /// never content or a blob id), counted in [`PurgeCounts::approvals`].
    pub fn purge(&self, conn: ConnId, version: Option<VersionId>) -> Result<PurgeOutcome> {
        // the doc's internal lock before the session's: a chunked write holds the doc's lock
        // from its first mark to its commit, which takes the session's, so this order never
        // crosses it; the purge (and its compaction) waits for that write's commit
        let _doc = self.blobs.lock_doc(self.doc_id);
        let now = self.now();
        let mut st = self.lock()?;
        let st = &mut *st;
        let i = self.admit(st, conn, Need::Owner, Action::Purge, now)?;
        let by = st.members[i].p.pid.clone();
        let store = Self::store(st)?;
        // a store holding a newer kit's data can't be rewritten: refuse before anything
        // changes (v0.9.5)
        store.check_rewritable()?;
        let all = store.blob_versions(self.doc_id)?;
        let vids: Vec<VersionId> = match version {
            Some(v) if v == st.vid => return Err(StoreError::CurrentVersion(self.doc_id, v).into()),
            Some(v) => {
                if !all.iter().any(|(id, _)| *id == v) {
                    return Err(StoreError::NoVersion(self.doc_id, v).into());
                }
                vec![v]
            }
            None => all
                .iter()
                .filter(|(id, v)| *id != st.vid && !v.redacted)
                .map(|(id, _)| *id)
                .collect(),
        };
        let mut not_reached = Vec::new();
        // the file holds the current content first (an outside save is recorded, not lost);
        // a purge doesn't wait for an app reading a pinned version
        if let Some(d) = st.disk.as_mut() {
            d.hold_until = None;
        }
        if st.disk.is_some() {
            let ok = self.write_back(st, now).is_ok()
                && matches!(Self::disk_state(st), Some(DiskState::Clean));
            if !ok {
                not_reached.push(NotReached::File);
            }
        }
        let space = st.key.space.clone();
        // chunked versions: their chunks' rows and bytes, compacted out of every segment of the
        // doc, in the purge's own transaction
        let (released, approvals, anchors) =
            self.blobs.purge_versions(&space, self.doc_id, &vids, now)?;
        let purged: Vec<BlobId> = released.iter().map(|r| r.1).collect();
        let free: Vec<(u64, BlobId, u64)> = released
            .iter()
            .filter(|r| r.3 == 0)
            .map(|r| (r.0, r.1, r.2))
            .collect();
        let shared = released.len() as u64 - free.len() as u64;
        if shared > 0 {
            not_reached.push(NotReached::SharedBlobs(shared));
        }
        let (blobs_removed, _) = self.blobs.remove_unreferenced_now(&free)?;
        // conflict copies the kit wrote for this doc (recorded on the versions; beside the
        // file, or in the host's folder)
        let (mut copies_removed, mut copies_left) = (0, 0);
        if let Some(base) = Self::copy_base(st) {
            let root = Self::copy_root(st);
            for p in self.copy_paths(st, &base)? {
                // beneath the root (or in the host's folder), never through a link
                let disk::CopyLook::File(at, seen) = disk::look_copy(&p, &root) else {
                    continue;
                };
                let Some(mut f) = disk::open_copy(&at, &seen) else {
                    continue;
                };
                let id = self.blobs.id_of(&space, &mut f).ok().map(|x| x.0);
                drop(f);
                match id {
                    Some(id) if purged.contains(&id) => {
                        if disk::remove_copy(&at, &seen) {
                            copies_removed += 1;
                        } else {
                            copies_left += 1;
                        }
                    }
                    Some(id) if id == st.cur.blob => {}
                    _ => copies_left += 1,
                }
            }
        } else if all.iter().any(|(_, v)| v.conflict_copy.is_some()) {
            not_reached.push(NotReached::File);
        }
        if copies_left > 0 {
            not_reached.push(NotReached::ConflictCopies(copies_left));
        }
        if let Some(d) = st.disk.as_mut() {
            d.own.retain(|b| !purged.contains(b));
        }
        let counts = PurgeCounts {
            blob_versions: vids.len() as u64,
            blobs_removed,
            conflict_copies: copies_removed,
            approvals,
            anchors,
            ..PurgeCounts::default()
        };
        let rewrite = match store.rewrite_file() {
            Ok(r) => {
                // the rewrite the purge's commit asked for at the next open is done
                let _ = store.clear_rewrite_pending();
                Some(r)
            }
            Err(_) => {
                not_reached.push(NotReached::StoreFile);
                None
            }
        };
        not_reached.extend(NotReached::ALWAYS);
        self.emit(AuditEvent::Purged {
            key: st.key.clone(),
            by,
            scope: PurgedScope::BlobVersions { version },
            counts,
        });
        Ok(PurgeOutcome::of_blobs(counts, not_reached, rewrite))
    }

    /// The doc's recorded conflict copies that exist now (beside its file, or in the host's
    /// folder; for a byte scan). Needs history.
    pub fn conflict_copies(&self, conn: ConnId) -> Result<Vec<PathBuf>> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::History, Action::Versions, now)?;
        Ok(self
            .existing_copies(&mut st)?
            .into_iter()
            .map(|c| c.path)
            .collect())
    }

    /// The version `vid` came after: the one before it, or the one before the lost versions
    /// just before it (grouped commits, `store/seq_floor.rs`; none in a store that never lost
    /// one).
    pub(super) fn version_before(&self, store: &DocStore, vid: VersionId) -> Result<VersionId> {
        let before = vid.saturating_sub(1);
        Ok(match store.lost_blob_range(self.doc_id, before)? {
            Some((from, _)) => from.saturating_sub(1),
            None => before,
        })
    }

    // ----- conflict copies -----

    /// The folder recorded copies are relative to: the file's real folder (beneath the root,
    /// no link on the way).
    fn copy_base(st: &BState) -> Option<PathBuf> {
        let d = st.disk.as_ref()?;
        disk::folder_of(&d.path, &d.root).or_else(|| d.path.parent().map(Path::to_owned))
    }

    /// The file's root, beneath which recorded copies are looked at (empty without a file).
    fn copy_root(st: &BState) -> PathBuf {
        st.disk.as_ref().map(|d| d.root.clone()).unwrap_or_default()
    }

    /// The recorded copies (from the versions, once per session; then kept up to date).
    fn copy_records(&self, st: &mut BState) -> Result<Vec<CopyRec>> {
        if st.copies.is_none() {
            let store = Self::store(st)?;
            let mut recs = Vec::new();
            for (vid, v) in store.blob_versions(self.doc_id)? {
                let Some(rec) = v.conflict_copy else {
                    continue;
                };
                // what the save replaced: the version before it
                let kept = self.version_before(&store, vid)?;
                recs.push(CopyRec {
                    version: vid,
                    kept,
                    at_ms: v.at_ms,
                    rec,
                });
            }
            st.copies = Some(recs);
        }
        Ok(st.copies.clone().unwrap_or_default())
    }

    /// Every recorded copy's path (existing or not).
    fn copy_paths(&self, st: &mut BState, base: &Path) -> Result<Vec<PathBuf>> {
        Ok(self
            .copy_records(st)?
            .iter()
            .map(|r| resolve_copy(base, &r.rec))
            .collect())
    }

    /// The recorded copies that exist now as regular files, oldest first.
    fn existing_copies(&self, st: &mut BState) -> Result<Vec<ConflictCopy>> {
        let Some(base) = Self::copy_base(st) else {
            return Ok(Vec::new());
        };
        let root = Self::copy_root(st);
        Ok(self
            .copy_records(st)?
            .into_iter()
            .map(|r| ConflictCopy {
                path: resolve_copy(&base, &r.rec),
                version: r.version,
                kept: r.kept,
                at_ms: r.at_ms,
            })
            .filter(|c| matches!(disk::look_copy(&c.path, &root), disk::CopyLook::File(..)))
            .collect())
    }

    /// the cleanup (on `tick`, at most every [`Config::history_tick_ms`]): delete a
    /// recorded copy older than [`Config::conflict_copy_keep_ms`] when it is still a regular
    /// file holding exactly its version's bytes (compared by keyed id). Kept: a copy whose
    /// version (the content, or the save that made it) is named; a copy a person edited;
    /// one whose version was purged (the purge removed it if it still matched). Returns the
    /// paths removed.
    fn cleanup_copies(&self, st: &mut BState, now: u64) -> Result<Vec<PathBuf>> {
        if st
            .last_cleanup_ms
            .is_some_and(|t| now.saturating_sub(t) < self.config.history_tick_ms)
        {
            return Ok(Vec::new());
        }
        st.last_cleanup_ms = Some(now);
        let Some(base) = Self::copy_base(st) else {
            return Ok(Vec::new());
        };
        let root = Self::copy_root(st);
        let store = Self::store(st)?;
        let space = st.key.space.clone();
        let mut removed = Vec::new();
        for r in self.copy_records(st)? {
            if now.saturating_sub(r.at_ms) < self.config.conflict_copy_keep_ms {
                continue;
            }
            let path = resolve_copy(&base, &r.rec);
            // beneath the root (or in the host's folder), never through a link
            let disk::CopyLook::File(at, seen) = disk::look_copy(&path, &root) else {
                continue;
            };
            let stat = FileStat::of_stat(&seen);
            if st
                .copies_edited
                .get(&path)
                .is_some_and(|s| s.vouches_for(stat))
            {
                continue;
            }
            let (Ok(kept), Ok(saved)) = (
                store.blob_version(self.doc_id, r.kept),
                store.blob_version(self.doc_id, r.version),
            ) else {
                continue;
            };
            if kept.name.is_some() || saved.name.is_some() || kept.redacted {
                continue;
            }
            if seen.len != kept.size {
                st.copies_edited.insert(path, disk::Seen::now(stat));
                continue;
            }
            // hashed through a handle opened beneath the root, when it is still the file
            // looked at
            let hashed = disk::open_copy(&at, &seen)
                .and_then(|mut f| self.blobs.id_of(&space, &mut f).ok().map(|x| x.0));
            match hashed {
                // unchanged while it was hashed (the removal checks its stat again): delete it
                Some(id) if id == kept.blob && disk::remove_copy(&at, &seen) => {
                    st.copies_edited.remove(&path);
                    removed.push(path);
                }
                Some(id) if id != kept.blob => {
                    st.copies_edited.insert(path, disk::Seen::now(stat));
                }
                _ => {}
            }
        }
        Ok(removed)
    }

    // ----- for the manager -----

    pub(crate) fn last_used_ms(&self) -> u64 {
        self.last_used_ms.load(Ordering::Relaxed)
    }

    /// Connections plus a live lease (a held lease keeps the session loaded), or `None`
    /// once closed.
    pub(crate) fn pool_info(&self) -> Option<usize> {
        let now = self.host.now_ms();
        let st = self.lock().ok()?;
        let leased = st.lease.as_ref().is_some_and(|l| now < l.expires_ms);
        Some(st.members.len() + usize::from(leased))
    }

    pub(crate) fn rekey(&self, new: DocKey) -> Result<()> {
        let mut st = self.lock()?;
        if new.space != st.key.space {
            return Err(SessionError::BadPath(
                "a blob doc can't move to another space (its blobs are keyed by space)".into(),
            ));
        }
        Self::store(&st)?.rekey(self.doc_id, new.clone())?;
        st.key = new;
        Ok(())
    }

    /// Close this handle because its doc is being deleted: no write-back. Emits
    /// [`AuditEvent::DocDeleted`] with the connections that were in it (any lease ends with
    /// it); later calls fail with [`SessionError::Deleted`].
    pub(crate) fn close_deleted(&self) {
        let Ok(mut st) = self.lock_any() else {
            return;
        };
        if st.closed.is_some() {
            return;
        }
        let connections = st
            .members
            .iter()
            .map(|m| (m.conn, m.p.pid.clone()))
            .collect();
        self.emit(AuditEvent::DocDeleted {
            key: st.key.clone(),
            connections,
        });
        st.closed = Some(SessionError::Deleted);
        st.store = None;
        st.members.clear();
        st.lease = None;
    }

    /// The host closes this session ([`super::SessionManager::close`]), members or not: the
    /// audit names the connections, then it closes (a pending write-back written, any lease
    /// ended); later calls fail with [`SessionError::Closed`].
    pub(crate) fn close_by_host(&self, reason: &'static str) {
        {
            let Ok(st) = self.lock_any() else {
                return;
            };
            if st.closed.is_some() {
                return;
            }
            let connections = st
                .members
                .iter()
                .map(|m| (m.conn, m.p.pid.clone()))
                .collect();
            self.emit(AuditEvent::SessionClosed {
                key: st.key.clone(),
                connections,
                reason,
            });
        }
        self.close(SessionError::Closed { reason });
    }

    pub(crate) fn close(&self, reason: SessionError) {
        let Ok(mut st) = self.lock_any() else {
            return;
        };
        if st.closed.is_some() {
            return;
        }
        if st.disk.as_ref().is_some_and(|d| d.dirty_since.is_some()) {
            let now = self.host.now_ms();
            let _ = self.write_back(&mut st, now);
        }
        st.closed = Some(reason);
        st.store = None;
        st.members.clear();
        st.lease = None;
    }

    /// The host's clock tick: lease expiry, the stat backup while anyone is present, a
    /// write-back that failed before, and the conflict-copy cleanup.
    pub(crate) fn tick(&self) -> Result<BlobTick> {
        self.refresh_node_claims();
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        let st = &mut *st;
        let mut out = BlobTick {
            expired: self.expire_lease(st, now),
            ..BlobTick::default()
        };
        self.sweep_node_claims(st, now);
        if st.disk.is_none() {
            return Ok(out);
        }
        let d = st.disk.as_ref().expect("checked above");
        // a save that couldn't be recorded: not tried again yet (a write-back would try it too)
        let waits = d.unrecorded.as_ref().is_some_and(|u| now < u.next_ms);
        let polled = now.saturating_sub(d.last_check_ms) >= self.config.disk_poll_ms;
        if !st.members.is_empty() && polled && !waits {
            out.check = Some(self.disk_check(st, now, false)?);
        }
        let d = st.disk.as_ref().expect("checked above");
        let due = d.dirty_since.is_some() && !d.missing && d.declined.is_none();
        out.written = due && !waits && self.write_back(st, now)?;
        out.copies_removed = self.cleanup_copies(st, now)?;
        Ok(out)
    }
}

/// What [`BlobSession::tick`] did.
#[derive(Debug, Default)]
pub(crate) struct BlobTick {
    /// What the stat backup found, when it ran.
    pub check: Option<DiskCheck>,
    pub written: bool,
    /// The pid whose lease ran out.
    pub expired: Option<String>,
    /// Conflict copies the cleanup deleted.
    pub copies_removed: Vec<PathBuf>,
}

// ----- disk sync -----

impl BlobSession {
    /// The host's watcher saw the file change: hash it and record an outside save, if it is
    /// one (see [`BlobSession::check_disk`] for what happens then). Never writes the file,
    /// except a conflict copy beside it.
    pub fn file_changed(&self) -> Result<DiskCheck> {
        let r = self.file_changed_in();
        self.shown(r)
    }

    fn file_changed_in(&self) -> Result<DiskCheck> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.disk_check(&mut st, now, true)
    }

    /// The stat backup: like [`BlobSession::file_changed`], but reads the file only if its
    /// size, mtime or inode changed, or if the kit's last look was inside the file's mtime
    /// tick (git's racy rule). An outside save becomes a version by
    /// [`EXTERNAL_PID`] (`via: "disk"`). When it lands while the lease is held, or while the
    /// doc has a version the file doesn't have yet, it is a **conflict**: a pack that can
    /// merge merges it ([`DiskCheck::Merged`]); otherwise the save stays current (the person
    /// just saved it, and their app shows it), what was current before stays a version, and
    /// a conflict copy of it is written beside the file ([`DiskCheck::Conflict`],
    /// [`AuditEvent::BlobConflict`]).
    pub fn check_disk(&self) -> Result<DiskCheck> {
        let r = self.check_disk_in();
        self.shown(r)
    }

    fn check_disk_in(&self) -> Result<DiskCheck> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.disk_check(&mut st, now, false)
    }

    /// The host paired a rename of the file (same root). Then checks it.
    pub fn file_moved(&self, new_path: &Path) -> Result<DiskCheck> {
        let r = self.file_moved_in(new_path);
        self.shown(r)
    }

    fn file_moved_in(&self, new_path: &Path) -> Result<DiskCheck> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        let st = &mut *st;
        let Some(d) = st.disk.as_mut() else {
            return Err(SessionError::BadPath("this session has no file".into()));
        };
        match disk::probe(new_path, &d.root) {
            Ok(Probe::File { .. }) => {}
            Ok(p) => return Err(probe_error(new_path, &p)),
            Err(e) => return Err(SessionError::Disk(format!("{}: {e}", new_path.display()))),
        }
        d.path = new_path.to_owned();
        d.stat = None;
        self.disk_check(st, now, true)
    }

    /// Write the current version to the file now if it doesn't hold it. Needs read.
    pub fn flush(&self, conn: ConnId) -> Result<FlushOutcome> {
        let r = self.flush_in(conn);
        self.shown(r)
    }

    fn flush_in(&self, conn: ConnId) -> Result<FlushOutcome> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::Read, Action::Flush, now)?;
        let written = self.write_back(&mut st, now)?;
        Ok(FlushOutcome {
            written,
            hash: st.cur.blob.to_hex(),
            disk: Self::disk_state(&st),
        })
    }

    /// `r` as the host may show it: an error's paths made safe: inside this file's
    /// root, relative; elsewhere, `<outside>`.
    fn shown<T>(&self, r: Result<T>) -> Result<T> {
        r.map_err(|e| {
            let root = self
                .lock_any()
                .ok()
                .and_then(|st| st.disk.as_ref().map(|d| d.root.clone()));
            match root {
                Some(root) => e.redacted(&root),
                None => e,
            }
        })
    }

    /// The identity (device and inode) of the file this session syncs with:
    /// a host keys sessions by it as well as by the path. `None` without a file, when the
    /// file is gone, or where the platform has none.
    pub fn file_identity(&self) -> Result<Option<super::disk::FileIdentity>> {
        let at = self
            .lock()?
            .disk
            .as_ref()
            .map(|d| (d.path.clone(), d.root.clone()));
        Ok(at.and_then(|(p, r)| super::disk::identity_beneath(&p, &r)))
    }

    pub fn file_path(&self) -> Result<Option<PathBuf>> {
        Ok(self.lock()?.disk.as_ref().map(|d| d.path.clone()))
    }

    /// Start syncing with the file at `path` (inside canonical `root`): settle a write-back
    /// a crash interrupted, then reconcile like an outside save.
    pub(crate) fn attach_file(&self, path: &Path, root: &Path) -> Result<DiskCheck> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        let st = &mut *st;
        if let Some(d) = &st.disk {
            if d.path == path && d.root == root {
                let look = self.disk_check(st, now, false);
                // opened already: a save that can't be recorded refuses its next write, not this
                return match st.disk.as_ref().is_some_and(|d| d.unrecorded.is_some()) {
                    true => Ok(DiskCheck::Unchanged),
                    false => look,
                };
            }
            return Err(SessionError::BadPath(format!(
                "doc is open at {}; report a rename with file_moved",
                d.path.display()
            )));
        }
        let store = Self::store(st)?;
        let (synced, pending) = store.blob_sync_states(self.doc_id)?;
        let synced = synced.unwrap_or(BlobSync {
            blob: st.cur.blob,
            stat: None,
        });
        let mut d = BDisk {
            path: path.to_owned(),
            root: root.to_owned(),
            synced: synced.blob,
            own: VecDeque::new(),
            stat: synced
                .stat
                .as_deref()
                .and_then(FileStat::from_bytes)
                .map(disk::Seen::loaded),
            unrecorded: None,
            missing: false,
            declined: None,
            dirty_since: None,
            last_check_ms: now,
            hold_until: None,
        };
        // temp files an interrupted write left beside the file, through its folder's handle
        disk::clean_temps(path, root);
        // a write-back that was interrupted: did it land? (hashed through a handle opened
        // beneath the root)
        if let Some(p) = pending {
            let landed = match disk::open(path, root) {
                Ok(Ok(mut f)) => self
                    .blobs
                    .id_of(&st.key.space, &mut f.file)
                    .ok()
                    .map(|(id, _)| (id, f.stat))
                    .filter(|(id, _)| *id == p.blob),
                _ => None,
            };
            match landed {
                Some((id, stat)) => {
                    store.set_blob_synced(
                        self.doc_id,
                        &BlobSync {
                            blob: id,
                            stat: disk::Seen::now(stat).persisted(),
                        },
                    )?;
                    d.synced = id;
                    d.stat = Some(disk::Seen::now(stat));
                }
                None => store.clear_blob_pending(self.doc_id)?,
            }
        }
        st.disk = Some(d);
        let out = self.disk_check(st, now, false)?;
        // a version the file never got (a crash before write-back): write it soon
        if st.disk.as_ref().is_some_and(|d| d.synced != st.cur.blob) {
            Self::mark_dirty(st, now);
        }
        Ok(out)
    }

    fn mark_dirty(st: &mut BState, now: u64) {
        if let Some(d) = st.disk.as_mut() {
            d.dirty_since.get_or_insert(now);
        }
    }

    fn disk_state(st: &BState) -> Option<DiskState> {
        let d = st.disk.as_ref()?;
        Some(if let Some(r) = &d.declined {
            DiskState::Declined(r.clone())
        } else if d.missing {
            DiskState::Missing
        } else if let Some(since_ms) = d.dirty_since {
            DiskState::Dirty { since_ms }
        } else {
            DiskState::Clean
        })
    }

    fn disk_error(&self, st: &BState, what: &str, e: impl std::fmt::Display) -> SessionError {
        let error = format!("{what}: {e}");
        self.emit(AuditEvent::DiskError {
            key: st.key.clone(),
            error: error.clone(),
        });
        SessionError::Disk(error)
    }

    fn set_missing(&self, st: &mut BState) -> DiskCheck {
        let d = st.disk.as_mut().expect("has disk");
        if !d.missing {
            d.missing = true;
            d.stat = None;
            let unflushed = d.dirty_since.is_some();
            self.emit(AuditEvent::FileMissing {
                key: st.key.clone(),
                unflushed,
            });
        }
        DiskCheck::Missing
    }

    /// Record that the file holds `blob` (at `stat`).
    fn set_synced(&self, st: &mut BState, blob: BlobId, stat: FileStat) -> Result<()> {
        Self::store(st)?.set_blob_synced(
            self.doc_id,
            &BlobSync {
                blob,
                stat: disk::Seen::now(stat).persisted(),
            },
        )?;
        let d = st.disk.as_mut().expect("has disk");
        d.synced = blob;
        d.stat = Some(disk::Seen::now(stat));
        Ok(())
    }

    /// Look at the file; hash it when forced or when its stat changed; record an outside
    /// save. Never writes the file (a conflict copy is a new file beside it).
    fn disk_check(&self, st: &mut BState, now: u64, force: bool) -> Result<DiskCheck> {
        self.expire_ticket(st, now);
        let Some(d) = st.disk.as_mut() else {
            return Ok(DiskCheck::Unchanged);
        };
        d.last_check_ms = now;
        let (path, root) = (d.path.clone(), d.root.clone());
        let stat = match disk::probe(&path, &root) {
            Ok(Probe::File { stat, .. }) => stat,
            Ok(_) => return Ok(self.set_missing(st)),
            Err(e) => return Err(self.disk_error(st, &path.display().to_string(), e)),
        };
        if !force && !d.missing && d.stat.is_some_and(|s| s.vouches_for(stat)) {
            return Ok(DiskCheck::Unchanged);
        }
        // hashed (and taken in) through a handle opened beneath the root: a link put on the
        // path since the look above is refused (gone), never followed
        let mut f = match disk::open(&path, &root) {
            Ok(Ok(f)) => f,
            Ok(Err(_)) => return Ok(self.set_missing(st)),
            Err(e) => return Err(self.disk_error(st, &path.display().to_string(), e)),
        };
        let real = f.real.clone();
        let max = self.blobs.config().max_blob_bytes;
        let hashed = if f.stat.size() > max {
            Ok(None)
        } else {
            let id = self
                .blobs
                .id_of(&st.key.space, &mut f.file)
                .map_err(blob_io);
            id.map(|id| Some((id.0, f.stat)))
        };
        let (id, stat) = match hashed {
            Ok(Some(v)) => v,
            Ok(None) => {
                let d = st.disk.as_mut().expect("has disk");
                d.stat = Some(disk::Seen::now(stat));
                d.missing = false;
                if d.declined.is_none() {
                    d.declined = Some(format!("the file is over the {max}-byte blob limit"));
                    self.emit(AuditEvent::FileDeclined {
                        key: st.key.clone(),
                        code: "too_large",
                    });
                }
                return Ok(DiskCheck::Declined(Declined {
                    code: "too_large",
                    message: format!("the file is over the {max}-byte blob limit"),
                }));
            }
            Err(e) => return Err(self.disk_error(st, &real.display().to_string(), e)),
        };
        let d = st.disk.as_mut().expect("has disk");
        let was_missing = std::mem::replace(&mut d.missing, false);
        let before = d.unrecorded.take();
        let was_declined = d.declined.take().is_some();
        d.stat = Some(disk::Seen::now(stat));
        if was_missing || was_declined {
            self.emit(AuditEvent::FileRestored {
                key: st.key.clone(),
            });
        }
        let d = st.disk.as_mut().expect("has disk");
        if id == d.synced || id == st.cur.blob {
            // the file holds what the kit knows (a touch, or our write landed unrecorded):
            // record its stat, so the next open needn't hash it
            self.set_synced(st, id, stat)?;
            if id == st.cur.blob {
                st.disk.as_mut().expect("has disk").dirty_since = None;
            }
            return Ok(DiskCheck::Unchanged);
        }
        if Self::expects(st, &id, now) {
            // the host's announced save: it waits for record_saved. The stat is not kept, so
            // once the ticket lapses the next look hashes the file again and takes it in
            st.disk.as_mut().expect("has disk").stat = None;
            return Ok(DiskCheck::Unchanged);
        }
        let d = st.disk.as_mut().expect("has disk");
        if d.own.contains(&id) {
            // an older write of ours is back (an app saved a stale buffer, or a late echo):
            // its content is a version already; the file holds it now, and the next
            // write-back puts the current version back. Only writes made since the last
            // outside save count (the set is cleared by each: v0.9.5), and every suppressed
            // echo is reported
            self.set_synced(st, id, stat)?;
            Self::mark_dirty(st, now);
            self.emit(AuditEvent::EchoSuppressed {
                key: st.key.clone(),
            });
            return Ok(DiskCheck::OwnWrite);
        }
        let out = match self.ingest(st, &mut f, now) {
            Ok(out) => out,
            Err(e) => return Err(self.save_unrecorded(st, id, &real, before, e, now)),
        };
        // a person saved since the kit's recent writes: one of them coming back now is their
        // save, not an echo (v0.9.5)
        if let Some(d) = st.disk.as_mut() {
            d.own.clear();
        }
        Ok(out)
    }

    /// The save in the file (`id`) couldn't be recorded: `e`. The file doesn't count as seen, so the
    /// next look tries again and no write-back goes over it. A failure after the save was recorded
    /// is `e` itself.
    fn save_unrecorded(
        &self,
        st: &mut BState,
        id: BlobId,
        real: &Path,
        before: Option<Unrecorded>,
        e: SessionError,
        now: u64,
    ) -> SessionError {
        let d = st.disk.as_mut().expect("has disk");
        if d.synced == id {
            return e;
        }
        let e = unrecorded_error(e);
        let error = format!("{}: {e}", real.display());
        let same = before.filter(|u| u.id == id);
        let told = same.as_ref().is_some_and(|u| u.error == error);
        let poll = self.config.disk_poll_ms;
        let wait_ms = same.map_or(poll, |u| {
            (u.wait_ms * 2).min(UNRECORDED_WAIT_MAX_MS).max(poll)
        });
        // (the plant: the file counts as seen, as it did)
        if !crate::beta_plant::planted("unrecorded-save-counts-as-seen") {
            d.stat = None;
            d.unrecorded = Some(Unrecorded {
                id,
                error: error.clone(),
                next_ms: now.saturating_add(wait_ms),
                wait_ms,
            });
        }
        if !told {
            self.emit(AuditEvent::DiskError {
                key: st.key.clone(),
                error,
            });
        }
        e
    }

    /// Record the file's new content (another program saved it).
    /// `f` is the file as `disk_check` opened it beneath the root (read again from its start).
    fn ingest(&self, st: &mut BState, f: &mut disk::Opened, now: u64) -> Result<DiskCheck> {
        let real = f.real.clone();
        let real = real.as_path();
        let stored = f
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|e| BlobError::Io(e.to_string()))
            .and_then(|_| {
                let stat = f.stat;
                let put = self.blobs.put_version(
                    &st.key.space,
                    Some(self.doc_id),
                    &mut f.file,
                    LockWait::Try,
                    &Self::cheap_set(st, None),
                    &PackHints(&*self.pack),
                )?;
                Ok((put, stat))
            });
        let (put, stat) = stored.map_err(|e| {
            let failed = !matches!(e, BlobError::TooLarge { .. });
            SessionError::Disk(unrecorded_text(&e.to_string(), failed))
        })?;
        let space = st.key.space.clone();
        let saved = put.info().id;
        // the app saved: it has read the file, so the hold for it ends (a merge is written now)
        if let Some(d) = st.disk.as_mut() {
            d.hold_until = None;
        }
        let out = self.ingest_stored(st, real, &put, stat, now);
        // the put no longer waits: referenced by the save's version, or given up
        self.blobs.finish(&space, put);
        // the app's buffer is its own save now: the pin follows it, and the hold ends
        if out.is_ok() {
            self.pin_follows_save(st, saved, now)?;
        }
        out
    }

    /// [`BlobSession::ingest`] once the file's bytes are stored (`info`).
    fn ingest_stored(
        &self,
        st: &mut BState,
        real: &Path,
        put: &VersionPut,
        stat: FileStat,
        now: u64,
    ) -> Result<DiskCheck> {
        let info = put.info();
        let store = Self::store(st)?;
        self.expire_lease(st, now);
        let holder = st.lease.clone();
        let d = st.disk.as_ref().expect("has disk");
        let (base, file_name) = (
            d.synced,
            real.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_owned(),
        );
        // the file holds a version the kit wrote (an agent's write, a restore, a merge): an
        // app that opened the file before that write may be saving over it, and nothing says
        // which. Its save keeps both, never replaces the kit's write silently. Decided from
        // the current version's persisted reason and via (`kit_wrote`), so a restart between
        // the write and the save changes nothing
        //
        // The version the app opened (`note_opened`), when noted and still held, is the save's
        // base: what the app had, whatever the kit wrote since. Then a save is a conflict only
        // when the doc moved past that version, and it merges from it (`merge3_known`); with
        // no pin, everything is as before
        //
        // The save's own stamp, when its format has one (`save_lineage`), comes first: the
        // version it names is its base; a stamp naming no version the kit holds is another
        // writer's line, and keeps both
        let stamp = match stamp_ignored() {
            true => Stamp::None,
            false => self.stamp_of(st, real, put),
        };
        let (pinned, base_is) = match stamp {
            Stamp::Base(b) => (Some(b), Some(SaveBase::Stamped)),
            _ if opened_ignored() => (None, None),
            _ => match self.pin_checked(st)?.and_then(|p| p.blob) {
                Some(b) => (Some(b), Some(SaveBase::Opened)),
                None => (None, None),
            },
        };
        let base_is = match (base_is, base_always_known()) {
            (None, true) => Some(SaveBase::Opened),
            (b, _) => b,
        };
        let unknown_stamp = matches!(stamp, Stamp::Unknown);
        let stale_over_kit = pinned.is_none()
            && !base_always_known()
            && holder.is_none()
            && st.cur.blob == base
            && kit_wrote(&st.cur)
            && !stale_after_kit_write_ignored();
        let conflict = holder.is_some()
            || unknown_stamp
            || match pinned {
                Some(p) => st.cur.blob != p,
                None => st.cur.blob != base || stale_over_kit,
            };
        let mut theirs = BlobVersion::new(
            info.id,
            info.size,
            now,
            EXTERNAL_PID,
            "external edit",
            "disk",
            BlobReason::External,
        );
        theirs.mtime_ms = stat.mtime_ms();
        let sync = BlobSync {
            blob: info.id,
            stat: disk::Seen::now(stat).persisted(),
        };
        if !conflict {
            let vid = store.commit_blob_versions_with(
                self.doc_id,
                &st.key.space,
                st.vid,
                std::slice::from_ref(&theirs),
                Some(&sync),
                put.chunked().as_slice(),
            )?[0];
            st.vid = vid;
            st.cur = theirs;
            self.want_index(st, st.vid, st.cur.blob, st.cur.size);
            let d = st.disk.as_mut().expect("has disk");
            d.synced = info.id;
            d.stat = Some(disk::Seen::now(stat));
            d.dirty_since = None;
            self.emit(AuditEvent::ExternalEdit {
                key: st.key.clone(),
                seq: vid,
            });
            return Ok(DiskCheck::Ingested { version: vid });
        }
        let (kept, ours) = (st.vid, st.cur.clone());
        // no merge over a kit write: the base would be the kit's own version, and a merge from
        // it takes the save whole (what the app started from is unknown)
        let merged = if stale_over_kit || unknown_stamp {
            None
        } else {
            self.try_merge(
                st,
                &store,
                real,
                (pinned.unwrap_or(base), base_is),
                &ours,
                (&theirs, put),
                &sync,
                stat,
                now,
            )?
        };
        if let Some(out) = merged {
            return Ok(out);
        }
        // keep both: the save is current; what it replaced is a version and a copy
        let who = match &holder {
            Some(l) if ours.author.starts_with(super::RESERVED_PID_PREFIX) => l.name.clone(),
            _ => ours.author_name.clone(),
        };
        let copy = self.write_conflict_copy(st, real, &file_name, &ours, &who, now);
        theirs.conflict_copy = copy.clone();
        let at_ms = theirs.at_ms;
        let committed = store.commit_blob_versions_with(
            self.doc_id,
            &st.key.space,
            st.vid,
            std::slice::from_ref(&theirs),
            Some(&sync),
            put.chunked().as_slice(),
        );
        let vid = match committed {
            Ok(vids) => vids[0],
            Err(e) => {
                // no version names the copy, and the next look writes another
                self.drop_conflict_copy(st, real, copy.as_deref());
                return Err(e.into());
            }
        };
        st.vid = vid;
        st.cur = theirs;
        self.want_index(st, st.vid, st.cur.blob, st.cur.size);
        if let (Some(recs), Some(rec)) = (st.copies.as_mut(), copy.clone()) {
            recs.push(CopyRec {
                version: vid,
                kept,
                at_ms,
                rec,
            });
        }
        let d = st.disk.as_mut().expect("has disk");
        d.synced = info.id;
        d.stat = Some(disk::Seen::now(stat));
        d.dirty_since = None;
        self.emit(AuditEvent::ExternalEdit {
            key: st.key.clone(),
            seq: vid,
        });
        self.emit(AuditEvent::BlobConflict {
            key: st.key.clone(),
            current: vid,
            kept,
            copy: copy.clone(),
            lease_holder: holder.map(|l| l.pid),
        });
        let base = real.parent().map(Path::to_owned);
        Ok(DiskCheck::Conflict {
            version: vid,
            kept,
            copy: copy.and_then(|c| base.map(|b| resolve_copy(&b, &c))),
        })
    }

    /// Remove the conflict copy `rec` written for a save at `real` that wasn't recorded after all.
    fn drop_conflict_copy(&self, st: &BState, real: &Path, rec: Option<&str>) {
        // (the plant: it stays, one more at each try)
        if crate::beta_plant::planted("conflict-copy-left-behind") {
            return;
        }
        let Some(path) = real.parent().zip(rec).map(|(b, r)| resolve_copy(b, r)) else {
            return;
        };
        if let disk::CopyLook::File(at, seen) = disk::look_copy(&path, &Self::copy_root(st)) {
            disk::remove_copy(&at, &seen);
        }
    }

    /// What the save at `real` (stored as `put`) says of its base, from its own stamp
    /// ([`BlobPack::save_lineage`]), for a pack that can merge: the version among the latest
    /// [`LINEAGE_VERSIONS_READ`] whose stamp is the save's `made_on`. Bytes are read within
    /// `blob_merge_max_bytes`; what can't be read is [`Stamp::None`].
    fn stamp_of(&self, st: &BState, real: &Path, put: &VersionPut) -> Stamp {
        if !self.pack.can_merge() {
            return Stamp::None;
        }
        let space = st.key.space.clone();
        let max = self.config.blob_merge_max_bytes;
        let info = put.info();
        let theirs = match put.chunked() {
            None => self
                .blobs
                .read_to_vec_of(&space, self.doc_id, &info.id, max)
                .ok(),
            Some(_) if info.size <= max => Self::read_again(st, real).ok(),
            Some(_) => None,
        };
        let Some(made_on) = theirs
            .and_then(|b| self.pack.save_lineage(&b))
            .and_then(|l| l.made_on)
        else {
            return Stamp::None;
        };
        let Ok(store) = Self::store(st) else {
            return Stamp::None;
        };
        let Ok(versions) = store.blob_versions(self.doc_id) else {
            return Stamp::None;
        };
        for (_, v) in versions
            .iter()
            .rev()
            .filter(|(_, v)| !v.redacted)
            .take(LINEAGE_VERSIONS_READ)
        {
            let Ok(b) = self.blobs.read_to_vec_of(&space, self.doc_id, &v.blob, max) else {
                continue;
            };
            if self.pack.save_lineage(&b).map(|l| l.this) == Some(made_on.clone()) {
                return Stamp::Base(v.blob);
            }
        }
        Stamp::Unknown
    }

    /// Tier 0.5: let the pack merge a conflicting save. `None`: no merge (tier 0, too big,
    /// or the pack reported a conflict).
    #[allow(clippy::too_many_arguments)]
    fn try_merge(
        &self,
        st: &mut BState,
        store: &DocStore,
        real: &Path,
        (base, base_is): (BlobId, Option<SaveBase>),
        ours: &BlobVersion,
        (theirs, theirs_put): (&BlobVersion, &VersionPut),
        sync: &BlobSync,
        stat: FileStat,
        now: u64,
    ) -> Result<Option<DiskCheck>> {
        if !self.pack.can_merge() {
            return Ok(None);
        }
        let space = st.key.space.clone();
        let max = self.config.blob_merge_max_bytes;
        let read = |id: &BlobId| self.blobs.read_to_vec_of(&space, self.doc_id, id, max);
        // a chunked save isn't readable until its commit: its bytes are the file's, if the
        // file still holds them
        let read_theirs = || -> std::result::Result<Vec<u8>, BlobError> {
            if theirs_put.chunked().is_none() {
                return read(&theirs.blob);
            }
            if theirs.size > max {
                return Err(BlobError::TooLarge { limit: max });
            }
            let b = Self::read_again(st, real).map_err(|e| BlobError::Io(e.to_string()))?;
            if self.blobs.id_of(&space, &mut &b[..])?.0 != theirs.blob {
                return Err(BlobError::Damaged("the file changed".into()));
            }
            Ok(b)
        };
        let (Ok(b), Ok(o), Ok(t)) = (read(&base), read(&ours.blob), read_theirs()) else {
            return Ok(None);
        };
        let merged = match base_is {
            Some(base_is) => self.pack.merge3_known(&SaveMerge {
                base: &b,
                ours: &o,
                theirs: &t,
                base_is,
            }),
            None => self.pack.merge3_bytes(&b, &o, &t),
        };
        let BlobMerge::Merged(m) = merged else {
            return Ok(None);
        };
        // a merge is the kit's, for no connection: the current version's chunks only
        let cheap = Self::cheap_set(st, None);
        let put = match theirs_put.as_chunked() {
            Some(prev) => {
                self.blobs
                    .put_version_after(&space, prev, &m, &cheap, &PackHints(&*self.pack))
            }
            None => self.blobs.put_version_bytes(
                &space,
                Some(self.doc_id),
                &m,
                LockWait::Try,
                &cheap,
                &PackHints(&*self.pack),
            ),
        };
        let mput = match put {
            // too large to be a version: no merge, as with a side too large to read
            Err(BlobError::TooLarge { .. }) if !planted_merge_over_limit_fails() => {
                return Ok(None)
            }
            put => put?,
        };
        let info = mput.info();
        let merged = BlobVersion::new(
            info.id,
            info.size,
            now,
            MERGE_PID,
            "merge",
            "disk",
            BlobReason::Merged,
        );
        // the file holds theirs until the merge is written back
        let chunked: Vec<&ChunkCommit> = theirs_put
            .chunked()
            .into_iter()
            .chain(mput.chunked())
            .collect();
        let committed = store.commit_blob_versions_with(
            self.doc_id,
            &space,
            st.vid,
            &[theirs.clone(), merged.clone()],
            Some(sync),
            &chunked,
        );
        // the put no longer waits: referenced by the merge's version, or given up
        self.blobs.finish(&space, mput);
        let vids = committed?;
        self.want_index(st, vids[0], theirs.blob, theirs.size);
        st.vid = vids[1];
        st.cur = merged;
        self.want_index(st, st.vid, st.cur.blob, st.cur.size);
        let d = st.disk.as_mut().expect("has disk");
        d.synced = theirs.blob;
        d.stat = Some(disk::Seen::now(stat));
        self.emit(AuditEvent::ExternalEdit {
            key: st.key.clone(),
            seq: vids[0],
        });
        self.emit(AuditEvent::BlobMerged {
            key: st.key.clone(),
            version: vids[1],
        });
        Self::mark_dirty(st, now);
        let _ = self.write_back(st, now);
        Ok(Some(DiskCheck::Merged { version: vids[1] }))
    }

    /// The file at `real` (the session's, under its root) read again, through a handle opened
    /// beneath the root: a chunked save's bytes are the file's.
    fn read_again(st: &BState, real: &Path) -> io::Result<Vec<u8>> {
        let root = Self::copy_root(st);
        match disk::open(real, &root)? {
            Ok(mut f) => {
                let mut b = Vec::new();
                f.file.read_to_end(&mut b)?;
                Ok(b)
            }
            Err(p) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                probe_problem(real, &p),
            )),
        }
    }

    /// Write `ours` as a conflict copy (atomic, never over an existing file), beside the file
    /// or in [`Host::conflict_dir`]'s folder (created if missing). Returns its record: its
    /// path relative to the file's folder (a plain file name when beside it), or `None`
    /// (reported as a disk error) if that failed: the content is a version either way.
    fn write_conflict_copy(
        &self,
        st: &BState,
        real: &Path,
        file_name: &str,
        ours: &BlobVersion,
        who: &str,
        now: u64,
    ) -> Option<String> {
        let space = st.key.space.clone();
        let placed = match Beneath::new(&Self::copy_root(st), real) {
            Ok(file) => place_conflict_copy(
                &*self.host,
                &|f, at, w| self.pack.conflict_copy_name(f, at, w),
                &file,
                file_name,
                who,
                now,
                |f| {
                    self.blobs
                        .copy_to_of(&space, self.doc_id, &ours.blob, f)
                        .map_err(blob_io)?;
                    Ok(())
                },
            ),
            Err(r) => Err((
                "the conflict copy's folder".to_owned(),
                r.describe().to_owned(),
            )),
        };
        match placed {
            Ok(rec) => rec,
            Err((what, e)) => {
                self.disk_error(st, &what, e);
                None
            }
        }
    }

    /// A demotion's write-back ([`super::SessionManager::demote_text_file`]): the current
    /// version to the file now, if it doesn't hold it (`write_back`'s rules).
    pub(crate) fn write_back_now(&self) -> Result<bool> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.write_back(&mut st, now)
    }

    /// Write the current version to the file if it doesn't hold it. Checks the file first
    /// (by stat; an outside save is recorded before anything is written), then writes
    /// atomically from the blob store (verified; a damaged blob is never written), recording
    /// the write in flight before the rename so a crash is recognised on the next open.
    /// Never makes the file again: deleted before the rename, it stays deleted (`Missing`, as
    /// a delete found first); another file put in its place since the check above is left as
    /// it is, and the next write-back takes it in first (`disk::Place::Replace`).
    fn write_back(&self, st: &mut BState, now: u64) -> Result<bool> {
        if st.disk.as_ref().map_or(true, |d| d.declined.is_some()) {
            return Ok(false);
        }
        // an app is reading the version pinned for it (`note_opened`, `FileNow`): wait
        if Self::held(st, now) {
            return Ok(false);
        }
        // the host is writing the file itself: never write over its save (retried on tick)
        self.expire_ticket(st, now);
        if st.expected.is_some() {
            return Ok(false);
        }
        let stale = match self.disk_check(st, now, false)? {
            DiskCheck::Missing | DiskCheck::Declined(_) => return Ok(false),
            DiskCheck::OwnWrite => true,
            _ => false,
        };
        let d = st.disk.as_mut().expect("has disk");
        if d.synced == st.cur.blob && !stale {
            d.dirty_since = None;
            return Ok(false);
        }
        // the file this write-back replaces: the one the check above read (its stat, taken
        // in this call), else the one the look below finds. The write never makes it again,
        // and replaces it only while it is still that file (`disk::Place::Replace`)
        let (path, root, read) = (d.path.clone(), d.root.clone(), d.stat.map(|s| s.stat));
        let (real, looked) = match disk::probe(&path, &root) {
            Ok(Probe::File { real, stat, .. }) => (real, stat),
            Ok(_) => {
                self.set_missing(st);
                return Ok(false);
            }
            Err(e) => {
                let p = path.display().to_string();
                return Err(self.disk_error(st, &p, e));
            }
        };
        let seen = read.unwrap_or(looked);
        let store = Self::store(st)?;
        let blob = st.cur.blob;
        store.set_blob_pending(self.doc_id, &BlobSync { blob, stat: None })?;
        let space = st.key.space.clone();
        // beneath the root, through the folder's handle: a link put on the path since the look
        // above refuses it (gone), and nothing is written; a file deleted since is never made
        // again, and another file put in its place is never written over
        let place = disk::Place::Replace { seen };
        let written = disk::atomic_write_with(&path, &root, place, |f| {
            self.blobs
                .copy_to_of(&space, self.doc_id, &blob, f)
                .map_err(blob_io)?;
            Ok(())
        });
        let stat = match written {
            Ok(Ok((stat, dir_sync))) => {
                if let Some(e) = dir_sync {
                    self.disk_error(st, "fsync of the file's folder", e);
                }
                stat
            }
            // gone (deleted, or a link or a folder put there, since the look or before the
            // rename): as a delete found before the write-back (the versions kept)
            Ok(Err(NotWritten::Refused(_))) => {
                let _ = store.clear_blob_pending(self.doc_id);
                self.set_missing(st);
                return Ok(false);
            }
            // another program's file took its place: left as it is, the version still
            // unwritten; the next write-back's check takes that file in first
            Ok(Err(NotWritten::Replaced)) => {
                let _ = store.clear_blob_pending(self.doc_id);
                return Ok(false);
            }
            Err(e) => {
                let _ = store.clear_blob_pending(self.doc_id);
                return Err(self.disk_error(st, &real.display().to_string(), e));
            }
        };
        // the file is in place: if recording it fails, the next open hashes the file,
        // finds the write in flight and promotes it
        if let Err(e) = self.set_synced(st, blob, stat) {
            self.disk_error(st, "recording the write-back", e);
        }
        let d = st.disk.as_mut().expect("has disk");
        d.synced = blob;
        d.stat = Some(disk::Seen::now(stat));
        d.own.push_back(blob);
        while d.own.len() > OWN_WRITES_KEPT {
            d.own.pop_front();
        }
        d.dirty_since = None;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_copy_names() {
        // 2026-10-27 14:30:05 UTC
        let at = 1_793_111_405_000;
        assert_eq!(
            conflict_copy_name("report.pdf", at, "Alice"),
            "report (conflict Alice 2026-10-27 143005).pdf"
        );
        assert_eq!(
            conflict_copy_name("Makefile", at, "a/b:c"),
            "Makefile (conflict a_b_c 2026-10-27 143005)"
        );
        assert_eq!(
            conflict_copy_name(".bashrc", at, "  "),
            ".bashrc (conflict someone 2026-10-27 143005)"
        );
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }
}
