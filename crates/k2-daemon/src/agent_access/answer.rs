//! The phone's answer to a `k2.agent.access` request (`POST
//! /cli/approve/answer`, routed here by kind). The daemon is the relying
//! party, so it verifies the approval itself before anything changes:
//!
//! 1. the request is one this daemon issued from `request-on` (a payload of
//!    this kind from anywhere else changes nothing);
//! 2. the ES256 signature over the exact stored bytes, with the stored SPKI
//!    of the person's Face ID key from that phone (k2-approve's `verify`:
//!    the key is in approver_keys, the person is the approver, the kind and
//!    rp are ours, the check is biometric, not expired, the nonce is the
//!    one issued);
//! 3. the signed `server_id` is this server's, and the signed switch is the
//!    request's.
//!
//! THEN, in one critical section ([`APPLY`]): the request is still
//! waiting, the person's role, the owner rules and the desktop-only set are
//! checked again, the nonce is burned, the carrier's row turns approved,
//! and the switch is written through the same handlers as `/set`. Two
//! answers can never both apply. A decline or an expiry changes nothing.

use k2_approve::payload::{BodyValue, AGENT_ACCESS_KIND};
use k2_approve::{Check, Environment, View};
use k2_core::approve_requests::{self as carrier, codes, Answer, Answered, ApprovalRequest};
use k2_core::approver_keys::{self as store, state, OnRequest};
use serde_json::{json, Map, Value};

use super::refuse;
use crate::cli_response::CliResponse;
use crate::permission::actions::Answerer;

/// The apply's critical section: one signed ON at a time.
static APPLY: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) const NOT_OURS: &str = "approval_kind_reserved";
pub(crate) const WRONG_SERVER: &str = "approval_wrong_server";

fn s<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    m.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty())
}

/// From `approve::routes::answer`: `req` is the asked person's own request.
pub(crate) fn answer(login: &str, person_id: &str, req: &ApprovalRequest, b: &Map<String, Value>) -> CliResponse {
    let server_id = match k2_core::federation::identity::server_id() {
        Ok(id) => id,
        Err(e) => return refuse(503, "server_identity_unavailable", e),
    };
    answer_at(login, person_id, req, b, &server_id, k2_core::overlay::now_secs())
}

fn finish_carrier_side(r: &ApprovalRequest) {
    crate::approve::card::close(r);
    crate::approve::wait::notify();
}

/// [`answer`] with this server's id and the clock given (tests).
pub(crate) fn answer_at(login: &str, person_id: &str, req: &ApprovalRequest, b: &Map<String, Value>, server_id: &str, now: i64) -> CliResponse {
    let on = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get_request(&conn, &req.id)
    };
    let on = match on {
        Ok(Some(on)) if on.person_id == person_id => on,
        Ok(_) => return refuse(409, NOT_OURS, "this approval's kind (k2.agent.access) is this server's own; only a request it issued from request-on is answered here"),
        Err(e) => return refuse(500, "approver_store", e),
    };
    let device = s(b, "device").map(|d| d.chars().filter(|c| !c.is_control()).take(80).collect::<String>());
    let who = Answered { by: login.to_string(), via: "phone".into(), device: device.clone() };
    // Past answer_by: it expires, nothing changes.
    if now >= req.answer_by {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = carrier::expire_due(&conn, now);
        let _ = store::finish_request(&conn, &on.request_id, state::EXPIRED, None, now);
        return refuse(409, codes::EXPIRED, format!("approval {} expired before it was answered; nothing changed", req.id));
    }
    match s(b, "decision") {
        Some("decline") => {
            let done = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let r = carrier::answer(&conn, &req.id, &Answer::Decline, &who, now);
                if r.is_ok() {
                    let _ = store::finish_request(&conn, &on.request_id, state::DECLINED, None, now);
                }
                r
            };
            return match done {
                Ok(r) => {
                    finish_carrier_side(&r);
                    audit(login, &on, device.as_deref(), None, "declined");
                    CliResponse::ok_json(json!({ "ok": true, "id": r.id, "state": r.state.as_str(), "applied": false }).to_string())
                }
                Err(e) => refuse(409, e.code, e.message),
            };
        }
        Some("approve") => {}
        _ => return refuse(400, "bad_request", "decision is approve or decline"),
    }
    let text = match b.get("record") {
        Some(Value::String(t)) => t.clone(),
        Some(v @ Value::Object(_)) => v.to_string(),
        _ => return refuse(400, "approval_bad_record", "an approval carries the device's record: {\"v\":1,\"payload_b64\":…,\"key_id\":…,\"alg\":…,\"sig_b64\":…}"),
    };
    // ── the critical section: verify, re-check, burn, write, one at a
    // time, on a clock read after the lock (an answer that waited here
    // past answer_by is late). ──
    let _held = APPLY.lock().unwrap_or_else(|p| p.into_inner());
    let now = now.max(k2_core::overlay::now_secs());
    let verified = match verify(&on, req, text.as_bytes(), server_id, now) {
        Ok(v) => v,
        Err(r) => {
            drop(_held);
            audit(login, &on, device.as_deref(), None, &format!("refused:{}", r.status));
            return r;
        }
    };
    let r = apply(login, &on, req, &text, &verified, &who, now);
    drop(_held);
    let outcome = if r.status.starts_with("200") { "applied".to_string() } else { format!("refused:{}", r.status) };
    audit(login, &on, device.as_deref(), Some(&verified.key_id), &outcome);
    if r.status.starts_with("200") {
        notify_owner(login, &on, device.as_deref());
    }
    r
}

