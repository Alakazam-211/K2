//! PRD `prd-connect-login-edge-only-v1.md` §12 — daemon-side integration
//! tests for the tunnel ingress gate, edge attestation, audit log,
//! `set-password` R1, `users/audit` L3 and the 7-day session TTL (T1).
//!
//! Drives REAL HTTP requests through the REAL dispatcher via
//! `k2_daemon::test_harness::start`, which binds BOTH a main loopback
//! listener (`Ingress::Loopback`) and a per-harness tunnel-ingress
//! listener (`Ingress::Tunnel`, `TestDaemon.tunnel_port`) — exactly what
//! the E2E TLS splice / cleartext frpc feed in production.
//!
//! ISOLATION: same as `auth_routes_integration.rs` — every test serializes
//! on `TEST_LOCK` and points `$HOME` at a fresh tempdir (connect-users
//! store, tunnel.json, edge-keys.json, auth-audit.jsonl all live there).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Mutex as StdMutex;

use k2_core::connect_users::{self, Role};
use k2_core::edge_attest::{random_nonce, EdgeSigner};
use k2_daemon::test_harness;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const OWNER_TOKEN: &str = "owner-token-edge-login-1";
const SUB: &str = "rosson";
const KID: &str = "k2-edge-test";
const LOGIN: &str = "/cli/auth/login";

/// Parsed HTTP response: status, body, raw header block.
struct Resp {
    status: u16,
    body: String,
    headers: String,
}

impl Resp {
    fn header(&self, name: &str) -> Option<String> {
        self.headers.lines().find_map(|l| {
            let (n, v) = l.split_once(':')?;
            if n.trim().eq_ignore_ascii_case(name) {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
    }
}

fn http(port: u16, method: &str, path: &str, body: Option<&str>, extra: &[&str]) -> Resp {
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    http_on(stream, method, path, body, extra)
}

/// A tunnel connection whose hop carries the address the relay saw, as the
/// E2E listener's splice registers it after reading frpc's PROXY v2 header.
/// `visitor`: `None` is a relay that passed no address.
fn http_through_relay(
    port: u16,
    visitor: Option<&str>,
    path: &str,
    body: &str,
    extra: &[&str],
) -> Resp {
    let stream = futures_block(tokio::net::TcpStream::connect(("127.0.0.1", port)))
        .expect("connect to the tunnel-ingress listener");
    let ip: Option<std::net::IpAddr> = visitor.map(|v| v.parse().expect("a visitor address"));
    let _hop = k2_daemon::client_ip::register_hop(&stream, ip);
    let stream = stream.into_std().expect("into a std stream");
    stream.set_nonblocking(false).expect("blocking again");
    http_on(stream, "POST", path, Some(body), extra)
}

/// How long the helper waits for a response before it fails the test: on
/// a loaded compute node a response can take longer than the 10 s this
/// was; one with no answer in 60 s is stuck and fails loudly, named.
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// A response slower than this is logged as `SLOW-RESPONSE` (`--nocapture`).
const SLOW_RESPONSE: std::time::Duration = std::time::Duration::from_secs(5);

fn http_on(
    mut stream: TcpStream,
    method: &str,
    path: &str,
    body: Option<&str>,
    extra: &[&str],
) -> Resp {
    // The request as named in a failure: method and path, never a query.
    let what = format!("{method} {}", path.split('?').next().unwrap_or(path));
    let started = std::time::Instant::now();
    stream
        .set_read_timeout(Some(READ_TIMEOUT))
        .expect("set read timeout");
    let mut extra_lines = String::new();
    for h in extra {
        extra_lines.push_str(h);
        extra_lines.push_str("\r\n");
    }
    let has_host = extra.iter().any(|h| h.to_ascii_lowercase().starts_with("host:"));
    let host_line = if has_host { "" } else { "Host: 127.0.0.1\r\n" };
    let req = match body {
        Some(b) => format!(
            "{method} {path} HTTP/1.1\r\n{host_line}Content-Type: application/json\r\n{extra_lines}Content-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path} HTTP/1.1\r\n{host_line}{extra_lines}\r\n"),
    };
    stream.write_all(req.as_bytes()).expect("write request");
    stream.flush().expect("flush");

    let mut raw: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some((r, complete)) = try_parse(&raw) {
            if complete {
                let took = started.elapsed();
                if took > SLOW_RESPONSE {
                    eprintln!("SLOW-RESPONSE {what} took {took:?}");
                }
                return r;
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof
                ) =>
            {
                break
            }
            Err(e) => panic!(
                "{what}: no complete response after {:?} (read timeout {READ_TIMEOUT:?}, {} bytes read): {e:?}",
                started.elapsed(),
                raw.len()
            ),
        }
    }
    match try_parse(&raw) {
        Some((r, _)) => r,
        None => panic!("no parseable response: {:?}", String::from_utf8_lossy(&raw)),
    }
}

fn try_parse(raw: &[u8]) -> Option<(Resp, bool)> {
    let text = String::from_utf8_lossy(raw);
    let (headers, body) = text.split_once("\r\n\r\n")?;
    let status = headers
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())?;
    let content_len = headers.lines().find_map(|l| {
        let lower = l.to_ascii_lowercase();
        lower
            .strip_prefix("content-length:")
            .and_then(|v| v.trim().parse::<usize>().ok())
    });
    let complete = match content_len {
        Some(clen) => body.len() >= clen,
        None => true,
    };
    Some((
        Resp {
            status,
            body: body.to_string(),
            headers: headers.to_string(),
        },
        complete,
    ))
}

/// Fresh temp `$HOME` (with `.k2/`). `TempHome` also points
/// `K2_RUNTIME_DIR` at `<home>/run`: the tunnel ingress paths resolve the
/// private runtime dir, and a test process must never get the REAL one
/// (`/run/user/<uid>/k2` on Linux; refused by `k2_core::runtime_dir`).
fn with_temp_home<F: FnOnce()>(f: F) {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    // No limiter reset here: every `test_harness::start` daemon owns its
    // own login limiter, so a sibling test's failed-login burst can never
    // 429 this test's logins.
    f();
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

/// Seed: tunnel subdomain `rosson` (A4), an ephemeral trusted edge key
/// (A1 override file), and a Member user. Returns the signer.
fn seed(username: &str, password: &str, role: Role) -> EdgeSigner {
    k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
        token: "tok".to_string(),
        subdomain: SUB.to_string(),
        ..Default::default()
    })
    .expect("seed tunnel config");
    let signer = EdgeSigner::generate(KID).expect("ephemeral edge key");
    signer.install_trust_file().expect("install edge-keys.json");
    connect_users::add_user(username, password).expect("add_user");
    connect_users::set_role(username, role).expect("set_role");
    signer
}

fn now() -> i64 {
    k2_core::edge_attest::now_unix()
}

fn audit_events() -> Vec<serde_json::Value> {
    k2_core::auth_audit::tail(1000).expect("read audit log")
}

fn audit_events_for(event: &str) -> Vec<serde_json::Value> {
    audit_events()
        .into_iter()
        .filter(|e| e["event"] == event)
        .collect()
}

fn set_ingress_mode(mode: &str) {
    k2_core::app_settings::update(serde_json::json!({ "connectLoginIngress": mode }))
        .expect("set connectLoginIngress");
}

fn attested_login(
    d: &test_harness::TestDaemon,
    signer: &EdgeSigner,
    body: &str,
    ts: i64,
    nonce: &str,
    ip: &str,
    sub: &str,
    extra: &[&str],
) -> Resp {
    let header = format!(
        "X-K2-Edge-Sig: {}",
        signer.header("POST", LOGIN, sub, ts, nonce, ip, body.as_bytes())
    );
    let mut headers: Vec<&str> = vec![&header];
    headers.extend_from_slice(extra);
    http(d.tunnel_port, "POST", LOGIN, Some(body), &headers)
}

// ─────────────────────────────────────────────────────────────────────
// G1 — no HTML on the tunnel; loopback unchanged.
// ─────────────────────────────────────────────────────────────────────

fn assert_web_client_redirect(r: &Resp, what: &str) {
    assert_eq!(r.status, 302, "{what} must 302; headers={} body={}", r.headers, r.body);
    assert!(
        r.headers.starts_with("HTTP/1.1 302 Found"),
        "{what} status line: {}",
        r.headers
    );
    assert_eq!(
        r.header("Location").as_deref(),
        Some(format!("https://{}/", k2_core::hosts::app_host("rosson")).as_str()),
        "{what} Location comes from the configured tunnel subdomain"
    );
    assert_eq!(r.header("Content-Length").as_deref(), Some("0"), "{what}");
    assert_eq!(r.header("Cache-Control").as_deref(), Some("no-store"), "{what}");
    assert_eq!(r.header("Connection").as_deref(), Some("close"), "{what}");
    assert_eq!(r.body, "", "{what} has no body");
}

fn assert_plain_404(r: &Resp, what: &str) {
    assert_eq!(r.status, 404, "{what} must 404; headers={} body={}", r.headers, r.body);
    assert_eq!(r.body, "Not Found", "{what}");
    assert_eq!(r.header("Content-Type").as_deref(), Some("text/plain"), "{what}");
    assert_eq!(r.header("Connection").as_deref(), Some("close"), "{what}");
    assert!(r.header("Location").is_none(), "{what} must not redirect");
}

fn assert_account_html(r: &Resp, what: &str) {
    assert_eq!(r.status, 200, "{what} must serve the page; body={}", r.body);
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("text/html; charset=utf-8"),
        "{what}"
    );
    assert!(
        r.body.contains("<html") || r.body.contains("<!DOCTYPE"),
        "{what} is HTML"
    );
}

/// Seed the tunnel label directly (for the empty / invalid label cases).
fn set_tunnel_subdomain(sub: &str) {
    k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
        token: "tok".to_string(),
        subdomain: sub.to_string(),
        ..Default::default()
    })
    .expect("save tunnel config");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_root_and_account_redirect_to_web_client_while_loopback_serves_html() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("g1user", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        for path in ["/", "/account"] {
            let r = http(d.tunnel_port, "GET", path, None, &[]);
            assert_web_client_redirect(&r, &format!("tunnel GET {path}"));
            let r = http(d.tunnel_port, "HEAD", path, None, &[]);
            assert_web_client_redirect(&r, &format!("tunnel HEAD {path}"));

            // No open redirect: a spoofed Host never shapes Location.
            let r = http(d.tunnel_port, "GET", path, None, &["Host: evil.example"]);
            assert_web_client_redirect(&r, &format!("tunnel GET {path} Host: evil.example"));
            let r = http(d.tunnel_port, "HEAD", path, None, &["Host: evil.app.k2.dev"]);
            assert_web_client_redirect(&r, &format!("tunnel HEAD {path} Host: evil.app.k2.dev"));
            let r = http(
                d.tunnel_port,
                "GET",
                &format!("{path}?next=https://evil.example/"),
                None,
                &["X-Forwarded-Host: evil.example"],
            );
            assert_web_client_redirect(&r, &format!("tunnel GET {path}?next=… X-Forwarded-Host"));

            // G5: loopback unchanged.
            let r = http(d.port, "GET", path, None, &[]);
            assert_account_html(&r, &format!("loopback GET {path}"));
        }

        // Other paths on the tunnel are untouched: byte-identical to loopback.
        let t = http(d.tunnel_port, "GET", "/some/other/path", None, &[]);
        let l = http(d.port, "GET", "/some/other/path", None, &[]);
        assert_ne!(t.status, 302, "other paths never redirect");
        assert!(t.header("Location").is_none(), "other paths carry no Location");
        assert_eq!((t.status, &t.body), (l.status, &l.body), "tunnel /some/other/path == loopback");

        // Methods other than GET/HEAD on those paths: same as before the
        // redirect (and as loopback) — POST / is 405, OPTIONS / is 204.
        for path in ["/", "/account"] {
            let t = http(d.tunnel_port, "POST", path, Some("{}"), &[]);
            let l = http(d.port, "POST", path, Some("{}"), &[]);
            assert_eq!(t.status, 405, "tunnel POST {path}; body={}", t.body);
            assert_eq!((t.status, &t.body), (l.status, &l.body), "tunnel POST {path} == loopback");
            let t = http(d.tunnel_port, "OPTIONS", path, None, &[]);
            let l = http(d.port, "OPTIONS", path, None, &[]);
            assert_eq!(t.status, 204, "tunnel OPTIONS {path}");
            assert_eq!((t.status, &t.body), (l.status, &l.body), "tunnel OPTIONS {path} == loopback");
            assert!(t.header("Location").is_none());
        }

        // Login gate unchanged: unattested tunnel login is still a bare 404.
        let r = http(
            d.tunnel_port,
            "POST",
            LOGIN,
            Some(r#"{"username":"g1user","password":"password123"}"#),
            &[],
        );
        assert_eq!(r.status, 404, "unattested tunnel login; body={}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("login 404 is JSON");
        assert_eq!(v["error"], "not_found");
        assert!(r.header("Location").is_none(), "login is never redirected");

        // Page hits are not audit events (the login above is).
        assert!(
            audit_events().iter().all(|e| e["event"] == "login"),
            "page hits are not audit events: {:?}",
            audit_events()
        );
    });
}

