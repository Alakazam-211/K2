//! agent-access-write-v1 and agent-access-signed-on-v1 end to end in the
//! daemon: the phone-vs-desktop distinction, every refusal, the signed ON
//! (signature, server binding, bio-only, expiry, the double-answer race)
//! and key deletion on unpair, demote and removal. Keys are made up here
//! (P-256 generated in the test); no real key or attestation is used. The
//! loosening gate (presence) has its own file, `presence_tests.rs`.

use k2_core::approver_keys as store;
use k2_core::connect_users::{self as cu, Role};
use p256::ecdsa::signature::Signer;
use p256::pkcs8::EncodePublicKey;
use serde_json::{json, Map, Value};

use super::keys::{self, Bundle, Door, Enrolled, EnrolRefusal};
use super::request_on::{self, Server};
use super::{answer, presence, Phone};
use crate::cli_response::CliResponse;
use crate::sidecar_routes::Caller;

const PASSWORD: &str = "password123";

pub(super) fn uniq(tag: &str) -> String {
    format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..6])
}

pub(super) fn login(name: &str, role: Role) -> String {
    let user = uniq(name);
    cu::add_user(&user, PASSWORD).expect("add_user");
    if role != Role::Member {
        cu::set_role(&user, role).expect("set_role");
    }
    user
}

/// A paired phone: its device session token and what the daemon sees.
pub(super) fn pair(user: &str, device: &str) -> (String, Phone) {
    let epoch = cu::live_user_epoch(user).expect("a live login");
    let token = cu::create_device_session(user, epoch, device, "Test phone", "owner-token", true).expect("device session");
    let phone = super::phone_of(&token).expect("a device session is a phone");
    (token, phone)
}

/// The person's desktop login (a password sign-in).
pub(super) fn desktop(user: &str) -> (String, Door) {
    let token = cu::create_session(user);
    let door = Door::from_token(&token, "owner-token-not-this");
    (token, door)
}

pub(super) struct Ws {
    pub id: String,
    pub handle: String,
}

pub(super) fn seed(tag: &str) -> Ws {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    let handle = uniq(tag);
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, format!("/tmp/aa-{handle}")],
    )
    .expect("seed project");
    Ws { id, handle }
}

pub(super) fn hire_on(ws: &Ws) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT agents_can_hire_agents FROM projects WHERE id = ?1", rusqlite::params![ws.id], |r| r.get(0)).expect("row")
}

pub(super) fn set_hire(ws: &Ws, on: bool) {
    k2_core::workspace::settings::set_agents_can_hire_agents(&ws.id, on).expect("set");
}

pub(super) fn body(r: &CliResponse) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body))
}

pub(super) fn code(r: &CliResponse) -> String {
    let v = body(r);
    v["error"]["code"].as_str().map(str::to_string).or_else(|| v["error"].as_str().map(str::to_string)).unwrap_or_else(|| panic!("no code in {v}"))
}

pub(super) fn assert_refused(r: &CliResponse, status: &str, want: &str) {
    assert_eq!(r.status, status, "{}", r.body);
    assert_eq!(code(r), want, "{}", r.body);
}

/// A fresh one-use confirm, as `/cli/vault/confirm/finish` mints it after
/// a person confirmed (`stamp`: `owner` or `connect:<login>`).
pub(super) fn confirm(action: &str, bound: &str, stamp: &str) -> String {
    crate::vault::ensure_test_vault().confirm.mint(action, Some(bound), stamp, "local-auth")
}

/// A confirm for loosening `toggle` on `ws`.
pub(super) fn loosen_token(ws: &Ws, toggle: &str, stamp: &str) -> String {
    confirm(presence::CONFIRM_ACTION, &presence::Loosening::new(&ws.id, toggle, None).bound(), stamp)
}

// ── made-up phone keys ──────────────────────────────────────────────

pub(super) struct PhoneKeys {
    pub bio: p256::ecdsa::SigningKey,
    pub pass: p256::ecdsa::SigningKey,
}

pub(super) fn signing_key() -> p256::ecdsa::SigningKey {
    loop {
        let mut b = [0u8; 32];
        getrandom::getrandom(&mut b).expect("random");
        if let Ok(k) = p256::ecdsa::SigningKey::from_slice(&b) {
            return k;
        }
    }
}

pub(super) fn spki(k: &p256::ecdsa::SigningKey) -> Vec<u8> {
    k.verifying_key().to_public_key_der().expect("spki").as_bytes().to_vec()
}

impl PhoneKeys {
    pub(super) fn new() -> Self {
        PhoneKeys { bio: signing_key(), pass: signing_key() }
    }
    pub(super) fn bio_id(&self) -> String {
        k2_approve::keys::key_id(&spki(&self.bio))
    }
    pub(super) fn pass_id(&self) -> String {
        k2_approve::keys::key_id(&spki(&self.pass))
    }
}

/// The test stand-in for App Attest: the enrolment form and the challenge
/// are checked for real (k2-approve's parser); the Apple chain is not.
pub(super) fn fake_attest(b: &Bundle, challenge: &[u8; 32], now: i64) -> Result<Enrolled, EnrolRefusal> {
    let (c, bio, pass) = k2_approve::attest::parse_enrol_client_data(&b.client_data).map_err(|e| (keys::attestation_code(&e), e))?;
    if &c != challenge {
        return Err(("attestation_challenge_mismatch", "challenge".into()));
    }
    Ok(Enrolled { biometric_spki: bio, passcode_spki: pass, environment: "development".into(), verified_at: now })
}

