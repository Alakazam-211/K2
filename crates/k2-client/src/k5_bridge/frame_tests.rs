//! The frame (PRD 6.5): secrets ride outside the JSON; a frame that
//! disagrees with its own header is refused.

use super::*;

const KEK: &[u8] = b"\x01\x02\x03 thirty-two bytes of vault key!";
const TOKEN: &[u8] = b"host-token-value-0123456789";

fn sample() -> Vec<u8> {
    let mut out = Vec::new();
    write_frame(
        &mut out,
        serde_json::json!({"v": 1, "verb": "app-set"}),
        &[
            (entry(tag::VAULT_KEK, "dev.k2.vault", "kek", None), KEK),
            (entry(tag::HOST_TOKEN, "dev.k2.connect.host-token", "host-1", Some("https://box.example:8443")), TOKEN),
        ],
    )
    .unwrap();
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn round_trip() {
    let bytes = sample();
    let f = read_frame(&mut &bytes[..]).unwrap();
    assert_eq!(f.str_field("verb"), Some("app-set"));
    assert!(!f.header.contains_key("secrets"));
    assert_eq!(f.entries.len(), 2);
    assert_eq!(f.secret(0), KEK);
    assert_eq!(f.secret(1), TOKEN);
    assert_eq!(f.entries[1].0.origin.as_deref(), Some("https://box.example:8443"));
    assert_eq!(f.entries[0].0.len as usize, KEK.len());
}

/// No secret in the JSON, in any spelling: not raw, not base64, not hex.
#[test]
fn the_header_holds_no_secret() {
    use base64::Engine as _;
    let bytes = sample();
    let hlen = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    let header = &bytes[4..4 + hlen];
    for s in [KEK, TOKEN] {
        assert!(!contains(header, s));
        assert!(!contains(header, base64::engine::general_purpose::STANDARD.encode(s).as_bytes()));
        let hex: String = s.iter().map(|b| format!("{b:02x}")).collect();
        assert!(!contains(header, hex.as_bytes()));
    }
    // The raw bytes are in the secret section, once each.
    assert_eq!(bytes[4 + hlen..].windows(KEK.len()).filter(|w| *w == KEK).count(), 1);
}

#[test]
fn a_frame_that_disagrees_with_its_header_is_refused() {
    let good = sample();
    let hlen = u32::from_be_bytes(good[..4].try_into().unwrap()) as usize;
    // Wrong tag byte.
    let mut b = good.clone();
    b[4 + hlen] = tag::VAULT_ANCHOR;
    assert!(matches!(read_frame(&mut &b[..]), Err(FrameError::Bad(_))));
    // Wrong length.
    let mut b = good.clone();
    b[4 + hlen + 4] ^= 1;
    assert!(read_frame(&mut &b[..]).is_err());
    // Cut short.
    assert!(read_frame(&mut &good[..good.len() - 3]).is_err());
    // A huge header length.
    let mut b = good.clone();
    b[..4].copy_from_slice(&(MAX_HEADER as u32 + 1).to_be_bytes());
    assert!(read_frame(&mut &b[..]).is_err());
}

#[test]
fn headers_that_cant_be_frames() {
    let mut out = Vec::new();
    assert!(write_frame(&mut out, serde_json::json!({"secrets": []}), &[]).is_err(), "the list is the frame's own");
    assert!(write_frame(&mut out, serde_json::json!([1, 2]), &[]).is_err());
    for body in [&b"[1]"[..], b"not json", br#"{"secrets":[{"tag":99,"len":1,"service":"s","account":"a"}]}"#] {
        let mut f = (body.len() as u32).to_be_bytes().to_vec();
        f.extend_from_slice(body);
        assert!(read_frame(&mut &f[..]).is_err(), "{}", String::from_utf8_lossy(body));
    }
    // A declared secret larger than the cap is refused before any read.
    let body = format!(r#"{{"secrets":[{{"tag":1,"len":{},"service":"s","account":"a"}}]}}"#, MAX_SECRET + 1);
    let mut f = (body.len() as u32).to_be_bytes().to_vec();
    f.extend_from_slice(body.as_bytes());
    assert!(read_frame(&mut &f[..]).is_err());
}

#[test]
fn a_header_only_frame() {
    let mut out = Vec::new();
    write_header(&mut out, serde_json::json!({"v": 1, "verb": "receive"})).unwrap();
    let f = read_frame(&mut &out[..]).unwrap();
    assert!(f.entries.is_empty());
    assert_eq!(f.str_field("verb"), Some("receive"));
}
