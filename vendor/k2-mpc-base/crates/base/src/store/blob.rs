//! Tier 0 in the store: the blob index (per-space keys, one row per blob with its size and
//! reference count) and blob docs (the pointer history and the disk-sync state).
//!
//! The bytes themselves are files under a folder the host chooses ([`crate::blob`]); only the
//! index is here, so a version and the reference it takes on a blob commit in **one**
//! transaction.

use redb::{ReadableTable, TableDefinition, WriteTransaction};

use super::chunks::{self, ChunkCommit, ChunkId};
use super::enc::{R, W};
use super::turns;
use super::{
    dec_approval, enc_approval, Approval, DocId, DocMeta, DocStore, StoreError, VersionId, DOCS,
    META, PATHS,
};
use crate::blob::BlobId;

/// Space name → its key record.
pub(super) const BLOB_SPACES: TableDefinition<&str, &[u8]> = TableDefinition::new("blob_spaces");
/// (space number, blob id) → size, references, since.
pub(super) const BLOBS: TableDefinition<(u64, &[u8]), &[u8]> = TableDefinition::new("blobs");
/// (doc, version) → a blob doc's pointer history.
pub(super) const BLOB_VERSIONS: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("blob_versions");
/// (doc, slot) → disk sync of a blob doc: slot 0 synced, 1 a write-back in flight.
pub(super) const BLOB_SYNC: TableDefinition<(u64, u8), &[u8]> = TableDefinition::new("blob_sync");
/// (doc, version) → the approval record of an on-behalf blob version (format 4). The same
/// record as a text change's (`approvals`), in its own table: a blob version number and a
/// text change's log position never share a key space, so no reader of `approvals` (text
/// purge, the revert window, the pending cap) can take one for the other.
pub(super) const BLOB_APPROVALS: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("blob_approvals");

/// A purged space: its key's number, the blobs (id, size) whose rows were removed, and how
/// many structure-index rows went with them.
pub(crate) type PurgedSpace = (u64, Vec<(BlobId, u64)>, u64);

/// A blob a purge released: the space's key number, its id and size, and the references
/// it still has (0: nothing else uses it, so its bytes can go now).
pub(crate) type PurgedBlob = (u64, BlobId, u64, u64);

const SYNCED: u8 = 0;
const PENDING: u8 = 1;

/// The pack name stored for a blob doc. A text session opening one gets `PackMismatch`.
pub const BLOB_DOC_PACK: &str = "kit:blob";

pub(super) fn create_tables(w: &WriteTransaction) -> Result<(), StoreError> {
    w.open_table(BLOB_SPACES)?;
    w.open_table(BLOBS)?;
    w.open_table(BLOB_VERSIONS)?;
    w.open_table(BLOB_SYNC)?;
    w.open_table(BLOB_APPROVALS)?;
    Ok(())
}

/// Record a version and, when an agent wrote it on someone's behalf, its `Pending` approval,
/// in `w` (the caller's transaction: both or neither).
pub(super) fn put_version(
    w: &WriteTransaction,
    id: DocId,
    vid: VersionId,
    v: &BlobVersion,
) -> Result<(), StoreError> {
    w.open_table(BLOB_VERSIONS)?
        .insert((id, vid), enc_version(v).as_slice())?;
    super::turns::put_in(w, super::turns::BLOB_TURNS, id, vid, v.turn.as_ref())?;
    super::verbs::put_blob_in(w, id, vid, v.verb.as_deref(), &v.calls, v.revert)?;
    if let Some(p) = &v.on_behalf_of {
        w.open_table(BLOB_APPROVALS)?.insert(
            (id, vid),
            enc_approval(&Approval::pending(v.author.clone(), p.clone())).as_slice(),
        )?;
    }
    Ok(())
}

/// Format 3 → 4: every on-behalf blob version a format-3 store holds gets the `Pending`
/// approval it would have had (nobody could settle it before), in `w`, the open's own
/// transaction. Versions that already have one are left alone. Returns how many it added.
pub(super) fn backfill_approvals(w: &WriteTransaction) -> Result<u64, StoreError> {
    let mut missing = Vec::new();
    {
        let versions = w.open_table(BLOB_VERSIONS)?;
        let approvals = w.open_table(BLOB_APPROVALS)?;
        for kv in versions.iter()? {
            let (k, v) = kv?;
            let v = dec_version(v.value())?;
            if let Some(p) = v.on_behalf_of {
                if approvals.get(k.value())?.is_none() {
                    missing.push((k.value(), Approval::pending(v.author, p)));
                }
            }
        }
    }
    let mut t = w.open_table(BLOB_APPROVALS)?;
    for (k, a) in &missing {
        t.insert(*k, enc_approval(a).as_slice())?;
    }
    Ok(missing.len() as u64)
}

/// Algorithm of a space key: 1 = HMAC-SHA256.
const ALG_HMAC_SHA256: u8 = 1;

/// A space's blob key. The key is secret: blob ids are `HMAC(key, bytes)`, so equal files in
/// two spaces get unrelated ids, and a small file can't be guessed from its id.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SpaceKey {
    /// Number of this key generation (names the space's folder; never reused).
    pub no: u64,
    pub key: [u8; 32],
}

impl std::fmt::Debug for SpaceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SpaceKey {{ no: {}, key: <secret> }}", self.no)
    }
}

fn enc_space(k: &SpaceKey) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u8(ALG_HMAC_SHA256).u64(k.no).bytes(&k.key);
    w.0
}

fn dec_space(b: &[u8]) -> Result<SpaceKey, StoreError> {
    let mut r = R::new(b, "blob space");
    if r.u8()? != 1 || r.u8()? != ALG_HMAC_SHA256 {
        return Err(StoreError::Corrupt("blob space version"));
    }
    let no = r.u64()?;
    let key: [u8; 32] = r
        .bytes()?
        .try_into()
        .map_err(|_| StoreError::Corrupt("blob space key"))?;
    r.end()?;
    Ok(SpaceKey { no, key })
}

/// One blob's index row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlobRow {
    pub size: u64,
    /// References held by blob-doc versions (and [`crate::blob::BlobStore::retain`]).
    pub refs: u64,
    /// When it was stored, re-stored, or last lost its last reference (host clock). GC
    /// removes an unreferenced blob only once this is older than the grace period.
    pub since_ms: u64,
}

fn enc_row(r: &BlobRow) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u64(r.size).u64(r.refs).u64(r.since_ms);
    w.0
}

pub(super) fn dec_row(b: &[u8]) -> Result<BlobRow, StoreError> {
    let mut r = R::new(b, "blob row");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("blob row version"));
    }
    let row = BlobRow {
        size: r.u64()?,
        refs: r.u64()?,
        since_ms: r.u64()?,
    };
    r.end()?;
    Ok(row)
}

/// Why a blob doc's pointer moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BlobReason {
    /// The doc's first content (from the file, or the bytes it was opened with).
    Import,
    /// A participant's `write --base`.
    Write,
    /// Another program saved the file.
    External,
    /// A participant restored an older version (a forward change).
    Restore,
    /// A pack merged a conflicting save (tier 0.5).
    Merged,
}

