//! History records next to the log: a **change summary** per change (the `log`, kept for
//! the doc's life), its **clock span** (which engine clocks its inserted text has: blame's
//! index from a character to its change, kept for the doc's life), its **provenance rows**
//! (format 5: for each run of elements an undo, redo or revert put back, the root it
//! restores; undo spec U23, kept for the doc's life), a **revert record** per change (its
//! hunks with the deleted text, author, `on_behalf_of` and, record version 2, the roots of
//! the elements each hunk inserted and deleted; kept inside the revert window), the
//! **carried bounds** of pending
//! records older than the window's cut, and per-doc **stats** (record count and bytes,
//! pending on-behalf count and bytes). All are written in the transaction of the change
//! itself, so they never disagree with the log, and none of them depends on the log: a
//! compaction can drop log entries and revert still works.
//!
//! **Purge reach.** Content lives only in `REVERTS` rows (`RecordHunk::insert`
//! / `deleted`) and, since v0.9.7, `AUTHORED` rows (their inserts). A purge redacts those
//! (sets `redacted`, blanks the text; a revert then reports the region as `erased`; an
//! authored insert inside a blanked hunk is blanked too); `CHANGES` (which keeps every change's id, author, time
//! and hunk lengths), `CHANGE_CLOCKS` (client IDs, clocks and change ids), `PROVENANCE`
//! (element IDs only: a restored run's client and clocks and the root it restores),
//! `REVERT_INDEX`, `REVERT_CARRY` and `REVERT_STATS` hold positions, sizes and metadata
//! only, and a record's roots (version 2) are element IDs and lengths, never content. A
//! purge has nothing more to redact in them, and leaves them as they are.
//!
//! **Authored hunks (v0.9.7).** A change D1 widened (undo spec v1.10, the authored-ranges
//! amendment) also has an `AUTHORED` row: the hunks the participant wrote, per root, which
//! the hunk channel reported. The revert record keeps the widened hunks (element truth),
//! so this is the only place the authored ones survive a restart. A side table, not a new
//! record version: the record decoder stays as it is, and the store format stays 5. The
//! row is written in the change's own transaction, leaves the window with its record, and
//! holds inserted text, so a purge reaches it (`purge.rs`). No row means the authored
//! hunks are the record's: exact for every change D1 didn't widen, and for changes made
//! before v0.9.7.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use redb::{ReadableTable, TableDefinition};

use super::author_kinds::{self, AuthorKind};
use super::enc::{R, W};
use super::structured::{self, ElemCounts, ElemRoot};
use super::{
    dec_redactions, dec_version, DocId, DocStore, Seq, StoreError, Version, VersionId,
    VersionReason,
};
use super::{turns, verbs};
use crate::text::diff::Hunk;

/// A doc's blame and revert rows as data, for switching its engine.
pub(super) mod switch_rows;

pub(super) const CHANGES: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("changes");
pub(super) const REVERTS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("reverts");
/// `(doc, seq)` → `(at_ms, record bytes)`: the window's index without reading content.
pub(super) const REVERT_INDEX: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("revert_index");
pub(super) const REVERT_CARRY: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("revert_carry");
pub(super) const REVERT_STATS: TableDefinition<u64, &[u8]> = TableDefinition::new("revert_stats");
/// `(doc, client, first clock)` → `(end clock, seq)`: the engine clocks each change's inserted
/// text occupies ([`ClockSpan`]), so blame can map a live character to its change. Added in
/// v0.3.0 (store format 3, additive: changes made before have no row).
pub(super) const CHANGE_CLOCKS: TableDefinition<(u64, u64, u64), &[u8]> =
    TableDefinition::new("change_clocks");
/// `(doc, client, first clock)` → `(end clock, root client, root first clock)`: a run of
/// elements an undo, redo or revert put back (clocks `first..end` of `client`), each
/// restoring the root at the same offset from the root's first clock (undo spec U23). Only
/// restored elements have rows: every other element is its own root. Format 5; written in
/// the change's own transaction, deleted with the doc, copied by a rewrite, untouched by a
/// purge (element IDs only).
pub(super) const PROVENANCE: TableDefinition<(u64, u64, u64), &[u8]> =
    TableDefinition::new("provenance");
/// `(doc, seq)` → the hunks the change's author wrote, per root ([`enc_authored`]), for a
/// change D1 widened (v0.9.7; module docs). Only widened changes have a row. Written with
/// the change's revert record and dropped with it; holds inserted text, so a purge blanks
/// it where it blanks the record.
///
/// **Created lazily**, by the first widened change (no store format bump): a store no
/// widened change reached has no such table, so a kit ≤ v0.9.6 (whose rewrite refuses a
/// table it doesn't know) can still purge it. Every reader takes a missing table as empty;
/// every writer but [`put_changes`] leaves a missing table missing. Rows a kit ≤ v0.9.6
/// left behind (it neither drops nor redacts them) are swept at every open
/// ([`sweep_authored`]).
pub(super) const AUTHORED: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("authored");

/// Whether `w`'s store has table `name` (without creating it, as `open_table` would).
pub(super) fn has_table(w: &redb::WriteTransaction, name: &str) -> Result<bool, StoreError> {
    use redb::TableHandle;
    Ok(w.list_tables()?.any(|t| t.name() == name))
}

/// The [`AUTHORED`] table, open for writing.
pub(super) type AuthoredTable<'t> = redb::Table<'t, (u64, u64), &'static [u8]>;
/// The [`AUTHORED`] table, open for reading.
type AuthoredRead = redb::ReadOnlyTable<(u64, u64), &'static [u8]>;

/// [`AUTHORED`] in a write transaction, `None` when the store has none (never created).
pub(super) fn authored_table(
    w: &redb::WriteTransaction,
) -> Result<Option<AuthoredTable<'_>>, StoreError> {
    use redb::TableHandle;
    if !has_table(w, AUTHORED.name())? {
        return Ok(None);
    }
    Ok(Some(w.open_table(AUTHORED)?))
}

/// [`AUTHORED`] in a read transaction, `None` when the store has none.
fn authored_read(r: &redb::ReadTransaction) -> Result<Option<AuthoredRead>, StoreError> {
    match r.open_table(AUTHORED) {
        Ok(t) => Ok(Some(t)),
        Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The open-time sweep of [`AUTHORED`] (v0.9.7): a kit ≤ v0.9.6 drops a record (its window,
/// a doc delete) without its authored row, and redacts a record (a purge) without blanking
/// it. Every row whose record is gone is deleted; in every other row, an insert no
/// unredacted hunk of its record holds is blanked (the purge's own rule,
/// [`super::purge`]). Returns whether anything changed (the caller then rewrites the file,
/// so no freed page keeps the bytes).
pub(super) fn sweep_authored(w: &redb::WriteTransaction) -> Result<bool, StoreError> {
    let Some(mut at) = authored_table(w)? else {
        return Ok(false);
    };
    let rt = w.open_table(REVERTS)?;
    let rows: Vec<((u64, u64), Vec<u8>)> = at
        .iter()?
        .map(|kv| kv.map(|(k, v)| (k.value(), v.value().to_vec())))
        .collect::<Result<_, _>>()?;
    let mut changed = false;
    for (key, b) in rows {
        let Some(rec) = rt.get(key)?.map(|v| dec_record(v.value())).transpose()? else {
            at.remove(key)?;
            changed = true;
            continue;
        };
        let mut roots = dec_authored(&b)?;
        let mut blanked = false;
        for (root, hunks) in &mut roots {
            for h in hunks.iter_mut().filter(|h| !h.insert.is_empty()) {
                if !super::purge::kept_by(&rec, root, h.start as u64, h.end as u64) {
                    h.insert.clear();
                    blanked = true;
                }
            }
        }
        if blanked {
            at.insert(key, enc_authored(&roots).as_slice())?;
            changed = true;
        }
    }
    Ok(changed)
}

pub(super) fn create_tables(w: &redb::WriteTransaction) -> Result<(), StoreError> {
    w.open_table(CHANGES)?;
    w.open_table(REVERTS)?;
    w.open_table(REVERT_INDEX)?;
    w.open_table(REVERT_CARRY)?;
    w.open_table(REVERT_STATS)?;
    w.open_table(CHANGE_CLOCKS)?;
    w.open_table(PROVENANCE)?;
    // AUTHORED: created by the first widened change (lazily; its docs)
    Ok(())
}

/// What kind of change a log position is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ChangeKind {
    /// An edit call (`edit`, `edit_with`, `replace_text`, `write_base`, a tool verb).
    Edit,
    Undo,
    Redo,
    /// A restore of version [`ChangeInfo::of`].
    Restore,
    /// A revert of change [`ChangeInfo::of`].
    Revert,
    /// An outside edit of the file (`kit:external`).
    External,
    /// The doc's import (`kit:import`).
    Import,
}

impl ChangeKind {
    /// Its name, as the activity ring and the wire (`ChangeEvent.kind`) give it: `edit`,
    /// `undo`, `redo`, `restore`, `revert`, `external` or `import`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::Restore => "restore",
            Self::Revert => "revert",
            Self::External => "external",
            Self::Import => "import",
        }
    }

    pub(super) fn to_u8(self) -> u8 {
        match self {
            Self::Edit => 1,
            Self::Undo => 2,
            Self::Redo => 3,
            Self::Restore => 4,
            Self::Revert => 5,
            Self::External => 6,
            Self::Import => 7,
        }
    }
    pub(super) fn from_u8(v: u8) -> Result<Self, StoreError> {
        Ok(match v {
            1 => Self::Edit,
            2 => Self::Undo,
            3 => Self::Redo,
            4 => Self::Restore,
            5 => Self::Revert,
            6 => Self::External,
            7 => Self::Import,
            _ => return Err(StoreError::Corrupt("change kind")),
        })
    }
}

/// One change as `log` lists it. Metadata only.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChangeInfo {
    /// Its log position: the stable change id.
    pub seq: Seq,
    pub kind: ChangeKind,
    /// For a restore, the version restored; for a revert, the change reverted.
    pub of: Option<u64>,
    pub author: String,
    pub via: String,
    pub at_ms: u64,
    pub on_behalf_of: Option<String>,
    pub lines_added: u64,
    pub lines_removed: u64,
    /// Per structured root it changed, its element counts (empty for a text change).
    pub elems: Vec<ElemCounts>,
    /// The host-given turn of the call that made it ([`crate::turn`]): `None` for a person's,
    /// a shell's, an outside save, a change made before turns, and after an erasure of its
    /// author (or of the person it was made for).
    pub turn: Option<crate::turn::Turn>,
    /// The id of the pack verb that made it: the verb's name as
    /// the pack declares it ([`crate::tools::PackVerb::name`], e.g. `shape move`), set by the kit
    /// when a pack's verb runs through `run_tool`. `None` for a raw write (`edit_ops`,
    /// `replace_text`, `write --base`), a kit tool, an outside save, an undo, a redo, a revert, a
    /// restore, the import, a change made before verbs, and after an erasure of its author (or of
    /// the person it was made for), as [`ChangeInfo::turn`].
    pub verb: Option<String>,
    /// What kind of participant made it ([`AuthorKind`]): the author's kind as the host stamped
    /// it (an agent acting for a person is an agent), or the kit's own writer's (`import`,
    /// `external`). `None` where it isn't known: a change made before kinds were recorded, by a
    /// kit that doesn't record them, or while the session's switch for them is off (recording
    /// begins in a later release; this one reads and keeps what a store holds). Never guessed.
    /// Kept through an erasure (it names no one) and a demotion.
    pub author_kind: Option<AuthorKind>,
}

