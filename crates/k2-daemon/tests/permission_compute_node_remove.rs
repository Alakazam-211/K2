//! Removing a compute node as a permission card (0.46.20, Rosson: an agent
//! asks the owner on a card instead of "It can't be requested.").
//!
//! On a real in-process daemon, with "Permission cards (Beta)" on, an agent
//! passport on the TCP port:
//! - `k2 compute node remove <node>` is refused `owner_only` (with "Let
//!   this agent manage compute nodes" on too) and ends with `Ask with: k2
//!   permission request compute.node.remove node=<node>`, for the owner;
//!   nothing changes. An agent whose own "Can ask for permission cards" is
//!   off gets no Ask line (the admin tier's per-agent switch);
//! - the printed request makes a card; a Member, an Admin and the agent
//!   can't answer it; the owner's Deny changes nothing; the owner's Allow
//!   removes the node as the owner (its jobs cancelled), with a compute
//!   event and an Access Audit line naming who asked; asked again, there is
//!   no such node.
//!
//! Its own binary: it flips the process-wide compute switch (`K2_COMPUTE`).
//! No vault, keychain, real `~/.k2` or running daemon is touched.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::path::PathBuf;
use std::time::Duration;

use k2_core::connect_users::Role;
use k2_core::db::schema::WorkspaceSession;
use k2_core::session::SessionId;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use serde_json::{json, Value};
use k2_core::brand::CLI_NAME;

const OWNER: &str = "owner-token-permission-compute-node-remove";
const ROUTE: &str = "/cli/compute/nodes/remove";

fn ask_line(node: &str) -> String {
    format!("{CLI_NAME} permission request compute.node.remove node={node} --why \"<what you need it for>\"")
}

struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {} {}", self.status, self.body))
    }
    fn code(&self) -> String {
        self.json()["error"]["code"].as_str().unwrap_or_else(|| panic!("no error.code: {} {}", self.status, self.body)).to_string()
    }
}

