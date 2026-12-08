//! `POST /cli/dns/records/remove` runs the same zone checks as records/add
//! on the record's own zone (0.47.1): with only a record id the zone is
//! found first; a named zone must hold the record.

use super::*;
use crate::dns::proxy::{fake_dns_api_calls, set_fake_dns_api, DnsHttpResponse, FakeDnsApiGuard};
use crate::session_token::HookPrincipal;

const WS_ID: &str = "c7c7c7c7-c7c7-c7c7-c7c7-c7c7c7c7c7c7";
const WS_PATH: &str = "/tmp/k2-dns-remove-zone";
const RECORD: &str = "rec-target";

/// A zone on the account: its id, apex, k2.dev status, and record ids.
#[derive(Clone)]
struct Zone {
    id: &'static str,
    apex: &'static str,
    status: &'static str,
    records: &'static [&'static str],
}

/// The fake k2.dev: the zones list, each zone's records, and a DELETE of
/// any record answering 200. A zone id in `unreadable` answers 500.
fn fake_k2dev(zones: Vec<Zone>, unreadable: &'static [&'static str]) -> FakeDnsApiGuard {
    set_fake_dns_api(move |method, path, _body| {
        let ok = |body: serde_json::Value| Ok(DnsHttpResponse { status: 200, body: body.to_string() });
        if method == "GET" && path == "/api/dns/zones" {
            let list: Vec<_> = zones
                .iter()
                .map(|z| serde_json::json!({ "id": z.id, "domain": z.apex, "status": z.status }))
                .collect();
            return ok(serde_json::json!({ "zones": list, "capability": { "allowed": true } }));
        }
        if method == "GET" {
            if let Some(id) = path.strip_prefix("/api/dns/zones/") {
                if unreadable.iter().any(|u| *u == id) {
                    return Ok(DnsHttpResponse { status: 500, body: "{}".into() });
                }
                if let Some(z) = zones.iter().find(|z| z.id == id) {
                    let recs: Vec<_> = z
                        .records
                        .iter()
                        .map(|r| serde_json::json!({ "id": r, "type": "A", "name": "www", "content": "203.0.113.10", "managed_by": "user" }))
                        .collect();
                    return ok(serde_json::json!({ "zone": { "id": z.id, "domain": z.apex }, "records": recs }));
                }
            }
        }
        if method == "DELETE" && path.starts_with("/api/dns/records/") {
            return ok(serde_json::json!({ "ok": true }));
        }
        Err(format!("unexpected fake DNS API call {method} {path}"))
    })
}

fn bind(z: &Zone, status: &str, dns_write: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::domains::upsert_binding_zone(
        &conn,
        z.apex,
        &k2_core::domains::BoundZone {
            zone_id: Some(z.id.into()),
            status: Some(status.into()),
            nameservers: vec!["ns1.k2.dev".into(), "ns2.k2.dev".into()],
            dns_write,
            auto_created: true,
        },
    )
    .expect("seed binding");
}

/// A DNS-manage workspace's stamped params removing [`RECORD`] by id only.
fn remove_params() -> HashMap<String, String> {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name) VALUES (?1, ?2, ?3)",
            rusqlite::params![WS_ID, WS_PATH, "dns-remove-zone"],
        )
        .expect("seed project");
    }
    k2_core::workspace::settings::update_project_setting(WS_PATH, "dns_manage_enabled", "1")
        .expect("enable dns");
    let principal = HookPrincipal { workspace_uuid: WS_ID.to_string(), agent_address: "agent-rm".to_string() };
    let mut params = HashMap::new();
    crate::caller_workspace::stamp_principal(&mut params, &principal);
    params.insert("id".into(), RECORD.into());
    params
}

fn code_of(resp: &CliResponse) -> String {
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json body");
    v.pointer("/error/code")
        .and_then(|c| c.as_str())
        .unwrap_or_else(|| panic!("no error.code: {}", resp.body))
        .to_string()
}

fn deletes() -> Vec<String> {
    fake_dns_api_calls().into_iter().filter(|c| c.0 == "DELETE").map(|c| c.1).collect()
}

fn assert_refused(resp: &CliResponse, status: &str, code: &str) {
    assert_eq!(resp.status, status, "{}", resp.body);
    assert_eq!(code_of(resp), code, "{}", resp.body);
    assert!(deletes().is_empty(), "nothing removed: {:?}", fake_dns_api_calls());
}

const HERE: Zone = Zone { id: "zone-rm-here", apex: "rm-here.example", status: "active", records: &["rec-mine"] };
const ELSEWHERE: Zone = Zone { id: "zone-rm-elsewhere", apex: "rm-elsewhere.example", status: "active", records: &[RECORD] };

