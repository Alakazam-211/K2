//! The E2E listener's tests for the cert renewer (0.46.2: a failed renewal
//! never takes a valid cert out of service) and for the tunnel
//! certificate's names in the brand's box zone (0.46.19), moved out of
//! `tunnel_tls_listener.rs`'s test module as they were (the size ratchet).

use super::*;

// ── 0.46.2: a failed renewal never takes a valid cert out of service ──

/// A loopback cert broker that answers each request with the next
/// scripted `(status line, body)` (the last one repeats) and counts the
/// requests it served.
struct FakeBroker {
    url: String,
    hits: Arc<std::sync::atomic::AtomicUsize>,
    /// The body of each request served, in order.
    bodies: Arc<std::sync::Mutex<Vec<String>>>,
}

impl FakeBroker {
    fn start(script: Vec<(&'static str, String)>) -> Self {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind fake broker");
        let port = l.local_addr().expect("addr").port();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = bodies.clone();
        std::thread::spawn(move || {
            for sock in l.incoming() {
                let Ok(mut sock) = sock else { return };
                // Read the whole request (headers + Content-Length body).
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = sock.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len = text[..end]
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf).to_string();
                let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
                seen.lock().unwrap_or_else(|p| p.into_inner()).push(body);
                let i = h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (status, body) = script
                    .get(i)
                    .or_else(|| script.last())
                    .cloned()
                    .expect("non-empty script");
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
                let _ = sock.flush();
            }
        });
        Self { url: format!("http://127.0.0.1:{port}/cert"), hits, bodies }
    }

