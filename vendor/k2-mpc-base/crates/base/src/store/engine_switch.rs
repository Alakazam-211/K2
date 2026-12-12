//! Switching a stored doc's engine (the standard engine and the native engine, a Beta): what
//! each per-doc table holds for the switch, the switch's own table, and the store's half of the
//! switch, confirm and revert (`docs/SESSIONS.md`, "Switching a doc's engine").
//!
//! Every table in [`super::DOC_TABLES`] is listed in [`SWITCH_TABLES`] with what a switch does
//! with a doc's rows in it, so a table added later is classified or a row fails
//! (`engine_switch_tests.rs`, `every_doc_table_is_classified_for_the_switch`):
//!
//! - [`SwitchRows::Kept`]: engine-neutral; the switch leaves every row as it is (it may add
//!   rows beside them, which its marker lists).
//! - [`SwitchRows::Rebuilt`]: the row holds engine state or the engine's element IDs; the
//!   switch parks the doc's rows byte for byte and writes the target engine's.
//! - [`SwitchRows::NeverOnText`]: only a doc the switch refuses holds rows here (a tier-0 doc,
//!   a structured doc, a pack with a carrier). A doc the switch takes holds none.
//! - [`SwitchRows::Own`]: the switch's own table, [`ENGINE_SWITCH`].
//!
//! **The switch's table**, `engine_switch`: `(doc, n)` → bytes. `n = 0` is the doc's marker
//! ([`Marker`]: a pending switch), `n ≥ 1` its parked rows ([`SwitchRow`]: the old engine's
//! rows, each as it was, byte for byte). Created lazily by a switch and deleted with its last
//! row, so a store with no pending switch has no such table: a previous release, which doesn't
//! know it, refuses to rewrite (and so purge) a store holding it, before anything changes
//! (`MPC-E502`), and opens, reads and edits it as before. It is additive (no format bump): in
//! [`super::DOC_TABLES`] (a delete erases it, a rewrite copies it) and in
//! [`super::ADDITIVE_TABLES`] (an older kit's delete leaves its rows; every open here sweeps
//! them).
//!
//! **One transaction each**, every one a barrier (durable before it returns, under grouped
//! commits too): [`DocStore::switch_commit`] (cut a version at the head, park the doc's rows of
//! every rebuilt table, write the plan's rows from the plan's own buffer, the new stamp, the
//! native bit, the marker with `verified: false`), [`DocStore::switch_mark_verified`],
//! [`DocStore::switch_restore_raw`] (the parked rows back, byte for byte),
//! [`DocStore::switch_revert`] (the same, then the carry plan's rows over them) and
//! [`DocStore::switch_confirm`] (drop the parked rows and the marker). The session layer builds
//! the plans and checks the doc; the store writes exactly what it is given, and reads it back
//! through ordinary committed reads ([`DocStore::switch_read_back`]).
//!
//! The store doesn't check who asks (the host checks the owner) and doesn't require the two
//! stamps to differ (a switch to the engine a doc is on is the session's no-op).
//!
//! This is the session layer's API: outside test builds only the erasures call it until the
//! session layer's switch, confirm and revert do.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::BTreeMap;

use redb::{ReadableTable, TableDefinition, TableHandle};

use super::enc::{R, W};
use super::{
    dec_entry_full, dec_meta, dec_snapshot_ref, enc_entry, enc_meta, enc_snapshot, enc_sync,
    history, DocId, DocKey, DocMeta, DocRows, DocStore, EntryEngine, LogEntry, Seq, StoreError,
    SyncState, Version, VersionId, VersionReason, Wtx, CLIENTS, DOCS, DOC_TABLES, SNAPSHOTS,
    UPDATES,
};
use crate::doc::ClientId;

/// What a switch does with a doc's rows in one per-doc table ([`SWITCH_TABLES`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SwitchRows {
    Kept,
    Rebuilt,
    NeverOnText,
    /// The switch's own table ([`ENGINE_SWITCH`]).
    Own,
}

/// Every per-doc table ([`super::DOC_TABLES`]), by name, with what a switch does with it.
pub(super) const SWITCH_TABLES: &[(&str, SwitchRows)] = {
    use SwitchRows::{Kept, NeverOnText, Own, Rebuilt};
    &[
        // the doc's meta: its stamp changes (the old row is parked)
        ("docs", Rebuilt),
        // engine state: a snapshot and the log are one engine's
        ("snapshots", Rebuilt),
        ("updates", Rebuilt),
        ("doc_keys", Kept),
        // the switch adds a fresh client per source client beside the rows it keeps
        ("clients", Kept),
        ("client_kinds", Kept),
        // the switch adds its version at the head beside the rows it keeps
        ("versions", Kept),
        ("approvals", Kept),
        // the synced state is the engine's (texts on the native engine)
        ("sync", Rebuilt),
        ("changes", Kept),
        // revert records: their text is kept, their roots are the engine's element IDs
        ("reverts", Rebuilt),
        ("revert_index", Rebuilt),
        ("revert_carry", Rebuilt),
        ("revert_stats", Rebuilt),
        ("authored", Kept),
        // the engine's clocks and element IDs: blame's index, rebuilt for the live text
        ("change_clocks", Rebuilt),
        ("provenance", Rebuilt),
        // structured docs only (the native engine takes text roots only)
        ("elem_writes", NeverOnText),
        ("row_marks", NeverOnText),
        ("overwrite_notes", NeverOnText),
        // tier 0's versions, its structure index and its comments
        ("blob_versions", NeverOnText),
        ("blob_sync", NeverOnText),
        ("blob_approvals", NeverOnText),
        ("doc_blob_refs", NeverOnText),
        ("blob_struct_keys", NeverOnText),
        ("blob_mint_floor", NeverOnText),
        ("annot_threads", NeverOnText),
        ("annot_comments", NeverOnText),
        ("annot_log", NeverOnText),
        ("annot_thread_log", NeverOnText),
        ("annot_changed", NeverOnText),
        // a keyed doc's conflict copies
        ("live_copies", NeverOnText),
        ("change_turns", Kept),
        ("blob_turns", NeverOnText),
        ("change_verbs", Kept),
        ("blob_verbs", NeverOnText),
        ("blob_verb_logs", NeverOnText),
        // a pack's carrier
        ("live_carriers", NeverOnText),
        ("version_carriers", NeverOnText),
        ("carrier_pairings", NeverOnText),
        // a demoted doc's live log (tier 0)
        ("demoted_changes", NeverOnText),
        // a change's author kind, by its seq as `changes` is (a kind code, engine-neutral), and
        // the same for a demoted doc's live log
        ("change_author_kinds", Kept),
        ("demoted_author_kinds", NeverOnText),
        // the native engine's records
        ("native_records", Rebuilt),
        ("native_gens", Rebuilt),
        // tier 0's chunked versions
        ("doc_chunk_keys", NeverOnText),
        ("doc_chunks", NeverOnText),
        ("doc_manifests", NeverOnText),
        ("doc_segments", NeverOnText),
        ("doc_removals", NeverOnText),
        // the switch's own: a pending switch's marker and the old engine's rows
        ("engine_switch", Own),
    ]
};

/// The switch's table: `(doc, 0)` → the doc's [`Marker`], `(doc, n ≥ 1)` → one parked
/// [`SwitchRow`].
pub(super) const ENGINE_SWITCH: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("engine_switch");

/// The name of the version a switch cuts at the head ([`VersionReason::Named`]): it stays on
/// a revert and after a confirm, as any version users have seen.
pub(crate) const SWITCH_VERSION_NAME: &str = "Before the engine switch";

/// The record version of the marker and of a parked row ([`ENGINE_SWITCH`]). A row of another
/// version is refused as damage before any field of it is used.
const SWITCH_ROW_V1: u8 = 1;

/// The first `n` of [`ENGINE_SWITCH`]'s rows a revert waiting for its check keeps (the doc's
/// rows it replaced, each a [`SwitchRow`]): the old copy's are `1..KEPT_BY_REVERT`.
const KEPT_BY_REVERT: u64 = 1 << 62;

/// A check of a doc's engine switch that found a difference
/// ([`crate::session::SessionError::EngineSwitchMismatch`], `MPC-E192`): its name is the
/// refusal's `details.check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SwitchCheck {
    /// A root's text.
    Text,
    /// The rendered file's bytes.
    File,
    /// Blame, line by line.
    Blame,
    /// The doc's versions.
    Versions,
    /// The doc's log of changes.
    Log,
    /// The doc's approvals.
    Approvals,
    /// The next log position (the head, plus one).
    Position,
    /// The rows read back after the commit: not what was written.
    Commit,
}

impl SwitchCheck {
    /// Its name, as `details.check` gives it.
    pub fn as_str(self) -> &'static str {
        match self {
            SwitchCheck::Text => "text",
            SwitchCheck::File => "file",
            SwitchCheck::Blame => "blame",
            SwitchCheck::Versions => "versions",
            SwitchCheck::Log => "log",
            SwitchCheck::Approvals => "approvals",
            SwitchCheck::Position => "position",
            SwitchCheck::Commit => "commit",
        }
    }
}

/// The disk sync's synced state's row key (`sync`, slot 0): a switch rebuilds it at the head.
pub(crate) const SYNCED_SLOT: RowKey = RowKey::Slot(super::SYNCED);
/// The disk sync's write in flight (`sync`, slot 1): none at a switch, whose flush ends it.
pub(crate) const PENDING_SLOT: RowKey = RowKey::Slot(super::PENDING);

