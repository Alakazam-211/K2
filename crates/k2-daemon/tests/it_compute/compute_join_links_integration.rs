//! Compute join links (prd-compute-join-links-v1) over real HTTP and the
//! REAL k2-node enroll client: the dispatcher in-process (temp `$HOME`,
//! loopback + the harness's tunnel listener), no client attached.
//!
//! Covers, each failing loudly:
//! - who may make a link (the owner; an agent, a manager agent, an Admin
//!   login are refused) and the POST-only 405s;
//! - the code is shown once and never stored (the table holds a hash of
//!   its binding only) and never listed;
//! - each machine takes one use and arrives PENDING with its own facts
//!   moved off its labels; a taken name gets `-2`; a pending machine can't
//!   attach; the third join of a two-use link is refused `used up`;
//! - approving is the owner's (agent, manager agent, Admin refused); the
//!   approved machine attaches; reject removes one and keeps the use;
//! - revoked and expired links refuse with their own words; a
//!   pre-approved link's machine is active at once;
//! - the script and its build lookup need no credential (loopback and the
//!   tunnel) and hold no secret;
//! - the audit rows; and the throttle on wrong codes.
// pending k2-node Windows port: the real k2-node enroll client is Unix-only.

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use k2_core::session::SessionId;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use k2_node::node::{Node, NodeOptions};
use k2_node::paths::Layout;
use rusqlite::params;
use serde_json::{json, Value};

static TEST_LOCK: StdMutex<()> = StdMutex::new(());
const OWNER: &str = "owner-token-compute-join-links-v1";

struct Env {
    home: PathBuf,
    prev_home: Option<std::ffi::OsString>,
    _guard: k2_core::test_env::SerialGuard,
}

impl Drop for Env {
    fn drop(&mut self) {
        match self.prev_home.take() {
            Some(p) => std::env::set_var("HOME", p),
            None => std::env::remove_var("HOME"),
        }
        std::env::remove_var("K2_COMPUTE");
        std::env::remove_var("K2_NODE_RELEASE_BASE");
        k2_core::compute::join_links::reset_throttle();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn setup() -> Env {
    let guard = k2_core::test_env::serial(&TEST_LOCK);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let home = k2_core::test_env::short_tmp(format!("k2jl-{:x}", nanos % 0xffff_ffff));
    std::fs::create_dir_all(&home).unwrap();
    let home = dunce::canonicalize(&home).unwrap();
    let env = Env { prev_home: std::env::var_os("HOME"), home: home.clone(), _guard: guard };
    std::env::set_var("HOME", &home);
    k2_core::compute::join_links::reset_throttle();
    env
}

/// The tests in this binary share one database: start each join-link test
/// from no links, no uses, no join events and no link-joined machine (the
/// other test's would otherwise show in this one's lists and counts).
fn forget_join_state() {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute_batch(
        "DELETE FROM compute_join_uses; DELETE FROM compute_join_links; \
         DELETE FROM compute_events WHERE kind LIKE 'join%'; \
         UPDATE compute_nodes SET state = 'revoked' WHERE enrolled_by LIKE 'link:%';",
    )
    .expect("forget join-link state");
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
    Resp { status, body }
}

async fn req(port: u16, method: &str, pq: String, body: Option<Value>) -> Resp {
    let m = method.to_string();
    tokio::task::spawn_blocking(move || req_blocking(port, &m, &pq, body.map(|b| b.to_string()))).await.unwrap()
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

async fn post(port: u16, path: &str, token: &str, body: Value) -> Resp {
    req(port, "POST", format!("{path}?token={}", enc(token)), Some(body)).await
}

async fn get(port: u16, path: &str, token: &str, query: &str) -> Resp {
    req(port, "GET", format!("{path}?token={}&{query}", enc(token)), None).await
}

fn j(r: &Resp) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("JSON ({e}): {:?}", r.body))
}

fn code(r: &Resp) -> String {
    j(r)["error"]["code"].as_str().unwrap_or_else(|| panic!("no error.code: {}", r.body)).to_string()
}

fn seed_ws(handle: &str, manage: bool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle, agents_can_manage_compute) VALUES (?1, ?2, ?3, ?2, ?4)",
        params![id, handle, format!("/tmp/ws-{handle}"), manage as i64],
    )
    .unwrap();
    id
}

