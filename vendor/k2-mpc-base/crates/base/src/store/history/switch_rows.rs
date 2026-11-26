//! Switching a doc's engine (the standard engine and the native engine, a Beta): the rows
//! blame and revert read for one doc, whole, as data ([`BlameRows`]), and the store's own
//! encoders for the rows a switch writes back ([`EncodedRows`]).
//!
//! The re-mint (`session/live/remint.rs`) rebuilds a doc's live text on the other engine. Its
//! input is the doc and these rows, read from the store ([`DocStore::blame_rows`]) or, for the
//! old copy a revert puts back, decoded from the rows the switch parked
//! ([`BlameRows::from_table_rows`]: each row as its table's name, its key's bytes and its
//! value's bytes, exactly as the table holds them). Both read through the same per-row decoders,
//! so a doc's rows read the same either way. Its output is [`BlameRows`] again (the target's
//! rows), which [`BlameRows::encode`] turns into each table's keys and value bytes, encoded by
//! the store's own encoders, for the store layer to write as they are.
//!
//! The tables: `change_clocks` (blame's index from a character to its change), `provenance`
//! (the root each restored run restores), `clients` (each client's owner), `reverts`,
//! `revert_index` and `revert_stats` (the revert window), and `approvals` (read only, for which
//! records the window's totals count as pending: an on-behalf change not yet approved or
//! declined, as [`super::put_changes`] and [`super::settle_pending`] count them).

// read and written by the re-mint's rows here and by the store layer's switch
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, BTreeSet};

use redb::{TableHandle, Value};

use super::super::{
    dec_approval, ApprovalState, DocId, DocStore, Seq, StoreError, APPROVALS, CLIENTS,
};
use super::{
    dec_pair, dec_prov, dec_record, dec_stats, enc_pair, enc_prov, enc_record, enc_stats, stats_in,
    ProvRow, RevertRecord, RevertStats, SpanOf, CHANGE_CLOCKS, PROVENANCE, REVERTS, REVERT_INDEX,
    REVERT_STATS,
};
use crate::doc::ClientId;

/// One doc's rows that blame and revert read, as data (module docs). Clocks are in the doc's
/// engine's units ([`crate::engine::Units`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BlameRows {
    /// `change_clocks`: `(client, first clock)` → `(end clock, change)`.
    pub spans: BTreeMap<(ClientId, u64), (u64, Seq)>,
    /// `provenance`: `(client, first clock)` → `(end clock, root's (client, first clock))`.
    pub prov: BTreeMap<(ClientId, u64), (u64, (ClientId, u64))>,
    /// `clients`: client → its owner's pid.
    pub owners: BTreeMap<ClientId, String>,
    /// `reverts`: change → its revert record.
    pub records: BTreeMap<Seq, RevertRecord>,
    /// `revert_index`: change → `(at_ms, the record's encoded bytes)`.
    pub index: BTreeMap<Seq, (u64, u64)>,
    /// `revert_stats`: the window's totals.
    pub stats: RevertStats,
    /// The records the totals count as pending (on behalf of a person, not yet approved or
    /// declined).
    pub pending: BTreeSet<Seq>,
}

/// The rows of [`BlameRows`] as each table holds them, keys with the doc's id, values encoded
/// by the store's own encoders ([`BlameRows::encode`]): what the store layer writes as is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EncodedRows {
    pub change_clocks: Vec<((u64, u64, u64), Vec<u8>)>,
    pub provenance: Vec<((u64, u64, u64), Vec<u8>)>,
    pub clients: Vec<((u64, u64), String)>,
    pub reverts: Vec<((u64, u64), Vec<u8>)>,
    pub revert_index: Vec<((u64, u64), Vec<u8>)>,
    /// `revert_stats`, keyed by the doc's id.
    pub revert_stats: Vec<u8>,
}

impl BlameRows {
    /// The change whose clock span covers `client`'s clock `clock`, if a row records one.
    pub(crate) fn change_at(&self, client: ClientId, clock: u64) -> Option<Seq> {
        self.spans
            .range(..=(client, clock))
            .next_back()
            .filter(|((c, s), (e, _))| *c == client && *s <= clock && clock < *e)
            .map(|(_, (_, seq))| *seq)
    }

    /// The clock spans of `client`'s changes meeting clocks `from..to`, in clock order, as
    /// [`DocStore::clock_spans`] gives them.
    pub(crate) fn spans_meeting(&self, client: ClientId, from: u64, to: u64) -> Vec<SpanOf> {
        meeting(&self.spans, client, from, to)
            .into_iter()
            .map(|(s, (e, seq))| (s, e, seq))
            .collect()
    }

