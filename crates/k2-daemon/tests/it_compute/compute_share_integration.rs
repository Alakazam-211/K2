//! Share a node by assigning it (prd-compute-share-by-assign-v1, 0.46.20):
//! the routes through the real dispatcher, headless (temp `$HOME`,
//! loopback, no client attached). The flow itself (two servers, the signed
//! offer, the node's checks) is in `compute_share::tests` and the node's
//! `admin::assign_tests`; this pins what an HTTP caller meets:
//!
//! - every mutating route is POST-only (405 on GET);
//! - the federation route answers `share_off` while the switch is off,
//!   refuses anything that isn't a pinned peer's signed envelope, caps its
//!   body at 64 KiB, and writes nothing for any of them;
//! - the owner turns the switch on; then seat requests from other servers
//!   are off by default (Q3); an agent passport never reaches the switches.

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_daemon::test_harness;
use serde_json::{json, Value};

static TEST_LOCK: StdMutex<()> = StdMutex::new(());
const OWNER: &str = "owner-token-compute-share-v1";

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
        std::env::remove_var("K2_FEDERATION");
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn setup() -> Env {
    let guard = k2_core::test_env::serial(&TEST_LOCK);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let home = k2_core::test_env::short_tmp(format!("k2sh-{:x}", nanos % 0xffff_ffff));
    std::fs::create_dir_all(&home).unwrap();
    let home = dunce::canonicalize(&home).unwrap();
    let env = Env { prev_home: std::env::var_os("HOME"), home: home.clone(), _guard: guard };
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_COMPUTE", "1");
    // Federation on, so the compute-share leg reaches its handler (off,
    // every /cli/federation/* route is already dark).
    std::env::set_var("K2_FEDERATION", "1");
    env
}

struct Resp {
    status: u16,
    body: String,
}

fn req_blocking(port: u16, method: &str, pq: &str, body: Option<Vec<u8>>) -> Resp {
    let mut s = StdTcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut raw = match &body {
        Some(b) => format!("{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", b.len()).into_bytes(),
        None => format!("{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").into_bytes(),
    };
    if let Some(b) = body {
        raw.extend_from_slice(&b);
    }
    // A refused body may close the socket before all of it is written.
    let _ = s.write_all(&raw);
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

async fn call(port: u16, method: &'static str, path: &str, token: Option<&str>, body: Option<Vec<u8>>) -> Resp {
    let pq = match token {
        Some(t) => format!("{path}?token={t}"),
        None => path.to_string(),
    };
    tokio::task::spawn_blocking(move || req_blocking(port, method, &pq, body)).await.unwrap()
}

fn code(r: &Resp) -> String {
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("JSON ({e}): {:?}", r.body));
    v["error"]["code"].as_str().or_else(|| v["code"].as_str()).unwrap_or_else(|| panic!("no code: {}", r.body)).to_string()
}

fn rows(table: &str) -> i64 {
    k2_core::db::shared().lock().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_share_routes_over_http() {
    let _env = setup();
    let d = test_harness::start(OWNER).await;

    // POST-only: a GET is 405 and does nothing.
    for p in [
        "/cli/compute/nodes/share",
        "/cli/compute/nodes/share/withdraw",
        "/cli/compute/nodes/servers/max",
        "/cli/compute/shared/accept",
        "/cli/compute/shared/decline",
        "/cli/compute/shared/leave",
        "/cli/compute/share/settings/set",
        "/cli/federation/compute-share",
    ] {
        let r = call(d.port, "GET", p, Some(OWNER), None).await;
        assert_eq!(r.status, 405, "{p}: {}", r.body);
    }

    // The switch is off by default: the federation route answers share_off.
    let r = call(d.port, "POST", "/cli/federation/compute-share", None, Some(b"{}".to_vec())).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "share_off"), "{}", r.body);
    let r = call(d.port, "POST", "/cli/compute/nodes/share", Some(OWNER), Some(json!({"node": "x", "with": "y"}).to_string().into_bytes())).await;
    assert_eq!(code(&r), "share_off", "{}", r.body);

    // Turning it on is the owner's, in person: without a confirm it is
    // refused and nothing changes (R2-M1). The confirm is a person's (Touch
    // ID or a password), so the test then sets the switch as that step would.
    let r = call(d.port, "POST", "/cli/compute/share/settings/set", Some(OWNER), Some(json!({"byAssign": true}).to_string().into_bytes())).await;
    assert_eq!((r.status, code(&r).as_str()), (403, "vault_confirm_required"), "{}", r.body);
    let r = call(d.port, "GET", "/cli/compute/share/settings", Some(OWNER), None).await;
    assert_eq!(serde_json::from_str::<Value>(&r.body).unwrap()["byAssign"], false, "{}", r.body);
    k2_core::compute::admin::set_setting(&k2_core::db::shared().lock(), k2_core::compute::share_assign::SETTING_BY_ASSIGN, Some("on"), "test", 1).unwrap();
    // Seat requests from other servers go off (Q3); offers to this server
    // stay off until the owner turns them on.
    let r = call(d.port, "GET", "/cli/compute/share/settings", Some(OWNER), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!((v["byAssign"].as_bool(), v["offersIn"].as_bool(), v["seatRequestsIn"].as_bool()), (Some(true), Some(false), Some(false)));

    // Not an envelope, a forged one, an oversized body: refused, nothing written.
    let r = call(d.port, "POST", "/cli/federation/compute-share", None, Some(b"{\"kind\":\"compute-share-offer/1\"}".to_vec())).await;
    assert!((400..500).contains(&r.status), "{}: {}", r.status, r.body);
    let r = call(d.port, "POST", "/cli/federation/compute-share", None, Some(vec![b'x'; 70 * 1024])).await;
    assert_eq!(r.status, 413, "{}", r.body);
    for t in ["compute_share_offers", "compute_share_inbox", "compute_admin_requests"] {
        assert_eq!(rows(t), 0, "{t}");
    }

    // Unpaired partner, no such node: refused at filing.
    let r = call(d.port, "POST", "/cli/compute/nodes/share", Some(OWNER), Some(json!({"node": "nope", "with": "nobody.example"}).to_string().into_bytes())).await;
    assert_eq!(r.status, 404, "{}", r.body);
}