impl ChangeInfo {
    pub(crate) fn new(kind: ChangeKind, author: &str, via: &str, at_ms: u64) -> Self {
        Self {
            seq: 0,
            kind,
            of: None,
            author: author.to_owned(),
            via: via.to_owned(),
            at_ms,
            on_behalf_of: None,
            lines_added: 0,
            lines_removed: 0,
            elems: Vec::new(),
            turn: None,
            verb: None,
            author_kind: None,
        }
    }
}

/// A change's hunks on one root, as positions and lengths (what carrying needs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RootShape {
    pub root: String,
    /// `(start, end, inserted length)`, canonical, in the coordinates before the change.
    pub hunks: Vec<(u64, u64, u64)>,
}

/// Roots as runs `(bytes, units, root client, root first clock)`, units and clocks in the
/// engine's units ([`crate::engine::Units`]): the character `k` units into a run has root
/// `(client, clock + k)` (undo spec U23). Element IDs and lengths only. Stored as u32
/// (revert record versions 2 and 3, [`enc_runs`]): a units or clock value over `u32::MAX` is
/// refused at encode ([`StoreError::ClockOverflow`]), never truncated. Yrs clocks are u32,
/// so a Yrs doc never reaches it.
pub(crate) type RootRuns = Vec<(u32, u64, u64, u64)>;

/// The roots of the elements a hunk inserted and of those it deleted (revert record
/// version 2, store format 5).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct HunkRoots {
    pub inserted: RootRuns,
    pub deleted: RootRuns,
}

/// One canonical hunk of a change with the text it deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordHunk {
    pub start: u64,
    pub end: u64,
    pub insert: String,
    pub deleted: String,
    /// A purge blanked this hunk's text (revert reports it `erased`).
    pub redacted: bool,
    /// The roots of the elements it inserted and deleted; `None` in a record written before
    /// format 5 (version 1), or by a path that can't name its elements (an outside edit):
    /// such a record is reverted as before provenance (undo spec v1.7).
    pub roots: Option<HunkRoots>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordRoot {
    pub root: String,
    /// The root was empty right after the change (undo spec U10, m11).
    pub empty_after: bool,
    pub hunks: Vec<RecordHunk>,
}

/// Who made changes whose log entries are in the snapshot ([`DocStore::compacted`]).
#[derive(Debug)]
pub(crate) struct Compacted {
    /// What the compaction kept ([`super::lives`]): every change still in the live window then.
    runs: Vec<super::lives::Run>,
    /// For a log an older kit compacted: the writer of the text a change holds,
    by_text: HashMap<Seq, u64>,
    /// and an author's writer, when they ever had one (a change that only deleted holds no text).
    only: HashMap<String, Option<u64>>,
}

impl Compacted {
    /// The writer of `author`'s change `seq`; `None` when nothing says. Never a guess: another of
    /// the author's writers may be a sleeping tab's, which would take the change for its own.
    pub(crate) fn writer(&self, seq: Seq, author: &str) -> Option<u64> {
        let run = self.runs.iter().find(|(a, b, _)| (*a..=*b).contains(&seq));
        run.map(|r| r.2)
            .or_else(|| self.by_text.get(&seq).copied())
            .or_else(|| self.only.get(author).copied().flatten())
    }
}

/// One change of the live window ([`super::DocStore::window_rows`]).
#[derive(Debug, Clone)]
pub(crate) struct WindowRow {
    pub seq: Seq,
    pub info: Option<ChangeInfo>,
    pub record: Option<RevertRecord>,
    /// The hunks the change's author wrote, per root, when D1 widened it (v0.9.7, the
    /// `authored` row): what the hunk channel broadcast. `None`: the record's own hunks.
    pub authored: Option<RootHunks>,
    pub client: Option<crate::doc::ClientId>,
}

/// A native doc's generation after a commit (feature `native`); nothing without the engine.
#[cfg(feature = "native")]
pub(super) type NativeGenOf = super::NativeGen;
#[cfg(not(feature = "native"))]
pub(super) type NativeGenOf = std::convert::Infallible;

/// The key a native doc's generation row is sealed with (feature `native`); none without the
/// engine.
#[cfg(feature = "native")]
pub(super) type GensKeyOf = super::GensKey;
#[cfg(not(feature = "native"))]
pub(super) type GensKeyOf = std::convert::Infallible;

/// The persisted revert record of one change (undo spec U22).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RevertRecord {
    pub author: String,
    pub on_behalf_of: Option<String>,
    pub at_ms: u64,
    pub roots: Vec<RecordRoot>,
    /// The change's structured ops, by root (record version 3, format 6).
    pub elems: Vec<ElemRoot>,
}

impl RevertRecord {
    pub fn shape(&self) -> Vec<RootShape> {
        self.roots
            .iter()
            .map(|r| RootShape {
                root: r.root.clone(),
                hunks: r
                    .hunks
                    .iter()
                    .map(|h| (h.start, h.end, h.insert.len() as u64))
                    .collect(),
            })
            .collect()
    }
}

/// The engine clocks a change's inserted text occupies: client `client`, clocks
/// `start..end` (the engine's own units, [`crate::engine::Units`]; stored as u64). Engine
/// clocks per client only grow, so the spans of one client's changes never overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClockSpan {
    pub client: u64,
    pub start: u64,
    pub end: u64,
}

/// `(start, end, seq)`: change `seq` inserted the text at clocks `start..end` of one client.
pub(crate) type SpanOf = (u64, u64, Seq);

/// One provenance row: `client`'s elements at clocks `start..end` restore the roots from
/// `root` on (`root.1 + k` for the element at `start + k`).
/// Clocks in the engine's units; stored as u64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProvRow {
    pub client: u64,
    pub start: u64,
    pub end: u64,
    pub root: (u64, u64),
}

/// A change's hunks per root, in record order: what [`DocStore::change_hunks`] returns.
pub type RootHunks = Vec<(String, Vec<Hunk>)>;

/// A change as appended: its summary, its revert record, when it inserted anything, its
/// clock span, the provenance of the elements it restored (an undo, redo or revert), and
/// the hunks its author wrote when D1 widened them.
#[derive(Debug, Clone)]
pub(crate) struct NewChange {
    pub info: ChangeInfo,
    pub record: RevertRecord,
    pub span: Option<ClockSpan>,
    pub provenance: Vec<ProvRow>,
    /// The authored hunks per root (the hunk channel's), when D1 widened the change: then
    /// they differ from the record's (v0.9.7). `None` (or the record's own hunks) writes no
    /// row.
    pub authored: Option<RootHunks>,
    /// The rows this change marks ([`super::structured::ROW_MARKS`]).
    pub row_marks: Vec<crate::elem::Key>,
    /// This change remapped the columns (a text's non-exact column mapping): a doc-level mark.
    pub col_remap: bool,
    /// The participants' waiting notes this change leaves (`(pid, encoded)`, whole; empty
    /// bytes: none left), in its transaction ([`super::structured::OVERWRITE_NOTES`]).
    pub note_rows: Vec<(String, Vec<u8>)>,
    /// Which of this change's values name blobs, for the references it takes in its
    /// transaction ([`super::blob_refs`]).
    pub blob_refs: super::blob_refs::BlobRefScan,
}

/// The carried bounds of one record, as of log position `carried_to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Carry {
    pub carried_to: Seq,
    /// `(root, start, end, start tainted, end tainted)` per region, in record order: each
    /// edge's taint on its own (undo spec U22a), so a rebuilt index equals the live one.
    pub regions: Vec<(String, u64, u64, bool, bool)>,
}

/// A carried region's taint byte. Written by v0.8.1 and earlier: `0` (clean) or
/// [`TAINT_LEGACY`] (one flag for the region, read as both edges tainted: the conservative
/// reading those versions also made). Written since: [`TAINT_START`] | [`TAINT_END`], each
/// edge apart. Same carry record version (1) and store format: an older build reads any
/// non-zero byte as "tainted", its own conservative reading.
const TAINT_LEGACY: u8 = 1;
const TAINT_START: u8 = 2;
const TAINT_END: u8 = 4;

fn enc_taint(start: bool, end: bool) -> u8 {
    (if start { TAINT_START } else { 0 }) | (if end { TAINT_END } else { 0 })
}

fn dec_taint(b: u8) -> Result<(bool, bool), StoreError> {
    match b {
        0 => Ok((false, false)),
        TAINT_LEGACY => Ok((true, true)),
        b if b & !(TAINT_START | TAINT_END) == 0 => Ok((b & TAINT_START != 0, b & TAINT_END != 0)),
        _ => Err(StoreError::Corrupt("revert carry taint")),
    }
}

/// Per-doc revert record totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct RevertStats {
    pub count: u64,
    pub bytes: u64,
    pub pending_count: u64,
    pub pending_bytes: u64,
}

/// A span of a version a purge removed: `len` bytes of root `root` from
/// byte `start`, in the coordinates of the version's text before any purge. The version
/// keeps its entry; its text is stored, shown, diffed and restored without the span.
///
/// For a structured root a value is redacted whole: `root` is `{root}/{key}` (root
/// names never hold `/`), `start` 0 and `len` the value's byte length; the version keeps
/// the key, with an empty value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Redaction {
    pub root: String,
    pub start: u64,
    pub len: u64,
}

/// A version without its content (`log`, `versions`, retention).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VersionInfo {
    pub id: VersionId,
    /// The log position it reflects.
    pub seq: Seq,
    pub at_ms: u64,
    pub reason: VersionReason,
    pub name: Option<String>,
    pub authors: Vec<String>,
    /// Stored size (content included).
    pub bytes: u64,
    /// The spans a purge removed from its content (empty when none): `show`, `diff` and
    /// `restore` see the text without them, and it is no `write --base` (format 3).
    pub redacted: Vec<Redaction>,
}

