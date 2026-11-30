//! The successor signal on the daemon, with throwaway keys (nothing here
//! reads a real secret key).

use super::*;
use base64::Engine as _;
use sha2::{Digest, Sha256};

struct TestKey {
    seed: [u8; 32],
    id: [u8; 8],
    line: String,
}

fn test_key(tag: &str) -> TestKey {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_nanos();
    let salt = format!("{tag}:{nanos}:{}:{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
    let seed: [u8; 32] = Sha256::digest(format!("seed:{salt}").as_bytes()).into();
    let mut id = [0u8; 8];
    id.copy_from_slice(&Sha256::digest(format!("id:{salt}").as_bytes())[..8]);
    let line = k2_root_proto::testsign::public_key_b64(&seed, id);
    TestKey { seed, id, line }
}

impl TestKey {
    fn trusted(&self) -> TrustedKey {
        TrustedKey {
            role: "primary",
            key_id: Box::leak(k2_release_keys::key_id_of(&self.line).expect("id").into_boxed_str()),
            public_key_b64: Box::leak(self.line.clone().into_boxed_str()),
        }
    }
    fn id(&self) -> String {
        k2_release_keys::key_id_of(&self.line).expect("id")
    }
    fn sign(&self, data: &[u8], file: &str, version: &str) -> String {
        let tc = format!("timestamp:1795000000\tfile:{file}\tversion:{version}");
        k2_root_proto::testsign::sign(&self.seed, self.id, data, &tc)
    }
}

/// A scratch folder removed on drop.
struct TmpDir(PathBuf);

impl TmpDir {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "k2-successor-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("scratch dir");
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s)
}

/// daemon-latest.json for 0.46.16 with a successor block signed by `k`
/// (or unsigned), as release.sh Step 8.6 writes it.
fn manifest_with(k: &TestKey, signed: bool, edit: impl FnOnce(&mut Value)) -> Value {
    let dmg = b"K5 disk image";
    let mut block = json!({
        "name": "K5",
        "version": "0.47.0",
        "bundleId": "dev.k5.app",
        "whyUrl": "https://k5.dev/k2-to-k5",
        "platforms": {
            "darwin-aarch64": {
                "url": "https://github.com/Alakazam-211/K5/releases/download/v0.47.0/K5.dmg",
                "signature": b64(&k.sign(dmg, "K5.dmg", "0.47.0")),
            },
        },
    });
    edit(&mut block);
    if signed {
        let bytes = k2_release_keys::successor_canonical_bytes(&block).expect("canonical");
        block["k2_signatures"] = json!({ k.id(): b64(&k.sign(&bytes, k2_release_keys::SUCCESSOR_ASSET, "0.46.16")) });
    }
    json!({
        "version": "0.46.16",
        "pub_date": "2026-11-17T00:00:00Z",
        "artifacts": { "macos-aarch64": { "url": "https://x/bin", "sig": "https://x/bin.sig", "sha256": "00" } },
        "successor": block,
    })
}

fn app_host(now: i64) -> Host<'static> {
    Host { install_kind: "bundled-app", running: "0.46.16", target: "darwin-aarch64", now }
}

#[test]
fn successor_a_signed_block_is_kept_and_the_app_host_is_offered_it() {
    let dir = TmpDir::new();
    let path = dir.path().join("successor.json");
    let k = test_key("ok");
    let keys = [k.trusted()];
    let m = manifest_with(&k, true, |_| {});
    assert!(record_with(&keys, &m, &path), "a new block is a change");
    assert!(!record_with(&keys, &m, &path), "the same block again is not");
    let s = load_with(&keys, &path).expect("the kept block verifies");
    let v = status_json(Some(&s), &app_host(0), false, false);
    assert_eq!(v["offered"], json!(true), "{v}");
    assert_eq!(v["reason"], json!("offered"));
    assert_eq!(v["name"], json!("K5"));
    assert_eq!(v["version"], json!("0.47.0"));
    assert_eq!(v["whyUrl"], json!("https://k5.dev/k2-to-k5"));
    assert_eq!(v["ready"], json!({ "keychainShared": false, "carryExported": false }));
    assert_eq!(v["takenOver"], json!(false));
    assert_eq!(v["headless"], json!(false));
    // Nothing in the status is free text for people.
    for gone in ["notes", "download", "required"] {
        assert!(v.get(gone).is_none(), "{gone}: {v}");
    }

    // Another OS (no platforms entry), before notBefore, below minFrom.
    let win = Host { target: "windows-x86_64", ..app_host(0) };
    assert_eq!(status_json(Some(&s), &win, false, false)["reason"], json!("no_platform"));
    let m2 = manifest_with(&k, true, |b| {
        b["notBefore"] = json!(1_900_000_000i64);
        b["minFrom"] = json!("0.46.17");
    });
    assert!(record_with(&keys, &m2, &path), "a changed block is a change");
    let s2 = load_with(&keys, &path).expect("verifies");
    assert_eq!(status_json(Some(&s2), &app_host(1_899_999_999), false, false)["reason"], json!("not_yet"));
    let v = status_json(Some(&s2), &app_host(1_900_000_000), false, false);
    assert_eq!((v["offered"].clone(), v["reason"].clone()), (json!(false), json!("below_min_from")));
    let newer = Host { running: "0.46.17", ..app_host(1_900_000_000) };
    assert_eq!(status_json(Some(&s2), &newer, false, false)["offered"], json!(true));
}

