//! A native doc's engine store: the native engine's records, exactly as the engine gave them,
//! one sequence per doc and generation.
//!
//! - [`NATIVE_RECORDS`]: `(doc, generation, index)` → the record's bytes. Record 0 is the
//!   engine's header record (`Engine::header_record`); then every record the engine returns, in
//!   the order it returns them (a change's record, an S record, ...). Never chunked, never
//!   re-encoded: each record is one row, byte for byte at its index.
//! - [`NATIVE_GENS`]: `doc` → the doc's current generation: its number, how many records it
//!   holds and their bytes (so a record source's lengths are O(1)), the apply position its
//!   checkpoint stands for, and the writer's engine config (opaque here: the native adapter's
//!   encoding of the limits and the compaction switch the records were written under, which
//!   their load must use).
//! - A doc's first generation is generation 0, written whole with its first records
//!   ([`super::DocStore::put_native_store`]); a cut writes the next one and drops the old one's
//!   rows in one transaction (`native_cut.rs`).
//! - The first native doc's transaction stamps the store format 8 with
//!   [`super::FEATURE_NATIVE`] (`features.rs`), never lowered. A store with the bit and one
//!   with engine records must be the same store: the open checks both ways
//!   ([`check_native`]).
//!
//! Both tables are in [`super::DOC_TABLES`], so a doc's delete and a store rewrite reach them as
//! every other per-doc table. Only a build with the native engine writes them. A build without
//! it opens a store holding them (its open checks the bit against their rows, `check_held`),
//! copies them byte for byte on a rewrite, and refuses each native doc on its own
//! ([`super::StoreError::NativeEngineMissing`]): it never reads, changes or deletes them. The
//! delete that removes the store's last engine store clears the bit (`features.rs`).

use redb::TableDefinition;

#[cfg(feature = "native")]
use redb::ReadableTable;

#[cfg(feature = "native")]
use super::{DocId, StoreError};

/// `(doc, generation, index)` → a record of the doc's engine store.
pub(super) const NATIVE_RECORDS: TableDefinition<(u64, u64, u64), &[u8]> =
    TableDefinition::new("native_records");

/// A store nonce → the doc whose engine store's record 0 holds it: every nonce this store's
/// engine stores were made with, kept after the doc's delete, so a nonce is never used twice
/// in one store. Shared (not keyed by doc).
pub(super) const NATIVE_NONCES: TableDefinition<&[u8], u64> = TableDefinition::new("native_nonces");

/// `doc` → its current generation ([`NativeGen`]).
pub(super) const NATIVE_GENS: TableDefinition<u64, &[u8]> = TableDefinition::new("native_gens");

/// A native doc's current generation, as [`NATIVE_GENS`] holds it.
#[cfg(feature = "native")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeGen {
    /// The generation's number (0 for a new doc's records).
    pub gen: u64,
    /// How many records it holds (record 0, the header, included).
    pub count: u64,
    /// Their bytes, summed.
    pub bytes: u64,
    /// The apply position the generation's checkpoint stands for (its cut's position): the
    /// changes up to it are folded into the checkpoint, and the records after it are the
    /// changes since. 0 for a generation whose cut held no change.
    pub base: u64,
    /// How many of its records its first write held (its cut's: record 0, the header, the
    /// checkpoint and its parts, the S record the cut keeps, any record the cut sealed again):
    /// records `0..cut_count`; the records after them are the tail, written since.
    pub cut_count: u64,
    /// The bytes of those records, summed: the checkpoint's size, as the cut cadence reads it.
    /// The tail's bytes are [`NativeGen::bytes`] less these.
    pub cut_bytes: u64,
    /// The writer's engine config: the native adapter's encoding, opaque here.
    pub writer: Vec<u8>,
}

/// A live instance's hold on a native doc of a store: every record source over the doc's
/// engine store holds the doc's one mark ([`super::DocStore::hold_native`]), and a copy of a
/// source shares it, so the mark's holders are the live instances (and copies of their records)
/// holding the doc open. A native doc's purge counts them (`native_purge.rs`).
#[cfg(feature = "native")]
#[derive(Debug)]
pub(crate) struct OpenMark {
    _held: (),
}

/// The native docs live instances hold open: each doc's [`OpenMark`], kept weak, so the last
/// holder's drop closes the doc.
#[cfg(feature = "native")]
pub(super) type OpenDocs =
    std::sync::Mutex<std::collections::HashMap<DocId, std::sync::Weak<OpenMark>>>;

/// The row version of [`NATIVE_GENS`]: 4 adds the cut figures (the count and bytes of the records
/// the generation's first write held, [`NativeGen::cut_count`] and [`NativeGen::cut_bytes`]); 3
/// was the first sealed by its MAC ([`GensKey`]); 2 held the generation's base unsealed. A row
/// of another version is refused typed, as damage, before any of its fields is used. No host's
/// store holds a row of any version: the native engine's store was never turned on for hosts,
/// and a kit without the native engine never reads the table (it refuses each native doc on its
/// own, its rows untouched).
#[cfg(feature = "native")]
const GEN_ROW: u8 = 4;

/// The length of a generation row's MAC: HMAC-SHA-256, untruncated, the row's last bytes.
#[cfg(feature = "native")]
pub(crate) const GEN_MAC_BYTES: usize = 32;

/// The kit's log rows of a native doc a load reads, and a cut keeps (`native_cut.rs`): its
/// newest this many. The session's recent authors are as many (`AUTHORS_KEPT`), and the live
/// window's default (`Config::live_window_events`, 1,000) fits in them. A native doc's history
/// and blame read its change rows, never its log rows, so the older ones carry nothing a
/// session reads.
#[cfg(feature = "native")]
pub(crate) const NATIVE_LOG_KEPT: usize = 1024;

