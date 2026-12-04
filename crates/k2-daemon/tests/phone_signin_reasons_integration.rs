//! 0.47.1: phones that stay signed in, and why a phone was signed out.
//!
//! - `login-as-device-v1`: `POST /cli/auth/login {username, password, device}`
//!   mints a device session in the pair reply's shape; without `device` the
//!   answer is today's; a bad `device` is a 400 and a browser page's device
//!   login a 403, before any password check; the same device id replaces
//!   its earlier session; the 21st phone ends the least recently used; a
//!   device login never sets the `k2_session` cookie.
//! - `session-end-reason-v1`: an ended session's token keeps today's status and
//!   error text and gains `details: {reason, endedAt}`, whoami included; a
//!   token never issued gets nothing added.
//!
//! A real in-process daemon (temp `$HOME`), as `companion_web_off_integration`.

// Each test holds TEST_LOCK for its whole run on purpose: the tests share
// one process-wide `$HOME` and in-memory stores, so they must not overlap.
#![allow(clippy::await_holding_lock)]

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::connect_users;
use k2_daemon::test_harness;
use serde_json::{json, Value};

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const OWNER_TOKEN: &str = "owner-token-phone-signin-0471";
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
}

fn raw(port: u16, req: &str) -> Resp {
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("set read timeout");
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
        let tmp_home = std::env::temp_dir().join(format!("k2-phone-signin-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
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

fn bearer(tok: &str) -> String {
    format!("Authorization: Bearer {tok}")
}

fn login(port: u16, body: &Value, extra: &[&str]) -> Resp {
    http(port, "POST", "/cli/auth/login", Some(&body.to_string()), extra)
}

fn device_login(port: u16, user: &str, id: &str, name: &str) -> Value {
    let r = login(port, &json!({ "username": user, "password": PW, "device": { "id": id, "name": name } }), &[]);
    assert_eq!(r.status, 200, "device login: {}", r.body);
    r.json()
}

fn token_of(v: &Value) -> String {
    match v["token"].as_str() {
        Some(t) if t.len() == 64 => t.to_string(),
        _ => panic!("no token in {v}"),
    }
}

fn keys(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().unwrap_or_else(|| panic!("not an object: {v}")).keys().cloned().collect();
    k.sort();
    k
}

/// The ended-session details of a refusal: `(reason, endedAt)`.
fn details(r: &Resp) -> (String, String) {
    let v = r.json();
    match (v["details"]["reason"].as_str(), v["details"]["endedAt"].as_str()) {
        (Some(reason), Some(at)) => {
            chrono::DateTime::parse_from_rfc3339(at).unwrap_or_else(|e| panic!("endedAt {at:?}: {e}"));
            (reason.to_string(), at.to_string())
        }
        _ => panic!("no details in {} {}", r.status, r.body),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_without_device_is_todays_and_with_device_is_a_phone() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("oona", PW).expect("add oona");

    // Without device: today's answer, a 7-day password session, no phone.
    let r = login(port, &json!({ "username": "oona", "password": PW }), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(keys(&v), vec!["expiresAt", "mustChangePassword", "token", "username"], "{v}");
    let exp = chrono::DateTime::parse_from_rfc3339(v["expiresAt"].as_str().expect("expiresAt")).expect("rfc3339");
    let days = (exp.with_timezone(&chrono::Utc) - chrono::Utc::now()).num_hours();
    assert!((7 * 24 - 1..=7 * 24).contains(&days), "7 days: {days} h");
    assert!(connect_users::device_sessions(Some("oona")).expect("list").is_empty(), "a password login is no phone");
    assert_eq!(connect_users::validate_device_session(&token_of(&v)), None);
    // `device: null` is today's login too.
    let r = login(port, &json!({ "username": "oona", "password": PW, "device": null }), &[]);
    assert_eq!(keys(&r.json()), vec!["expiresAt", "mustChangePassword", "token", "username"], "{}", r.body);

    // With device: the pair reply's shape and a device session.
    let v = device_login(port, "Oona", "ios-a.1:x_y-z", "  Oona's   iPhone  ");
    assert_eq!(
        keys(&v),
        vec!["device", "expiresAt", "maxDays", "maxExpiresAt", "mustChangePassword", "ok", "role", "slidingDays", "token", "username"],
        "{v}"
    );
    assert_eq!((v["ok"].as_bool(), v["username"].as_str(), v["role"].as_str()), (Some(true), Some("oona"), Some("member")), "{v}");
    assert_eq!((v["slidingDays"].as_i64(), v["maxDays"].as_i64(), v["mustChangePassword"].as_bool()), (Some(30), Some(180), Some(false)), "{v}");
    assert_eq!((v["device"]["id"].as_str(), v["device"]["name"].as_str()), (Some("ios-a.1:x_y-z"), Some("Oona's iPhone")), "{v}");
    let tok = token_of(&v);
    let list = connect_users::device_sessions(Some("oona")).expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(v["device"]["sessionId"].as_str(), Some(list[0].id.as_str()), "{v}");
    assert_eq!(list[0].paired_by.as_deref(), Some("user:oona"));
    assert!(list[0].paired_with_presence, "the person's own sign-in: never on the Keep list");
    let who = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&tok)]);
    assert_eq!(who.status, 200, "{}", who.body);
    assert_eq!(who.json()["username"], "oona");

    // Through the edge in web mode: a phone's credential, never a cookie.
    let edge_dev = login(port, &json!({ "username": "oona", "password": PW, "device": { "id": "ios-edge", "name": "E" } }), EDGE);
    assert_eq!(edge_dev.status, 200, "{}", edge_dev.body);
    assert!(!edge_dev.head.to_ascii_lowercase().contains("k2_session="), "no session cookie on a device login: {}", edge_dev.head);
    let edge_pw = login(port, &json!({ "username": "oona", "password": PW }), EDGE);
    assert_eq!(edge_pw.status, 200, "{}", edge_pw.body);
    assert!(edge_pw.head.to_ascii_lowercase().contains("k2_session="), "a web password login keeps its cookie: {}", edge_pw.head);

    // Signing in again on the same phone replaces its session: `repaired`.
    let again = device_login(port, "oona", "ios-a.1:x_y-z", "Oona's iPhone");
    let old = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&tok)]);
    assert_eq!(old.status, 403, "{}", old.body);
    assert_eq!(old.json()["error"]["code"], "device_session_ended", "today's code: {}", old.body);
    assert_eq!(details(&old).0, "repaired");
    assert_eq!(old.json()["error"]["details"]["reason"], "repaired", "{}", old.body);
    let new = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&token_of(&again))]);
    assert_eq!(new.status, 200, "{}", new.body);

    // A wrong password with device is today's 401, and mints nothing.
    let before = connect_users::device_sessions(Some("oona")).expect("list").len();
    let r = login(port, &json!({ "username": "oona", "password": "nope-wrong", "device": { "id": "ios-w", "name": "W" } }), &[]);
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(r.body, r#"{"error":"invalid username or password"}"#);
    assert_eq!(connect_users::device_sessions(Some("oona")).expect("list").len(), before);

    // The route stays POST only.
    let g = http(port, "GET", "/cli/auth/login", None, &[]);
    assert_eq!(g.status, 405, "{}", g.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_device_fields_are_a_400_and_a_browser_page_a_403() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("bado", PW).expect("add");
    let long_id = "a".repeat(129);
    let long_name = "n".repeat(81);
    for (what, device) in [
        ("empty id", json!({ "id": "", "name": "x" })),
        ("missing id", json!({ "name": "x" })),
        ("spaces in the id", json!({ "id": "ios a", "name": "x" })),
        ("a slash in the id", json!({ "id": "ios/a", "name": "x" })),
        ("129-character id", json!({ "id": long_id, "name": "x" })),
        ("numeric id", json!({ "id": 7, "name": "x" })),
        ("81-character name", json!({ "id": "ios-ok", "name": long_name })),
        ("numeric name", json!({ "id": "ios-ok", "name": 5 })),
        ("not an object", json!("ios-ok")),
    ] {
        let r = login(port, &json!({ "username": "bado", "password": PW, "device": device }), &[]);
        assert_eq!(r.status, 400, "{what}: {}", r.body);
        assert_eq!(r.json()["error"]["code"], "usage", "{what}: {}", r.body);
    }
    // At the limits it is fine: 128-character id, 80 characters once trimmed.
    let v = device_login(port, "bado", &"b".repeat(128), &format!("  {}  ", "m".repeat(80)));
    assert_eq!(v["device"]["name"].as_str().map(|n| n.chars().count()), Some(80), "{v}");
    assert_eq!(connect_users::device_sessions(Some("bado")).expect("list").len(), 1, "only the good one minted");
    // An empty name is the pairing default.
    let v = device_login(port, "bado", "ios-noname", "   ");
    assert_eq!(v["device"]["name"], "Phone", "{v}");

    // A browser page's device login: refused before the password check.
    let r = login(
        port,
        &json!({ "username": "bado", "password": PW, "device": { "id": "ios-b", "name": "B" } }),
        &["Origin: https://evil.example"],
    );
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(r.json()["error"]["code"], "device_pairing_not_from_browser", "{}", r.body);
    assert_eq!(connect_users::device_sessions(Some("bado")).expect("list").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_twenty_first_phone_ends_the_least_recently_used() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("many", PW).expect("add");
    let first = token_of(&device_login(port, "many", "ios-0", "P0"));
    for i in 1..connect_users::MAX_DEVICE_SESSIONS_PER_USER {
        device_login(port, "many", &format!("ios-{i}"), &format!("P{i}"));
    }
    assert_eq!(connect_users::device_sessions(Some("many")).expect("list").len(), 20);
    let r = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&first)]);
    assert_eq!(r.status, 200, "still live at 20: {}", r.body);
    device_login(port, "many", "ios-20", "P20");
    assert_eq!(connect_users::device_sessions(Some("many")).expect("list").len(), 20);
    let r = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&first)]);
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(details(&r).0, "evicted");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ended_password_session_keeps_its_answer_and_says_why() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("why", PW).expect("add");
    let tok = token_of(&login(port, &json!({ "username": "why", "password": PW }), &[]).json());
    let ok = http(port, "GET", "/status", None, &[&bearer(&tok)]);
    assert_eq!(ok.status, 200, "{}", ok.body);

    // Unknown token: today's body, byte for byte, no details.
    let unknown = "0".repeat(64);
    let r = http(port, "GET", "/status", None, &[&bearer(&unknown)]);
    assert_eq!((r.status, r.body.as_str()), (403, r#"{"error":"invalid or missing token"}"#));
    let r = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&unknown)]);
    assert_eq!((r.status, r.body.as_str()), (403, r#"{"error":"Invalid or missing auth token"}"#));

    // The password changes: the same status and text, plus details.
    connect_users::set_password("why", "password456").expect("set password");
    let r = http(port, "GET", "/status", None, &[&bearer(&tok)]);
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(r.json()["error"], "invalid or missing token", "{}", r.body);
    assert_eq!(keys(&r.json()), vec!["details", "error"], "{}", r.body);
    assert_eq!(details(&r).0, "password_changed");
    let w = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&tok)]);
    assert_eq!(w.status, 403, "{}", w.body);
    assert_eq!(w.json()["error"], "Invalid or missing auth token", "{}", w.body);
    assert_eq!(details(&w).0, "password_changed");
    // `?token=` reads the same.
    let q = http(port, "GET", &format!("/cli/auth/whoami?token={tok}"), None, &[]);
    assert_eq!(details(&q).0, "password_changed");

    // Signed out: `logged_out`.
    let t2 = token_of(&login(port, &json!({ "username": "why", "password": "password456" }), &[]).json());
    let out = http(port, "POST", "/cli/auth/logout", Some("{}"), &[&bearer(&t2)]);
    assert_eq!(out.status, 200, "{}", out.body);
    let w = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&t2)]);
    assert_eq!((w.status, details(&w).0), (403, "logged_out".to_string()), "{}", w.body);

    // After 30 days the reason is gone: today's body again.
    connect_users::age_session_ends_for_test(connect_users::SESSION_END_KEEP_DAYS + 1);
    assert!(connect_users::prune_session_ends() >= 2);
    let r = http(port, "GET", "/status", None, &[&bearer(&tok)]);
    assert_eq!((r.status, r.body.as_str()), (403, r#"{"error":"invalid or missing token"}"#));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_login_that_must_change_its_password_is_restricted_like_todays() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("tmpdev", PW).expect("add");
    connect_users::set_must_change_password("tmpdev", true).expect("flag");
    let r = login(port, &json!({ "username": "tmpdev", "password": PW, "device": { "id": "ios-t", "name": "T" } }), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["mustChangePassword"], true, "{v}");
    assert!(v["hint"].as_str().is_some_and(|h| !h.is_empty()), "{v}");
    let tok = token_of(&v);
    let w = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&tok)]);
    assert_eq!(w.status, 200, "{}", w.body);
    let s = http(port, "GET", "/status", None, &[&bearer(&tok)]);
    assert_eq!(s.status, 403, "restricted until the password changes: {}", s.body);
    // Changing it ends the restricted session (`password_changed`).
    let body = json!({ "currentPassword": PW, "newPassword": "password789" }).to_string();
    let c = http(port, "POST", "/cli/auth/change-password", Some(&body), &[&bearer(&tok)]);
    assert_eq!(c.status, 200, "{}", c.body);
    let w = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&tok)]);
    assert_eq!((w.status, details(&w).0), (403, "password_changed".to_string()), "{}", w.body);
}

