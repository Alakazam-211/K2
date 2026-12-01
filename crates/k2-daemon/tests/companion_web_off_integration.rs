//! phone-web-off (security review F1–F7): "web access
//! off" blocks browsers but never a paired Companion phone.
//!
//! The Companion signs in through the same public door as the web app
//! (`<label>.app.k2.dev`, where the edge stamps `X-K2-Client: web` and an
//! `X-Forwarded-Host` under `.app.k2.dev`). These tests send exactly those
//! edge markers to a real in-process daemon (temp `$HOME`) and check:
//!
//! - web off + a device session (Bearer / `?token=`) → allowed;
//! - web off + a browser session (cookie, or a password login's token) →
//!   403 `WEB_CLIENT_DISABLED`;
//! - web off + a forged header with no valid device session → refused;
//! - web off: the phone's first sign-in (`POST /cli/auth/device/pair`)
//!   works, and the App device sign-in refresh is not walled;
//! - who may mint for whom: a login only for itself and only with its
//!   password again; the owner token only for its own linked login (409
//!   `owner_login_not_linked` without one) and only after this computer's
//!   own user check (0.46.20), never for another person's login (403
//!   `own_sign_in_required`); never from a browser;
//! - an ended device session answers 403 `device_session_ended`, sockets
//!   included; audit rows name the actor; the pair notice is filed;
//! - the `/pair` page and the iOS app-site-association file;
//! - web on → unchanged.

// Each test holds TEST_LOCK for its whole run on purpose: the tests share
// one process-wide `$HOME` and in-memory stores, so they must not overlap.
#![allow(clippy::await_holding_lock)]

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::connect_users::{self, Role};
use k2_daemon::test_harness;
use serde_json::Value;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const OWNER_TOKEN: &str = "owner-token-phone-web-off-0aa1";
const PW: &str = "password123";

/// The headers the K2 Connect edge adds to every proxied request.
const EDGE: &[&str] = &["X-K2-Client: web", "X-Forwarded-Host: oona.app.k2.dev", "X-Forwarded-Proto: https"];

struct Resp {
    status: u16,
    head: String,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("body must be JSON ({e}): {:?}", self.body))
    }
    fn code(&self) -> String {
        match self.json()["error"]["code"].as_str() {
            Some(c) => c.to_string(),
            None => panic!("no error.code in {} {:?}", self.status, self.body),
        }
    }
    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    }
}

fn raw(port: u16, req: &str) -> Resp {
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(10))).expect("set read timeout");
    stream.write_all(req.as_bytes()).expect("write request");
    stream.flush().expect("flush");
    let mut buf = Vec::new();
    loop {
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof) => break,
            Err(e) => panic!("read response: {e:?}"),
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("could not parse status from response: {text:?}"));
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((h, b)) => (h.to_string(), b.to_string()),
        None => panic!("no header/body split in {text:?}"),
    };
    Resp { status, head, body }
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>, extra_headers: &[&str]) -> Resp {
    let mut extra = String::new();
    for h in extra_headers {
        extra.push_str(h);
        extra.push_str("\r\n");
    }
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: oona.k2.dev\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path_and_query} HTTP/1.1\r\nHost: oona.k2.dev\r\nConnection: close\r\n{extra}\r\n"),
    };
    raw(port, &req)
}

struct HomeEnv {
    prev_home: Option<std::ffi::OsString>,
    tmp_home: std::path::PathBuf,
}

impl HomeEnv {
    fn set() -> Self {
        let prev_home = std::env::var_os("HOME");
        let tmp_home = std::env::temp_dir().join(format!("k2-phone-web-off-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_home).expect("create temp HOME");
        std::env::set_var("HOME", &tmp_home);
        Self { prev_home, tmp_home }
    }
}

impl Drop for HomeEnv {
    fn drop(&mut self) {
        match &self.prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.tmp_home);
    }
}

fn with(a: &[&str], b: &[&str]) -> Vec<String> {
    a.iter().chain(b.iter()).map(|s| s.to_string()).collect()
}

fn refs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

fn bearer(tok: &str) -> String {
    format!("Authorization: Bearer {tok}")
}

fn set_web(port: u16, on: bool) {
    let r = http(
        port,
        "POST",
        &format!("/cli/settings/update?token={OWNER_TOKEN}"),
        Some(&format!(r#"{{"webClientEnabled":{on}}}"#)),
        &[],
    );
    assert_eq!(r.status, 200, "settings update: {}", r.body);
    assert_eq!(r.json()["webClientEnabled"], on, "{}", r.body);
}

fn add_login(name: &str, role: Role) -> String {
    connect_users::add_user(name, PW).expect("add_user");
    if role != Role::Member {
        connect_users::set_role(name, role).expect("set_role");
    }
    connect_users::create_session(name)
}

/// `user` makes a code for itself from its own sign-in (loopback, no web
/// markers), its password typed again: since 0.46.20 the owner token pairs
/// only its own linked login.
fn own_code(port: u16, user: &str) -> String {
    own_code_with(port, user, PW)
}

/// [`own_code`] for a login whose password is `pw`.
fn own_code_with(port: u16, user: &str, pw: &str) -> String {
    let session = connect_users::create_session(user);
    let body = serde_json::json!({ "password": pw }).to_string();
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(&body), &[&bearer(&session)]);
    assert_eq!(r.status, 200, "own pair-code: {}", r.body);
    let v = r.json();
    assert_eq!(v["user"], user, "{}", r.body);
    assert_eq!(v["expiresInSecs"], 600, "{}", r.body);
    match v["code"].as_str() {
        Some(c) if c.starts_with("K2P-") => c.to_string(),
        _ => panic!("no code in {}", r.body),
    }
}

/// The phone redeems `code` through the edge (web markers on).
fn pair_through_edge(port: u16, code: &str, device_id: &str) -> Value {
    let body = format!(r#"{{"code":"{code}","device":{{"id":"{device_id}","name":"Oona's iPhone"}}}}"#);
    let r = http(port, "POST", "/cli/auth/device/pair", Some(&body), EDGE);
    assert_eq!(r.status, 200, "pair through the edge: {}", r.body);
    let v = r.json();
    assert!(v["token"].as_str().is_some_and(|t| t.len() == 64), "{}", r.body);
    assert_eq!(v["device"]["id"], device_id, "{}", r.body);
    assert_eq!(v["slidingDays"], 30, "{}", r.body);
    assert_eq!(v["maxDays"], 180, "{}", r.body);
    assert_eq!(v["mustChangePassword"], false, "{}", r.body);
    v
}

fn audit_rows(port: u16, event: &str) -> Vec<Value> {
    let r = http(port, "GET", &format!("/cli/users/audit?tail=1000&token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 200, "audit: {}", r.body);
    let v = r.json();
    let rows = v["events"].as_array().cloned().unwrap_or_else(|| panic!("audit shape: {}", r.body));
    rows.into_iter().filter(|e| e["event"] == event).collect()
}

fn assert_code(r: &Resp, status: u16, code: &str, what: &str) {
    assert_eq!((r.status, r.code()), (status, code.to_string()), "{what}: {}", r.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn web_off_lets_a_paired_phone_through_and_keeps_browsers_out() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("phone_user", PW).expect("add phone_user");
    connect_users::add_user("other_user", PW).expect("add other_user");

    // ── web ON: pair a phone the normal way, through the edge ──────────
    let code = own_code(port, "phone_user");
    let paired = pair_through_edge(port, &code, "ios-install-a");
    let device = paired["token"].as_str().expect("token").to_string();
    assert_eq!(paired["username"], "phone_user");
    let r = http(port, "POST", "/cli/auth/device/pair", Some(&format!(r#"{{"code":"{code}","device":{{"id":"x","name":"x"}}}}"#)), EDGE);
    assert_code(&r, 401, "pair_code_invalid", "a code pairs once");

    // A browser session (password login → cookie) while web is ON works.
    let browser = connect_users::create_session("phone_user");
    let cookie = format!("Cookie: k2_session={browser}");
    let web_on = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&cookie, "Origin: https://oona.app.k2.dev"])));
    assert_eq!(web_on.status, 200, "web on: a browser session works: {}", web_on.body);

    // ── web OFF ────────────────────────────────────────────────────────
    set_web(port, false);

    // 1. A device session through the edge → allowed (Bearer and ?token=).
    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&device)])));
    assert_eq!(r.status, 200, "web off + device session (Bearer): {}", r.body);
    assert_eq!(r.json()["username"], "phone_user", "{}", r.body);
    let r = http(port, "GET", &format!("/cli/auth/whoami?token={device}"), None, EDGE);
    assert_eq!(r.status, 200, "web off + device session (?token=): {}", r.body);
    let r = http(port, "GET", "/cli/auth/devices", None, &refs(&with(EDGE, &[&bearer(&device)])));
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    let list = v["devices"].as_array().cloned().unwrap_or_else(|| panic!("devices list: {}", r.body));
    assert_eq!(list.len(), 1, "{}", r.body);
    assert_eq!(list[0]["deviceId"], "ios-install-a");
    assert_eq!(list[0]["current"], true, "the caller's own phone is marked: {}", r.body);
    assert_eq!(list[0]["pairedBy"], "user:phone_user", "{}", r.body);
    assert_eq!(list[0]["pairedWithPresence"], true, "a login's own pairing: {}", r.body);
    assert_eq!(list[0]["pairAgain"], false, "{}", r.body);
    assert_eq!(v["pairAs"]["user"], "phone_user", "{}", r.body);
    assert_eq!(v["pairAs"]["source"], "self", "{}", r.body);
    assert_eq!(v["pairAs"]["needsPassword"], true, "a login types its password: {}", r.body);

