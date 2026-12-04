//! The daemon half of the sign-in lockout (0.46.20,
//! [`k2_core::signin_guard`]): the known-device cookie and the "locked"
//! answer the sign-in doors send.
//!
//! ## The known-device cookie
//!
//! A successful sign-in sets an HttpOnly cookie naming the login it
//! signed in to, signed with a key only this server holds
//! (`~/.k2/signin-device.key`, 0600). For [`k2_core::signin_guard::KNOWN_DEVICE_SECS`]
//! (30 days) that browser counts as a known device for that login: while
//! the login's all-address lock is on (20 wrong tries from anywhere), it
//! may still try, under its own per-address limit, so a stranger can't
//! lock the owner out on purpose. The cookie names one login and proves
//! only that this browser signed in to it; it never signs anyone in. A
//! cookie for another login, an old one, or one with a bad signature is
//! ignored. The desktop app and the owner token can always unlock
//! (`k2 users unlock`).
//!
//! ## The locked answer
//!
//! `423 Locked` with `Retry-After: <secs>` and
//! `{"error": "Too many tries. Try again in N minutes.", "code":
//! "signin_locked", "retryAfterSecs": N}`: `error` stays a string so a
//! client that shows it as text shows the sentence. The same answer for
//! a name with no login (the lock never says whether an account exists).

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use k2_core::signin_guard::{self as guard, Door};
use sha2::Sha256;

use crate::cli_response::CliResponse;

/// The Connect door's known-device cookie over https (host-only; see
/// `routes::http`'s cookie names, 0.47.0).
pub const CONNECT_COOKIE: &str = "__Host-k2_known_device";
/// The App-user door's known-device cookie over https.
pub const APP_COOKIE: &str = "__Host-k2_app_known_device";
/// The Connect door's known-device cookie over plain http, and its name
/// before 0.47.0. Still read on https: a known-device token is signed by
/// this server for one login, so one under this name that a sibling site
/// could set proves nothing it couldn't prove under the other name.
pub const PLAIN_CONNECT_COOKIE: &str = "k2_known_device";
/// The App-user door's known-device cookie over plain http (and before 0.47.0).
pub const PLAIN_APP_COOKIE: &str = "k2_app_known_device";
/// The machine-readable code of a locked sign-in.
pub const LOCKED_CODE: &str = "signin_locked";
const TOKEN_VERSION: &str = "v1";

/// The name `door`'s known-device cookie is set under: `__Host-` over
/// https (`secure`), the plain name over plain http.
fn cookie_name(door: Door, secure: bool) -> &'static str {
    match (door, secure) {
        (Door::Connect, true) => CONNECT_COOKIE,
        (Door::Connect, false) => PLAIN_CONNECT_COOKIE,
        (Door::App, true) => APP_COOKIE,
        (Door::App, false) => PLAIN_APP_COOKIE,
    }
}

/// `~/.k2/signin-device.key`.
pub fn key_path() -> std::path::PathBuf {
    k2_core::paths::k2_home().join("signin-device.key")
}

/// The signing key, made on first use (32 random bytes, owner-only).
fn key() -> Result<Vec<u8>, String> {
    let path = key_path();
    match std::fs::read(&path) {
        Ok(k) if k.len() == 32 => return Ok(k),
        Ok(k) => return Err(format!("{} holds {} bytes, not 32", path.display(), k.len())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    }
    let mut k = vec![0u8; 32];
    getrandom::getrandom(&mut k).map_err(|e| format!("random key: {e}"))?;
    k2_core::fs_atomic::atomic_write_private(&path, &k).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(k)
}

fn mac(key: &[u8], door: Door, issued: i64, epoch: u64, account: &str) -> Hmac<Sha256> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(format!("{TOKEN_VERSION}|{}|{issued}|{epoch}|{account}", door.as_str()).as_bytes());
    m
}

/// A known-device token for `account` at `door`, issued at `now`, under
/// the login's current known-device epoch (a password change, an unlock
/// or the login's removal moves the epoch on and ends the token).
pub fn mint(door: Door, account: &str, now: i64) -> Option<String> {
    let key = match key() {
        Ok(k) => k,
        Err(e) => {
            k2_core::log_debug!("[signin_lock] WARN no device key: {e}");
            return None;
        }
    };
    let epoch = guard::device_epoch(door, account)?;
    let sig = mac(&key, door, now, epoch, account).finalize().into_bytes();
    Some(format!("{TOKEN_VERSION}.{now}.{epoch}.{}.{}", URL_SAFE_NO_PAD.encode(account), URL_SAFE_NO_PAD.encode(sig)))
}