    fn hits(&self) -> usize {
        self.hits.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The request bodies served so far.
    fn bodies(&self) -> Vec<String> {
        self.bodies.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

fn broker_issuance_failed() -> (&'static str, String) {
    (
        "502 Bad Gateway",
        serde_json::json!({
            "error": "issuance_failed",
            "detail": "order did not become ready (status: Invalid)"
        })
        .to_string(),
    )
}

fn broker_ok(cert_pem: &str) -> (&'static str, String) {
    ("200 OK", serde_json::json!({ "cert": cert_pem }).to_string())
}

/// A cert for `sub` signed by the daemon's persisted tunnel key, valid
/// until `days` from today (negative = already expired).
fn cert_signed_by_tunnel_key(sub: &str, days: i64) -> String {
    cert_for_names_signed_by_tunnel_key(k2_core::tunnel::tls::sans_for(sub), days)
}

/// [`cert_signed_by_tunnel_key`] for the DNS names `names`.
fn cert_for_names_signed_by_tunnel_key(names: Vec<String>, days: i64) -> String {
    use chrono::Datelike;
    let kp = k2_core::tunnel::tls::load_or_generate_keypair().expect("tunnel keypair");
    let mut params = rcgen::CertificateParams::new(names).expect("params");
    let ymd = |d: chrono::DateTime<chrono::Utc>| {
        rcgen::date_time_ymd(d.year(), d.month() as u8, d.day() as u8)
    };
    let now = chrono::Utc::now();
    params.not_before = ymd(now - chrono::Duration::days(80));
    params.not_after = ymd(now + chrono::Duration::days(days));
    params.self_signed(&kp).expect("sign").pem()
}

/// TLS-handshake 127.0.0.1:`port` for `sni`, trusting only `trust_pem`,
/// and return the leaf the server presented (DER). Fails loudly when
/// the handshake fails (the served cert is not `trust_pem`).
async fn served_leaf(trust_pem: &str, port: u16, sni: &str) -> Vec<u8> {
    use tokio_rustls::TlsConnector;
    let mut roots = rustls::RootCertStore::empty();
    for item in rustls_pemfile::certs(&mut trust_pem.as_bytes()) {
        roots.add(item.expect("trust pem")).expect("add root");
    }
    let cfg = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    let name = rustls::pki_types::ServerName::try_from(sni.to_string()).expect("sni");
    let tls = TlsConnector::from(Arc::new(cfg))
        .connect(name, tcp)
        .await
        .expect("TLS handshake against the expected cert");
    let (_, conn) = tls.get_ref();
    conn.peer_certificates().expect("peer certs")[0].as_ref().to_vec()
}

fn leaf_der(pem: &str) -> Vec<u8> {
    rustls_pemfile::certs(&mut pem.as_bytes())
        .next()
        .expect("a cert")
        .expect("parse cert")
        .as_ref()
        .to_vec()
}

/// Seed a connectable E2E config for `rosita` and point the broker at
/// `url` (spike hatch off, E2E default on, air-gap off).
fn seed_e2e_config(url: &str) -> Vec<k2_core::test_env::EnvVar> {
    let guards = vec![
        k2_core::test_env::EnvVar::remove("K2_E2E_SELF_SIGNED"),
        k2_core::test_env::EnvVar::remove("K2_E2E"),
        k2_core::test_env::EnvVar::remove("K2_AIRGAP"),
        k2_core::test_env::EnvVar::set(k2_core::tunnel::cert_broker::BROKER_URL_ENV, url),
    ];
    k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
        token: "tok".to_string(),
        subdomain: "rosita".to_string(),
        ..Default::default()
    })
    .expect("seed tunnel.json");
    guards
}

async fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn fast_schedule() -> RenewSchedule {
    RenewSchedule {
        check_every: Duration::from_secs(3600),
        retry_after_failure: vec![Duration::from_millis(50)],
        names_poll: Duration::from_millis(50),
    }
}

#[test]
fn renew_schedule_production_backs_off_to_hourly() {
    let s = RenewSchedule::production();
    assert_eq!(s.check_every, Duration::from_secs(12 * 60 * 60));
    let got: Vec<u64> = (1..=8).map(|n| s.retry_delay(n).as_secs()).collect();
    assert_eq!(got, vec![60, 120, 300, 900, 1800, 3600, 3600, 3600]);
}

/// (a) The 2026-10-19 outage: the installed cert is valid but inside
/// the renewal window and the broker fails. The listener must start on
/// the OLD cert, the renewer must retry on its backoff, and once the
/// broker issues, the new cert is hot-swapped in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn valid_cert_in_window_starts_listener_and_renewal_retries() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    let old = cert_signed_by_tunnel_key("rosita", 10);
    let fresh = cert_signed_by_tunnel_key("rosita", 90);
    k2_core::tunnel::cert_broker::install_cert(&old).expect("install old cert");
    let broker = FakeBroker::start(vec![
        broker_issuance_failed(),
        broker_issuance_failed(),
        broker_ok(&fresh),
    ]);
    let _env = seed_e2e_config(&broker.url);
    retire_any();

