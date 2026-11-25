//! The renewer against a stub cert broker that speaks the agreed wire:
//! one `/cert` POST per zone (CSR in, chain out), 409 with `names` and
//! `missing` (each with a reason and maybe `retryAfter`), and revoke by
//! serial when the control plane releases a name. The stub lives here, in
//! test code only; it signs with a test CA made per test and never makes a
//! key for the box.

use super::*;
use crate::tunnel_zone_certs::tests::{hold, names_body, served_names, TestCa};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::sync::Arc;

const TOKEN: &str = "k2c_zone_test";

/// The control plane's view, as the stub broker holds it.
#[derive(Default)]
struct StubState {
    /// Names assigned to this box.
    assigned: BTreeSet<String>,
    /// Names refused with a reason and maybe `retryAfter`, until cleared.
    refuse: BTreeMap<String, (String, Option<u64>)>,
    /// Put a private key in every answer (the bite).
    return_key: bool,
    /// Validity of issued leaves, in days around today.
    valid: (i64, i64),
    names_version: u64,
    /// Every request body, in order.
    requests: Vec<serde_json::Value>,
    /// `(serial, names)` of every chain issued.
    issued: Vec<(u64, Vec<String>)>,
    /// Revoked serials.
    revoked: Vec<u64>,
}

struct StubBroker {
    url: String,
    state: Arc<Mutex<StubState>>,
}

impl StubBroker {
    fn start(assigned: &[String]) -> StubBroker {
        let state = Arc::new(Mutex::new(StubState {
            assigned: assigned.iter().cloned().collect(),
            valid: (-1, 89),
            names_version: 1,
            ..Default::default()
        }));
        let ca = Arc::new(TestCa::new());
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind stub broker");
        let url = format!("http://127.0.0.1:{}/cert", listener.local_addr().unwrap().port());
        let st = Arc::clone(&state);
        std::thread::spawn(move || {
            for sock in listener.incoming() {
                let Ok(mut sock) = sock else { continue };
                let (status, body) = match read_request(&mut sock) {
                    Some(req) => answer(&st, &ca, &req),
                    None => (400, r#"{"error":"bad_request","detail":"unreadable"}"#.to_string()),
                };
                let reason = if status == 200 { "OK" } else if status == 409 { "Conflict" } else { "Error" };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });
        StubBroker { url, state }
    }

    fn st(&self) -> std::sync::MutexGuard<'_, StubState> {
        self.state.lock().unwrap()
    }

    /// The control plane releases `names`: unassigned, every chain naming
    /// one revoked by serial, the version bumped.
    fn release(&self, names: &[String]) -> Vec<u64> {
        let mut s = self.st();
        for n in names {
            s.assigned.remove(n);
        }
        let hit: Vec<u64> =
            s.issued.iter().filter(|(_, ns)| ns.iter().any(|n| names.contains(n))).map(|(sn, _)| *sn).collect();
        s.revoked.extend(hit.iter().copied());
        s.names_version += 1;
        hit
    }
}

/// One HTTP request's JSON body.
fn read_request(sock: &mut std::net::TcpStream) -> Option<serde_json::Value> {
    sock.set_read_timeout(Some(std::time::Duration::from_secs(10))).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = sock.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let len: usize = text[..end]
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                return serde_json::from_slice(&buf[end + 4..end + 4 + len]).ok();
            }
        }
    }
}

