//! Rows of a native doc's engine store (`native.rs`, feature `native`): the records kept in the
//! engine's order and kind, byte for byte, never chunked; the native bit stamped with the first
//! engine store and checked against the records at open, both ways; the native stamp and its
//! format range. Each doc is made by the native adapter ([`NativeDoc`]) and its records written
//! through the store's own calls.
//!
//! Plants, each caught by its row at its asserted step (a comma list names several, each
//! planted only in its own row): `MPC_NATIVE_PLANT` `native-bit-unset`, `chunk-engine-records`,
//! `native-range-unchecked`; `MPC_ADAPTER_PLANT` (the adapter's) `no-pending-tail`,
//! `kit-drops-s-record`, `load-by-replay`, `set-s-on-reload`, `load-with-build-limits`,
//! `native-ref-off-by-one`, `writeback-sample-dropped`, `limit-on-metered-walk`; and the open's
//! `MPC_FORMAT_PLANT=native-unchecked`.

use super::features::plant::{under as under_format, FormatPlant};
use super::features::REQUIRED_FEATURES;
use super::native::{under, NativePlant, NO_HEADER, RECORDS_WITHOUT_BIT};
use super::*;
use crate::doc::Edit;
use crate::engine::{EngineDoc, NativeDoc, WriterConfig};
use crate::errors::Refusal as _;
use crate::schema::{Kind, Schema};
use crate::text::diff::Hunk;
use kessel_crdt::admit::StoreSecret;
use kessel_crdt::codec::format::RecordKind;
use kessel_crdt::codec::{Door as _, RecordBody};

pub(super) const S: Schema = Schema {
    name: "t",
    roots: &[("t", Kind::Text)],
};
pub(super) const KEY: [u8; 32] = [9; 32];

pub(super) fn secret() -> StoreSecret {
    StoreSecret::from_bytes([0x71; 32])
}

/// The generation-row key of every doc the rows make with [`KEY`].
pub(super) fn gk() -> GensKey {
    crate::engine::native_gens_key(&KEY)
}

/// A digest key and a store secret of their own for each store or replica a row makes (the
/// engine takes its keys per store): `keys(0)` is [`KEY`] and [`secret`], the pair of a row's
/// first doc; each other `n` gives a pair no other `n` shares. A reload of the same stored doc
/// keeps its pair.
pub(super) fn keys(n: u8) -> ([u8; 32], StoreSecret) {
    let (key, store_secret) = key_bytes(n);
    (key, StoreSecret::from_bytes(store_secret))
}

/// [`keys`]`(n)` as the host's two values (what [`crate::NativeKeys::new`] takes).
pub(super) fn key_bytes(n: u8) -> ([u8; 32], [u8; 32]) {
    if n == 0 {
        return (KEY, [0x71; 32]);
    }
    let (mut key, mut store_secret) = ([0x5c; 32], [0xa3; 32]);
    key[0] = n;
    store_secret[0] = n;
    (key, store_secret)
}

/// A doc no store holds, under [`keys`]`(n)`, in the engine's single-writer mode (as every
/// native doc a host has).
pub(super) fn single(n: u8) -> NativeDoc {
    let (key, store_secret) = keys(n);
    NativeDoc::new_detached(&S, key, store_secret).unwrap().0
}

