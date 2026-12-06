//! The gate end to end through the real E2E listener (`serve_one` via the
//! accept loop), with a stand-in TLS client and an upstream that counts its
//! accepts (PV-14). Every label here is unique: the test database is shared.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_swap::ArcSwap;
use k2_core::site_visibility as sv;
use k2_core::tunnel::subdomains::{self, SubdomainMap};
use rusqlite::params;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::dev::{DevHooks, DevWake};
use super::*;

const PRIMARY: &str = "rosson";

fn db<T>(f: impl FnOnce(&rusqlite::Connection) -> T) -> T {
    let h = k2_core::db::shared();
    let c = h.lock();
    f(&c)
}

/// What the stand-in site saw.
#[derive(Default)]
struct Upstream {
    accepts: AtomicUsize,
    requests: Mutex<Vec<String>>,
}

/// May a stand-in site sit on `port`? Not when an App row names it as its
/// front port: a label whose target is an App's front port is that App's
/// ([`classify_with`]: Open, no gate), so the test would meet the site with
/// no session. The test database is shared, and other tests leave App rows
/// whose front port was an ephemeral port they bound and since let go of (and
/// a few write fixed ports in K2's App range and the 40000s). Soak 2026-10-31:
/// `sign_in` got the site's `200 SITE` instead of the gate's `303`.
fn no_app_claims(port: u16) -> bool {
    if (38600..39000).contains(&port) || (40000..42000).contains(&port) {
        return false;
    }
    let claims: i64 = db(|c| c.query_row("SELECT COUNT(*) FROM apps WHERE front_port = ?1", params![i64::from(port)], |r| r.get(0))).unwrap();
    claims == 0
}

/// A loopback listener on a port no App row claims ([`no_app_claims`]). The
/// listener holds the port, so no test can bind it (and record it as an App's
/// front port) while this one runs.
async fn site_listener() -> TcpListener {
    let mut passed = Vec::new();
    for _ in 0..64 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        if no_app_claims(l.local_addr().unwrap().port()) {
            return l;
        }
        // Held until a good one is found, so the same port isn't handed back.
        passed.push(l);
    }
    panic!("no loopback port free of App rows in 64 tries");
}

/// A port nothing listens on, held for the test (bound, never listening: a
/// dial is refused at once, and no other test can take it meanwhile), that no
/// App row claims.
fn dead_port() -> (tokio::net::TcpSocket, u16) {
    let mut passed = Vec::new();
    for _ in 0..64 {
        let s = tokio::net::TcpSocket::new_v4().unwrap();
        s.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let port = s.local_addr().unwrap().port();
        if no_app_claims(port) {
            return (s, port);
        }
        passed.push(s);
    }
    panic!("no loopback port free of App rows in 64 tries");
}

/// A small HTTP/1.1 site: 200 with its tag, keep-alive; an `Upgrade` request
/// gets a `101`, then echoes raw bytes.
async fn spawn_site() -> (u16, Arc<Upstream>) {
    let l = site_listener().await;
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Upstream::default());
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else { return };
            s2.accepts.fetch_add(1, Ordering::SeqCst);
            let seen = s2.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let Ok(n) = s.read(&mut tmp).await else { return };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    while let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i + 4]).to_string();
                        buf.drain(..i + 4);
                        seen.requests.lock().unwrap().push(head.clone());
                        if head.to_ascii_lowercase().contains("upgrade: websocket") {
                            let _ = s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n").await;
                            loop {
                                let Ok(n) = s.read(&mut tmp).await else { return };
                                if n == 0 {
                                    return;
                                }
                                if s.write_all(&tmp[..n]).await.is_err() {
                                    return;
                                }
                            }
                        }
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nSITE").await;
                        if head.to_ascii_lowercase().contains("connection: close") {
                            return;
                        }
                    }
                }
            });
        }
    });
    (port, seen)
}

/// The listener, for this test's routing map.
struct Rig {
    port: u16,
    cert: String,
    _home: crate::test_support::TempHome,
    _self_signed: k2_core::test_env::EnvVar,
}

impl Rig {
    /// `routes`: label → port. Holds the crate-wide global-state lock.
    async fn new(routes: &[(&str, u16)]) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let home = crate::test_support::TempHome::new();
        let self_signed = k2_core::test_env::EnvVar::set("K2_E2E_SELF_SIGNED", "1");
        let mut targets = HashMap::new();
        for (l, p) in routes {
            targets.insert(l.to_string(), format!("127.0.0.1:{p}"));
        }
        subdomains::store(SubdomainMap { primary: PRIMARY.to_string(), targets });
        let (cert, key) = k2_core::tunnel::tls::load_or_provision_cert(PRIMARY).expect("cert");
        let cfg = k2_core::tunnel::tls::server_config(&cert, &key).expect("server config");
        let shared = Arc::new(ArcSwap::from_pointee(cfg));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            crate::tunnel_tls_listener::accept_loop(Arc::new(l), shared, 1).await;
        });
        Rig { port, cert, _home: home, _self_signed: self_signed }
    }

    fn host(&self, label: &str) -> String {
        k2_core::hosts::box_host(format!("{label}.{PRIMARY}"))
    }

    async fn connect(&self, label: &str) -> tokio_rustls::client::TlsStream<TcpStream> {
        use rustls_pemfile::Item;
        let mut roots = rustls::RootCertStore::empty();
        for item in rustls_pemfile::read_all(&mut self.cert.as_bytes()) {
            if let Ok(Item::X509Certificate(der)) = item {
                roots.add(der).unwrap();
            }
        }
        let cfg = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(cfg));
        let tcp = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        let name = rustls::pki_types::ServerName::try_from(self.host(label)).unwrap();
        connector.connect(name, tcp).await.expect("client handshake")
    }

    /// One request on its own connection; the whole answer.
    async fn ask(&self, label: &str, head_lines: &str, method_path: &str) -> String {
        let mut c = self.connect(label).await;
        let req = format!("{method_path} HTTP/1.1\r\nHost: {}\r\n{head_lines}Connection: close\r\n\r\n", self.host(label));
        c.write_all(req.as_bytes()).await.unwrap();
        read_all(&mut c).await
    }

    async fn get(&self, label: &str, cookie: Option<&str>, path: &str) -> String {
        let lines = cookie.map_or(String::new(), |c| format!("Cookie: {c}\r\n"));
        self.ask(label, &lines, &format!("GET {path}")).await
    }

    async fn post_pin(&self, label: &str, origin: Option<&str>, form: &str) -> String {
        let origin = origin.map_or(String::new(), |o| format!("Origin: {o}\r\n"));
        let lines = format!("{origin}Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n", form.len());
        let mut c = self.connect(label).await;
        let req = format!("POST /_k2/site/pin HTTP/1.1\r\nHost: {}\r\n{lines}Connection: close\r\n\r\n{form}", self.host(label));
        c.write_all(req.as_bytes()).await.unwrap();
        read_all(&mut c).await
    }

    /// Open `label` with a one-time link: the cookie pair, ready to send.
    async fn sign_in(&self, label: &str, user: &str) -> String {
        let code = db(|c| sv::mint_open_code(c, label, "/", user)).unwrap();
        let r = self.get(label, None, &format!("/_k2/site/open?code={}", code.code)).await;
        assert!(r.starts_with("HTTP/1.1 303"), "{r}");
        cookie_of(&r, sv::COOKIE_SITE)
    }

    async fn pin_in(&self, label: &str, pin: &str) -> String {
        let r = self.post_pin(label, Some(&format!("https://{}", self.host(label))), &format!("pin={pin}&next=%2F")).await;
        assert!(r.starts_with("HTTP/1.1 303"), "{r}");
        cookie_of(&r, sv::COOKIE_PIN)
    }
}

async fn read_all<S: AsyncRead + Unpin>(s: &mut S) -> String {
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut out)).await.expect("the answer ends");
    String::from_utf8_lossy(&out).to_string()
}

