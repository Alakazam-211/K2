//! Native docs in a store beside Yrs ones, per doc (feature `native`): a native doc is this
//! build's to delete, like any doc it owns, its engine store with it; and the delete that
//! removes the store's last engine store clears the store's native bit in its own transaction,
//! the format kept at 8, so the store opens after it. A store holding a native doc and a Yrs
//! doc serves both here (a build without the native engine refuses the native one alone:
//! `native_absent_tests.rs`).
//!
//! Plants, each caught by its row at its asserted step:
//! `MPC_NATIVE_PLANT=native-stamp-not-owned`, `MPC_FORMAT_PLANT=native-bit-kept`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::features::plant::{under as under_format, FormatPlant};
use super::native::{under as under_native, NativePlant};
use super::native_tests::{commit_pending, key_bytes, keys, TmpDir};
use super::*;
use crate::doc::Edit;
use crate::engine::{EngineDoc, NativeDoc};
use crate::schema::{Kind, Schema};
use crate::session::{
    AuditEvent, Config, Host, Participant, ParticipantKind, Rights, SessionError, SessionManager,
    Stay, TextFilePack,
};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const ROOT: &str = TextFilePack::ROOT;

/// The text pack's schema, as a native doc of it is made: one text root.
const MD_SCHEMA: Schema = Schema {
    name: "markdown",
    roots: &[(ROOT, Kind::Text)],
};

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn mgr(s: &Arc<DocStore>) -> SessionManager {
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    SessionManager::new(s.clone(), host, Config::default())
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

/// A Yrs doc at `path` holding `body`, imported through a session, its manager released.
fn yrs_doc(s: &Arc<DocStore>, path: &str, body: &str) -> DocId {
    let m = mgr(s);
    drop(
        m.open(Arc::new(MD), &key(path), Some(body.as_bytes()))
            .unwrap(),
    );
    m.release().unwrap();
    s.find(&key(path)).unwrap().unwrap()
}

/// A native doc at `path` holding `body`, under `keys(n)` (each doc its own): made by the native
/// adapter on the store (its cut as generation 0), then one change committed with its log row.
fn native_doc(s: &Arc<DocStore>, path: &str, body: &str, n: u8) -> DocId {
    let id = s
        .create(&DocMeta {
            key: key(path),
            pack: MD_SCHEMA.name.into(),
            engine: crate::engine::NATIVE_ENGINE_NAME.into(),
            engine_format: crate::engine::NATIVE_ENGINE_FORMAT,
            codec: vec![],
            created_ms: 1_000,
            synced_hash: None,
            synced_seq: 0,
            declined: None,
        })
        .unwrap();
    let (key, store_secret) = keys(n);
    let mut d = NativeDoc::new_stored(&MD_SCHEMA, key, store_secret, s.clone(), id).unwrap();
    let edit = vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk {
            start: 0,
            end: 0,
            insert: body.into(),
        }],
    }];
    d.edit_as(2, &edit).unwrap();
    commit_pending(s, id, &mut d);
    id
}

/// Every row of the store's nonce table.
fn nonce_rows(s: &DocStore) -> Vec<(Vec<u8>, u64)> {
    let r = s.begin_read().unwrap();
    let t = r.open_table(super::native::NATIVE_NONCES).unwrap();
    let rows = t
        .iter()
        .unwrap()
        .map(|kv| {
            let (k, v) = kv.unwrap();
            (k.value().to_vec(), v.value())
        })
        .collect();
    rows
}