pub(super) struct TmpDir(PathBuf);
impl TmpDir {
    pub(super) fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "k2mb-native-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TmpDir(p)
    }
    pub(super) fn db(&self) -> PathBuf {
        self.0.join("docs.redb")
    }
    fn bytes(&self) -> Vec<u8> {
        std::fs::read(self.db()).unwrap()
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A native doc's metadata: the native stamp.
pub(super) fn native_meta(path: &str) -> DocMeta {
    DocMeta {
        key: DocKey {
            space: "ws-1".into(),
            path: path.into(),
        },
        pack: "t".into(),
        engine: crate::engine::NATIVE_ENGINE_NAME.into(),
        engine_format: crate::engine::NATIVE_ENGINE_FORMAT,
        codec: vec![],
        created_ms: 1_000,
        synced_hash: None,
        synced_seq: 0,
        declined: None,
    }
}

pub(super) fn text(start: usize, end: usize, insert: &str) -> Vec<Edit> {
    vec![Edit::Text {
        root: "t".into(),
        hunks: vec![Hunk {
            start,
            end,
            insert: insert.into(),
        }],
    }]
}

/// A store holding one native doc with its engine store (record 0 only, as a store written
/// without a cut), and the adapter's doc, which no store holds (in the engine's single-writer
/// mode): the rows of the store's own calls append its records by hand.
fn native_store(t: &TmpDir) -> (Arc<DocStore>, DocId, NativeDoc) {
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let id = s.create(&native_meta("a.txt")).unwrap();
    let d = NativeDoc::new_detached(&S, KEY, secret()).unwrap().0;
    s.put_native_store(&gk(), id, &[d.header().as_slice()], &d.writer_config(), 0)
        .unwrap();
    (s, id, d)
}

/// The kind of one stored record, by the engine's decoder, and its `stable` index when it is a
/// stamped log record.
pub(super) fn kind_of(bytes: &[u8]) -> (RecordKind, Option<u64>) {
    let rs = kessel_crdt::codec::Codec::decode_records(
        kessel_crdt::codec::Untrusted(bytes),
        &kessel_crdt::DEFAULT_LIMITS,
    )
    .expect("a stored record decodes");
    let [r] = rs.as_slice() else {
        panic!("a stored row holds {} records", rs.as_slice().len());
    };
    let stable = match &r.body {
        RecordBody::StampedLog { stable, .. } => Some(stable.0),
        _ => None,
    };
    (r.kind(), stable)
}

/// The native bit and the engine stores are one fact, checked at open both ways, the bytes of a
/// refused store unchanged: the first engine store stamps format 8 with the bit; a store whose
/// bit is cleared by hand while it holds engine records is refused as damage; a format-6 store
/// holding them too; an engine store whose record 0 isn't a header record is refused; a store
/// with the bit and no engine store is refused (`NativeWithoutEngine`).
/// `MPC_NATIVE_PLANT=native-bit-unset` fails at the stamp step;
/// `MPC_FORMAT_PLANT=native-unchecked` at the first refusal.
#[test]
fn format8_native_bit_matches_record0() {
    under(NativePlant::BitUnset, || {
        under_format(FormatPlant::NativeUnchecked, || {
            let t = TmpDir::new("bit");
            {
                let s = DocStore::open(t.db()).unwrap();
                assert_eq!(s.required_features().unwrap(), 0, "control: no bit before");
                drop(s);
                let (s, id, _) = native_store(&t);
                assert_eq!(
                    s.required_features().unwrap() & FEATURE_NATIVE,
                    FEATURE_NATIVE,
                    "row: the first engine store sets the native bit"
                );
                assert_eq!(meta_u64(&s, "store_format"), Some(STORE_FORMAT_FEATURES));
                assert!(s.native_gen(&gk(), id).unwrap().is_some());
            }
            // control: it opens as written
            drop(DocStore::open(t.db()).unwrap());
            // the bit cleared, the records kept
            set_word(&t, Some(0));
            refused(
                &t,
                &StoreError::Corrupt(RECORDS_WITHOUT_BIT),
                "records without the bit",
            );
            // a format-6 store holding engine records
            set_format(&t, 6);
            set_word(&t, None);
            refused(
                &t,
                &StoreError::Corrupt(RECORDS_WITHOUT_BIT),
                "format 6 with records",
            );
            set_format(&t, STORE_FORMAT_FEATURES);
            set_word(&t, Some(FEATURE_NATIVE));
            drop(DocStore::open(t.db()).unwrap());
            // record 0 replaced by a log record of the same store
            let log = {
                let mut d = single(1);
                d.edit_as(2, &text(0, 0, "x")).unwrap();
                // the change's record (the doc's S record follows it)
                let rs = d.records_for_tests();
                rs[rs.len() - 2].clone()
            };
            put_raw_record(&t, 0, &log);
            refused(&t, &StoreError::Corrupt(NO_HEADER), "record 0 not a header");
            // the bit with no engine store
            let t2 = TmpDir::new("bit-none");
            drop(DocStore::open(t2.db()).unwrap());
            set_format(&t2, STORE_FORMAT_FEATURES);
            set_word(&t2, Some(FEATURE_NATIVE));
            refused(
                &t2,
                &StoreError::NativeWithoutEngine,
                "the bit with no engine store",
            );
        })
    });
}

/// Engine records are never chunked: a record far past a chunk's size (an insert of 200 KiB) is
/// one row at its index, byte for byte.
/// `MPC_NATIVE_PLANT=chunk-engine-records` fails at the row count.
#[test]
fn engine_records_are_never_chunked() {
    under(NativePlant::ChunkRecords, || {
        let t = TmpDir::new("chunks");
        let (s, id, mut d) = native_store(&t);
        let big = "abcdefgh".repeat(200 * 1024 / 8);
        d.edit_as(2, &text(0, 0, &big)).unwrap();
        // the change's record (the doc's S record follows it)
        let rs = d.records_for_tests();
        let rec = rs[rs.len() - 2].clone();
        assert!(rec.len() > 200 * 1024, "control: the record is large");
        s.append_native_records(&gk(), id, &[rec.as_slice()])
            .unwrap();
        let rows = s.native_rows(id, 0).unwrap();
        assert_eq!(rows.len(), 2, "row: one row per record, never split");
        assert_eq!(rows[1].0, 1, "row: at its index");
        assert!(rows[1].1 == rec, "row: the large record byte for byte");
    });
}

/// The native stamp is the engine's own name with no version, at the engine's store format; a
/// native doc at a store format the native engine doesn't read is refused whole at load,
/// typed, naming its format and the range read (`MPC-E520` `engine_mismatch`).
/// `MPC_NATIVE_PLANT=native-range-unchecked` fails at the refusal.
#[test]
fn native_stamp_is_the_engines_and_its_format_range_is_checked() {
    under(NativePlant::RangeUnchecked, native_stamp_row);
}

fn native_stamp_row() {
    assert_eq!(
        crate::engine::NATIVE_ENGINE_NAME.as_bytes(),
        kessel_crdt::codec::format::ENGINE_NAME.as_slice(),
        "row: the stamp is the engine's own name"
    );
    assert_eq!(
        crate::engine::NATIVE_FORMATS_READ,
        (
            u32::from(kessel_crdt::codec::format::STORE_FORMAT),
            u32::from(kessel_crdt::codec::format::STORE_FORMAT)
        ),
        "row: the range is the vendored codec's one format"
    );
    let t = TmpDir::new("stamp");
    let (s, id, _) = native_store(&t);
    assert!(s.load(id).is_ok(), "control: the native doc loads");
    let mut m = s.meta(id).unwrap();
    m.engine_format = crate::engine::NATIVE_FORMATS_READ.1 + 1;
    s.put_meta(id, &m).unwrap();
    let e = s.load(id).err();
    let (oldest, newest) = crate::engine::NATIVE_FORMATS_READ;
    assert_eq!(
        e,
        Some(StoreError::NativeFormatUnread {
            stored: crate::engine::NATIVE_ENGINE_NAME.into(),
            found: newest + 1,
            oldest,
            newest,
        }),
        "row: a format past the range is refused, typed"
    );
    let e = e.unwrap();
    let r = e.report();
    assert_eq!(r.id(), "MPC-E520", "row: engine_mismatch");
    let key = |k: &str| {
        r.details()
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.clone())
    };
    use crate::errors::Value;
    assert_eq!(key("stored_format"), Some(Value::from(newest + 1)));
    assert_eq!(key("oldest"), Some(Value::from(oldest)));
    assert_eq!(key("newest"), Some(Value::from(newest)));
}