    // 2. A browser session → 403 WEB_CLIENT_DISABLED (cookie, or the
    //    password login's token as a Bearer).
    for (what, hdr) in [("cookie", cookie.clone()), ("bearer", bearer(&browser))] {
        let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&hdr])));
        assert_code(&r, 403, "WEB_CLIENT_DISABLED", &format!("web off + browser {what}"));
    }
    let r = http(port, "POST", "/cli/auth/login", Some(r#"{"username":"phone_user","password":"password123","web":true}"#), EDGE);
    assert_code(&r, 403, "WEB_CLIENT_DISABLED", "web off + password login via the edge");
    // 0.46.18: the wall's refused sign-in is in the access audit, under
    // the name it was for, never with the password.
    let walled: Vec<Value> = audit_rows(port, "login").into_iter().filter(|e| e["outcome"] == "web_client_disabled").collect();
    assert_eq!(walled.len(), 1, "{walled:?}");
    assert_eq!((walled[0]["user"].clone(), walled[0]["client"].clone()), (Value::from("phone_user"), Value::from("web")), "{walled:?}");
    assert!(!walled[0].to_string().contains("password123"), "{walled:?}");

    // 3. A forged header without a valid device session → refused.
    for (what, hdrs) in [
        ("no credential", vec!["X-K2-Client: web".to_string()]),
        ("garbage token", vec!["X-K2-Client: web".to_string(), bearer("0123456789abcdef")]),
        ("owner token", vec!["X-K2-Client: web".to_string(), bearer(OWNER_TOKEN)]),
        ("device token in a cookie", vec!["X-K2-Client: web".to_string(), format!("Cookie: k2_session={device}")]),
        ("X-K2-CSRF + plain session", vec!["X-K2-CSRF: web".to_string(), bearer(&browser)]),
    ] {
        let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&hdrs));
        assert_code(&r, 403, "WEB_CLIENT_DISABLED", &format!("web off + forged header ({what})"));
    }
    let r = http(port, "GET", &format!("/cli/auth/whoami?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 200, "the CLI path is unchanged: {}", r.body);

    // 4. A browser can't mint (the wall answers web-marked requests; a
    //    device session through the edge passes the wall and the mint
    //    route itself refuses; a browser Origin on the direct host too).
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some("{}"), &refs(&with(EDGE, &[&cookie])));
    assert_code(&r, 403, "WEB_CLIENT_DISABLED", "cookie through the edge");
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"password":"password123"}"#), &refs(&with(EDGE, &[&bearer(&device)])));
    assert_code(&r, 403, "device_pairing_not_from_browser", "device session through the edge");
    let r = http(
        port,
        "POST",
        "/cli/auth/device/pair-code",
        Some(r#"{"password":"password123"}"#),
        &[&bearer(&browser), "Origin: https://oona.app.k2.dev", "Sec-Fetch-Site: cross-site"],
    );
    assert_code(&r, 403, "device_pairing_not_from_browser", "a browser calling the direct host");

    // 5. The phone's FIRST sign-in works with web off: a code from the
    //    person's own sign-in on the desktop, redeemed through the edge.
    let second = pair_through_edge(port, &own_code(port, "phone_user"), "android-install-b");
    let device_b = second["token"].as_str().expect("token").to_string();
    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&device_b)])));
    assert_eq!(r.status, 200, "a phone paired while web is off: {}", r.body);
    //    …or a code the signed-in Companion makes for itself (native
    //    request or the Tauri origin, no edge markers) with its password.
    let tauri = ["Origin: tauri://localhost", "Sec-Fetch-Site: cross-site"];
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some("{}"), &refs(&with(&tauri, &[&bearer(&device)])));
    assert_code(&r, 400, "usage", "a login must type its password again");
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"password":"nope-nope"}"#), &refs(&with(&tauri, &[&bearer(&device)])));
    assert_code(&r, 401, "password_invalid", "a wrong password");
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"password":"password123"}"#), &refs(&with(&tauri, &[&bearer(&device)])));
    assert_eq!(r.status, 200, "self pair-code from the Companion: {}", r.body);
    assert_eq!(r.json()["user"], "phone_user", "{}", r.body);
    assert_eq!(r.json()["pairUrl"], Value::Null, "no public host on this test box: {}", r.body);
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"user":"other_user","password":"password123"}"#), &[&bearer(&device)]);
    assert_code(&r, 403, "own_sign_in_required", "a login can't name someone else");
    // 0.46.20: nor can the owner token: that person pairs from their own
    // sign-in (an unknown name gets the same answer).
    for who in ["other_user", "phone_user", "nobody"] {
        let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(&format!(r#"{{"user":"{who}"}}"#)), &[]);
        assert_code(&r, 403, "own_sign_in_required", &format!("the owner token naming {who}"));
        assert!(r.json()["error"]["hint"].as_str().is_some_and(|h| h.contains("It can't be requested.")), "{}", r.body);
    }
    let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(r#"{"user":"bad name!"}"#), &[]);
    assert_code(&r, 400, "no_such_login", "a malformed name");
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"user":"phone_user"}"#), &[]);
    assert_code(&r, 401, "login_required", "no credential at all");

    // Mint audit rows name actor and target (F2); the pair row carries the
    // minter; a notice went to the person and the owner (F1).
    let mints = audit_rows(port, "device-pair-code");
    assert!(
        mints.iter().any(|e| e["outcome"] == "ok" && e["user"] == "phone_user" && e["actor"] == "user:phone_user"),
        "self mint row: {mints:?}"
    );
    assert!(
        mints.iter().any(|e| e["outcome"] == "refused" && e["user"] == "other_user" && e["actor"] == "owner-token"),
        "the owner token's refused mint row: {mints:?}"
    );
    assert!(!mints.iter().any(|e| e["outcome"] == "ok" && e["actor"] == "owner-token"), "no owner-token code was made: {mints:?}");
    assert!(mints.iter().any(|e| e["outcome"] == "bad_creds" && e["actor"] == "user:phone_user"), "bad password row: {mints:?}");
    let pairs = audit_rows(port, "device-pair");
    assert!(pairs.iter().any(|e| e["outcome"] == "ok" && e["actor"] == "user:phone_user"), "pair row: {pairs:?}");
    // Review L1: off the tunnel the rows carry the socket peer, not "-".
    assert!(mints.iter().any(|e| e["actor"] == "owner-token" && e["ip"] == "127.0.0.1"), "mint row ip: {mints:?}");
    assert!(pairs.iter().all(|e| e["ip"] == "127.0.0.1"), "pair row ip: {pairs:?}");
    // Review L3: a token that is not session-shaped is no login.
    let r = http(port, "GET", "/cli/auth/devices", None, &[&bearer("not-a-session-token")]);
    assert_code(&r, 401, "login_required", "a garbage bearer");
    let tickets = http(port, "GET", &format!("/cli/feedback/list-all?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(tickets.status, 200, "{}", tickets.body);
    assert!(tickets.body.contains("paired for phone_user"), "pair notice filed: {}", tickets.body);

    // Bad redeems: one answer, no oracle.
    let r = http(port, "POST", "/cli/auth/device/pair", Some(r#"{"code":"K2P-00000-00000-00000-00000","device":{"id":"d","name":"D"}}"#), EDGE);
    assert_code(&r, 401, "pair_code_invalid", "unknown code");
    let code = own_code(port, "phone_user");
    let r = http(port, "POST", "/cli/auth/device/pair", Some(&format!(r#"{{"code":"{code}"}}"#)), EDGE);
    assert_code(&r, 400, "usage", "device is required");
    let r = http(port, "POST", "/cli/auth/device/pair", Some(&format!(r#"{{"code":"{code}","device":{{"id":"bad id!","name":"x"}}}}"#)), EDGE);
    assert_code(&r, 400, "usage", "bad device id");
    let r = http(
        port,
        "POST",
        "/cli/auth/device/pair",
        Some(&format!(r#"{{"code":"{code}","device":{{"id":"d","name":"D"}}}}"#)),
        &refs(&with(EDGE, &["Origin: https://evil.example"])),
    );
    assert_code(&r, 403, "device_pairing_not_from_browser", "a browser page redeeming (F5)");
    let r = http(port, "GET", "/cli/auth/device/pair", None, EDGE);
    assert_eq!(r.status, 405, "pair is POST only: {}", r.body);
    let r = http(port, "GET", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 405, "pair-code is POST only: {}", r.body);

    // App device sign-in (0.46.3) is not walled either.
    let r = http(port, "POST", "/cli/skin/refresh", Some(r#"{"refresh":"k2skr_nope"}"#), EDGE);
    assert_code(&r, 401, "refresh_invalid", "App device refresh must not be walled");

    // 6. Revoke: someone else can't end it; the phone's person can; then
    //    every route answers that token 403 device_session_ended, sockets
    //    included, with web on or off.
    let other = connect_users::create_session("other_user");
    let id_b = second["device"]["sessionId"].as_str().expect("sessionId").to_string();
    let r = http(port, "POST", "/cli/auth/device/revoke", Some(&format!(r#"{{"id":"{id_b}"}}"#)), &[&bearer(&other)]);
    assert_code(&r, 404, "no_such_device", "another login's phone");
    let r = http(port, "POST", "/cli/auth/device/revoke", Some(&format!(r#"{{"id":"{id_b}"}}"#)), &refs(&with(EDGE, &[&bearer(&device)])));
    assert_eq!(r.status, 200, "own phone revoke: {}", r.body);
    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&device_b)])));
    assert_code(&r, 403, "device_session_ended", "a revoked phone through the edge");
    let r = http(port, "GET", &format!("/cli/auth/whoami?token={device_b}"), None, &[]);
    assert_code(&r, 403, "device_session_ended", "a revoked phone on the direct path");
    let ws = raw(
        port,
        &format!(
            "GET /events?token={device_b} HTTP/1.1\r\nHost: oona.k2.dev\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        ),
    );
    assert_code(&ws, 403, "device_session_ended", "a revoked phone opening a socket");
    let revokes = audit_rows(port, "device-revoke");
    assert!(revokes.iter().any(|e| e["actor"] == "user:phone_user"), "revoke row: {revokes:?}");
    //    The owner sees and ends everyone's.
    let r = http(port, "GET", &format!("/cli/auth/devices?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let all = r.json()["devices"].as_array().cloned().unwrap_or_else(|| panic!("{}", r.body));
    assert_eq!(all.len(), 1, "only ios-install-a is left: {}", r.body);
    let id_a = all[0]["id"].as_str().expect("id").to_string();
    let r = http(port, "POST", &format!("/cli/auth/device/revoke?token={OWNER_TOKEN}"), Some(&format!(r#"{{"id":"{id_a}"}}"#)), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&device)])));
    assert_code(&r, 403, "device_session_ended", "the owner revoked it");

    // ── web ON again: unchanged ────────────────────────────────────────
    set_web(port, true);
    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&cookie, "Origin: https://oona.app.k2.dev"])));
    assert_eq!(r.status, 200, "web on: browser session: {}", r.body);
    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&browser)])));
    assert_eq!(r.status, 200, "web on: bearer session through the edge: {}", r.body);
    let r = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&device)]);
    assert_code(&r, 403, "device_session_ended", "web on: an ended phone is still told so");
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"password":"password123"}"#), &refs(&with(EDGE, &[&cookie, "Origin: https://oona.app.k2.dev"])));
    assert_code(&r, 403, "device_pairing_not_from_browser", "web on: a cookie session can't mint");
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"password":"password123"}"#), &refs(&with(EDGE, &[&bearer(&browser)])));
    assert_code(&r, 403, "device_pairing_not_from_browser", "web on: the web app can't mint");
}

/// Which login a code pairs as (0.46.20): a login →
/// itself; the owner token → only the login linked to the owner (named or
/// not), else 409 `owner_login_not_linked`, and only after this computer's
/// own user check; anyone else's login → 403 `own_sign_in_required`, for
/// the owner token and for Owner and Admin LOGINS alike (F2).
#[tokio::test(flavor = "multi_thread")]
async fn who_a_pairing_code_signs_in_as() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let owner_login = add_login("boss", Role::Owner);
    let admin_login = add_login("deputy", Role::Admin);
    let _member = add_login("crew", Role::Member);

    // Owner token, no user, nothing linked → 409; pairAs says so.
    let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some("{}"), &[]);
    assert_code(&r, 409, "owner_login_not_linked", "owner token with no linked login");
    assert!(r.json()["error"]["hint"].as_str().is_some_and(|h| h.contains("Your account")), "{}", r.body);
    let r = http(port, "GET", &format!("/cli/auth/devices?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.json()["pairAs"]["user"], Value::Null, "{}", r.body);
    assert_eq!(r.json()["pairAs"]["error"]["code"], "owner_login_not_linked", "{}", r.body);

    // Review M1: a Member-only link is not the owner's admin account → 409.
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["crew"] })).expect("link crew");
    let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some("{}"), &[]);
    assert_code(&r, 409, "owner_login_not_linked", "a Member-only linked login");
    assert!(r.json()["error"]["hint"].as_str().is_some_and(|h| h.contains("admin login")), "{}", r.body);

    // Linked → the code pairs as the linked login.
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["deputy"] })).expect("link deputy");
    let r = http(port, "GET", &format!("/cli/auth/devices?token={OWNER_TOKEN}"), None, &[]);
    let pa = r.json()["pairAs"].clone();
    assert_eq!((pa["user"].clone(), pa["source"].clone(), pa["needsPassword"].clone()), (Value::from("deputy"), Value::from("owner-linked"), Value::from(false)), "{}", r.body);
    assert_eq!(pa.get("choices"), None, "the owner token picks nobody else's login (0.46.20): {}", r.body);
    assert_eq!(pa["needsConfirm"], true, "{}", r.body);
    assert_eq!(pa["confirm"]["action"], "owner-login", "{}", r.body);
    assert_eq!(pa["confirm"]["secretId"], "pair:deputy", "{}", r.body);
    assert_eq!(pa["confirm"]["methods"], serde_json::json!(["local-auth"]), "this test computer's check: {}", r.body);
    let r = http(port, "GET", "/cli/auth/devices", None, &[&bearer(&owner_login)]);
    assert_eq!(r.json()["pairAs"].get("choices"), None, "a login gets no choices (F2): {}", r.body);
    assert_eq!(r.json()["pairAs"]["needsConfirm"], false, "a login types its password instead: {}", r.body);

    // 0.46.20: the owner token's code for its own login needs this
    // computer's own user check. Declined, or no check here: no code.
    for (answer, status, code) in [("decline", 403, "confirm_failed"), ("none", 403, "vault_presence_required")] {
        std::env::set_var("K2_TEST_PRESENCE", answer);
        let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some("{}"), &[]);
        std::env::remove_var("K2_TEST_PRESENCE");
        assert_code(&r, status, code, &format!("the owner token's code with the check {answer}"));
        if answer == "none" {
            assert_eq!(r.json()["confirm"]["action"], "owner-login", "{}", r.body);
            assert_eq!(r.json()["confirm"]["secretId"], "pair:deputy", "{}", r.body);
            assert!(r.json()["error"]["hint"].as_str().is_some_and(|h| h.contains("Agents: don't run it")), "{}", r.body);
        }
    }
    let refused = audit_rows(port, "device-pair-code");
    assert_eq!(
        refused.iter().filter(|e| e["outcome"] == "refused_confirm" && e["user"] == "deputy" && e["actor"] == "owner-token").count(),
        2,
        "{refused:?}"
    );
    // Approved at this computer: the code pairs as the linked login, and
    // the phone counts as paired with a person's check.
    let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some("{}"), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["user"], "deputy", "{}", r.body);
    let paired = pair_through_edge(port, r.json()["code"].as_str().expect("code"), "linked-1");
    assert_eq!(paired["username"], "deputy");
    let r = http(port, "GET", &format!("/cli/auth/devices?token={OWNER_TOKEN}"), None, &[]);
    let linked = r.json()["devices"].as_array().cloned().unwrap_or_default().into_iter().find(|d| d["deviceId"] == "linked-1");
    let linked = linked.unwrap_or_else(|| panic!("the linked phone is listed: {}", r.body));
    assert_eq!((linked["pairedBy"].clone(), linked["pairedWithPresence"].clone()), (Value::from("owner-token"), Value::from(true)), "{linked}");
    let crew_phone = pair_through_edge(port, &own_code(port, "crew"), "crew-1");
    assert_eq!(crew_phone["username"], "crew");
    // mine=1 (the profile modal): the owner token sees its linked login's
    // phones only; without it, everyone's.
    let r = http(port, "GET", &format!("/cli/auth/devices?mine=1&token={OWNER_TOKEN}"), None, &[]);
    let mine: Vec<Value> = r.json()["devices"].as_array().cloned().unwrap_or_else(|| panic!("{}", r.body));
    assert_eq!(mine.iter().map(|d| d["username"].clone()).collect::<Vec<_>>(), vec![Value::from("deputy")], "{}", r.body);
    let r = http(port, "GET", &format!("/cli/auth/devices?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.json()["devices"].as_array().map(Vec::len), Some(2), "{}", r.body);

    // Owner token naming a login: only its own linked login.
    let named = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(r#"{"user":"Deputy"}"#), &[]);
    assert_eq!((named.status, named.json()["user"].clone()), (200, Value::from("deputy")), "{}", named.body);
    for who in ["crew", "boss"] {
        let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(&format!(r#"{{"user":"{who}"}}"#)), &[]);
        assert_code(&r, 403, "own_sign_in_required", &format!("the owner token naming {who}"));
    }

    // Owner and Admin LOGINS: themselves only.
    for (who, tok) in [("boss", &owner_login), ("deputy", &admin_login)] {
        let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"user":"crew","password":"password123"}"#), &[&bearer(tok)]);
        assert_code(&r, 403, "own_sign_in_required", &format!("{who} minting for crew"));
        let r = http(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"password":"password123"}"#), &[&bearer(tok)]);
        assert_eq!(r.status, 200, "{who} for itself: {}", r.body);
        assert_eq!(r.json()["user"], who, "{}", r.body);
    }

    // Pending codes per login are capped at 3: the oldest stops working.
    let codes: Vec<String> = (0..4).map(|_| own_code(port, "boss")).collect();
    let body = format!(r#"{{"code":"{}","device":{{"id":"cap-0","name":"C"}}}}"#, codes[0]);
    let r = http(port, "POST", "/cli/auth/device/pair", Some(&body), EDGE);
    assert_code(&r, 401, "pair_code_invalid", "the 4th code evicted the 1st");
    pair_through_edge(port, &codes[3], "cap-3");

    // A login that must change its password gets no code (409).
    connect_users::set_must_change_password("deputy", true).expect("flag deputy");
    let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some("{}"), &[]);
    assert_code(&r, 409, "password_change_required", "owner token for a must-change linked login");
    assert_eq!(
        r.json()["error"]["hint"],
        "This password is temporary. Sign in on the desktop and choose a new one, then pair from Settings → Network → Companion with a QR code.",
        "{}",
        r.body
    );
}

/// The landing page and the iOS app-site-association file: exact content,
/// no redirect, no credential, open with web access off.
#[tokio::test(flavor = "multi_thread")]
async fn the_pair_page_and_app_links_answer_with_web_off() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    set_web(port, false);
    for hdrs in [vec![], EDGE.to_vec()] {
        let r = http(port, "GET", "/.well-known/apple-app-site-association", None, &hdrs);
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.header("content-type").as_deref(), Some("application/json"));
        assert_eq!(r.header("location"), None, "no redirect");
        let v = r.json();
        assert_eq!(
            v,
            serde_json::json!({"applinks":{"apps":[],"details":[{
                "appID":"36B8R93HXV.com.alakazamlabs.k2so.companion",
                "paths":["/pair"],
                "appIDs":["36B8R93HXV.com.alakazamlabs.k2so.companion"],
                "components":[{"/":"/pair"}]
            }]}}),
            "{}",
            r.body
        );

        let r = http(port, "GET", "/pair", None, &hdrs);
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.header("content-type").as_deref(), Some("text/html; charset=utf-8"));
        let csp = r.header("content-security-policy").expect("CSP");
        assert!(csp.starts_with("default-src 'none'; script-src 'nonce-"), "{csp}");
        assert_eq!(r.header("referrer-policy").as_deref(), Some("no-referrer"));
        assert_eq!(r.header("cache-control").as_deref(), Some("no-store"));
        assert!(r.body.contains("Open this in the K2 app"));
        assert!(r.body.contains("k2companion://pair?server="));
    }
    // A query is ignored; a fragment never reaches a server at all.
    let r = http(port, "GET", "/pair?code=leak", None, &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains("leak"), "the page never echoes the request");
    // Nothing else is served under /.well-known/ by this dispatcher (ACME
    // HTTP-01 has its own :80 listener), so an ACME path answers as before.
    let r = http(port, "GET", "/.well-known/acme-challenge/some-token", None, &[]);
    assert_eq!(r.status, 404, "{}", r.body);
    let r = http(port, "GET", "/.well-known/assetlinks.json", None, &[]);
    assert_eq!(r.status, 404, "not served until the Play fingerprint is known: {}", r.body);
}

