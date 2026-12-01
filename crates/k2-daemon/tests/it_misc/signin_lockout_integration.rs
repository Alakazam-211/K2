//! The sign-in lockout over real HTTP (0.46.20, `k2_core::signin_guard`):
//! `POST /cli/auth/login` through the real dispatcher.
//!
//! Five wrong passwords lock that login for that client with a structured
//! `423` and `Retry-After`; a name with no login gets the same answers; a
//! header the visitor writes never moves the count to a fresh client; a
//! browser that signed in to the login keeps signing in through the
//! all-address lock; and the audit rows never hold the password.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::connect_users;
use k2_core::signin_guard::{self as guard, ACCOUNT_LIMIT, LOCK_SECS, PAIR_LIMIT};
use k2_daemon::test_harness;

const OWNER_TOKEN: &str = "owner-token-signin-lockout";
const WRONG: &str = "correct-horse-WRONG-77";

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&TEST_LOCK)
}

struct Resp {
    status: u16,
    head: String,
    body: String,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }

    fn set_cookies(&self) -> Vec<&str> {
        self.head
            .lines()
            .filter_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim().eq_ignore_ascii_case("set-cookie").then(|| v.trim())
            })
            .collect()
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("JSON body ({e}): {}", self.body))
    }
}

fn login(port: u16, username: &str, password: &str, headers: &[&str]) -> Resp {
    let body = serde_json::json!({ "username": username, "password": password }).to_string();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(20))).expect("read timeout");
    let extra: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
    let req = format!(
        "POST /cli/auth/login HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).expect("write request");
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&raw).into_owned();
        if let Some((head, rest)) = text.split_once("\r\n\r\n") {
            let len = head.lines().find_map(|l| {
                l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())
            });
            if len.is_some_and(|n| rest.len() >= n) {
                let status = head
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|s| s.parse().ok())
                    .unwrap_or_else(|| panic!("status line: {head}"));
                return Resp { status, head: head.to_string(), body: rest.to_string() };
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) => panic!("the daemon closed before a full answer: {text:?}"),
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) => panic!("read the answer: {e:?} after {text:?}"),
        }
    }
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

fn with_home<F: FnOnce()>(f: F) {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    f();
}

