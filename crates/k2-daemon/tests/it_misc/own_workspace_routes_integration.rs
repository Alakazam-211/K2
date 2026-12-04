//! An agent's own workspace (Rosson 2026-12-04, audit rows 2a, 2b and
//! 2c-11): through the real doors (a daemon on a port, and the session's
//! cell socket), an agent's passport reaches each route for its OWN
//! workspace (200), and another workspace named in the query or in the
//! body is 403 `own_workspace_only`, never silently its own. A GET on a
//! write is 405. The steps a person makes (handle, removing or turning
//! off a context layer, starting the wiki's site) are 403 with their
//! code, and nothing changes.
//!
//! ISOLATION: a short temp `$HOME` (the cell socket lives under it) and
//! the test DB. The live session is a `cat` in a PTY; nothing is spawned
//! for a route (ensure-canonical-session and launch are not called for
//! the own workspace here).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use k2_core::session::SessionId;
use k2_daemon::session_token::{self, HookPrincipal};
use k2_daemon::test_harness;
use serde_json::{json, Value};

const OWNER: &str = "own-workspace-routes-owner-token";
const MAP_KEY: &str = "tab-own-ws-routes";

struct Live(std::sync::Arc<k2_core::terminal::DaemonPtySession>);

impl Drop for Live {
    fn drop(&mut self) {
        k2_daemon::v2_session_map::unregister(MAP_KEY);
        self.0.kill();
    }
}

struct Resp {
    status: u16,
    raw: String,
}

impl Resp {
    fn code(&self) -> String {
        let v: Value = serde_json::from_str(&self.raw).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.raw));
        v["error"]["code"].as_str().unwrap_or_else(|| panic!("no error.code: {}", self.raw)).to_string()
    }
}

/// What a body is sent as.
#[derive(Clone, Copy)]
enum Kind {
    Json,
    Form,
}

fn read_answer(s: &mut impl Read, what: &str) -> Resp {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let text = String::from_utf8_lossy(&raw).to_string();
        if let Some((head, rest)) = text.split_once("\r\n\r\n") {
            let n = head
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
            if n.is_some_and(|n| rest.len() >= n) {
                break;
            }
        }
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) => panic!("read {what}: {e}"),
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, rest) = text.split_once("\r\n\r\n").unwrap_or_else(|| panic!("no HTTP response to {what}: {text:?}"));
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).expect("status code");
    Resp { status, raw: rest.to_string() }
}

fn request(method: &str, path: &str, bearer: &str, body: Option<(&str, Kind)>) -> String {
    let (payload, ctype) = match body {
        Some((b, Kind::Json)) => (b, "application/json"),
        Some((b, Kind::Form)) => (b, "application/x-www-form-urlencoded"),
        None => ("", "application/json"),
    };
    let len = if method == "POST" { format!("Content-Type: {ctype}\r\nContent-Length: {}\r\n", payload.len()) } else { String::new() };
    format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nAuthorization: Bearer {bearer}\r\n{len}\r\n{payload}")
}

fn http(port: u16, method: &str, path: &str, bearer: &str, body: Option<(&str, Kind)>) -> Resp {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    s.write_all(request(method, path, bearer, body).as_bytes()).expect("write");
    read_answer(&mut s, &format!("{method} {path}"))
}

#[cfg(unix)]
fn uds(sock: &Path, method: &str, path: &str, bearer: &str, body: Option<(&str, Kind)>) -> Resp {
    let mut s = std::os::unix::net::UnixStream::connect(sock).expect("connect cell socket");
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    s.write_all(request(method, path, bearer, body).as_bytes()).expect("write");
    read_answer(&mut s, &format!("cell {method} {path}"))
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn project_id_for(path: &Path) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT id FROM projects WHERE path = ?1", [path.to_string_lossy().to_string()], |r| r.get(0))
        .unwrap_or_else(|e| panic!("{} is not registered: {e}", path.display()))
}

/// The answer a route gives the agent for its own workspace.
#[derive(Clone, Copy, Debug)]
enum Own {
    /// 200.
    Ok,
    /// The handler ran (its own 400/404/409 for state this test doesn't
    /// set up is not a refusal): never 401, 403 or 405.
    Reached,
}