fn cookie_of(answer: &str, name: &str) -> String {
    let line = answer.lines().find(|l| l.starts_with(&format!("Set-Cookie: {name}="))).unwrap_or_else(|| panic!("no {name} in {answer}"));
    assert!(line.contains("HttpOnly") && line.contains("Secure") && line.contains("SameSite=Lax") && line.contains("Path=/"), "{line}");
    assert!(!line.contains("Domain"), "host-only: {line}");
    line.trim_start_matches("Set-Cookie: ").split(';').next().unwrap().to_string()
}

fn set_pin(label: &str, pin: &str) {
    let h = sv::hash_pin(pin).unwrap();
    db(|c| sv::set_pin(c, label, &h, None, "test")).unwrap();
}

/// Read until the head of one response ended; its text.
async fn read_head<S: AsyncRead + Unpin>(s: &mut S) -> String {
    let mut out = Vec::new();
    let mut b = [0u8; 1];
    while !out.ends_with(b"\r\n\r\n") {
        let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut b)).await.expect("head in time").unwrap();
        assert!(n > 0, "closed before the head ended: {}", String::from_utf8_lossy(&out));
        out.push(b[0]);
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Wait for the socket to be cut by K2.
async fn assert_cut<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S) {
    let cut = tokio::time::timeout(Duration::from_secs(10), async {
        let mut b = [0u8; 64];
        loop {
            match s.read(&mut b).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    })
    .await;
    assert!(cut.is_ok(), "K2 must cut this connection");
}

// ── classification ────────────────────────────────────────────────────

#[test]
fn reserved_labels_and_real_apps_are_open_and_a_folder_app_is_covered() {
    // A real front for sg-real-app, held by K2's App router.
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let live = crate::apps::router::ensure_front(rt.handle(), "sg-real-app", 0, true).expect("front");
    db(|c| {
        for r in k2_core::skin::RESERVED_NESTED_LABELS {
            assert_eq!(classify_with(c, r.label, "127.0.0.1:1").unwrap(), Site::Open, "{}", r.label);
        }
        c.execute(
            "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) VALUES ('sg-1', 'p', 'sg-real-app', '(app)', '/t', 41001, 'tunnel', 'running')",
            [],
        )
        .unwrap();
        insert_app(c, "sg-real-app", "sg-1", "seed", "guarded", i64::from(live));
        let at = format!("127.0.0.1:{live}");
        assert_eq!(classify_with(c, "sg-real-app", &at).unwrap(), Site::Open, "an App's own logins decide");
        assert_eq!(classify_with(c, "sg-taken-label", &at).unwrap(), Site::Open, "a label pointing at a live App front is that App's");
        // A stored front port K2 doesn't hold (here: the App's front ended) is
        // anyone's port: the label is classified as itself.
        crate::apps::router::close_front("sg-real-app");
        let Site::Gated(g) = classify_with(c, "sg-taken-label", &at).unwrap() else {
            panic!("a front port K2 doesn't hold borrows no App's logins");
        };
        assert_eq!(g.upstream, at);
        assert_eq!(classify_with(c, "sg-real-app", &at).unwrap(), Site::Open, "the App's own name: its logins decide");

        c.execute(
            "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) VALUES ('sg-2', 'p', 'sg-folder-app', '(app)', '/t', 41002, 'tunnel', 'running')",
            [],
        )
        .unwrap();
        insert_app(c, "sg-folder-app", "sg-2", "folder", "open", 41002);
        let Site::Gated(g) = classify_with(c, "sg-folder-app", "127.0.0.1:9").unwrap() else {
            panic!("a new `k2 publish run --cmd` folder App has no logins: private by default");
        };
        assert_eq!(g.upstream, "127.0.0.1:41002", "through its front port");
        sv::set_public(c, "sg-folder-app", "launch", "o").unwrap();
        assert_eq!(classify_with(c, "sg-folder-app", "127.0.0.1:9").unwrap(), Site::Public { label: "sg-folder-app".into() });
    });
}

fn insert_app(c: &rusqlite::Connection, id: &str, service: &str, source: &str, path: &str, front: i64) {
    c.execute(
        "INSERT INTO apps (app_id, service_id, owner_workspace, path, source, isolation, front_port, state, created_by, created_at, updated_at)
         VALUES (?1, ?2, 'p', ?3, ?4, 'container', ?5, 'running', 'test', 0, 0)",
        params![id, service, path, source, front],
    )
    .unwrap();
}

#[test]
fn no_row_is_gated_and_public_and_dev_public_differ() {
    db(|c| {
        let Site::Gated(g) = classify_with(c, "sg-no-row", "127.0.0.1:5").unwrap() else {
            panic!("no row = private");
        };
        assert!(!g.dev);
        sv::set_public(c, "sg-pub", "why", "o").unwrap();
        assert!(matches!(classify_with(c, "sg-pub", "127.0.0.1:5").unwrap(), Site::Public { .. }));
        sv::set_dev(c, "sg-pub", true, None, "o").unwrap();
        let Site::Gated(g) = classify_with(c, "sg-pub", "127.0.0.1:5").unwrap() else {
            panic!("public dev is parsed: its responses say dev");
        };
        assert!(g.dev);
    });
}

// ── private ───────────────────────────────────────────────────────────

#[tokio::test]
async fn private_sends_nothing_upstream_without_a_session() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-priv", port)]).await;

    let r = rig.get("sg-priv", None, "/secret").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    assert!(r.contains("This site is private."), "{r}");
    assert!(!r.contains("SITE"), "{r}");

    // A forged cookie, a WebSocket without one, a POST, and garbage: same.
    assert!(rig.get("sg-priv", Some("__Host-k2_site=forged"), "/").await.starts_with("HTTP/1.1 401"));
    let ws = rig.ask("sg-priv", "Upgrade: websocket\r\nSec-WebSocket-Key: x\r\nSec-WebSocket-Version: 13\r\n", "GET /hmr").await;
    assert!(ws.starts_with("HTTP/1.1 401"), "{ws}");
    let post = rig.ask("sg-priv", "Content-Length: 0\r\n", "POST /api").await;
    assert!(post.starts_with("HTTP/1.1 401"), "{post}");
    let mut c = rig.connect("sg-priv").await;
    c.write_all(b"\x00\x01not http\r\n\r\n").await.unwrap();
    assert!(read_all(&mut c).await.starts_with("HTTP/1.1 400"));

    assert_eq!(seen.accepts.load(Ordering::SeqCst), 0, "a visitor who fails the gate never causes a connection to the site");
}

#[tokio::test]
async fn one_time_link_signs_in_strips_the_cookie_and_is_single_use() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-open", port)]).await;

    let code = db(|c| sv::mint_open_code(c, "sg-open", "/docs", sv::USER_OWNER_TOKEN)).unwrap();
    let r = rig.get("sg-open", None, &format!("/_k2/site/open?code={}", code.code)).await;
    assert!(r.starts_with("HTTP/1.1 303"), "{r}");
    assert!(r.contains("Location: /docs\r\n"), "{r}");
    let cookie = cookie_of(&r, sv::COOKIE_SITE);
    assert_eq!(seen.accepts.load(Ordering::SeqCst), 0, "the landing never touches the site");

    let again = rig.get("sg-open", None, &format!("/_k2/site/open?code={}", code.code)).await;
    assert!(again.starts_with("HTTP/1.1 401") && again.contains("expired"), "a reused code fails: {again}");

    let expired = db(|c| sv::mint_open_code(c, "sg-open", "/", sv::USER_OWNER_TOKEN)).unwrap();
    db(|c| c.execute("UPDATE site_open_codes SET expires_at = unixepoch() - 1", []).unwrap());
    let r = rig.get("sg-open", None, &format!("/_k2/site/open?code={}", expired.code)).await;
    assert!(r.contains("expired"), "an expired code fails: {r}");

    // The site is reached, with K2's cookie gone and the site's own kept.
    let lines = format!("Cookie: theme=dark; {cookie}; sid=1\r\n");
    let ok = rig.ask("sg-open", &lines, "GET /docs").await;
    assert!(ok.contains("200 OK") && ok.ends_with("SITE"), "{ok}");
    let seen_head = seen.requests.lock().unwrap().last().cloned().unwrap();
    assert!(seen_head.contains("Cookie: theme=dark; sid=1\r\n"), "{seen_head}");
    assert!(!seen_head.contains("k2_site"), "the site never sees K2's session: {seen_head}");

    // A session is this label's only.
    db(|c| sv::set_private(c, "sg-open-other", "o")).unwrap();
    let (port2, seen2) = spawn_site().await;
    let mut targets = HashMap::new();
    targets.insert("sg-open".to_string(), format!("127.0.0.1:{port}"));
    targets.insert("sg-open-other".to_string(), format!("127.0.0.1:{port2}"));
    subdomains::store(SubdomainMap { primary: PRIMARY.into(), targets });
    assert!(rig.get("sg-open-other", Some(&cookie), "/").await.starts_with("HTTP/1.1 401"));
    assert_eq!(seen2.accepts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_code_for_another_label_does_nothing_here() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-code-a", port)]).await;
    let code = db(|c| sv::mint_open_code(c, "sg-code-b", "/", sv::USER_OWNER_TOKEN)).unwrap();
    let r = rig.get("sg-code-a", None, &format!("/_k2/site/open?code={}", code.code)).await;
    assert!(r.contains("expired"), "{r}");
    assert_eq!(seen.accepts.load(Ordering::SeqCst), 0);
    assert!(db(|c| sv::redeem_open_code(c, "sg-code-b", &code.code)).unwrap().is_some(), "still unspent for its own label");
}