pub(super) fn bundle(challenge: &[u8], k: &PhoneKeys) -> Value {
    use base64::Engine;
    let mut cd = k2_approve::attest::ENROL_PREFIX.to_vec();
    cd.extend_from_slice(challenge);
    cd.extend_from_slice(&spki(&k.bio));
    cd.extend_from_slice(&spki(&k.pass));
    let e = base64::engine::general_purpose::STANDARD;
    json!({ "attest_key_id": e.encode([7u8; 32]), "client_data_b64": e.encode(&cd), "attestation_b64": e.encode(b"not an attestation") })
}

pub(super) fn challenge_of(door: &Door, device: &str) -> Vec<u8> {
    let r = keys::challenge(door, &json!({ "deviceId": device }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let hex = body(&r)["challenge"].as_str().expect("challenge").to_string();
    (0..32).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).expect("hex")).collect()
}

/// An enrolment body with a fresh confirm for `user`'s phone `device`.
pub(super) fn add_body(c: &[u8], k: &PhoneKeys, user: &str, device: &str) -> Value {
    let tok = confirm(keys::ENROL_CONFIRM, &format!("{user}:{device}"), &format!("connect:{user}"));
    json!({ "bundle": bundle(c, k), "deviceId": device, "confirmToken": tok })
}

/// Enrol `k` for `user`'s phone `device` from their desktop login.
pub(super) fn enrol(user: &str, device: &str, k: &PhoneKeys) {
    let (_, door) = desktop(user);
    let c = challenge_of(&door, device);
    let r = keys::add(&door, &add_body(&c, k, user, device), fake_attest);
    assert_eq!(r.status, "200 OK", "{}", r.body);
}

pub(super) fn server() -> Server {
    Server { id: k2_core::federation::identity::server_id().expect("server id"), name: "Test Mac".into() }
}

pub(super) fn ask(phone: &Phone, ws: &Ws, toggle: &str) -> Result<Value, CliResponse> {
    request_on::issue(phone, &json!({ "workspace": ws.handle, "toggle": toggle }), &server(), k2_core::overlay::now_secs())
}

pub(super) fn asked(phone: &Phone, ws: &Ws, toggle: &str) -> String {
    let v = ask(phone, ws, toggle).unwrap_or_else(|r| panic!("asked: {} {}", r.status, r.body));
    v["id"].as_str().expect("id").to_string()
}

pub(super) fn carrier_row(id: &str) -> k2_core::approve_requests::ApprovalRequest {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::approve_requests::get(&conn, id).expect("store").expect("row")
}

pub(super) fn on_row(id: &str) -> store::OnRequest {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::get_request(&conn, id).expect("store").expect("row")
}

pub(super) fn burned(id: &str) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM agent_access_used_nonces WHERE request_id = ?1", rusqlite::params![id], |r| r.get(0)).expect("count")
}

pub(super) fn record(payload: &[u8], k: &p256::ecdsa::SigningKey) -> String {
    use base64::Engine;
    let sig: p256::ecdsa::Signature = k.sign(payload);
    let e = base64::engine::general_purpose::STANDARD;
    json!({
        "v": 1,
        "payload_b64": e.encode(payload),
        "key_id": k2_approve::keys::key_id(&spki(k)),
        "alg": "ES256",
        "sig_b64": e.encode(sig.to_der().as_bytes()),
    })
    .to_string()
}

pub(super) fn approve_body(rec: &str) -> Map<String, Value> {
    json!({ "decision": "approve", "record": rec, "device": "Test phone", "via": "phone" }).as_object().expect("obj").clone()
}

pub(super) fn answer_now(user: &str, id: &str, b: &Map<String, Value>) -> CliResponse {
    let req = carrier_row(id);
    answer::answer_at(user, &req.person_id, &req, b, &server().id, k2_core::overlay::now_secs())
}

/// A waiting ON request made straight in the stores, for a rule that
/// changed after the ask (request-on itself would refuse it now).
pub(super) fn craft(phone: &Phone, ws: &Ws, toggle: &str, key_ids: &[String]) -> String {
    let now = k2_core::overlay::now_secs();
    let srv = server();
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let label = super::label(toggle, None).expect("a phone switch");
    let bytes = request_on::payload_bytes(&srv, &phone.username, key_ids, &nonce, now, now + 120, &ws.handle, &ws.handle, toggle, None, &label);
    let p = k2_approve::payload::parse(&bytes).expect("strict");
    let person_id = cu::user_uuid(&phone.username).expect("store").expect("id");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let new = k2_core::approve_requests::NewRequest {
        workspace_id: ws.id.clone(),
        session_id: None,
        person_id: person_id.clone(),
        person_login: phone.username.clone(),
        payload: bytes,
        kind: p.kind,
        rp: p.rp,
        nonce: nonce.clone(),
        answer_by: now + 120,
    };
    let req = k2_core::approve_requests::insert(&conn, &new, now).expect("insert");
    store::insert_request(
        &conn,
        &store::OnRequest {
            request_id: req.id.clone(),
            person_id,
            person_login: phone.username.clone(),
            device_id: phone.device_id.clone(),
            workspace_id: ws.id.clone(),
            toggle: toggle.into(),
            core: None,
            nonce,
            state: store::state::WAITING.into(),
            key_id: None,
            created_at: now,
            finished_at: None,
        },
    )
    .expect("on row");
    req.id
}