/// A native doc is this build's to delete: the store's delete erases every kit row of it, its
/// engine store included, and keeps the store's nonce table (a nonce is never reused in a
/// store); the manager's delete does the same for the next one; the Yrs doc beside them is
/// untouched and still opens. `MPC_NATIVE_PLANT=native-stamp-not-owned` (the native stamp
/// refused as another engine's, as before) fails at the first delete's assert.
#[test]
fn a_native_doc_is_deleted_under_the_native_engine() {
    under_native(NativePlant::NativeStampNotOwned, || {
        let t = TmpDir::new("doc-delete");
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        let y = yrs_doc(&s, "y.md", "yrs\n");
        let a = native_doc(&s, "a.md", "one\n", 0);
        let b = native_doc(&s, "b.md", "two\n", 1);
        let nonces = nonce_rows(&s);
        assert_eq!(nonces.len(), 2, "control: one nonce per engine store");
        let held = s.tables_holding(a).unwrap();
        assert!(
            held.contains(&"native_records") && held.contains(&"native_gens"),
            "control: the native doc holds its engine store: {held:?}"
        );
        let deleted = s.delete_doc(a, 2_000);
        assert!(
            deleted.is_ok(),
            "row: the store deletes a native doc: {deleted:?}"
        );
        assert_eq!(deleted.unwrap(), key("a.md"));
        assert_eq!(
            s.tables_holding(a).unwrap(),
            Vec::<&str>::new(),
            "row: no row of the deleted native doc is left"
        );
        assert!(s.find(&key("a.md")).unwrap().is_none(), "row: its path");
        assert_eq!(nonce_rows(&s), nonces, "row: the nonce table is kept");
        assert!(
            s.native_gen(&crate::engine::native_gens_key(&keys(1).0), b)
                .unwrap()
                .is_some(),
            "row: the other native doc keeps its engine store"
        );
        let m = mgr(&s);
        let gone = m.delete_doc(&key("b.md"));
        assert!(
            gone.is_ok(),
            "row: the manager deletes a native doc: {gone:?}"
        );
        assert_eq!(
            s.tables_holding(b).unwrap(),
            Vec::<&str>::new(),
            "row: no row of the second native doc is left"
        );
        assert_eq!(nonce_rows(&s), nonces, "row: the nonce table is still kept");
        let sess = m.open(Arc::new(MD), &key("y.md"), None).unwrap();
        let who = Participant::new("a", "A", "#123456", ParticipantKind::Person, "cli");
        let c = sess.join(who, Stay::Held).unwrap().conn;
        assert_eq!(
            sess.read(c).unwrap().text_by_root[0].1,
            "yrs\n",
            "row: the Yrs doc is untouched"
        );
        assert_eq!(s.meta(y).unwrap().engine, crate::engine::ENGINE_NAME);
        drop(sess);
        m.release().unwrap();
        println!("native doc delete: 2 native docs deleted (store, manager), 1 Yrs doc read");
    });
}

/// Whether the store's word has the native bit.
fn native_bit(s: &DocStore) -> bool {
    s.required_features().unwrap() & FEATURE_NATIVE != 0
}

/// The Yrs doc at `y.md` reads `body` through a session.
fn reads(s: &Arc<DocStore>, body: &str) {
    let m = mgr(s);
    let sess = m.open(Arc::new(MD), &key("y.md"), None).unwrap();
    let who = Participant::new("a", "A", "#123456", ParticipantKind::Person, "cli");
    let c = sess.join(who, Stay::Held).unwrap().conn;
    assert_eq!(sess.read(c).unwrap().text_by_root[0].1, body);
    drop(sess);
    m.release().unwrap();
}

/// The native bit goes with the store's last engine store, in the transaction that removes
/// it, the format kept at 8: while a native doc is left, the bit stays; the last one's delete
/// (the store's, and a space's delete) clears it, and the store opens again on this build
/// with its Yrs doc (a build without the native engine opens it too: the N-1
/// harness's native modes, on the kit's own tree). `MPC_FORMAT_PLANT=native-bit-kept` fails at
/// the last delete's bit assert.
#[test]
fn deleting_the_last_native_doc_clears_the_native_bit() {
    under_format(FormatPlant::NativeBitKept, || {
        let t = TmpDir::new("doc-last");
        {
            let s = Arc::new(DocStore::open(t.db()).unwrap());
            yrs_doc(&s, "y.md", "yrs\n");
            let a = native_doc(&s, "a.md", "one\n", 0);
            let b = native_doc(&s, "b.md", "two\n", 1);
            assert!(
                native_bit(&s),
                "control: the first engine store set the bit"
            );
            s.delete_doc(a, 2_000).unwrap();
            assert!(
                native_bit(&s),
                "row: the bit stays while a native doc is left"
            );
            s.delete_doc(b, 2_001).unwrap();
            assert!(
                !native_bit(&s),
                "row: the last native doc's delete clears the bit"
            );
            assert_eq!(
                s.format().unwrap(),
                STORE_FORMAT_FEATURES,
                "row: the format stays 8"
            );
        }
        let s = DocStore::open(t.db());
        assert!(
            s.is_ok(),
            "row: the store opens after its last native doc's delete: {:?}",
            s.err()
        );
        let s = Arc::new(s.unwrap());
        reads(&s, "yrs\n");
        drop(s);
        // a space's delete, its native doc the store's last engine store
        let t2 = TmpDir::new("doc-last-space");
        {
            let s = Arc::new(DocStore::open(t2.db()).unwrap());
            native_doc(&s, "a.md", "one\n", 2);
            let other = DocKey {
                space: "other".into(),
                path: "y.md".into(),
            };
            let m = mgr(&s);
            drop(m.open(Arc::new(MD), &other, Some(b"kept\n")).unwrap());
            m.release().unwrap();
            assert!(native_bit(&s), "control: the bit");
            assert_eq!(s.delete_space("ws", 2_000).unwrap(), vec![key("a.md")]);
            assert!(
                !native_bit(&s),
                "row: the space delete of the last native doc clears the bit"
            );
            assert!(
                s.find(&other).unwrap().is_some(),
                "row: the other space's doc"
            );
        }
        let s = DocStore::open(t2.db());
        assert!(
            s.is_ok(),
            "row: the store opens after the space delete: {:?}",
            s.err()
        );
        println!("native bit: cleared on the last native delete (doc, space), 2 stores reopened");
    });
}

