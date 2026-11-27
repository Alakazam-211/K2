//! `k2 approve` over an agent's own cell socket (prd-signed-approvals-v1
//! S1). The bash CLI sends `/cli/approve/*` on the cell socket, so the
//! socket's capability allowlist (`session_token::is_agent_verb`) must let
//! the asking agent's four verbs (request, status, wait, cancel) reach the
//! handler, which then applies its own checks: `approve.request` on ask
//! (`approve_request_off`, never the gate's `owner_only`), and only the
//! asking workspace's own requests for status, wait and cancel. The
//! person's routes (get, pending, answer, rule) and the Owner/Admin switch
//! (agents) stay refused at the gate, before any handler.
//!
//! ISOLATION: `$HOME` is a short temp dir; the DB is the test DB. The
//! workspaces have no pinned Thread, so no card goes up and nothing is
//! pushed; no request is ever answered, so no agent is told anything.
// The per-cell socket is a Unix socket; on Windows cells reach the daemon
// over its TCP arm (cell_uds is a stub there), so this suite is Unix-only.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use k2_core::session::SessionId;
use k2_daemon::cell_server;
use k2_daemon::cell_uds;
use k2_daemon::session_token::{self, HookPrincipal};

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// The cell socket's refusal for a route that isn't an agent verb (the
/// permission-cards switch is off in this test, its default).
const GATE_REFUSAL: &str = r#"{"error":"Invalid or missing auth token"}"#;

/// A SHORT `$HOME` under `/tmp` (a Unix socket path is capped near 104
/// bytes on macOS).
fn set_short_home() -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).expect("clock");
    let tmp = k2_core::test_env::short_tmp(format!("k2ap{}{}", std::process::id(), nanos % 1_000_000));
    std::fs::create_dir_all(&tmp).expect("create temp HOME");
    std::env::set_var("HOME", &tmp);
    let _ = k2_core::db::init_for_tests();
    tmp
}

/// A workspace row; returns its id.
fn seed_workspace(tag: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let db = k2_core::db::shared();
    db.lock()
        .execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            rusqlite::params![id, handle, format!("/tmp/apc-{handle}")],
        )
        .expect("seed project");
    id
}

