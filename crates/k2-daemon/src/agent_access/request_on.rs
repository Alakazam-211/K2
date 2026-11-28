//! `POST /cli/agent-access/request-on {workspace, toggle, core?}`: a paired
//! phone asks to turn one of an agent's permissions ON.
//!
//! The same role and owner checks as `/set`, the desktop-only set refused,
//! and a refusal when the person has no Face ID key from this phone. Then
//! the daemon writes the `k2.agent.access` v1 payload itself (it is the
//! relying party): approver = the requester, approver_keys = their
//! biometric key from THIS phone only (never a passcode key), answer_by
//! 120 s, a fresh nonce. The phone signs the exact bytes and answers on
//! `POST /cli/approve/answer` ([`super::answer`] verifies and applies).

use k2_approve::payload::AGENT_ACCESS_KIND;
use k2_core::approve_requests::{self as carrier, NewRequest};
use k2_core::approver_keys::{self as store, OnRequest};
use k2_core::brand::PRODUCT_NAME;
use k2_core::connect_users::Role;
use serde_json::{json, Value};

use super::{desktop_only, desktop_only_hint, label, owner_only_on, refuse, Phone};
use crate::cli_response::CliResponse;

/// How long the phone has to answer.
pub(crate) const ANSWER_SECS: i64 = 120;

pub(crate) const NO_KEY: &str = "no_enrolled_key";
pub(crate) const NO_KEY_HINT: &str = concat!(
    "this phone has no Face ID approver key on this server yet. At your computer, signed in as yourself, run ",
    k2_core::cli_name!(),
    " approve keys enrol --login <you> and follow it: it shows a challenge, this phone's Approver keys screen makes the enrolment file, and the computer imports it"
);

/// This server's identity in the signed body.
#[derive(Debug, Clone)]
pub(crate) struct Server {
    pub id: String,
    pub name: String,
}

/// This server: its stable `serverId` (the federation identity's
/// fingerprint start, as /boot-status reports it) and friendly name.
pub(crate) fn this_server() -> Result<Server, String> {
    let id = k2_core::federation::identity::server_id()?;
    let name = crate::connect_device_routes::server_display_name(crate::boot_status::public_host().as_deref());
    Ok(Server { id, name })
}

/// Text the strict reader accepts: no forbidden characters, at most
/// `max_chars` characters, never empty.
pub(crate) fn clean(s: &str, max_chars: usize, fallback: &str) -> String {
    let t: String = s.chars().filter(|c| !k2_approve::json::forbidden(*c as u32)).take(max_chars).collect();
    let t = t.trim().to_string();
    if t.is_empty() {
        fallback.to_string()
    } else {
        t
    }
}

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// The payload bytes (compact JSON, the fields in the contract's order).
#[allow(clippy::too_many_arguments)]
pub(crate) fn payload_bytes(
    server: &Server,
    approver: &str,
    keys: &[String],
    nonce: &str,
    issued: i64,
    answer_by: i64,
    workspace: &str,
    agent: &str,
    toggle: &str,
    core: Option<&str>,
    label: &str,
) -> Vec<u8> {
    let max = k2_approve::payload::AGENT_ACCESS_MAX_TEXT;
    let rp = clean(&server.name, 128, PRODUCT_NAME).chars().fold(String::new(), |mut acc, c| {
        if acc.len() + c.len_utf8() <= k2_approve::payload::MAX_NAME_BYTES {
            acc.push(c);
        }
        acc
    });
    let keys = keys.iter().map(|k| q(k)).collect::<Vec<_>>().join(",");
    let mut body = format!(
        "\"server_id\":{},\"server_name\":{},\"workspace\":{},\"agent\":{},\"toggle\":{}",
        q(&server.id),
        q(&clean(&server.name, max, PRODUCT_NAME)),
        q(&clean(workspace, max, "-")),
        q(&clean(agent, max, "-")),
        q(toggle)
    );
    if let Some(c) = core {
        body.push_str(&format!(",\"core\":{}", q(c)));
    }
    body.push_str(&format!(",\"label\":{},\"value\":true", q(&clean(label, max, toggle))));
    let text = format!(
        "{{\"kind\":{},\"kind_v\":1,\"rp\":{},\"approver\":{},\"approver_keys\":[{keys}],\"nonce\":{},\"issued\":{},\"answer_by\":{},\"body\":{{{body}}}}}",
        q(AGENT_ACCESS_KIND),
        q(&rp),
        q(approver),
        q(nonce),
        q(&k2_approve::time::format_utc(issued)),
        q(&k2_approve::time::format_utc(answer_by)),
    );
    let mut b = k2_approve::PREFIX.to_vec();
    b.extend_from_slice(text.as_bytes());
    b
}

/// The checks `/set` makes for this ON, by the person's current role:
/// an enabled Owner or Admin (the route floor), the owner-only raises, the
/// desktop-only set. Also run again inside the apply's critical section.
pub(crate) fn may_turn_on(login: &str, toggle: &str) -> Result<(), CliResponse> {
    if desktop_only(toggle, true) {
        return Err(refuse(403, super::DESKTOP_ONLY, desktop_only_hint(toggle)));
    }
    if !k2_core::connect_users::is_active_owner_or_admin(login) {
        return Err(refuse(403, "role_required", "only an Owner or Admin turns an agent's permissions on"));
    }
    if owner_only_on(toggle) && k2_core::connect_users::role_for_user(login) != Some(Role::Owner) {
        return Err(refuse(403, "owner_only", "only the server's owner turns this permission on (an Admin may turn it off)"));
    }
    Ok(())
}