    /// The provenance rows meeting `client`'s clocks `from..to`, in clock order, as
    /// [`DocStore::provenance_rows`] gives them.
    pub(crate) fn prov_meeting(&self, client: ClientId, from: u64, to: u64) -> Vec<ProvRow> {
        meeting(&self.prov, client, from, to)
            .into_iter()
            .map(|(start, (end, root))| ProvRow {
                client,
                start,
                end,
                root,
            })
            .collect()
    }

    /// Doc `id`'s rows from rows as their tables hold them: each `(table, key bytes, value
    /// bytes)`, exactly as the table stores them (a parked row's own bytes). Rows of other
    /// tables and of other docs are skipped. A clock past `max_clock` (the doc's engine's,
    /// [`crate::doc::Doc::max_clock`]) is damage, refused as the store's own reads refuse it.
    pub(crate) fn from_table_rows<'a>(
        id: DocId,
        max_clock: u64,
        rows: impl IntoIterator<Item = (&'a str, &'a [u8], &'a [u8])>,
    ) -> Result<Self, StoreError> {
        let mut out = Self::default();
        let mut approvals = BTreeMap::new();
        for (table, key, value) in rows {
            if table == CHANGE_CLOCKS.name() {
                let k = key_of::<(u64, u64, u64)>(key, "change clocks")?;
                if k.0 == id {
                    out.put_span(k, value, max_clock)?;
                }
            } else if table == PROVENANCE.name() {
                let k = key_of::<(u64, u64, u64)>(key, "provenance row")?;
                if k.0 == id {
                    out.put_prov(k, value, max_clock)?;
                }
            } else if table == CLIENTS.name() {
                let k = key_of::<(u64, u64)>(key, "client owner")?;
                if k.0 == id {
                    let pid = std::str::from_utf8(value)
                        .map_err(|_| StoreError::Corrupt("client owner"))?;
                    out.owners.insert(k.1, pid.to_owned());
                }
            } else if table == REVERTS.name() {
                let k = key_of::<(u64, u64)>(key, "revert record")?;
                if k.0 == id {
                    out.records.insert(k.1, dec_record(value)?);
                }
            } else if table == REVERT_INDEX.name() {
                let k = key_of::<(u64, u64)>(key, "revert index")?;
                if k.0 == id {
                    out.index.insert(k.1, dec_pair(value)?);
                }
            } else if table == REVERT_STATS.name() {
                if key_of::<u64>(key, "revert stats")? == id {
                    out.stats = dec_stats(value)?;
                }
            } else if table == APPROVALS.name() {
                let k = key_of::<(u64, u64)>(key, "approval")?;
                if k.0 == id {
                    approvals.insert(k.1, dec_approval(value)?.state);
                }
            }
        }
        out.pending = pending_of(&out.records, &approvals);
        Ok(out)
    }

    /// These rows, keyed by doc `id`, their values encoded by the store's own encoders. Fails
    /// only on a revert record whose root runs don't fit a u32 (refused at encode, never cut short).
    pub(crate) fn encode(&self, id: DocId) -> Result<EncodedRows, StoreError> {
        let mut out = EncodedRows {
            change_clocks: self
                .spans
                .iter()
                .filter(|(k, v)| v.0 > k.1)
                .map(|(&(c, s), &(e, seq))| ((id, c, s), enc_pair(e, seq).to_vec()))
                .collect(),
            provenance: self
                .prov
                .iter()
                .filter(|(k, v)| v.0 > k.1)
                .map(|(&(c, s), &(e, root))| ((id, c, s), enc_prov(e, root).to_vec()))
                .collect(),
            clients: self
                .owners
                .iter()
                .map(|(&c, pid)| ((id, c), pid.clone()))
                .collect(),
            revert_stats: enc_stats(&self.stats),
            ..EncodedRows::default()
        };
        for (&seq, rec) in &self.records {
            out.reverts.push(((id, seq), enc_record(rec)?));
        }
        for (&seq, &(at, n)) in &self.index {
            out.revert_index.push(((id, seq), enc_pair(at, n).to_vec()));
        }
        Ok(out)
    }

    /// Record `rec`'s encoded bytes, as `revert_index` and the window's totals count them.
    pub(crate) fn record_bytes(rec: &RevertRecord) -> Result<u64, StoreError> {
        Ok(enc_record(rec)?.len() as u64)
    }

