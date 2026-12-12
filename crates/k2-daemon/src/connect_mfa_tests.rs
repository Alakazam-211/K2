//! Two-step sign-in for Connect logins (M1): the switch, the fresh step
//! before set-up, the second step at sign-in, counting in the lockout,
//! checks that couldn't be made (never counted), the token's binding, and
//! recovery codes replaced after a key change. Each test has its own temp
//! HOME (logins, lockout ledger, settings) and an in-memory secret store;
//! times are real time plus whole TOTP steps.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use k2_core::auth_factors::{secrets as fs, totp, FactorError, FactorSecrets};
use k2_core::connect_users;
use k2_core::signin_guard::{self as guard, Door};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::*;
use crate::test_support::TempHome;

/// The secret store: in memory, with a lock switch, and the last seed
/// stored (the authenticator app's copy).
#[derive(Default)]
struct Secrets {
    m: Mutex<HashMap<String, Vec<u8>>>,
    last_seed: Mutex<Option<Vec<u8>>>,
    locked: AtomicBool,
}

impl FactorSecrets for Secrets {
    fn put_new(&self, name: &str, value: &[u8]) -> Result<(), FactorError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(FactorError::VaultLocked);
        }
        let mut m = self.m.lock().expect("secrets");
        if m.contains_key(name) {
            return Err(FactorError::Store("taken".into()));
        }
        if name.starts_with(fs::TOTP_PREFIX) {
            *self.last_seed.lock().expect("seed") = Some(value.to_vec());
        }
        m.insert(name.to_string(), value.to_vec());
        Ok(())
    }
    fn get(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, FactorError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(FactorError::VaultLocked);
        }
        Ok(self.m.lock().expect("secrets").get(name).cloned().map(Zeroizing::new))
    }
    fn destroy(&self, name: &str) -> Result<(), FactorError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(FactorError::VaultLocked);
        }
        self.m.lock().expect("secrets").remove(name);
        Ok(())
    }
}

const PW: &str = "password1";
const INGRESS: &str = "tunnel";

struct World {
    _home: TempHome,
    s: Secrets,
    /// Real time at the start, on a step boundary plus 1 s.
    t0: i64,
}

fn world(on: bool) -> World {
    let home = TempHome::new();
    k2_core::app_settings::update(json!({ "connectMfa": on })).expect("switch");
    let now = guard::now_secs();
    World { _home: home, s: Secrets::default(), t0: now - now.rem_euclid(30) + 1 }
}

fn cx<'a>(w: &'a World, now: i64, ip: &'a str) -> Cx<'a> {
    Cx { secrets: &w.s, now, ip: Some(ip), known_for: None, ingress: INGRESS, server_name: "box.example" }
}

fn body(r: &CliResponse) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body))
}

fn code(v: &Value) -> &str {
    v["code"].as_str().unwrap_or_else(|| panic!("no code: {v}"))
}

/// A login with a session token.
fn login_with_session(name: &str) -> String {
    connect_users::add_user(name, PW).expect("add");
    connect_users::create_session(name)
}

/// Set up an authenticator for `name` at `now` (a step boundary + 1) and
/// return the seed and the recovery codes.
fn enrol(w: &World, name: &str, now: i64) -> (Vec<u8>, Vec<String>) {
    let b = handle_begin(Some(name.into()), json!({ "password": PW }).to_string().as_bytes(), &cx(w, now, "10.0.0.1"));
    assert_eq!(b.response.status, "200 OK", "{}", b.response.body);
    let seed = w.s.last_seed.lock().expect("seed").clone().expect("a seed was stored");
    let c = totp::code_for_step(&seed, totp::step_at(now as u64));
    let r = handle_confirm(Some(name.into()), json!({ "password": PW, "code": c }).to_string().as_bytes(), &cx(w, now, "10.0.0.1"));
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    let v = body(&r.response);
    let codes = v["recoveryCodes"].as_array().expect("codes").iter().map(|c| c.as_str().expect("str").to_string()).collect();
    (seed, codes)
}

fn totp_at(seed: &[u8], now: i64) -> String {
    totp::code_for_step(seed, totp::step_at(now as u64))
}

