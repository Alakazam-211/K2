//! `routes::forwarded`: a forwarded host, scheme or client address counts
//! on the tunnel only with a verified edge signature (0.46.20). Per family
//! of reader: the sign-in cookie (`Secure`), the cookie Origin gate, the
//! login throttle's client address, and the Host-only App routing. Each
//! asks the same three things: an unsigned request with a made-up
//! forwarded value is answered as its real Host; a validly signed one
//! still works; a signature by a kid the key set doesn't hold is unsigned.

use std::collections::HashMap;
use std::net::IpAddr;

use base64::Engine;
use k2_core::edge_attest::{random_nonce, verify_with_keys, AttestError, Attestation, EdgeSigner};

use super::dispatcher::{Ingress, TlsOrigin};
use super::forwarded::{claims_https, Facts, Voucher};
use super::http::{cookie_origin_gate, host_is_web_app, origin_allowed};

const SUB: &str = "rosson";
const LOGIN: &str = "/cli/auth/login";
const BODY: &[u8] = br#"{"username":"edgeuser","password":"pw"}"#;

fn ip(s: &str) -> IpAddr {
    s.parse().expect("test ip")
}

fn lo() -> Option<IpAddr> {
    Some(ip("127.0.0.1"))
}

/// The edge key set this daemon trusts: only `signer`'s.
fn keys_for(signer: &EdgeSigner) -> HashMap<String, [u8; 32]> {
    let raw = base64::engine::general_purpose::STANDARD.decode(signer.public_key_b64()).expect("b64 public key");
    let key: [u8; 32] = raw.try_into().expect("32-byte ed25519 key");
    HashMap::from([(signer.kid().to_string(), key)])
}

/// Sign the login as `by` and verify it against the keys of `trusted`,
/// as the dispatcher's sign-in gate does.
fn verify_login(by: &EdgeSigner, trusted: &EdgeSigner, client: &str) -> Result<Attestation, AttestError> {
    let now = k2_core::edge_attest::now_unix();
    let header = by.header("POST", LOGIN, SUB, now, &random_nonce(), client, BODY);
    verify_with_keys(Some(&header), "POST", LOGIN, BODY, SUB, now, &keys_for(trusted))
}

/// A verified attestation (the edge's own key, in the trusted set).
fn signed(client: &str) -> Attestation {
    let edge = EdgeSigner::generate("k2-edge-test-fwd").expect("edge key");
    verify_login(&edge, &edge, client).expect("a signature by a trusted kid verifies")
}

/// What an unknown kid's signature leaves: no attestation.
fn unknown_kid(client: &str) -> Option<Attestation> {
    let edge = EdgeSigner::generate("k2-edge-test-fwd").expect("edge key");
    let other = EdgeSigner::generate("k2-edge-not-ours").expect("other key");
    let r = verify_login(&other, &edge, client);
    assert_eq!(r.as_ref().err(), Some(&AttestError::UnknownKid), "{r:?}");
    r.ok()
}

const TUNNEL: Ingress = Ingress::TUNNEL_UPSTREAM;

fn req(lines: &str) -> String {
    format!("POST {LOGIN} HTTP/1.1\r\n{lines}\r\n")
}

// ── The voucher ─────────────────────────────────────────────────────

#[test]
fn only_a_verified_signature_vouches_on_the_tunnel() {
    let att = signed("203.0.113.9");
    let none: &[IpAddr] = &[];
    assert_eq!(Facts::new(TUNNEL, lo(), none).voucher(), Voucher::Nobody, "unsigned");
    assert_eq!(Facts::new(Ingress::TUNNEL_DAEMON_TLS, lo(), none).voucher(), Voucher::Nobody, "E2E, unsigned");
    assert_eq!(
        Facts::new(TUNNEL, lo(), none).attested(Some(&att)).voucher(),
        Voucher::Edge { ip: Some(ip("203.0.113.9")) },
        "signed"
    );
    assert_eq!(Facts::new(TUNNEL, lo(), none).attested(unknown_kid("203.0.113.9").as_ref()).voucher(), Voucher::Nobody, "unknown kid");
    // A local proxy is trusted as before; a LAN peer only when listed.
    assert_eq!(Facts::new(Ingress::Loopback, lo(), none).voucher(), Voucher::Proxy);
    assert_eq!(Facts::new(Ingress::Lan, lo(), none).voucher(), Voucher::Proxy, "LM4 local proxy");
    assert_eq!(Facts::new(Ingress::Lan, Some(ip("10.0.0.7")), none).voucher(), Voucher::Nobody);
    let listed = [ip("10.0.0.7")];
    assert_eq!(Facts::new(Ingress::Lan, Some(ip("10.0.0.7")), &listed).voucher(), Voucher::Proxy);
    // An edge signature is inert off the tunnel; an App link never counts.
    assert_eq!(Facts::new(Ingress::Lan, Some(ip("10.0.0.8")), none).attested(Some(&att)).voucher(), Voucher::Nobody);
    assert_eq!(Facts::new(Ingress::App, lo(), none).attested(Some(&att)).voucher(), Voucher::Nobody);
}