/// A row's key in a rebuilt table, the doc's id left out (every rebuilt table is keyed doc
/// first: by the doc alone, `(doc, n)`, `(doc, slot)` or `(doc, a, b)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum RowKey {
    /// `doc` → row.
    One,
    /// `(doc, n)` → row.
    Pair(u64),
    /// `(doc, slot)` → row.
    Slot(u8),
    /// `(doc, a, b)` → row (a client and a clock; a generation and an index).
    Clock(u64, u64),
}

/// One row of a rebuilt table of one doc: its table (by name), its key (the doc's id left out)
/// and its bytes, exactly as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SwitchRow {
    pub table: &'static str,
    pub key: RowKey,
    pub value: Vec<u8>,
}

/// An engine stamp: `DocMeta.engine` and `DocMeta.engine_format`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub engine: String,
    pub format: u32,
}

impl Stamp {
    fn of(m: &DocMeta) -> Self {
        Stamp {
            engine: m.engine.clone(),
            format: m.engine_format,
        }
    }

    fn native(&self) -> bool {
        crate::engine::native_stamp(&self.engine)
    }
}

/// A pending switch of one doc ([`ENGINE_SWITCH`]'s row `(doc, 0)`), written by
/// [`DocStore::switch_commit`] and dropped by its confirm, restore or revert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Marker {
    /// The stamp the doc had (its parked rows' engine).
    pub from: Stamp,
    /// The stamp the switch wrote.
    pub to: Stamp,
    /// When, by the host's clock, and by whom (the acting pid).
    pub at_ms: u64,
    pub by: String,
    /// The doc's head at the switch: the log position of the version it cut.
    pub head: Seq,
    /// The switch changed the store's native bit (set it, to the native engine; cleared it, to
    /// the standard engine, as the store's last engine store went).
    pub bit_changed: bool,
    /// The version the switch cut at the head (it stays on a revert).
    pub version: VersionId,
    /// The client rows the switch added (`clients`): a restore removes them.
    pub clients: Vec<ClientId>,
    /// How many rows it parked, and their value bytes.
    pub parked_rows: u64,
    pub parked_bytes: u64,
    /// The session layer's checks after the commit passed ([`DocStore::switch_mark_verified`]).
    /// An open that finds it unset restores the old copy before it serves the doc.
    pub verified: bool,
    /// The target clients the switch's build used, by source client, as the session layer
    /// encodes them (opaque here): a revert's carry replays the switch with them.
    pub map: Vec<u8>,
    /// A revert waiting for its check ([`DocStore::switch_revert_kept`]): the client rows it
    /// added. The doc's rows are then the revert's, the rows it replaced are kept beside the
    /// old copy, and [`DocStore::switch_revert_settle`] or [`DocStore::switch_revert_undo`]
    /// ends it. `None` otherwise.
    pub reverting: Option<Vec<ClientId>>,
}

/// The rows a switch (or a revert's carry) writes for a doc's rebuilt tables, built once, in
/// memory, by the session layer: the rows are written from this buffer as they are, never
/// encoded again, and read back against it ([`DocStore::switch_read_back`]).
///
/// After the write, the doc's rows in the rebuilt tables are exactly the plan's: the plan
/// holds every one of them (its meta, `docs`, among them), none left from before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SwitchPlan {
    rows: BTreeMap<(&'static str, RowKey), Vec<u8>>,
    /// The client rows to add (`clients`): fresh clients for re-minted runs.
    clients: BTreeMap<ClientId, String>,
    /// A switch's version at the head (a carry cuts none).
    version: Option<Version>,
    by: String,
    at_ms: u64,
    /// The client map its marker keeps ([`Marker::map`]).
    map: Vec<u8>,
    /// The store's native id salt, made for the doc's keys when the store had none: written
    /// in the switch's own transaction ([`DocStore::switch_commit`]), so a switch refused
    /// before its commit leaves none.
    // read only by the native build (a store's salt is the native engine's)
    #[allow(dead_code)]
    salt: Option<[u8; 16]>,
}

impl SwitchPlan {
    /// A switch's plan, by `by` (the acting pid) at `at_ms`: the version cut at the head
    /// (`head`, with the doc's content there and the authors since the last version), named
    /// [`SWITCH_VERSION_NAME`].
    pub(crate) fn switch(
        by: impl Into<String>,
        at_ms: u64,
        head: Seq,
        authors: Vec<String>,
        content: Vec<(String, crate::doc::Neutral)>,
    ) -> Self {
        SwitchPlan {
            version: Some(Version {
                seq: head,
                at_ms,
                reason: VersionReason::Named,
                name: Some(SWITCH_VERSION_NAME.to_owned()),
                authors,
                content,
                codec: None,
            }),
            by: by.into(),
            at_ms,
            ..Default::default()
        }
    }

    /// A revert's carry ([`DocStore::switch_revert`]): no version is cut.
    pub(crate) fn carry(by: impl Into<String>, at_ms: u64) -> Self {
        SwitchPlan {
            by: by.into(),
            at_ms,
            ..Default::default()
        }
    }

    /// A revert's carry seeded with `parked` (the old copy, [`DocStore::parked_rows`]), each
    /// row byte for byte: the session layer then changes, adds and removes the rows the edits
    /// since the switch touched.
    pub(crate) fn carry_from(
        by: impl Into<String>,
        at_ms: u64,
        parked: &[SwitchRow],
    ) -> Result<Self, StoreError> {
        let mut p = Self::carry(by, at_ms);
        for r in parked {
            p.put_row(r.table, r.key, r.value.clone())?;
        }
        Ok(p)
    }

    /// Put one row (replacing any at its key). Refused as damage when `table` isn't a rebuilt
    /// table, or `key` isn't of its shape.
    pub(crate) fn put_row(
        &mut self,
        table: &str,
        key: RowKey,
        value: Vec<u8>,
    ) -> Result<(), StoreError> {
        let (name, rows) = rebuilt(table).ok_or(StoreError::Corrupt(NOT_REBUILT))?;
        if !shape_fits(rows, key) {
            return Err(StoreError::Corrupt(BAD_KEY));
        }
        self.rows.insert((name, key), value);
        Ok(())
    }

    /// Remove the row at `key` of `table`; whether it was there.
    pub(crate) fn remove_row(&mut self, table: &str, key: RowKey) -> bool {
        match rebuilt(table) {
            Some((name, _)) => self.rows.remove(&(name, key)).is_some(),
            None => false,
        }
    }

    /// The doc's meta (`docs`): its stamp is the engine the rows are of.
    pub(crate) fn put_meta(&mut self, m: &DocMeta) {
        self.rows.insert(("docs", RowKey::One), enc_meta(m));
    }

    /// The standard engine's snapshot at `seq` (`snapshots`).
    pub(crate) fn put_snapshot(&mut self, seq: Seq, state: &[u8]) {
        self.rows
            .insert(("snapshots", RowKey::One), enc_snapshot(seq, state));
    }

    /// The log entry at `seq` (`updates`).
    pub(crate) fn put_entry(&mut self, seq: Seq, e: &LogEntry) {
        self.rows
            .insert(("updates", RowKey::Pair(seq)), enc_entry(e));
    }

    /// The disk sync's synced state (`sync`, slot 0).
    pub(crate) fn put_synced(&mut self, s: &SyncState) {
        self.rows
            .insert(("sync", RowKey::Slot(super::SYNCED)), enc_sync(s));
    }

    /// A native doc's generation row (`native_gens`), sealed under `key` for doc `id`.
    #[cfg(feature = "native")]
    pub(crate) fn put_native_gen(&mut self, key: &super::GensKey, id: DocId, g: &super::NativeGen) {
        self.rows.insert(
            ("native_gens", RowKey::One),
            super::native::enc_gen(key, id, g),
        );
    }

    /// One record of a native doc's engine store (`native_records`): generation `gen`, index
    /// `index`.
    #[cfg(feature = "native")]
    pub(crate) fn put_native_record(&mut self, gen: u64, index: u64, bytes: &[u8]) {
        self.rows.insert(
            ("native_records", RowKey::Clock(gen, index)),
            bytes.to_vec(),
        );
    }

    /// The client map a switch's marker keeps ([`Marker::map`]), opaque to the store.
    pub(crate) fn set_client_map(&mut self, map: Vec<u8>) {
        self.map = map;
    }

    /// The store's native id salt to write with the switch (it had none when the doc's keys
    /// were asked: [`DocStore::native_salt_or_new`]).
    #[cfg(feature = "native")]
    pub(crate) fn set_salt(&mut self, salt: [u8; 16]) {
        self.salt = Some(salt);
    }

    /// A client row to add (`clients`): a fresh client owned by `owner`.
    pub(crate) fn add_client(&mut self, client: ClientId, owner: impl Into<String>) {
        self.clients.insert(client, owner.into());
    }

    /// The plan's rows, by table and key.
    pub(crate) fn rows(&self) -> impl Iterator<Item = (&'static str, RowKey, &[u8])> {
        self.rows.iter().map(|((t, k), v)| (*t, *k, v.as_slice()))
    }

    /// The head its version is cut at (a switch's plan; a carry has none).
    pub(crate) fn at_head(&self) -> Option<Seq> {
        self.version.as_ref().map(|v| v.seq)
    }

    /// The client rows it adds.
    pub(crate) fn clients(&self) -> impl Iterator<Item = (ClientId, &str)> {
        self.clients.iter().map(|(c, o)| (*c, o.as_str()))
    }