    let port = spawn_listener_with(1, "rosita".to_string(), fast_schedule())
        .await
        .expect("a valid cert in the renewal window must start the listener");
    assert_eq!(
        live_renewer_subdomain().as_deref(),
        Some("rosita"),
        "the renewer must run even though the broker is failing"
    );
    // The renewer tries at once, fails twice, then the broker issues.
    wait_for("three broker requests (2 failures, then success)", || broker.hits() >= 3).await;
    wait_for("the renewed cert on disk", || {
        std::fs::read_to_string(k2_core::tunnel::tls::cert_path()).ok().as_deref()
            == Some(fresh.as_str())
    })
    .await;
    // The hot-swap lands right after the install.
    let mut swapped = false;
    for _ in 0..100 {
        let tcp_ok = std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();
        assert!(tcp_ok, "the listener must stay up through the renewal");
        if tokio::time::timeout(
            Duration::from_secs(5),
            served_leaf_or_none(&fresh, port, &k2_core::hosts::box_host("rosita")),
        )
        .await
        .expect("handshake timeout")
            == Some(leaf_der(&fresh))
        {
            swapped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(swapped, "the renewed cert must be hot-swapped into the live listener");
    assert_eq!(broker.hits(), 3, "a fresh cert must not be re-requested");
    retire_any();
}

/// Before the broker recovers, the listener serves the OLD cert.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_cert_is_served_while_renewal_fails() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    let old = cert_signed_by_tunnel_key("rosita", 10);
    k2_core::tunnel::cert_broker::install_cert(&old).expect("install old cert");
    let broker = FakeBroker::start(vec![broker_issuance_failed()]);
    let _env = seed_e2e_config(&broker.url);
    retire_any();

    let port = spawn_listener_with(1, "rosita".to_string(), fast_schedule())
        .await
        .expect("listener starts on the old cert");
    wait_for("at least two renewal attempts (retry scheduled)", || broker.hits() >= 2).await;
    assert_eq!(
        served_leaf(&old, port, &k2_core::hosts::box_host("rosita")).await,
        leaf_der(&old),
        "the still-valid old cert must keep serving while renewal fails"
    );
    assert_eq!(live_renewer_subdomain().as_deref(), Some("rosita"));
    retire_any();
}

/// Multi-zone A8: while the provider has released the names (switch
/// on), the renewer asks the broker for nothing, even with the cert in
/// its renewal window. The cert on disk stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn released_names_get_no_renewal() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    let broker = FakeBroker::start(vec![broker_issuance_failed()]);
    let _env = seed_e2e_config(&broker.url);
    let _on = k2_core::test_env::EnvVar::set(k2_core::tunnel::names::MODE_ENV, "on");
    k2_core::tunnel::names::reset_for_test();
    let cfg = k2_core::tunnel::config::load().expect("load");
    // The label the helper seeded: the cert, the listener and the
    // config agree whatever it is.
    let label = cfg.subdomain.clone();
    assert!(!label.is_empty(), "the helper seeds a label");
    let old = cert_signed_by_tunnel_key(&label, 10);
    k2_core::tunnel::cert_broker::install_cert(&old).expect("install old cert");
    let none = r#"{"names":[],"namesVersion":3,"namesStatus":"none"}"#;
    assert_eq!(
        k2_core::tunnel::names::apply_json_for_test(none, &cfg),
        k2_core::tunnel::names::ApplyOutcome::Replaced
    );
    assert!(k2_core::tunnel::names_release::released(&cfg));
    retire_any();

    spawn_listener_with(1, label, fast_schedule())
        .await
        .expect("the listener starts on the old cert");
    // Unreleased, the renewer would have asked at least twice by now
    // (it asks at once, then every 50 ms: old_cert_is_served_while_renewal_fails).
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(broker.hits(), 0, "released names must get no certificate");
    assert_eq!(
        std::fs::read_to_string(k2_core::tunnel::tls::cert_path()).expect("cert kept"),
        old,
        "the cert on disk stays"
    );
    retire_any();
    k2_core::tunnel::names::reset_for_test();
}

/// (b) Expired cert + broker failure: nothing to serve, so no start;
/// the auto-start retry driver (the production one, with short waits)
/// keeps trying through the real ensure path until the broker issues,
/// then the listener starts on the new cert.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_cert_no_start_then_retry_starts_when_broker_recovers() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    let expired = cert_signed_by_tunnel_key("rosita", -2);
    let fresh = cert_signed_by_tunnel_key("rosita", 90);
    k2_core::tunnel::cert_broker::install_cert(&expired).expect("install expired cert");
    let broker = FakeBroker::start(vec![
        broker_issuance_failed(),
        broker_issuance_failed(),
        broker_ok(&fresh),
    ]);
    let _env = seed_e2e_config(&broker.url);
    retire_any();

    let handle = tokio::runtime::Handle::current();
    let attempt = || {
        let handle = handle.clone();
        async move {
            tokio::task::spawn_blocking(move || ensure_spawned_blocking(handle, 1))
                .await
                .expect("ensure task")
                .map(|p| format!("listener on {p}"))
        }
    };
    let steps = [Duration::from_millis(20)];
    let outcome = crate::tunnel_autostart::retry_until_started(&steps, attempt, || {
        crate::tunnel_autostart::Gate::Go
    })
    .await;
    let crate::tunnel_autostart::RetryOutcome::Started { attempts, .. } = outcome else {
        panic!("expected the retry to start the listener, got {outcome:?}");
    };
    assert_eq!(attempts, 3, "two failed starts (no usable cert), then success");
    assert_eq!(broker.hits(), 3);
    let (port, sub) = live_listener().expect("listener recorded");
    assert_eq!(sub, "rosita");
    assert_eq!(
        served_leaf(&fresh, port, &k2_core::hosts::box_host("rosita")).await,
        leaf_der(&fresh),
        "the listener must serve the newly issued cert"
    );
    retire_any();
}

