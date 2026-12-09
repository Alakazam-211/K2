//! The successor signal (successor.rs), with throwaway keys made inside
//! each test. Nothing here reads a real secret key.

use super::*;
use ring::rand::SecureRandom as _;
use serde_json::{json, Value};

struct TestKey {
    seed: [u8; 32],
    id: [u8; 8],
    line: String,
}

fn new_key() -> TestKey {
    let rng = ring::rand::SystemRandom::new();
    let mut seed = [0u8; 32];
    let mut id = [0u8; 8];
    rng.fill(&mut seed).expect("random seed");
    rng.fill(&mut id).expect("random key id");
    let line = k2_root_proto::testsign::public_key_b64(&seed, id);
    TestKey { seed, id, line }
}

impl TestKey {
    fn trusted(&self, role: &'static str) -> TrustedKey {
        TrustedKey {
            role,
            key_id: Box::leak(key_id_of(&self.line).expect("key id").into_boxed_str()),
            public_key_b64: Box::leak(self.line.clone().into_boxed_str()),
        }
    }
    fn id(&self) -> String {
        key_id_of(&self.line).expect("key id")
    }
    fn sign(&self, data: &[u8], file: &str, version: &str) -> String {
        let tc = format!("timestamp:1795000000\tfile:{file}\tversion:{version}");
        k2_root_proto::testsign::sign(&self.seed, self.id, data, &tc)
    }
}

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s)
}

const DMG_URL: &str = "https://github.com/Alakazam-211/K5/releases/download/v0.47.0/K5.dmg";
const DMG: &[u8] = b"the K5 disk image";

/// The block as an operator writes it (no k2_signatures), with a real
/// platform signature over `DMG` by `k`.
fn block(k: &TestKey) -> Value {
    json!({
        "name": "K5",
        "version": "0.47.0",
        "bundleId": "dev.k5.app",
        "whyUrl": "https://k5.dev/k2-to-k5",
        "platforms": {
            "darwin-aarch64": { "url": DMG_URL, "signature": b64(&k.sign(DMG, "K5.dmg", "0.47.0")) },
        },
    })
}

/// What release.sh does: sign the canonical bytes (file:k2-successor.json,
/// version:<manifest version>) and file the signature under the key id.
fn signed(k: &TestKey, mut b: Value, manifest_version: &str) -> Value {
    let bytes = successor_canonical_bytes(&b).expect("canonical");
    let sig = k.sign(&bytes, SUCCESSOR_ASSET, manifest_version);
    b["k2_signatures"] = json!({ k.id(): b64(&sig) });
    b
}

fn manifest(version: &str, successor: Option<Value>) -> Value {
    let mut m = json!({ "version": version, "platforms": {} });
    if let Some(s) = successor {
        m["successor"] = s;
    }
    m
}