    /// The meta it writes, decoded (`Corrupt` when it has none, or one that doesn't decode).
    fn meta(&self) -> Result<DocMeta, StoreError> {
        let b = self
            .rows
            .get(&("docs", RowKey::One))
            .ok_or(StoreError::Corrupt(NO_META))?;
        dec_meta(b)
    }

    /// The head its rows give: the later of its last log row and its snapshot.
    fn head(&self) -> Result<Seq, StoreError> {
        let mut head = self
            .rows
            .range(("updates", RowKey::Pair(0))..=("updates", RowKey::Pair(u64::MAX)))
            .next_back()
            .map_or(0, |((_, k), _)| match k {
                RowKey::Pair(s) => *s,
                _ => 0,
            });
        if let Some(b) = self.rows.get(&("snapshots", RowKey::One)) {
            head = head.max(dec_snapshot_ref(b)?.0);
        }
        Ok(head)
    }

    /// Whether it holds a row of `table`.
    fn holds(&self, table: &'static str) -> bool {
        self.rows_of(table).next().is_some()
    }

    /// Its rows of `table`, in key order.
    fn rows_of(&self, table: &'static str) -> impl Iterator<Item = (RowKey, &[u8])> {
        self.rows
            .range((table, RowKey::One)..=(table, RowKey::Clock(u64::MAX, u64::MAX)))
            .map(|((_, k), v)| (*k, v.as_slice()))
    }
}

/// [`SwitchPlan::put_row`]'s refusal of a table the switch doesn't rebuild.
const NOT_REBUILT: &str = "an engine switch's row in a table it doesn't rebuild";
/// [`SwitchPlan::put_row`]'s refusal of a key of another shape than its table's.
const BAD_KEY: &str = "an engine switch's row keyed unlike its table";
/// A plan with no meta row.
const NO_META: &str = "an engine switch's rows without the doc's meta";
/// A plan whose rows are of another engine than its stamp (engine records with a stamp of the
/// standard engine, or none with the native engine's; a snapshot with the native engine's).
const ROWS_UNLIKE_STAMP: &str = "an engine switch's rows of another engine than its stamp";
/// A plan whose rows give another head than the doc's.
const HEAD_MOVED: &str = "an engine switch's rows move the doc's head";
/// A switch of a doc holding rows a text doc the switch takes never holds.
const NOT_TEXT: &str = "an engine switch of a doc holding rows no text doc holds";
/// A plan's fresh client that is already one of the doc's.
const CLIENT_TAKEN: &str = "an engine switch's fresh client is already the doc's";
/// A carry whose stamp isn't the old copy's.
const CARRY_STAMP: &str = "a revert's carry isn't on the old copy's engine";
/// A switch plan with no version at the head, or a carry with one.
const PLAN_VERSION: &str = "an engine switch cuts its version at the head, and a carry none";
/// A marker or parked row that doesn't decode.
const BAD_ROW: &str = "engine switch row";
/// A restore or revert while a revert waits for its check.
const REVERT_WAITING: &str = "an engine switch's revert while one waits for its check";

/// The rebuilt table named `table`: its name (static) and its rows.
fn rebuilt(table: &str) -> Option<(&'static str, DocRows)> {
    SWITCH_TABLES
        .iter()
        .find(|(n, c)| *n == table && *c == SwitchRows::Rebuilt)
        .map(|(n, _)| (*n, doc_rows(n)))
}

/// Every rebuilt table: its name and its rows.
fn rebuilt_tables() -> impl Iterator<Item = (&'static str, DocRows)> {
    SWITCH_TABLES
        .iter()
        .filter(|(_, c)| *c == SwitchRows::Rebuilt)
        .map(|(n, _)| (*n, doc_rows(n)))
}

/// The per-doc table named `name` ([`DOC_TABLES`]: every name in [`SWITCH_TABLES`] is one, as
/// `every_doc_table_is_classified_for_the_switch` holds).
fn doc_rows(name: &str) -> DocRows {
    DOC_TABLES
        .iter()
        .find(|(t, _)| t.name() == name)
        .map(|(t, _)| *t)
        .expect("every switch table is a per-doc table")
}

/// Whether `key` is of `rows`'s shape (a rebuilt table is keyed by one of four).
fn shape_fits(rows: DocRows, key: RowKey) -> bool {
    matches!(
        (rows, key),
        (DocRows::One(_), RowKey::One)
            | (DocRows::Pair(_), RowKey::Pair(_))
            | (DocRows::Slot(_), RowKey::Slot(_))
            | (DocRows::Clock(_), RowKey::Clock(..))
    )
}

fn take_one(
    t: &impl ReadableTable<u64, &'static [u8]>,
    id: DocId,
    out: &mut Vec<(RowKey, Vec<u8>)>,
) -> Result<(), StoreError> {
    if let Some(v) = t.get(id)? {
        out.push((RowKey::One, v.value().to_vec()));
    }
    Ok(())
}

fn take_pair(
    t: &impl ReadableTable<(u64, u64), &'static [u8]>,
    id: DocId,
    out: &mut Vec<(RowKey, Vec<u8>)>,
) -> Result<(), StoreError> {
    for kv in t.range((id, 0)..=(id, u64::MAX))? {
        let (k, v) = kv?;
        out.push((RowKey::Pair(k.value().1), v.value().to_vec()));
    }
    Ok(())
}

fn take_slot(
    t: &impl ReadableTable<(u64, u8), &'static [u8]>,
    id: DocId,
    out: &mut Vec<(RowKey, Vec<u8>)>,
) -> Result<(), StoreError> {
    for kv in t.range((id, 0)..=(id, u8::MAX))? {
        let (k, v) = kv?;
        out.push((RowKey::Slot(k.value().1), v.value().to_vec()));
    }
    Ok(())
}

fn take_clock(
    t: &impl ReadableTable<(u64, u64, u64), &'static [u8]>,
    id: DocId,
    out: &mut Vec<(RowKey, Vec<u8>)>,
) -> Result<(), StoreError> {
    for kv in t.range((id, 0, 0)..=(id, u64::MAX, u64::MAX))? {
        let (k, v) = kv?;
        let (_, a, b) = k.value();
        out.push((RowKey::Clock(a, b), v.value().to_vec()));
    }
    Ok(())
}

/// Doc `id`'s rows in the rebuilt table `rows`, in key order, read in `w` (a table the store
/// doesn't have holds none, and isn't made).
fn rows_in_w(
    w: &redb::WriteTransaction,
    rows: DocRows,
    id: DocId,
) -> Result<Vec<(RowKey, Vec<u8>)>, StoreError> {
    let mut out = Vec::new();
    if !history::has_table(w, rows.name())? {
        return Ok(out);
    }
    match rows {
        DocRows::One(t) => take_one(&w.open_table(t)?, id, &mut out)?,
        DocRows::Pair(t) => take_pair(&w.open_table(t)?, id, &mut out)?,
        DocRows::Slot(t) => take_slot(&w.open_table(t)?, id, &mut out)?,
        DocRows::Clock(t) => take_clock(&w.open_table(t)?, id, &mut out)?,
        _ => return Err(StoreError::Corrupt(BAD_KEY)),
    }
    Ok(out)
}

