//! The renewer against a stub cert broker that speaks the merged broker's
//! wire: one `/cert` POST per zone with `names` (the CSR's SANs, primary
//! first; no zone field, all SANs in one zone), 200 `{cert, names,
//! namesVersion}`, 409 `names_refused` `{error, detail, names, missing,
//! namesVersion}` with each reason's `retryAfter`, and revoke by serial when
//! the control plane releases a name. The stub lives here, in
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
    /// Names refused with a reason (its `retryAfter` is the broker's), until
    /// cleared.
    refuse: BTreeMap<String, String>,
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

/// The broker's `retryAfter` for a retried reason (none for the others).
fn retry_after_of(reason: &str) -> Option<u64> {
    match reason {
        "pending_dns" => Some(60),
        "rate_limited" => Some(3600),
        "challenge_failed" => Some(300),
        "timeout" => Some(30),
        _ => None,
    }
}

/// The merged wire: `names` must be the CSR's SANs, primary first, all in
/// one zone; every SAN is checked first; any refused is a 409
/// `names_refused` with what would issue and why not, nothing issued; else
/// the full chain as `cert`, its names and the version.
fn answer(st: &Mutex<StubState>, ca: &TestCa, req: &serde_json::Value) -> (u16, String) {
    let mut s = st.lock().unwrap();
    s.requests.push(req.clone());
    if req["token"] != TOKEN {
        return (401, r#"{"error":"invalid_token","detail":"stub"}"#.into());
    }
    if let Some(zone) = req.get("zone") {
        return answer_pair(&mut s, ca, req, zone.as_str().unwrap_or(""));
    }
    let (cn, sans, pk) = TestCa::read_csr(req["csr"].as_str().unwrap_or(""));
    // The broker refuses a platform zone on the label-zone path.
    if sans.iter().any(|n| PLATFORM.iter().any(|z| n.ends_with(&format!(".{z}")))) {
        return (400, r#"{"error":"bad_zone","detail":"a platform zone takes the pair request"}"#.into());
    }
    if req["names"] != serde_json::json!(sans) || sans.first() != Some(&cn) {
        return (403, r#"{"error":"san_mismatch","detail":"names must be the CSR's SANs, primary first"}"#.into());
    }
    let zone_of = |n: &str| n.trim_start_matches("*.").splitn(2, '.').nth(1).unwrap_or("").to_string();
    if sans.iter().any(|n| zone_of(n) != zone_of(&cn)) {
        return (403, r#"{"error":"san_mismatch","detail":"one zone per request"}"#.into());
    }
    let mut missing = Vec::new();
    for n in &sans {
        if let Some(reason) = s.refuse.get(n) {
            let mut m = serde_json::json!({ "name": n, "reason": reason });
            if let Some(a) = retry_after_of(reason) {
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
        let mut v = serde_json::json!({
            "error": "names_refused",
            "detail": "some names cannot be issued",
            "names": would,
            "missing": missing,
            "namesVersion": s.names_version,
        });
        if let Some(k) = key {
            v["key"] = serde_json::json!(k);
        }
        return (409, v.to_string());
    }
    let serial = s.issued.len() as u64 + 1000;
    let chain = ca.sign_valid(&sans, pk, s.valid.0, s.valid.1, serial);
    s.issued.push((serial, sans.clone()));
    let mut v = serde_json::json!({ "cert": chain, "names": sans, "namesVersion": s.names_version });
    if let Some(k) = key {
        v["privateKey"] = serde_json::json!(k);
    }
    (200, v.to_string())
}

/// The broker's platform zones.
const PLATFORM: [&str; 2] = ["k2.dev", "k5.dev"];

/// The legacy pair request with `zone` set (k2-connect "Platform zones"):
/// `{csr, subdomain, token, zone}` only (no `names`, `namesVersion` or
/// `mode`), the zone a platform zone, the CSR exactly `<subdomain>.<zone>`
/// and its wildcard (CN the name); 200 `{cert}`, else a closed code.
fn answer_pair(s: &mut StubState, ca: &TestCa, req: &serde_json::Value, zone: &str) -> (u16, String) {
    if ["names", "namesVersion", "mode"].iter().any(|k| req.get(*k).is_some()) {
        return (400, r#"{"error":"bad_request","detail":"names are not allowed with a platform zone"}"#.into());
    }
    if !PLATFORM.contains(&zone) {
        return (400, r#"{"error":"zone_not_platform","detail":"stub"}"#.into());
    }
    let sub = req["subdomain"].as_str().unwrap_or("");
    let (cn, sans, pk) = TestCa::read_csr(req["csr"].as_str().unwrap_or(""));
    let pair = vec![format!("{sub}.{zone}"), format!("*.{sub}.{zone}")];
    if cn != pair[0] || sans != pair {
        return (403, r#"{"error":"san_mismatch","detail":"exactly the pair"}"#.into());
    }
    if !s.assigned.contains(&pair[0]) {
        return (403, r#"{"error":"zone_not_listed","detail":"stub"}"#.into());
    }
    let serial = s.issued.len() as u64 + 1000;
    let chain = ca.sign_valid(&sans, pk, s.valid.0, s.valid.1, serial);
    s.issued.push((serial, sans));
    (200, serde_json::json!({ "cert": chain }).to_string())
}

fn zone_names(fqdn: &str) -> Vec<String> {
    vec![fqdn.to_string(), format!("*.{fqdn}")]
}

fn fast() -> Schedule {
    Schedule {
        check_every: Duration::from_secs(600),
        debounce: Duration::from_secs(600),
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

/// Two zones, one box key: each zone is asked once (zone, label, version,
/// token; CN and SANs its own), each is served, and a second pass asks
/// nothing.
#[test]
fn each_zone_is_asked_once_and_served() {
    let r = rig(&["alice.partner.example", "alice.globex.example"]);
    hold(&names_body(&["partner.example", "globex.example"], "partner.example", 1));
    let steps = tick(now(), &fast());
    assert_eq!(steps["partner.example"], Step::Issued(zone_names("alice.partner.example")));
    assert_eq!(steps["globex.example"], Step::Issued(zone_names("alice.globex.example")));
    assert_eq!(crate::tunnel_zone_certs::served_zones(), vec!["globex.example", "partner.example"]);
    {
        let s = r.stub.st();
        assert_eq!(s.requests.len(), 2);
        let mut keys = BTreeSet::new();
        for req in &s.requests {
            assert!(req.get("zone").is_none(), "no zone field: {req}");
            let primary = req["names"][0].as_str().unwrap();
            let zone = primary.strip_prefix("alice.").unwrap();
            assert_eq!(req["subdomain"], "alice");
            assert_eq!(req["namesVersion"], 1);
            let (cn, sans, pk) = TestCa::read_csr(req["csr"].as_str().unwrap());
            assert_eq!(cn, format!("alice.{zone}"));
            assert_eq!(sans, zone_names(&format!("alice.{zone}")));
            keys.insert(pk);
        }
        assert_eq!(keys.len(), 1, "every zone's CSR is from the one box key");
    }
    let again = tick(now(), &fast());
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
    let steps = tick(now(), &fast());
    assert_eq!(steps["partner.example"], Step::Issued(vec!["alice.partner.example".to_string()]));
    let asked: Vec<Vec<String>> =
        r.stub.st().requests.iter().map(|q| TestCa::read_csr(q["csr"].as_str().unwrap()).1).collect();
    assert_eq!(asked, vec![zone_names("alice.partner.example"), vec!["alice.partner.example".to_string()]]);
    assert_eq!(tick(now() + 86_400, &fast())["partner.example"], Step::Blocked);
    assert_eq!(r.stub.st().requests.len(), 2);
    crate::tunnel_zone_certs::reset_for_test();
    assert_eq!(crate::tunnel_zone_certs::load_installed(), vec!["partner.example"]);
}

/// `retryAfter` is honoured (the broker's 60 for `pending_dns`): nothing
/// is asked before it, and the zone is asked again after it. The box does
/// no DNS check of its own.
#[test]
fn retry_after_is_honoured() {
    let r = rig(&["alice.partner.example"]);
    r.stub.st().refuse.insert("alice.partner.example".into(), "pending_dns".into());
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(&tick(t0, &fast())["partner.example"], Step::Refused(m) if m[0].reason == zone_broker::Reason::PendingDns && m[0].retry_after == Some(60)));
    assert_eq!(tick(t0 + 59, &fast())["partner.example"], Step::Waiting("retry"));
    assert_eq!(r.stub.st().requests.len(), 1);
    r.stub.st().refuse.clear();
    assert_eq!(tick(t0 + 61, &fast())["partner.example"], Step::Issued(zone_names("alice.partner.example")));
    assert_eq!(r.stub.st().requests.len(), 2);
}

/// Each retried reason waits the broker's `retryAfter` (pending_dns 60,
/// rate_limited 3600, challenge_failed 300, timeout 30); each reason that
/// is not retried leaves the zone without another request.
#[test]
fn each_reason_waits_its_retry_after_or_stops() {
    for (reason, wait) in [("pending_dns", Some(60)), ("rate_limited", Some(3600)), ("challenge_failed", Some(300)), ("timeout", Some(30)), ("not_assigned", None), ("zone_not_delegated", None), ("caa_forbidden", None), ("tier_required", None)] {
        let r = rig(&["alice.partner.example"]);
        r.stub.st().refuse.insert("alice.partner.example".into(), reason.into());
        hold(&names_body(&["partner.example"], "partner.example", 1));
        let t0 = now();
        assert!(matches!(&tick(t0, &fast())["partner.example"], Step::Refused(m) if m[0].retry_after == wait), "{reason}");
        match wait {
            Some(w) => {
                assert_eq!(tick(t0 + w as i64 - 1, &fast())["partner.example"], Step::Waiting("retry"), "{reason}");
                assert!(matches!(tick(t0 + w as i64 + 1, &fast())["partner.example"], Step::Refused(_)), "{reason}");
                assert_eq!(r.stub.st().requests.len(), 2, "{reason}");
            }
            None => {
                assert_eq!(tick(t0 + 86_400, &fast())["partner.example"], Step::Blocked, "{reason}");
                assert_eq!(r.stub.st().requests.len(), 1, "{reason}: never asked again");
            }
        }
        drop(r);
    }
}

/// A retried reason that somehow comes without `retryAfter` waits the
/// box's own 60 s.
#[test]
fn a_retried_reason_without_retry_after_waits_sixty_seconds() {
    let missing = vec![zone_broker::Missing { name: "a".into(), reason: zone_broker::Reason::Timeout, retry_after: None }];
    let mut st = ZoneState::default();
    plan_retry(&mut st, &missing, 1, 1000, &fast());
    assert_eq!(st.next_try, 1060);
    assert_eq!(st.blocked_at, None);
}

/// A reason outside the closed set: no retry, and the zone stops until the
/// list changes; the box asks nothing more, not even the re-ask.
#[test]
fn a_reason_outside_the_set_stops_the_zone() {
    let r = rig(&["alice.partner.example"]);
    r.stub.st().refuse.insert("*.alice.partner.example".into(), "moon_phase".into());
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(&tick(t0, &fast())["partner.example"], Step::Refused(m) if m[0].reason == zone_broker::Reason::Other("moon_phase".into())));
    assert_eq!(tick(t0 + 86_400, &fast())["partner.example"], Step::Blocked);
    assert_eq!(r.stub.st().requests.len(), 1);
}

/// The 409 is `names_refused` with its version, and a 200 carries `cert`
/// and no `missing`, as the stub (the merged broker's wire) answers.
#[test]
fn the_stub_speaks_the_merged_wire() {
    let r = rig(&["alice.partner.example"]);
    hold(&names_body(&["partner.example"], "partner.example", 1));
    assert!(matches!(tick(now(), &fast())["partner.example"], Step::Issued(_)));
    let req = r.stub.st().requests[0].clone();
    assert!(req.get("zone").is_none(), "{req}");
    assert_eq!(req["names"], serde_json::json!(zone_names("alice.partner.example")));
    let ca = TestCa::new();
    let (status, body) = answer(&r.stub.state, &ca, &req);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(status, 200);
    assert!(v["cert"].as_str().is_some_and(|c| c.contains("BEGIN CERTIFICATE")) && v.get("missing").is_none() && v.get("chain").is_none(), "{v}");
    r.stub.st().refuse.insert("*.alice.partner.example".into(), "not_assigned".into());
    let (status, body) = answer(&r.stub.state, &ca, &req);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(status, 409);
    assert_eq!(v["error"], "names_refused");
    assert_eq!(v["names"], serde_json::json!(["alice.partner.example"]));
    assert_eq!(v["missing"][0]["reason"], "not_assigned");
    assert!(v["missing"][0].get("retryAfter").is_none());
    assert_eq!(v["namesVersion"], 1);
}

/// `challenge_failed` is retried once after its 300 s, then left until the
/// list changes; a new version asks again.
#[test]
fn challenge_failed_is_retried_once_then_left() {
    let r = rig(&["alice.partner.example"]);
    r.stub.st().refuse.insert("alice.partner.example".into(), "challenge_failed".into());
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(tick(t0, &fast())["partner.example"], Step::Refused(_)));
    assert_eq!(tick(t0 + 299, &fast())["partner.example"], Step::Waiting("retry"));
    assert!(matches!(tick(t0 + 301, &fast())["partner.example"], Step::Refused(_)));
    assert_eq!(tick(t0 + 100_000, &fast())["partner.example"], Step::Blocked);
    assert_eq!(r.stub.st().requests.len(), 2);
    r.stub.st().refuse.clear();
    hold(&names_body(&["partner.example"], "partner.example", 2));
    reset_debounce();
    assert_eq!(tick(t0 + 100_001, &fast())["partner.example"], Step::Issued(zone_names("alice.partner.example")));
}

/// F1: the wildcard refused with a retried reason, the name issued alone.
/// Each retry asks again for the full set, and while the broker still
/// refuses the wildcard the box takes no fresh chain for the name it holds:
/// the stub issues once until the wildcard can be issued too.
#[test]
fn retries_never_reissue_the_names_already_held() {
    let r = rig(&["alice.partner.example"]);
    r.stub.st().refuse.insert("*.alice.partner.example".into(), "pending_dns".into());
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert_eq!(tick(t0, &fast())["partner.example"], Step::Issued(vec!["alice.partner.example".to_string()]));
    assert_eq!(r.stub.st().issued.len(), 1);
    for i in 1..=3 {
        assert!(matches!(tick(t0 + 61 * i, &fast())["partner.example"], Step::Refused(_)), "retry {i}");
    }
    assert_eq!(r.stub.st().requests.len(), 2 + 3, "one 409 per retry, no re-ask");
    assert_eq!(r.stub.st().issued.len(), 1, "no fresh chain for the name already held");
    r.stub.st().refuse.clear();
    assert_eq!(tick(t0 + 61 * 4, &fast())["partner.example"], Step::Issued(zone_names("alice.partner.example")));
    assert_eq!(r.stub.st().issued.len(), 2);
}

/// F2: a chain due for renewal and a reason that is not retried: the box
/// does not ask again for a day (nor every check), then asks once more.
#[test]
fn a_not_retried_reason_holds_off_the_renewal_for_a_day() {
    let r = rig(&["alice.partner.example"]);
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(tick(t0, &fast())["partner.example"], Step::Issued(_)));
    r.stub.st().refuse.insert("alice.partner.example".into(), "tier_required".into());
    let due = t0 + 61 * 86_400;
    assert!(matches!(tick(due, &fast())["partner.example"], Step::Refused(_)));
    assert_eq!(r.stub.st().requests.len(), 2);
    for later in [600, 3600, 86_000] {
        assert_eq!(tick(due + later, &fast())["partner.example"], Step::Waiting("retry"), "+{later}s");
    }
    assert_eq!(r.stub.st().requests.len(), 2, "not asked again within the day");
    assert!(matches!(tick(due + NOT_RETRIED_FLOOR + 1, &fast())["partner.example"], Step::Refused(_)));
    assert_eq!(r.stub.st().requests.len(), 3);
}

/// Note 1: a `retryAfter` under 30 s is raised to 30.
#[test]
fn a_short_retry_after_is_raised_to_thirty_seconds() {
    let missing = vec![zone_broker::Missing { name: "a".into(), reason: zone_broker::Reason::Timeout, retry_after: Some(1) }];
    let mut st = ZoneState::default();
    plan_retry(&mut st, &missing, 1, 1000, &fast());
    assert_eq!(st.next_try, 1030);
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
    let step = tick(now(), &fast());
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
    assert!(matches!(tick(t0, &fast())["partner.example"], Step::Issued(_)));
    hold(&names_body(&["partner.example"], "partner.example", 2));
    reset_debounce();
    assert_eq!(tick(t0 + 30 * 86_400, &fast())["partner.example"], Step::Fresh);
    assert_eq!(zone_broker::read_meta("partner.example").map(|m| m.names_version), Some(2));
    assert_eq!(r.stub.st().requests.len(), 1);
    assert!(matches!(tick(t0 + 61 * 86_400, &fast())["partner.example"], Step::Issued(_)));
    assert_eq!(r.stub.st().requests.len(), 2);
}

/// A new zone in the list waits out the debounce, then is asked.
#[test]
fn a_new_zone_waits_for_the_debounce() {
    let r = rig(&["alice.partner.example", "alice.globex.example"]);
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let t0 = now();
    assert!(matches!(tick(t0, &fast())["partner.example"], Step::Issued(_)));
    hold(&names_body(&["partner.example", "globex.example"], "partner.example", 2));
    assert_eq!(tick(t0 + 10, &fast())["globex.example"], Step::Waiting("debounce"));
    assert_eq!(r.stub.st().requests.len(), 1);
    assert!(matches!(tick(t0 + 700, &fast())["globex.example"], Step::Issued(_)));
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
    let steps = tokio::task::spawn_blocking(move || tick(t0, &fast())).await.unwrap();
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

    let steps = tokio::task::spawn_blocking(move || tick(t0 + 700, &fast())).await.unwrap();
    assert_eq!(steps.get("globex.example"), Some(&Step::Issued(zone_names("alice2.globex.example"))));
    assert_eq!(steps.get("initech.example"), None, "a zone gone from the list is not asked");
    assert_eq!(
        served_names(port, "alice2.globex.example").await,
        Some(zone_names("alice2.globex.example"))
    );
}

/// Pair the temp box with the names switch on and hold `body` (a k2.dev
/// box's list, whose switch is not on by itself in brand k2).
fn hold_on(body: &str) {
    let cfg = k2_core::tunnel::config::TunnelConfig {
        token: TOKEN.to_string(),
        subdomain: "alice".to_string(),
        names_mode: Some("on".to_string()),
        ..Default::default()
    };
    k2_core::tunnel::config::save(&cfg).expect("save tunnel.json");
    let cfg = k2_core::tunnel::config::load().expect("load tunnel.json");
    assert_eq!(names::mode_for(&cfg), Mode::On);
    assert_eq!(names::apply_json_for_test(body, &cfg), names::ApplyOutcome::Replaced);
}

/// The field case (12-09): a k2.dev box whose list also holds its k5.dev
/// name and a partner's. k2.dev stays the legacy certificate's (never asked
/// here); k5.dev is asked through the platform pair (`zone=k5.dev`, its two
/// names, no `names`), the partner's zone through the label-zone request;
/// both are served, k5.dev's through the listener by SNI; and at 2/3 of its
/// lifetime k5.dev's chain is renewed through the pair again.
#[tokio::test]
async fn the_k5_dev_name_is_asked_through_the_pair_served_and_renewed() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    if !k2_core::brand::IS_OURS {
        assert!(!k2_core::hosts::is_platform_zone("k5.dev"), "a brand that isn't ours has no platform zones");
        return;
    }
    let r = rig(&["alice.k5.dev", "alice.partner.example"]);
    hold_on(&names_body(&["k2.dev", "k5.dev", "partner.example"], "k2.dev", 1));
    let t0 = now();
    let steps = tokio::task::spawn_blocking(move || tick(t0, &fast())).await.unwrap();
    assert_eq!(steps.get("k2.dev"), None, "the legacy zone is never asked here");
    assert_eq!(steps["k5.dev"], Step::Issued(zone_names("alice.k5.dev")));
    assert_eq!(steps["partner.example"], Step::Issued(zone_names("alice.partner.example")));
    assert_eq!(crate::tunnel_zone_certs::served_zones(), vec!["k5.dev", "partner.example"]);
    {
        let s = r.stub.st();
        assert_eq!(s.requests.len(), 2, "{:?}", s.requests);
        let k5: Vec<&serde_json::Value> = s.requests.iter().filter(|q| q.get("zone").is_some()).collect();
        assert_eq!(k5.len(), 1);
        assert_eq!(k5[0]["zone"], "k5.dev");
        assert_eq!(k5[0]["subdomain"], "alice");
        assert!(k5[0].get("names").is_none() && k5[0].get("namesVersion").is_none(), "{}", k5[0]);
        let (cn, sans, _) = TestCa::read_csr(k5[0]["csr"].as_str().unwrap());
        assert_eq!((cn.as_str(), sans), ("alice.k5.dev", zone_names("alice.k5.dev")));
        for q in s.requests.iter().filter(|q| q.get("names").is_some()) {
            assert!(
                !q["names"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().ends_with(".k5.dev")),
                "k5.dev never reaches the label-zone request: {q}"
            );
        }
    }

    // Served by SNI through the real listener.
    let shared = Arc::new(arc_swap::ArcSwap::from_pointee(
        crate::tunnel_tls_listener::e2e_server_config_for(None).expect("config"),
    ));
    let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    let closed = k2_core::test_env::ClosedPort::new();
    let http_port = closed.port();
    tokio::spawn(async move { crate::tunnel_tls_listener::accept_loop(Arc::new(l), shared, http_port).await });
    assert_eq!(served_names(port, "alice.k5.dev").await, Some(zone_names("alice.k5.dev")));
    assert_eq!(served_names(port, "x.alice.k5.dev").await, Some(zone_names("alice.k5.dev")));

    // Fresh: nothing asked. Due at 2/3: k5.dev renewed through the pair.
    let again = tokio::task::spawn_blocking(move || tick(t0 + 30 * 86_400, &fast())).await.unwrap();
    assert!(again.values().all(|s| *s == Step::Fresh), "{again:?}");
    assert_eq!(r.stub.st().requests.len(), 2);
    let first = zone_certs::installed("k5.dev").expect("k5.dev's chain");
    let due = tokio::task::spawn_blocking(move || tick(t0 + 61 * 86_400, &fast())).await.unwrap();
    assert_eq!(due["k5.dev"], Step::Issued(zone_names("alice.k5.dev")));
    let s = r.stub.st();
    let pair_asks = s.requests.iter().filter(|q| q["zone"] == "k5.dev").count();
    assert_eq!(pair_asks, 2, "renewed through the pair: {:?}", s.requests);
    assert_ne!(zone_certs::installed("k5.dev").expect("renewed chain"), first, "the renewed chain replaced it");
}

/// A refusal of the pair is the broker's closed code; the zone is retried
/// after the box's backoff, and nothing is served for it.
#[test]
fn a_refused_pair_is_failed_with_its_code_and_retried() {
    if !k2_core::brand::IS_OURS {
        assert!(!k2_core::hosts::is_platform_zone("k5.dev"));
        return;
    }
    let r = rig(&[]);
    hold_on(&names_body(&["k2.dev", "k5.dev"], "k2.dev", 1));
    let t0 = now();
    let steps = tick(t0, &fast());
    assert!(matches!(&steps["k5.dev"], Step::Failed(e) if e.contains("zone_not_listed")), "{steps:?}");
    assert!(crate::tunnel_zone_certs::served_zones().is_empty());
    assert_eq!(tick(t0 + 30, &fast())["k5.dev"], Step::Waiting("retry"));
    r.stub.st().assigned.extend(zone_names("alice.k5.dev"));
    assert_eq!(tick(t0 + 61, &fast())["k5.dev"], Step::Issued(zone_names("alice.k5.dev")));
    assert_eq!(r.stub.st().requests.len(), 2);
}

/// Off, shadow or no list: no pass asks the broker.
#[test]
fn nothing_is_asked_while_the_switch_is_off() {
    let r = rig(&["alice.partner.example"]);
    hold(&names_body(&[k2_core::hosts::PRIMARY_ZONE, "partner.example"], k2_core::hosts::PRIMARY_ZONE, 1));
    assert!(tick(now(), &fast()).is_empty());
    assert!(r.stub.st().requests.is_empty());
}