/// The first failed attempt in (b) really is "no start": an expired
/// cert with a failing broker returns an error and records nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_cert_and_broker_failure_does_not_start() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    let expired = cert_signed_by_tunnel_key("rosita", -2);
    k2_core::tunnel::cert_broker::install_cert(&expired).expect("install expired cert");
    let broker = FakeBroker::start(vec![broker_issuance_failed()]);
    let _env = seed_e2e_config(&broker.url);
    retire_any();

    let err = spawn_listener_with(1, "rosita".to_string(), fast_schedule())
        .await
        .expect_err("an expired cert must not be served");
    assert!(err.contains("issuance_failed"), "expected the broker error, got: {err}");
    assert!(live_listener().is_none(), "no listener may be recorded");
    assert_eq!(broker.hits(), 1);
}

// ── 0.46.19: the tunnel certificate's names are the brand's box zone ──
//
// The K5 rehearsal (brand k5, label k5rh, zone k5.dev) logged "cert
// auto-renewal started for k5rh.k2.dev": the renewer's lines spelled
// the zone out. These hold in every brand (`brand_rule_`, run by
// scripts/brand/k5-build.sh and xy-build.sh under K2_BRAND_DIR).

/// The other of our two zones: a box of this brand must never take a
/// certificate for its label there.
fn other_zone() -> &'static str {
    if k2_core::hosts::ZONE == "k2.dev" { "k5.dev" } else { "k2.dev" }
}

/// The CN and the DNS SANs of the PEM CSR `csr`.
fn csr_names(csr: &str) -> (Vec<String>, Vec<String>) {
    use x509_parser::certification_request::X509CertificationRequest;
    use x509_parser::extensions::{GeneralName, ParsedExtension};
    use x509_parser::prelude::FromDer;
    let (_, pem) = x509_parser::pem::parse_x509_pem(csr.as_bytes()).expect("a PEM CSR");
    let (_, req) = X509CertificationRequest::from_der(&pem.contents).expect("a CSR");
    let cns = req
        .certification_request_info
        .subject
        .iter_common_name()
        .map(|cn| cn.as_str().expect("a text CN").to_string())
        .collect();
    let mut sans = Vec::new();
    for ext in req.requested_extensions().expect("requested extensions") {
        if let ParsedExtension::SubjectAlternativeName(san) = ext {
            for g in &san.general_names {
                match g {
                    GeneralName::DNSName(n) => sans.push(n.to_string()),
                    other => panic!("a SAN that isn't a DNS name: {other:?}"),
                }
            }
        }
    }
    (cns, sans)
}

