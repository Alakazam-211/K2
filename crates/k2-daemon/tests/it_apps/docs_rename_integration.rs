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

    rig.rename("site", "web").await;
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
    assert!(old[0].0.path != "beta.md" && !rig.ws.path.join(&old[0].0.path).exists(), "{all:?}");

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
