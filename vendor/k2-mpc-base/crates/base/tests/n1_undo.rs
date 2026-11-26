//! N−1 of a multi-step undo's one change (undo spec v1.15, U13; tools/n1/n1.sh `layout-undo`,
//! `node-undo`). `n1_undo_producer` writes a store where a person's `undo --steps 2` over two
//! changes is one change (one version, its revert record naming both hunks); the previous
//! release opens the store, reads the text the undo left, reverts the undo's change (both steps
//! come back), writes and rewrites the store; `n1_undo_after` reads what it left. Both rows are
//! `#[ignore]`d: they read and write the directory `K2MB_N1_OUT` that n1.sh gives them.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::doc::Edit;
use k2_mpc_base::session::{
    AuditEvent, ChangeKind, Config, ConnId, Host, OpenOptions, Participant, ParticipantKind,
    Rights, Session, SessionManager, Stay, TextFilePack, UndoOutcome,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::Hunk;

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);

fn dir() -> PathBuf {
    let d = PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"));
    fs::create_dir_all(&d).unwrap();
    d
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "undo.md".into(),
    }
}

fn open(bytes: Option<&[u8]>) -> (Arc<DocStore>, SessionManager, Arc<Session>, ConnId) {
    let store = Arc::new(DocStore::open(dir().join("docs.redb")).unwrap());
    let mgr = SessionManager::new(
        store.clone(),
        Arc::new(H(AtomicU64::new(1_793_500_000_000))),
        Config::default(),
    );
    let s = mgr
        .open_with(Arc::new(MD), &key(), bytes, &OpenOptions::new())
        .unwrap();
    let c = s
        .join(
            Participant::new("ann", "Ann", "#111111", ParticipantKind::Person, "tab"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    (store, mgr, s, c)
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

fn replace(s: &Session, c: ConnId, old: &str, new: &str) {
    let t = text(s, c);
    let at = t.find(old).unwrap();
    s.edit(
        c,
        vec![Edit::Text {
            root: TextFilePack::ROOT.into(),
            hunks: vec![Hunk {
                start: at,
                end: at + old.len(),
                insert: new.into(),
            }],
        }],
        None,
    )
    .unwrap();
}

#[test]
#[ignore = "tools/n1/n1.sh: writes the store the previous release's consumer reads"]
fn n1_undo_producer() {
    let (_, mgr, s, c) = open(Some(b"one\ntwo\nthree\n"));
    replace(&s, c, "one", "ONE");
    replace(&s, c, "three", "THREE");
    let v = s.status().unwrap().version;
    match s.undo(c, 2).unwrap() {
        UndoOutcome::Applied { steps: 2, .. } => {}
        o => panic!("undo --steps 2: {o:?}"),
    }
    assert_eq!(
        s.status().unwrap().version,
        v + 1,
        "n1_undo_producer: undo --steps 2 is one change"
    );
    assert_eq!(text(&s, c), "one\ntwo\nthree\n");
    fs::write(dir().join("undo.seq"), (v + 1).to_string()).unwrap();
    mgr.release().unwrap();
    println!("N-1 UNDO (producer) OK: the undo's change is {}", v + 1);
}

#[test]
#[ignore = "tools/n1/n1.sh: reads the store the previous release's consumer left"]
fn n1_undo_after() {
    let (store, mgr, s, c) = open(None);
    let undo: u64 = fs::read_to_string(dir().join("undo.seq"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let got = text(&s, c);
    let id = store.find(&key()).unwrap().expect("the doc");
    let kinds: Vec<ChangeKind> = (undo..=undo + 2)
        .map(|q| store.change(id, q).unwrap().expect("a change").kind)
        .collect();
    mgr.release().unwrap();
    assert_eq!(
        got, "ONE\ntwo\nTHREE\nfour\n",
        "n1_undo_after: the previous release's revert and write, read back"
    );
    assert_eq!(
        kinds,
        [ChangeKind::Undo, ChangeKind::Revert, ChangeKind::Edit],
        "n1_undo_after: the undo's one change, the previous release's revert of it, its edit"
    );
    println!("N-1 UNDO (this build) OK");
}
