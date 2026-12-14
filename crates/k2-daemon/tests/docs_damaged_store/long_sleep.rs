//! A tab that slept through restarts of the daemon, over the real process.
//!
//! Pat's laptop goes to sleep with an edit it has no answer for. The daemon
//! is killed, started and stopped, and hours go by. Pat types the very same
//! words at the very same place on another machine, whose connection gets
//! the laptop's writer, and the daemon is killed again. Back awake, the
//! laptop reconnects (`resume`, `prev`) and asks `since`, and finds its own
//! edit by its connection's id, which only the store can still tell:
//!   - the edit that had landed is there, once, and is the laptop's;
//!   - the edit that never arrived isn't: the other machine's same words
//!     are not taken for it, so the app sends them again.

use std::collections::BTreeSet;

use tokio_tungstenite::tungstenite::{stream::MaybeTlsStream, Message, WebSocket};

use super::*;

/// The edit without an answer: after `asleep: a`, the same on both machines.
const SAME: &str = "z";

pub(super) struct Tab {
    pub(super) ws: WebSocket<MaybeTlsStream<TcpStream>>,
    client: u64,
    pub(super) version: u64,
    pub(super) text: Option<String>,
}

/// `token`'s person opens `p` in a tab.
pub(super) fn open(d: &Daemon, token: &str, p: &Path, extra: &str) -> Tab {
    let url = format!("ws://127.0.0.1:{}/cli/docs/live?token={token}&doc={}&root=source{extra}", d.port, p.display());
    let (mut ws, _) = tungstenite::connect(&url).unwrap_or_else(|e| panic!("the Live socket opens: {e}"));
    match ws.get_mut() {
        MaybeTlsStream::Plain(s) => s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout"),
        _ => panic!("a plain socket"),
    }
    let mut t = Tab { ws, client: 0, version: 0, text: None };
    let w = t.until("the welcome", |f| f["type"] == "welcome" || f["type"] == "closed");
    assert_eq!((&w["type"], &w["rights"]), (&json!("welcome"), &json!("edit")), "{w}");
    t.client = w["client"].as_u64().unwrap_or_else(|| panic!("client: {w}"));
    t.version = w["version"].as_u64().unwrap_or_else(|| panic!("version: {w}"));
    t.text = w["text"].as_str().map(str::to_string);
    t
}

impl Tab {
    /// The next frame that `is`; the socket's 30 s timeout bounds the wait.
    pub(super) fn until(&mut self, what: &str, is: impl Fn(&J) -> bool) -> J {
        loop {
            match self.ws.read().unwrap_or_else(|e| panic!("waiting for {what}: {e}")) {
                Message::Text(t) => {
                    let f: J = serde_json::from_str(&t).unwrap_or_else(|e| panic!("JSON ({e}): {t}"));
                    if is(&f) {
                        return f;
                    }
                }
                Message::Close(c) => panic!("closed ({c:?}) waiting for {what}"),
                _ => {}
            }
        }
    }

    fn send(&mut self, f: J) {
        self.ws.send(Message::Text(f.to_string())).expect("send");
    }

    /// Sends `insert` at `at`, as edit `op` on this tab's version.
    pub(super) fn sends(&mut self, op: u64, at: usize, insert: &str) {
        self.send(json!({"type":"edit","op":op,"root":"source","base":self.version,"hunks":[{"start":at,"end":at,"insert":insert}]}));
    }

    /// The same, and it lands.
    pub(super) fn types(&mut self, op: u64, at: usize, insert: &str) {
        self.sends(op, at, insert);
        let r = self.until("the edit's answer", |f| f["op"] == op);
        assert_eq!(r["type"], "ack", "the edit must land: {r}");
        self.version = r["version"].as_u64().unwrap_or_else(|| panic!("version: {r}"));
    }

    /// `insert` in place of `from..to`, as often as the edit rate asks for it.
    pub(super) fn settled(&mut self, op: u64, from: usize, to: usize, insert: &str) {
        loop {
            self.send(json!({"type":"edit","op":op,"root":"source","base":self.version,"hunks":[{"start":from,"end":to,"insert":insert}]}));
            let r = self.until("the edit's answer", |f| f["op"] == op);
            match r["error"]["details"]["retry_after_ms"].as_u64() {
                Some(ms) => std::thread::sleep(Duration::from_millis(ms)),
                None => {
                    assert_eq!(r["type"], "ack", "the edit must land: {}", r.to_string().chars().take(400).collect::<String>());
                    self.version = r["version"].as_u64().unwrap_or_else(|| panic!("version: {r}"));
                    return;
                }
            }
        }
    }
}

fn login(d: &Daemon, name: &str) -> String {
    let password = "correct-horse-battery-staple-9";
    let j = d.ok("POST", "/cli/auth/login", Some(json!({ "username": name, "password": password })));
    j["token"].as_str().unwrap_or_else(|| panic!("login: {j}")).to_string()
}