impl BlobReason {
    fn to_u8(self) -> u8 {
        match self {
            Self::Import => 1,
            Self::Write => 2,
            Self::External => 3,
            Self::Restore => 4,
            Self::Merged => 5,
        }
    }
    fn from_u8(v: u8) -> Result<Self, StoreError> {
        Ok(match v {
            1 => Self::Import,
            2 => Self::Write,
            3 => Self::External,
            4 => Self::Restore,
            5 => Self::Merged,
            _ => return Err(StoreError::Corrupt("blob version reason")),
        })
    }
}

/// One version of a blob doc: where the pointer pointed, who set it and why. The doc's
/// current content is its latest version; versions **are** the pointer's history.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BlobVersion {
    /// The content (keyed by the doc's space).
    pub blob: BlobId,
    pub size: u64,
    /// The file's modification time (ms since the Unix epoch) when the content came from
    /// disk; `None` otherwise.
    pub mtime_ms: Option<u64>,
    /// When the pointer moved (host clock).
    pub at_ms: u64,
    /// Who moved it: a pid, or the kit's own (`kit:import`, `kit:external`).
    pub author: String,
    /// Their display name then (for conflict copies and history).
    pub author_name: String,
    /// Surface: `"cli"`, `"tab"`, `"disk"`...
    pub via: String,
    pub on_behalf_of: Option<String>,
    pub reason: BlobReason,
    /// A named version is never removed by retention.
    pub name: Option<String>,
    /// For [`BlobReason::Restore`]: the version restored.
    pub restored_from: Option<VersionId>,
    /// The conflict copy the kit wrote when this save conflicted, holding the content that
    /// was current before it (the previous version): its path relative to the file's folder,
    /// a plain file name when beside it (as every copy before v0.4.0 is), or a path into the
    /// host's conflict folder (`Host::conflict_dir`).
    pub conflict_copy: Option<String>,
    /// A purge removed this version's content (format 3): the entry stays (who, when, why,
    /// `size`), `blob` is the zero id, and reading or restoring it fails.
    pub redacted: bool,
    /// The host-given turn of the call that set it ([`crate::turn`]; the `blob_turns` table,
    /// not this record): `None` for a person's, a shell's, the kit's own, a version made before
    /// turns, and after an erasure of its author (or of the person it was set for).
    pub turn: Option<crate::turn::Turn>,
    /// The verb the kit ran to make it, when a pack's verb made it through
    /// [`crate::session::BlobSession::run_tool`] (the `blob_verbs` table, not this record):
    /// `None` for a whole-file write, a restore, an outside save, a merge, the import, a
    /// version made before verbs, and after an erasure of its author (or of the person it was
    /// set for). `batch` for a batch, whose calls are [`BlobVersion::calls`].
    pub verb: Option<String>,
    /// A batch's calls, each by its verb name, in order; empty for any other version.
    pub calls: Vec<String>,
    /// A revert's version and step (`revert`, `undo`, `redo`; the `blob_verbs` table's record
    /// version 2): `None` for every other version.
    pub revert: Option<Revert>,
}

/// What a revert version took away ([`BlobVersion::revert`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Revert {
    /// The version whose change it took away.
    pub version: VersionId,
    pub step: RevertStep,
}

impl Revert {
    pub fn new(version: VersionId, step: RevertStep) -> Self {
        Revert { version, step }
    }
}

/// How a revert was asked for ([`Revert::step`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RevertStep {
    /// `revert <version>`.
    Revert,
    /// The caller's own undo.
    Undo,
    /// The caller's own redo (a revert of their undo).
    Redo,
}

impl RevertStep {
    /// The verb recorded for it: `revert`, `undo` or `redo`.
    pub fn verb(self) -> &'static str {
        match self {
            RevertStep::Revert => "revert",
            RevertStep::Undo => "undo",
            RevertStep::Redo => "redo",
        }
    }
}

impl BlobVersion {
    /// A version for `blob` (`size` bytes) set by `author` at `at_ms`.
    pub fn new(
        blob: BlobId,
        size: u64,
        at_ms: u64,
        author: impl Into<String>,
        author_name: impl Into<String>,
        via: impl Into<String>,
        reason: BlobReason,
    ) -> Self {
        Self {
            blob,
            size,
            mtime_ms: None,
            at_ms,
            author: author.into(),
            author_name: author_name.into(),
            via: via.into(),
            on_behalf_of: None,
            reason,
            name: None,
            restored_from: None,
            conflict_copy: None,
            redacted: false,
            turn: None,
            verb: None,
            calls: Vec::new(),
            revert: None,
        }
    }
}

fn opt_u64(w: &mut W, v: Option<u64>) {
    match v {
        None => w.u8(0),
        Some(x) => w.u8(1).u64(x),
    };
}

fn r_opt_u64(r: &mut R<'_>) -> Result<Option<u64>, StoreError> {
    match r.u8()? {
        0 => Ok(None),
        1 => Ok(Some(r.u64()?)),
        _ => Err(StoreError::Corrupt("blob version")),
    }
}

/// `v` with its turn from `tt` (the `blob_turns` table, if the store has one) and its verb from
/// `vt` (the `blob_verbs` table, if it has one).
fn with_turn(
    tt: &turns::ReadTurns,
    vt: &turns::ReadTurns,
    id: DocId,
    vid: VersionId,
    mut v: BlobVersion,
) -> Result<BlobVersion, StoreError> {
    v.turn = turns::get(tt, id, vid)?;
    if let Some((verb, calls, revert)) = super::verbs::get_blob(vt, id, vid)? {
        v.verb = Some(verb);
        v.calls = calls;
        v.revert = revert;
    }
    Ok(v)
}

/// Blob version record 2: record 1 plus the `redacted` flag at the end.
pub(super) fn enc_version(v: &BlobVersion) -> Vec<u8> {
    let mut w = W::default();
    w.u8(2).bytes(v.blob.as_bytes()).u64(v.size);
    opt_u64(&mut w, v.mtime_ms);
    w.u64(v.at_ms)
        .str(&v.author)
        .str(&v.author_name)
        .str(&v.via)
        .opt_str(v.on_behalf_of.as_deref())
        .u8(v.reason.to_u8())
        .opt_str(v.name.as_deref());
    opt_u64(&mut w, v.restored_from);
    w.opt_str(v.conflict_copy.as_deref());
    w.u8(u8::from(v.redacted));
    w.0
}

