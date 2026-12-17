//! A rename or a move in the app's file list keeps the document: its history,
//! named versions, approvals, comments and file shares are found under the new
//! name. Headless: the real dispatcher and the real docs runtime (the vendored
//! kit, a temp store), driven over HTTP and the Live socket.
//!
//! The file list sends `POST /cli/fs/rename` and `POST /cli/fs/move` (an App
//! guest the same two, with a workspace and relative paths). The store keeps a
//! document under `{workspace id, relative path}`, so a rename moves its entries
//! along.
//!
//! Comments live on any-file documents only (a text document has none), so the
//! Markdown cases check the named version and a pending approval, and the
//! any-file cases check the comment.
//!
//! The docs runtime is process-wide and some cases end it: one process per test.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use k2_docs::mpc_base::store::{DocKey, DocStore};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

use crate::support::app_fixture::*;

const PW: &str = "s3cret-horse-staple";

/// A daemon with the docs runtime up and the Markdown, text and any-file cores on.
struct Rig {
    env: Env,
    port: u16,
    ws: Ws,
    _daemon: k2_daemon::test_harness::TestDaemon,
}

async fn cores(on: &[(&str, bool)]) {
    let after: std::collections::BTreeMap<String, bool> = on.iter().map(|(c, on)| (c.to_string(), *on)).collect();
    let r = tokio::task::spawn_blocking(move || k2_daemon::docs::cores::sync_multiplayer_cores(&after, "owner-token")).await.expect("flip");
    for (c, want) in on {
        assert_eq!(k2_daemon::docs::cores::is_on(c), *want, "{c}: {r:?}");
    }
}

impl Rig {
    async fn new() -> Rig {
        let rig = Rig::without_docs().await;
        tokio::task::spawn_blocking(k2_daemon::docs::start).await.expect("docs start");
        assert!(k2_daemon::docs::live_ready(), "the docs runtime is up: {}", k2_daemon::docs::pool_json());
        cores(&[("markdown", true), ("text", true), ("any-file", true)]).await;
        rig
    }

    async fn without_docs() -> Rig {
        let env = setup(&[]);
        let daemon = k2_daemon::test_harness::start(OWNER).await;
        let ws = seed_ws(&env, "demo");
        Rig { env, port: daemon.port, ws, _daemon: daemon }
    }

    fn write(&self, rel: &str, body: &[u8]) {
        let p = self.ws.path.join(rel);
        std::fs::create_dir_all(p.parent().expect("a folder")).expect("folder");
        std::fs::write(p, body).expect("write");
    }

    fn text(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.path.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn abs(&self, rel: &str) -> String {
        self.ws.path.join(rel).to_string_lossy().into_owned()
    }

    /// The names in a folder, as the disk spells them.
    fn names(&self, rel: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.ws.path.join(rel))
            .unwrap_or_else(|e| panic!("{rel}: {e}"))
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// `POST /cli/docs/<verb>` as the owner; 200 or the test fails.
    async fn doc(&self, verb: &str, rel: &str, mut body: Value) -> Value {
        body["workspace"] = json!(self.ws.handle);
        body["path"] = json!(rel);
        let r = post(self.port, &format!("/cli/docs/{verb}"), OWNER, body).await;
        assert_eq!(r.status, 200, "docs/{verb} {rel}: {}", r.body);
        r.json()
    }

    async fn ask(&self, verb: &str, rel: &str) -> Value {
        let r = get(self.port, &format!("/cli/docs/{verb}"), OWNER, &format!("workspace={}&path={}", enc(&self.ws.handle), enc(rel))).await;
        assert_eq!(r.status, 200, "docs/{verb} {rel}: {}", r.body);
        r.json()
    }

    /// What a person sees of the document's past: its changes, its named
    /// versions, its approvals and (an any-file document) its comments.
    async fn history(&self, rel: &str) -> Value {
        let log = self.ask("log", rel).await;
        let blob = self.ask("status", rel).await["tier"] == json!(0);
        let changes: Vec<Value> = log["log"]
            .as_array()
            .unwrap_or_else(|| panic!("a log: {log}"))
            .iter()
            .filter(|i| blob || i["type"] == "change")
            .map(|i| json!({ "n": i["change"], "id": i["id"], "by": i["author"], "atMs": i["atMs"], "size": i["size"], "added": i["linesAdded"] }))
            .collect();
        let versions = self.ask("versions", rel).await;
        let named: Vec<Value> = versions["versions"]
            .as_array()
            .unwrap_or_else(|| panic!("versions: {versions}"))
            .iter()
            .filter(|v| !v["name"].is_null())
            .map(|v| json!([v["id"], v["name"]]))
            .collect();
        let comments = match blob {
            true => self.doc("tool", rel, json!({ "argv": ["comments"] })).await["stdout"].clone(),
            false => Value::Null,
        };
        json!({ "changes": changes, "named": named, "approvals": self.ask("approvals", rel).await["approvals"], "comments": comments })
    }

    /// A text document with three versions, one named, and an approval an
    /// agent's edit is waiting for. Returns its history.
    async fn text_doc(&self, rel: &str) -> Value {
        let first = format!("{rel}, first line\n");
        self.write(rel, first.as_bytes());
        self.doc("write", rel, json!({ "base": "live", "text": format!("{first}second line\n") })).await;
        self.doc("name", rel, json!({ "name": format!("draft of {rel}") })).await;
        let r = post(
            self.port,
            "/cli/docs/write",
            &passport(&self.ws),
            json!({ "path": rel, "base": "live", "text": format!("{first}second line\nthird line\n"), "onBehalfOf": "owner" }),
        )
        .await;
        assert_eq!(r.status, 200, "the agent's edit of {rel}: {}", r.body);
        let h = self.history(rel).await;
        assert!(h["changes"].as_array().is_some_and(|c| c.len() >= 2), "{rel} has changes: {h}");
        assert_eq!(h["named"].as_array().map(Vec::len), Some(1), "{rel} has a named version: {h}");
        assert_eq!(h["approvals"].as_array().map(Vec::len), Some(1), "{rel} has an approval: {h}");
        h
    }

    /// An any-file document with three versions, one named, and a comment.
    async fn blob_doc(&self, rel: &str, magic: &[u8]) -> Value {
        use base64::Engine as _;
        let bytes = |n: u8| [magic, &[0, 159, 146, 150, n][..]].concat();
        self.write(rel, &bytes(1));
        for n in 2..=3u8 {
            let at = self.ask("status", rel).await;
            assert_eq!(at["tier"], json!(0), "{rel} is an any-file document: {at}");
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes(n));
            self.doc("write", rel, json!({ "base": at["version"].to_string(), "bytesB64": b64 })).await;
            if n == 2 {
                self.doc("name", rel, json!({ "name": format!("draft of {rel}") })).await;
            }
        }
        let c = self.doc("tool", rel, json!({ "argv": ["comment", "--doc", "--body", format!("a note on {rel}")] })).await;
        assert_eq!(c["exit"], json!(0), "the comment on {rel}: {c}");
        let h = self.history(rel).await;
        assert_eq!(h["changes"].as_array().map(Vec::len), Some(3), "{rel} has three versions: {h}");
        assert_eq!(h["named"].as_array().map(Vec::len), Some(1), "{rel}: {h}");
        assert!(h["comments"].as_str().is_some_and(|s| s.contains(&format!("a note on {rel}"))), "{rel}: {h}");
        h
    }

    /// The file list's rename; the path it answers.
    async fn rename(&self, rel: &str, name: &str) -> String {
        let r = post(self.port, "/cli/fs/rename", OWNER, json!({ "old_path": self.abs(rel), "new_name": name })).await;
        assert_eq!(r.status, 200, "rename {rel} to {name}: {}", r.body);
        r.json()["path"].as_str().expect("the new path").to_string()
    }

    /// The file list's move (drag and drop, cut and paste).
    async fn mv(&self, rels: &[&str], dir: &str) {
        let sources: Vec<String> = rels.iter().map(|r| self.abs(r)).collect();
        let r = post(self.port, "/cli/fs/move", OWNER, json!({ "sources": sources, "destination": self.abs(dir) })).await;
        assert_eq!(r.status, 200, "move {rels:?} to {dir}: {}", r.body);
    }

    async fn kept(&self, rel: &str, before: &Value, what: &str) {
        let now = self.history(rel).await;
        assert_eq!(&now, before, "{what}: {rel} opens with its own history");
    }
}

/// Every document in the store, by walking its ids: `(key, names of its versions)`.
fn stored() -> Vec<(DocKey, Vec<String>)> {
    let rt = k2_daemon::docs::runtime().expect("the docs runtime");
    let store: std::sync::Arc<DocStore> = rt.store().expect("the store");
    (1..200u64)
        .filter_map(|id| store.meta(id).ok().map(|m| (id, m.key)))
        .map(|(id, key)| {
            let names = store.version_infos(id).expect("versions").into_iter().filter_map(|v| v.name).collect();
            (key, names)
        })
        .collect()
}

// ── A Live tab ───────────────────────────────────────────────────────