/// Version retention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Retention {
    pub keep_all_ms: u64,
    pub hourly_until_ms: u64,
    pub max_count: usize,
    pub max_bytes: u64,
}

/// The revert window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RevertWindow {
    pub keep_ms: u64,
    pub keep_changes: u64,
    pub max_bytes: u64,
}

/// The additive tables a change summary's read joins: `change_turns`, `change_verbs` and
/// `change_author_kinds`, each `None` when the store has none.
struct Extras {
    turns: turns::ReadTurns,
    verbs: turns::ReadTurns,
    kinds: turns::ReadTurns,
}

impl Extras {
    fn open(r: &redb::ReadTransaction) -> Result<Self, StoreError> {
        Ok(Extras {
            turns: turns::open_read(r, turns::CHANGE_TURNS)?,
            verbs: turns::open_read(r, verbs::CHANGE_VERBS)?,
            kinds: turns::open_read(r, author_kinds::CHANGE_AUTHOR_KINDS)?,
        })
    }
}

/// `info` with its turn, its verb and its author kind from `x` (the additive tables, where the
/// store has them).
fn with_turn(x: &Extras, id: DocId, mut info: ChangeInfo) -> Result<ChangeInfo, StoreError> {
    info.turn = turns::get(&x.turns, id, info.seq)?;
    info.verb = verbs::get(&x.verbs, id, info.seq)?;
    info.author_kind = author_kinds::get(&x.kinds, id, info.seq)?;
    Ok(info)
}

// ----- encodings -----

/// Change record 1, or 2 (format 6) with element counts after the shape.
pub(super) fn enc_change(c: &ChangeInfo, shape: &[RootShape]) -> Vec<u8> {
    let mut w = W::default();
    w.u8(if c.elems.is_empty() { 1 } else { 2 })
        .u8(c.kind.to_u8())
        .u8(u8::from(c.of.is_some()))
        .u64(c.of.unwrap_or(0))
        .str(&c.author)
        .str(&c.via)
        .u64(c.at_ms)
        .opt_str(c.on_behalf_of.as_deref())
        .u64(c.lines_added)
        .u64(c.lines_removed)
        .u32(shape.len() as u32);
    for r in shape {
        w.str(&r.root).u32(r.hunks.len() as u32);
        for &(s, e, n) in &r.hunks {
            w.u64(s).u64(e).u64(n);
        }
    }
    if !c.elems.is_empty() {
        structured::enc_counts(&mut w, &c.elems);
    }
    w.0
}

pub(super) fn dec_change(
    seq: Seq,
    b: &[u8],
    with_shape: bool,
) -> Result<(ChangeInfo, Vec<RootShape>), StoreError> {
    let mut r = R::new(b, "change");
    let ver = r.u8()?;
    if ver != 1 && ver != 2 {
        return Err(StoreError::Corrupt("change record version"));
    }
    let kind = ChangeKind::from_u8(r.u8()?)?;
    let has_of = r.u8()?;
    let of = r.u64()?;
    let info = ChangeInfo {
        seq,
        kind,
        of: match has_of {
            0 => None,
            1 => Some(of),
            _ => return Err(StoreError::Corrupt("change record")),
        },
        author: r.str()?,
        via: r.str()?,
        at_ms: r.u64()?,
        on_behalf_of: r.opt_str()?,
        lines_added: r.u64()?,
        lines_removed: r.u64()?,
        elems: Vec::new(),
        turn: None,
        verb: None,
        author_kind: None,
    };
    let mut info = info;
    let mut shape = Vec::new();
    // the shape comes before the counts: read it to reach them
    if with_shape || ver >= 2 {
        let n = r.u32()? as usize;
        for _ in 0..n.min(b.len()) {
            let root = r.str()?;
            let k = r.u32()? as usize;
            if k > b.len() {
                return Err(StoreError::Corrupt("change shape"));
            }
            let mut hunks = Vec::with_capacity(k);
            for _ in 0..k {
                hunks.push((r.u64()?, r.u64()?, r.u64()?));
            }
            shape.push(RootShape { root, hunks });
        }
        if ver >= 2 {
            info.elems = structured::dec_counts(&mut r, b.len())?;
        }
        r.end()?;
    }
    Ok((info, shape))
}

/// Runs as stored: `(bytes u32, units u32, client u64, clock u32)`, little-endian, the
/// layout of records versions 2 and 3 (unchanged since format 5). The units and the clock
/// are u64 in memory (since v0.10.1) and narrowed here, checked: a value over `u32::MAX`
/// refuses the record ([`StoreError::ClockOverflow`]) instead of storing a wrong root.
fn enc_runs(w: &mut W, runs: &RootRuns) -> Result<(), StoreError> {
    let narrow = |v: u64| u32::try_from(v).map_err(|_| StoreError::ClockOverflow(v));
    w.u32(runs.len() as u32);
    for &(bytes, units, client, clock) in runs {
        let (units, clock) = (narrow(units)?, narrow(clock)?);
        w.u32(bytes).u32(units).u64(client).u32(clock);
    }
    Ok(())
}

fn dec_runs(r: &mut R<'_>, total: usize) -> Result<RootRuns, StoreError> {
    let n = r.u32()? as usize;
    if n > total {
        return Err(StoreError::Corrupt("revert record roots"));
    }
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push((r.u32()?, u64::from(r.u32()?), r.u64()?, u64::from(r.u32()?)));
    }
    Ok(out)
}

/// Revert record version 2 (store format 5): version 1 with, after each hunk, its roots
/// (`0`: unknown; `1`: the inserted elements' roots, then the deleted elements', as runs).
/// Version 3 (format 6, a change with structured ops): version 2, then the structured roots'
/// ops by key (`structured::enc_elem_roots`). A text change's record stays version 2.
/// Fails only on a root run over u32 ([`enc_runs`]).
pub(super) fn enc_record(rec: &RevertRecord) -> Result<Vec<u8>, StoreError> {
    let mut w = W::default();
    w.u8(if rec.elems.is_empty() { 2 } else { 3 })
        .str(&rec.author)
        .opt_str(rec.on_behalf_of.as_deref())
        .u64(rec.at_ms)
        .u32(rec.roots.len() as u32);
    for root in &rec.roots {
        w.str(&root.root)
            .u8(u8::from(root.empty_after))
            .u32(root.hunks.len() as u32);
        for h in &root.hunks {
            w.u64(h.start)
                .u64(h.end)
                .u8(u8::from(h.redacted))
                .str(&h.insert)
                .str(&h.deleted);
            match &h.roots {
                None => {
                    w.u8(0);
                }
                Some(x) => {
                    w.u8(1);
                    enc_runs(&mut w, &x.inserted)?;
                    enc_runs(&mut w, &x.deleted)?;
                }
            }
        }
    }
    if !rec.elems.is_empty() {
        structured::enc_elem_roots(&mut w, &rec.elems);
    }
    Ok(w.0)
}

/// Decodes revert records version 1 (no roots), 2 and 3.
pub(super) fn dec_record(b: &[u8]) -> Result<RevertRecord, StoreError> {
    let mut r = R::new(b, "revert record");
    let v = r.u8()?;
    if !(1..=3).contains(&v) {
        return Err(StoreError::Corrupt("revert record version"));
    }
    let (author, on_behalf_of, at_ms) = (r.str()?, r.opt_str()?, r.u64()?);
    let n = r.u32()? as usize;
    if n > b.len() {
        return Err(StoreError::Corrupt("revert record roots"));
    }
    let mut roots = Vec::with_capacity(n);
    for _ in 0..n {
        let root = r.str()?;
        let empty_after = r.u8()? != 0;
        let k = r.u32()? as usize;
        if k > b.len() {
            return Err(StoreError::Corrupt("revert record hunks"));
        }
        let mut hunks = Vec::with_capacity(k);
        for _ in 0..k {
            let (start, end, redacted, insert, deleted) =
                (r.u64()?, r.u64()?, r.u8()? != 0, r.str()?, r.str()?);
            let roots = if v < 2 {
                None
            } else {
                match r.u8()? {
                    0 => None,
                    1 => Some(HunkRoots {
                        inserted: dec_runs(&mut r, b.len())?,
                        deleted: dec_runs(&mut r, b.len())?,
                    }),
                    _ => return Err(StoreError::Corrupt("revert record roots")),
                }
            };
            hunks.push(RecordHunk {
                start,
                end,
                redacted,
                insert,
                deleted,
                roots,
            });
        }
        roots.push(RecordRoot {
            root,
            empty_after,
            hunks,
        });
    }
    let elems = if v >= 3 {
        structured::dec_elem_roots(&mut r, b.len())?
    } else {
        Vec::new()
    };
    r.end()?;
    Ok(RevertRecord {
        author,
        on_behalf_of,
        at_ms,
        roots,
        elems,
    })
}

/// The record's hunks per root, as [`Hunk`]s (a redacted hunk's insert is blank).
pub(super) fn record_hunks(rec: &RevertRecord) -> RootHunks {
    rec.roots
        .iter()
        .map(|r| {
            let hunks = r
                .hunks
                .iter()
                .map(|h| Hunk {
                    start: h.start as usize,
                    end: h.end as usize,
                    insert: h.insert.clone(),
                })
                .collect();
            (r.root.clone(), hunks)
        })
        .collect()
}

/// An authored-hunks row, version 1: per root its name, then its hunks `(start, end,
/// insert)`, in the coordinates before the change (canonical, as the channel sent them).
pub(super) fn enc_authored(roots: &[(String, Vec<Hunk>)]) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u32(roots.len() as u32);
    for (root, hunks) in roots {
        w.str(root).u32(hunks.len() as u32);
        for h in hunks {
            w.u64(h.start as u64).u64(h.end as u64).str(&h.insert);
        }
    }
    w.0
}

pub(super) fn dec_authored(b: &[u8]) -> Result<RootHunks, StoreError> {
    let mut r = R::new(b, "authored hunks");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("authored hunks version"));
    }
    let pos = |v: u64| usize::try_from(v).map_err(|_| StoreError::Corrupt("authored hunks"));
    let n = r.u32()? as usize;
    if n > b.len() {
        return Err(StoreError::Corrupt("authored hunks roots"));
    }
    let mut roots = Vec::with_capacity(n);
    for _ in 0..n {
        let root = r.str()?;
        let k = r.u32()? as usize;
        if k > b.len() {
            return Err(StoreError::Corrupt("authored hunks"));
        }
        let mut hunks = Vec::with_capacity(k);
        for _ in 0..k {
            hunks.push(Hunk {
                start: pos(r.u64()?)?,
                end: pos(r.u64()?)?,
                insert: r.str()?,
            });
        }
        roots.push((root, hunks));
    }
    r.end()?;
    Ok(roots)
}

