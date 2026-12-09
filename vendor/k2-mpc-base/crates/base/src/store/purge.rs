//! A purge of one text doc in the store: one transaction over every kit table that holds
//! its content. The session decides what is targeted and supplies
//! the re-encoded state; [`super::DocStore::rewrite_file`] then leaves no bytes behind.
//!
//! - **Log** (`updates`): every entry up to the purge's head becomes `redacted {byte
//!   length}`; its author, client, time, surface and `on_behalf_of` stay. A new snapshot at
//!   the head (the state re-encoded from the live doc, so no deleted content rides along as
//!   CRDT tombstones) replaces what they held. A native doc's log rows hold no content (its
//!   change's apply position only): they are counted ([`PurgeCounts::native_log_rows`]) and
//!   kept, and it gets no snapshot; the engine's own purge rewrites its records
//!   (`native_purge.rs`).
//! - **Snapshot**: that new snapshot.
//! - **Versions**: the targeted ones lose all their content, the others the spans the
//!   needles cover; entries (and names) stay, with their [`Redaction`]s.
//! - **Revert records**: the targeted changes' hunks, and every other hunk whose inserted or
//!   deleted text a needle matches, are blanked and marked `redacted` (a revert over them
//!   reports `erased`). Change ids, authors, times and lengths stay (`changes` keeps each
//!   change's hunk positions and lengths).
//! - **Structured roots** (CSV seam design §7.4): content is values (a map's values,
//!   a list's element values: a table's cells, hidden ones too, its column names). A value
//!   is redacted **whole**, never in part (a register has no sub-value identity): in a typed
//!   version it becomes empty, with a [`Redaction`] `{root}/{key}` of its byte length; in a
//!   record version 3 the op's values before and after become empty and the op is marked
//!   `redacted` (a revert or undo over it reports `erased`). Keys, writes, effects and
//!   places stay. Targeted whole: the picked changes' and versions' values, and the
//!   elements [`ElemPick`] names (a cell, a row's cells); elsewhere, any value a needle
//!   matches.
//! - **Authored hunks** (v0.9.7, the `authored` rows of changes D1 widened): every authored
//!   hunk inside a record hunk the purge blanked (or blanked before), every one whose
//!   insert a needle matches, and all of a change taken whole, lose their insert; their
//!   positions stay. A row whose record is gone is deleted.
//! - **Sync table**: the replica and its hash as the session gives them; any write-back in
//!   flight is dropped.
//! - **Hash key**: replaced, so every earlier keyed hash of this doc means nothing.
//! - **Participant erasure**: the pid is replaced by the pseudonym in the log, changes,
//!   revert records, approvals, versions' authors and the client table, and the turns and
//!   verbs of the changes they made or that were made on their behalf are removed (`turns.rs`,
//!   `verbs.rs`).
//! - **Blob references** (`doc_blob_refs`): recomputed from what's left once the above is done.
//!   A blob no record names any more loses the doc's row (a blob id is a digest of the content)
//!   and its count; the session then removes it if nothing else references it.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use redb::{ReadableTable, WriteTransaction};

use super::blob::PurgedBlob;
use super::history::{
    dec_authored, dec_change, dec_pair, dec_record, enc_authored, enc_change, enc_pair, enc_record,
    enc_stats, stats_in, RevertRecord, CHANGES, REVERTS, REVERT_INDEX, REVERT_STATS,
};
use crate::blob::BlobId;
use crate::elem::Value;

use super::{
    dec_approval, dec_entry_full, dec_meta, dec_version_full, enc_approval, enc_doc_key,
    enc_entry_as, enc_meta, enc_snapshot, enc_sync, enc_version_redacted, ApprovalState, DocId,
    DocStore, EntryBody, EntryEngine, Needles, Neutral, Redaction, Seq, StoreError, SyncState,
    APPROVALS, CLIENTS, DOCS, DOC_KEYS, PENDING, SNAPSHOTS, SYNC, SYNCED, UPDATES, VERSIONS,
};

/// Which records a purge takes whole (by change seq, or by version id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pick {
    None,
    All,
    Range(u64, u64),
    Set(HashSet<u64>),
}

impl Pick {
    pub(crate) fn has(&self, x: u64) -> bool {
        match self {
            Pick::None => false,
            Pick::All => true,
            Pick::Range(a, b) => (*a..=*b).contains(&x),
            Pick::Set(s) => s.contains(&x),
        }
    }
}