/// Owner + phone + enrolled keys + a workspace with agents_hire off.
pub(super) struct Setup {
    pub _home: crate::test_support::TempHome,
    pub owner: String,
    pub phone: Phone,
    pub keys: PhoneKeys,
    pub ws: Ws,
}

pub(super) fn setup() -> Setup {
    let home = crate::test_support::TempHome::new();
    let owner = login("own", Role::Owner);
    let device = uniq("dev-");
    let (_, phone) = pair(&owner, &device);
    let keys = PhoneKeys::new();
    enrol(&owner, &device, &keys);
    let ws = seed("aaws");
    set_hire(&ws, false);
    Setup { _home: home, owner, phone, keys, ws }
}

// ── agent-access-write-v1 ───────────────────────────────────────────

#[test]
fn a_phone_and_a_desktop_login_are_told_apart() {
    let _home = crate::test_support::TempHome::new();
    let user = login("pd", Role::Admin);
    let (phone_token, phone) = pair(&user, "dev-pd");
    assert_eq!(phone.username, user);
    assert_eq!(phone.device_id, "dev-pd");
    assert!(matches!(Door::from_token(&phone_token, "own"), Door::Phone(_)));
    let (desk_token, door) = desktop(&user);
    assert!(super::phone_of(&desk_token).is_none(), "a password sign-in is never a phone");
    assert!(matches!(door, Door::Desktop { .. }));
    assert_eq!(Door::from_token("own", "own"), Door::Owner);
    assert_eq!(Door::from_token("", "own"), Door::Invalid);
}

#[test]
fn on_from_a_phone_through_set_is_refused_and_off_follows_the_rules() {
    let s = setup();
    let caller = Caller::Login { username: s.owner.clone() };
    // ON: refused, nothing changes (the phone-ON refusal bites).
    let r = super::set_route(caller.clone(), Some(s.phone.clone()), json!({ "toggle": "agents_hire", "workspace": s.ws.handle, "value": true }).to_string().as_bytes(), "tunnel");
    assert_refused(&r, "403 Forbidden", super::PHONE_ON);
    assert_eq!(hire_on(&s.ws), 0);
    // A confirm doesn't count from a phone: only the signed approval does.
    let tok = loosen_token(&s.ws, "agents_hire", &format!("connect:{}", s.owner));
    let r = super::set_route(
        caller.clone(),
        Some(s.phone.clone()),
        json!({ "toggle": "agents_hire", "workspace": s.ws.handle, "value": true, "confirmToken": tok }).to_string().as_bytes(),
        "tunnel",
    );
    assert_refused(&r, "403 Forbidden", super::PHONE_ON);
    // One of the five route toggles, and an App core, the same.
    for b in [
        json!({ "toggle": "dns_manage", "workspace": s.ws.handle, "value": true }),
        json!({ "toggle": "app_core", "workspace": s.ws.handle, "cores": { "db": true } }),
        json!({ "toggle": "db_agent_create", "workspace": s.ws.handle, "value": 1 }),
    ] {
        let r = super::set_route(caller.clone(), Some(s.phone.clone()), b.to_string().as_bytes(), "tunnel");
        assert_refused(&r, "403 Forbidden", super::PHONE_ON);
    }
    // The desktop-only set: its own code.
    let r = super::set_route(caller.clone(), Some(s.phone.clone()), json!({ "toggle": "vault_manage", "workspace": s.ws.handle, "value": true }).to_string().as_bytes(), "tunnel");
    assert_refused(&r, "403 Forbidden", super::DESKTOP_ONLY);
    let r = super::set_route(caller.clone(), Some(s.phone.clone()), json!({ "toggle": "fence", "workspace": s.ws.handle, "value": false }).to_string().as_bytes(), "tunnel");
    assert_refused(&r, "403 Forbidden", super::DESKTOP_ONLY);
    // The same ON from the desktop, with the person present, goes through.
    let tok = loosen_token(&s.ws, "agents_hire", &format!("connect:{}", s.owner));
    let r = super::set_route(caller.clone(), None, json!({ "toggle": "agents_hire", "workspace": s.ws.handle, "value": true, "confirmToken": tok }).to_string().as_bytes(), "tunnel");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hire_on(&s.ws), 1);
    // OFF from the phone: a tap.
    let r = super::set_route(caller, Some(s.phone.clone()), json!({ "toggle": "agents_hire", "workspace": s.ws.handle, "value": false }).to_string().as_bytes(), "tunnel");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hire_on(&s.ws), 0);
}

fn operate_on(ws: &Ws) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT agents_can_operate_compute FROM projects WHERE id = ?1", rusqlite::params![ws.id], |r| r.get(0)).expect("row")
}