// ── Family 1: the sign-in cookie's Secure (X-Forwarded-Proto) ───────

#[test]
fn cookie_secure_takes_the_https_claim_only_with_a_signature() {
    let none: &[IpAddr] = &[];
    for claim in ["X-Forwarded-Proto: https\r\n", "Forwarded: for=198.51.100.7;proto=https\r\n"] {
        let r = req(&format!("Host: rosson.k2.dev\r\n{claim}"));
        assert!(claims_https(&r), "{claim:?}");
        assert!(!Facts::new(TUNNEL, lo(), none).secure(&r), "unsigned tunnel {claim:?}: its own scheme, http");
        let att = signed("203.0.113.9");
        assert!(Facts::new(TUNNEL, lo(), none).attested(Some(&att)).secure(&r), "signed {claim:?}");
        let other = unknown_kid("203.0.113.9");
        assert!(!Facts::new(TUNNEL, lo(), none).attested(other.as_ref()).secure(&r), "unknown kid {claim:?}");
    }
}

#[test]
fn cookie_secure_follows_the_connections_own_scheme() {
    let none: &[IpAddr] = &[];
    let plain = req("Host: rosson.k2.dev\r\n");
    let says_http = req("Host: rosson.k2.dev\r\nX-Forwarded-Proto: http\r\n");
    // The E2E splice: this daemon ended the TLS, whatever a header says.
    assert!(Facts::new(Ingress::TUNNEL_DAEMON_TLS, lo(), none).secure(&plain));
    assert!(Facts::new(Ingress::TUNNEL_DAEMON_TLS, lo(), none).secure(&says_http));
    assert!(!Facts::new(TUNNEL, lo(), none).secure(&plain));
    // Loopback stays as it was: a local proxy's claim counts.
    let https = req("Host: 127.0.0.1\r\nX-Forwarded-Proto: https\r\n");
    assert!(Facts::new(Ingress::Loopback, lo(), none).secure(&https));
    assert!(!Facts::new(Ingress::Loopback, lo(), none).secure(&plain));
    // LAN: only a listed proxy's claim.
    assert!(!Facts::new(Ingress::Lan, Some(ip("10.0.0.7")), none).secure(&https));
    assert!(Facts::new(Ingress::Lan, Some(ip("10.0.0.7")), &[ip("10.0.0.7")]).secure(&https));
    // A claim in the body is not a header.
    let in_body = "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\nX-Forwarded-Proto: https\r\n";
    assert!(!claims_https(in_body));
}

// ── Family 2: the cookie Origin gate (X-Forwarded-Host) ─────────────

fn gate(head: &str, facts: &Facts) -> &'static str {
    match cookie_origin_gate(true, head, facts) {
        None => "pass",
        Some(r) => {
            assert_eq!(r.status, "403 Forbidden", "{}", r.body);
            assert!(r.body.contains("origin_refused"), "{}", r.body);
            "403"
        }
    }
}

/// The host a request is answered as: a vouched-for forwarded host, else
/// its own `Host`.
fn unknown_or_unsigned_host(facts: &Facts, head: &str) -> String {
    facts
        .forwarded_host(head)
        .or_else(|| super::http::extract_host(head).map(|h| h.to_ascii_lowercase()))
        .expect("a host")
}

#[test]
fn origin_gate_takes_a_forwarded_host_only_with_a_signature() {
    let none: &[IpAddr] = &[];
    let head = req("Host: rosson.k2.dev\r\nX-Forwarded-Host: evil.example\r\nX-Forwarded-Proto: https\r\nOrigin: https://evil.example\r\n");
    let unsigned = Facts::new(TUNNEL, lo(), none);
    assert_eq!(gate(&head, &unsigned), "403", "unsigned: judged by its real Host");
    assert!(!origin_allowed("https://evil.example", &head, &unsigned));
    assert_eq!(unsigned.forwarded_host(&head), None);
    assert_eq!(unknown_or_unsigned_host(&unsigned, &head), "rosson.k2.dev");

    let att = signed("203.0.113.9");
    let edge = Facts::new(TUNNEL, lo(), none).attested(Some(&att));
    assert_eq!(gate(&head, &edge), "pass", "signed: the edge named the browser's host");
    assert_eq!(edge.forwarded_host(&head).as_deref(), Some("evil.example"));

    let other = unknown_kid("203.0.113.9");
    let unknown = Facts::new(TUNNEL, lo(), none).attested(other.as_ref());
    assert_eq!(gate(&head, &unknown), "403", "unknown kid: unsigned");
    assert_eq!(unknown_or_unsigned_host(&unknown, &head), "rosson.k2.dev");
}