/// Companion's pair screen: `POST /cli/auth/device/pair/check` says what a
/// code pairs as WITHOUT using it, works with web access off through the
/// edge, and shares the redeem's buckets and failure accounting.
#[tokio::test(flavor = "multi_thread")]
async fn pair_check_never_uses_a_code_and_is_throttled_like_a_pair() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("checked", PW).expect("add");
    set_web(port, false);
    let code = own_code(port, "checked");
    let check_body = format!(r#"{{"code":"{code}"}}"#);
    for _ in 0..3 {
        let r = http(port, "POST", "/cli/auth/device/pair/check", Some(&check_body), EDGE);
        assert_eq!(r.status, 200, "check with web off through the edge: {}", r.body);
        let v = r.json();
        assert_eq!(v["ok"], true, "{}", r.body);
        assert_eq!(v["user"], "checked", "{}", r.body);
        assert_eq!(v["host"], Value::Null, "no public host on this test box: {}", r.body);
        assert!(v["expiresInSecs"].as_i64().is_some_and(|s| s > 0 && s <= 600), "{}", r.body);
    }
    pair_through_edge(port, &code, "checked-phone");
    let r = http(port, "POST", "/cli/auth/device/pair/check", Some(&check_body), EDGE);
    assert_code(&r, 401, "pair_code_invalid", "a used code");
    let r = http(port, "POST", "/cli/auth/device/pair/check", Some(r#"{"code":"K2P-00000-00000-00000-00000"}"#), EDGE);
    assert_code(&r, 401, "pair_code_invalid", "an unknown code");
    let r = http(port, "POST", "/cli/auth/device/pair/check", Some(&check_body), &refs(&with(EDGE, &["Origin: https://evil.example"])));
    assert_code(&r, 403, "device_pairing_not_from_browser", "a browser page checking");
    let r = http(port, "GET", "/cli/auth/device/pair/check", None, EDGE);
    assert_eq!(r.status, 405, "check is POST only: {}", r.body);
    let checks = audit_rows(port, "device-pair-check");
    assert_eq!(checks.len(), 2, "failed checks are audited, successful ones are not: {checks:?}");
    assert!(checks.iter().all(|e| e["outcome"] == "unknown" && e["ip"] == "127.0.0.1"), "{checks:?}");

    // Throttle, exactly as a hosted server's phone arrives: through
    // <label>.app.k2.dev, i.e. the tunnel ingress (no relay address here)
    // with the Worker's headers, web access off, no Origin. Checks share the
    // redeem's shared bucket, so failed guesses run out for both.
    let bad = r#"{"code":"K2P-11111-11111-11111-11111"}"#;
    let r = http(d.tunnel_port, "POST", "/cli/auth/device/pair/check", Some(&check_body), &refs(&with(EDGE, &["Origin: https://oona.app.k2.dev"])));
    assert_code(&r, 403, "device_pairing_not_from_browser", "a browser Origin through the edge");
    for i in 0..crate_shared_limit() {
        let r = http(d.tunnel_port, "POST", "/cli/auth/device/pair/check", Some(bad), EDGE);
        assert_code(&r, 401, "pair_code_invalid", &format!("guess {i} through the edge"));
    }
    let r = http(d.tunnel_port, "POST", "/cli/auth/device/pair/check", Some(bad), EDGE);
    assert_code(&r, 429, "rate_limited", "the next check");
    let r = http(
        d.tunnel_port,
        "POST",
        "/cli/auth/device/pair",
        Some(r#"{"code":"K2P-11111-11111-11111-11111","device":{"id":"d","name":"D"}}"#),
        EDGE,
    );
    assert_code(&r, 429, "rate_limited", "a pair after the checks used the bucket");
}

fn crate_shared_limit() -> usize {
    k2_daemon::login_throttle::TUNNEL_SHARED_LIMIT
}

/// With a public host, a code comes with its link and QR.
#[tokio::test(flavor = "multi_thread")]
async fn a_code_comes_with_its_pair_link_and_qr() {
    let _g = lock();
    let _home = HomeEnv::set();
    k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
        token: "tok".to_string(),
        subdomain: "oona".to_string(),
        ..Default::default()
    })
    .expect("seed tunnel config");
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("linked", PW).expect("add");
    connect_users::set_role("linked", Role::Admin).expect("admin");
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["linked"] })).expect("link");
    let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(r#"{"user":"linked"}"#), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    let code = v["code"].as_str().expect("code");
    assert_eq!(v["host"], "oona.k2.dev", "{}", r.body);
    assert_eq!(v["pairUrl"], format!("https://oona.k2.dev/pair#{code}"), "{}", r.body);
    let size = v["qr"]["size"].as_u64().expect("qr size") as usize;
    let rows = v["qr"]["rows"].as_array().expect("qr rows");
    assert_eq!(rows.len(), size);
    assert!(rows.iter().all(|row| row.as_str().is_some_and(|s| s.len() == size && s.bytes().all(|b| b == b'0' || b == b'1'))));
}