fn refused(c: SuccessorCheck) -> String {
    match c {
        SuccessorCheck::Refused(e) => e,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn verified(c: SuccessorCheck) -> Successor {
    match c {
        SuccessorCheck::Verified(s) => s,
        other => panic!("expected a verified successor, got {other:?}"),
    }
}

#[test]
fn successor_canonical_bytes_match_python_byte_for_byte() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/successor");
    let input: Value = serde_json::from_slice(&std::fs::read(dir.join("block.json")).expect("block.json")).expect("json");
    let want = std::fs::read_to_string(dir.join("block.canonical")).expect("block.canonical");
    assert_eq!(canonical_json(&input).expect("canonical"), want, "scripts/successor-block.py canonical made block.canonical");
    // k2_signatures is never part of the signed bytes.
    let mut with_sig = input.clone();
    with_sig["k2_signatures"] = json!({ "0123456789ABCDEF": "x" });
    assert_eq!(successor_canonical_bytes(&with_sig).expect("bytes"), want.as_bytes());
    // Floats are refused (their text differs between Rust and Python).
    assert!(canonical_json(&json!({ "a": 1.5 })).unwrap_err().contains("non-integer"));
}

#[test]
fn successor_a_signed_block_verifies_and_is_offered_per_platform_time_and_version() {
    let (u2, u3) = (new_key(), new_key());
    let keys = [u2.trusted("primary"), u3.trusted("backup")];
    let m = manifest("0.46.16", Some(signed(&u2, block(&u2), "0.46.16")));
    let s = verified(check_successor_with(&keys, &m, SUCCESSOR_URL_ALLOW));
    assert_eq!((s.name.as_str(), s.version.as_str(), s.bundle_id.as_str()), ("K5", "0.47.0", "dev.k5.app"));
    assert_eq!(s.why_url, "https://k5.dev/k2-to-k5");
    assert_eq!(s.key_id, u2.id());
    assert_eq!(s.to_json()["verifiedBy"], json!(u2.id()));
    assert!(s.to_json().get("k2_signatures").is_none());
    assert_eq!(s.offer("darwin-aarch64", "0.46.16", 0), SuccessorOffer::Offered);
    assert_eq!(s.offer("windows-x86_64", "0.46.16", 0), SuccessorOffer::NoPlatform, "no entry = not on that OS yet");

    // notBefore and minFrom (signed like everything else).
    let mut b = block(&u2);
    b["notBefore"] = json!(1_800_000_000i64);
    b["minFrom"] = json!("0.46.16");
    let s = verified(check_successor_with(&keys, &manifest("0.46.16", Some(signed(&u2, b, "0.46.16"))), SUCCESSOR_URL_ALLOW));
    assert_eq!(s.offer("darwin-aarch64", "0.46.16", 1_799_999_999), SuccessorOffer::NotYet);
    assert_eq!(s.offer("darwin-aarch64", "0.46.16", 1_800_000_000), SuccessorOffer::Offered);
    assert_eq!(s.offer("darwin-aarch64", "0.46.15", 1_800_000_000), SuccessorOffer::BelowMinFrom);
    assert_eq!(s.offer("darwin-aarch64", "0.47.3", 1_800_000_000), SuccessorOffer::Offered);

    // The backup key alone verifies too.
    verified(check_successor_with(&keys, &manifest("0.46.16", Some(signed(&u3, block(&u3), "0.46.16"))), SUCCESSOR_URL_ALLOW));
}

#[test]
fn successor_without_the_field_is_absent() {
    let k = new_key();
    let m = json!({ "version": "0.46.16", "notes": "K2 v0.46.16", "platforms": { "darwin-aarch64": { "url": "u", "signature": "s" } } });
    assert_eq!(check_successor_with(&[k.trusted("primary")], &m, SUCCESSOR_URL_ALLOW), SuccessorCheck::Absent);
    assert_eq!(check_successor(&m), SuccessorCheck::Absent);
}

#[test]
fn successor_tampered_unsigned_untrusted_or_rebound_blocks_are_refused() {
    let (u2, other) = (new_key(), new_key());
    let keys = [u2.trusted("primary")];
    let good = signed(&u2, block(&u2), "0.46.16");

    // Any signed field changed after signing.
    for (field, val) in [
        ("whyUrl", json!("https://k5.dev/evil")),
        ("name", json!("K6")),
        ("version", json!("0.47.1")),
        ("bundleId", json!("dev.evil.app")),
    ] {
        let mut t = good.clone();
        t[field] = val;
        let e = refused(check_successor_with(&keys, &manifest("0.46.16", Some(t)), SUCCESSOR_URL_ALLOW));
        assert!(e.contains("successor signature"), "{field}: {e}");
    }
    let mut t = good.clone();
    t["platforms"]["darwin-aarch64"]["url"] = json!("https://github.com/Alakazam-211/K5/releases/download/v0.47.0/Evil.dmg");
    assert!(refused(check_successor_with(&keys, &manifest("0.46.16", Some(t)), SUCCESSOR_URL_ALLOW)).contains("successor signature"));
    // A platform added after signing (every key is signed, known or not).
    let mut t = good.clone();
    t["platforms"]["linux-x86_64"] = json!({ "url": DMG_URL, "signature": "x" });
    assert!(refused(check_successor_with(&keys, &manifest("0.46.16", Some(t)), SUCCESSOR_URL_ALLOW)).contains("successor signature"));
    let mut t = good.clone();
    t["laterField"] = json!("added later");
    assert!(refused(check_successor_with(&keys, &manifest("0.46.16", Some(t)), SUCCESSOR_URL_ALLOW)).contains("successor signature"));

    // Unsigned.
    let e = refused(check_successor_with(&keys, &manifest("0.46.16", Some(block(&u2))), SUCCESSOR_URL_ALLOW));
    assert!(e.contains("no k2_signatures"), "{e}");
    // Signed by a key this build doesn't trust.
    let e = refused(check_successor_with(&keys, &manifest("0.46.16", Some(signed(&other, block(&u2), "0.46.16"))), SUCCESSOR_URL_ALLOW));
    assert!(e.contains("no signature from a key this build trusts"), "{e}");
    // Another key's signature filed under the trusted key's id.
    let mut swapped = signed(&other, block(&u2), "0.46.16");
    let sig = swapped["k2_signatures"][other.id()].clone();
    swapped["k2_signatures"] = json!({ u2.id(): sig });
    assert!(refused(check_successor_with(&keys, &manifest("0.46.16", Some(swapped)), SUCCESSOR_URL_ALLOW)).contains("successor signature"));
    // A block from another release replayed into this manifest.
    let e = refused(check_successor_with(&keys, &manifest("0.46.17", Some(good.clone())), SUCCESSOR_URL_ALLOW));
    assert!(e.contains("for version"), "{e}");
    // A signature over the right bytes for another file (an app bundle's).
    let mut wrong_file = block(&u2);
    let bytes = successor_canonical_bytes(&wrong_file).expect("bytes");
    wrong_file["k2_signatures"] = json!({ u2.id(): b64(&u2.sign(&bytes, "K2.app.tar.gz", "0.46.16")) });
    assert!(refused(check_successor_with(&keys, &manifest("0.46.16", Some(wrong_file)), SUCCESSOR_URL_ALLOW)).contains("names file"));
    // No trusted keys at all (before the ceremony): fail closed.
    assert!(refused(check_successor_with(&[], &manifest("0.46.16", Some(good.clone())), SUCCESSOR_URL_ALLOW)).contains("trusts no update key"));
    // The production list never trusts a throwaway key.
    assert!(matches!(check_successor(&manifest("0.46.16", Some(good))), SuccessorCheck::Refused(_)));
}

#[test]
fn successor_http_or_off_list_urls_are_refused_even_when_signed() {
    let u2 = new_key();
    let keys = [u2.trusted("primary")];
    let bad_urls = [
        "http://k5.dev/k2-to-k5",
        "https://evil.example/k2-to-k5",
        "https://www.k5.dev/k2-to-k5",
        "https://box.k5.dev/k2-to-k5",
        "https://anyone.app.k2.dev/k2-to-k5",
        "https://k5.dev.evil.example/x",
        "https://k5.dev:8443/x",
        "https://user@k5.dev/x",
        "https://K5.DEV/x",
        "https://github.com/someone-else/K5/releases/download/v0.47.0/K5.dmg",
        "https://github.com/Alakazam-211/../evil/K5.dmg",
        "https://github.com/Alakazam-211/%2e%2e/evil/K5.dmg",
        "https://github.com/Alakazam-2110/K5.dmg",
        "https://k5.dev/a b",
        "javascript:alert(1)",
    ];
    for url in bad_urls {
        let mut b = block(&u2);
        b["whyUrl"] = json!(url);
        let e = refused(check_successor_with(&keys, &manifest("0.46.16", Some(signed(&u2, b, "0.46.16"))), SUCCESSOR_URL_ALLOW));
        assert!(e.contains("refused"), "whyUrl {url}: {e}");
        let mut b = block(&u2);
        b["platforms"]["darwin-aarch64"]["url"] = json!(url);
        let e = refused(check_successor_with(&keys, &manifest("0.46.16", Some(signed(&u2, b, "0.46.16"))), SUCCESSOR_URL_ALLOW));
        assert!(e.contains("refused"), "platform url {url}: {e}");
    }
    for ok in ["https://k2.dev/k5", "https://k5.dev", "https://github.com/Alakazam-211/K5/releases/download/v0.47.0/K5.dmg"] {
        successor_url_allowed(ok, SUCCESSOR_URL_ALLOW).unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
    // Missing or malformed required fields, signed: refused.
    for (field, val) in [("name", Value::Null), ("version", json!("0.47")), ("bundleId", json!("no dots")), ("platforms", json!([])), ("notBefore", json!(-1)), ("minFrom", json!("soon"))] {
        let mut b = block(&u2);
        if val.is_null() {
            b.as_object_mut().expect("obj").remove(field);
        } else {
            b[field] = val;
        }
        let e = refused(check_successor_with(&keys, &manifest("0.46.16", Some(signed(&u2, b, "0.46.16"))), SUCCESSOR_URL_ALLOW));
        assert!(e.contains(field), "{field}: {e}");
    }
}

#[test]
fn successor_unknown_signed_fields_are_kept_and_ignored() {
    let u2 = new_key();
    let mut b = block(&u2);
    b["laterField"] = json!({ "why": "Onboarding adds this later", "n": 3 });
    let s = verified(check_successor_with(&[u2.trusted("primary")], &manifest("0.46.16", Some(signed(&u2, b, "0.46.16"))), SUCCESSOR_URL_ALLOW));
    assert_eq!(s.to_json()["laterField"]["n"], json!(3));
}

#[test]
fn successor_download_is_checked_with_the_update_keys() {
    let (u2, other) = (new_key(), new_key());
    let keys = [u2.trusted("primary")];
    let s = verified(check_successor_with(&keys, &manifest("0.46.16", Some(signed(&u2, block(&u2), "0.46.16"))), SUCCESSOR_URL_ALLOW));
    let v = verify_successor_download_with(&keys, &s, "darwin-aarch64", DMG).expect("the download verifies");
    assert_eq!(v.key_id, u2.id());
    assert!(verify_successor_download_with(&keys, &s, "darwin-aarch64", b"another file").is_err());
    assert!(verify_successor_download_with(&keys, &s, "windows-x86_64", DMG).unwrap_err().contains("no download"));
    // A download signed by an untrusted key (the block itself is good).
    let mut b = block(&u2);
    b["platforms"]["darwin-aarch64"]["signature"] = json!(b64(&other.sign(DMG, "K5.dmg", "0.47.0")));
    let s = verified(check_successor_with(&keys, &manifest("0.46.16", Some(signed(&u2, b, "0.46.16"))), SUCCESSOR_URL_ALLOW));
    assert!(verify_successor_download_with(&keys, &s, "darwin-aarch64", DMG).is_err());
}

/// An app on 0.46.15 or older reads latest.json with the K2 verifier (and
/// the Tauri plugin's own parse; that one is proven in src-tauri): the
/// successor block changes nothing about the update it installs.
#[test]
fn successor_block_leaves_the_app_update_verify_unchanged() {
    let u2 = new_key();
    let keys = [u2.trusted("primary")];
    // This build's brand's app name (K2.app.tar.gz for brand k2).
    let name = format!("{APP_STEM}.app.tar.gz");
    let url = &format!("https://dl.invalid/releases/download/v0.46.16/{name}");
    let data = b"app bundle";
    let mut raw = json!({ "version": "0.46.16", "platforms": { "darwin-aarch64": {
        "signature": "u1", "url": url,
        "k2_signatures": { u2.id(): b64(&u2.sign(data, &name, "0.46.16")) } } } });
    verify_app_update_with(&keys, &raw, url, "0.46.16", data).expect("without the block");
    raw["successor"] = signed(&u2, block(&u2), "0.46.16");
    verify_app_update_with(&keys, &raw, url, "0.46.16", data).expect("with the block");
}

/// The allow-list has three copies: here, the release script, the signer.
#[test]
fn successor_allow_list_copies_are_equal() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let want: Vec<String> = SUCCESSOR_URL_ALLOW.iter().map(|s| s.to_string()).collect();
    for rel in ["scripts/successor-block.py", "scripts/k2sign/k2sign.py"] {
        let text = std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let line = text
            .lines()
            .find(|l| l.starts_with("SUCCESSOR_URL_ALLOW = ("))
            .unwrap_or_else(|| panic!("{rel} has no SUCCESSOR_URL_ALLOW = (...) line"));
        let got: Vec<String> = line
            .split('"')
            .enumerate()
            .filter(|(i, _)| i % 2 == 1)
            .map(|(_, s)| s.to_string())
            .collect();
        assert_eq!(got, want, "{rel}");
    }
}

#[test]
fn successor_this_target_uses_the_tauri_names() {
    let t = this_target();
    assert!(!t.starts_with("macos-"), "{t}");
    if cfg!(target_os = "macos") {
        assert!(t.starts_with("darwin-"), "{t}");
    }
}

/// `minReceiver` (handover v2.1 V5): signed like every key, a SemVer
/// version (a pre-release allowed), absent = none; anything else refuses
/// the whole block.
#[test]
fn successor_min_receiver_is_signed_and_must_be_a_version() {
    let u2 = new_key();
    let keys = [u2.trusted("primary")];
    let s = verified(check_successor_with(&keys, &manifest("0.46.20", Some(signed(&u2, block(&u2), "0.46.20"))), SUCCESSOR_URL_ALLOW));
    assert_eq!(s.min_receiver, None, "absent: no floor from the block");
    for ok in ["0.47.0", "0.47.2", "0.47.0-rc.3", "1.0.0-alpha.beta-1+build.7", "10.20.30"] {
        let mut b = block(&u2);
        b["minReceiver"] = json!(ok);
        b["minFrom"] = json!("0.46.20");
        let s = verified(check_successor_with(&keys, &manifest("0.46.20", Some(signed(&u2, b, "0.46.20"))), SUCCESSOR_URL_ALLOW));
        assert_eq!(s.min_receiver.as_deref(), Some(ok));
        assert_eq!(s.min_from.as_deref(), Some("0.46.20"));
        assert_eq!(s.offer("darwin-aarch64", "0.46.19", 0), SuccessorOffer::BelowMinFrom);
        assert_eq!(s.offer("darwin-aarch64", "0.46.20", 0), SuccessorOffer::Offered);
    }
    for bad in ["v0.47.0", "0.47", "0.047.0", "0.47.0-", "0.47.0-rc..1", "0.47.0-01", "0.47.0+", "soon", "0.47.0-rc_1"] {
        let mut b = block(&u2);
        b["minReceiver"] = json!(bad);
        let e = refused(check_successor_with(&keys, &manifest("0.46.20", Some(signed(&u2, b, "0.46.20"))), SUCCESSOR_URL_ALLOW));
        assert!(e.contains("minReceiver"), "{bad:?}: {e}");
    }
    let mut b = block(&u2);
    b["minReceiver"] = json!(47);
    assert!(refused(check_successor_with(&keys, &manifest("0.46.20", Some(signed(&u2, b, "0.46.20"))), SUCCESSOR_URL_ALLOW)).contains("minReceiver"));
    // Lowered after signing: a tampered block.
    let mut b = block(&u2);
    b["minReceiver"] = json!("0.47.2");
    let mut t = signed(&u2, b, "0.46.20");
    t["minReceiver"] = json!("0.47.0");
    assert!(refused(check_successor_with(&keys, &manifest("0.46.20", Some(t)), SUCCESSOR_URL_ALLOW)).contains("successor signature"));
}

/// The 0.47.3 rehearsal note (scripts/release-exceptions.tsv defers the
/// Intel Mac app): it names darwin-aarch64 only. An Intel Mac (target
/// darwin-x86_64) is never offered the arm64 disk image: the platform key is
/// matched exactly, with no fallback to another arch, past notBefore and at
/// any running version (Kessel Steward 12-09, point 3a). The same holds the
/// other way, so the match is exact, not "first entry wins".
#[test]
fn successor_an_apple_silicon_only_note_is_never_offered_to_an_intel_mac() {
    let u2 = new_key();
    let keys = [u2.trusted("primary")];
    let mut b = block(&u2);
    b["version"] = json!("0.47.3");
    b["platforms"] = json!({
        "darwin-aarch64": { "url": DMG_URL, "signature": b64(&u2.sign(DMG, "K5.dmg", "0.47.3")) },
    });
    b["notBefore"] = json!(1_800_000_000i64);
    let s = verified(check_successor_with(&keys, &manifest("0.46.20", Some(signed(&u2, b, "0.46.20"))), SUCCESSOR_URL_ALLOW));
    let later = 1_900_000_000i64;
    assert_eq!(s.offer("darwin-aarch64", "0.46.20", later), SuccessorOffer::Offered);
    for intel in ["darwin-x86_64", "darwin-x86_64-app", "darwin-x86"] {
        for running in ["0.46.20", "0.46.19", "9.9.9"] {
            assert_eq!(s.offer(intel, running, later), SuccessorOffer::NoPlatform, "{intel} at {running}");
            assert_eq!(s.offer(intel, running, 0), SuccessorOffer::NoPlatform, "{intel} before notBefore");
        }
    }
    assert_eq!(s.offer("darwin-x86_64", "0.46.20", later).code(), "no_platform");
    assert!(!s.offer("darwin-x86_64", "0.46.20", later).offered());

    // An Intel-only note: Apple silicon gets NoPlatform too (exact match).
    let mut x = block(&u2);
    x["platforms"] = json!({
        "darwin-x86_64": { "url": DMG_URL, "signature": b64(&u2.sign(DMG, "K5.dmg", "0.47.0")) },
    });
    let s = verified(check_successor_with(&keys, &manifest("0.46.20", Some(signed(&u2, x, "0.46.20"))), SUCCESSOR_URL_ALLOW));
    assert_eq!(s.offer("darwin-aarch64", "0.46.20", later), SuccessorOffer::NoPlatform);
    assert_eq!(s.offer("darwin-x86_64", "0.46.20", later), SuccessorOffer::Offered);
}

/// The target an Intel Mac build computes is darwin-x86_64 exactly (what a
/// note must name for it), and every build's target is its own arch.
#[test]
fn successor_this_target_is_the_build_arch_exactly() {
    let t = this_target();
    let want_os = match std::env::consts::OS {
        "macos" => "darwin",
        o => o,
    };
    assert_eq!(t, format!("{want_os}-{}", std::env::consts::ARCH));
    if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        assert_eq!(t, "darwin-x86_64");
    }
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert_eq!(t, "darwin-aarch64");
    }
}