#[test]
fn id_only_remove_of_a_record_in_a_zone_not_bound_here_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let params = remove_params();
    bind(&HERE, "active", true);
    let _fake = fake_k2dev(vec![HERE, ELSEWHERE], &[]);
    let resp = handle_record_remove(&params);
    assert_refused(&resp, "403 Forbidden", "dns_zone_not_attached");
    assert!(
        !fake_dns_api_calls().iter().any(|c| c.1.contains(ELSEWHERE.id)),
        "only zones bound here are read: {:?}",
        fake_dns_api_calls()
    );
}

#[test]
fn id_only_remove_with_no_zone_bound_here_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let params = remove_params();
    let _fake = fake_k2dev(vec![ELSEWHERE], &[]);
    assert_refused(&handle_record_remove(&params), "403 Forbidden", "dns_zone_not_attached");
}

#[test]
fn id_only_remove_in_a_bound_zone_without_dns_writes_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let params = remove_params();
    bind(&ELSEWHERE, "active", false);
    let _fake = fake_k2dev(vec![ELSEWHERE], &[]);
    assert_refused(&handle_record_remove(&params), "403 Forbidden", "dns_zone_not_attached");
}

#[test]
fn id_only_remove_in_a_pending_zone_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let params = remove_params();
    let z = Zone { status: "pending", ..ELSEWHERE };
    bind(&z, "pending_ns", false);
    let _fake = fake_k2dev(vec![z], &[]);
    assert_refused(&handle_record_remove(&params), "403 Forbidden", "zone_pending_ns");
}

#[test]
fn id_only_remove_in_a_wound_down_zone_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let params = remove_params();
    let z = Zone { status: "winddown", ..ELSEWHERE };
    bind(&z, "winddown", false);
    let _fake = fake_k2dev(vec![z], &[]);
    assert_refused(&handle_record_remove(&params), "403 Forbidden", "zone_readonly");
}

#[test]
fn id_only_remove_in_a_suspended_zone_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let params = remove_params();
    let z = Zone { status: "suspended", ..ELSEWHERE };
    bind(&z, "suspended", false);
    let _fake = fake_k2dev(vec![z], &[]);
    assert_refused(&handle_record_remove(&params), "403 Forbidden", "zone_readonly");
}

#[test]
fn id_only_remove_when_a_bound_zone_cannot_be_read_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let params = remove_params();
    bind(&ELSEWHERE, "active", true);
    let _fake = fake_k2dev(vec![ELSEWHERE], &["zone-rm-elsewhere"]);
    assert_refused(&handle_record_remove(&params), "503 Service Unavailable", "proxy");
}

#[test]
fn id_only_remove_in_an_attached_writable_zone_proceeds() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let params = remove_params();
    bind(&HERE, "active", true);
    bind(&ELSEWHERE, "active", true);
    let _fake = fake_k2dev(vec![HERE, ELSEWHERE], &[]);
    let resp = handle_record_remove(&params);
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    assert_eq!(deletes(), vec![format!("/api/dns/records/{RECORD}")]);
}

#[test]
fn remove_naming_an_attached_zone_that_does_not_hold_the_record_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let mut params = remove_params();
    bind(&HERE, "active", true);
    let _fake = fake_k2dev(vec![HERE, ELSEWHERE], &[]);
    params.insert("zone".into(), HERE.id.into());
    assert_refused(&handle_record_remove(&params), "404 Not Found", "not_found");
}

#[test]
fn remove_naming_a_domain_resolves_the_domain_not_the_record_id() {
    let _db = k2_core::db::scoped_for_test();
    let _lock = crate::domains::bind::pending_rows_test_lock();
    let mut params = remove_params();
    bind(&ELSEWHERE, "active", true);
    let _fake = fake_k2dev(vec![ELSEWHERE], &[]);
    params.insert("domain".into(), ELSEWHERE.apex.into());
    let resp = handle_record_remove(&params);
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    assert_eq!(deletes(), vec![format!("/api/dns/records/{RECORD}")]);
}

#[test]
fn record_ids_in_reads_both_reply_shapes_and_refuses_junk() {
    use crate::dns::record_zone::record_ids_in;
    assert_eq!(record_ids_in(r#"{"records":[{"id":"a"},{"id":7},{"name":"x"}]}"#).expect("flat"), vec!["a", "7"]);
    assert_eq!(record_ids_in(r#"{"zone":{"records":[{"id":"b"}]}}"#).expect("nested"), vec!["b"]);
    assert!(record_ids_in("<html>").is_err());
    assert!(record_ids_in(r#"{"zone":{}}"#).is_err());
}
