//! Two-step sign-in for Connect logins (plan-sso-hydra-mfa M1, 0.47.2,
//! dark behind the owner's `connectMfa` switch; off = today's sign-in and
//! every route here answers 404).
//!
//! - **The second step at sign-in.** `POST /cli/auth/login` with the right
//!   password, for a login with an authenticator, answers
//!   `200 {mfaRequired: true, mfaToken: "k2mfa_…", methods, expiresAt}`
//!   and no session ([`login_second_step`]). `POST /cli/auth/mfa/verify
//!   {mfaToken, code}` ([`handle_verify`]) answers the usual sign-in reply
//!   and cookie. The token lasts [`TOKEN_TTL_SECS`], is kept here only as
//!   a digest, ends on its first success or its [`MAX_WRONG_PER_TOKEN`]th
//!   wrong code, and is good only for the same login at the same token
//!   epoch, on the same ingress (`edge`, `tunnel`, `lan`, `loopback`).
//! - **Setting up an authenticator.** `POST /cli/auth/mfa/begin` and
//!   `POST /cli/auth/mfa/confirm` ([`handle_begin`], [`handle_confirm`])
//!   take a login's own session AND a fresh sign-in step: the password
//!   each time, and at begin also a code from the authenticator already
//!   set up (or a recovery code), so a session someone else holds can't
//!   swap the authenticator. Confirm issues a new set of recovery codes,
//!   and ends every session of the login (the token epoch moves).
//! - **Counting.** Every wrong password, wrong second-step code, wrong
//!   confirm code and wrong recovery code counts in the sign-in lockout
//!   (`k2_core::signin_guard`, the Connect door) under the same account
//!   and client keys as the password: 5 per login and address, 20 per
//!   login from anywhere, 30 per address, in 15 minutes. A check that
//!   couldn't be made (the vault is locked, a record is damaged, recovery
//!   codes from a key this server no longer holds) is never counted.
//! - **Recovery codes after a key change.** When the second step passes by
//!   authenticator and the login's recovery codes were made under another
//!   key ([`af::recovery_codes_need_reissue`]), a new set is made and
//!   returned once in the sign-in reply (`newRecoveryCodes`).
//!
//! The owner token has no login and no second step. An agent passport is
//! no login either: none of these routes accept one.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use k2_core::auth_factors::{self as af, FactorError, FactorSecrets, Passed, Subject};
use k2_core::connect_users;
use k2_core::signin_guard::{self as guard, Attempt, Door};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::cli_response::CliResponse;

/// `POST {mfaToken, code}`: the second step of a sign-in (public).
pub const VERIFY: &str = "/cli/auth/mfa/verify";
/// `POST {password[, code]}`: start setting up an authenticator.
pub const BEGIN: &str = "/cli/auth/mfa/begin";
/// `POST {password, code}`: finish setting it up with its first code.
pub const CONFIRM: &str = "/cli/auth/mfa/confirm";

/// How long a second-step token is good for.
pub const TOKEN_TTL_SECS: i64 = 300;
/// Wrong codes one token takes before it ends (the lockout counts them
/// too).
pub const MAX_WRONG_PER_TOKEN: u32 = 5;
/// Live second-step tokens per login; a sixth ends the oldest.
pub const MAX_TOKENS_PER_LOGIN: usize = 5;
/// Live second-step tokens on the server. Only a right password makes
/// one; past this, new sign-ins are asked to wait.
pub const MAX_TOKENS: usize = 10_000;

/// Is two-step sign-in on for Connect logins on this server?
pub fn enabled() -> bool {
    k2_core::app_settings::load().connect_mfa
}

/// Is `path` one of this module's routes?
pub fn is_mfa_path(path: &str) -> bool {
    path == VERIFY || path == BEGIN || path == CONFIRM
}

// ── answers ──────────────────────────────────────────────────────────────

fn answer(status: &'static str, code: &str, words: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "error": words, "code": code }).to_string(),
    }
}

fn token_invalid() -> CliResponse {
    answer("401 Unauthorized", "mfa_token_invalid", "this sign-in step ended or isn't known; sign in again")
}

fn wrong_code() -> CliResponse {
    answer("401 Unauthorized", "mfa_wrong_code", "that code isn't right")
}