/// Sign in with the password at `ingress`; the reply.
fn sign_in(name: &str, ip: &str, ingress: &str) -> crate::connect_users_routes::LoginReply {
    crate::connect_users_routes::handle_login_at(
        json!({ "username": name, "password": PW }).to_string().as_bytes(),
        Some(ip),
        None,
        false,
        ingress,
    )
}

fn mfa_token(name: &str, ip: &str) -> String {
    let r = sign_in(name, ip, INGRESS);
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    assert_eq!(r.outcome, "mfa_required");
    let v = body(&r.response);
    assert_eq!(v["mfaRequired"], json!(true), "{v}");
    assert!(v.get("token").is_none() && v.get("username").is_none(), "no session before the second step: {v}");
    v["mfaToken"].as_str().expect("mfaToken").to_string()
}

fn verify(w: &World, tok: &str, c: &str, now: i64, ip: &str) -> Reply {
    handle_verify(json!({ "mfaToken": tok, "code": c }).to_string().as_bytes(), &cx(w, now, ip))
}

fn account_count(name: &str) -> usize {
    guard::account_count(Door::Connect, &connect_users::signin_account_key(name))
}

// ── the switch ───────────────────────────────────────────────────────────

/// Off: sign-in is as before even for a login with an authenticator, and
/// every route here is 404.
#[test]
fn off_means_todays_sign_in_and_every_route_404s() {
    let w = world(true);
    login_with_session("mfa_off");
    enrol(&w, "mfa_off", w.t0);
    k2_core::app_settings::update(json!({ "connectMfa": false })).expect("off");
    let r = sign_in("mfa_off", "10.0.0.2", INGRESS);
    assert_eq!(r.outcome, "ok");
    assert!(body(&r.response)["token"].is_string(), "{}", r.response.body);
    let c = cx(&w, w.t0, "10.0.0.2");
    for reply in [
        handle_verify(b"{}", &c),
        handle_begin(Some("mfa_off".into()), b"{}", &c),
        handle_confirm(Some("mfa_off".into()), b"{}", &c),
    ] {
        assert_eq!(reply.response.status, "404 Not Found", "{}", reply.response.body);
    }
}

// ── set-up needs a fresh step ────────────────────────────────────────────

/// Begin and confirm each take the password again: a session alone can't
/// set up or swap an authenticator. A wrong password counts. The owner
/// token (no login) is refused.
#[test]
fn begin_and_confirm_need_a_fresh_password_and_a_login() {
    let w = world(true);
    login_with_session("mfa_fresh");
    let c = cx(&w, w.t0, "10.0.0.3");
    let r = handle_begin(None, json!({ "password": PW }).to_string().as_bytes(), &c);
    assert_eq!((r.response.status, code(&body(&r.response))), ("403 Forbidden", "login_required"));
    let before = account_count("mfa_fresh");
    let r = handle_begin(Some("mfa_fresh".into()), json!({ "password": "wrong-one" }).to_string().as_bytes(), &c);
    assert_eq!((r.response.status, code(&body(&r.response))), ("401 Unauthorized", "bad_password"));
    assert_eq!(account_count("mfa_fresh"), before + 1, "a wrong password at begin counts");
    let subject = subject_for("mfa_fresh").unwrap_or_else(|r| panic!("subject: {}", r.body));
    let s = k2_core::db::read(|c| k2_core::auth_factors::summary(c, &subject)).expect("summary");
    assert!(!s.totp_pending, "nothing was started");
    // Begin with the password; confirm with a wrong password, even with
    // the right code, sets nothing up.
    let b = handle_begin(Some("mfa_fresh".into()), json!({ "password": PW }).to_string().as_bytes(), &c);
    assert_eq!(b.response.status, "200 OK", "{}", b.response.body);
    let v = body(&b.response);
    assert!(v["otpauthUri"].as_str().expect("uri").starts_with("otpauth://totp/"), "{v}");
    let seed = w.s.last_seed.lock().expect("seed").clone().expect("seed");
    let right = totp_at(&seed, w.t0);
    let r = handle_confirm(Some("mfa_fresh".into()), json!({ "password": "wrong-one", "code": right }).to_string().as_bytes(), &c);
    assert_eq!((r.response.status, code(&body(&r.response))), ("401 Unauthorized", "bad_password"));
    assert_eq!(account_count("mfa_fresh"), before + 2, "a wrong password at confirm counts");
    let s = k2_core::db::read(|c| k2_core::auth_factors::summary(c, &subject)).expect("summary");
    assert!(s.totp_enrolled_at.is_none(), "not set up without the password");
    let r = handle_confirm(None, json!({ "password": PW, "code": right }).to_string().as_bytes(), &c);
    assert_eq!(r.response.status, "403 Forbidden");
}

