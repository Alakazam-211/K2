//! The person floor for shells (0.46.20), end to end through the real
//! dispatcher (`test_harness`): an Admin opens a plain shell tab, and a
//! Member login tries every route group against it. One test per group;
//! `scripts/test/shell-tab-agent-level-bites.sh` removes each dispatcher
//! call in turn and expects its group to fail.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{json, Value};

use crate::test_harness;

const OWNER: &str = "owner-token-shell-floor-e2e";

struct Resp {
    status: u16,
    body: String,
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Resp {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .expect("read timeout");
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
    };
    stream.write_all(req.as_bytes()).expect("write request");
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                panic!(
                    "{method} {path_and_query}: no EOF within 30s; got {:?}",
                    String::from_utf8_lossy(&raw)
                )
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof
                ) =>
            {
                break
            }
            Err(e) => panic!("read response: {e:?}"),
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("{method} {path_and_query}: no status line in {text:?}"));
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    Resp { status, body }
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The Member floor's answer: 403 `shell_tab_needs_admin`.
fn refused(what: &str, r: &Resp) {
    assert_eq!(r.status, 403, "{what}: {}", r.body);
    assert!(
        r.body.contains("shell_tab_needs_admin"),
        "{what}: {}",
        r.body
    );
}

fn block<R>(f: impl FnOnce() -> R) -> R {
    tokio::task::block_in_place(f)
}

struct Fx {
    _home: k2_core::test_env::TempHome,
    d: test_harness::TestDaemon,
    admin: String,
    member: String,
    ws: String,
    /// The Admin's live plain shell tab: its v2 key and session id.
    key: String,
    sid: String,
    /// The workspace's project id, and the shell tab's pane group.
    pid: String,
    pg: String,
}

impl Fx {
    async fn start() -> Fx {
        let home = k2_core::test_env::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let d = test_harness::start(OWNER).await;
        let short = &uuid::Uuid::new_v4().simple().to_string()[..10];
        let (admin_name, member_name) = (format!("ada{short}"), format!("mo{short}"));
        let (admin, member) = block(|| {
            use k2_core::connect_users::{self as cu, Role};
            for (name, role) in [(&admin_name, Role::Admin), (&member_name, Role::Member)] {
                cu::add_user(name, "a-long-password-1").expect("add");
                cu::set_role(name, role).expect("role");
            }
            (
                cu::create_session(&admin_name),
                cu::create_session(&member_name),
            )
        });
        let ws = home.path().join(format!("ws-floor-{short}"));
        std::fs::create_dir_all(&ws).expect("workspace dir");
        let ws = dunce::canonicalize(&ws)
            .expect("canonical")
            .to_string_lossy()
            .into_owned();
        // A registered workspace: the companion list only shows sessions
        // whose folder is one.
        block(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![format!("p-floor-{short}"), format!("ws-floor-{short}"), ws],
            )
            .expect("register the workspace");
        });
        let key = format!("tab-floor{short}");
        let r = block(|| {
            http(
                d.port,
                "POST",
                &format!("/cli/sessions/v2/spawn?token={}", enc(&admin)),
                Some(&json!({ "agent_name": key, "cwd": ws }).to_string()),
            )
        });
        assert_eq!(r.status, 200, "the Admin's shell tab: {}", r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        let sid = v["sessionId"].as_str().expect("its session id").to_string();
        assert_eq!(
            crate::session_origin::of(&k2_core::session::SessionId::parse(&sid).expect("uuid")),
            Some(crate::session_origin::SessionOrigin::PersonShellTab),
            "a plain shell tab"
        );
        Fx {
            _home: home,
            d,
            admin,
            member,
            ws,
            pid: format!("p-floor-{short}"),
            pg: format!("floor{short}"),
            key,
            sid,
        }
    }

    fn get(&self, token: &str, route: &str, q: &[(&str, &str)]) -> Resp {
        let mut path = format!("{route}?token={}", enc(token));
        for (k, v) in q {
            path.push_str(&format!("&{k}={}", enc(v)));
        }
        block(|| http(self.d.port, "GET", &path, None))
    }

    fn post(&self, token: &str, route: &str, q: &[(&str, &str)], body: Option<Value>) -> Resp {
        let mut path = format!("{route}?token={}", enc(token));
        for (k, v) in q {
            path.push_str(&format!("&{k}={}", enc(v)));
        }
        let body = body.map(|b| b.to_string());
        block(|| http(self.d.port, "POST", &path, body.as_deref()))
    }

    /// A saved layout with one tab holding the Admin's shell tab's pane
    /// group (a `workspaces` row first: the layout names one). Its tab id.
    fn save_tab_layout(&self) -> String {
        let tab = format!("t-{}", self.pg);
        let mut panes = serde_json::Map::new();
        panes.insert(self.pg.clone(), json!({}));
        let layout = json!({ "tabs": [{ "id": tab, "title": "x", "paneGroups": panes }] }).to_string();
        let wid = format!("w-{}", self.pg);
        block(|| {
            {
                let db = k2_core::db::shared();
                let conn = db.lock();
                conn.execute(
                    "INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'floor')",
                    rusqlite::params![wid, self.pid],
                )
                .expect("workspace row");
            }
            k2_core::db_ops::workspace_layout_save(&self.pid, &wid, &layout).expect("layout");
        });
        tab
    }

    fn admin_tab_alive(&self) -> bool {
        crate::v2_session_map::lookup_by_agent_name(&self.key).is_some_and(|s| s.is_child_alive())
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        if let Some(s) = crate::v2_session_map::unregister(&self.key) {
            s.kill();
        }
    }
}