type Sock = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The next frame of type `ty`; others are passed over. Ten seconds at most.
async fn frame(s: &mut Sock, ty: &str) -> Value {
    let wait = async {
        loop {
            match s.next().await {
                Some(Ok(Message::Text(t))) => {
                    let v: Value = serde_json::from_str(&t).unwrap_or_else(|e| panic!("a frame ({e}): {t}"));
                    if v["type"] == ty {
                        return v;
                    }
                    assert_ne!(v["type"], "closed", "waiting for {ty}: {v}");
                }
                Some(Ok(Message::Close(c))) => panic!("the socket closed ({c:?}) waiting for {ty}"),
                Some(Ok(_)) => {}
                other => panic!("the socket ended ({other:?}) waiting for {ty}"),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait).await.unwrap_or_else(|_| panic!("no {ty} frame came"))
}

/// A tab on `abs`, with its welcome frame.
async fn tab(port: u16, abs: &str) -> (Sock, Value) {
    let url = format!("ws://127.0.0.1:{port}/cli/docs/live?token={}&doc={}&root=source", enc(OWNER), enc(abs));
    let (mut s, _) = tokio_tungstenite::connect_async(&url).await.unwrap_or_else(|e| panic!("the Live socket opens: {e}"));
    let w = frame(&mut s, "welcome").await;
    (s, w)
}

/// Type `insert` at the end of what `welcome` showed; returns once the daemon took it.
async fn type_at_end(s: &mut Sock, welcome: &Value, insert: &str) {
    let end = welcome["text"].as_str().expect("the text").len();
    let edit = json!({ "type": "edit", "op": 1, "root": "source", "base": welcome["version"], "hunks": [{ "start": end, "end": end, "insert": insert }] });
    s.send(Message::Text(edit.to_string())).await.expect("send");
    frame(s, "ack").await;
}

// ── a: one file ──────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_renamed_markdown_file_keeps_its_history_and_its_file_share() {
    let rig = Rig::new().await;
    let other = seed_ws(&rig.env, "other");
    let before = rig.text_doc("plan.md").await;
    rig.doc("share", "plan.md", json!({ "with": other.handle, "history": true })).await;

    assert_eq!(rig.rename("plan.md", "roadmap.md").await, rig.abs("roadmap.md"));

    rig.kept("roadmap.md", &before, "a rename").await;
    let shares = get(rig.port, "/cli/docs/shares", OWNER, &format!("workspace={}", rig.ws.handle)).await;
    assert_eq!(shares.json()["shares"][0]["path"], "roadmap.md", "the share follows the file: {}", shares.body);
    assert!(stored().iter().all(|(k, _)| k.path != "plan.md"), "nothing is left under the old name: {:?}", stored());
}

// ── b: open in a tab, an edit not on disk yet ────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_an_open_tabs_unwritten_edit_lands_in_the_renamed_file() {
    let rig = Rig::new().await;
    rig.write("notes.md", b"hello\n");
    let (mut open, welcome) = tab(rig.port, &rig.abs("notes.md")).await;
    type_at_end(&mut open, &welcome, "typed just before the rename\n").await;

    rig.rename("notes.md", "renamed.md").await;

    let want = "hello\ntyped just before the rename\n";
    assert_eq!(rig.text("renamed.md"), want, "the edit is in the renamed file");
    // The tab is told, with the new name.
    let closed = frame(&mut open, "closed").await;
    assert_eq!((&closed["reason"], &closed["path"]), (&json!("moved"), &json!("renamed.md")), "{closed}");
    // It opens there with the edit's author in the log, and goes on editing.
    let (mut again, welcome) = tab(rig.port, &rig.abs("renamed.md")).await;
    assert_eq!(welcome["text"], want);
    type_at_end(&mut again, &welcome, "and after it\n").await;
    rig.doc("flush", "renamed.md", json!({})).await;
    assert_eq!(rig.text("renamed.md"), format!("{want}and after it\n"));
    let h = rig.history("renamed.md").await;
    assert!(h["changes"].as_array().is_some_and(|c| c.len() >= 2), "both edits are in one log: {h}");
    // A write-back ran (the flush), and the old name did not come back.
    assert!(!rig.ws.path.join("notes.md").exists(), "the old name stays gone: {:?}", rig.names(""));
}

/// Two windows on one document, both typing up to the rename: both are told
/// the new name, both go on there in one document, and every edit the daemon
/// took is in the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_two_windows_go_on_under_the_new_name_and_lose_nothing() {
    let rig = Rig::new().await;
    rig.write("notes.md", b"hello\n");
    let (mut one, w1) = tab(rig.port, &rig.abs("notes.md")).await;
    let (mut two, w2) = tab(rig.port, &rig.abs("notes.md")).await;
    tokio::join!(type_at_end(&mut one, &w1, "from window one\n"), type_at_end(&mut two, &w2, "from window two\n"));

    rig.rename("notes.md", "renamed.md").await;

    let text = rig.text("renamed.md");
    for line in ["hello\n", "from window one\n", "from window two\n"] {
        assert_eq!(text.matches(line).count(), 1, "{line:?} is in the renamed file once: {text:?}");
    }
    for s in [&mut one, &mut two] {
        let closed = frame(s, "closed").await;
        assert_eq!((&closed["reason"], &closed["path"]), (&json!("moved"), &json!("renamed.md")), "{closed}");
    }
    let (mut one, w1) = tab(rig.port, &rig.abs("renamed.md")).await;
    let (mut two, w2) = tab(rig.port, &rig.abs("renamed.md")).await;
    assert_eq!((w1["text"].as_str(), w2["text"].as_str()), (Some(text.as_str()), Some(text.as_str())), "both windows open the same text");
    type_at_end(&mut one, &w1, "one goes on\n").await;
    assert_eq!(frame(&mut two, "change").await["event"]["hunks"][0]["insert"], "one goes on\n", "window two sees window one type");
    type_at_end(&mut two, &w2, "two goes on\n").await;
    rig.doc("flush", "renamed.md", json!({})).await;
    let end = rig.text("renamed.md");
    assert!(end.starts_with(&text) && end.contains("one goes on\n") && end.contains("two goes on\n"), "{end:?}");
    assert!(!rig.ws.path.join("notes.md").exists(), "the old name stays gone");
}

// ── c: folders ───────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn c_a_file_moved_to_another_folder_keeps_its_history() {
    let rig = Rig::new().await;
    std::fs::create_dir_all(rig.ws.path.join("archive")).expect("folder");
    let (a, b) = (rig.text_doc("alpha.md").await, rig.blob_doc("photo.png", b"\x89PNG\r\n").await);
    rig.mv(&["alpha.md", "photo.png"], "archive").await;
    rig.kept("archive/alpha.md", &a, "a move").await;
    rig.kept("archive/photo.png", &b, "a move").await;
    // A name already taken there: the file lands under a free one, history with it.
    let second = rig.text_doc("alpha.md").await;
    rig.mv(&["alpha.md"], "archive").await;
    rig.kept("archive/alpha copy.md", &second, "a move onto a taken name").await;
    rig.kept("archive/alpha.md", &a, "the file already there").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn c_a_renamed_or_moved_folder_keeps_every_document_in_it() {
    let rig = Rig::new().await;
    std::fs::create_dir_all(rig.ws.path.join("done")).expect("folder");
    let top = rig.text_doc("site/index.md").await;
    let deep = rig.text_doc("site/pages/about/team.md").await;
    let pic = rig.blob_doc("site/pages/logo.png", b"\x89PNG\r\n").await;
    // A folder whose name only starts the same is none of its business.
    let near = rig.text_doc("site-old/index.md").await;

    let store = k2_daemon::docs::runtime().expect("the docs runtime").store().expect("the store");
    let before = store.commits();
    rig.rename("site", "web").await;
    // Its three documents moved, and that is on disk before the answer.
    assert!(store.durable_through() >= before + 3, "{} on disk of {}, {before} before", store.durable_through(), store.commits());
    drop(store);
    rig.kept("web/index.md", &top, "a folder rename").await;
    rig.kept("web/pages/about/team.md", &deep, "a folder rename").await;
    rig.kept("web/pages/logo.png", &pic, "a folder rename").await;
    rig.kept("site-old/index.md", &near, "a neighbour").await;

    rig.mv(&["web"], "done").await;
    rig.kept("done/web/index.md", &top, "a folder move").await;
    rig.kept("done/web/pages/about/team.md", &deep, "a folder move").await;
    rig.kept("done/web/pages/logo.png", &pic, "a folder move").await;
}

// ── d: upper and lower case only ─────────────────────────────────────

/// On a case-insensitive disk (a Mac) the new name "exists" already: it is the
/// file itself. On Linux it doesn't. The outcome is the same on both, so this
/// runs on both.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d_a_rename_of_the_case_alone_keeps_the_history() {
    let rig = Rig::new().await;
    let before = rig.text_doc("Docs/Report.md").await;
    rig.rename("Docs/Report.md", "report.md").await;
    assert_eq!(rig.names("Docs"), ["report.md"]);
    rig.kept("Docs/report.md", &before, "a case-only rename").await;
    rig.rename("Docs", "docs").await;
    rig.kept("docs/report.md", &before, "a case-only folder rename").await;
    assert_eq!(stored().len(), 1, "one document, one history: {:?}", stored());
}

/// `doc mv` of the case alone: on a disk that ignores case the new name
/// "exists", and it is the document itself. Any other existing name, its own
/// included, is still refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d_doc_mv_of_the_case_alone_keeps_the_history() {
    let rig = Rig::new().await;
    let before = rig.text_doc("Docs/Report.md").await;
    rig.write("Docs/other.md", b"another file\n");
    for taken in ["Docs/other.md", "Docs/Report.md"] {
        let r = post(rig.port, "/cli/docs/mv", OWNER, json!({ "workspace": rig.ws.handle, "path": "Docs/Report.md", "to": taken })).await;
        assert!(r.status == 409 && r.body.contains("already exists"), "mv onto {taken}: {} {}", r.status, r.body);
    }
    rig.doc("mv", "Docs/Report.md", json!({ "to": "Docs/report.md" })).await;
    assert_eq!(rig.names("Docs"), ["other.md", "report.md"]);
    rig.kept("Docs/report.md", &before, "doc mv of the case alone").await;
    assert_eq!(rig.text("Docs/other.md"), "another file\n");
}

// ── e: undo (the same two routes, the other way) ─────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e_undo_of_a_rename_and_of_a_move_brings_the_history_back() {
    let rig = Rig::new().await;
    std::fs::create_dir_all(rig.ws.path.join("archive")).expect("folder");
    let before = rig.text_doc("plan.md").await;
    rig.rename("plan.md", "roadmap.md").await;
    rig.kept("roadmap.md", &before, "the rename").await;
    rig.rename("roadmap.md", "plan.md").await;
    rig.kept("plan.md", &before, "the rename undone").await;
    rig.mv(&["plan.md"], "archive").await;
    rig.kept("archive/plan.md", &before, "the move").await;
    rig.mv(&["archive/plan.md"], "").await;
    rig.kept("plan.md", &before, "the move undone").await;
}

