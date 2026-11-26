//! The live size limit with Markdown's own cap ([`k2_mpc_markdown::MAX_FILE_BYTES`], bytes on
//! disk): a live edit landing a `.md` file at exactly the cap is applied, and one byte more is
//! refused `MPC-E910` (exit 2), nothing applied. The file size is the write-back's (`read`'s
//! bytes), before and after each step.

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::session::{
    AuditEvent, Config, Host, Participant, ParticipantKind, Rights, Session, SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::Edit;
use k2_mpc_markdown::{MAX_FILE_BYTES, PACK, ROOT};

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

#[test]
fn a_live_edit_stops_at_markdowns_cap() {
    let cap = MAX_FILE_BYTES;
    assert_eq!(cap, 4 << 20, "Markdown's cap");
    let dir = std::env::temp_dir().join(format!("k2mmd-livecap-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let ws = dir.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let ws = fs::canonicalize(ws).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    let mgr = SessionManager::new(store, Arc::new(H(AtomicU64::new(1_000_000))), c);
    let mut body = "# Notes\n".to_owned();
    while body.len() + 10 <= cap - 10 {
        body.push_str("abcdefghi\n");
    }
    body.push_str(&"x".repeat(cap - 10 - body.len()));
    let path = ws.join("a.md");
    fs::write(&path, &body).unwrap();
    let key = DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    };
    let s = mgr.open_file(Arc::new(PACK), &key, &path, &ws).unwrap();
    let p = Participant::new("p", "p", "#123456", ParticipantKind::Person, "tab");
    let c = s.join(p, Stay::Held).unwrap().conn;
    let size = |s: &Session| s.read(c).unwrap().bytes.len();
    let at_end = |s: &Session, t: &str| {
        let end = s.read(c).unwrap().text_by_root[0].1.len();
        s.edit(
            c,
            vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![Hunk {
                    start: end,
                    end,
                    insert: t.into(),
                }],
            }],
            None,
        )
    };
    assert_eq!(size(&s), cap - 10, "the size before");
    at_end(&s, "0123456789").unwrap_or_else(|e| panic!("applied at exactly the cap: {e}"));
    assert_eq!(size(&s), cap, "applied at exactly the cap");
    let v = s.read(c).unwrap().version;
    match at_end(&s, "!") {
        Err(e) => assert!(
            e.report().id() == "MPC-E910" && k2_mpc_base::tools::session_exit(&e) == 2,
            "refused past the cap: {e:?}"
        ),
        Ok(_) => panic!("refused past the cap, but it applied"),
    }
    assert_eq!(s.read(c).unwrap().version, v, "nothing applied");
    assert_eq!(size(&s), cap, "the size after");
    drop(s);
    let _ = mgr.release();
    let _ = fs::remove_dir_all(&dir);
}