/// The names the renewer renews and logs are `<label>.<box zone>` and
/// `*.<label>.<box zone>`: k5.dev in brand k5 (never k2.dev), k2.dev in
/// brand k2 (its log line byte for byte as before), the partner's own
/// zone in brand xy.
#[test]
fn brand_rule_the_tunnel_cert_renewer_names_the_brand_s_box_zone() {
    let zone = k2_core::hosts::ZONE;
    let names = tunnel_cert_names("k5rh");
    assert_eq!(names, [format!("k5rh.{zone}"), format!("*.k5rh.{zone}")]);
    assert_eq!(tunnel_cert_host("k5rh"), format!("k5rh.{zone}"));
    assert_eq!(tunnel_cert_host(" k5rh "), format!("k5rh.{zone}"), "the label is trimmed, as the CSR's is");
    let line = renewal_started_line("k5rh", &RenewSchedule::production());
    assert!(line.contains(&format!("started for k5rh.{zone} (")), "{line}");
    assert!(!line.contains(&format!(".{}", other_zone())), "{line}");
    match k2_core::brand::BRAND_ID {
        "k2" => {
            assert_eq!(names, ["k5rh.k2.dev", "*.k5rh.k2.dev"]);
            assert_eq!(
                line,
                "[daemon/e2e] cert auto-renewal started for k5rh.k2.dev (check now, then every \
                 43200s; renew within 2592000s of expiry)",
                "brand k2's line is the one it always logged"
            );
        }
        "k5" => {
            assert_eq!(names, ["k5rh.k5.dev", "*.k5rh.k5.dev"]);
            assert_eq!(tunnel_cert_host("k5rh"), "k5rh.k5.dev");
            assert!(!line.contains("k2.dev"), "a k5 box's renewer never names k2.dev: {line}");
            assert!(line.contains("started for k5rh.k5.dev ("), "{line}");
        }
        "xy" => {
            assert_eq!(names, ["k5rh.box.desk.example.invalid", "*.k5rh.box.desk.example.invalid"]);
            assert!(!line.contains("k2.dev") && !line.contains("k5.dev"), "{line}");
        }
        _ => {}
    }
    for n in &names {
        assert!(!n.ends_with(&format!(".{}", other_zone())), "{n}");
    }
}