/// A provenance row's value: `(end clock, root client, root first clock)`, three u64s,
/// little-endian (format 5; the clocks were u32 in memory before v0.10.1, the bytes the same).
pub(super) fn enc_prov(end: u64, root: (u64, u64)) -> [u8; 24] {
    let mut out = [0u8; 24];
    out[..8].copy_from_slice(&end.to_le_bytes());
    out[8..16].copy_from_slice(&root.0.to_le_bytes());
    out[16..].copy_from_slice(&root.1.to_le_bytes());
    out
}

pub(super) fn dec_prov(b: &[u8]) -> Result<(u64, (u64, u64)), StoreError> {
    if b.len() != 24 {
        return Err(StoreError::Corrupt("provenance row"));
    }
    let word = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().expect("8 bytes"));
    Ok((word(0), (word(8), word(16))))
}

pub(super) fn enc_pair(a: u64, b: u64) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a.to_le_bytes());
    out[8..].copy_from_slice(&b.to_le_bytes());
    out
}

pub(super) fn dec_pair(b: &[u8]) -> Result<(u64, u64), StoreError> {
    if b.len() != 16 {
        return Err(StoreError::Corrupt("revert index"));
    }
    let a = u64::from_le_bytes(b[..8].try_into().expect("8 bytes"));
    let c = u64::from_le_bytes(b[8..].try_into().expect("8 bytes"));
    Ok((a, c))
}

fn enc_carry(c: &Carry) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u64(c.carried_to).u32(c.regions.len() as u32);
    for (root, s, e, ts, te) in &c.regions {
        w.str(root).u64(*s).u64(*e).u8(enc_taint(*ts, *te));
    }
    w.0
}

fn dec_carry(b: &[u8]) -> Result<Carry, StoreError> {
    let mut r = R::new(b, "revert carry");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("revert carry version"));
    }
    let carried_to = r.u64()?;
    let n = r.u32()? as usize;
    if n > b.len() {
        return Err(StoreError::Corrupt("revert carry"));
    }
    let mut regions = Vec::with_capacity(n);
    for _ in 0..n {
        let (root, s, e) = (r.str()?, r.u64()?, r.u64()?);
        let (ts, te) = dec_taint(r.u8()?)?;
        regions.push((root, s, e, ts, te));
    }
    r.end()?;
    Ok(Carry {
        carried_to,
        regions,
    })
}

pub(super) fn enc_stats(s: &RevertStats) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1)
        .u64(s.count)
        .u64(s.bytes)
        .u64(s.pending_count)
        .u64(s.pending_bytes);
    w.0
}

pub(super) fn dec_stats(b: &[u8]) -> Result<RevertStats, StoreError> {
    let mut r = R::new(b, "revert stats");
    if r.u8()? != 1 {
        return Err(StoreError::Corrupt("revert stats version"));
    }
    let s = RevertStats {
        count: r.u64()?,
        bytes: r.u64()?,
        pending_count: r.u64()?,
        pending_bytes: r.u64()?,
    };
    r.end()?;
    Ok(s)
}

/// The header of a stored version (everything before its content).
pub(super) fn dec_version_head(id: VersionId, b: &[u8]) -> Result<VersionInfo, StoreError> {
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
    Ok(VersionInfo {
        id,
        seq,
        at_ms,
        reason,
        name,
        authors,
        bytes: b.len() as u64,
        redacted,
    })
}

pub(super) fn stats_in(
    t: &impl ReadableTable<u64, &'static [u8]>,
    id: DocId,
) -> Result<RevertStats, StoreError> {
    t.get(id)?
        .map(|v| dec_stats(v.value()))
        .transpose()
        .map(Option::unwrap_or_default)
}

/// Where a test stops [`DocStore::commit_changes`], as an interrupted process would: before the
/// commit the dropped transaction leaves nothing, after it nothing more is written.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitInterrupt {
    Before,
    After,
}

#[cfg(test)]
thread_local! {
    pub(crate) static INTERRUPT_COMMIT: std::cell::Cell<Option<CommitInterrupt>> =
        const { std::cell::Cell::new(None) };
}

/// The planted fault [`crate::differential::BlobRefMutant::RefAfterCommit`]: a change's blob
/// references are taken in a second transaction, after its own commit.
fn planted_ref_after_commit() -> bool {
    plant_on!(
        crate::differential::blob_ref_mutant()
            == Some(crate::differential::BlobRefMutant::RefAfterCommit)
    )
}

/// Write `changes` (positions `seqs`) and their revert records in `w`, updating the stats.
pub(super) fn put_changes(
    w: &redb::WriteTransaction,
    id: DocId,
    seqs: &[Seq],
    changes: &[NewChange],
) -> Result<(), StoreError> {
    if changes.is_empty() {
        return Ok(());
    }
    if changes.iter().any(|c| !c.record.elems.is_empty()) {
        structured::upgrade(w)?;
    }
    let mut ct = w.open_table(CHANGES)?;
    let mut rt = w.open_table(REVERTS)?;
    let mut it = w.open_table(REVERT_INDEX)?;
    let mut st = w.open_table(REVERT_STATS)?;
    let mut kt = w.open_table(CHANGE_CLOCKS)?;
    let mut pt = w.open_table(PROVENANCE)?;
    // opened (so created) only for a widened change's row
    let mut at = None;
    let mut stats = stats_in(&st, id)?;
    for (&seq, c) in seqs.iter().zip(changes) {
        // the structured ops' index first: it fills each op's earlier holder into the record
        let mut filled;
        let c = if c.record.elems.is_empty() {
            c
        } else {
            filled = c.clone();
            structured::put_elem_writes(w, id, seq, &mut filled.record.elems)?;
            &filled
        };
        structured::put_row_marks(w, id, seq, &c.row_marks, c.col_remap)?;
        structured::put_note_rows(w, id, &c.note_rows)?;
        if !planted_ref_after_commit() {
            super::blob_refs::take_for_change(w, id, c)?;
        }
        let shape = c.record.shape();
        ct.insert((id, seq), enc_change(&c.info, &shape).as_slice())?;
        super::turns::put_in(w, super::turns::CHANGE_TURNS, id, seq, c.info.turn.as_ref())?;
        verbs::put_in(w, id, seq, c.info.verb.as_deref())?;
        // the change's author kind, when the session gave one (its switch on)
        if !author_kinds::planted_kind_not_recorded() {
            author_kinds::put_in(
                w,
                author_kinds::CHANGE_AUTHOR_KINDS,
                id,
                seq,
                c.info.author_kind,
            )?;
        }
        if let Some(k) = c.span.filter(|k| k.end > k.start) {
            kt.insert((id, k.client, k.start), enc_pair(k.end, seq).as_slice())?;
        }
        for p in c.provenance.iter().filter(|p| p.end > p.start) {
            pt.insert((id, p.client, p.start), enc_prov(p.end, p.root).as_slice())?;
        }
        // only a widened change: absent means the record's hunks
        if let Some(a) = c
            .authored
            .as_ref()
            .filter(|a| **a != record_hunks(&c.record))
        {
            if at.is_none() {
                at = Some(w.open_table(AUTHORED)?);
            }
            if let Some(t) = at.as_mut() {
                t.insert((id, seq), enc_authored(a).as_slice())?;
            }
        }
        let rec = enc_record(&c.record)?;
        let n = rec.len() as u64;
        rt.insert((id, seq), rec.as_slice())?;
        it.insert((id, seq), enc_pair(c.info.at_ms, n).as_slice())?;
        stats.count += 1;
        stats.bytes += n;
        if c.info.on_behalf_of.is_some() {
            stats.pending_count += 1;
            stats.pending_bytes += n;
        }
    }
    st.insert(id, enc_stats(&stats).as_slice())?;
    Ok(())
}

/// An on-behalf change was settled (approved or declined): it no longer counts as pending.
pub(super) fn settle_pending(
    w: &redb::WriteTransaction,
    id: DocId,
    seq: Seq,
) -> Result<(), StoreError> {
    let Some((_, n)) = w
        .open_table(REVERT_INDEX)?
        .get((id, seq))?
        .map(|v| dec_pair(v.value()))
        .transpose()?
    else {
        return Ok(()); // no record (older than this format): never counted
    };
    let mut st = w.open_table(REVERT_STATS)?;
    let mut stats = stats_in(&st, id)?;
    stats.pending_count = stats.pending_count.saturating_sub(1);
    stats.pending_bytes = stats.pending_bytes.saturating_sub(n);
    st.insert(id, enc_stats(&stats).as_slice())?;
    Ok(())
}

/// Which unnamed versions retention removes: every version younger than
/// `keep_all_ms`; then the newest per hour up to `hourly_until_ms`; then the newest per day;
/// then, while over `max_count` or `max_bytes`, the oldest unnamed. Named versions are
/// never removed.
pub(crate) fn thin_plan(heads: &[VersionInfo], now: u64, r: &Retention) -> Vec<VersionId> {
    const HOUR: u64 = 60 * 60_000;
    const DAY: u64 = 24 * HOUR;
    let mut drop: HashSet<VersionId> = HashSet::new();
    let mut seen: HashSet<(u8, u64)> = HashSet::new();
    // newest first, so the newest in each bucket is the one kept
    for v in heads.iter().rev() {
        if v.name.is_some() {
            continue;
        }
        let age = now.saturating_sub(v.at_ms);
        let bucket = if age <= r.keep_all_ms {
            continue;
        } else if age <= r.hourly_until_ms {
            (0, v.at_ms / HOUR)
        } else {
            (1, v.at_ms / DAY)
        };
        if !seen.insert(bucket) {
            drop.insert(v.id);
        }
    }
    let mut count = heads.len() - drop.len();
    let mut bytes: u64 = heads
        .iter()
        .filter(|v| !drop.contains(&v.id))
        .map(|v| v.bytes)
        .sum();
    for v in heads {
        if count <= r.max_count && bytes <= r.max_bytes {
            break;
        }
        if v.name.is_some() || drop.contains(&v.id) {
            continue;
        }
        drop.insert(v.id);
        count -= 1;
        bytes -= v.bytes;
    }
    let mut out: Vec<VersionId> = drop.into_iter().collect();
    out.sort_unstable();
    out
}

