//! No bearer goes to a federation peer, in any brand. Every request this
//! box sends to one (a message, its sealed retry and the drain's, the
//! roster query, an address notice, a vault recipient or handoff request,
//! a compute seat) carries only the envelope or the query's signature. A
//! stub peer on loopback records each request: none may carry an
//! `Authorization` or cookie header, any header outside [`ALLOWED`], or the
//! word bearer anywhere. Trust between servers is the pairing keys alone.
//! Under `K2_BRAND_DIR=brand/xy` this is a partner build sending no bearer
//! to a federation peer.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The headers a request to a peer may carry: what the HTTP client sends
/// by itself, and the body's type and length.
const ALLOWED: &[&str] = &["host", "accept", "accept-encoding", "content-type", "content-length", "user-agent", "connection"];

type Seen = Arc<Mutex<Vec<String>>>;

/// A stub peer: answers every request `200 {}` and records its head and
/// body as text. Returns its base URL and the record.
fn stub_peer() -> (String, Seen) {
    let l = TcpListener::bind(("127.0.0.1", 0)).expect("bind the stub peer");
    let port = l.local_addr().expect("the stub's address").port();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in l.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut acc: Vec<u8> = Vec::new();
            let mut buf = [0u8; 8192];
            let mut want: Option<usize> = None;
            while want.is_none_or(|w| acc.len() < w) {
                let n = match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                acc.extend_from_slice(&buf[..n]);
                if want.is_none() {
                    if let Some(pos) = acc.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&acc[..pos]).to_ascii_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                            .unwrap_or(0);
                        want = Some(pos + 4 + len);
                    }
                }
            }
            log.lock().expect("the stub's record").push(String::from_utf8_lossy(&acc).into_owned());
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        }
    });
    (format!("http://127.0.0.1:{port}"), seen)
}

/// Why `raw` (one recorded request) carries a credential, or `None`.
fn credential_in(raw: &str) -> Option<String> {
    let head = raw.split("\r\n\r\n").next().unwrap_or("");
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    if !first.contains(" /cli/federation/") {
        return Some(format!("not a federation route: {first:?}"));
    }
    for line in lines {
        let name = line.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        if !ALLOWED.contains(&name.as_str()) {
            return Some(format!("header {name:?} is not one a peer may get"));
        }
    }
    if raw.to_ascii_lowercase().contains("bearer") {
        return Some("the word bearer".to_string());
    }
    None
}

#[test]
fn brand_rule_no_bearer_goes_to_a_federation_peer() {
    crate::test_support::with_temp_home(|| {
        let (base, seen) = stub_peer();
        let _airgap = k2_core::test_env::EnvVar::set(k2_core::airgap::ENV_VAR, "0");
        let _dial = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", &base);
        let body = br#"{"v":1}"#;
        let mut sent = 0;

        let r = super::post_inbound(&base, body);
        assert_eq!(r.as_deref(), Ok("{}"), "a message");
        sent += 1;

        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a key");
        let r = super::post_with_retries(&base, body, &key, "fp-stub", Instant::now() + Duration::from_secs(20));
        assert_eq!(r.expect("a message with retries"), "{}");
        sent += 1;

        let r = super::get_peer_roster(&base, "fp-stub", 1, "c2ln", Duration::from_secs(20));
        assert_eq!(r.as_deref(), Ok("{}"), "the roster query");
        sent += 1;

        let r = crate::federation_drain::post_inbound_status(&base, body);
        assert_eq!(r, Ok((200, "{}".to_string())), "the drain's message");
        sent += 1;

        let key_pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a key").public_key_pem();
        let peer = k2_core::federation::FederationPeer::pin("teammate", "teammate", key_pem).expect("a peer");
        let r = crate::federation_address::send_notice(&peer, body);
        assert_eq!(r, k2_core::federation::address_notice::SendResult::Http(200, "{}".to_string()), "an address notice");
        sent += 1;

        let r = crate::federation_vault::post_signed(&format!("{base}/cli/federation/vault-recipient"), body.to_vec(), "teammate");
        assert_eq!(r.ok(), Some((200, "{}".to_string())), "a vault request");
        sent += 1;

        let r = crate::compute_trust::post_seat(&format!("{base}/cli/federation/compute-seat"), body.to_vec(), "teammate");
        assert_eq!(r.ok(), Some((200, "{}".to_string())), "a compute seat");
        sent += 1;

        let seen = seen.lock().expect("the stub's record").clone();
        assert_eq!(seen.len(), sent, "one request per send: {seen:#?}");
        for raw in &seen {
            assert_eq!(credential_in(raw), None, "a request to a peer carried a credential:\n{raw}");
        }
    });
}

/// The check itself bites: a request with a bearer, a cookie or a token
/// header is caught.
#[test]
fn brand_rule_the_no_bearer_check_catches_a_credential() {
    let ok = "POST /cli/federation/inbound HTTP/1.1\r\nhost: 127.0.0.1:9\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
    assert_eq!(credential_in(ok), None);
    for bad in [
        "POST /cli/federation/inbound HTTP/1.1\r\nauthorization: Bearer k2_x\r\n\r\n{}",
        "POST /cli/federation/inbound HTTP/1.1\r\ncookie: k2_session=x\r\n\r\n{}",
        "POST /cli/federation/inbound HTTP/1.1\r\nx-k2-token: x\r\n\r\n{}",
        "POST /cli/federation/inbound HTTP/1.1\r\nhost: x\r\n\r\n{\"auth\":\"Bearer x\"}",
        "POST /cli/tunnel/config HTTP/1.1\r\nhost: x\r\n\r\n{}",
    ] {
        assert!(credential_in(bad).is_some(), "{bad}");
    }
}
