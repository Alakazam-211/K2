//! An agent's own workspace, the steps a person makes (0.47.0, Rosson
//! 2026-12-04): with "Permission cards (Beta)" on for the server and the
//! agent, each refusal an agent's passport meets on the TCP port (as the
//! CLI sends it, `?token=`) ends with the standard Ask line for its card,
//! for its own workspace only; the printed request raises the card, and
//! the agent can't answer it. Never "It can't be requested." for these,
//! never "Settings". Another workspace named is `own_workspace_only`, with
//! no card.
//!
//! The approve paths (a person's Allow makes exactly the change; a Member,
//! or an Admin where the owner decides, is refused at the click) are the
//! unit tests in `permission/actions/own_workspace_tests.rs`.
//!
//! Its own binary: it flips the process-wide switch. A short temp `$HOME`,
//! the test DB; the live session is a `cat` in a PTY. No vault, keychain,
//! real `~/.k2` or running daemon is touched.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use k2_core::session::SessionId;
use k2_daemon::session_token::{self, HookPrincipal};
use k2_daemon::test_harness;
use serde_json::{json, Value};
use k2_core::brand::CLI_NAME;

const OWNER: &str = "owner-token-permission-own-workspace";
const MAP_KEY: &str = "tab-permission-own-ws";
const WHY: &str = "--why \"<what you need it for>\"";

struct Live(std::sync::Arc<k2_core::terminal::DaemonPtySession>);

impl Drop for Live {
    fn drop(&mut self) {
        k2_daemon::v2_session_map::unregister(MAP_KEY);
        self.0.kill();
        k2_core::permission::gate::set_server_switch(false);
    }
}

struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {} {}", self.status, self.body))
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn tcp(port: u16, method: &str, path: &str, token: &str, body: Option<&Value>) -> Resp {
    let sep = if path.contains('?') { '&' } else { '?' };
    let pq = format!("{path}{sep}token={}", enc(token));
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    let raw = match body {
        Some(b) => {
            let b = b.to_string();
            format!(
                "{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
                b.len()
            )
        }
        None => format!("{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
    };
    s.write_all(raw.as_bytes()).expect("write");
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("{method} {path}: {e}"),
        }
    }
    let text = String::from_utf8_lossy(&out).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or_else(|| panic!("no HTTP answer to {method} {path}: {text:?}"));
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).expect("status");
    Resp { status, body: body.to_string() }
}

fn project_id_for(path: &std::path::Path) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT id FROM projects WHERE path = ?1", [path.to_string_lossy().to_string()], |r| r.get(0))
        .unwrap_or_else(|e| panic!("{} is not registered: {e}", path.display()))
}

fn handle_of(id: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT handle FROM projects WHERE id = ?1", [id], |r| r.get(0)).expect("handle")
}