/// Which revert records leave the window: records outside it (older than
/// `keep_ms` **and** not among the last `keep_changes` changes) that aren't pending, oldest
/// first; then, while over `max_bytes`, the oldest non-pending ones. `index` is
/// `(seq, at_ms, bytes)` oldest first; `head` the doc's last log position.
pub(crate) fn window_plan(
    index: &[(Seq, u64, u64)],
    pending: &HashSet<Seq>,
    head: Seq,
    now: u64,
    w: &RevertWindow,
) -> Vec<Seq> {
    let mut total: u64 = index.iter().map(|x| x.2).sum();
    let mut out = Vec::new();
    for &(seq, at, n) in index {
        if pending.contains(&seq) {
            continue;
        }
        let in_window =
            seq > head.saturating_sub(w.keep_changes) || at.saturating_add(w.keep_ms) >= now;
        if in_window && total <= w.max_bytes {
            break; // records are oldest first: everything after is in the window too
        }
        out.push(seq);
        total -= n;
    }
    out
}

impl DocStore {
    /// Append `entries` with their change summaries and revert records (`changes`, one per
    /// entry), and store `versions`, in **one** durable transaction. Returns the positions. An
    /// entry whose client ID has no owner row gets one here, so a change and its row land
    /// together; a row already there stays (a participant purge may have renamed it).
    /// Test-only: sessions commit through [`Self::commit_changes_with`].
    #[cfg(test)]
    pub(crate) fn commit_changes(
        &self,
        id: DocId,
        entries: &[super::LogEntry],
        changes: &[NewChange],
        versions: &[Version],
    ) -> Result<Vec<Seq>, StoreError> {
        self.commit_changes_with(id, entries, changes, versions, &[], None)
    }

    /// [`Self::commit_changes`], with person-writer rows written in the same transaction
    /// (person-writer reuse: a lease's row lands with its first change, and rows changed since
    /// with any later one).
    pub(crate) fn commit_changes_with(
        &self,
        id: DocId,
        entries: &[super::LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        writers: &[(crate::doc::ClientId, String, super::PersonWriterRow)],
        life: Option<&super::NewLife>,
    ) -> Result<Vec<Seq>, StoreError> {
        self.commit_in(id, entries, changes, versions, writers, life, None)
            .map(|(seqs, _)| seqs)
    }

    /// [`Self::commit_changes`] for a native doc: the engine records the changes returned
    /// (each change's record, an S record set between them), in the order given, appended to
    /// the doc's engine store in the same transaction as the changes' log rows, so an
    /// interrupted write leaves both or neither. Returns the log positions and the generation the store now
    /// holds.
    #[cfg(feature = "native")]
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_native_changes(
        &self,
        key: &super::GensKey,
        id: DocId,
        expected: &super::NativeGen,
        entries: &[super::LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        records: &[&[u8]],
    ) -> Result<(Vec<Seq>, super::NativeGen), StoreError> {
        self.commit_native_changes_with(
            key,
            id,
            expected,
            entries,
            changes,
            versions,
            &[],
            None,
            records,
        )
    }

    /// [`Self::commit_native_changes`] with person-writer rows in the same transaction, as
    /// [`Self::commit_changes_with`] writes them for a Yrs doc: a native doc's session commits
    /// through this (person-writer reuse: a lease's row lands with its first change).
    /// `expected` is the generation the committing instance last saw the store hold: a store
    /// whose generation row moved since refuses the commit inside its transaction, nothing
    /// written ([`StoreError::LogMoved`], `super::native::append_native_in`).
    #[cfg(feature = "native")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_native_changes_with(
        &self,
        key: &super::GensKey,
        id: DocId,
        expected: &super::NativeGen,
        entries: &[super::LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        writers: &[(crate::doc::ClientId, String, super::PersonWriterRow)],
        life: Option<&super::NewLife>,
        records: &[&[u8]],
    ) -> Result<(Vec<Seq>, super::NativeGen), StoreError> {
        let (seqs, gen) = self.commit_in(
            id,
            entries,
            changes,
            versions,
            writers,
            life,
            Some((key, expected, records)),
        )?;
        let gen = gen.ok_or(StoreError::Corrupt("a native commit with no engine store"))?;
        Ok((seqs, gen))
    }

    /// A commit's kit rows in `w`: the entries (their positions returned), each entry's client
    /// owner row when it has none, the person-writer rows, the changes and the versions.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn kit_rows_in(
        &self,
        w: &redb::WriteTransaction,
        id: DocId,
        entries: &[super::LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        writers: &[(crate::doc::ClientId, String, super::PersonWriterRow)],
        life: Option<&super::NewLife>,
    ) -> Result<Vec<Seq>, StoreError> {
        debug_assert_eq!(entries.len(), changes.len());
        let seqs = {
            prof!("store.append");
            self.append_in(w, id, entries)?
        };
        {
            let mut owners = w.open_table(super::CLIENTS)?;
            for e in entries {
                if owners.get((id, e.client))?.is_none() {
                    owners.insert((id, e.client), e.author.as_str())?;
                }
            }
        }
        super::put_person_writers_in(w, id, writers)?;
        if let Some(life) = life {
            super::lives::put_in(w, id, &seqs, life)?;
        }
        {
            prof!("store.put_changes");
            put_changes(w, id, &seqs, changes)?;
        }
        {
            prof!("store.put_versions");
            super::put_versions(w, id, versions)?;
        }
        Ok(seqs)
    }

    /// The one commit transaction: entries, owners, writers, changes, versions, and (a native
    /// doc's) engine records.
    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    fn commit_in(
        &self,
        id: DocId,
        entries: &[super::LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        writers: &[(crate::doc::ClientId, String, super::PersonWriterRow)],
        life: Option<&super::NewLife>,
        native: Option<(&GensKeyOf, &NativeGenOf, &[&[u8]])>,
    ) -> Result<(Vec<Seq>, Option<NativeGenOf>), StoreError> {
        debug_assert_eq!(entries.len(), changes.len());
        // profile scopes (test-only, perf_kit): nothing in a host's build
        let w = {
            prof!("store.begin_write");
            self.begin_write()?
        };
        let seqs = self.kit_rows_in(&w, id, entries, changes, versions, writers, life)?;
        #[cfg(feature = "native")]
        let gen = match native {
            Some((key, expected, records)) if !records.is_empty() => Some(
                super::native::append_native_in(&w, key, id, Some(expected), records)?,
            ),
            _ => None,
        };
        #[cfg(not(feature = "native"))]
        let gen = {
            debug_assert!(native.is_none(), "engine records without the native engine");
            None
        };
        #[cfg(test)]
        if INTERRUPT_COMMIT.with(std::cell::Cell::get) == Some(CommitInterrupt::Before) {
            return Err(StoreError::Corrupt("test: interrupted before the commit"));
        }
        {
            prof!("store.txn_commit");
            timed!(StoreTxnCommit);
            w.commit()?;
        }
        #[cfg(test)]
        if INTERRUPT_COMMIT.with(std::cell::Cell::get) == Some(CommitInterrupt::After) {
            return Err(StoreError::Corrupt("test: interrupted after the commit"));
        }
        if planted_ref_after_commit() {
            let w = self.begin_write()?;
            for c in changes {
                super::blob_refs::take_for_change(&w, id, c)?;
            }
            w.commit()?;
        }
        Ok((seqs, gen))
    }

    /// Test-only: damage change `seq`'s record, as a bad disk would.
    #[cfg(test)]
    pub(crate) fn damage_change(&self, id: DocId, seq: Seq) {
        let w = self.begin_write().unwrap();
        {
            let mut t = w.open_table(CHANGES).unwrap();
            t.insert((id, seq), [0xffu8].as_slice()).unwrap();
        }
        w.commit().unwrap();
    }

    /// Test-only: change `seq`'s revert record as a build before store format 5 wrote it,
    /// with no roots (a revert of it puts back fresh elements: undo spec v1.8, U22).
    #[cfg(test)]
    pub(crate) fn strip_revert_roots(&self, id: DocId, seq: Seq) {
        let w = self.begin_write().unwrap();
        {
            let mut t = w.open_table(REVERTS).unwrap();
            let mut rec = {
                let v = t.get((id, seq)).unwrap().expect("the change has a record");
                dec_record(v.value()).unwrap()
            };
            for r in &mut rec.roots {
                for h in &mut r.hunks {
                    h.roots = None;
                }
            }
            t.insert((id, seq), enc_record(&rec).unwrap().as_slice())
                .unwrap();
        }
        w.commit().unwrap();
    }

    /// The summary of change `seq`, if this store recorded one.
    pub fn change(&self, id: DocId, seq: Seq) -> Result<Option<ChangeInfo>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(CHANGES)?;
        let tt = Extras::open(&r)?;
        let v = t.get((id, seq))?;
        v.map(|v| with_turn(&tt, id, dec_change(seq, v.value(), false)?.0))
            .transpose()
    }

    /// Blame's lookups, in one read: for each `(client, from, to)`, the clock spans of
    /// `client`'s changes that meet clocks `from..to`, in clock order, as
    /// `(start, end, seq)`. Clocks no recorded change covers (changes made before v0.3.0)
    /// are simply not covered. A row with a clock over `max_clock` (the doc's engine's,
    /// [`crate::doc::Doc::max_clock`]) is damage: refused as [`StoreError::Corrupt`], as
    /// before v0.10.1 (when the read narrowed to u32), never handed on.
    pub(crate) fn clock_spans(
        &self,
        id: DocId,
        runs: &[(u64, u64, u64)],
        max_clock: u64,
    ) -> Result<Vec<Vec<SpanOf>>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(CHANGE_CLOCKS)?;
        let mut out = Vec::with_capacity(runs.len());
        for &(client, from, to) in runs {
            let mut spans = Vec::new();
            if to > from {
                // the span starting at or before `from` may reach into it
                let first = t.range((id, client, 0)..=(id, client, from))?.next_back();
                let later = t.range((id, client, from + 1)..(id, client, to))?;
                for kv in first.into_iter().chain(later) {
                    let (k, v) = kv?;
                    let (end, seq) = dec_pair(v.value())?;
                    let start = k.value().2;
                    if start > max_clock || end > max_clock {
                        return Err(StoreError::Corrupt("change clocks"));
                    }
                    if end > from {
                        spans.push((start, end, seq));
                    }
                }
            }
            out.push(spans);
        }
        Ok(out)
    }

    /// The provenance rows (format 5) meeting each `(client, from, to)` (clocks `from..to`),
    /// in clock order, in one read. Elements no row covers are their own roots. A row with a
    /// clock over `max_clock` is refused as [`StoreError::Corrupt`], as in
    /// [`Self::clock_spans`].
    pub(crate) fn provenance_rows(
        &self,
        id: DocId,
        runs: &[(u64, u64, u64)],
        max_clock: u64,
    ) -> Result<Vec<Vec<ProvRow>>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(PROVENANCE)?;
        let mut out = Vec::with_capacity(runs.len());
        for &(client, from, to) in runs {
            let mut rows = Vec::new();
            if to > from {
                let first = t.range((id, client, 0)..=(id, client, from))?.next_back();
                let later = t.range((id, client, from + 1)..(id, client, to))?;
                for kv in first.into_iter().chain(later) {
                    let (k, v) = kv?;
                    let (end, root) = dec_prov(v.value())?;
                    let start = k.value().2;
                    if start > max_clock || end > max_clock || root.1 > max_clock {
                        return Err(StoreError::Corrupt("provenance row"));
                    }
                    if end > from {
                        rows.push(ProvRow {
                            client,
                            start,
                            end,
                            root,
                        });
                    }
                }
            }
            out.push(rows);
        }
        Ok(out)
    }

