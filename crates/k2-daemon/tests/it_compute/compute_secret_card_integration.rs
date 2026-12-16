//! `vault.grant-compute` end to end (0.46.20): the real dispatcher
//! in-process (temp `$HOME`, loopback, the vault on a file key there) and a
//! fake node session (`compute_ws::test_attach`).
//!
//! An agent's `k2 compute run --secret NAME` on a node no grant covers is
//! refused `secret_not_granted`; with permission cards off the refusal has
//! no `permission` object (as before), with them on it ends with `Ask with:
//! k2 permission request vault.grant-compute node=<node> secret=NAME`. The
//! printed request makes a card, the owner allows it with the vault confirm,
//! and the same run then goes through. Fake secret only; every check fails
//! loudly.

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::compute::proto::frames::{Availability, Caps, Control, Free, Offer};
use k2_core::compute::proto::secret as psecret;
use k2_core::compute::store;
use k2_core::db::schema::WorkspaceSession;
use k2_core::session::SessionId;
use k2_daemon::compute_ws;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use k2_vault::{Actor, Delivery, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
use rusqlite::params;
use serde_json::{json, Value};
use k2_core::brand::CLI_NAME;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());
const OWNER: &str = "owner-token-compute-secret-card-v1";
/// The fake secret value: never in an HTTP answer.
const VALUE: &str = "k2test-card-secret-Rw8Lq3Zt6Yp1";
const NAME: &str = "STAGING_DEPLOY_KEY";

struct Env {
    home: PathBuf,
    prev_home: Option<std::ffi::OsString>,
    _guard: k2_core::test_env::SerialGuard,
}