/// The login a token proves a sign-in to, when its signature is this
/// server's, it is for `door`, it is under 30 days old, and the login's
/// known-device epoch hasn't moved on since it was made.
pub fn verify(door: Door, token: &str, now: i64) -> Option<String> {
    let mut parts = token.split('.');
    let (v, issued, epoch, account, sig) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    if v != TOKEN_VERSION || parts.next().is_some() {
        return None;
    }
    let issued: i64 = issued.parse().ok()?;
    if issued > now + 60 || now - issued >= guard::KNOWN_DEVICE_SECS {
        return None;
    }
    let epoch: u64 = epoch.parse().ok()?;
    let account = String::from_utf8(URL_SAFE_NO_PAD.decode(account).ok()?).ok()?;
    let sig = URL_SAFE_NO_PAD.decode(sig).ok()?;
    // Never make a key just to check a cookie: no key, no known device.
    let key = std::fs::read(key_path()).ok().filter(|k| k.len() == 32)?;
    mac(&key, door, issued, epoch, &account).verify_slice(&sig).ok()?;
    // A password change, an unlock or the login's removal since then: no.
    (guard::device_epoch(door, &account)? == epoch).then_some(account)
}

/// Every value of cookie `name` in the request's `Cookie:` headers.
fn cookie_values<'a>(headers_blob: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    headers_blob
        .lines()
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim().eq_ignore_ascii_case("cookie").then_some(v)
        })
        .flat_map(|v| v.split(';'))
        .filter_map(move |pair| {
            let (k, v) = pair.split_once('=')?;
            (k.trim() == name).then(|| v.trim())
        })
}

/// The login this request's known-device cookie proves (the first valid
/// one), for `door`.
pub fn known_for(door: Door, headers_blob: &str) -> Option<String> {
    let now = guard::now_secs();
    let head = crate::routes::http::request_head(headers_blob);
    cookie_values(head, cookie_name(door, true))
        .chain(cookie_values(head, cookie_name(door, false)))
        .find_map(|t| verify(door, t, now))
}

/// A `Set-Cookie:` header line (with its CRLF) naming `account` as known
/// on this browser for 30 days; empty when no key could be made.
pub fn set_cookie_line(door: Door, account: &str, secure: bool) -> String {
    let Some(token) = mint(door, account, guard::now_secs()) else { return String::new() };
    let name = cookie_name(door, secure);
    let secure = if secure { "; Secure" } else { "" };
    format!(
        "Set-Cookie: {name}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}{secure}\r\n",
        guard::KNOWN_DEVICE_SECS
    )
}

/// `Retry-After: <secs>` with its CRLF.
pub fn retry_after_line(secs: i64) -> String {
    format!("Retry-After: {}\r\n", secs.max(1))
}

/// The locked answer's JSON body.
pub fn locked_body(retry_after_secs: i64) -> serde_json::Value {
    let secs = retry_after_secs.max(1);
    serde_json::json!({
        "error": guard::wait_message(secs),
        "code": LOCKED_CODE,
        "retryAfterSecs": secs,
    })
}

/// The Connect door's locked answer (`423 Locked`; the caller adds
/// `Retry-After`).
pub fn connect_locked(retry_after_secs: i64) -> CliResponse {
    CliResponse {
        status: "423 Locked",
        content_type: "application/json",
        body: locked_body(retry_after_secs).to_string(),
    }
}

/// The seconds a locked reply asks the client to wait (`retryAfterSecs`
/// at the top or under `error`), for its `Retry-After` header.
pub fn reply_retry_after(r: &CliResponse) -> Option<i64> {
    if !(r.status.starts_with("423") || r.status.starts_with("429")) {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&r.body).ok()?;
    v.get("retryAfterSecs").or_else(|| v.pointer("/error/retryAfterSecs")).and_then(serde_json::Value::as_i64)
}