/// 0.46.20: a private site's sign-in button links to `/?open=<site>`. The
/// redirect to the web client carries one label-shaped value and nothing
/// else; junk is dropped, never a URL; `/account` carries nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_root_carries_only_a_site_label_to_the_web_client() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("g1open", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let base = format!("https://{}/", k2_core::hosts::app_host("rosson"));
        let want = |q: &str, loc: &str| {
            for method in ["GET", "HEAD"] {
                let r = http(d.tunnel_port, method, &format!("/?{q}"), None, &[]);
                assert_eq!(r.status, 302, "{method} /?{q}: {}", r.headers);
                assert_eq!(r.header("Location").as_deref(), Some(loc), "{method} /?{q}");
            }
        };
        want("open=docs", &format!("{base}?open=docs"));
        want("open=my-site-2&x=1", &format!("{base}?open=my-site-2"));
        want("open=docs&open=evil", &format!("{base}?open=docs"));
        let long = "a".repeat(4000);
        for junk in [
            "open=//evil.example",
            "open=%2F%2Fevil.example",
            "open=%2F",
            "open=https://evil.example/",
            "open=Docs",
            "open=a.b",
            "open=",
            "open=%2F%2Fevil&open=docs",
            "next=https://evil.example/",
            &format!("open={long}"),
        ] {
            want(junk, &base);
        }
        // /account never carries it.
        let r = http(d.tunnel_port, "GET", "/account?open=docs", None, &[]);
        assert_web_client_redirect(&r, "tunnel GET /account?open=docs");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_root_without_usable_subdomain_stays_plain_404() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("g1bad", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        for sub in ["", "   ", "app", "www", "evil.example", "bad_label"] {
            set_tunnel_subdomain(sub);
            for path in ["/", "/account"] {
                let r = http(d.tunnel_port, "GET", path, None, &["Host: evil.example"]);
                assert_plain_404(&r, &format!("tunnel GET {path} with subdomain {sub:?}"));
                // HEAD keeps its pre-redirect answer (the 405 allowlist).
                let r = http(d.tunnel_port, "HEAD", path, None, &[]);
                assert_eq!(r.status, 405, "tunnel HEAD {path} with subdomain {sub:?}");
                assert!(r.header("Location").is_none());
            }
        }

        // Config missing (empty default label) or malformed (load error) → 404.
        let home = std::env::var("HOME").expect("HOME");
        let cfg = k2_core::tunnel::config::config_path();
        assert!(cfg.starts_with(&home), "tunnel config must live under the temp HOME: {cfg:?}");
        std::fs::remove_file(&cfg).expect("remove tunnel config");
        let r = http(d.tunnel_port, "GET", "/", None, &[]);
        assert_plain_404(&r, "tunnel GET / with no tunnel config");
        std::fs::write(&cfg, "{ not json").expect("write malformed tunnel config");
        assert!(k2_core::tunnel::config::load().is_err(), "malformed config must fail to load");
        let r = http(d.tunnel_port, "GET", "/account", None, &[]);
        assert_plain_404(&r, "tunnel GET /account with malformed tunnel config");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_root_mode_any_serves_page_and_off_is_plain_404() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("g1mode", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        set_ingress_mode("any");
        for path in ["/", "/account"] {
            let r = http(d.tunnel_port, "GET", path, None, &[]);
            assert_account_html(&r, &format!("mode=any tunnel GET {path}"));
            assert!(r.header("Location").is_none());
            let t = http(d.tunnel_port, "HEAD", path, None, &[]);
            let l = http(d.port, "HEAD", path, None, &[]);
            assert_eq!(t.status, 405, "mode=any tunnel HEAD {path} behaves like loopback");
            assert_eq!((t.status, &t.body), (l.status, &l.body));
        }

        set_ingress_mode("off");
        for path in ["/", "/account"] {
            let r = http(d.tunnel_port, "GET", path, None, &[]);
            assert_plain_404(&r, &format!("mode=off tunnel GET {path}"));
            let r = http(d.tunnel_port, "HEAD", path, None, &[]);
            assert_eq!(r.status, 405, "mode=off tunnel HEAD {path} unchanged");
            assert!(r.header("Location").is_none());
            // Loopback still serves the page regardless of the tunnel mode.
            let r = http(d.port, "GET", path, None, &[]);
            assert_account_html(&r, &format!("mode=off loopback GET {path}"));
        }
    });
}