#[test]
fn successor_headless_daemons_are_never_offered_it_but_know_where_it_is() {
    let k = test_key("headless");
    let keys = [k.trusted()];
    let dir = TmpDir::new();
    let path = dir.path().join("successor.json");
    record_with(&keys, &manifest_with(&k, true, |_| {}), &path);
    let s = load_with(&keys, &path).expect("verifies");
    for kind in ["standalone", "package", "unknown"] {
        let host = Host { install_kind: kind, ..app_host(0) };
        let v = status_json(Some(&s), &host, false, false);
        assert_eq!(v["offered"], json!(false), "{kind}: {v}");
        assert_eq!(v["headless"], json!(true), "{kind}");
        assert_eq!(v["reason"], json!("headless"), "{kind}");
        assert_eq!(v["name"], json!("K5"), "{kind}: `k2 update` names it");
        assert_eq!(v["whyUrl"], json!("https://k5.dev/k2-to-k5"), "{kind}");
    }
}

#[test]
fn successor_tampered_unsigned_or_off_list_blocks_are_refused_and_show_nothing() {
    let (k, other) = (test_key("t"), test_key("other"));
    let keys = [k.trusted()];
    let dir = TmpDir::new();
    let path = dir.path().join("successor.json");

    // A good block first, so a refusal is seen to drop it.
    assert!(record_with(&keys, &manifest_with(&k, true, |_| {}), &path));
    let mut tampered = manifest_with(&k, true, |_| {});
    tampered["successor"]["whyUrl"] = json!("https://k5.dev/phish");
    assert!(record_with(&keys, &tampered, &path), "a refused block drops the kept one");
    assert!(!path.exists());
    assert!(load_with(&keys, &path).is_none());
    assert_eq!(status_json(None, &app_host(0), false, false)["offered"], json!(false));
    assert_eq!(status_json(None, &app_host(0), false, false)["name"], Value::Null);

    for (why, m) in [
        ("unsigned", manifest_with(&k, false, |_| {})),
        ("untrusted key", manifest_with(&other, true, |_| {})),
        ("http whyUrl", manifest_with(&k, true, |b| b["whyUrl"] = json!("http://k5.dev/k2-to-k5"))),
        ("off-list host", manifest_with(&k, true, |b| b["whyUrl"] = json!("https://k5-download.example/x"))),
        (
            "off-list download",
            manifest_with(&k, true, |b| {
                b["platforms"]["darwin-aarch64"]["url"] = json!("https://evil.example/K5.dmg");
            }),
        ),
    ] {
        assert!(!record_with(&keys, &m, &path), "{why}: nothing kept, nothing changed");
        assert!(!path.exists(), "{why}");
        assert!(matches!(
            k2_release_keys::check_successor_with(&keys, &m, k2_release_keys::SUCCESSOR_URL_ALLOW),
            SuccessorCheck::Refused(_)
        ), "{why}");
    }

    // The kept file edited on disk: re-verified on read, shows nothing.
    record_with(&keys, &manifest_with(&k, true, |_| {}), &path);
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&path).expect("kept")).expect("json");
    kept["block"]["whyUrl"] = json!("https://k5.dev/phish");
    std::fs::write(&path, kept.to_string()).expect("edit");
    assert!(load_with(&keys, &path).is_none(), "an edited file is refused");
    // Replayed under another manifest version: refused too.
    record_with(&keys, &manifest_with(&k, true, |_| {}), &path);
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&path).expect("kept")).expect("json");
    kept["manifestVersion"] = json!("0.46.17");
    std::fs::write(&path, kept.to_string()).expect("edit");
    assert!(load_with(&keys, &path).is_none());
}