fn confirm_on(bound: &str, who: &str) -> String {
    if k2_daemon::vault::get().is_err() {
        k2_daemon::vault::boot(&k2_core::paths::k2_home());
    }
    k2_daemon::vault::get().expect("vault open").confirm.mint("agent-access-on", Some(bound), who, "local-auth")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_persons_step_on_its_own_workspace_ends_with_its_card() {
    for (k, _) in std::env::vars() {
        if k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_") {
            std::env::remove_var(k);
        }
    }
    let t = k2_core::test_env::TempHome::short();
    k2_core::db::init_for_tests();
    let home: PathBuf = dunce::canonicalize(t.path()).expect("canonical home");
    let d = test_harness::start(OWNER).await;
    let port = d.port;
    let own = home.join("own");
    let other = home.join("other");
    for ws in [&own, &other] {
        let r = tcp(port, "POST", &format!("/cli/workspace/create?path={}&no_wiki=1&no_agents_md=1", enc(&ws.to_string_lossy())), OWNER, None);
        assert_eq!(r.status, 200, "create {}: {}", ws.display(), r.body);
    }
    let own_id = project_id_for(&own);
    let own_handle = handle_of(&own_id);
    // Its Thread (the pinned conversation a person answers cards on).
    {
        let conv = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &own_id, None, Some(&conv), "claude", "system", "running")
            .expect("pin its Thread");
    }
    let other_s = other.to_string_lossy().to_string();

    let sid = SessionId::new();
    let session = k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
        session_id: sid,
        cols: 80,
        rows: 24,
        cwd: Some(own.clone()),
        program: Some("/bin/cat".to_string()),
        args: vec![],
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: k2_core::terminal::LabelSource::Pty,
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
    })
    .expect("spawn a live session");
    let _live = Live(session.clone());
    k2_daemon::v2_session_map::register(MAP_KEY.to_string(), session);
    let passport = session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal { workspace_uuid: own_id.clone(), agent_address: own_handle.clone() },
        session_token::CredMode::ApiKey,
        session_token::Provider::Anthropic,
    );

    // Cards on: the server's switch and the agent's own.
    let r = tcp(port, "POST", "/cli/settings/update", OWNER, Some(&json!({ "permissionCards": true })));
    assert_eq!(r.status, 200, "{}", r.body);
    let confirm = confirm_on(&format!("{own_id}:permission_cards"), "owner");
    let r = tcp(
        port,
        "POST",
        "/cli/agent-access/set",
        OWNER,
        Some(&json!({ "toggle": "permission_cards", "workspace": own_id, "value": true, "confirmToken": confirm })),
    );
    assert_eq!(r.status, 200, "{}", r.body);

    // Each step, its code and its Ask line.
    let cases: Vec<(&str, Value, &str, String)> = vec![
        (
            "/cli/workspace/set-handle",
            json!({ "handle": "renamed-own" }),
            "handle_needs_person",
            format!("{CLI_NAME} permission request workspace.set-handle handle=renamed-own {WHY}"),
        ),
        (
            "/cli/agent/identity",
            json!({ "handle": "renamed-own" }),
            "agent_cannot_rename",
            format!("{CLI_NAME} permission request workspace.set-handle handle=renamed-own {WHY}"),
        ),
        ("/cli/wiki/serve/on", json!({}), "wiki_serve_needs_person", format!("{CLI_NAME} permission request wiki.serve {WHY}")),
        // Steward M2: the off door with mode=on still starts the site.
        ("/cli/wiki/serve/off?mode=on", json!({}), "wiki_serve_needs_person", format!("{CLI_NAME} permission request wiki.serve {WHY}")),
        ("/cli/agent/retire", json!({}), "owner_only", format!("{CLI_NAME} permission request agent.retire {WHY}")),
        ("/cli/workspace/remove", json!({}), "owner_only", format!("{CLI_NAME} permission request workspace.remove {WHY}")),
        ("/cli/wiki/location/approve", json!({}), "owner_only", format!("{CLI_NAME} permission request wiki.location-approve {WHY}")),
        ("/cli/remote-instruct?enable=1", json!({}), "owner_only", format!("{CLI_NAME} permission request remote.instruct {WHY}")),
    ];
    for (path, body, code, ask) in &cases {
        let r = tcp(port, "POST", path, &passport, Some(body));
        assert_eq!(r.status, 403, "{path}: {}", r.body);
        let v = r.json();
        // agent/identity's refusal keeps its flat shape ({"error": code}).
        let got = if *path == "/cli/agent/identity" { &v["error"] } else { &v["error"]["code"] };
        assert_eq!(got, *code, "{path}: {v}");
        assert_eq!(v["permission"]["command"], *ask, "{path}: the Ask line: {v}");
        assert!(!r.body.contains("Settings"), "{path}: an agent's refusal never says Settings: {}", r.body);
        assert!(!r.body.contains("can't be requested"), "{path}: {}", r.body);
    }

    // Another workspace: own_workspace_only, no card.
    for (path, body) in [
        ("/cli/agent/retire", json!({ "q": other_s })),
        ("/cli/workspace/remove", json!({ "path": other_s })),
        ("/cli/workspace/set-handle", json!({ "project": other_s, "handle": "x" })),
    ] {
        let r = tcp(port, "POST", path, &passport, Some(&body));
        let v = r.json();
        assert_eq!((r.status, v["error"]["code"].as_str()), (403, Some("own_workspace_only")), "{path}: {v}");
        assert!(v["permission"].get("command").is_none(), "{path}: no card for another workspace: {v}");
    }

    // The printed ask raises the card; nothing changes until a person
    // answers, and the agent can't answer its own.
    let r = tcp(
        port,
        "POST",
        "/cli/permission/request",
        &passport,
        Some(&json!({ "action": "workspace.set-handle", "params": { "handle": "renamed-own" }, "why": "The team asked for the shorter name" })),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["status"], "pending", "{v}");
    let card = v["card"].as_str().unwrap_or_else(|| panic!("no card: {v}")).to_string();
    let r = tcp(port, "POST", "/cli/thread/answer", &passport, Some(&json!({ "addr": own_handle, "id": card, "answer": "Allow" })));
    assert_eq!(r.status, 403, "the agent answering its own card: {}", r.body);
    assert_eq!(handle_of(&own_id), own_handle, "nothing changed before a person's answer");

    // Admin tier (prd-permission-card-tiers-v1 §2.3): the agent's "Admin
    // permission cards" switch gates every new card; its General-cards
    // switch doesn't. General off, admin on: the card still goes up.
    k2_core::workspace::settings::set_agents_can_ask_person(&own_id, false).expect("general off");
    let ask = |action: &str| {
        tcp(port, "POST", "/cli/permission/request", &passport, Some(&json!({ "action": action, "params": {}, "why": "The team asked for it today" })))
    };
    let r = ask("wiki.serve");
    assert_eq!((r.status, r.json()["status"].as_str()), (200, Some("pending")), "general off, admin on: {}", r.body);
    // Admin off, general on: no new card is raised, whatever it is.
    k2_core::workspace::settings::set_agents_can_ask_person(&own_id, true).expect("general on");
    k2_core::workspace::settings::set_agents_can_request_permissions(&own_id, false).expect("admin off");
    for action in [
        "workspace.set-handle",
        "context.remove",
        "context.off",
        "wiki.serve",
        "agent.retire",
        "workspace.remove",
        "wiki.location-approve",
        "team.link",
        "team.unlink",
        "remote.instruct",
        "remote.instruct-off",
    ] {
        let r = ask(action);
        assert_eq!(r.status, 405, "{action} with the agent's admin cards off: {}", r.body);
        assert!(!r.body.contains("pending"), "{action}: {}", r.body);
    }
}
