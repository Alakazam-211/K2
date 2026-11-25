//! Tests for [`super`]: which certificate each name gets, the owner routes,
//! and the whole export, sign, import and serve path through the real E2E
//! listener. The signer is a test CA made here; no real CA, no key but the
//! ones the test makes.

use super::*;
use k2_core::tunnel::names::NameEntry;
use rcgen::{CertificateParams, DnType, KeyPair};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const P: &str = k2_core::hosts::PRIMARY_ZONE;
const TOKEN: &str = "k2c_zone_test";

/// A test CA that signs CSRs as a broker would: the CSR's names and public
/// key, never a key of its own making for the box.
pub(crate) struct TestCa {
    cert: rcgen::Certificate,
    key: KeyPair,
}

/// The public key a CSR carries, for rcgen to sign over.
struct CsrKey(Vec<u8>);

impl rcgen::PublicKeyData for CsrKey {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }
    fn algorithm(&self) -> &rcgen::SignatureAlgorithm {
        &rcgen::PKCS_ECDSA_P256_SHA256
    }
}

impl TestCa {
    pub(crate) fn new() -> TestCa {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut p = CertificateParams::new(Vec::<String>::new()).unwrap();
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        p.distinguished_name.push(DnType::CommonName, "Acme Test CA");
        TestCa { cert: p.self_signed(&key).unwrap(), key }
    }

    /// The CSR's common name and DNS SANs, and its public key point.
    pub(crate) fn read_csr(csr_pem: &str) -> (String, Vec<String>, Vec<u8>) {
        use x509_parser::prelude::FromDer;
        let der = rustls_pemfile::csr(&mut csr_pem.as_bytes()).expect("csr pem").expect("a csr");
        let (_, req) = x509_parser::certification_request::X509CertificationRequest::from_der(der.as_ref())
            .expect("parse csr");
        let info = &req.certification_request_info;
        let cn = info.subject.iter_common_name().next().expect("a CN").as_str().unwrap().to_string();
        let mut sans = Vec::new();
        for ext in req.requested_extensions().expect("extensions") {
            if let x509_parser::extensions::ParsedExtension::SubjectAlternativeName(s) = ext {
                for n in &s.general_names {
                    if let x509_parser::extensions::GeneralName::DNSName(d) = n {
                        sans.push(d.to_string());
                    }
                }
            }
        }
        (cn, sans, info.subject_pki.subject_public_key.data.to_vec())
    }

    /// Sign `names` over `public_key`: a leaf-first chain.
    pub(crate) fn sign(&self, names: &[String], public_key: Vec<u8>) -> String {
        let leaf = CertificateParams::new(names.to_vec())
            .unwrap()
            .signed_by(&CsrKey(public_key), &self.cert, &self.key)
            .unwrap();
        format!("{}{}", leaf.pem(), self.cert.pem())
    }

    /// Sign a CSR for exactly the names it asks for.
    pub(crate) fn sign_csr(&self, csr_pem: &str) -> String {
        let (_, sans, pk) = Self::read_csr(csr_pem);
        self.sign(&sans, pk)
    }
}

fn entry(zone: &str, fqdn: &str) -> NameEntry {
    NameEntry { zone: zone.into(), fqdn: fqdn.into(), features: vec!["e2e".into()], turn: None }
}

/// The names block for alice with `zones` (`(zone, primary?)`).
fn names_body(zones: &[&str], primary: &str, version: u64) -> String {
    let names: Vec<serde_json::Value> = zones
        .iter()
        .map(|z| serde_json::json!({ "zone": z, "fqdn": format!("alice.{z}"), "features": ["e2e"] }))
        .collect();
    serde_json::json!({ "names": names, "primaryZone": primary, "namesVersion": version, "namesStatus": "ok" })
        .to_string()
}

/// Pair the temp box (tunnel.json with a token) and hold `body` for it.
fn hold(body: &str) {
    let cfg = k2_core::tunnel::config::TunnelConfig {
        token: TOKEN.to_string(),
        subdomain: "alice".to_string(),
        ..Default::default()
    };
    k2_core::tunnel::config::save(&cfg).expect("save tunnel.json");
    let cfg = k2_core::tunnel::config::load().expect("load tunnel.json");
    assert_eq!(names::apply_json_for_test(body, &cfg), names::ApplyOutcome::Replaced);
}