fn wrong_password() -> CliResponse {
    answer("401 Unauthorized", "bad_password", "that password isn't right")
}

fn login_required() -> CliResponse {
    answer(
        "403 Forbidden",
        "login_required",
        "two-step sign-in is set up from a login's own session (the owner token and agent passports have no second step)",
    )
}

fn busy() -> CliResponse {
    answer("503 Service Unavailable", "mfa_busy", "too many sign-ins are waiting for their second step; try again in a minute")
}

/// A factor check that couldn't be made, or a state the person must act
/// on. Never a counted failure.
fn not_checked(e: &FactorError) -> CliResponse {
    match e {
        FactorError::VaultLocked => answer("503 Service Unavailable", "vault_locked", &e.to_string()),
        FactorError::NotEnrolled => answer("409 Conflict", "mfa_not_set_up", &e.to_string()),
        FactorError::EnrolmentExpired => answer("409 Conflict", "mfa_setup_expired", &e.to_string()),
        FactorError::Corrupt(_) => answer(
            "409 Conflict",
            "mfa_record_damaged",
            "this second step can't be checked (its record is damaged, or the recovery codes were made with a key this server no longer has); use your authenticator app, or ask an Owner or Admin to reset your second step",
        ),
        FactorError::BadSubject => answer("409 Conflict", "mfa_not_set_up", &e.to_string()),
        FactorError::Store(_) => answer("500 Internal Server Error", "mfa_store", &e.to_string()),
        FactorError::WrongCode | FactorError::Replayed | FactorError::Malformed => wrong_code(),
    }
}

// ── who ──────────────────────────────────────────────────────────────────

/// The factor subject of a Connect login (its stable id).
fn subject_for(username: &str) -> Result<Subject, CliResponse> {
    match connect_users::user_uuid(username) {
        Ok(Some(id)) if !id.is_empty() => Ok(Subject::Connect { login_id: id }),
        Ok(_) => Err(token_invalid()),
        Err(_) => Err(answer("503 Service Unavailable", "logins_unreadable", "this server's logins can't be read right now")),
    }
}

fn has_authenticator(subject: &Subject) -> Result<bool, FactorError> {
    k2_core::db::read(|c| af::summary(c, subject)).map(|s| s.totp_enrolled_at.is_some())
}

// ── second-step tokens ───────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Pending {
    username: String,
    epoch: u64,
    ingress: String,
    other_app: Option<String>,
    issued_at: i64,
    /// Order of making (several in one second still have an oldest).
    seq: u64,
    wrong: u32,
}

type Key = [u8; 32];

fn tokens() -> &'static Mutex<HashMap<Key, Pending>> {
    static M: OnceLock<Mutex<HashMap<Key, Pending>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn key_of(token: &str) -> Key {
    Sha256::digest(token.as_bytes()).into()
}

/// Not yet expired. (One clock makes and checks a token, so a `now`
/// before `issued_at` only means the checker read the clock first.)
fn live(p: &Pending, now: i64) -> bool {
    now < p.issued_at.saturating_add(TOKEN_TTL_SECS)
}

/// Make a second-step token for `username` at `epoch` on `ingress`.
fn mint(username: &str, epoch: u64, ingress: &str, other_app: Option<&str>, now: i64) -> Result<String, CliResponse> {
    let token = k2_core::token_prefixes::mint(k2_core::token_prefixes::MFA_TOKEN_PREFIX)
        .map_err(|_| answer("500 Internal Server Error", "mfa_store", "a sign-in step couldn't be made"))?;
    let mut m = tokens().lock().unwrap_or_else(|p| p.into_inner());
    m.retain(|_, p| live(p, now));
    let mut mine: Vec<(Key, u64)> = m.iter().filter(|(_, p)| p.username == username).map(|(k, p)| (*k, p.seq)).collect();
    if mine.len() >= MAX_TOKENS_PER_LOGIN {
        mine.sort_by_key(|(_, at)| *at);
        for (k, _) in mine.iter().take(mine.len() + 1 - MAX_TOKENS_PER_LOGIN) {
            m.remove(k);
        }
    }
    if m.len() >= MAX_TOKENS {
        return Err(busy());
    }
    m.insert(
        key_of(&token),
        Pending {
            username: username.to_string(),
            epoch,
            ingress: ingress.to_string(),
            other_app: other_app.map(str::to_string),
            issued_at: now,
            seq: SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            wrong: 0,
        },
    );
    Ok(token)
}