/// With an authenticator already set up, begin also needs a code from it
/// (or a recovery code); a wrong one counts and starts nothing.
#[test]
fn begin_needs_the_current_authenticator_when_one_is_set_up() {
    let w = world(true);
    login_with_session("mfa_swap");
    let (seed, codes) = enrol(&w, "mfa_swap", w.t0);
    let t = w.t0 + 30;
    let c = cx(&w, t, "10.0.0.4");
    let r = handle_begin(Some("mfa_swap".into()), json!({ "password": PW }).to_string().as_bytes(), &c);
    assert_eq!((r.response.status, code(&body(&r.response))), ("400 Bad Request", "current_code_required"));
    let before = account_count("mfa_swap");
    let wrong = if totp_at(&seed, t) == "000000" { "111111" } else { "000000" };
    let r = handle_begin(Some("mfa_swap".into()), json!({ "password": PW, "code": wrong }).to_string().as_bytes(), &c);
    assert_eq!((r.response.status, code(&body(&r.response))), ("401 Unauthorized", "mfa_wrong_code"));
    assert_eq!(account_count("mfa_swap"), before + 1, "the wrong current code counts (the right password doesn't)");
    let subject = subject_for("mfa_swap").unwrap_or_else(|r| panic!("subject: {}", r.body));
    assert!(!k2_core::db::read(|c| k2_core::auth_factors::summary(c, &subject)).expect("summary").totp_pending);
    // The current authenticator's code passes; so does a recovery code.
    let r = handle_begin(Some("mfa_swap".into()), json!({ "password": PW, "code": totp_at(&seed, t) }).to_string().as_bytes(), &c);
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    let r = handle_begin(Some("mfa_swap".into()), json!({ "password": PW, "code": codes[0] }).to_string().as_bytes(), &c);
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
}

/// Confirm: the first code from the new authenticator; a wrong one counts.
/// On success: ten recovery codes, once, and every session of the login
/// ends (its epoch moves).
#[test]
fn confirm_sets_up_issues_codes_and_ends_every_session() {
    let w = world(true);
    let session = login_with_session("mfa_conf");
    let c = cx(&w, w.t0, "10.0.0.5");
    let b = handle_begin(Some("mfa_conf".into()), json!({ "password": PW }).to_string().as_bytes(), &c);
    assert_eq!(b.response.status, "200 OK", "{}", b.response.body);
    let seed = w.s.last_seed.lock().expect("seed").clone().expect("seed");
    let right = totp_at(&seed, w.t0);
    let wrong = if right == "123456" { "654321" } else { "123456" };
    let before = account_count("mfa_conf");
    let r = handle_confirm(Some("mfa_conf".into()), json!({ "password": PW, "code": wrong }).to_string().as_bytes(), &c);
    assert_eq!((r.response.status, code(&body(&r.response))), ("401 Unauthorized", "mfa_wrong_code"));
    assert_eq!(account_count("mfa_conf"), before + 1, "a wrong confirm code counts");
    assert_eq!(connect_users::validate_session(&session).as_deref(), Some("mfa_conf"), "nothing ended yet");
    let epoch = connect_users::live_user_epoch("mfa_conf").expect("epoch");
    let r = handle_confirm(Some("mfa_conf".into()), json!({ "password": PW, "code": right }).to_string().as_bytes(), &c);
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    let v = body(&r.response);
    assert_eq!(v["enabled"], json!(true));
    assert_eq!(v["signInAgain"], json!(true));
    assert_eq!(v["recoveryCodes"].as_array().expect("codes").len(), 10, "{v}");
    assert_eq!(connect_users::validate_session(&session), None, "the session that set it up ended too");
    assert_eq!(connect_users::live_user_epoch("mfa_conf"), Some(epoch + 1), "the epoch moved");
}

// ── the second step at sign-in ───────────────────────────────────────────