/// "Let this agent operate compute nodes" ON is desktop-only (the
/// Steward's 11-30 ruling). The phone build in TestFlight still offers ON
/// for it, so POST /cli/agent-access/request-on itself answers
/// `desktop_only` (the phone shows "Turn it on from the desktop."), as for
/// compute_manage and vault_manage; `/set` from the phone the same. OFF
/// from the phone stays a tap; the desktop turns it on with a confirm.
#[test]
fn compute_operate_on_is_desktop_only_and_off_from_a_phone_is_a_tap() {
    let s = setup();
    let caller = Caller::Login { username: s.owner.clone() };
    let ask_body = json!({ "workspace": s.ws.handle, "toggle": "compute_operate" }).to_string();
    let r = super::tcp::handle(super::REQUEST_ON, &Door::Phone(s.phone.clone()), true, ask_body.as_bytes());
    assert_refused(&r, "403 Forbidden", super::DESKTOP_ONLY);
    assert!(body(&r)["error"]["hint"].as_str().expect("hint").contains("operate compute nodes"), "{}", r.body);
    let on = json!({ "toggle": "compute_operate", "workspace": s.ws.handle, "value": true }).to_string();
    let r = super::set_route(caller.clone(), Some(s.phone.clone()), on.as_bytes(), "tunnel");
    assert_refused(&r, "403 Forbidden", super::DESKTOP_ONLY);
    // A confirm from the phone's login changes nothing either.
    let tok = loosen_token(&s.ws, "compute_operate", &format!("connect:{}", s.owner));
    let with_tok = json!({ "toggle": "compute_operate", "workspace": s.ws.handle, "value": true, "confirmToken": tok }).to_string();
    let r = super::set_route(caller.clone(), Some(s.phone.clone()), with_tok.as_bytes(), "tunnel");
    assert_refused(&r, "403 Forbidden", super::DESKTOP_ONLY);
    assert_eq!(operate_on(&s.ws), 0);
    // The desktop, with the person present, turns it on.
    let tok = loosen_token(&s.ws, "compute_operate", &format!("connect:{}", s.owner));
    let with_tok = json!({ "toggle": "compute_operate", "workspace": s.ws.handle, "value": true, "confirmToken": tok }).to_string();
    let r = super::set_route(caller.clone(), None, with_tok.as_bytes(), "tunnel");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(operate_on(&s.ws), 1);
    // OFF from the phone: a tap.
    let off = json!({ "toggle": "compute_operate", "workspace": s.ws.handle, "value": false }).to_string();
    let r = super::set_route(caller, Some(s.phone.clone()), off.as_bytes(), "tunnel");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(operate_on(&s.ws), 0);
}

#[test]
fn off_from_a_phone_keeps_the_owner_rules() {
    let s = setup();
    let admin = login("adm", Role::Admin);
    let (_, admin_phone) = pair(&admin, "dev-adm");
    // "Let this agent manage its Apps' users" is owner-only both ways.
    let r = super::set_route(
        Caller::Login { username: admin },
        Some(admin_phone),
        json!({ "toggle": "app_users", "workspace": s.ws.handle, "value": false }).to_string().as_bytes(),
        "tunnel",
    );
    assert_refused(&r, "403 Forbidden", "owner_only");
}

#[test]
fn set_takes_the_five_route_toggles_with_their_routes_rules() {
    let s = setup();
    let ws_path = format!("/tmp/aa-{}", s.ws.handle);
    let owner = Caller::Login { username: s.owner.clone() };
    let stamp = format!("connect:{}", s.owner);
    for (toggle, column) in [
        ("remote_instruct", "allow_remote_instruct"),
        ("dns_manage", "dns_manage_enabled"),
        ("create_connections", "agents_can_create_connections"),
        ("mail_manage", "mail_manage_enabled"),
    ] {
        let tok = loosen_token(&s.ws, toggle, &stamp);
        let r = super::set_route(owner.clone(), None, json!({ "toggle": toggle, "workspace": s.ws.handle, "value": true, "confirmToken": tok }).to_string().as_bytes(), "loopback");
        assert_eq!(r.status, "200 OK", "{toggle}: {}", r.body);
        assert_eq!(body(&r)["toggle"], toggle);
        let on: i64 = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(&format!("SELECT {column} FROM projects WHERE path = ?1"), rusqlite::params![ws_path], |r| r.get(0)).expect("row")
        };
        assert_eq!(on, 1, "{toggle}");
    }
    let tok = loosen_token(&s.ws, "db_agent_create", &stamp);
    let r = super::set_route(owner, None, json!({ "toggle": "db_agent_create", "workspace": s.ws.handle, "value": true, "confirmToken": tok }).to_string().as_bytes(), "loopback");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let access: String = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT db_agent_access FROM projects WHERE id = ?1", rusqlite::params![s.ws.id], |r| r.get(0)).expect("row")
    };
    assert_eq!(access, "write");
    // A Member: the old routes' Admin floor (OFF needs no confirm).
    let member = login("mem", Role::Member);
    let r = super::set_route(Caller::Login { username: member }, None, json!({ "toggle": "dns_manage", "workspace": s.ws.handle, "value": false }).to_string().as_bytes(), "loopback");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
}

#[test]
fn master_allows_names_the_server_wide_masters() {
    let _home = crate::test_support::TempHome::new();
    k2_core::app_settings::update(json!({ "allowRemoteInstruct": false, "dnsManageEnabled": true, "agentsCanCreateConnections": false })).expect("settings");
    assert_eq!(super::master_allows(), ["dns_manage"]);
    k2_core::app_settings::update(json!({ "allowRemoteInstruct": true, "agentsCanCreateConnections": true })).expect("settings");
    assert_eq!(super::master_allows(), ["remote_instruct", "dns_manage", "create_connections"]);
}

