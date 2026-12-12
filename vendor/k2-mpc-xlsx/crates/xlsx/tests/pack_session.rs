//! The pack inside the kit: a blob session indexes a workbook through the kit's job; sheet,
//! table and name keys are the format's own and survive a rename; the workbook root's key is
//! minted once and carried to the next version; and a stale save after a kit write never drops
//! the kit's write.

mod support;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::index::{IndexStatus, IndexView, KeyClass};
use k2_mpc_base::session::{
    AuditEvent, BlobSession, Config, ConnId, Host, Participant, ParticipantKind, Rights,
    SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_xlsx::merge::{merge3, Outcome};
use k2_mpc_xlsx::verbs::{apply, version_of};
use k2_mpc_xlsx::{XlsxLimits, XlsxPack};
use support::matrix::{self, Op, Who};
use support::*;

struct TestHost {
    rights: Mutex<HashMap<String, Rights>>,
}

impl Host for TestHost {
    fn rights(&self, who: &Participant, _key: &DocKey) -> Rights {
        self.rights
            .lock()
            .unwrap()
            .get(&who.pid)
            .copied()
            .unwrap_or(Rights::none())
    }
    fn now_ms(&self) -> u64 {
        1_000_000
    }
    fn on_event(&self, _ev: &AuditEvent) {}
}

struct Fx {
    dir: PathBuf,
    host: Arc<TestHost>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2xlsx-session-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let host = Arc::new(TestHost {
        rights: Mutex::new(HashMap::new()),
    });
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(|| 1_000_000),
        )
        .unwrap(),
    );
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    let mgr = SessionManager::new(store, host.clone(), c).with_blob_store(blobs);
    Fx { dir, host, mgr }
}

impl Fx {
    fn open(&self, bytes: &[u8]) -> Arc<BlobSession> {
        let key = DocKey {
            space: "ws".into(),
            path: "book.xlsx".into(),
        };
        self.mgr
            .open_blob(Arc::new(XlsxPack), &key, Some(&mut &bytes[..]))
            .unwrap()
    }

    fn join(&self, s: &BlobSession, pid: &str, r: Rights) -> ConnId {
        self.host.rights.lock().unwrap().insert(pid.into(), r);
        s.join(
            Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab"),
            Stay::Held,
        )
        .unwrap()
        .conn
    }
}

/// Runs the current version's job and returns its view.
fn indexed(s: &BlobSession) -> IndexView {
    let st = s
        .index_job(None)
        .unwrap()
        .expect("a job is due")
        .run()
        .expect("the job records");
    assert!(matches!(st, IndexStatus::Ready { .. }), "{st:?}");
    s.index_view(None).unwrap()
}

fn book(sheet_name: &str, value: &str) -> Vec<u8> {
    let mut s = SheetSpec::new(
        sheet_name,
        4,
        &[
            row(1, &[inline("A1", "Name"), inline("B1", "Amount")]),
            row(2, &[inline("A2", "a"), num("B2", value)]),
        ]
        .concat(),
    );
    s.tables = vec![table_xml(2, "Ledger", "A1:B2", &["Name", "Amount"])];
    let mut b = Book::new(vec![s]);
    b.names = vec![format!(
        "<definedName name=\"Total\">'{sheet_name}'!$B$2</definedName>"
    )];
    b.bytes()
}

#[test]
fn native_keys_survive_a_rename_and_the_minted_root_is_carried() {
    let f = fx("keys");
    let s = f.open(&book("Ledger sheet", "10"));
    let c = f.join(&s, "alice", Rights::editor());
    let v1 = indexed(&s);
    let by = |v: &IndexView, kind: &str| {
        v.nodes
            .iter()
            .find(|n| n.kind == kind)
            .unwrap_or_else(|| panic!("no {kind}"))
            .clone()
    };
    let root = by(&v1, "workbook");
    assert!(root.key.as_str().starts_with("@k:"), "{}", root.key);
    assert!(matches!(root.key_class, KeyClass::Minted { .. }));
    let sheet = by(&v1, "sheet");
    assert_eq!(sheet.key.as_str(), "@sheet:4");
    assert_eq!(sheet.key_class, KeyClass::Native);
    assert_eq!(by(&v1, "table").key.as_str(), "@table:2");
    assert_eq!(by(&v1, "name").key.as_str(), "@name:Total");
    assert_eq!(by(&v1, "rows").key.as_str(), "@sheet:4/rows:all");

    // renamed, with a new value: the same keys
    s.write_bytes(c, &book("Renamed", "11"), s.status().unwrap().version)
        .unwrap();
    let v2 = indexed(&s);
    assert_eq!(
        by(&v2, "workbook").key,
        root.key,
        "the root's minted key is carried"
    );
    let sheet2 = by(&v2, "sheet");
    assert_eq!(sheet2.key.as_str(), "@sheet:4");
    assert_eq!(sheet2.name, "Renamed");
    assert_ne!(sheet2.content_hash, sheet.content_hash, "a value changed");
    assert_eq!(by(&v2, "table").key.as_str(), "@table:2");
}