fn meta_u64(s: &DocStore, key: &str) -> Option<u64> {
    let r = s.begin_read().unwrap();
    let t = r.open_table(META).unwrap();
    let v = t.get(key).unwrap().map(|v| v.value());
    v
}

fn set_word(t: &TmpDir, word: Option<u64>) {
    let db = Database::open(t.db()).unwrap();
    let w = db.begin_write().unwrap();
    {
        let mut m = w.open_table(META).unwrap();
        match word {
            Some(v) => {
                m.insert(REQUIRED_FEATURES, v).unwrap();
            }
            None => {
                m.remove(REQUIRED_FEATURES).unwrap();
            }
        }
    }
    w.commit().unwrap();
}

fn set_format(t: &TmpDir, format: u64) {
    let db = Database::open(t.db()).unwrap();
    let w = db.begin_write().unwrap();
    w.open_table(META)
        .unwrap()
        .insert("store_format", format)
        .unwrap();
    w.commit().unwrap();
}

/// Overwrite record `index` of the store's first doc's generation 0, by hand.
fn put_raw_record(t: &TmpDir, index: u64, bytes: &[u8]) {
    let db = Database::open(t.db()).unwrap();
    let w = db.begin_write().unwrap();
    w.open_table(super::native::NATIVE_RECORDS)
        .unwrap()
        .insert((1, 0, index), bytes)
        .unwrap();
    w.commit().unwrap();
}