// ── enrolment ───────────────────────────────────────────────────────

#[test]
fn only_the_persons_own_desktop_login_enrols() {
    let _home = crate::test_support::TempHome::new();
    let user = login("en", Role::Owner);
    let (_, phone) = pair(&user, "dev-en");
    for door in [Door::Phone(phone), Door::Owner, Door::Passport, Door::Invalid] {
        assert_refused(&keys::challenge(&door, &json!({ "deviceId": "dev-en" })), "403 Forbidden", keys::DESKTOP_ONLY_CODE);
        assert_refused(&keys::add(&door, &json!({}), fake_attest), "403 Forbidden", keys::DESKTOP_ONLY_CODE);
    }
    let member = login("enm", Role::Member);
    let (_, door) = desktop(&member);
    assert_refused(&keys::challenge(&door, &json!({})), "403 Forbidden", "approver_role_required");
}

#[test]
fn enrolling_needs_the_person_present() {
    let _home = crate::test_support::TempHome::new();
    let user = login("ep", Role::Admin);
    pair(&user, "dev-ep");
    let (_, door) = desktop(&user);
    let k = PhoneKeys::new();
    let c = challenge_of(&door, "dev-ep");
    // No confirm: refused with the action and binding the client needs.
    let r = keys::add(&door, &json!({ "bundle": bundle(&c, &k), "deviceId": "dev-ep" }), fake_attest);
    assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
    assert_eq!(body(&r)["error"]["action"], keys::ENROL_CONFIRM);
    assert_eq!(body(&r)["error"]["secretId"], format!("{user}:dev-ep"));
    // A confirm for another phone doesn't count.
    let tok = confirm(keys::ENROL_CONFIRM, &format!("{user}:dev-other"), &format!("connect:{user}"));
    let r = keys::add(&door, &json!({ "bundle": bundle(&c, &k), "deviceId": "dev-ep", "confirmToken": tok }), fake_attest);
    assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
    // The challenge wasn't spent by those refusals: with a confirm it enrols.
    let r = keys::add(&door, &add_body(&c, &k, &user, "dev-ep"), fake_attest);
    assert_eq!(r.status, "200 OK", "{}", r.body);
}

#[test]
fn a_challenge_is_for_one_login_session_one_phone_once_and_short() {
    let _home = crate::test_support::TempHome::new();
    let user = login("ch", Role::Admin);
    pair(&user, "dev-ch");
    pair(&user, "dev-ch2");
    let k = PhoneKeys::new();
    let (_, door) = desktop(&user);
    let c = challenge_of(&door, "dev-ch");
    // Another session of the same person can't use it (and it is gone).
    let (_, other) = desktop(&user);
    let r = keys::add(&other, &add_body(&c, &k, &user, "dev-ch"), fake_attest);
    assert_refused(&r, "403 Forbidden", "approver_challenge_unknown");
    let r = keys::add(&door, &add_body(&c, &k, &user, "dev-ch"), fake_attest);
    assert_refused(&r, "403 Forbidden", "approver_challenge_unknown");
    // Made for one phone: another phone's id is refused.
    let c = challenge_of(&door, "dev-ch");
    let r = keys::add(&door, &add_body(&c, &k, &user, "dev-ch2"), fake_attest);
    assert_refused(&r, "403 Forbidden", "attestation_challenge_mismatch");
    // Once.
    let c = challenge_of(&door, "dev-ch");
    let ok = keys::add(&door, &add_body(&c, &k, &user, "dev-ch"), fake_attest);
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    let again = keys::add(&door, &add_body(&c, &PhoneKeys::new(), &user, "dev-ch"), fake_attest);
    assert_refused(&again, "403 Forbidden", "approver_challenge_unknown");
    // The challenge is SHA-256(nonce ‖ device id).
    let Door::Desktop { username, session_id } = &door else { panic!("desktop") };
    let now = k2_core::overlay::now_secs();
    let (nonce, c) = keys::issue_challenge(session_id, username, "dev-ch", now).expect("challenge");
    assert_eq!(c, keys::bound_challenge(&nonce, "dev-ch"));
    assert_ne!(c, keys::bound_challenge(&nonce, "dev-ch2"));
    // Short: an expired one is refused.
    let r = keys::take_challenge(&c, session_id, username, "dev-ch", now + keys::CHALLENGE_SECS + 1).expect_err("expired");
    assert_eq!(r.0, "approver_challenge_expired");
    // Not one we issued.
    assert_eq!(keys::take_challenge(&[9u8; 32], session_id, username, "dev-ch", now).expect_err("unknown").0, "approver_challenge_unknown");
}

#[test]
fn the_device_must_be_a_paired_phone_and_the_attestation_is_checked() {
    let _home = crate::test_support::TempHome::new();
    let user = login("dv", Role::Owner);
    pair(&user, "dev-dv");
    let (_, door) = desktop(&user);
    let k = PhoneKeys::new();
    assert_refused(&keys::challenge(&door, &json!({ "deviceId": "not-paired" })), "409 Conflict", "approver_device_not_paired");
    let c = challenge_of(&door, "dev-dv");
    let r = keys::add(&door, &add_body(&c, &k, &user, "not-paired"), fake_attest);
    assert_refused(&r, "409 Conflict", "approver_device_not_paired");
    // The real App Attest check refuses a bundle with no real attestation.
    let r = keys::add(&door, &add_body(&c, &k, &user, "dev-dv"), keys::app_attest);
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(code(&r).starts_with("attestation_"), "{}", r.body);
    // Android is refused by name until its verifier lands.
    let r = keys::add(&door, &json!({ "bundle": { "format": "android-key-attestation" }, "deviceId": "dev-dv" }), fake_attest);
    assert_refused(&r, "400 Bad Request", "attestation_format_unsupported");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = cu::user_uuid(&user).expect("store").expect("id");
    assert!(store::for_person(&conn, &id).expect("keys").is_empty(), "nothing was stored");
}