/// The password alone gives no session; the token and a right code do,
/// once.
#[test]
fn sign_in_owes_a_second_step_and_verify_signs_in_once() {
    let w = world(true);
    login_with_session("mfa_in");
    let (seed, _) = enrol(&w, "mfa_in", w.t0);
    let tok = mfa_token("mfa_in", "10.0.0.6");
    assert!(k2_core::token_prefixes::is_shaped(k2_core::token_prefixes::MFA_TOKEN_PREFIX, &tok), "{tok}");
    let t = w.t0 + 30;
    let r = verify(&w, &tok, &totp_at(&seed, t), t, "10.0.0.6");
    assert_eq!((r.response.status, r.outcome), ("200 OK", "ok"), "{}", r.response.body);
    let v = body(&r.response);
    let session = v["token"].as_str().expect("token");
    assert_eq!(connect_users::validate_session(session).as_deref(), Some("mfa_in"));
    assert_eq!(v["secondStep"], json!("totp"));
    assert_eq!(v["mustChangePassword"], json!(false));
    let r = verify(&w, &tok, &totp_at(&seed, t + 30), t + 30, "10.0.0.6");
    assert_eq!(code(&body(&r.response)), "mfa_token_invalid", "a token is used once");
    // A login with no authenticator signs in as before.
    connect_users::add_user("mfa_none", PW).expect("add");
    let r = sign_in("mfa_none", "10.0.0.6", INGRESS);
    assert_eq!(r.outcome, "ok");
}

/// A phone's device sign-in (`device`, loginAsDevice) with a second step
/// owed gets `mfaRequired` like any login: no device session (and no
/// session at all) is minted before `/cli/auth/mfa/verify`, and the verify
/// answers with an ordinary session, never a device one.
#[test]
fn a_device_login_meets_the_second_step_and_mints_no_device_session_first() {
    let w = world(true);
    login_with_session("mfa_dev");
    let (seed, _) = enrol(&w, "mfa_dev", w.t0);
    let devices = || connect_users::device_sessions(Some("mfa_dev")).expect("device sessions").len();
    assert_eq!(devices(), 0, "no phone yet");
    let r = crate::connect_users_routes::handle_login_full(
        json!({ "username": "mfa_dev", "password": PW, "device": { "id": "phone-1", "name": "Test phone" } }).to_string().as_bytes(),
        Some("10.0.0.9"),
        None,
        false,
        false,
        INGRESS,
    );
    assert_eq!((r.response.status, r.outcome), ("200 OK", "mfa_required"), "{}", r.response.body);
    let v = body(&r.response);
    assert_eq!(v["mfaRequired"], json!(true), "{v}");
    assert!(v.get("token").is_none() && v.get("deviceToken").is_none() && v.get("username").is_none(), "no session of any kind before the second step: {v}");
    assert_eq!(devices(), 0, "no device session before the second step");
    let tok = v["mfaToken"].as_str().expect("mfaToken").to_string();
    let t = w.t0 + 30;
    let r = verify(&w, &tok, &totp_at(&seed, t), t, "10.0.0.9");
    assert_eq!((r.response.status, r.outcome), ("200 OK", "ok"), "{}", r.response.body);
    let session = body(&r.response)["token"].as_str().expect("token").to_string();
    assert_eq!(connect_users::validate_session(&session).as_deref(), Some("mfa_dev"), "an ordinary session");
    assert!(connect_users::validate_device_session(&session).is_none(), "not a device session");
    assert_eq!(devices(), 0, "the verify mints no device session either");
}

/// A recovery code passes the second step once and says how many are
/// left.
#[test]
fn a_recovery_code_signs_in_once_and_reports_what_is_left() {
    let w = world(true);
    login_with_session("mfa_rec");
    let (_, codes) = enrol(&w, "mfa_rec", w.t0);
    let tok = mfa_token("mfa_rec", "10.0.0.7");
    let r = verify(&w, &tok, &codes[3], w.t0 + 30, "10.0.0.7");
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    let v = body(&r.response);
    assert_eq!((v["secondStep"].clone(), v["recoveryCodesLeft"].clone()), (json!("recovery"), json!(9)));
    let tok = mfa_token("mfa_rec", "10.0.0.7");
    let r = verify(&w, &tok, &codes[3], w.t0 + 30, "10.0.0.7");
    assert_eq!(code(&body(&r.response)), "mfa_wrong_code", "a used code is spent");
}