/// Group 1: starting a session. A Member can't replace the Admin's shell
/// tab through v2 spawn (it stays alive), create a terminal under its id,
/// or name a `terminal-…` key on terminal spawn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_create_and_spawn() {
    let f = Fx::start().await;
    for command in ["claude", "python3"] {
        let r = f.post(
            &f.member,
            "/cli/sessions/v2/spawn",
            &[],
            Some(json!({ "agent_name": f.key, "cwd": f.ws, "command": command })),
        );
        refused(&format!("v2 spawn {command} under the Admin's key"), &r);
        assert!(
            f.admin_tab_alive(),
            "the Admin's tab still runs after {command}"
        );
    }
    let r = f.post(
        &f.member,
        "/cli/terminal/create",
        &[],
        Some(json!({ "id": f.sid, "cwd": f.ws, "command": "claude" })),
    );
    refused("create under the Admin's id", &r);
    let r = f.post(
        &f.member,
        "/cli/terminal/spawn",
        &[
            ("project", &f.ws),
            ("agent", "terminal-0123abcd"),
            ("command", "claude"),
        ],
        None,
    );
    refused("terminal spawn under a caller's terminal key", &r);
    assert!(f.admin_tab_alive());
    // attach_only answers with the live session only to someone who may
    // use it.
    let attach = json!({ "agent_name": f.key, "cwd": f.ws, "attach_only": true });
    let r = f.post(&f.member, "/cli/sessions/v2/spawn", &[], Some(attach.clone()));
    refused("v2 spawn attach_only under the Admin's key", &r);
    assert!(!r.body.contains(&f.sid), "no session id: {}", r.body);
    let r = f.post(&f.admin, "/cli/sessions/v2/spawn", &[], Some(attach));
    assert_eq!(r.status, 200, "the Admin attaches: {}", r.body);
    assert!(r.body.contains(&f.sid) && r.body.contains("attachOnly"), "{}", r.body);
}