fn post(path: &str, body: serde_json::Value) -> (String, serde_json::Value) {
    let r = handle(path, body.to_string().as_bytes());
    let v = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{path}: {e}: {}", r.body));
    (r.status.to_string(), v)
}

/// Export the zone's CSR through the route, sign it with `ca`, import it
/// through the route. Returns the chain.
pub(crate) fn export_sign_import(ca: &TestCa, zone: &str) -> String {
    let (status, v) = post(CSR_ROUTE, serde_json::json!({ "zone": zone }));
    assert_eq!(status, "200 OK", "{v}");
    let csr = v["csr"].as_str().expect("csr").to_string();
    assert!(!zone_certs::holds_private_key(&v.to_string()), "the CSR answer carries no key");
    let chain = ca.sign_csr(&csr);
    let (status, v) = post(IMPORT_ROUTE, serde_json::json!({ "zone": zone, "chain": chain }));
    assert_eq!(status, "200 OK", "{v}");
    chain
}

/// A certified key for `names` over the box key, signed by `ca`.
fn box_key_cert(ca: &TestCa, names: &[String]) -> (String, Arc<CertifiedKey>) {
    let key = k2_core::tunnel::tls::load_or_generate_keypair().unwrap();
    let chain = ca.sign(names, key.public_key_raw().to_vec());
    let ck = crate::apps::custom_names::certified_key(&chain, &key.serialize_pem()).unwrap();
    (chain, ck)
}

fn serve_for(ca: &TestCa, e: &NameEntry) -> Arc<CertifiedKey> {
    let t = zone_certs::target_of(e);
    let (chain, _) = box_key_cert(ca, &t.names);
    let key = k2_core::tunnel::tls::load_or_generate_keypair().unwrap();
    let checked = zone_certs::check_chain(&t, &chain, &key, k2_core::tunnel::cert_broker::now_unix()).unwrap();
    serve(&t, &chain, &checked, &key.serialize_pem()).unwrap();
    Arc::clone(&served_read()[&t.zone].key)
}

/// Serve a test-CA certificate for the held list's `zone` (switch on),
/// over the box key (other modules' listener tests).
pub(crate) fn serve_listed_for_test(zone: &str) {
    let list = names::current().expect("a held list");
    let e = list.entries.iter().find(|e| e.zone == zone).expect("the zone is listed");
    serve_for(&TestCa::new(), e);
}

fn same(a: Option<Arc<CertifiedKey>>, b: &Arc<CertifiedKey>) -> bool {
    a.is_some_and(|a| Arc::ptr_eq(&a, b))
}

fn three_zones() -> Names {
    Names {
        version: 1,
        primary_zone: "partner.example".into(),
        entries: vec![
            entry("partner.example", "alice.partner.example"),
            entry("globex.example", "alice.globex.example"),
            entry(P, &format!("alice.{P}")),
        ],
    }
}

/// Off or shadow, or no list: the k2.dev certificate for every name, as
/// before, whatever is served here.
#[test]
fn off_shadow_or_no_list_is_the_platform_cert() {
    let _home = crate::test_support::TempHome::new();
    reset_for_test();
    let ca = TestCa::new();
    let n = three_zones();
    let (_, tunnel) = box_key_cert(&ca, &k2_core::tunnel::tls::sans_for("alice"));
    serve_for(&ca, &n.entries[0]);
    for (mode, list) in [(Mode::Off, Some(&n)), (Mode::Shadow, Some(&n)), (Mode::On, None)] {
        for sni in ["alice.partner.example", "x.alice.globex.example", format!("alice.{P}").as_str()] {
            assert!(same(cert_for_in(mode, list, sni, Some(&tunnel)), &tunnel), "{mode:?} {sni}");
        }
    }
    reset_for_test();
}

