//! Switching a stored doc's engine: the three facts the switch is built on, each proved
//! first:
//!
//! - **U1**, `store_reads_see_no_uncommitted_rows`: the store's own reads (a doc's meta, its
//!   load) see only committed rows, never an open write transaction's, while that transaction
//!   reads its own. So a switch can't check its target through the kit's load and blame paths
//!   before it commits: it checks the exact bytes it is about to write instead.
//! - **U2**, the switch's table against the previous release (an N−1 row on a real switch's
//!   rows, so with the native engine): the previous release opens, reads and edits a store
//!   holding the switch's table (one it doesn't know), and refuses only a purge or rewrite,
//!   before anything changes; the table's rows come back byte for byte.
//! - **U3**, `every_doc_table_is_classified_for_the_switch` and
//!   `text_docs_hold_no_rows_where_the_switch_expects_none`: every per-doc table says what a
//!   switch does with it, and a text doc (on either engine) holds no row in a table the switch
//!   expects empty for it (the structure index and comments are tier 0's, never a text doc's).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::engine_switch::{
    dec_marker, dec_parked, enc_marker, enc_parked, SwitchRows, SwitchStep, SWITCH_INTERRUPT,
    SWITCH_TABLES,
};
use super::*;
use crate::session::{
    AuditEvent, Config, Host, Participant, ParticipantKind, Rights, SessionManager, Stay,
    TextFilePack,
};

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const ROOT: &str = TextFilePack::ROOT;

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

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "k2mb-switch-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("ws")).unwrap();
        Tmp(p)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

/// The host's keys for the native rows: per doc, from its native id under a fixed master.
#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl crate::session::NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &[u8]| {
            let mut m = b"switch rows master ".to_vec();
            m.extend_from_slice(label);
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at(b"digest"), at(b"secret")))
    }
}

/// A host's manager on `s`: the Beta on, with keys.
#[cfg(feature = "native")]
fn mgr(s: &Arc<DocStore>, now: u64) -> SessionManager {
    let host = Arc::new(H {
        now: AtomicU64::new(now),
    });
    let c = Config {
        native_beta: true,
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        ..Config::default()
    };
    SessionManager::new(s.clone(), host, c).with_native_keys(Arc::new(Keys))
}

/// A host's manager on `s`.
#[cfg(not(feature = "native"))]
fn mgr(s: &Arc<DocStore>, now: u64) -> SessionManager {
    let host = Arc::new(H {
        now: AtomicU64::new(now),
    });
    let c = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        ..Config::default()
    };
    SessionManager::new(s.clone(), host, c)
}

fn person() -> Participant {
    Participant::new("ada", "Ada", "#123456", ParticipantKind::Person, "tab")
}

fn agent() -> Participant {
    Participant::new("agent-a", "Agent", "#654321", ParticipantKind::Agent, "cli")
}

// ------------------------------------------------------------------------------------- U1

/// U1: a write transaction's rows are seen by that transaction alone. The store's reads of the
/// doc (its meta and its load) give the committed rows while it is open, and after it is
/// dropped; only the transaction's own tables give what it wrote.
#[test]
fn store_reads_see_no_uncommitted_rows() {
    let t = Tmp::new("u1");
    let s = DocStore::open(t.0.join("docs.redb")).unwrap();
    let meta = DocMeta {
        key: key("u1.md"),
        pack: "markdown".into(),
        engine: crate::engine::ENGINE_NAME.into(),
        engine_format: crate::engine::ENGINE_FORMAT,
        codec: vec![],
        created_ms: 1,
        synced_hash: None,
        synced_seq: 0,
        declined: None,
    };
    let id = s.create(&meta).unwrap();
    let mut switched = meta.clone();
    switched.engine = "probe-1".into();
    let w = s.begin_write().unwrap();
    w.open_table(DOCS)
        .unwrap()
        .insert(id, enc_meta(&switched).as_slice())
        .unwrap();
    w.open_table(SNAPSHOTS)
        .unwrap()
        .insert(id, enc_snapshot(7, b"probe state").as_slice())
        .unwrap();
    // the transaction reads its own rows
    let own = dec_meta(
        w.open_table(DOCS)
            .unwrap()
            .get(id)
            .unwrap()
            .unwrap()
            .value(),
    )
    .unwrap();
    assert_eq!(
        own.engine, "probe-1",
        "row: the transaction reads its own meta"
    );
    assert!(
        w.open_table(SNAPSHOTS).unwrap().get(id).unwrap().is_some(),
        "row: the transaction reads its own snapshot"
    );
    // the store's reads, meanwhile, give the committed rows
    assert_eq!(
        s.meta(id).unwrap().engine,
        meta.engine,
        "row: the store's meta read sees no uncommitted row"
    );
    assert!(
        s.load(id).unwrap().snapshot.is_none(),
        "row: the store's load sees no uncommitted snapshot"
    );
    drop(w);
    assert_eq!(
        s.meta(id).unwrap(),
        meta,
        "row: a dropped transaction leaves the doc as it was"
    );
    assert!(s.load(id).unwrap().snapshot.is_none());
    println!(
        "U1 store reads see only committed rows; the open transaction alone sees its own (meta and snapshot)"
    );
}

// ------------------------------------------------------------------------------------- U3

/// U3: every per-doc table is classified for the switch, once, and nothing else is.
#[test]
fn every_doc_table_is_classified_for_the_switch() {
    let names: Vec<&str> = DOC_TABLES.iter().map(|(t, _)| t.name()).collect();
    let missing: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| !SWITCH_TABLES.iter().any(|(m, _)| m == n))
        .collect();
    let extra: Vec<&str> = SWITCH_TABLES
        .iter()
        .map(|(m, _)| *m)
        .filter(|m| !names.contains(m))
        .collect();
    let mut twice: Vec<&str> = SWITCH_TABLES
        .iter()
        .map(|(m, _)| *m)
        .filter(|m| SWITCH_TABLES.iter().filter(|(n, _)| n == m).count() > 1)
        .collect();
    twice.dedup();
    assert!(
        missing.is_empty() && extra.is_empty() && twice.is_empty(),
        "row: every per-doc table classified once for the switch: {} unclassified {missing:?}; \
         {} not per-doc {extra:?}; {} twice {twice:?}",
        missing.len(),
        extra.len(),
        twice.len()
    );
    let n = |c: SwitchRows| SWITCH_TABLES.iter().filter(|(_, k)| *k == c).count();
    println!(
        "U3 {} per-doc tables classified: {} kept, {} rebuilt, {} never on a text doc",
        names.len(),
        n(SwitchRows::Kept),
        n(SwitchRows::Rebuilt),
        n(SwitchRows::NeverOnText)
    );
}

/// Doc `id`'s rows in table `name` (a [`DOC_TABLES`] entry), read through `r`.
fn rows_in(r: &redb::ReadTransaction, name: &str, id: DocId) -> usize {
    use redb::TableHandle;
    let (t, _) = DOC_TABLES
        .iter()
        .find(|(t, _)| t.name() == name)
        .expect("a per-doc table");
    match r.list_tables().unwrap().any(|h| h.name() == name) {
        false => 0,
        true => match *t {
            DocRows::One(t) => usize::from(r.open_table(t).unwrap().get(id).unwrap().is_some()),
            DocRows::Pair(t) => r
                .open_table(t)
                .unwrap()
                .range((id, 0)..=(id, u64::MAX))
                .unwrap()
                .count(),
            DocRows::Owner(t) => r
                .open_table(t)
                .unwrap()
                .range((id, 0)..=(id, u64::MAX))
                .unwrap()
                .count(),
            DocRows::Slot(t) => r
                .open_table(t)
                .unwrap()
                .range((id, 0)..=(id, u8::MAX))
                .unwrap()
                .count(),
            DocRows::Clock(t) => r
                .open_table(t)
                .unwrap()
                .range((id, 0, 0)..=(id, u64::MAX, u64::MAX))
                .unwrap()
                .count(),
            DocRows::Elem(t) => r
                .open_table(t)
                .unwrap()
                .range((id, "", "", 0u8)..(id + 1, "", "", 0u8))
                .unwrap()
                .count(),
            DocRows::Named(t) => r
                .open_table(t)
                .unwrap()
                .range((id, "")..(id + 1, ""))
                .unwrap()
                .count(),
            DocRows::Bytes(t) => r
                .open_table(t)
                .unwrap()
                .range((id, [].as_slice())..(id + 1, [].as_slice()))
                .unwrap()
                .count(),
        },
    }
}