/// Group 2: typing. terminal/write, send-message, the grid socket, and
/// workspace/msg naming the tab's session (a command line is refused, a
/// message isn't typed in; the GET form answers 405).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_write_send_grid() {
    let f = Fx::start().await;
    let mark = "K2MSGFLOORMARK";
    let text = format!("echo {mark}");
    refused(
        "workspace/msg with a command line",
        &f.post(&f.member, "/cli/workspace/msg", &[("workspace", &f.sid), ("text", &text), ("command", "echo x")], None),
    );
    let r = f.post(&f.member, "/cli/workspace/msg", &[("workspace", &f.sid), ("text", &text), ("wake", "false")], None);
    assert_eq!(r.status, 200, "workspace/msg: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(
        (v["success"].as_bool(), v["reason"].as_str()),
        (Some(false), Some(crate::v2_spawn::SHELL_TAB_NEEDS_ADMIN)),
        "workspace/msg: {v}"
    );
    // The GET form is POST-only now (405 before any arm).
    let r = f.get(&f.member, "/cli/workspace/msg", &[("workspace", &f.sid), ("text", &text)]);
    assert_eq!(r.status, 405, "workspace/msg GET: {}", r.body);
    // awareness/publish keys a signal by a free string: the Admin's tab
    // key. The session writer refuses the Member's bytes; an Admin's go in.
    k2_core::awareness::set_inject_provider(Box::new(crate::providers::DaemonInjectProvider));
    let amark = "K2AWAREFLOORMARK";
    let signal = |text: &str| {
        use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
        let s = AgentSignal::new(
            AgentAddress::Agent { workspace: WorkspaceId("floor-sender".into()), name: "x".into() },
            AgentAddress::Agent { workspace: WorkspaceId(f.key.clone()), name: "x".into() },
            SignalKind::Msg { text: text.into() },
        );
        serde_json::to_value(&s).expect("signal json")
    };
    let r = f.post(&f.member, "/cli/awareness/publish", &[], Some(signal(&format!("echo {amark}"))));
    assert_eq!(r.status, 200, "awareness/publish: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["injected_to_pty"], json!(false), "the Member's signal: {v}");
    let r = f.post(&f.admin, "/cli/awareness/publish", &[], Some(signal("an Admin's note")));
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["injected_to_pty"], json!(true), "the Admin's signal: {v}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let screen = crate::v2_session_map::lookup_by_agent_name(&f.key).expect("live").visible_text_rows().join("\n");
    assert!(!screen.contains(mark) && !screen.contains(amark), "nothing of the Member's reached the Admin's tab: {screen}");
    refused(
        "write",
        &f.post(
            &f.member,
            "/cli/terminal/write",
            &[("id", &f.sid), ("message", "echo hi")],
            None,
        ),
    );
    refused(
        "send-message",
        &f.post(
            &f.member,
            "/cli/terminal/send-message",
            &[],
            Some(json!({ "session_id": f.sid, "text": "hi" })),
        ),
    );
    refused(
        "grid",
        &f.get(&f.member, "/cli/sessions/grid", &[("session", &f.sid)]),
    );
}

/// The session writer's scope reaches inside the request's boxed future
/// (dispatcher: `write_floor::scope(Box::pin(handle_one_request(..)))`):
/// on a TCP request with no route gate in front of the write
/// (awareness/publish keys its signal by a free string, here the Admin's
/// shell tab), the writer still sees the acting login. The Member's bytes
/// are refused at the writer, the Admin's go in, and nothing of the
/// Member's reaches the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_the_session_writer_sees_the_login_inside_the_boxed_request() {
    let f = Fx::start().await;
    k2_core::awareness::set_inject_provider(Box::new(crate::providers::DaemonInjectProvider));
    let mark = "K2BOXEDSCOPEMARK";
    let signal = |text: &str| {
        use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
        let s = AgentSignal::new(
            AgentAddress::Agent { workspace: WorkspaceId("boxed-sender".into()), name: "x".into() },
            AgentAddress::Agent { workspace: WorkspaceId(f.key.clone()), name: "x".into() },
            SignalKind::Msg { text: text.into() },
        );
        serde_json::to_value(&s).expect("signal json")
    };
    let r = f.post(&f.member, "/cli/awareness/publish", &[], Some(signal(&format!("echo {mark}"))));
    assert_eq!(r.status, 200, "awareness/publish (Member): {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["injected_to_pty"], json!(false), "the writer saw the Member's login: {v}");
    let r = f.post(&f.admin, "/cli/awareness/publish", &[], Some(signal("an Admin's boxed-scope note")));
    assert_eq!(r.status, 200, "awareness/publish (Admin): {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["injected_to_pty"], json!(true), "an Admin's signal goes in: {v}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let screen = crate::v2_session_map::lookup_by_agent_name(&f.key).expect("live").visible_text_rows().join("\n");
    assert!(!screen.contains(mark), "nothing of the Member's reached the Admin's tab: {screen}");
}

/// Group 3: reading. terminal/read, the subscribe and bytes streams, and
/// the session events socket (the Admin sees a new shell tab, the Member
/// doesn't).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_read_subscribe_events() {
    let f = Fx::start().await;
    refused(
        "read",
        &f.get(&f.member, "/cli/terminal/read", &[("id", &f.sid)]),
    );
    refused(
        "subscribe",
        &f.get(&f.member, "/cli/sessions/subscribe", &[("session", &f.sid)]),
    );
    refused(
        "bytes",
        &f.get(&f.member, "/cli/sessions/bytes", &[("session", &f.sid)]),
    );

    let url = |tok: &str| {
        format!(
            "ws://127.0.0.1:{}/cli/sessions/events?token={}&path={}",
            f.d.port,
            enc(tok),
            enc(&f.ws)
        )
    };
    let (mut admin_ws, _) = tokio_tungstenite::connect_async(url(&f.admin))
        .await
        .expect("admin events");
    let (mut member_ws, _) = tokio_tungstenite::connect_async(url(&f.member))
        .await
        .expect("member events");
    // Both hellos first.
    for ws in [&mut admin_ws, &mut member_ws] {
        let first = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("hello in time")
            .expect("open")
            .expect("frame");
        assert!(
            first.to_text().expect("text").contains("hello"),
            "{first:?}"
        );
    }
    let second_key = format!("{}-2", f.key);
    let r = f.post(
        &f.admin,
        "/cli/sessions/v2/spawn",
        &[],
        Some(json!({ "agent_name": second_key, "cwd": f.ws })),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let second: Value = serde_json::from_str(&r.body).expect("json");
    let second_sid = second["sessionId"].as_str().expect("id").to_string();
    assert!(
        saw_added(&mut admin_ws, &second_sid, 15).await,
        "the Admin sees its new shell tab"
    );
    assert!(
        !saw_added(&mut member_ws, &second_sid, 3).await,
        "the Member never sees another person's shell tab"
    );
    if let Some(s) = crate::v2_session_map::unregister(&second_key) {
        s.kill();
    }
    // A title for the Admin's shell tab reaches the Admin's socket only.
    let tab = f.save_tab_layout();
    let r = f.post(&f.admin, "/cli/workspace/set-tab-title", &[], Some(json!({ "project": f.ws, "tabId": tab, "title": "vim secrets.env" })));
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(saw_frame(&mut admin_ws, "tab_title_changed", &tab, 15).await, "the Admin sees its tab's title");
    assert!(!saw_frame(&mut member_ws, "tab_title_changed", &tab, 3).await, "the Member never sees it");
}

/// Group 6: a published service's command line (`publish/run --cmd`)
/// runs as the server's user, so a Member's is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_publish_cmd() {
    let f = Fx::start().await;
    let q = [("project", f.ws.as_str()), ("name", "floorsvc"), ("cmd", "true"), ("port", "45981")];
    refused("publish run with a command line", &f.post(&f.member, "/cli/publish/run", &q, None));
}