fn doc_id(w: &redb::WriteTransaction, name: &str) -> u64 {
    let paths = w.open_table(PATHS).expect("paths");
    let id = paths.iter().expect("iter").map(|kv| kv.expect("row")).find(|(k, _)| k.value().ends_with(name)).map(|(_, v)| v.value());
    id.unwrap_or_else(|| panic!("{name} is in the store"))
}

/// How many writers `pid` has in document `name`, in a store nobody holds.
fn writers(home: &Path, name: &str, pid: &str) -> usize {
    const CLIENTS: TableDefinition<(u64, u64), &str> = TableDefinition::new("clients");
    let db = redb::Database::open(store_path(home)).expect("the store");
    let w = db.begin_write().expect("write");
    let id = doc_id(&w, name);
    let t = w.open_table(CLIENTS).expect("the table");
    let n = t.range((id, 0)..=(id, u64::MAX)).expect("range").filter(|kv| kv.as_ref().expect("row").1.value() == pid).count();
    n
}

/// Two hours go by while the daemon is down: every moment a tab's writer was
/// put aside (`store/mod.rs`, a person writer's row: kind 2, its last 8
/// bytes when its lease ended) is two hours longer ago.
fn two_hours_pass(home: &Path, names: &[&str]) {
    const ROW: usize = 51;
    let db = redb::Database::open(store_path(home)).expect("the store");
    let w = db.begin_write().expect("write");
    for name in names {
        let id = doc_id(&w, name);
        let mut t = w.open_table(CLIENT_KINDS).expect("the table");
        let rows: Vec<((u64, u64), Vec<u8>)> =
            t.range((id, 0)..=(id, u64::MAX)).expect("range").map(|kv| kv.expect("row")).map(|(k, v)| (k.value(), v.value().to_vec())).collect();
        let mut aside = 0;
        for (k, mut row) in rows.into_iter().filter(|(_, row)| row.len() == ROW && row[0] == 2) {
            let at = u64::from_le_bytes(row[ROW - 8..].try_into().expect("8 bytes"));
            if at > 0 {
                row[ROW - 8..].copy_from_slice(&(at - 2 * 60 * 60 * 1000).to_le_bytes());
                t.insert(k, row.as_slice()).expect("insert");
                aside += 1;
            }
        }
        assert!(aside > 0, "{name}: a writer was put aside");
    }
    w.commit().expect("commit");
}