/// The agreed wire: every SAN checked first; any refused is a 409 with what
/// would issue and why not; else the chain, its names and the version.
fn answer(st: &Mutex<StubState>, ca: &TestCa, req: &serde_json::Value) -> (u16, String) {
    let mut s = st.lock().unwrap();
    s.requests.push(req.clone());
    if req["token"] != TOKEN {
        return (401, r#"{"error":"invalid_token","detail":"stub"}"#.into());
    }
    let (_, sans, pk) = TestCa::read_csr(req["csr"].as_str().unwrap_or(""));
    let mut missing = Vec::new();
    for n in &sans {
        if let Some((reason, after)) = s.refuse.get(n) {
            let mut m = serde_json::json!({ "name": n, "reason": reason });
            if let Some(a) = after {
                m["retryAfter"] = serde_json::json!(a);
            }
            missing.push(m);
        } else if !s.assigned.contains(n) {
            missing.push(serde_json::json!({ "name": n, "reason": "not_assigned" }));
        }
    }
    let key = s.return_key.then(|| rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap().serialize_pem());
    if !missing.is_empty() {
        let refused: Vec<&str> = missing.iter().filter_map(|m| m["name"].as_str()).collect();
        let would: Vec<&String> = sans.iter().filter(|n| !refused.contains(&n.as_str())).collect();
        let mut v = serde_json::json!({ "names": would, "missing": missing });
        if let Some(k) = key {
            v["key"] = serde_json::json!(k);
        }
        return (409, v.to_string());
    }
    let serial = s.issued.len() as u64 + 1000;
    let chain = ca.sign_valid(&sans, pk, s.valid.0, s.valid.1, serial);
    s.issued.push((serial, sans.clone()));
    let mut v = serde_json::json!({ "chain": chain, "names": sans, "missing": [], "namesVersion": s.names_version });
    if let Some(k) = key {
        v["privateKey"] = serde_json::json!(k);
    }
    (200, v.to_string())
}

fn zone_names(fqdn: &str) -> Vec<String> {
    vec![fqdn.to_string(), format!("*.{fqdn}")]
}

fn fast() -> Schedule {
    Schedule {
        check_every: Duration::from_secs(600),
        debounce: Duration::from_secs(600),
        dns_retry: Duration::from_secs(120),
        backoff: vec![Duration::from_secs(60)],
    }
}

/// A fresh box: temp home, no names, nothing served, the hook registered,
/// the broker URL pointed at `stub`.
struct Rig {
    _home: crate::test_support::TempHome,
    _url: k2_core::test_env::EnvVar,
    stub: StubBroker,
}

fn rig(assigned: &[&str]) -> Rig {
    let home = crate::test_support::TempHome::new();
    names::reset_for_test();
    crate::tunnel_zone_certs::reset_for_test();
    reset_for_test();
    names::register_on_change(Box::new(on_names_changed));
    let names: Vec<String> = assigned.iter().flat_map(|f| zone_names(f)).collect();
    let stub = StubBroker::start(&names);
    let url = k2_core::test_env::EnvVar::set(k2_core::tunnel::cert_broker::BROKER_URL_ENV, &stub.url);
    Rig { _home: home, _url: url, stub }
}

impl Drop for Rig {
    fn drop(&mut self) {
        crate::tunnel_zone_certs::reset_for_test();
        reset_for_test();
        names::reset_for_test();
    }
}

fn now() -> i64 {
    k2_core::tunnel::cert_broker::now_unix()
}

fn live(_: &str) -> bool {
    true
}

/// Two zones, one box key: each zone is asked once (zone, label, version,
/// token; CN and SANs its own), each is served, and a second pass asks
/// nothing.
#[test]
fn each_zone_is_asked_once_and_served() {
    let r = rig(&["alice.partner.example", "alice.globex.example"]);
    hold(&names_body(&["partner.example", "globex.example"], "partner.example", 1));
    let steps = tick(now(), &fast(), &live);
    assert_eq!(steps["partner.example"], Step::Issued(zone_names("alice.partner.example")));
    assert_eq!(steps["globex.example"], Step::Issued(zone_names("alice.globex.example")));
    assert_eq!(crate::tunnel_zone_certs::served_zones(), vec!["globex.example", "partner.example"]);
    {
        let s = r.stub.st();
        assert_eq!(s.requests.len(), 2);
        let mut keys = BTreeSet::new();
        for req in &s.requests {
            let zone = req["zone"].as_str().unwrap();
            assert_eq!(req["subdomain"], "alice");
            assert_eq!(req["namesVersion"], 1);
            let (cn, sans, pk) = TestCa::read_csr(req["csr"].as_str().unwrap());
            assert_eq!(cn, format!("alice.{zone}"));
            assert_eq!(sans, zone_names(&format!("alice.{zone}")));
            keys.insert(pk);
        }
        assert_eq!(keys.len(), 1, "every zone's CSR is from the one box key");
    }
    let again = tick(now(), &fast(), &live);
    assert!(again.values().all(|s| *s == Step::Fresh), "{again:?}");
    assert_eq!(r.stub.st().requests.len(), 2, "a fresh zone asks nothing");
}

/// The 409 path: the wildcard is not assigned, so the broker issues
/// nothing and says what it would; the box asks again with a fresh CSR from
/// those names and serves the name alone. A never-retried reason leaves the
/// zone until the list changes. After a restart the trimmed chain is served
/// again.
#[test]
fn a_409_trims_the_wildcard_and_the_box_asks_again() {
    let r = rig(&[]);
    r.stub.st().assigned.insert("alice.partner.example".into());
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let steps = tick(now(), &fast(), &live);
    assert_eq!(steps["partner.example"], Step::Issued(vec!["alice.partner.example".to_string()]));
    let asked: Vec<Vec<String>> =
        r.stub.st().requests.iter().map(|q| TestCa::read_csr(q["csr"].as_str().unwrap()).1).collect();
    assert_eq!(asked, vec![zone_names("alice.partner.example"), vec!["alice.partner.example".to_string()]]);
    assert_eq!(tick(now() + 86_400, &fast(), &live)["partner.example"], Step::Blocked);
    assert_eq!(r.stub.st().requests.len(), 2);
    crate::tunnel_zone_certs::reset_for_test();
    assert_eq!(crate::tunnel_zone_certs::load_installed(), vec!["partner.example"]);
}

/// `retryAfter` is honoured: nothing is asked before it, and the zone is
/// asked again after it.
#[test]
fn retry_after_is_honoured() {
    let r = rig(&["alice.partner.example"]);
    r.stub.st().refuse.insert("alice.partner.example".into(), ("pending_dns".into(), Some(300)));
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(&tick(t0, &fast(), &live)["partner.example"], Step::Refused(m) if m[0].reason == zone_broker::Reason::PendingDns));
    assert_eq!(tick(t0 + 100, &fast(), &live)["partner.example"], Step::Waiting("retry"));
    assert_eq!(r.stub.st().requests.len(), 1);
    r.stub.st().refuse.clear();
    assert_eq!(tick(t0 + 301, &fast(), &live)["partner.example"], Step::Issued(zone_names("alice.partner.example")));
    assert_eq!(r.stub.st().requests.len(), 2);
}