/// [`rows_in_w`] through a read transaction: the committed rows.
fn rows_in_r(
    r: &redb::ReadTransaction,
    rows: DocRows,
    id: DocId,
) -> Result<Vec<(RowKey, Vec<u8>)>, StoreError> {
    fn open<K: redb::Key + 'static, V: redb::Value + 'static>(
        r: &redb::ReadTransaction,
        t: TableDefinition<'static, K, V>,
    ) -> Result<Option<redb::ReadOnlyTable<K, V>>, StoreError> {
        match r.open_table(t) {
            Ok(t) => Ok(Some(t)),
            Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    let mut out = Vec::new();
    match rows {
        DocRows::One(t) => {
            if let Some(t) = open(r, t)? {
                take_one(&t, id, &mut out)?;
            }
        }
        DocRows::Pair(t) => {
            if let Some(t) = open(r, t)? {
                take_pair(&t, id, &mut out)?;
            }
        }
        DocRows::Slot(t) => {
            if let Some(t) = open(r, t)? {
                take_slot(&t, id, &mut out)?;
            }
        }
        DocRows::Clock(t) => {
            if let Some(t) = open(r, t)? {
                take_clock(&t, id, &mut out)?;
            }
        }
        _ => return Err(StoreError::Corrupt(BAD_KEY)),
    }
    Ok(out)
}

/// Write doc `id`'s `rows` (key, bytes) in the rebuilt table `table` in `w`, the table opened
/// once. Returns how many it wrote.
fn put_rows<'a>(
    w: &redb::WriteTransaction,
    table: DocRows,
    id: DocId,
    rows: impl IntoIterator<Item = (RowKey, &'a [u8])>,
) -> Result<u64, StoreError> {
    let mut rows = rows.into_iter().peekable();
    if rows.peek().is_none() {
        return Ok(0);
    }
    let mut n = 0u64;
    macro_rules! put {
        ($t:expr, $key:pat => $k:expr) => {{
            let mut t = w.open_table($t)?;
            for (key, value) in rows {
                match key {
                    $key => t.insert($k, value)?,
                    _ => return Err(StoreError::Corrupt(BAD_KEY)),
                };
                n += 1;
            }
        }};
    }
    match table {
        DocRows::One(t) => put!(t, RowKey::One => id),
        DocRows::Pair(t) => put!(t, RowKey::Pair(k) => (id, k)),
        DocRows::Slot(t) => put!(t, RowKey::Slot(k) => (id, k)),
        DocRows::Clock(t) => put!(t, RowKey::Clock(a, b) => (id, a, b)),
        _ => return Err(StoreError::Corrupt(BAD_KEY)),
    }
    Ok(n)
}

/// Whether doc `id` holds a row of `rows` in `w` (a table the store doesn't have holds none,
/// and isn't made).
fn holds_w(w: &redb::WriteTransaction, rows: DocRows, id: DocId) -> Result<bool, StoreError> {
    Ok(history::has_table(w, rows.name())? && rows.first_doc_from(w, id)? == Some(id))
}

/// Encode a parked row: its record version, its table, its key's shape and fields, its bytes.
pub(super) fn enc_parked(r: &SwitchRow) -> Vec<u8> {
    let mut w = W::default();
    w.u8(SWITCH_ROW_V1).str(r.table);
    match r.key {
        RowKey::One => w.u8(1),
        RowKey::Pair(n) => w.u8(2).u64(n),
        RowKey::Slot(s) => w.u8(3).u8(s),
        RowKey::Clock(a, b) => w.u8(4).u64(a).u64(b),
    };
    w.bytes(&r.value);
    w.0
}

/// Decode a parked row ([`enc_parked`]): strict (another version, an unknown table, a key of
/// another shape than its table's, a trailing byte: damage).
pub(super) fn dec_parked(b: &[u8]) -> Result<SwitchRow, StoreError> {
    let mut r = R::new(b, BAD_ROW);
    if r.u8()? != SWITCH_ROW_V1 {
        return Err(StoreError::Corrupt("engine switch row version"));
    }
    let name = r.str_max(64)?;
    let (table, rows) = rebuilt(&name).ok_or(StoreError::Corrupt(NOT_REBUILT))?;
    let key = match r.u8()? {
        1 => RowKey::One,
        2 => RowKey::Pair(r.u64()?),
        3 => RowKey::Slot(r.u8()?),
        4 => RowKey::Clock(r.u64()?, r.u64()?),
        _ => return Err(StoreError::Corrupt(BAD_ROW)),
    };
    if !shape_fits(rows, key) {
        return Err(StoreError::Corrupt(BAD_KEY));
    }
    let value = r.bytes()?;
    r.end()?;
    Ok(SwitchRow { table, key, value })
}

/// Encode a marker: its record version, then its fields in order.
pub(super) fn enc_marker(m: &Marker) -> Vec<u8> {
    let mut w = W::default();
    w.u8(SWITCH_ROW_V1)
        .str(&m.from.engine)
        .u32(m.from.format)
        .str(&m.to.engine)
        .u32(m.to.format)
        .u64(m.at_ms)
        .str(&m.by)
        .u64(m.head)
        .u8(u8::from(m.bit_changed))
        .u64(m.version)
        .u32(u32::try_from(m.clients.len()).expect("clients over u32"));
    for c in &m.clients {
        w.u64(*c);
    }
    w.u64(m.parked_rows)
        .u64(m.parked_bytes)
        .u8(u8::from(m.verified))
        .bytes(&m.map);
    match &m.reverting {
        None => {
            w.u8(0);
        }
        Some(added) => {
            w.u8(1)
                .u32(u32::try_from(added.len()).expect("clients over u32"));
            for c in added {
                w.u64(*c);
            }
        }
    }
    w.0
}

/// Decode a marker ([`enc_marker`]): strict, as [`dec_parked`].
pub(super) fn dec_marker(b: &[u8]) -> Result<Marker, StoreError> {
    let mut r = R::new(b, BAD_ROW);
    if r.u8()? != SWITCH_ROW_V1 {
        return Err(StoreError::Corrupt("engine switch row version"));
    }
    let flag = |v: u8| match v {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(StoreError::Corrupt(BAD_ROW)),
    };
    let from = Stamp {
        engine: r.str_max(256)?,
        format: r.u32()?,
    };
    let to = Stamp {
        engine: r.str_max(256)?,
        format: r.u32()?,
    };
    let at_ms = r.u64()?;
    let by = r.str_max(4096)?;
    let head = r.u64()?;
    let bit_changed = flag(r.u8()?)?;
    let version = r.u64()?;
    let n = r.u32()? as usize;
    // each client is 8 bytes: bound the count by what is left
    if n > r.left() / 8 {
        return Err(StoreError::Corrupt(BAD_ROW));
    }
    let clients = (0..n).map(|_| r.u64()).collect::<Result<Vec<_>, _>>()?;
    let parked_rows = r.u64()?;
    let parked_bytes = r.u64()?;
    let verified = flag(r.u8()?)?;
    let map = r.bytes()?;
    let reverting = match flag(r.u8()?)? {
        false => None,
        true => {
            let n = r.u32()? as usize;
            if n > r.left() / 8 {
                return Err(StoreError::Corrupt(BAD_ROW));
            }
            Some((0..n).map(|_| r.u64()).collect::<Result<Vec<_>, _>>()?)
        }
    };
    r.end()?;
    Ok(Marker {
        from,
        to,
        at_ms,
        by,
        head,
        bit_changed,
        version,
        clients,
        parked_rows,
        parked_bytes,
        verified,
        map,
        reverting,
    })
}

/// Doc `id`'s marker in `w`, if a switch of it is pending.
fn marker_in(w: &redb::WriteTransaction, id: DocId) -> Result<Option<Marker>, StoreError> {
    if !history::has_table(w, ENGINE_SWITCH.name())? {
        return Ok(None);
    }
    let t = w.open_table(ENGINE_SWITCH)?;
    let m = t.get((id, 0))?;
    m.map(|v| dec_marker(v.value())).transpose()
}

/// Doc `id`'s parked rows in `w`, in order.
fn parked_in(w: &redb::WriteTransaction, id: DocId) -> Result<Vec<SwitchRow>, StoreError> {
    if !history::has_table(w, ENGINE_SWITCH.name())? {
        return Ok(Vec::new());
    }
    let t = w.open_table(ENGINE_SWITCH)?;
    let mut out = Vec::new();
    for kv in t.range((id, 1)..(id, KEPT_BY_REVERT))? {
        out.push(dec_parked(kv?.1.value())?);
    }
    Ok(out)
}

/// Doc `id`'s rows a revert waiting for its check replaced, in `w`, in order.
fn kept_by_revert_in(w: &redb::WriteTransaction, id: DocId) -> Result<Vec<SwitchRow>, StoreError> {
    let t = w.open_table(ENGINE_SWITCH)?;
    let mut out = Vec::new();
    for kv in t.range((id, KEPT_BY_REVERT)..=(id, u64::MAX))? {
        out.push(dec_parked(kv?.1.value())?);
    }
    Ok(out)
}

/// [`DocStore::switch_revert_undo`]'s rows in `w`, marker `m` (a revert waiting): the doc's
/// rows the revert wrote erased, the rows it replaced put back byte for byte and dropped from
/// the table, the client rows it added removed, the native bit as the rows say, the marker as
/// before the revert.
fn undo_revert_in(w: &redb::WriteTransaction, id: DocId, mut m: Marker) -> Result<(), StoreError> {
    let kept = kept_by_revert_in(w, id)?;
    for (table, rows) in rebuilt_tables() {
        rows.erase(w, id)?;
        let of = kept.iter().filter(|r| r.table == table);
        put_rows(w, rows, id, of.map(|r| (r.key, r.value.as_slice())))?;
    }
    {
        let mut clients = w.open_table(CLIENTS)?;
        for c in m.reverting.as_deref().unwrap_or_default() {
            clients.remove((id, *c))?;
        }
    }
    settle_bit(w, id)?;
    w.open_table(ENGINE_SWITCH)?
        .retain_in((id, KEPT_BY_REVERT)..=(id, u64::MAX), |_, _| false)?;
    m.reverting = None;
    w.open_table(ENGINE_SWITCH)?
        .insert((id, 0), enc_marker(&m).as_slice())?;
    Ok(())
}

/// Delete [`ENGINE_SWITCH`] in `w` when it holds no row: a store with no pending switch has no
/// such table (module docs). Run by every write that removes its rows.
pub(super) fn drop_table_if_empty(w: &redb::WriteTransaction) -> Result<(), StoreError> {
    if !history::has_table(w, ENGINE_SWITCH.name())? {
        return Ok(());
    }
    let empty = w.open_table(ENGINE_SWITCH)?.first()?.is_none();
    if empty {
        w.delete_table(ENGINE_SWITCH)?;
    }
    Ok(())
}

/// The planted fault `switch-table-not-additive` (test builds only): the orphan sweep leaves
/// the switch's table out, as one that isn't on [`super::ADDITIVE_TABLES`] would.
pub(super) fn sweep_skips_table() -> bool {
    crate::beta_plant::planted("switch-table-not-additive")
}

/// The steps of the switch's transactions, in order: each a point a test build can stop at
/// ([`SWITCH_INTERRUPT`]), its transaction dropped there, as an abrupt stop would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SwitchStep {
    /// A switch: its version cut at the head.
    CutVersion,
    /// A switch: the doc's rebuilt rows parked.
    Park,
    /// A switch: the doc's rebuilt rows removed.
    Unwrite,
    /// A switch: the plan's rows written (its meta aside).
    Rows,
    /// A switch: its fresh clients written.
    Clients,
    /// A switch: its meta (the new stamp) written.
    Meta,
    /// A switch: the native bit set or cleared.
    Bit,
    /// A switch: its marker written.
    Mark,
    /// A restore or revert: the doc's rows and the switch's clients removed.
    Drop,
    /// A restore: the parked rows put back.
    Restore,
    /// A revert: the carry's rows written (the old copy and the edits since).
    Carry,
    /// A restore or revert: the native bit as the rows say.
    RestoreBit,
    /// A restore or revert: the marker and the parked rows dropped.
    Unmark,
    /// A confirm: the parked rows dropped.
    DropParked,
    /// A confirm: the marker dropped.
    DropMarker,
}

impl SwitchStep {
    /// A switch's steps, in order.
    pub(crate) const COMMIT: [SwitchStep; 8] = [
        SwitchStep::CutVersion,
        SwitchStep::Park,
        SwitchStep::Unwrite,
        SwitchStep::Rows,
        SwitchStep::Clients,
        SwitchStep::Meta,
        SwitchStep::Bit,
        SwitchStep::Mark,
    ];
    /// A restore's steps, in order.
    pub(crate) const RESTORE: [SwitchStep; 4] = [
        SwitchStep::Drop,
        SwitchStep::Restore,
        SwitchStep::RestoreBit,
        SwitchStep::Unmark,
    ];
    /// A revert's steps, in order.
    pub(crate) const REVERT: [SwitchStep; 4] = [
        SwitchStep::Drop,
        SwitchStep::Carry,
        SwitchStep::RestoreBit,
        SwitchStep::Unmark,
    ];
    /// A confirm's steps, in order.
    pub(crate) const CONFIRM: [SwitchStep; 2] = [SwitchStep::DropParked, SwitchStep::DropMarker];
}

#[cfg(test)]
thread_local! {
    /// Test builds only: this thread's next switch, restore, revert or confirm stops at the end
    /// of this step, its transaction dropped there, as an abrupt stop would.
    pub(crate) static SWITCH_INTERRUPT: std::cell::Cell<Option<SwitchStep>> =
        const { std::cell::Cell::new(None) };
    /// Test builds only: this thread's next switch writes one of its plan's rows with a byte
    /// changed, as the plant `switch-writes-rebuilt-rows` does (the session's row of the
    /// restore after a read-back that differs).
    pub(crate) static SWITCH_FLIP_ROW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What [`DocStore::switch_commit`] wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SwitchCommitted {
    /// The version cut at the head.
    pub version: VersionId,
    /// The rows parked (the old engine's), and their value bytes.
    pub parked_rows: u64,
    pub parked_bytes: u64,
    /// The plan's rows written.
    pub written_rows: u64,
    /// The fresh client rows added.
    pub clients_added: u64,
    /// Whether the store's native bit changed.
    pub bit_changed: bool,
}

/// What [`DocStore::switch_restore_raw`] or [`DocStore::switch_revert`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SwitchRestored {
    /// The parked rows put back.
    pub restored_rows: u64,
    /// The switch's rows removed.
    pub removed_rows: u64,
    /// The switch's fresh client rows removed.
    pub clients_removed: u64,
    /// A revert's carry: its rows (every rebuilt row of the doc after it) and its client rows
    /// added.
    pub carried_rows: u64,
    pub clients_added: u64,
    /// Whether the store's native bit changed.
    pub bit_changed: bool,
}

/// What [`DocStore::switch_confirm`] dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SwitchConfirmed {
    /// Nothing was pending: nothing dropped.
    pub already: bool,
    /// The parked rows dropped, and their value bytes.
    pub dropped_rows: u64,
    pub dropped_bytes: u64,
}