#[ignore = "known: a kit after v0.28.2 fills the version numbers skipped after a crash"]
#[test]
fn a_tab_asleep_through_restarts_knows_its_own_edit() {
    let root = std::env::temp_dir().join(format!("k2-slp-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(&root).expect("root");
    let root = root.canonicalize().expect("canonical root");
    let home = root.join("home");
    let ws = home.join("ws").join("papers");
    std::fs::create_dir_all(&ws).expect("workspace");
    const DOCS: [&str; 2] = ["landed.md", "lost.md"];
    for name in DOCS {
        std::fs::write(doc(&home, name), "asleep: ").expect("file");
    }

    // ── The laptop types, and goes to sleep with an edit unanswered ──
    let mut d = Daemon::start(&home, 0);
    d.set_up(&ws);
    for name in ["pat", "robin"] {
        d.ok("POST", "/cli/users/add", Some(json!({ "username": name, "password": "correct-horse-battery-staple-9", "mustChangePassword": false })));
    }
    let (pat, robin) = (login(&d, "pat"), login(&d, "robin"));
    // (the laptop's client id, the version it is at), per document
    let asleep = DOCS.map(|name| {
        let p = doc(&home, name);
        let mut watcher = open(&d, &robin, &p, "");
        let mut laptop = open(&d, &pat, &p, "");
        assert_eq!(laptop.text.as_deref(), Some("asleep: "));
        laptop.types(1, 8, "a");
        if name == "landed.md" {
            // It lands (the watcher sees it); the laptop reads no answer.
            laptop.sends(2, 9, SAME);
            let seen = watcher.until("the edit lands", |f| f["type"] == "change" && f["event"]["hunks"][0]["insert"] == SAME);
            assert_eq!(seen["event"]["client"].as_u64(), Some(laptop.client), "{seen}");
        }
        assert_eq!(d.ok("POST", "/cli/docs/flush", Some(json!({ "path": p })))["durable"], true);
        (laptop.client, laptop.version)
    });

    // ── Killed; started, the documents opened by somebody else; stopped ──
    d.kill();
    let mut d = Daemon::start(&home, 1);
    d.docs_up();
    let robin = login(&d, "robin");
    for name in DOCS {
        assert!(open(&d, &robin, &doc(&home, name), "").text.is_some(), "{name} after the kill");
    }
    d.stop();
    two_hours_pass(&home, &DOCS);

    // ── The same person, the same words, another machine; killed again ──
    let mut d = Daemon::start(&home, 2);
    d.docs_up();
    let pat = login(&d, "pat");
    let others = DOCS.map(|name| {
        let p = doc(&home, name);
        let mut desktop = open(&d, &pat, &p, "");
        let at = desktop.text.as_ref().expect("text").len();
        desktop.types(1, at, SAME);
        assert_eq!(d.ok("POST", "/cli/docs/flush", Some(json!({ "path": p })))["durable"], true);
        desktop.client
    });
    d.kill();
    for name in DOCS {
        assert_eq!(writers(&home, name, "person:pat"), 1, "{name}: the other machine wrote as the laptop's writer, or this test says nothing");
    }

    // ── The laptop wakes up ──
    let mut d = Daemon::start(&home, 3);
    d.docs_up();
    let pat = login(&d, "pat");
    for (n, name) in DOCS.into_iter().enumerate() {
        let ((old, at), other) = (asleep[n], others[n]);
        let mut back = open(&d, &pat, &doc(&home, name), &format!("&resume={at}&prev={old}"));
        assert_eq!(back.text, None, "{name}: the resume is covered, also after the restarts");
        assert_eq!(BTreeSet::from([old, other, back.client]).len(), 3, "{name}: three connections, three client ids");
        back.send(json!({"type":"since","op":2,"version":at}));
        let since = back.until("since", |f| f["op"] == 2);
        assert_eq!(since["type"], "events", "{name}: {since}");
        let events = since["events"].as_array().expect("events");
        let named: Vec<u64> = events.iter().map(|e| e["client"].as_u64().expect("client")).collect();
        // What the app takes for its unanswered edit (`LiveText.isOwn`).
        let lost = json!([{"start": 9, "end": 9, "insert": SAME}]);
        let own = events.iter().filter(|e| e["kind"] == "edit" && e["hunks"] == lost && [old, back.client].contains(&e["client"].as_u64().expect("client"))).count();
        if name == "landed.md" {
            assert_eq!((named, own), (vec![old, other], 1), "{name}: exactly its own edit: {since}");
        } else {
            assert_eq!((named, own), (vec![other], 0), "{name}: the other machine's words aren't its own: {since}");
        }
        let end = "asleep: a".len() + events.len();
        back.types(3, end, "!");
        let want = format!("asleep: a{}!", SAME.repeat(events.len()));
        assert_eq!(String::from_utf8(read(&d, &doc(&home, name))).expect("text"), want, "{name}: nothing lost, nothing twice");
    }
    d.stop();
    let _ = std::fs::remove_dir_all(&root);
}

/// Today's answer (kit v0.28.2) after a crash somebody typed after: the kit
/// skips the version numbers the crash may have lost and replays no change
/// across them, so a tab that comes back gets the whole text. Its edit that
/// had landed without an answer is in it, once. When this goes red because
/// the changes come instead, the kit fills those numbers: take it out, and
/// the mark off [`a_tab_asleep_through_restarts_knows_its_own_edit`].
#[test]
fn a_tab_back_after_a_crash_somebody_typed_after_gets_the_whole_text() {
    let root = std::env::temp_dir().join(format!("k2-crs-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(&root).expect("root");
    let root = root.canonicalize().expect("canonical root");
    let home = root.join("home");
    let ws = home.join("ws").join("papers");
    std::fs::create_dir_all(&ws).expect("workspace");
    let p = doc(&home, "crash.md");
    std::fs::write(&p, "crash: ").expect("file");

    let mut d = Daemon::start(&home, 0);
    d.set_up(&ws);
    let owner = d.owner.clone();
    let mut watcher = open(&d, &owner, &p, "");
    let mut tab = open(&d, &owner, &p, "");
    tab.types(1, 7, "a");
    tab.sends(2, 8, SAME);
    watcher.until("the edit lands", |f| f["type"] == "change" && f["event"]["hunks"][0]["insert"] == SAME);
    assert_eq!(d.ok("POST", "/cli/docs/flush", Some(json!({ "path": p })))["durable"], true);
    let (old, at) = (tab.client, tab.version);
    d.kill();

    let mut d = Daemon::start(&home, 1);
    d.docs_up();
    let owner = d.owner.clone();
    let mut other = open(&d, &owner, &p, "");
    let end = other.text.as_ref().expect("text").len();
    other.types(1, end, "?");
    let mut back = open(&d, &owner, &p, &format!("&resume={at}&prev={old}"));
    assert_eq!(back.text.as_deref(), Some("crash: az?"), "the whole text: both edits, each once");
    back.send(json!({"type":"since","op":3,"version":at}));
    let since = back.until("since", |f| f["op"] == 3);
    assert_eq!((&since["type"], &since["error"]["id"]), (&json!("refused"), &json!("MPC-E112")), "{since}");
    d.stop();
    let _ = std::fs::remove_dir_all(&root);
}