    fn put_span(
        &mut self,
        k: (u64, u64, u64),
        value: &[u8],
        max_clock: u64,
    ) -> Result<(), StoreError> {
        let (end, seq) = dec_pair(value)?;
        if k.2 > max_clock || end > max_clock {
            return Err(StoreError::Corrupt("change clocks"));
        }
        self.spans.insert((k.1, k.2), (end, seq));
        Ok(())
    }

    fn put_prov(
        &mut self,
        k: (u64, u64, u64),
        value: &[u8],
        max_clock: u64,
    ) -> Result<(), StoreError> {
        let (end, root) = dec_prov(value)?;
        if k.2 > max_clock || end > max_clock || root.1 > max_clock {
            return Err(StoreError::Corrupt("provenance row"));
        }
        self.prov.insert((k.1, k.2), (end, root));
        Ok(())
    }
}

/// The entries of `map` (keyed `(client, first clock)`, valued `(end clock, ..)`) meeting
/// `client`'s clocks `from..to`, in clock order: the one starting at or before `from` that
/// reaches into it, then every one starting inside.
fn meeting<V: Copy>(
    map: &BTreeMap<(ClientId, u64), (u64, V)>,
    client: ClientId,
    from: u64,
    to: u64,
) -> Vec<(u64, (u64, V))> {
    if to <= from {
        return Vec::new();
    }
    let first = map
        .range((client, 0)..=(client, from))
        .next_back()
        .filter(|(_, (e, _))| *e > from);
    let later = map.range((client, from + 1)..(client, to));
    first
        .into_iter()
        .chain(later)
        .map(|(&(_, s), &v)| (s, v))
        .collect()
}

/// A key's bytes as its table holds them, decoded; bytes of another width are damage.
fn key_of<'b, K: Value + 'static>(
    b: &'b [u8],
    what: &'static str,
) -> Result<K::SelfType<'b>, StoreError> {
    if K::fixed_width().is_some_and(|w| w != b.len()) {
        return Err(StoreError::Corrupt(what));
    }
    Ok(K::from_bytes(b))
}

/// The records the window's totals count as pending: on behalf of a person, and not approved
/// or declined (no approval row, or a pending one).
fn pending_of(
    records: &BTreeMap<Seq, RevertRecord>,
    approvals: &BTreeMap<Seq, ApprovalState>,
) -> BTreeSet<Seq> {
    records
        .iter()
        .filter(|(seq, r)| {
            r.on_behalf_of.is_some()
                && approvals
                    .get(seq)
                    .map_or(true, |s| *s == ApprovalState::Pending)
        })
        .map(|(seq, _)| *seq)
        .collect()
}

