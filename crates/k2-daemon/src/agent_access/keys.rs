//! A person's phone approver keys (agent-access-signed-on-v1): imported at
//! the person's own desktop login, never from a phone session, the owner
//! token or a passport (enrolling a key is itself a loosening).
//!
//! | Route | Method | Who |
//! |---|---|---|
//! | `/cli/approve/keys/challenge` | POST | an Owner or Admin's own desktop login: a 32-byte challenge for this login session only, once, 10 minutes |
//! | `/cli/approve/keys/add` | POST | the same login session: the phone's App Attest enrolment over that challenge, for one of the person's paired phones |
//! | `/cli/approve/keys/list` | GET | a login (its own keys; an Owner login everyone's), the owner token (everyone's) |
//! | `/cli/approve/keys/remove` | POST | a login (its own keys; an Owner login anyone's), the owner token (anyone's) |
//!
//! The enrolment is checked with `k2_approve::attest` (the code k2sign's
//! add-approver uses): the K2 phone app's App Attest attestation over
//! `K2-APPROVER-ENROL-1` 0x00 ‖ challenge ‖ SPKI(Face ID key) ‖
//! SPKI(passcode key). Stored per key: person, device id, key id, SPKI,
//! kind, attested_at (`k2_core::approver_keys`).

use std::collections::HashMap;
use std::sync::OnceLock;

use base64::Engine;
use k2_core::approver_keys::{self as store, ApproverKey, KIND_BIOMETRIC, KIND_CREDENTIAL};
use k2_core::brand::CLI_NAME;
use k2_core::connect_users::Role;
use parking_lot::Mutex;
use serde_json::{json, Value};

use super::refuse;
use crate::cli_response::CliResponse;

pub(crate) const CHALLENGE: &str = "/cli/approve/keys/challenge";
pub(crate) const ADD: &str = "/cli/approve/keys/add";
pub(crate) const LIST: &str = "/cli/approve/keys/list";
pub(crate) const REMOVE: &str = "/cli/approve/keys/remove";

/// A challenge is good for this long, once.
pub(crate) const CHALLENGE_SECS: i64 = 600;

/// The enrolment formats. Android Key Attestation is planned (the Android
/// notes); until its verifier lands it is refused by name.
pub(crate) const FORMAT_APPLE: &str = "apple-app-attest";
pub(crate) const FORMAT_ANDROID: &str = "android-key-attestation";

pub(crate) const DESKTOP_ONLY_CODE: &str = "approver_desktop_login_only";

/// The vault confirm an enrolment takes (the person present), bound to
/// `<login>:<device id>`.
pub(crate) const ENROL_CONFIRM: &str = "approver-key-enrol";

/// The challenge the phone attests over: SHA-256(nonce ‖ device id), so the
/// attestation names the phone it is for.
pub(crate) fn bound_challenge(nonce: &[u8; 32], device_id: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(nonce);
    h.update(device_id.as_bytes());
    h.finalize().into()
}

/// Who calls a key route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Door {
    Owner,
    /// A login that is not a paired phone (the desktop app, a browser, a
    /// terminal signed in as the person).
    Desktop { username: String, session_id: String },
    Phone(super::Phone),
    Passport,
    Invalid,
}

impl Door {
    pub(crate) fn from_token(token: &str, owner_token: &str) -> Door {
        if token.is_empty() {
            return Door::Invalid;
        }
        if crate::routes::http::ct_eq_token(token, owner_token) {
            return Door::Owner;
        }
        if let Some(p) = super::phone_of(token) {
            return Door::Phone(p);
        }
        if let Some(username) = k2_core::connect_users::validate_session(token) {
            let session_id = k2_core::connect_users::live_session_id(token).unwrap_or_default();
            return Door::Desktop { username, session_id };
        }
        if crate::session_token::validate_hook(token).is_some() {
            return Door::Passport;
        }
        Door::Invalid
    }

    pub(crate) fn login(&self) -> Option<&str> {
        match self {
            Door::Desktop { username, .. } => Some(username),
            Door::Phone(p) => Some(&p.username),
            _ => None,
        }
    }