/// The key a native doc's generation row is sealed with ([`enc_gen`], [`dec_gen`]): derived
/// from the doc's own keys under a label of its own (`crate::engine::native_gens_key`), never
/// one of the engine's keys. `Debug` prints no byte of it.
#[cfg(feature = "native")]
#[derive(Clone)]
pub(crate) struct GensKey(pub(crate) [u8; 32]);

#[cfg(feature = "native")]
impl std::fmt::Debug for GensKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GensKey { .. }")
    }
}

/// [`dec_gen`]'s refusal of a row whose MAC doesn't verify: damage or an edit, refused before
/// any of its fields is read.
#[cfg(feature = "native")]
pub(crate) const GEN_MAC: &str = "a native generation row's MAC";

/// The load's refusal of a generation whose row names another record count than its rows.
#[cfg(feature = "native")]
pub(crate) const GEN_COUNT: &str = "a native generation row's record count";

/// The load's refusal of a generation whose row names another byte total than its records.
#[cfg(feature = "native")]
pub(crate) const GEN_BYTES: &str = "a native generation row's byte total";

/// The load's refusal of a generation whose row names another record count or byte total for
/// the records its cut wrote than its rows, or a cut past the generation.
#[cfg(feature = "native")]
pub(crate) const GEN_CUT: &str = "a native generation row's cut figures";

/// Test builds only: generation row `body` (its version byte first) sealed for doc `id` under
/// `key`, as [`enc_gen`] seals one: a row of any version.
#[cfg(all(test, feature = "native"))]
pub(crate) fn seal_gen_for_tests(key: &GensKey, id: DocId, mut body: Vec<u8>) -> Vec<u8> {
    use hmac::Mac;
    let mac = gen_mac(key, id, &body).finalize().into_bytes();
    body.extend_from_slice(&mac);
    body
}

/// The MAC of doc `id`'s generation row `body` (every byte before the MAC, its version byte
/// included): HMAC-SHA-256 under `key`, over the doc's id and the body, so a row is bound to
/// its doc.
#[cfg(feature = "native")]
fn gen_mac(key: &GensKey, id: DocId, body: &[u8]) -> hmac::Hmac<sha2::Sha256> {
    use hmac::Mac;
    let mut m = <hmac::Hmac<sha2::Sha256> as Mac>::new_from_slice(&key.0)
        .expect("HMAC takes a key of any length");
    m.update(&id.to_le_bytes());
    m.update(body);
    m
}

/// Doc `id`'s generation row: its fields, then their MAC under `key`.
#[cfg(feature = "native")]
pub(super) fn enc_gen(key: &GensKey, id: DocId, g: &NativeGen) -> Vec<u8> {
    use hmac::Mac;
    let mut w = super::enc::W(Vec::new());
    w.u8(GEN_ROW)
        .u64(g.gen)
        .u64(g.count)
        .u64(g.bytes)
        .u64(g.base)
        .u64(g.cut_count)
        .u64(g.cut_bytes)
        .bytes(&g.writer);
    let mut row = w.0;
    let mac = gen_mac(key, id, &row).finalize().into_bytes();
    row.extend_from_slice(&mac);
    row
}

/// Doc `id`'s generation row, its MAC checked under `key` before any field is read (a
/// mismatch is [`GEN_MAC`] damage, `MPC-E503`), then its version and fields.
#[cfg(feature = "native")]
pub(super) fn dec_gen(key: &GensKey, id: DocId, b: &[u8]) -> Result<NativeGen, StoreError> {
    use hmac::Mac;
    let Some(split) = b.len().checked_sub(GEN_MAC_BYTES) else {
        return Err(StoreError::Corrupt(GEN_MAC));
    };
    let (body, mac) = b.split_at(split);
    if !planted(NativePlant::GensMacUnchecked) && gen_mac(key, id, body).verify_slice(mac).is_err()
    {
        return Err(StoreError::Corrupt(GEN_MAC));
    }
    let mut r = super::enc::R::new(body, "native generation");
    if r.u8()? != GEN_ROW {
        return Err(StoreError::Corrupt("native generation version"));
    }
    let g = NativeGen {
        gen: r.u64()?,
        count: r.u64()?,
        bytes: r.u64()?,
        base: r.u64()?,
        cut_count: r.u64()?,
        cut_bytes: r.u64()?,
        writer: r.bytes()?,
    };
    r.end()?;
    if g.count == 0 {
        return Err(StoreError::Corrupt("a native generation with no header"));
    }
    if g.cut_count == 0 || g.cut_count > g.count || g.cut_bytes > g.bytes {
        return Err(StoreError::Corrupt(GEN_CUT));
    }
    Ok(g)
}

/// [`NATIVE_RECORDS`] as a read transaction opens it.
#[cfg(feature = "native")]
type RecordsTable = redb::ReadOnlyTable<(u64, u64, u64), &'static [u8]>;

/// One read of a native doc's engine store ([`super::DocStore::native_snapshot`]): its current
/// generation row and that generation's records, in one read transaction, so one snapshot of the
/// store (what was committed when it began). A load and a cut read through it: the whole of
/// either is one read transaction, and it sees one generation whole, since a cut committing
/// meanwhile (another instance's: refused while this one holds the doc, `native_cut.rs`) leaves
/// the rows this snapshot reads as they were. Held only for that call: a read transaction kept
/// open keeps the store's later pages from being reused.
#[cfg(feature = "native")]
pub(crate) struct NativeSnapshot<'s> {
    // the table first: it goes before the transaction and its guard
    records: Option<RecordsTable>,
    gen: NativeGen,
    id: DocId,
    _rtx: super::Rtx<'s>,
}