/// How [`DocStore::switch_read_back`] found the doc's rows unlike the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Differs {
    /// The plan's row isn't there.
    Missing,
    /// A row the plan doesn't hold is there.
    Extra,
    /// The row's bytes aren't the plan's.
    Bytes,
}

/// The first difference [`DocStore::switch_read_back`] found: which row, and how (never its
/// content). The session layer restores the old copy and refuses `MPC-E192` `check: commit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mismatch {
    pub table: &'static str,
    pub key: RowKey,
    pub differs: Differs,
}

/// The store's native bit in `w`.
fn native_bit(w: &redb::WriteTransaction) -> Result<bool, StoreError> {
    let meta = w.open_table(super::META)?;
    let word = meta
        .get(super::features::REQUIRED_FEATURES)?
        .map_or(0, |v| v.value());
    Ok(word & super::FEATURE_NATIVE != 0)
}

/// The native bit as doc `id`'s rows in `w` now say: set when it holds an engine store (the
/// native engine's), else cleared when the store holds no other one. Returns whether it
/// changed.
fn settle_bit(w: &redb::WriteTransaction, id: DocId) -> Result<bool, StoreError> {
    let before = native_bit(w)?;
    let holds = history::has_table(w, super::native::NATIVE_GENS.name())?
        && w.open_table(super::native::NATIVE_GENS)?.get(id)?.is_some();
    if holds {
        super::features::stamp_feature(w, super::FEATURE_NATIVE)?;
    } else {
        super::features::clear_native_if_none(w)?;
    }
    Ok(native_bit(w)? != before)
}

/// Doc `id`'s head in `w`: the later of its last log row and its snapshot.
fn head_in(w: &redb::WriteTransaction, id: DocId) -> Result<Seq, StoreError> {
    let mut head = w
        .open_table(UPDATES)?
        .range((id, 0)..=(id, u64::MAX))?
        .next_back()
        .transpose()?
        .map_or(0, |(k, _)| k.value().1);
    if let Some(v) = w.open_table(SNAPSHOTS)?.get(id)? {
        head = head.max(dec_snapshot_ref(v.value())?.0);
    }
    Ok(head)
}

/// Doc `id`'s meta in `w`.
fn meta_in(w: &redb::WriteTransaction, id: DocId) -> Result<DocMeta, StoreError> {
    let docs = w.open_table(DOCS)?;
    let m = docs.get(id)?.ok_or(StoreError::NoDoc(id))?;
    dec_meta(m.value())
}

/// `plan`'s rows checked against its stamp `meta`: a native doc's engine store with the native
/// engine's stamp only, no snapshot with it, and every log row of the stamp's engine (as every
/// write of a log entry is checked: [`EntryEngine::of_write`]).
fn check_plan_rows(id: DocId, plan: &SwitchPlan, meta: &DocMeta) -> Result<(), StoreError> {
    let engine = EntryEngine::of_write(meta)?;
    let native = crate::engine::native_stamp(&meta.engine);
    let (gens, records) = (plan.holds("native_gens"), plan.holds("native_records"));
    if native != gens || (records && !gens) || (native && plan.holds("snapshots")) {
        return Err(StoreError::Corrupt(ROWS_UNLIKE_STAMP));
    }
    for (t, _, v) in plan.rows() {
        if t == "updates" {
            engine.check_write(id, meta, &dec_entry_full(v)?.0.body)?;
        }
    }
    Ok(())
}

/// The plan's engine store's nonce (record 0 of its generation), listed for doc `id` in the
/// store's nonce table in `w`: a nonce the table lists for another doc is a reuse; one it lists
/// for this doc is this doc's own (a carry of the old copy's records) only when `own` allows it.
#[cfg(feature = "native")]
fn list_nonce(
    w: &redb::WriteTransaction,
    id: DocId,
    plan: &SwitchPlan,
    own: bool,
) -> Result<(), StoreError> {
    let first = plan
        .rows()
        .find(|(t, k, _)| *t == "native_records" && matches!(k, RowKey::Clock(_, 0)));
    let Some((_, _, header)) = first else {
        return Err(StoreError::Corrupt(super::native::NO_HEADER));
    };
    let nonce =
        super::native::header_nonce(header).ok_or(StoreError::Corrupt(super::native::NO_HEADER))?;
    let mut nonces = w.open_table(super::native::NATIVE_NONCES)?;
    let owner = nonces.get(nonce.as_slice())?.map(|v| v.value());
    match owner {
        Some(o) if o == id && own => Ok(()),
        Some(o) => Err(StoreError::NonceReused { doc: o }),
        None => {
            nonces.insert(nonce.as_slice(), id)?;
            Ok(())
        }
    }
}

/// Without the native engine, a plan never holds an engine store: its stamp is refused first
/// ([`EntryEngine::of_write`]).
#[cfg(not(feature = "native"))]
fn list_nonce(
    _: &redb::WriteTransaction,
    _: DocId,
    _: &SwitchPlan,
    _: bool,
) -> Result<(), StoreError> {
    Err(StoreError::Corrupt(ROWS_UNLIKE_STAMP))
}

/// Refused unless this build may restore an old copy on stamp `from` over a doc stamped `to`:
/// without the native engine, a doc on it is that doc's own refusal, and an old copy on it
/// can't be restored ([`StoreError::SwitchNeedsEngine`]).
fn check_restorable(id: DocId, m: &Marker) -> Result<(), StoreError> {
    if crate::engine::NATIVE_BUILD {
        return Ok(());
    }
    if m.to.native() {
        return Err(StoreError::NativeEngineMissing {
            stored: m.to.engine.clone(),
            stored_format: m.to.format,
        });
    }
    if m.from.native() {
        return Err(StoreError::SwitchNeedsEngine {
            doc: id,
            stored: m.from.engine.clone(),
            stored_format: m.from.format,
        });
    }
    Ok(())
}