/// The stale save: the kit writes an agent's change W1 to the file; a second agent change
/// W2 is pending (it is the head, and the file still holds W1) when an app holding a buffer
/// made before W1 saves. The kit asks the pack to merge (W1, W2, the save). The save lacks
/// W1's change, so a three-way merge reads it as the person undoing W1, and W1's change would
/// go with no conflict. It must be kept: in the file, or in a conflict copy beside it.
#[test]
fn a_stale_save_after_a_kit_write_never_drops_the_kit_write() {
    let f = fx("stale");
    let ws = f.dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let ws = std::fs::canonicalize(ws).unwrap();
    let path = ws.join("book.xlsx");
    let v0 = matrix::base();
    std::fs::write(&path, &v0).unwrap();
    let key = DocKey {
        space: "ws".into(),
        path: "book.xlsx".into(),
    };
    let s = f
        .mgr
        .open_blob_file(Arc::new(XlsxPack), &key, &path, &ws)
        .unwrap();
    let c = f.join(&s, "agent", Rights::editor());
    let made = |bytes: &[u8], op: Op, who: Who| {
        let e = matrix::edit(op, who);
        apply(bytes, &version_of(bytes), &e, &XlsxLimits::default()).unwrap()
    };

    // W1: the agent sets Data!B2, written to the file
    let w1 = made(&v0, Op::V2, Who::Agent);
    let wrote = s.write_bytes(c, &w1, s.status().unwrap().version).unwrap();
    assert!(wrote.written, "W1 is in the file");
    assert_eq!(std::fs::read(&path).unwrap(), w1);

    // the app saves from its buffer of `v0` (before W1), with the person's own change (A1)
    let save = made(&v0, Op::T1, Who::Person);
    // W2: the agent sets Data!B3, made on W1
    let w2 = made(&w1, Op::V3, Who::Agent);
    // the shape: a three-way merge from W1 merges cleanly, without W1's change
    match merge3(&w1, &w2, &save, &XlsxLimits::default()) {
        Outcome::Merged(m) => {
            assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
            assert!(!matrix::shows(&m.bytes, Op::V2, Who::Agent));
        }
        other => panic!("the row's precondition: a clean merge, not {other:?}"),
    }

    let tmp = ws.join(".app-save.tmp");
    std::fs::write(&tmp, &save).unwrap();
    std::fs::rename(&tmp, &path).unwrap();
    // W2's write-back finds the save
    s.write_bytes(c, &w2, wrote.version).unwrap();

    let files: Vec<(String, Vec<u8>)> = std::fs::read_dir(&ws)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "xlsx"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&p).unwrap())
        })
        .collect();
    let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    assert!(
        matrix::shows(&std::fs::read(&path).unwrap(), Op::T1, Who::Person),
        "the person's save is in the file"
    );
    let w1_kept: Vec<&str> = files
        .iter()
        .filter(|(_, b)| matrix::shows(b, Op::V2, Who::Agent))
        .map(|(n, _)| n.as_str())
        .collect();
    assert!(
        !w1_kept.is_empty(),
        "W1's change was dropped with no conflict: no file holds it (files: {names:?})"
    );
    assert!(
        files
            .iter()
            .any(|(_, b)| matrix::shows(b, Op::V3, Who::Agent)),
        "W2's change is kept too (files: {names:?})"
    );
    println!("stale save: W1 kept in {w1_kept:?}");
}