/// Take a token out (one use at a time: a second request with the same
/// token while this one is checked finds nothing).
fn take(token: &str, now: i64) -> Option<(Key, Pending)> {
    if !k2_core::token_prefixes::is_shaped(k2_core::token_prefixes::MFA_TOKEN_PREFIX, token) {
        return None;
    }
    let k = key_of(token);
    let p = tokens().lock().unwrap_or_else(|p| p.into_inner()).remove(&k)?;
    live(&p, now).then_some((k, p))
}

fn put_back(k: Key, p: Pending) {
    tokens().lock().unwrap_or_else(|p| p.into_inner()).insert(k, p);
}

/// How many second-step tokens are live for `username` (tests and status).
pub fn live_tokens_for(username: &str, now: i64) -> usize {
    tokens().lock().unwrap_or_else(|p| p.into_inner()).values().filter(|p| p.username == username && live(p, now)).count()
}

// ── counting ─────────────────────────────────────────────────────────────

/// A factor check, counted in the sign-in lockout like a password.
enum Counted<T> {
    /// The login (or this client) is locked: not checked.
    Locked(i64),
    /// Checked. On a counted failure, `Some(secs)` when this very failure
    /// set a lock the client is now under.
    Done(Result<T, FactorError>, Option<i64>),
}

fn counted<T>(username: &str, ip: Option<&str>, known_for: Option<&str>, check: impl FnOnce() -> Result<T, FactorError>) -> Counted<T> {
    let account = connect_users::signin_account_key(username);
    let client = guard::client_key(ip);
    let attempt = Attempt {
        door: Door::Connect,
        account: &account,
        known_account: true,
        client: &client,
        known_device: known_for.is_some_and(|k| k == account),
    };
    let pending = match guard::gate(&attempt) {
        Ok(p) => p,
        Err(r) => return Counted::Locked(r.retry_after_secs),
    };
    let r = check();
    match &r {
        Ok(_) => {
            let _ = pending.finish(&attempt, true);
            Counted::Done(r, None)
        }
        Err(e) if e.is_failed_attempt() => {
            let lock = pending.finish(&attempt, false).and_then(|f| f.refused_now).map(|x| x.retry_after_secs);
            Counted::Done(r, lock)
        }
        // Not checked: nothing counted (dropping `pending` gives its
        // places back).
        Err(_) => {
            drop(pending);
            Counted::Done(r, None)
        }
    }
}

/// The fresh password step before begin and confirm, through the lockout.
fn password_step(username: &str, password: &str, ip: Option<&str>, known_for: Option<&str>) -> Result<(), CliResponse> {
    let c = connect_users::check_signin(username, password, ip, known_for);
    match (c.outcome, c.retry_after_secs) {
        (connect_users::LoginOutcome::Ok, _) => Ok(()),
        (connect_users::LoginOutcome::BadCreds, None) => Err(wrong_password()),
        (connect_users::LoginOutcome::BadCreds, Some(s)) => Err(crate::signin_lock::connect_locked(s)),
        (connect_users::LoginOutcome::LockedOut, s) => Err(crate::signin_lock::connect_locked(s.unwrap_or(guard::LOCK_SECS))),
    }
}

// ── the second step at sign-in ───────────────────────────────────────────

