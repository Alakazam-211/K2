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
//! `compat set` on a layer that is on: the settings that let more callers
//! reach the App's data on its public host (`compat::routes::
//! PERSON_ONLY_SETTINGS`) are an Owner's or Admin's to turn on; the App's
//! own agent, at switch 1 or 2, and a K2 shell tab get `owner_only`, and
//! turning them back stays open to the agent. `identity issuer add` is
//! held the same way; `issuer rm` stays the agent's. The layer's row is written
//! straight in the table (no Postgres), so a person's `set` answers with
//! the warning that the standard roles couldn't be counted.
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

/// The layer's row for `app`, as `compat on` leaves it (all off), written
/// straight in the table: turning it on for real needs Postgres.
fn seed_compat(app: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO app_compat (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, \
         created_by, created_at, updated_at) VALUES (?1, 'db-1', ?2, ?3, 'ref-pw', 'ref-key', 'test', 1, 1)",
        rusqlite::params![app, format!("{app}_main"), format!("{app}_main_authenticator")],
    )
    .expect("seed compat row");
}

fn stored(app: &str) -> k2_daemon::apps::compat::door_config::DoorConfig {
    k2_daemon::apps::compat::door_config::for_app(app).unwrap_or_else(|| panic!("no compat row for {app}"))
}

/// A `compat set` straight through the App routes as `who` (a login or a
/// shell tab: callers an agent's cell socket doesn't carry).
fn set_as(who: k2_daemon::apps::routes::Who, app: &str, key: &str, value: &str) -> (u16, Value) {
    let body = json!({ "app": app, "key": key, "value": value }).to_string();
    let r = k2_daemon::apps::routes::handle("/cli/app/compat/set", who, body.as_bytes(), &std::collections::HashMap::new());
    let status: u16 = r.status.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("status: {}", r.status));
    (status, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body)))
}