/// Elements whose every value in history is redacted whole (`purge --cell`, `--row`): by
/// root, exact keys and key prefixes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ElemPick {
    pub root: String,
    pub keys: Vec<String>,
    pub prefixes: Vec<String>,
}

impl ElemPick {
    pub(crate) fn has(&self, root: &str, key: &str) -> bool {
        root == self.root
            && (self.keys.iter().any(|k| k == key)
                || self.prefixes.iter().any(|p| key.starts_with(p.as_str())))
    }
}

/// A version's redaction of a structured value: root `{root}/{key}` (root names never hold
/// `/`), start 0, the value's byte length.
pub(crate) fn value_redaction(root: &str, key: &str, len: usize) -> Redaction {
    Redaction {
        root: format!("{root}/{key}"),
        start: 0,
        len: len as u64,
    }
}

/// What to purge from one doc.
pub(crate) struct DocPurge<'a> {
    /// The doc's version now: entries up to it are redacted, the snapshot is taken at it.
    pub head: Seq,
    /// The live doc's state, re-encoded (GC on: no deleted content).
    pub state: &'a [u8],
    /// Revert records redacted whole.
    pub changes: Pick,
    /// Versions whose content is redacted whole.
    pub versions: Pick,
    /// Matched in every record not taken whole.
    pub needles: &'a Needles,
    /// The new synced state, when the doc has one.
    pub sync: Option<SyncState>,
    /// The doc's new hash key.
    pub key: [u8; 32],
    /// Participant erasure: `(pid, pseudonym)`.
    pub erase: Option<(&'a str, &'a str)>,
    /// Structured elements whose values are redacted whole everywhere.
    pub elems: Option<ElemPick>,
    /// The roots whose values can name blobs ([`crate::session::Pack::blob_ref_roots`]).
    pub ref_roots: &'static [&'static str],
    /// The blobs the live doc names in them (the re-encoded state, hidden elements included).
    pub live_refs: BTreeSet<BlobId>,
    /// The host's clock: when a blob this purge released lost its last reference.
    pub now: u64,
}

/// What a purge did (metadata only: counts and sizes, never content).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurgeCounts {
    /// Log entries whose update became `redacted {byte length}`.
    pub log_entries: u64,
    /// Versions whose content lost spans (their entries stay).
    pub versions: u64,
    /// Revert-record hunks blanked.
    pub revert_hunks: u64,
    /// Content bytes taken out of versions and revert records.
    pub bytes: u64,
    /// Structured values redacted whole, in versions and revert records.
    pub values: u64,
    /// Rows where participant erasure replaced the pid.
    pub attributions: u64,
    /// Undo and redo batches cleared (every stack of the doc, spec U19).
    pub undo_batches: u64,
    /// Cached read bases dropped.
    pub read_bases: u64,
    /// Tier 0: blob versions purged, blobs removed, conflict copies removed.
    pub blob_versions: u64,
    pub blobs_removed: u64,
    pub conflict_copies: u64,
    /// Tier 0: approval records of the purged blob versions (on-behalf writes). Reached and
    /// kept: they are metadata (agent, person, state, settler, time) and hold no content
    /// or blob id, like the version's entry that stays.
    pub approvals: u64,
    /// Annotations: comment bodies cleared (an annotation purge, or an erased participant's).
    pub comments: u64,
    /// Annotations: anchors that lost their copy of a node's name or the pack's hint (a
    /// version purge, an annotation purge).
    pub anchors: u64,
    /// A native doc's log rows reached and kept: a native row holds no content (the engine's
    /// records do, rewritten by the engine's own purge), so it is counted, never redacted.
    pub native_log_rows: u64,
    /// A pending engine switch's old copy, dropped first (the switch confirmed, in its own
    /// transaction, before the purge's): its rows and their bytes. An erasure reaches every
    /// copy, and the old engine's rows hold content and authors' names. 0 when none was
    /// pending ([`PurgeCounts::old_copy_dropped`]).
    pub old_copy_rows: u64,
    pub old_copy_bytes: u64,
}

impl PurgeCounts {
    /// Whether the purge dropped a pending engine switch's old copy first (the switch is then
    /// confirmed: there is nothing to revert).
    pub fn old_copy_dropped(&self) -> bool {
        self.old_copy_rows > 0
    }
}

/// The plant `native-rows-redacted` (a native build's test plant; never otherwise).
#[cfg(feature = "native")]
fn native_rows_redacted() -> bool {
    super::native::planted(super::native::NativePlant::NativeRowsRedacted)
}