/// The owner's linked login: the person every agent works for (who a
/// request with no `to` asks).
fn seed_owner_login() -> String {
    let user = format!("own{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    k2_core::connect_users::add_user(&user, "password123").expect("add_user");
    k2_core::connect_users::set_role(&user, k2_core::connect_users::Role::Owner).expect("set_role");
    let mut s = k2_core::app_settings::load();
    s.owner_accounts = vec![user.clone()];
    k2_core::app_settings::save(&s).expect("save settings");
    user
}

fn grant(ws: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::approve_requests::set_agent(&conn, ws, true, "owner", k2_core::overlay::now_secs()).expect("grant approve.request");
}

/// A cell for `ws`: its socket, served, and its passport.
struct Cell {
    sock: PathBuf,
    token: String,
}

async fn cell(ws: &str, pane: &str) -> Cell {
    let sid = SessionId::new();
    let token = session_token::mint_session_token(
        &sid,
        pane,
        HookPrincipal { workspace_uuid: ws.to_string(), agent_address: format!("{pane}-agent") },
        session_token::CredMode::ApiKey,
        session_token::Provider::Anthropic,
    );
    let listener = cell_uds::bind_cell_socket(&sid).expect("bind cell socket");
    let sock = cell_uds::cell_socket_path(&sid);
    cell_server::serve_cell(sid, listener, None);
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    Cell { sock, token }
}

async fn uds(sock: &Path, method: &str, path_q: &str, token: &str, body: Option<&Value>) -> (u16, String) {
    let payload = body.map(Value::to_string).unwrap_or_default();
    let mut raw = format!("{method} {path_q} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n");
    if body.is_some() {
        raw.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", payload.len()));
    }
    raw.push_str("\r\n");
    raw.push_str(&payload);
    let mut stream = UnixStream::connect(sock).await.expect("connect cell socket");
    stream.write_all(raw.as_bytes()).await.expect("write request");
    stream.flush().await.expect("flush");
    let mut out = Vec::new();
    stream.read_to_end(&mut out).await.expect("read answer");
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("no status line: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (status, body)
}

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {body}"))
}

const KEY: &str = "91ac1312245d73df57fe662bd9502777017b542cf30a9d9569957841c5f58a19";

/// A strict payload answerable for ten more minutes, accepting [`KEY`].
fn payload_b64() -> String {
    let now = k2_core::overlay::now_secs();
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let json = format!(
        "{{\"kind\":\"com.example.release\",\"kind_v\":1,\"rp\":\"release@test\",\"approver\":\"alex\",\"approver_keys\":[\"{KEY}\"],\"nonce\":\"{nonce}\",\"issued\":\"{}\",\"answer_by\":\"{}\",\"body\":{{\"tag\":\"v1\"}}}}",
        k2_approve::time::format_utc(now - 3600),
        k2_approve::time::format_utc(now + 600)
    );
    let mut b = k2_approve::PREFIX.to_vec();
    b.extend_from_slice(json.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// Without `approve.request` the HANDLER refuses the ask with the
/// permission's own code (the wall a permission card matches), not the
/// gate's codeless 403; the person's routes and the switch stay refused at
/// the gate.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_permission_the_handler_refuses_and_person_routes_stay_off_the_socket() {
    let _g = k2_core::test_env::serial(&ENV_LOCK);
    k2_core::test_isolation::assert_no_prod_env();
    let home = set_short_home();
    seed_owner_login();
    let ws = seed_workspace("apcoff");
    let c = cell(&ws, "apc-off").await;

    let (status, body) = uds(&c.sock, "POST", "/cli/approve/request", &c.token, Some(&json!({ "payload_b64": payload_b64() }))).await;
    assert_eq!(status, 403, "{body}");
    let v = json_of(&body);
    assert_eq!(v["error"]["code"], "approve_request_off", "the handler's refusal, not the gate's: {body}");
    assert_ne!(v["error"]["code"], "owner_only", "{body}");
    // Nothing was stored.
    let n: i64 = k2_core::db::shared().lock().query_row("SELECT COUNT(*) FROM approval_requests", [], |r| r.get(0)).expect("count");
    assert_eq!(n, 0);

    // The person's routes and the Owner/Admin switch: refused before any
    // handler (the handler would answer approval_person_only / owner_or_admin).
    for (method, path_q, body) in [
        ("GET", "/cli/approve/get?id=ap_x", None),
        ("GET", "/cli/approve/pending", None),
        ("POST", "/cli/approve/answer", Some(json!({ "id": "ap_x", "decision": "decline" }))),
        ("POST", "/cli/approve/rule", Some(json!({ "workspace": ws, "rule": "allow" }))),
        ("GET", "/cli/approve/agents", None),
        ("POST", "/cli/approve/agents", Some(json!({ "workspace": ws, "on": true }))),
    ] {
        let (status, resp) = uds(&c.sock, method, path_q, &c.token, body.as_ref()).await;
        assert_eq!(status, 403, "{method} {path_q}: {resp}");
        assert_eq!(resp, GATE_REFUSAL, "{method} {path_q} reached a handler: {resp}");
    }
    // The agent did not grant itself.
    let db = k2_core::db::shared();
    assert!(!k2_core::approve_requests::agent_may_request(&db.lock(), &ws).expect("read grant"));
    drop(db);
    let _ = std::fs::remove_dir_all(&home);
}

/// With `approve.request`, the ask succeeds over the socket and status,
/// wait and cancel work on the agent's own request; another agent can
/// neither read nor cancel it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_the_permission_an_agent_asks_reads_waits_and_cancels_its_own_request_over_the_socket() {
    let _g = k2_core::test_env::serial(&ENV_LOCK);
    k2_core::test_isolation::assert_no_prod_env();
    let home = set_short_home();
    let owner = seed_owner_login();
    let ws = seed_workspace("apcon");
    grant(&ws);
    let c = cell(&ws, "apc-on").await;

    let (status, body) = uds(&c.sock, "POST", "/cli/approve/request", &c.token, Some(&json!({ "payload_b64": payload_b64() }))).await;
    assert_eq!(status, 200, "{body}");
    let v = json_of(&body);
    assert_eq!(v["state"], "waiting", "{body}");
    assert_eq!(v["person"], owner, "{body}");
    let id = v["id"].as_str().unwrap_or_else(|| panic!("no id: {body}")).to_string();

    // status: the one request, and the list.
    let (status, body) = uds(&c.sock, "GET", &format!("/cli/approve/status?id={id}"), &c.token, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_of(&body)["id"], id.as_str(), "{body}");
    let (status, body) = uds(&c.sock, "GET", "/cli/approve/status", &c.token, None).await;
    assert_eq!(status, 200, "{body}");
    let rows = json_of(&body)["requests"].as_array().unwrap_or_else(|| panic!("no requests: {body}")).clone();
    assert_eq!(rows.len(), 1, "{body}");
    assert_eq!(rows[0]["id"], id.as_str(), "{body}");

    // wait: returns at its timeout, still waiting.
    let (status, body) = uds(&c.sock, "GET", &format!("/cli/approve/wait?id={id}&timeout=1"), &c.token, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_of(&body)["state"], "waiting", "{body}");

    // Another agent, granted too, on its own socket: its id lookups are
    // "not found", its list is empty, and its cancel changes nothing.
    let other = seed_workspace("apcother");
    grant(&other);
    let o = cell(&other, "apc-other").await;
    let (status, body) = uds(&o.sock, "GET", &format!("/cli/approve/status?id={id}"), &o.token, None).await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(json_of(&body)["error"]["code"], "approval_not_found", "{body}");
    let (status, body) = uds(&o.sock, "GET", &format!("/cli/approve/wait?id={id}&timeout=1"), &o.token, None).await;
    assert_eq!(status, 404, "{body}");
    let (status, body) = uds(&o.sock, "GET", "/cli/approve/status", &o.token, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_of(&body)["requests"], json!([]), "{body}");
    let (status, body) = uds(&o.sock, "POST", "/cli/approve/cancel", &o.token, Some(&json!({ "id": id }))).await;
    assert_eq!(status, 404, "{body}");
    let (status, body) = uds(&c.sock, "GET", &format!("/cli/approve/status?id={id}"), &c.token, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_of(&body)["state"], "waiting", "another agent's cancel changed it: {body}");

    // cancel: the asking agent withdraws its own.
    let (status, body) = uds(&c.sock, "POST", "/cli/approve/cancel", &c.token, Some(&json!({ "id": id }))).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_of(&body)["state"], "cancelled", "{body}");
    // A GET to a mutating route is the handler's 405, not the gate's 403.
    let (status, body) = uds(&c.sock, "GET", "/cli/approve/cancel", &c.token, None).await;
    assert_eq!(status, 405, "{body}");
    let _ = std::fs::remove_dir_all(&home);
}