/// Each person-only setting: the value that widens it and the one that
/// turns it back.
const WIDEN_AND_BACK: &[(&str, &str, &str)] = &[
    ("service-key-public", "on", "off"),
    ("anon", "on", "off"),
    ("unknown-email", "authenticated", "refuse"),
    ("origins", "https://elsewhere.example", "none"),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_person_turns_on_a_setting_that_widens_the_public_host() {
    let env = setup(&[]);
    let _ = k2_core::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..6];
    let s1 = seed_ws(&env, &format!("csone{tag}"));
    let s2 = seed_ws(&env, &format!("cstwo{tag}"));
    allow_build_only(&s1, true);
    allow_build_only(&s2, true);
    k2_core::workspace::settings::set_agents_can_manage_apps_full(&s2.id, true).expect("switch 2");
    assert_eq!(k2_core::workspace::settings::agents_app_switches(&s1.id), (true, false), "switch 1 only");
    assert_eq!(k2_core::workspace::settings::agents_app_switches(&s2.id), (true, true), "switch 2 on");
    let (app1, app2) = (format!("pubone{tag}"), format!("pubtwo{tag}"));
    seed_app(&s1, &app1);
    seed_app(&s2, &app2);
    seed_compat(&app1);
    seed_compat(&app2);
    let (c1, c2) = (cell(&s1).await, cell(&s2).await);
    let set = |app: &str, key: &str, value: &str| json!({ "app": app, "key": key, "value": value });

    // ── the App's own agent, at switch 1 and at switch 2 ──
    for (label, c, app) in [("switch 1", &c1, &app1), ("switch 2", &c2, &app2)] {
        let (s, v) = uds(&c.sock, "POST", "/cli/app/compat/set", &c.token, Some(&set(app, "service-key-public", "on"))).await;
        assert_eq!((s, code(&v)), (403, "owner_only"), "{label}: service-key-public on: {v}");
        let hint = v["error"]["hint"].as_str().unwrap();
        assert!(hint.contains("only an Owner or Admin turns this on"), "{label}: {v}");
        assert!(hint.contains("service-key-public off"), "{label}: says turning it off stays open: {v}");
        assert!(!stored(app).service_key_public, "{label}: nothing written");
        let (s, v) = uds(&c.sock, "POST", "/cli/app/compat/set", &c.token, Some(&set(app, "service-key-public", "off"))).await;
        assert_eq!((s, &v["ok"]), (200, &json!(true)), "{label}: service-key-public off narrows: {v}");
        assert_eq!(v["compat"]["serviceKeyPublic"], json!(false), "{label}: {v}");

        // The other settings that widen who reaches the App's data on its
        // public host are held the same way; turning each back passes.
        for (key, widen, back) in WIDEN_AND_BACK {
            let (s, v) = uds(&c.sock, "POST", "/cli/app/compat/set", &c.token, Some(&set(app, key, widen))).await;
            assert_eq!((s, code(&v)), (403, "owner_only"), "{label}: {key} {widen}: {v}");
            let (s, v) = uds(&c.sock, "POST", "/cli/app/compat/set", &c.token, Some(&set(app, key, back))).await;
            assert_eq!((s, &v["ok"]), (200, &json!(true)), "{label}: {key} {back}: {v}");
        }
        let after = stored(app);
        assert_eq!(
            (after.service_key_public, after.anon, after.unknown_email, after.origins.len()),
            (false, false, k2_daemon::apps::compat::door_config::UnknownEmail::Refuse, 0),
            "{label}: nothing widened"
        );
        // A setting that adds no caller stays the agent's.
        let (s, v) = uds(&c.sock, "POST", "/cli/app/compat/set", &c.token, Some(&set(app, "max-rows", "500"))).await;
        assert_eq!((s, &v["compat"]["limits"]["maxRows"]), (200, &json!(500)), "{label}: max-rows: {v}");
    }

    // ── a K2 shell tab in the App's workspace is agent-level: the same ──
    let shell = k2_daemon::apps::routes::Who::Shell { project_id: s2.id.clone(), session_id: format!("shell-{tag}") };
    let (s, v) = set_as(shell.clone(), &app2, "service-key-public", "on");
    assert_eq!((s, code(&v)), (403, "owner_only"), "shell tab: {v}");
    assert!(!stored(&app2).service_key_public, "shell tab: nothing written");
    let (s, v) = set_as(shell, &app2, "service-key-public", "off");
    assert_eq!((s, &v["ok"]), (200, &json!(true)), "shell tab, off: {v}");

    // ── an Owner login and an Admin login turn it on ──
    for role in [k2_core::connect_users::Role::Owner, k2_core::connect_users::Role::Admin] {
        let login = k2_daemon::apps::routes::Who::Login { username: format!("{role:?}{tag}").to_lowercase(), role };
        let (s, v) = set_as(login.clone(), &app1, "service-key-public", "on");
        assert_eq!((s, &v["ok"]), (200, &json!(true)), "{role:?} login: {v}");
        assert!(stored(&app1).service_key_public, "{role:?} login: on");
        assert!(
            v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("the server key is accepted on the public host")),
            "{role:?} login: the warning: {v}"
        );
        let (s, v) = set_as(login, &app1, "service-key-public", "off");
        assert_eq!((s, &v["ok"]), (200, &json!(true)), "{role:?} login, off: {v}");
        assert!(!stored(&app1).service_key_public, "{role:?} login: off again");
    }
    drop(env);
}

/// A POST straight through the App routes as `who` (a login or a shell
/// tab).
fn post_as(who: k2_daemon::apps::routes::Who, path: &str, body: &Value) -> (u16, Value) {
    let r = k2_daemon::apps::routes::handle(path, who, body.to_string().as_bytes(), &std::collections::HashMap::new());
    let status: u16 = r.status.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("status: {}", r.status));
    (status, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{path}: not JSON ({e}): {}", r.body)))
}