fn parse(text: &str) -> Resp {
    let line = text.lines().next().unwrap_or_else(|| panic!("no status line: {text:?}"));
    let status = line.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("bad status: {line}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Resp { status, body }
}

fn tcp_blocking(port: u16, method: &str, pq: &str, body: Option<String>) -> Resp {
    let mut s = StdTcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let raw = match body {
        Some(b) => format!(
            "{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
    };
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("{method} {pq}: {e}"),
        }
    }
    parse(&String::from_utf8_lossy(&out))
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

async fn post(port: u16, path: &str, token: &str, body: Value) -> Resp {
    let pq = format!("{path}?token={}", enc(token));
    let body = body.to_string();
    tokio::task::spawn_blocking(move || tcp_blocking(port, "POST", &pq, Some(body))).await.unwrap()
}

struct Home {
    home: PathBuf,
    prev: Option<std::ffi::OsString>,
}
impl Drop for Home {
    fn drop(&mut self) {
        k2_core::permission::gate::set_server_switch(false);
        match self.prev.take() {
            Some(p) => std::env::set_var("HOME", p),
            None => std::env::remove_var("HOME"),
        }
        std::env::remove_var("K2_COMPUTE");
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// Turning an agent's switch on takes the person's confirm: the vault's
/// `agent-access-on`, bound to `<workspace id>:<toggle>`, as the owner.
fn switch_confirm(ws_id: &str, toggle: &str) -> String {
    if k2_daemon::vault::get().is_err() {
        k2_daemon::vault::boot(&k2_core::paths::k2_home());
    }
    k2_daemon::vault::get().expect("vault open").confirm.mint("agent-access-on", Some(&format!("{ws_id}:{toggle}")), "owner", "local-auth")
}

struct Ws {
    id: String,
    handle: String,
}

fn workspace(home: &std::path::Path, handle: &str) -> Ws {
    let path = home.join("ws").join(handle);
    std::fs::create_dir_all(&path).unwrap();
    let path = path.to_string_lossy().to_string();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, path]).unwrap();
    // A pinned chat: the card goes on its Thread.
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").unwrap();
    Ws { id, handle: handle.to_string() }
}

fn login(user: &str, role: Role) -> String {
    k2_core::connect_users::add_user(user, "password-for-pcr-int-9").expect("add_user");
    if role != Role::Member {
        k2_core::connect_users::set_role(user, role).expect("set_role");
    }
    k2_core::connect_users::create_session(user)
}

fn passport(ws: &Ws, pane: &str) -> String {
    k2_daemon::session_token::mint_session_token(
        &SessionId::new(),
        pane,
        HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: ws.handle.clone() },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

/// An active node named `name`. Returns its id.
fn node(name: &str) -> String {
    let id = format!("node-pcr-{name}");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let labels = BTreeMap::from([("os".to_string(), "linux".to_string()), ("arch".to_string(), "x86_64".to_string())]);
    k2_core::compute::store::insert_pending_node(&conn, &id, name, &k2_core::compute::proto::crypto::sha256_hex(id.as_bytes()), "pem", &labels, "owner", "123456", 5)
        .expect("enroll");
    k2_core::compute::store::confirm_node(&conn, &id, "owner", 6).expect("confirm");
    id
}


fn node_state(node_id: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::compute::store::node_by_id(&conn, node_id).expect("the node row").state
}

/// The node's `remove_card` compute events: `(actor, detail)`.
fn events(node_id: &str) -> Vec<(String, Value)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut st = conn.prepare("SELECT actor, detail_json FROM compute_events WHERE kind = 'remove_card' AND node_id = ?1 ORDER BY id").expect("prepare");
    let rows: Vec<(String, String)> =
        st.query_map([node_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).expect("query").map(|x| x.expect("row")).collect();
    rows.into_iter().map(|(a, d)| (a, serde_json::from_str(&d).expect("detail json"))).collect()
}

/// The card's Access Audit lines.
fn audit() -> Vec<Value> {
    k2_core::auth_audit::read_all().expect("audit").into_iter().filter(|e| e["event"] == "compute-node-remove").collect()
}

/// A permission request's stored state (`pr_…`).
fn state_of(id: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT state FROM permission_requests WHERE id = ?1", [id], |r| r.get(0))
        .unwrap_or_else(|e| panic!("request {id}: {e}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_asks_the_owner_on_a_card_to_remove_a_compute_node() {
    for (k, _) in std::env::vars() {
        if k.starts_with("K2_") || k.starts_with("K2SO_") {
            std::env::remove_var(k);
        }
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let home = k2_core::test_env::short_tmp(format!("k2pcr{:x}", nanos % 0xffff_ffff));
    std::fs::create_dir_all(&home).unwrap();
    let home = dunce::canonicalize(&home).unwrap();
    let _home = Home { prev: std::env::var_os("HOME"), home: home.clone() };
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_COMPUTE", "1");

    let d = test_harness::start(OWNER).await;
    let port = d.port;
    let admin = login("pcradmin", Role::Admin);
    let member = login("pcrmember", Role::Member);
    let a = workspace(&home, "pcr-builder");
    let b = workspace(&home, "pcr-quiet");
    let n1 = node("pcr-n1");
    let pa = passport(&a, "pane-pcr-a");
    let pb = passport(&b, "pane-pcr-b");

    // Cards on: the server's switch and A's own. "Let this agent manage
    // compute nodes" on as well: the route refuses a manager too. B's own
    // card switch stays off.
    let r = post(port, "/cli/settings/update", OWNER, json!({ "permissionCards": true })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    for toggle in ["permission_cards", "compute_manage"] {
        let confirm = switch_confirm(&a.id, toggle);
        let r = post(port, "/cli/agent-access/set", OWNER, json!({ "toggle": toggle, "workspace": a.id, "value": true, "confirmToken": confirm })).await;
        assert_eq!(r.status, 200, "{toggle}: {}", r.body);
    }

    // ── the refusals: the agent can't remove it itself ──────────────────
    let r = post(port, ROUTE, &pa, json!({ "node": "pcr-n1" })).await;
    assert_eq!((r.status, r.code()), (403, "owner_only".to_string()), "{}", r.body);
    assert_eq!(
        r.json()["permission"],
        json!({
            "action": "compute.node.remove",
            "params": { "node": "pcr-n1" },
            "approvers": "owner",
            "command": ask_line("pcr-n1"),
            "tail": ask_line("pcr-n1").strip_prefix(&format!("{CLI_NAME} ")).expect("the Ask line starts with the command").to_string(),
        }),
        "{}",
        r.body
    );
    // B's "Can ask for permission cards" is off: the same refusal, no Ask.
    let r = post(port, ROUTE, &pb, json!({ "node": "pcr-n1" })).await;
    assert_eq!((r.status, r.code()), (403, "owner_only".to_string()), "{}", r.body);
    assert!(r.json().get("permission").is_none(), "no card while the agent's own switch is off: {}", r.body);
    let body = json!({ "action": "compute.node.remove", "params": { "node": "pcr-n1" }, "why": "the node is retired" });
    let r = post(port, "/cli/permission/request", &pb, body).await;
    assert!(r.status >= 400, "B can't ask while its switch is off: {}", r.body);
    assert_eq!(node_state(&n1), "active", "a refusal changes nothing");

    // ── the request ─────────────────────────────────────────────────────
    let request = || {
        let body = json!({ "action": "compute.node.remove", "params": { "node": "pcr-n1" }, "why": "the old rig is going to the recycler" });
        let pa = pa.clone();
        async move { post(port, "/cli/permission/request", &pa, body).await }
    };
    let answer = |who: String, card: String, decision: &'static str| {
        let body = json!({ "addr": a.handle, "id": card, "answer": decision, "reason": "not now" });
        async move { post(port, "/cli/thread/answer", &who, body).await }
    };
    let r = request().await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["status"], "pending", "{v}");
    let card = v["card"].as_str().unwrap_or_else(|| panic!("no card: {v}")).to_string();
    let denied_id = v["id"].as_str().unwrap_or_else(|| panic!("no id: {v}")).to_string();
    // A Member, an Admin (the route is the owner's alone) and the agent
    // itself can't answer it.
    let r = answer(member.clone(), card.clone(), "Allow").await;
    assert_eq!((r.status, r.code()), (403, "action_card_person_only".to_string()), "{}", r.body);
    let r = answer(admin.clone(), card.clone(), "Allow").await;
    assert_eq!((r.status, r.code()), (403, "action_card_person_only".to_string()), "{}", r.body);
    let r = answer(pa.clone(), card.clone(), "Allow").await;
    assert_eq!(r.status, 403, "the agent answers its own card: {}", r.body);
    assert_eq!(node_state(&n1), "active", "a refused answer applies nothing");

    // Deny: nothing changes.
    let r = answer(OWNER.to_string(), card, "Deny").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(state_of(&denied_id), "denied", "{}", r.body);
    assert_eq!(node_state(&n1), "active", "deny changes nothing");
    assert!(events(&n1).is_empty() && audit().is_empty(), "deny records no removal");

    // Allow (the owner), asked by B once its switch is on (a denial blocks
    // the same values for a day for the agent it was denied to).
    let confirm = switch_confirm(&b.id, "permission_cards");
    let r = post(port, "/cli/agent-access/set", OWNER, json!({ "toggle": "permission_cards", "workspace": b.id, "value": true, "confirmToken": confirm })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let body = json!({ "action": "compute.node.remove", "params": { "node": "pcr-n1" }, "why": "the old rig is going to the recycler" });
    let r = post(port, "/cli/permission/request", &pb, body).await;
    assert_eq!((r.status, r.json()["status"].as_str()), (200, Some("pending")), "{}", r.body);
    let card = r.json()["card"].as_str().unwrap_or_else(|| panic!("no card: {}", r.body)).to_string();
    let allowed_id = r.json()["id"].as_str().unwrap_or_else(|| panic!("no id: {}", r.body)).to_string();
    let r = post(port, "/cli/thread/answer", OWNER, json!({ "addr": b.handle, "id": card, "answer": "Allow" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["action"]["result"]["outcome"], "approved", "{}", r.body);
    assert_eq!(state_of(&allowed_id), "approved", "{}", r.body);
    assert_eq!(node_state(&n1), "revoked", "allow removed it");
    let asked_by = format!("agent:{}", b.handle);
    assert_eq!(events(&n1), vec![("owner".to_string(), json!({ "name": "pcr-n1", "jobsCancelled": 0, "askedBy": asked_by, "via": "permission-card" }))]);
    let lines = audit();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["outcome"], format!("node=pcr-n1 jobsCancelled=0 askedBy={asked_by} via=permission-card"), "{lines:?}");
    // Asked again: there is no such node now.
    let body = json!({ "action": "compute.node.remove", "params": { "node": "pcr-n1" }, "why": "again" });
    let r = post(port, "/cli/permission/request", &pb, body).await;
    assert_eq!((r.status, r.code()), (400, "bad_params".to_string()), "{}", r.body);
    // The owner's own route is as before.
    let r = post(port, ROUTE, OWNER, json!({ "node": "pcr-n1" })).await;
    assert_eq!((r.status, r.code()), (404, "node_not_found".to_string()), "{}", r.body);

    drop(d);
}