/// `challenge_failed` is retried once after the backoff, then shown and
/// left until the list changes; a new version asks again.
#[test]
fn challenge_failed_is_retried_once_then_left() {
    let r = rig(&["alice.partner.example"]);
    r.stub.st().refuse.insert("alice.partner.example".into(), ("challenge_failed".into(), Some(60)));
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(tick(t0, &fast(), &live)["partner.example"], Step::Refused(_)));
    assert!(matches!(tick(t0 + 61, &fast(), &live)["partner.example"], Step::Refused(_)));
    assert_eq!(tick(t0 + 100_000, &fast(), &live)["partner.example"], Step::Blocked);
    assert_eq!(r.stub.st().requests.len(), 2);
    r.stub.st().refuse.clear();
    hold(&names_body(&["partner.example"], "partner.example", 2));
    reset_debounce();
    assert_eq!(tick(t0 + 100_001, &fast(), &live)["partner.example"], Step::Issued(zone_names("alice.partner.example")));
}

fn reset_debounce() {
    renewer().last_change = None;
}

/// Bite 1: an answer that carries a private key is refused: nothing is
/// installed or served, and the zone is retried later.
#[test]
fn an_answer_with_a_key_is_refused() {
    let r = rig(&["alice.partner.example"]);
    r.stub.st().return_key = true;
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let step = tick(now(), &fast(), &live);
    assert!(matches!(&step["partner.example"], Step::Failed(e) if e.contains("private key")), "{step:?}");
    assert!(crate::tunnel_zone_certs::served_zones().is_empty());
    assert_eq!(zone_certs::installed("partner.example"), None);
    assert_eq!(r.stub.st().issued.len(), 1, "the stub issued; the box refused it");
}

/// Renewal at 2/3 of the lifetime read from the chain (here -1..+89 days:
/// due near day 59); a version bump with the same names asks nothing.
#[test]
fn renewal_at_two_thirds_and_a_version_bump_with_the_same_names() {
    let r = rig(&["alice.partner.example"]);
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(tick(t0, &fast(), &live)["partner.example"], Step::Issued(_)));
    hold(&names_body(&["partner.example"], "partner.example", 2));
    reset_debounce();
    assert_eq!(tick(t0 + 30 * 86_400, &fast(), &live)["partner.example"], Step::Fresh);
    assert_eq!(zone_broker::read_meta("partner.example").map(|m| m.names_version), Some(2));
    assert_eq!(r.stub.st().requests.len(), 1);
    assert!(matches!(tick(t0 + 61 * 86_400, &fast(), &live)["partner.example"], Step::Issued(_)));
    assert_eq!(r.stub.st().requests.len(), 2);
}