/// The same store as a build without the native engine meets it (a Yrs doc and a native doc),
/// on this build: the store opens, the Yrs doc takes an edit and keeps it across a release, and
/// the native doc loads from its engine store with its text. A session opens the native doc on
/// the native engine with the host's keys and reads its text; without them it is refused with
/// the engine's `MPCE-E566`, never as another engine's (`MPC-E520`) or with the missing
/// engine's code. (Restated with the Beta's session wiring: before it, a session refused the
/// native doc here as another engine's.)
#[test]
fn a_store_with_a_native_doc_serves_both_docs_here() {
    let t = TmpDir::new("doc-mixed");
    let n = {
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        yrs_doc(&s, "y.md", "yrs\n");
        native_doc(&s, "n.md", "native\n", 0)
    };
    let s = DocStore::open(t.db());
    assert!(s.is_ok(), "row: the store opens: {:?}", s.err());
    let s = Arc::new(s.unwrap());
    let m = mgr(&s);
    let sess = m.open(Arc::new(MD), &key("y.md"), None).unwrap();
    let who = Participant::new("a", "A", "#123456", ParticipantKind::Person, "cli");
    let c = sess.join(who, Stay::Held).unwrap().conn;
    sess.replace_text(c, ROOT, "yrs, edited\n").unwrap();
    drop(sess);
    m.release().unwrap();
    reads(&s, "yrs, edited\n");
    let (digest_key, store_secret) = keys(0);
    let back = crate::doc::Doc::from_native_store(
        MD_SCHEMA,
        crate::doc::EngineChoice::Native {
            digest_key,
            store_secret,
        },
        s.clone(),
        n,
    )
    .unwrap();
    assert_eq!(back.text(ROOT).unwrap(), "native\n", "row: the native doc");
    drop(back);
    let m = mgr(&s);
    let e = m.open(Arc::new(MD), &key("n.md"), None).err().unwrap();
    assert!(
        matches!(
            e,
            SessionError::Doc(crate::doc::DocError::Engine {
                code: "MPCE-E566",
                ..
            })
        ),
        "row: without the host's keys a session refuses the native doc, MPCE-E566: {e:?}"
    );
    m.release().unwrap();
    struct Keys;
    impl crate::session::NativeKeysFor for Keys {
        fn keys(&self, _: &DocKey, _: &crate::NativeDocId) -> Option<crate::NativeKeys> {
            let (key, store_secret) = key_bytes(0);
            Some(crate::NativeKeys::new(key, store_secret))
        }
    }
    let m = mgr(&s).with_native_keys(Arc::new(Keys));
    let sess = m.open(Arc::new(MD), &key("n.md"), None).unwrap();
    let who = Participant::new("a", "A", "#123456", ParticipantKind::Person, "cli");
    let c = sess.join(who, Stay::Held).unwrap().conn;
    // its text through blame (this store-made doc has no file codec to render a read with)
    let lines: Vec<String> = sess
        .blame(c, ROOT, None)
        .unwrap()
        .lines
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert_eq!(
        lines,
        ["native"],
        "row: with the host's keys a session opens the native doc on its engine"
    );
    drop(sess);
    m.release().unwrap();
    println!("native build: 1 Yrs doc edited, 1 native doc loaded, opened by a session with keys, refused E566 without");
}