/// End to end: a cert inside the renewal window, the real renewer, a
/// loopback broker. What it asks for is the brand's names: the CSR's CN
/// and SANs `k5rh.<zone>` + `*.k5rh.<zone>`, `zone: k5.dev` on the wire
/// in brand k5 (none in brand k2), and the renewed cert serves
/// `k5rh.<zone>`. A brand with no platform zone (xy) has no legacy
/// renewer at all: its names come from the control plane.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn brand_rule_the_renewer_requests_the_brand_s_box_names() {
    if k2_core::hosts::PLATFORM_ZONE.is_none() {
        assert!(
            k2_core::tunnel::cert_broker::legacy_cert_refusal().is_some(),
            "a brand with no platform zone never asks the legacy certificate path"
        );
        return;
    }
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    let old = cert_signed_by_tunnel_key("k5rh", 10);
    let fresh = cert_signed_by_tunnel_key("k5rh", 90);
    k2_core::tunnel::cert_broker::install_cert(&old).expect("install old cert");
    let broker = FakeBroker::start(vec![broker_ok(&fresh)]);
    let _env = seed_e2e_config(&broker.url);
    k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
        token: "tok".to_string(),
        subdomain: "k5rh".to_string(),
        ..Default::default()
    })
    .expect("seed tunnel.json for k5rh");
    retire_any();

    let port = spawn_listener_with(1, "k5rh".to_string(), fast_schedule())
        .await
        .expect("a valid cert in the window starts the listener");
    assert_eq!(live_renewer_subdomain().as_deref(), Some("k5rh"));
    wait_for("the renewer's broker request", || broker.hits() >= 1).await;
    wait_for("the renewed cert on disk", || {
        std::fs::read_to_string(k2_core::tunnel::tls::cert_path()).ok().as_deref() == Some(fresh.as_str())
    })
    .await;

    let bodies = broker.bodies();
    assert_eq!(bodies.len(), 1, "one renewal request: {bodies:?}");
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap_or_else(|e| panic!("{e}: {}", bodies[0]));
    assert_eq!(v["subdomain"], "k5rh");
    match k2_core::tunnel::cert_broker::request_zone() {
        None => assert!(v.get("zone").is_none(), "no zone on the wire: {v}"),
        Some(z) => assert_eq!(v["zone"], z),
    }
    let (cns, sans) = csr_names(v["csr"].as_str().expect("a csr"));
    let zone = k2_core::hosts::ZONE;
    assert_eq!(cns, [format!("k5rh.{zone}")], "the CN is the box's own name");
    assert_eq!(sans, tunnel_cert_names("k5rh"));
    match k2_core::brand::BRAND_ID {
        "k5" => {
            assert_eq!(v["zone"], "k5.dev");
            assert_eq!(cns, ["k5rh.k5.dev"]);
            assert_eq!(sans, ["k5rh.k5.dev", "*.k5rh.k5.dev"]);
            assert!(!bodies[0].contains("k2.dev"), "a k5 box's renewal never names k2.dev: {}", bodies[0]);
        }
        "k2" => assert_eq!(sans, ["k5rh.k2.dev", "*.k5rh.k2.dev"]),
        _ => {}
    }

    // The hot-swapped cert serves the box's own name.
    let host = tunnel_cert_host("k5rh");
    let mut swapped = false;
    for _ in 0..100 {
        if tokio::time::timeout(Duration::from_secs(5), served_leaf_or_none(&fresh, port, &host))
            .await
            .expect("handshake timeout")
            == Some(leaf_der(&fresh))
        {
            swapped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(swapped, "the renewed cert serves {host}");
    assert_eq!(broker.hits(), 1, "a fresh cert is not asked again");
    retire_any();
}

/// The check at the listener's start: a fresh cert for the label in the
/// OTHER of our zones (k5rh.k2.dev on a k5 box, k5rh.k5.dev on a k2
/// box) does not cover the box's names, so it is never served: the
/// broker is asked for the brand's names at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn brand_rule_a_cert_for_the_other_zone_is_never_reused() {
    if k2_core::hosts::PLATFORM_ZONE.is_none() {
        return; // no legacy certificate in a brand that isn't ours (the test above)
    }
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    let other = other_zone();
    let wrong = cert_for_names_signed_by_tunnel_key(vec![format!("k5rh.{other}"), format!("*.k5rh.{other}")], 90);
    let fresh = cert_signed_by_tunnel_key("k5rh", 90);
    assert!(!k2_core::tunnel::cert_broker::cert_covers(&wrong, &tunnel_cert_names("k5rh")));
    assert!(k2_core::tunnel::cert_broker::cert_covers(&fresh, &tunnel_cert_names("k5rh")));
    k2_core::tunnel::cert_broker::install_cert(&wrong).expect("install the other zone's cert");
    let broker = FakeBroker::start(vec![broker_ok(&fresh)]);
    let _env = seed_e2e_config(&broker.url);
    k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
        token: "tok".to_string(),
        subdomain: "k5rh".to_string(),
        ..Default::default()
    })
    .expect("seed tunnel.json for k5rh");
    retire_any();

    let port = spawn_listener_with(1, "k5rh".to_string(), fast_schedule())
        .await
        .expect("the broker issues the brand's names");
    assert_eq!(broker.hits(), 1, "the other zone's cert sent the box to the broker");
    let (_, sans) = csr_names(
        serde_json::from_str::<serde_json::Value>(&broker.bodies()[0]).expect("json")["csr"]
            .as_str()
            .expect("a csr"),
    );
    assert_eq!(sans, tunnel_cert_names("k5rh"));
    assert_eq!(
        served_leaf_or_none(&fresh, port, &tunnel_cert_host("k5rh")).await,
        Some(leaf_der(&fresh)),
        "the box serves its brand's names"
    );
    retire_any();
}