#[test]
fn enrolling_a_phone_again_replaces_its_keys_and_ends_its_requests() {
    let s = setup();
    let id = asked(&s.phone, &s.ws, "agents_hire");
    let fresh = PhoneKeys::new();
    enrol(&s.owner, &s.phone.device_id, &fresh);
    let person = cu::user_uuid(&s.owner).expect("store").expect("id");
    let ids: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::for_person(&conn, &person).expect("keys").into_iter().map(|k| k.key_id).collect()
    };
    assert!(ids.contains(&fresh.bio_id()) && !ids.contains(&s.keys.bio_id()), "{ids:?}");
    assert_eq!(on_row(&id).state, store::state::REFUSED);
    assert_eq!(carrier_row(&id).state.as_str(), "cancelled");
}

#[test]
fn keys_go_when_the_phone_is_unpaired() {
    let s = setup();
    let id = cu::user_uuid(&s.owner).expect("store").expect("id");
    let count = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::for_person(&conn, &id).expect("keys").len()
    };
    assert_eq!(count(), 2, "a phone enrols two keys");
    let sessions = cu::device_sessions(Some(&s.owner)).expect("phones");
    let sid = sessions.iter().find(|d| d.device_id == s.phone.device_id).expect("paired").id.clone();
    cu::revoke_device_session(&sid, None).expect("unpair");
    assert_eq!(count(), 0, "unpairing deletes the phone's keys");
}

#[test]
fn keys_go_when_the_person_is_demoted_or_removed() {
    let _home = crate::test_support::TempHome::new();
    let count_for = |user: &str| {
        let id = cu::user_uuid(user).ok().flatten();
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::all(&conn).expect("keys").into_iter().filter(|k| Some(&k.person_id) == id.as_ref() || k.person_login == user).count()
    };
    let a = login("dem", Role::Admin);
    pair(&a, "dev-dem");
    enrol(&a, "dev-dem", &PhoneKeys::new());
    assert_eq!(count_for(&a), 2);
    cu::set_role(&a, Role::Member).expect("demote");
    assert_eq!(count_for(&a), 0, "a Member holds no approver keys");

    let b = login("rem", Role::Admin);
    pair(&b, "dev-rem");
    enrol(&b, "dev-rem", &PhoneKeys::new());
    assert_eq!(count_for(&b), 2);
    cu::remove_user(&b).expect("remove");
    assert_eq!(count_for(&b), 0, "removing the person deletes their keys");
}