fn passport(ws: &str) -> String {
    let sid = SessionId::new();
    k2_daemon::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal { workspace_uuid: ws.to_string(), agent_address: "agent".into() },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

fn node_layout(home: &std::path::Path, tag: &str) -> Layout {
    let dir = home.join(format!("node-{tag}"));
    let layout = Layout::new(dir.join("home"), dir.join("config"));
    layout.ensure().unwrap();
    std::fs::create_dir_all(&layout.config).unwrap();
    std::fs::write(layout.policy(), "availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\ndisk_floor_gb = 0\nmax_parallel = 1\n").unwrap();
    layout
}

fn node_options(layout: Layout) -> NodeOptions {
    let mut o = NodeOptions::new(layout);
    o.dev = true;
    o.cancel_grace = Duration::from_millis(500);
    o.config_poll = Duration::from_millis(100);
    o.backoff_min = Duration::from_millis(50);
    o.backoff_max = Duration::from_millis(300);
    o.offer_every = Duration::from_secs(1);
    o.keep_awake = false;
    o.use_cgroups = false;
    o.facts = Some(k2_node::config::MachineFacts { cores: 4, mem_bytes: 8 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: cfg!(target_os = "macos") });
    o
}

/// Enroll a machine with the join code, as the join script's `k2-node
/// setup` does (the real client). `Ok((name it got, sas))` or the refusal.
async fn join(base: &str, layout: &Layout, code: &str, proposed: &str, labels: &[(&str, &str)]) -> Result<(String, String), String> {
    let es = k2_node_proto::pairing::EnrollString::parse(code).expect("a join code is an enroll string");
    let key = k2_node::identity::load_or_create_key(&layout.key()).unwrap();
    let mut sock = k2_node::session::connect(base, k2_node::session::ENROLL_PATH).await.expect("enroll connect");
    let labels = labels.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let done = k2_node::enroll::enroll_on(&mut sock, &key, base, &k2_node::enroll::Credential::Code(es), proposed, &labels, k2_node::util::now()).await?;
    k2_node::identity::write_pin(&layout.pin(), &done.pin).unwrap();
    Ok((done.pin.name.clone(), done.sas))
}

async fn node_row(port: u16, name: &str) -> Value {
    let r = get(port, "/cli/compute/nodes", OWNER, "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    j(&r)["nodes"].as_array().unwrap().iter().find(|n| n["name"] == name).cloned().unwrap_or(Value::Null)
}

async fn wait_online(port: u16, name: &str, want: bool, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if node_row(port, name).await["online"] == want {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    false
}

fn events(kind: &str) -> Vec<(String, Value)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut stmt = conn.prepare("SELECT actor, detail_json FROM compute_events WHERE kind = ?1 ORDER BY id").unwrap();
    let rows = stmt.query_map(params![kind], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap();
    rows.map(|r| r.unwrap()).map(|(a, d)| (a, serde_json::from_str(&d).unwrap())).collect()
}

async fn make_link(port: u16, body: Value) -> (String, String, Value) {
    let r = post(port, "/cli/compute/join-links/create", OWNER, body).await;
    assert_eq!(r.status, 200, "create: {}", r.body);
    let v = j(&r);
    (v["code"].as_str().unwrap().to_string(), v["link"]["id"].as_str().unwrap().to_string(), v)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn join_links_end_to_end_with_the_real_node_client() {
    let env = setup();
    std::env::set_var("K2_COMPUTE", "1");
    // No release to fetch in a test: the build lookup must fail closed.
    std::env::set_var("K2_NODE_RELEASE_BASE", "http://127.0.0.1:9/none");
    let d = test_harness::start(OWNER).await;
    forget_join_state();
    let port = d.port;
    let base = format!("http://127.0.0.1:{port}");

    // ── Who makes a link.
    let ws = seed_ws("plain", false);
    let mgr_ws = seed_ws("ops", true);
    let agent = passport(&ws);
    let manager = passport(&mgr_ws);
    k2_core::connect_users::add_user("jl-admin", "correct-horse-battery-staple-1").expect("add admin");
    k2_core::connect_users::set_role("jl-admin", k2_core::connect_users::Role::Admin).expect("admin role");
    let admin = k2_core::connect_users::create_session("jl-admin");
    for (who, tok) in [("agent", &agent), ("manager agent", &manager)] {
        let r = post(port, "/cli/compute/join-links/create", tok, json!({"uses": 2})).await;
        assert_eq!((r.status, code(&r).as_str()), (403, "owner_only"), "{who}: {}", r.body);
    }
    let r = post(port, "/cli/compute/join-links/create", &admin, json!({"uses": 2})).await;
    assert_eq!(r.status, 403, "an Admin login: {}", r.body);
    for p in ["/cli/compute/join-links/create", "/cli/compute/join-links/revoke", "/cli/compute/nodes/approve", "/cli/compute/nodes/reject"] {
        let r = get(port, p, OWNER, "").await;
        assert_eq!(r.status, 405, "GET {p}: {}", r.body);
    }
    assert!(events("join_link_create").is_empty(), "refused creates wrote nothing");

    // ── The owner makes one: shown once, never stored, never listed.
    let (code_a, link_a, made) = make_link(port, json!({"uses": 2, "expires": "1h", "label": "ryzen pool", "os": "linux"})).await;
    let line = made["line"].as_str().unwrap();
    assert!(line.starts_with("curl -fsSL --proto '=https' '") && line.ends_with("/cli/compute/join.sh' | sudo sh"), "{made}");
    assert!(!line.contains(&code_a), "the line never holds the code (Steward M1): {line}");
    assert_eq!(made["link"]["usesLeft"], 2);
    assert_eq!(made["link"]["state"], "live");
    assert_eq!(made["shownOnce"], true);
    let normalized = k2_node_proto::pairing::normalize_code(code_a.split('.').next().unwrap()).unwrap();
    let binding = k2_node_proto::pairing::code_binding(&normalized);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let dump: String = conn
            .query_row("SELECT group_concat(id || at_rest || COALESCE(label,'') || created_by, '|') FROM compute_join_links", [], |r| r.get(0))
            .unwrap();
        assert!(!dump.contains(&normalized) && !dump.contains(&binding), "the code or its binding is stored: {dump}");
        let pepper = k2_core::compute::join_links::pepper().expect("pepper");
        assert!(dump.contains(&k2_core::compute::join_links::at_rest(&pepper, &binding)), "only the keyed hash: {dump}");
    }
    let r = get(port, "/cli/compute/join-links", OWNER, "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(&normalized) && !r.body.contains(&binding), "a list never shows a code: {}", r.body);
    assert_eq!(j(&r)["links"][0]["label"], "ryzen pool");
    assert_eq!(j(&r)["viewer"], "owner", "{}", r.body);
    let r = get(port, "/cli/compute/join-links", &manager, "").await;
    assert_eq!(r.status, 200, "a manager agent reads the list: {}", r.body);
    assert!(j(&r)["viewer"].as_str().unwrap().starts_with("agent:"), "{}", r.body);
    let r = get(port, "/cli/compute/join-links", &agent, "").await;
    assert_eq!((r.status, code(&r).as_str()), (403, "owner_only"), "{}", r.body);

    // ── Machine A joins: pending, its facts off its labels.
    let la = node_layout(&env.home, "a");
    let facts = [("join.os", "linux"), ("join.cpus", "16"), ("join.hostname", "box_a.lan"), ("pool", "ryzen")];
    let (name_a, sas_a) = join(&base, &la, &code_a, "Box_A", &facts).await.expect("machine A joins");
    assert_eq!(name_a, "box-a", "the server cleans the proposed name");
    let row = node_row(port, "box-a").await;
    assert_eq!(row["state"], "pending");
    assert_eq!(row["enrolledBy"], format!("link:{link_a}"));
    assert!(row["labels"].as_object().unwrap().keys().all(|k| !k.starts_with("join.")), "facts never become labels: {}", row["labels"]);
    assert_eq!(row["labels"]["pool"], "ryzen", "the machine's own labels stay");
    assert_eq!(row["join"]["says"]["cpus"], "16", "{}", row["join"]);
    assert_eq!(row["join"]["says"]["hostname"], "box_a.lan");
    assert_eq!(row["join"]["route"], "loopback");
    assert_eq!(row["join"]["linkLabel"], "ryzen pool");
    assert_eq!(row["join"]["sas"].as_str().unwrap(), sas_a, "the owner can compare the 6 digits");
    // Machine B proposes the same name: it gets -2.
    let lb = node_layout(&env.home, "b");
    let (name_b, _) = join(&base, &lb, &code_a, "box-a", &[("join.os", "linux")]).await.expect("machine B joins");
    assert_eq!(name_b, "box-a-2");
    // Two uses: the third machine is refused with the link's own words.
    let lc = node_layout(&env.home, "c");
    let e = join(&base, &lc, &code_a, "box-c", &[]).await.expect_err("a used-up link");
    assert!(e.contains("join_link_used_up") && e.contains("used 2 times, its limit"), "{e}");
    let r = get(port, "/cli/compute/join-links", OWNER, "").await;
    let v = j(&r);
    assert_eq!((v["links"][0]["usesLeft"].as_u64(), v["links"][0]["state"].as_str()), (Some(0), Some("used_up")), "{v}");
    assert_eq!(v["pending"].as_array().unwrap().len(), 2, "{v}");

    // ── Pending until approved: the machine can't attach.
    let node_a = Node::open(node_options(la.clone())).await.expect("node open");
    node_a.spawn_background();
    let runner_a = tokio::spawn(k2_node::session::run_forever(node_a.clone()));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(node_row(port, "box-a").await["online"], false, "a pending machine never attaches");

    // ── Approving is the owner's.
    let id_a = row["id"].as_str().unwrap().to_string();
    for (who, tok) in [("agent", &agent), ("manager agent", &manager)] {
        let r = post(port, "/cli/compute/nodes/approve", tok, json!({"nodes": [id_a]})).await;
        assert_eq!((r.status, code(&r).as_str()), (403, "owner_only"), "{who}: {}", r.body);
        // Nor through the old confirm with the digits.
        let r = post(port, "/cli/compute/nodes/confirm", tok, json!({"node": "box-a", "sas": sas_a})).await;
        assert_eq!((r.status, code(&r).as_str()), (403, "owner_only"), "{who} confirm: {}", r.body);
    }
    let r = post(port, "/cli/compute/nodes/approve", &admin, json!({"nodes": [id_a]})).await;
    assert_eq!(r.status, 403, "an Admin login: {}", r.body);
    assert_eq!(node_row(port, "box-a").await["state"], "pending", "nothing approved yet");
    let r = post(port, "/cli/compute/nodes/approve", OWNER, json!({"nodes": [id_a]})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(j(&r)["approved"], json!(["box-a"]), "{}", r.body);
    assert_eq!(node_row(port, "box-a").await["state"], "active");
    assert!(wait_online(port, "box-a", true, 20).await, "the approved machine attaches");
    // Again: skipped, with why.
    let r = post(port, "/cli/compute/nodes/approve", OWNER, json!({"nodes": ["box-a"]})).await;
    assert!(j(&r)["skipped"][0]["why"].as_str().unwrap().contains("approved already"), "{}", r.body);
    assert_eq!(j(&r)["skipped"][0]["reason"], "approved", "{}", r.body);

    // ── Reject removes a waiting machine; its use stays spent.
    let r = post(port, "/cli/compute/nodes/reject", &agent, json!({"nodes": ["box-a-2"]})).await;
    assert_eq!((r.status, code(&r).as_str()), (403, "owner_only"), "{}", r.body);
    let r = post(port, "/cli/compute/nodes/reject", OWNER, json!({"nodes": ["box-a-2"]})).await;
    assert_eq!((r.status, j(&r)["rejected"].clone()), (200, json!(["box-a-2"])), "{}", r.body);
    let gone = node_row(port, "box-a-2").await;
    assert!(gone.is_null() || gone["state"] == "revoked", "removed: {gone}");
    let r = get(port, "/cli/compute/join-links", OWNER, "").await;
    assert_eq!(j(&r)["links"][0]["usesLeft"], 0, "a rejected machine's use isn't given back");

    // ── A one-time-code machine isn't approvable by link approval.
    let r = post(port, "/cli/compute/nodes/enroll-code", OWNER, json!({"name": "solo", "url": base})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let solo = node_layout(&env.home, "solo");
    join(&base, &solo, j(&r)["enroll"].as_str().unwrap(), "solo", &[]).await.expect("the old path still works");
    let r = post(port, "/cli/compute/nodes/approve", OWNER, json!({"nodes": ["solo"]})).await;
    assert!(j(&r)["skipped"][0]["why"].as_str().unwrap().contains("one-time code"), "{}", r.body);
    assert_eq!(j(&r)["skipped"][0]["reason"], "one_time_code", "{}", r.body);
    assert_eq!(node_row(port, "solo").await["state"], "pending");

    // ── Revoked, expired, wrong OS.
    let (code_r, link_r, _) = make_link(port, json!({"uses": 5})).await;
    let r = post(port, "/cli/compute/join-links/revoke", &manager, json!({"id": link_r})).await;
    assert_eq!(r.status, 200, "a manager may turn a link off: {}", r.body);
    let e = join(&base, &node_layout(&env.home, "r"), &code_r, "rr", &[]).await.expect_err("revoked");
    assert!(e.contains("join_link_revoked"), "{e}");
    let (code_x, link_x, _) = make_link(port, json!({"uses": 5, "expires": "10m"})).await;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE compute_join_links SET expires_at = ?2 WHERE id = ?1", params![link_x, k2_core::compute::now() - 1]).unwrap();
    }
    let e = join(&base, &node_layout(&env.home, "x"), &code_x, "xx", &[]).await.expect_err("expired");
    assert!(e.contains("join_link_expired") && e.contains("expired on"), "{e}");
    let (code_m, link_m, _) = make_link(port, json!({"uses": 1, "os": "macos"})).await;
    let e = join(&base, &node_layout(&env.home, "m"), &code_m, "mm", &[("join.os", "linux")]).await.expect_err("wrong os");
    assert!(e.contains("join_link_os"), "{e}");
    let r = get(port, "/cli/compute/join-links", OWNER, "").await;
    let m = j(&r)["links"].as_array().unwrap().iter().find(|l| l["id"] == link_m).cloned().unwrap();
    assert_eq!(m["usesLeft"], 1, "a refused join gives its use back: {m}");

    // ── Pre-approved: active at once.
    let (code_p, _, made_p) = make_link(port, json!({"uses": 1, "preApprove": true})).await;
    assert!(made_p["note"].as_str().unwrap().contains("PRE-APPROVED"), "{made_p}");
    let (name_p, _) = join(&base, &node_layout(&env.home, "p"), &code_p, "pre", &[]).await.expect("pre-approved join");
    assert_eq!(node_row(port, &name_p).await["state"], "active");

    // ── The script and its build lookup: no credential, no secret.
    for p in [port, d.tunnel_port] {
        let r = req(p, "GET", "/cli/compute/join.sh".into(), None).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.body.starts_with("#!/bin/sh") && !r.body.contains("@@") && !r.body.contains(&normalized), "{}", &r.body[..200.min(r.body.len())]);
    }
    let r = req(port, "GET", "/cli/compute/join/node?os=macos&arch=x86_64".into(), None).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "join_no_build"), "{}", r.body);

    // ── Audit.
    assert_eq!(events("join_link_create").len(), 5, "five links made");
    let uses = events("join_link_use");
    assert_eq!(uses.len(), 3, "A, B and the pre-approved one: {uses:?}");
    assert_eq!(uses[0].0, format!("link:{link_a}"));
    assert_eq!(uses[0].1["facts"]["cpus"], "16");
    let approvals = events("join_approve");
    assert_eq!(approvals.len(), 2, "{approvals:?}");
    assert_eq!(approvals[0].0, "owner");
    assert_eq!(events("join_reject").len(), 1);
    assert_eq!(events("join_link_revoke").len(), 1);
    let refused: Vec<String> = events("join_refused").iter().map(|(_, d)| d["reason"].as_str().unwrap().to_string()).collect();
    assert_eq!(refused, vec!["join_link_used_up", "join_link_revoked", "join_link_expired", "join_link_os"]);

    // ── A capped auto-approve link (optional, off by default): the first
    // machine is active at once, the second joins and waits.
    let (code_k, link_k, made_k) = make_link(port, json!({"uses": 3, "preApprove": true, "autoApproveMax": 1})).await;
    assert!(made_k["note"].as_str().unwrap().contains("for the first 1 machine"), "{made_k}");
    assert_eq!(made_k["link"]["autoApproveMax"], 1, "{made_k}");
    let (k1, _) = join(&base, &node_layout(&env.home, "k1"), &code_k, "k1", &[]).await.expect("first capped join");
    assert_eq!(node_row(port, &k1).await["state"], "active", "within the cap");
    let (k2, _) = join(&base, &node_layout(&env.home, "k2"), &code_k, "k2", &[]).await.expect("second capped join");
    assert_eq!(node_row(port, &k2).await["state"], "pending", "past the cap it waits for the owner");
    let r = get(port, "/cli/compute/join-links", OWNER, "").await;
    let k = j(&r)["links"].as_array().unwrap().iter().find(|l| l["id"] == link_k).cloned().unwrap();
    assert_eq!((k["autoApproved"].as_u64(), k["usesLeft"].as_u64()), (Some(1), Some(1)), "{k}");
    let r = post(port, "/cli/compute/join-links/create", OWNER, json!({"uses": 3, "autoApproveMax": 1})).await;
    assert_eq!(r.status, 400, "a cap needs automatic approval: {}", r.body);

    // ── The give-back guard: a machine already here (its key's row is in
    // the way) is refused after its use was taken, and the use goes back.
    let e = join(&base, &node_layout(&env.home, "k1"), &code_k, "k1", &[]).await.expect_err("a key already here");
    assert!(e.contains("already_enrolled"), "{e}");
    let r = get(port, "/cli/compute/join-links", OWNER, "").await;
    let k = j(&r)["links"].as_array().unwrap().iter().find(|l| l["id"] == link_k).cloned().unwrap();
    assert_eq!(k["usesLeft"].as_u64(), Some(1), "the use went back: {k}");

    // ── The build lookup with a live link (link K has a use left): no
    // checked build in this test, so it fails closed.
    for p in [port, d.tunnel_port] {
        let r = req(p, "GET", "/cli/compute/join/node?os=linux&arch=x86_64".into(), None).await;
        assert_eq!((r.status, code(&r).as_str()), (503, "join_no_build"), "fails closed with no checked build: {}", r.body);
    }

    // ── Machines a pre-approved link approved are limited until the owner
    // confirms them (Steward S4); the owner's approve is that confirm.
    let r = get(port, "/cli/compute/join-links", OWNER, "").await;
    let unconfirmed: Vec<String> = j(&r)["unconfirmed"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap().to_string()).collect();
    assert!(unconfirmed.contains(&name_p) && unconfirmed.contains(&k1), "{unconfirmed:?}");
    assert!(!unconfirmed.contains(&k2), "a waiting machine isn't active yet");
    let r = post(port, "/cli/compute/nodes/approve", OWNER, json!({"nodes": [name_p]})).await;
    assert_eq!((r.status, j(&r)["approved"].clone()), (200, json!([name_p])), "{}", r.body);
    let r = get(port, "/cli/compute/join-links", OWNER, "").await;
    assert!(!j(&r)["unconfirmed"].as_array().unwrap().iter().any(|m| m["name"] == name_p), "confirmed: {}", r.body);
    assert_eq!(events("join_confirm").len(), 1);
    // `all` needs the time the person looked (Steward S5).
    let r = post(port, "/cli/compute/nodes/approve", OWNER, json!({"all": true})).await;
    assert_eq!((r.status, code(&r).as_str()), (400, "bad_request"), "{}", r.body);

    runner_a.abort();
    drop(env);
}

/// Wrong codes are throttled per source (here every join comes from the
/// same loopback peer): past 60 in 10 minutes that source's joins are
/// refused, a good link's too, until the window drains.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_codes_are_throttled() {
    let env = setup();
    std::env::set_var("K2_COMPUTE", "1");
    let d = test_harness::start(OWNER).await;
    forget_join_state();
    let port = d.port;
    let base = format!("http://127.0.0.1:{port}");
    let (good, _, _) = make_link(port, json!({"uses": 5})).await;
    let fp = good.split_once('.').unwrap().1.to_string();
    for i in 0..k2_core::compute::join_links::THROTTLE_MAX_MISSES {
        let wrong = format!("{}.{fp}", k2_node_proto::pairing::new_code().unwrap());
        let e = join(&base, &node_layout(&env.home, &format!("w{i}")), &wrong, "w", &[]).await.expect_err("a wrong code");
        assert!(e.contains("code_invalid") || e.contains("code_locked"), "{e}");
    }
    let e = join(&base, &node_layout(&env.home, "good"), &good, "good", &[]).await.expect_err("throttled");
    assert!(e.contains("join_throttled"), "{e}");
    k2_core::compute::join_links::reset_throttle();
    join(&base, &node_layout(&env.home, "good2"), &good, "good", &[]).await.expect("after the window, the good link works");
    drop(env);
}