/// A refused open, the bytes unchanged.
fn refused(t: &TmpDir, want: &StoreError, what: &str) {
    let before = t.bytes();
    let e = DocStore::open(t.db()).err();
    assert_eq!(e.as_ref(), Some(want), "row: {what}");
    assert!(t.bytes() == before, "row: {what}: the bytes are unchanged");
}

// ---- records with their log rows, the pending tail, S records (store and doc layer) ----------

use crate::engine::adapter_plant::{under as under_adapter, AdapterPlant};
use std::sync::Arc;

/// A store and one native doc in it, the doc's engine store the kit's.
pub(super) fn stored(t: &TmpDir) -> (Arc<DocStore>, DocId, NativeDoc) {
    stored_with(t, 0)
}

/// [`stored`], the doc under [`keys`]`(n)`.
pub(super) fn stored_with(t: &TmpDir, n: u8) -> (Arc<DocStore>, DocId, NativeDoc) {
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let id = s.create(&native_meta("a.txt")).unwrap();
    let (key, store_secret) = keys(n);
    let d = NativeDoc::new_stored(&S, key, store_secret, s.clone(), id).unwrap();
    (s, id, d)
}

/// A change's kit rows, the least a commit takes.
pub(super) fn change_rows(client: u64, at: u64) -> (LogEntry, NewChange) {
    (
        LogEntry {
            author: "a".into(),
            client,
            at_ms: 5,
            via: "cli".into(),
            body: EntryBody::Native(NativeRef { at }),
            on_behalf_of: None,
        },
        NewChange {
            info: ChangeInfo::new(ChangeKind::Edit, "a", "cli", 5),
            record: RevertRecord {
                author: "a".into(),
                on_behalf_of: None,
                at_ms: 5,
                roots: Vec::new(),
                elems: Vec::new(),
            },
            span: None,
            provenance: Vec::new(),
            authored: None,
            row_marks: Vec::new(),
            col_remap: false,
            note_rows: Vec::new(),
            blob_refs: Default::default(),
        },
    )
}