/// Every stored row of doc `doc` (in space `ws`), one line each (`table`, key, value as hex):
/// its `paths` entry, the store's format and features words, its rows in every per-doc table
/// ([`DOC_TABLES`]) and every `native_nonces` row (the store's engine stores' nonces). Each
/// table in the file must be in [`DOC_TABLES`] or [`SHARED_TABLES`], so one added later is
/// never left out of the compare.
pub(crate) fn rb_rows(r: &redb::ReadTransaction, doc: &str) -> Vec<String> {
    use redb::{ReadableTable, TableHandle};
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let index = key(doc).index();
    let id = r
        .open_table(PATHS)
        .unwrap()
        .get(index.as_str())
        .unwrap()
        .unwrap_or_else(|| panic!("{doc} is in the store"))
        .value();
    let mut out = vec![format!("paths\t{index:?}\t{id}")];
    {
        let meta = r.open_table(META).unwrap();
        for word in ["store_format", super::features::REQUIRED_FEATURES] {
            let v = meta.get(word).unwrap().map(|v| v.value());
            out.push(format!("meta\t{word}\t{v:?}"));
        }
    }
    assert_eq!(
        r.list_multimap_tables().unwrap().count(),
        0,
        "the store holds no multimap table"
    );
    let names: Vec<String> = r
        .list_tables()
        .unwrap()
        .map(|t| t.name().to_owned())
        .collect();
    for name in &names {
        if let Some((t, _)) = DOC_TABLES.iter().find(|(t, _)| t.name() == name) {
            macro_rules! rows {
                ($t:expr, $range:expr, $val:expr) => {
                    for kv in r.open_table($t).unwrap().range($range).unwrap() {
                        let (k, v) = kv.unwrap();
                        out.push(format!("{name}\t{:?}\t{}", k.value(), $val(v.value())));
                    }
                };
            }
            let owner = |s: &str| format!("{s:?}");
            match *t {
                DocRows::One(t) => {
                    if let Some(v) = r.open_table(t).unwrap().get(id).unwrap() {
                        out.push(format!("{name}\t{id}\t{}", hex(v.value())));
                    }
                }
                DocRows::Pair(t) => rows!(t, (id, 0)..=(id, u64::MAX), hex),
                DocRows::Owner(t) => rows!(t, (id, 0)..=(id, u64::MAX), owner),
                DocRows::Slot(t) => rows!(t, (id, 0)..=(id, u8::MAX), hex),
                DocRows::Clock(t) => rows!(t, (id, 0, 0)..=(id, u64::MAX, u64::MAX), hex),
                DocRows::Elem(t) => rows!(t, (id, "", "", 0u8)..(id + 1, "", "", 0u8), hex),
                DocRows::Named(t) => rows!(t, (id, "")..(id + 1, ""), hex),
                DocRows::Bytes(t) => {
                    rows!(t, (id, [].as_slice())..(id + 1, [].as_slice()), hex)
                }
            }
        } else if name == "native_nonces" {
            for kv in r
                .open_table(super::native::NATIVE_NONCES)
                .unwrap()
                .iter()
                .unwrap()
            {
                let (k, v) = kv.unwrap();
                out.push(format!("native_nonces\t{}\t{}", hex(k.value()), v.value()));
            }
        } else {
            assert!(
                SHARED_TABLES.contains(&name.as_str()),
                "table {name:?} is in neither DOC_TABLES nor SHARED_TABLES: classify it"
            );
        }
    }
    out
}

/// [`rb_rows`] of `doc` in the closed store at `p`, read through redb itself (nothing of this
/// build's store opens it first).
pub(crate) fn rb_rows_at(p: &std::path::Path, doc: &str) -> Vec<String> {
    let db = redb::Database::open(p).unwrap();
    let r = db.begin_read().unwrap();
    rb_rows(&r, doc)
}

/// `after` is `before`, row for row; else the first rows that differ, by table.
#[track_caller]
pub(crate) fn rb_same(before: &[String], after: &[String], what: &str) {
    if before == after {
        return;
    }
    let gone: Vec<&String> = before.iter().filter(|l| !after.contains(l)).collect();
    let new: Vec<&String> = after.iter().filter(|l| !before.contains(l)).collect();
    let cut = |l: &&String| l.chars().take(160).collect::<String>();
    panic!(
        "{what}: the doc's rows changed: {} row(s) gone, {} new; gone {:?}; new {:?}",
        gone.len(),
        new.len(),
        gone.iter().take(4).map(cut).collect::<Vec<_>>(),
        new.iter().take(4).map(cut).collect::<Vec<_>>()
    );
}