    pub(crate) fn audit_user(&self) -> String {
        match self {
            Door::Owner => "owner".into(),
            Door::Desktop { username, .. } => format!("login:{username}"),
            Door::Phone(p) => format!("login:{} (phone)", p.username),
            Door::Passport => "passport".into(),
            Door::Invalid => "-".into(),
        }
    }
}

/// The phone's enrolment bundle (k2sign's form): `{attest_key_id,
/// client_data_b64, attestation_b64, format?}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bundle {
    pub format: String,
    pub attest_key_id: String,
    pub client_data: Vec<u8>,
    pub attestation: Vec<u8>,
}

/// What an enrolment check proves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Enrolled {
    pub biometric_spki: Vec<u8>,
    pub passcode_spki: Vec<u8>,
    pub environment: String,
    pub verified_at: i64,
}

/// A refusal of the enrolment: (code, plain words).
pub(crate) type EnrolRefusal = (&'static str, String);

/// Checks one enrolment against the challenge this daemon issued.
pub(crate) type Verifier = fn(&Bundle, &[u8; 32], i64) -> Result<Enrolled, EnrolRefusal>;

/// The App Attest check (k2-approve, as k2sign's add-approver).
pub(crate) fn app_attest(b: &Bundle, challenge: &[u8; 32], now: i64) -> Result<Enrolled, EnrolRefusal> {
    let e = k2_approve::attest::verify_enrolment(&b.attestation, &b.client_data, &b.attest_key_id, challenge, k2_approve::attest::K2_PHONE_APP_ID, now)
        .map_err(|e| (attestation_code(&e), e))?;
    // Release servers take only the App Store / TestFlight app (production
    // App Attest); a debug build (tests, Xcode builds) takes development.
    if !cfg!(debug_assertions) && e.attested.environment != k2_approve::Environment::Production {
        return Err(("attestation_untrusted_root", "this server takes the App Store or TestFlight build of the phone app only (its App Attest is production)".into()));
    }
    Ok(Enrolled {
        biometric_spki: e.biometric_spki,
        passcode_spki: e.passcode_spki,
        environment: e.attested.environment.as_str().to_string(),
        verified_at: e.attested.verified_at,
    })
}

/// The shared refusal codes (iOS and Android) for an App Attest failure.
pub(crate) fn attestation_code(detail: &str) -> &'static str {
    if detail.contains("challenge") || detail.contains("made for other data") {
        "attestation_challenge_mismatch"
    } else if detail.contains("rpIdHash") || detail.contains("another app") {
        "attestation_app_mismatch"
    } else if detail.starts_with("enrolment data") || detail.contains("not P-256") || detail.contains("same key") {
        "attestation_key_params"
    } else {
        "attestation_untrusted_root"
    }
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now() -> i64 {
    k2_core::overlay::now_secs()
}

// ── the challenge (one desktop login session, once, short) ─────────

struct Pending {
    session_id: String,
    username: String,
    device_id: String,
    expires: i64,
}

fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    static P: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A fresh challenge for this login session and phone (its earlier one is
/// void): `(nonce, challenge)`, the challenge being [`bound_challenge`].
pub(crate) fn issue_challenge(session_id: &str, username: &str, device_id: &str, now: i64) -> Result<([u8; 32], [u8; 32]), String> {
    let mut nonce = [0u8; 32];
    getrandom::getrandom(&mut nonce).map_err(|e| format!("no randomness for a challenge: {e}"))?;
    let c = bound_challenge(&nonce, device_id);
    let mut p = pending().lock();
    p.retain(|_, v| v.expires > now && v.session_id != session_id);
    p.insert(
        hex(&c),
        Pending { session_id: session_id.to_string(), username: username.to_string(), device_id: device_id.to_string(), expires: now + CHALLENGE_SECS },
    );
    Ok((nonce, c))
}

/// Use a challenge: it must be one this daemon issued to THIS login
/// session, unexpired. Whatever happens it is gone afterwards.
pub(crate) fn take_challenge(challenge: &[u8; 32], session_id: &str, username: &str, device_id: &str, now: i64) -> Result<(), EnrolRefusal> {
    let got = pending().lock().remove(&hex(challenge));
    match got {
        None => Err(("approver_challenge_unknown", format!("the enrolment's challenge is not one this server issued, or it was already used. Make a new one: {CLI_NAME} approve keys enrol"))),
        Some(p) if p.session_id != session_id || p.username != username => {
            Err(("approver_challenge_unknown", "the enrolment's challenge was made for another sign-in; make a new one from this one".to_string()))
        }
        Some(p) if p.device_id != device_id => {
            Err(("attestation_challenge_mismatch", "the enrolment's challenge was made for another phone; make a new one for this phone".to_string()))
        }
        Some(p) if p.expires <= now => Err(("approver_challenge_expired", format!("the challenge expired (it lasts {} minutes); make a new one", CHALLENGE_SECS / 60))),
        Some(_) => Ok(()),
    }
}

// ── routes ─────────────────────────────────────────────────────────

fn ok(v: Value) -> CliResponse {
    let mut m = serde_json::Map::new();
    m.insert("ok".into(), Value::Bool(true));
    if let Value::Object(o) = v {
        m.extend(o);
    }
    CliResponse::ok_json(Value::Object(m).to_string())
}

/// Only an Owner or Admin's own desktop login enrols.
fn desktop_admin(door: &Door) -> Result<(&str, &str), CliResponse> {
    let Door::Desktop { username, session_id } = door else {
        let why = match door {
            Door::Phone(_) => "a phone can't enrol its own keys",
            Door::Owner => "the owner token can't enrol anyone's keys",
            Door::Passport => "an agent can't enrol keys",
            _ => "sign in first",
        };
        return Err(refuse(
            403,
            DESKTOP_ONLY_CODE,
            format!("{why}: import a phone's keys at your own desktop sign-in ({CLI_NAME} approve keys enrol --login <you>, from the computer)"),
        ));
    };
    if session_id.is_empty() {
        return Err(refuse(403, DESKTOP_ONLY_CODE, "this sign-in has no session to bind a challenge to; sign in again"));
    }
    if !k2_core::connect_users::is_active_owner_or_admin(username) {
        return Err(refuse(403, "approver_role_required", "only an Owner or Admin turns permissions on, so only they enrol approver keys"));
    }
    Ok((username, session_id))
}

/// `POST /cli/approve/keys/challenge {deviceId?}`: without `deviceId`, the
/// person's paired phones (to pick one); with it, a challenge for that
/// phone.
pub(crate) fn challenge(door: &Door, body: &Value) -> CliResponse {
    let (username, session_id) = match desktop_admin(door) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let phones = k2_core::connect_users::device_sessions(Some(username)).unwrap_or_default();
    let list: Vec<Value> = phones.iter().map(|d| json!({ "deviceId": d.device_id, "name": d.name })).collect();
    let Some(device_id) = body.get("deviceId").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty()) else {
        return ok(json!({ "person": username, "phones": list, "next": "send deviceId: the phone to enrol" }));
    };
    if !phones.iter().any(|d| d.device_id == device_id) {
        return refuse(409, "approver_device_not_paired", "deviceId must name one of your paired phones; pair the phone first");
    }
    let (nonce, c) = match issue_challenge(session_id, username, device_id, now()) {
        Ok(v) => v,
        Err(e) => return refuse(500, "approver_store", e),
    };
    ok(json!({
        "challenge": hex(&c),
        "challengeB64": b64().encode(c),
        "nonce": hex(&nonce),
        "deviceId": device_id,
        "expiresInSecs": CHALLENGE_SECS,
        "person": username,
        "phones": list,
    }))
}

fn bundle_of(b: &Value) -> Result<Bundle, CliResponse> {
    let bundle = b.get("bundle").unwrap_or(b);
    let s = |k: &str| bundle.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
    let format = s("format").unwrap_or(FORMAT_APPLE).to_string();
    if format == FORMAT_ANDROID {
        return Err(refuse(
            400,
            "attestation_format_unsupported",
            "Android Key Attestation is not accepted by this server yet; enrol from the iPhone app for now",
        ));
    }
    if format != FORMAT_APPLE {
        return Err(refuse(400, "attestation_format_unsupported", format!("unknown enrolment format {format:?}")));
    }
    let bad = || refuse(400, "bad_request", "send the phone's enrolment bundle: {\"bundle\":{\"attest_key_id\":…,\"client_data_b64\":…,\"attestation_b64\":…},\"deviceId\":…}");
    let (Some(kid), Some(cd), Some(att)) = (s("attest_key_id"), s("client_data_b64"), s("attestation_b64")) else {
        return Err(bad());
    };
    let (Ok(cd), Ok(att)) = (b64().decode(cd), b64().decode(att)) else {
        return Err(bad());
    };
    Ok(Bundle { format, attest_key_id: kid.to_string(), client_data: cd, attestation: att })
}

pub(crate) fn add(door: &Door, body: &Value, verify: Verifier) -> CliResponse {
    let r = add_inner(door, body, verify, now());
    let outcome = match &r {
        Ok(v) => format!("ok device {} keys {}", v["deviceId"].as_str().unwrap_or("?"), v["keys"].as_array().map_or(0, Vec::len)),
        Err(e) => format!("refused:{}", e.status),
    };
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("approver-key-add", &door.audit_user(), outcome, "-", "-", "cli"));
    match r {
        Ok(v) => ok(v),
        Err(e) => e,
    }
}