/// The host's commit of every pending record, with one log row per change record among them
/// (an S record has none), naming the change's apply position as the adapter gives it: one
/// transaction, in the order the engine returned them, under the doc's own generation-row key.
pub(super) fn commit_pending(s: &DocStore, id: DocId, d: &mut NativeDoc) -> NativeGen {
    let gens = d.gens_key();
    let pending = d.pending_records();
    if pending.is_empty() {
        return s.native_gen(&gens, id).unwrap().unwrap();
    }
    let positions = d.pending_positions();
    assert_eq!(
        positions.len(),
        pending.len(),
        "a position per pending record"
    );
    let mut entries = Vec::new();
    let mut changes = Vec::new();
    for (r, at) in pending.iter().zip(&positions) {
        assert_eq!(
            at.is_some(),
            kind_of(r).0 == RecordKind::StampedLog,
            "a position for each change record, none for an S record"
        );
        if let Some(at) = at {
            let (e, c) = change_rows(2, *at);
            entries.push(e);
            changes.push(c);
        }
    }
    let refs: Vec<&[u8]> = pending.iter().map(Vec::as_slice).collect();
    let from = d.stored_gen().expect("a stored doc");
    let (_, gen) = s
        .commit_native_changes(&gens, id, &from, &entries, &changes, &[], &refs)
        .unwrap();
    d.committed(gen.clone()).unwrap();
    assert!(d.pending_records().is_empty(), "the commit takes the tail");
    gen
}

// ---- the load from the store -----------------------------------------------------------------

/// The positions doc `id`'s native log rows keep, in log order.
pub(super) fn entry_positions(s: &DocStore, id: DocId) -> Vec<u64> {
    s.load(id)
        .unwrap()
        .updates
        .iter()
        .map(|(_, e)| match &e.body {
            EntryBody::Native(r) => r.at,
            other => panic!("a native doc's log row holds {other:?}"),
        })
        .collect()
}

/// The load runs under the writer's limits the store keeps with the generation, not the build's:
/// a doc whose stored writer config has a smaller per-op string limit than an insert it holds is
/// refused at load, typed, while the same records under the defaults (the control) load.
/// `MPC_ADAPTER_PLANT=load-with-build-limits` fails at the refusal.
#[test]
fn load_uses_writer_limits() {
    under_adapter(AdapterPlant::LoadWithBuildLimits, || {
        let t = TmpDir::new("writer-limits");
        let (s, id, mut d) = stored(&t);
        d.edit_as(2, &text(0, 0, &"x".repeat(4096))).unwrap();
        commit_pending(&s, id, &mut d);
        assert!(
            NativeDoc::from_store(&S, KEY, secret(), s.clone(), id).is_ok(),
            "control: the doc loads under its writer's config"
        );
        let small = WriterConfig {
            limits: kessel_crdt::codec::Limits::default().with_string_bytes_per_op(1024),
            compaction: false,
        };
        s.set_native_writer_for_tests(&gk(), id, &small.encode());
        let r = NativeDoc::from_store(&S, KEY, secret(), s.clone(), id);
        assert!(r.is_err(), "row: the load used the stored writer's limits");
    });
}

/// The writer config round-trips through its encoding, and a damaged one reads as none.
/// `MPC_ADAPTER_PLANT=writer-drops-field` fails at the round trip.
#[test]
fn writer_config_round_trips() {
    under_adapter(
        AdapterPlant::WriterDropsField,
        writer_config_round_trips_row,
    );
}

fn writer_config_round_trips_row() {
    let w = WriterConfig {
        limits: kessel_crdt::codec::Limits::default()
            .with_frame_bytes(5 << 20)
            .with_string_bytes_per_op(77),
        compaction: true,
    };
    assert_eq!(
        WriterConfig::decode(&w.encode()),
        Some(w.clone()),
        "row: the config round-trips"
    );
    let mut bad = w.encode();
    bad[0] = 2;
    assert_eq!(WriterConfig::decode(&bad), None, "another version");
    let mut cut = w.encode();
    cut.pop();
    assert_eq!(WriterConfig::decode(&cut), None, "a cut row");
}