/// One route: method, path, the agent's own request (query args after the
/// path; a JSON body for a body route), and what it answers.
struct Case {
    path: &'static str,
    get: bool,
    /// Query args for the own request (no workspace key: the server's).
    query: String,
    /// A JSON body for a body route (no workspace key).
    body: Option<Value>,
    /// The body route's workspace keys (to name another workspace with).
    keys: &'static [&'static str],
    own: Own,
}

fn get(path: &'static str, query: &str, own: Own) -> Case {
    Case { path, get: true, query: query.to_string(), body: None, keys: &[], own }
}
fn post(path: &'static str, query: &str, own: Own) -> Case {
    Case { path, get: false, query: query.to_string(), body: None, keys: &[], own }
}
fn body(path: &'static str, b: Value, keys: &'static [&'static str], own: Own) -> Case {
    Case { path, get: false, query: String::new(), body: Some(b), keys, own }
}

fn cases(sid: &SessionId) -> Vec<Case> {
    use Own::{Ok, Reached};
    vec![
        get("/cli/workspace/handle", "", Ok),
        get("/cli/workspace/tab-titles", "", Ok),
        body("/cli/workspace/set-tab-title", json!({ "tabId": "t1", "title": "Hi" }), &["project"], Ok),
        get("/cli/chat/list", "", Ok),
        get("/cli/chat/custom-names", "", Ok),
        get("/cli/chat/pinned", "", Ok),
        body("/cli/heartbeat/set-show-sessions", json!({ "enabled": true }), &["project_path"], Ok),
        body("/cli/skills/create", json!({ "name": "own-skill" }), &["project_path"], Ok),
        body("/cli/skills/write-opt-in", json!({ "skill": "k2-agent" }), &["project_path"], Ok),
        body("/cli/skills/remove", json!({ "name": "own-skill" }), &["project_path"], Ok),
        body("/cli/context/regen", json!({}), &["project"], Reached),
        get("/cli/wiki/serve/status", "", Ok),
        post("/cli/wiki/serve/off", "", Ok),
        body("/cli/workspace/set", json!({ "fields": { "design_mode_enabled": true } }), &["project"], Ok),
        post("/cli/worktree", "enable=0", Ok),
        body("/cli/onboarding/harness-fanout-enabled", json!({}), &["project_path"], Ok),
        body("/cli/onboarding/set-harness-fanout-enabled", json!({ "enabled": false }), &["project_path"], Ok),
        body("/cli/canonical/detect-state", json!({}), &["project_path"], Reached),
        get("/cli/project-config/get", "", Ok),
        body("/cli/review-checklist/init", json!({ "items": [], "agent_name": "own-agent", "branch": "main" }), &["workspace_path"], Ok),
        get("/cli/review-checklist/read", "", Ok),
        get("/cli/agents/running", "", Ok),
        get("/cli/sessions/list-for-workspace", "", Ok),
        post("/cli/sessions/label", &format!("id={sid}&label=own-label"), Ok),
        post("/cli/workspace/set-agent-display-name", "name=Own%20Agent", Ok),
        post("/cli/agents/create", "name=own-helper&role=helper", Ok),
        post("/cli/agent/update", "agent=own-helper&field=role&value=lead", Reached),
        post("/cli/status", "agent=own-helper&message=working", Reached),
    ]
}

/// One own-workspace request for `c`: (method, path and query, body).
fn own_request(c: &Case) -> (&'static str, String, Option<String>) {
    let method = if c.get { "GET" } else { "POST" };
    let path = if c.query.is_empty() { c.path.to_string() } else { format!("{}?{}", c.path, c.query) };
    (method, path, c.body.as_ref().map(Value::to_string))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_manages_its_own_workspace_and_no_other() {
    let t = k2_core::test_env::TempHome::short();
    k2_core::db::init_for_tests();
    let home: PathBuf = dunce::canonicalize(t.path()).expect("canonical home");
    let d = test_harness::start(OWNER).await;
    let port = d.port;
    let own = home.join("own");
    let other = home.join("other");
    for ws in [&own, &other] {
        let r = http(port, "POST", &format!("/cli/workspace/create?path={}&no_wiki=1&no_agents_md=1", enc(&ws.to_string_lossy())), OWNER, None);
        assert_eq!(r.status, 200, "owner create {}: {}", ws.display(), r.raw);
    }
    let own_s = own.to_string_lossy().to_string();
    let other_s = other.to_string_lossy().to_string();
    let other_id = project_id_for(&other);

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
        HookPrincipal { workspace_uuid: project_id_for(&own), agent_address: "own-agent".into() },
        session_token::CredMode::ApiKey,
        session_token::Provider::Anthropic,
    );

    for c in cases(&sid) {
        assert!(k2_daemon::own_workspace_routes::is_route(c.path), "{}", c.path);
        let (method, path, b) = own_request(&c);
        let kind = Kind::Json;

        // Its own workspace: the handler's answer.
        let r = http(port, method, &path, &passport, b.as_deref().map(|b| (b, kind)));
        match c.own {
            Own::Ok => assert_eq!(r.status, 200, "own {method} {path}: {}", r.raw),
            Own::Reached => assert!(![401, 403, 405].contains(&r.status), "own {method} {path}: {} {}", r.status, r.raw),
        }

        // Another workspace in the query: 403, never its own.
        let sep = if path.contains('?') { '&' } else { '?' };
        for key in ["project", "project_path", "project_id"] {
            let value = if key == "project_id" { other_id.clone() } else { other_s.clone() };
            let q = format!("{path}{sep}{key}={}", enc(&value));
            let r = http(port, method, &q, &passport, b.as_deref().map(|b| (b, kind)));
            assert_eq!(r.status, 403, "query {key}=other, {method} {q}: {}", r.raw);
            assert_eq!(r.code(), "own_workspace_only", "query {key}=other, {method} {q}");
        }

        // Another workspace in the body: 403.
        if !c.get {
            let (other_body, kind) = match &c.body {
                Some(v) => {
                    let mut v = v.clone();
                    for k in c.keys {
                        v[*k] = json!(other_s);
                    }
                    (v.to_string(), Kind::Json)
                }
                None => (format!("project={}", enc(&other_s)), Kind::Form),
            };
            let r = http(port, method, &path, &passport, Some((&other_body, kind)));
            assert_eq!(r.status, 403, "body names other, {method} {path} {other_body}: {}", r.raw);
            assert_eq!(r.code(), "own_workspace_only", "body names other, {method} {path}");
            // Its own workspace named in the body is fine.
            if let Some(v) = &c.body {
                let mut v = v.clone();
                for k in c.keys {
                    v[*k] = json!(own_s);
                }
                let r = http(port, method, &path, &passport, Some((&v.to_string(), Kind::Json)));
                assert!(r.status != 403, "body names its own, {method} {path}: {}", r.raw);
            }
            // A GET on a write: 405.
            let r = http(port, "GET", &path, &passport, None);
            assert_eq!(r.status, 405, "GET on the write {path}: {}", r.raw);
        }
    }

    // What the own requests did, on disk and in the DB.
    assert!(k2_core::workspace::agent_identity::workspace_agent_path(&own_s).exists(), "agents/create wrote its own agent folder");
    assert!(!k2_core::workspace::agent_identity::workspace_agent_path(&other_s).exists(), "and not the other's");
    assert!(!other.join(".k2/skills/own-skill").exists(), "nothing reached the other workspace");

    // workspace/set: only the agent's fields.
    for f in ["api_skip_permissions", "db_agent_access", "dns_manage_enabled", "mail_agent_send"] {
        let b = json!({ "fields": { f: "1" } }).to_string();
        let r = http(port, "POST", "/cli/workspace/set", &passport, Some((&b, Kind::Json)));
        assert_eq!(r.status, 403, "{f}: {}", r.raw);
        assert_eq!(r.code(), "agent_set_field_refused", "{f}");
    }

    // The steps a person makes: their code, nothing changes.
    for (path, b, code) in [
        ("/cli/workspace/set-handle", Some(json!({ "handle": "renamed-own" }).to_string()), "handle_needs_person"),
        ("/cli/context/remove", Some(json!({ "id": "any" }).to_string()), "context_needs_person"),
        ("/cli/context/set-enabled", Some(json!({ "id": "any", "enabled": false }).to_string()), "context_needs_person"),
        ("/cli/wiki/serve/on", None, "wiki_serve_needs_person"),
    ] {
        let r = http(port, "POST", path, &passport, b.as_deref().map(|b| (b, Kind::Json)));
        assert_eq!(r.status, 403, "{path}: {}", r.raw);
        assert_eq!(r.code(), code, "{path}");
        assert!(!r.raw.contains("Settings"), "{path}: an agent's refusal never says Settings: {}", r.raw);
    }
    let handle: String = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT handle FROM projects WHERE path = ?1", [own_s.clone()], |r| r.get(0)).expect("handle")
    };
    assert_ne!(handle, "renamed-own", "the handle is a person's");

    // Audit 2c, a person's steps (`own_workspace_routes::PERSON_ROUTES`):
    // its own workspace is `owner_only` (the card's wall), another one is
    // `own_workspace_only`; no handler runs, a GET is 405.
    for (path, own_b, other_b) in [
        ("/cli/agent/retire", json!({ "q": own_s }), json!({ "q": other_s })),
        ("/cli/workspace/remove", json!({ "path": own_s }), json!({ "path": other_s })),
        ("/cli/wiki/location/approve", json!({}), json!({ "project": other_s })),
        ("/cli/remote-instruct", json!({ "enable": "1" }), json!({ "project": other_s, "enable": "1" })),
        ("/cli/agents-manage-skin", json!({ "enable": true }), json!({ "project": other_id, "enable": true })),
    ] {
        let r = http(port, "POST", path, &passport, Some((&own_b.to_string(), Kind::Json)));
        assert_eq!((r.status, r.code()), (403, "owner_only".to_string()), "{path}, its own: {}", r.raw);
        assert!(!r.raw.contains("Settings"), "{path}: {}", r.raw);
        let r = http(port, "POST", path, &passport, Some((&other_b.to_string(), Kind::Json)));
        assert_eq!((r.status, r.code()), (403, "own_workspace_only".to_string()), "{path}, another: {}", r.raw);
        let r = http(port, "POST", &format!("{path}?project={}", enc(&other_s)), &passport, Some(("{}", Kind::Json)));
        assert_eq!((r.status, r.code()), (403, "own_workspace_only".to_string()), "{path}, another in the query: {}", r.raw);
        let r = http(port, "GET", path, &passport, None);
        assert_eq!(r.status, 405, "GET {path}: {}", r.raw);
    }
    assert!(k2_daemon::workspace_msg::resolve_workspace(&project_id_for(&own)).is_some(), "still registered");
    assert!(own.is_dir(), "never retired");

    // The cell socket: the same routes, the same rule.
    #[cfg(unix)]
    {
        let listener = k2_daemon::cell_uds::bind_cell_socket(&sid).expect("bind cell socket");
        let sock = k2_daemon::cell_uds::cell_socket_path(&sid);
        k2_daemon::cell_server::serve_cell(sid, listener, None);
        tokio::time::sleep(Duration::from_millis(80)).await;
        let r = uds(&sock, "GET", "/cli/workspace/handle", &passport, None);
        assert_eq!(r.status, 200, "cell, handle: {}", r.raw);
        let r = uds(&sock, "GET", &format!("/cli/workspace/handle?project={}", enc(&other_s)), &passport, None);
        assert_eq!((r.status, r.code()), (403, "own_workspace_only".to_string()), "cell, handle of another: {}", r.raw);
        let b = json!({ "project_path": other_s, "enabled": false }).to_string();
        let r = uds(&sock, "POST", "/cli/heartbeat/set-show-sessions", &passport, Some((&b, Kind::Json)));
        assert_eq!((r.status, r.code()), (403, "own_workspace_only".to_string()), "cell, body names another: {}", r.raw);
        let b = json!({ "items": [], "agent_name": "own-agent", "branch": "main" }).to_string();
        let r = uds(&sock, "POST", "/cli/review-checklist/write", &passport, Some((&b, Kind::Json)));
        assert_eq!(r.status, 200, "cell, review checklist (P2 body restamp): {}", r.raw);
        let r = uds(&sock, "GET", "/cli/heartbeat/set-show-sessions", &passport, None);
        assert_eq!(r.status, 405, "cell, GET on a write: {}", r.raw);
    }
}
