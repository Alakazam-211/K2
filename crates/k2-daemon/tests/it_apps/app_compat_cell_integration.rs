//! `k2 app compat|identity|user meta` over an agent's own cell socket
//! (0.46.19 field report). The CLI sends these verbs on the cell socket
//! like `k2 app install` and `k2 app storage`, so the socket's capability
//! allowlist (`session_token::is_agent_verb`) must let them reach the
//! handler, which applies its own checks: "Build and run Apps" to change
//! a setting (`apps_manage_off` and its hint without it), and only the
//! agent's own workspace's Apps (`app_not_found` for another's).
//!
//! On 0.46.19 every one of them got the gate's bare 403 `Invalid or
//! missing auth token`, while `k2 app storage enable` told the same agent
//! to turn compat on itself.
//!
//! Turning the layer on for real needs Postgres: the App's agent doing
//! that is in the real-Postgres drill (`apps::compat::real_pg_compat`).
//! Here `on` names a database the workspace doesn't have, so the answer
//! is the handler's own `not_found`.
//!
//! ISOLATION: a short temp `$HOME`, the test DB. No daemon, no Postgres.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::support::app_fixture::*;
use k2_core::session::SessionId;
use k2_daemon::session_token::{self, CredMode, HookPrincipal, Provider};
use k2_daemon::{cell_server, cell_uds};

/// A cell for `ws`: its socket, served, and its passport.
struct Cell {
    sock: PathBuf,
    token: String,
}

async fn cell(ws: &Ws) -> Cell {
    let sid = SessionId::new();
    let token = session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: format!("{}-agent", ws.handle) },
        CredMode::ApiKey,
        Provider::Anthropic,
    );
    let listener = cell_uds::bind_cell_socket(&sid).expect("bind cell socket");
    let sock = cell_uds::cell_socket_path(&sid);
    cell_server::serve_cell(sid, listener, None);
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    Cell { sock, token }
}

async fn uds(sock: &Path, method: &str, path_q: &str, token: &str, body: Option<&Value>) -> (u16, Value) {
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
    let v = serde_json::from_str(&body).unwrap_or_else(|e| panic!("{method} {path_q}: not JSON ({e}): {body}"));
    (status, v)
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_else(|| panic!("no error code: {v}"))
}

/// An App row owned by `ws` (the routes only read the row).
fn seed_app(ws: &Ws, app: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, 'running', 'test', 1, 1)",
        rusqlite::params![app, format!("svc-{app}"), ws.id],
    )
    .expect("seed app");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_apps_own_agent_reaches_compat_and_others_get_the_handlers_refusals() {
    let env = setup(&[]);
    let _ = k2_core::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..6];
    let mine = seed_ws(&env, &format!("cmine{tag}"));
    let other = seed_ws(&env, &format!("cother{tag}"));
    let off = seed_ws(&env, &format!("coff{tag}"));
    allow_build_only(&mine, true);
    allow_build_only(&other, true);
    allow_build_only(&off, false);
    let app = format!("crm{tag}");
    let off_app = format!("offapp{tag}");
    seed_app(&mine, &app);
    seed_app(&off, &off_app);
    let (m, o, f) = (cell(&mine).await, cell(&other).await, cell(&off).await);
    let status_q = |a: &str| format!("/cli/app/compat/status?app={a}");

    // ── the App's own agent, "Build and run Apps" on ──
    let (s, v) = uds(&m.sock, "GET", &status_q(&app), &m.token, None).await;
    assert_eq!((s, &v["ok"], &v["on"], &v["app"]), (200, &json!(true), &json!(false), &json!(app)), "status: {v}");
    let (s, v) = uds(&m.sock, "POST", "/cli/app/compat/on", &m.token, Some(&json!({ "app": app, "db": "nodb" }))).await;
    assert_eq!((s, code(&v)), (404, "not_found"), "on reaches the handler (no such database here): {v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("no database nodb"), "{v}");
    let (s, v) = uds(&m.sock, "POST", "/cli/app/compat/off", &m.token, Some(&json!({ "app": app }))).await;
    assert_eq!((s, code(&v)), (409, "compat_off"), "off: the handler's own answer (the layer is off): {v}");
    let (s, v) = uds(&m.sock, "GET", &format!("/cli/app/identity/issuers?app={app}"), &m.token, None).await;
    assert_eq!((s, &v["ok"]), (200, &json!(true)), "issuers: {v}");
    let (s, v) = uds(&m.sock, "POST", "/cli/app/user/meta", &m.token, Some(&json!({ "app": app, "user": "nobody" }))).await;
    assert_eq!((s, code(&v)), (404, "user_not_found"), "user meta: {v}");

    // ── an agent of another workspace, its switch on: not its App ──
    let (s, v) = uds(&o.sock, "GET", &status_q(&app), &o.token, None).await;
    assert_eq!((s, code(&v)), (404, "app_not_found"), "another workspace's App, read: {v}");
    let (s, v) = uds(&o.sock, "POST", "/cli/app/compat/on", &o.token, Some(&json!({ "app": app, "db": "nodb" }))).await;
    assert_eq!((s, code(&v)), (404, "app_not_found"), "another workspace's App, on: {v}");
    let (s, v) = uds(&o.sock, "POST", "/cli/app/identity/issuer/rm", &o.token, Some(&json!({ "app": app, "issuer": "https://x" }))).await;
    assert_eq!((s, code(&v)), (404, "app_not_found"), "another workspace's App, issuer rm: {v}");

    // ── its own App, "Build and run Apps" off: reads, never changes ──
    let (s, v) = uds(&f.sock, "GET", &status_q(&off_app), &f.token, None).await;
    assert_eq!((s, &v["on"]), (200, &json!(false)), "status is a read: {v}");
    for (path, body) in [
        ("/cli/app/compat/on", json!({ "app": off_app, "db": "nodb" })),
        ("/cli/app/compat/set", json!({ "app": off_app, "key": "anon", "value": "on" })),
        ("/cli/app/compat/sync-users", json!({ "app": off_app })),
        ("/cli/app/identity/unlink", json!({ "app": off_app, "user": "nobody" })),
    ] {
        let (s, v) = uds(&f.sock, "POST", path, &f.token, Some(&body)).await;
        assert_eq!((s, code(&v)), (403, "apps_manage_off"), "{path}: {v}");
        assert!(v["error"]["hint"].as_str().unwrap().contains("\"Build and run Apps\" is off for this agent"), "{path}: {v}");
    }

    // A GET on a POST verb stays 405 on the cell, before any handler.
    let (s, _) = uds(&m.sock, "GET", &format!("/cli/app/compat/on?app={app}&db=nodb"), &m.token, None).await;
    assert_eq!(s, 405, "on is POST-only");
    drop(env);
}
