//! Which DNS zone a record id is in, for `POST /cli/dns/records/remove`.
//!
//! The k2.dev delete (`DELETE /api/dns/records/{id}`) names only the
//! record, so the remove route finds the record's zone first and runs the
//! same zone checks as records/add on it. Zones are read the way the
//! records list reads them (`GET /api/dns/zones/{id}`), and only zones
//! bound on this server are searched: a record in any other zone is not
//! this server's to remove.

use crate::cli_response::CliResponse;
use crate::dns::proxy::proxy_request;

/// The record ids in a `GET /api/dns/zones/{id}` reply (`records`, or
/// `zone.records`). A string or numeric id counts; anything else is skipped.
pub(crate) fn record_ids_in(body: &str) -> Result<Vec<String>, String> {
    let v: serde_json::Value =
        serde_json::from_str(body.trim()).map_err(|e| format!("zone records reply is not JSON ({e})"))?;
    let recs = v
        .get("records")
        .or_else(|| v.pointer("/zone/records"))
        .and_then(|x| x.as_array())
        .ok_or_else(|| "zone records reply has no `records` array".to_string())?;
    Ok(recs
        .iter()
        .filter_map(|r| match r.get("id")? {
            serde_json::Value::String(s) => Some(s.trim().to_string()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .filter(|s| !s.is_empty())
        .collect())
}

/// Does zone `zone_id` hold record `record_id`? `Err` = k2.dev could not
/// be asked or answered something unreadable (the caller refuses).
pub(crate) fn zone_holds_record(agent: Option<&str>, zone_id: &str, record_id: &str) -> Result<bool, String> {
    let path = format!("/api/dns/zones/{zone_id}");
    let resp = proxy_request("GET", &path, agent, None)?;
    if resp.status != 200 {
        return Err(format!("GET {path} answered HTTP {}", resp.status));
    }
    Ok(record_ids_in(&resp.body)?.iter().any(|id| id == record_id.trim()))
}

/// The zone bound on this server that holds `record_id`. Refuses with
/// `dns_zone_not_attached` (the records/add refusal) when no bound zone
/// holds it, and with 503 `proxy` when a bound zone could not be read and
/// the record was not found in the others.
pub(crate) fn zone_of_record(agent: Option<&str>, record_id: &str) -> Result<String, CliResponse> {
    let zone_ids: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let rows = k2_core::domains::list_bindings(&conn).map_err(|e| {
            error_response("500 Internal Server Error", "db", &e.to_string())
        })?;
        let mut ids: Vec<String> = rows
            .into_iter()
            .filter_map(|b| b.zone_id)
            .map(|z| z.trim().to_string())
            .filter(|z| !z.is_empty())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    };
    let mut unread = Vec::new();
    for zone_id in zone_ids {
        match zone_holds_record(agent, &zone_id, record_id) {
            Ok(true) => return Ok(zone_id),
            Ok(false) => {}
            Err(e) => unread.push(e),
        }
    }
    if !unread.is_empty() {
        return Err(error_response(
            "503 Service Unavailable",
            "proxy",
            &format!(
                "could not look up which DNS zone holds record '{record_id}': {}; nothing was removed — try again",
                unread.join("; ")
            ),
        ));
    }
    Err(error_response(
        "403 Forbidden",
        "dns_zone_not_attached",
        crate::dns::DNS_ZONE_NOT_ATTACHED_HINT,
    ))
}

fn error_response(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string(),
    }
}