/// Without the native engine: never planted.
#[cfg(not(feature = "native"))]
fn native_rows_redacted() -> bool {
    false
}

/// The plant `native-snapshot-written` (a native build's test plant; never otherwise).
#[cfg(feature = "native")]
fn native_snapshot_written() -> bool {
    super::native::planted(super::native::NativePlant::NativeSnapshotWritten)
}

/// Without the native engine: never planted.
#[cfg(not(feature = "native"))]
fn native_snapshot_written() -> bool {
    false
}

/// Replace `pid` by the pseudonym in `s`; returns whether it did.
fn rename(s: &mut String, erase: Option<(&str, &str)>) -> bool {
    match erase {
        Some((pid, ps)) if s == pid => {
            *s = ps.to_owned();
            true
        }
        _ => false,
    }
}

fn rename_opt(s: &mut Option<String>, erase: Option<(&str, &str)>) -> bool {
    s.as_mut().is_some_and(|s| rename(s, erase))
}

/// Cut the `spans` (in `text`'s own coordinates, sorted, disjoint) out of `text`; add them,
/// in original coordinates, to `red` (this root's earlier redactions, original coordinates,
/// sorted). Returns the new text.
fn cut(text: &str, spans: &[Range<usize>], root: &str, red: &mut Vec<Redaction>) -> String {
    let mut gaps: Vec<(u64, u64)> = red
        .iter()
        .filter(|r| r.root == root)
        .map(|r| (r.start, r.len))
        .collect();
    gaps.sort_unstable();
    // a position of the cut text in original coordinates: past every gap at or before it
    // (`incl`), or strictly before it (an end)
    let orig = |x: usize, incl: bool| -> u64 {
        let mut o = x as u64;
        for &(s, l) in &gaps {
            if s < o || (incl && s == o) {
                o += l;
            } else {
                break;
            }
        }
        o
    };
    let mut new: Vec<(u64, u64)> = gaps.clone();
    for sp in spans {
        let (s, e) = (orig(sp.start, true), orig(sp.end, false));
        new.push((s, e.saturating_sub(s)));
    }
    new.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (s, l) in new {
        match merged.last_mut() {
            Some((ms, ml)) if s <= *ms + *ml => *ml = (*ml).max(s + l - *ms),
            _ => merged.push((s, l)),
        }
    }
    red.retain(|r| r.root != root);
    red.extend(merged.into_iter().map(|(start, len)| Redaction {
        root: root.to_owned(),
        start,
        len,
    }));
    red.sort_by(|a, b| (&a.root, a.start).cmp(&(&b.root, b.start)));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for sp in spans {
        out.push_str(&text[at..sp.start]);
        at = sp.end;
    }
    out.push_str(&text[at..]);
    out
}

impl DocStore {
    /// Purge doc `id` as `p` says, in one durable transaction (module docs). Also returns the
    /// blobs no record of the doc names any more, with the references each still has.
    pub(crate) fn purge_doc(
        &self,
        id: DocId,
        p: &DocPurge<'_>,
    ) -> Result<(PurgeCounts, Vec<PurgedBlob>), StoreError> {
        // a full barrier (grouped commits, `group.rs`)
        let w = self.begin_barrier("purge")?;
        let c = purge_in(&w, id, p)?;
        let released = super::blob_refs::recompute_in(&w, id, p.ref_roots, &p.live_refs, p.now)?;
        w.commit()?;
        Ok((c, released))
    }
}