/// Group 7: the body routes (kill, resize, kill-foreground, scroll,
/// set-focus, lifecycle-write) on the Admin's tab, compose history (only
/// the Member's own lines) and tab titles (the Admin's shell tab's title
/// is left out, and the Member can't rename it).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_body_routes_history_titles() {
    let f = Fx::start().await;
    let body = json!({ "id": f.sid, "cols": 40, "rows": 10, "lines": 1, "focused": true, "data": "echo hi\n" });
    for route in [
        "/cli/terminal/kill",
        "/cli/terminal/resize",
        "/cli/terminal/kill-foreground",
        "/cli/terminal/scroll",
        "/cli/terminal/set-focus",
        "/cli/terminal/lifecycle-write",
    ] {
        refused(route, &f.post(&f.member, route, &[], Some(body.clone())));
        assert!(f.admin_tab_alive(), "{route}: the Admin's tab still runs");
    }

    let line = "the Admin's own line";
    block(|| k2_core::workspace_compose_history::record_compose_send(&f.pid, line, "someone-else").expect("record"));
    let q = [("workspace_path", f.ws.as_str())];
    let admin = f.get(&f.admin, "/cli/terminal/compose-history", &q);
    assert!(admin.body.contains(line), "the Admin's history: {}", admin.body);
    let member = f.get(&f.member, "/cli/terminal/compose-history", &q);
    assert_eq!(member.status, 200, "{}", member.body);
    assert!(!member.body.contains(line), "the Member's history: {}", member.body);

    let tab = f.save_tab_layout();
    let title = "ssh prod-db";
    let r = f.post(&f.admin, "/cli/workspace/set-tab-title", &[], Some(json!({ "project": f.ws, "tabId": tab, "title": title })));
    assert_eq!(r.status, 200, "the Admin names its tab: {}", r.body);
    let q = [("project", f.ws.as_str())];
    let admin = f.get(&f.admin, "/cli/workspace/tab-titles", &q);
    assert!(admin.body.contains(title), "the Admin's titles: {}", admin.body);
    let member = f.get(&f.member, "/cli/workspace/tab-titles", &q);
    assert_eq!(member.status, 200, "{}", member.body);
    assert!(!member.body.contains(title), "the Member's titles: {}", member.body);
    refused(
        "rename the Admin's tab",
        &f.post(&f.member, "/cli/workspace/set-tab-title", &[], Some(json!({ "project": f.ws, "tabId": tab, "title": "mine" }))),
    );
}