/// Called by `/cli/auth/login` after the password passed. `None`: no
/// second step is owed (the switch is off, or the login has no
/// authenticator), so sign in as before. `Some`: the answer instead of a
/// session (the `mfaRequired` 200, or a refusal when the check can't be
/// made: it fails closed).
pub fn login_second_step(username: &str, other_app: Option<&str>, ingress: &str, now: i64) -> Option<CliResponse> {
    if !enabled() {
        return None;
    }
    let subject = match subject_for(username) {
        Ok(s) => s,
        Err(r) => return Some(r),
    };
    match has_authenticator(&subject) {
        Ok(false) => None,
        Err(e) => Some(not_checked(&e)),
        Ok(true) => {
            let Some(epoch) = connect_users::live_user_epoch(username) else {
                return Some(token_invalid());
            };
            Some(match mint(username, epoch, ingress, other_app, now) {
                Err(r) => r,
                Ok(token) => CliResponse::ok_json(
                    serde_json::json!({
                        "mfaRequired": true,
                        "mfaToken": token,
                        "methods": ["totp", "recovery"],
                        "expiresAt": rfc3339(now.saturating_add(TOKEN_TTL_SECS)),
                    })
                    .to_string(),
                ),
            })
        }
    }
}

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0).map(|t| t.to_rfc3339()).unwrap_or_default()
}

/// Who and where a request is, for the factor routes.
pub struct Cx<'a> {
    pub secrets: &'a dyn FactorSecrets,
    pub now: i64,
    /// The vouched client address (the login throttle's own key).
    pub ip: Option<&'a str>,
    /// The login this client's known-device cookie proves.
    pub known_for: Option<&'a str>,
    /// `edge`, `tunnel`, `lan` or `loopback`.
    pub ingress: &'a str,
    /// This server's name for the authenticator's label.
    pub server_name: &'a str,
}

/// A route's answer with what its audit row needs.
pub struct Reply {
    pub response: CliResponse,
    /// The login it was for (empty when unknown).
    pub user: String,
    pub outcome: &'static str,
}

fn reply(response: CliResponse, user: &str, outcome: &'static str) -> Reply {
    Reply { response, user: user.to_string(), outcome }
}

fn not_found() -> Reply {
    reply(CliResponse::not_found(), "", "off")
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifyReq {
    mfa_token: String,
    code: String,
}

/// `POST /cli/auth/mfa/verify {mfaToken, code}`.
pub fn handle_verify(body: &[u8], cx: &Cx<'_>) -> Reply {
    if !enabled() {
        return not_found();
    }
    let Ok(req) = serde_json::from_slice::<VerifyReq>(body) else {
        return reply(answer("400 Bad Request", "bad_request", "send {mfaToken, code}"), "", "bad_request");
    };
    let code = Zeroizing::new(req.code);
    let Some((k, mut p)) = take(&req.mfa_token, cx.now) else {
        return reply(token_invalid(), "", "token_invalid");
    };
    let user = p.username.clone();
    // Bound to the ingress it was made on, and to the login's epoch (a
    // password change, role change, disable or new authenticator in
    // between ends it). A mismatch ends the token.
    if p.ingress != cx.ingress || connect_users::live_user_epoch(&p.username) != Some(p.epoch) {
        return reply(token_invalid(), &user, "token_invalid");
    }
    let subject = match subject_for(&p.username) {
        Ok(s) => s,
        Err(r) => return reply(r, &user, "token_invalid"),
    };
    let checked = counted(&p.username, cx.ip, cx.known_for, || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        af::verify_second_step(&conn, cx.secrets, &subject, &code, cx.now)
    });
    match checked {
        Counted::Locked(secs) => {
            put_back(k, p);
            reply(crate::signin_lock::connect_locked(secs), &user, "locked")
        }
        Counted::Done(Err(e), lock) if e.is_failed_attempt() => {
            p.wrong += 1;
            if p.wrong < MAX_WRONG_PER_TOKEN {
                put_back(k, p);
            }
            let r = match lock {
                Some(secs) => crate::signin_lock::connect_locked(secs),
                None => wrong_code(),
            };
            reply(r, &user, "bad_code")
        }
        Counted::Done(Err(e), _) => {
            // Not checked, not counted: the token stays for another try.
            let outcome = match e {
                FactorError::VaultLocked => "vault_locked",
                FactorError::Corrupt(_) => "record_damaged",
                _ => "not_checked",
            };
            put_back(k, p);
            reply(not_checked(&e), &user, outcome)
        }
        Counted::Done(Ok(passed), _) => {
            let r = crate::connect_users_routes::signed_in_reply(&p.username, p.other_app.as_deref());
            let r = add_second_step_facts(r, passed, &subject, &p.username, cx);
            reply(r, &user, "ok")
        }
    }
}