/// A text doc through its file, after what its history can hold (a person's and an agent's
/// edits, a named version, a restore, a revert, an outside save): its id.
fn worked_text_doc(
    s0: &DocStore,
    m: &SessionManager,
    ws: &std::path::Path,
    name: &str,
    native: bool,
) -> u64 {
    std::fs::write(ws.join(name), "# T\n\nfirst\n").unwrap();
    #[cfg(feature = "native")]
    let opts = crate::session::OpenOptions::new().engine(if native {
        crate::session::DocEngine::Native
    } else {
        crate::session::DocEngine::Standard
    });
    #[cfg(not(feature = "native"))]
    let opts = {
        assert!(!native);
        crate::session::OpenOptions::new()
    };
    let s = m
        .open_file_with(Arc::new(MD), &key(name), &ws.join(name), ws, &opts)
        .unwrap();
    assert_eq!(
        s.is_native_for_tests().unwrap(),
        native,
        "{name}: its engine"
    );
    let p = s.join(person(), Stay::Held).unwrap().conn;
    let a = s.join(agent(), Stay::Held).unwrap().conn;
    s.replace_text(p, ROOT, "# T\n\nfirst\nby a person\n")
        .unwrap();
    s.replace_text(a, ROOT, "# T\n\nfirst\nby a person\nand an agent ✓ 𝄞\n")
        .unwrap();
    let named = s.name_version(p, "kept", None).unwrap();
    let kept = s.read(p).unwrap().text_by_root[0].1.clone();
    s.replace_text(p, ROOT, "# T\n\nchanged\n").unwrap();
    let before = s.versions(p).unwrap().len();
    s.restore(p, named)
        .unwrap_or_else(|e| panic!("row: {name}: the restore applied: {e:?}"));
    assert_eq!(
        s.read(p).unwrap().text_by_root[0].1,
        kept,
        "row: {name}: the restore put the named version's text back"
    );
    assert!(
        s.versions(p).unwrap().len() > before,
        "row: {name}: the restore cut a version first"
    );
    let tail = s
        .replace_text(p, ROOT, &format!("{kept}tail\n"))
        .unwrap()
        .version;
    match s.revert(a, tail, false) {
        Ok(crate::session::UndoOutcome::Applied { .. }) => {}
        other => panic!("row: {name}: the revert applied: {other:?}"),
    }
    assert_eq!(
        s.read(p).unwrap().text_by_root[0].1,
        kept,
        "row: {name}: the revert took the reverted change's text out"
    );
    drop(s);
    // unloaded, then saved outside: the next open takes the save in
    assert!(m.close(&key(name), "probe").unwrap());
    std::fs::write(ws.join(name), "# T\n\nsaved outside\n").unwrap();
    let s = m
        .open_file(Arc::new(MD), &key(name), &ws.join(name), ws)
        .unwrap();
    s.file_changed().unwrap();
    let r = s.join(person(), Stay::Held).unwrap().conn;
    assert_eq!(
        s.read(r).unwrap().text_by_root[0].1,
        "# T\n\nsaved outside\n"
    );
    drop(s);
    assert!(m.close(&key(name), "probe").unwrap());
    s0.find(&key(name)).unwrap().unwrap()
}

