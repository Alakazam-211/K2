//! Autoconfig apply runs the same zone checks as POST /cli/dns/records/add
//! (0.47.1): a zone that is not bound here, not writable here, pending,
//! wound down or suspended refuses with records/add's own error, and no
//! record is posted.

use super::*;
use crate::dns::proxy::{fake_dns_api_calls, set_fake_dns_api, DnsHttpResponse, FakeDnsApiGuard};
use crate::mail::domains::tests::ZONE_FIXTURE;

const APEX: &str = "acme.dev";
const ZONE: &str = "zone-acme-autoconfig";

/// The fake k2.dev: the account's zones list holds `acme.dev` with
/// `zone_status`; a record POST answers 201.
fn fake_k2dev(zone_status: &'static str) -> FakeDnsApiGuard {
    set_fake_dns_api(move |method, path, _body| {
        if method == "GET" && path == "/api/dns/zones" {
            return Ok(DnsHttpResponse {
                status: 200,
                body: serde_json::json!({
                    "zones": [{ "id": ZONE, "domain": APEX, "status": zone_status }],
                    "capability": { "allowed": true }
                })
                .to_string(),
            });
        }
        if method == "POST" && path == format!("/api/dns/zones/{ZONE}/records") {
            return Ok(DnsHttpResponse { status: 201, body: r#"{"record":{"id":"r-new"}}"#.into() });
        }
        Err(format!("unexpected fake DNS API call {method} {path}"))
    })
}

fn bind(status: &str, dns_write: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::domains::upsert_binding_zone(
        &conn,
        APEX,
        &k2_core::domains::BoundZone {
            zone_id: Some(ZONE.into()),
            status: Some(status.into()),
            nameservers: vec!["ns1.k2.dev".into(), "ns2.k2.dev".into()],
            dns_write,
            auto_created: true,
        },
    )
    .expect("seed binding");
}

fn apply() -> CliResponse {
    let rows = autoconfig_rows(APEX, ZONE_FIXTURE, Some("mail.acme.dev"));
    assert!(rows.len() >= 3, "fixture rows: {rows:?}");
    let payload = show_payload(APEX, &rows, Some("mail.acme.dev"));
    plant_rows(APEX, &rows, payload)
}

fn code_of(resp: &CliResponse) -> String {
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json body");
    v.pointer("/error/code")
        .and_then(|c| c.as_str())
        .unwrap_or_else(|| panic!("no error.code: {}", resp.body))
        .to_string()
}

fn posts() -> usize {
    fake_dns_api_calls().iter().filter(|c| c.0 == "POST").count()
}

/// records/add's refusal (403 with `code`), and nothing posted.
fn assert_refused(resp: &CliResponse, code: &str) {
    assert_eq!(resp.status, "403 Forbidden", "{}", resp.body);
    assert_eq!(code_of(resp), code, "{}", resp.body);
    assert_eq!(posts(), 0, "no record posted: {:?}", fake_dns_api_calls());
}

#[test]
fn autoconfig_apply_on_a_zone_not_bound_here_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let _fake = fake_k2dev("active");
    let resp = apply();
    assert_refused(&resp, "dns_zone_not_attached");
    assert!(resp.body.contains("not attached to this server"), "{}", resp.body);
}

#[test]
fn autoconfig_apply_on_a_bound_zone_without_dns_writes_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    bind("active", false);
    let _fake = fake_k2dev("active");
    assert_refused(&apply(), "dns_zone_not_attached");
}

#[test]
fn autoconfig_apply_on_a_pending_zone_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    bind("pending_ns", false);
    let _fake = fake_k2dev("pending");
    let resp = apply();
    assert_refused(&resp, "zone_pending_ns");
    assert!(resp.body.contains("ns1.k2.dev"), "{}", resp.body);
    assert_eq!(
        fake_dns_api_calls(),
        vec![("GET".to_string(), "/api/dns/zones".to_string())],
        "the zones list is fetched once and reused for the pending re-check"
    );
}

#[test]
fn autoconfig_apply_on_a_wound_down_zone_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    bind("winddown", false);
    let _fake = fake_k2dev("winddown");
    let resp = apply();
    assert_refused(&resp, "zone_readonly");
    assert!(resp.body.contains(concat!("winddown on ", k2_core::box_zone!())), "{}", resp.body);
}

#[test]
fn autoconfig_apply_on_a_suspended_zone_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    bind("suspended", false);
    let _fake = fake_k2dev("suspended");
    let resp = apply();
    assert_refused(&resp, "zone_readonly");
    assert!(resp.body.contains(concat!("suspended on ", k2_core::box_zone!())), "{}", resp.body);
}

#[test]
fn autoconfig_apply_on_an_attached_writable_zone_plants_every_row() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    bind("active", true);
    let _fake = fake_k2dev("active");
    let rows = autoconfig_rows(APEX, ZONE_FIXTURE, Some("mail.acme.dev"));
    let resp = apply();
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
    assert_eq!(v["planted"], true, "{}", resp.body);
    assert_eq!(v["plantedRecords"].as_array().map(Vec::len), Some(rows.len()), "{}", resp.body);
    assert_eq!(posts(), rows.len(), "{:?}", fake_dns_api_calls());
}

#[test]
fn autoconfig_apply_on_a_zone_not_on_the_account_prints_without_posting() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let _fake = set_fake_dns_api(|method, path, _| {
        if method == "GET" && path == "/api/dns/zones" {
            return Ok(DnsHttpResponse { status: 200, body: r#"{"zones":[]}"#.into() });
        }
        Err(format!("unexpected fake DNS API call {method} {path}"))
    });
    let resp = apply();
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
    assert_eq!(v["planted"], false, "{}", resp.body);
    assert_eq!(posts(), 0);
}
