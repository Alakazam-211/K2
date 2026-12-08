//! Unpair, block and unblock a paired server over the daemon's port
//! (0.47.2), and the card an agent asks with.
//!
//! On a real in-process daemon (federation left off: the routes answer
//! anyway), with "Permission cards (Beta)" on:
//! - the three routes are POST only (GET is 405 for every caller);
//! - a Member login is refused; an Admin login blocks and unblocks;
//! - an agent passport is refused `owner_only`; on block and unpair the
//!   refusal ends with `Ask with: k2 permission request
//!   federation.peer-block|federation.peer-unpair peer=<server>`; on
//!   unblock it can't be requested;
//! - the agent's card: the agent can't answer it, the owner's Allow blocks
//!   the server as the owner, with an Access Audit line naming who asked;
//! - `k2 connections list --json`'s row for an agent there says `blocked`.
//!
//! No vault, keychain, real `~/.k2` or running daemon is touched.

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::path::PathBuf;
use std::time::Duration;

use k2_core::brand::CLI_NAME;
use k2_core::connect_users::Role;
use k2_core::db::schema::WorkspaceSession;
use k2_core::federation::{FederationPeer, PeerStore, PeerTrust};
use k2_core::session::SessionId;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use serde_json::{json, Value};

const OWNER: &str = "owner-token-permission-federation-peer";
const BLOCK: &str = "/cli/federation/peers/block";
const UNBLOCK: &str = "/cli/federation/peers/unblock";
const UNPAIR: &str = "/cli/federation/peers/unpair";

fn ask_line(action: &str, peer: &str) -> String {
    format!("{CLI_NAME} permission request {action} peer={peer} --why \"<what you need it for>\"")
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
        let v = self.json();
        v.pointer("/error/code").and_then(Value::as_str).unwrap_or_else(|| panic!("no error.code: {} {}", self.status, self.body)).to_string()
    }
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
    let text = String::from_utf8_lossy(&out).to_string();
    let line = text.lines().next().unwrap_or_else(|| panic!("no status line: {text:?}"));
    let status = line.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("bad status: {line}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Resp { status, body }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

async fn call(port: u16, method: &'static str, path: &str, token: &str, body: Option<Value>) -> Resp {
    let sep = if path.contains('?') { '&' } else { '?' };
    let pq = format!("{path}{sep}token={}", enc(token));
    tokio::task::spawn_blocking(move || tcp_blocking(port, method, &pq, body.map(|b| b.to_string()))).await.unwrap()
}

async fn post(port: u16, path: &str, token: &str, body: Value) -> Resp {
    call(port, "POST", path, token, Some(body)).await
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
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn switch_confirm(ws_id: &str, toggle: &str) -> String {
    if k2_daemon::vault::get().is_err() {
        k2_daemon::vault::boot(&k2_core::paths::k2_home());
    }
    k2_daemon::vault::get().expect("vault open").confirm.mint("agent-access-on", Some(&format!("{ws_id}:{toggle}")), "owner", "local-auth")
}

struct Ws {
    id: String,
    handle: String,
    path: String,
}

fn workspace(home: &std::path::Path, handle: &str) -> Ws {
    let path = home.join("ws").join(handle);
    std::fs::create_dir_all(&path).unwrap();
    let path = path.to_string_lossy().to_string();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, path]).unwrap();
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").unwrap();
    Ws { id, handle: handle.to_string(), path }
}