/// The owner's tickets list (notices included).
fn tickets(port: u16) -> String {
    let r = http(port, "GET", &format!("/cli/feedback/list-all?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_sign_in_is_announced_and_web_off_says_where_to_pair() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("nova", PW).expect("add nova");

    // A plain password login files no phone notice; a device login does,
    // naming the phone (filed after the reply, so wait for it briefly).
    let r = login(port, &json!({ "username": "nova", "password": PW }), &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    device_login(port, "nova", "ios-nova", "Nova Pixel");
    let want = "Phone \\\"Nova Pixel\\\" signed in to nova";
    let mut seen = String::new();
    for _ in 0..100 {
        seen = tickets(port);
        if seen.contains(want) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(seen.matches(want).count(), 1, "one notice for the one phone sign-in: {seen}");
    assert!(!seen.contains("paired for nova"), "not a pairing notice: {seen}");

    // Web access off: the wall still refuses a sign-in through the edge,
    // with the same code and hint, plus plain words and where to pair.
    let r = http(
        port,
        "POST",
        &format!("/cli/settings/update?token={OWNER_TOKEN}"),
        Some(r#"{"webClientEnabled":false}"#),
        &[],
    );
    assert_eq!(r.status, 200, "settings update: {}", r.body);
    for body in [
        json!({ "username": "nova", "password": PW, "device": { "id": "ios-off", "name": "Off" } }),
        json!({ "username": "nova", "password": PW }),
    ] {
        let r = login(port, &body, EDGE);
        assert_eq!(r.status, 403, "{}", r.body);
        let e = &r.json()["error"];
        assert_eq!(keys(e), vec!["code", "hint", "message", "pairHint"], "{}", r.body);
        assert_eq!(e["code"], "WEB_CLIENT_DISABLED", "{}", r.body);
        assert!(e["hint"].as_str().is_some_and(|h| h.starts_with("Hosted web access is OFF")), "today's hint: {}", r.body);
        assert_eq!(e["message"], "Web sign-in is off on this server.", "{}", r.body);
        let pair = e["pairHint"].as_str().unwrap_or_else(|| panic!("no pairHint: {}", r.body));
        assert!(pair.contains("Settings → Companion → Pair a phone") && pair.contains("users pair-phone"), "{pair}");
    }
    assert_eq!(connect_users::device_sessions(Some("nova")).expect("list").len(), 1, "the wall minted nothing");
    // Any other walled request keeps today's body exactly.
    let r = http(port, "GET", "/cli/auth/whoami", None, EDGE);
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(keys(&r.json()["error"]), vec!["code", "hint"], "{}", r.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn boot_status_advertises_both_keys() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let r = http(d.port, "GET", &format!("/boot-status?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    let features: Vec<&str> = v["features"].as_array().unwrap_or_else(|| panic!("no features: {}", r.body)).iter().filter_map(Value::as_str).collect();
    assert!(features.contains(&"session-end-reason-v1"), "{features:?}");
    assert!(features.contains(&"login-as-device-v1"), "{features:?}");
}