/// A password change ends paired phones (403 `device_session_ended`) and
/// voids an unredeemed code.
#[tokio::test(flavor = "multi_thread")]
async fn a_password_change_ends_paired_phones_and_voids_codes() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("rotating_user", PW).expect("add");
    set_web(port, false);
    let paired = pair_through_edge(port, &own_code(port, "rotating_user"), "ios-1");
    let device = paired["token"].as_str().expect("token").to_string();
    let pending = own_code(port, "rotating_user");
    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&device)])));
    assert_eq!(r.status, 200, "{}", r.body);

    connect_users::set_password("rotating_user", "a-new-password-789").expect("set_password");

    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&device)])));
    assert_code(&r, 403, "device_session_ended", "after a password change, through the edge");
    let r = http(port, "GET", &format!("/cli/auth/whoami?token={device}"), None, &[]);
    assert_code(&r, 403, "device_session_ended", "after a password change, direct");
    let body = format!(r#"{{"code":"{pending}","device":{{"id":"ios-2","name":"P"}}}}"#);
    let r = http(port, "POST", "/cli/auth/device/pair", Some(&body), EDGE);
    assert_code(&r, 401, "pair_code_invalid", "a code made before the password change");
}

// ── 0.46.6 pair success: the pair_code_changed frame and the status read ──

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn events_socket(port: u16, token: &str) -> Ws {
    let url = format!("ws://127.0.0.1:{port}/cli/sessions/events?token={token}");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.expect("events WS opens");
    assert!(next_kind(&mut ws, "hello", Duration::from_secs(5)).await.is_some(), "no hello");
    ws
}

async fn next_kind(ws: &mut Ws, kind: &str, wait: Duration) -> Option<Value> {
    use futures_util::StreamExt;
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        match tokio::time::timeout(left, ws.next()).await {
            Err(_) => return None,
            Ok(None) => panic!("events socket closed"),
            Ok(Some(Err(e))) => panic!("events socket error: {e}"),
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(t)))) => {
                let v: Value = serde_json::from_str(&t).expect("frame JSON");
                if v["kind"] == kind {
                    return Some(v);
                }
            }
            Ok(Some(Ok(_))) => {}
        }
    }
}

/// The next `pair_code_changed` frame for `code_id` (frames for other
/// tests' codes in this process are skipped).
async fn next_code(ws: &mut Ws, code_id: &str, wait: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let f = next_kind(ws, "pair_code_changed", left).await?;
        if f["codeId"] == code_id {
            return Some(f);
        }
    }
}

/// `http` off the async worker (a blocking socket).
fn call(port: u16, method: &str, path_and_query: &str, body: Option<&str>, extra: &[&str]) -> Resp {
    tokio::task::block_in_place(|| http(port, method, path_and_query, body, extra))
}

fn status_of(port: u16, token: &str, code_id: &str) -> Resp {
    call(port, "GET", &format!("/cli/auth/device/pair-code/status?id={code_id}&token={token}"), None, &[])
}