/// Step 2 and 3 of the module doc. `Err` is the refusal to send.
pub(crate) fn verify(on: &OnRequest, req: &ApprovalRequest, record: &[u8], server_id: &str, now: i64) -> Result<k2_approve::verify::Verified, CliResponse> {
    let keys = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::prune(&conn).and_then(|_| store::biometric_keys(&conn, &on.person_id, &on.device_id))
    }
    .map_err(|e| refuse(500, "approver_store", e))?;
    let mut trusted = Vec::new();
    for k in &keys {
        let key = k2_approve::keys::parse_spki(&k.spki).map_err(|e| refuse(500, "approver_store", format!("stored key {}: {e}", k.key_id)))?;
        trusted.push(k2_approve::keys::TrustedKey {
            name: k.key_id[..12].to_string(),
            person: on.person_login.clone(),
            check: Check::Biometric,
            view: View::Device,
            attest: Environment::parse(&k.attest_env),
            key,
            key_id: k.key_id.clone(),
        });
    }
    let require = k2_approve::verify::Require {
        rp: Some(&req.rp),
        kind: Some(AGENT_ACCESS_KIND),
        check: Check::Biometric,
        view: View::Device,
        // Release servers take only production App Attest keys; a debug
        // build (tests, Xcode builds of the phone app) takes development.
        attest: if cfg!(debug_assertions) { None } else { Some(Environment::Production) },
        now,
        stored_payload: Some(&req.payload),
        nonce: Some(&on.nonce),
    };
    let v = k2_approve::verify::verify(record, &trusted, &require)
        .map_err(|e| refuse(403, &format!("approval_{}", e.code.as_str()), format!("the approval is refused: {}; nothing changed", e.detail)))?;
    let body = |f: &str| match v.payload.body_field(f) {
        Some(BodyValue::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    if body("server_id") != Some(server_id) {
        return Err(refuse(403, WRONG_SERVER, "the approval was made for another server; nothing changed"));
    }
    if body("toggle") != Some(on.toggle.as_str()) || body("core") != on.core.as_deref() {
        return Err(refuse(403, "approval_payload_mismatch", "the signed switch is not the one this request asked for; nothing changed"));
    }
    Ok(v)
}

/// Inside [`APPLY`]: re-check, burn, mark approved, write. Callers hold
/// [`APPLY`] (tests call it after [`verify`] to reach the re-check).
pub(crate) fn apply(login: &str, on: &OnRequest, req: &ApprovalRequest, record: &str, v: &k2_approve::verify::Verified, who: &Answered, now: i64) -> CliResponse {
    let db = k2_core::db::shared();
    let still_waiting = {
        let conn = db.lock();
        store::get_request(&conn, &on.request_id).map(|r| r.is_some_and(|r| r.state == state::WAITING))
    };
    match still_waiting {
        Ok(true) => {}
        Ok(false) => return refuse(409, codes::NOT_WAITING, format!("approval {} was already answered", req.id)),
        Err(e) => return refuse(500, "approver_store", e),
    }
    let Some(ws) = crate::sidecar_routes::workspace_by_id(&on.workspace_id) else {
        let conn = db.lock();
        let _ = store::finish_request(&conn, &on.request_id, state::REFUSED, Some(&v.key_id), now);
        return refuse(404, "workspace_not_found", "the agent is gone; nothing changed");
    };
    let refused = |r: CliResponse| {
        let conn = db.lock();
        let _ = store::finish_request(&conn, &on.request_id, state::REFUSED, Some(&v.key_id), now);
        let _ = carrier::cancel(&conn, &req.id, &req.workspace_id, now);
        r
    };
    // The answer's own time, the key and the phone, again inside the lock.
    if now >= req.answer_by {
        return refused(refuse(409, codes::EXPIRED, format!("approval {} expired before it was answered; nothing changed", req.id)));
    }
    let key_live = {
        let conn = db.lock();
        store::prune(&conn).and_then(|_| store::biometric_keys(&conn, &on.person_id, &on.device_id))
    };
    match key_live {
        Ok(keys) if keys.iter().any(|k| k.key_id == v.key_id) => {}
        Ok(_) => return refused(refuse(403, "approval_unknown_key", "that phone's key is no longer enrolled (removed, or the phone unpaired); nothing changed")),
        Err(e) => return refuse(500, "approver_store", e),
    }
    if let Err(r) = super::request_on::may_turn_on(login, &on.toggle) {
        return refused(r);
    }
    // The loosening gate, with the verified approval as its proof.
    let phone = super::Phone { username: login.to_string(), session_id: String::new(), device_id: on.device_id.clone() };
    let act = super::presence::Loosening::new(&on.workspace_id, &on.toggle, on.core.as_deref());
    let proof = super::presence::Proof::Signed(super::presence::SignedApproval::after_verify(v));
    if let Err(r) = super::presence::require_for_loosening(&super::presence::Credential::Phone(phone), &act, proof) {
        return refused(r);
    }
    {
        let conn = db.lock();
        match store::burn_nonce(&conn, &on.nonce, &on.request_id, now) {
            Ok(true) => {}
            Ok(false) => return refuse(409, "approval_nonce_used", "this approval was already used"),
            Err(e) => return refuse(500, "approver_store", e),
        }
        let a = Answer::Approve { record: record.to_string(), key_id: v.key_id.clone(), alg: v.alg.as_str().to_string() };
        if let Err(e) = carrier::answer(&conn, &req.id, &a, who, now) {
            let _ = store::finish_request(&conn, &on.request_id, state::REFUSED, Some(&v.key_id), now);
            return refuse(409, e.code, e.message);
        }
    }
    let role = k2_core::connect_users::role_for_user(login).map(|r| r.as_wire().to_string()).unwrap_or_default();
    let w = super::write_switch(&Answerer::Login { user: login.to_string(), role }, &on.toggle, &ws, on.core.as_deref(), true, "phone-signed");
    let applied = w.status.starts_with("200");
    {
        let conn = db.lock();
        let _ = store::finish_request(&conn, &on.request_id, if applied { state::APPLIED } else { state::REFUSED }, Some(&v.key_id), now);
        let row = carrier::get(&conn, &req.id).ok().flatten();
        drop(conn);
        if let Some(r) = row {
            finish_carrier_side(&r);
        }
    }
    if !applied {
        return w;
    }
    let result: Value = serde_json::from_str(&w.body).unwrap_or(Value::Null);
    CliResponse::ok_json(
        json!({
            "ok": true,
            "id": req.id,
            "state": "approved",
            "applied": true,
            "workspace": ws.handle,
            "toggle": on.toggle,
            "core": on.core,
            "keyId": v.key_id,
            "result": result,
        })
        .to_string(),
    )
}

fn audit(login: &str, on: &OnRequest, device: Option<&str>, key_id: Option<&str>, outcome: &str) {
    let core = on.core.as_deref().map(|c| format!(" core {c}")).unwrap_or_default();
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        "agent-access-signed-on",
        &format!("login:{login}"),
        format!(
            "{outcome} request {} toggle {}{core} workspace {} key {} device {} ({})",
            on.request_id,
            on.toggle,
            on.workspace_id,
            key_id.unwrap_or("-"),
            on.device_id,
            device.unwrap_or("-")
        ),
        "phone",
        "-",
        "cli",
    ));
}

/// The owner hears of every ON from a phone, in plain words.
fn notify_owner(login: &str, on: &OnRequest, device: Option<&str>) {
    let Some(ws) = crate::sidecar_routes::workspace_by_id(&on.workspace_id) else { return };
    let label = super::label(&on.toggle, on.core.as_deref()).unwrap_or_else(|| on.toggle.clone());
    let phone = device.map(crate::connect_device_routes::notice_safe).unwrap_or_else(|| "their phone".into());
    let title = format!("{login} turned on \"{label}\" for {} from a phone", ws.handle);
    let body = format!(
        "**{login}** turned on **{label}** for the agent **{}**, approved with Face ID on {phone}.\n\n\
         Not expected? Turn it off in Settings → Workspaces / Agents → {} → Permissions, and remove that phone's keys (`{} approve keys list`, then `remove`).",
        crate::connect_device_routes::notice_safe(&ws.handle),
        crate::connect_device_routes::notice_safe(&ws.handle),
        k2_core::brand::CLI_NAME
    );
    if let Err(e) = crate::feedback_routes::file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], crate::feedback_routes::SECURITY_NOTICE_FROM, &title, &body) {
        k2_core::log_debug!("[agent-access] owner notice: {e}");
    }
}