/// On: each name gets its own zone's certificate (the SNI bite), the
/// k2.dev name the k2.dev one, and a name under a wildcard its zone's.
#[test]
fn on_each_name_gets_its_zones_cert() {
    let _home = crate::test_support::TempHome::new();
    reset_for_test();
    let ca = TestCa::new();
    let n = three_zones();
    let (_, tunnel) = box_key_cert(&ca, &k2_core::tunnel::tls::sans_for("alice"));
    let partner = serve_for(&ca, &n.entries[0]);
    let globex = serve_for(&ca, &n.entries[1]);
    assert!(same(cert_for_in(Mode::On, Some(&n), "alice.partner.example", Some(&tunnel)), &partner));
    assert!(same(cert_for_in(Mode::On, Some(&n), "x.alice.partner.example", Some(&tunnel)), &partner));
    assert!(same(cert_for_in(Mode::On, Some(&n), "alice.globex.example", Some(&tunnel)), &globex));
    assert!(same(cert_for_in(Mode::On, Some(&n), "shop.alice.globex.example", Some(&tunnel)), &globex));
    assert!(same(cert_for_in(Mode::On, Some(&n), &format!("alice.{P}"), Some(&tunnel)), &tunnel));
    assert!(same(cert_for_in(Mode::On, Some(&n), &format!("x.alice.{P}"), Some(&tunnel)), &tunnel));
    // Two labels under the name: no wildcard covers it, so no certificate.
    assert!(cert_for_in(Mode::On, Some(&n), "a.b.alice.partner.example", Some(&tunnel)).is_none());
    reset_for_test();
}

/// On: a zone with no certificate here is dark (never another zone's or
/// the k2.dev one), and a certificate checked for an older name in the
/// zone is not served for the new one.
#[test]
fn a_zone_without_its_cert_is_dark() {
    let _home = crate::test_support::TempHome::new();
    reset_for_test();
    let ca = TestCa::new();
    let n = three_zones();
    let (_, tunnel) = box_key_cert(&ca, &k2_core::tunnel::tls::sans_for("alice"));
    serve_for(&ca, &n.entries[0]);
    assert!(cert_for_in(Mode::On, Some(&n), "alice.globex.example", Some(&tunnel)).is_none());
    let mut renamed = n.clone();
    renamed.entries[0] = entry("partner.example", "alice2.partner.example");
    assert!(cert_for_in(Mode::On, Some(&renamed), "alice2.partner.example", Some(&tunnel)).is_none());
    assert!(stop_serving("partner.example"));
    assert!(cert_for_in(Mode::On, Some(&n), "alice.partner.example", Some(&tunnel)).is_none());
    assert!(!stop_serving("partner.example"));
    reset_for_test();
}

/// The routes refuse by the box's state with 409 and a named code, and
/// export nothing.
#[test]
fn the_routes_refuse_by_state() {
    let _home = crate::test_support::TempHome::new();
    names::reset_for_test();
    reset_for_test();
    // A k2.dev box: the switch is off by default.
    hold(&names_body(&[P, "partner.example"], P, 1));
    let (status, v) = post(CSR_ROUTE, serde_json::json!({ "zone": "partner.example" }));
    assert_eq!((status.as_str(), v["error"]["code"].as_str()), ("409 Conflict", Some("names_switch_off")), "{v}");
    // A partner box: on by itself.
    hold(&names_body(&["partner.example", P], "partner.example", 2));
    for (zone, code) in [(P, "platform_zone"), ("globex.example", "zone_not_listed")] {
        let (status, v) = post(CSR_ROUTE, serde_json::json!({ "zone": zone }));
        assert_eq!((status.as_str(), v["error"]["code"].as_str()), ("409 Conflict", Some(code)), "{zone}: {v}");
    }
    let r = handle(CSR_ROUTE, b"not json");
    assert_eq!(r.status, "400 Bad Request");
    assert!(served_zones().is_empty());
    names::reset_for_test();
}

/// The import route refuses a chain for another key and a chain with a key
/// in it (400, a named code), and serves nothing.
#[test]
fn the_import_route_refuses_bad_chains() {
    let _home = crate::test_support::TempHome::new();
    names::reset_for_test();
    reset_for_test();
    hold(&names_body(&["partner.example"], "partner.example", 1));
    let ca = TestCa::new();
    let names = zone_certs::zone_names(&entry("partner.example", "alice.partner.example"));
    let other = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let foreign = ca.sign(&names, other.public_key_raw().to_vec());
    let (good, _) = box_key_cert(&ca, &names);
    let with_key = format!("{good}{}", other.serialize_pem());
    for (chain, code) in [(foreign, "key_mismatch"), (with_key, "key_in_answer")] {
        let (status, v) = post(IMPORT_ROUTE, serde_json::json!({ "zone": "partner.example", "chain": chain }));
        assert_eq!((status.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some(code)), "{v}");
    }
    assert!(served_zones().is_empty());
    assert_eq!(zone_certs::installed("partner.example"), None);
    names::reset_for_test();
}