/// The locked answer: 423, the sentence, the code, and a Retry-After
/// that matches `retryAfterSecs`.
fn assert_locked(r: &Resp, what: &str) -> i64 {
    assert_eq!(r.status, 423, "{what}: {}", r.body);
    let v = r.json();
    assert_eq!(v["code"], "signin_locked", "{what}: {v}");
    let secs = v["retryAfterSecs"].as_i64().unwrap_or_else(|| panic!("{what}: retryAfterSecs in {v}"));
    assert!(secs > 0 && secs <= LOCK_SECS, "{what}: {secs}");
    assert_eq!(v["error"], guard::wait_message(secs), "{what}: {v}");
    assert_eq!(r.header("Retry-After"), Some(secs.to_string().as_str()), "{what}: {}", r.head);
    assert!(!r.body.contains("token"), "{what}: no session on a lock: {}", r.body);
    secs
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fifth_wrong_password_locks_with_a_structured_423_and_an_unknown_name_gets_the_same() {
    let _g = lock();
    with_home(|| {
        connect_users::add_user("realone", "rightpass1").expect("add");
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        for who in ["realone", "nobodyhere"] {
            for i in 1..PAIR_LIMIT {
                let r = login(d.port, who, WRONG, &[]);
                assert_eq!(r.status, 401, "{who}: wrong try {i} is a plain 401: {}", r.body);
                assert_eq!(r.body, r#"{"error":"invalid username or password"}"#, "{who}");
                assert_eq!(r.header("Retry-After"), None, "{who}");
            }
            assert_locked(&login(d.port, who, WRONG, &[]), &format!("{who}: the fifth wrong try"));
            assert_locked(&login(d.port, who, "rightpass1", &[]), &format!("{who}: the right password while locked"));
        }
        assert!(connect_users::is_locked("realone") && connect_users::is_locked("nobodyhere"));
        // The answers for a real and a made-up name are the same bytes but
        // for the seconds.
        let real = login(d.port, "realone", WRONG, &[]).json();
        let ghost = login(d.port, "nobodyhere", WRONG, &[]).json();
        assert_eq!(real.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()), ghost.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()));
        assert_eq!(real["code"], ghost["code"]);
        for v in [&real, &ghost] {
            assert!(v["retryAfterSecs"].as_i64().is_some_and(|s| s > 0 && s <= LOCK_SECS), "{v}");
        }
        // Unlock clears it: the right password signs in.
        connect_users::clear_lockout("realone").expect("unlock");
        assert_eq!(login(d.port, "realone", "rightpass1", &[]).status, 200);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forwarded_header_never_makes_a_fresh_client_on_the_login() {
    let _g = lock();
    with_home(|| {
        connect_users::add_user("hdruser", "rightpass1").expect("add");
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        // Tunnel logins with no edge-signed or relay address: the headers a
        // visitor writes are all it has, and none of them may be the key.
        k2_core::app_settings::update(serde_json::json!({ "connectLoginIngress": "any" })).expect("allow tunnel logins");
        for i in 0..PAIR_LIMIT {
            let xff = format!("X-Forwarded-For: 198.51.100.{i}");
            let cf = format!("CF-Connecting-IP: 203.0.113.{i}");
            let _ = login(d.tunnel_port, "hdruser", WRONG, &[&xff, &cf, "X-Real-IP: 192.0.2.1"]);
        }
        // Another forged address: still the same client, still locked.
        assert_locked(
            &login(d.tunnel_port, "hdruser", "rightpass1", &["X-Forwarded-For: 192.0.2.200", "CF-Connecting-IP: 192.0.2.201"]),
            "a new forged address",
        );
        // The count lives on the no-address key, never on a header's.
        assert!(connect_users::lock_retry_after_secs_from("hdruser", None).is_some());
        assert_eq!(connect_users::lock_retry_after_secs_from("hdruser", Some("198.51.100.0")), None);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_that_signed_in_keeps_signing_in_through_the_all_address_lock() {
    let _g = lock();
    with_home(|| {
        connect_users::add_user("ownerish", "rightpass1").expect("add");
        connect_users::add_user("otherone", "rightpass2").expect("add");
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let first = login(d.port, "ownerish", "rightpass1", &["X-K2-Client: web"]);
        assert_eq!(first.status, 200, "{}", first.body);
        let cookies = first.set_cookies();
        assert!(cookies.iter().any(|c| c.starts_with("k2_session=")), "{cookies:?}");
        let known = cookies
            .iter()
            .find(|c| c.starts_with("k2_known_device="))
            .unwrap_or_else(|| panic!("a known-device cookie: {cookies:?}"));
        assert!(known.contains("HttpOnly") && known.contains("SameSite=Strict"), "{known}");
        let pair = known.split(';').next().expect("name=value").to_string();
        let other = login(d.port, "otherone", "rightpass2", &["X-K2-Client: web"]);
        let other_pair = other
            .set_cookies()
            .into_iter()
            .find(|c| c.starts_with("k2_known_device="))
            .and_then(|c| c.split(';').next())
            .expect("other's cookie")
            .to_string();

        // A stranger spreads 20 wrong passwords over 20 addresses.
        for i in 0..ACCOUNT_LIMIT {
            let ip = format!("192.0.2.{i}");
            assert_eq!(connect_users::check_and_record_from("ownerish", WRONG, Some(&ip)), connect_users::LoginOutcome::BadCreds);
        }
        // Everyone is locked out of it…
        assert_locked(&login(d.port, "ownerish", "rightpass1", &[]), "no cookie");
        assert_locked(&login(d.port, "ownerish", "rightpass1", &[&format!("Cookie: {other_pair}")]), "another login's cookie");
        assert_locked(&login(d.port, "ownerish", "rightpass1", &["Cookie: k2_known_device=v1.1.0.YWRh.AAAA"]), "a forged cookie");
        // …but the browser that signed in to it.
        let r = login(d.port, "ownerish", "rightpass1", &[&format!("Cookie: {pair}")]);
        assert_eq!(r.status, 200, "the known device signs in: {}", r.body);
        // The audit shows the lock, the counter and the address, never the password.
        let audit = std::fs::read_to_string(k2_core::auth_audit::path()).expect("audit log");
        assert!(!audit.contains(WRONG), "no password in the audit");
        let rows: Vec<serde_json::Value> = audit.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let lock = rows.iter().find(|r| r["event"] == "signin-lock" && r["detail"]["counter"] == "account").expect("the account lock row");
        assert_eq!(lock["user"], "ownerish", "{lock}");
        assert_eq!(lock["detail"]["count"], ACCOUNT_LIMIT, "{lock}");
        assert_eq!(lock["detail"]["lockSecs"], LOCK_SECS, "{lock}");
        assert!(rows.iter().any(|r| r["event"] == "signin-refused" && r["detail"]["counter"] == "account"), "refusals are audited");
    });
}