/// U3: a text doc holds no row in a table the switch expects none in, on either engine.
#[test]
fn text_docs_hold_no_rows_where_the_switch_expects_none() {
    let t = Tmp::new("u3");
    let ws = std::fs::canonicalize(t.0.join("ws")).unwrap();
    let s = Arc::new(DocStore::open(t.0.join("docs.redb")).unwrap());
    let m = mgr(&s, 1_900_000_000_000);
    #[cfg(not(feature = "native"))]
    let docs = vec![("y.md", worked_text_doc(&s, &m, &ws, "y.md", false))];
    #[cfg(feature = "native")]
    let docs = vec![
        ("y.md", worked_text_doc(&s, &m, &ws, "y.md", false)),
        ("n.md", worked_text_doc(&s, &m, &ws, "n.md", true)),
    ];
    let never: Vec<&str> = SWITCH_TABLES
        .iter()
        .filter(|(_, c)| *c == SwitchRows::NeverOnText)
        .map(|(n, _)| *n)
        .collect();
    assert!(
        !never.is_empty(),
        "row: tables the switch expects empty were checked (none listed)"
    );
    let r = s.begin_read().unwrap();
    for (name, id) in &docs {
        let held: Vec<(&str, usize)> = never
            .iter()
            .map(|t| (*t, rows_in(&r, t, *id)))
            .filter(|(_, n)| *n > 0)
            .collect();
        assert!(
            held.is_empty(),
            "row: {name} holds rows where the switch expects none: {held:?}"
        );
        // the vacuous-pass guard: the doc has a history in the tables the switch keeps
        assert!(rows_in(&r, "versions", *id) >= 2 && rows_in(&r, "changes", *id) >= 5);
    }
    println!(
        "U3 {} text doc(s) hold no row in the {} tables the switch expects empty ({:?})",
        docs.len(),
        never.len(),
        docs.iter().map(|(n, _)| *n).collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------- the store layer
//
// Rows on synthetic plans: hand-made rows for a doc on the standard engine (both builds) and,
// with the native engine, a native doc made with the store's own helpers. The session layer
// builds real plans later; these hold the store's transactions to what they promise.

/// A doc on the standard engine's stamp, at `path`.
fn yrs_meta(path: &str) -> DocMeta {
    DocMeta {
        key: key(path),
        pack: "markdown".into(),
        engine: crate::engine::ENGINE_NAME.into(),
        engine_format: crate::engine::ENGINE_FORMAT,
        codec: vec![],
        created_ms: 1,
        synced_hash: None,
        synced_seq: 0,
        declined: None,
    }
}

/// A run of an old row's bytes no other row holds: what a scan of the store file looks for.
fn secret(tag: &str, i: u32) -> String {
    let h = crate::hash::sha256(format!("{tag}/{i}").as_bytes());
    format!("old-copy {tag} {i} {}", crate::hash::hex(&h[..12]))
}

/// The doc's head, as the store gives it: its last log row or its snapshot.
const HEAD: Seq = 3;

/// A doc on the standard engine in `s` with a row in every rebuilt table but the native
/// engine's (each holding a secret of its own) and rows in the tables the switch keeps: its id
/// and the secrets. Its head is [`HEAD`].
fn yrs_doc(s: &DocStore, path: &str) -> (DocId, Vec<String>) {
    let id = s.create(&yrs_meta(path)).unwrap();
    let mut secrets = Vec::new();
    for i in 0..3u32 {
        let x = secret(path, i);
        let e = LogEntry::yrs(
            "ada".into(),
            11,
            10 + u64::from(i),
            "tab".into(),
            x.clone().into_bytes(),
            None,
        );
        s.append(id, &[e]).unwrap();
        secrets.push(x);
    }
    // a snapshot at 2: the log keeps 3 only
    let state = secret(path, 3);
    s.compact(id, 2, state.as_bytes()).unwrap();
    secrets.push(state);
    s.set_client(id, 11, "ada").unwrap();
    s.put_version(
        id,
        &Version {
            seq: HEAD,
            at_ms: 30,
            reason: VersionReason::Idle,
            name: None,
            authors: vec!["ada".into()],
            content: vec![(ROOT.into(), crate::doc::Neutral::Text("# T\n".into()))],
            codec: None,
        },
    )
    .unwrap();
    let w = s.begin_write().unwrap();
    {
        let sync = SyncState {
            hash: vec![1; 33],
            seq: HEAD,
            state: secret(path, 4).into_bytes(),
        };
        w.open_table(SYNC)
            .unwrap()
            .insert((id, SYNCED), enc_sync(&sync).as_slice())
            .unwrap();
        secrets.push(secret(path, 4));
        w.open_table(history::PROVENANCE)
            .unwrap()
            .insert((id, 11, 0), secret(path, 5).as_bytes())
            .unwrap();
        w.open_table(history::CHANGE_CLOCKS)
            .unwrap()
            .insert((id, 11, 0), secret(path, 6).as_bytes())
            .unwrap();
        w.open_table(history::REVERTS)
            .unwrap()
            .insert((id, HEAD), secret(path, 7).as_bytes())
            .unwrap();
        w.open_table(history::REVERT_STATS)
            .unwrap()
            .insert(id, secret(path, 8).as_bytes())
            .unwrap();
        secrets.extend((5..=8).map(|i| secret(path, i)));
        // a kept table's row: the switch never touches it
        w.open_table(history::CHANGES)
            .unwrap()
            .insert((id, HEAD), b"a change summary, kept".as_slice())
            .unwrap();
    }
    w.commit().unwrap();
    (id, secrets)
}

/// A switch's version content, at the head.
fn head_content() -> Vec<(String, crate::doc::Neutral)> {
    vec![(ROOT.into(), crate::doc::Neutral::Text("# T\n".into()))]
}

/// A plan of the standard engine's rows for doc `id` of `s` at `head` (its stamp the standard
/// engine's, a snapshot, a synced state, rebuilt clocks and provenance, a revert record), with
/// fresh client `client`.
fn yrs_plan(s: &DocStore, id: DocId, head: Seq, client: u64) -> SwitchPlan {
    let mut meta = s.meta(id).unwrap();
    meta.engine = crate::engine::ENGINE_NAME.into();
    meta.engine_format = crate::engine::ENGINE_FORMAT;
    meta.synced_seq = head;
    let mut p = SwitchPlan::switch("ada", 7_000, head, vec!["ada".into()], head_content());
    p.put_meta(&meta);
    p.put_snapshot(head, b"the target's state at the head");
    p.put_synced(&SyncState {
        hash: vec![2; 33],
        seq: head,
        state: b"the target's synced state".to_vec(),
    });
    p.put_row(
        "provenance",
        RowKey::Clock(client, 0),
        b"rebuilt provenance".to_vec(),
    )
    .unwrap();
    p.put_row(
        "change_clocks",
        RowKey::Clock(client, 0),
        b"rebuilt clocks".to_vec(),
    )
    .unwrap();
    p.put_row(
        "reverts",
        RowKey::Pair(head),
        b"a revert record, roots remapped".to_vec(),
    )
    .unwrap();
    p.add_client(client, "ada");
    p
}

/// Every row of doc `id` in every per-doc table, by table and key, read through committed
/// reads: what "byte for byte as before" compares.
pub(crate) fn dump(s: &DocStore, id: DocId) -> BTreeMap<(String, String), Vec<u8>> {
    let r = s.begin_read().unwrap();
    let mut out = BTreeMap::new();
    macro_rules! take {
        ($t:expr, $range:expr) => {
            take!($t, $range, |v: &[u8]| v.to_vec())
        };
        ($t:expr, $range:expr, $bytes:expr) => {{
            match r.open_table($t) {
                Ok(t) => {
                    for kv in t.range($range).unwrap() {
                        let (k, v) = kv.unwrap();
                        out.insert(
                            (
                                redb::TableHandle::name(&$t).to_owned(),
                                format!("{:?}", k.value()),
                            ),
                            $bytes(v.value()),
                        );
                    }
                }
                Err(redb::TableError::TableDoesNotExist(_)) => {}
                Err(e) => panic!("{e}"),
            }
        }};
    }
    for (t, _) in DOC_TABLES {
        match *t {
            DocRows::One(t) => take!(t, id..=id),
            DocRows::Pair(t) => take!(t, (id, 0)..=(id, u64::MAX)),
            DocRows::Owner(t) => {
                take!(t, (id, 0)..=(id, u64::MAX), |v: &str| v.as_bytes().to_vec())
            }
            DocRows::Slot(t) => take!(t, (id, 0)..=(id, u8::MAX)),
            DocRows::Clock(t) => take!(t, (id, 0, 0)..=(id, u64::MAX, u64::MAX)),
            DocRows::Elem(t) => take!(t, (id, "", "", 0u8)..(id + 1, "", "", 0u8)),
            DocRows::Named(t) => take!(t, (id, "")..(id + 1, "")),
            DocRows::Bytes(t) => take!(t, (id, [].as_slice())..(id + 1, [].as_slice())),
        }
    }
    out
}

/// What a build with the native engine leaves for doc `id` of `s`: a verified switch from the
/// native engine (its marker and one parked row), for a build without the engine to meet.
#[cfg(not(feature = "native"))]
pub(crate) fn put_native_marker(s: &DocStore, id: DocId, head: Seq) {
    let m = Marker {
        from: Stamp {
            engine: crate::engine::NATIVE_ENGINE_NAME.into(),
            format: 1,
        },
        to: Stamp {
            engine: crate::engine::ENGINE_NAME.into(),
            format: crate::engine::ENGINE_FORMAT,
        },
        at_ms: 5,
        by: "ada".into(),
        head,
        bit_changed: true,
        version: 1,
        clients: vec![],
        parked_rows: 1,
        parked_bytes: 3,
        verified: true,
        map: Vec::new(),
        reverting: None,
    };
    let w = s.begin_write().unwrap();
    {
        let mut t = w.open_table(super::engine_switch::ENGINE_SWITCH).unwrap();
        t.insert((id, 0), enc_marker(&m).as_slice()).unwrap();
        let row = SwitchRow {
            table: "native_gens",
            key: RowKey::One,
            value: b"gen".to_vec(),
        };
        t.insert((id, 1), enc_parked(&row).as_slice()).unwrap();
    }
    w.commit().unwrap();
}

/// Whether the store holds the switch's table.
pub(crate) fn has_switch_table(s: &DocStore) -> bool {
    let r = s.begin_read().unwrap();
    let found = r
        .list_tables()
        .unwrap()
        .any(|t| redb::TableHandle::name(&t) == "engine_switch");
    found
}

/// The store at `path`, opened again (a new handle: what an abrupt stop and a restart leave).
fn reopen(s: DocStore, path: &std::path::Path) -> DocStore {
    drop(s);
    DocStore::open(path).unwrap()
}

/// The dump less the version row the switch cut (`vid`): a restore keeps it.
pub(crate) fn less_version(
    mut d: BTreeMap<(String, String), Vec<u8>>,
    id: DocId,
    vid: VersionId,
) -> BTreeMap<(String, String), Vec<u8>> {
    d.remove(&("versions".to_owned(), format!("{:?}", (id, vid))));
    d
}

/// With the native engine: a native doc in `s` (its engine store made by the engine, one edit
/// committed with its log row), at `path`: its id and head.
#[cfg(feature = "native")]
fn native_doc(s: &Arc<DocStore>, path: &str) -> (DocId, Seq) {
    use super::native_tests::{commit_pending, native_meta, secret as nsecret, text, KEY, S};
    use crate::engine::EngineDoc as _;
    let id = s.create(&native_meta(path)).unwrap();
    let mut d = crate::engine::NativeDoc::new_stored(&S, KEY, nsecret(), s.clone(), id).unwrap();
    d.edit_as(2, &text(0, 0, "native text before the switch"))
        .unwrap();
    commit_pending(s, id, &mut d);
    drop(d);
    let head = s
        .load_tail(id, 1)
        .unwrap()
        .updates
        .last()
        .map_or(0, |(q, _)| *q);
    (id, head)
}

/// With the native engine: a plan of the native engine's rows for doc `id` of `s` at `head`:
/// a donor's engine store (made by the engine in a store of its own, so its nonce is new
/// here), its generation row, one native log row at the head, and fresh client `client`.
#[cfg(feature = "native")]
fn native_plan(s: &DocStore, id: DocId, head: Seq, client: u64) -> SwitchPlan {
    let donor_dir = Tmp::new(&format!("donor-{id}-{client}"));
    let donor = Arc::new(DocStore::open(donor_dir.0.join("donor.redb")).unwrap());
    let (did, _) = native_doc(&donor, "donor.txt");
    let records = donor.native_rows(did, 0).unwrap();
    // the donor's generation, sealed for this doc under the rows' key
    let gk = super::native_tests::gk();
    let gen = donor
        .native_gen(&gk, did)
        .unwrap()
        .expect("the donor's generation");
    let mut meta = s.meta(id).unwrap();
    meta.engine = crate::engine::NATIVE_ENGINE_NAME.into();
    meta.engine_format = crate::engine::NATIVE_ENGINE_FORMAT;
    let mut p = SwitchPlan::switch("ada", 7_000, head, vec!["ada".into()], head_content());
    p.put_meta(&meta);
    for (i, b) in &records {
        p.put_native_record(0, *i, b);
    }
    p.put_native_gen(&gk, id, &gen);
    p.put_entry(
        head,
        &LogEntry {
            author: "ada".into(),
            client,
            at_ms: 7_000,
            via: "switch".into(),
            body: EntryBody::Native(NativeRef { at: 1 }),
            on_behalf_of: None,
        },
    );
    p.add_client(client, "ada");
    assert!(
        records.len() >= 2,
        "control: the donor's engine store holds its records"
    );
    p
}

/// The shapes a row runs on: (what, a store with the doc, its id, its plan), each in a store
/// of its own under `t`. Both builds: a standard-engine doc and a plan of the standard engine's
/// rows. With the native engine also: a standard doc to the native engine, and a native doc to
/// the standard engine (the only native doc of its store).
fn shapes(t: &Tmp) -> Vec<(&'static str, std::path::PathBuf, DocId, SwitchPlan)> {
    let mut out = Vec::new();
    let path = t.0.join("standard.redb");
    let s = DocStore::open(&path).unwrap();
    let (id, _) = yrs_doc(&s, "y.md");
    let plan = yrs_plan(&s, id, HEAD, 901);
    drop(s);
    out.push(("standard rows", path, id, plan));
    #[cfg(feature = "native")]
    {
        let path = t.0.join("to-native.redb");
        let s = DocStore::open(&path).unwrap();
        let (id, _) = yrs_doc(&s, "y.md");
        let plan = native_plan(&s, id, HEAD, 902);
        drop(s);
        out.push(("to the native engine", path, id, plan));
        let path = t.0.join("to-standard.redb");
        let s = Arc::new(DocStore::open(&path).unwrap());
        let (id, head) = native_doc(&s, "n.md");
        let plan = yrs_plan(&s, id, head, 903);
        drop(s);
        out.push(("to the standard engine", path, id, plan));
    }
    out
}

/// The marker and a parked row, record version 1, are frozen: these bytes are the layout. The
/// decode is strict (a trailing byte, another version, a cut record are damage), and a parked
/// row names a rebuilt table, keyed as that table is.
#[test]
fn engine_switch_row_v1_layout_is_frozen() {
    let m = Marker {
        from: Stamp {
            engine: "yrs".into(),
            format: 2,
        },
        to: Stamp {
            engine: "nat".into(),
            format: 1,
        },
        at_ms: 5,
        by: "ada".into(),
        head: 3,
        bit_changed: true,
        version: 4,
        clients: vec![7],
        parked_rows: 2,
        parked_bytes: 9,
        verified: false,
        map: b"m".to_vec(),
        reverting: None,
    };
    let hex = "010300000079727302000000030000006e617401000000050000000000000003\
               0000006164610300000000000000010400000000000000010000000700000000\
               0000000200000000000000090000000000000000010000006d00";
    let want = unhex(hex);
    assert_eq!(enc_marker(&m), want, "row: the marker's v1 bytes");
    assert_eq!(dec_marker(&want).unwrap(), m, "row: the marker decodes");
    // a revert waiting for its check: its added client rows after the flag
    let waiting = Marker {
        reverting: Some(vec![8]),
        ..m.clone()
    };
    let mut want_waiting = want[..want.len() - 1].to_vec();
    want_waiting.extend_from_slice(&unhex("01010000000800000000000000"));
    assert_eq!(
        enc_marker(&waiting),
        want_waiting,
        "row: a waiting revert's marker bytes"
    );
    assert_eq!(dec_marker(&want_waiting).unwrap(), waiting);
    let row = SwitchRow {
        table: "provenance",
        key: RowKey::Clock(7, 1),
        value: b"ab".to_vec(),
    };
    let hex = "010a00000070726f76656e616e63650407000000000000000100000000000000\
               020000006162";
    let want_row = unhex(hex);
    assert_eq!(enc_parked(&row), want_row, "row: a parked row's v1 bytes");
    assert_eq!(
        dec_parked(&want_row).unwrap(),
        row,
        "row: a parked row decodes"
    );
    for (what, b) in [("marker", &want), ("parked row", &want_row)] {
        let dec = |b: &[u8]| -> bool {
            if what == "marker" {
                dec_marker(b).is_ok()
            } else {
                dec_parked(b).is_ok()
            }
        };
        let mut trailing = b.clone();
        trailing.push(0);
        assert!(!dec(&trailing), "row: {what}: a trailing byte is damage");
        let mut v2 = b.clone();
        v2[0] = 2;
        assert!(!dec(&v2), "row: {what}: another record version is damage");
        assert!(
            !dec(&b[..b.len() - 1]),
            "row: {what}: a cut record is damage"
        );
    }
    // a parked row of a table the switch keeps, or keyed unlike its table: damage
    let kept = enc_parked(&SwitchRow {
        table: "versions",
        key: RowKey::Pair(1),
        value: vec![],
    });
    assert!(
        dec_parked(&kept).is_err(),
        "row: a kept table's row is never parked"
    );
    let unlike = enc_parked(&SwitchRow {
        table: "docs",
        key: RowKey::Pair(1),
        value: vec![],
    });
    assert!(
        dec_parked(&unlike).is_err(),
        "row: a key unlike its table's is damage"
    );
    println!(
        "SWITCH-ROWS v1 layout frozen: marker {} bytes, parked row {} bytes",
        want.len(),
        want_row.len()
    );
}

fn unhex(hex: &str) -> Vec<u8> {
    let hex: String = hex.split_whitespace().collect();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

/// A switch is one transaction: dropped at the end of each of its steps (as an abrupt stop there),
/// a new store handle holds every row of the doc byte for byte as before, in every per-doc
/// table (the switch's own among them), and no marker. `MPC_BETA_PLANT=switch-split-commit`
/// (a commit once the rows are parked, the rest in a new transaction) fails at the rows.
#[test]
fn switch_commit_is_one_transaction() {
    let t = Tmp::new("one-tx");
    let mut steps = 0;
    for (what, path, id, plan) in shapes(&t) {
        for step in SwitchStep::COMMIT {
            let copy = t.0.join(format!("copy-{steps}.redb"));
            std::fs::copy(&path, &copy).unwrap();
            let s = DocStore::open(&copy).unwrap();
            let before = dump(&s, id);
            let bits = s.required_features().unwrap();
            SWITCH_INTERRUPT.set(Some(step));
            let r = s.switch_commit(id, &plan);
            SWITCH_INTERRUPT.set(None);
            assert!(
                r.is_err(),
                "row: {what}: the switch stopped at {step:?} is an error: {r:?}"
            );
            let s = reopen(s, &copy);
            assert_eq!(
                dump(&s, id),
                before,
                "row: {what}: stopped at {step:?}, every row of the doc as before the switch"
            );
            assert_eq!(
                s.switch_marker(id).unwrap(),
                None,
                "row: {what}: no marker after {step:?}"
            );
            assert_eq!(
                s.required_features().unwrap(),
                bits,
                "row: {what}: the bit as before"
            );
            assert!(
                !has_switch_table(&s),
                "row: {what}: no switch table after {step:?}"
            );
            steps += 1;
        }
    }
    assert!(
        steps >= SwitchStep::COMMIT.len(),
        "control: steps exercised: {steps}"
    );
    println!("SWITCH-ROWS one transaction: {steps} interruptions, each left the doc as it was");
}

/// A switch is durable before it returns, under grouped commits too: after a power cut at once
/// after it (every write since the last sync lost, or a seeded part of them), the store holds
/// either the old engine whole with nothing parked or the new engine whole with the old copy
/// parked and the marker unverified, and since the switch was reported done, the new.
/// `MPC_BETA_PLANT=switch-no-barrier` (the commit grouped, reported before it is durable) fails
/// at "reported, then lost".
#[test]
fn switch_power_loss() {
    use super::power_loss::PowerLoss;
    let grouped =
        StoreSettings::DEFAULT.with_commit_durability(CommitDurability::grouped(32, 100).unwrap());
    let mut cuts = 0;
    for seed in 0..6u64 {
        let t = Tmp::new(&format!("power-{seed}"));
        let path = t.0.join("docs.redb");
        let layer = PowerLoss::default();
        let s = DocStore::open_on_backend_for_tests(layer.clone(), path.clone(), grouped).unwrap();
        let (id, _) = yrs_doc(&s, "y.md");
        s.flush().unwrap();
        let old = dump(&s, id);
        let plan = yrs_plan(&s, id, HEAD, 901);
        s.switch_commit(id, &plan).unwrap();
        let new = dump(&s, id);
        assert_ne!(old, new, "row: the switch wrote the doc's rows");
        // seed 0: every write since the last sync lost; the others, a seeded part of them
        let image = layer.lose_power(seed, seed == 0);
        drop(s);
        let s = DocStore::open_on_backend_for_tests(PowerLoss::from_image(image), path, grouped)
            .unwrap();
        let after = dump(&s, id);
        let m = s.switch_marker(id).unwrap();
        let old_whole = after == old && m.is_none();
        let new_whole = after == new && m.as_ref().is_some_and(|m| !m.verified);
        assert!(
            old_whole || new_whole,
            "row: seed {seed}: the old engine whole or the new, never a mix"
        );
        assert!(
            new_whole,
            "row: seed {seed}: the switch was reported done, then lost at a power cut"
        );
        cuts += 1;
    }
    assert_eq!(cuts, 6, "control: power cuts");
    println!("SWITCH-ROWS power loss: {cuts} cuts after a reported switch, each kept it whole");
}

/// What a switch commits is the plan's buffer: read back through committed reads, every row
/// is the plan's, byte for byte, with no other. And the read-back tells a row that differs, one
/// missing and one extra apart, by table and key. `MPC_BETA_PLANT=switch-writes-rebuilt-rows`
/// (one byte of one row changed between the plan and its write) fails at the read-back.
#[test]
fn switch_read_back_catches_rebuilt_rows() {
    let t = Tmp::new("read-back");
    let mut shapes_run = 0;
    for (what, path, id, plan) in shapes(&t) {
        let s = DocStore::open(&path).unwrap();
        s.switch_commit(id, &plan).unwrap();
        assert_eq!(
            s.switch_read_back(id, &plan).unwrap(),
            Ok(()),
            "row: {what}: the rows read back are the plan's"
        );
        shapes_run += 1;
    }
    // the read-back's own eye: a changed byte, a missing row, an extra row
    let s = DocStore::open(t.0.join("standard.redb")).unwrap();
    let id = s.find(&key("y.md")).unwrap().unwrap();
    let plan = yrs_plan(&s, id, HEAD, 901);
    let w = s.begin_write().unwrap();
    {
        let mut t = w.open_table(SNAPSHOTS).unwrap();
        let mut v = t.get(id).unwrap().unwrap().value().to_vec();
        *v.last_mut().unwrap() ^= 1;
        t.insert(id, v.as_slice()).unwrap();
    }
    w.commit().unwrap();
    assert_eq!(
        s.switch_read_back(id, &plan).unwrap(),
        Err(Mismatch {
            table: "snapshots",
            key: RowKey::One,
            differs: Differs::Bytes
        }),
        "row: a changed byte, by its table and key"
    );
    let w = s.begin_write().unwrap();
    w.open_table(SNAPSHOTS).unwrap().remove(id).unwrap();
    w.commit().unwrap();
    assert_eq!(
        s.switch_read_back(id, &plan)
            .unwrap()
            .map_err(|m| (m.table, m.differs)),
        Err(("snapshots", Differs::Missing)),
        "row: a missing row"
    );
    let mut fixed = plan.clone();
    fixed.remove_row("snapshots", RowKey::One);
    let w = s.begin_write().unwrap();
    w.open_table(history::PROVENANCE)
        .unwrap()
        .insert((id, 77, 7), b"not the plan's".as_slice())
        .unwrap();
    w.commit().unwrap();
    assert_eq!(
        s.switch_read_back(id, &fixed).unwrap(),
        Err(Mismatch {
            table: "provenance",
            key: RowKey::Clock(77, 7),
            differs: Differs::Extra
        }),
        "row: an extra row"
    );
    assert!(shapes_run >= 1, "control: shapes read back");
    println!("SWITCH-ROWS read back: {shapes_run} switch(es) read back whole; a changed, a missing and an extra row named");
}

/// A restore with nothing changed since the switch: every row of the doc, in every per-doc
/// table, byte for byte as before the switch but the version it cut, which stays; the native
/// bit as before; no marker and no switch table. `MPC_BETA_PLANT=switch-drops-old-copy`
/// (nothing parked) fails at the rows.
#[test]
fn switch_restore_raw_is_byte_equal() {
    let t = Tmp::new("restore");
    let mut restored = 0;
    for (what, path, id, plan) in shapes(&t) {
        let s = DocStore::open(&path).unwrap();
        let before = dump(&s, id);
        let bits = s.required_features().unwrap();
        let c = s.switch_commit(id, &plan).unwrap();
        assert!(
            c.parked_rows >= 4,
            "row: {what}: the switch parked the old rows: {c:?}"
        );
        let s = reopen(s, &path);
        let r = s.switch_restore_raw(id).unwrap();
        let s = reopen(s, &path);
        let after = dump(&s, id);
        assert!(
            after.contains_key(&("versions".to_owned(), format!("{:?}", (id, c.version)))),
            "row: {what}: the version the switch cut stays"
        );
        assert_eq!(
            less_version(after, id, c.version),
            before,
            "row: {what}: every row of the doc as before the switch, the cut version aside"
        );
        assert_eq!(
            s.required_features().unwrap(),
            bits,
            "row: {what}: the bit as before"
        );
        assert_eq!(s.switch_marker(id).unwrap(), None, "row: {what}: no marker");
        assert!(
            !has_switch_table(&s),
            "row: {what}: the switch table went with its last row"
        );
        assert_eq!(
            r.restored_rows, c.parked_rows,
            "row: {what}: every parked row restored"
        );
        assert_eq!(
            r.clients_removed, 1,
            "row: {what}: the switch's fresh client removed"
        );
        restored += 1;
    }
    println!("SWITCH-ROWS restore: {restored} switch(es) restored byte for byte");
}

/// A confirm drops the old copy: no parked row, no marker, the table deleted with its last
/// row, on a doc edited since the switch, through a new store handle (no load, no keys). After a
/// rewrite of the file, a scan of its bytes finds none of the parked rows' secrets. A second
/// confirm is a no-op; a restore after it is E194. `MPC_BETA_PLANT=confirm-keeps-old-copy` fails
/// at the parked rows.
#[test]
fn switch_confirm_drops_the_old_copy() {
    let t = Tmp::new("confirm");
    let path = t.0.join("docs.redb");
    let s = DocStore::open(&path).unwrap();
    let (id, secrets) = yrs_doc(&s, "y.md");
    let plan = yrs_plan(&s, id, HEAD, 901);
    s.switch_commit(id, &plan).unwrap();
    let parked = s.parked_rows(id).unwrap();
    assert!(
        parked.len() >= 6,
        "row: the switch parked the old rows: {}",
        parked.len()
    );
    // edited since the switch
    s.append(
        id,
        &[LogEntry::yrs(
            "ada".into(),
            901,
            8_000,
            "tab".into(),
            b"an edit since".to_vec(),
            None,
        )],
    )
    .unwrap();
    let s = reopen(s, &path);
    let c = s.switch_confirm(id).unwrap();
    assert_eq!(
        s.parked_rows(id).unwrap(),
        vec![],
        "row: no parked row after the confirm"
    );
    assert_eq!(
        s.switch_marker(id).unwrap(),
        None,
        "row: no marker after the confirm"
    );
    assert!(
        !has_switch_table(&s),
        "row: the switch table went with its last row"
    );
    assert!(
        !c.already && c.dropped_rows == parked.len() as u64,
        "row: the confirm's counts: {c:?}"
    );
    assert!(
        s.switch_confirm(id).unwrap().already,
        "row: nothing pending: a no-op"
    );
    assert_eq!(
        s.switch_restore_raw(id).err(),
        Some(StoreError::SwitchNonePending { doc: id }),
        "row: a restore after the confirm is E194"
    );
    s.rewrite_file().unwrap();
    let needles: Vec<&[u8]> = secrets.iter().map(|x| x.as_bytes()).collect();
    assert!(
        needles.len() >= 8,
        "control: secrets scanned for: {}",
        needles.len()
    );
    let found = s.scan_for(&needles).unwrap();
    assert!(
        found.is_empty(),
        "row: no byte of the old copy in the store file: {found:?}"
    );
    println!(
        "SWITCH-ROWS confirm: {} parked rows dropped; the rewritten file holds none of {} secrets",
        parked.len(),
        needles.len()
    );
}

/// A second switch while one is pending is refused E193, with nothing written.
/// `MPC_BETA_PLANT=pending-unchecked` fails at the refusal.
#[test]
fn switch_second_commit_refused_e193() {
    let t = Tmp::new("second");
    let mut refused = 0;
    for (what, path, id, plan) in shapes(&t) {
        let s = DocStore::open(&path).unwrap();
        s.switch_commit(id, &plan).unwrap();
        let before = dump(&s, id);
        let again = yrs_plan(&s, id, plan.at_head().unwrap(), 990);
        let r = s.switch_commit(id, &again);
        assert_eq!(
            r.as_ref().err(),
            Some(&StoreError::SwitchPending { doc: id }),
            "row: {what}: a second switch while one is pending is refused E193"
        );
        let e = crate::session::SessionError::from(r.unwrap_err());
        assert_eq!(crate::errors::Refusal::report(&e).id(), "MPC-E193");
        assert_eq!(crate::tools::session_exit(&e), 2);
        assert_eq!(
            dump(&s, id),
            before,
            "row: {what}: nothing written by the refusal"
        );
        refused += 1;
    }
    println!("SWITCH-ROWS second switch: {refused} refused E193");
}

/// A delete erases a pending switch's rows with the doc (the table with its last row); an older
/// kit's delete, which doesn't know the table, leaves them, and the next open here sweeps them,
/// while another doc's pending switch stays. `MPC_BETA_PLANT=switch-table-not-additive` fails at
/// the sweep.
#[test]
fn delete_while_pending() {
    let t = Tmp::new("delete");
    let path = t.0.join("docs.redb");
    let s = DocStore::open(&path).unwrap();
    let (a, _) = yrs_doc(&s, "a.md");
    s.switch_commit(a, &yrs_plan(&s, a, HEAD, 901)).unwrap();
    s.delete_doc(a, 9_000).unwrap();
    assert_eq!(
        s.tables_holding(a).unwrap(),
        Vec::<&str>::new(),
        "row: a delete erases every row"
    );
    assert!(
        !has_switch_table(&s),
        "row: the switch table went with the doc's rows"
    );
    // an older kit's delete of b: every table it knows, so not the switch's
    let (b, _) = yrs_doc(&s, "b.md");
    let (c, _) = yrs_doc(&s, "c.md");
    for id in [b, c] {
        s.switch_commit(id, &yrs_plan(&s, id, HEAD, 901)).unwrap();
    }
    let c_rows = s.parked_rows(c).unwrap();
    let w = s.begin_write().unwrap();
    for (t, how) in DOC_TABLES {
        if *how == Erase::Range && t.name() != "engine_switch" {
            t.erase(&w, b).unwrap();
        }
    }
    w.open_table(PATHS)
        .unwrap()
        .remove(key("b.md").index().as_str())
        .unwrap();
    w.commit().unwrap();
    assert!(
        !s.parked_rows(b).unwrap().is_empty(),
        "row: the switch parked b's rows, and an older kit's delete left them"
    );
    let s = reopen(s, &path);
    assert_eq!(
        s.parked_rows(b).unwrap(),
        vec![],
        "row: the open swept the deleted doc's rows"
    );
    assert_eq!(s.switch_marker(b).unwrap(), None, "row: and its marker");
    assert_eq!(
        s.parked_rows(c).unwrap(),
        c_rows,
        "row: another doc's pending switch stays"
    );
    assert_eq!(s.pending_switches().unwrap(), vec![key("c.md")]);
    s.switch_confirm(c).unwrap();
    let s = reopen(s, &path);
    assert!(
        !has_switch_table(&s),
        "row: no table once nothing is pending"
    );
    println!("SWITCH-ROWS delete: erased with the doc; an older kit's leftovers swept at the open");
}

/// The store's last native doc switched to the standard engine clears the native bit (the
/// format stays 8), and its restore sets it again; a store of standard docs switched to the
/// native engine gets the bit, and its restore clears it again. Every open between checks the
/// bit against the engine stores. `MPC_FORMAT_PLANT=native-bit-kept` fails at the bit.
#[cfg(feature = "native")]
#[test]
fn switch_to_standard_clears_the_bit_when_last() {
    use super::features::plant::{under, FormatPlant};
    under(FormatPlant::NativeBitKept, || {
        let t = Tmp::new("bit");
        let path = t.0.join("docs.redb");
        let s = Arc::new(DocStore::open(&path).unwrap());
        let (n, head) = native_doc(&s, "n.md");
        let (y, _) = yrs_doc(&s, "y.md");
        assert_ne!(
            s.required_features().unwrap() & FEATURE_NATIVE,
            0,
            "control: the bit"
        );
        let c = s.switch_commit(n, &yrs_plan(&s, n, head, 901)).unwrap();
        assert_eq!(
            s.required_features().unwrap() & FEATURE_NATIVE,
            0,
            "row: the last native doc switched to the standard engine clears the bit"
        );
        assert!(
            c.bit_changed,
            "row: the marker says the switch changed the bit"
        );
        assert!(s.switch_marker(n).unwrap().unwrap().bit_changed);
        drop(s);
        let s = DocStore::open(&path).unwrap();
        assert_eq!(
            s.format().unwrap(),
            STORE_FORMAT_CHUNKED,
            "row: the format stays 8"
        );
        s.switch_restore_raw(n).unwrap();
        assert_ne!(
            s.required_features().unwrap() & FEATURE_NATIVE,
            0,
            "row: the restore sets it again"
        );
        let s = reopen(s, &path);
        // a store with no engine store: the other way
        s.delete_doc(n, 9_000).unwrap();
        assert_eq!(
            s.required_features().unwrap() & FEATURE_NATIVE,
            0,
            "control: no engine store"
        );
        let c = s.switch_commit(y, &native_plan(&s, y, HEAD, 902)).unwrap();
        assert!(
            c.bit_changed,
            "row: a switch to the native engine sets the bit"
        );
        assert_ne!(s.required_features().unwrap() & FEATURE_NATIVE, 0);
        let s = reopen(s, &path);
        s.switch_restore_raw(y).unwrap();
        assert_eq!(
            s.required_features().unwrap() & FEATURE_NATIVE,
            0,
            "row: its restore clears it"
        );
        let _ = reopen(s, &path);
    });
    println!(
        "SWITCH-ROWS native bit: cleared with the last engine store, set with the first, both ways"
    );
}

/// A confirm, a restore and a revert each dropped at the end of each of their steps: a new
/// store handle holds every row of the doc as before the call, the switch still pending.
/// `MPC_BETA_PLANT=revert-split-commit` (a restore or revert commits once the switch's rows
/// are gone) fails at the rows.
#[test]
fn confirm_and_revert_interrupted() {
    let t = Tmp::new("interrupted");
    let mut steps = 0;
    for (what, path, id, plan) in shapes(&t) {
        let s = DocStore::open(&path).unwrap();
        s.switch_commit(id, &plan).unwrap();
        let carry = {
            let parked = s.parked_rows(id).unwrap();
            let mut c = SwitchPlan::carry_from("ada", 9_000, &parked).unwrap();
            c.add_client(950, "ada");
            c
        };
        drop(s);
        type Call = fn(&DocStore, DocId, &SwitchPlan) -> Result<(), StoreError>;
        let calls: [(&str, &[SwitchStep], Call); 3] = [
            ("confirm", &SwitchStep::CONFIRM, |s, id, _| {
                s.switch_confirm(id).map(|_| ())
            }),
            ("restore", &SwitchStep::RESTORE, |s, id, _| {
                s.switch_restore_raw(id).map(|_| ())
            }),
            ("revert", &SwitchStep::REVERT, |s, id, c| {
                s.switch_revert(id, c).map(|_| ())
            }),
        ];
        for (call, call_steps, f) in calls {
            for step in call_steps {
                let copy = t.0.join(format!("copy-{steps}.redb"));
                std::fs::copy(&path, &copy).unwrap();
                let s = DocStore::open(&copy).unwrap();
                let before = dump(&s, id);
                let bits = s.required_features().unwrap();
                SWITCH_INTERRUPT.set(Some(*step));
                let r = f(&s, id, &carry);
                SWITCH_INTERRUPT.set(None);
                assert!(
                    r.is_err(),
                    "row: {what}: the {call} stopped at {step:?} is an error: {r:?}"
                );
                let s = reopen(s, &copy);
                assert_eq!(
                    dump(&s, id),
                    before,
                    "row: {what}: the {call} stopped at {step:?}: every row as before it"
                );
                assert!(
                    s.switch_marker(id).unwrap().is_some(),
                    "row: {what}: still pending after the {call} at {step:?}"
                );
                assert_eq!(
                    s.required_features().unwrap(),
                    bits,
                    "row: {what}: the bit as before"
                );
                steps += 1;
            }
        }
    }
    assert!(steps >= 10, "control: steps exercised: {steps}");
    println!("SWITCH-ROWS confirm, restore and revert: {steps} interruptions, each left the doc as it was");
}

/// A revert writes its carry: after it the doc's rows in the rebuilt tables are exactly the
/// carry's (read back), on the old engine's stamp, its fresh clients there and the switch's
/// gone, the version the switch cut kept, nothing pending. A carry on another engine than the
/// old copy is refused, nothing written; a revert with nothing pending is E194.
#[test]
fn switch_revert_writes_the_carry() {
    let t = Tmp::new("revert");
    let mut reverted = 0;
    for (what, path, id, plan) in shapes(&t) {
        let s = DocStore::open(&path).unwrap();
        let old_meta = s.meta(id).unwrap();
        let c = s.switch_commit(id, &plan).unwrap();
        let head = plan.at_head().unwrap();
        let parked = s.parked_rows(id).unwrap();
        let mut carry = SwitchPlan::carry_from("ada", 9_000, &parked).unwrap();
        // a carry on the switch's own engine (where the two differ): refused, nothing written
        if s.meta(id).unwrap().engine != old_meta.engine {
            let mut wrong = carry.clone();
            wrong.put_meta(&s.meta(id).unwrap());
            let before = dump(&s, id);
            assert_eq!(
                s.switch_revert(id, &wrong).err(),
                Some(StoreError::Corrupt(
                    "a revert's carry isn't on the old copy's engine"
                )),
                "row: {what}: a carry on the switch's engine is refused"
            );
            assert_eq!(
                dump(&s, id),
                before,
                "row: {what}: nothing written by the refusal"
            );
        }
        // an edit since the switch: the carry holds its re-minted clock row and fresh client
        carry
            .put_row(
                "change_clocks",
                RowKey::Clock(950, 0),
                b"the edit since, re-minted".to_vec(),
            )
            .unwrap();
        carry.add_client(950, "ada");
        let r = s.switch_revert(id, &carry);
        assert!(r.is_ok(), "row: {what}: the revert applied: {r:?}");
        let r = r.unwrap();
        assert_eq!(
            s.switch_read_back(id, &carry).unwrap(),
            Ok(()),
            "row: {what}: the doc's rows are the carry's"
        );
        assert_eq!(
            s.meta(id).unwrap(),
            old_meta,
            "row: {what}: the old copy's meta and stamp"
        );
        assert_eq!(
            s.client_owner(id, 950).unwrap().as_deref(),
            Some("ada"),
            "row: {what}: the carry's client"
        );
        for (cl, _) in plan.clients() {
            assert_eq!(
                s.client_owner(id, cl).unwrap(),
                None,
                "row: {what}: the switch's client removed"
            );
        }
        assert!(
            s.versions(id).unwrap().iter().any(|(v, x)| *v == c.version
                && x.name.as_deref() == Some(SWITCH_VERSION_NAME)
                && x.seq == head),
            "row: {what}: the switch's version kept"
        );
        assert_eq!(
            s.switch_marker(id).unwrap(),
            None,
            "row: {what}: nothing pending"
        );
        assert!(!has_switch_table(&s), "row: {what}: no switch table");
        assert_eq!(
            r.carried_rows,
            parked.len() as u64 + 1,
            "row: {what}: every carried row written"
        );
        assert_eq!(
            s.switch_revert(id, &carry).err(),
            Some(StoreError::SwitchNonePending { doc: id }),
            "row: {what}: a revert with nothing pending is E194"
        );
        let _ = reopen(s, &path);
        reverted += 1;
    }
    println!("SWITCH-ROWS revert: {reverted} carry(ies) written and read back");
}

/// An erasure's first step drops a pending switch's old copy (the switch confirmed, in its own
/// transaction): after the store file is rewritten, a scan of its bytes finds none of the
/// parked rows' secrets, and nothing is pending. (The session layer's row searches the whole
/// file for each purged run's text and the erased participant's name after a real purge.)
/// `MPC_BETA_PLANT=erasure-keeps-old-copy` fails at the dropped copy.
#[test]
fn erasure_while_pending_confirms_first() {
    let t = Tmp::new("erasure");
    let path = t.0.join("docs.redb");
    let s = DocStore::open(&path).unwrap();
    let (id, secrets) = yrs_doc(&s, "y.md");
    s.switch_commit(id, &yrs_plan(&s, id, HEAD, 901)).unwrap();
    let parked = s.parked_rows(id).unwrap().len() as u64;
    let dropped = s.switch_drop_for_erasure(id).unwrap();
    assert!(
        !dropped.already && dropped.dropped_rows == parked,
        "row: the erasure dropped the old copy first: {dropped:?}"
    );
    assert_eq!(
        s.switch_marker(id).unwrap(),
        None,
        "row: the switch is confirmed"
    );
    s.rewrite_file().unwrap();
    let needles: Vec<&[u8]> = secrets.iter().map(|x| x.as_bytes()).collect();
    let found = s.scan_for(&needles).unwrap();
    assert!(
        found.is_empty(),
        "row: no byte of the old copy after the rewrite: {found:?}"
    );
    assert!(
        s.switch_drop_for_erasure(id).unwrap().already,
        "row: nothing left to drop"
    );
    println!(
        "SWITCH-ROWS erasure: {parked} parked rows dropped first; none of {} secrets in the file",
        needles.len()
    );
}

/// The marker records the switch (both stamps, when, by whom, the head, the version it cut, its
/// fresh clients, what it parked) unverified; marking it verified sets that alone, and the
/// pending list names the doc; a mark with nothing pending is E194.
#[test]
fn switch_marker_records_the_switch() {
    let t = Tmp::new("marker");
    let mut seen = 0;
    for (what, path, id, plan) in shapes(&t) {
        let s = DocStore::open(&path).unwrap();
        let old = s.meta(id).unwrap();
        let c = s.switch_commit(id, &plan).unwrap();
        let new = s.meta(id).unwrap();
        let m = s.switch_marker(id).unwrap();
        assert!(m.is_some(), "row: {what}: the switch left its marker");
        let m = m.unwrap();
        assert_eq!(
            (m.from.engine.as_str(), m.from.format),
            (old.engine.as_str(), old.engine_format),
            "row: {what}: from"
        );
        assert_eq!(
            (m.to.engine.as_str(), m.to.format),
            (new.engine.as_str(), new.engine_format),
            "row: {what}: to"
        );
        assert_eq!(
            (m.at_ms, m.by.as_str(), m.version, m.verified),
            (7_000, "ada", c.version, false),
            "row: {what}: when, who, the version, unverified"
        );
        assert_eq!(
            m.clients,
            plan.clients().map(|(c, _)| c).collect::<Vec<_>>(),
            "row: {what}: its fresh clients"
        );
        assert_eq!(
            (m.parked_rows, m.parked_bytes),
            (c.parked_rows, c.parked_bytes),
            "row: {what}: what it parked"
        );
        assert_eq!(
            s.pending_switches().unwrap(),
            vec![old.key.clone()],
            "row: {what}: the pending list"
        );
        s.switch_mark_verified(id).unwrap();
        let v = s.switch_marker(id).unwrap().unwrap();
        assert!(v.verified, "row: {what}: verified");
        assert_eq!(
            Marker {
                verified: false,
                ..v
            },
            m,
            "row: {what}: the mark sets verified alone"
        );
        s.switch_confirm(id).unwrap();
        assert_eq!(
            s.switch_mark_verified(id),
            Err(StoreError::SwitchNonePending { doc: id })
        );
        seen += 1;
    }
    println!("SWITCH-ROWS marker: {seen} switch(es) recorded and verified");
}

/// Without the native engine, a pending switch whose old copy is on it (as a build with it
/// leaves one) can't be restored or reverted here (E195), nothing written, and can be confirmed.
#[cfg(not(feature = "native"))]
#[test]
fn switch_restore_needs_the_engine_e195() {
    let t = Tmp::new("needs-engine");
    let s = DocStore::open(t.0.join("docs.redb")).unwrap();
    let (id, _) = yrs_doc(&s, "y.md");
    // what a build with the native engine leaves: a marker from the native engine, one parked row
    let m = Marker {
        from: Stamp {
            engine: crate::engine::NATIVE_ENGINE_NAME.into(),
            format: 1,
        },
        to: Stamp {
            engine: crate::engine::ENGINE_NAME.into(),
            format: crate::engine::ENGINE_FORMAT,
        },
        at_ms: 5,
        by: "ada".into(),
        head: HEAD,
        bit_changed: true,
        version: 1,
        clients: vec![],
        parked_rows: 1,
        parked_bytes: 3,
        verified: true,
        map: Vec::new(),
        reverting: None,
    };
    let w = s.begin_write().unwrap();
    {
        let mut t = w.open_table(super::engine_switch::ENGINE_SWITCH).unwrap();
        t.insert((id, 0), enc_marker(&m).as_slice()).unwrap();
        let row = SwitchRow {
            table: "native_gens",
            key: RowKey::One,
            value: b"gen".to_vec(),
        };
        t.insert((id, 1), enc_parked(&row).as_slice()).unwrap();
    }
    w.commit().unwrap();
    let before = dump(&s, id);
    let want = StoreError::SwitchNeedsEngine {
        doc: id,
        stored: crate::engine::NATIVE_ENGINE_NAME.into(),
        stored_format: 1,
    };
    assert_eq!(
        s.switch_restore_raw(id).err(),
        Some(want.clone()),
        "row: a restore is E195"
    );
    let carry = SwitchPlan::carry_from("ada", 9, &s.parked_rows(id).unwrap()).unwrap();
    assert_eq!(
        s.switch_revert(id, &carry).err(),
        Some(want.clone()),
        "row: a revert is E195"
    );
    assert_eq!(dump(&s, id), before, "row: nothing written");
    let e = crate::session::SessionError::from(want);
    assert_eq!(crate::errors::Refusal::report(&e).id(), "MPC-E195");
    assert_eq!(crate::tools::session_exit(&e), 6);
    assert!(
        !s.switch_confirm(id).unwrap().already,
        "row: the confirm works here"
    );
    assert!(!has_switch_table(&s), "row: nothing pending, no table");
    println!("SWITCH-ROWS E195: restore and revert refused without the engine; the confirm works");
}

/// A plan is refused, nothing written, when it isn't a whole doc of its stamp's engine at the
/// doc's head: no meta; another key; a log row of another engine than its stamp's; rows that
/// move the head; a version at another position than the head; a fresh client the doc already
/// has. And a doc holding rows no text doc the switch takes holds is refused.
#[test]
fn switch_plan_checks_its_rows() {
    let t = Tmp::new("plan-checks");
    let s = DocStore::open(t.0.join("docs.redb")).unwrap();
    let (id, _) = yrs_doc(&s, "y.md");
    let before = dump(&s, id);
    let good = yrs_plan(&s, id, HEAD, 901);
    let mut no_meta = good.clone();
    assert!(no_meta.remove_row("docs", RowKey::One));
    let mut moved_key = good.clone();
    let mut m = s.meta(id).unwrap();
    m.key = key("elsewhere.md");
    moved_key.put_meta(&m);
    let mut native_row = good.clone();
    native_row.put_entry(
        HEAD,
        &LogEntry {
            author: "ada".into(),
            client: 901,
            at_ms: 7_000,
            via: "switch".into(),
            body: EntryBody::Native(NativeRef { at: 1 }),
            on_behalf_of: None,
        },
    );
    let mut moved_head = good.clone();
    moved_head.put_entry(
        HEAD + 1,
        &LogEntry::yrs(
            "ada".into(),
            901,
            7_000,
            "tab".into(),
            b"past the head".to_vec(),
            None,
        ),
    );
    let mut off_head = yrs_plan(&s, id, HEAD + 1, 901);
    off_head.put_snapshot(HEAD, b"the target's state at the head");
    let mut taken = good.clone();
    taken.add_client(11, "ada");
    let cases: Vec<(&str, SwitchPlan, StoreError)> = vec![
        (
            "no meta",
            no_meta,
            StoreError::Corrupt("an engine switch's rows without the doc's meta"),
        ),
        ("another key", moved_key, StoreError::KeyChange),
        (
            "a log row of another engine",
            native_row,
            StoreError::EntryEngineRefused {
                doc: id,
                entry: "the native engine",
                stored: crate::engine::ENGINE_NAME.into(),
                stored_format: crate::engine::ENGINE_FORMAT,
            },
        ),
        (
            "rows past the head",
            moved_head,
            StoreError::Corrupt("an engine switch's rows move the doc's head"),
        ),
        (
            "a version off the head",
            off_head,
            StoreError::LogMoved(id, HEAD, HEAD + 1),
        ),
        (
            "a taken client",
            taken,
            StoreError::Corrupt("an engine switch's fresh client is already the doc's"),
        ),
    ];
    let n = cases.len();
    for (what, plan, want) in cases {
        assert_eq!(
            s.switch_commit(id, &plan).err(),
            Some(want),
            "row: {what}: refused"
        );
        assert_eq!(dump(&s, id), before, "row: {what}: nothing written");
    }
    // a doc holding a row no text doc holds (a structured doc's element write)
    let w = s.begin_write().unwrap();
    w.open_table(structured::ROW_MARKS)
        .unwrap()
        .insert((id, "r1"), b"a row mark".as_slice())
        .unwrap();
    w.commit().unwrap();
    assert_eq!(
        s.switch_commit(id, &good).err(),
        Some(StoreError::Corrupt(
            "an engine switch of a doc holding rows no text doc holds"
        )),
        "row: a doc with rows no text doc holds is refused"
    );
    assert_eq!(s.switch_marker(id).unwrap(), None, "row: nothing pending");
    println!(
        "SWITCH-ROWS plan checks: {} plans refused, nothing written",
        n + 1
    );
}