/// Fold what the second step did into the sign-in reply: which factor
/// passed; recovery codes left after one was used; and after an
/// authenticator pass, a new set of recovery codes when the old ones were
/// made under another key.
fn add_second_step_facts(r: CliResponse, passed: Passed, subject: &Subject, username: &str, cx: &Cx<'_>) -> CliResponse {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&r.body) else {
        return r;
    };
    match passed {
        Passed::Recovery { left } => {
            v["secondStep"] = "recovery".into();
            v["recoveryCodesLeft"] = left.into();
        }
        Passed::Totp { .. } => {
            v["secondStep"] = "totp".into();
            let db = k2_core::db::shared();
            let conn = db.lock();
            match af::recovery_codes_need_reissue(&conn, cx.secrets, subject) {
                Ok(false) => {}
                Ok(true) => match af::issue_recovery_codes(&conn, cx.secrets, subject, cx.now) {
                    Ok(codes) => {
                        v["newRecoveryCodes"] = codes.0.iter().map(|c| c.as_str()).collect::<Vec<_>>().into();
                        v["recoveryCodesHint"] =
                            "Your recovery codes were replaced (the old ones can't be checked any more). Keep these somewhere safe: each works once."
                                .into();
                        audit("mfa-recovery-reissue", username, "ok", cx);
                    }
                    Err(e) => {
                        k2_core::log_debug!("[connect_mfa] new recovery codes for a login failed: {e}");
                        audit("mfa-recovery-reissue", username, "failed", cx);
                    }
                },
                Err(e) => k2_core::log_debug!("[connect_mfa] recovery-code check after sign-in failed: {e}"),
            }
        }
    }
    CliResponse { body: v.to_string(), ..r }
}

fn audit(event: &str, user: &str, outcome: &str, cx: &Cx<'_>) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(event, user, outcome, cx.ingress, cx.ip.unwrap_or("-"), "api"));
}

// ── setting up an authenticator ──────────────────────────────────────────

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BeginReq {
    password: String,
    #[serde(default)]
    code: Option<String>,
}

/// `POST /cli/auth/mfa/begin {password[, code]}` for the session's own
/// login (`username`; `None` for the owner token or anything that isn't a
/// login session). `code` is required when an authenticator is already
/// set up (its code, or a recovery code).
pub fn handle_begin(username: Option<String>, body: &[u8], cx: &Cx<'_>) -> Reply {
    if !enabled() {
        return not_found();
    }
    let Some(username) = username else {
        return reply(login_required(), "", "login_required");
    };
    let Ok(req) = serde_json::from_slice::<BeginReq>(body) else {
        return reply(answer("400 Bad Request", "bad_request", "send {password[, code]}"), &username, "bad_request");
    };
    let (password, code) = (Zeroizing::new(req.password), req.code.map(Zeroizing::new));
    if let Err(r) = password_step(&username, &password, cx.ip, cx.known_for) {
        return reply(r, &username, "bad_password");
    }
    let subject = match subject_for(&username) {
        Ok(s) => s,
        Err(r) => return reply(r, &username, "not_checked"),
    };
    match has_authenticator(&subject) {
        Err(e) => return reply(not_checked(&e), &username, "not_checked"),
        Ok(false) => {}
        Ok(true) => {
            let Some(code) = code.filter(|c| !c.trim().is_empty()) else {
                return reply(
                    answer(
                        "400 Bad Request",
                        "current_code_required",
                        "an authenticator is already set up: send a code from it (or a recovery code) with your password",
                    ),
                    &username,
                    "current_code_required",
                );
            };
            if let Some(r) = current_factor_step(&username, &subject, &code, cx) {
                return r;
            }
        }
    }
    let label_issuer = af::otp_issuer(cx.server_name);
    let label = af::OtpLabel { issuer: &label_issuer, account: &username };
    let db = k2_core::db::shared();
    let conn = db.lock();
    match af::begin_totp(&conn, cx.secrets, &subject, &label, cx.now) {
        Err(e) => reply(not_checked(&e), &username, "not_checked"),
        Ok(en) => reply(
            CliResponse::ok_json(
                serde_json::json!({
                    "otpauthUri": en.otpauth_uri.as_str(),
                    "secret": en.secret_base32.as_str(),
                    "expiresAt": rfc3339(cx.now.saturating_add(af::PENDING_TTL_SECS)),
                })
                .to_string(),
            ),
            &username,
            "ok",
        ),
    }
}