impl Drop for Env {
    fn drop(&mut self) {
        k2_core::permission::gate::set_server_switch(false);
        match self.prev_home.take() {
            Some(p) => std::env::set_var("HOME", p),
            None => std::env::remove_var("HOME"),
        }
        std::env::remove_var("K2_COMPUTE");
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn setup() -> Env {
    let guard = k2_core::test_env::serial(&TEST_LOCK);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let home = k2_core::test_env::short_tmp(format!("k2cscard-{:x}", nanos % 0xffff_ffff));
    std::fs::create_dir_all(&home).unwrap();
    let home = dunce::canonicalize(&home).unwrap();
    let env = Env { prev_home: std::env::var_os("HOME"), home: home.clone(), _guard: guard };
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_COMPUTE", "1");
    env
}

struct Resp {
    status: u16,
    body: String,
}

fn req_blocking(port: u16, method: &str, pq: &str, body: Option<String>) -> Resp {
    let mut s = StdTcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let raw = match body {
        Some(b) => format!(
            "{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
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
    let status = text.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|x| x.parse().ok()).unwrap_or_else(|| panic!("no status: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    assert!(!body.contains(VALUE) && !body.contains(&VALUE[..10]), "an HTTP answer carries the secret value: {body}");
    Resp { status, body }
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

async fn post(port: u16, path: &str, token: &str, body: Value) -> Resp {
    let pq = format!("{path}?token={}", enc(token));
    tokio::task::spawn_blocking(move || req_blocking(port, "POST", &pq, Some(body.to_string()))).await.unwrap()
}

fn j(r: &Resp) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("JSON ({e}): {:?}", r.body))
}

fn code(r: &Resp) -> String {
    j(r)["error"]["code"].as_str().unwrap_or_else(|| panic!("no error.code: {}", r.body)).to_string()
}

struct Ws {
    id: String,
    handle: String,
}

/// A workspace whose agent may use compute, with a pinned chat (its cards
/// go on that Thread).
fn seed_ws(env: &Env, handle: &str) -> Ws {
    let path = env.home.join(format!("ws-{handle}"));
    std::fs::create_dir_all(&path).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", params![id, handle, path.to_string_lossy()]).unwrap();
    conn.execute("UPDATE projects SET agents_can_use_compute = 1 WHERE id = ?1", params![id]).unwrap();
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").unwrap();
    Ws { id, handle: handle.to_string() }
}

fn passport(ws: &Ws) -> String {
    let sid = SessionId::new();
    k2_daemon::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: ws.handle.clone() },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

fn active_node(id: &str, name: &str, ws: &Ws) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let labels = std::collections::BTreeMap::from([("os".to_string(), "linux".to_string())]);
    store::insert_pending_node(&conn, id, name, &format!("{id:0>64}"), "pem", &labels, "owner", "123456", 1).expect("node");
    store::confirm_node(&conn, id, "owner", 2).expect("confirm");
    store::set_grant(&conn, id, &ws.id, &store::GrantLimits::default(), "owner", 3).expect("grant");
}

fn offer(features: &[&str]) -> Offer {
    Offer {
        share: None,
        revision: 1,
        control: Control::Active,
        control_by: None,
        control_at: None,
        availability: Availability { ok: true, reasons: vec![] },
        caps: Caps { cpu_millis: 8000, mem_bytes: 32 << 30, disk_budget_bytes: 100 << 30, hard: true, gpus: 0 },
        free: Free { cpu_millis: 8000, mem_bytes: 16 << 30, disk_free_bytes: 500 << 30, gpus: 0 },
        slots: vec![],
        running: 0,
        parallel_max: 4,
        refusal: None,
        labels: [("os".to_string(), "linux".to_string())].into(),
        tools: Default::default(),
        protocol: 4,
        boot_id: "b".into(),
        ledger_id: "l".into(),
        node_version: "0.46.4".into(),
        features: features.iter().map(|f| f.to_string()).collect(),
        host: None,
        pkg: None,
        sim: None,
    }
}

async fn run(port: u16, token: &str, node: &str) -> Resp {
    let body = json!({
        "node": node,
        "argv": ["true"],
        "noSource": true,
        "clientJobId": uuid::Uuid::new_v4().simple().to_string(),
        "secrets": [{"name": NAME}],
    });
    post(port, "/cli/compute/run", token, body).await
}

fn ask_line(node: &str) -> String {
    format!("{CLI_NAME} permission request vault.grant-compute node={node} secret={NAME} --why \"<what you need it for>\"")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_asks_on_a_card_for_a_compute_secret_and_the_owner_allows_it() {
    let env = setup();
    let d = test_harness::start(OWNER).await;
    k2_daemon::vault::boot(&k2_core::paths::k2_home());
    let ws = seed_ws(&env, "gcard");
    active_node("ccard-gc-1", "ccard-rig4", &ws);
    let vault = k2_daemon::vault::get().expect("vault open");
    let secret_id = {
        let mut r = PutRequest::new(Namespace::User, Scope::workspace(&ws.id), NAME, Kind::Generic);
        r.default_delivery = Some(Delivery::Env);
        r.delivery_ceiling = Some(Delivery::Env);
        r.description = "Deploy key for the staging bucket".into();
        vault.put(r, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::Owner).expect("put").meta.id
    };
    let mut node = compute_ws::test_attach("ccard-gc-1", offer(&["artifacts", "stall", psecret::FEATURE_SECRET_ENV]));
    let agent = passport(&ws);

    // Cards off: refused as before, with no permission object.
    let r = run(d.port, &agent, "ccard-rig4").await;
    assert_eq!((r.status, code(&r).as_str()), (403, psecret::codes::NOT_GRANTED), "{}", r.body);
    assert!(j(&r).get("permission").is_none(), "cards off: no closing line: {}", r.body);
    let hint = j(&r)["error"]["hint"].as_str().unwrap().to_string();
    assert!(hint.contains(&format!("Only a person can grant it; ask your owner to run: {CLI_NAME} vault grant {NAME} --scope ws:gcard --to compute:gcard/ccard-rig4 --as env")), "{hint}");

    // Cards on: the server's switch and the agent's own.
    let r = post(d.port, "/cli/settings/update", OWNER, json!({ "permissionCards": true })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let confirm = vault.confirm.mint("agent-access-on", Some(&format!("{}:permission_cards", ws.id)), "owner", "local-auth");
    let r = post(d.port, "/cli/agent-access/set", OWNER, json!({ "toggle": "permission_cards", "workspace": ws.id, "value": true, "confirmToken": confirm })).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // The refusal now ends with the card's line.
    let r = run(d.port, &agent, "ccard-rig4").await;
    assert_eq!((r.status, code(&r).as_str()), (403, psecret::codes::NOT_GRANTED), "{}", r.body);
    let v = j(&r);
    assert_eq!(v["permission"]["command"], ask_line("ccard-rig4"), "{v}");
    assert_eq!(v["permission"]["approvers"], "owner", "{v}");
    assert_eq!(v["permission"]["params"], json!({ "node": "ccard-rig4", "secret": NAME }), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("ask your owner on a card"), "{v}");
    assert!(node.frames().is_empty(), "nothing was sent to the node");

    // The printed request makes a card.
    let r = post(d.port, "/cli/permission/request", &agent, json!({ "action": "vault.grant-compute", "params": { "node": "ccard-rig4", "secret": NAME }, "why": "the staging deploy job needs it" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = j(&r);
    assert_eq!(v["status"], "pending", "{v}");
    let (id, card) = (v["id"].as_str().expect("id").to_string(), v["card"].as_str().expect("card").to_string());

    // The owner's Allow without the confirm changes nothing; with it, the grant.
    let r = post(d.port, "/cli/thread/answer", OWNER, json!({ "addr": ws.handle, "id": card, "answer": "Allow" })).await;
    assert_eq!((r.status, code(&r).as_str()), (403, "vault_confirm_required"), "{}", r.body);
    let r = run(d.port, &agent, "ccard-rig4").await;
    assert_eq!(r.status, 403, "still not granted: {}", r.body);
    let tok = vault.confirm.mint("vault-share-service", Some(&id), "owner", "local-auth");
    let r = post(d.port, "/cli/thread/answer", OWNER, json!({ "addr": ws.handle, "id": card, "answer": "Allow", "confirmToken": tok })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(j(&r)["action"]["result"]["outcome"], "approved", "{}", r.body);
    let grants = vault.grants_to(&k2_vault::Consumer::compute(&ws.id, "ccard-gc-1")).expect("grants");
    assert_eq!(grants.iter().filter(|(g, _)| g.secret_id == secret_id && g.delivery == Delivery::Env).count(), 1, "{grants:?}");

    // The same run goes through now.
    let r = run(d.port, &agent, "ccard-rig4").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(j(&r)["job"]["secrets"], json!([NAME]), "{}", r.body);
    compute_ws::test_detach("ccard-gc-1");
}