    /// The summaries of changes `seqs` this store recorded, in one read.
    pub(crate) fn change_infos(
        &self,
        id: DocId,
        seqs: &BTreeSet<Seq>,
    ) -> Result<HashMap<Seq, ChangeInfo>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(CHANGES)?;
        let tt = Extras::open(&r)?;
        let mut out = HashMap::with_capacity(seqs.len());
        for &seq in seqs {
            if let Some(v) = t.get((id, seq))? {
                out.insert(
                    seq,
                    with_turn(&tt, id, dec_change(seq, v.value(), false)?.0)?,
                );
            }
        }
        Ok(out)
    }

    /// Which of changes `seqs` a purge reached: their revert record (while in the window)
    /// has a redacted hunk (blame marks their text `erased`).
    pub(crate) fn purged_changes(
        &self,
        id: DocId,
        seqs: &BTreeSet<Seq>,
    ) -> Result<HashSet<Seq>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(REVERTS)?;
        let mut out = HashSet::new();
        for &seq in seqs {
            if let Some(v) = t.get((id, seq))? {
                let rec = dec_record(v.value())?;
                if rec.roots.iter().flat_map(|x| &x.hunks).any(|h| h.redacted) {
                    out.insert(seq);
                }
            }
        }
        Ok(out)
    }

    /// Change summaries, newest first, while `f` returns true.
    pub fn scan_changes(
        &self,
        id: DocId,
        mut f: impl FnMut(ChangeInfo) -> bool,
    ) -> Result<(), StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(CHANGES)?;
        let tt = Extras::open(&r)?;
        for kv in t.range((id, 0)..=(id, u64::MAX))?.rev() {
            let (k, v) = kv?;
            let info = with_turn(&tt, id, dec_change(k.value().1, v.value(), false)?.0)?;
            if !f(info) {
                break;
            }
        }
        Ok(())
    }

    /// The shapes of every change after `after`, in order (carrying revert bounds).
    pub(crate) fn change_shapes(
        &self,
        id: DocId,
        after: Seq,
    ) -> Result<Vec<(Seq, Vec<RootShape>)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(CHANGES)?;
        let mut out = Vec::new();
        for kv in t.range((id, after.saturating_add(1))..=(id, u64::MAX))? {
            let (k, v) = kv?;
            let seq = k.value().1;
            out.push((seq, dec_change(seq, v.value(), true)?.1));
        }
        Ok(out)
    }

    /// The live window (`events_since`, `edit_at_base`), changes `from + 1..=to`, in one
    /// read: each one's summary, its revert record (`None`: out of the revert window), its
    /// authored hunks when D1 widened it (v0.9.7) and its log entry's client (`None`:
    /// compacted into the snapshot).
    pub(crate) fn window_rows(
        &self,
        id: DocId,
        from: Seq,
        to: Seq,
    ) -> Result<Vec<WindowRow>, StoreError> {
        let r = self.begin_read()?;
        let (ct, rt, ut) = (
            r.open_table(CHANGES)?,
            r.open_table(REVERTS)?,
            r.open_table(super::UPDATES)?,
        );
        let at = authored_read(&r)?;
        let tt = Extras::open(&r)?;
        let mut out = Vec::new();
        for seq in from.saturating_add(1)..=to {
            let info = ct
                .get((id, seq))?
                .map(|v| with_turn(&tt, id, dec_change(seq, v.value(), false)?.0))
                .transpose()?;
            let record = rt
                .get((id, seq))?
                .map(|v| dec_record(v.value()))
                .transpose()?;
            let authored = match (&at, &record) {
                (Some(t), Some(_)) => t
                    .get((id, seq))?
                    .map(|v| dec_authored(v.value()))
                    .transpose()?,
                _ => None,
            };
            let client = ut
                .get((id, seq))?
                .map(|v| super::dec_entry_full(v.value()).map(|x| x.0.client))
                .transpose()?;
            out.push(WindowRow {
                seq,
                info,
                record,
                authored,
                client,
            });
        }
        Ok(out)
    }

    /// Who made doc `id`'s changes after `after`, once their log entries are in its snapshot.
    pub(crate) fn compacted(&self, id: DocId, after: Seq) -> Result<Compacted, StoreError> {
        let runs = self.compacted_runs(id, after)?;
        let r = self.begin_read()?;
        let t = r.open_table(CHANGE_CLOCKS)?;
        let (mut by_text, mut only) = (HashMap::new(), HashMap::new());
        for kv in r
            .open_table(super::CLIENTS)?
            .range((id, 0)..=(id, u64::MAX))?
        {
            let (k, owner) = kv?;
            let c = k.value().1;
            only.entry(owner.value().to_owned())
                .and_modify(|o| *o = None)
                .or_insert(Some(c));
            // a writer's clocks only grow, and so do its changes
            for kv in t.range((id, c, 0)..=(id, c, u64::MAX))?.rev() {
                // one that doesn't decode says nothing (its change is nobody's, or its author's only)
                let (_, seq) = match dec_pair(kv?.1.value()) {
                    Ok(pair) => pair,
                    // the plant: no tab is told what it missed
                    Err(e) if crate::beta_plant::planted("unread-clock-refuses-the-catch-up") => {
                        return Err(e);
                    }
                    Err(_) => continue,
                };
                if seq <= after {
                    break;
                }
                by_text.insert(seq, c);
            }
        }
        Ok(Compacted {
            runs,
            by_text,
            only,
        })
    }

    /// The revert record of change `seq`, while it is in the window.
    pub(crate) fn revert_record(
        &self,
        id: DocId,
        seq: Seq,
    ) -> Result<Option<RevertRecord>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(REVERTS)?;
        let v = t.get((id, seq))?;
        v.map(|v| dec_record(v.value())).transpose()
    }

    /// The hunks change `seq`'s author wrote, per root, when D1 widened the change (v0.9.7):
    /// what the hunk channel reported. `None` when the change has no row: D1 didn't widen
    /// it (or it was made before v0.9.7), so the authored hunks are its record's, or its
    /// record left the window (the row goes with it). After a purge that reached the
    /// change, the inserts it blanked are empty.
    pub fn authored_hunks(&self, id: DocId, seq: Seq) -> Result<Option<RootHunks>, StoreError> {
        let r = self.begin_read()?;
        let Some(t) = authored_read(&r)? else {
            return Ok(None);
        };
        let v = t.get((id, seq))?;
        v.map(|v| dec_authored(v.value())).transpose()
    }

    /// Change `seq`'s hunks as its author wrote them, per root, while its revert record is
    /// in the window (v0.9.7): the authored row when D1 widened the change, else the
    /// record's own hunks (a pre-D1 change, or one D1 left as it was, wrote exactly those).
    /// `None` once the record left the window (a row an older build left behind when it
    /// dropped the record is not read). A purged hunk's insert is empty. One read.
    pub fn change_hunks(&self, id: DocId, seq: Seq) -> Result<Option<RootHunks>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(REVERTS)?;
        let Some(rec) = t.get((id, seq))? else {
            return Ok(None);
        };
        if let Some(t) = authored_read(&r)? {
            if let Some(v) = t.get((id, seq))? {
                return dec_authored(v.value()).map(Some);
            }
        }
        dec_record(rec.value()).map(|rec| Some(record_hunks(&rec)))
    }

    /// Every revert record of a doc, oldest first (purge reads the targeted ones' text).
    pub(crate) fn revert_records(&self, id: DocId) -> Result<Vec<(Seq, RevertRecord)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(REVERTS)?;
        let mut out = Vec::new();
        for kv in t.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            out.push((k.value().1, dec_record(v.value())?));
        }
        Ok(out)
    }

    /// The window's index: `(seq, at_ms, bytes)` per record, oldest first.
    pub(crate) fn revert_index(&self, id: DocId) -> Result<Vec<(Seq, u64, u64)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(REVERT_INDEX)?;
        let mut out = Vec::new();
        for kv in t.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            let (at, n) = dec_pair(v.value())?;
            out.push((k.value().1, at, n));
        }
        Ok(out)
    }

    /// The oldest record of the window's index that `skip` doesn't skip, as
    /// [`DocStore::revert_index`] gives it, or `None` when every record is skipped (or there is
    /// none). Reads only up to that record (v0.9.8: the history tick's check, O(1) plus the
    /// records skipped).
    pub(crate) fn first_revert(
        &self,
        id: DocId,
        mut skip: impl FnMut(Seq) -> Result<bool, StoreError>,
    ) -> Result<Option<(Seq, u64, u64)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(REVERT_INDEX)?;
        for kv in t.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            let seq = k.value().1;
            if skip(seq)? {
                continue;
            }
            let (at, n) = dec_pair(v.value())?;
            return Ok(Some((seq, at, n)));
        }
        Ok(None)
    }

    /// Carried bounds persisted for records older than the window's cut.
    pub(crate) fn revert_carries(&self, id: DocId) -> Result<BTreeMap<Seq, Carry>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(REVERT_CARRY)?;
        let mut out = BTreeMap::new();
        for kv in t.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            out.insert(k.value().1, dec_carry(v.value())?);
        }
        Ok(out)
    }

    pub(crate) fn revert_stats(&self, id: DocId) -> Result<RevertStats, StoreError> {
        let r = self.begin_read()?;
        stats_in(&r.open_table(REVERT_STATS)?, id)
    }

    /// Drop the records `drop` (outside the window) and persist `carries` (the bounds of the
    /// older records that stay, as of now), in one transaction. Returns the records and bytes
    /// dropped.
    pub(crate) fn prune_reverts(
        &self,
        id: DocId,
        drop: &[Seq],
        carries: &[(Seq, Carry)],
    ) -> Result<(u64, u64), StoreError> {
        let w = self.begin_write()?;
        let (mut n, mut bytes) = (0, 0);
        {
            let mut rt = w.open_table(REVERTS)?;
            let mut it = w.open_table(REVERT_INDEX)?;
            let mut ct = w.open_table(REVERT_CARRY)?;
            let mut at = authored_table(&w)?;
            for &seq in drop {
                if let Some(v) = it.remove((id, seq))? {
                    bytes += dec_pair(v.value())?.1;
                    n += 1;
                }
                rt.remove((id, seq))?;
                ct.remove((id, seq))?;
                // the authored hunks leave the window with their record (v0.9.7)
                if let Some(t) = at.as_mut() {
                    t.remove((id, seq))?;
                }
            }
            for (seq, c) in carries {
                ct.insert((id, *seq), enc_carry(c).as_slice())?;
            }
            let mut st = w.open_table(REVERT_STATS)?;
            let mut stats = stats_in(&st, id)?;
            stats.count = stats.count.saturating_sub(n);
            stats.bytes = stats.bytes.saturating_sub(bytes);
            st.insert(id, enc_stats(&stats).as_slice())?;
        }
        w.commit()?;
        Ok((n, bytes))
    }

    /// Every version's header and size, oldest first (no content is decoded).
    pub fn version_infos(&self, id: DocId) -> Result<Vec<VersionInfo>, StoreError> {
        let r = self.begin_read()?;
        let mut out = Vec::new();
        for kv in r
            .open_table(super::VERSIONS)?
            .range((id, 0)..=(id, u64::MAX))?
        {
            let (k, v) = kv?;
            out.push(dec_version_head(k.value().1, v.value())?);
        }
        Ok(out)
    }

    /// Apply version retention to a doc in one transaction; returns the ids
    /// removed. Named versions are never removed.
    pub(crate) fn thin_versions(
        &self,
        id: DocId,
        now: u64,
        r: &Retention,
    ) -> Result<Vec<VersionId>, StoreError> {
        let heads = self.version_infos(id)?;
        let plan = thin_plan(&heads, now, r);
        if plan.is_empty() {
            return Ok(plan);
        }
        let w = self.begin_write()?;
        let mut gone = Vec::with_capacity(plan.len());
        {
            let mut t = w.open_table(super::VERSIONS)?;
            for &vid in &plan {
                // re-checked inside the transaction: a version named since is kept
                let named = match t.get((id, vid))? {
                    Some(v) => dec_version(v.value())?.name.is_some(),
                    None => continue,
                };
                if !named {
                    t.remove((id, vid))?;
                    gone.push(vid);
                }
            }
        }
        // their carriers give their counts back
        super::live_carrier::drop_versions_in(&w, id, &gone, Some(now))?;
        w.commit()?;
        Ok(plan)
    }
}