/// The frame carries the code id, state, login, device name and session
/// id; never the code (in any spelling) or the device token.
fn assert_no_secrets(frame: &Value, code: &str, token: Option<&str>) {
    let text = frame.to_string();
    let body = code.trim_start_matches("K2P-").replace('-', "");
    assert!(!text.contains(code) && !text.contains(&body), "the code rode the frame: {text}");
    if let Some(t) = token {
        assert!(!text.contains(t), "the device token rode the frame: {text}");
    }
    let keys: std::collections::BTreeSet<&str> =
        frame.as_object().expect("frame object").keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["codeId", "deviceName", "kind", "sessionId", "state", "user"].into_iter().collect(),
        "exactly the documented fields: {text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_redeem_and_an_expiry_reach_only_the_minters_sockets_without_secrets() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("ps_phone", PW).expect("add ps_phone");
    // The owner token pairs only its own linked login (0.46.20).
    connect_users::set_role("ps_phone", Role::Admin).expect("admin");
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["ps_phone"] })).expect("link");
    // An Owner-role login the owner did NOT link: its own person.
    let other = add_login("ps_other", Role::Owner);
    let mut owner_ws = events_socket(port, OWNER_TOKEN).await;
    let mut other_ws = events_socket(port, &other).await;

    // Mint: the answer carries a code id that is not the code.
    let r = call(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(r#"{"user":"ps_phone"}"#), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let code = r.json()["code"].as_str().expect("code").to_string();
    let code_id = r.json()["codeId"].as_str().expect("codeId").to_string();
    assert!(code_id.starts_with("pc_") && code_id.len() == 27, "{code_id}");

    // Status: pending for the minter; 404 for anyone else; GET only.
    let s = status_of(port, OWNER_TOKEN, &code_id);
    assert_eq!(s.status, 200, "{}", s.body);
    assert_eq!((s.json()["state"].clone(), s.json()["user"].clone()), (Value::from("pending"), Value::from("ps_phone")), "{}", s.body);
    assert!(!s.body.contains(&code), "the status never echoes the code: {}", s.body);
    assert_code(&status_of(port, &other, &code_id), 404, "no_such_code", "another login reads the owner's code");
    assert_code(&status_of(port, OWNER_TOKEN, "pc_000000000000000000000000"), 404, "no_such_code", "an unknown id");
    let r = call(port, "GET", &format!("/cli/auth/device/pair-code/status?id={code_id}"), None, &[]);
    assert_code(&r, 401, "login_required", "no token");
    let r = call(port, "GET", &format!("/cli/auth/device/pair-code/status?token={OWNER_TOKEN}"), None, &[]);
    assert_code(&r, 400, "usage", "no id");
    let r = call(port, "POST", &format!("/cli/auth/device/pair-code/status?id={code_id}&token={OWNER_TOKEN}"), Some("{}"), &[]);
    assert_eq!(r.status, 405, "POST is refused: {}", r.body);

    // The phone redeems: the answer adds serverName (never deviceName).
    let body = format!(r#"{{"code":"{code}","device":{{"id":"ios-ps","name":"iPhone"}}}}"#);
    let r = call(port, "POST", "/cli/auth/device/pair", Some(&body), EDGE);
    assert_eq!(r.status, 200, "{}", r.body);
    let paired = r.json();
    assert!(paired["serverName"].as_str().is_some_and(|n| !n.trim().is_empty()), "{}", r.body);
    assert_eq!(paired.get("deviceName"), None, "no top-level deviceName: {}", r.body);
    let token = paired["token"].as_str().expect("token").to_string();
    let session_id = paired["device"]["sessionId"].as_str().expect("sessionId").to_string();

    let f = next_code(&mut owner_ws, &code_id, Duration::from_secs(5)).await.expect("the minter hears the redeem");
    assert_eq!(
        f,
        serde_json::json!({
            "kind": "pair_code_changed",
            "codeId": code_id,
            "state": "paired",
            "user": "ps_phone",
            "deviceName": "iPhone",
            "sessionId": session_id,
        })
    );
    assert_no_secrets(&f, &code, Some(&token));
    assert!(
        next_code(&mut other_ws, &code_id, Duration::from_millis(1200)).await.is_none(),
        "another person's socket never hears it"
    );
    // The frame's sessionId is the new row in the phones list.
    let r = call(port, "GET", &format!("/cli/auth/devices?token={OWNER_TOKEN}"), None, &[]);
    assert!(r.json()["devices"].as_array().expect("devices").iter().any(|d| d["id"] == session_id.as_str()), "{}", r.body);
    let s = status_of(port, OWNER_TOKEN, &code_id);
    assert_eq!(
        (s.json()["state"].clone(), s.json()["deviceName"].clone(), s.json()["sessionId"].clone()),
        (Value::from("paired"), Value::from("iPhone"), Value::from(session_id.clone())),
        "{}",
        s.body
    );

    // Expiry: an unused code is reported expired once its time is up.
    let r = call(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(r#"{"user":"ps_phone"}"#), &[]);
    let late_code = r.json()["code"].as_str().expect("code").to_string();
    let late_id = r.json()["codeId"].as_str().expect("codeId").to_string();
    assert!(k2_core::connect_device_pairing::expire_now_for_test(&late_id), "pending");
    assert!(k2_core::connect_device_pairing::sweep_expired() >= 1, "the code ran out");
    let f = next_code(&mut owner_ws, &late_id, Duration::from_secs(5)).await.expect("the minter hears the expiry");
    assert_eq!(
        f,
        serde_json::json!({
            "kind": "pair_code_changed",
            "codeId": late_id,
            "state": "expired",
            "user": "ps_phone",
            "deviceName": null,
            "sessionId": null,
        })
    );
    assert_no_secrets(&f, &late_code, None);
    assert!(next_code(&mut other_ws, &late_id, Duration::from_millis(1200)).await.is_none());
    assert_eq!(status_of(port, OWNER_TOKEN, &late_id).json()["state"], "expired");

    // A login's own code reaches only that login's sockets.
    let r = call(port, "POST", "/cli/auth/device/pair-code", Some(r#"{"password":"password123"}"#), &[&bearer(&other)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let own_code = r.json()["code"].as_str().expect("code").to_string();
    let own_id = r.json()["codeId"].as_str().expect("codeId").to_string();
    assert_code(&status_of(port, OWNER_TOKEN, &own_id), 404, "no_such_code", "the owner token did not mint it");
    assert_eq!(status_of(port, &other, &own_id).json()["state"], "pending");
    let body = format!(r#"{{"code":"{own_code}","device":{{"id":"and-ps","name":"Android phone"}}}}"#);
    let r = call(port, "POST", "/cli/auth/device/pair", Some(&body), EDGE);
    assert_eq!(r.status, 200, "{}", r.body);
    let f = next_code(&mut other_ws, &own_id, Duration::from_secs(5)).await.expect("the minting login hears it");
    assert_eq!(
        (f["codeId"].clone(), f["deviceName"].clone(), f["user"].clone()),
        (Value::from(own_id.clone()), Value::from("Android phone"), Value::from("ps_other"))
    );
    assert!(next_code(&mut owner_ws, &own_id, Duration::from_millis(1200)).await.is_none(), "the owner's sockets don't");
}

// ── K2 Companion 2026-11-17: a temporary password, set from a phone ────

const TEMP_PW: &str = "temporary-pw-1";
const NEW_PW: &str = "brand-new-pw-2";

fn temp_login(name: &str) {
    connect_users::add_user(name, TEMP_PW).expect("add");
    connect_users::set_must_change_password(name, true).expect("flag");
}

/// The phone asks for a ticket the way it reaches a hosted server: through
/// the tunnel with the edge's markers.
fn ask_ticket(port: u16, user: &str, password: &str) -> Resp {
    let body = serde_json::json!({ "username": user, "password": password }).to_string();
    http(port, "POST", "/cli/auth/device/password-ticket", Some(&body), EDGE)
}

fn ticket_of(r: &Resp, user: &str) -> String {
    assert_eq!(r.status, 200, "ticket: {}", r.body);
    let v = r.json();
    assert_eq!(v["ok"], true, "{}", r.body);
    assert_eq!(v["user"], user, "{}", r.body);
    assert_eq!(v["expiresInSecs"], 600, "{}", r.body);
    assert_eq!(v["changePath"], "/cli/auth/change-password", "{}", r.body);
    assert!(v["expiresAt"].as_str().is_some(), "{}", r.body);
    match v["ticket"].as_str() {
        Some(t) if t.starts_with("k2pct_") && t.len() == 70 => t.to_string(),
        _ => panic!("no ticket in {}", r.body),
    }
}

fn change_with(port: u16, cred: &str, current: &str, new: &str, extra: &[&str]) -> Resp {
    let body = serde_json::json!({ "currentPassword": current, "newPassword": new }).to_string();
    let bearer = bearer(cred);
    http(port, "POST", "/cli/auth/change-password", Some(&body), &refs(&with(extra, &[&bearer])))
}

fn error_of(r: &Resp) -> String {
    match r.json()["error"].as_str() {
        Some(e) => e.to_string(),
        None => panic!("no string error in {} {:?}", r.status, r.body),
    }
}

/// A phone paired the way a v0.46.18 server did it (no marker): the code
/// made by `by`, redeemed in this process. Its device session token.
fn old_phone(user: &str, by: &str, device: &str) -> String {
    let code = k2_core::connect_device_pairing::mint(user, by).unwrap_or_else(|e| panic!("mint for {user}: {e:?}"));
    k2_core::connect_device_pairing::redeem(&code.code, device, device).expect("store").expect("the code pairs").token
}

fn device_row(port: u16, device_id: &str) -> Value {
    let r = http(port, "GET", &format!("/cli/auth/devices?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["devices"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|d| d["deviceId"] == device_id)
        .unwrap_or_else(|| panic!("{device_id} listed: {}", r.body))
}

/// 0.46.20 update: a store from v0.46.18 with phones paired from
/// the owner token. The first start keeps the owner's own linked login's
/// phone working (grandfathered) and lists it, with another login's phone
/// still waiting, in one owner notice (name, login, paired, last used).
/// Keep and a review phone's removal take this computer's own check, the
/// owner token only (a login or an agent passport is refused), and are
/// audited. A second start does nothing more.
#[tokio::test(flavor = "multi_thread")]
async fn the_update_keeps_the_owners_phone_and_the_owner_keeps_or_removes_the_rest() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    let boss = add_login("up_boss", Role::Admin);
    let mate = add_login("up_mate", Role::Member);
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["up_boss"] })).expect("link");
    let boss_phone = old_phone("up_boss", "owner-token", "up-boss-phone");
    let mate_phone = old_phone("up_mate", "owner-token", "up-mate-phone");
    let gone_phone = old_phone("up_mate", "owner-token", "up-mate-old");
    for t in [&boss_phone, &mate_phone, &gone_phone] {
        assert!(connect_users::device_session_needs_own_pairing(t), "unchecked before the first start");
    }
    // Member desktop grants from before the update: from the owner key, a
    // terminal tab, and a person's own sign-in (the review lists the first
    // two only).
    add_login("up_view", Role::Member);
    add_login("up_seen", Role::Member);
    {
        use k2_core::desktop::{grants, wire::Mode, CONSOLE};
        grants::grant(CONSOLE, "up_mate", Mode::View, "owner").expect("grant from the owner key");
        grants::grant("dv_up1", "up_mate", Mode::View, "owner").expect("grant on a virtual desktop");
        grants::grant(CONSOLE, "up_view", Mode::View, "shell").expect("grant from a terminal tab");
        grants::grant(CONSOLE, "up_seen", Mode::View, "login:up_boss").expect("grant from a sign-in");
    }

    // The first start of this version.
    k2_daemon::connect_device_routes::review_at_boot();
    let boss_row = device_row(port, "up-boss-phone");
    assert_eq!((boss_row["grandfathered"].clone(), boss_row["pairAgain"].clone()), (Value::from(true), Value::from(false)), "{boss_row}");
    assert!(boss_row["lastUsedAt"].as_str().is_some_and(|t| !t.is_empty()), "{boss_row}");
    assert!(!connect_users::device_session_needs_own_pairing(&boss_phone), "the owner's own phone keeps working");
    let mate_row = device_row(port, "up-mate-phone");
    assert_eq!((mate_row["grandfathered"].clone(), mate_row["pairAgain"].clone()), (Value::from(false), Value::from(true)), "{mate_row}");
    let mate_id = mate_row["id"].as_str().expect("id").to_string();
    let gone_id = device_row(port, "up-mate-old")["id"].as_str().expect("id").to_string();

    // One owner notice lists both kinds.
    let tickets = http(port, "GET", &format!("/cli/feedback/list-all?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(tickets.status, 200, "{}", tickets.body);
    assert_eq!(tickets.body.matches("Owner-key access to review (7)").count(), 1, "{}", tickets.body);
    for want in ["kept automatically after this update", "needs Keep", "**up_boss**", "**up_mate**", "last used about", "keep <id>"] {
        assert!(tickets.body.contains(want), "the notice says {want:?}: {}", tickets.body);
    }
    // Phone names are escaped for Markdown (a name comes from the phone).
    for name in [r"up\\-boss\\-phone", r"up\\-mate\\-phone", r"up\\-mate\\-old"] {
        assert!(tickets.body.contains(name), "the notice names {name}: {}", tickets.body);
    }
    assert_eq!(tickets.body.matches("kept automatically after this update").count(), 1, "{}", tickets.body);
    assert_eq!(tickets.body.matches("needs Keep").count(), 2, "{}", tickets.body);
    // The desktop grants from the owner key and a terminal tab, each with
    // its revoke line; not the one a person made from their own sign-in.
    let command = k2_core::brand::CLI_NAME;
    for want in [
        "**up_mate** may watch this computer's screen (view): granted ".to_string(),
        format!("from the owner key; revoke with `{command} desktop revoke up_mate`"),
        "**up_mate** may watch the virtual desktop `dv_up1` (view)".to_string(),
        format!("revoke with `{command} desktop revoke up_mate --desktop dv_up1`"),
        "**up_view** may watch this computer's screen (view)".to_string(),
        "from a terminal tab on this computer".to_string(),
        // The links to the owner, so a link to someone else's login shows.
        "**up_boss** (Admin login) counts as you, the owner".to_string(),
    ] {
        assert!(tickets.body.contains(&want), "the notice says {want:?}: {}", tickets.body);
    }
    assert!(!tickets.body.contains("up_seen"), "a grant made from a sign-in isn't listed: {}", tickets.body);

    // Keep: never a login, never an agent passport, never without the check.
    let keep_body = serde_json::json!({ "id": mate_id }).to_string();
    let passport = k2_daemon::session_token::mint_session_token(
        &k2_core::session::SessionId::new(),
        "pane-keep",
        k2_daemon::session_token::HookPrincipal { workspace_uuid: "ws-keep".into(), agent_address: "agent-keep".into() },
        k2_daemon::session_token::CredMode::ApiKey,
        k2_daemon::session_token::Provider::Anthropic,
    );
    for (who, cred) in [("the person's own login", mate.clone()), ("an Admin login", boss.clone()), ("an agent passport", passport.clone())] {
        let r = http(port, "POST", "/cli/auth/device/keep", Some(&keep_body), &[&bearer(&cred)]);
        assert!(r.status == 403 || r.status == 401, "{who} keeping: {} {}", r.status, r.body);
        if r.status == 403 && r.code() == "owner_check_required" {
            assert!(r.json()["error"]["hint"].as_str().is_some_and(|h| h.contains("It can't be requested.")), "{}", r.body);
        }
    }
    for (answer, code) in [("none", "vault_presence_required"), ("decline", "confirm_failed")] {
        std::env::set_var("K2_TEST_PRESENCE", answer);
        let r = http(port, "POST", &format!("/cli/auth/device/keep?token={OWNER_TOKEN}"), Some(&keep_body), &[]);
        std::env::remove_var("K2_TEST_PRESENCE");
        assert_code(&r, 403, code, &format!("keep with the check {answer}"));
        if answer == "none" {
            assert_eq!(r.json()["confirm"]["secretId"], format!("keep:{mate_id}"), "{}", r.body);
        }
    }
    assert!(connect_users::device_session_needs_own_pairing(&mate_phone), "still waiting after every refusal");
    let r = http(port, "GET", &format!("/cli/auth/device/keep?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 405, "keep is POST only: {}", r.body);
    let r = http(port, "POST", &format!("/cli/auth/device/keep?token={OWNER_TOKEN}"), Some(&keep_body), &[]);
    assert_eq!(r.status, 200, "approved at this computer: {}", r.body);
    assert_eq!((r.json()["kept"].clone(), r.json()["username"].clone()), (Value::from(mate_id.clone()), Value::from("up_mate")), "{}", r.body);
    assert!(!connect_users::device_session_needs_own_pairing(&mate_phone), "kept");
    let keeps = audit_rows(port, "device-keep");
    assert!(keeps.iter().any(|e| e["outcome"] == "ok" && e["user"] == "up_mate" && e["actor"] == "owner-token"), "{keeps:?}");
    assert!(keeps.iter().filter(|e| e["outcome"].as_str().is_some_and(|o| o.starts_with("refused"))).count() >= 4, "refusals are audited: {keeps:?}");

    // Removing a phone on the review list takes the same check.
    let rm = serde_json::json!({ "id": gone_id }).to_string();
    std::env::set_var("K2_TEST_PRESENCE", "none");
    let r = http(port, "POST", &format!("/cli/auth/device/revoke?token={OWNER_TOKEN}"), Some(&rm), &[]);
    std::env::remove_var("K2_TEST_PRESENCE");
    assert_code(&r, 403, "vault_presence_required", "removing a review phone without the check");
    assert_eq!(r.json()["confirm"]["secretId"], format!("remove:{gone_id}"), "{}", r.body);
    assert!(connect_users::token_state(&gone_phone) == connect_users::TokenState::Live, "not removed without the check");
    let r = http(port, "POST", &format!("/cli/auth/device/revoke?token={OWNER_TOKEN}"), Some(&rm), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let r = http(port, "GET", &format!("/cli/auth/whoami?token={gone_phone}"), None, &[]);
    assert_code(&r, 403, "device_session_ended", "removed");
    assert!(audit_rows(port, "device-revoke").iter().any(|e| e["user"] == "up_mate" && e["actor"] == "owner-token"), "removal audited");

    // A second start: nothing more (no second notice, nothing re-stamped).
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["up_boss", "up_mate"] })).expect("link later");
    let late_phone = old_phone("up_mate", "owner-token", "up-mate-late");
    k2_daemon::connect_device_routes::review_at_boot();
    assert!(connect_users::device_session_needs_own_pairing(&late_phone), "a login linked later grandfathers nothing");
    let tickets = http(port, "GET", &format!("/cli/feedback/list-all?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(tickets.body.matches("Owner-key access to review").count(), 1, "one notice: {}", tickets.body);
}

/// 0.46.20: over the wire, making an Admin and turning an Admin login back
/// on with the owner token take this computer's own check, and every
/// attempt is in the access audit, refusals included.
#[tokio::test(flavor = "multi_thread")]
async fn owner_token_admin_steps_are_checked_and_audited() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("adm_wire", PW).expect("add");
    let post = |path: &str, body: &str| http(port, "POST", &format!("{path}?token={OWNER_TOKEN}"), Some(body), &[]);
    std::env::set_var("K2_TEST_PRESENCE", "none");
    let r = post("/cli/users/set-role", r#"{"username":"adm_wire","role":"admin"}"#);
    std::env::remove_var("K2_TEST_PRESENCE");
    assert_code(&r, 403, "vault_presence_required", "making an Admin without the check");
    assert_eq!(r.json()["confirm"]["secretId"], "admin:adm_wire", "{}", r.body);
    let r = post("/cli/users/set-role", r#"{"username":"adm_wire","role":"admin"}"#);
    assert_eq!(r.status, 200, "approved: {}", r.body);
    let roles = audit_rows(port, "set-role");
    assert!(roles.iter().any(|e| e["user"] == "adm_wire" && e["outcome"] == "rejected:403" && e["actor"] == "owner-token"), "{roles:?}");
    assert!(roles.iter().any(|e| e["user"] == "adm_wire" && e["outcome"] == "member->admin"), "{roles:?}");

    let r = post("/cli/users/set-disabled", r#"{"username":"adm_wire","disabled":true}"#);
    assert_eq!(r.status, 200, "turning it off needs no check: {}", r.body);
    std::env::set_var("K2_TEST_PRESENCE", "decline");
    let r = post("/cli/users/set-disabled", r#"{"username":"adm_wire","disabled":false}"#);
    std::env::remove_var("K2_TEST_PRESENCE");
    assert_code(&r, 403, "confirm_failed", "turning an Admin back on, declined");
    let r = post("/cli/users/set-disabled", r#"{"username":"adm_wire","disabled":false}"#);
    assert_eq!(r.status, 200, "approved: {}", r.body);
    let rows = audit_rows(port, "set-disabled");
    for want in ["disabled", "rejected:403", "enabled"] {
        assert!(rows.iter().any(|e| e["user"] == "adm_wire" && e["outcome"] == want && e["actor"] == "owner-token"), "{want}: {rows:?}");
    }
}

/// 0.46.20 (S3): the owner token's pairing code is throttled BEFORE this
/// computer's own check, so a refused attempt counts too and nothing can
/// raise the owner's prompt past the limit.
#[tokio::test(flavor = "multi_thread")]
async fn owner_token_pairing_attempts_are_throttled_before_the_check() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("thr_boss", PW).expect("add");
    connect_users::set_role("thr_boss", Role::Admin).expect("admin");
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["thr_boss"] })).expect("link");
    std::env::set_var("K2_TEST_PRESENCE", "decline");
    let mut codes = Vec::new();
    for _ in 0..k2_daemon::connect_device_routes::MINT_LIMIT + 1 {
        let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some("{}"), &[]);
        codes.push((r.status, r.code()));
    }
    std::env::remove_var("K2_TEST_PRESENCE");
    let limit = k2_daemon::connect_device_routes::MINT_LIMIT;
    assert!(codes[..limit].iter().all(|c| *c == (403, "confirm_failed".to_string())), "{codes:?}");
    assert_eq!(codes[limit], (429, "rate_limited".to_string()), "the next one never reaches the check: {codes:?}");
}

/// Item 4: a pairing 409 for a login that must change its password names
/// that login (the owner named its own linked login, or the code was made
/// for it).
#[tokio::test(flavor = "multi_thread")]
async fn the_pairing_409_names_the_login_that_must_change_its_password() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    temp_login("tp_named");
    connect_users::set_role("tp_named", Role::Admin).expect("admin");
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["tp_named"] })).expect("link");
    connect_users::add_user("tp_late", PW).expect("add");
    set_web(port, false);

    let r = http(port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(r#"{"user":"TP_Named"}"#), &[]);
    assert_code(&r, 409, "password_change_required", "owner token naming a must-change login");
    assert_eq!(r.json()["error"]["user"], "tp_named", "{}", r.body);
    assert_eq!(r.json()["error"]["ticketPath"], "/cli/auth/device/password-ticket", "{}", r.body);

    // A code made before the flag: check and redeem name the code's login.
    let code = own_code(port, "tp_late");
    connect_users::set_must_change_password("tp_late", true).expect("flag");
    let r = http(port, "POST", "/cli/auth/device/pair/check", Some(&format!(r#"{{"code":"{code}"}}"#)), EDGE);
    assert_code(&r, 409, "password_change_required", "check");
    assert_eq!(r.json()["error"]["user"], "tp_late", "{}", r.body);
    let body = format!(r#"{{"code":"{code}","device":{{"id":"late-1","name":"P"}}}}"#);
    let r = http(port, "POST", "/cli/auth/device/pair", Some(&body), EDGE);
    assert_code(&r, 409, "password_change_required", "redeem");
    assert_eq!(r.json()["error"]["user"], "tp_late", "{}", r.body);
    let rows = audit_rows(port, "device-pair");
    assert!(rows.iter().any(|e| e["user"] == "tp_late" && e["outcome"] == "password_change_required"), "{rows:?}");
}

/// Item 1: with web access off, a must-change login gets a ticket for its
/// temporary password; the ticket reaches change-password only, works
/// once, and nothing after the change.
#[tokio::test(flavor = "multi_thread")]
async fn a_ticket_sets_the_new_password_with_web_off_and_opens_nothing_else() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.tunnel_port;
    temp_login("tp_phone");
    connect_users::add_user("tp_plain", PW).expect("add");
    set_web(d.port, false);

    // Today's wall: the password sign-in through the edge is refused.
    let r = http(port, "POST", "/cli/auth/login", Some(&format!(r#"{{"username":"tp_phone","password":"{TEMP_PW}"}}"#)), EDGE);
    assert_ne!(r.status, 200, "the password sign-in stays walled: {}", r.body);

    // Wrong password, unknown name, a login with nothing to change: one 401.
    let wrong = ask_ticket(port, "tp_phone", "not-it");
    assert_code(&wrong, 401, "password_invalid", "wrong temporary password");
    let ghost = ask_ticket(port, "tp_ghost", TEMP_PW);
    let plain = ask_ticket(port, "tp_plain", PW);
    assert_eq!((ghost.status, ghost.body.clone()), (401, wrong.body.clone()), "an unknown name answers like a wrong password");
    assert_eq!((plain.status, plain.body.clone()), (401, wrong.body.clone()), "so does a login with no pending change");
    assert_eq!(connect_users::lockout_failed_count("tp_plain"), 1, "and it counts toward that login's lockout");
    // Never from a browser page.
    let body = serde_json::json!({ "username": "tp_phone", "password": TEMP_PW }).to_string();
    let r = http(port, "POST", "/cli/auth/device/password-ticket", Some(&body), &refs(&with(EDGE, &["Origin: https://oona.app.k2.dev"])));
    assert_code(&r, 403, "device_pairing_not_from_browser", "a browser page asking for a ticket");

    let ticket = ticket_of(&ask_ticket(port, "TP_Phone", TEMP_PW), "tp_phone");
    assert_eq!(connect_users::lockout_failed_count("tp_phone"), 0, "the right password clears the count");

    // The ticket is no session: every other route refuses it.
    let r = http(port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&ticket)])));
    assert_code(&r, 403, "WEB_CLIENT_DISABLED", "whoami through the edge");
    for (method, path) in [("GET", "/cli/auth/whoami"), ("GET", "/cli/auth/devices"), ("GET", "/cli/users/policy"), ("GET", "/cli/users")] {
        let r = http(d.port, method, path, None, &[&bearer(&ticket)]);
        assert!(r.status == 401 || r.status == 403, "{method} {path} with a ticket (no web wall): {} {}", r.status, r.body);
        assert!(!r.body.contains("tp_phone"), "{method} {path} says nothing about the login: {}", r.body);
    }
    let r = http(d.port, "POST", "/cli/auth/device/pair-code", Some(&format!(r#"{{"password":"{TEMP_PW}"}}"#)), &[&bearer(&ticket)]);
    assert_code(&r, 401, "login_required", "no pairing code from a ticket");
    // Not as a cookie, and not from a browser page.
    let cookie = format!("Cookie: k2_session={ticket}");
    let cp = serde_json::json!({ "currentPassword": TEMP_PW, "newPassword": NEW_PW }).to_string();
    let r = http(port, "POST", "/cli/auth/change-password", Some(&cp), &refs(&with(EDGE, &[&cookie])));
    assert_ne!(r.status, 200, "a ticket in a cookie: {}", r.body);
    let r = change_with(port, &ticket, TEMP_PW, NEW_PW, &refs(&with(EDGE, &["Origin: https://oona.app.k2.dev"])));
    assert_code(&r, 403, "WEB_CLIENT_DISABLED", "a browser page with a ticket");

    // Item 2 and 3 on the ticket path: the same password, a wrong current.
    let r = change_with(port, &ticket, TEMP_PW, TEMP_PW, EDGE);
    assert_eq!((r.status, error_of(&r)), (400, "password_unchanged".to_string()), "{}", r.body);
    assert!(r.json()["message"].as_str().is_some(), "{}", r.body);
    let r = change_with(port, &ticket, "not-it", NEW_PW, EDGE);
    assert_eq!((r.status, error_of(&r)), (401, "current_password_wrong".to_string()), "{}", r.body);
    assert!(connect_users::must_change_password("tp_phone"), "nothing changed yet");

    // The change.
    let r = change_with(port, &ticket, TEMP_PW, NEW_PW, EDGE);
    assert_eq!(r.status, 200, "change with a ticket through the edge: {}", r.body);
    assert_eq!(r.json()["success"], true, "{}", r.body);
    assert!(!connect_users::must_change_password("tp_phone"));
    assert!(connect_users::verify("tp_phone", NEW_PW));
    let cps = audit_rows(d.port, "change-password");
    assert!(cps.iter().any(|e| e["user"] == "tp_phone" && e["outcome"] == "ok"), "{cps:?}");
    let tickets = audit_rows(d.port, "device-password-ticket");
    assert!(tickets.iter().any(|e| e["user"] == "TP_Phone" && e["outcome"] == "ok"), "{tickets:?}");
    // 0.46.20: a typed name with no login is audited as unknown_username.
    assert!(tickets.iter().any(|e| e["user"] == k2_core::auth_audit::UNKNOWN_USERNAME && e["outcome"] == "bad_creds"), "{tickets:?}");
    assert!(!tickets.iter().any(|e| e["user"] == "tp_ghost"), "{tickets:?}");

    // Once: the ticket is spent, and the new password gets no new one.
    let r = change_with(port, &ticket, NEW_PW, "third-pw-3333", EDGE);
    assert_code(&r, 403, "WEB_CLIENT_DISABLED", "a spent ticket through the edge");
    let r = change_with(d.port, &ticket, NEW_PW, "third-pw-3333", &[]);
    assert_eq!((r.status, r.body.as_str()), (401, r#"{"error":"unauthorized"}"#), "a spent ticket");
    assert_code(&ask_ticket(port, "tp_phone", NEW_PW), 401, "password_invalid", "no ticket once changed");
    assert_code(&ask_ticket(port, "tp_phone", TEMP_PW), 401, "password_invalid", "nor for the old temporary one");
    // Now the person can pair a phone to it, with the password they chose.
    pair_through_edge(d.port, &own_code_with(d.port, "tp_phone", NEW_PW), "tp-phone-1");
}

/// Item 1: a ticket expires, and dies when someone else sets the password.
#[tokio::test(flavor = "multi_thread")]
async fn a_ticket_expires_and_dies_with_a_password_reset() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.tunnel_port;
    temp_login("tp_exp");
    set_web(d.port, false);
    let ticket = ticket_of(&ask_ticket(port, "tp_exp", TEMP_PW), "tp_exp");
    assert!(k2_core::connect_password_ticket::expire_now_for_test(&ticket));
    let r = change_with(d.port, &ticket, TEMP_PW, NEW_PW, &[]);
    assert_eq!((r.status, r.body.as_str()), (401, r#"{"error":"unauthorized"}"#), "an expired ticket");
    let r = change_with(port, &ticket, TEMP_PW, NEW_PW, EDGE);
    assert_code(&r, 403, "WEB_CLIENT_DISABLED", "an expired ticket through the edge");
    assert!(connect_users::must_change_password("tp_exp"));

    // An owner reset to another temporary password ends the ticket.
    let ticket = ticket_of(&ask_ticket(port, "tp_exp", TEMP_PW), "tp_exp");
    connect_users::set_password("tp_exp", "second-temp-4").expect("reset");
    connect_users::set_must_change_password("tp_exp", true).expect("flag again");
    let r = change_with(d.port, &ticket, "second-temp-4", NEW_PW, &[]);
    assert_eq!((r.status, r.body.as_str()), (401, r#"{"error":"unauthorized"}"#), "a ticket from before the reset");
    assert!(connect_users::verify("tp_exp", "second-temp-4"));
}

/// Item 3: change-password tells a wrong current password, a lock and a
/// dead session apart; a lock answers 423 with retryAfterSecs and
/// Retry-After. The ticket door's lock does the same for any name.
#[tokio::test(flavor = "multi_thread")]
async fn change_password_answers_tell_wrong_locked_and_dead_apart() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    temp_login("tp_codes");
    let session = connect_users::create_session("tp_codes");

    // Item 2 on the session path: the temporary password as the new one.
    let r = change_with(port, &session, TEMP_PW, TEMP_PW, &[]);
    assert_eq!((r.status, error_of(&r)), (400, "password_unchanged".to_string()), "{}", r.body);
    assert!(connect_users::verify("tp_codes", TEMP_PW) && connect_users::must_change_password("tp_codes"));

    let dead = "ab".repeat(32);
    let r = change_with(port, &dead, TEMP_PW, NEW_PW, &[]);
    assert_eq!((r.status, r.body.as_str()), (401, r#"{"error":"unauthorized"}"#), "a dead session");
    let r = change_with(port, &dead, "not-it", NEW_PW, &[]);
    assert_eq!((r.status, r.body.as_str()), (401, r#"{"error":"unauthorized"}"#), "a dead session never checks the password");
    assert_eq!(connect_users::lockout_failed_count("tp_codes"), 0, "nor counts");

    for i in 0..4 {
        let r = change_with(port, &session, "not-it", NEW_PW, &[]);
        assert_eq!((r.status, error_of(&r)), (401, "current_password_wrong".to_string()), "wrong {i}: {}", r.body);
    }
    let r = change_with(port, &session, "not-it", NEW_PW, &[]);
    assert_eq!((r.status, error_of(&r)), (423, "locked".to_string()), "the guess that locks: {}", r.body);
    let secs = r.json()["retryAfterSecs"].as_i64().unwrap_or_else(|| panic!("retryAfterSecs: {}", r.body));
    assert!(secs > 0 && secs <= 900, "{}", r.body);
    assert_eq!(r.header("Retry-After"), Some(secs.to_string()), "{}", r.head);
    let r = change_with(port, &session, TEMP_PW, NEW_PW, &[]);
    assert_eq!((r.status, error_of(&r)), (423, "locked".to_string()), "locked: the right password too: {}", r.body);
    assert!(r.header("Retry-After").is_some(), "{}", r.head);
    let rows = audit_rows(port, "change-password");
    let outcomes: Vec<&str> = rows.iter().filter(|e| e["user"] == "tp_codes").filter_map(|e| e["outcome"].as_str()).collect();
    assert_eq!(outcomes, ["unchanged", "bad_current", "bad_current", "bad_current", "bad_current", "locked", "locked"], "{rows:?}");

    // The ticket door (0.46.20: counted per name and address): a name
    // with no login locks after five failures like any login, 423 with
    // the wait (no oracle).
    for _ in 1..k2_core::signin_guard::PAIR_LIMIT {
        assert_code(&ask_ticket(d.tunnel_port, "tp_nobody", "x"), 401, "password_invalid", "before the lock");
    }
    let r = ask_ticket(d.tunnel_port, "tp_nobody", "x");
    assert_code(&r, 423, "locked", "a name with no login locks the same way");
    assert!(r.json()["error"]["retryAfterSecs"].as_i64().is_some_and(|s| s > 0), "{}", r.body);
    assert!(r.header("Retry-After").is_some(), "{}", r.head);
}

/// 0.46.18: an OWNER login with a temporary password, on a server with web
/// access off, gets a ticket and sets its own password through it (no
/// on-server owner check stands in the way of a self change), then signs
/// in fully and pairs a phone.
#[tokio::test(flavor = "multi_thread")]
async fn a_temporary_owner_with_web_off_sets_its_password_with_a_ticket_then_signs_in_and_pairs() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    connect_users::add_user("tp_owner", PW).expect("add");
    connect_users::set_role("tp_owner", Role::Owner).expect("owner");
    let chief = add_login("tp_chief", Role::Owner);
    // Another Owner resets it: someone else's password, so temporary.
    let r = http(
        d.port,
        "POST",
        "/cli/users/set-password",
        Some(&format!(r#"{{"username":"tp_owner","password":"{TEMP_PW}"}}"#)),
        &[&bearer(&chief)],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        (r.json()["mustChangePassword"].clone(), r.json()["ownLogin"].clone()),
        (Value::from(true), Value::from(false)),
        "{}",
        r.body
    );
    set_web(d.port, false);

    // Web off: the password sign-in through the edge is walled, and the
    // wall's refusal is in the access audit.
    let login = format!(r#"{{"username":"tp_owner","password":"{TEMP_PW}"}}"#);
    let r = http(d.tunnel_port, "POST", "/cli/auth/login", Some(&login), EDGE);
    assert_code(&r, 403, "WEB_CLIENT_DISABLED", "the temporary Owner's sign-in through the edge");
    let walled = audit_rows(d.port, "login");
    assert!(walled.iter().any(|e| e["user"] == "tp_owner" && e["outcome"] == "web_client_disabled"), "{walled:?}");
    // No pairing code for it yet (the owner token, whose own login it is);
    // the 409 names the way out.
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["tp_owner"] })).expect("link");
    let r = http(d.port, "POST", &format!("/cli/auth/device/pair-code?token={OWNER_TOKEN}"), Some(r#"{"user":"tp_owner"}"#), &[]);
    assert_code(&r, 409, "password_change_required", "a code for the temporary Owner");
    let e = r.json()["error"].clone();
    assert_eq!(
        (e["user"].clone(), e["ticketPath"].clone()),
        (Value::from("tp_owner"), Value::from("/cli/auth/device/password-ticket")),
        "{}",
        r.body
    );
    assert_eq!(
        e["hint"],
        "This password is temporary. Sign in on the desktop and choose a new one, then pair from Settings → Network → Companion with a QR code.",
        "{}",
        r.body
    );

    // The ticket, and the change through it, both through the edge.
    let ticket = ticket_of(&ask_ticket(d.tunnel_port, "tp_owner", TEMP_PW), "tp_owner");
    // Bearer only (0.46.18): the same ticket in `?token=` changes nothing,
    // directly or through the edge, and isn't spent by trying.
    let cp = serde_json::json!({ "currentPassword": TEMP_PW, "newPassword": NEW_PW }).to_string();
    let r = http(d.port, "POST", &format!("/cli/auth/change-password?token={ticket}"), Some(&cp), &[]);
    assert_eq!((r.status, r.body.as_str()), (401, r#"{"error":"unauthorized"}"#), "a ticket in ?token=");
    let r = http(d.tunnel_port, "POST", &format!("/cli/auth/change-password?token={ticket}"), Some(&cp), EDGE);
    assert_code(&r, 403, "WEB_CLIENT_DISABLED", "a ticket in ?token= through the edge");
    assert!(connect_users::must_change_password("tp_owner"), "nothing changed");
    let r = change_with(d.tunnel_port, &ticket, TEMP_PW, NEW_PW, EDGE);
    assert_eq!(r.status, 200, "the Owner's own change with a ticket: {}", r.body);
    assert!(!connect_users::must_change_password("tp_owner"));
    assert!(connect_users::verify("tp_owner", NEW_PW));

    // A full sign-in (the desktop's direct path) and a pairing code.
    let login = format!(r#"{{"username":"tp_owner","password":"{NEW_PW}"}}"#);
    let r = http(d.port, "POST", "/cli/auth/login", Some(&login), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["mustChangePassword"], false, "{}", r.body);
    assert_eq!(r.json().get("hint"), None, "{}", r.body);
    let session = r.json()["token"].as_str().expect("token").to_string();
    let r = http(d.port, "GET", "/cli/auth/devices", None, &[&bearer(&session)]);
    assert_eq!(r.status, 200, "no longer restricted: {}", r.body);
    let r = http(d.port, "POST", "/cli/auth/device/pair-code", Some(&format!(r#"{{"password":"{NEW_PW}"}}"#)), &[&bearer(&session)]);
    assert_eq!(r.status, 200, "pair-code for itself: {}", r.body);
    assert_eq!(r.json()["user"], "tp_owner", "{}", r.body);
    let paired = pair_through_edge(d.port, r.json()["code"].as_str().expect("code"), "tp-owner-phone");
    assert_eq!(paired["username"], "tp_owner");
    let device = paired["token"].as_str().expect("token").to_string();
    let r = http(d.tunnel_port, "GET", "/cli/auth/whoami", None, &refs(&with(EDGE, &[&bearer(&device)])));
    assert_eq!(r.status, 200, "the paired phone through the edge with web off: {}", r.body);
}

/// 0.46.18: a live change-password ticket is an unknown token on
/// every other route. For every row of the route table (GET and POST, any
/// floor but the public ones, the change-password route itself aside), the
/// WebSocket doors, the `/v1` API and the hook ingest, a live ticket as
/// Bearer gets exactly (status and body) what a dead ticket of the same
/// shape gets, never a socket, and the answer never names the login; the
/// ticket is still live afterwards (nothing spent or upgraded it). Where a
/// ticket gets a success at all (an open status read), an unknown session
/// token and no token at all get that same answer: a ticket never gets
/// more than an unknown or absent token.
#[tokio::test(flavor = "multi_thread")]
async fn a_live_ticket_is_an_unknown_token_on_every_other_route() {
    use k2_daemon::routes::route_policy::{self, Floor};
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    temp_login("tp_table");
    let live = ticket_of(&ask_ticket(d.tunnel_port, "tp_table", TEMP_PW), "tp_table");
    let dead = format!("k2pct_{}", "0f".repeat(32));
    let unknown = "5e".repeat(32);
    assert_ne!(live, dead);

    // One request with each credential; a different answer, a socket or
    // the login's name in the answer is a failure (all listed at the end).
    // Returns the live ticket's answer.
    fn check(port: u16, creds: [&str; 3], method: &str, path: &str, extra: &[&str], fails: &mut Vec<String>) -> Resp {
        let [live, dead, unknown] = creds;
        let body = (method == "POST").then_some("{}");
        let ask = |tok: Option<&str>| {
            let auth: Vec<String> = tok.map(bearer).into_iter().collect();
            http(port, method, path, body, &refs(&with(extra, &refs(&auth))))
        };
        let with_live = ask(Some(live));
        let with_dead = ask(Some(dead));
        if (with_live.status, &with_live.body) != (with_dead.status, &with_dead.body) {
            fails.push(format!("{method} {path}: live {} {} vs a dead ticket {} {}", with_live.status, with_live.body, with_dead.status, with_dead.body));
        }
        if (200..300).contains(&with_live.status) {
            let other = ask(Some(unknown));
            if (with_live.status, &with_live.body) != (other.status, &other.body) {
                fails.push(format!("{method} {path}: a ticket gets {} {} but an unknown token gets {} {}", with_live.status, with_live.body, other.status, other.body));
            }
            // What no token gets there, for the record (logout answers any
            // token, not none; a status read answers everyone).
            let none = ask(None);
            if none.status != with_live.status && path != "/cli/auth/logout" {
                fails.push(format!("{method} {path}: a ticket and an unknown token get {} but no token gets {} {}", with_live.status, none.status, none.body));
            }
        }
        if with_live.status == 101 {
            fails.push(format!("{method} {path}: a socket for a ticket"));
        }
        if with_live.body.contains("tp_table") {
            fails.push(format!("{method} {path}: names the login: {}", with_live.body));
        }
        with_live
    }
    let mut fails: Vec<String> = Vec::new();
    let mut open: Vec<String> = Vec::new();
    let mut rows = 0usize;
    for r in route_policy::ROUTES {
        for (m, floor) in [("GET", r.get), ("POST", r.post)] {
            let Some(floor) = floor else { continue };
            if floor == Floor::Public || r.path == "/cli/auth/change-password" {
                continue;
            }
            let answer = check(port, [&live, &dead, &unknown], m, r.path, &[], &mut fails);
            if (200..300).contains(&answer.status) {
                open.push(format!("{m} {}", r.path));
            }
            rows += 1;
        }
    }
    assert!(rows > 1000, "walked only {rows} route rows");
    let upgrade = ["Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==", "Sec-WebSocket-Version: 13"];
    let mut doors: Vec<(&str, &str, bool)> = vec![("GET", "/events", true), ("GET", "/v1/sandboxes", false)];
    for r in route_policy::ROUTES {
        if r.get.is_some() && ["stream", "events", "subscribe", "grid", "socket", "/ws"].iter().any(|w| r.path.contains(w)) {
            doors.push(("GET", r.path, true));
        }
    }
    for p in route_policy::V1_POST_EXACT.iter().chain(route_policy::HOOK_POST_EXACT) {
        doors.push(("POST", *p, false));
    }
    assert!(doors.len() > 8, "only {} socket and API doors", doors.len());
    for (m, p, ws) in &doors {
        let extra: &[&str] = if *ws { &upgrade } else { &[] };
        let answer = check(port, [&live, &dead, &unknown], m, p, extra, &mut fails);
        if (200..300).contains(&answer.status) {
            open.push(format!("{m} {p}"));
        }
    }
    assert!(fails.is_empty(), "{} of {} requests treated a live ticket differently:\n{}", fails.len(), rows + doors.len(), fails.join("\n"));
    // The open reads seen (each already checked against no token): status
    // reads that answer anyone, never a session.
    assert!(open.len() < 10, "more routes than expected answer anyone: {open:?}");

    // Nothing spent it: it still changes the password, once.
    assert_eq!(k2_core::connect_password_ticket::holder(&live).as_deref(), Some("tp_table"));
    let r = change_with(port, &live, TEMP_PW, NEW_PW, &[]);
    assert_eq!(r.status, 200, "{}", r.body);
}