/// The order is fixed: password, second step, then the restricted session
/// of a login that must change its password.
#[test]
fn a_must_change_login_meets_the_second_step_first() {
    let w = world(true);
    login_with_session("mfa_must");
    let (seed, _) = enrol(&w, "mfa_must", w.t0);
    connect_users::set_must_change_password("mfa_must", true).expect("flag");
    let tok = mfa_token("mfa_must", "10.0.0.8");
    let t = w.t0 + 30;
    let r = verify(&w, &tok, &totp_at(&seed, t), t, "10.0.0.8");
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    assert_eq!(body(&r.response)["mustChangePassword"], json!(true));
}

// ── counting ─────────────────────────────────────────────────────────────

/// Wrong second-step codes count on the account (all addresses), a token
/// ends at its fifth, and twenty in the window lock the login everywhere.
#[test]
fn wrong_codes_count_on_the_account_and_twenty_lock_it() {
    let w = world(true);
    login_with_session("mfa_cnt");
    let (seed, _) = enrol(&w, "mfa_cnt", w.t0);
    let t = w.t0 + 30;
    let right = totp_at(&seed, t);
    let wrong = if right == "999999" { "888888" } else { "999999" };
    let start = account_count("mfa_cnt");
    let mut n = 0usize;
    for round in 0..4 {
        let tok = mfa_token("mfa_cnt", &format!("10.1.{round}.1"));
        for i in 0..MAX_WRONG_PER_TOKEN {
            // A new address each time: no pair reaches its limit of 5.
            let r = verify(&w, &tok, wrong, t, &format!("10.2.{round}.{i}"));
            n += 1;
            if n < guard::ACCOUNT_LIMIT {
                assert_eq!(account_count("mfa_cnt"), start + n, "wrong code {n} counted");
                assert_eq!(code(&body(&r.response)), "mfa_wrong_code", "wrong code {n}");
            } else {
                // The twentieth sets the account's lock (its tally starts
                // again under the lock).
                let key = connect_users::signin_account_key("mfa_cnt");
                assert!(guard::account_lock_secs(Door::Connect, &key).is_some(), "the account is locked: {}", r.response.body);
            }
        }
        if n < guard::ACCOUNT_LIMIT {
            let r = verify(&w, &tok, &right, t, &format!("10.1.{round}.1"));
            assert_eq!(code(&body(&r.response)), "mfa_token_invalid", "the token ended at its fifth wrong code");
        }
    }
    assert_eq!(n, guard::ACCOUNT_LIMIT);
    // Locked for everyone: the right password is refused at a new address.
    let r = sign_in("mfa_cnt", "10.9.9.9", INGRESS);
    assert_eq!(r.response.status, "423 Locked", "{}", r.response.body);
}

/// A check that couldn't be made is never counted, and the token stays:
/// the vault locked, and recovery codes made under a key this server no
/// longer holds.
#[test]
fn checks_that_cant_be_made_are_not_counted() {
    let w = world(true);
    login_with_session("mfa_nc");
    let (seed, codes) = enrol(&w, "mfa_nc", w.t0);
    let tok = mfa_token("mfa_nc", "10.0.0.9");
    let start = account_count("mfa_nc");
    w.s.locked.store(true, Ordering::SeqCst);
    let t = w.t0 + 30;
    let r = verify(&w, &tok, &totp_at(&seed, t), t, "10.0.0.9");
    assert_eq!((r.response.status, code(&body(&r.response)), r.outcome), ("503 Service Unavailable", "vault_locked", "vault_locked"));
    w.s.locked.store(false, Ordering::SeqCst);
    assert_eq!(account_count("mfa_nc"), start, "a locked vault is not a wrong code");
    // The recovery-code key is gone (a vault restore without it).
    w.s.destroy(fs::RECOVERY_KEY).expect("destroy key");
    let r = verify(&w, &tok, &codes[0], t, "10.0.0.9");
    assert_eq!((r.response.status, code(&body(&r.response)), r.outcome), ("409 Conflict", "mfa_record_damaged", "record_damaged"));
    assert_eq!(account_count("mfa_nc"), start, "codes from an old key are not wrong codes");
    // The token survived both.
    let r = verify(&w, &tok, &totp_at(&seed, t), t, "10.0.0.9");
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
}