/// Connect with `sni` (any certificate accepted) and return the leaf's DNS
/// names, or `None` when the handshake failed.
async fn served_names(port: u16, sni: &str) -> Option<Vec<String>> {
    #[derive(Debug)]
    struct AnyCert;
    impl rustls::client::danger::ServerCertVerifier for AnyCert {
        fn verify_server_cert(
            &self,
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &[rustls::pki_types::CertificateDer<'_>],
            _: &rustls::pki_types::ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms.supported_schemes()
        }
    }
    let cfg = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert))
        .with_no_client_auth();
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let name = rustls::pki_types::ServerName::try_from(sni.to_string()).unwrap();
    let mut tls = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect(name, tcp),
    )
    .await
    .expect("handshake not hung")
    .ok()?;
    let leaf = tls.get_ref().1.peer_certificates().expect("a peer certificate")[0].clone();
    let _ = tls.write_all(b"GET /ping HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await;
    let mut sink = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), tls.read_to_end(&mut sink)).await;
    let (_, cert) = x509_parser::parse_x509_certificate(leaf.as_ref()).expect("leaf");
    let san = cert.subject_alternative_name().expect("san").expect("a san");
    Some(
        san.value
            .general_names
            .iter()
            .filter_map(|n| match n {
                x509_parser::extensions::GeneralName::DNSName(d) => Some(d.to_string()),
                _ => None,
            })
            .collect(),
    )
}

/// The whole first slice through the real listener: a partner box with
/// two zones and no k2.dev name exports a CSR per zone (same box key),
/// the test CA signs each, both are imported, and each name is served its
/// own zone's certificate by SNI. Another box's label is closed, and a
/// zone with no certificate is dark.
#[tokio::test]
async fn export_sign_import_and_serve_by_sni_through_the_listener() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _home = crate::test_support::TempHome::new();
    names::reset_for_test();
    reset_for_test();
    hold(&names_body(&["partner.example", "globex.example", "initech.example"], "partner.example", 1));
    assert_eq!(names::host_view().mode, Mode::On, "a partner primary is on by itself");
    assert!(!needs_platform_cert(), "no k2.dev name in the list: no k2.dev certificate");

    let ca = TestCa::new();
    let mut keys = Vec::new();
    for zone in ["partner.example", "globex.example"] {
        let (status, v) = post(CSR_ROUTE, serde_json::json!({ "zone": zone }));
        assert_eq!(status, "200 OK", "{v}");
        let (cn, sans, pk) = TestCa::read_csr(v["csr"].as_str().unwrap());
        assert_eq!(cn, format!("alice.{zone}"));
        assert_eq!(sans, vec![format!("alice.{zone}"), format!("*.alice.{zone}")]);
        keys.push(pk);
        export_sign_import(&ca, zone);
    }
    assert_eq!(keys[0], keys[1], "every zone's CSR is from the same box key");
    assert_eq!(served_zones(), vec!["globex.example", "partner.example"]);

    let shared = Arc::new(arc_swap::ArcSwap::from_pointee(
        crate::tunnel_tls_listener::e2e_server_config_for(None).expect("config"),
    ));
    let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("bind tls");
    let port = l.local_addr().unwrap().port();
    let closed = k2_core::test_env::ClosedPort::new();
    let http_port = closed.port();
    tokio::spawn(async move { crate::tunnel_tls_listener::accept_loop(Arc::new(l), shared, http_port).await });

    for (sni, zone) in [
        ("alice.partner.example", "partner.example"),
        ("x.alice.partner.example", "partner.example"),
        ("alice.globex.example", "globex.example"),
        ("shop.alice.globex.example", "globex.example"),
    ] {
        let got = served_names(port, sni).await;
        assert_eq!(got, Some(vec![format!("alice.{zone}"), format!("*.alice.{zone}")]), "{sni}");
    }
    for dark in ["alice.initech.example", "bob.partner.example", "xalice.globex.example", "evil.example"] {
        assert_eq!(served_names(port, dark).await, None, "{dark} must not complete a handshake");
    }

    // A restart: the installed chains are served again from disk.
    reset_for_test();
    assert_eq!(load_installed(), vec!["partner.example", "globex.example"]);
    reset_for_test();
    names::reset_for_test();
}