/// The planted fault `switch-writes-rebuilt-rows` (test builds only): one byte of one of the
/// plan's rows changed between the plan and its write.
fn planted_row_changed() -> bool {
    #[cfg(test)]
    if SWITCH_FLIP_ROW.with(std::cell::Cell::take) {
        return true;
    }
    crate::beta_plant::planted("switch-writes-rebuilt-rows")
}

impl DocStore {
    /// The end of a switch transaction's `step`: a test build's interruption there
    /// ([`SWITCH_INTERRUPT`]), and the planted split commits (`switch-split-commit`: a switch
    /// commits once its rows are parked and goes on in a new transaction; `revert-split-commit`:
    /// a restore or revert commits once the switch's rows are gone).
    fn switch_step<'s>(&'s self, w: Wtx<'s>, step: SwitchStep) -> Result<Wtx<'s>, StoreError> {
        let split = match step {
            SwitchStep::Park => crate::beta_plant::planted("switch-split-commit"),
            SwitchStep::Drop => crate::beta_plant::planted("revert-split-commit"),
            _ => false,
        };
        let w = if split {
            // the rest in a new transaction, still a barrier: only the split is planted
            w.commit()?;
            self.begin_barrier("switch")?
        } else {
            w
        };
        #[cfg(test)]
        if SWITCH_INTERRUPT.with(std::cell::Cell::get) == Some(step) {
            return Err(StoreError::Corrupt("test: an engine switch interrupted"));
        }
        Ok(w)
    }

    /// **Switch** doc `id`'s engine to `plan`'s, in one transaction, a barrier (durable before
    /// it returns, under grouped commits too):
    ///
    /// 1. refused [`StoreError::SwitchPending`] while a switch of the doc is pending, before
    ///    anything is written; refused as damage when the plan isn't a whole doc of its stamp's
    ///    engine at the doc's head, or the doc holds rows no text doc the switch takes holds;
    /// 2. cut the plan's version at the head ([`SWITCH_VERSION_NAME`]: it stays on a revert);
    /// 3. park every row of the doc in every rebuilt table ([`SWITCH_TABLES`]), byte for byte,
    ///    and remove them;
    /// 4. write the plan's rows from its buffer (never encoded again), its fresh clients, its
    ///    meta (the new stamp), and the native bit as the rows now say (set with an engine
    ///    store; cleared when the doc held the store's last one);
    /// 5. write the marker, `verified: false`.
    ///
    /// The session layer then reads the rows back ([`DocStore::switch_read_back`]), checks the
    /// doc through its ordinary load, and marks the switch verified, or restores the old copy.
    pub(crate) fn switch_commit(
        &self,
        id: DocId,
        plan: &SwitchPlan,
    ) -> Result<SwitchCommitted, StoreError> {
        let version = plan
            .version
            .as_ref()
            .ok_or(StoreError::Corrupt(PLAN_VERSION))?;
        let w = self.begin_barrier("switch")?;
        let old = meta_in(&w, id)?;
        DocStore::check_owned(&old)?;
        if marker_in(&w, id)?.is_some() && !crate::beta_plant::planted("pending-unchecked") {
            return Err(StoreError::SwitchPending { doc: id });
        }
        // the salt the doc's keys were asked under, when the store had none: still none, or
        // the switch is refused (its transaction dropped) for a retry that reads the one made
        #[cfg(feature = "native")]
        if let Some(salt) = plan.salt {
            if !super::native::put_salt_in(&w, salt)? {
                return Err(StoreError::SwitchSaltMade { doc: id });
            }
        }
        let new = plan.meta()?;
        if new.key != old.key {
            return Err(StoreError::KeyChange);
        }
        check_plan_rows(id, plan, &new)?;
        let head = head_in(&w, id)?;
        if version.seq != head {
            return Err(StoreError::LogMoved(id, head, version.seq));
        }
        if plan.head()? != head {
            return Err(StoreError::Corrupt(HEAD_MOVED));
        }
        for (name, c) in SWITCH_TABLES {
            if *c == SwitchRows::NeverOnText && holds_w(&w, doc_rows(name), id)? {
                return Err(StoreError::Corrupt(NOT_TEXT));
            }
        }
        {
            let clients = w.open_table(CLIENTS)?;
            for (c, _) in plan.clients() {
                if clients.get((id, c))?.is_some() {
                    return Err(StoreError::Corrupt(CLIENT_TAKEN));
                }
            }
        }
        // 2: the version at the head, as every version is cut
        super::put_versions(&w, id, std::slice::from_ref(version))?;
        let vid = {
            let t = w.open_table(super::VERSIONS)?;
            let last = t.range((id, 0)..=(id, u64::MAX))?.next_back().transpose()?;
            last.map_or(0, |(k, _)| k.value().1)
        };
        let w = self.switch_step(w, SwitchStep::CutVersion)?;
        // 3: the old engine's rows, parked byte for byte, then removed
        let mut parked = Vec::new();
        for (table, rows) in rebuilt_tables() {
            for (key, value) in rows_in_w(&w, rows, id)? {
                parked.push(SwitchRow { table, key, value });
            }
        }
        let parked_bytes: u64 = parked.iter().map(|r| r.value.len() as u64).sum();
        if !crate::beta_plant::planted("switch-drops-old-copy") {
            let mut t = w.open_table(ENGINE_SWITCH)?;
            for (n, r) in (1u64..).zip(&parked) {
                t.insert((id, n), enc_parked(r).as_slice())?;
            }
        }
        let w = self.switch_step(w, SwitchStep::Park)?;
        for (_, rows) in rebuilt_tables() {
            rows.erase(&w, id)?;
        }
        let w = self.switch_step(w, SwitchStep::Unwrite)?;
        // 4: the plan's rows from its buffer; the meta last
        let mut changed = planted_row_changed().then_some(());
        let mut written = 0u64;
        for (table, rows) in rebuilt_tables().filter(|(t, _)| *t != "docs") {
            // the plant: one byte of one row changed between the plan and its write
            let planted: Option<(RowKey, Vec<u8>)> = match changed {
                Some(()) => plan
                    .rows_of(table)
                    .find(|(_, v)| !v.is_empty())
                    .map(|(k, v)| {
                        let mut v = v.to_vec();
                        let last = v.len() - 1;
                        v[last] ^= 0x01;
                        (k, v)
                    }),
                None => None,
            };
            if planted.is_some() {
                changed = None;
            }
            written += put_rows(
                &w,
                rows,
                id,
                plan.rows_of(table).map(|(k, v)| match &planted {
                    Some((pk, pv)) if *pk == k => (k, pv.as_slice()),
                    _ => (k, v),
                }),
            )?;
        }
        if plan.holds("native_gens") {
            list_nonce(&w, id, plan, false)?;
        }
        let w = self.switch_step(w, SwitchStep::Rows)?;
        {
            let mut clients = w.open_table(CLIENTS)?;
            for (c, owner) in plan.clients() {
                clients.insert((id, c), owner)?;
            }
        }
        let w = self.switch_step(w, SwitchStep::Clients)?;
        let meta = plan
            .rows
            .get(&("docs", RowKey::One))
            .ok_or(StoreError::Corrupt(NO_META))?;
        w.open_table(DOCS)?.insert(id, meta.as_slice())?;
        written += 1;
        let w = self.switch_step(w, SwitchStep::Meta)?;
        let bit_changed = settle_bit(&w, id)?;
        let w = self.switch_step(w, SwitchStep::Bit)?;
        // 5: the marker, unverified
        let marker = Marker {
            from: Stamp::of(&old),
            to: Stamp::of(&new),
            at_ms: plan.at_ms,
            by: plan.by.clone(),
            head,
            bit_changed,
            version: vid,
            clients: plan.clients().map(|(c, _)| c).collect(),
            parked_rows: parked.len() as u64,
            parked_bytes,
            verified: false,
            map: plan.map.clone(),
            reverting: None,
        };
        w.open_table(ENGINE_SWITCH)?
            .insert((id, 0), enc_marker(&marker).as_slice())?;
        let w = self.switch_step(w, SwitchStep::Mark)?;
        w.commit()?;
        Ok(SwitchCommitted {
            version: vid,
            parked_rows: parked.len() as u64,
            parked_bytes,
            written_rows: written,
            clients_added: marker.clients.len() as u64,
            bit_changed,
        })
    }

    /// Read doc `id`'s rows back through ordinary committed reads and compare them with
    /// `plan`, byte for byte, by key: every row of the plan in its rebuilt table (its meta
    /// among them), no other row of the doc in a rebuilt table, and every client row it adds.
    /// `Ok(Err(m))`: the first difference, by table and key (never content).
    pub(crate) fn switch_read_back(
        &self,
        id: DocId,
        plan: &SwitchPlan,
    ) -> Result<Result<(), Mismatch>, StoreError> {
        let r = self.begin_read()?;
        for (table, rows) in rebuilt_tables() {
            let got: BTreeMap<RowKey, Vec<u8>> = rows_in_r(&r, rows, id)?.into_iter().collect();
            for (t, key, want) in plan.rows().filter(|(t, _, _)| *t == table) {
                let differs = match got.get(&key) {
                    None => Differs::Missing,
                    Some(v) if v.as_slice() != want => Differs::Bytes,
                    Some(_) => continue,
                };
                return Ok(Err(Mismatch {
                    table: t,
                    key,
                    differs,
                }));
            }
            if let Some(key) = got.keys().find(|k| !plan.rows.contains_key(&(table, **k))) {
                return Ok(Err(Mismatch {
                    table,
                    key: *key,
                    differs: Differs::Extra,
                }));
            }
        }
        let clients = r.open_table(CLIENTS)?;
        for (c, owner) in plan.clients() {
            let differs = match clients.get((id, c))? {
                None => Differs::Missing,
                Some(v) if v.value() != owner => Differs::Bytes,
                Some(_) => continue,
            };
            return Ok(Err(Mismatch {
                table: "clients",
                key: RowKey::Pair(c),
                differs,
            }));
        }
        Ok(Ok(()))
    }

