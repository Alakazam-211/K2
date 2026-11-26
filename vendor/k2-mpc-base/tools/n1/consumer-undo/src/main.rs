//! N−1 of a multi-step undo's one change (tools/n1/n1.sh `layout-undo`), built against the
//! previous release. The store comes from this repo's `n1_undo_producer`: a person's
//! `undo --steps 2` over two changes, committed as one change (its seq in `undo.seq`). The
//! previous release must open the store, read the text the undo left, see the undo's change as
//! one change of kind undo, and revert it (both steps come back, all or nothing); it then writes
//! and rewrites the store, which this repo's `n1_undo_after` reads back.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::doc::Edit;
use k2_mpc_base::session::{
    AuditEvent, ChangeKind, Config, Host, OpenOptions, Participant, ParticipantKind, Rights,
    SessionManager, Stay, TextFilePack, UndoOutcome,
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

fn main() {
    let dir = std::env::current_dir().unwrap();
    let undo: u64 = std::fs::read_to_string(dir.join("undo.seq"))
        .expect("the producer's undo.seq")
        .trim()
        .parse()
        .unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let mgr = SessionManager::new(
        store.clone(),
        Arc::new(H(AtomicU64::new(1_793_600_000_000))),
        Config::default(),
    );
    let key = DocKey {
        space: "ws".into(),
        path: "undo.md".into(),
    };
    let s = mgr
        .open_with(Arc::new(MD), &key, None, &OpenOptions::new())
        .unwrap();
    let c = s
        .join(
            Participant::new("ann", "Ann", "#111111", ParticipantKind::Person, "tab"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    let text = || s.read(c).unwrap().text_by_root[0].1.clone();
    assert_eq!(text(), "one\ntwo\nthree\n", "the text the undo left");
    let id = store.find(&key).unwrap().expect("the doc");
    let info = store.change(id, undo).unwrap().expect("the undo's change");
    assert_eq!(info.kind, ChangeKind::Undo, "the undo's change is one change of kind undo");
    assert_eq!(
        s.status().unwrap().version,
        undo,
        "the undo's change is the doc's last"
    );
    match s.revert(c, undo, false).unwrap() {
        UndoOutcome::Applied { .. } => {}
        o => panic!("the previous release reverts the undo's change: {o:?}"),
    }
    assert_eq!(text(), "ONE\ntwo\nTHREE\n", "the revert brings both steps back");
    let end = text().len();
    s.edit(
        c,
        vec![Edit::Text {
            root: TextFilePack::ROOT.into(),
            hunks: vec![Hunk {
                start: end,
                end,
                insert: "four\n".into(),
            }],
        }],
        None,
    )
    .unwrap();
    println!("the undo's change read and reverted; an edit written");
    mgr.release().unwrap();
    drop((s, mgr));
    store.check_rewritable().expect("the previous release knows every table");
    store.rewrite_file().expect("the previous release rewrites the store");
    println!("store rewritten");
    println!("N-1 UNDO (older side) OK");
}