/// What can't come along stays where it is and is found again on the way
/// back: another workspace (its own store space), or another kind of document.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e_undo_finds_a_history_that_had_to_stay_behind() {
    let rig = Rig::new().await;
    let other = seed_ws(&rig.env, "other");
    let before = rig.text_doc("plan.md").await;
    let move_it = |from: String, to: String| {
        let port = rig.port;
        async move {
            let r = post(port, "/cli/fs/move", OWNER, json!({ "sources": [from], "destination": to })).await;
            assert_eq!(r.status, 200, "{}", r.body);
        }
    };
    move_it(rig.abs("plan.md"), other.path.to_string_lossy().into_owned()).await;
    let there = get(rig.port, "/cli/docs/versions", OWNER, &format!("workspace={}&path=plan.md", other.handle)).await;
    assert_eq!(there.status, 200, "it opens in the other workspace: {}", there.body);
    assert!(!there.body.contains("draft of plan.md"), "the other workspace starts its own history: {}", there.body);
    move_it(other.path.join("plan.md").to_string_lossy().into_owned(), rig.abs("")).await;
    rig.kept("plan.md", &before, "moved to another workspace and back").await;

    // A Markdown file can't be a plain text document (nor the other way).
    rig.rename("plan.md", "plan.txt").await;
    let text = rig.ask("read", "plan.txt").await;
    assert_eq!(text["text"], rig.text("plan.txt"), "it opens under its new kind: {text}");
    rig.rename("plan.txt", "plan.md").await;
    rig.kept("plan.md", &before, "another ending and back").await;
}

// ── f: an App guest's two routes ─────────────────────────────────────