#[tokio::test]
async fn a_demoted_admin_loses_access_and_a_member_never_had_it() {
    let (port, _seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-roles", port)]).await;
    k2_core::connect_users::add_user("sg-adm", "correct-horse-battery").unwrap();
    k2_core::connect_users::set_role("sg-adm", k2_core::connect_users::Role::Admin).unwrap();
    let cookie = rig.sign_in("sg-roles", "sg-adm").await;
    assert!(rig.get("sg-roles", Some(&cookie), "/").await.ends_with("SITE"));

    // A live keep-alive connection, and a raw socket, for the same session.
    let mut live = rig.connect("sg-roles").await;
    let h = format!("GET / HTTP/1.1\r\nHost: {}\r\nCookie: {cookie}\r\n\r\n", rig.host("sg-roles"));
    live.write_all(h.as_bytes()).await.unwrap();
    assert!(read_head(&mut live).await.contains("200 OK"));
    let mut ws = rig.connect("sg-roles").await;
    let h = format!("GET /hmr HTTP/1.1\r\nHost: {}\r\nCookie: {cookie}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n", rig.host("sg-roles"));
    ws.write_all(h.as_bytes()).await.unwrap();
    assert!(read_head(&mut ws).await.contains("101"));

    k2_core::connect_users::set_role("sg-adm", k2_core::connect_users::Role::Member).unwrap();
    assert!(rig.get("sg-roles", Some(&cookie), "/").await.starts_with("HTTP/1.1 401"), "a new connection at once");
    assert_cut(&mut ws).await;
    assert_cut(&mut live).await;

    // A code a Member holds opens nothing.
    let code = db(|c| sv::mint_open_code(c, "sg-roles", "/", "sg-adm")).unwrap();
    let r = rig.get("sg-roles", None, &format!("/_k2/site/open?code={}", code.code)).await;
    assert!(r.contains("expired"), "{r}");
}

#[tokio::test]
async fn a_removed_user_and_a_revoked_session_are_out() {
    let (port, _seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-gone", port)]).await;
    k2_core::connect_users::add_user("sg-tmp", "correct-horse-battery").unwrap();
    k2_core::connect_users::set_role("sg-tmp", k2_core::connect_users::Role::Admin).unwrap();
    let cookie = rig.sign_in("sg-gone", "sg-tmp").await;
    assert!(rig.get("sg-gone", Some(&cookie), "/").await.ends_with("SITE"));
    k2_core::connect_users::remove_user("sg-tmp").unwrap();
    assert!(rig.get("sg-gone", Some(&cookie), "/").await.starts_with("HTTP/1.1 401"));

    let cookie = rig.sign_in("sg-gone", sv::USER_OWNER_TOKEN).await;
    assert!(rig.get("sg-gone", Some(&cookie), "/").await.ends_with("SITE"));
    db(|c| sv::revoke_sessions(c, "sg-gone")).unwrap();
    assert!(rig.get("sg-gone", Some(&cookie), "/").await.starts_with("HTTP/1.1 401"), "--revoke-all ends it");
}

#[tokio::test]
async fn every_request_on_a_keep_alive_connection_passes_the_gate() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-ka", port)]).await;
    let cookie = rig.sign_in("sg-ka", sv::USER_OWNER_TOKEN).await;
    let mut c = rig.connect("sg-ka").await;
    let host = rig.host("sg-ka");
    c.write_all(format!("GET /1 HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\n\r\n").as_bytes()).await.unwrap();
    assert!(read_head(&mut c).await.contains("200 OK"));
    let mut b = [0u8; 4];
    c.read_exact(&mut b).await.unwrap();
    assert_eq!(seen.requests.lock().unwrap().len(), 1);

    // Same connection, no cookie: refused, connection over, never forwarded.
    c.write_all(format!("GET /steal HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes()).await.unwrap();
    let r = read_all(&mut c).await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    assert_eq!(seen.requests.lock().unwrap().len(), 1, "the second request never reached the site");

    // Pipelined behind a good one: the same.
    let mut c = rig.connect("sg-ka").await;
    c.write_all(format!("GET /a HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\n\r\nGET /b HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes()).await.unwrap();
    let r = read_all(&mut c).await;
    assert!(r.contains("200 OK") && r.contains("401 Unauthorized"), "{r}");
    let heads = seen.requests.lock().unwrap().clone();
    assert!(!heads.iter().any(|h| h.starts_with("GET /b")), "{heads:?}");
}

/// An App row whose stored front port K2 doesn't hold (Apps off: no front is
/// opened at boot) lends its "own logins" to nothing. A private site that sits
/// on that port is still behind the gate: an agent can't skip private-by-default
/// by binding a stale App front port. Before 0.46.7's fix the site answered.
#[tokio::test]
async fn a_stale_app_front_port_does_not_open_a_private_site() {
    let (port, seen) = spawn_site().await;
    db(|c| {
        c.execute(
            "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) VALUES ('sg-stale', 'p', 'sg-stale-app', '(app)', '/t', ?1, 'tunnel', 'running')",
            params![i64::from(port)],
        )
        .unwrap();
        insert_app(c, "sg-stale-app", "sg-stale", "seed", "guarded", i64::from(port));
    });
    // The row goes when the test ends, pass or fail: once this port is let go
    // it must not be a stale row for another test.
    struct Rows;
    impl Drop for Rows {
        fn drop(&mut self) {
            db(|c| {
                c.execute("DELETE FROM apps WHERE app_id = 'sg-stale-app'", []).unwrap();
                c.execute("DELETE FROM published_services WHERE id = 'sg-stale'", []).unwrap();
            });
        }
    }
    let _rows = Rows;
    let rig = Rig::new(&[("sg-stale-site", port)]).await;
    assert!(!k2_core::deploy::enabled(), "Apps are off: K2 opened no front");
    assert!(!crate::apps::router::front_is("sg-stale-app", port));

    let r = rig.get("sg-stale-site", None, "/").await;
    assert!(r.starts_with("HTTP/1.1 401"), "the gate first, not the site: {r}");
    assert_eq!(seen.requests.lock().unwrap().len(), 0, "nothing reached the site without a session");
    let cookie = rig.sign_in("sg-stale-site", sv::USER_OWNER_TOKEN).await;
    let ok = rig.get("sg-stale-site", Some(&cookie), "/").await;
    assert!(ok.ends_with("SITE"), "with the owner's session it opens: {ok}");
}

/// The words a visitor who isn't let in must get, in every form: what the
/// site is, who may open it, how they do, what an agent does instead, and
/// the one other private option. Never "public", no owner, no port.
fn assert_private_words(body: &str, label: &str, server: Option<&str>) {
    let p = k2_core::brand::PRODUCT_NAME;
    let c = k2_core::brand::CLI_NAME;
    assert!(body.contains("This site is private."), "{body}");
    match server {
        Some(s) => assert!(body.contains(&format!("It's private on {s}: only its owner and Admins can open it.")), "{body}"),
        None => assert!(body.contains("Only its owner and Admins can open it.") && !body.contains("private on"), "{body}"),
    }
    assert!(body.contains(&format!("If that's you, open it from {p}: Published → Open, or run ")), "{body}");
    assert!(body.contains(&format!("{c} publish open {label}")), "{body}");
    assert!(body.contains("If you're an agent, test it on the server at its local address ("), "{body}");
    assert!(body.contains(&format!("{c} publish run")), "{body}");
    assert!(body.contains("or ask your person to open it for you."), "{body}");
    assert!(body.contains("its owner can give it a PIN instead ("), "{body}");
    assert!(body.contains(&format!("{c} publish visibility {label} pin")), "{body}");
    assert!(!body.to_ascii_lowercase().contains("public"), "never suggests public: {body}");
    assert!(!body.contains("127.0.0.1") && !body.contains("localhost") && !body.contains(" port"), "no port: {body}");
}

#[test]
fn the_private_answer_says_what_to_do_in_every_form() {
    let server = Some("rosson.k2.dev");
    let html = String::from_utf8(pages::private_page("docs", server, None, pages::Answer::Html, false, false)).unwrap();
    assert!(html.starts_with("HTTP/1.1 401 Unauthorized\r\nContent-Type: text/html; charset=utf-8\r\n"), "{html}");
    assert_private_words(&html.replace("<code>", "").replace("</code>", "").replace("&#39;", "'"), "docs", server);

    let text = String::from_utf8(pages::private_page("docs", server, None, pages::Answer::Text, false, false)).unwrap();
    assert!(text.starts_with("HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain; charset=utf-8\r\n"), "{text}");
    let (_, body) = text.split_once("\r\n\r\n").expect("a head and a body");
    assert!(body.starts_with("This site is private.\nIt's private on rosson.k2.dev"), "{body}");
    assert!(!body.contains('<'), "plain text, no markup: {body}");
    assert_private_words(body, "docs", server);

    let json = String::from_utf8(pages::private_page("docs", None, None, pages::Answer::Json, false, false)).unwrap();
    assert!(json.starts_with("HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\n"), "{json}");
    let (_, body) = json.split_once("\r\n\r\n").expect("a head and a body");
    let v: serde_json::Value = serde_json::from_str(body).expect("JSON");
    assert_eq!(v["error"], "site_private", "{v}");
    assert_private_words(v["message"].as_str().expect("message"), "docs", None);

    // HEAD: the head only.
    let head = String::from_utf8(pages::private_page("docs", server, None, pages::Answer::Text, false, true)).unwrap();
    assert!(head.ends_with("\r\n\r\n"), "{head}");
}

/// 0.46.20: with this server's web client sign-in (built from config), the
/// page offers it, and the other forms name it. It carries the site's label
/// only, and the button's text is escaped.
#[test]
fn the_private_answer_offers_the_servers_sign_in_when_there_is_one() {
    let url = "https://rosson.app.k2.dev/?open=docs";
    let html = String::from_utf8(pages::private_page("docs", Some("rosson.k2.dev"), Some(url), pages::Answer::Html, false, false)).unwrap();
    assert!(
        html.contains("<p>It&#39;s private on rosson.k2.dev: only its owner and Admins can open it.</p><p><a class=\"b\" href=\"https://rosson.app.k2.dev/?open=docs\">Sign in to rosson.k2.dev</a></p>"),
        "the button comes right after who may open it: {html}"
    );
    assert_private_words(&html.replace("<code>", "").replace("</code>", "").replace("&#39;", "'"), "docs", Some("rosson.k2.dev"));
    // Without a server name, still a button, escaped attribute and text.
    let odd = String::from_utf8(pages::private_page("docs", None, Some("https://x/?open=docs\"><script>"), pages::Answer::Html, false, false)).unwrap();
    assert!(odd.contains("href=\"https://x/?open=docs&quot;&gt;&lt;script&gt;\">Sign in to this server</a>"), "{odd}");
    assert!(!odd.contains("<script>"), "{odd}");

    let text = String::from_utf8(pages::private_page("docs", Some("rosson.k2.dev"), Some(url), pages::Answer::Text, false, false)).unwrap();
    assert!(text.contains(&format!("\nIf that's you, sign in here and it opens: {url}\n")), "{text}");
    let json = String::from_utf8(pages::private_page("docs", None, Some(url), pages::Answer::Json, false, false)).unwrap();
    let v: serde_json::Value = serde_json::from_str(json.split_once("\r\n\r\n").expect("body").1).expect("JSON");
    assert!(v["message"].as_str().expect("message").contains(&format!("sign in here and it opens: {url}")), "{v}");

    // No sign-in: no button, no line.
    let none = String::from_utf8(pages::private_page("docs", Some("rosson.k2.dev"), None, pages::Answer::Html, false, false)).unwrap();
    assert!(!none.contains("Sign in to") && !none.contains("?open="), "{none}");
}

#[test]
fn the_server_is_named_only_from_the_sites_own_address() {
    assert_eq!(server_of("docs.rosson.k2.dev", "docs").as_deref(), Some("rosson.k2.dev"));
    assert_eq!(server_of("docs.rosson.k2.dev:443", "docs").as_deref(), Some("rosson.k2.dev"));
    assert_eq!(server_of("shop.example.com", "docs"), None, "a custom domain names no server");
    assert_eq!(server_of("docsx.rosson.k2.dev", "docs"), None);
    assert_eq!(server_of("docs.", "docs"), None);
    assert_eq!(server_of("docs.ev<il>.com", "docs"), None, "only host characters");
}

#[tokio::test]
async fn a_private_sites_visitor_gets_a_page_json_or_text() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-words", port)]).await;
    let server = k2_core::hosts::box_host(PRIMARY);
    let body_of = |r: &str| r.split_once("\r\n\r\n").expect("a head and a body").1.to_string();

    let page = rig.ask("sg-words", "Sec-Fetch-Dest: document\r\nAccept: text/html\r\n", "GET /secret").await;
    assert!(page.starts_with("HTTP/1.1 401") && page.contains("Content-Type: text/html"), "{page}");
    assert_private_words(&body_of(&page).replace("<code>", "").replace("</code>", "").replace("&#39;", "'"), "sg-words", Some(&server));

    let json = rig.ask("sg-words", "Accept: application/json\r\n", "GET /api/x").await;
    assert!(json.starts_with("HTTP/1.1 401") && json.contains("Content-Type: application/json"), "{json}");
    let v: serde_json::Value = serde_json::from_str(&body_of(&json)).expect("JSON");
    assert_eq!(v["error"], "site_private");
    assert_private_words(v["message"].as_str().expect("message"), "sg-words", Some(&server));

    let curl = rig.ask("sg-words", "Accept: */*\r\n", "GET /").await;
    assert!(curl.starts_with("HTTP/1.1 401") && curl.contains("Content-Type: text/plain"), "{curl}");
    assert_private_words(&body_of(&curl), "sg-words", Some(&server));

    assert_eq!(seen.accepts.load(Ordering::SeqCst), 0, "nothing reached the site");
}

#[test]
fn the_private_page_is_pinned() {
    let got = String::from_utf8(pages::private_page("docs", Some("rosson.k2.dev"), None, pages::Answer::Html, false, false)).unwrap();
    let body = private_body();
    let want = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nX-Robots-Tag: noindex\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'\r\nContent-Length: {len}\r\nContent-Security-Policy: frame-ancestors 'self'\r\nX-Frame-Options: SAMEORIGIN\r\nConnection: close\r\n\r\n{body}",
        len = body.len(),
    );
    assert_eq!(got, want);
    assert!(!got.contains("http://") && !got.contains("https://") && !got.contains("src="), "it loads nothing external");
    assert!(!got.to_ascii_lowercase().contains("<form"), "no form on a private site");
    assert!(!got.contains(env!("CARGO_PKG_VERSION")), "no K2 version");
}

const PRIVATE_BODY: &str = concat!(
    "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Private site</title><style>",
    "body{font:16px/1.5 system-ui,sans-serif;margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#111;color:#eee;padding:16px;box-sizing:border-box}main{max-width:26rem}h1{font-size:1.25rem;margin:0 0 .5rem}p{margin:.5rem 0}code{background:#222;padding:.1rem .3rem;border-radius:3px}input{font:inherit;padding:.5rem;width:100%;box-sizing:border-box;margin:.5rem 0;background:#222;color:#eee;border:1px solid #555;border-radius:4px}button,a.b{font:inherit;padding:.5rem 1rem;background:#eee;color:#111;border:0;border-radius:4px;text-decoration:none;display:inline-block}.e{color:#f99}",
    "</style></head><body><main><h1>This site is private.</h1>",
    "<p>It&#39;s private on rosson.k2.dev: only its owner and Admins can open it.</p>",
    "<p>If that&#39;s you, open it from K2: Published → Open, or run <code>k2 publish open docs</code>.</p>",
    "<p>If you&#39;re an agent, test it on the server at its local address (<code>k2 publish run</code> prints it), or ask your person to open it for you.</p>",
    "<p>To let people in without signing in, its owner can give it a PIN instead (<code>k2 publish visibility docs pin</code>).</p>",
    "</main></body></html>\n"
);

/// [`PRIVATE_BODY`] in this build's names: the page names the brand's
/// product and command (byte for byte the same in brand k2).
fn private_body() -> String {
    use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
    PRIVATE_BODY
        .replace("open it from K2:", &format!("open it from {PRODUCT_NAME}:"))
        .replace("<code>k2 publish", &format!("<code>{CLI_NAME} publish"))
}

// ── PIN ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn pin_page_first_then_the_right_pin_opens_the_site() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-pin", port)]).await;
    set_pin("sg-pin", "hunter22");

    let r = rig.get("sg-pin", None, "/app?x=1").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    assert!(r.contains("needs a PIN") && r.contains("action=\"/_k2/site/pin\"") && r.contains("value=\"/app?x=1\""), "{r}");
    assert!(!r.contains("http://") && !r.contains("src="), "the PIN page loads nothing: {r}");

    let origin = format!("https://{}", rig.host("sg-pin"));
    let wrong = rig.post_pin("sg-pin", Some(&origin), "pin=nothunter&next=%2Fapp").await;
    assert!(wrong.starts_with("HTTP/1.1 401") && wrong.contains("That PIN isn&#39;t right.") && !wrong.contains("nothunter"), "{wrong}");

    let right = rig.post_pin("sg-pin", Some(&origin), "pin=hunter22&next=%2Fapp%3Fx%3D1").await;
    assert!(right.starts_with("HTTP/1.1 303"), "{right}");
    assert!(right.contains("Location: /app?x=1\r\n"), "{right}");
    assert_eq!(seen.accepts.load(Ordering::SeqCst), 0, "nothing reached the site yet");
    let cookie = cookie_of(&right, sv::COOKIE_PIN);
    assert!(right.contains(&format!("Max-Age={}", 7 * 86_400)), "seven days by default: {right}");

    let ok = rig.get("sg-pin", Some(&cookie), "/app").await;
    assert!(ok.ends_with("SITE"), "{ok}");
    let head = seen.requests.lock().unwrap().last().cloned().unwrap();
    assert!(!head.contains("k2_pin"), "{head}");

    // `next` can't send anyone elsewhere.
    let r = rig.post_pin("sg-pin", Some(&origin), "pin=hunter22&next=%2F%2Fevil.example").await;
    assert!(r.contains("Location: /\r\n"), "{r}");

    // The audit has the label and the outcome, never the PIN.
    let audit = std::fs::read_to_string(k2_core::auth_audit::path()).unwrap();
    assert!(audit.contains("\"site-pin\"") && audit.contains("sg-pin") && audit.contains("wrong"), "{audit}");
    assert!(!audit.contains("hunter22") && !audit.contains("nothunter"), "{audit}");
}

#[tokio::test]
async fn a_wrong_origin_is_refused_before_a_try_is_counted() {
    let (port, _seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-origin", port)]).await;
    set_pin("sg-origin", "hunter22");
    for origin in [Some("https://evil.example"), None, Some("http://sg-origin.rosson.k2.dev")] {
        let r = rig.post_pin("sg-origin", origin, "pin=hunter22").await;
        assert!(r.starts_with("HTTP/1.1 403"), "{origin:?}: {r}");
    }
    let tries: i64 = db(|c| c.query_row("SELECT COUNT(*) FROM site_pin_limits WHERE scope = 'site:sg-origin'", [], |r| r.get(0)).unwrap());
    assert_eq!(tries, 0);
}

/// The referrer policy a browser applies to a form on `page` (an HTTP
/// answer): the last valid token of the last `Referrer-Policy` header, then
/// a `<meta name="referrer">` in the body overrides it (W3C Referrer Policy
/// §4.1 and §5.2). The empty string is "no policy" (the browser default).
fn page_referrer_policy(page: &str) -> String {
    const VALID: &[&str] = &[
        "no-referrer",
        "no-referrer-when-downgrade",
        "same-origin",
        "origin",
        "strict-origin",
        "origin-when-cross-origin",
        "strict-origin-when-cross-origin",
        "unsafe-url",
    ];
    let (head, body) = page.split_once("\r\n\r\n").expect("a whole answer");
    let mut policy = String::new();
    for line in head.lines() {
        let Some((name, value)) = line.split_once(':') else { continue };
        if name.trim().eq_ignore_ascii_case("referrer-policy") {
            for token in value.split(',').map(|t| t.trim().to_ascii_lowercase()) {
                if VALID.contains(&token.as_str()) {
                    policy = token;
                }
            }
        }
    }
    let lower = body.to_ascii_lowercase();
    for tag in lower.split("<meta").skip(1) {
        let tag = tag.split('>').next().unwrap();
        if tag.contains("name=\"referrer\"") {
            let content = tag.split("content=\"").nth(1).expect("a referrer meta has content").split('"').next().unwrap();
            if VALID.contains(&content) {
                policy = content.to_string();
            }
        }
    }
    policy
}

/// The `Origin` a browser sends on a form POST (not CORS) from a page at
/// `from` to `to` under `policy`: Fetch §3.2.5 "serializing a request origin".
fn browser_form_post_origin(policy: &str, from: &str, to: &str) -> String {
    let null = match policy {
        "no-referrer" => true,
        "same-origin" => from != to,
        "no-referrer-when-downgrade" | "strict-origin" | "strict-origin-when-cross-origin" | "" => {
            from.starts_with("https://") && to.starts_with("http://")
        }
        _ => false,
    };
    if null { "null".to_string() } else { from.to_string() }
}

/// A user's report (0.46.10): the PIN page sent `Referrer-Policy:
/// no-referrer`, so a browser POSTed its form with `Origin: null` and the
/// handler refused every PIN with a 403. The form is sent the way a browser
/// sends it from the page K2 served: the right PIN gets in, a retry from the
/// wrong-PIN page works too, and a foreign page is still refused.
#[tokio::test]
async fn a_browser_sends_the_pin_pages_form_with_its_real_origin() {
    let (port, _seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-browser", port)]).await;
    set_pin("sg-browser", "hunter22");
    let site = format!("https://{}", rig.host("sg-browser"));

    let page = rig.get("sg-browser", None, "/app").await;
    assert!(page.starts_with("HTTP/1.1 401") && page.contains("action=\"/_k2/site/pin\""), "{page}");
    let policy = page_referrer_policy(&page);
    let origin = browser_form_post_origin(&policy, &site, &site);
    assert_eq!(origin, site, "the PIN page's policy ({policy:?}) keeps the real Origin on its form");

    let wrong = rig.post_pin("sg-browser", Some(&origin), "pin=nothunter&next=%2Fapp").await;
    assert!(wrong.starts_with("HTTP/1.1 401") && wrong.contains("That PIN isn&#39;t right."), "{wrong}");
    let retry = browser_form_post_origin(&page_referrer_policy(&wrong), &site, &site);
    let right = rig.post_pin("sg-browser", Some(&retry), "pin=hunter22&next=%2Fapp").await;
    assert!(right.starts_with("HTTP/1.1 303") && right.contains("Location: /app\r\n"), "{right}");
    assert_eq!(page_referrer_policy(&right), "no-referrer", "the site gets no Referer after the PIN");

    // A foreign page's form, whatever its policy, is still refused, and
    // `Origin: null` (no-referrer, sandboxed frame, data: URL) is not let in.
    for policy in ["", "no-referrer", "unsafe-url", "same-origin"] {
        let origin = browser_form_post_origin(policy, "https://evil.example", &site);
        let r = rig.post_pin("sg-browser", Some(&origin), "pin=hunter22").await;
        assert!(r.starts_with("HTTP/1.1 403"), "{policy:?} → Origin {origin}: {r}");
    }
}

/// The `307` that sends a PIN POST to a new connection: a browser re-sends
/// the POST under the redirect's policy, so it must keep the Origin too.
#[test]
fn the_pin_reconnect_keeps_the_forms_origin() {
    let r = String::from_utf8(pages::reconnect("/_k2/site/pin", false)).unwrap();
    let site = "https://a.rosson.k2.dev";
    assert_eq!(browser_form_post_origin(&page_referrer_policy(&r), site, site), site, "{r}");
}

#[tokio::test]
async fn a_pin_change_or_a_move_to_private_cuts_the_friend() {
    let (port, _seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-friend", port)]).await;
    set_pin("sg-friend", "hunter22");
    let cookie = rig.pin_in("sg-friend", "hunter22").await;
    assert!(rig.get("sg-friend", Some(&cookie), "/").await.ends_with("SITE"));

    // A live hot-reload socket for the friend.
    let mut ws = rig.connect("sg-friend").await;
    let h = format!("GET /hmr HTTP/1.1\r\nHost: {}\r\nCookie: {cookie}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n", rig.host("sg-friend"));
    ws.write_all(h.as_bytes()).await.unwrap();
    assert!(read_head(&mut ws).await.contains("101"));
    ws.write_all(b"ping").await.unwrap();
    let mut b = [0u8; 4];
    ws.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"ping");

    set_pin("sg-friend", "hunter33");
    assert_cut(&mut ws).await;
    let r = rig.get("sg-friend", Some(&cookie), "/").await;
    assert!(r.contains("needs a PIN"), "the old PIN's session is over: {r}");

    let cookie = rig.pin_in("sg-friend", "hunter33").await;
    db(|c| sv::set_private(c, "sg-friend", "o")).unwrap();
    let r = rig.get("sg-friend", Some(&cookie), "/").await;
    assert!(r.contains("This site is private."), "{r}");
}

#[tokio::test]
async fn the_address_limit_locks_only_that_address_and_a_lock_spares_live_sessions() {
    let (port, _seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-limit", port)]).await;
    set_pin("sg-limit", "hunter22");
    let cookie = rig.pin_in("sg-limit", "hunter22").await;

    // The listener's client address is unknown here (no PROXY header), so
    // only the site's limit applies through this door; drive it to its lock.
    let origin = format!("https://{}", rig.host("sg-limit"));
    db(|c| {
        c.execute(
            "INSERT OR REPLACE INTO site_pin_limits (scope, fails, window_start, locked_until) VALUES ('site:sg-limit', 29, unixepoch(), 0)",
            [],
        )
        .unwrap()
    });
    let r = rig.post_pin("sg-limit", Some(&origin), "pin=wrong-one").await;
    assert!(r.starts_with("HTTP/1.1 401"), "the 30th wrong try is still a try: {r}");
    let notices = crate::apps::runtime_notes::captured();
    assert!(
        notices.iter().any(|n| matches!(n, crate::apps::runtime_notes::Captured::Notice { body, .. } if body.contains("sg-limit"))),
        "the owner gets one notice: {notices:?}"
    );

    let r = rig.post_pin("sg-limit", Some(&origin), "pin=hunter22").await;
    assert!(r.starts_with("HTTP/1.1 429") && r.contains("Retry-After: "), "even the right PIN waits now: {r}");
    assert!(rig.get("sg-limit", Some(&cookie), "/").await.ends_with("SITE"), "a lock can't shut out people already in");
}

#[tokio::test]
async fn a_form_too_long_or_chunked_is_refused_unread() {
    let (port, _seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-body", port)]).await;
    set_pin("sg-body", "hunter22");
    let origin = format!("Origin: https://{}\r\n", rig.host("sg-body"));
    let r = rig.ask("sg-body", &format!("{origin}Content-Length: 5000\r\n"), "POST /_k2/site/pin").await;
    assert!(r.starts_with("HTTP/1.1 413"), "{r}");
    let r = rig.ask("sg-body", &format!("{origin}Transfer-Encoding: chunked\r\n"), "POST /_k2/site/pin").await;
    assert!(r.starts_with("HTTP/1.1 400"), "{r}");
}

// ── public ────────────────────────────────────────────────────────────

#[tokio::test]
async fn a_public_label_is_todays_raw_splice_and_a_move_to_private_cuts_it() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-public", port)]).await;
    db(|c| sv::set_public(c, "sg-public", "launch", "o")).unwrap();

    // Raw: a request the parser would refuse still goes through untouched, and
    // `/_k2/site/` is the site's own.
    let r = rig.get("sg-public", None, "/_k2/site/open").await;
    assert!(r.ends_with("SITE"), "{r}");
    let mut c = rig.connect("sg-public").await;
    let raw = format!("GET / HTTP/1.1\r\nHost: {}\r\nX-Forwarded-For: 1.2.3.4\r\nCookie: __Host-k2_site=theirs\r\n\r\n", rig.host("sg-public"));
    c.write_all(raw.as_bytes()).await.unwrap();
    assert!(read_head(&mut c).await.contains("200 OK"));
    let head = seen.requests.lock().unwrap().last().cloned().unwrap();
    assert!(head.contains("X-Forwarded-For: 1.2.3.4") && head.contains("__Host-k2_site=theirs"), "not parsed, not rewritten: {head}");

    // Still open when the site goes private: cut.
    db(|c2| sv::set_private(c2, "sg-public", "o")).unwrap();
    assert_cut(&mut c).await;
    assert!(rig.get("sg-public", None, "/").await.starts_with("HTTP/1.1 401"));
}

/// PA-13 end to end: a database from before 0.46.7, with public sites both in
/// the service table and known only to the routing map. Nothing may change.
#[tokio::test]
async fn an_upgraded_box_keeps_every_site_public_through_the_gate() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-up-svc", port), ("sg-up-cp", port), ("sg-up-new", port)]).await;
    db(|c| {
        // What the migration and the pass leave: the same calls the boot makes.
        c.execute(
            "INSERT OR REPLACE INTO site_visibility_meta (key, value) VALUES ('grandfather', 'pending')",
            [],
        )
        .unwrap();
        c.execute("DELETE FROM site_visibility_meta WHERE key = 'grandfather_primary'", []).unwrap();
        c.execute(
            "INSERT INTO site_visibility (label, mode, set_by, public_reason) VALUES ('sg-up-svc', 'public', 'upgrade', 'public before 0.46.7')",
            [],
        )
        .unwrap();
        sv::settle_grandfather_at_boot(c, PRIMARY).unwrap();
        // A label made after the upgrade, before the first fetch.
        sv::note_new_label(c, "sg-up-new", "create").unwrap();
    });
    // The real path: the routing map goes through the hook before it routes.
    let map = subdomains::current();
    SETTLED.store(false, Ordering::Relaxed);
    on_map(&map, true);

    for label in ["sg-up-svc", "sg-up-cp"] {
        let r = rig.get(label, None, "/").await;
        assert!(r.ends_with("SITE"), "{label} stays public: {r}");
    }
    assert_eq!(seen.accepts.load(Ordering::SeqCst), 2);
    let r = rig.get("sg-up-new", None, "/").await;
    assert!(r.starts_with("HTTP/1.1 401"), "made after the upgrade: private: {r}");
    assert_eq!(seen.accepts.load(Ordering::SeqCst), 2);
    assert_eq!(db(|c| sv::get(c, "sg-up-cp")).unwrap().unwrap().public_reason.as_deref(), Some(sv::REASON_BEFORE));
    assert!(!db(sv::grandfather_pending).unwrap(), "settled by the fetched map");
}

// ── dev ───────────────────────────────────────────────────────────────

static TOUCHES: AtomicU64 = AtomicU64::new(0);
fn count_touch(label: &str) {
    if label.starts_with("sg-dev") {
        TOUCHES.fetch_add(1, Ordering::SeqCst);
    }
}
static WOKEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
fn test_wake(label: &str) -> DevWake {
    WOKEN.lock().unwrap().push(label.to_string());
    match label {
        "sg-dev-starting" => DevWake::Starting,
        "sg-dev-failed" => DevWake::Failed("port never opened".into()),
        _ => DevWake::Up,
    }
}

#[tokio::test]
async fn a_dev_site_says_dev_on_every_answer_and_the_socket_passes_the_gate() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-dev-a", port), ("sg-dev-starting", port), ("sg-dev-failed", port)]).await;
    dev::install(DevHooks { touch: count_touch, wake: test_wake });
    db(|c| {
        for l in ["sg-dev-a", "sg-dev-starting", "sg-dev-failed"] {
            sv::set_dev(c, l, true, None, "o").unwrap();
        }
    });

    // Refused: K2's page says dev, and a refused visitor wakes nothing.
    let woken_before = WOKEN.lock().unwrap().len();
    let touched_before = TOUCHES.load(Ordering::SeqCst);
    let r = rig.ask("sg-dev-a", "Sec-Fetch-Dest: document\r\n", "GET /").await;
    assert!(r.starts_with("HTTP/1.1 401") && r.contains("X-K2-Mode: dev\r\n") && r.contains("<title>Dev server: "), "{r}");
    // A program's request (no page view): the plain answer, still marked dev.
    let r = rig.get("sg-dev-a", None, "/").await;
    assert!(r.starts_with("HTTP/1.1 401") && r.contains("X-K2-Mode: dev\r\n") && r.contains("Content-Type: text/plain"), "{r}");
    assert_eq!(WOKEN.lock().unwrap().len(), woken_before, "a visitor who fails never wakes it");
    assert_eq!(TOUCHES.load(Ordering::SeqCst), touched_before, "nor counts as use");
    assert_eq!(seen.accepts.load(Ordering::SeqCst), 0);

    // In: every response says dev, a 101 too, and the socket counts as use.
    let cookie = rig.sign_in("sg-dev-a", sv::USER_OWNER_TOKEN).await;
    let r = rig.get("sg-dev-a", Some(&cookie), "/").await;
    assert!(r.contains("X-K2-Mode: dev\r\nX-Robots-Tag: noindex\r\n") && r.ends_with("SITE"), "{r}");
    assert!(TOUCHES.load(Ordering::SeqCst) > touched_before);
    assert!(WOKEN.lock().unwrap().iter().any(|l| l == "sg-dev-a"));

    let mut ws = rig.connect("sg-dev-a").await;
    let h = format!("GET /hmr HTTP/1.1\r\nHost: {}\r\nCookie: {cookie}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n", rig.host("sg-dev-a"));
    ws.write_all(h.as_bytes()).await.unwrap();
    let head = read_head(&mut ws).await;
    assert!(head.contains("101") && head.contains("X-K2-Mode: dev\r\n"), "{head}");
    let before = TOUCHES.load(Ordering::SeqCst);
    let mut b = [0u8; 2];
    for _ in 0..6 {
        ws.write_all(b"hi").await.unwrap();
        ws.read_exact(&mut b).await.unwrap();
        tokio::time::sleep(DEV_TOUCH).await;
    }
    assert!(TOUCHES.load(Ordering::SeqCst) > before, "a spliced socket carrying data keeps the site in use");

    // Waking: K2's page, no dial.
    let accepts = seen.accepts.load(Ordering::SeqCst);
    let c2 = rig.sign_in("sg-dev-starting", sv::USER_OWNER_TOKEN).await;
    let r = rig.get("sg-dev-starting", Some(&c2), "/").await;
    assert!(r.starts_with("HTTP/1.1 503") && r.contains("Starting the dev server") && r.contains("X-K2-Mode: dev\r\n") && r.contains("Refresh: 2"), "{r}");
    let c3 = rig.sign_in("sg-dev-failed", sv::USER_OWNER_TOKEN).await;
    let r = rig.get("sg-dev-failed", Some(&c3), "/").await;
    assert!(r.starts_with("HTTP/1.1 502") && !r.contains("port never opened"), "why stays in the log: {r}");
    assert_eq!(seen.accepts.load(Ordering::SeqCst), accepts);
}

#[tokio::test]
async fn the_dev_notice_shows_once_per_pin_session_and_never_for_the_owner() {
    let (port, _seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-dev-notice", port)]).await;
    db(|c| sv::set_dev(c, "sg-dev-notice", true, None, "o")).unwrap();
    set_pin("sg-dev-notice", "hunter22");
    let friend = rig.pin_in("sg-dev-notice", "hunter22").await;
    let page = format!("Cookie: {friend}\r\nSec-Fetch-Dest: document\r\n");

    let r = rig.ask("sg-dev-notice", &page, "GET /app").await;
    assert!(r.starts_with("HTTP/1.1 200") && r.contains("This is a dev server for sg-dev-notice.") && r.contains("/_k2/site/continue?next=/app"), "{r}");
    // A module fetch before Continue isn't a page view.
    let module = format!("Cookie: {friend}\r\nSec-Fetch-Dest: script\r\n");
    assert!(rig.ask("sg-dev-notice", &module, "GET /a.js").await.ends_with("SITE"));

    let r = rig.ask("sg-dev-notice", &page, "GET /_k2/site/continue?next=/app").await;
    assert!(r.starts_with("HTTP/1.1 303") && r.contains("Location: /app\r\n"), "{r}");
    let r = rig.ask("sg-dev-notice", &page, "GET /app").await;
    assert!(r.ends_with("SITE"), "once: {r}");

    let owner = rig.sign_in("sg-dev-notice", sv::USER_OWNER_TOKEN).await;
    let r = rig.ask("sg-dev-notice", &format!("Cookie: {owner}\r\nSec-Fetch-Dest: document\r\n"), "GET /app").await;
    assert!(r.ends_with("SITE"), "the owner in a K2 tab doesn't get it: {r}");
}

#[tokio::test]
async fn public_dev_is_parsed_and_open_and_a_public_sites_k2_paths_are_its_own() {
    let (port, seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-dev-public", port)]).await;
    db(|c| {
        sv::set_public(c, "sg-dev-public", "demo", "o").unwrap();
        sv::set_dev(c, "sg-dev-public", true, None, "o").unwrap();
    });
    let r = rig.get("sg-dev-public", None, "/_k2/site/open").await;
    assert!(r.ends_with("SITE") && r.contains("X-K2-Mode: dev\r\n"), "{r}");
    assert_eq!(seen.accepts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_dead_site_is_k2s_502_only_after_the_gate() {
    // Held for the whole test: a port let go of here was bound by another
    // test's listener under load, and the "dead" site answered (soak
    // 2026-10-31, shuffled seed 9).
    let (_held, dead) = dead_port();
    let rig = Rig::new(&[("sg-dead", dead)]).await;
    assert!(rig.get("sg-dead", None, "/").await.starts_with("HTTP/1.1 401"), "no session: the gate first");
    let cookie = rig.sign_in("sg-dead", sv::USER_OWNER_TOKEN).await;
    assert!(rig.get("sg-dead", Some(&cookie), "/").await.starts_with("HTTP/1.1 502"));
}

// ── doors ─────────────────────────────────────────────────────────────

#[test]
fn a_custom_name_is_a_door_the_gate_does_not_cover() {
    let _home = crate::test_support::TempHome::new();
    db(|c| {
        c.execute(
            "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) VALUES ('sg-3', 'p', 'sg-door', '(app)', '/t', 41003, 'tunnel', 'running')",
            [],
        )
        .unwrap();
        insert_app(c, "sg-door", "sg-3", "folder", "open", 41003);
        c.execute(
            "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) VALUES ('sg-4', 'p', 'sg-door-real', '(app)', '/t', 41004, 'tunnel', 'running')",
            [],
        )
        .unwrap();
        insert_app(c, "sg-door-real", "sg-4", "seed", "guarded", 41004);
    });
    // A private folder App: no custom name goes past the gate.
    let why = custom_name_refusal("sg-door", "shop.example.com").expect("private: refused");
    assert!(why.starts_with("visibility_door_unsupported:") && why.contains("shop.example.com"), "{why}");
    // On purpose public: allowed. A real App: never this table's.
    db(|c| sv::set_public(c, "sg-door", "launch", "o")).unwrap();
    assert_eq!(custom_name_refusal("sg-door", "shop.example.com"), None);
    assert_eq!(custom_name_refusal("sg-door-real", "shop.example.com"), None);
    assert_eq!(door_refusal("sg-door"), None, "no custom name yet: the gate covers every door");
}

#[test]
fn e2e_off_refuses_private_and_pin() {
    let _home = crate::test_support::TempHome::new();
    let _e2e = k2_core::test_env::EnvVar::set("K2_E2E", "0");
    let why = door_refusal("anything").expect("E2E off");
    assert!(why.starts_with("visibility_door_unsupported:") && why.contains("E2E"), "{why}");
}

/// `--skin` service rows this test made; removed when it ends, pass or fail
/// (the test database is shared, and a stray skin row on a port another
/// test binds would change what that test's site sees).
struct SkinRows(String);

impl Drop for SkinRows {
    fn drop(&mut self) {
        let ws = self.0.clone();
        let _ = db(|c| c.execute("DELETE FROM published_services WHERE project_id = ?1", params![ws]));
    }
}

/// Every value of header `name` in one request head.
fn head_values(head: &str, name: &str) -> Vec<String> {
    head.lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .filter(|(n, _)| n.trim().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim().to_string())
        .collect()
}

/// 0.46.20: a `--skin` site's browser helper is reached only through the
/// tunnel, which ended the visitor's TLS, so K2 owns `X-Forwarded-Proto`:
/// the helper sees exactly `https`, whatever the visitor sent, and none of
/// the visitor's host, SSL, port, prefix or address claims, on the public
/// splice and through the gate alike. Any other nested site keeps
/// today's bytes (its raw splice passes the visitor's header as sent).
#[tokio::test]
async fn a_skin_sites_helper_sees_k2s_own_forwarded_proto() {
    let (skin_port, skin_seen) = spawn_site().await;
    let (plain_port, plain_seen) = spawn_site().await;
    let (private_port, private_seen) = spawn_site().await;
    let rig = Rig::new(&[("sg-skin", skin_port), ("sg-plain", plain_port), ("sg-skin-private", private_port)]).await;
    let ws = format!("ws-skin-{}", uuid::Uuid::new_v4().simple());
    let _rows = SkinRows(ws.clone());
    db(|c| {
        c.execute("INSERT OR REPLACE INTO projects (id, path, name) VALUES (?1, ?2, ?3)", params![ws, format!("/tmp/{ws}"), ws]).unwrap();
        for (label, port) in [("sg-skin", skin_port), ("sg-skin-private", private_port)] {
            k2_core::published_services::insert(c, &ws, label, "skin", &format!("/tmp/{ws}"), port, "tunnel", "running", k2_core::published_services::KIND_SKIN, "").unwrap();
        }
        sv::set_public(c, "sg-skin", "launch", "o").unwrap();
        sv::set_public(c, "sg-plain", "launch", "o").unwrap();
    });
    let sent = "X-Forwarded-Proto: http\r\nForwarded: for=6.6.6.6;proto=http\r\nX-Forwarded-For: 6.6.6.6\r\n\
                X-Forwarded-Host: evil.example\r\nX-Forwarded-Ssl: off\r\nX-Forwarded-Port: 80\r\nX-Forwarded-Prefix: /evil\r\n";
    // None of the visitor's claims about its address, host, SSL, port or
    // path reach the helper (K2 adds only its own scheme and address).
    let none_of_the_visitors = |head: &str| {
        for h in ["forwarded", "x-forwarded-host", "x-forwarded-ssl", "x-forwarded-port", "x-forwarded-prefix"] {
            assert!(head_values(head, h).is_empty(), "{h} reached the helper: {head}");
        }
        assert!(!head.contains("6.6.6.6") && !head.contains("evil"), "{head}");
    };

    // Public: the helper sees K2's https and none of the visitor's copies.
    let r = rig.ask("sg-skin", sent, "GET /skin").await;
    assert!(r.starts_with("HTTP/1.1 200 OK"), "{r}");
    let head = skin_seen.requests.lock().unwrap().last().cloned().expect("the helper got the request");
    assert_eq!(head_values(&head, "x-forwarded-proto"), vec!["https".to_string()], "{head}");
    none_of_the_visitors(&head);

    // Through the gate (a private site, signed in): the same.
    let cookie = rig.sign_in("sg-skin-private", sv::USER_OWNER_TOKEN).await;
    let r = rig.ask("sg-skin-private", &format!("Cookie: {cookie}\r\n{sent}"), "GET /private").await;
    assert!(r.starts_with("HTTP/1.1 200 OK"), "{r}");
    let head = private_seen.requests.lock().unwrap().last().cloned().expect("the helper got the request");
    assert_eq!(head_values(&head, "x-forwarded-proto"), vec!["https".to_string()], "{head}");
    none_of_the_visitors(&head);

    // Any other public nested site: today's raw splice, bytes as sent.
    let r = rig.ask("sg-plain", sent, "GET /plain").await;
    assert!(r.starts_with("HTTP/1.1 200 OK"), "{r}");
    let head = plain_seen.requests.lock().unwrap().last().cloned().expect("the site got the request");
    assert_eq!(head_values(&head, "x-forwarded-proto"), vec!["http".to_string()], "{head}");
}

/// Which loopback targets count as a `--skin` site's helper, and what
/// rewrite each nested target gets.
#[tokio::test]
async fn nested_rewrite_picks_the_door_for_a_skin_helper_only() {
    use crate::client_ip::Mode;
    let _home = crate::test_support::TempHome::new();
    let ws = format!("ws-skin-{}", uuid::Uuid::new_v4().simple());
    let _rows = SkinRows(ws.clone());
    // A port no listener here holds, so no other test's site sits on it.
    let (_hold, port) = dead_port();
    db(|c| {
        c.execute("INSERT OR REPLACE INTO projects (id, path, name) VALUES (?1, ?2, ?3)", params![ws, format!("/tmp/{ws}"), ws]).unwrap();
        k2_core::published_services::insert(c, &ws, "sg-nr-skin", "skin", &format!("/tmp/{ws}"), port, "tunnel", "running", k2_core::published_services::KIND_SKIN, "").unwrap();
    });
    let ip = Some(std::net::IpAddr::from([203, 0, 113, 7]));
    for t in [format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}")] {
        assert_eq!(crate::tunnel_tls_listener::nested_rewrite(&t, false, ip).await, Some(Mode::Door(ip)), "{t}");
        assert_eq!(crate::tunnel_tls_listener::nested_rewrite(&t, true, ip).await, Some(Mode::Door(ip)), "{t}");
    }
    // Not loopback, or not a helper's port: as before.
    assert_eq!(crate::tunnel_tls_listener::nested_rewrite(&format!("10.0.0.5:{port}"), false, ip).await, None);
    let other = if port == 65535 { port - 1 } else { port + 1 };
    assert_eq!(crate::tunnel_tls_listener::nested_rewrite(&format!("127.0.0.1:{other}"), false, ip).await, None);
    assert_eq!(crate::tunnel_tls_listener::nested_rewrite(&format!("127.0.0.1:{other}"), true, ip).await, Some(Mode::Tunnel(ip)));
}