pub(super) fn dec_version(b: &[u8]) -> Result<BlobVersion, StoreError> {
    let mut r = R::new(b, "blob version");
    let ver = r.u8()?;
    if ver != 1 && ver != 2 {
        return Err(StoreError::Corrupt("blob version record version"));
    }
    let blob = BlobId::from_slice(&r.bytes()?).ok_or(StoreError::Corrupt("blob id"))?;
    let v = BlobVersion {
        blob,
        size: r.u64()?,
        mtime_ms: r_opt_u64(&mut r)?,
        at_ms: r.u64()?,
        author: r.str()?,
        author_name: r.str()?,
        via: r.str()?,
        on_behalf_of: r.opt_str()?,
        reason: BlobReason::from_u8(r.u8()?)?,
        name: r.opt_str()?,
        restored_from: r_opt_u64(&mut r)?,
        conflict_copy: r.opt_str()?,
        redacted: ver >= 2 && r.u8()? != 0,
        turn: None,
        verb: None,
        calls: Vec::new(),
        revert: None,
    };
    r.end()?;
    Ok(v)
}

/// What a blob doc's file holds (or a write-back in flight will make it hold).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BlobSync {
    pub blob: BlobId,
    /// The file's stat when it was synced (opaque, `disk::FileStat`), to skip re-hashing an
    /// unchanged file on open. `None` for a write-back in flight.
    pub stat: Option<Vec<u8>>,
}

pub(super) fn enc_sync(s: &BlobSync) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1)
        .bytes(s.blob.as_bytes())
        .opt_bytes(s.stat.as_deref());
    w.0
}

fn dec_sync(b: &[u8]) -> Result<BlobSync, StoreError> {
    let mut r = R::new(b, "blob sync");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("blob sync version"));
    }
    let blob = BlobId::from_slice(&r.bytes()?).ok_or(StoreError::Corrupt("blob id"))?;
    let s = BlobSync {
        blob,
        stat: r.opt_bytes()?,
    };
    r.end()?;
    Ok(s)
}

pub(super) fn space_in(w: &WriteTransaction, space: &str) -> Result<SpaceKey, StoreError> {
    let t = w.open_table(BLOB_SPACES)?;
    let v = t.get(space)?.ok_or(StoreError::NoBlobSpace)?;
    dec_space(v.value())
}

/// The number of `space`'s key, if it has one.
pub(super) fn space_no(r: &redb::ReadTransaction, space: &str) -> Result<Option<u64>, StoreError> {
    let t = r.open_table(BLOB_SPACES)?;
    let v = t.get(space)?;
    Ok(v.map(|v| dec_space(v.value())).transpose()?.map(|k| k.no))
}

/// Add `delta` references to a blob; the row must exist.
pub(super) fn adjust_ref(
    w: &WriteTransaction,
    no: u64,
    id: &BlobId,
    delta: i64,
    now: u64,
) -> Result<(), StoreError> {
    let mut t = w.open_table(BLOBS)?;
    let mut row = dec_row(
        t.get((no, id.as_bytes().as_slice()))?
            .ok_or_else(|| StoreError::NoBlob(id.to_hex()))?
            .value(),
    )?;
    row.refs = if delta >= 0 {
        row.refs + delta as u64
    } else {
        row.refs
            .checked_sub(delta.unsigned_abs())
            .ok_or(StoreError::Corrupt("blob reference count below zero"))?
    };
    if row.refs == 0 {
        row.since_ms = now;
    }
    t.insert((no, id.as_bytes().as_slice()), enc_row(&row).as_slice())?;
    Ok(())
}