// ─────────────────────────────────────────────────────────────────────
// G2 (edge, default) — unattested tunnel login is a dead end.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_login_without_header_404_no_lockout_no_bad_creds_audit() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("scanned", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        assert_eq!(
            k2_core::app_settings::load().connect_login_ingress(),
            k2_core::app_settings::ConnectLoginIngress::Edge,
            "default mode is edge"
        );

        // Wrong password, five times — would lock the account on loopback.
        for _ in 0..5 {
            let r = http(
                d.tunnel_port,
                "POST",
                LOGIN,
                Some(r#"{"username":"scanned","password":"WRONG"}"#),
                &[],
            );
            assert_eq!(r.status, 404, "unattested tunnel login must 404; body={}", r.body);
            assert_eq!(r.body, r#"{"error":"not_found"}"#);
        }
        // Correct password, still 404 — no attestation, no oracle.
        let r = http(
            d.tunnel_port,
            "POST",
            LOGIN,
            Some(r#"{"username":"scanned","password":"password123"}"#),
            &[],
        );
        assert_eq!(r.status, 404);

        assert_eq!(connect_users::lockout_failed_count("scanned"), 0, "lockout counter untouched");
        assert!(!connect_users::is_locked("scanned"));

        let logins = audit_events_for("login");
        assert_eq!(logins.len(), 6, "every blocked attempt is audited; got {logins:?}");
        for e in &logins {
            assert_eq!(e["outcome"], "blocked_ingress", "{e}");
            assert_eq!(e["ingress"], "tunnel", "{e}");
            assert_eq!(e["user"], "scanned", "{e}");
            assert_eq!(e["ip"], "-", "{e}");
            assert_eq!(e["client"], "api", "{e}");
        }
        assert!(
            !logins.iter().any(|e| e["outcome"] == "bad_creds"),
            "no bad_creds record: argon2 never ran"
        );

        // A local login still works afterwards (no lockout was tripped).
        let r = http(
            d.port,
            "POST",
            LOGIN,
            Some(r#"{"username":"scanned","password":"password123"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "loopback login unchanged; body={}", r.body);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_login_attested_bad_creds_401_good_creds_200_with_edge_audit() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("edgeuser", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        // Valid signature, wrong password → the ordinary generic 401.
        let body = r#"{"username":"edgeuser","password":"WRONG"}"#;
        let r = attested_login(&d, &signer, body, now(), &random_nonce(), "203.0.113.9", SUB, &[]);
        assert_eq!(r.status, 401, "attested bad creds → 401; body={}", r.body);
        assert!(r.body.contains("invalid username or password"));
        assert_eq!(connect_users::lockout_failed_count("edgeuser"), 1, "lockout counts attested fails");

        // Valid signature, good password (+ web mode) → 200 + cookie.
        let body = r#"{"username":"edgeuser","password":"password123"}"#;
        let r = attested_login(
            &d,
            &signer,
            body,
            now(),
            &random_nonce(),
            "203.0.113.9",
            SUB,
            &["X-K2-Client: web", "X-Forwarded-Proto: https"],
        );
        assert_eq!(r.status, 200, "attested good creds → 200; body={}", r.body);
        let json: serde_json::Value = serde_json::from_str(&r.body).expect("login JSON");
        assert!(json["token"].as_str().is_some_and(|t| !t.is_empty()));
        assert_eq!(json["mustChangePassword"], false);
        let cookie = r.header("Set-Cookie").expect("web login sets the session cookie");
        assert!(cookie.starts_with("__Host-k2_session="), "https via edge → the host-only name; {cookie}");
        assert!(cookie.contains("Secure"), "https via edge → Secure; {cookie}");
        assert!(cookie.contains("Path=/") && !cookie.to_ascii_lowercase().contains("domain="), "{cookie}");
        assert_eq!(connect_users::lockout_failed_count("edgeuser"), 0, "success clears the counter");

        let logins = audit_events_for("login");
        assert_eq!(logins.len(), 2, "{logins:?}");
        assert_eq!(logins[0]["outcome"], "bad_creds");
        assert_eq!(logins[0]["ingress"], format!("edge:{KID}"));
        assert_eq!(logins[0]["ip"], "203.0.113.9");
        assert_eq!(logins[0]["client"], "api");
        assert_eq!(logins[1]["outcome"], "ok");
        assert_eq!(logins[1]["ingress"], format!("edge:{KID}"));
        assert_eq!(logins[1]["ip"], "203.0.113.9");
        assert_eq!(logins[1]["client"], "web");
        assert_eq!(logins[1]["user"], "edgeuser");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_login_attestation_failures_404_and_audit_reason() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("attuser", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = r#"{"username":"attuser","password":"password123"}"#;

        // Stale ts.
        let r = attested_login(&d, &signer, body, now() - 121, &random_nonce(), "-", SUB, &[]);
        assert_eq!(r.status, 404, "stale ts → 404; body={}", r.body);
        assert_eq!(r.body, r#"{"error":"not_found"}"#);

        // Reused nonce: first attempt succeeds, the replay is refused.
        let nonce = random_nonce();
        let r = attested_login(&d, &signer, body, now(), &nonce, "-", SUB, &[]);
        assert_eq!(r.status, 200, "first use of the nonce → 200; body={}", r.body);
        let r = attested_login(&d, &signer, body, now(), &nonce, "-", SUB, &[]);
        assert_eq!(r.status, 404, "replayed nonce → 404; body={}", r.body);

        // Wrong sub: signed for another customer's host (Host hint names it).
        let r = attested_login(
            &d,
            &signer,
            body,
            now(),
            &random_nonce(),
            "-",
            "julie",
            &["Host: julie.k2.dev"],
        );
        assert_eq!(r.status, 404, "wrong sub → 404; body={}", r.body);

        // Unknown kid.
        let stranger = EdgeSigner::generate("k2-edge-stranger").expect("key");
        let r = attested_login(&d, &stranger, body, now(), &random_nonce(), "-", SUB, &[]);
        assert_eq!(r.status, 404, "unknown kid → 404; body={}", r.body);

        // Garbage header.
        let r = http(
            d.tunnel_port,
            "POST",
            LOGIN,
            Some(body),
            &["X-K2-Edge-Sig: v1;kid=k2-edge-test;ts=abc"],
        );
        assert_eq!(r.status, 404, "malformed header → 404; body={}", r.body);

        // Tampered body: sign one body, send another.
        let header = format!(
            "X-K2-Edge-Sig: {}",
            signer.header("POST", LOGIN, SUB, now(), &random_nonce(), "-", br#"{"username":"attuser","password":"x"}"#)
        );
        let r = http(d.tunnel_port, "POST", LOGIN, Some(body), &[&header]);
        assert_eq!(r.status, 404, "body hash mismatch → 404; body={}", r.body);

        assert_eq!(connect_users::lockout_failed_count("attuser"), 0, "no failure touched the counter");

        let outcomes: Vec<String> = audit_events_for("login")
            .iter()
            .map(|e| e["outcome"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            outcomes,
            vec![
                "bad_attest:stale",
                "ok",
                "bad_attest:replay",
                "bad_attest:wrong_sub",
                "bad_attest:unknown_kid",
                "bad_attest:malformed",
                "bad_attest:bad_sig",
            ],
            "audit reasons in order"
        );
        for e in audit_events_for("login") {
            if e["outcome"] != "ok" {
                assert_eq!(e["ingress"], "tunnel", "failed attestations are tagged by listener: {e}");
                assert_eq!(e["user"], "attuser", "{e}");
            }
        }
    });
}

// ─────────────────────────────────────────────────────────────────────
// A7 — the header is inert off the tunnel; G3/G4 — other routes unchanged.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loopback_login_ignores_garbage_and_valid_edge_headers() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("localuser", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = r#"{"username":"localuser","password":"password123"}"#;

        let r = http(d.port, "POST", LOGIN, Some(body), &["X-K2-Edge-Sig: total garbage"]);
        assert_eq!(r.status, 200, "garbage header on loopback is ignored; body={}", r.body);

        let bad = r#"{"username":"localuser","password":"WRONG"}"#;
        let r = http(d.port, "POST", LOGIN, Some(bad), &["X-K2-Edge-Sig: total garbage"]);
        assert_eq!(r.status, 401, "401 as before; body={}", r.body);

        // A VALID edge header on loopback grants nothing extra and is not
        // recorded as an edge login.
        let header = format!(
            "X-K2-Edge-Sig: {}",
            signer.header("POST", LOGIN, SUB, now(), &random_nonce(), "203.0.113.9", body.as_bytes())
        );
        let r = http(d.port, "POST", LOGIN, Some(body), &[&header]);
        assert_eq!(r.status, 200);
        let logins = audit_events_for("login");
        assert_eq!(logins.len(), 3);
        for e in &logins {
            assert_eq!(e["ingress"], "loopback", "{e}");
            assert_eq!(e["ip"], "-", "{e}");
        }
        assert_eq!(logins[1]["outcome"], "bad_creds");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_token_bearing_and_session_routes_are_unchanged() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("tunneluser", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        // G4: owner token over the tunnel reaches the data plane.
        let r = http(d.tunnel_port, "GET", &format!("/cli/projects/list?token={OWNER_TOKEN}"), None, &[]);
        assert_eq!(r.status, 200, "token traffic unaffected on tunnel; body={}", r.body);

        // G3: a session (minted locally) may whoami / change-password /
        // logout over the tunnel.
        let session = connect_users::create_session("tunneluser");
        let r = http(d.tunnel_port, "GET", &format!("/cli/auth/whoami?token={session}"), None, &[]);
        assert_eq!(r.status, 200, "whoami over tunnel; body={}", r.body);

        let r = http(
            d.tunnel_port,
            "POST",
            &format!("/cli/auth/change-password?token={session}"),
            Some(r#"{"currentPassword":"password123","newPassword":"password456"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "change-password over tunnel; body={}", r.body);
        let cp = audit_events_for("change-password");
        assert_eq!(cp.len(), 1, "{cp:?}");
        assert_eq!(cp[0]["user"], "tunneluser");
        assert_eq!(cp[0]["outcome"], "ok");
        assert_eq!(cp[0]["ingress"], "tunnel");

        // change-password revoked the session; a fresh one logs out.
        let session2 = connect_users::create_session("tunneluser");
        let r = http(d.tunnel_port, "POST", &format!("/cli/auth/logout?token={session2}"), Some("{}"), &[]);
        assert_eq!(r.status, 200, "logout over tunnel; body={}", r.body);
        let lo = audit_events_for("logout");
        assert_eq!(lo.len(), 1, "{lo:?}");
        assert_eq!(lo[0]["user"], "tunneluser");
        assert_eq!(lo[0]["ingress"], "tunnel");

        // An unknown-token logout is not attributed (no record).
        let r = http(d.tunnel_port, "POST", "/cli/auth/logout?token=nope", Some("{}"), &[]);
        assert_eq!(r.status, 200);
        assert_eq!(audit_events_for("logout").len(), 1);

        // /ping, /health, /boot-status keep answering on the tunnel.
        for p in ["/ping", "/health", "/boot-status"] {
            let r = http(d.tunnel_port, "GET", p, None, &[]);
            assert_eq!(r.status, 200, "{p} on tunnel");
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_options_preflight_on_login_matches_loopback_and_is_not_audited() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("optuser", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        let preflight_headers = [
            "Origin: https://rosson.app.k2.dev",
            "Access-Control-Request-Method: POST",
            "Access-Control-Request-Headers: content-type,x-k2-client",
        ];
        let via_tunnel = http(d.tunnel_port, "OPTIONS", LOGIN, None, &preflight_headers);
        let via_loopback = http(d.port, "OPTIONS", LOGIN, None, &preflight_headers);
        assert_eq!(via_tunnel.status, via_loopback.status, "same preflight status");
        assert_eq!(via_tunnel.status, 204);
        let norm = |h: &str| -> Vec<String> {
            let mut v: Vec<String> = h
                .lines()
                .skip(1)
                .map(|l| l.trim().to_ascii_lowercase())
                .collect();
            v.sort();
            v
        };
        assert_eq!(norm(&via_tunnel.headers), norm(&via_loopback.headers), "same preflight headers");
        assert!(
            via_tunnel.header("Access-Control-Allow-Origin").is_some(),
            "CORS headers present on the tunnel preflight: {}",
            via_tunnel.headers
        );
        // OPTIONS / is answered as before (not the G1 redirect). HEAD / on
        // the tunnel follows GET in edge mode (G1 302); loopback stays 405.
        let o = http(d.tunnel_port, "OPTIONS", "/", None, &[]);
        assert_eq!(o.status, 204);
        let h_t = http(d.tunnel_port, "HEAD", "/", None, &[]);
        let h_l = http(d.port, "HEAD", "/", None, &[]);
        assert_web_client_redirect(&h_t, "tunnel HEAD / (edge)");
        assert_eq!(h_l.status, 405, "loopback HEAD / unchanged");
        assert!(audit_events().is_empty(), "preflight / HEAD are not audit events");
    });
}

// ─────────────────────────────────────────────────────────────────────
// S1 — the setting: any / off; I6 — boot-status advertises it.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ingress_mode_any_allows_tunnel_login_and_off_refuses_everything() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("modeuser", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = r#"{"username":"modeuser","password":"password123"}"#;

        // Default (edge) advertised on /boot-status — to an authed caller.
        // PRD boot-status-ghost (B11): a stranger on the tunnel gets the
        // compat view, which never carries `connectLogin`.
        let owner_bearer = format!("Authorization: Bearer {OWNER_TOKEN}");
        let r = http(d.tunnel_port, "GET", "/boot-status", None, &[]);
        let bs: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(bs["view"], "compat", "{}", r.body);
        assert!(bs.get("connectLogin").is_none(), "compat hides the login mode: {}", r.body);
        let r = http(d.tunnel_port, "GET", "/boot-status", None, &[&owner_bearer]);
        let bs: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(bs["view"], "full", "{}", r.body);
        assert_eq!(bs["connectLogin"]["ingress"], "edge");

        // any → unattested tunnel login works (old behaviour), audited as tunnel.
        set_ingress_mode("any");
        let r = http(d.tunnel_port, "GET", "/boot-status", None, &[&owner_bearer]);
        let bs: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(bs["connectLogin"]["ingress"], "any");
        let r = http(d.tunnel_port, "POST", LOGIN, Some(body), &[]);
        assert_eq!(r.status, 200, "mode=any → tunnel login allowed; body={}", r.body);
        let last = audit_events_for("login").pop().unwrap();
        assert_eq!(last["outcome"], "ok");
        assert_eq!(last["ingress"], "tunnel");
        let bad = r#"{"username":"modeuser","password":"WRONG"}"#;
        let r = http(d.tunnel_port, "POST", LOGIN, Some(bad), &[]);
        assert_eq!(r.status, 401, "mode=any → real 401; body={}", r.body);
        assert_eq!(connect_users::lockout_failed_count("modeuser"), 1);

        // off → even an attested login is 404; loopback still logs in.
        set_ingress_mode("off");
        let r = attested_login(&d, &signer, body, now(), &random_nonce(), "203.0.113.9", SUB, &[]);
        assert_eq!(r.status, 404, "mode=off → 404 even attested; body={}", r.body);
        let last = audit_events_for("login").pop().unwrap();
        assert_eq!(last["outcome"], "blocked_ingress");
        assert_eq!(last["ingress"], "tunnel");
        let r = http(d.port, "POST", LOGIN, Some(body), &[]);
        assert_eq!(r.status, 200, "mode=off → loopback login still works; body={}", r.body);
        let r = http(d.tunnel_port, "GET", &format!("/cli/projects/list?token={OWNER_TOKEN}"), None, &[]);
        assert_eq!(r.status, 200, "mode=off → tokens still work on the tunnel");

        // `k2 tunnel status` surface (S2).
        let r = http(d.port, "GET", &format!("/cli/tunnel/status?token={OWNER_TOKEN}"), None, &[]);
        assert_eq!(r.status, 200, "{}", r.body);
        let st: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(st["loginIngress"], "off");

        // The setting is owner-tier: a Member session may not flip it.
        let member = connect_users::create_session("modeuser");
        let r = http(
            d.port,
            "POST",
            &format!("/cli/settings/update?token={member}"),
            Some(r#"{"connectLoginIngress":"any"}"#),
            &[],
        );
        assert_eq!(r.status, 403, "Member cannot change connectLoginIngress; body={}", r.body);
        assert_eq!(
            k2_core::app_settings::load().connect_login_ingress(),
            k2_core::app_settings::ConnectLoginIngress::Off
        );
    });
}

// ─────────────────────────────────────────────────────────────────────
// R1 — set-password matrix.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_password_matrix_owner_token_owner_session_admin_member_self() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("target", "password123", Role::Member);
        connect_users::add_user("boss", "password123").unwrap();
        connect_users::set_role("boss", Role::Owner).unwrap();
        connect_users::add_user("deputy", "password123").unwrap();
        connect_users::set_role("deputy", Role::Admin).unwrap();
        connect_users::add_user("peer", "password123").unwrap();
        connect_users::set_role("peer", Role::Member).unwrap();
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let path = "/cli/users/set-password";

        // Owner token on someone else's login: ok, and the password is
        // temporary by default (0.46.8; was false before).
        let target_sess = connect_users::create_session("target");
        let r = http(
            d.port,
            "POST",
            &format!("{path}?token={OWNER_TOKEN}"),
            Some(r#"{"username":"target","password":"newpass123"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "owner token ok; body={}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["success"], true);
        assert_eq!(j["mustChangePassword"], true);
        assert!(connect_users::must_change_password("target"));
        assert!(
            connect_users::validate_session(&target_sess).is_none(),
            "password reset revokes the target's sessions"
        );

        // Owner-ROLE session on a Member: ok, default mustChangePassword=true,
        // sessions revoked.
        let boss = connect_users::create_session("boss");
        let target_sess = connect_users::create_session("target");
        let r = http(
            d.port,
            "POST",
            &format!("{path}?token={boss}"),
            Some(r#"{"username":"target","password":"temppass123"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "Owner session ok on Member; body={}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["mustChangePassword"], true);
        assert!(connect_users::must_change_password("target"), "flag set");
        assert!(connect_users::validate_session(&target_sess).is_none(), "sessions revoked");
        // The temp password logs in but the session is restricted.
        let r = http(
            d.port,
            "POST",
            LOGIN,
            Some(r#"{"username":"target","password":"temppass123"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["mustChangePassword"], true);
        let restricted = j["token"].as_str().unwrap().to_string();
        let r = http(d.port, "GET", &format!("/cli/projects/list?token={restricted}"), None, &[]);
        assert_eq!(r.status, 403, "restricted until rotation; body={}", r.body);
        assert!(r.body.contains("password_change_required"));

        // Explicit mustChangePassword:false from a session actor is honoured.
        let r = http(
            d.port,
            "POST",
            &format!("{path}?token={boss}"),
            Some(r#"{"username":"target","password":"plainpass123","mustChangePassword":false}"#),
            &[],
        );
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(!connect_users::must_change_password("target"), "explicit false clears the flag");

        // Admin session: 403 (password reset stays Owner-level).
        let deputy = connect_users::create_session("deputy");
        let r = http(
            d.port,
            "POST",
            &format!("{path}?token={deputy}"),
            Some(r#"{"username":"target","password":"adminpass123"}"#),
            &[],
        );
        assert_eq!(r.status, 403, "Admin session 403; body={}", r.body);

        // Member session: 403.
        let peer = connect_users::create_session("peer");
        let r = http(
            d.port,
            "POST",
            &format!("{path}?token={peer}"),
            Some(r#"{"username":"target","password":"peerpass123"}"#),
            &[],
        );
        assert_eq!(r.status, 403, "Member session 403; body={}", r.body);

        // 0.46.18: a session resetting its OWN login keeps the password
        // (never temporary, even when the body asks), and that login's
        // sessions end, the caller's included.
        let boss = connect_users::create_session("boss");
        let r = http(
            d.port,
            "POST",
            &format!("{path}?token={boss}"),
            Some(r#"{"username":"boss","password":"selfpass123","mustChangePassword":true}"#),
            &[],
        );
        assert_eq!(r.status, 200, "own reset from a session; body={}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!((j["mustChangePassword"].clone(), j["ownLogin"].clone()), (serde_json::json!(false), serde_json::json!(true)), "{j}");
        assert!(!connect_users::must_change_password("boss"), "your own password is never temporary");
        assert!(connect_users::validate_session(&boss).is_none(), "the login's sessions end");
        let r = http(d.port, "POST", LOGIN, Some(r#"{"username":"boss","password":"selfpass123"}"#), &[]);
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["mustChangePassword"], false, "a full session, not a restricted one: {j}");
        assert_eq!(j.get("hint"), None, "{j}");
        let boss = connect_users::create_session("boss");

        // Unknown target: 400.
        let r = http(
            d.port,
            "POST",
            &format!("{path}?token={boss}"),
            Some(r#"{"username":"ghost","password":"ghostpass123"}"#),
            &[],
        );
        assert_eq!(r.status, 400, "{}", r.body);

        // No token: 403. GET: 405.
        let r = http(d.port, "POST", path, Some(r#"{"username":"target","password":"x"}"#), &[]);
        assert_eq!(r.status, 403);
        let r = http(d.port, "GET", &format!("{path}?token={OWNER_TOKEN}"), None, &[]);
        assert_eq!(r.status, 405);

        // Every attempt that passed the credential gate is audited as a
        // set-password event on the target (gate-level 403s — Admin /
        // Member / no token — never reach the handler and are not
        // attributable, so they are not recorded): 3 ok + the own reset
        // + unknown-target 400.
        let sp = audit_events_for("set-password");
        let outcomes: Vec<(String, String)> = sp
            .iter()
            .map(|e| (e["user"].as_str().unwrap().to_string(), e["outcome"].as_str().unwrap().to_string()))
            .collect();
        assert_eq!(
            outcomes,
            vec![
                ("target".to_string(), "ok".to_string()),
                ("target".to_string(), "ok".to_string()),
                ("target".to_string(), "ok".to_string()),
                ("boss".to_string(), "ok".to_string()),
                ("ghost".to_string(), "rejected:400".to_string()),
            ],
            "{sp:?}"
        );
        // 0.46.18: a reset that landed says whether it is temporary and
        // whether it was the caller's own login; a refused one has neither.
        let details: Vec<serde_json::Value> = sp.iter().map(|e| e["detail"].clone()).collect();
        let want = |must: bool, own: bool| serde_json::json!({ "mustChangePassword": must, "ownLogin": own });
        assert_eq!(
            details,
            vec![want(true, false), want(true, false), want(false, false), want(false, true), serde_json::Value::Null],
            "{sp:?}"
        );
        for e in &sp {
            assert_eq!(e["ingress"], "loopback", "{e}");
        }
        // 0.46.8: each line names who reset it.
        let actors: Vec<&str> = sp.iter().map(|e| e["actor"].as_str().expect("actor")).collect();
        assert_eq!(
            actors,
            vec!["owner-token", "user:boss", "user:boss", "user:boss", "user:boss"],
            "{sp:?}"
        );
    });
}

// ─────────────────────────────────────────────────────────────────────
// 0.46.18 — an Owner login with a temporary password chooses its own.
// ─────────────────────────────────────────────────────────────────────

const TEMPORARY_HINT: &str = "This password is temporary. Sign in on the desktop and choose a new one, then pair from Settings → Network → Companion with a QR code.";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_with_a_temporary_password_changes_it_from_its_restricted_session() {
    let _g = lock();
    with_temp_home(|| {
        connect_users::add_user("boss", "password123").unwrap();
        connect_users::set_role("boss", Role::Owner).unwrap();
        connect_users::add_user("chief", "password123").unwrap();
        connect_users::set_role("chief", Role::Owner).unwrap();
        // Another Owner resets boss's password: someone else's, so it is
        // temporary by default.
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let chief = connect_users::create_session("chief");
        let r = http(
            d.port,
            "POST",
            &format!("/cli/users/set-password?token={chief}"),
            Some(r#"{"username":"boss","password":"temporary-123"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!((j["mustChangePassword"].clone(), j["ownLogin"].clone()), (serde_json::json!(true), serde_json::json!(false)), "{j}");
        assert!(connect_users::must_change_password("boss"));

        // Sign-in: a restricted session that says what to do.
        let r = http(d.port, "POST", LOGIN, Some(r#"{"username":"boss","password":"temporary-123"}"#), &[]);
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["mustChangePassword"], true, "{j}");
        assert_eq!(j["hint"], TEMPORARY_HINT, "{j}");
        let restricted = j["token"].as_str().expect("token").to_string();

        // Everything else is closed, a pairing code included.
        let r = http(
            d.port,
            "POST",
            &format!("/cli/auth/device/pair-code?token={restricted}"),
            Some(r#"{"password":"temporary-123"}"#),
            &[],
        );
        assert_eq!(r.status, 403, "{}", r.body);
        assert!(r.body.contains("password_change_required"), "{}", r.body);

        // The way out: change-password with the temporary one. No owner
        // check stands in the way of an Owner's own change.
        let r = http(
            d.port,
            "POST",
            &format!("/cli/auth/change-password?token={restricted}"),
            Some(r#"{"currentPassword":"temporary-123","newPassword":"chosen-pass-456"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "an Owner's own change from its restricted session: {}", r.body);
        assert!(!connect_users::must_change_password("boss"));
        assert!(connect_users::validate_session(&restricted).is_none(), "the restricted session ends");
        let r = http(d.port, "POST", LOGIN, Some(r#"{"username":"boss","password":"chosen-pass-456"}"#), &[]);
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["mustChangePassword"], false, "{j}");
        let full = j["token"].as_str().expect("token").to_string();

        // And now a phone can be paired to it.
        let r = http(
            d.port,
            "POST",
            &format!("/cli/auth/device/pair-code?token={full}"),
            Some(r#"{"password":"chosen-pass-456"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "pair-code after the change: {}", r.body);
    });
}

/// Steward (0.46.18): the temporary-password step is limited like sign-in,
/// by client address (the login limiter's own bucket, shared with
/// `/cli/auth/login`) AND by username (the login's own lockout, shared
/// with sign-in): one address can't spray names, and many addresses can't
/// hammer one name past the lockout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_temporary_password_step_is_limited_per_address_and_locked_per_name() {
    use k2_daemon::login_throttle::LIMIT;
    const STEP: &str = "/cli/auth/device/password-ticket";
    let _g = lock();
    with_temp_home(|| {
        connect_users::add_user("tkt_rate", "temporary-123").unwrap();
        connect_users::set_must_change_password("tkt_rate", true).unwrap();
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        set_ingress_mode("any");
        let port = d.tunnel_port;
        let right = r#"{"username":"tkt_rate","password":"temporary-123"}"#;
        let wrong = r#"{"username":"tkt_rate","password":"WRONG"}"#;

        // One address, many names: LIMIT tries, then 429 for the right
        // password too, and the same bucket closes that address's sign-in.
        for i in 1..=LIMIT {
            let body = format!(r#"{{"username":"tkt_spray{i}","password":"WRONG"}}"#);
            let r = http_through_relay(port, Some("203.0.113.60"), STEP, &body, &[]);
            assert_eq!(r.status, 401, "spray {i}: {}", r.body);
        }
        let r = http_through_relay(port, Some("203.0.113.60"), STEP, right, &[]);
        assert_eq!(r.status, 429, "the spraying address is closed: {}", r.body);
        let r = http_through_relay(port, Some("203.0.113.60"), LOGIN, right, &[]);
        assert_rate_limited(&r, "and so is its sign-in");
        assert_eq!(connect_users::lockout_failed_count("tkt_rate"), 0, "no try on the real name yet");

        // One address, one name (0.46.20): the fifth wrong password locks
        // that name from that address, the right password included; the
        // lock is the login's own sign-in lockout.
        for i in 1..=LIMIT {
            let r = http_through_relay(port, Some("203.0.113.61"), STEP, wrong, &[]);
            let want = if i < LIMIT { 401 } else { 423 };
            assert_eq!(r.status, want, "wrong password {i} from one address: {}", r.body);
        }
        assert!(connect_users::is_locked("tkt_rate"), "the login's own lockout");
        assert!(
            connect_users::lock_retry_after_secs_from("tkt_rate", Some("203.0.113.61")).is_some(),
            "locked from that address"
        );
        // Another address isn't locked by the first one's wrong tries.
        assert_eq!(connect_users::lock_retry_after_secs_from("tkt_rate", Some("203.0.113.64")), None);
        let r = http_through_relay(port, Some("203.0.113.64"), STEP, right, &[]);
        assert_eq!(r.status, 200, "another address with the right password: {}", r.body);
    });
}

// ─────────────────────────────────────────────────────────────────────
// 0.46.8 — a login someone else makes has a temporary password.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn users_add_is_temporary_by_default_listed_and_audited() {
    let _g = lock();
    with_temp_home(|| {
        connect_users::add_user("deputy", "password123").unwrap();
        connect_users::set_role("deputy", Role::Admin).unwrap();
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let add = "/cli/users/add";

        // Owner token, flag absent → temporary; the answer says so.
        let r = http(
            d.port,
            "POST",
            &format!("{add}?token={OWNER_TOKEN}"),
            Some(r#"{"username":"newbie","password":"temppass123"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["mustChangePassword"], true, "{j}");
        assert!(connect_users::must_change_password("newbie"));
        // Their first sign-in is restricted until they choose their own.
        let r = http(d.port, "POST", LOGIN, Some(r#"{"username":"newbie","password":"temppass123"}"#), &[]);
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["mustChangePassword"], true, "{j}");

        // Explicit false keeps it (the owner's own login).
        let r = http(
            d.port,
            "POST",
            &format!("{add}?token={OWNER_TOKEN}"),
            Some(r#"{"username":"mine","password":"mypass12345","mustChangePassword":false}"#),
            &[],
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["mustChangePassword"], false, "{j}");
        assert!(!connect_users::must_change_password("mine"));

        // An Admin session making a login: also temporary by default.
        let deputy = connect_users::create_session("deputy");
        let r = http(
            d.port,
            "POST",
            &format!("{add}?token={deputy}"),
            Some(r#"{"username":"helper","password":"helppass123"}"#),
            &[],
        );
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(connect_users::must_change_password("helper"));

        // A refused add (duplicate) is audited as rejected.
        let r = http(
            d.port,
            "POST",
            &format!("{add}?token={OWNER_TOKEN}"),
            Some(r#"{"username":"newbie","password":"again12345"}"#),
            &[],
        );
        assert_eq!(r.status, 400, "{}", r.body);

        // GET /cli/users carries the flag per row.
        let r = http(d.port, "GET", &format!("/cli/users?token={OWNER_TOKEN}"), None, &[]);
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        let rows = j["users"].as_array().expect("users");
        let flag = |name: &str| -> serde_json::Value {
            rows.iter()
                .find(|u| u["username"] == name)
                .unwrap_or_else(|| panic!("no {name} in {j}"))["mustChangePassword"]
                .clone()
        };
        assert_eq!(flag("newbie"), true);
        assert_eq!(flag("helper"), true);
        assert_eq!(flag("mine"), false);
        assert_eq!(flag("deputy"), false);

        // Every add is an `add-user` audit line: target, outcome, actor.
        let adds: Vec<(String, String, String)> = audit_events_for("add-user")
            .iter()
            .map(|e| {
                (
                    e["user"].as_str().expect("user").to_string(),
                    e["outcome"].as_str().expect("outcome").to_string(),
                    e["actor"].as_str().expect("actor").to_string(),
                )
            })
            .collect();
        let s = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(
            adds,
            vec![
                s("newbie", "ok", "owner-token"),
                s("mine", "ok", "owner-token"),
                s("helper", "ok", "user:deputy"),
                s("newbie", "rejected:400", "owner-token"),
            ]
        );
        for e in audit_events_for("add-user") {
            assert_eq!(e["ingress"], "loopback", "{e}");
            assert_eq!(e["client"], "api", "{e}");
        }

        // Still POST-only.
        let r = http(d.port, "GET", &format!("{add}?token={OWNER_TOKEN}"), None, &[]);
        assert_eq!(r.status, 405, "{}", r.body);
    });
}

// ─────────────────────────────────────────────────────────────────────
// L3 — GET /cli/users/audit.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn users_audit_is_get_only_owner_tier_and_tail_bounded() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("audited", "password123", Role::Member);
        connect_users::add_user("boss", "password123").unwrap();
        connect_users::set_role("boss", Role::Owner).unwrap();
        connect_users::add_user("deputy", "password123").unwrap();
        connect_users::set_role("deputy", Role::Admin).unwrap();
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        // Generate 60 login records (5 bad → lockout, then 55 locked).
        for _ in 0..60 {
            let _ = http(
                d.port,
                "POST",
                LOGIN,
                Some(r#"{"username":"audited","password":"WRONG"}"#),
                &[],
            );
        }
        assert_eq!(audit_events_for("login").len(), 60);
        let locked = audit_events_for("login")
            .iter()
            .filter(|e| e["outcome"] == "locked")
            .count();
        assert_eq!(locked, 55, "5 bad_creds then locked");
        // Plus the lock itself and each refusal, in their own rows.
        assert_eq!(audit_events_for("signin-lock").len(), 1);
        assert_eq!(audit_events_for("signin-refused").len(), 55);

        // Owner token, default tail 50.
        let r = http(d.port, "GET", &format!("/cli/users/audit?token={OWNER_TOKEN}"), None, &[]);
        assert_eq!(r.status, 200, "{}", r.body);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["tail"], 50);
        assert_eq!(j["events"].as_array().unwrap().len(), 50);
        assert_eq!(j["events"][49]["outcome"], "locked");

        // Explicit tail + clamping.
        let r = http(d.port, "GET", &format!("/cli/users/audit?token={OWNER_TOKEN}&tail=5"), None, &[]);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["events"].as_array().unwrap().len(), 5);
        let r = http(d.port, "GET", &format!("/cli/users/audit?token={OWNER_TOKEN}&tail=0"), None, &[]);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["tail"], 1);
        let r = http(d.port, "GET", &format!("/cli/users/audit?token={OWNER_TOKEN}&tail=99999"), None, &[]);
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["tail"], 1000);
        assert_eq!(j["events"].as_array().unwrap().len(), 60 + 1 + 55);
        let r = http(d.port, "GET", &format!("/cli/users/audit?token={OWNER_TOKEN}&tail=abc"), None, &[]);
        assert_eq!(r.status, 400, "{}", r.body);

        // Owner-role session ok; Admin / Member / none 403.
        let boss = connect_users::create_session("boss");
        let r = http(d.port, "GET", &format!("/cli/users/audit?token={boss}&tail=1"), None, &[]);
        assert_eq!(r.status, 200, "Owner session; {}", r.body);
        let deputy = connect_users::create_session("deputy");
        let r = http(d.port, "GET", &format!("/cli/users/audit?token={deputy}"), None, &[]);
        assert_eq!(r.status, 403, "Admin session; {}", r.body);
        let member = connect_users::create_session("audited");
        let r = http(d.port, "GET", &format!("/cli/users/audit?token={member}"), None, &[]);
        assert_eq!(r.status, 403, "Member session; {}", r.body);
        let r = http(d.port, "GET", "/cli/users/audit", None, &[]);
        assert_eq!(r.status, 403, "no token; {}", r.body);

        // POST → 405 even with the owner token.
        let r = http(d.port, "POST", &format!("/cli/users/audit?token={OWNER_TOKEN}"), Some("{}"), &[]);
        assert_eq!(r.status, 405, "{}", r.body);

        // Readable over the tunnel with the owner token too (G4).
        let r = http(d.tunnel_port, "GET", &format!("/cli/users/audit?token={OWNER_TOKEN}&tail=1"), None, &[]);
        assert_eq!(r.status, 200);
    });
}

// ─────────────────────────────────────────────────────────────────────
// T1 — 7-day sessions: cookie Max-Age follows session_ttl_days().
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_login_cookie_max_age_is_seven_days() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("cookieuser", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        assert_eq!(connect_users::session_ttl_days(), 7);
        let r = http(
            d.port,
            "POST",
            LOGIN,
            Some(r#"{"username":"cookieuser","password":"password123","web":true}"#),
            &[],
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let cookie = r.header("Set-Cookie").expect("Set-Cookie");
        assert!(cookie.contains("Max-Age=604800"), "7 days = 604800 s; got {cookie}");
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        let exp = chrono::DateTime::parse_from_rfc3339(j["expiresAt"].as_str().unwrap()).unwrap();
        let delta = exp.with_timezone(&chrono::Utc) - chrono::Utc::now();
        assert!(
            delta > chrono::Duration::days(6) && delta <= chrono::Duration::days(7),
            "expiresAt ≈ now + 7d; delta={delta}"
        );
    });
}

fn assert_rate_limited(r: &Resp, what: &str) {
    assert_eq!(r.status, 429, "{what} must 429; headers={} body={}", r.headers, r.body);
    assert_eq!(r.body, r#"{"error":"rate_limited"}"#, "{what}");
    assert_eq!(r.header("Retry-After").as_deref(), Some("300"), "{what}");
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json"),
        "{what}"
    );
}

// ─────────────────────────────────────────────────────────────────────
// T1–T10 — per-IP login throttle (5 / 300s), after 144, before argon2.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_sixth_attested_login_from_one_ip_is_429_argon2_skipped() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("throt0", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let ip = "198.51.100.10";

        for i in 1..=5 {
            let user = format!("throt{i}");
            connect_users::add_user(&user, "password123").expect("add_user");
            let body = format!(r#"{{"username":"{user}","password":"WRONG"}}"#);
            let r = attested_login(&d, &signer, &body, now(), &random_nonce(), ip, SUB, &[]);
            assert_eq!(r.status, 401, "attempt {i} still verifies; body={}", r.body);
            assert_eq!(
                connect_users::lockout_failed_count(&user),
                1,
                "attempt {i} counted as a username fail"
            );
        }

        connect_users::add_user("throt6", "password123").expect("add_user");
        let body = r#"{"username":"throt6","password":"WRONG"}"#;
        let r = attested_login(&d, &signer, body, now(), &random_nonce(), ip, SUB, &[]);
        assert_rate_limited(&r, "6th attested login from one IP");
        assert_eq!(
            connect_users::lockout_failed_count("throt6"),
            0,
            "6th must not run argon2 / username lockout"
        );
        let last = audit_events_for("login").pop().expect("rate_limited audit");
        assert_eq!(last["outcome"], "rate_limited", "{last}");
        assert_eq!(last["ip"], ip, "{last}");
        assert_eq!(last["user"], "throt6", "{last}");
        assert!(
            last["ingress"].as_str().expect("ingress").starts_with("edge:"),
            "{last}"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loopback_sixth_login_is_not_429() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("loopt", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = r#"{"username":"loopt","password":"WRONG"}"#;
        for i in 1..=6 {
            let r = http(d.port, "POST", LOGIN, Some(body), &[]);
            assert_ne!(r.status, 429, "loopback attempt {i} must not 429; body={}", r.body);
            // 0.46.20: the fifth wrong password locks the login (423).
            let want = if i < 5 { 401 } else { 423 };
            assert_eq!(r.status, want, "loopback attempt {i}; body={}", r.body);
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsigned_tunnel_login_stays_404_not_429() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("scan", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = r#"{"username":"scan","password":"WRONG"}"#;
        for i in 1..=6 {
            let r = http(d.tunnel_port, "POST", LOGIN, Some(body), &[]);
            assert_eq!(r.status, 404, "unsigned tunnel attempt {i} must 404; body={}", r.body);
            assert_ne!(r.status, 429, "unsigned tunnel must not 429 (no oracle)");
            assert_eq!(r.body, r#"{"error":"not_found"}"#, "attempt {i}");
        }
        assert_eq!(
            connect_users::lockout_failed_count("scan"),
            0,
            "unsigned tunnel must not touch username lockout"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_ip_spray_does_not_429_skin_login() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("sprayc", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let ip = "198.51.100.11";
        for i in 1..=5 {
            let body = r#"{"username":"sprayc","password":"WRONG"}"#;
            let r = attested_login(&d, &signer, body, now(), &random_nonce(), ip, SUB, &[]);
            // 0.46.20: the fifth wrong password from one address locks it there.
            let want = if i < 5 { 401 } else { 423 };
            assert_eq!(r.status, want, "connect attempt {i}; body={}", r.body);
        }
        let sixth = attested_login(
            &d,
            &signer,
            r#"{"username":"sprayc","password":"WRONG"}"#,
            now(),
            &random_nonce(),
            ip,
            SUB,
            &[],
        );
        assert_rate_limited(&sixth, "6th Connect from one IP");

        let skin = http(
            d.port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"guest","password":"WRONG"}"#),
            &[&format!("X-Forwarded-For: {ip}")],
        );
        assert_ne!(
            skin.status, 429,
            "Connect spray must not 429 skin guests; body={}",
            skin.body
        );
        assert_eq!(skin.status, 401, "skin still verifies; body={}", skin.body);
        assert_eq!(
            skin.body.trim(),
            r#"{"error":"invalid username or password"}"#,
            "generic 401 body unchanged; got {}",
            skin.body
        );
    });
}

// ─────────────────────────────────────────────────────────────────────
// LM1/LM2 (prd-lan-mode-toggle-tls-docs-v1 §11) — the throttle key never
// comes from a client-written header on the tunnel, and full tables never
// deny unrelated new clients.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attested_login_keys_on_signed_ip_not_forwarded_headers() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("lmone0", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let real = "198.51.100.30";
        for i in 1..=5 {
            let forged_cf = format!("CF-Connecting-IP: 203.0.113.{i}");
            let forged_xff = format!("X-Forwarded-For: 203.0.113.{}", 100 + i);
            let body = format!(r#"{{"username":"lmone{i}","password":"WRONG"}}"#);
            let r = attested_login(
                &d,
                &signer,
                &body,
                now(),
                &random_nonce(),
                real,
                SUB,
                &[&forged_cf, &forged_xff],
            );
            assert_eq!(r.status, 401, "attested attempt {i}; body={}", r.body);
        }
        let r = attested_login(
            &d,
            &signer,
            r#"{"username":"lmone6","password":"WRONG"}"#,
            now(),
            &random_nonce(),
            real,
            SUB,
            &["CF-Connecting-IP: 203.0.113.250", "X-Forwarded-For: 203.0.113.251"],
        );
        assert_rate_limited(
            &r,
            "6th attested login from one signed IP despite rotating forged headers",
        );
        let last = audit_events_for("login").pop().expect("rate_limited audit");
        assert_eq!(last["outcome"], "rate_limited", "{last}");
        assert_eq!(last["ip"], real, "audit carries the signed IP: {last}");

        // Another signed IP is its own bucket even when it forges the
        // limited IP in every forwarded header.
        let forged_cf = format!("CF-Connecting-IP: {real}");
        let forged_xff = format!("X-Forwarded-For: {real}");
        let other = attested_login(
            &d,
            &signer,
            r#"{"username":"lmone7","password":"WRONG"}"#,
            now(),
            &random_nonce(),
            "198.51.100.31",
            SUB,
            &[&forged_cf, &forged_xff],
        );
        assert_eq!(other.status, 401, "other signed IP is not limited; body={}", other.body);
        assert_eq!(
            d.login_limiter.tracked_keys(),
            (2, 0),
            "exactly the two signed IPs are tracked; no header-derived bucket"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn any_mode_unattested_tunnel_logins_share_tunnel_bucket_not_splice_peer() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("lmtwo", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        set_ingress_mode("any");
        let forged = ["X-Forwarded-For: 203.0.113.9", "CF-Connecting-IP: 203.0.113.9"];
        let used = k2_daemon::login_throttle::LIMIT + 2;
        for i in 1..=used {
            let body = format!(r#"{{"username":"lmtwo{i}","password":"WRONG"}}"#);
            let r = http(d.tunnel_port, "POST", LOGIN, Some(&body), &forged);
            assert_eq!(
                r.status, 401,
                "any-mode tunnel attempt {i} must not hit the old 5/300s splice-peer cap; body={}",
                r.body
            );
        }
        assert_eq!(
            d.login_limiter.tracked_keys(),
            (1, 0),
            "only the shared tunnel bucket is tracked (not 127.0.0.1, not the header)"
        );
        // The shared bucket still caps at its own limit.
        for _ in used..k2_daemon::login_throttle::TUNNEL_SHARED_LIMIT {
            assert_eq!(
                d.login_limiter.check_and_record_with_limit(
                    k2_daemon::login_throttle::TUNNEL_SHARED_KEY,
                    k2_daemon::login_throttle::TUNNEL_SHARED_LIMIT,
                    now(),
                ),
                k2_daemon::login_throttle::Verdict::Allow
            );
        }
        let r = http(
            d.tunnel_port,
            "POST",
            LOGIN,
            Some(r#"{"username":"lmtwo-last","password":"WRONG"}"#),
            &[],
        );
        assert_rate_limited(&r, "shared tunnel bucket over its limit");
    });
}

/// Path B vs-live PB-A7 + LM4: the address the relay saw (frpc's PROXY v2
/// header, read back by the hop) keys an unattested tunnel Connect login.
/// One visitor's failures close only that visitor: the shared tunnel bucket
/// is never touched and nothing counts toward the global ceiling, so a full
/// ceiling refuses only logins with no address. A forwarded header never
/// picks the bucket.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_seen_visitor_ip_keys_tunnel_login_outside_shared_bucket_and_ceiling() {
    use k2_daemon::login_throttle::{Door, GLOBAL_FAIL_LIMIT, LIMIT};
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("lmrelay", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        set_ingress_mode("any");
        let right = r#"{"username":"lmrelay","password":"password123"}"#;
        let forged = ["X-Forwarded-For: 198.51.100.200", "CF-Connecting-IP: 198.51.100.200"];
        let port = d.tunnel_port;

        for i in 1..=LIMIT {
            let body = format!(r#"{{"username":"lmrelay{i}","password":"WRONG"}}"#);
            let r = http_through_relay(port, Some("203.0.113.50"), LOGIN, &body, &forged);
            assert_eq!(r.status, 401, "visitor A attempt {i}; body={}", r.body);
        }
        let over = http_through_relay(port, Some("203.0.113.50"), LOGIN, right, &forged);
        assert_rate_limited(&over, "visitor A over its own limit, right password or not");

        let other = http_through_relay(port, Some("203.0.113.51"), LOGIN, right, &forged);
        assert_eq!(other.status, 200, "visitor B is not closed by A; body={}", other.body);
        assert_eq!(
            d.login_limiter.tracked_keys(),
            (2, 0),
            "exactly the two visitors: no shared tunnel bucket, no header, no splice peer"
        );

        // None of A's failures counted: one short of the ceiling after adding
        // the rest by hand. Had they counted, the ceiling would be full here.
        for _ in 1..GLOBAL_FAIL_LIMIT {
            d.login_limiter.record_global_failure(Door::Connect, now());
        }
        assert!(
            !d.login_limiter.global_ceiling_reached(Door::Connect, now()),
            "a failure from a visitor the relay named never counts toward the ceiling"
        );

        d.login_limiter.record_global_failure(Door::Connect, now());
        assert!(d.login_limiter.global_ceiling_reached(Door::Connect, now()), "ceiling full now");
        let vouched = http_through_relay(port, Some("203.0.113.52"), LOGIN, right, &[]);
        assert_eq!(
            vouched.status, 200,
            "a full ceiling never refuses a visitor the relay named; body={}",
            vouched.body
        );
        let unknown = http_through_relay(port, None, LOGIN, right, &[]);
        assert_rate_limited(&unknown, "a full ceiling refuses a login with no address");
        assert_eq!(
            d.login_limiter.tracked_keys(),
            (4, 0),
            "the three visitors and, for the login with no address, the shared bucket"
        );
        let spoofed = http_through_relay(port, None, LOGIN, right, &["X-Forwarded-For: 203.0.113.53"]);
        assert_rate_limited(&spoofed, "a forwarded header doesn't make a login vouched");
        assert_eq!(
            d.login_limiter.tracked_keys(),
            (4, 0),
            "a forwarded header opens no bucket: that login counted against the shared one"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_throttle_tables_do_not_429_new_clients() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("lmfull", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let cap = k2_daemon::login_throttle::CAPACITY;
        let t = now();
        for i in 0..(cap + 1_000) {
            let ip = format!("10.{}.{}.{}", (i >> 16) & 0xff, (i >> 8) & 0xff, i & 0xff);
            d.login_limiter.check_and_record(&ip, t);
            d.login_limiter.check_and_record(
                &k2_daemon::login_throttle::skin_ip_key(&ip),
                t,
            );
        }
        let (connect, skin) = d.login_limiter.tracked_keys();
        assert_eq!(connect, cap, "Connect table bounded at capacity");
        assert_eq!(skin, cap, "skin table bounded at capacity");

        let r = attested_login(
            &d,
            &signer,
            r#"{"username":"lmfull","password":"WRONG"}"#,
            now(),
            &random_nonce(),
            "198.51.100.40",
            SUB,
            &[],
        );
        assert_eq!(r.status, 401, "fresh Connect client after a flood; body={}", r.body);

        let skin_r = http(
            d.port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"guest","password":"WRONG"}"#),
            &["X-Forwarded-For: 198.51.100.41"],
        );
        assert_eq!(skin_r.status, 401, "fresh skin client after a flood; body={}", skin_r.body);
        let (connect, skin) = d.login_limiter.tracked_keys();
        assert!(connect <= cap && skin <= cap, "still bounded: {connect}/{skin}");
    });
}

// ─────────────────────────────────────────────────────────────────────
// LM4 (prd-lan-mode-toggle-tls-docs-v1 §11) — a local reverse proxy is not
// "local", and a global failed-login ceiling closes bucket rotation.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proxied_loopback_connect_login_is_capped_on_rightmost_hop() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("lm4cap", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        // LM15: distinct usernames, so the 3/15 username lockout can't be
        // what produces the 429.
        for i in 1..=k2_daemon::login_throttle::LIMIT {
            let xff = format!("X-Forwarded-For: 203.0.113.{i}, 198.51.100.50");
            let body = format!(r#"{{"username":"lm4cap{i}","password":"WRONG"}}"#);
            let r = http(d.port, "POST", LOGIN, Some(&body), &[&xff]);
            assert_eq!(r.status, 401, "proxied attempt {i}; body={}", r.body);
        }
        let r = http(
            d.port,
            "POST",
            LOGIN,
            Some(r#"{"username":"lm4cap-last","password":"WRONG"}"#),
            &["X-Forwarded-For: 203.0.113.99, 198.51.100.50"],
        );
        assert_rate_limited(&r, "6th proxied Connect login from right-most hop 198.51.100.50");
        let last = audit_events_for("login").pop().expect("rate_limited audit");
        assert_eq!(last["outcome"], "rate_limited", "{last}");
        assert_eq!(last["ingress"], "lan", "proxied loopback is audited as lan: {last}");

        // A plain loopback client (desktop app, CLI) stays uncapped.
        for i in 1..=(k2_daemon::login_throttle::LIMIT + 1) {
            let body = format!(r#"{{"username":"lm4plain{i}","password":"WRONG"}}"#);
            let r = http(d.port, "POST", LOGIN, Some(&body), &[]);
            assert_eq!(r.status, 401, "plain loopback attempt {i}; body={}", r.body);
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn global_failed_login_ceiling_refuses_fresh_remote_clients_only() {
    let _g = lock();
    with_temp_home(|| {
        let _s = seed("lm4glob", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        // One real proxied failure counts toward the Connect ceiling...
        let first = http(
            d.port,
            "POST",
            LOGIN,
            Some(r#"{"username":"lm4glob1","password":"WRONG"}"#),
            &["X-Real-IP: 203.0.113.7", "X-Forwarded-For: 198.51.100.60"],
        );
        assert_eq!(first.status, 401, "first proxied attempt; body={}", first.body);
        assert!(
            !d.login_limiter.global_ceiling_reached(
                k2_daemon::login_throttle::Door::Connect,
                now(),
            ),
            "one failure is far below the ceiling"
        );
        // ...the rest of the window's failures arrive from elsewhere.
        for _ in 1..k2_daemon::login_throttle::GLOBAL_FAIL_LIMIT {
            d.login_limiter.record_global_failure(
                k2_daemon::login_throttle::Door::Connect,
                now(),
            );
        }
        assert!(
            d.login_limiter.global_ceiling_reached(
                k2_daemon::login_throttle::Door::Connect,
                now(),
            ),
            "the proxied failure was counted: ceiling now full"
        );
        let fresh = http(
            d.port,
            "POST",
            LOGIN,
            Some(r#"{"username":"lm4glob","password":"password123"}"#),
            &["X-Forwarded-For: 198.51.100.61"],
        );
        assert_rate_limited(&fresh, "a fresh proxied client once the Connect ceiling is full");

        let plain = http(
            d.port,
            "POST",
            LOGIN,
            Some(r#"{"username":"lm4glob","password":"password123"}"#),
            &[],
        );
        assert_eq!(
            plain.status, 200,
            "plain loopback logins are exempt from the ceiling; body={}",
            plain.body
        );

        let skin = http(
            d.port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"guest","password":"WRONG"}"#),
            &["X-Forwarded-For: 198.51.100.62"],
        );
        assert_eq!(
            skin.status, 401,
            "a full Connect ceiling must not close the app door; body={}",
            skin.body
        );
    });
}

/// LM4 fix — the global failed-login ceiling counts and refuses ONLY
/// logins with no trustworthy client address. 100 failed anonymous logins
/// (unattested tunnel + a local proxy that is not a configured trusted
/// proxy) fill it; after that an edge-attested login with the right
/// password still succeeds, and so does a desktop (plain loopback) login,
/// while anonymous logins get 429 until the window passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn anonymous_spray_never_locks_out_attested_or_desktop_logins() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("lm4owner", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        // `any`: unattested tunnel logins reach argon2 (and the ceiling);
        // a login that carries a valid edge attestation is still attested.
        set_ingress_mode("any");
        let door = k2_daemon::login_throttle::Door::Connect;
        let limit = k2_daemon::login_throttle::GLOBAL_FAIL_LIMIT;

        // 100 failed anonymous logins, 10 at a time. 40 go over the tunnel
        // unattested (under the shared tunnel bucket's 50), 60 through a
        // local proxy, each naming its own client so no per-IP bucket
        // trips: every 429 below comes from the ceiling.
        const SPRAY: usize = 100;
        const PARALLEL: usize = 10;
        let statuses: Vec<u16> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..PARALLEL)
                .map(|t| {
                    let d = &d;
                    scope.spawn(move || {
                        let mut out = Vec::new();
                        for k in 0..(SPRAY / PARALLEL) {
                            let i = t * (SPRAY / PARALLEL) + k;
                            let body = format!(r#"{{"username":"lm4spray{i}","password":"WRONG"}}"#);
                            let r = if i % 5 < 2 {
                                http(d.tunnel_port, "POST", LOGIN, Some(&body), &[])
                            } else {
                                let xff = format!("X-Forwarded-For: 198.18.{}.{}", i / 200, i % 200 + 1);
                                http(d.port, "POST", LOGIN, Some(&body), &[&xff])
                            };
                            out.push(r.status);
                        }
                        out
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().expect("spray thread"))
                .collect()
        });
        assert_eq!(statuses.len(), SPRAY);
        let failed = statuses.iter().filter(|s| **s == 401).count();
        let limited = statuses.iter().filter(|s| **s == 429).count();
        assert_eq!(failed + limited, SPRAY, "only 401 or 429 expected: {statuses:?}");
        assert!(
            (limit..limit + PARALLEL).contains(&failed),
            "the ceiling admits {limit} failures (plus at most the in-flight batch); got {failed}: {statuses:?}"
        );
        assert!(
            d.login_limiter.global_ceiling_reached(door, d.login_limiter.now()),
            "100 anonymous failures fill the Connect ceiling"
        );

        // Anonymous logins are refused, even with the right password.
        let good = r#"{"username":"lm4owner","password":"password123"}"#;
        assert_rate_limited(
            &http(d.tunnel_port, "POST", LOGIN, Some(good), &[]),
            "unattested tunnel login once the ceiling is full",
        );
        assert_rate_limited(
            &http(d.port, "POST", LOGIN, Some(good), &["X-Forwarded-For: 198.51.100.140"]),
            "untrusted local proxy login once the ceiling is full",
        );

        // An edge-attested login with the right password still succeeds.
        let attested_ok =
            attested_login(&d, &signer, good, now(), &random_nonce(), "198.51.100.150", SUB, &[]);
        assert_eq!(
            attested_ok.status, 200,
            "an attested login is exempt from the anonymous ceiling; body={}",
            attested_ok.body
        );
        let last = audit_events_for("login").pop().expect("login audit");
        assert_eq!(last["outcome"], "ok", "{last}");
        assert!(last["ingress"].as_str().expect("ingress").starts_with("edge:"), "{last}");

        // Attested failures neither count nor are refused by the ceiling.
        let attested_bad = attested_login(
            &d,
            &signer,
            r#"{"username":"lm4attbad","password":"WRONG"}"#,
            now(),
            &random_nonce(),
            "198.51.100.151",
            SUB,
            &[],
        );
        assert_eq!(attested_bad.status, 401, "attested wrong password is a 401; body={}", attested_bad.body);

        // The desktop app (plain loopback) still logs in.
        let desktop = http(d.port, "POST", LOGIN, Some(good), &[]);
        assert_eq!(desktop.status, 200, "desktop login is exempt; body={}", desktop.body);

        // Still refused shortly before the window ends...
        d.login_limiter
            .advance_clock_for_tests(k2_daemon::login_throttle::WINDOW_SECS - 30);
        assert_rate_limited(
            &http(d.tunnel_port, "POST", LOGIN, Some(good), &[]),
            "unattested tunnel login inside the window",
        );
        // ...and admitted once it has passed.
        d.login_limiter.advance_clock_for_tests(31);
        assert!(
            !d.login_limiter.global_ceiling_reached(door, d.login_limiter.now()),
            "the failures aged out with the window"
        );
        let after = http(d.tunnel_port, "POST", LOGIN, Some(good), &[]);
        assert_eq!(after.status, 200, "unattested login after the window; body={}", after.body);
        let proxied = http(d.port, "POST", LOGIN, Some(good), &["X-Forwarded-For: 198.51.100.141"]);
        assert_eq!(proxied.status, 200, "proxied login after the window; body={}", proxied.body);
    });
}

/// LM4 fix — the app (skin) door: anonymous tunnel app failures fill the
/// app ceiling; a desktop app login and the Connect door stay open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn anonymous_app_spray_closes_only_anonymous_app_logins() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("lm4conn", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let limit = k2_daemon::login_throttle::GLOBAL_FAIL_LIMIT;
        let mut failed = 0;
        for i in 0..(limit + 5) {
            let body = format!(r#"{{"username":"lm4app{i}","password":"WRONG"}}"#);
            let r = http(d.tunnel_port, "POST", "/cli/skin/login", Some(&body), &[]);
            match r.status {
                401 => failed += 1,
                429 => assert!(i >= limit, "app attempt {i} refused before the ceiling; body={}", r.body),
                s => panic!("app attempt {i}: unexpected {s}; body={}", r.body),
            }
        }
        assert_eq!(failed, limit, "exactly the ceiling's worth of app failures reach argon2");
        assert!(d.login_limiter.global_ceiling_reached(
            k2_daemon::login_throttle::Door::Skin,
            d.login_limiter.now()
        ));
        let lo = http(
            d.port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"lm4app-lo","password":"WRONG"}"#),
            &[],
        );
        assert_eq!(lo.status, 401, "a local app login is exempt; body={}", lo.body);
        let connect = attested_login(
            &d,
            &signer,
            r#"{"username":"lm4conn","password":"password123"}"#,
            now(),
            &random_nonce(),
            "198.51.100.160",
            SUB,
            &[],
        );
        assert_eq!(connect.status, 200, "the Connect door stays open; body={}", connect.body);
    });
}

// ─────────────────────────────────────────────────────────────────────
// 0.46.20: a forwarded host counts on the tunnel only with a verified edge
// signature (`routes::forwarded`). 0.47.0 (edge E5, ruling 4): https comes
// from facts, never from an unsigned claim: any request on the tunnel is
// https (the edge serves https only), and so is a `Host` under a box zone;
// a claim counts only from a hop this daemon vouches for (a local proxy).
// End to end, through the real dispatcher.
// ─────────────────────────────────────────────────────────────────────

fn login_cookie(r: &Resp, what: &str) -> String {
    assert_eq!(r.status, 200, "{what}: login must succeed; body={}", r.body);
    r.header("Set-Cookie").unwrap_or_else(|| panic!("{what}: a web login sets the session cookie; headers={}", r.headers))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sign_in_cookie_is_secure_on_the_tunnel_whatever_the_headers_say() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed("fwduser", "password123", Role::Member);
        // `any`: an unsigned (or wrongly signed) tunnel sign-in still runs.
        set_ingress_mode("any");
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = r#"{"username":"fwduser","password":"password123"}"#;
        let web = ["X-K2-Client: web", "X-Forwarded-Proto: https", "Forwarded: proto=https"];
        let host = format!("Host: {SUB}{}", k2_core::hosts::ZONE_SUFFIX);

        let host_prefixed = |cookie: &str, what: &str| {
            assert!(cookie.starts_with("__Host-k2_session=") && cookie.contains("Secure"), "{what}: {cookie}");
        };

        // No claim at all: the tunnel is https (the edge serves https only).
        let cookie = login_cookie(&http(d.tunnel_port, "POST", LOGIN, Some(body), &["X-K2-Client: web", &host]), "no claim");
        host_prefixed(&cookie, "no claim on the tunnel");

        // An unsigned claim changes nothing (it is not read).
        let mut headers: Vec<&str> = web.to_vec();
        headers.push(&host);
        let cookie = login_cookie(&http(d.tunnel_port, "POST", LOGIN, Some(body), &headers), "unsigned");
        host_prefixed(&cookie, "an unsigned https claim on the tunnel");

        // Signed by a kid this server doesn't trust: unsigned.
        let other = EdgeSigner::generate("k2-edge-not-ours").expect("other key");
        let sig = format!("X-K2-Edge-Sig: {}", other.header("POST", LOGIN, SUB, now(), &random_nonce(), "203.0.113.9", body.as_bytes()));
        let mut headers: Vec<&str> = web.to_vec();
        headers.push(&host);
        headers.push(&sig);
        let cookie = login_cookie(&http(d.tunnel_port, "POST", LOGIN, Some(body), &headers), "unknown kid");
        host_prefixed(&cookie, "an unknown kid's signature, with an https claim");

        // Validly signed: the edge's https claim counts.
        let r = attested_login(&d, &signer, body, now(), &random_nonce(), "203.0.113.9", SUB, &web);
        let cookie = login_cookie(&r, "signed");
        host_prefixed(&cookie, "a signed https claim");

        // Loopback: a local reverse proxy is vouched for, so its https
        // claim counts; with no claim and no box-zone Host it is plain http.
        let cookie = login_cookie(&http(d.port, "POST", LOGIN, Some(body), &web), "loopback");
        host_prefixed(&cookie, "a local proxy's https claim");
        let cookie = login_cookie(&http(d.port, "POST", LOGIN, Some(body), &["X-K2-Client: web"]), "loopback, plain");
        assert!(cookie.starts_with("k2_session=") && !cookie.contains("Secure"), "plain http on loopback: {cookie}");
    });
}

/// The gate runs before any sign-in's signature is checked, so on the
/// tunnel it always judges a cookie request by its real Host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_origin_gate_on_the_tunnel_judges_by_the_real_host() {
    let _g = lock();
    with_temp_home(|| {
        let _signer = seed("fwdorigin", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let r = http(d.port, "POST", LOGIN, Some(r#"{"username":"fwdorigin","password":"password123"}"#), &[]);
        assert_eq!(r.status, 200, "loopback login; body={}", r.body);
        let json: serde_json::Value = serde_json::from_str(&r.body).expect("login JSON");
        let token = json["token"].as_str().expect("a session token").to_string();
        let cookie = format!("Cookie: k2_session={token}");
        let host = format!("Host: {SUB}{}", k2_core::hosts::ZONE_SUFFIX);
        let whoami = |port: u16, extra: &[&str]| {
            let mut headers: Vec<&str> = vec![&cookie];
            headers.extend_from_slice(extra);
            http(port, "GET", "/cli/auth/whoami", None, &headers)
        };
        let refused = |r: &Resp, what: &str| {
            assert_eq!(r.status, 403, "{what} must be refused; body={}", r.body);
            assert!(r.body.contains("origin_refused"), "{what}: {}", r.body);
        };

        // Unsigned on the tunnel: a made-up forwarded host is ignored and
        // the request is judged by its real Host.
        let fake = ["X-Forwarded-Host: evil.example", "X-Forwarded-Proto: https", "Origin: https://evil.example"];
        let mut headers: Vec<&str> = vec![&host];
        headers.extend_from_slice(&fake);
        refused(&whoami(d.tunnel_port, &headers), "unsigned forwarded host on the tunnel");

        // The hosted web client needs no forwarded host: its origin
        // follows from the real Host.
        let web_origin = format!("Origin: https://{}", k2_core::hosts::app_host(SUB));
        let r = whoami(d.tunnel_port, &[&host, &web_origin, "X-K2-Client: web"]);
        assert_eq!(r.status, 200, "the hosted web client through the edge; body={}", r.body);

        // 0.47.0 (E5): rule 2 counts only this box's own label. Another
        // label's Host and its web client origin are refused here.
        let other_host = format!("Host: other{}", k2_core::hosts::ZONE_SUFFIX);
        let other_origin = format!("Origin: https://{}", k2_core::hosts::app_host("other"));
        refused(&whoami(d.tunnel_port, &[&other_host, &other_origin, "X-K2-Client: web"]), "another label's web client origin");

        // A state-changing cookie request with no Origin is refused, even
        // one that says same-origin.
        let r = http(d.tunnel_port, "POST", "/cli/auth/logout", Some(""), &[&cookie, &host, "X-K2-Client: web", "Sec-Fetch-Site: same-origin"]);
        refused(&r, "a cookie POST with no Origin");
        assert_eq!(connect_users::validate_session(&token).as_deref(), Some("fwdorigin"), "the refused logout ended nothing");

        // Loopback (a local reverse proxy): as before.
        let r = whoami(d.port, &fake);
        assert_eq!(r.status, 200, "a local proxy's forwarded host; body={}", r.body);
    });
}

// ─────────────────────────────────────────────────────────────────────
// 0.46.18: a server's first owner login, claimed from the k2.dev
// dashboard (`first_owner_claim`).
// ─────────────────────────────────────────────────────────────────────

#[cfg(unix)]
mod first_owner_claim {
use super::*;

const CLAIM: &str = "/cli/users/claim-first-owner";
const DASH_KID: &str = "k2-edge-dash-test";
const CLAIM_SUB: &str = "box-a";

/// The hosted-claim marker where a test build looks for it
/// (`first_owner_claim::marker_location`: owned by this test's user, 0600,
/// in a 0755 folder), as the provisioner writes it as root on a real box.
fn write_marker() {
    use std::os::unix::fs::PermissionsExt;
    let (path, _) = k2_daemon::first_owner_claim::marker_location();
    let dir = path.parent().expect("marker folder");
    std::fs::create_dir_all(dir).expect("mkdir marker folder");
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).expect("chmod folder");
    std::fs::write(&path, b"k2 hosted claim\n").expect("write marker");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod marker");
}

/// Tunnel label `box-a`, the hosted-claim marker and an ephemeral
/// dashboard key (a test build reads dashboard-prefixed kids from the
/// override file; a release build never does, see
/// `edge_attest::dashboard_keys`). No logins.
fn seed_claim() -> EdgeSigner {
    set_tunnel_subdomain(CLAIM_SUB);
    write_marker();
    let signer = EdgeSigner::generate(DASH_KID).expect("ephemeral dashboard key");
    signer.install_trust_file().expect("install edge-keys.json");
    signer
}

fn claim_body(user: &str) -> String {
    format!(r#"{{"username":"{user}","password":"claimed-pass-123","k2Account":"acct-42"}}"#)
}

/// A claim through the tunnel, signed by `signer` for `sub`.
fn signed_claim(d: &test_harness::TestDaemon, signer: &EdgeSigner, body: &str, sub: &str) -> Resp {
    let header = format!("X-K2-Edge-Sig: {}", signer.header("POST", CLAIM, sub, now(), &random_nonce(), "203.0.113.7", body.as_bytes()));
    http(d.tunnel_port, "POST", CLAIM, Some(body), &[&header])
}

fn owners() -> Vec<String> {
    connect_users::list_users()
        .expect("list users")
        .into_iter()
        .filter(|u| u.role == Role::Owner)
        .map(|u| u.username)
        .collect()
}

fn error_code(r: &Resp) -> String {
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("JSON error body");
    v["error"]["code"].as_str().expect("error.code").to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_owner_claim_from_the_dashboard_works_once_on_a_server_with_no_owner() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed_claim();
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        assert!(owners().is_empty());

        let r = signed_claim(&d, &signer, &claim_body("Alice"), CLAIM_SUB);
        assert_eq!(r.status, 200, "the first claim makes the owner; body={}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("claim JSON");
        assert_eq!(v["username"], "alice");
        assert_eq!(v["role"], "owner");
        assert_eq!(owners(), vec!["alice".to_string()]);
        // The password the person chose signs in, and it isn't temporary.
        let login = attested_login(&d, &signer, r#"{"username":"alice","password":"claimed-pass-123"}"#, now(), &random_nonce(), "203.0.113.7", CLAIM_SUB, &[]);
        assert_eq!(login.status, 200, "the claimed owner signs in; body={}", login.body);
        let lv: serde_json::Value = serde_json::from_str(&login.body).expect("login JSON");
        assert_eq!(lv["mustChangePassword"], false);

        // The claim removed the marker (a test build's stand-in for the root
        // helper's `helper hosted-claim-remove`): a second claim, signed and
        // for a new name, meets the plain 404 and makes nothing.
        let (marker, _) = k2_daemon::first_owner_claim::marker_location();
        assert!(std::fs::symlink_metadata(&marker).is_err(), "the claim removed the marker");
        let r = signed_claim(&d, &signer, &claim_body("mallory"), CLAIM_SUB);
        assert_plain_404(&r, "a second claim, the marker gone");
        // Even with a marker back (an old helper left it), the burn record
        // refuses it.
        write_marker();
        let r = signed_claim(&d, &signer, &claim_body("mallory"), CLAIM_SUB);
        assert_eq!(r.status, 409, "a second claim is refused; body={}", r.body);
        assert_eq!(error_code(&r), "already_claimed");
        assert!(connect_users::role_for_user("mallory").is_none(), "no login for the second claim");
        assert_eq!(owners(), vec!["alice".to_string()]);

        let rows = audit_events_for("first-owner-claim");
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(rows[0]["user"], "alice");
        assert_eq!(rows[0]["outcome"], "ok account=acct-42 marker=removed");
        assert_eq!(rows[0]["ingress"], format!("edge:{DASH_KID}"));
        assert_eq!(rows[1]["user"], "mallory");
        assert_eq!(rows[1]["outcome"], "deny no_marker");
        assert_eq!(rows[2]["user"], "mallory");
        assert_eq!(rows[2]["outcome"], "deny already_claimed account=acct-42");
        let all = serde_json::to_string(&audit_events()).expect("audit JSON");
        assert!(!all.contains("claimed-pass-123"), "the password is never audited");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_owner_claim_is_refused_with_an_owner_present_even_a_disabled_one() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed_claim();
        connect_users::add_user("oldowner", "password123").expect("add_user");
        connect_users::set_role("oldowner", Role::Owner).expect("set_role");
        connect_users::set_disabled("oldowner", true).expect("set_disabled");
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let r = signed_claim(&d, &signer, &claim_body("alice"), CLAIM_SUB);
        assert_eq!(r.status, 409, "an owner login exists (disabled); body={}", r.body);
        assert_eq!(error_code(&r), "owner_exists");
        assert!(connect_users::role_for_user("alice").is_none());
        assert_eq!(owners(), vec!["oldowner".to_string()]);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_owner_claim_never_promotes_an_existing_login() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed_claim();
        connect_users::add_user("alice", "member-pass-123").expect("add_user");
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let r = signed_claim(&d, &signer, &claim_body("alice"), CLAIM_SUB);
        assert_eq!(r.status, 409, "the name is taken; body={}", r.body);
        assert_eq!(error_code(&r), "username_taken");
        assert_eq!(connect_users::role_for_user("alice"), Some(Role::Member), "never promoted");
        assert!(owners().is_empty());
    });
}

/// Only the dashboard, on the tunnel, signed for this server: everything
/// else is the same plain 404 and makes nothing. The owner token and an
/// agent's token on loopback (every on-box caller), an app-Worker
/// signature, a signature for another server, a changed body, a replay,
/// no signature at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_owner_claim_takes_only_the_dashboards_signature_on_the_tunnel() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed_claim();
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = claim_body("alice");
        let auth = format!("Authorization: Bearer {OWNER_TOKEN}");

        // Loopback, even with a valid dashboard signature.
        let header = format!("X-K2-Edge-Sig: {}", signer.header("POST", CLAIM, CLAIM_SUB, now(), &random_nonce(), "-", body.as_bytes()));
        let r = http(d.port, "POST", &format!("{CLAIM}?token={OWNER_TOKEN}"), Some(&body), &[&header, &auth]);
        assert_plain_404(&r, "loopback with the owner token and a dashboard signature");
        let r = http(d.port, "POST", CLAIM, Some(&body), &["Authorization: Bearer k2hook_agent-scoped-token"]);
        assert_plain_404(&r, "loopback with an agent's token");

        // The tunnel without a signature, with the owner token.
        let r = http(d.tunnel_port, "POST", &format!("{CLAIM}?token={OWNER_TOKEN}"), Some(&body), &[&auth]);
        assert_plain_404(&r, "the tunnel without a signature");

        // The app Worker's key (it proxies any browser) is not the dashboard.
        let app = EdgeSigner::generate("k2-edge-app-test").expect("app key");
        let trust = serde_json::json!({"keys": [
            {"kid": signer.kid(), "pub": signer.public_key_b64()},
            {"kid": app.kid(), "pub": app.public_key_b64()},
        ]});
        std::fs::write(k2_core::edge_attest::override_path(), trust.to_string()).expect("write edge-keys.json");
        let r = signed_claim(&d, &app, &body, CLAIM_SUB);
        assert_plain_404(&r, "an app-Worker signature");

        // Signed for another server.
        let r = signed_claim(&d, &signer, &body, "someone-else");
        assert_plain_404(&r, "a signature for another server");

        // A body the signature doesn't cover (its nonce isn't spent: only a
        // good signature records one).
        let header = format!("X-K2-Edge-Sig: {}", signer.header("POST", CLAIM, CLAIM_SUB, now(), &random_nonce(), "-", body.as_bytes()));
        let r = http(d.tunnel_port, "POST", CLAIM, Some(&claim_body("mallory")), &[&header]);
        assert_plain_404(&r, "a changed body");
        assert!(owners().is_empty(), "nothing made so far");

        // The same header with its own body: the claim. Then its replay
        // (with the marker put back, so the replay check is what answers).
        let r = http(d.tunnel_port, "POST", CLAIM, Some(&body), &[&header]);
        assert_eq!(r.status, 200, "the signed claim; body={}", r.body);
        write_marker();
        let r = http(d.tunnel_port, "POST", CLAIM, Some(&body), &[&header]);
        assert_plain_404(&r, "a replay");

        assert_eq!(owners(), vec!["alice".to_string()]);
        assert!(connect_users::role_for_user("mallory").is_none());
        let outcomes: Vec<String> = audit_events_for("first-owner-claim")
            .iter()
            .map(|e| e["outcome"].as_str().expect("outcome").to_string())
            .collect();
        assert_eq!(
            outcomes,
            vec![
                "deny off_tunnel",
                "deny off_tunnel",
                "deny bad_attest:missing",
                "deny bad_attest:unknown_kid",
                "deny bad_attest:bad_sig",
                "deny bad_attest:bad_sig",
                "ok account=acct-42 marker=removed",
                "deny bad_attest:replay",
            ],
            "every refusal is audited with its reason"
        );
    });
}

/// The portal's shape (K2 Web, 11-24): one signed claim makes the buyer's
/// owner AND k2.dev's website-management login `k2cloud` (an owner too,
/// its password made here and returned once). Then the portal works as
/// today, as a k2cloud SESSION: making another login an owner from an
/// owner login's own session takes no presence check (3b7f130915: "An
/// owner login's own session needs no such check"). A repeat is 409 with no
/// new password, and no password reaches the audit log.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_owner_claim_makes_the_buyer_and_k2cloud_owners_and_the_portal_session_works() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed_claim();
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = r#"{"username":"buyer","password":"initial-pass-123","opsUsername":"k2cloud","k2Account":"acct-42"}"#;
        let r = signed_claim(&d, &signer, body, CLAIM_SUB);
        assert_eq!(r.status, 200, "the claim; body={}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("claim JSON");
        assert_eq!(v["username"], "buyer");
        assert_eq!(v["opsUsername"], "k2cloud");
        let ops_pw = v["opsPassword"].as_str().expect("opsPassword").to_string();
        assert_eq!(ops_pw.len(), 23, "a generated xxxxx-xxxxx-xxxxx-xxxxx password: {ops_pw}");
        assert_eq!(owners(), vec!["buyer".to_string(), "k2cloud".to_string()]);

        // The buyer's revealed initial password signs in.
        let login = attested_login(&d, &signer, r#"{"username":"buyer","password":"initial-pass-123"}"#, now(), &random_nonce(), "203.0.113.7", CLAIM_SUB, &[]);
        assert_eq!(login.status, 200, "buyer signs in; body={}", login.body);

        // The portal: a dashboard-signed k2cloud login, then `?token=`.
        let ops_body = serde_json::json!({"username": "k2cloud", "password": ops_pw}).to_string();
        let login = attested_login(&d, &signer, &ops_body, now(), &random_nonce(), "203.0.113.7", CLAIM_SUB, &[]);
        assert_eq!(login.status, 200, "k2cloud signs in; body={}", login.body);
        let session = serde_json::from_str::<serde_json::Value>(&login.body).expect("login JSON")["token"].as_str().expect("token").to_string();
        // Add a user, then make them an owner, as the portal does.
        let r = http(d.tunnel_port, "POST", &format!("/cli/users/add?token={session}"), Some(r#"{"username":"cofounder","password":"cofounder-pass-1","mustChangePassword":false}"#), &[]);
        assert_eq!(r.status, 200, "the portal adds a user; body={}", r.body);
        let r = http(d.tunnel_port, "POST", &format!("/cli/users/set-role?token={session}"), Some(r#"{"username":"cofounder","role":"owner"}"#), &[]);
        assert_eq!(r.status, 200, "an owner login's own session makes an owner, no presence check; body={}", r.body);
        assert_eq!(connect_users::role_for_user("cofounder"), Some(Role::Owner));
        // (The owner token's 403 vault_presence_required is the presence
        // suite's: this test build answers that check with its fake.)

        // A retry of the same claim: the marker is gone (plain 404); with it
        // put back, 409. No password either way.
        let r = signed_claim(&d, &signer, body, CLAIM_SUB);
        assert_plain_404(&r, "a repeat, the marker gone");
        write_marker();
        let r = signed_claim(&d, &signer, body, CLAIM_SUB);
        assert_eq!(r.status, 409, "a repeat; body={}", r.body);
        assert_eq!(error_code(&r), "already_claimed");
        assert!(!r.body.contains("opsPassword"), "no new password on a repeat: {}", r.body);

        let rows = audit_events_for("first-owner-claim");
        assert_eq!(rows[0]["outcome"], "ok account=acct-42 ops=k2cloud marker=removed");
        let all = serde_json::to_string(&audit_events()).expect("audit JSON");
        assert!(!all.contains("initial-pass-123"), "the buyer's password is never audited");
        assert!(!all.contains(&ops_pw), "k2cloud's password is never audited");
    });
}

/// No hosted-claim marker (a self-hosted server), or a marker that isn't
/// trusted (another mode): a valid dashboard claim on the tunnel gets the
/// plain 404, makes nothing, and the reason is audited.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_owner_claim_without_a_trusted_marker_is_a_plain_404() {
    use std::os::unix::fs::PermissionsExt;
    let _g = lock();
    with_temp_home(|| {
        let signer = seed_claim();
        let (marker, _) = k2_daemon::first_owner_claim::marker_location();
        std::fs::remove_file(&marker).expect("remove the marker");
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let r = signed_claim(&d, &signer, &claim_body("alice"), CLAIM_SUB);
        assert_plain_404(&r, "no marker");
        write_marker();
        std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        let r = signed_claim(&d, &signer, &claim_body("alice"), CLAIM_SUB);
        assert_plain_404(&r, "a marker others can read");
        assert!(owners().is_empty() && connect_users::role_for_user("alice").is_none(), "nothing made");
        let outcomes: Vec<String> = audit_events_for("first-owner-claim")
            .iter()
            .map(|e| e["outcome"].as_str().expect("outcome").to_string())
            .collect();
        assert_eq!(outcomes, vec!["deny no_marker", "deny marker_mode"]);
        // The marker made right: the same claim goes through.
        std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        let r = signed_claim(&d, &signer, &claim_body("alice"), CLAIM_SUB);
        assert_eq!(r.status, 200, "with the marker; body={}", r.body);
    });
}

/// F2: claim, remove every owner login, claim again: refused, for good.
/// The claim removed the marker (plain 404); and with a marker put back
/// (an old root helper that couldn't remove it), the burn record closes
/// the door (409 already_claimed).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_owner_claim_once_burned_never_opens_again_even_with_no_owner_left() {
    let _g = lock();
    with_temp_home(|| {
        let signer = seed_claim();
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let body = r#"{"username":"buyer","password":"initial-pass-123","opsUsername":"k2cloud","k2Account":"acct-42"}"#;
        let r = signed_claim(&d, &signer, body, CLAIM_SUB);
        assert_eq!(r.status, 200, "the claim; body={}", r.body);
        connect_users::remove_user("buyer").expect("remove");
        connect_users::remove_user("k2cloud").expect("remove");
        assert!(owners().is_empty());
        let (marker, _) = k2_daemon::first_owner_claim::marker_location();
        assert!(std::fs::symlink_metadata(&marker).is_err(), "the claim removed the marker");
        let again = r#"{"username":"mallory","password":"mallory-pass-123","opsUsername":"k2cloud","k2Account":"acct-99"}"#;
        let r = signed_claim(&d, &signer, again, CLAIM_SUB);
        assert_plain_404(&r, "no marker after the claim");
        write_marker();
        let r = signed_claim(&d, &signer, again, CLAIM_SUB);
        assert_eq!(r.status, 409, "burned; body={}", r.body);
        assert_eq!(error_code(&r), "already_claimed");
        assert!(!r.body.contains("opsPassword"), "{}", r.body);
        assert!(owners().is_empty() && connect_users::role_for_user("mallory").is_none(), "nothing made");
    });
}
}