#[test]
fn successor_a_manifest_without_the_field_changes_nothing() {
    let k = test_key("absent");
    let keys = [k.trusted()];
    let dir = TmpDir::new();
    let path = dir.path().join("successor.json");
    let mut m = manifest_with(&k, true, |_| {});
    m.as_object_mut().expect("obj").remove("successor");
    assert!(!record_with(&keys, &m, &path), "absent and nothing kept: no change, no frame");
    assert!(!path.exists());
    // And the update decision is the one it always was.
    let parsed = crate::update_routes::DaemonManifest::parse(m.to_string().as_bytes()).expect("parse");
    assert!(parsed.successor.is_none());
}

/// A 0.46.15 daemon parses daemon-latest.json with this struct (frozen
/// copy, no `successor` field, no `deny_unknown_fields`): a manifest WITH
/// the block still parses and gives the same update.
#[test]
fn successor_an_old_daemon_parser_ignores_the_field() {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct OldArtifact {
        url: String,
        sig: String,
        sha256: String,
        #[serde(default)]
        sig2: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct OldDaemonManifest {
        version: String,
        #[serde(default)]
        pub_date: String,
        artifacts: std::collections::HashMap<String, OldArtifact>,
        #[serde(default)]
        notes: Option<String>,
    }
    let k = test_key("old");
    let m = manifest_with(&k, true, |b| b["laterField"] = json!({ "x": 1 }));
    let old: OldDaemonManifest = serde_json::from_str(&m.to_string()).expect("a 0.46.15 daemon still parses it");
    assert_eq!(old.version, "0.46.16");
    assert_eq!(old.artifacts["macos-aarch64"].url, "https://x/bin");
    let new = crate::update_routes::DaemonManifest::parse(m.to_string().as_bytes()).expect("parse");
    assert!(new.successor.is_some());
    let r = crate::update_routes::decide_check("0.46.15", &new, "bundled-app");
    assert!(r.available, "the K2 update is still offered beside the successor (never forced)");
}

#[test]
fn successor_hide_and_show_are_per_person() {
    let dir = TmpDir::new();
    let path = dir.path().join("hidden.json");
    assert!(!is_hidden_at(&path, "owner"));
    assert!(set_hidden_at(&path, "owner", true).expect("hide"));
    assert!(!set_hidden_at(&path, "owner", true).expect("hide again"), "no change, no frame");
    assert!(is_hidden_at(&path, "owner"));
    assert!(!is_hidden_at(&path, "anna"), "the owner's hide is the owner's");
    assert!(set_hidden_at(&path, "owner", false).expect("show"));
    assert!(!is_hidden_at(&path, "owner"));
}

#[test]
fn successor_routes_through_the_handler_on_a_temp_home() {
    let _home = crate::test_support::TempHome::new();
    let mut rx = crate::session_events::sender().subscribe();
    let owner = Actor::owner_token();

    let r = handle(false, STATUS_PATH, Some(&owner));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["offered"], json!(false));
    assert_eq!(v["reason"], json!("none"), "no manifest seen yet: {v}");
    assert_eq!(v["hidden"], json!(false));

    let r = handle(true, HIDE_PATH, Some(&owner));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(serde_json::from_str::<Value>(&r.body).expect("json")["hidden"], json!(true));
    let mut saw = false;
    while let Ok(ev) = rx.try_recv() {
        if let SessionEvent::SuccessorChanged { person } = ev {
            saw |= person.as_deref() == Some("owner");
        }
    }
    assert!(saw, "hide sends successor_changed to the owner");
    let v: Value = serde_json::from_str(&handle(false, STATUS_PATH, Some(&owner)).body).expect("json");
    assert_eq!(v["hidden"], json!(true), "persisted");
    let v: Value = serde_json::from_str(&handle(false, STATUS_PATH, None).body).expect("json");
    assert_eq!(v["hidden"], json!(false), "no person, no hide");
    let r = handle(true, SHOW_PATH, Some(&owner));
    assert_eq!(serde_json::from_str::<Value>(&r.body).expect("json")["hidden"], json!(false));

    assert_eq!(handle(false, HIDE_PATH, Some(&owner)).status, "405 Method Not Allowed");
    assert_eq!(handle(true, STATUS_PATH, Some(&owner)).status, "405 Method Not Allowed");
    assert_eq!(handle(true, HIDE_PATH, None).status, "403 Forbidden");
    // The production keys never trust a throwaway key: a manifest signed
    // with one is refused by the real path and nothing is kept.
    let k = test_key("prod");
    record_from_manifest(&manifest_with(&k, true, |_| {}));
    assert!(known().is_none());
    assert_eq!(summary_json(), Value::Null);
}