fn login(user: &str, role: Role) -> String {
    k2_core::connect_users::add_user(user, "password-for-fpr-int-9").expect("add_user");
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

/// A trusted server under `sub`, its fingerprint.
fn pin_trusted(sub: &str) -> String {
    let k = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
    let mut store = PeerStore::load().expect("load");
    let fp = store.upsert(FederationPeer::pin("peer", sub, k.public_key_pem()).expect("pin"));
    store.set_trust(&fp, PeerTrust::Trusted);
    store.grant(&fp, "inbound");
    store.save().expect("save");
    fp
}

fn trust(fp: &str) -> Option<PeerTrust> {
    PeerStore::load().expect("load").get(fp).map(|p| p.trust)
}

fn audit(event: &str) -> Vec<Value> {
    k2_core::auth_audit::read_all().expect("audit").into_iter().filter(|e| e["event"] == event).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unpair_block_and_unblock_over_the_port_and_the_agents_card() {
    for (k, _) in std::env::vars() {
        if k.starts_with("K2_") || k.starts_with("K2SO_") {
            std::env::remove_var(k);
        }
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let home = k2_core::test_env::short_tmp(format!("k2fpr{:x}", nanos % 0xffff_ffff));
    std::fs::create_dir_all(&home).unwrap();
    let home = dunce::canonicalize(&home).unwrap();
    let _home = Home { prev: std::env::var_os("HOME"), home: home.clone() };
    std::env::set_var("HOME", &home);

    let d = test_harness::start(OWNER).await;
    let port = d.port;
    let admin = login("fpradmin", Role::Admin);
    let member = login("fprmember", Role::Member);
    let a = workspace(&home, "fpr-builder");
    let pa = passport(&a, "pane-fpr-a");
    let fp = pin_trusted("partner");
    let fp2 = pin_trusted("other");

    // POST only: a GET changes nothing, for every caller.
    for path in [BLOCK, UNBLOCK, UNPAIR] {
        for who in [OWNER, admin.as_str(), member.as_str(), pa.as_str()] {
            let r = call(port, "GET", &format!("{path}?peer=partner"), who, None).await;
            assert_eq!(r.status, 405, "GET {path}: {}", r.body);
        }
    }
    assert_eq!(trust(&fp), Some(PeerTrust::Trusted));

    // A Member is refused; an Admin blocks and unblocks.
    let r = post(port, BLOCK, &member, json!({ "peer": "partner" })).await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(trust(&fp), Some(PeerTrust::Trusted), "a refusal changes nothing");
    let r = post(port, BLOCK, &admin, json!({ "peer": "partner" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(trust(&fp), Some(PeerTrust::Blocked));
    assert_eq!(audit("federation-peer-block")[0]["user"], "user:fpradmin");

    // A saved connection to an agent there says blocked.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let id = uuid::Uuid::new_v4().to_string();
        k2_core::db::schema::WorkspaceRemoteConnection::create(&conn, &id, &a.id, "bob::partner.k2.dev", "partner.k2.dev", "bob", Some(&fp)).expect("remote row");
    }
    let r = call(port, "GET", &format!("/cli/connections?action=list&project={}", enc(&a.path)), OWNER, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let rows = r.json()["connections"].as_array().cloned().unwrap_or_default();
    let row = rows.iter().find(|c| c["remote"] == true).unwrap_or_else(|| panic!("no remote row: {}", r.body));
    assert_eq!(row["peerState"], "blocked", "{row}");

    let r = post(port, UNBLOCK, &admin, json!({ "peer": "partner" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(trust(&fp), Some(PeerTrust::Trusted), "unblock restores");

    // Cards on: the server's switch and the agent's own.
    let r = post(port, "/cli/settings/update", OWNER, json!({ "permissionCards": true })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let confirm = switch_confirm(&a.id, "permission_cards");
    let r = post(port, "/cli/agent-access/set", OWNER, json!({ "toggle": "permission_cards", "workspace": a.id, "value": true, "confirmToken": confirm })).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // The agent can't do it itself; block and unpair teach their cards.
    for (path, action) in [(BLOCK, "federation.peer-block"), (UNPAIR, "federation.peer-unpair")] {
        let r = post(port, path, &pa, json!({ "peer": "partner" })).await;
        assert_eq!((r.status, r.code()), (403, "owner_only".to_string()), "{path}: {}", r.body);
        let p = &r.json()["permission"];
        assert_eq!(p["action"], action, "{}", r.body);
        assert_eq!(p["params"], json!({ "peer": "partner" }), "{}", r.body);
        assert_eq!(p["approvers"], "owner or admin", "{}", r.body);
        assert_eq!(p["command"], ask_line(action, "partner"), "{}", r.body);
    }
    // Unblock gives trust back without a pairing: no card.
    let r = post(port, UNBLOCK, &pa, json!({ "peer": "partner" })).await;
    assert_eq!((r.status, r.code()), (403, "owner_only".to_string()), "{}", r.body);
    assert_eq!(r.json()["permission"]["requestable"], false, "{}", r.body);
    assert_eq!(trust(&fp), Some(PeerTrust::Trusted), "the agent's refusals change nothing");

    // The card: asked, the agent can't answer it, the owner's Allow blocks.
    let r = post(port, "/cli/permission/request", &pa, json!({ "action": "federation.peer-block", "params": { "peer": "partner" }, "why": "it keeps sending junk" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let card = r.json()["card"].as_str().unwrap_or_else(|| panic!("no card: {}", r.body)).to_string();
    let r = post(port, "/cli/thread/answer", &pa, json!({ "addr": a.handle, "id": card, "answer": "Allow" })).await;
    assert_eq!(r.status, 403, "the agent answers its own card: {}", r.body);
    assert_eq!(trust(&fp), Some(PeerTrust::Trusted));
    let r = post(port, "/cli/thread/answer", OWNER, json!({ "addr": a.handle, "id": card, "answer": "Allow" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["action"]["result"]["outcome"], "approved", "{}", r.body);
    assert_eq!(trust(&fp), Some(PeerTrust::Blocked), "allow blocked it");
    let lines = audit("federation-peer-block");
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[1]["user"], "owner-token", "{lines:?}");
    assert!(lines[1]["outcome"].as_str().unwrap().ends_with(&format!("askedBy=agent:{} via=permission-card", a.handle)), "{lines:?}");

    // The owner unpairs the other server.
    let r = post(port, UNPAIR, OWNER, json!({ "peer": "other" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(trust(&fp2), None, "unpaired");

    drop(d);
}