/// The purge's kit rows in `w` (module docs). A native doc's log rows are counted, never
/// redacted, and it gets no state snapshot: its content is the engine's records, which its
/// purge rewrites in the same transaction (`native_purge.rs`).
pub(super) fn purge_in(
    w: &WriteTransaction,
    id: DocId,
    p: &DocPurge<'_>,
) -> Result<PurgeCounts, StoreError> {
    let mut c = PurgeCounts::default();
    let er = p.erase;
    let mut meta = {
        let docs = w.open_table(DOCS)?;
        let m = docs.get(id)?.ok_or(StoreError::NoDoc(id))?;
        dec_meta(m.value())?
    };
    // another engine's doc: its rows aren't all this build's to reach (v0.10.1)
    let engine = EntryEngine::of(&meta)?;
    // the log: metadata only from here on
    {
        let mut t = w.open_table(UPDATES)?;
        let rows: Vec<(Seq, Vec<u8>)> = t
            .range((id, 0)..=(id, p.head))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (seq, b) in rows {
            let (mut e, red) = dec_entry_full(&b)?;
            // every entry is of the doc's engine (as at load)
            engine.check(&e.body)?;
            let native = matches!(e.body, EntryBody::Native(_));
            // a native row holds no content: counted and kept as it is
            let counted = native && !native_rows_redacted();
            let mut changed = !counted && red.is_none();
            if counted {
                c.native_log_rows += 1;
            } else if changed {
                c.log_entries += 1;
            }
            let n = (!native).then(|| red.unwrap_or(e.body.yrs_len()));
            if rename(&mut e.author, er) | rename_opt(&mut e.on_behalf_of, er) {
                c.attributions += 1;
                changed = true;
            }
            if changed {
                t.insert((id, seq), enc_entry_as(&e, n).as_slice())?;
            }
        }
    }
    if engine != EntryEngine::Native || native_snapshot_written() {
        w.open_table(SNAPSHOTS)?
            .insert(id, enc_snapshot(p.head, p.state).as_slice())?;
    }
    // versions
    {
        let mut t = w.open_table(VERSIONS)?;
        let rows: Vec<(u64, Vec<u8>)> = t
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (vid, b) in rows {
            let (mut v, mut red) = dec_version_full(&b)?;
            let whole = p.versions.has(vid);
            let mut cut_any = false;
            for (root, val) in &mut v.content {
                let text = match val {
                    Neutral::Text(text) => text,
                    Neutral::List(items) => {
                        for (k, x) in items.iter_mut() {
                            cut_any |=
                                redact_value(p, whole, root, k.as_str(), x, &mut red, &mut c);
                        }
                        continue;
                    }
                    Neutral::Map(m) => {
                        for (k, x) in m.iter_mut() {
                            cut_any |= redact_value(p, whole, root, k, x, &mut red, &mut c);
                        }
                        continue;
                    }
                };
                let spans: Vec<Range<usize>> = if whole {
                    if text.is_empty() {
                        Vec::new()
                    } else {
                        std::iter::once(0..text.len()).collect()
                    }
                } else {
                    p.needles.text_spans(text)
                };
                if spans.is_empty() {
                    continue;
                }
                c.bytes += spans.iter().map(|s| (s.end - s.start) as u64).sum::<u64>();
                *text = cut(text, &spans, root, &mut red);
                cut_any = true;
            }
            let mut renamed = false;
            for a in &mut v.authors {
                renamed |= rename(a, er);
            }
            if renamed {
                // two authors may now be one pseudonym: keep the list a set
                let mut seen = HashSet::new();
                v.authors.retain(|a| seen.insert(a.clone()));
                c.attributions += 1;
            }
            if cut_any {
                c.versions += 1;
            }
            if cut_any || renamed {
                t.insert((id, vid), enc_version_redacted(&v, &red).as_slice())?;
            }
        }
    }
    // revert records, their index sizes and the doc's totals
    {
        let pending: HashSet<Seq> = {
            let t = w.open_table(APPROVALS)?;
            let mut s = HashSet::new();
            for kv in t.range((id, 0)..=(id, u64::MAX))? {
                let (k, v) = kv?;
                if dec_approval(v.value())?.state == ApprovalState::Pending {
                    s.insert(k.value().1);
                }
            }
            s
        };
        let mut rt = w.open_table(REVERTS)?;
        let mut it = w.open_table(REVERT_INDEX)?;
        let mut st = w.open_table(REVERT_STATS)?;
        let mut stats = stats_in(&st, id)?;
        let rows: Vec<(Seq, Vec<u8>)> = rt
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (seq, b) in rows {
            let mut rec = dec_record(&b)?;
            let whole = p.changes.has(seq);
            let mut changed = false;
            for h in rec.roots.iter_mut().flat_map(|r| r.hunks.iter_mut()) {
                if h.redacted {
                    continue;
                }
                let hit = whole
                    || p.needles.hits(h.insert.as_bytes())
                    || p.needles.hits(h.deleted.as_bytes());
                if hit {
                    c.bytes += (h.insert.len() + h.deleted.len()) as u64;
                    c.revert_hunks += 1;
                    h.insert.clear();
                    h.deleted.clear();
                    h.redacted = true;
                    changed = true;
                }
            }
            for root in rec.elems.iter_mut() {
                for o in root.ops.iter_mut() {
                    if o.redacted {
                        continue;
                    }
                    let held = [&o.value_before, &o.value_after];
                    let hit = whole
                        || p.elems.as_ref().is_some_and(|e| e.has(&root.root, &o.key))
                        || held.iter().any(
                            |v| matches!(v, Some(Value::Str(s)) if p.needles.hits(s.as_bytes())),
                        );
                    if !hit {
                        continue;
                    }
                    for v in [&mut o.value_before, &mut o.value_after] {
                        if let Some(Value::Str(s)) = v {
                            c.bytes += s.len() as u64;
                            s.clear();
                        }
                    }
                    o.redacted = true;
                    c.values += 1;
                    changed = true;
                }
            }
            if rename(&mut rec.author, er) | rename_opt(&mut rec.on_behalf_of, er) {
                c.attributions += 1;
                changed = true;
            }
            if !changed {
                continue;
            }
            let nb = enc_record(&rec)?;
            let (old, new) = (b.len() as u64, nb.len() as u64);
            rt.insert((id, seq), nb.as_slice())?;
            let at = it
                .get((id, seq))?
                .map(|v| dec_pair(v.value()))
                .transpose()?
                .map_or(rec.at_ms, |x| x.0);
            it.insert((id, seq), enc_pair(at, new).as_slice())?;
            stats.bytes = stats.bytes.saturating_sub(old) + new;
            if pending.contains(&seq) {
                stats.pending_bytes = stats.pending_bytes.saturating_sub(old) + new;
            }
        }
        st.insert(id, enc_stats(&stats).as_slice())?;
    }
    redact_authored(w, id, p)?;
    if let Some((pid, ps)) = er {
        // the turns of the erased participant's changes (and of those made on their behalf)
        // go: a turn links changes into one agent run. Their verbs go with them, on the same
        // terms. Found before the summaries are renamed
        let theirs = super::turns::changes_of(w, id, pid)?;
        super::turns::erase_in(w, super::turns::CHANGE_TURNS, id, &theirs)?;
        super::turns::remove_in(w, super::verbs::CHANGE_VERBS, id, &theirs)?;
        c.attributions += rename_rows(w, id, er)?;
        // the live log of an earlier demotion (a doc demoted, then promoted again)
        c.attributions += super::demoted::erase_in(w, id, pid, ps)?;
    }
    // comment threads a promoted doc kept from tier 0 (v0.9.2 keeps the doc id): bodies and
    // anchor copies the needles match, the erasure, and a whole-history purge's anchor copies
    {
        let a = super::annot::text_doc_purge(w, id, p.needles, er, p.versions == Pick::All)?;
        c.comments += a.comments;
        c.anchors += a.anchors;
        c.attributions += a.attributions;
    }
    // the sync table
    {
        let mut t = w.open_table(SYNC)?;
        t.remove((id, PENDING))?;
        match &p.sync {
            Some(s) => {
                t.insert((id, SYNCED), enc_sync(s).as_slice())?;
            }
            None => {
                t.remove((id, SYNCED))?;
            }
        }
    }
    meta.synced_hash = p
        .sync
        .as_ref()
        .map(|s| s.hash.clone())
        .filter(|h| !h.is_empty());
    if let Some(s) = &p.sync {
        meta.synced_seq = s.seq;
    }
    w.open_table(DOCS)?.insert(id, enc_meta(&meta).as_slice())?;
    w.open_table(DOC_KEYS)?
        .insert(id, enc_doc_key(&p.key).as_slice())?;
    Ok(c)
}