/// Erase a doc's tier-0 rows and blob references in `w` (deleting the doc), releasing the
/// reference each of its versions, and each blob its values name, held at `now`. A space whose
/// key was purged has no blob rows left to release, and a missing row has nothing to release
/// either: neither stops the delete.
pub(super) fn delete_rows(
    w: &WriteTransaction,
    id: DocId,
    space: &str,
    now: u64,
) -> Result<(), StoreError> {
    let mut blobs = Vec::new();
    for kv in w
        .open_table(BLOB_VERSIONS)?
        .range((id, 0)..=(id, u64::MAX))?
    {
        blobs.push(dec_version(kv?.1.value())?.blob);
    }
    // a chunked version holds its manifest, not a whole-file blob: its rows go with the doc's
    // chunk tables below
    let mut whole = Vec::with_capacity(blobs.len());
    for b in blobs {
        if !chunks::is_chunked(w, id, &b)? {
            whole.push(b);
        }
    }
    let blobs = whole;
    if !blobs.is_empty() {
        match space_in(w, space) {
            Ok(k) => {
                for b in &blobs {
                    match adjust_ref(w, k.no, b, -1, now) {
                        Ok(()) | Err(StoreError::NoBlob(_)) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            Err(StoreError::NoBlobSpace) => {}
            Err(e) => return Err(e),
        }
    }
    w.open_table(BLOB_VERSIONS)?
        .retain_in((id, 0)..=(id, u64::MAX), |_, _| false)?;
    w.open_table(BLOB_SYNC)?
        .retain_in((id, 0)..=(id, u8::MAX), |_, _| false)?;
    w.open_table(BLOB_APPROVALS)?
        .retain_in((id, 0)..=(id, u64::MAX), |_, _| false)?;
    let no = match space_in(w, space) {
        Ok(k) => Some(k.no),
        Err(StoreError::NoBlobSpace) => None,
        Err(e) => return Err(e),
    };
    chunks::erase_doc(w, id, no)?;
    super::live_carrier::delete_rows(w, id, now)?;
    super::blob_refs::delete_rows(w, id, now)
}

pub(super) fn last_vid(w: &WriteTransaction, id: DocId) -> Result<VersionId, StoreError> {
    let t = w.open_table(BLOB_VERSIONS)?;
    let last = t.range((id, 0)..=(id, u64::MAX))?.next_back().transpose()?;
    Ok(last.map_or(0, |(k, _)| k.value().1))
}

impl DocStore {
    /// The id before the first version a commit appends to blob doc `id` in `w`, whose last
    /// version is `last`: `last`, or past the doc's lost versions (`seq_floor.rs`, the blob
    /// space; the plant ignores them). Read only in a store that lost some.
    pub(super) fn blob_before_next_in(
        &self,
        w: &WriteTransaction,
        id: DocId,
        last: VersionId,
    ) -> Result<VersionId, StoreError> {
        if !self.commit_count.lost_known() || crate::beta_plant::planted("blob-floor-ignored") {
            return Ok(last);
        }
        let meta = w.open_table(META)?;
        let lost = super::seq_floor::issued_through(&meta, super::seq_floor::Space::Blob, id)?;
        Ok(last.max(lost))
    }

    /// Grouped commits: before a version at or past blob doc `id`'s blob floor is issued (the
    /// commit's last version `last`), the floor raised past it, and the commit waits for the
    /// disk (`seq_floor.rs`, as a text commit's `append_in`). Nothing at
    /// [`super::CommitDurability::Immediate`]. `barrier`: the commit is a barrier, durable by
    /// itself (a demotion's), so the floor rides it and nothing more is asked of it: the
    /// barrier alone makes the commit durable, and its row checks exactly that.
    pub(super) fn raise_blob_floor_in(
        &self,
        w: &WriteTransaction,
        id: DocId,
        last: VersionId,
        barrier: bool,
    ) -> Result<(), StoreError> {
        use super::seq_floor::{floor_in, set_floor_in, Space};
        if let super::CommitDurability::Grouped { max_changes, .. } = self.commit_durability() {
            if last >= floor_in(w, Space::Blob, id)? {
                set_floor_in(w, Space::Blob, id, last + u64::from(max_changes) + 1)?;
                if !barrier {
                    self.commit_count.raise_floor();
                }
            }
        }
        Ok(())
    }

    // ----- blob index (crate-private: the blob store keeps files and rows consistent) -----

    pub(crate) fn blob_space(&self, space: &str) -> Result<Option<SpaceKey>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(BLOB_SPACES)?;
        let v = t.get(space)?;
        v.map(|v| dec_space(v.value())).transpose()
    }

    /// The space's key, created with `fresh` if it has none.
    pub(crate) fn blob_space_or_create(
        &self,
        space: &str,
        fresh: [u8; 32],
    ) -> Result<SpaceKey, StoreError> {
        let w = self.begin_write()?;
        let k = {
            let mut t = w.open_table(BLOB_SPACES)?;
            let found = t.get(space)?.map(|v| dec_space(v.value())).transpose()?;
            match found {
                Some(k) => k,
                None => {
                    let mut m = w.open_table(META)?;
                    let no = m.get("next_blob_space")?.map(|v| v.value()).unwrap_or(1);
                    m.insert("next_blob_space", no + 1)?;
                    let k = SpaceKey { no, key: fresh };
                    t.insert(space, enc_space(&k).as_slice())?;
                    k
                }
            }
        };
        w.commit()?;
        Ok(k)
    }

    /// Every live space number (folders of other numbers belong to purged spaces).
    pub(crate) fn blob_space_nos(&self) -> Result<Vec<u64>, StoreError> {
        let r = self.begin_read()?;
        let mut out = Vec::new();
        for kv in r.open_table(BLOB_SPACES)?.iter()? {
            out.push(dec_space(kv?.1.value())?.no);
        }
        Ok(out)
    }

    pub(crate) fn blob_row(&self, no: u64, id: &BlobId) -> Result<Option<BlobRow>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(BLOBS)?;
        let v = t.get((no, id.as_bytes().as_slice()))?;
        v.map(|v| dec_row(v.value())).transpose()
    }

    /// Index a stored blob: a new row (no references) or, for one already there, a fresh
    /// grace period. Returns whether the row is new.
    pub(crate) fn blob_index(
        &self,
        no: u64,
        id: &BlobId,
        size: u64,
        now: u64,
    ) -> Result<bool, StoreError> {
        let w = self.begin_write()?;
        let new = {
            let mut t = w.open_table(BLOBS)?;
            let k = (no, id.as_bytes().as_slice());
            let old = t.get(k)?.map(|v| dec_row(v.value())).transpose()?;
            match old {
                Some(mut row) => {
                    if row.size != size {
                        return Err(StoreError::Corrupt("blob size differs from its index"));
                    }
                    if row.refs == 0 {
                        row.since_ms = now;
                        t.insert(k, enc_row(&row).as_slice())?;
                    }
                    false
                }
                None => {
                    let row = BlobRow {
                        size,
                        refs: 0,
                        since_ms: now,
                    };
                    t.insert(k, enc_row(&row).as_slice())?;
                    true
                }
            }
        };
        w.commit()?;
        Ok(new)
    }

    /// Add `delta` references to a blob of `space` (one durable transaction).
    pub(crate) fn blob_adjust_ref(
        &self,
        space: &str,
        id: &BlobId,
        delta: i64,
        now: u64,
    ) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        let k = space_in(&w, space)?;
        adjust_ref(&w, k.no, id, delta, now)?;
        w.commit()?;
        Ok(())
    }

    /// Unreferenced blobs whose grace has run out, as `(space number, id, size)`.
    pub(crate) fn blob_collectable(
        &self,
        now: u64,
        grace_ms: u64,
    ) -> Result<Vec<(u64, BlobId, u64)>, StoreError> {
        let r = self.begin_read()?;
        let mut out = Vec::new();
        for kv in r.open_table(BLOBS)?.iter()? {
            let (k, v) = kv?;
            let row = dec_row(v.value())?;
            if row.refs == 0 && now.saturating_sub(row.since_ms) >= grace_ms {
                let (no, id) = k.value();
                let id = BlobId::from_slice(id).ok_or(StoreError::Corrupt("blob id"))?;
                out.push((no, id, row.size));
            }
        }
        Ok(out)
    }

    /// Remove index rows that are still unreferenced (one transaction); returns those removed.
    /// A blob a doc names with no count yet takes that count here instead, and stays.
    pub(crate) fn blob_remove_unreferenced(
        &self,
        rows: &[(u64, BlobId, u64)],
    ) -> Result<Vec<(u64, BlobId, u64)>, StoreError> {
        self.blob_remove_unreferenced_but(rows, &|_, _| false)
    }

    /// [`DocStore::blob_remove_unreferenced`], leaving the blobs `keep` names (a put still
    /// waiting for its reference); every row still gets its named claims.
    pub(crate) fn blob_remove_unreferenced_but(
        &self,
        rows: &[(u64, BlobId, u64)],
        keep: &dyn Fn(u64, &BlobId) -> bool,
    ) -> Result<Vec<(u64, BlobId, u64)>, StoreError> {
        let w = self.begin_write()?;
        super::blob_refs::claim_named(&w, rows)?;
        let mut gone = Vec::new();
        {
            let mut t = w.open_table(BLOBS)?;
            for (no, id, size) in rows.iter().filter(|(no, id, _)| !keep(*no, id)) {
                let k = (*no, id.as_bytes().as_slice());
                let row = t.get(k)?.map(|v| dec_row(v.value())).transpose()?;
                if row.is_some_and(|r| r.refs == 0) {
                    t.remove(k)?;
                    gone.push((*no, *id, *size));
                }
            }
        }
        // the invariant: an index row exists only while its blob row does, or a manifest of
        // the same bytes (a chunked version's stands in for its blob row)
        if !gone.is_empty() {
            let manifests = chunks::manifest_files_in(&w)?;
            for (no, id, _) in &gone {
                if !manifests.contains(id.as_bytes().as_slice()) {
                    super::blob_struct::remove_rows(&w, *no, id)?;
                }
            }
        }
        w.commit()?;
        Ok(gone)
    }

    /// Whether `(no, id)` has an index row (for the orphan-file sweep).
    pub(crate) fn blob_indexed(&self, no: u64, id: &BlobId) -> Result<bool, StoreError> {
        Ok(self.blob_row(no, id)?.is_some())
    }

    /// Destroy a space's key and every index row of its blobs, in one transaction. Returns
    /// the key's number and the rows removed (`None`: the space had no key).
    pub(crate) fn blob_purge_space(&self, space: &str) -> Result<Option<PurgedSpace>, StoreError> {
        let w = self.begin_write()?;
        let out = {
            let mut spaces = w.open_table(BLOB_SPACES)?;
            let found = spaces
                .remove(space)?
                .map(|v| dec_space(v.value()))
                .transpose()?;
            match found {
                None => None,
                Some(k) => {
                    let mut t = w.open_table(BLOBS)?;
                    let mut rows = Vec::new();
                    for kv in t.range((k.no, [].as_slice())..)? {
                        let (key, v) = kv?;
                        let (no, id) = key.value();
                        if no != k.no {
                            break;
                        }
                        let id = BlobId::from_slice(id).ok_or(StoreError::Corrupt("blob id"))?;
                        rows.push((id, dec_row(v.value())?.size));
                    }
                    for (id, _) in &rows {
                        t.remove((k.no, id.as_bytes().as_slice()))?;
                    }
                    let struct_rows = super::blob_struct::remove_space_rows(&w, k.no)?;
                    // the space's chunked versions go with its key: their chunk keys, chunk
                    // ids and manifests are digests of the content
                    for doc in docs_in_space(&w, space)? {
                        chunks::erase_doc(&w, doc, None)?;
                    }
                    Some((k.no, rows, struct_rows))
                }
            }
        };
        w.commit()?;
        Ok(out)
    }

    /// (blobs, bytes, of which unreferenced bytes) over the whole index.
    pub(crate) fn blob_totals(&self) -> Result<(u64, u64, u64), StoreError> {
        let r = self.begin_read()?;
        let (mut n, mut bytes, mut unref) = (0, 0, 0);
        for kv in r.open_table(BLOBS)?.iter()? {
            let row = dec_row(kv?.1.value())?;
            n += 1;
            bytes += row.size;
            if row.refs == 0 {
                unref += row.size;
            }
        }
        Ok((n, bytes, unref))
    }

    // ----- blob docs -----

    /// [`DocStore::create_blob_doc_with`] with a whole-file first version (tests).
    #[cfg(test)]
    pub(crate) fn create_blob_doc(
        &self,
        meta: &DocMeta,
        first: &BlobVersion,
        sync: Option<&BlobSync>,
    ) -> Result<(DocId, VersionId), StoreError> {
        self.create_blob_doc_with(meta, first, sync, None)
    }

    /// Create a blob doc with its first version (taking a reference on its manifest when the
    /// version is chunked, else on its blob) and, for a doc with a file, its synced state, in
    /// one transaction. A chunked first version (`chunked`, the write's commit) is committed
    /// with it, under the doc id its write took ([`DocStore::reserve_doc_id`]).
    pub(crate) fn create_blob_doc_with(
        &self,
        meta: &DocMeta,
        first: &BlobVersion,
        sync: Option<&BlobSync>,
        chunked: Option<&ChunkCommit>,
    ) -> Result<(DocId, VersionId), StoreError> {
        chunk_hook_before(chunked.is_some());
        let w = self.begin_write()?;
        let id = {
            let mut paths = w.open_table(PATHS)?;
            let k = meta.key.index();
            if paths.get(k.as_str())?.is_some() {
                return Err(StoreError::KeyTaken(meta.key.clone()));
            }
            let id = match chunked {
                Some(c) => c.doc,
                None => {
                    let mut m = w.open_table(META)?;
                    let id = m.get("next_doc_id")?.map(|v| v.value()).unwrap_or(1);
                    m.insert("next_doc_id", id + 1)?;
                    id
                }
            };
            let mut docs = w.open_table(DOCS)?;
            if docs.get(id)?.is_some() {
                return Err(StoreError::Corrupt("a reserved doc id is taken"));
            }
            paths.insert(k.as_str(), id)?;
            docs.insert(id, super::enc_meta(meta).as_slice())?;
            id
        };
        let space = space_in(&w, &meta.key.space)?;
        if let Some(c) = chunked {
            chunks::apply(&w, space.no, c)?;
        }
        if !chunks::take_ref(&w, id, &first.blob)? {
            adjust_ref(&w, space.no, &first.blob, 1, first.at_ms)?;
        }
        put_version(&w, id, 1, first)?;
        // the version and the reference it takes
        chunk_work!(rows_written, 2, if chunked.is_some());
        if let Some(s) = sync {
            w.open_table(BLOB_SYNC)?
                .insert((id, SYNCED), enc_sync(s).as_slice())?;
            chunk_work!(rows_written, 1, if chunked.is_some());
        }
        w.commit()?;
        chunk_work!(commits, 1, if chunked.is_some());
        chunk_hook_after(chunked.is_some())?;
        Ok((id, 1))
    }

    /// A doc id for a doc about to be created ([`DocStore::create_blob_doc_with`]), taken now
    /// so a chunked first version can be written under it before the doc exists. Doc ids are
    /// never reused: an id taken and never used is skipped.
    pub(crate) fn reserve_doc_id(&self) -> Result<DocId, StoreError> {
        let w = self.begin_write()?;
        let id = {
            let mut m = w.open_table(META)?;
            let id = m.get("next_doc_id")?.map(|v| v.value()).unwrap_or(1);
            m.insert("next_doc_id", id + 1)?;
            id
        };
        w.commit()?;
        Ok(id)
    }

    /// [`DocStore::commit_blob_versions_with`] with no chunked write (tests).
    #[cfg(test)]
    pub(crate) fn commit_blob_versions(
        &self,
        id: DocId,
        space: &str,
        expect_last: VersionId,
        versions: &[BlobVersion],
        sync: Option<&BlobSync>,
    ) -> Result<Vec<VersionId>, StoreError> {
        self.commit_blob_versions_with(id, space, expect_last, versions, sync, &[])
    }

    /// Append versions to a blob doc (one written on someone's behalf gets a `Pending`
    /// [`Approval`]) and, when given, set its synced state (clearing a write-back in flight), in
    /// one transaction, with the chunked writes of some of them (`docs/SESSIONS.md`, "Chunked
    /// versions"): each one's manifest, chunk rows and segment row, failing closed
    /// ([`StoreError::ChunkGone`]). Each version takes its reference: on its manifest when the
    /// doc holds one for its bytes, on its whole-file blob otherwise. Fails with
    /// [`StoreError::LogMoved`] unless the doc's latest version is `expect_last`.
    pub(crate) fn commit_blob_versions_with(
        &self,
        id: DocId,
        space: &str,
        expect_last: VersionId,
        versions: &[BlobVersion],
        sync: Option<&BlobSync>,
        chunked: &[&ChunkCommit],
    ) -> Result<Vec<VersionId>, StoreError> {
        // test builds: an outside save refused, any other version taken
        #[cfg(test)]
        if super::INTERRUPT_COMMIT.with(std::cell::Cell::get)
            == Some(super::CommitInterrupt::Before)
            && versions.iter().any(|v| v.reason == BlobReason::External)
        {
            return Err(StoreError::Db(super::FULL.into()));
        }
        chunk_hook_before(!chunked.is_empty());
        let w = self.begin_write()?;
        let last = last_vid(&w, id)?;
        if last != expect_last {
            return Err(StoreError::LogMoved(id, expect_last, last));
        }
        // the versions take the ids after the last one, past the lost ones (`seq_floor.rs`)
        let mut last = self.blob_before_next_in(&w, id, last)?;
        let k = space_in(&w, space)?;
        for c in chunked {
            if c.doc != id {
                return Err(StoreError::Corrupt("a chunked write of another doc"));
            }
            chunks::apply(&w, k.no, c)?;
        }
        let mut vids = Vec::with_capacity(versions.len());
        for v in versions {
            if !chunks::take_ref(&w, id, &v.blob)? {
                adjust_ref(&w, k.no, &v.blob, 1, v.at_ms)?;
            }
            last += 1;
            put_version(&w, id, last, v)?;
            vids.push(last);
            // the version and the reference it takes
            chunk_work!(rows_written, 2, if !chunked.is_empty());
        }
        if !vids.is_empty() {
            self.raise_blob_floor_in(&w, id, last, false)?;
        }
        if let Some(s) = sync {
            let mut t = w.open_table(BLOB_SYNC)?;
            t.insert((id, SYNCED), enc_sync(s).as_slice())?;
            t.remove((id, PENDING))?;
            chunk_work!(rows_written, 1, if !chunked.is_empty());
        }
        w.commit()?;
        chunk_work!(commits, 1, if !chunked.is_empty());
        chunk_hook_after(!chunked.is_empty())?;
        Ok(vids)
    }

    /// A rechunk's commit (`crate::blob::BlobStore::rechunk`): doc `c.doc`'s version bytes
    /// `c.file`, held as a whole-file blob, stored chunked, in one transaction: the chunked
    /// write's rows (as a write's, the space's blob row of the same bytes notwithstanding), each
    /// version of the doc naming the bytes takes its reference on the manifest and drops the
    /// one it held on the whole-file blob (whose row stays, at no references when nothing else
    /// holds it, for the caller to remove at once). Returns how many versions moved: 0 when
    /// none names the bytes any more (or the doc holds them chunked already), and then nothing
    /// is committed. Fails closed as a write's commit does ([`StoreError::ChunkGone`]).
    pub(crate) fn blob_rechunk_commit(
        &self,
        space: &str,
        c: &ChunkCommit,
    ) -> Result<u64, StoreError> {
        chunk_hook_before(true);
        let w = self.begin_write()?;
        let id = c.doc;
        if chunks::is_chunked(&w, id, &c.file)? {
            return Ok(0);
        }
        let mut n: u64 = 0;
        for kv in w
            .open_table(BLOB_VERSIONS)?
            .range((id, 0)..=(id, u64::MAX))?
        {
            let v = dec_version(kv?.1.value())?;
            if !v.redacted && v.blob == c.file {
                n += 1;
            }
        }
        if n == 0 {
            return Ok(0);
        }
        let k = space_in(&w, space)?;
        chunks::apply_over_whole(&w, k.no, c)?;
        for _ in 0..n {
            if !chunks::take_ref(&w, id, &c.file)? {
                return Err(StoreError::Corrupt("a rechunk's manifest is missing"));
            }
        }
        let delta = i64::try_from(n).map_err(|_| StoreError::Corrupt("version count"))?;
        adjust_ref(&w, k.no, &c.file, -delta, c.now)?;
        w.commit()?;
        chunk_hook_after(true)?;
        Ok(n)
    }

    /// Every version of a blob doc, oldest first.
    pub fn blob_versions(&self, id: DocId) -> Result<Vec<(VersionId, BlobVersion)>, StoreError> {
        let r = self.begin_read()?;
        let tt = turns::open_read(&r, turns::BLOB_TURNS)?;
        let vt = turns::open_read(&r, super::verbs::BLOB_VERBS)?;
        let mut out = Vec::new();
        for kv in r
            .open_table(BLOB_VERSIONS)?
            .range((id, 0)..=(id, u64::MAX))?
        {
            let (k, v) = kv?;
            let vid = k.value().1;
            out.push((vid, with_turn(&tt, &vt, id, vid, dec_version(v.value())?)?));
        }
        Ok(out)
    }

    /// A blob doc's versions from `from` back, newest first: at most `max` (a blame's walk,
    /// which never looks further back than its bound).
    pub(crate) fn blob_versions_back(
        &self,
        id: DocId,
        from: VersionId,
        max: usize,
    ) -> Result<Vec<(VersionId, BlobVersion)>, StoreError> {
        let r = self.begin_read()?;
        let tt = turns::open_read(&r, turns::BLOB_TURNS)?;
        let vt = turns::open_read(&r, super::verbs::BLOB_VERBS)?;
        let mut out = Vec::new();
        for kv in r
            .open_table(BLOB_VERSIONS)?
            .range((id, 0)..=(id, from))?
            .rev()
            .take(max)
        {
            let (k, v) = kv?;
            let vid = k.value().1;
            out.push((vid, with_turn(&tt, &vt, id, vid, dec_version(v.value())?)?));
        }
        Ok(out)
    }

    pub fn blob_version(&self, id: DocId, vid: VersionId) -> Result<BlobVersion, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(BLOB_VERSIONS)?;
        let tt = turns::open_read(&r, turns::BLOB_TURNS)?;
        let vt = turns::open_read(&r, super::verbs::BLOB_VERBS)?;
        let v = t.get((id, vid))?.ok_or(StoreError::NoVersion(id, vid))?;
        with_turn(&tt, &vt, id, vid, dec_version(v.value())?)
    }

    /// The latest version of a blob doc: its current content.
    pub fn blob_current(&self, id: DocId) -> Result<(VersionId, BlobVersion), StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(BLOB_VERSIONS)?;
        let tt = turns::open_read(&r, turns::BLOB_TURNS)?;
        let vt = turns::open_read(&r, super::verbs::BLOB_VERBS)?;
        let last = t.range((id, 0)..=(id, u64::MAX))?.next_back().transpose()?;
        let (k, v) = last.ok_or(StoreError::NoDoc(id))?;
        let vid = k.value().1;
        Ok((vid, with_turn(&tt, &vt, id, vid, dec_version(v.value())?)?))
    }

    /// Name (or rename) a blob doc's version.
    pub fn name_blob_version(
        &self,
        id: DocId,
        vid: VersionId,
        name: &str,
    ) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(BLOB_VERSIONS)?;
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

    /// Delete a blob doc's version (retention), releasing its reference on the blob. The
    /// store's version rule applies: a named version is refused ([`StoreError::NamedVersion`]),
    /// and so is the latest (it is the current content). A chunked version's chunks a write
    /// waits on keep their rows: retention holds the blob store's lock across its
    /// transaction, so it reads the waiting marks as they are at its commit.
    pub fn delete_blob_version(
        &self,
        id: DocId,
        vid: VersionId,
        now: u64,
    ) -> Result<(), StoreError> {
        let link = self.blob_link();
        let _blob_lock = link
            .as_ref()
            .map(|l| l.lock.lock().unwrap_or_else(|p| p.into_inner()));
        let waiting = |c: &super::ChunkId| link.as_ref().is_some_and(|l| (l.waiting)(id, c));
        let w = self.begin_write()?;
        {
            let key = {
                let docs = w.open_table(DOCS)?;
                let m = docs.get(id)?.ok_or(StoreError::NoDoc(id))?;
                super::dec_meta(m.value())?.key
            };
            if last_vid(&w, id)? == vid {
                return Err(StoreError::CurrentVersion(id, vid));
            }
            let mut t = w.open_table(BLOB_VERSIONS)?;
            let v = dec_version(
                t.get((id, vid))?
                    .ok_or(StoreError::NoVersion(id, vid))?
                    .value(),
            )?;
            if v.name.is_some() {
                return Err(StoreError::NamedVersion(id, vid));
            }
            t.remove((id, vid))?;
            turns::remove_in(&w, turns::BLOB_TURNS, id, &[vid])?;
            turns::remove_in(&w, super::verbs::BLOB_VERBS, id, &[vid])?;
            // its verb log holds content: it goes with the version (`verb_logs.rs`)
            if !super::verb_logs::planted_kept_on_delete() {
                turns::remove_in(&w, super::verb_logs::BLOB_VERB_LOGS, id, &[vid])?;
            }
            #[cfg(any(test, feature = "differential"))]
            let keep_keys = crate::differential::index_mutant()
                == Some(crate::differential::IndexMutant::DeleteKeepsKeys);
            #[cfg(not(any(test, feature = "differential")))]
            let keep_keys = false;
            if !keep_keys {
                super::blob_struct::remove_keys(&w, id, vid)?;
            }
            let k = space_in(&w, &key.space)?;
            let dir = link.as_ref().map(|l| l.dir.as_path());
            let dropped = chunks::drop_ref(&w, id, k.no, &v.blob, dir, &waiting, &mut Vec::new())?;
            if dropped.is_none() {
                adjust_ref(&w, k.no, &v.blob, -1, now)?;
            }
        }
        w.commit()?;
        Ok(())
    }

    /// Purge versions `vids` of blob doc `id` (the current one is refused:
    /// [`StoreError::CurrentVersion`]; a text doc promoted from tier 0 has no current blob
    /// version, so any of its kept ones may go), in one transaction: each keeps its entry with
    /// `redacted` set and the zero id (its keyed id is a digest of the content: it goes too),
    /// and releases its reference on its blob at `now`. Returns the blobs released, with the
    /// references each still has, and the approval records of the purged versions (format
    /// 4). Already purged versions are skipped.
    ///
    /// An approval record is kept as it is: like the version's entry (who, for whom, when),
    /// it is metadata, and it holds no content and no blob id (its fields are the agent, the
    /// person, the state, the settler and the time; the codec has no other field), so there
    /// is nothing in it to redact. It is counted, so the purge's reach is visible.
    pub(crate) fn blob_purge_versions(
        &self,
        id: DocId,
        vids: &[VersionId],
        now: u64,
    ) -> Result<(Vec<PurgedBlob>, u64, u64), StoreError> {
        let out = self.blob_purge_versions_with(id, vids, now, None)?;
        Ok(out.expect("a purge with no compaction step commits"))
    }

    /// [`DocStore::blob_purge_versions`], with a chunked doc's compaction in the same
    /// transaction (`docs/SESSIONS.md`, "Chunked versions"): a chunked version drops its
    /// manifest's reference, and the chunks only it held lose their rows (erased: their ids are
    /// digests of the content); then `compact` runs in the transaction, with the ids erased,
    /// and says whether to commit (`Ok(None)`: it said no, and nothing is committed). A version
    /// whose bytes another version still names whole (its manifest kept) is released with that
    /// manifest's references, so a caller reports it shared. Without `compact` (no blob store
    /// open), a chunked version is refused before anything changes
    /// ([`StoreError::ChunkedPurge`]). With it, the transaction asks for the store file's
    /// rewrite at the next open (cleared by the caller's own rewrite), so a stop between this
    /// commit and the rewrite leaves no purged byte in a freed page past that open.
    #[allow(clippy::type_complexity)]
    pub(crate) fn blob_purge_versions_with(
        &self,
        id: DocId,
        vids: &[VersionId],
        now: u64,
        compact: Option<&mut dyn FnMut(&WriteTransaction, &[ChunkId]) -> Result<bool, StoreError>>,
    ) -> Result<Option<(Vec<PurgedBlob>, u64, u64)>, StoreError> {
        let link = self.blob_link();
        let blob_dir = link.as_ref().map(|l| l.dir.clone());
        let mut erased: Vec<ChunkId> = Vec::new();
        let w = self.begin_write()?;
        let out = {
            let meta = {
                let docs = w.open_table(DOCS)?;
                let m = docs.get(id)?.ok_or(StoreError::NoDoc(id))?;
                super::dec_meta(m.value())?
            };
            let key = meta.key;
            // a blob doc's latest version is its current content; a doc promoted to text
            // (v0.9.2) keeps only history here, none of it current
            let current = (meta.pack == BLOB_DOC_PACK)
                .then(|| last_vid(&w, id))
                .transpose()?;
            let space = space_in(&w, &key.space).ok();
            // with no blob store, chunked versions can't be erased from their segments:
            // refused before anything changes
            if compact.is_none() {
                for &vid in vids {
                    if Some(vid) == current {
                        continue; // refused below as the current version
                    }
                    let v = {
                        let t = w.open_table(BLOB_VERSIONS)?;
                        let g = t.get((id, vid))?.ok_or(StoreError::NoVersion(id, vid))?;
                        dec_version(g.value())?
                    };
                    if !v.redacted && chunks::is_chunked(&w, id, &v.blob)? {
                        return Err(StoreError::ChunkedPurge);
                    }
                }
            }
            let mut chunked: std::collections::HashSet<BlobId> = std::collections::HashSet::new();
            let mut released: Vec<(BlobId, u64)> = Vec::new();
            let mut approvals = 0;
            for &vid in vids {
                if Some(vid) == current {
                    return Err(StoreError::CurrentVersion(id, vid));
                }
                let mut v = {
                    let t = w.open_table(BLOB_VERSIONS)?;
                    let g = t.get((id, vid))?.ok_or(StoreError::NoVersion(id, vid))?;
                    dec_version(g.value())?
                };
                if v.redacted {
                    continue;
                }
                // the key overlay of a purged version goes with it; the row stays if the
                // blob is still held elsewhere (a shared blob keeps its row)
                super::blob_struct::remove_keys(&w, id, vid)?;
                // its verb log holds content (the calls' arguments): it goes with the content
                super::verb_logs::purge_in(&w, id, vid)?;
                if let Some(a) = w.open_table(BLOB_APPROVALS)?.get((id, vid))? {
                    // decoded: a damaged record stops the purge rather than riding along
                    dec_approval(a.value())?;
                    approvals += 1;
                }
                let blob = v.blob;
                v.blob = BlobId::from_slice(&[0; 32]).expect("32 bytes");
                v.redacted = true;
                w.open_table(BLOB_VERSIONS)?
                    .insert((id, vid), enc_version(&v).as_slice())?;
                if let Some(k) = &space {
                    // a chunked version drops its manifest's reference (under the doc's lock:
                    // no write of the doc waits on a chunk), else its whole-file blob's
                    let dir = blob_dir.as_deref();
                    if chunks::drop_ref(&w, id, k.no, &blob, dir, &|_| false, &mut erased)?
                        .is_some()
                    {
                        chunked.insert(blob);
                    } else {
                        match adjust_ref(&w, k.no, &blob, -1, now) {
                            Ok(()) | Err(StoreError::NoBlob(_)) => {}
                            Err(e) => return Err(e),
                        }
                    }
                }
                released.push((blob, v.size));
                #[cfg(any(test, feature = "differential"))]
                if crate::differential::index_mutant()
                    == Some(crate::differential::IndexMutant::SharedLosesRow)
                {
                    if let Some(k) = &space {
                        super::blob_struct::remove_rows(&w, k.no, &blob)?;
                    }
                }
            }
            let mut out = Vec::new();
            if let Some(k) = &space {
                let t = w.open_table(BLOBS)?;
                let mut seen = std::collections::HashSet::new();
                for (b, size) in released {
                    if !seen.insert(b) {
                        continue;
                    }
                    // a chunked version's: the versions still naming its manifest (shared
                    // only when another holds these very bytes)
                    let refs = if chunked.contains(&b) {
                        chunks::manifest_refs(&w, id, &b)?
                    } else {
                        t.get((k.no, b.as_bytes().as_slice()))?
                            .map(|v| dec_row(v.value()))
                            .transpose()?
                            .map_or(0, |r| r.refs)
                    };
                    out.push((k.no, b, size, refs));
                }
            }
            // the anchors' copies of these versions' node names and hints go too
            let anchors = super::annot::forget_versions(&w, id, vids)?;
            (out, approvals, anchors)
        };
        if let Some(compact) = compact {
            if !compact(&w, &erased)? {
                return Ok(None);
            }
            w.open_table(META)?.insert(super::REWRITE_PENDING, 1)?;
        }
        w.commit()?;
        Ok(Some(out))
    }

    /// The store file's rewrite a purge asked for at its commit is done (the purge rewrote the
    /// file itself): the mark goes.
    pub(crate) fn clear_rewrite_pending(&self) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        w.open_table(META)?.remove(super::REWRITE_PENDING)?;
        w.commit()?;
        Ok(())
    }

    // ----- approvals of on-behalf blob versions (format 4) -----

    /// The approval record of blob version `vid`, if an agent wrote it on someone's behalf.
    pub fn blob_approval(&self, id: DocId, vid: VersionId) -> Result<Option<Approval>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(BLOB_APPROVALS)?;
        let v = t.get((id, vid))?;
        v.map(|v| dec_approval(v.value())).transpose()
    }

    /// Every approval record of a blob doc, oldest version first.
    pub fn blob_approvals(&self, id: DocId) -> Result<Vec<(VersionId, Approval)>, StoreError> {
        let r = self.begin_read()?;
        let mut out = Vec::new();
        for kv in r
            .open_table(BLOB_APPROVALS)?
            .range((id, 0)..=(id, u64::MAX))?
        {
            let (k, v) = kv?;
            out.push((k.value().1, dec_approval(v.value())?));
        }
        Ok(out)
    }

    /// Replace an existing blob approval record ([`StoreError::NoApproval`] when there is
    /// none). The store doesn't check who may do it: sessions do
    /// ([`crate::session::BlobSession::set_approval`]).
    pub fn set_blob_approval(
        &self,
        id: DocId,
        vid: VersionId,
        a: &Approval,
    ) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(BLOB_APPROVALS)?;
            if t.get((id, vid))?.is_none() {
                return Err(StoreError::NoApproval(id, vid));
            }
            t.insert((id, vid), enc_approval(a).as_slice())?;
        }
        w.commit()?;
        Ok(())
    }

    // ----- blob-doc disk sync (crate-private: sessions keep these consistent) -----

    pub(crate) fn blob_sync_states(
        &self,
        id: DocId,
    ) -> Result<(Option<BlobSync>, Option<BlobSync>), StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(BLOB_SYNC)?;
        let get = |slot| -> Result<Option<BlobSync>, StoreError> {
            t.get((id, slot))?.map(|v| dec_sync(v.value())).transpose()
        };
        Ok((get(SYNCED)?, get(PENDING)?))
    }

    /// Set the synced state (clearing a write-back in flight).
    pub(crate) fn set_blob_synced(&self, id: DocId, s: &BlobSync) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut t = w.open_table(BLOB_SYNC)?;
            t.insert((id, SYNCED), enc_sync(s).as_slice())?;
            t.remove((id, PENDING))?;
        }
        w.commit()?;
        Ok(())
    }

    /// Record a write-back about to happen (before the rename), so a crash right after it
    /// is recognised on the next open as the kit's own write, not an outside edit.
    pub(crate) fn set_blob_pending(&self, id: DocId, s: &BlobSync) -> Result<(), StoreError> {
        // a barrier, as a text doc's write-back (grouped commits, `group.rs`)
        let w = self.begin_barrier("blob-write-back")?;
        w.open_table(BLOB_SYNC)?
            .insert((id, PENDING), enc_sync(s).as_slice())?;
        w.commit()?;
        Ok(())
    }

    pub(crate) fn clear_blob_pending(&self, id: DocId) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        w.open_table(BLOB_SYNC)?.remove((id, PENDING))?;
        w.commit()?;
        Ok(())
    }
}