#[cfg(feature = "native")]
impl NativeSnapshot<'_> {
    /// The generation it reads.
    pub(crate) fn gen(&self) -> &NativeGen {
        &self.gen
    }

    /// Record `index` of its generation; `None` past the end, or where the store can't give it
    /// (the engine refuses that typed, never guesses).
    pub(crate) fn record(&self, index: u64) -> Option<Vec<u8>> {
        let t = self.records.as_ref()?;
        let v = t.get((self.id, self.gen.gen, index)).ok().flatten()?;
        Some(v.value().to_vec())
    }
}

/// The open's check of a store's native bit against its engine stores, from a read
/// transaction: a store with the bit holds at least one engine store, a store holding one has
/// the bit, and every engine store's record 0 is the engine's header record (it decodes, by the
/// engine's own decoder, as one header record; the decoder takes only the format it writes, so
/// this also checks the records' format). Refused as damage, before anything reads or writes
/// the store.
#[cfg(feature = "native")]
pub(super) fn check_native(r: &redb::ReadTransaction, bit: bool) -> Result<(), StoreError> {
    let gens = match r.open_table(NATIVE_GENS) {
        Ok(t) => Some(t),
        Err(redb::TableError::TableDoesNotExist(_)) => None,
        Err(e) => return Err(e.into()),
    };
    let mut held = false;
    if let Some(gens) = gens {
        let records = r.open_table(NATIVE_RECORDS)?;
        let nonces = match r.open_table(NATIVE_NONCES) {
            Ok(t) => Some(t),
            Err(redb::TableError::TableDoesNotExist(_)) => None,
            Err(e) => return Err(e.into()),
        };
        for kv in gens.iter()? {
            // the row is sealed with the doc's key, which the open doesn't have: it reads no
            // field of it (the load checks it), and finds the doc's generation by its records
            let (doc, _row) = kv?;
            let doc = doc.value();
            held = true;
            let Some(first) = only_generation(&records, doc)? else {
                return Err(StoreError::Corrupt(NO_HEADER));
            };
            let Some(nonce) = header_nonce(&first) else {
                return Err(StoreError::Corrupt(NO_HEADER));
            };
            if planted(NativePlant::NonceCheckSkipped) {
                continue;
            }
            // the nonce is this doc's in the store's nonce table: another doc's is a reuse
            let owner = match &nonces {
                Some(t) => t.get(nonce.as_slice())?.map(|v| v.value()),
                None => None,
            };
            match owner {
                Some(o) if o == doc => {}
                Some(o) => return Err(StoreError::NonceReused { doc: o }),
                None => return Err(StoreError::Corrupt(NONCE_NOT_LISTED)),
            }
        }
    }
    match (bit, held) {
        (true, false) if !super::features::native_bit_unchecked() => {
            Err(StoreError::NativeWithoutEngine)
        }
        (false, true) if !super::features::native_bit_unchecked() => {
            Err(StoreError::Corrupt(RECORDS_WITHOUT_BIT))
        }
        _ => Ok(()),
    }
}

/// Doc `doc`'s record 0 when its records are one generation's starting at index 0 (a cut
/// drops the old generation in the transaction that writes the new one); `None` otherwise.
/// Two reads, whatever the store holds.
#[cfg(feature = "native")]
fn only_generation(
    records: &impl ReadableTable<(u64, u64, u64), &'static [u8]>,
    doc: DocId,
) -> Result<Option<Vec<u8>>, StoreError> {
    let Some(first) = records
        .range((doc, 0, 0)..=(doc, u64::MAX, u64::MAX))?
        .next()
    else {
        return Ok(None);
    };
    let (k, v) = first?;
    let (_, gen, index) = k.value();
    if index != 0 {
        return Ok(None);
    }
    let bytes = v.value().to_vec();
    if gen < u64::MAX {
        let later = (doc, gen + 1, 0)..=(doc, u64::MAX, u64::MAX);
        if records.range(later)?.next().is_some() {
            return Ok(None);
        }
    }
    Ok(Some(bytes))
}

/// [`check_native`]'s refusal of an engine store whose record 0 isn't the engine's header.
#[cfg(feature = "native")]
pub(crate) const NO_HEADER: &str = "an engine store's first record isn't its header";

/// [`check_native`]'s refusal of an engine store whose nonce the store's nonce table doesn't
/// list.
#[cfg(feature = "native")]
pub(crate) const NONCE_NOT_LISTED: &str =
    "an engine store's nonce isn't in the store's nonce table";

/// The open's refusal of engine records in a store without the native bit ([`check_native`],
/// and `check_held` without the native engine).
pub(crate) const RECORDS_WITHOUT_BIT: &str = "engine records in a store without the native bit";

/// The open's check of a store's native bit against its engine stores, without the native
/// engine (which reads their records: [`check_native`]): by their rows alone, from a read
/// transaction, a store with the bit holds at least one engine store and a store holding one
/// has the bit. Refused as [`StoreError::NativeWithoutEngine`] or as damage, before anything
/// reads or writes the store. The store then opens: its native docs are refused one by one
/// ([`StoreError::NativeEngineMissing`]), their rows never read or changed.
#[cfg(not(feature = "native"))]
pub(super) fn check_held(r: &redb::ReadTransaction, bit: bool) -> Result<(), super::StoreError> {
    use super::StoreError;
    use redb::ReadableTable;
    let held = match r.open_table(NATIVE_GENS) {
        Ok(t) => {
            let first = t.first()?;
            first.is_some()
        }
        Err(redb::TableError::TableDoesNotExist(_)) => false,
        Err(e) => return Err(e.into()),
    };
    if bit && super::features::native_store_refused_whole() {
        return Err(StoreError::NativeWithoutEngine);
    }
    match (bit, held) {
        (true, false) if !super::features::native_bit_unchecked() => {
            Err(StoreError::NativeWithoutEngine)
        }
        (false, true) if !super::features::native_bit_unchecked() => {
            Err(StoreError::Corrupt(RECORDS_WITHOUT_BIT))
        }
        _ => Ok(()),
    }
}