#[test]
fn list_and_remove_are_the_persons_own_and_removing_ends_waiting_requests() {
    let s = setup();
    let id = asked(&s.phone, &s.ws, "agents_hire");
    let other = login("oth", Role::Admin);
    let (_, other_door) = desktop(&other);
    let r = keys::list(&other_door);
    assert_eq!(body(&r)["keys"].as_array().expect("keys").len(), 0, "{}", r.body);
    let r = keys::remove(&other_door, &json!({ "keyId": s.keys.bio_id() }));
    assert_refused(&r, "404 Not Found", "approver_key_not_found");
    let r = keys::list(&Door::Phone(s.phone.clone()));
    assert_eq!(body(&r)["keys"].as_array().expect("keys").len(), 2, "{}", r.body);
    let r = keys::remove(&Door::Phone(s.phone.clone()), &json!({ "keyId": s.keys.pass_id() }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(body(&r)["removed"], 2, "a phone's pair goes together");
    assert_eq!(on_row(&id).state, store::state::REFUSED, "its waiting request ended");
    assert_eq!(carrier_row(&id).state.as_str(), "cancelled");
}

// ── request-on ──────────────────────────────────────────────────────

#[test]
fn request_on_refusals() {
    let s = setup();
    // Not a phone.
    let (_, door) = desktop(&s.owner);
    let r = super::tcp::handle(super::REQUEST_ON, &door, true, json!({ "workspace": s.ws.handle, "toggle": "agents_hire" }).to_string().as_bytes());
    assert_refused(&r, "403 Forbidden", "phone_only");
    // POST only.
    let r = super::tcp::handle(super::REQUEST_ON, &Door::Phone(s.phone.clone()), false, b"");
    assert_eq!(r.status, "405 Method Not Allowed");
    // The desktop-only set.
    for t in ["vault_manage", "compute_manage", "compute_operate"] {
        assert_refused(&ask(&s.phone, &s.ws, t).expect_err(t), "403 Forbidden", super::DESKTOP_ONLY);
    }
    // Not an Agent-tab switch.
    assert_refused(&ask(&s.phone, &s.ws, "chat_manage").expect_err("chat"), "400 Bad Request", "not_a_phone_switch");
    // An unknown workspace.
    let r = request_on::issue(&s.phone, &json!({ "workspace": "nope-nope", "toggle": "agents_hire" }), &server(), 0).expect_err("ws");
    assert_refused(&r, "404 Not Found", "workspace_not_found");
    // An Admin can't raise an owner-only switch.
    let admin = login("ra", Role::Admin);
    let (_, admin_phone) = pair(&admin, "dev-ra");
    assert_refused(&ask(&admin_phone, &s.ws, "apps_build").expect_err("owner"), "403 Forbidden", "owner_only");
    // No key from this phone.
    let r = ask(&admin_phone, &s.ws, "agents_hire").expect_err("no key");
    assert_refused(&r, "403 Forbidden", request_on::NO_KEY);
    assert!(body(&r)["error"]["hint"].as_str().expect("hint").contains("approve keys enrol"), "the hint names the desktop step");
    // The owner's other phone has no key either (keys are per phone).
    let (_, second) = pair(&s.owner, "dev-second");
    assert_refused(&ask(&second, &s.ws, "agents_hire").expect_err("other phone"), "403 Forbidden", request_on::NO_KEY);
}

#[test]
fn request_on_writes_the_payload_with_the_face_id_key_only() {
    let s = setup();
    let v = ask(&s.phone, &s.ws, "agents_hire").unwrap_or_else(|r| panic!("asked: {} {}", r.status, r.body));
    assert_eq!(v["approverKeys"], json!([s.keys.bio_id()]), "the Face ID key only, never the passcode key");
    let req = carrier_row(v["id"].as_str().expect("id"));
    let p = k2_approve::payload::parse(&req.payload).expect("strict");
    assert_eq!(p.kind, "k2.agent.access");
    assert_eq!(p.approver, s.owner);
    assert_eq!(p.answer_by_at - p.issued_at, request_on::ANSWER_SECS);
    let txt = k2_approve::describe::text(&p);
    assert!(txt.starts_with(&format!("Turn ON Let this agent hire agents for {} in {} on Test Mac\n", s.ws.handle, s.ws.handle)), "{txt}");
    let names: Vec<&str> = p.body.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["server_id", "server_name", "workspace", "agent", "toggle", "label", "value"]);
}

// ── the signed answer ───────────────────────────────────────────────

#[test]
fn a_good_signature_applies_once() {
    let s = setup();
    let id = asked(&s.phone, &s.ws, "agents_hire");
    let rec = record(&carrier_row(&id).payload, &s.keys.bio);
    let r = answer_now(&s.owner, &id, &approve_body(&rec));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(body(&r)["applied"], true);
    assert_eq!(hire_on(&s.ws), 1);
    assert_eq!(carrier_row(&id).state.as_str(), "approved");
    // The same record again: the nonce is spent.
    let r = answer_now(&s.owner, &id, &approve_body(&rec));
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
}

#[test]
fn two_answers_never_both_apply() {
    let s = setup();
    let id = asked(&s.phone, &s.ws, "agents_hire");
    let rec = record(&carrier_row(&id).payload, &s.keys.bio);
    let results: Vec<String> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..4)
            .map(|_| {
                let (owner, id, rec) = (s.owner.clone(), id.clone(), rec.clone());
                sc.spawn(move || answer_now(&owner, &id, &approve_body(&rec)).status.to_string())
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("thread")).collect()
    });
    assert_eq!(results.iter().filter(|s| s.as_str() == "200 OK").count(), 1, "exactly one applies: {results:?}");
    assert_eq!(burned(&id), 1);
}

#[test]
fn the_signature_check_refuses_other_bytes() {
    let s = setup();
    let id = asked(&s.phone, &s.ws, "agents_hire");
    let payload = carrier_row(&id).payload;
    let mut other = payload.clone();
    let n = other.len() - 3;
    other[n] ^= 1;
    use base64::Engine;
    let e = base64::engine::general_purpose::STANDARD;
    let forged = record(&other, &s.keys.bio).replacen(&e.encode(&other), &e.encode(&payload), 1);
    let r = answer_now(&s.owner, &id, &approve_body(&forged));
    assert_refused(&r, "403 Forbidden", "approval_bad_signature");
    assert_eq!(hire_on(&s.ws), 0);
    assert_eq!(carrier_row(&id).state.as_str(), "waiting", "a refused answer changes nothing");
}

#[test]
fn only_the_face_id_key_from_that_phone_is_trusted() {
    let s = setup();
    // The payload lists the passcode key too: only the store's Face ID
    // filter stands between a passcode signature and the change.
    let id = craft(&s.phone, &s.ws, "agents_hire", &[s.keys.bio_id(), s.keys.pass_id()]);
    let payload = carrier_row(&id).payload;
    let r = answer_now(&s.owner, &id, &approve_body(&record(&payload, &s.keys.pass)));
    assert_refused(&r, "403 Forbidden", "approval_unknown_key");
    // A key nobody enrolled.
    let r = answer_now(&s.owner, &id, &approve_body(&record(&payload, &signing_key())));
    assert_refused(&r, "403 Forbidden", "approval_unknown_key");
    assert_eq!(hire_on(&s.ws), 0);
    // A decline changes nothing either.
    let decline = json!({ "decision": "decline" }).as_object().expect("obj").clone();
    let r = answer_now(&s.owner, &id, &decline);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(body(&r)["applied"], false);
    assert_eq!(hire_on(&s.ws), 0);
}