/// Redact one structured value of a version whole if `whole` (the version is targeted), its
/// element is picked, or a needle matches it: emptied, with its [`value_redaction`] (unless
/// an earlier purge already redacted it). Returns whether it did.
fn redact_value(
    p: &DocPurge<'_>,
    whole: bool,
    root: &str,
    key: &str,
    x: &mut Value,
    red: &mut Vec<Redaction>,
    c: &mut PurgeCounts,
) -> bool {
    let Value::Str(s) = x else {
        return false;
    };
    if s.is_empty() {
        return false;
    }
    let hit =
        whole || p.elems.as_ref().is_some_and(|e| e.has(root, key)) || p.needles.hits(s.as_bytes());
    if !hit {
        return false;
    }
    let r = value_redaction(root, key, s.len());
    if !red.iter().any(|x| x.root == r.root) {
        red.push(r);
        red.sort_by(|a, b| (&a.root, a.start).cmp(&(&b.root, b.start)));
    }
    c.bytes += s.len() as u64;
    c.values += 1;
    s.clear();
    true
}

/// The authored hunks (v0.9.7) of the doc's widened changes, after their records were
/// redacted above: an authored hunk lies inside one hunk of its record (D1 only widens and
/// coalesces), so it is blanked when that hunk is redacted, when its own insert hits a
/// needle, when its change is taken whole, or when no unredacted record hunk of its root
/// holds it (never expected; the safe side). A row whose record is gone (never expected:
/// they leave the window together) is deleted.
fn redact_authored(w: &WriteTransaction, id: DocId, p: &DocPurge<'_>) -> Result<(), StoreError> {
    let Some(mut at) = super::history::authored_table(w)? else {
        return Ok(()); // no widened change ever: nothing to blank (the table stays absent)
    };
    let rt = w.open_table(REVERTS)?;
    let rows: Vec<(Seq, Vec<u8>)> = at
        .range((id, 0)..=(id, u64::MAX))?
        .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
        .collect::<Result<_, _>>()?;
    for (seq, b) in rows {
        let Some(rec) = rt
            .get((id, seq))?
            .map(|v| dec_record(v.value()))
            .transpose()?
        else {
            at.remove((id, seq))?;
            continue;
        };
        let whole = p.changes.has(seq);
        let mut roots = dec_authored(&b)?;
        let mut changed = false;
        for (root, hunks) in &mut roots {
            for h in hunks.iter_mut().filter(|h| !h.insert.is_empty()) {
                if whole
                    || p.needles.hits(h.insert.as_bytes())
                    || !kept_by(&rec, root, h.start as u64, h.end as u64)
                {
                    h.insert.clear();
                    changed = true;
                }
            }
        }
        if changed {
            at.insert((id, seq), enc_authored(&roots).as_slice())?;
        }
    }
    Ok(())
}