/// The store nonce of `bytes` when it is one record, the engine's header record, by the
/// engine's own decoder; `None` for anything else.
#[cfg(feature = "native")]
pub(super) fn header_nonce(bytes: &[u8]) -> Option<[u8; 16]> {
    use kessel_crdt::codec::Door as _;
    let rs = kessel_crdt::codec::Codec::decode_records(
        kessel_crdt::codec::Untrusted(bytes),
        &kessel_crdt::DEFAULT_LIMITS,
    )
    .ok()?;
    match rs.as_slice() {
        [one] => match &one.body {
            kessel_crdt::codec::RecordBody::Header(h) => Some(h.nonce),
            _ => None,
        },
        _ => None,
    }
}

/// The `meta` keys of the store's salt for its native docs' keys ([`super::DocStore::native_salt`]):
/// its 16 bytes as two little-endian halves.
#[cfg(feature = "native")]
const NATIVE_SALT: [&str; 2] = ["native_salt_lo", "native_salt_hi"];

/// The salt in a `meta` table, if both its halves are there.
#[cfg(feature = "native")]
fn salt_from(
    t: &impl redb::ReadableTable<&'static str, u64>,
) -> Result<Option<[u8; 16]>, StoreError> {
    match (t.get(NATIVE_SALT[0])?, t.get(NATIVE_SALT[1])?) {
        (Some(lo), Some(hi)) => {
            let mut s = [0u8; 16];
            s[..8].copy_from_slice(&lo.value().to_le_bytes());
            s[8..].copy_from_slice(&hi.value().to_le_bytes());
            Ok(Some(s))
        }
        _ => Ok(None),
    }
}

/// 16 new random bytes for a store's salt.
#[cfg(feature = "native")]
fn new_salt() -> Result<[u8; 16], StoreError> {
    let k = super::fresh_key()?;
    let mut s = [0u8; 16];
    s.copy_from_slice(&k[..16]);
    Ok(s)
}

/// Write `salt`'s two halves into `t` (the `meta` table).
#[cfg(feature = "native")]
fn put_salt(t: &mut redb::Table<'_, &'static str, u64>, salt: [u8; 16]) -> Result<(), StoreError> {
    let lo = u64::from_le_bytes(salt[..8].try_into().expect("8 bytes"));
    let hi = u64::from_le_bytes(salt[8..].try_into().expect("8 bytes"));
    t.insert(NATIVE_SALT[0], lo)?;
    t.insert(NATIVE_SALT[1], hi)?;
    Ok(())
}

/// Write `salt` as the store's in the open transaction `w`, unless the store has one already
/// (`false`, nothing written): an engine switch's commit ([`super::DocStore::switch_commit`]).
#[cfg(feature = "native")]
pub(super) fn put_salt_in(w: &redb::WriteTransaction, salt: [u8; 16]) -> Result<bool, StoreError> {
    let mut t = w.open_table(super::META)?;
    if salt_from(&t)?.is_some() {
        return Ok(false);
    }
    put_salt(&mut t, salt)?;
    Ok(true)
}

#[cfg(feature = "native")]
impl super::DocStore {
    /// The store's salt for its native docs' keys: 16 random bytes, minted by the first call
    /// in its own transaction (a native doc's create, or its load) and the same for the
    /// store's life after. A host derives a native doc's keys from it and the doc's id
    /// ([`crate::NativeDocId`]), so two stores never share keys, even with ids alike. Not
    /// secret: it is in the store, as the doc ids are. Two `meta` rows, which kits without the
    /// native engine copy through and never read.
    pub(crate) fn native_salt(&self) -> Result<[u8; 16], StoreError> {
        // the plant: a new salt on every call, as if none were kept
        let fresh = crate::beta_plant::planted("salt-per-call");
        if !fresh {
            if let Some(s) = self.native_salt_stored()? {
                return Ok(s);
            }
        }
        let w = self.begin_write()?;
        let salt = {
            let mut t = w.open_table(super::META)?;
            let kept = if fresh { None } else { salt_from(&t)? };
            match kept {
                Some(s) => s,
                None => {
                    let s = new_salt()?;
                    put_salt(&mut t, s)?;
                    s
                }
            }
        };
        w.commit()?;
        Ok(salt)
    }