/// The docs whose key is in `space`, in `w`.
fn docs_in_space(w: &WriteTransaction, space: &str) -> Result<Vec<DocId>, StoreError> {
    let prefix = format!("{space}\u{0}");
    let paths = w.open_table(PATHS)?;
    let docs = w.open_table(DOCS)?;
    let mut ids = Vec::new();
    for kv in paths.range(prefix.as_str()..)? {
        let (k, v) = kv?;
        if !k.value().starts_with(&prefix) {
            break;
        }
        // the index joins space and path with NUL: check the doc's own key
        if let Some(m) = docs.get(v.value())? {
            if super::dec_meta(m.value())?.key.space == space {
                ids.push(v.value());
            }
        }
    }
    Ok(ids)
}

/// The chunk test hook before a chunked write's transaction (test builds only).
fn chunk_hook_before(chunked: bool) {
    #[cfg(any(test, feature = "differential"))]
    if chunked {
        crate::differential::chunk_hook(crate::differential::ChunkStep::BeforeCommit);
    }
    #[cfg(not(any(test, feature = "differential")))]
    let _ = chunked;
}

/// The chunk test hook after a chunked write's transaction committed (test builds only): a
/// stop there reports the write as failed, as a process stop after the commit would leave it.
fn chunk_hook_after(chunked: bool) -> Result<(), StoreError> {
    #[cfg(any(test, feature = "differential"))]
    if chunked && crate::differential::chunk_hook(crate::differential::ChunkStep::Committed) {
        return Err(StoreError::Db(
            "stopped after the commit (test hook)".into(),
        ));
    }
    #[cfg(not(any(test, feature = "differential")))]
    let _ = chunked;
    Ok(())
}