#[test]
fn origin_gate_unsigned_still_takes_the_real_host_and_the_web_client() {
    let none: &[IpAddr] = &[];
    let unsigned = Facts::new(TUNNEL, lo(), none);
    // Same origin as the real Host (a custom domain on the tunnel).
    let head = req("Host: app.customer.com\r\nX-Forwarded-Host: evil.example\r\nOrigin: https://app.customer.com\r\n");
    assert_eq!(gate(&head, &unsigned), "pass");
    // The hosted web client needs no forwarded host: its origin follows
    // from the real Host (`<label>.<zones.label>` ↔ `<label>.<zones.app>`).
    let host = format!("{SUB}{}", k2_core::hosts::ZONE_SUFFIX);
    let web = format!("https://{}", k2_core::hosts::app_host(SUB));
    let head = req(&format!("Host: {host}\r\nX-Forwarded-Host: {}\r\nOrigin: {web}\r\n", k2_core::hosts::app_host(SUB)));
    assert_eq!(gate(&head, &unsigned), "pass", "{head}");
    // An https claim nobody vouches for still narrows (only refuses).
    let head = req("Host: app.customer.com\r\nX-Forwarded-Proto: https\r\nOrigin: http://app.customer.com\r\n");
    assert_eq!(gate(&head, &unsigned), "403");
    // The E2E splice ended TLS here: an http Origin is not this server's.
    let head = req("Host: app.customer.com\r\nOrigin: http://app.customer.com\r\n");
    assert_eq!(gate(&head, &Facts::new(Ingress::Tunnel { tls: TlsOrigin::Daemon }, lo(), none)), "403");
}

#[test]
fn origin_gate_on_loopback_and_lan_keeps_the_proxy_rule() {
    let none: &[IpAddr] = &[];
    let head = req("Host: 127.0.0.1:38471\r\nX-Forwarded-Host: rosson.example\r\nOrigin: http://rosson.example\r\n");
    assert_eq!(gate(&head, &Facts::new(Ingress::Loopback, lo(), none)), "pass", "a local proxy, as before");
    let head = req("Host: 10.0.0.5:38471\r\nX-Forwarded-Host: rosson.example\r\nOrigin: http://rosson.example\r\n");
    assert_eq!(gate(&head, &Facts::new(Ingress::Lan, Some(ip("10.0.0.9")), none)), "403", "an unlisted LAN peer");
    assert_eq!(gate(&head, &Facts::new(Ingress::Lan, Some(ip("10.0.0.9")), &[ip("10.0.0.9")])), "pass", "a listed one");
}

// ── Family 3: the login throttle's client address ───────────────────

#[test]
fn throttle_client_is_the_signed_ip_never_a_forwarded_one() {
    let none: &[IpAddr] = &[];
    let head = req("X-Forwarded-For: 203.0.113.66\r\nX-Real-IP: 203.0.113.67\r\nForwarded: for=203.0.113.68\r\n");
    assert_eq!(Facts::new(TUNNEL, lo(), none).client_ip(&head), None, "unsigned: the caller falls back to the relay / shared bucket");
    let att = signed("198.51.100.20");
    assert_eq!(Facts::new(TUNNEL, lo(), none).attested(Some(&att)).client_ip(&head), Some(ip("198.51.100.20")), "signed: its ip=");
    let no_ip = signed("-");
    assert_eq!(Facts::new(TUNNEL, lo(), none).attested(Some(&no_ip)).client_ip(&head), None, "signed with ip=-");
    let other = unknown_kid("198.51.100.20");
    assert_eq!(Facts::new(TUNNEL, lo(), none).attested(other.as_ref()).client_ip(&head), None, "unknown kid");
    // A local proxy's right-most hop, as before; never a loopback one.
    assert_eq!(Facts::new(Ingress::Loopback, lo(), none).client_ip(&head), Some(ip("203.0.113.66")));
    let local = req("X-Forwarded-For: 203.0.113.66, 127.0.0.1\r\n");
    assert_eq!(Facts::new(Ingress::Loopback, lo(), none).client_ip(&local), None);
    assert_eq!(Facts::new(Ingress::Lan, Some(ip("10.0.0.9")), none).client_ip(&head), None, "unlisted LAN peer");
}