/// A store never uses a store nonce twice: a second engine store made with a nonce the store
/// already holds (another doc's record 0) is refused, `MPC-E522` `store_nonce_reused`, and
/// nothing is written; a doc with its own fresh nonce (the control) is stored.
/// `MPC_NATIVE_PLANT=nonce-table-skipped` fails at the refusal.
#[test]
fn reused_nonce_in_one_store_is_refused() {
    under(NativePlant::NonceTableSkipped, || {
        let t = TmpDir::new("nonce");
        let (s, a, d) = native_store(&t);
        let b = s.create(&native_meta("b.txt")).unwrap();
        // doc b's own generation-row key; its record 0 a's header, a's nonce
        let gk_b = crate::engine::native_gens_key(&keys(1).0);
        let e = s
            .put_native_store(&gk_b, b, &[d.header().as_slice()], &d.writer_config(), 0)
            .err();
        assert_eq!(
            e,
            Some(StoreError::NonceReused { doc: a }),
            "row: a reused nonce is refused"
        );
        assert!(
            s.native_gen(&gk_b, b).unwrap().is_none(),
            "row: nothing written"
        );
        assert_eq!(e.unwrap().report().id(), "MPC-E522");
        let fresh = single(1);
        s.put_native_store(
            &gk_b,
            b,
            &[fresh.header().as_slice()],
            &fresh.writer_config(),
            0,
        )
        .unwrap();
    });
}

/// The reopen case: a store holding two engine stores with one nonce (the second written
/// around the nonce table) is refused at open, `MPC-E522`, and one whose nonce the table
/// doesn't list is damage; both leave the bytes unchanged.
/// `MPC_NATIVE_PLANT=nonce-check-skipped` fails at the first refusal.
#[test]
fn reused_nonce_is_refused_at_open() {
    under(NativePlant::NonceCheckSkipped, || {
        let t = TmpDir::new("nonce-open");
        let (a, header, writer) = {
            let (s, a, d) = native_store(&t);
            let b = s.create(&native_meta("b.txt")).unwrap();
            // doc b's own generation-row key; its record 0 a's header, a's nonce
            let gk_b = crate::engine::native_gens_key(&keys(1).0);
            s.put_native_rows_for_tests(&gk_b, b, &d.header(), &d.writer_config());
            (a, d.header(), d.writer_config())
        };
        refused(
            &t,
            &StoreError::NonceReused { doc: a },
            "two engine stores with one nonce",
        );
        let t2 = TmpDir::new("nonce-unlisted");
        {
            let s = DocStore::open(t2.db()).unwrap();
            let id = s.create(&native_meta("a.txt")).unwrap();
            // doc a's engine store copied into another store: a's records, so a's keys
            s.put_native_rows_for_tests(&gk(), id, &header, &writer);
        }
        // the bit, as the store's first engine store would have set it
        set_format(&t2, STORE_FORMAT_FEATURES);
        set_word(&t2, Some(FEATURE_NATIVE));
        refused(
            &t2,
            &StoreError::Corrupt(super::native::NONCE_NOT_LISTED),
            "a nonce the table doesn't list",
        );
    });
}

/// A store with one native doc holds its size over opens and closes, as a Yrs store does
/// (`tests.rs`, `a_stores_size_holds_over_opens_and_closes`): 40 committed changes in the first
/// open, then 20 opens and closes in all, the same size after every close as after the first.
/// Here the close also clears the writer incarnation's open mark in that commit.
#[test]
fn a_native_stores_size_holds_over_opens_and_closes() {
    for (arm, settings) in super::tests::close_arms() {
        let t = TmpDir::new(&format!("close-size-{arm}"));
        let sizes = super::tests::sizes_over_closes(&t.db(), settings, 20, &|s| {
            let id = s.create(&native_meta("c.txt")).unwrap();
            let mut doc = NativeDoc::new_stored(&S, KEY, secret(), s.clone(), id).unwrap();
            for i in 0..40u64 {
                let at = doc.text("t").unwrap().len();
                doc.edit_as(2 + i % 3, &text(at, at, "native text line\n"))
                    .unwrap();
                commit_pending(s, id, &mut doc);
            }
        });
        println!("STORE-CLOSE-SIZE row=native arm={arm} sizes={sizes:?}");
        for (i, n) in sizes.iter().enumerate() {
            assert_eq!(
                *n,
                sizes[0],
                "row: the size after close {} equals the size after the first ({arm})",
                i + 1
            );
        }
    }
}