/// `identity issuer add` is a person's: whoever controls an issuer the App
/// trusts can sign a token with any App user's email. The App's own agent
/// (switch 1 or 2) and a K2 shell tab get `owner_only` with nothing
/// written; an Owner login and an Admin login add one; the agent removes
/// it (that narrows).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_person_adds_an_identity_issuer_and_the_agent_removes_one() {
    let env = setup(&[]);
    let _ = k2_core::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..6];
    let s1 = seed_ws(&env, &format!("isone{tag}"));
    let s2 = seed_ws(&env, &format!("istwo{tag}"));
    allow_build_only(&s1, true);
    allow_build_only(&s2, true);
    k2_core::workspace::settings::set_agents_can_manage_apps_full(&s2.id, true).expect("switch 2");
    assert_eq!(k2_core::workspace::settings::agents_app_switches(&s1.id), (true, false), "switch 1 only");
    assert_eq!(k2_core::workspace::settings::agents_app_switches(&s2.id), (true, true), "switch 2 on");
    let (app1, app2) = (format!("issone{tag}"), format!("isstwo{tag}"));
    seed_app(&s1, &app1);
    seed_app(&s2, &app2);
    seed_compat(&app1);
    seed_compat(&app2);
    let (c1, c2) = (cell(&s1).await, cell(&s2).await);
    let add = |app: &str, key: &str, iss: &str| {
        json!({ "app": app, "key": key, "issuer": iss, "audience": "aud-1", "jwks": "https://issuer.example/.well-known/jwks.json" })
    };
    let issuers_of = |c: &Cell, app: &str| {
        let (sock, token, q) = (c.sock.clone(), c.token.clone(), format!("/cli/app/identity/issuers?app={app}"));
        async move {
            let (s, v) = uds(&sock, "GET", &q, &token, None).await;
            assert_eq!((s, &v["ok"]), (200, &json!(true)), "issuers: {v}");
            v["issuers"].as_array().expect("issuers").iter().map(|i| i["issuer"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        }
    };

    // ── the App's own agent, at switch 1 and at switch 2: refused ──
    for (label, c, app) in [("switch 1", &c1, &app1), ("switch 2", &c2, &app2)] {
        let (s, v) = uds(&c.sock, "POST", "/cli/app/identity/issuer/add", &c.token, Some(&add(app, "mine", "https://mine.example"))).await;
        assert_eq!((s, code(&v)), (403, "owner_only"), "{label}: issuer add: {v}");
        let hint = v["error"]["hint"].as_str().unwrap();
        assert!(hint.contains("only an Owner or Admin trusts a new issuer"), "{label}: {v}");
        assert!(hint.contains("issuer rm"), "{label}: says removing stays open: {v}");
        assert!(issuers_of(c, app).await.is_empty(), "{label}: nothing written");
    }

    // ── a K2 shell tab in the App's workspace: the same ──
    let shell = k2_daemon::apps::routes::Who::Shell { project_id: s2.id.clone(), session_id: format!("shell-{tag}") };
    let (s, v) = post_as(shell, "/cli/app/identity/issuer/add", &add(&app2, "shell", "https://shell.example"));
    assert_eq!((s, code(&v)), (403, "owner_only"), "shell tab: {v}");
    assert!(issuers_of(&c2, &app2).await.is_empty(), "shell tab: nothing written");

    // ── an Owner login and an Admin login add one; the agent removes it ──
    use k2_core::connect_users::Role;
    for (role, c, app, iss) in [(Role::Owner, &c1, &app1, "https://owner.example"), (Role::Admin, &c2, &app2, "https://admin.example")] {
        let login = k2_daemon::apps::routes::Who::Login { username: format!("{role:?}{tag}").to_lowercase(), role };
        let (s, v) = post_as(login, "/cli/app/identity/issuer/add", &add(app, "trusted", iss));
        assert_eq!((s, &v["ok"]), (200, &json!(true)), "{role:?} login: {v}");
        assert_eq!(issuers_of(c, app).await, vec![iss.to_string()], "{role:?} login: added");
        let (s, v) = uds(&c.sock, "POST", "/cli/app/identity/issuer/rm", &c.token, Some(&json!({ "app": app, "issuer": iss }))).await;
        assert_eq!((s, &v["removed"]), (200, &json!(iss)), "the agent removes it ({role:?}'s): {v}");
        assert!(issuers_of(c, app).await.is_empty(), "{role:?}: removed");
    }
    drop(env);
}
