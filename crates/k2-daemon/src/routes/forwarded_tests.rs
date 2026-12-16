//! `routes::forwarded`: a forwarded host or client address counts on the
//! tunnel only with a verified edge signature (0.46.20). Per family of
//! reader: the cookie Origin gate, the login throttle's client address and
//! the Host-only App routing each ask the same three things: an unsigned
//! request with a made-up forwarded value is answered as its real Host; a
//! validly signed one still works; a signature by a kid the key set
//! doesn't hold is unsigned. The sign-in cookie's `Secure` is the
//! exception: an https claim can only make it stricter, so it counts
//! signed or not (Kessel Steward M1).

use std::collections::HashMap;
use std::net::IpAddr;

use base64::Engine;
use k2_core::edge_attest::{random_nonce, verify_with_keys, AttestError, Attestation, EdgeSigner};

use super::dispatcher::{Ingress, TlsOrigin};
use super::forwarded::{claims_https, Facts, Voucher};
use super::http::{cookie_origin_gate, host_is_web_app, origin_allowed};

const SUB: &str = "rosita";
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

/// Ruling 4: an https claim counts only from a hop this daemon vouches
/// for (a local proxy, a listed LAN proxy). An unsigned one decides
/// nothing: not on an unlisted LAN peer, not on an App link.
#[test]
fn an_https_claim_counts_only_when_vouched_for() {
    let none: &[IpAddr] = &[];
    let listed = [ip("10.0.0.9")];
    for claim in ["X-Forwarded-Proto: https\r\n", "Forwarded: for=198.51.100.7;proto=https\r\n"] {
        let r = req(&format!("Host: shop.customer.example\r\n{claim}"));
        assert!(claims_https(&r), "{claim:?}");
        assert!(Facts::new(Ingress::Loopback, lo(), none).secure(&r), "local proxy {claim:?}");
        assert!(Facts::new(Ingress::Lan, Some(ip("10.0.0.9")), &listed).secure(&r), "listed LAN proxy {claim:?}");
        assert!(!Facts::new(Ingress::Lan, Some(ip("10.0.0.7")), &listed).secure(&r), "unlisted LAN peer {claim:?}");
        assert!(!Facts::new(Ingress::App, lo(), none).secure(&r), "App link {claim:?}");
    }
}

/// Ruling 4 / S3: over the edge, an absent or contrary scheme header never
/// makes the answer looser: every tunnel request is https, signed or not,
/// and a box-zone `Host` is https on any listener.
#[test]
fn the_edge_and_a_box_zone_host_are_https_whatever_the_headers_say() {
    let none: &[IpAddr] = &[];
    let zone = k2_core::hosts::BOX_NAME_ZONES[0];
    for extra in ["", "X-Forwarded-Proto: http\r\n", "Forwarded: proto=http\r\n"] {
        let custom = req(&format!("Host: shop.customer.example\r\n{extra}"));
        assert!(Facts::new(TUNNEL, lo(), none).secure(&custom), "unsigned tunnel {extra:?}");
        let att = signed("203.0.113.9");
        assert!(Facts::new(TUNNEL, lo(), none).attested(Some(&att)).secure(&custom), "signed tunnel {extra:?}");
        for host in [format!("rosita.{zone}"), format!("ROSITA.{}:8443", zone.to_ascii_uppercase()), format!("a.b.{zone}."), zone.to_string()] {
            let r = req(&format!("Host: {host}\r\n{extra}"));
            assert!(Facts::new(Ingress::Loopback, lo(), none).secure(&r), "{host} {extra:?}");
            assert!(Facts::new(Ingress::Lan, Some(ip("10.0.0.7")), none).secure(&r), "{host} {extra:?}");
        }
    }
    for host in [format!("rosita.{zone}.example.com"), format!("x{zone}"), "127.0.0.1:45123".to_string()] {
        let r = req(&format!("Host: {host}\r\n"));
        assert!(!Facts::new(Ingress::Loopback, lo(), none).secure(&r), "{host}");
    }
}