/// The enrolment's confirm is missing or spent.
fn enrol_confirm_required(username: &str, device_id: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({ "ok": false, "error": {
            "code": super::presence::CONFIRM_REQUIRED,
            "hint": "enrolling a phone's approver keys needs you present: confirm it's you (your login password; a confirm works once, for this phone, within 60 seconds), then send it again with confirmToken",
            "action": ENROL_CONFIRM,
            "secretId": format!("{username}:{device_id}"),
        }})
        .to_string(),
    }
}

fn add_inner(door: &Door, body: &Value, verify: Verifier, now: i64) -> Result<Value, CliResponse> {
    let (username, session_id) = desktop_admin(door)?;
    let bundle = bundle_of(body)?;
    let device_id = body.get("deviceId").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let phones = k2_core::connect_users::device_sessions(Some(username)).unwrap_or_default();
    let Some(phone) = phones.iter().find(|d| !device_id.is_empty() && d.device_id == device_id) else {
        return Err(refuse(
            409,
            "approver_device_not_paired",
            "deviceId must name one of your paired phones (the challenge's phones list); pair the phone first",
        ));
    };
    // The person present: a fresh confirm bound to this login and phone.
    let token = body.get("confirmToken").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
    let Some(token) = token else {
        return Err(enrol_confirm_required(username, device_id));
    };
    super::presence::take_confirm(&format!("connect:{username}"), ENROL_CONFIRM, &format!("{username}:{device_id}"), token)
        .map_err(|_| enrol_confirm_required(username, device_id))?;
    let (challenge, _, _) = k2_approve::attest::parse_enrol_client_data(&bundle.client_data)
        .map_err(|e| refuse(400, attestation_code(&e), e))?;
    take_challenge(&challenge, session_id, username, device_id, now).map_err(|(c, h)| refuse(403, c, h))?;
    let e = verify(&bundle, &challenge, now).map_err(|(c, h)| refuse(403, c, h))?;
    let person_id = k2_core::connect_users::user_uuid(username)
        .ok()
        .flatten()
        .ok_or_else(|| refuse(403, "approver_role_required", "this login has no stable id"))?;
    let mk = |spki: &[u8], kind: &str| ApproverKey {
        key_id: k2_approve::keys::key_id(spki),
        person_id: person_id.clone(),
        person_login: username.to_string(),
        device_id: device_id.to_string(),
        kind: kind.to_string(),
        spki: spki.to_vec(),
        attest_format: bundle.format.clone(),
        attest_env: e.environment.clone(),
        attested_at: e.verified_at,
        added_at: now,
    };
    let keys = vec![mk(&e.biometric_spki, KIND_BIOMETRIC), mk(&e.passcode_spki, KIND_CREDENTIAL)];
    let replaced = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let had = store::for_person(&conn, &person_id).map(|k| k.iter().any(|k| k.device_id == device_id)).unwrap_or(false);
        store::add(&conn, &keys).map_err(|e| {
            if e.starts_with("key_already_enrolled") {
                refuse(409, "key_already_enrolled", e)
            } else {
                refuse(500, "approver_store", e)
            }
        })?;
        if had {
            // The phone's earlier keys went: so do their waiting requests.
            let _ = store::cancel_pending(&conn, &person_id, device_id, now);
        }
        had
    };
    notify_owner_enrolled(username, &phone.name, replaced);
    Ok(json!({
        "person": username,
        "deviceId": device_id,
        "attestEnv": e.environment,
        "keys": keys.iter().map(view).collect::<Vec<_>>(),
    }))
}