/// Clock rows written raw, as a damaged store holds them (tests only).
#[cfg(test)]
impl DocStore {
    /// Write change-clocks rows `(client, start, end, seq)` and provenance rows `(client,
    /// start, end, root)` for doc `id` as they are, unchecked.
    pub(crate) fn plant_clock_rows_for_tests(
        &self,
        id: DocId,
        change_clocks: &[(u64, u64, u64, Seq)],
        provenance: &[(u64, u64, u64, (u64, u64))],
    ) -> Result<(), StoreError> {
        let w = self.begin_write()?;
        {
            let mut kt = w.open_table(CHANGE_CLOCKS)?;
            for &(client, start, end, seq) in change_clocks {
                kt.insert((id, client, start), enc_pair(end, seq).as_slice())?;
            }
            let mut pt = w.open_table(PROVENANCE)?;
            for &(client, start, end, root) in provenance {
                pt.insert((id, client, start), enc_prov(end, root).as_slice())?;
            }
        }
        w.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A carry written by v0.8.1 or earlier holds one taint byte per region, `0` or `1`;
    /// `1` reads as both edges tainted (their own conservative reading). New writes keep
    /// each edge apart, in the same record version; any other byte is corrupt.
    #[test]
    fn carry_taint_per_edge_reads_old_single_flags() {
        let old = |t: u8| {
            let mut w = W::default();
            w.u8(1).u64(7).u32(1).str("source").u64(3).u64(5).u8(t);
            w.0
        };
        let regions = |b: &[u8]| dec_carry(b).map(|c| c.regions);
        assert_eq!(
            regions(&old(0)).unwrap(),
            vec![("source".into(), 3, 5, false, false)]
        );
        assert_eq!(
            regions(&old(1)).unwrap(),
            vec![("source".into(), 3, 5, true, true)]
        );
        for (ts, te) in [(false, false), (true, false), (false, true), (true, true)] {
            let c = Carry {
                carried_to: 7,
                regions: vec![("source".into(), 3, 5, ts, te)],
            };
            assert_eq!(dec_carry(&enc_carry(&c)).unwrap(), c);
        }
        for bad in [3u8, 8, 0xff] {
            assert!(matches!(
                regions(&old(bad)),
                Err(StoreError::Corrupt("revert carry taint"))
            ));
        }
    }

    fn head(id: VersionId, at_ms: u64, named: bool) -> VersionInfo {
        VersionInfo {
            id,
            seq: id,
            at_ms,
            reason: VersionReason::Idle,
            name: named.then(|| format!("v{id}")),
            authors: vec![],
            bytes: 10,
            redacted: vec![],
        }
    }

    const H: u64 = 60 * 60_000;
    const D: u64 = 24 * H;

    fn retention() -> Retention {
        Retention {
            keep_all_ms: 30 * D,
            hourly_until_ms: 90 * D,
            max_count: 500,
            max_bytes: 64 << 20,
        }
    }

    #[test]
    fn thinning_keeps_recent_hourly_daily_and_named() {
        let now = 200 * D;
        let mut heads = Vec::new();
        let mut id = 0;
        // every 10 minutes over 200 days, with a named one every 50 days
        let mut at = 0;
        while at < now {
            id += 1;
            heads.push(head(id, at, at % (50 * D) == 0));
            at += 10 * 60_000;
        }
        let r = Retention {
            max_count: usize::MAX,
            ..retention()
        };
        let drop: HashSet<VersionId> = thin_plan(&heads, now, &r).into_iter().collect();
        let kept: Vec<&VersionInfo> = heads.iter().filter(|v| !drop.contains(&v.id)).collect();
        // named versions all stay
        assert!(heads
            .iter()
            .filter(|v| v.name.is_some())
            .all(|v| !drop.contains(&v.id)));
        // the last 30 days are all kept
        let recent = heads.iter().filter(|v| now - v.at_ms <= 30 * D).count();
        assert_eq!(
            kept.iter().filter(|v| now - v.at_ms <= 30 * D).count(),
            recent
        );
        // 30–90 days: one per hour; older: one per day (plus named)
        let mid = kept
            .iter()
            .filter(|v| (30 * D + 1..=90 * D).contains(&(now - v.at_ms)) && v.name.is_none())
            .count() as u64;
        assert!((60 * 24 - 1..=60 * 24 + 1).contains(&mid), "{mid}");
        let old = kept
            .iter()
            .filter(|v| now - v.at_ms > 90 * D && v.name.is_none())
            .count() as u64;
        assert!((109..=111).contains(&old), "{old}");
    }

    #[test]
    fn thinning_caps_count_oldest_unnamed_first() {
        let heads: Vec<VersionInfo> = (1..=10).map(|i| head(i, 1000 + i, i == 1)).collect();
        let r = Retention {
            max_count: 4,
            ..retention()
        };
        assert_eq!(thin_plan(&heads, 2000, &r), vec![2, 3, 4, 5, 6, 7]);
    }

    /// The records land with the change, carry the text purge must reach, and leave the
    /// window with their stats; pending ones are counted until settled.
    /// A revert record with root runs, as v0.10.1 builds it (u64 units and clocks in
    /// memory), for the stored-bytes tests below.
    fn record_with_runs(inserted: RootRuns, deleted: RootRuns) -> RevertRecord {
        RevertRecord {
            author: "ab".into(),
            on_behalf_of: None,
            at_ms: 1000,
            roots: vec![RecordRoot {
                root: "r".into(),
                empty_after: false,
                hunks: vec![RecordHunk {
                    start: 1,
                    end: 2,
                    insert: "é".into(),
                    deleted: "x".into(),
                    redacted: false,
                    roots: Some(HunkRoots { inserted, deleted }),
                }],
            }],
            elems: Vec::new(),
        }
    }

    /// A Yrs doc's clock bound ([`crate::doc::Doc::max_clock`]).
    const Y: u64 = u32::MAX as u64;

    fn unhex(h: &str) -> Vec<u8> {
        let h: String = h.split_whitespace().collect();
        (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
            .collect()
    }

    /// A change record doesn't hold its author kind (it goes to `change_author_kinds`,
    /// `author_kinds.rs`): a change with one encodes byte for byte as the change without it,
    /// in record version 1 (these bytes) and version 2 (with element counts), so the previous
    /// release reads every change this build writes. Decoded, the record has no kind: the
    /// store's reads join it from its table.
    #[test]
    fn change_records_keep_their_bytes_with_a_kind() {
        let mut info = ChangeInfo::new(ChangeKind::Edit, "a", "cli", 5);
        info.on_behalf_of = Some("p".into());
        let shape = vec![RootShape {
            root: "t".into(),
            hunks: vec![(1, 2, 3)],
        }];
        let want = unhex(
            "010100 0000000000000000 0100000061 03000000636c69 0500000000000000
             010100000070 0000000000000000 0000000000000000 01000000 0100000074 01000000
             0100000000000000 0200000000000000 0300000000000000",
        );
        let without = enc_change(&info, &shape);
        assert_eq!(without, want, "change record v1");
        for kind in [AuthorKind::Person, AuthorKind::Agent, AuthorKind::System] {
            let mut with = info.clone();
            with.author_kind = Some(kind);
            assert_eq!(
                enc_change(&with, &shape),
                want,
                "{kind:?}: v1 bytes unchanged"
            );
            let (back, sh) = dec_change(0, &want, true).unwrap();
            assert_eq!((back.author_kind, sh), (None, shape.clone()));
            // version 2: the same with element counts
            with.elems = vec![ElemCounts::default()];
            let mut v2 = info.clone();
            v2.elems = with.elems.clone();
            let b = enc_change(&with, &shape);
            assert_eq!(b[0], 2, "record version 2");
            assert_eq!(b, enc_change(&v2, &shape), "{kind:?}: v2 bytes unchanged");
        }
    }

    /// u64 units and clocks change no stored byte (v0.10.1): the records that hold engine
    /// clocks encode as v0.10.0's encoders wrote them (these bytes were checked against
    /// v0.10.0's own encoders), and decode back to the same values. A revert record's runs stay
    /// `(bytes u32, units u32, client u64, clock u32)`; a provenance row and a change-clocks
    /// value were three and two u64s already.
    #[test]
    fn stored_clock_encodings_are_v0_10_0s_byte_for_byte() {
        let rec = record_with_runs(
            vec![(2, 1, 7, 0xFFFF_FFFE)],
            vec![(4, 2, 0x0102_0304_0506_0708, 3)],
        );
        let want = unhex(
            "0202000000616200e80300000000000001000000010000007200010000000100
             00000000000002000000000000000002000000c3a90100000078010100000002
             000000010000000700000000000000feffffff01000000040000000200000008
             0706050403020103000000",
        );
        assert_eq!(
            enc_record(&rec).unwrap(),
            want,
            "revert record v2 with runs"
        );
        assert_eq!(dec_record(&want).unwrap(), rec);
        let prov = unhex("09000000000000000700000000000000ffffffff00000000");
        assert_eq!(
            enc_prov(9, (7, 0xFFFF_FFFF)).to_vec(),
            prov,
            "provenance row"
        );
        assert_eq!(dec_prov(&prov).unwrap(), (9, (7, 0xFFFF_FFFF)));
        let clocks = unhex("0c000000000000000500000000000000");
        assert_eq!(enc_pair(12, 5).to_vec(), clocks, "change clocks value");
    }

    /// A root run whose units or clock is over `u32::MAX` is refused at encode, never
    /// stored truncated (v0.10.1, u64 clocks with the stored layout kept): the record, and a whole
    /// commit holding it, fail with [`StoreError::ClockOverflow`], and nothing of the commit
    /// is written. The u64 tables (clock spans, provenance) take such clocks as they are.
    #[test]
    fn a_root_run_over_u32_is_refused_at_encode_and_nothing_is_written() {
        use crate::store::{DocKey, DocMeta, EntryBody, LogEntry};
        let over = u64::from(u32::MAX) + 1;
        let fits = record_with_runs(vec![(2, 1, 7, u64::from(u32::MAX))], Vec::new());
        assert!(enc_record(&fits).is_ok(), "u32::MAX itself fits");
        for (inserted, deleted) in [
            (vec![(2, 1, 7, over)], Vec::new()),
            (Vec::new(), vec![(2, 1, 7, over)]),
            (vec![(2, over, 7, 0)], Vec::new()),
        ] {
            let rec = record_with_runs(inserted, deleted);
            assert_eq!(enc_record(&rec), Err(StoreError::ClockOverflow(over)));
        }
        let dir = std::env::temp_dir().join(format!("k2mb-clock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = DocStore::open(dir.join("d.redb")).unwrap();
        let id = store
            .create(&DocMeta {
                key: DocKey {
                    space: "s".into(),
                    path: "p".into(),
                },
                pack: "t".into(),
                engine: "e".into(),
                engine_format: 1,
                codec: vec![],
                created_ms: 0,
                synced_hash: None,
                synced_seq: 0,
                declined: None,
            })
            .unwrap();
        let change = |record: RevertRecord, start: u64| {
            (
                LogEntry {
                    author: "a".into(),
                    client: 7,
                    at_ms: 5,
                    via: "cli".into(),
                    body: EntryBody::Yrs(vec![1]),
                    on_behalf_of: None,
                },
                NewChange {
                    info: ChangeInfo::new(ChangeKind::Edit, "a", "cli", 5),
                    record,
                    span: Some(ClockSpan {
                        client: 7,
                        start,
                        end: start + 2,
                    }),
                    provenance: vec![ProvRow {
                        client: 7,
                        start,
                        end: start + 2,
                        root: (9, over + 5),
                    }],
                    authored: None,
                    row_marks: Vec::new(),
                    col_remap: false,
                    note_rows: Vec::new(),
                    blob_refs: Default::default(),
                },
            )
        };
        let (e, c) = change(record_with_runs(vec![(2, 1, 7, over)], Vec::new()), 0);
        assert_eq!(
            store.commit_changes(id, &[e], &[c], &[]),
            Err(StoreError::ClockOverflow(over))
        );
        assert!(store.revert_records(id).unwrap().is_empty(), "no record");
        assert_eq!(
            store.clock_spans(id, &[(7, 0, 9)], Y).unwrap(),
            vec![vec![]]
        );
        assert!(store.provenance_rows(id, &[(7, 0, 9)], Y).unwrap()[0].is_empty());
        // a record that fits commits, with its span and provenance past u32: kept exactly for
        // an engine whose clocks reach them, refused as damage under a u32 engine's bound
        let (e, c) = change(record_with_runs(vec![(2, 1, 7, 3)], Vec::new()), over);
        assert_eq!(store.commit_changes(id, &[e], &[c], &[]).unwrap(), vec![1]);
        assert_eq!(
            store
                .clock_spans(id, &[(7, over, over + 1)], u64::MAX)
                .unwrap(),
            vec![vec![(over, over + 2, 1)]]
        );
        let rows = store
            .provenance_rows(id, &[(7, over, over + 1)], u64::MAX)
            .unwrap();
        assert_eq!(rows[0][0].root, (9, over + 5));
        assert_eq!(
            store.clock_spans(id, &[(7, over, over + 1)], Y),
            Err(StoreError::Corrupt("change clocks"))
        );
        assert_eq!(
            store.provenance_rows(id, &[(7, over, over + 1)], Y),
            Err(StoreError::Corrupt("provenance row"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn records_stats_prune_and_purge_reach() {
        use crate::store::{ApprovalState, DocKey, DocMeta, EntryBody, LogEntry};
        let dir = std::env::temp_dir().join(format!("k2mb-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = DocStore::open(dir.join("d.redb")).unwrap();
        let id = store
            .create(&DocMeta {
                key: DocKey {
                    space: "s".into(),
                    path: "p".into(),
                },
                pack: "t".into(),
                engine: "e".into(),
                engine_format: 1,
                codec: vec![],
                created_ms: 0,
                synced_hash: None,
                synced_seq: 0,
                declined: None,
            })
            .unwrap();
        let change = |obo: Option<&str>, secret: &str| {
            let entry = LogEntry {
                author: "a".into(),
                client: 7,
                at_ms: 5,
                via: "cli".into(),
                body: EntryBody::Yrs(vec![1]),
                on_behalf_of: obo.map(Into::into),
            };
            let mut info = ChangeInfo::new(ChangeKind::Edit, "a", "cli", 5);
            info.on_behalf_of = obo.map(Into::into);
            let record = RevertRecord {
                author: "a".into(),
                on_behalf_of: obo.map(Into::into),
                at_ms: 5,
                roots: vec![RecordRoot {
                    root: "source".into(),
                    empty_after: false,
                    hunks: vec![RecordHunk {
                        start: 0,
                        end: 3,
                        insert: secret.into(),
                        deleted: "old".into(),
                        redacted: false,
                        roots: None,
                    }],
                }],
                elems: Vec::new(),
            };
            let start = if obo.is_some() { 8 } else { 0 };
            let span = Some(ClockSpan {
                client: 7,
                start,
                end: start + 8,
            });
            (
                entry,
                NewChange {
                    info,
                    record,
                    span,
                    provenance: Vec::new(),
                    authored: None,
                    row_marks: Vec::new(),
                    col_remap: false,
                    note_rows: Vec::new(),
                    blob_refs: Default::default(),
                },
            )
        };
        let (e1, c1) = change(None, "SECRET-1");
        let (e2, c2) = change(Some("p"), "SECRET-2");
        let seqs = store.commit_changes(id, &[e1, e2], &[c1, c2], &[]).unwrap();
        assert_eq!(seqs, vec![1, 2]);
        // blame's index: clocks to changes, across span edges, other clients uncovered
        assert_eq!(
            store
                .clock_spans(
                    id,
                    &[(7, 0, 3), (7, 6, 10), (7, 16, 20), (8, 0, 9), (7, 5, 5)],
                    Y
                )
                .unwrap(),
            vec![
                vec![(0, 8, 1)],
                vec![(0, 8, 1), (8, 16, 2)],
                vec![],
                vec![],
                vec![],
            ]
        );
        let both: BTreeSet<Seq> = [1, 2, 9].into();
        let infos = store.change_infos(id, &both).unwrap();
        assert_eq!(infos.len(), 2);
        assert_eq!(infos[&2].on_behalf_of.as_deref(), Some("p"));
        assert!(store.purged_changes(id, &both).unwrap().is_empty());
        let st = store.revert_stats(id).unwrap();
        assert_eq!((st.count, st.pending_count), (2, 1));
        assert!(st.pending_bytes > 0 && st.bytes > st.pending_bytes);
        // the purge hook sees every record's text
        let all = store.revert_records(id).unwrap();
        assert!(all
            .iter()
            .any(|(_, r)| r.roots[0].hunks[0].insert == "SECRET-2"));
        assert_eq!(
            store
                .change(id, 2)
                .unwrap()
                .unwrap()
                .on_behalf_of
                .as_deref(),
            Some("p")
        );
        assert_eq!(
            store.change_shapes(id, 1).unwrap()[0].1[0].hunks,
            vec![(0, 3, 8)]
        );
        // settling the approval stops counting it as pending
        let a = store.approval(id, 2).unwrap().unwrap();
        store
            .set_approval(id, 2, &a.settled(ApprovalState::Approved, "p", 9))
            .unwrap();
        assert_eq!(store.revert_stats(id).unwrap().pending_count, 0);
        // pruning drops the record (not its summary) and persists carries
        let carry = Carry {
            carried_to: 2,
            regions: vec![
                ("source".into(), 0, 8, false, false),
                ("source".into(), 9, 9, true, false),
                ("source".into(), 10, 12, false, true),
            ],
        };
        assert_eq!(
            store
                .prune_reverts(id, &[1], &[(2, carry.clone())])
                .unwrap()
                .0,
            1
        );
        assert!(store.revert_record(id, 1).unwrap().is_none());
        assert!(store.change(id, 1).unwrap().is_some());
        assert_eq!(store.revert_carries(id).unwrap().get(&2), Some(&carry));
        assert_eq!(store.revert_stats(id).unwrap().count, 1);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_keeps_pending_recent_and_last_changes() {
        let index: Vec<(Seq, u64, u64)> = (1..=20).map(|s| (s, s * 1000, 100)).collect();
        let pending: HashSet<Seq> = [2, 5].into_iter().collect();
        let w = RevertWindow {
            keep_ms: 5_000,
            keep_changes: 10,
            max_bytes: 1 << 20,
        };
        // head 20, now 20_000: the last 10 changes (11..=20) reach further than 5 s
        assert_eq!(
            window_plan(&index, &pending, 20, 20_000, &w),
            vec![1, 3, 4, 6, 7, 8, 9, 10]
        );
        // a byte cap drops the oldest non-pending even inside the window
        let w2 = RevertWindow {
            max_bytes: 1_000,
            ..w
        };
        let d = window_plan(&index, &pending, 20, 20_000, &w2);
        assert_eq!(d.len(), 20 - 2 - 8);
        assert!(!d.contains(&2) && !d.contains(&5));
    }
}