/// A new zone in the list waits out the debounce, then for its name to
/// resolve, then is asked.
#[test]
fn a_new_zone_waits_for_the_debounce_and_dns() {
    let r = rig(&["alice.partner.example", "alice.globex.example"]);
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(tick(t0, &fast(), &live)["partner.example"], Step::Issued(_)));
    hold(&names_body(&["partner.example", "globex.example"], "partner.example", 2));
    assert_eq!(tick(t0 + 10, &fast(), &live)["globex.example"], Step::Waiting("debounce"));
    let dead: &dyn Fn(&str) -> bool = &|_| false;
    assert_eq!(tick(t0 + 700, &fast(), dead)["globex.example"], Step::Waiting("dns"));
    assert_eq!(r.stub.st().requests.len(), 1);
    assert!(matches!(tick(t0 + 900, &fast(), &live)["globex.example"], Step::Issued(_)));
}

/// A3b: the control plane releases a name (the broker revokes its serial).
/// The new list drops it, and the box stops serving it at once, before
/// any pass: no handshake completes for it. A zone whose name changed is
/// asked again for the new name; a zone gone from the list is not asked.
#[tokio::test]
async fn a_released_name_stops_being_served_at_once() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let r = rig(&["alice.partner.example", "alice.globex.example", "alice.initech.example"]);
    hold(&names_body(&["partner.example", "globex.example", "initech.example"], "partner.example", 1));
    let t0 = now();
    let steps = tokio::task::spawn_blocking(move || tick(t0, &fast(), &live)).await.unwrap();
    assert!(steps.values().all(|s| matches!(s, Step::Issued(_))), "{steps:?}");

    let shared = Arc::new(arc_swap::ArcSwap::from_pointee(
        crate::tunnel_tls_listener::e2e_server_config_for(None).expect("config"),
    ));
    let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    let closed = k2_core::test_env::ClosedPort::new();
    let http_port = closed.port();
    tokio::spawn(async move { crate::tunnel_tls_listener::accept_loop(Arc::new(l), shared, http_port).await });
    assert!(served_names(port, "alice.globex.example").await.is_some());

    let revoked = r.stub.release(&zone_names("alice.globex.example"));
    r.stub.release(&zone_names("alice.initech.example"));
    assert_eq!(revoked.len(), 1, "the broker revoked the released name's serial");
    r.stub.st().assigned.extend(zone_names("alice2.globex.example"));
    let body = serde_json::json!({
        "names": [
            { "zone": "partner.example", "fqdn": "alice.partner.example" },
            { "zone": "globex.example", "fqdn": "alice2.globex.example" },
        ],
        "primaryZone": "partner.example", "namesVersion": 2, "namesStatus": "ok",
    });
    hold(&body.to_string());

    // At once: no pass has run since the list changed.
    assert_eq!(crate::tunnel_zone_certs::served_zones(), vec!["partner.example"]);
    assert_eq!(zone_certs::installed("globex.example"), None);
    assert_eq!(zone_certs::installed("initech.example"), None);
    for gone in ["alice.globex.example", "x.alice.globex.example", "alice.initech.example"] {
        assert_eq!(served_names(port, gone).await, None, "{gone} must not be served after its release");
    }
    assert!(served_names(port, "alice.partner.example").await.is_some());

    let steps = tokio::task::spawn_blocking(move || tick(t0 + 700, &fast(), &live)).await.unwrap();
    assert_eq!(steps.get("globex.example"), Some(&Step::Issued(zone_names("alice2.globex.example"))));
    assert_eq!(steps.get("initech.example"), None, "a zone gone from the list is not asked");
    assert_eq!(
        served_names(port, "alice2.globex.example").await,
        Some(zone_names("alice2.globex.example"))
    );
}

/// Off, shadow or no list: no pass asks the broker.
#[test]
fn nothing_is_asked_while_the_switch_is_off() {
    let r = rig(&["alice.partner.example"]);
    hold(&names_body(&[k2_core::hosts::PRIMARY_ZONE, "partner.example"], k2_core::hosts::PRIMARY_ZONE, 1));
    assert!(tick(now(), &fast(), &live).is_empty());
    assert!(r.stub.st().requests.is_empty());
}