/// The owner hears of every enrolment, in plain words.
fn notify_owner_enrolled(username: &str, phone: &str, replaced: bool) {
    let name = crate::connect_device_routes::notice_safe(phone);
    let title = if replaced {
        format!("{username} enrolled phone \"{phone}\" again: its approver keys were replaced")
    } else {
        format!("{username} enrolled phone \"{phone}\" to approve permissions")
    };
    let what = if replaced { "enrolled the phone again (its earlier keys are gone):" } else { "enrolled the phone" };
    let body = format!(
        "**{username}** {what} \"{name}\". It can now ask to turn agents' permissions on, approved with Face ID on that phone.\n\n\
         Not expected? Remove its keys (`{CLI_NAME} approve keys list`, then `remove`) and unpair the phone."
    );
    if let Err(e) = crate::feedback_routes::file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], "k2-security", &title, &body) {
        k2_core::log_debug!("[approver-keys] owner notice: {e}");
    }
}

pub(crate) fn view(k: &ApproverKey) -> Value {
    json!({
        "keyId": k.key_id,
        "kind": k.kind,
        "words": k2_approve::keys::words(&k.key_id),
        "person": k.person_login,
        "deviceId": k.device_id,
        "attestFormat": k.attest_format,
        "attestEnv": k.attest_env,
        "attestedAt": k.attested_at,
        "addedAt": k.added_at,
    })
}