/// Whether an unredacted hunk of `rec`'s root `root` holds `start..end`.
pub(super) fn kept_by(rec: &RevertRecord, root: &str, start: u64, end: u64) -> bool {
    rec.roots
        .iter()
        .filter(|r| r.root == root)
        .flat_map(|r| &r.hunks)
        .any(|h| !h.redacted && h.start <= start && end <= h.end)
}

/// Participant erasure in the tables without content: change summaries, approvals and the
/// client table. Returns the rows changed.
fn rename_rows(
    w: &WriteTransaction,
    id: DocId,
    er: Option<(&str, &str)>,
) -> Result<u64, StoreError> {
    let mut n = 0;
    {
        let mut t = w.open_table(CHANGES)?;
        let rows: Vec<(Seq, Vec<u8>)> = t
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (seq, b) in rows {
            let (mut info, shape) = dec_change(seq, &b, true)?;
            if rename(&mut info.author, er) | rename_opt(&mut info.on_behalf_of, er) {
                t.insert((id, seq), enc_change(&info, &shape).as_slice())?;
                n += 1;
            }
        }
    }
    {
        let mut t = w.open_table(APPROVALS)?;
        let rows: Vec<(Seq, Vec<u8>)> = t
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (seq, b) in rows {
            let mut a = dec_approval(&b)?;
            if rename(&mut a.author, er)
                | rename(&mut a.on_behalf_of, er)
                | rename_opt(&mut a.by, er)
            {
                t.insert((id, seq), enc_approval(&a).as_slice())?;
                n += 1;
            }
        }
    }
    {
        let mut t = w.open_table(CLIENTS)?;
        let rows: Vec<(u64, String)> = t
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_owned())))
            .collect::<Result<_, _>>()?;
        for (client, mut pid) in rows {
            if rename(&mut pid, er) {
                t.insert((id, client), pid.as_str())?;
                n += 1;
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // one span each
    fn cut_keeps_original_coordinates_across_purges() {
        let mut red = Vec::new();
        let t0 = "aaaSECRETbbbOTHERccc";
        // first purge: SECRET (3..9)
        let t1 = cut(t0, &[3..9], "r", &mut red);
        assert_eq!(t1, "aaabbbOTHERccc");
        assert_eq!((red[0].start, red[0].len), (3, 6));
        // second purge: OTHER, at 6..11 in the cut text, 12..17 originally
        let t2 = cut(&t1, &[6..11], "r", &mut red);
        assert_eq!(t2, "aaabbbccc");
        assert_eq!(
            red.iter().map(|r| (r.start, r.len)).collect::<Vec<_>>(),
            vec![(3, 6), (12, 5)]
        );
        // a span across an earlier gap merges with it
        let t3 = cut(&t2, &[2..4], "r", &mut red);
        assert_eq!(t3, "aabbccc");
        assert_eq!(
            red.iter().map(|r| (r.start, r.len)).collect::<Vec<_>>(),
            vec![(2, 8), (12, 5)]
        );
    }
}