    /// Mark doc `id`'s pending switch verified (the session layer's checks after the commit
    /// passed), in one transaction, a barrier. [`StoreError::SwitchNonePending`] when none is
    /// pending.
    pub(crate) fn switch_mark_verified(&self, id: DocId) -> Result<(), StoreError> {
        let w = self.begin_barrier("switch-verified")?;
        let mut m = marker_in(&w, id)?.ok_or(StoreError::SwitchNonePending { doc: id })?;
        m.verified = true;
        w.open_table(ENGINE_SWITCH)?
            .insert((id, 0), enc_marker(&m).as_slice())?;
        w.commit()?;
        Ok(())
    }

    /// **Restore** doc `id`'s old copy as it was parked, in one transaction, a barrier: the
    /// doc's rows in every rebuilt table and the switch's fresh clients removed, every parked
    /// row put back byte for byte (the old stamp with them), the native bit as the rows then
    /// say (as before the switch), the marker and the parked rows dropped (the table with its
    /// last row). The version the switch cut stays. For a doc unchanged since the switch's
    /// head; with changes since, [`DocStore::switch_revert`] carries them.
    /// [`StoreError::SwitchNonePending`] when none is pending; without the native engine,
    /// [`StoreError::SwitchNeedsEngine`] for an old copy on it.
    pub(crate) fn switch_restore_raw(&self, id: DocId) -> Result<SwitchRestored, StoreError> {
        self.switch_back(id, None, false)
    }

    /// **Revert** doc `id`'s switch, carrying the edits made since: the restore of
    /// [`DocStore::switch_restore_raw`], then `carry`'s rows written over the restored rows, in
    /// the same one transaction. After it the doc's rows in the rebuilt tables are exactly the
    /// carry's: the session layer builds it from the old copy ([`SwitchPlan::carry_from`] over
    /// [`DocStore::parked_rows`]) plus the edits since, and its meta has the old copy's stamp.
    /// The carry's fresh clients are added (and stay). Refused as for a restore, and as damage
    /// when the carry is of another engine than the old copy, or another head than the doc's.
    pub(crate) fn switch_revert(
        &self,
        id: DocId,
        carry: &SwitchPlan,
    ) -> Result<SwitchRestored, StoreError> {
        self.switch_back(id, Some(carry), false)
    }

    /// A **revert that waits for its check**, in one transaction, a barrier: the restore of
    /// [`DocStore::switch_restore_raw`] (`carry` none: the old copy, byte for byte) or the
    /// revert of [`DocStore::switch_revert`] (`carry`'s rows), except that nothing is dropped:
    /// the doc's rows it replaces are kept beside the old copy, the switch's fresh clients
    /// stay, and the marker records the client rows it added ([`Marker::reverting`]). The
    /// session layer then reads the rows back and checks the doc through its ordinary load:
    /// [`DocStore::switch_revert_settle`] when they hold, else [`DocStore::switch_revert_undo`],
    /// which leaves the doc as it was before the revert (still switched, its old copy still
    /// parked). An open that finds a revert waiting undoes it first; so does a confirm. Refused
    /// as [`DocStore::switch_revert`] is, and as damage while a revert already waits.
    pub(crate) fn switch_revert_kept(
        &self,
        id: DocId,
        carry: Option<&SwitchPlan>,
    ) -> Result<SwitchRestored, StoreError> {
        self.switch_back(id, carry, true)
    }

    /// End doc `id`'s revert that waited for its check, its check passed, in one transaction,
    /// a barrier: the switch's fresh client rows removed, the old copy, the rows the revert
    /// replaced and the marker dropped (the table with its last row).
    /// [`StoreError::SwitchNonePending`] when no revert waits.
    pub(crate) fn switch_revert_settle(&self, id: DocId) -> Result<(), StoreError> {
        let w = self.begin_barrier("switch-revert-settle")?;
        let m = marker_in(&w, id)?.ok_or(StoreError::SwitchNonePending { doc: id })?;
        if m.reverting.is_none() {
            return Err(StoreError::SwitchNonePending { doc: id });
        }
        {
            let mut clients = w.open_table(CLIENTS)?;
            for c in &m.clients {
                clients.remove((id, *c))?;
            }
        }
        w.open_table(ENGINE_SWITCH)?
            .retain_in((id, 0)..=(id, u64::MAX), |_, _| false)?;
        drop_table_if_empty(&w)?;
        w.commit()?;
        Ok(())
    }

    /// Undo doc `id`'s revert that waited for its check, in one transaction, a barrier: the
    /// rows it replaced put back byte for byte, the client rows it added removed, the native
    /// bit as the rows then say, and the marker as before the revert. The doc is then as it
    /// was before the revert: still switched, its old copy parked.
    /// [`StoreError::SwitchNonePending`] when no revert waits.
    pub(crate) fn switch_revert_undo(&self, id: DocId) -> Result<(), StoreError> {
        let w = self.begin_barrier("switch-revert-undo")?;
        let m = marker_in(&w, id)?.ok_or(StoreError::SwitchNonePending { doc: id })?;
        if m.reverting.is_none() {
            return Err(StoreError::SwitchNonePending { doc: id });
        }
        undo_revert_in(&w, id, m)?;
        w.commit()?;
        Ok(())
    }

    /// [`DocStore::switch_restore_raw`] (`carry` none), [`DocStore::switch_revert`] and, with
    /// `keep`, [`DocStore::switch_revert_kept`].
    fn switch_back(
        &self,
        id: DocId,
        carry: Option<&SwitchPlan>,
        keep: bool,
    ) -> Result<SwitchRestored, StoreError> {
        let w = self.begin_barrier("switch-revert")?;
        let mut m = marker_in(&w, id)?.ok_or(StoreError::SwitchNonePending { doc: id })?;
        if m.reverting.is_some() {
            return Err(StoreError::Corrupt(REVERT_WAITING));
        }
        check_restorable(id, &m)?;
        let head = head_in(&w, id)?;
        if let Some(c) = carry {
            if c.version.is_some() {
                return Err(StoreError::Corrupt(PLAN_VERSION));
            }
            let meta = c.meta()?;
            if Stamp::of(&meta) != m.from {
                return Err(StoreError::Corrupt(CARRY_STAMP));
            }
            if meta.key != meta_in(&w, id)?.key {
                return Err(StoreError::KeyChange);
            }
            check_plan_rows(id, c, &meta)?;
            if c.head()? != head {
                return Err(StoreError::Corrupt(HEAD_MOVED));
            }
            let clients = w.open_table(CLIENTS)?;
            for (cl, _) in c.clients() {
                if clients.get((id, cl))?.is_some() {
                    return Err(StoreError::Corrupt(CLIENT_TAKEN));
                }
            }
        }
        let parked = parked_in(&w, id)?;
        // the switch's rows (kept beside the old copy by a revert that waits for its check)
        // and fresh clients (removed when it settles)
        let mut removed = 0u64;
        let mut kept = Vec::new();
        for (table, rows) in rebuilt_tables() {
            for (key, value) in rows_in_w(&w, rows, id)? {
                removed += 1;
                if keep {
                    kept.push(SwitchRow { table, key, value });
                }
            }
            rows.erase(&w, id)?;
        }
        if keep {
            let mut t = w.open_table(ENGINE_SWITCH)?;
            for (n, r) in (KEPT_BY_REVERT..).zip(&kept) {
                t.insert((id, n), enc_parked(r).as_slice())?;
            }
        } else {
            let mut clients = w.open_table(CLIENTS)?;
            for c in &m.clients {
                clients.remove((id, *c))?;
            }
        }
        let w = self.switch_step(w, SwitchStep::Drop)?;
        let (mut carried, mut added) = (0u64, 0u64);
        let w = match carry {
            // the old copy, byte for byte
            None => {
                for (table, rows) in rebuilt_tables() {
                    let of = parked.iter().filter(|r| r.table == table);
                    put_rows(&w, rows, id, of.map(|r| (r.key, r.value.as_slice())))?;
                }
                self.switch_step(w, SwitchStep::Restore)?
            }
            // the carry: the old copy and the edits since, as the session layer built it
            Some(c) => {
                for (table, rows) in rebuilt_tables() {
                    carried += put_rows(&w, rows, id, c.rows_of(table))?;
                }
                if c.holds("native_gens") {
                    list_nonce(&w, id, c, true)?;
                }
                let mut clients = w.open_table(CLIENTS)?;
                for (cl, owner) in c.clients() {
                    clients.insert((id, cl), owner)?;
                    added += 1;
                }
                drop(clients);
                self.switch_step(w, SwitchStep::Carry)?
            }
        };
        let bit_changed = settle_bit(&w, id)?;
        let w = self.switch_step(w, SwitchStep::RestoreBit)?;
        if keep {
            m.reverting =
                Some(carry.map_or_else(Vec::new, |c| c.clients().map(|(c, _)| c).collect()));
            w.open_table(ENGINE_SWITCH)?
                .insert((id, 0), enc_marker(&m).as_slice())?;
        } else {
            w.open_table(ENGINE_SWITCH)?
                .retain_in((id, 0)..=(id, u64::MAX), |_, _| false)?;
            drop_table_if_empty(&w)?;
        }
        let w = self.switch_step(w, SwitchStep::Unmark)?;
        w.commit()?;
        Ok(SwitchRestored {
            restored_rows: parked.len() as u64,
            removed_rows: removed,
            clients_removed: m.clients.len() as u64,
            carried_rows: carried,
            clients_added: added,
            bit_changed,
        })
    }