    /// The store's salt if it has one; nothing made or written.
    pub(crate) fn native_salt_stored(&self) -> Result<Option<[u8; 16]>, StoreError> {
        let r = self.begin_read()?;
        match r.open_table(super::META) {
            Ok(t) => salt_from(&t),
            Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The store's salt, or, when it has none, a new one made in memory and not written
    /// (`true`): an engine switch asks for the doc's keys under it and writes it in its own
    /// transaction ([`put_salt_in`]), so a switch refused before its commit leaves no salt.
    pub(crate) fn native_salt_or_new(&self) -> Result<([u8; 16], bool), StoreError> {
        match self.native_salt_stored()? {
            Some(s) => Ok((s, false)),
            None => Ok((new_salt()?, true)),
        }
    }

    /// Doc `id`'s first engine records, in one transaction: `records`, in order, as generation
    /// 0 (every one of them its first write's: its cut figures are their count and bytes), with
    /// the writer's config and the position its checkpoint stands for (`base`); record
    /// 0's nonce in the store's nonce table; and, the store's first engine store, the format-8
    /// stamp with the native bit. A kit-made doc's first records are its cut (its header, its
    /// checkpoint and the checkpoint's parts, then the S record the cut keeps, if any:
    /// `NativeDoc::new_stored`); the store takes any sequence whose record 0 is the engine's
    /// header, as a store written without a cut holds. Refused when the doc is missing or
    /// already holds engine records, when `records` is empty or record 0 isn't a header record,
    /// and when its nonce is already in the table ([`StoreError::NonceReused`], nothing
    /// written).
    pub(crate) fn put_native_store(
        &self,
        key: &GensKey,
        id: DocId,
        records: &[&[u8]],
        writer: &[u8],
        base: u64,
    ) -> Result<NativeGen, StoreError> {
        let w = self.begin_write()?;
        let g = put_native_in(&w, key, id, records, records.len(), writer, base)?;
        w.commit()?;
        #[cfg(all(test, feature = "native"))]
        super::native_cut::CUT_TRACE.with(|t| {
            t.borrow_mut()
                .push(super::native_cut::CutWritten::FirstGeneration)
        });
        Ok(g)
    }

    /// A live instance's hold on doc `id`: the doc's one [`OpenMark`] (a new one when no
    /// instance holds it). An instance takes it before it reads the doc's engine store, so a
    /// purge that commits after the store gave it out counts it.
    pub(crate) fn hold_native(&self, id: DocId) -> std::sync::Arc<OpenMark> {
        let mut open = self
            .native_open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(m) = open.get(&id).and_then(std::sync::Weak::upgrade) {
            return m;
        }
        // the marks no instance holds any more go when a new one is made
        open.retain(|_, m| m.strong_count() > 0);
        let m = std::sync::Arc::new(OpenMark { _held: () });
        open.insert(id, std::sync::Arc::downgrade(&m));
        m
    }

    /// Append `records` to doc `id`'s current generation, in the order given, in one
    /// transaction: the records the engine returned for the host to write next (an S record).
    // called by the rows today; the session's native wiring (with the sync daemon) calls it
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn append_native_records(
        &self,
        key: &GensKey,
        id: DocId,
        records: &[&[u8]],
    ) -> Result<NativeGen, StoreError> {
        let w = self.begin_write()?;
        let g = append_native_in(&w, key, id, None, records)?;
        w.commit()?;
        Ok(g)
    }

    /// The S record a load took in the engine's single-writer mode (the store's latest S record
    /// was behind its head, so the load moved S to the head), appended to doc `id`'s generation as
    /// its next record, in one write transaction: only while the generation row is still
    /// `expected`, the one the load read. Another write since (a cut, another instance's commit)
    /// refuses it, with nothing written: the doc is opened again. An ordinary commit, not a
    /// barrier: grouped, it is durable with its group, and if it is lost the next load lifts S
    /// again to the same head (every later commit of the group is lost with it). `expected` is
    /// `None` only in a test build's plant (the check skipped).
    pub(crate) fn commit_native_lift(
        &self,
        key: &GensKey,
        id: DocId,
        expected: Option<&NativeGen>,
        record: &[u8],
    ) -> Result<NativeGen, StoreError> {
        let w = self.begin_write()?;
        let now = match w.open_table(NATIVE_GENS)?.get(id)? {
            Some(v) => dec_gen(key, id, v.value())?,
            None => {
                return Err(StoreError::Corrupt(
                    "engine records for a doc with no engine store",
                ))
            }
        };
        if expected.is_some_and(|e| *e != now) {
            return Err(StoreError::Corrupt(
                "an opened doc's S record for a generation other than the store's (reopen it)",
            ));
        }
        // checked above, with the lift's own refusal
        let g = append_native_in(&w, key, id, None, &[record])?;
        w.commit()?;
        Ok(g)
    }

    /// Doc `id`'s current generation, `None` when it holds no engine records. A doc's load and
    /// cut read it with their records ([`DocStore::native_snapshot`]).
    // read by the rows and the conformance suite today
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn native_gen(
        &self,
        key: &GensKey,
        id: DocId,
    ) -> Result<Option<NativeGen>, StoreError> {
        #[cfg(test)]
        read_txn();
        let r = self.begin_read()?;
        let t = match r.open_table(NATIVE_GENS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let g = t
            .get(id)?
            .map(|v| dec_gen(key, id, v.value()))
            .transpose()?;
        Ok(g)
    }

    /// Doc `id`'s current generation and its records, read in **one** read transaction
    /// ([`NativeSnapshot`]); `None` when the doc holds no engine records.
    /// The row's MAC is checked first, then its record count and byte total against the
    /// generation's rows (a mismatch is damage, [`GEN_COUNT`] or [`GEN_BYTES`]).
    pub(crate) fn native_snapshot(
        &self,
        key: &GensKey,
        id: DocId,
    ) -> Result<Option<NativeSnapshot<'_>>, StoreError> {
        #[cfg(test)]
        read_txn();
        let r = self.begin_read()?;
        let gens = match r.open_table(NATIVE_GENS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let Some(gen) = gens
            .get(id)?
            .map(|v| dec_gen(key, id, v.value()))
            .transpose()?
        else {
            return Ok(None);
        };
        let records = match r.open_table(NATIVE_RECORDS) {
            Ok(t) => Some(t),
            Err(redb::TableError::TableDoesNotExist(_)) => None,
            Err(e) => return Err(e.into()),
        };
        if !planted(NativePlant::GensCrossCheckSkipped) {
            cross_check(records.as_ref(), id, &gen)?;
        }
        Ok(Some(NativeSnapshot {
            records,
            gen,
            id,
            _rtx: r,
        }))
    }

    /// Record `index` of doc `id`'s generation `gen`, `None` past its end.
    pub(crate) fn native_record(
        &self,
        id: DocId,
        gen: u64,
        index: u64,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        #[cfg(test)]
        read_txn();
        let r = self.begin_read()?;
        let t = match r.open_table(NATIVE_RECORDS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let v = t.get((id, gen, index))?.map(|v| v.value().to_vec());
        Ok(v)
    }

    /// Test builds only: replace doc `id`'s stored writer config, as a writer under other
    /// limits would have stored it.
    #[cfg(test)]
    pub(crate) fn set_native_writer_for_tests(&self, key: &GensKey, id: DocId, writer: &[u8]) {
        let w = self.begin_write().unwrap();
        {
            let mut gens = w.open_table(NATIVE_GENS).unwrap();
            let mut g = dec_gen(key, id, gens.get(id).unwrap().unwrap().value()).unwrap();
            g.writer = writer.to_vec();
            gens.insert(id, enc_gen(key, id, &g).as_slice()).unwrap();
        }
        w.commit().unwrap();
    }

    /// Test builds only: doc `id`'s engine store written by hand (record 0 and its generation,
    /// no nonce table entry), as a store written around the table would hold it.
    #[cfg(test)]
    pub(crate) fn put_native_rows_for_tests(
        &self,
        key: &GensKey,
        id: DocId,
        header: &[u8],
        writer: &[u8],
    ) {
        let w = self.begin_write().unwrap();
        put_record(&w, id, 0, 0, header).unwrap();
        let g = NativeGen {
            gen: 0,
            count: 1,
            bytes: header.len() as u64,
            base: 0,
            cut_count: 1,
            cut_bytes: header.len() as u64,
            writer: writer.to_vec(),
        };
        w.open_table(NATIVE_GENS)
            .unwrap()
            .insert(id, enc_gen(key, id, &g).as_slice())
            .unwrap();
        w.commit().unwrap();
    }

    /// Test builds only: every engine record row the store holds for doc `id`, of every
    /// generation, as `(generation, index, bytes)` in key order.
    #[cfg(test)]
    pub(crate) fn native_records_for_tests(
        &self,
        id: DocId,
    ) -> Result<Vec<(u64, u64, Vec<u8>)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(NATIVE_RECORDS)?;
        let mut out = Vec::new();
        for kv in t.range((id, 0, 0)..=(id, u64::MAX, u64::MAX))? {
            let (k, v) = kv?;
            let (_, gen, i) = k.value();
            out.push((gen, i, v.value().to_vec()));
        }
        Ok(out)
    }

    /// Every row doc `id`'s generation `gen` holds, by index (the rows' own count, not the
    /// generation's: a row of the storage rows).
    #[cfg(test)]
    pub(crate) fn native_rows(
        &self,
        id: DocId,
        gen: u64,
    ) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(NATIVE_RECORDS)?;
        let mut out = Vec::new();
        for kv in t.range((id, gen, 0)..=(id, gen, u64::MAX))? {
            let (k, v) = kv?;
            out.push((k.value().2, v.value().to_vec()));
        }
        Ok(out)
    }
}

#[cfg(all(test, feature = "native"))]
thread_local! {
    /// Test builds only: the read transactions this thread's native read path began (a doc's
    /// generation row, its records).
    static READ_TXNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count one read transaction of the native read path (test builds only).
#[cfg(all(test, feature = "native"))]
fn read_txn() {
    READ_TXNS.with(|n| n.set(n.get() + 1));
}

/// Test builds only: the read transactions this thread's native read path began so far.
#[cfg(all(test, feature = "native"))]
pub(crate) fn read_txns() -> u64 {
    READ_TXNS.with(std::cell::Cell::get)
}

/// [`super::DocStore::put_native_store`]'s rows in `w`: doc `id`'s first engine records as
/// generation 0, its first `cut` records the cut's (the generation's cut figures; the records
/// after them its tail), record 0's nonce in the nonce table, and the format-8 stamp with the
/// native bit. Shared with the native import, which writes them in the transaction that makes
/// the doc ([`super::DocStore::create_imported_native`]), its cut then the import's change.
#[cfg(feature = "native")]
pub(super) fn put_native_in(
    w: &redb::WriteTransaction,
    key: &GensKey,
    id: DocId,
    records: &[&[u8]],
    cut: usize,
    writer: &[u8],
    base: u64,
) -> Result<NativeGen, StoreError> {
    if cut == 0 || cut > records.len() {
        return Err(StoreError::Corrupt(GEN_CUT));
    }
    if w.open_table(super::DOCS)?.get(id)?.is_none() {
        return Err(StoreError::NoDoc(id));
    }
    let mut gens = w.open_table(NATIVE_GENS)?;
    if gens.get(id)?.is_some() {
        return Err(StoreError::Corrupt("the doc already holds engine records"));
    }
    let header = records.first().ok_or(StoreError::Corrupt(NO_HEADER))?;
    let nonce = header_nonce(header).ok_or(StoreError::Corrupt(NO_HEADER))?;
    if !planted(NativePlant::NonceTableSkipped) {
        let mut nonces = w.open_table(NATIVE_NONCES)?;
        let owner = nonces.get(nonce.as_slice())?.map(|v| v.value());
        if let Some(o) = owner {
            return Err(StoreError::NonceReused { doc: o });
        }
        nonces.insert(nonce.as_slice(), id)?;
    }
    let mut g = NativeGen {
        gen: 0,
        count: 0,
        bytes: 0,
        base,
        cut_count: 0,
        cut_bytes: 0,
        writer: writer.to_vec(),
    };
    for (i, r) in records.iter().enumerate() {
        put_record(w, id, 0, g.count, r)?;
        g.count += 1;
        g.bytes += r.len() as u64;
        if i + 1 == cut {
            (g.cut_count, g.cut_bytes) = (g.count, g.bytes);
        }
    }
    gens.insert(id, enc_gen(key, id, &g).as_slice())?;
    drop(gens);
    if !planted(NativePlant::BitUnset) {
        super::features::stamp_feature(w, super::FEATURE_NATIVE)?;
    }
    Ok(g)
}

/// Append `records` to doc `id`'s current generation in `w` (its row count and bytes with
/// them). The doc must hold engine records. With `expected` (the generation the writing
/// instance last saw the store hold: its records are made on that one), only while the
/// store's generation row is still `expected`: a row that moved since (a rollback dropped
/// commits the instance counts, a cut, another writer) refuses the append, with nothing
/// written, [`StoreError::LogMoved`] at the record counts (`MPC-E508`: the doc reloads). The
/// plant `native-append-ignores-gen` skips the check.
#[cfg(feature = "native")]
pub(super) fn append_native_in(
    w: &redb::WriteTransaction,
    key: &GensKey,
    id: DocId,
    expected: Option<&NativeGen>,
    records: &[&[u8]],
) -> Result<NativeGen, StoreError> {
    let mut gens = w.open_table(NATIVE_GENS)?;
    let mut g = match gens.get(id)? {
        Some(v) => dec_gen(key, id, v.value())?,
        None => {
            return Err(StoreError::Corrupt(
                "engine records for a doc with no engine store",
            ))
        }
    };
    if let Some(e) = expected {
        if *e != g && !crate::beta_plant::planted("native-append-ignores-gen") {
            return Err(StoreError::LogMoved(id, e.count, g.count));
        }
    }
    let reversed: Vec<&[u8]>;
    let records = if planted(NativePlant::RecordsReversed) {
        reversed = records.iter().rev().copied().collect();
        &reversed[..]
    } else {
        records
    };
    for r in records {
        put_record(w, id, g.gen, g.count, r)?;
        g.count += 1;
        g.bytes += r.len() as u64;
    }
    gens.insert(id, enc_gen(key, id, &g).as_slice())?;
    Ok(g)
}

/// The load's cross-check of doc `id`'s generation row against its rows, after the row's MAC:
/// its records are exactly indices `0..count` of generation `gen`, their bytes summing to the
/// row's total, and those below `cut_count` to its cut bytes. One pass over the generation's
/// rows, which the load reads anyway.
#[cfg(feature = "native")]
fn cross_check(records: Option<&RecordsTable>, id: DocId, g: &NativeGen) -> Result<(), StoreError> {
    let (mut count, mut bytes, mut cut_bytes) = (0u64, 0u64, 0u64);
    if let Some(t) = records {
        for kv in t.range((id, g.gen, 0)..=(id, g.gen, u64::MAX))? {
            let (k, v) = kv?;
            if k.value().2 != count {
                return Err(StoreError::Corrupt(GEN_COUNT));
            }
            let len = v.value().len() as u64;
            if count < g.cut_count {
                cut_bytes += len;
            }
            count += 1;
            bytes += len;
        }
    }
    if count != g.count {
        return Err(StoreError::Corrupt(GEN_COUNT));
    }
    if bytes != g.bytes {
        return Err(StoreError::Corrupt(GEN_BYTES));
    }
    if cut_bytes != g.cut_bytes {
        return Err(StoreError::Corrupt(GEN_CUT));
    }
    Ok(())
}

/// One record at its index: one row, its bytes as given.
#[cfg(feature = "native")]
pub(super) fn put_record(
    w: &redb::WriteTransaction,
    id: DocId,
    gen: u64,
    index: u64,
    bytes: &[u8],
) -> Result<(), StoreError> {
    let mut t = w.open_table(NATIVE_RECORDS)?;
    #[cfg(test)]
    if planted(NativePlant::ChunkRecords) && bytes.len() > 1 {
        // the plant: a record split in two rows, as a chunking store would
        let half = bytes.len() / 2;
        t.insert((id, gen, index), &bytes[..half])?;
        t.insert((id, gen, index + (1 << 40)), &bytes[half..])?;
        return Ok(());
    }
    t.insert((id, gen, index), bytes)?;
    Ok(())
}

/// Planted faults of the engine store (test builds only), each caught by its row(s) in
/// `native_tests.rs`, `native_purge_tests.rs` or `native_cut_tests.rs`: installed per thread by
/// the row from `MPC_NATIVE_PLANT`.
#[cfg(feature = "native")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum NativePlant {
    /// The first engine store doesn't set the native bit (`native-bit-unset`).
    BitUnset,
    /// A record is stored in two rows, as a chunking store would (`chunk-engine-records`).
    ChunkRecords,
    /// A native doc's store format isn't checked against the range read
    /// (`native-range-unchecked`).
    RangeUnchecked,
    /// Records appended together are stored in reverse order (`records-reversed`).
    RecordsReversed,
    /// A new engine store's nonce isn't looked up in, or added to, the nonce table
    /// (`nonce-table-skipped`).
    NonceTableSkipped,
    /// The open doesn't check each engine store's nonce against the nonce table
    /// (`nonce-check-skipped`).
    NonceCheckSkipped,
    /// A native purge's write commits after the records up to its own, and goes on in a new
    /// transaction (`purge-split-after-record`).
    PurgeSplitAfterRecord,
    /// A native purge's write commits after the rewrites, and goes on in a new transaction
    /// (`purge-split-after-rewrites`).
    PurgeSplitAfterRewrites,
    /// A native purge's write commits after the markers, and goes on in a new transaction
    /// (`purge-split-after-markers`).
    PurgeSplitAfterMarkers,
    /// A native purge's write commits after the kit's rows, and its last commit is an empty
    /// transaction's (`purge-split-after-kit-rows`).
    PurgeSplitAfterKitRows,
    /// A native purge writes its markers before the rewrites they name
    /// (`marker-before-rewrites`).
    MarkerBeforeRewrites,
    /// A purge counts a native doc's log rows as redacted entries (`native-rows-redacted`).
    NativeRowsRedacted,
    /// A purge writes a state snapshot for a native doc (`native-snapshot-written`).
    NativeSnapshotWritten,
    /// A native purge doesn't check for other live instances of the doc
    /// (`open-check-skipped`).
    OpenCheckSkipped,
    /// A native cut writes its new generation and leaves the old one's rows
    /// (`cut-keeps-old-rows`).
    CutKeepsOldRows,
    /// A native cut's write commits after the new generation's records, and goes on in a new
    /// transaction (`cut-split-after-new-records`).
    CutSplitAfterNewRecords,
    /// A native cut also removes the doc's log rows, as if the kit's log were the engine's
    /// (`cut-drops-kit-rows`).
    CutDropsKitRows,
    /// A native cut's trim of the kit's log drops its newest rows too (`trim-drops-newest`).
    TrimDropsNewest,
    /// A native cut's new generation row doesn't carry the writer's config
    /// (`cut-drops-writer`).
    CutDropsWriter,
    /// A native cut doesn't check for other live instances of the doc
    /// (`cut-open-check-skipped`).
    CutOpenCheckSkipped,
    /// A generation row is read without its MAC checked (`gens-mac-unchecked`).
    GensMacUnchecked,
    /// A load skips the generation row's cross-check against its rows
    /// (`gens-cross-check-skipped`).
    GensCrossCheckSkipped,
    /// A native doc's stamp isn't this build's to change, as before native docs could be
    /// deleted: its delete is refused as another engine's (`native-stamp-not-owned`).
    NativeStampNotOwned,
}

#[cfg(all(test, feature = "native"))]
pub(crate) use plant_on::under;

#[cfg(feature = "native")]
pub(crate) use switch::planted;

/// Whether a plant is on (test builds only; never otherwise).
#[cfg(feature = "native")]
mod switch {
    use super::NativePlant;

    /// Whether `p` is planted on this thread.
    #[cfg(test)]
    pub(crate) fn planted(p: NativePlant) -> bool {
        super::plant_on::planted(p)
    }

    /// Never planted outside test builds.
    #[cfg(not(test))]
    pub(crate) fn planted(_: NativePlant) -> bool {
        false
    }
}

#[cfg(all(test, feature = "native"))]
mod plant_on {
    use super::NativePlant;
    use std::cell::Cell;

    impl NativePlant {
        fn named(name: &str) -> Option<Self> {
            Some(match name {
                "native-bit-unset" => NativePlant::BitUnset,
                "chunk-engine-records" => NativePlant::ChunkRecords,
                "native-range-unchecked" => NativePlant::RangeUnchecked,
                "records-reversed" => NativePlant::RecordsReversed,
                "nonce-table-skipped" => NativePlant::NonceTableSkipped,
                "nonce-check-skipped" => NativePlant::NonceCheckSkipped,
                "purge-split-after-record" => NativePlant::PurgeSplitAfterRecord,
                "purge-split-after-rewrites" => NativePlant::PurgeSplitAfterRewrites,
                "purge-split-after-markers" => NativePlant::PurgeSplitAfterMarkers,
                "purge-split-after-kit-rows" => NativePlant::PurgeSplitAfterKitRows,
                "marker-before-rewrites" => NativePlant::MarkerBeforeRewrites,
                "native-rows-redacted" => NativePlant::NativeRowsRedacted,
                "native-snapshot-written" => NativePlant::NativeSnapshotWritten,
                "open-check-skipped" => NativePlant::OpenCheckSkipped,
                "cut-keeps-old-rows" => NativePlant::CutKeepsOldRows,
                "cut-split-after-new-records" => NativePlant::CutSplitAfterNewRecords,
                "cut-drops-kit-rows" => NativePlant::CutDropsKitRows,
                "trim-drops-newest" => NativePlant::TrimDropsNewest,
                "cut-drops-writer" => NativePlant::CutDropsWriter,
                "cut-open-check-skipped" => NativePlant::CutOpenCheckSkipped,
                "gens-mac-unchecked" => NativePlant::GensMacUnchecked,
                "gens-cross-check-skipped" => NativePlant::GensCrossCheckSkipped,
                "native-stamp-not-owned" => NativePlant::NativeStampNotOwned,
                _ => return None,
            })
        }
    }

    thread_local! {
        static PLANT: Cell<Option<NativePlant>> = const { Cell::new(None) };
    }

    /// Whether `p` is planted on this thread.
    pub(crate) fn planted(p: NativePlant) -> bool {
        PLANT.with(|c| c.get() == Some(p))
    }

    /// Run `f` with `p` planted on this thread when `MPC_NATIVE_PLANT` names it (a comma
    /// list may name several, each planted only in its own row; printed either way: a job's
    /// record shows the variable's name, not its value); any other name is refused, so a
    /// misspelt plant can't pass as a clean run.
    pub(crate) fn under<R>(p: NativePlant, f: impl FnOnce() -> R) -> R {
        let v = std::env::var("MPC_NATIVE_PLANT");
        println!("MPC_NATIVE_PLANT={}", v.as_deref().unwrap_or("(unset)"));
        let on = v.as_deref().is_ok_and(|names| {
            names.split(',').any(|name| match NativePlant::named(name) {
                Some(named) => named == p,
                None => unreachable!("MPC_NATIVE_PLANT={name}: no such plant"),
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
}