/// After an authenticator pass, recovery codes made under another key are
/// replaced and returned once; the new ones work.
#[test]
fn recovery_codes_from_an_old_key_are_replaced_after_an_authenticator_pass() {
    let w = world(true);
    login_with_session("mfa_re");
    let (seed, old) = enrol(&w, "mfa_re", w.t0);
    w.s.destroy(fs::RECOVERY_KEY).expect("destroy key");
    let tok = mfa_token("mfa_re", "10.0.1.1");
    let t = w.t0 + 30;
    let r = verify(&w, &tok, &totp_at(&seed, t), t, "10.0.1.1");
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    let v = body(&r.response);
    let new: Vec<String> = v["newRecoveryCodes"].as_array().unwrap_or_else(|| panic!("new codes: {v}")).iter().map(|c| c.as_str().expect("s").to_string()).collect();
    assert_eq!(new.len(), 10);
    assert!(new.iter().all(|c| !old.contains(c)));
    let tok = mfa_token("mfa_re", "10.0.1.1");
    let r = verify(&w, &tok, &new[0], t + 30, "10.0.1.1");
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    assert!(body(&r.response).get("newRecoveryCodes").is_none(), "nothing more to replace");
    // A pass with codes already under the current key replaces nothing.
    let tok = mfa_token("mfa_re", "10.0.1.1");
    let r = verify(&w, &tok, &totp_at(&seed, t + 60), t + 60, "10.0.1.1");
    assert!(body(&r.response).get("newRecoveryCodes").is_none(), "{}", r.response.body);
}

// ── the token's binding ──────────────────────────────────────────────────

/// A token is good only on the ingress it was made on, and only while the
/// login's epoch stands; a mismatch ends it.
#[test]
fn a_token_is_bound_to_its_ingress_and_the_logins_epoch() {
    let w = world(true);
    login_with_session("mfa_bind");
    let (seed, _) = enrol(&w, "mfa_bind", w.t0);
    let t = w.t0 + 30;
    let r = sign_in("mfa_bind", "10.0.2.1", "edge");
    let tok = body(&r.response)["mfaToken"].as_str().expect("token").to_string();
    let r = verify(&w, &tok, &totp_at(&seed, t), t, "10.0.2.1");
    assert_eq!(code(&body(&r.response)), "mfa_token_invalid", "made at the edge, sent over the tunnel");
    let edge = Cx { ingress: "edge", ..cx(&w, t, "10.0.2.1") };
    let r = handle_verify(json!({ "mfaToken": tok, "code": totp_at(&seed, t) }).to_string().as_bytes(), &edge);
    assert_eq!(code(&body(&r.response)), "mfa_token_invalid", "and the mismatch ended it");
    let tok = mfa_token("mfa_bind", "10.0.2.1");
    connect_users::set_password("mfa_bind", "password2").expect("new password");
    let r = verify(&w, &tok, &totp_at(&seed, t), t, "10.0.2.1");
    assert_eq!(code(&body(&r.response)), "mfa_token_invalid", "a password change in between ends it");
    assert_eq!(live_tokens_for("mfa_bind", t), 0);
}

/// A login keeps at most five live tokens; an expired one is refused.
#[test]
fn tokens_are_capped_per_login_and_expire() {
    let w = world(true);
    login_with_session("mfa_cap");
    let (seed, _) = enrol(&w, "mfa_cap", w.t0);
    let first = mfa_token("mfa_cap", "10.0.3.1");
    for _ in 0..MAX_TOKENS_PER_LOGIN {
        mfa_token("mfa_cap", "10.0.3.1");
    }
    let now = guard::now_secs();
    assert_eq!(live_tokens_for("mfa_cap", now), MAX_TOKENS_PER_LOGIN);
    let t = w.t0 + 30;
    let r = verify(&w, &first, &totp_at(&seed, t), t, "10.0.3.1");
    assert_eq!(code(&body(&r.response)), "mfa_token_invalid", "the oldest ended");
    let tok = mfa_token("mfa_cap", "10.0.3.1");
    let late = now + TOKEN_TTL_SECS + 1;
    let r = verify(&w, &tok, &totp_at(&seed, late), late, "10.0.3.1");
    assert_eq!(code(&body(&r.response)), "mfa_token_invalid", "expired");
}