/// Does this door see (and may remove) everyone's keys?
fn sees_all(door: &Door) -> bool {
    match door {
        Door::Owner => true,
        Door::Desktop { username, .. } | Door::Phone(super::Phone { username, .. }) => {
            k2_core::connect_users::role_for_user(username) == Some(Role::Owner)
        }
        _ => false,
    }
}

pub(crate) fn list(door: &Door) -> CliResponse {
    if !matches!(door, Door::Owner) && door.login().is_none() {
        return refuse(403, "forbidden", "sign in to see approver keys");
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let rows = store::prune(&conn).and_then(|_| store::all(&conn));
    match rows {
        Ok(rows) => {
            let all = sees_all(door);
            let mine = door.login().unwrap_or("");
            let keys: Vec<Value> = rows.iter().filter(|k| all || k.person_login == mine).map(view).collect();
            ok(json!({ "keys": keys }))
        }
        Err(e) => refuse(500, "approver_store", e),
    }
}

pub(crate) fn remove(door: &Door, body: &Value) -> CliResponse {
    if !matches!(door, Door::Owner) && door.login().is_none() {
        return refuse(403, "forbidden", "sign in to remove approver keys");
    }
    let Some(key_id) = body.get("keyId").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return refuse(400, "bad_request", "which key? {\"keyId\":\"<64 hex>\"}");
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let k = match store::get(&conn, key_id) {
        Ok(Some(k)) if sees_all(door) || Some(k.person_login.as_str()) == door.login() => k,
        Ok(_) => return refuse(404, "approver_key_not_found", format!("no approver key {key_id} of yours ({CLI_NAME} approve keys list)")),
        Err(e) => return refuse(500, "approver_store", e),
    };
    match store::remove(&conn, &k.key_id) {
        Ok(n) => {
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                "approver-key-remove",
                &door.audit_user(),
                format!("device {} of {}: {n} keys", k.device_id, k.person_login),
                "-",
                "-",
                "cli",
            ));
            ok(json!({ "removed": n, "deviceId": k.device_id, "person": k.person_login }))
        }
        Err(e) => refuse(500, "approver_store", e),
    }
}