/// A names list that arrives after the listener started, in our OTHER
/// zone (a K5 server that kept K2's name: the first relay refresh writes
/// its list after the boot cert check). The installed cert is months from
/// expiry but no longer covers the box's names, so the renewer asks the
/// broker for the names now held, soon, without a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_names_list_in_the_other_zone_renews_a_fresh_cert_that_no_longer_covers() {
    if k2_core::hosts::PLATFORM_ZONE.is_none() {
        return; // no legacy certificate in a brand that isn't ours
    }
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    // The names this test holds are let go however it ends (a panic too),
    // so the tests after it never see them.
    struct LetNamesGo;
    impl Drop for LetNamesGo {
        fn drop(&mut self) {
            retire_any();
            k2_core::tunnel::names::reset_for_test();
        }
    }
    let _names = LetNamesGo;
    k2_core::tunnel::names::reset_for_test();
    let other = other_zone();
    let held = cert_signed_by_tunnel_key("rosita", 90);
    let in_other = vec![format!("rosita.{other}"), format!("*.rosita.{other}")];
    let renewed = cert_for_names_signed_by_tunnel_key(in_other.clone(), 90);
    k2_core::tunnel::cert_broker::install_cert(&held).expect("install the held cert");
    let broker = FakeBroker::start(vec![broker_ok(&renewed)]);
    let _env = seed_e2e_config(&broker.url);
    retire_any();

    let port = spawn_listener_with(1, "rosita".to_string(), fast_schedule())
        .await
        .expect("a fresh cert for the box's names starts the listener");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(broker.hits(), 0, "a fresh cert that covers the box's names is not renewed");

    let cfg = k2_core::tunnel::config::load().expect("the seeded tunnel.json");
    let body = format!(
        r#"{{"names":[{{"zone":"{other}","fqdn":"rosita.{other}","features":{{"e2e":true}}}}],"primaryZone":"{other}","namesVersion":7,"namesStatus":"ok"}}"#
    );
    assert_eq!(
        k2_core::tunnel::names::apply_json_for_test(&body, &cfg),
        k2_core::tunnel::names::ApplyOutcome::Replaced,
        "the names list arrives"
    );
    assert_eq!(tunnel_cert_names("rosita"), in_other, "the box's names are now in the other zone");

    wait_for("the renewer's request for the names now held", || broker.hits() >= 1).await;
    wait_for("the renewed cert on disk", || {
        std::fs::read_to_string(k2_core::tunnel::tls::cert_path()).ok().as_deref() == Some(renewed.as_str())
    })
    .await;
    let (_, sans) = csr_names(
        serde_json::from_str::<serde_json::Value>(&broker.bodies()[0]).expect("json")["csr"]
            .as_str()
            .expect("a csr"),
    );
    assert_eq!(sans, in_other, "the renewal asks for the names now held");
    let mut swapped = false;
    for _ in 0..100 {
        if tokio::time::timeout(Duration::from_secs(5), served_leaf_or_none(&renewed, port, &in_other[0]))
            .await
            .expect("handshake timeout")
            == Some(leaf_der(&renewed))
        {
            swapped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(swapped, "the renewed cert serves {}", in_other[0]);
    assert_eq!(broker.hits(), 1, "a cert that covers the names is not asked again");
}

async fn served_leaf_or_none(trust_pem: &str, port: u16, sni: &str) -> Option<Vec<u8>> {
    use tokio_rustls::TlsConnector;
    let mut roots = rustls::RootCertStore::empty();
    for item in rustls_pemfile::certs(&mut trust_pem.as_bytes()) {
        roots.add(item.expect("trust pem")).expect("add root");
    }
    let cfg = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    let name = rustls::pki_types::ServerName::try_from(sni.to_string()).expect("sni");
    let tls = TlsConnector::from(Arc::new(cfg)).connect(name, tcp).await.ok()?;
    let (_, conn) = tls.get_ref();
    Some(conn.peer_certificates()?[0].as_ref().to_vec())
}