/// Group 8: a Thread post naming the Admin's shell tab's session. A shell
/// tab's session id isn't a Thread address (404 for anyone), so nothing is
/// queued for the lane and nothing reaches the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_thread_lane() {
    let f = Fx::start().await;
    let screen = || crate::v2_session_map::lookup_by_agent_name(&f.key).expect("live").visible_text_rows().join("\n");
    let mark = "K2THREADFLOORMEMBER";
    let r = f.post(&f.member, "/cli/thread/post", &[("addr", &f.sid), ("text", &format!("echo {mark}"))], None);
    assert_eq!(r.status, 404, "the Member's post: {}", r.body);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!screen().contains(mark), "the Member's post reached the tab: {}", screen());
}

type EventsSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Did `session_added` for `sid` arrive on `ws` within `secs`?
async fn saw_added(ws: &mut EventsSocket, sid: &str, secs: u64) -> bool {
    saw_frame(ws, "session_added", sid, secs).await
}

/// Did a `kind` frame naming `needle` arrive on `ws` within `secs`?
async fn saw_frame(ws: &mut EventsSocket, kind: &str, needle: &str, secs: u64) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while let Ok(Some(Ok(msg))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if msg.to_text().is_ok_and(|t| t.contains(kind) && t.contains(needle)) {
            return true;
        }
    }
    false
}

/// Group 4: disrupting. v2 close and refresh (with a decoy id), pin-size,
/// sessions/resize and sessions/label. The Admin's tab stays alive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_close_refresh_pin_resize_label() {
    let f = Fx::start().await;
    let decoy = k2_core::session::SessionId::new().to_string();
    refused(
        "close",
        &f.post(
            &f.member,
            "/cli/sessions/v2/close",
            &[],
            Some(json!({ "id": decoy, "agent_name": f.key, "force": true })),
        ),
    );
    refused(
        "refresh",
        &f.post(
            &f.member,
            "/cli/sessions/v2/refresh",
            &[],
            Some(json!({ "agent_name": f.key })),
        ),
    );
    refused(
        "pin-size",
        &f.post(
            &f.member,
            "/cli/terminal/pin-size",
            &[],
            Some(json!({ "session": f.sid, "cols": 40, "rows": 10 })),
        ),
    );
    refused(
        "resize",
        &f.post(
            &f.member,
            "/cli/sessions/resize",
            &[("id", &f.sid), ("cols", "40"), ("rows", "10")],
            None,
        ),
    );
    refused(
        "label",
        &f.post(
            &f.member,
            "/cli/sessions/label",
            &[("id", &f.sid), ("label", "mine now")],
            None,
        ),
    );
    assert!(f.admin_tab_alive(), "the Admin's tab still runs");
}

/// Group 5: listings. The Member's lists leave the Admin's shell tab out;
/// the Admin's include it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_group_listings() {
    let f = Fx::start().await;
    for (route, q) in [
        (
            "/cli/sessions/list-for-workspace",
            vec![("path", f.ws.as_str())],
        ),
        ("/cli/agents/running", vec![]),
        ("/cli/companion/sessions", vec![]),
    ] {
        let admin = f.get(&f.admin, route, &q);
        assert_eq!(admin.status, 200, "{route}: {}", admin.body);
        assert!(
            admin.body.contains(&f.sid),
            "{route}: the Admin's list has its tab"
        );
        let member = f.get(&f.member, route, &q);
        assert_eq!(member.status, 200, "{route}: {}", member.body);
        assert!(
            !member.body.contains(&f.sid),
            "{route}: the Member's list leaves it out: {}",
            member.body
        );
    }
    let r = f.get(
        &f.member,
        "/cli/sessions/lookup-by-agent",
        &[("agent", &f.key)],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(
        (v["sessionId"].clone(), v["sessionAlive"].clone()),
        (Value::Null, json!(false)),
        "{v}"
    );
}