#[test]
fn an_approval_for_another_server_is_refused() {
    let s = setup();
    let other = Server { id: "00000000000000ff".into(), name: "Test Mac".into() };
    let v = request_on::issue(&s.phone, &json!({ "workspace": s.ws.handle, "toggle": "agents_hire" }), &other, k2_core::overlay::now_secs())
        .unwrap_or_else(|r| panic!("asked: {} {}", r.status, r.body));
    let id = v["id"].as_str().expect("id").to_string();
    let rec = record(&carrier_row(&id).payload, &s.keys.bio);
    let r = answer_now(&s.owner, &id, &approve_body(&rec));
    assert_refused(&r, "403 Forbidden", answer::WRONG_SERVER);
    assert_eq!(hire_on(&s.ws), 0);
}

#[test]
fn an_expired_answer_changes_nothing() {
    let s = setup();
    let id = asked(&s.phone, &s.ws, "agents_hire");
    let req = carrier_row(&id);
    let rec = record(&req.payload, &s.keys.bio);
    let r = answer::answer_at(&s.owner, &req.person_id, &req, &approve_body(&rec), &server().id, req.answer_by + 1);
    assert_refused(&r, "409 Conflict", k2_core::approve_requests::codes::EXPIRED);
    assert_eq!(hire_on(&s.ws), 0);
    let e = answer::verify(&on_row(&id), &req, rec.as_bytes(), &server().id, req.answer_by + 1).expect_err("late");
    assert_eq!(code(&e), "approval_expired");
}

/// The locked step on its own: a valid, verified approval, then one thing
/// changes before the write. Nothing applies and the nonce is not burned.
fn verified(s: &Setup, id: &str) -> (k2_approve::verify::Verified, String) {
    let req = carrier_row(id);
    let rec = record(&req.payload, &s.keys.bio);
    let v = answer::verify(&on_row(id), &req, rec.as_bytes(), &server().id, k2_core::overlay::now_secs())
        .unwrap_or_else(|r| panic!("verifies: {} {}", r.status, r.body));
    (v, rec)
}

fn apply_now(s: &Setup, id: &str, v: &k2_approve::verify::Verified, rec: &str, now: i64) -> CliResponse {
    let who = k2_core::approve_requests::Answered { by: s.owner.clone(), via: "phone".into(), device: None };
    answer::apply(&s.owner, &on_row(id), &carrier_row(id), rec, v, &who, now)
}

#[test]
fn the_locked_step_checks_the_clock_again() {
    let s = setup();
    let id = asked(&s.phone, &s.ws, "agents_hire");
    let (v, rec) = verified(&s, &id);
    let r = apply_now(&s, &id, &v, &rec, carrier_row(&id).answer_by);
    assert_refused(&r, "409 Conflict", k2_core::approve_requests::codes::EXPIRED);
    assert_eq!((hire_on(&s.ws), burned(&id)), (0, 0));
}

#[test]
fn the_locked_step_checks_the_key_and_the_pairing_again() {
    let s = setup();
    let id = asked(&s.phone, &s.ws, "agents_hire");
    let (v, rec) = verified(&s, &id);
    // The key goes between the verify and the write (the request is still
    // waiting: only the locked step's own key check can stop it).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("DELETE FROM approver_keys WHERE device_id = ?1", rusqlite::params![s.phone.device_id]).expect("delete");
    }
    let r = apply_now(&s, &id, &v, &rec, k2_core::overlay::now_secs());
    assert_refused(&r, "403 Forbidden", "approval_unknown_key");
    assert_eq!((hire_on(&s.ws), burned(&id)), (0, 0));
}

#[test]
fn the_locked_step_checks_the_owner_rules_again() {
    let s = setup();
    // An Admin's phone with keys, and a request for an owner-only raise
    // (the rule request-on applies, as if it changed after the ask).
    let admin = login("lk", Role::Admin);
    let device = uniq("dev-");
    let (_, phone) = pair(&admin, &device);
    let k = PhoneKeys::new();
    enrol(&admin, &device, &k);
    let id = craft(&phone, &s.ws, "apps_build", &[k.bio_id()]);
    let req = carrier_row(&id);
    let rec = record(&req.payload, &k.bio);
    let v = answer::verify(&on_row(&id), &req, rec.as_bytes(), &server().id, k2_core::overlay::now_secs())
        .unwrap_or_else(|r| panic!("verifies: {} {}", r.status, r.body));
    let who = k2_core::approve_requests::Answered { by: admin.clone(), via: "phone".into(), device: None };
    let r = answer::apply(&admin, &on_row(&id), &req, &rec, &v, &who, k2_core::overlay::now_secs());
    assert_refused(&r, "403 Forbidden", "owner_only");
    assert_eq!(burned(&id), 0, "a refused re-check burns nothing");
}

#[test]
fn a_get_on_a_mutating_route_is_405() {
    let _home = crate::test_support::TempHome::new();
    for path in super::tcp::POST_ROUTES {
        let r = super::tcp::handle(path, &Door::Owner, false, b"");
        assert_eq!(r.status, "405 Method Not Allowed", "{path}");
    }
    let r = super::tcp::handle(keys::LIST, &Door::Owner, true, b"{}");
    assert_eq!(r.status, "405 Method Not Allowed");
}