/// The current authenticator's (or a recovery) code as part of a fresh
/// step, counted. `None` when it passed.
fn current_factor_step(username: &str, subject: &Subject, code: &str, cx: &Cx<'_>) -> Option<Reply> {
    let checked = counted(username, cx.ip, cx.known_for, || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        af::verify_second_step(&conn, cx.secrets, subject, code, cx.now)
    });
    match checked {
        Counted::Done(Ok(_), _) => None,
        Counted::Locked(secs) => Some(reply(crate::signin_lock::connect_locked(secs), username, "locked")),
        Counted::Done(Err(e), lock) if e.is_failed_attempt() => Some(reply(
            lock.map(crate::signin_lock::connect_locked).unwrap_or_else(wrong_code),
            username,
            "bad_code",
        )),
        Counted::Done(Err(e), _) => Some(reply(not_checked(&e), username, "not_checked")),
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmReq {
    password: String,
    code: String,
}

/// `POST /cli/auth/mfa/confirm {password, code}`: the password again, and
/// the first code from the new authenticator. On success the new
/// authenticator replaces any earlier one, a new set of recovery codes is
/// returned once, and every session of the login ends (sign in again).
pub fn handle_confirm(username: Option<String>, body: &[u8], cx: &Cx<'_>) -> Reply {
    if !enabled() {
        return not_found();
    }
    let Some(username) = username else {
        return reply(login_required(), "", "login_required");
    };
    let Ok(req) = serde_json::from_slice::<ConfirmReq>(body) else {
        return reply(answer("400 Bad Request", "bad_request", "send {password, code}"), &username, "bad_request");
    };
    let (password, code) = (Zeroizing::new(req.password), Zeroizing::new(req.code));
    if let Err(r) = password_step(&username, &password, cx.ip, cx.known_for) {
        return reply(r, &username, "bad_password");
    }
    let subject = match subject_for(&username) {
        Ok(s) => s,
        Err(r) => return reply(r, &username, "not_checked"),
    };
    let checked = counted(&username, cx.ip, cx.known_for, || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        af::confirm_totp(&conn, cx.secrets, &subject, &code, cx.now)
    });
    match checked {
        Counted::Locked(secs) => return reply(crate::signin_lock::connect_locked(secs), &username, "locked"),
        Counted::Done(Err(e), lock) if e.is_failed_attempt() => {
            return reply(lock.map(crate::signin_lock::connect_locked).unwrap_or_else(wrong_code), &username, "bad_code")
        }
        Counted::Done(Err(e), _) => return reply(not_checked(&e), &username, "not_checked"),
        Counted::Done(Ok(_), _) => {}
    }
    let codes = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        af::issue_recovery_codes(&conn, cx.secrets, &subject, cx.now)
    };
    let ended = match connect_users::end_sessions_for_factor_change(&username) {
        Ok(n) => n,
        Err(e) => {
            k2_core::log_debug!("[connect_mfa] ending sessions after a new authenticator failed: {e}");
            return reply(
                answer(
                    "500 Internal Server Error",
                    "sessions_not_ended",
                    "the authenticator is set up, but this login's other sessions couldn't be ended; sign out everywhere, or ask an Owner or Admin",
                ),
                &username,
                "sessions_not_ended",
            );
        }
    };
    let mut v = serde_json::json!({ "enabled": true, "signInAgain": true, "endedSessions": ended });
    match codes {
        Ok(c) => v["recoveryCodes"] = c.0.iter().map(|c| c.as_str()).collect::<Vec<_>>().into(),
        Err(e) => {
            k2_core::log_debug!("[connect_mfa] recovery codes after set-up failed: {e}");
            v["recoveryCodes"] = serde_json::Value::Null;
            v["recoveryCodesError"] = "recovery codes couldn't be made; make a new set from Settings once you're signed in".into();
        }
    }
    reply(CliResponse::ok_json(v.to_string()), &username, "ok")
}

#[cfg(test)]
#[path = "connect_mfa_tests.rs"]
mod tests;