    /// **Confirm** doc `id`'s switch: its parked rows and its marker dropped (the table with
    /// its last row), in one transaction, a barrier. Rows only: it needs no load and no keys,
    /// and works on a doc edited since the switch. Nothing pending: nothing written
    /// (`already`). There is no rewrite of the file: the bytes dropped are the doc's own
    /// history, not erased content (an erasure rewrites the file anyway).
    pub(crate) fn switch_confirm(&self, id: DocId) -> Result<SwitchConfirmed, StoreError> {
        let w = self.begin_barrier("switch-confirm")?;
        let Some(m) = marker_in(&w, id)? else {
            return Ok(SwitchConfirmed {
                already: true,
                dropped_rows: 0,
                dropped_bytes: 0,
            });
        };
        // a revert that waited for its check (an abrupt stop before it ended): undone first, so the
        // switch confirmed is the one made
        if m.reverting.is_some() {
            undo_revert_in(&w, id, m)?;
        }
        let parked = parked_in(&w, id)?;
        if !crate::beta_plant::planted("confirm-keeps-old-copy") {
            w.open_table(ENGINE_SWITCH)?
                .retain_in((id, 1)..=(id, u64::MAX), |_, _| false)?;
        }
        let w = self.switch_step(w, SwitchStep::DropParked)?;
        w.open_table(ENGINE_SWITCH)?.remove((id, 0))?;
        drop_table_if_empty(&w)?;
        let w = self.switch_step(w, SwitchStep::DropMarker)?;
        w.commit()?;
        Ok(SwitchConfirmed {
            already: false,
            dropped_rows: parked.len() as u64,
            dropped_bytes: parked.iter().map(|r| r.value.len() as u64).sum(),
        })
    }

    /// An erasure's first step (a purge of either engine, a participant's erasure): doc `id`'s
    /// pending switch confirmed, in its own transaction, so no parked row keeps what the
    /// erasure takes ([`DocStore::switch_confirm`]). The plant `erasure-keeps-old-copy` (test
    /// builds only) skips it.
    pub(crate) fn switch_drop_for_erasure(&self, id: DocId) -> Result<SwitchConfirmed, StoreError> {
        if crate::beta_plant::planted("erasure-keeps-old-copy") {
            return Ok(SwitchConfirmed {
                already: true,
                dropped_rows: 0,
                dropped_bytes: 0,
            });
        }
        self.switch_confirm(id)
    }

    /// Doc `id`'s pending switch, if any (no load: one row).
    pub(crate) fn switch_marker(&self, id: DocId) -> Result<Option<Marker>, StoreError> {
        let r = self.begin_read()?;
        let t = match r.open_table(ENGINE_SWITCH) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let m = t.get((id, 0))?;
        m.map(|v| dec_marker(v.value())).transpose()
    }

    /// The keys of every doc with a pending switch, in doc-id order (one seek per doc).
    pub(crate) fn pending_switches(&self) -> Result<Vec<DocKey>, StoreError> {
        let r = self.begin_read()?;
        let t = match r.open_table(ENGINE_SWITCH) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let docs = r.open_table(DOCS)?;
        let mut out = Vec::new();
        let mut from = 0u64;
        while let Some(kv) = t.range((from, 0)..)?.next() {
            let (k, _) = kv?;
            let (doc, n) = k.value();
            if n == 0 {
                if let Some(m) = docs.get(doc)? {
                    out.push(dec_meta(m.value())?.key);
                }
            }
            let Some(next) = doc.checked_add(1) else {
                break;
            };
            from = next;
        }
        Ok(out)
    }

    /// Doc `id`'s committed rows in the rebuilt table `table`, in key order: the rows a switch
    /// carries as they are into its plan (the rendered file's slot, the revert window's carried
    /// bounds). Refused as damage when `table` isn't a rebuilt table.
    pub(crate) fn switch_rows_of(
        &self,
        id: DocId,
        table: &str,
    ) -> Result<Vec<(RowKey, Vec<u8>)>, StoreError> {
        let (_, rows) = rebuilt(table).ok_or(StoreError::Corrupt(NOT_REBUILT))?;
        let r = self.begin_read()?;
        rows_in_r(&r, rows, id)
    }

    /// Doc `id`'s log row at `head`, if the log holds one there (either engine's): the fields
    /// a switch to the native engine copies onto its row at the head.
    pub(crate) fn switch_head_entry(
        &self,
        id: DocId,
        head: Seq,
    ) -> Result<Option<LogEntry>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(UPDATES)?;
        let e = t.get((id, head))?;
        e.map(|v| dec_entry_full(v.value()).map(|(e, _)| e))
            .transpose()
    }

    /// Doc `id`'s head, committed: the later of its last log row and its snapshot (the
    /// position a switch cuts its version at).
    pub(crate) fn switch_head(&self, id: DocId) -> Result<Seq, StoreError> {
        let r = self.begin_read()?;
        let mut head = r
            .open_table(UPDATES)?
            .range((id, 0)..=(id, u64::MAX))?
            .next_back()
            .transpose()?
            .map_or(0, |(k, _)| k.value().1);
        if let Some(v) = r.open_table(SNAPSHOTS)?.get(id)? {
            head = head.max(dec_snapshot_ref(v.value())?.0);
        }
        Ok(head)
    }

    /// Doc `id`'s parked rows (its old copy), in the order they were parked: for the session
    /// layer to decode the old copy (a revert's carry, a restore's check).
    pub(crate) fn parked_rows(&self, id: DocId) -> Result<Vec<SwitchRow>, StoreError> {
        let r = self.begin_read()?;
        let t = match r.open_table(ENGINE_SWITCH) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for kv in t.range((id, 1)..(id, KEPT_BY_REVERT))? {
            out.push(dec_parked(kv?.1.value())?);
        }
        Ok(out)
    }
}

/// The old copy's meta (its parked `docs` row).
pub(crate) fn parked_meta(parked: &[SwitchRow]) -> Result<DocMeta, StoreError> {
    let r = parked
        .iter()
        .find(|r| r.table == "docs")
        .ok_or(StoreError::Corrupt(NO_META))?;
    dec_meta(&r.value)
}

/// The old copy on the standard engine as a load reads it ([`super::Loaded`]): its parked
/// snapshot and its parked log rows after it, each checked as a load checks it.
pub(crate) fn parked_loaded(parked: &[SwitchRow]) -> Result<super::Loaded, StoreError> {
    let meta = parked_meta(parked)?;
    let engine = EntryEngine::of(&meta)?;
    let snapshot = match parked.iter().find(|r| r.table == "snapshots") {
        Some(r) => {
            let (seq, state) = dec_snapshot_ref(&r.value)?;
            Some((seq, state.to_vec()))
        }
        None => None,
    };
    let from = snapshot.as_ref().map_or(1, |(s, _)| s + 1);
    let mut updates = Vec::new();
    for r in parked.iter().filter(|r| r.table == "updates") {
        let RowKey::Pair(seq) = r.key else {
            return Err(StoreError::Corrupt(BAD_KEY));
        };
        if seq >= from {
            updates.push((seq, super::load_entry(&engine, &r.value)?));
        }
    }
    updates.sort_by_key(|(s, _)| *s);
    Ok(super::Loaded { snapshot, updates })
}

/// The old copy on the native engine: its parked generation row (opened under `key`, for doc
/// `id`) and its parked records of that generation, in index order. The count and bytes are
/// checked against the row, as a load checks them.
#[cfg(feature = "native")]
pub(crate) fn parked_native(
    parked: &[SwitchRow],
    key: &super::GensKey,
    id: DocId,
) -> Result<(Vec<Vec<u8>>, super::NativeGen), StoreError> {
    let row = parked
        .iter()
        .find(|r| r.table == "native_gens")
        .ok_or(StoreError::Corrupt(
            "an engine switch's old copy holds no generation",
        ))?;
    let g = super::native::dec_gen(key, id, &row.value)?;
    let mut records: Vec<(u64, &[u8])> = parked
        .iter()
        .filter_map(|r| match r.key {
            RowKey::Clock(gen, i) if r.table == "native_records" && gen == g.gen => {
                Some((i, r.value.as_slice()))
            }
            _ => None,
        })
        .collect();
    records.sort_by_key(|(i, _)| *i);
    let bytes: u64 = records.iter().map(|(_, b)| b.len() as u64).sum();
    let dense = records.iter().enumerate().all(|(n, (i, _))| n as u64 == *i);
    if records.len() as u64 != g.count || bytes != g.bytes || !dense {
        return Err(StoreError::Corrupt(
            "an engine switch's parked records unlike their generation",
        ));
    }
    Ok((records.into_iter().map(|(_, b)| b.to_vec()).collect(), g))
}