/// The extra header lines for a sign-in reply: `Retry-After` on a locked
/// reply, and on a 200 the known-device cookie for `signed_in` (plus any
/// session cookie the door sets, given as a full `Set-Cookie:` value).
pub fn reply_headers(door: Door, r: &CliResponse, signed_in: Option<&str>, session_cookie: Option<&str>, secure: bool) -> String {
    let mut extra = String::new();
    if let Some(secs) = reply_retry_after(r) {
        extra.push_str(&retry_after_line(secs));
    }
    if r.status.starts_with("200") {
        if let Some(c) = session_cookie {
            extra.push_str(&format!("Set-Cookie: {c}\r\n"));
        }
        if let Some(account) = signed_in {
            extra.push_str(&set_cookie_line(door, account, secure));
        }
    }
    extra
}

/// The extra header lines for a `/cli/auth/login` reply: `Retry-After` on
/// a lock; on a 200 in web mode the `k2_session` cookie (the same
/// connect-users session token as the JSON `token`; never the owner
/// daemon token) and the known-device cookie for the login it signed in
/// to. An API client (the desktop app, the CLI) gets no cookie.
pub fn connect_login_headers(r: &CliResponse, web_mode: bool, secure: bool) -> String {
    let v: Option<serde_json::Value> = r.status.starts_with("200").then(|| serde_json::from_str(&r.body).ok()).flatten();
    let field = |k: &str| v.as_ref().and_then(|v| v.get(k)).and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let session = field("token").filter(|_| web_mode).map(|t| {
        let max_age = k2_core::connect_users::session_ttl_days().saturating_mul(86_400);
        crate::routes::http::session_cookie_set_value(&t, secure, max_age)
    });
    let signed_in = field("username").filter(|_| web_mode);
    reply_headers(Door::Connect, r, signed_in.as_deref(), session.as_deref(), secure)
}

/// The client key an App-user sign-in counts on: the address the
/// dispatcher vouches for (`vouched`, the login throttle's own key), or on
/// an App's link the visitor the App's server named, scoped to that App
/// (`app:<service>/<address>`): an App that names the wrong visitor only
/// moves its own guests' counts, never another App's or the box's. No
/// address: `None` (counted as no address, never address-blocked).
pub fn app_client_key(vouched: Option<&str>, link_app: Option<&str>, visitor: Option<std::net::IpAddr>) -> Option<String> {
    match (link_app, visitor) {
        (Some(svc), Some(ip)) => Some(format!("app:{svc}/{}", guard::client_key(Some(&ip.to_string())))),
        (Some(_), None) => None,
        (None, _) => vouched.filter(|ip| *ip != guard::NO_ADDRESS).map(str::to_string),
    }
}

/// `/cli/skin/login` with who is signing in, plus the login it signed in
/// to on a success (for the known-device cookie).
pub fn app_login(
    body: &[u8],
    content_type: &str,
    link_app: Option<&str>,
    user_agent: Option<&str>,
    client: Option<&str>,
    known_for: Option<&str>,
) -> (crate::skin_routes::SkinLoginReply, Option<String>) {
    let lc = k2_core::skin::LoginClient { ip: client, known_for };
    let r = crate::skin_routes::handle_login_client(body, content_type, link_app, user_agent, lc);
    let account = r.token.as_deref().and_then(k2_core::skin::resolve_skin_token).map(|p| p.username);
    (r, account)
}

/// The extra header lines for a `/cli/skin/login` reply: `Retry-After` on
/// a lock; on a success the App session cookie, the form's `Location`,
/// and the known-device cookie for the login it signed in to.
pub fn app_login_headers(r: &crate::skin_routes::SkinLoginReply, account: Option<&str>, secure: bool) -> String {
    let mut extra = String::new();
    if let Some(secs) = r.retry_after {
        extra.push_str(&retry_after_line(secs));
    }
    if let Some(t) = r.token.as_deref().filter(|t| !t.is_empty()) {
        let max_age = k2_core::connect_users::session_ttl_days().saturating_mul(86_400);
        extra.push_str(&crate::routes::http::skin_session_cookie_set_lines(t, secure, max_age, crate::routes::http::legacy_names_open()));
        if let Some(a) = account {
            extra.push_str(&set_cookie_line(Door::App, a, secure));
        }
    }
    if let Some(l) = r.location.as_deref().filter(|l| !l.is_empty()) {
        extra.push_str(&format!("Location: {l}\r\n"));
    }
    extra
}

#[cfg(test)]
#[path = "signin_lock_tests.rs"]
mod tests;