impl DocStore {
    /// The rows blame and revert read for doc `id`'s old copy, the rows a switch parked
    /// (`parked`): its clocks, provenance and revert window as parked, with the doc's client
    /// owners and approvals as committed (kept tables a switch only adds to). `max_clock` as
    /// [`BlameRows::from_table_rows`], the old copy's engine's.
    pub(crate) fn old_copy_rows(
        &self,
        id: DocId,
        max_clock: u64,
        parked: &[super::super::SwitchRow],
    ) -> Result<BlameRows, StoreError> {
        use super::super::RowKey;
        fn bytes<K: Value + 'static>(k: &K::SelfType<'_>) -> Vec<u8> {
            let b = K::as_bytes(k);
            let s: &[u8] = b.as_ref();
            s.to_vec()
        }
        let mut rows: Vec<(&str, Vec<u8>, Vec<u8>)> = Vec::new();
        for r in parked {
            let key = match r.key {
                RowKey::One => bytes::<u64>(&id),
                RowKey::Pair(n) => bytes::<(u64, u64)>(&(id, n)),
                RowKey::Slot(n) => bytes::<(u64, u8)>(&(id, n)),
                RowKey::Clock(a, b) => bytes::<(u64, u64, u64)>(&(id, a, b)),
            };
            rows.push((r.table, key, r.value.clone()));
        }
        let r = self.begin_read()?;
        for kv in r.open_table(CLIENTS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            let key = bytes::<(u64, u64)>(&k.value());
            rows.push(("clients", key, v.value().as_bytes().to_vec()));
        }
        for kv in r.open_table(APPROVALS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            let key = bytes::<(u64, u64)>(&k.value());
            rows.push(("approvals", key, v.value().to_vec()));
        }
        drop(r);
        BlameRows::from_table_rows(
            id,
            max_clock,
            rows.iter()
                .map(|(t, k, v)| (*t, k.as_slice(), v.as_slice())),
        )
    }

    /// Doc `id`'s rows that blame and revert read, whole, in one read transaction
    /// ([`BlameRows`]; `max_clock` as [`BlameRows::from_table_rows`]).
    pub(crate) fn blame_rows(&self, id: DocId, max_clock: u64) -> Result<BlameRows, StoreError> {
        let r = self.begin_read()?;
        let mut out = BlameRows::default();
        for kv in r
            .open_table(CHANGE_CLOCKS)?
            .range((id, 0, 0)..=(id, u64::MAX, u64::MAX))?
        {
            let (k, v) = kv?;
            out.put_span(k.value(), v.value(), max_clock)?;
        }
        for kv in r
            .open_table(PROVENANCE)?
            .range((id, 0, 0)..=(id, u64::MAX, u64::MAX))?
        {
            let (k, v) = kv?;
            out.put_prov(k.value(), v.value(), max_clock)?;
        }
        for kv in r.open_table(CLIENTS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            out.owners.insert(k.value().1, v.value().to_owned());
        }
        for kv in r.open_table(REVERTS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            out.records.insert(k.value().1, dec_record(v.value())?);
        }
        for kv in r
            .open_table(REVERT_INDEX)?
            .range((id, 0)..=(id, u64::MAX))?
        {
            let (k, v) = kv?;
            out.index.insert(k.value().1, dec_pair(v.value())?);
        }
        out.stats = stats_in(&r.open_table(REVERT_STATS)?, id)?;
        let mut approvals = BTreeMap::new();
        for kv in r.open_table(APPROVALS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            approvals.insert(k.value().1, dec_approval(v.value())?.state);
        }
        out.pending = pending_of(&out.records, &approvals);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clock-keyed table's key as the table stores it.
    fn key_bytes(k: &(u64, u64, u64)) -> Vec<u8> {
        let b = <(u64, u64, u64) as Value>::as_bytes(k);
        let s: &[u8] = b.as_ref();
        s.to_vec()
    }

    /// A doc's rows read from the store and decoded from their tables' own bytes are the same
    /// rows; their encoding is the store's (each encoded row decodes back to the row), and a
    /// lookup meets the spans the store's own lookups meet.
    #[test]
    fn blame_rows_read_decode_and_encode_alike() {
        let dir = std::env::temp_dir().join(format!("k2mb-blame-rows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = DocStore::open(dir.join("docs.redb")).unwrap();
        let id = 7;
        store
            .plant_clock_rows_for_tests(
                id,
                &[(5, 0, 3, 1), (5, 3, 9, 2), (6, 0, 4, 3)],
                &[(6, 0, 2, (5, 4))],
            )
            .unwrap();
        let read = store.blame_rows(id, u64::from(u32::MAX)).unwrap();
        assert_eq!(read.spans.len(), 3, "row: the spans were read");
        assert_eq!(read.change_at(5, 4), Some(2));
        assert_eq!(read.change_at(5, 9), None);
        assert_eq!(read.change_at(6, 3), Some(3));
        assert_eq!(
            read.spans_meeting(5, 2, 4),
            store
                .clock_spans(id, &[(5, 2, 4)], u64::from(u32::MAX))
                .unwrap()[0],
            "row: the spans meeting a range are the store's"
        );
        assert_eq!(
            read.prov_meeting(6, 1, 2),
            store
                .provenance_rows(id, &[(6, 1, 2)], u64::from(u32::MAX))
                .unwrap()[0]
        );
        let enc = read.encode(id).unwrap();
        let rows: Vec<(&str, Vec<u8>, &[u8])> = enc
            .change_clocks
            .iter()
            .map(|(k, v)| (CHANGE_CLOCKS.name(), key_bytes(k), v.as_slice()))
            .chain(
                enc.provenance
                    .iter()
                    .map(|(k, v)| (PROVENANCE.name(), key_bytes(k), v.as_slice())),
            )
            .collect();
        let decoded = BlameRows::from_table_rows(
            id,
            u64::from(u32::MAX),
            rows.iter().map(|(t, k, v)| (*t, k.as_slice(), *v)),
        )
        .unwrap();
        assert_eq!(
            (decoded.spans, decoded.prov),
            (read.spans.clone(), read.prov.clone()),
            "row: rows decoded from their own bytes are the rows read"
        );
        // a clock past the engine's bound is damage
        assert!(matches!(
            store.blame_rows(id, 3),
            Err(StoreError::Corrupt("change clocks"))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