pub(crate) fn handle(phone: &Phone, body: &Value) -> CliResponse {
    let r = match this_server() {
        Ok(server) => issue(phone, body, &server, k2_core::overlay::now_secs()),
        Err(e) => Err(refuse(503, "server_identity_unavailable", e)),
    };
    let outcome = match &r {
        Ok(v) => format!("ok {} {} {}", v["id"].as_str().unwrap_or("?"), v["toggle"].as_str().unwrap_or("?"), v["workspace"].as_str().unwrap_or("?")),
        Err(e) => format!("refused:{}", e.status),
    };
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        "agent-access-request-on",
        &format!("login:{}", phone.username),
        format!("{outcome} device {}", phone.device_id),
        "phone",
        "-",
        "cli",
    ));
    match r {
        Ok(v) => {
            let mut m = serde_json::Map::new();
            m.insert("ok".into(), Value::Bool(true));
            if let Value::Object(o) = v {
                m.extend(o);
            }
            CliResponse::ok_json(Value::Object(m).to_string())
        }
        Err(e) => e,
    }
}

/// [`handle`] with the server and clock given (tests).
pub(crate) fn issue(phone: &Phone, body: &Value, server: &Server, now: i64) -> Result<Value, CliResponse> {
    let s = |k: &str| body.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
    let Some(toggle) = s("toggle") else {
        return Err(refuse(400, "bad_request", "which switch? {\"workspace\":\"<handle>\",\"toggle\":\"agents_hire\"}"));
    };
    let core = s("core");
    if desktop_only(toggle, true) {
        return Err(refuse(403, super::DESKTOP_ONLY, desktop_only_hint(toggle)));
    }
    if toggle == "app_core" && core.is_none() {
        return Err(refuse(400, "bad_request", "app_core needs core: db, files, thread, mail or sew"));
    }
    if toggle != "app_core" && core.is_some() {
        return Err(refuse(400, "bad_request", "core is only for toggle app_core"));
    }
    let Some(label) = label(toggle, core) else {
        return Err(refuse(400, "not_a_phone_switch", format!("{toggle:?} is not one of the Agent tab's switches a phone may ask to turn on")));
    };
    may_turn_on(&phone.username, toggle)?;
    let Some(ws) = s("workspace").and_then(crate::sidecar_routes::workspace_by_token) else {
        return Err(refuse(404, "workspace_not_found", format!("no workspace '{}'", s("workspace").unwrap_or(""))));
    };
    let person_id = k2_core::connect_users::user_uuid(&phone.username)
        .ok()
        .flatten()
        .ok_or_else(|| refuse(403, "role_required", "this login has no stable id"))?;
    let keys = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::prune(&conn).and_then(|_| store::biometric_keys(&conn, &person_id, &phone.device_id))
    }
    .map_err(|e| refuse(500, "approver_store", e))?;
    if keys.is_empty() {
        return Err(refuse(403, NO_KEY, NO_KEY_HINT));
    }
    let key_ids: Vec<String> = keys.iter().map(|k| k.key_id.clone()).collect();
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    // The signed body names the workspace by its name and the agent by
    // its handle: "Turn ON <label> for <handle> in <name> on <server>".
    let ws_name = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::Project::get(&conn, &ws.id).map(|p| p.name).unwrap_or_else(|_| ws.handle.clone())
    };
    let answer_by = now + ANSWER_SECS;
    let bytes = payload_bytes(server, &phone.username, &key_ids, &nonce, now, answer_by, &ws_name, &ws.handle, toggle, core, &label);
    // The daemon wrote it; the strict reader must take it (or nothing is sent).
    let p = k2_approve::payload::parse(&bytes).map_err(|e| refuse(500, "approval_bad_payload", format!("the payload this server made is refused ({e}); nothing was sent")))?;
    let new = NewRequest {
        workspace_id: ws.id.clone(),
        session_id: None,
        person_id: person_id.clone(),
        person_login: phone.username.clone(),
        payload: bytes.clone(),
        kind: p.kind.clone(),
        rp: p.rp.clone(),
        nonce: nonce.clone(),
        answer_by,
    };
    let req = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let req = carrier::insert(&conn, &new, now).map_err(|e| {
            let status = match e.code {
                carrier::codes::TOO_MANY_WAITING | carrier::codes::RATE_LIMITED => 429,
                carrier::codes::DUPLICATE_NONCE => 409,
                _ => 500,
            };
            refuse(status, e.code, e.message)
        })?;
        store::insert_request(
            &conn,
            &OnRequest {
                request_id: req.id.clone(),
                person_id,
                person_login: phone.username.clone(),
                device_id: phone.device_id.clone(),
                workspace_id: ws.id.clone(),
                toggle: toggle.to_string(),
                core: core.map(str::to_string),
                nonce: nonce.clone(),
                state: store::state::WAITING.into(),
                key_id: None,
                created_at: now,
                finished_at: None,
            },
        )
        .map_err(|e| refuse(500, "approver_store", e))?;
        req
    };
    Ok(json!({
        "id": req.id,
        "kind": AGENT_ACCESS_KIND,
        "workspace": ws.handle,
        "workspaceName": ws_name,
        "agent": ws.handle,
        "toggle": toggle,
        "core": core,
        "label": label,
        "answerBy": answer_by,
        "expiresInSecs": ANSWER_SECS,
        "approverKeys": key_ids,
        "payloadB64": crate::approve::shape::encode(&bytes),
        "payloadSha256": req.payload_sha256,
        "serverId": server.id,
    }))
}