#[test]
fn cookie_secure_follows_the_connections_own_scheme() {
    let none: &[IpAddr] = &[];
    let plain = req("Host: rosita.k2.dev\r\n");
    let says_http = req("Host: rosita.k2.dev\r\nX-Forwarded-Proto: http\r\n");
    // The E2E splice: this daemon ended the TLS, whatever a header says.
    assert!(Facts::new(Ingress::TUNNEL_DAEMON_TLS, lo(), none).secure(&plain));
    assert!(Facts::new(Ingress::TUNNEL_DAEMON_TLS, lo(), none).secure(&says_http));
    assert!(Facts::new(TUNNEL, lo(), none).secure(&plain), "the edge serves https only");
    // No TLS here and no claim, on a name that isn't a box zone's: plain http.
    let local = req("Host: 127.0.0.1:45123\r\n");
    assert!(!Facts::new(Ingress::Loopback, lo(), none).secure(&local));
    assert!(!Facts::new(Ingress::Lan, Some(ip("10.0.0.7")), none).secure(&req("Host: 10.0.0.5:45123\r\nX-Forwarded-Proto: http\r\n")));
    let _ = says_http;
    // A claim in the body is not a header.
    let in_body = "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\nX-Forwarded-Proto: https\r\n";
    assert!(!claims_https(in_body));
}

// ── Family 2: the cookie Origin gate (X-Forwarded-Host) ─────────────