/// A guest login holding files:read and files:write in `ws`, writing only in `folder`.
async fn guest(port: u16, ws: &Ws, folder: &str) -> String {
    let ok = |path: &'static str, body: Value| async move {
        let r = post(port, path, OWNER, body).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
    };
    ok("/cli/skin/roles", json!({ "name": "crew" })).await;
    ok("/cli/skin/roles/room", json!({ "name": "crew", "handle": ws.handle, "caps": ["files:read", "files:write"] })).await;
    ok("/cli/skin/roles/paths", json!({ "name": "crew", "handle": ws.handle, "write": [folder] })).await;
    ok("/cli/skin/users", json!({ "username": "alice" })).await;
    k2_daemon::test_harness::guest_with_own_password("alice", PW);
    ok("/cli/skin/roles/assign", json!({ "username": "alice", "role": "crew" })).await;
    let body = json!({ "username": "alice", "password": PW }).to_string();
    let r = tokio::task::spawn_blocking(move || req_blocking(port, "POST", "/cli/skin/login", Some(body))).await.expect("login");
    assert_eq!(r.status, 200, "login: {}", r.body);
    r.json()["token"].as_str().expect("token").to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn f_an_app_guests_rename_and_move_keep_the_history() {
    let rig = Rig::new().await;
    std::fs::create_dir_all(rig.ws.path.join("shared/done")).expect("folder");
    let mine = rig.text_doc("shared/plan.md").await;
    let private = rig.text_doc("private/notes.md").await;
    let pass = guest(rig.port, &rig.ws, "shared").await;
    let h = rig.ws.handle.clone();

    let r = post(rig.port, "/cli/fs/rename", &pass, json!({ "workspace": h, "path": "shared/plan.md", "new_name": "roadmap.md" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    rig.kept("shared/roadmap.md", &mine, "a guest's rename").await;
    let r = post(rig.port, "/cli/fs/move", &pass, json!({ "workspace": h, "sources": ["shared/roadmap.md"], "destination": "shared/done" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    rig.kept("shared/done/roadmap.md", &mine, "a guest's move").await;

    // Outside its folder: refused before anything moves, file or history.
    let r = post(rig.port, "/cli/fs/rename", &pass, json!({ "workspace": h, "path": "private/notes.md", "new_name": "other.md" })).await;
    assert_eq!(r.status, 403, "{}", r.body);
    for (from, to) in [("private/notes.md", "shared"), ("shared/done/roadmap.md", "private")] {
        let r = post(rig.port, "/cli/fs/move", &pass, json!({ "workspace": h, "sources": [from], "destination": to })).await;
        assert_eq!(r.status, 403, "{from} to {to}: {}", r.body);
    }
    rig.kept("private/notes.md", &private, "a refused rename and move").await;
    rig.kept("shared/done/roadmap.md", &mine, "a refused move").await;

    // A guest reads no document's history, its own file's included.
    for rel in ["shared/done/roadmap.md", "private/notes.md"] {
        for verb in ["log", "versions", "read"] {
            let r = get(rig.port, &format!("/cli/docs/{verb}"), &pass, &format!("workspace={h}&path={}", enc(rel))).await;
            assert_eq!(r.status, 403, "docs/{verb} {rel} for a guest: {}", r.body);
        }
    }
}

/// A guest's file errors use room-relative paths; a person's use the whole path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn f_guest_file_errors_use_room_relative_paths() {
    let rig = Rig::without_docs().await;
    rig.write("shared/a.txt", b"a");
    rig.write("shared/b.txt", b"b");
    std::fs::create_dir_all(rig.ws.path.join("shared/sub")).expect("folder");
    let pass = guest(rig.port, &rig.ws, "shared").await;
    let h = &rig.ws.handle;
    let (mut saw_relative, root) = (false, rig.ws.path.to_string_lossy().into_owned());
    for (route, body) in [
        ("/cli/fs/rename", json!({ "workspace": h, "path": "shared/a.txt", "new_name": "b.txt" })),
        ("/cli/fs/create", json!({ "workspace": h, "path": "shared/a.txt" })),
        ("/cli/fs/move", json!({ "workspace": h, "sources": ["shared/sub"], "destination": "shared/sub" })),
        ("/cli/fs/move", json!({ "workspace": h, "sources": ["shared/a.txt"], "destination": "shared/none/deep" })),
        ("/cli/fs/copy", json!({ "workspace": h, "sources": ["shared/a.txt"], "destination": "shared/none/deep" })),
        ("/cli/fs/write-file", json!({ "workspace": h, "path": "shared/sub", "content": "x" })),
        ("/cli/fs/upload-binary", json!({ "workspace": h, "dir": "shared/a.txt", "filename": "x.txt", "base64": "eA==" })),
    ] {
        let r = post(rig.port, route, &pass, body.clone()).await;
        assert_ne!(r.status, 200, "{route} {body} must be refused: {}", r.body);
        assert!(!r.body.contains(&root) && !r.body.contains("ws-demo"), "{route} uses room-relative paths: {}", r.body);
        saw_relative |= r.body.contains("Already exists: shared/b.txt");
    }
    assert!(saw_relative, "the rename's refusal names the guest's own path");
    let r = post(rig.port, "/cli/fs/rename", OWNER, json!({ "old_path": rig.abs("shared/a.txt"), "new_name": "b.txt" })).await;
    assert!(r.status == 400 && r.body.contains(&rig.abs("shared/b.txt")), "a person sees the whole path: {}", r.body);
}

/// What a guest's successful file calls answer, field by field, as Apps in the
/// field have it: every path is relative to the room, and goes back in as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn f_a_guests_successful_answers_stay_as_they_are() {
    let rig = Rig::without_docs().await;
    rig.write("shared/a.txt", b"a");
    std::fs::create_dir_all(rig.ws.path.join("shared/sub")).expect("folder");
    let pass = guest(rig.port, &rig.ws, "shared").await;
    let h = rig.ws.handle.clone();
    let (port, root) = (rig.port, rig.ws.path.to_string_lossy().into_owned());
    let send = |route: &'static str, mut body: Value| {
        let (pass, root, h) = (pass.clone(), root.clone(), h.clone());
        async move {
            body["workspace"] = json!(h);
            let r = post(port, route, &pass, body).await;
            assert!(r.status == 200 && !r.body.contains(&root), "{route}: {} {}", r.status, r.body);
            r.json()
        }
    };
    let read = |route: &'static str, rel: &'static str| {
        let (pass, root, h) = (pass.clone(), root.clone(), h.clone());
        async move {
            let r = get(port, route, &pass, &format!("workspace={h}&path={}", enc(rel))).await;
            assert!(r.status == 200 && !r.body.contains(&root), "{route}: {} {}", r.status, r.body);
            r.json()
        }
    };
    let timeless = |mut v: Value| {
        let at = v.as_object_mut().expect("an object").remove("modifiedAt");
        assert!(at.is_some_and(|t| t.is_number()), "modifiedAt is a number");
        v
    };

    assert_eq!(read("/cli/fs/read-file", "shared/a.txt").await, json!({ "content": "a", "path": "shared/a.txt", "name": "a.txt" }));
    assert_eq!(read("/cli/fs/read-binary", "shared/a.txt").await, json!({ "base64": "YQ==" }));
    assert_eq!(read("/cli/fs/read-range", "shared/a.txt").await, json!({ "base64": "YQ==", "len": 1, "size": 1, "eof": true }));
    assert_eq!(
        timeless(read("/cli/fs/stat", "shared/a.txt").await),
        json!({ "name": "a.txt", "path": "shared/a.txt", "kind": "file", "size": 1, "ext": "txt", "mime": "text/plain" })
    );
    let list = read("/cli/fs/read-dir", "shared").await;
    let list: Vec<Value> = list.as_array().expect("a list").iter().cloned().map(timeless).map(|mut e| { e.as_object_mut().expect("entry").remove("size"); e }).collect();
    assert_eq!(
        list,
        [json!({ "name": "sub", "path": "shared/sub", "isDirectory": true }), json!({ "name": "a.txt", "path": "shared/a.txt", "isDirectory": false })]
    );

    let done = json!({ "success": true });
    assert_eq!(send("/cli/fs/write-file", json!({ "path": "shared/w.txt", "content": "w" })).await, done);
    assert_eq!(send("/cli/fs/create", json!({ "path": "shared/c.txt" })).await, done);
    assert_eq!(send("/cli/fs/copy", json!({ "sources": ["shared/a.txt"], "destination": "shared/sub" })).await, json!({ "success": true, "skipped": 0 }));
    assert_eq!(send("/cli/fs/move", json!({ "sources": ["shared/w.txt"], "destination": "shared/sub" })).await, done);
    let renamed = send("/cli/fs/rename", json!({ "path": "shared/c.txt", "new_name": "d.txt" })).await;
    assert_eq!(renamed, json!({ "path": "shared/d.txt" }));
    let up = send("/cli/fs/upload-binary", json!({ "dir": "shared", "filename": "u.txt", "base64": "dQ==" })).await;
    assert_eq!(up, json!({ "path": "shared/u.txt", "size": 1 }));
    let part = |offset: u64, last: bool| json!({ "dir": "shared", "filename": "p.txt", "upload_id": "u1", "offset": offset, "base64": "cA==", "is_last": last });
    assert_eq!(send("/cli/fs/upload-chunk", part(0, false)).await, json!({ "received": 1, "done": false }));
    assert_eq!(send("/cli/fs/upload-chunk", part(1, true)).await, json!({ "path": "shared/p.txt", "done": true, "size": 2 }));
    let session = send("/cli/fs/upload/create", json!({ "dir": "shared", "filename": "big.bin", "size": 4 })).await;
    assert_eq!(session["dir"], "shared", "{session}");

    // Each path goes straight into the next call.
    for path in [&renamed["path"], &up["path"], &list[1]["path"]] {
        let next = send("/cli/fs/rename", json!({ "path": path, "new_name": format!("next-{}", path.as_str().expect("path").rsplit('/').next().expect("name")) })).await;
        assert!(next["path"].as_str().is_some_and(|p| p.starts_with("shared/next-")), "{next}");
    }
}

// ── g: every kind of file ────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn g_a_deck_a_pdf_an_image_and_plain_text_keep_history_and_comments() {
    let rig = Rig::new().await;
    for (old, new, magic) in [
        ("talk.pptx", "keynote.pptx", &b"PK\x03\x04"[..]),
        ("quote.pdf", "offer.pdf", b"%PDF-1.7"),
        ("photo.png", "cover.png", b"\x89PNG\r\n"),
    ] {
        let before = rig.blob_doc(old, magic).await;
        rig.rename(old, new).await;
        rig.kept(new, &before, "an any-file document").await;
    }
    let before = rig.text_doc("run.sh").await;
    rig.rename("run.sh", "start.py").await;
    rig.kept("start.py", &before, "a text document").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn g_a_board_file_renames_and_moves_as_before() {
    let rig = Rig::new().await;
    std::fs::create_dir_all(rig.ws.path.join("boards")).expect("folder");
    rig.write("Ideas.k5board", b"{}\n");
    assert_eq!(rig.rename("Ideas.k5board", "Road map.k5board").await, rig.abs("Road map.k5board"));
    rig.mv(&["Road map.k5board"], "boards").await;
    assert_eq!(rig.names("boards"), ["Road map.k5board"]);
    assert_eq!(rig.text("boards/Road map.k5board"), "{}\n");
    assert!(stored().is_empty(), "a board is never a stored document: {:?}", stored());
}

// ── h: reusing a path starts a fresh history ─────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn h_a_rename_onto_a_reused_path_starts_fresh() {
    let rig = Rig::new().await;
    let alpha = rig.text_doc("alpha.md").await;
    rig.text_doc("beta.md").await;
    // beta.md is still open in a tab.
    let (mut open, _) = tab(rig.port, &rig.abs("beta.md")).await;
    let r = post(rig.port, "/cli/fs/delete", OWNER, json!({ "paths": [rig.abs("beta.md")], "permanent": true })).await;
    assert_eq!(r.status, 200, "{}", r.body);

    rig.rename("alpha.md", "beta.md").await;
    let text = rig.text("beta.md");
    assert!(text.starts_with("alpha.md, first line"), "the file is alpha's: {text}");
    rig.kept("beta.md", &alpha, "a rename onto a reused path").await;
    frame(&mut open, "closed").await;
    rig.doc("flush", "beta.md", json!({})).await;
    assert_eq!(rig.text("beta.md"), text, "the closed tab writes nothing into it");
    // The prior entry is kept whole, under its set-aside name.
    let all = stored();
    let old: Vec<_> = all.iter().filter(|(_, names)| names.contains(&"draft of beta.md".to_string())).collect();
    assert_eq!(old.len(), 1, "beta's prior entry is kept, once: {all:?}");
    let aside = old[0].0.path.clone();
    assert!(aside.starts_with("beta (earlier history ") && aside.ends_with(").md") && !rig.ws.path.join(&aside).exists(), "{all:?}");
    // A file of that name opens it, with every version.
    rig.write(&aside, b"");
    let versions = rig.ask("versions", &aside).await;
    let draft = versions["versions"].as_array().expect("versions").iter().find(|v| v["name"] == "draft of beta.md").unwrap_or_else(|| panic!("{versions}")).clone();
    let shown = get(rig.port, "/cli/docs/show", OWNER, &format!("workspace={}&path={}&version={}", rig.ws.handle, enc(&aside), draft["id"])).await;
    assert!(shown.json()["text"].as_str().is_some_and(|t| t.starts_with("beta.md, first line\nsecond line")), "{}", shown.body);

    // The same for a file that never was a document.
    rig.text_doc("gamma.md").await;
    let r = post(rig.port, "/cli/fs/delete", OWNER, json!({ "paths": [rig.abs("gamma.md")], "permanent": true })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    rig.write("plain.md", b"never opened\n");
    rig.rename("plain.md", "gamma.md").await;
    let h = rig.history("gamma.md").await;
    assert_eq!((&h["named"], &h["approvals"]), (&json!([]), &json!([])), "a new file starts its own history: {h}");
    assert!(stored().iter().any(|(_, n)| n.contains(&"draft of gamma.md".to_string())), "gamma's prior entry is kept: {:?}", stored());
}

/// All docs answers for one document, joined: every read route and every version.
async fn docs_answers(port: u16, token: &str, handle: &str, rel: &str) -> String {
    let q = format!("workspace={handle}&path={}", enc(rel));
    let mut seen = String::new();
    for verb in ["read", "log", "versions", "blame", "approvals", "activity"] {
        let r = get(port, &format!("/cli/docs/{verb}"), token, &q).await;
        if r.status != 200 {
            continue;
        }
        seen.push_str(&r.body);
        if verb == "versions" {
            for v in r.json()["versions"].as_array().expect("versions") {
                let shown = get(port, "/cli/docs/show", token, &format!("{q}&version={}", v["id"])).await;
                if shown.status == 200 {
                    seen.push_str(&shown.body);
                }
            }
        }
    }
    let r = post(port, "/cli/docs/tool", token, json!({ "workspace": handle, "path": rel, "argv": ["comments"] })).await;
    if r.status == 200 {
        seen.push_str(&r.body);
    }
    seen
}

/// Reusing a path (`how`) starts a fresh history.
async fn fresh_history_after_path_reuse(how: &str) {
    use base64::Engine as _;
    let rig = Rig::new().await;
    let (full, plain) = (seed_ws(&rig.env, "full"), seed_ws(&rig.env, "plain"));
    for ws in [&full, &plain] {
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type, created_at) VALUES (?1, ?2, ?3, 'peer', 1)",
                rusqlite::params![format!("rel-{}", ws.handle), rig.ws.id, ws.id],
            )
            .expect("connect the two workspaces");
    }
    const PRIOR_TEXT: &str = "earlier draft text";
    rig.text_doc("shared/alpha.md").await;
    rig.write("shared/beta.md", format!("{PRIOR_TEXT}\n").as_bytes());
    rig.doc("write", "shared/beta.md", json!({ "base": "live", "text": "cleaned\n" })).await;
    rig.doc("name", "shared/beta.md", json!({ "name": "cleaned" })).await;
    rig.blob_doc("shared/alpha.png", b"\x89PNG\r\n").await;
    rig.blob_doc("shared/beta.png", b"\x89PNG\r\nold").await;
    let picture = base64::engine::general_purpose::STANDARD.encode([&b"\x89PNG\r\nold"[..], &[0, 159, 146, 150, 1]].concat());
    let owner = format!(
        "{}{}",
        docs_answers(rig.port, OWNER, &rig.ws.handle, "shared/beta.md").await,
        docs_answers(rig.port, OWNER, &rig.ws.handle, "shared/beta.png").await
    );
    let prior_items = |seen: &str| [PRIOR_TEXT, picture.as_str(), "a note on shared/beta.png"].into_iter().filter(|s| seen.contains(s)).map(str::to_string).collect::<Vec<_>>();
    assert_eq!(prior_items(&owner).len(), 3, "the fixture holds all three items");

    for rel in ["shared/beta.md", "shared/beta.png"] {
        let r = post(rig.port, "/cli/fs/delete", OWNER, json!({ "paths": [rig.abs(rel)], "permanent": true })).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    match how {
        "rename" => {
            rig.rename("shared/alpha.md", "beta.md").await;
            rig.rename("shared/alpha.png", "beta.png").await;
        }
        "create" => {
            for name in ["shared/beta.md", "shared/beta.png"] {
                let r = post(rig.port, "/cli/fs/create", OWNER, json!({ "path": rig.abs(name) })).await;
                assert_eq!(r.status, 200, "{}", r.body);
            }
        }
        other => panic!("{other}"),
    }
    for rel in ["shared/beta.md", "shared/beta.png"] {
        rig.doc("share", rel, json!({ "with": full.handle, "history": true })).await;
        rig.doc("share", rel, json!({ "with": plain.handle })).await;
    }
    // One caller of each kind.
    let mut callers = vec![
        ("peer agent, history share", passport(&full)),
        ("peer agent, read share", passport(&plain)),
        ("app guest", guest(rig.port, &rig.ws, "shared").await),
    ];
    for (what, name, role) in [("member login", "dana", "member"), ("voice login", "erin", "voice_chat")] {
        let r = post(rig.port, "/cli/users/add", OWNER, json!({ "username": name, "password": PW, "mustChangePassword": false, "role": role })).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let (port, body) = (rig.port, json!({ "username": name, "password": PW }).to_string());
        let r = tokio::task::spawn_blocking(move || req_blocking(port, "POST", "/cli/auth/login", Some(body))).await.expect("login");
        assert_eq!(r.status, 200, "{}", r.body);
        callers.push((what, r.json()["token"].as_str().expect("token").to_string()));
    }

    let mut report = Vec::new();
    let mut any = false;
    for (who, token) in &callers {
        let mut seen = docs_answers(rig.port, token, &rig.ws.handle, "shared/beta.md").await;
        seen.push_str(&docs_answers(rig.port, token, &rig.ws.handle, "shared/beta.png").await);
        let got = prior_items(&seen);
        any |= !got.is_empty();
        report.push(format!("{who}: reads {} bytes, {} prior entries {got:?}", seen.len(), got.len()));
    }
    let report = report.join("\n");
    println!("{how}:\n{report}");
    for ours in &callers[..2] {
        assert!(!report.contains(&format!("{}: reads 0 bytes", ours.0)), "the new files answer:\n{report}");
    }
    for never in ["app guest", "voice login"] {
        assert!(report.contains(&format!("{never}: reads 0 bytes")), "no docs answers for this caller:\n{report}");
    }
    assert!(!any, "prior document entries appeared on new path ({how}):\n{report}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn h_renamed_file_starts_fresh_history_for_all_callers() {
    fresh_history_after_path_reuse("rename").await;
}


// ── j: a new file on a reused path ───────────────────────────────────

impl Rig {
    /// `rel` gets a history; its path is free again.
    async fn prior_doc(&self, rel: &str) -> Value {
        let h = self.text_doc(rel).await;
        self.ok("/cli/fs/delete", json!({ "paths": [self.abs(rel)], "permanent": true })).await;
        h
    }

    async fn ok(&self, route: &str, body: Value) -> Value {
        let r = post(self.port, route, OWNER, body).await;
        assert_eq!(r.status, 200, "{route}: {}", r.body);
        r.json()
    }

    /// The file at `rel` has a fresh history; the prior entry is set aside.
    async fn starts_afresh(&self, rel: &str, prior: &str, how: &str) {
        let h = self.history(rel).await;
        assert_eq!((&h["named"], &h["approvals"]), (&json!([]), &json!([])), "{how}: {rel} is a new file: {h}");
        assert!(stored().iter().any(|(_, n)| n.contains(&format!("draft of {prior}"))), "{how}: {prior}'s entry is kept: {:?}", stored());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn j_a_new_file_starts_its_own_history_however_it_was_made() {
    use base64::Engine as _;
    let rig = Rig::new().await;
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"a new file\n");

    rig.prior_doc("created.md").await;
    rig.ok("/cli/fs/create", json!({ "path": rig.abs("created.md") })).await;
    rig.starts_afresh("created.md", "created.md", "create").await;

    rig.prior_doc("Untitled.md").await;
    let made = rig.ok("/cli/fs/create-untitled", json!({ "dir": rig.abs(""), "ext": "md", "content": "new\n" })).await;
    assert_eq!(made["name"], "Untitled.md", "{made}");
    rig.starts_afresh("Untitled.md", "Untitled.md", "create-untitled").await;

    rig.prior_doc("to/copied.md").await;
    rig.write("from/copied.md", b"a new file\n");
    rig.ok("/cli/fs/copy", json!({ "sources": [rig.abs("from/copied.md")], "destination": rig.abs("to") })).await;
    rig.starts_afresh("to/copied.md", "to/copied.md", "copy").await;

    rig.prior_doc("into/site/deep/index.md").await;
    std::fs::remove_dir_all(rig.ws.path.join("into/site")).expect("the folder goes too");
    rig.write("from/site/deep/index.md", b"a new file\n");
    rig.ok("/cli/fs/copy", json!({ "sources": [rig.abs("from/site")], "destination": rig.abs("into") })).await;
    rig.starts_afresh("into/site/deep/index.md", "into/site/deep/index.md", "copy of a folder").await;

    rig.prior_doc("from/copied copy.md").await;
    let two = rig.ok("/cli/fs/duplicate", json!({ "path": rig.abs("from/copied.md") })).await;
    assert_eq!(two["path"], rig.abs("from/copied copy.md"), "{two}");
    rig.starts_afresh("from/copied copy.md", "from/copied copy.md", "duplicate").await;

    rig.prior_doc("uploaded.md").await;
    rig.ok("/cli/fs/upload-binary", json!({ "dir": rig.abs(""), "filename": "uploaded.md", "base64": b64 })).await;
    rig.starts_afresh("uploaded.md", "uploaded.md", "upload").await;

    rig.prior_doc("chunked.md").await;
    rig.ok("/cli/fs/upload-chunk", json!({ "dir": rig.abs(""), "filename": "chunked.md", "upload_id": "u1", "offset": 0, "base64": b64, "is_last": true })).await;
    rig.starts_afresh("chunked.md", "chunked.md", "upload in parts").await;

    // The zip holds pack/notes.md and is extracted into a folder named pack.
    rig.prior_doc("pack/pack/notes.md").await;
    rig.write("pack/notes.md", b"a new file\n");
    let job = rig.ok("/cli/fs/compress", json!({ "path": rig.abs("pack") })).await;
    let zip = job_done(&rig, "compress", &job).await["zip_path"].as_str().expect("zip").to_string();
    rig.ok("/cli/fs/delete", json!({ "paths": [rig.abs("pack")], "permanent": true })).await;
    let job = rig.ok("/cli/fs/extract", json!({ "path": zip })).await;
    assert_eq!(job_done(&rig, "extract", &job).await["dest_path"], rig.abs("pack"));
    rig.starts_afresh("pack/pack/notes.md", "pack/pack/notes.md", "extract").await;

    // The zip itself, on a reused path.
    rig.blob_doc("tools.zip", b"PK\x03\x04").await;
    rig.ok("/cli/fs/delete", json!({ "paths": [rig.abs("tools.zip")], "permanent": true })).await;
    rig.write("tools/one.md", b"one\n");
    let job = rig.ok("/cli/fs/compress", json!({ "path": rig.abs("tools") })).await;
    assert_eq!(job_done(&rig, "compress", &job).await["zip_path"], rig.abs("tools.zip"));
    let h = rig.history("tools.zip").await;
    assert_eq!((&h["named"], h["comments"].as_str().map(|c| c.contains("a note on"))), (&json!([]), Some(false)), "compress: {h}");
    assert!(stored().iter().any(|(k, _)| k.path.starts_with("tools (earlier history ")), "the prior entry is kept: {:?}", stored());

    rig.prior_doc("exported.md").await;
    rig.write("source.md", b"a new file\n");
    let mut job = rig.doc("export", "source.md", json!({ "target": "as-is", "out": "exported.md" })).await;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while job["state"] != "done" {
        assert!(matches!(job["state"].as_str(), Some("queued" | "running")) && std::time::Instant::now() < deadline, "the export: {job}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        let id = job["job"].as_str().expect("job id").to_string();
        let r = get(rig.port, "/cli/docs/export/status", OWNER, &format!("job={id}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        job = r.json();
    }
    assert_eq!(job["placed"]["path"], "exported.md", "{job}");
    rig.starts_afresh("exported.md", "exported.md", "export").await;

    rig.prior_doc("made.md").await;
    rig.doc("new", "made.md", json!({})).await;
    rig.starts_afresh("made.md", "made.md", "docs/new").await;
}

async fn job_done(rig: &Rig, what: &str, job: &Value) -> Value {
    let id = job["job_id"].as_str().expect("job id").to_string();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let r = get(rig.port, &format!("/cli/fs/{what}-status"), OWNER, &format!("job_id={id}")).await.json();
        match r["phase"].as_str() {
            Some("done") => return r,
            Some("running") => assert!(std::time::Instant::now() < deadline, "{what} never ended: {r}"),
            _ => panic!("{what}: {r}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn j_an_upload_beside_an_existing_file_leaves_its_history_alone() {
    use base64::Engine as _;
    let rig = Rig::new().await;
    let before = rig.text_doc("plan.md").await;
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"another plan\n");
    let up = rig.ok("/cli/fs/upload-binary", json!({ "dir": rig.abs(""), "filename": "plan.md", "base64": b64 })).await;
    assert_ne!(up["path"], rig.abs("plan.md"), "an upload never takes an existing file's name: {up}");
    rig.kept("plan.md", &before, "an upload of the same name").await;
}

/// A guest's new file on a reused path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn j_an_app_guests_new_file_starts_its_own_history() {
    use base64::Engine as _;
    let rig = Rig::new().await;
    for rel in ["shared/a.md", "shared/b.md", "shared/c.md", "shared/d.md"] {
        rig.prior_doc(rel).await;
    }
    rig.write("shared/from/b.md", b"a new file\n");
    let pass = guest(rig.port, &rig.ws, "shared").await;
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"a new file\n");
    let h = &rig.ws.handle;
    for (route, body) in [
        ("/cli/fs/create", json!({ "workspace": h, "path": "shared/a.md" })),
        ("/cli/fs/copy", json!({ "workspace": h, "sources": ["shared/from/b.md"], "destination": "shared" })),
        ("/cli/fs/upload-binary", json!({ "workspace": h, "dir": "shared", "filename": "c.md", "base64": b64 })),
        ("/cli/fs/upload-chunk", json!({ "workspace": h, "dir": "shared", "filename": "d.md", "upload_id": "u1", "offset": 0, "base64": b64, "is_last": true })),
    ] {
        let r = post(rig.port, route, &pass, body).await;
        assert_eq!(r.status, 200, "{route}: {}", r.body);
    }
    for rel in ["shared/a.md", "shared/b.md", "shared/c.md", "shared/d.md"] {
        rig.starts_afresh(rel, rel, "a guest").await;
    }
}

/// Saving keeps the document's history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn j_existing_documents_keep_their_history() {
    let rig = Rig::new().await;
    // Back from outside, the same bytes.
    let before = rig.text_doc("back.md").await;
    let bytes = rig.text("back.md");
    rig.ok("/cli/fs/delete", json!({ "paths": [rig.abs("back.md")], "permanent": true })).await;
    rig.write("back.md", bytes.as_bytes());
    rig.kept("back.md", &before, "put back by another program").await;

    // "Save it again" in a live tab: no file expected, the document open.
    let before = rig.text_doc("live.md").await;
    let (mut open, welcome) = tab(rig.port, &rig.abs("live.md")).await;
    let text = welcome["text"].as_str().expect("text").to_string();
    rig.ok("/cli/fs/delete", json!({ "paths": [rig.abs("live.md")], "permanent": true })).await;
    rig.ok("/cli/fs/write-file", json!({ "path": rig.abs("live.md"), "content": text, "expect": "absent" })).await;
    rig.kept("live.md", &before, "Save it again").await;
    // The same tab goes on.
    type_at_end(&mut open, &welcome, "and on\n").await;
    rig.doc("flush", "live.md", json!({})).await;
    assert_eq!(rig.text("live.md"), format!("{text}and on\n"));

    // Cmd+S in the plain editor: no document open, nothing expected.
    let before = rig.text_doc("plain.md").await;
    let text = rig.text("plain.md");
    rig.ok("/cli/fs/delete", json!({ "paths": [rig.abs("plain.md")], "permanent": true })).await;
    cores(&[("markdown", false)]).await;
    rig.ok("/cli/fs/write-file", json!({ "path": rig.abs("plain.md"), "content": text })).await;
    cores(&[("markdown", true)]).await;
    rig.kept("plain.md", &before, "Cmd+S").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn j_created_file_starts_fresh_history_for_all_callers() {
    fresh_history_after_path_reuse("create").await;
}

/// Set-aside entries stay within their owning workspace.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn k_set_aside_entries_stay_in_their_workspace() {
    let rig = Rig::new().await;
    let other = seed_ws(&rig.env, "other");
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type, created_at) VALUES ('rel', ?1, ?2, 'peer', 1)",
            rusqlite::params![rig.ws.id, other.id],
        )
        .expect("connect the two workspaces");
    rig.text_doc("shared/live.md").await;
    rig.doc("share", "shared", json!({ "with": other.handle, "history": true, "write": true })).await;
    rig.prior_doc("shared/beta.md").await;
    rig.ok("/cli/fs/create", json!({ "path": rig.abs("shared/beta.md") })).await;
    let aside = stored().into_iter().map(|(k, _)| k.path).find(|p| p.contains("(earlier history ")).expect("beta's prior entry is kept");
    let (theirs, ours) = (passport(&other), passport(&rig.ws));
    let h = rig.ws.handle.clone();
    let abs = rig.abs(&aside);

    // Without and with a file of that name.
    for placed in [false, true] {
        if placed {
            rig.write(&aside, b"");
            assert!(rig.ask("versions", &aside).await.to_string().contains("draft of shared/beta.md"), "a person of the workspace opens it");
            let r = get(rig.port, "/cli/docs/versions", &ours, &format!("path={}", enc(&aside))).await;
            assert!(r.status == 200 && r.body.contains("draft of shared/beta.md"), "so does its own agent: {}", r.body);
        }
        // Every docs answer, with and without a path.
        let mut seen = String::new();
        for q in [String::new(), format!("workspace={h}"), format!("workspace={h}&path=shared"), format!("workspace={h}&path=shared/beta.md"), format!("workspace={h}&path=shared/live.md")] {
            for verb in ["cores", "status", "activity", "approvals", "versions", "log", "who", "shares", "read"] {
                seen.push_str(&get(rig.port, &format!("/cli/docs/{verb}"), &theirs, &q).await.body);
            }
        }
        assert!(seen.contains("live.md"), "the shared documents answer: {seen}");
        assert!(!seen.contains("earlier history"), "placed={placed}: set-aside names aren't listed: {seen}");
        // The exact name.
        for path in [aside.as_str(), abs.as_str()] {
            for verb in ["read", "versions", "log", "status", "approvals", "activity", "blame", "who"] {
                let r = get(rig.port, &format!("/cli/docs/{verb}"), &theirs, &format!("workspace={h}&path={}", enc(path))).await;
                assert!(matches!(r.status, 403 | 404), "placed={placed}: docs/{verb} {path}: {} {}", r.status, r.body);
                assert!(!r.body.contains("draft of") && !r.body.contains("first line"), "{}", r.body);
            }
            for (verb, body) in [("tool", json!({ "argv": ["cat"] })), ("write", json!({ "base": "live", "text": "x" })), ("export", json!({ "target": "as-is", "fetch": true }))] {
                let mut body = body;
                body["workspace"] = json!(h);
                body["path"] = json!(path);
                let r = post(rig.port, &format!("/cli/docs/{verb}"), &theirs, body).await;
                assert!(matches!(r.status, 403 | 404), "placed={placed}: docs/{verb} {path}: {} {}", r.status, r.body);
            }
        }
    }
}

/// Not a check but a measurement, never in a normal run: a folder of 100,000
/// files with 10 documents, one of them open with an edit not on disk yet, is
/// renamed while somebody types in a document elsewhere. By hand, optimised:
///
/// ```text
/// CARGO_PROFILE_DEV_OPT_LEVEL=2 CARGO_PROFILE_TEST_OPT_LEVEL=2 cargo nextest run \
///   -p k2-daemon --test it_apps --run-ignored only --success-output final \
///   -E 'test(z_how_long_a_folder_of_100_000_files_takes)'
/// ```
///
/// 2026-12-14, a Linux server: 0.41 s; 54 ms at most for the person typing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement: 100,000 files"]
async fn z_how_long_a_folder_of_100_000_files_takes() {
    use std::time::Instant;
    let rig = Rig::new().await;
    for d in 0..100 {
        let dir = rig.ws.path.join(format!("big/{}/{d}", d % 10));
        std::fs::create_dir_all(&dir).expect("folder");
        for f in 0..1000 {
            std::fs::write(dir.join(format!("module-{f}.js")), b"x").expect("file");
        }
    }
    for n in 0..10 {
        rig.text_doc(&format!("big/{n}/{n}/note.md")).await;
    }
    let bare = Instant::now();
    std::fs::rename(rig.ws.path.join("big"), rig.ws.path.join("big2")).expect("rename");
    let bare = bare.elapsed();
    std::fs::rename(rig.ws.path.join("big2"), rig.ws.path.join("big")).expect("rename");

    rig.write("elsewhere.md", b"");
    let (mut open, welcome) = tab(rig.port, &rig.abs("big/0/0/note.md")).await;
    type_at_end(&mut open, &welcome, "the last words\n").await;
    let (mut typist, w) = tab(rig.port, &rig.abs("elsewhere.md")).await;
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let typing = tokio::spawn({
        let stop = stop.clone();
        async move {
            let (mut version, mut len, mut op, mut worst) = (w["version"].as_u64().expect("version"), 0, 0u64, Duration::ZERO);
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                op += 1;
                let at = Instant::now();
                typist
                    .send(Message::Text(json!({ "type": "edit", "op": op, "root": "source", "base": version, "hunks": [{ "start": len, "end": len, "insert": "x" }] }).to_string()))
                    .await
                    .expect("send");
                version = frame(&mut typist, "ack").await["version"].as_u64().expect("version");
                worst = worst.max(at.elapsed());
                len += 1;
                // A person's pace: faster is held to the edit rate.
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            (op, worst)
        }
    });
    let mut took = Vec::new();
    for (from, to) in [("big", "moved"), ("moved", "again")] {
        let at = Instant::now();
        rig.rename(from, to).await;
        took.push(at.elapsed());
    }
    let at = Instant::now();
    k2_daemon::docs::carry::made_new(&rig.ws.path.join("again"));
    let made = at.elapsed();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let (edits, worst) = typing.await.expect("the typist");
    println!("MEASURED bare rename {bare:?}; the route {took:?}; made_new over the same folder {made:?}; {edits} edits elsewhere meanwhile, slowest answer {worst:?}");
    assert!(rig.text("again/0/0/note.md").ends_with("the last words\n"));
}

// ── i: the docs store never stands in a plain file's way ─────────────

async fn plain_files_rename_and_move(rig: &Rig, what: &str) {
    rig.write("in/one.md", b"one\n");
    rig.write("in/two.bin", &[0, 1, 2]);
    std::fs::create_dir_all(rig.ws.path.join("out")).expect("folder");
    rig.rename("in/one.md", "uno.md").await;
    rig.rename("in", "inbox").await;
    rig.mv(&["inbox"], "out").await;
    assert_eq!(rig.names("out/inbox"), ["two.bin", "uno.md"], "{what}");
    std::fs::remove_dir_all(rig.ws.path.join("out")).expect("clean");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn i_a_plain_file_renames_without_a_docs_store() {
    let rig = Rig::without_docs().await;
    plain_files_rename_and_move(&rig, "the docs runtime never started").await;
    // A damaged store: the runtime says why it can't open, files still rename.
    let store = k2_core::docs_store::store_path();
    std::fs::create_dir_all(store.parent().expect("a folder")).expect("folder");
    std::fs::write(&store, b"this is not a store").expect("damage");
    tokio::task::spawn_blocking(k2_daemon::docs::start).await.expect("docs start");
    assert!(matches!(k2_daemon::docs::runtime(), Err(k2_daemon::docs::Unavailable::Failed(_))), "the damaged store must not open");
    plain_files_rename_and_move(&rig, "the store is damaged").await;
    k2_daemon::docs::release("test");
    assert!(matches!(k2_daemon::docs::runtime(), Err(k2_daemon::docs::Unavailable::Released)));
    plain_files_rename_and_move(&rig, "the store is closed").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn i_a_core_that_is_off_keeps_the_history_for_later() {
    let rig = Rig::new().await;
    let before = rig.text_doc("plan.md").await;
    cores(&[("markdown", false), ("text", false), ("any-file", false)]).await;
    plain_files_rename_and_move(&rig, "every core is off").await;
    rig.rename("plan.md", "roadmap.md").await;
    cores(&[("markdown", true), ("text", true), ("any-file", true)]).await;
    rig.kept("roadmap.md", &before, "renamed while the core was off").await;
}

// ── a document that can't be moved ───────────────────────────────────

/// One document of a folder fails after another already moved: the folder gets
/// its old name back and the other one its history. (The failure is made by
/// erasing one document's record while the folder is renamed on disk.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_rename_that_fails_half_way_is_undone() {
    let rig = Rig::new().await;
    let first = rig.text_doc("site/index.md").await;
    rig.text_doc("site/pages/team.md").await;
    let store = k2_daemon::docs::runtime().expect("the docs runtime").store().expect("the store");
    let second = store.find(&DocKey { space: rig.ws.id.clone(), path: "site/pages/team.md".into() }).expect("find").expect("stored");

    let (old, new) = (rig.ws.path.join("site"), rig.ws.path.join("web"));
    let r = k2_daemon::docs::carry::rename(&k2_daemon::docs::caller::owner(), &old, &new, || {
        std::fs::rename(&old, &new).map_err(|e| e.to_string())?;
        store.delete_doc(second, 1).map(|_| ()).map_err(|e| e.to_string())
    });

    let e = r.expect_err("a document that can't be moved stops the rename");
    assert!(e.to_string().contains("Nothing was renamed"), "{e}");
    assert!(old.is_dir() && !new.exists(), "the folder has its old name: {:?}", rig.names(""));
    rig.kept("site/index.md", &first, "a rename put back").await;
}

/// The last words typed can't be written (the folder takes no new file), so
/// the rename is refused: the folder, the file and the document as they were.
/// Renaming the folder itself needs no right in it, so only K2's own check
/// stands between this and a renamed file without its last words.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_a_rename_is_refused_while_the_last_edit_cannot_be_written() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = Rig::new().await;
    rig.write("site/notes.md", b"hello\n");
    let (mut open, welcome) = tab(rig.port, &rig.abs("site/notes.md")).await;
    let site = rig.ws.path.join("site");
    let allow = |mode| std::fs::set_permissions(&site, std::fs::Permissions::from_mode(mode)).expect("chmod");
    allow(0o555);
    assert!(std::fs::write(site.join("probe"), b"x").is_err(), "this account must not write past the folder's mode (root?)");
    type_at_end(&mut open, &welcome, "the last words\n").await;

    let r = post(rig.port, "/cli/fs/rename", OWNER, json!({ "old_path": rig.abs("site"), "new_name": "web" })).await;
    allow(0o755);

    assert_eq!(r.status, 400, "{}", r.body);
    assert!(r.body.contains("Nothing was renamed") && r.body.contains("site/notes.md"), "a plain reason: {}", r.body);
    assert!(site.is_dir() && !rig.ws.path.join("web").exists(), "the folder has its old name");
    let now = rig.ask("read", "site/notes.md").await;
    assert_eq!(now["text"], "hello\nthe last words\n", "the document still has them: {now}");
    // The tab was never told anything: it goes on, and the next try works.
    let w = json!({ "text": now["text"], "version": now["version"] });
    type_at_end(&mut open, &w, "and more\n").await;
    rig.rename("site", "web").await;
    assert_eq!(rig.text("web/notes.md"), "hello\nthe last words\nand more\n");
}

/// A damaged history never holds a name. Documents made in the store before the
/// daemon opens it, one row of each damaged: `(path, kind of row)`.
const DAMAGED: [(&str, &str); 3] = [("shared/log.md", "log"), ("shared/picture.png", "version"), ("shared/own.md", "own row")];

fn store_with_damage(space: &str) -> std::collections::HashMap<&'static str, u64> {
    use redb::{ReadableTable as _, TableDefinition};
    let path = k2_core::docs_store::store_path();
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
    let store = DocStore::open(&path).expect("a new store");
    let ids: std::collections::HashMap<&'static str, u64> = DAMAGED
        .iter()
        .map(|(rel, kind)| {
            let meta = k2_docs::mpc_base::store::DocMeta {
                key: DocKey { space: space.into(), path: rel.to_string() },
                pack: if *kind == "version" { k2_docs::mpc_base::store::BLOB_DOC_PACK } else { "markdown" }.into(),
                engine: String::new(),
                engine_format: 0,
                codec: Vec::new(),
                created_ms: 1,
                synced_hash: None,
                synced_seq: 0,
                declined: None,
            };
            (*rel, store.create(&meta).expect("a document"))
        })
        .collect();
    drop(store);
    let db = redb::Database::open(&path).expect("the store's file");
    let w = db.begin_write().expect("write");
    w.open_table(TableDefinition::<(u64, u64), &[u8]>::new("updates")).expect("updates").insert((ids["shared/log.md"], 1), [255u8].as_slice()).expect("damage");
    w.open_table(TableDefinition::<(u64, u64), &[u8]>::new("blob_versions"))
        .expect("versions")
        .insert((ids["shared/picture.png"], 1), [255u8].as_slice())
        .expect("damage");
    {
        let mut t = w.open_table(TableDefinition::<u64, &[u8]>::new("docs")).expect("docs");
        let id = ids["shared/own.md"];
        let row = t.get(id).expect("read").expect("the row").value().to_vec();
        t.insert(id, &row[..row.len() / 2]).expect("damage");
    }
    w.commit().expect("commit");
    ids
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_history_never_holds_a_file_or_a_folder() {
    let rig = Rig::without_docs().await;
    let ids = store_with_damage(&rig.ws.id);
    for (rel, _) in DAMAGED {
        rig.write(rel, format!("{rel}, the file\n").as_bytes());
    }
    tokio::task::spawn_blocking(k2_daemon::docs::start).await.expect("docs start");
    assert!(k2_daemon::docs::live_ready(), "damaged rows don't stop the store: {}", k2_daemon::docs::pool_json());
    cores(&[("markdown", true), ("any-file", true)]).await;
    for (rel, kind) in DAMAGED {
        let r = get(rig.port, "/cli/docs/status", OWNER, &format!("workspace={}&path={}", rig.ws.handle, enc(rel))).await;
        assert_ne!(r.status, 200, "the {kind} is damaged, so {rel} must not open before the rename: {}", r.body);
    }
    let healthy = rig.text_doc("shared/healthy.md").await;
    let store = k2_daemon::docs::runtime().expect("runtime").store().expect("store");
    let at = |rel: &str| store.find(&DocKey { space: rig.ws.id.clone(), path: rel.into() }).expect("find");

    // A file: renamed, and it opens as a new document with its content.
    assert_eq!(rig.rename("shared/log.md", "renamed.md").await, rig.abs("shared/renamed.md"));
    let read = rig.ask("read", "shared/renamed.md").await;
    assert_eq!(read["text"], "shared/log.md, the file\n", "{read}");
    // Its history is kept as it was, away from both names.
    assert_eq!(at("shared/log.md"), None, "the old name is free");
    let aside = store.meta(ids["shared/log.md"]).expect("its own row is whole").key.path;
    assert!(aside.starts_with("shared/log (earlier history "), "{aside}");
    assert!(store.load(ids["shared/log.md"]).is_err(), "nobody repaired or emptied it");
    rig.write("shared/log.md", b"a new file at the old name\n");
    assert_eq!(rig.ask("read", "shared/log.md").await["text"], "a new file at the old name\n");

    // A folder that holds damaged ones beside a whole one.
    rig.rename("shared", "moved").await;
    rig.kept("moved/healthy.md", &healthy, "beside damaged ones").await;
    assert_eq!(rig.ask("status", "moved/picture.png").await["tier"], json!(0), "the picture opens as new");
    assert_eq!(at("shared/picture.png"), None, "the old name is free");
    assert_eq!(rig.ask("read", "moved/own.md").await["text"], "shared/own.md, the file\n");
    // The document's own row: the kit can't move what it can't read.
    assert_eq!(at("shared/own.md"), Some(ids["shared/own.md"]), "it stays where it was, untouched");
    assert!(store.meta(ids["shared/own.md"]).is_err(), "still damaged, not replaced");
}

// ── l: a file that goes while its save is under way ──────────────────

/// A save stopped between its look at the file and its last step, by signal and
/// not by time: the any-file version it writes is read from the blob store, and
/// that blob is a pipe nobody has filled yet. The save has made its temp file
/// beside the document and waits for the first byte.
#[cfg(unix)]
struct HeldSave {
    pipe: std::fs::File,
    blob: std::path::PathBuf,
    bytes: Vec<u8>,
    asked: tokio::task::JoinHandle<Resp>,
}

/// What `blob_doc` wrote as its version `n`.
#[cfg(unix)]
fn png(n: u8) -> Vec<u8> {
    [b"\x89PNG\r\n", &[0, 159, 146, 150, n][..]].concat()
}

#[cfg(unix)]
impl Rig {
    /// `rel` (a `blob_doc`) goes back to its first version, and the save of
    /// that is held in its gap.
    async fn hold_a_save(&self, rel: &str) -> HeldSave {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;
        self.doc("flush", rel, json!({})).await;
        let (folder, name) = rel.rsplit_once('/').expect("in a folder");
        assert_eq!(std::fs::read(self.ws.path.join(rel)).expect("saved"), png(3));
        let first = self.ask("versions", rel).await["versions"].as_array().expect("versions").iter().filter_map(|v| v["id"].as_u64()).min().expect("a version");

        let bytes = png(1);
        let mut folders = vec![k2_core::docs_store::blobs_path()];
        let mut blob = None;
        while let Some(d) = folders.pop() {
            for p in std::fs::read_dir(&d).expect("the blob store").map(|e| e.expect("entry").path()) {
                match p.is_dir() {
                    true => folders.push(p),
                    false if std::fs::read(&p).expect("a blob") == bytes => blob = Some(p),
                    false => {}
                }
            }
        }
        let blob = blob.expect("the first version's blob");
        std::fs::remove_file(&blob).expect("make way for the pipe");
        let c = std::ffi::CString::new(blob.as_os_str().as_bytes()).expect("path");
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "{}", std::io::Error::last_os_error());

        let (port, body) = (self.port, json!({ "workspace": self.ws.handle, "path": rel, "version": first }));
        let asked = tokio::spawn(async move { post(port, "/cli/docs/restore", OWNER, body).await });
        // Opens once a reader is there: the save, at its first byte.
        let give_up = std::time::Instant::now() + Duration::from_secs(60);
        let pipe = loop {
            match std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&blob) {
                Ok(p) => break p,
                Err(e) => assert!(e.raw_os_error() == Some(libc::ENXIO) && std::time::Instant::now() < give_up, "no save came: {e}"),
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let temp = |n: &String| n.starts_with('.') && n.contains(name) && n.ends_with(".tmp");
        assert_eq!(self.names(folder).iter().filter(|n| temp(n)).count(), 1, "the save's temp file is beside the document: {:?}", self.names(folder));
        assert_eq!(std::fs::read(self.ws.path.join(rel)).expect("the file"), png(3), "nothing is in place yet");
        HeldSave { pipe, blob, bytes, asked }
    }

    /// What the document says of its file, once no save of it is running (the
    /// session is busy until then).
    async fn file_of(&self, rel: &str) -> k2_docs::mpc_base::session::DiskState {
        let key = DocKey { space: self.ws.id.clone(), path: rel.into() };
        tokio::task::spawn_blocking(move || {
            let s = k2_daemon::docs::runtime().expect("the docs runtime").get_blob(&key).expect("the document is open");
            s.status().expect("status").disk.expect("it has a file")
        })
        .await
        .expect("status")
    }

    /// A `blob_doc` that then went back to its first version: every version,
    /// the name and the comment are there.
    async fn kept_whole(&self, rel: &str, changes: usize) {
        let h = self.history(rel).await;
        assert_eq!(h["changes"].as_array().map(Vec::len), Some(changes), "{rel}: every version is kept: {h}");
        assert_eq!(h["named"].as_array().map(Vec::len), Some(1), "{rel}: {h}");
        assert!(h["comments"].as_str().is_some_and(|s| s.contains("a note on ")), "{rel}: {h}");
    }
}

#[cfg(unix)]
impl HeldSave {
    /// Let it go on; the restore that asked for it answers 200.
    async fn release(self) {
        let bytes = self.bytes.clone();
        self.end(&bytes).await;
    }

    /// Let it fail: what it reads isn't the version. The restore answers 200
    /// all the same, and its version waits for the next save.
    async fn fail(self) {
        self.end(b"").await;
    }

    async fn end(self, reads: &[u8]) {
        use std::io::Write as _;
        // The blob is an ordinary file again for whoever reads it next.
        let back = self.blob.with_extension("back");
        std::fs::write(&back, &self.bytes).expect("the blob");
        std::fs::rename(&back, &self.blob).expect("in place of the pipe");
        let mut pipe = self.pipe;
        pipe.write_all(reads).expect("fill the pipe");
        drop(pipe);
        let r = self.asked.await.expect("the restore");
        assert_eq!(r.status, 200, "{}", r.body);
    }
}

/// The file list's delete: the file stays gone, another file may take its
/// name, and the document's history is set aside whole.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l_a_file_deleted_during_its_save_stays_deleted() {
    use k2_docs::mpc_base::session::DiskState;
    let rig = Rig::new().await;
    let alpha = rig.blob_doc("shared/alpha.png", b"\x89PNG\r\n").await;
    rig.blob_doc("shared/beta.png", b"\x89PNG\r\n").await;
    let save = rig.hold_a_save("shared/beta.png").await;
    rig.ok("/cli/fs/delete", json!({ "paths": [rig.abs("shared/beta.png")], "permanent": true })).await;
    save.release().await;
    assert_eq!(rig.file_of("shared/beta.png").await, DiskState::Missing, "as after a delete before the save");
    assert_eq!(rig.names("shared"), ["alpha.png"], "the file stays gone, and nothing is left beside it");
    rig.rename("shared/alpha.png", "beta.png").await;
    rig.kept("shared/beta.png", &alpha, "a rename onto the deleted name").await;
    let aside = stored().into_iter().find(|(k, _)| k.path.starts_with("shared/beta (earlier history ")).unwrap_or_else(|| panic!("the history is set aside: {:?}", stored()));
    assert_eq!(aside.0.space, rig.ws.id);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l_a_folder_deleted_during_a_save_in_it_stays_deleted() {
    use k2_docs::mpc_base::session::DiskState;
    let rig = Rig::new().await;
    rig.blob_doc("site/pages/logo.png", b"\x89PNG\r\n").await;
    rig.write("next/index.md", b"the next site\n");
    let save = rig.hold_a_save("site/pages/logo.png").await;
    rig.ok("/cli/fs/delete", json!({ "paths": [rig.abs("site")], "permanent": true })).await;
    save.release().await;
    assert_eq!(rig.file_of("site/pages/logo.png").await, DiskState::Missing);
    assert!(!rig.ws.path.join("site").exists(), "the folder stays gone");
    rig.rename("next", "site").await;
    assert_eq!(rig.text("site/index.md"), "the next site\n");
}

/// Another program's delete, and the same bytes put back later: the document
/// goes on with every version it had, the one whose save was given up too.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l_a_file_another_program_deletes_during_its_save_stays_deleted() {
    use k2_docs::mpc_base::session::DiskState;
    let rig = Rig::new().await;
    rig.blob_doc("shared/beta.png", b"\x89PNG\r\n").await;
    let save = rig.hold_a_save("shared/beta.png").await;
    std::fs::remove_file(rig.ws.path.join("shared/beta.png")).expect("rm");
    save.release().await;
    assert_eq!(rig.file_of("shared/beta.png").await, DiskState::Missing);
    assert!(rig.names("shared").is_empty(), "{:?}", rig.names("shared"));
    rig.write("shared/beta.png", &png(1));
    rig.kept_whole("shared/beta.png", 4).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l_a_file_another_program_moves_away_during_its_save_leaves_its_name_free() {
    use k2_docs::mpc_base::session::DiskState;
    let rig = Rig::new().await;
    rig.blob_doc("shared/beta.png", b"\x89PNG\r\n").await;
    std::fs::create_dir_all(rig.ws.path.join("away")).expect("folder");
    let save = rig.hold_a_save("shared/beta.png").await;
    std::fs::rename(rig.ws.path.join("shared/beta.png"), rig.ws.path.join("away/beta.png")).expect("mv");
    save.release().await;
    assert_eq!(rig.file_of("shared/beta.png").await, DiskState::Missing);
    assert!(rig.names("shared").is_empty(), "{:?}", rig.names("shared"));
    assert_eq!(std::fs::read(rig.ws.path.join("away/beta.png")).expect("moved"), png(3), "the moved file is as it was");
}

/// Another program's file put in place of `shared/beta.png` while a save of it
/// is held. `lands`: the save goes on to its last step and finds that file;
/// else it fails before it, so the next save starts with the file replaced.
/// Either way both are kept: their file under its name and as a version, the
/// document's own as a version and as a copy in the workspace's conflicts
/// folder.
#[cfg(unix)]
async fn both_are_kept(lands: bool) {
    let rig = Rig::new().await;
    rig.blob_doc("shared/beta.png", b"\x89PNG\r\n").await;
    // A workspace with no `.k2` gets the copy beside the file instead.
    let dot = k2_core::workspace_dot_dir(&rig.ws.path);
    std::fs::create_dir_all(&dot).expect("the workspace's own folder");
    let file = rig.ws.path.join("shared/beta.png");
    let save = rig.hold_a_save("shared/beta.png").await;
    let theirs = b"\x89PNG\r\nsaved by another program".to_vec();
    rig.write("shared/beta.new", &theirs);
    std::fs::rename(rig.ws.path.join("shared/beta.new"), &file).expect("their save");
    match lands {
        true => save.release().await,
        false => save.fail().await,
    }
    rig.file_of("shared/beta.png").await;
    assert_eq!(std::fs::read(&file).expect("the file"), theirs, "their file is kept");
    rig.doc("flush", "shared/beta.png", json!({})).await;
    assert_eq!(std::fs::read(&file).expect("the file"), theirs, "and the next save doesn't go over it");
    rig.kept_whole("shared/beta.png", 5).await;
    assert_eq!(rig.names("shared"), ["beta.png"], "nothing is left beside it");
    let copies: Vec<_> = std::fs::read_dir(dot.join("conflicts"))
        .expect("the conflicts folder")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.file_name().is_some_and(|n| n != ".gitignore"))
        .collect();
    assert_eq!(copies.len(), 1, "one copy: {copies:?}");
    assert_eq!(std::fs::read(&copies[0]).expect("the copy"), png(1), "of the version that wasn't in the file yet");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l_another_programs_file_put_in_place_during_a_save_is_kept_and_so_is_the_edit() {
    both_are_kept(true).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l_another_programs_file_put_in_place_before_a_save_is_kept_and_so_is_the_edit() {
    both_are_kept(false).await;
}

/// The file list's move of a document whose save is running: the save lands,
/// the file goes with it, and nothing comes back under the old name.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l_a_file_moved_in_the_file_list_during_its_save_takes_the_save_along() {
    let rig = Rig::new().await;
    rig.blob_doc("shared/beta.png", b"\x89PNG\r\n").await;
    std::fs::create_dir_all(rig.ws.path.join("away")).expect("folder");
    let save = rig.hold_a_save("shared/beta.png").await;
    tokio::join!(rig.mv(&["shared/beta.png"], "away"), save.release());
    assert!(rig.names("shared").is_empty(), "{:?}", rig.names("shared"));
    assert_eq!(std::fs::read(rig.ws.path.join("away/beta.png")).expect("moved"), png(1), "with what was saved");
    rig.kept_whole("away/beta.png", 4).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn l_a_save_nobody_disturbs_lands() {
    use k2_docs::mpc_base::session::DiskState;
    let rig = Rig::new().await;
    rig.blob_doc("shared/beta.png", b"\x89PNG\r\n").await;
    rig.hold_a_save("shared/beta.png").await.release().await;
    assert_eq!(rig.file_of("shared/beta.png").await, DiskState::Clean);
    assert_eq!(std::fs::read(rig.ws.path.join("shared/beta.png")).expect("the file"), png(1));
    assert_eq!(rig.names("shared"), ["beta.png"], "nothing is left beside it");
    rig.kept_whole("shared/beta.png", 4).await;
}