// ── Family 4: Host-only routing (App front doors, the web path) ─────

#[test]
fn host_routing_reads_the_real_host_only() {
    let app = k2_core::hosts::app_host(SUB);
    let head = req(&format!("Host: {SUB}{}\r\nX-Forwarded-Host: {app}\r\n", k2_core::hosts::ZONE_SUFFIX));
    assert!(!host_is_web_app(&head), "a forwarded host never routes");
    assert!(host_is_web_app(&req(&format!("Host: {app}\r\n"))));
}

// ── One reader: no forwarded header is read anywhere else ───────────

/// Header names whose value says where a request came from.
const FORWARDED_NAMES: &[&str] = &[
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-forwarded-for",
    "x-forwarded-ssl",
    "x-forwarded-port",
    "x-real-ip",
    "forwarded",
];

/// Calls that read one header by name.
const HEADER_READS: &[&str] = &["extract_header(", "header_value(", "header_values(", "eq_ignore_ascii_case("];

/// Files allowed to read them by name: the one reader, and the app
/// sign-in helper (`k2-daemon --skin-gateway`, its own loopback-only
/// process: no tunnel listener and no edge signature reach it).
const ALLOWED: &[&str] = &["routes/forwarded.rs", "skin_gateway/mod.rs"];

/// Production lines under `root` (test modules and test files left out)
/// that read a forwarded header by name: `(file, line number, line)`.
fn raw_forwarded_reads(root: &std::path::Path) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let rel = path.strip_prefix(root).expect("under src").to_string_lossy().replace('\\', "/");
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" || ALLOWED.contains(&rel.as_str()) {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read source");
            let lines: Vec<&str> = text.lines().collect();
            let mut i = 0;
            while i < lines.len() {
                // A `#[cfg(test)] mod … {` block is test code: skip to its end.
                let test_mod = lines[i].trim() == "#[cfg(test)]"
                    && lines.get(i + 1).is_some_and(|l| {
                        let t = l.trim_start();
                        (t.starts_with("mod ") || t.starts_with("pub mod ") || t.starts_with("pub(crate) mod ")) && t.ends_with('{')
                    });
                if test_mod {
                    let mut depth = 0i64;
                    i += 1;
                    while i < lines.len() {
                        depth += lines[i].matches('{').count() as i64 - lines[i].matches('}').count() as i64;
                        i += 1;
                        if depth <= 0 {
                            break;
                        }
                    }
                    continue;
                }
                let lower = lines[i].to_ascii_lowercase();
                let code = lower.split("//").next().unwrap_or("");
                for h in FORWARDED_NAMES {
                    if let Some(at) = code.find(&format!("\"{h}\")")) {
                        if HEADER_READS.iter().any(|r| code[..at].contains(r)) {
                            out.push((rel.clone(), i + 1, lines[i].trim().to_string()));
                        }
                    }
                }
                i += 1;
            }
        }
    }
    out.sort();
    out
}

#[test]
fn every_forwarded_header_read_goes_through_the_one_reader() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let found = raw_forwarded_reads(&src);
    assert!(
        found.is_empty(),
        "read forwarded headers through routes::forwarded::Facts (a value counts only from a proxy this daemon trusts; on the tunnel, a verified edge signature):\n{}",
        found.iter().map(|(f, n, l)| format!("  {f}:{n}: {l}")).collect::<Vec<_>>().join("\n")
    );
}

/// The scan itself finds a raw read (so an empty answer means something).
#[test]
fn the_one_reader_scan_finds_a_raw_read() {
    let dir = std::env::temp_dir().join(format!("k2-fwd-scan-{}", random_nonce()));
    std::fs::create_dir_all(dir.join("routes")).expect("mkdir");
    std::fs::write(
        dir.join("routes/new_door.rs"),
        "fn host(h: &str) -> Option<&str> {\n    extract_header(h, \"X-Forwarded-Host\")\n}\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = header_value(h, \"x-forwarded-proto\"); }\n}\n",
    )
    .expect("write");
    std::fs::write(dir.join("routes/forwarded.rs"), "fn f() { extract_header(h, \"x-forwarded-host\") }\n").expect("write");
    let found = raw_forwarded_reads(&dir);
    std::fs::remove_dir_all(&dir).expect("clean up");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].0.as_str(), found[0].1), ("routes/new_door.rs", 2), "{found:?}");
}