#[cfg(k2_bridge_serve)]
/// daemon-latest.json at `version` whose block names `min_receiver`,
/// signed by `k` for that manifest version (what release.sh writes).
fn manifest_min_receiver(k: &TestKey, version: &str, min_receiver: &str) -> Value {
    let mut m = manifest_with(k, false, |b| {
        b["minFrom"] = json!("0.46.20");
        b["minReceiver"] = json!(min_receiver);
    });
    let mut block = m["successor"].clone();
    let bytes = k2_release_keys::successor_canonical_bytes(&block).expect("canonical");
    block["k2_signatures"] = json!({ k.id(): b64(&k.sign(&bytes, k2_release_keys::SUCCESSOR_ASSET, version)) });
    m["successor"] = block;
    m["version"] = json!(version);
    m
}

/// T48 (handover v2.1 V5), through the daemon's own path: a verified
/// block's minReceiver raises the floor; a replayed older signed block, a
/// lower one, a tampered one and an edited kept file never lower it; the
/// receiver compare follows SemVer (an RC is below its release).
#[cfg(k2_bridge_serve)]
#[test]
fn successor_min_receiver_raises_the_handover_floor_and_nothing_lowers_it() {
    use k2_core::k5_bridge::version::{accept_min_receiver, current_floor, meets_floor, MemFloor, Version};
    let dir = TmpDir::new();
    let path = dir.path().join("successor.json");
    let k = test_key("floor");
    let keys = [k.trusted()];
    let store = MemFloor::default();
    let mut floor = |m: &str| accept_min_receiver(&store, m).map(|_| ());
    let v = |s: &str| Version::parse(s).expect("version");

    // Nothing accepted yet: the built-in 0.47.0. A 0.46.99 or an RC of
    // 0.47.0 helper is below it.
    assert_eq!(current_floor(&store).expect("floor"), v("0.47.0"));
    assert!(!meets_floor("0.46.99", &current_floor(&store).expect("floor")));
    assert!(!meets_floor("0.47.0-rc.3", &current_floor(&store).expect("floor")));
    assert!(meets_floor("0.47.0", &current_floor(&store).expect("floor")));

    // A block naming a floor below the built-in one changes nothing.
    let low = manifest_min_receiver(&k, "0.46.20", "0.46.99");
    assert!(record_with_floor(&keys, &low, &path, &mut floor));
    assert_eq!(current_floor(&store).expect("floor"), v("0.47.0"));

    // The release's block raises it to 0.47.2.
    let raised = manifest_min_receiver(&k, "0.46.21", "0.47.2");
    assert!(record_with_floor(&keys, &raised, &path, &mut floor));
    assert_eq!(current_floor(&store).expect("floor"), v("0.47.2"));
    assert!(!meets_floor("0.47.1", &current_floor(&store).expect("floor")));
    assert!(!meets_floor("0.47.2-rc.1", &current_floor(&store).expect("floor")));
    assert!(meets_floor("0.47.2+build.9", &current_floor(&store).expect("floor")));

    // The older signed manifest replayed (a valid block for its own
    // version): kept as the latest record, the floor stays 0.47.2.
    let replayed = manifest_min_receiver(&k, "0.46.20", "0.47.0");
    assert!(record_with_floor(&keys, &replayed, &path, &mut floor));
    assert_eq!(current_floor(&store).expect("floor"), v("0.47.2"), "a replayed block never lowers the floor");
    assert!(record_with_floor(&keys, &low, &path, &mut floor));
    assert_eq!(current_floor(&store).expect("floor"), v("0.47.2"));

    // minReceiver lowered after signing: refused, never reaches the floor.
    let mut tampered = manifest_min_receiver(&k, "0.46.22", "0.47.5");
    tampered["successor"]["minReceiver"] = json!("0.47.0");
    record_with_floor(&keys, &tampered, &path, &mut floor);
    assert!(load_with(&keys, &path).is_none());
    assert_eq!(current_floor(&store).expect("floor"), v("0.47.2"));
    // And raised after signing: refused too (only a signed value counts).
    let mut tampered = manifest_min_receiver(&k, "0.46.22", "0.47.0");
    tampered["successor"]["minReceiver"] = json!("9.0.0");
    record_with_floor(&keys, &tampered, &path, &mut floor);
    assert_eq!(current_floor(&store).expect("floor"), v("0.47.2"));

    // The kept file edited to a lower floor: the file never feeds the
    // floor, and its edited block is refused on read.
    assert!(record_with_floor(&keys, &raised, &path, &mut floor));
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&path).expect("kept")).expect("json");
    kept["block"]["minReceiver"] = json!("0.47.0");
    std::fs::write(&path, kept.to_string()).expect("edit");
    assert!(load_with(&keys, &path).is_none());
    assert_eq!(current_floor(&store).expect("floor"), v("0.47.2"));

    // A stored floor that doesn't parse is an error, never "no floor".
    *store.0.lock().expect("lock") = Some("not a version".into());
    assert!(current_floor(&store).is_err());
}