/// The gate on a box whose tunnel label is [`SUB`]; every `req` is a POST.
fn gate(head: &str, facts: &Facts) -> &'static str {
    match cookie_origin_gate(true, "POST", head, facts, Some(SUB)) {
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

/// On the tunnel the dispatcher's gate always judges by the real Host: it
/// runs before any sign-in's signature is checked, so the `Facts` it gets
/// there are unsigned, whatever the request carries. The signed and
/// unknown-kid cases below are the reader's own rule (what `Facts` says
/// once a signature verified), for any later reader; the gate never sees a
/// signed `Facts` on the tunnel.
#[test]
fn origin_gate_on_the_tunnel_ignores_a_forwarded_host() {
    let none: &[IpAddr] = &[];
    let head = req("Host: rosita.k2.dev\r\nX-Forwarded-Host: evil.example\r\nX-Forwarded-Proto: https\r\nOrigin: https://evil.example\r\n");
    let unsigned = Facts::new(TUNNEL, lo(), none);
    assert_eq!(gate(&head, &unsigned), "403", "the gate's Facts on the tunnel: judged by its real Host");
    assert!(!origin_allowed("https://other.example", &head, &unsigned, Some(SUB)));
    assert_eq!(unsigned.forwarded_host(&head), None);
    assert_eq!(unknown_or_unsigned_host(&unsigned, &head), "rosita.k2.dev");

    // The reader's rule after a verified signature (not the gate's case).
    let att = signed("203.0.113.9");
    let edge = Facts::new(TUNNEL, lo(), none).attested(Some(&att));
    assert_eq!(edge.forwarded_host(&head).as_deref(), Some("evil.example"));

    let other = unknown_kid("203.0.113.9");
    let unknown = Facts::new(TUNNEL, lo(), none).attested(other.as_ref());
    assert_eq!(unknown.forwarded_host(&head), None, "unknown kid: unsigned");
    assert_eq!(unknown_or_unsigned_host(&unknown, &head), "rosita.k2.dev");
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
    // An https claim, vouched for or not, narrows (it only refuses).
    let head = req("Host: app.customer.com\r\nX-Forwarded-Proto: https\r\nOrigin: http://app.customer.com\r\n");
    assert_eq!(gate(&head, &unsigned), "403");
    // The E2E splice ended TLS here: an http Origin is not this server's.
    let head = req("Host: app.customer.com\r\nOrigin: http://app.customer.com\r\n");
    assert_eq!(gate(&head, &Facts::new(Ingress::Tunnel { tls: TlsOrigin::Daemon }, lo(), none)), "403");
}

#[test]
fn origin_gate_on_loopback_and_lan_keeps_the_proxy_rule() {
    let none: &[IpAddr] = &[];
    let head = req("Host: 127.0.0.1:38471\r\nX-Forwarded-Host: rosita.example\r\nOrigin: http://rosita.example\r\n");
    assert_eq!(gate(&head, &Facts::new(Ingress::Loopback, lo(), none)), "pass", "a local proxy, as before");
    let head = req("Host: 10.0.0.5:38471\r\nX-Forwarded-Host: rosita.example\r\nOrigin: http://rosita.example\r\n");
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

/// NEON P1-4: a host in any zone a box's name may be under (k2.dev on a K5
/// box that kept it, as much as the build's zone) is https-only, also when
/// a local proxy this daemon trusts names it (`X-Forwarded-Host`) over a
/// LAN `Host` with no https claim: a plain http Origin on it is never the
/// same origin, while a LAN name over plain http still is.
#[test]
fn brand_rule_a_box_zone_host_takes_an_https_origin_only_in_every_zone() {
    let none: &[IpAddr] = &[];
    let proxy = Facts::new(Ingress::Loopback, lo(), none);
    for z in k2_core::hosts::BOX_NAME_ZONES {
        let host = format!("{SUB}.{z}");
        let head = req(&format!("Host: box.lan:8080\r\nX-Forwarded-Host: {host}\r\n"));
        assert_eq!(proxy.forwarded_host(&head).as_deref(), Some(host.as_str()), "the trusted proxy's host");
        assert!(!origin_allowed(&format!("http://{host}"), &head, &proxy, Some(SUB)), "http://{host}");
        assert!(origin_allowed(&format!("https://{host}"), &head, &proxy, Some(SUB)), "https://{host}");
    }
    let head = req("Host: box.lan:8080\r\n");
    assert!(origin_allowed("http://box.lan:8080", &head, &proxy, Some(SUB)), "a LAN name keeps plain http");
}

/// The web path's markers in every zone a box's name may be under: a K5
/// box that kept `<label>.k2.dev` is reached through `<label>.app.k2.dev`,
/// so that Host (or a forwarded one) counts as the web client and never
/// carries a phone's push key; the box's own name (no `.app.`) never does.
#[test]
fn brand_rule_the_web_path_is_marked_under_every_box_zone() {
    for z in k2_core::hosts::BOX_NAME_ZONES {
        let edge = format!("{SUB}.app.{z}");
        assert!(host_is_web_app(&req(&format!("Host: {edge}\r\n"))), "{edge}");
        assert!(host_is_web_app(&req(&format!("Host: {}:443\r\n", edge.to_ascii_uppercase()))), "{edge}: case and port");
        assert!(super::http::push_key_via_web_path(&req(&format!("Host: {SUB}.{z}\r\nX-Forwarded-Host: {edge}\r\n"))), "{edge} forwarded");
        assert!(super::http::is_web_client_request(&req(&format!("Host: {edge}\r\n"))), "{edge}");
        let own = format!("{SUB}.{z}");
        assert!(!host_is_web_app(&req(&format!("Host: {own}\r\n"))), "{own}: the box's own name");
        assert!(!super::http::push_key_via_web_path(&req(&format!("Host: {own}\r\n"))), "{own}");
    }
    assert!(host_is_web_app(&req(&format!("Host: {}\r\n", k2_core::hosts::app_host(SUB)))), "the brand's own edge");
    assert!(!host_is_web_app(&req("Host: rosita.example.com\r\n")));
}

// ── One reader: no forwarded header is named anywhere else ──────────
//
// A source scan over every crate in the workspace (`crates/*/src`): a
// string literal that IS a forwarded header's name (any case, `_` read as
// `-`) is how code reads one, whether it is passed straight to a header
// call, kept in a constant, split across lines or matched by prefix. Only
// the files below may hold one. A literal that merely contains a name
// (`"X-Forwarded-For: {ip}\r\n"`, a writer) is not a read.

/// Header names whose value says where a request came from or how it got
/// here (`-` form, lowercase), and the bare prefix a `starts_with` uses.
const FORWARDED_NAMES: &[&str] = &[
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-forwarded-for",
    "x-forwarded-ssl",
    "x-forwarded-port",
    "x-forwarded-prefix",
    "x-forwarded-server",
    "x-forwarded",
    "x-forwarded-",
    "forwarded",
    "x-real-ip",
    "cf-connecting-ip",
    "true-client-ip",
    "x-client-ip",
    "x-cluster-client-ip",
    "fastly-client-ip",
    "x-original-host",
    "x-original-forwarded-for",
    "front-end-https",
];

/// Files (under `crates/`) that may name one, and why. `*`: any name.
const ALLOWED: &[(&str, &str, &str)] = &[
    ("k2-daemon/src/routes/forwarded.rs", "*", "the one reader"),
    ("k2-daemon/src/client_ip.rs", "*", "the rewrite into Apps and helpers: the names it drops and sets"),
    ("k2-daemon/src/skin_gateway/mod.rs", "x-forwarded-proto", "the skin helper (its own loopback process); the tunnel's rewrite sets this header for it"),
    ("k2-core/src/sources/lint.rs", "*", "the deny list a fetch source may not set"),
    ("k2-daemon/src/vault/ssh_agent.rs", "forwarded", "a refusal reason (agent forwarding), not a header"),
    ("k2-daemon/src/mail/forward.rs", "forwarded", "a mail count's JSON key, not a header"),
    ("k2-daemon/src/apps/box_service_routes.rs", "forwarded", "a JSON key, not a header"),
    ("k5-cli/src/families/app/walls.rs", "forwarded", "a JSON key, not a header"),
    ("k5-cli/src/families/mail/forward.rs", "forwarded", "a mail count's JSON key, not a header"),
];

/// Line ranges (1-based, inclusive) of `#[cfg(test)] mod … { … }` blocks.
fn test_mod_lines(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let test_mod = lines[i].trim() == "#[cfg(test)]"
            && lines.get(i + 1).is_some_and(|l| {
                let t = l.trim_start();
                (t.starts_with("mod ") || t.starts_with("pub mod ") || t.starts_with("pub(crate) mod ")) && t.ends_with('{')
            });
        if !test_mod {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut depth = 0i64;
        i += 1;
        while i < lines.len() {
            depth += lines[i].matches('{').count() as i64 - lines[i].matches('}').count() as i64;
            i += 1;
            if depth <= 0 {
                break;
            }
        }
        out.push((start, i));
    }
    out
}

/// Whether `b[i]` starts a token (or follows a `b` that does: `br"…"`).
fn starts_token(b: &[char], i: usize) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    match i.checked_sub(1).map(|j| b[j]) {
        None => true,
        Some('b') => i < 2 || !word(b[i - 2]),
        Some(c) => !word(c),
    }
}

/// Every string literal in Rust source `text` outside comments: `(line,
/// contents)`. Char literals, lifetimes, raw strings and block comments
/// are understood well enough for this scan.
fn string_literals(text: &str) -> Vec<(usize, String)> {
    let b: Vec<char> = text.chars().collect();
    let (mut out, mut i, mut line) = (Vec::new(), 0usize, 1usize);
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                if b[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i += 2;
        } else if c == '\'' {
            // A char literal ('"', '\'', '\u{..}') or a lifetime.
            if b.get(i + 1) == Some(&'\\') {
                i += 2;
                while i < b.len() && b[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if b.get(i + 2) == Some(&'\'') {
                i += 3;
            } else {
                i += 1;
            }
        } else if c == 'r' && starts_token(&b, i) && matches!(b.get(i + 1), Some('"') | Some('#')) {
            // A raw string r"…", r#"…"#.
            let mut j = i + 1;
            let mut hashes = 0;
            while b.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) != Some(&'"') {
                i += 1;
                continue;
            }
            let (start_line, mut s) = (line, String::new());
            j += 1;
            loop {
                match b.get(j) {
                    None => break,
                    Some('"') if (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) => {
                        j += 1 + hashes;
                        break;
                    }
                    Some(&ch) => {
                        if ch == '\n' {
                            line += 1;
                        }
                        s.push(ch);
                        j += 1;
                    }
                }
            }
            out.push((start_line, s));
            i = j;
        } else if c == '"' {
            let (start_line, mut s) = (line, String::new());
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' && i + 1 < b.len() {
                    s.push(b[i]);
                    s.push(b[i + 1]);
                    if b[i + 1] == '\n' {
                        line += 1;
                    }
                    i += 2;
                    continue;
                }
                if b[i] == '\n' {
                    line += 1;
                }
                s.push(b[i]);
                i += 1;
            }
            out.push((start_line, s));
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

/// Production string literals under `crates_dir/*/src` that name a
/// forwarded header, outside [`ALLOWED`]: `(file, line, name)`.
fn raw_forwarded_names(crates_dir: &std::path::Path) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    let mut stack: Vec<std::path::PathBuf> = std::fs::read_dir(crates_dir)
        .expect("read crates dir")
        .map(|e| e.expect("dir entry").path().join("src"))
        .filter(|p| p.is_dir())
        .collect();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" {
                continue;
            }
            let rel = path.strip_prefix(crates_dir).expect("under crates").to_string_lossy().replace('\\', "/");
            let text = std::fs::read_to_string(&path).expect("read source");
            let lines: Vec<&str> = text.lines().collect();
            let skip = test_mod_lines(&lines);
            for (line, lit) in string_literals(&text) {
                if skip.iter().any(|(a, z)| (*a..=*z).contains(&line)) {
                    continue;
                }
                let norm = lit.trim().to_ascii_lowercase().replace('_', "-");
                if !FORWARDED_NAMES.contains(&norm.as_str()) {
                    continue;
                }
                if ALLOWED.iter().any(|(f, n, _)| *f == rel && (*n == "*" || *n == norm)) {
                    continue;
                }
                out.push((rel.clone(), line, norm));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn every_forwarded_header_read_goes_through_the_one_reader() {
    let crates_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates/").to_path_buf();
    let found = raw_forwarded_names(&crates_dir);
    assert!(
        found.is_empty(),
        "read forwarded headers through k2-daemon's routes::forwarded::Facts (a host or client address counts only from a proxy this daemon trusts; on the tunnel, a verified edge signature), or add the file to ALLOWED with the reason:\n{}",
        found.iter().map(|(f, n, h)| format!("  {f}:{n}: {h:?}")).collect::<Vec<_>>().join("\n")
    );
}

/// The scan finds each shape of read (so an empty answer means something):
/// a direct call, a constant, a call split over lines, a prefix match, an
/// underscore spelling, a name off the first list, another crate; and it
/// leaves out test modules, writers, comments and the allowed files.
#[test]
fn the_one_reader_scan_finds_every_shape_of_read() {
    let dir = std::env::temp_dir().join(format!("k2-fwd-scan-{}", random_nonce()));
    for d in ["k2-daemon/src/routes", "k2-core/src", "k2-daemon/tests"] {
        std::fs::create_dir_all(dir.join(d)).expect("mkdir");
    }
    let door = r##"const HOST_HEADER: &str = "X-Forwarded-Host";
fn host(h: &str) -> Option<&str> { extract_header(h, HOST_HEADER) }
fn proto(h: &str) -> Option<&str> {
    header_value(
        h,
        "x-forwarded-proto",
    )
}
fn any(n: &str) -> bool { n.starts_with("x-forwarded-") || n == "X_Real_IP" || n == r"Front-End-Https" }
fn write(ip: &str) -> String { format!("X-Forwarded-For: {ip}\r\n") }
fn quote(c: char) -> bool { c == '"' }
// extract_header(h, "x-forwarded-host") in a comment
#[cfg(test)]
mod tests {
    fn t() { let _ = header_value(h, "x-forwarded-proto"); }
}
"##;
    std::fs::write(dir.join("k2-daemon/src/routes/new_door.rs"), door).expect("write");
    std::fs::write(dir.join("k2-core/src/proxy.rs"), "pub const CLIENT: &str = \"cf-connecting-ip\";\n").expect("write");
    std::fs::write(dir.join("k2-daemon/src/routes/forwarded.rs"), "fn f() { extract_header(h, \"x-forwarded-host\") }\n").expect("write");
    std::fs::write(dir.join("k2-daemon/src/routes/new_door_tests.rs"), "fn t() { extract_header(h, \"forwarded\") }\n").expect("write");
    std::fs::write(dir.join("k2-daemon/tests/it.rs"), "fn t() { extract_header(h, \"forwarded\") }\n").expect("write");
    let found = raw_forwarded_names(&dir);
    std::fs::remove_dir_all(&dir).expect("clean up");
    let got: Vec<(&str, usize, &str)> = found.iter().map(|(f, n, h)| (f.as_str(), *n, h.as_str())).collect();
    assert_eq!(
        got,
        vec![
            ("k2-core/src/proxy.rs", 1, "cf-connecting-ip"),
            ("k2-daemon/src/routes/new_door.rs", 1, "x-forwarded-host"),
            ("k2-daemon/src/routes/new_door.rs", 6, "x-forwarded-proto"),
            ("k2-daemon/src/routes/new_door.rs", 9, "front-end-https"),
            ("k2-daemon/src/routes/new_door.rs", 9, "x-forwarded-"),
            ("k2-daemon/src/routes/new_door.rs", 9, "x-real-ip"),
        ]
    );
}
