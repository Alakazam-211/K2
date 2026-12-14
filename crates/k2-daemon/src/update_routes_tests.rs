use super::*;

/// A build with no update feed refuses check and start with
/// `updates_off`; one with a feed (brand/k2) answers as before.
#[test]
fn a_build_with_no_feed_never_updates_itself() {
    let r = updates_off_refusal_for(false).expect("refused");
    assert_eq!(r.status, "409 Conflict");
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["error"]["code"], "updates_off");
    assert!(updates_off_refusal_for(true).is_none());
    assert_eq!(updates_off_refusal().is_none(), k2_core::brand::package::AUTO_UPDATE);
}

/// The host name in the "app isn't running" message is read as
/// `K5_HOSTNAME` first and `K2SO_HOSTNAME` after it.
#[test]
fn the_app_not_running_message_names_the_host_under_either_name() {
    assert_eq!(HOSTNAME_NAMES, &["K5_HOSTNAME", "K2SO_HOSTNAME"]);
    let _new_unset = k2_core::test_env::EnvVar::remove("K5_HOSTNAME");
    let _old = k2_core::test_env::EnvVar::set("K2SO_HOSTNAME", "old-box");
    assert_eq!(app_not_running_msg(), "K2.app isn't running on old-box — open it there, or update on the machine.");
    let _new = k2_core::test_env::EnvVar::set("K5_HOSTNAME", "new-box");
    assert_eq!(app_not_running_msg(), "K2.app isn't running on new-box — open it there, or update on the machine.");
}
use std::cmp::Ordering;

// ── Manifest parse ──────────────────────────────────────────────

const SAMPLE_MANIFEST: &str = r#"{
      "version": "0.40.0",
      "pub_date": "2026-06-05T00:00:00Z",
      "notes": "shiny new daemon",
      "artifacts": {
        "macos-aarch64": {
          "url": "https://releases.k2.dev/k2-daemon-macos-aarch64",
          "sig": "https://releases.k2.dev/k2-daemon-macos-aarch64.sig",
          "sha256": "abc123"
        },
        "linux-x86_64": {
          "url": "https://releases.k2.dev/k2-daemon-linux-x86_64",
          "sig": "https://releases.k2.dev/k2-daemon-linux-x86_64.sig",
          "sha256": "def456"
        }
      }
    }"#;

/// Both manifest-URL overrides removed for the guard's life (shared env
/// lock held; previous values restored on drop, LIFO).
struct ManifestUrlEnv {
    _k2so: k2_core::test_env::EnvVar,
    _k2: k2_core::test_env::EnvVar,
    _k5: k2_core::test_env::EnvVar,
}

impl ManifestUrlEnv {
    fn unset() -> Self {
        let k5 = k2_core::test_env::EnvVar::remove("K5_DAEMON_MANIFEST_URL");
        let k2 = k2_core::test_env::EnvVar::remove("K2_DAEMON_MANIFEST_URL");
        let k2so = k2_core::test_env::EnvVar::remove("K2SO_DAEMON_MANIFEST_URL");
        Self { _k2so: k2so, _k2: k2, _k5: k5 }
    }
}

/// The manifest URL is read as `K5_` first, then `K2_`, then `K2SO_`.
#[test]
fn the_manifest_url_override_is_read_newest_name_first() {
    let _env = ManifestUrlEnv::unset();
    let _old = k2_core::test_env::EnvVar::set("K2SO_DAEMON_MANIFEST_URL", "http://k2so.invalid/m.json");
    assert_eq!(manifest_url(), "http://k2so.invalid/m.json");
    let _mid = k2_core::test_env::EnvVar::set("K2_DAEMON_MANIFEST_URL", "http://k2.invalid/m.json");
    assert_eq!(manifest_url(), "http://k2.invalid/m.json");
    let _new = k2_core::test_env::EnvVar::set("K5_DAEMON_MANIFEST_URL", "http://k5.invalid/m.json");
    assert_eq!(manifest_url(), "http://k5.invalid/m.json");
}

#[cfg(not(feature = "airgap"))]
#[test]
fn default_manifest_url_pings_github_releases() {
    use k2_core::update_channel::Channel;
    let _env = ManifestUrlEnv::unset();
    // A release (x.y.z) whose person never touched "Get beta updates" asks
    // the stable feed, whatever version this tree carries right now: an rc's
    // release commit leaves x.y.z-rc.n, and an rc build asks the beta feed.
    let kind = crate::boot_status::install_kind();
    assert_eq!(channel_for(None, "0.47.5", kind), Channel::Stable, "a release's default is the stable feed");
    assert_eq!(manifest_url_for(Channel::Stable), k2_core::brand::DAEMON_FEED_URL);
    // And this build: the pointer of its own channel.
    let url = manifest_url();
    assert_eq!(url, manifest_url_for(channel_for(None, current_version(), kind)), "got {url}");
    if !current_version().contains("-rc.") {
        assert_eq!(
            url, k2_core::brand::DAEMON_FEED_URL,
            "cloud daemon must ping GitHub for update availability; got {url}"
        );
    }
}

#[cfg(feature = "airgap")]
#[test]
fn baked_airgap_has_no_github_update_ping_url() {
    let _env = ManifestUrlEnv::unset();
    let url = manifest_url();
    assert!(
        url.is_empty(),
        "airgap compile must not default to a GitHub ping URL; got {url}"
    );
    assert!(
        !url.contains("github.com"),
        "airgap compile must not embed github.com in the default ping; got {url}"
    );
    let r = handle_check();
    assert_eq!(r.status, "403 Forbidden", "body={}", r.body);
    assert!(
        r.body.contains("K2_AIRGAP=1"),
        "baked check refuse must still name the env; body={}",
        r.body
    );
}

#[test]
fn manifest_parses_full_shape() {
    let m = DaemonManifest::parse(SAMPLE_MANIFEST.as_bytes()).expect("parse");
    assert_eq!(m.version, "0.40.0");
    assert_eq!(m.notes.as_deref(), Some("shiny new daemon"));
    assert_eq!(m.artifacts.len(), 2);
    let a = m.artifacts.get("macos-aarch64").expect("macos artifact");
    assert_eq!(a.sha256, "abc123");
    assert!(a.url.ends_with("k2-daemon-macos-aarch64"));
    assert!(a.sig.ends_with(".sig"));
}

#[test]
fn manifest_sig_is_a_url_not_inline_signature() {
    // CONTRACT LOCK (0.39.34 root-cause regression): the daemon
    // downloads `artifact.sig` as a URL (fetch_bytes). The manifest
    // MUST therefore carry a URL in `sig`, never the inline base64
    // minisign blob. release.sh once wrote the inline content here,
    // which the downloader handed to reqwest → invalid-URL builder
    // error → every self-update failed at "download sig". If a future
    // change reverts to inline, this fails.
    let m = DaemonManifest::parse(SAMPLE_MANIFEST.as_bytes()).expect("parse");
    for (key, a) in &m.artifacts {
        assert!(
            a.sig.starts_with("http://") || a.sig.starts_with("https://"),
            "artifact {key} sig must be a URL (downloaded by fetch_bytes), got: {}",
            a.sig
        );
        assert!(
            a.sig.ends_with(".sig"),
            "artifact {key} sig URL should point at the .sig asset, got: {}",
            a.sig
        );
    }
}

#[test]
fn manifest_rejects_malformed_json() {
    let err = DaemonManifest::parse(b"{not json").unwrap_err();
    assert!(err.contains("invalid daemon-latest.json"), "err={err}");
}

#[test]
fn manifest_notes_optional() {
    let m =
        DaemonManifest::parse(br#"{"version":"1.0.0","artifacts":{}}"#).expect("parse minimal");
    assert!(m.notes.is_none());
    assert!(m.artifacts.is_empty());
}

// ── Version compare ─────────────────────────────────────────────

#[test]
fn compare_versions_numeric_ordering() {
    assert_eq!(compare_versions("0.39.32", "0.40.0"), Ordering::Less);
    assert_eq!(compare_versions("0.40.0", "0.39.32"), Ordering::Greater);
    assert_eq!(compare_versions("1.2.3", "1.2.3"), Ordering::Equal);
    // numeric, not lexicographic: 0.39.9 < 0.39.10
    assert_eq!(compare_versions("0.39.9", "0.39.10"), Ordering::Less);
    // longest-wins on prefix tie
    assert_eq!(compare_versions("1.2.0", "1.2.0.1"), Ordering::Less);
}

#[test]
fn compare_versions_malformed_components_are_zero() {
    // A malformed component must never spuriously report an upgrade.
    assert_eq!(compare_versions("1.x.3", "1.0.3"), Ordering::Equal);
    assert_eq!(compare_versions("garbage", "0.0.0"), Ordering::Equal);
}

#[test]
fn compare_versions_prerelease_ordering() {
    // THE canonical rule: a prerelease sorts BEFORE its release, which
    // sorts before the next patch — 0.40.0-rc1 < 0.40.0 < 0.40.1.
    assert_eq!(compare_versions("0.40.0-rc1", "0.40.0"), Ordering::Less);
    assert_eq!(compare_versions("0.40.0", "0.40.0-rc1"), Ordering::Greater);
    assert_eq!(compare_versions("0.40.0", "0.40.1"), Ordering::Less);
    assert_eq!(compare_versions("0.40.0-rc1", "0.40.1"), Ordering::Less);
    assert_eq!(compare_versions("0.40.1", "0.40.0-rc1"), Ordering::Greater);

    // A later prerelease of the SAME release sorts after an earlier one.
    assert_eq!(compare_versions("0.40.0-rc1", "0.40.0-rc2"), Ordering::Less);
    assert_eq!(
        compare_versions("0.40.0-rc2", "0.40.0-rc1"),
        Ordering::Greater
    );

    // A prerelease of a HIGHER release still beats a lower bare release.
    assert_eq!(compare_versions("0.41.0-rc1", "0.40.0"), Ordering::Greater);
}

#[test]
fn compare_versions_prerelease_equality_and_metadata() {
    // Identical prereleases are Equal; build metadata is ignored.
    assert_eq!(
        compare_versions("0.40.0-rc1", "0.40.0-rc1"),
        Ordering::Equal
    );
    assert_eq!(compare_versions("0.40.0+build7", "0.40.0"), Ordering::Equal);
    assert_eq!(
        compare_versions("0.40.0-rc1+abc", "0.40.0-rc1+xyz"),
        Ordering::Equal
    );
    // Leading 'v' is dropped.
    assert_eq!(compare_versions("v0.40.0", "0.40.0"), Ordering::Equal);
}

// ── decide_check `available` logic ──────────────────────────────

#[test]
fn decide_check_available_when_newer_and_artifact_present() {
    // Build a manifest whose only artifact is for THIS platform so the
    // decision is deterministic on whatever host runs the test.
    let mut artifacts = std::collections::HashMap::new();
    artifacts.insert(
        platform_key(),
        Artifact {
            url: "https://x/bin".into(),
            sig: "https://x/bin.sig".into(),
            sha256: "00".into(),
            sig2: None,
        },
    );
    let m = DaemonManifest {
        version: "0.46.999".into(),
        pub_date: String::new(),
        artifacts,
        notes: Some("n".into()),
        successor: None,
    };
    let r = decide_check("0.39.0", &m, "standalone");
    assert!(r.available, "newer + artifact ⇒ available");
    assert_eq!(r.latest, "0.46.999");
    assert_eq!(r.url.as_deref(), Some("https://x/bin"));
    assert_eq!(r.notes.as_deref(), Some("n"));
    assert_eq!(r.install_kind, "standalone");
}

/// A deferred leg (scripts/release-exceptions.tsv, 0.47.3): a manifest
/// with every platform's daemon EXCEPT this host's. A standalone or
/// unknown daemon is not offered an update (no artifact, so nothing to
/// download, verify or swap in, so no restart), is flagged
/// newer_no_artifact rather than "up to date", and never falls back to
/// another platform's file (no url). A bundled-app daemon still reports
/// the newer version (its app's own updater downloads): that is why a
/// release with a deferred leg holds K5's feed pointers (k5-feed.sh).
#[test]
fn decide_check_never_falls_back_to_another_platforms_daemon() {
    let mut artifacts = std::collections::HashMap::new();
    for key in ["macos-aarch64", "macos-x86_64", "linux-x86_64", "linux-aarch64", "windows-x86_64"] {
        if key != platform_key() {
            artifacts.insert(
                key.to_string(),
                Artifact {
                    url: format!("https://x/k2-daemon-{key}"),
                    sig: format!("https://x/k2-daemon-{key}.sig"),
                    sha256: "00".into(),
                    sig2: None,
                },
            );
        }
    }
    let m = DaemonManifest {
        version: "0.46.999".into(),
        pub_date: String::new(),
        artifacts,
        notes: None,
        successor: None,
    };
    assert!(m.artifact_for_current_platform().is_none(), "{}", platform_key());
    for kind in ["standalone", "unknown"] {
        let r = decide_check("0.46.998", &m, kind);
        assert!(!r.available, "{kind}: no artifact for {} ⇒ not available", platform_key());
        assert_eq!(r.url, None, "{kind}: never another platform's file");
        assert!(r.newer_no_artifact, "{kind}: behind, nothing to install");
        assert_eq!(r.platform, platform_key());
    }
    let r = decide_check("0.46.998", &m, "bundled-app");
    assert!(r.available && r.url.is_none() && !r.newer_no_artifact, "{r:?}");
}

/// A1 (prd-app-runtime-update-continuity-v1): a 0.46.4 manifest carries
/// the engine builds under their own `k2-app-engine-linux-<arch>` keys,
/// `Artifact`-shaped. This parser (and every older daemon's: no
/// `deny_unknown_fields`) reads it, and the platform artifact is still
/// the daemon's, never the engine's.
#[test]
fn a_manifest_with_engine_entries_still_gives_the_daemon_artifact() {
    let m = DaemonManifest::parse(include_bytes!("../../../tests/packaging/fixtures/daemon-latest-with-engine.json")).unwrap();
    for arch in ["x86_64", "aarch64"] {
        let d = &m.artifacts[&format!("linux-{arch}")];
        assert_eq!(d.url, format!("https://example.invalid/v9.9.9/k2-daemon-linux-{arch}"));
        assert!(!d.url.contains("app-engine") && !d.sha256.starts_with("e"), "{d:?}");
        let e = &m.artifacts[&crate::apps::engine_stage::manifest_key(arch)];
        assert_eq!(e.url, format!("https://example.invalid/v9.9.9/k2-app-engine-linux-{arch}"));
        assert_eq!(e.sig, format!("{}.sig", e.url));
    }
    if std::env::consts::OS == "linux" {
        let mine = m.artifact_for_current_platform().expect("this platform's daemon");
        assert!(mine.url.contains("/k2-daemon-linux-"), "{mine:?}");
    }
}

#[test]
fn decide_check_not_available_when_same_or_older() {
    let mut artifacts = std::collections::HashMap::new();
    artifacts.insert(
        platform_key(),
        Artifact {
            url: "https://x/bin".into(),
            sig: "https://x/bin.sig".into(),
            sha256: "00".into(),
            sig2: None,
        },
    );
    let m = DaemonManifest {
        version: "0.0.1".into(),
        pub_date: String::new(),
        artifacts,
        notes: None,
        successor: None,
    };
    // current is way newer than manifest ⇒ not available
    let r = decide_check("99.0.0", &m, "standalone");
    assert!(!r.available, "older manifest ⇒ not available");
}

#[test]
fn decide_check_not_available_when_no_artifact_for_platform() {
    // Newer version but the ONLY artifact is for a bogus platform.
    let mut artifacts = std::collections::HashMap::new();
    artifacts.insert(
        "someos-somearch".into(),
        Artifact {
            url: "https://x/bin".into(),
            sig: "https://x/bin.sig".into(),
            sha256: "00".into(),
            sig2: None,
        },
    );
    let m = DaemonManifest {
        version: "0.46.999".into(),
        pub_date: String::new(),
        artifacts,
        notes: None,
        successor: None,
    };
    let r = decide_check("0.1.0", &m, "standalone");
    assert!(
        !r.available,
        "no artifact for this platform ⇒ not available even though newer (standalone)"
    );
    assert!(r.url.is_none());
    // B4: but it is NOT "up to date" — flag the distinct state.
    assert!(
        r.newer_no_artifact,
        "standalone behind with no platform artifact ⇒ newer_no_artifact"
    );
    assert_eq!(r.platform, platform_key());

    // BUT a bundled-app host updates via its own Tauri updater, so a
    // missing daemon artifact must NOT suppress the offer — newer alone
    // is enough.
    let r_bundled = decide_check("0.1.0", &m, "bundled-app");
    assert!(
        r_bundled.available,
        "bundled-app: newer ⇒ available even with no daemon artifact"
    );
    assert_eq!(r_bundled.install_kind, "bundled-app");
    assert!(r_bundled.url.is_none(), "still no daemon artifact url");
    // B4: bundled-app never sets the missing-artifact flag.
    assert!(
        !r_bundled.newer_no_artifact,
        "bundled-app: missing daemon artifact is irrelevant ⇒ flag stays false"
    );
}

#[test]
fn decide_check_no_newer_no_artifact_when_current() {
    // Up to date (manifest == current) with no platform artifact must
    // NOT set newer_no_artifact — there's nothing newer.
    let mut artifacts = std::collections::HashMap::new();
    artifacts.insert(
        "someos-somearch".into(),
        Artifact {
            url: "https://x/bin".into(),
            sig: "https://x/bin.sig".into(),
            sha256: "00".into(),
            sig2: None,
        },
    );
    let m = DaemonManifest {
        version: "1.0.0".into(),
        pub_date: String::new(),
        artifacts,
        notes: None,
        successor: None,
    };
    let r = decide_check("1.0.0", &m, "standalone");
    assert!(!r.available);
    assert!(
        !r.newer_no_artifact,
        "same version ⇒ not newer ⇒ flag stays false"
    );
}

// ── sha256 ──────────────────────────────────────────────────────

#[test]
fn sha256_matches_known_vector() {
    // SHA-256("abc") = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
    let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert!(verify_sha256(b"abc", expected));
    assert!(
        verify_sha256(b"abc", &expected.to_uppercase()),
        "case-insensitive"
    );
    assert!(
        !verify_sha256(b"abcd", expected),
        "different data must fail"
    );
    assert!(!verify_sha256(b"abc", "deadbeef"), "wrong hash must fail");
}

// ── SS4: the daemon update needs sig2 (prd-security-sweep-0464-v1 T3) ──
//
// Throwaway keys made in the test: U1 (the retired key, as old daemons
// trust it), U2 + U3 (the new list). The 0.46.3 verifier is frozen
// below as it shipped, so "an old install accepts a dual-signed
// release" is proved against the real old logic, not a guess.

struct TestKey {
    seed: [u8; 32],
    id: [u8; 8],
    line: String,
}

fn test_key(tag: &str) -> TestKey {
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_nanos();
    let salt = format!("{tag}:{nanos}:{}:{}", std::process::id(), N.fetch_add(1, AtomicOrdering::SeqCst));
    let seed: [u8; 32] = Sha256::digest(format!("seed:{salt}").as_bytes()).into();
    let mut id = [0u8; 8];
    id.copy_from_slice(&Sha256::digest(format!("id:{salt}").as_bytes())[..8]);
    let line = k2_root_proto::testsign::public_key_b64(&seed, id);
    TestKey { seed, id, line }
}

impl TestKey {
    fn trusted(&self, role: &'static str) -> k2_release_keys::TrustedKey {
        k2_release_keys::TrustedKey {
            role,
            key_id: Box::leak(k2_release_keys::key_id_of(&self.line).expect("id").into_boxed_str()),
            public_key_b64: Box::leak(self.line.clone().into_boxed_str()),
        }
    }
    fn sign(&self, data: &[u8], tc: &str) -> String {
        k2_root_proto::testsign::sign(&self.seed, self.id, data, tc)
    }
}

/// 0.46.3's daemon check, frozen: `verify_minisign` against the one
/// embedded (wrapped) U1 key, then RH24 `signed_file_is_daemon`.
fn old_0463_accepts(u1_wrapped: &str, sig_str: &str, data: &[u8]) -> bool {
    use base64::Engine as _;
    let b = base64::engine::general_purpose::STANDARD;
    let pub_file = String::from_utf8(b.decode(u1_wrapped.trim()).expect("pk b64")).expect("pk utf8");
    let pk = minisign_verify::PublicKey::decode(pub_file.trim()).expect("pk");
    let mut sig_text = sig_str.trim().to_string();
    if !sig_text.starts_with("untrusted comment") {
        if let Ok(d) = b.decode(&sig_text) {
            if let Ok(inner) = String::from_utf8(d) {
                if inner.trim_start().starts_with("untrusted comment") {
                    sig_text = inner;
                }
            }
        }
    }
    let Ok(sig) = minisign_verify::Signature::decode(sig_text.trim()) else { return false };
    if pk.verify(data, &sig, false).is_err() {
        return false;
    }
    sig.trusted_comment().split(['\t', ' ']).find_map(|f| f.strip_prefix("file:")).is_some_and(|f| f.starts_with("k2-daemon-"))
}

/// A 0.46.3 daemon's `Artifact` (no `sig2`, no `deny_unknown_fields`).
#[derive(Deserialize)]
struct OldArtifact {
    url: String,
    sig: String,
    sha256: String,
}

fn dual_manifest(version: &str, platform: &str, sig2: bool) -> String {
    let base = format!("{}/v{version}", k2_core::brand::RELEASE_DOWNLOAD_BASE);
    let asset = daemon_asset_name(platform);
    let mut entry = serde_json::json!({
        "url": format!("{base}/{asset}"),
        "sig": format!("{base}/{asset}.sig"),
        "sha256": "ab".repeat(32),
    });
    if sig2 {
        entry["sig2"] = serde_json::json!(format!("{base}/{asset}.sig2"));
    }
    serde_json::json!({ "version": version, "pub_date": "", "artifacts": { platform: entry } }).to_string()
}

#[test]
fn daemon_update_a_dual_signed_release_is_accepted_by_old_and_new_daemons() {
    let (u1, u2, u3) = (test_key("u1"), test_key("u2"), test_key("u3"));
    let keys = [u2.trusted("primary"), u3.trusted("backup")];
    let platform = platform_key();
    let asset = daemon_asset_name(&platform);
    let bin = b"the new daemon".to_vec();
    // Exactly what release.sh / sign-daemon.sh publish: U1 in `sig`
    // (no version), U2 in `sig2` (with version).
    let sig_u1 = u1.sign(&bin, &format!("timestamp:1792800000\tfile:{asset}"));
    let sig_u2 = u2.sign(&bin, &format!("timestamp:1792800000\tfile:{asset}\tversion:0.46.4"));
    let raw = dual_manifest("0.46.4", &platform, true);

    // Old daemon: parses the new manifest and verifies `sig` with U1.
    let old: std::collections::HashMap<String, serde_json::Value> = serde_json::from_str(&raw).expect("json");
    let old_art: OldArtifact = serde_json::from_value(old["artifacts"][&platform].clone()).expect("a 0.46.3 daemon parses the new entry");
    assert!(old_art.sig.ends_with(".sig") && old_art.url.ends_with(&asset) && old_art.sha256.len() == 64);
    let u1_wrapped = k2_release_keys::tauri_pubkey(&u1.line).expect("wrapped U1");
    assert!(old_0463_accepts(&u1_wrapped, &sig_u1, &bin), "an install that trusts only U1 accepts the dual-signed release");

    // New daemon: reads `sig2`, verifies with the U2/U3 list.
    let m = DaemonManifest::parse(raw.as_bytes()).expect("parse");
    let art = m.artifact_for_current_platform().expect("artifact");
    assert!(art.sig2.as_deref().is_some_and(|s| s.ends_with(".sig2")));
    let v = verify_daemon_update(&keys, &bin, &sig_u2, &platform, &m.version).expect("an install that trusts only U2 accepts it");
    assert_eq!(v.role, "primary");
    // The backup key alone also works (U2 lost).
    let sig_u3 = u3.sign(&bin, &format!("timestamp:1\tfile:{asset}\tversion:0.46.4"));
    assert_eq!(verify_daemon_update(&keys, &bin, &sig_u3, &platform, "0.46.4").expect("U3").role, "backup");
    // sig2 round-trips through the manifest type; absent stays absent.
    let back = serde_json::to_value(art).expect("ser");
    assert!(back.get("sig2").is_some());
    let none = Artifact { url: "u".into(), sig: "s".into(), sha256: "x".into(), sig2: None };
    assert!(serde_json::to_value(&none).expect("ser").get("sig2").is_none(), "no sig2 key when absent");
}

#[test]
fn daemon_update_rollback_guard_refuses_older_and_same_unless_the_owner_asks() {
    // An older signed release served as "latest" (a replayed manifest).
    let e = rollback_guard("0.46.4", "0.46.5", false, false, true).unwrap_err();
    assert_eq!(e.status, "400 Bad Request");
    assert!(e.body.contains("older than") && e.body.contains("allowDowngrade"), "{}", e.body);
    // Admin asking: still no.
    let e = rollback_guard("0.46.4", "0.46.5", true, false, false).unwrap_err();
    assert_eq!(e.status, "403 Forbidden");
    assert_eq!(rollback_guard("0.46.4", "0.46.5", true, false, true).unwrap_or_else(|e| panic!("owner downgrade: {} {}", e.status, e.body)), true);
    // reinstall does not unlock a downgrade.
    assert!(rollback_guard("0.46.4", "0.46.5", false, true, true).is_err());
    // Same version: refused unless the owner reinstalls on purpose.
    assert!(rollback_guard("0.46.5", "0.46.5", false, false, true).unwrap_err().body.contains("the same as"));
    assert!(rollback_guard("0.46.5", "0.46.5", false, true, false).is_err());
    assert_eq!(rollback_guard("0.46.5", "0.46.5", false, true, true).unwrap_or_else(|e| panic!("owner reinstall: {} {}", e.status, e.body)), true);
    // allowDowngrade does not unlock a reinstall.
    assert!(rollback_guard("0.46.5", "0.46.5", true, false, true).is_err());
    // Newer: fine for anyone allowed to update, no override recorded.
    assert_eq!(rollback_guard("0.46.6", "0.46.5", false, false, false).unwrap_or_else(|e| panic!("newer: {} {}", e.status, e.body)), false);
    assert_eq!(rollback_guard("0.46.100", "0.46.10", false, false, false).unwrap_or_else(|e| panic!("newer: {} {}", e.status, e.body)), false);
    // 0.46.20: another product's version (0.47.0 is K5) is refused for
    // everyone, the owner asking for it on purpose too.
    if k2_core::brand::OTHER_PRODUCT_FROM.is_some() {
        for (allow, re) in [(false, false), (true, false), (false, true)] {
            let e = rollback_guard("0.47.0", "0.46.10", allow, re, true).expect_err("another product");
            assert!(e.status == "409 Conflict" && e.body.contains("other_product"), "{} {}", e.status, e.body);
        }
    }
    // Unparsable counts as older: refused.
    assert!(rollback_guard("junk", "0.46.5", false, false, true).is_err());
}

#[test]
fn daemon_update_apply_refuses_a_staged_rollback_without_the_owner_override() {
    let _g = clear_jobs_for_test();
    let dir = std::env::temp_dir().join(format!("k2-rollback-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let staged = dir.join("k2-daemon");
    std::fs::write(&staged, own_brand_bin(b"x")).expect("write");
    let older = "0.0.1";
    let id = create_job(older);
    update_job(&id, |j| {
        j.phase = Phase::Staged;
        j.staged_path = Some(staged.clone());
    });
    let e = prepare_apply(&id).err().expect("an older staged build is refused at apply");
    assert!(e.body.contains("older than"), "{}", e.body);
    update_job(&id, |j| j.version_override = true);
    if let Err(e) = prepare_apply(&id) {
        panic!("the owner's override applies: {} {}", e.status, e.body);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn daemon_update_a_u1_only_release_is_refused_before_any_download() {
    let _g = clear_jobs_for_test();
    let platform = platform_key();
    let raw = dual_manifest("0.46.3", &platform, false);
    let m = DaemonManifest::parse(raw.as_bytes()).expect("parse");
    let art = m.artifact_for_current_platform().expect("artifact").clone();
    assert!(art.sig2.is_none());
    let id = create_job("0.46.3");
    // The URLs point at github.com; the stage must fail BEFORE fetching.
    run_download_stage(&id, &art, "0.46.3");
    let j = get_job(&id).expect("job");
    assert_eq!(j.phase, Phase::Failed);
    let e = j.error.unwrap_or_default();
    assert!(e.contains("no sig2") && e.contains(k2_release_keys::FIRST_U2_SIGNED_VERSION), "{e}");
    assert_eq!(j.bytes, None, "nothing was downloaded");
}

#[test]
fn daemon_update_refuses_u1_as_sig2_other_platform_other_version_tampering_and_no_keys() {
    let (u1, u2) = (test_key("u1"), test_key("u2"));
    let keys = [u2.trusted("primary")];
    let platform = platform_key();
    let asset = daemon_asset_name(&platform);
    let bin = b"the new daemon".to_vec();
    let tc = format!("timestamp:1\tfile:{asset}\tversion:0.46.4");
    let good = u2.sign(&bin, &tc);
    verify_daemon_update(&keys, &bin, &good, &platform, "0.46.4").expect("control");

    let e = verify_daemon_update(&keys, &bin, &u1.sign(&bin, &tc), &platform, "0.46.4").unwrap_err();
    assert!(e.contains("doesn't trust"), "a U1 signature in sig2: {e}");
    let other = if platform.ends_with("x86_64") { platform.replace("x86_64", "aarch64") } else { platform.replace("aarch64", "x86_64") };
    assert!(verify_daemon_update(&keys, &bin, &good, &other, "0.46.4").unwrap_err().contains("names file"));
    let helper = u2.sign(&bin, "timestamp:1\tfile:k2-root-helper-linux-x86_64\tversion:0.46.4");
    assert!(verify_daemon_update(&keys, &bin, &helper, &platform, "0.46.4").is_err(), "another release file");
    assert!(verify_daemon_update(&keys, &bin, &good, &platform, "0.46.5").unwrap_err().contains("for version"), "an old build served as new");
    assert!(verify_daemon_update(&keys, b"evil daemon", &good, &platform, "0.46.4").is_err());
    let forged = good.replace("version:0.46.4", "version:0.46.5");
    assert!(verify_daemon_update(&keys, &bin, &forged, &platform, "0.46.5").is_err(), "an edited trusted comment");
    assert!(verify_daemon_update(&[], &bin, &good, &platform, "0.46.4").is_err());
    if k2_release_keys::UPDATER_KEYS.is_empty() {
        // Before the ceremony lands, the shipped list trusts nothing.
        assert!(verify_daemon_update(k2_release_keys::UPDATER_KEYS, &bin, &good, &platform, "0.46.4").is_err());
    }
}

// ── Job state machine ───────────────────────────────────────────

#[test]
fn job_lifecycle_create_get_update() {
    let _g = clear_jobs_for_test();
    let id = create_job("0.40.0");
    let j = get_job(&id).expect("job exists after create");
    assert_eq!(j.phase, Phase::Downloading);
    assert_eq!(j.target_version, "0.40.0");

    set_phase(&id, Phase::Verifying);
    assert_eq!(get_job(&id).unwrap().phase, Phase::Verifying);

    update_job(&id, |j| {
        j.phase = Phase::Staged;
        j.staged_path = Some(PathBuf::from("/tmp/k2-daemon"));
    });
    let j = get_job(&id).unwrap();
    assert_eq!(j.phase, Phase::Staged);
    assert_eq!(j.staged_path, Some(PathBuf::from("/tmp/k2-daemon")));

    fail_job(&id, "boom");
    let j = get_job(&id).unwrap();
    assert_eq!(j.phase, Phase::Failed);
    assert_eq!(j.error.as_deref(), Some("boom"));
}

#[test]
fn get_unknown_job_is_none() {
    let _g = clear_jobs_for_test();
    assert!(get_job("nope").is_none());
}

// ── Shape A: phase-string → Phase mapping (app-update/progress) ──

#[test]
fn phase_from_str_maps_all_contract_strings() {
    assert_eq!(phase_from_str("downloading"), Some(Phase::Downloading));
    assert_eq!(phase_from_str("verifying"), Some(Phase::Verifying));
    assert_eq!(phase_from_str("staged"), Some(Phase::Staged));
    assert_eq!(phase_from_str("applying"), Some(Phase::Applying));
    assert_eq!(phase_from_str("restarting"), Some(Phase::Restarting));
    assert_eq!(phase_from_str("done"), Some(Phase::Done));
    assert_eq!(phase_from_str("failed"), Some(Phase::Failed));
    assert_eq!(phase_from_str("rolled-back"), Some(Phase::RolledBack));
}

#[test]
fn phase_from_str_rejects_unknown() {
    assert_eq!(phase_from_str("nope"), None);
    assert_eq!(phase_from_str(""), None);
    // Round-trips with as_str for the well-known phases.
    for p in [
        Phase::Downloading,
        Phase::Verifying,
        Phase::Staged,
        Phase::Applying,
        Phase::Restarting,
        Phase::Done,
        Phase::Failed,
        Phase::RolledBack,
    ] {
        assert_eq!(phase_from_str(p.as_str()), Some(p));
    }
}

// ── Shape A: app-update/progress route updates the job ──────────────

#[test]
fn app_update_progress_updates_phase_and_progress() {
    let _g = clear_jobs_for_test();
    let id = create_job("0.40.0");
    let body = serde_json::json!({
        "job_id": id,
        "phase": "downloading",
        "progress": 0.5,
    })
    .to_string();
    let resp = handle_app_update_progress(body.as_bytes());
    assert!(resp.status.starts_with("200"), "status={}", resp.status);
    let j = get_job(&id).unwrap();
    assert_eq!(j.phase, Phase::Downloading);
    assert_eq!(j.progress, Some(0.5));
}

#[test]
fn app_update_progress_records_error_on_failed() {
    let _g = clear_jobs_for_test();
    let id = create_job("0.40.0");
    let body = serde_json::json!({
        "job_id": id,
        "phase": "failed",
        "error": "updater feed 404",
    })
    .to_string();
    let resp = handle_app_update_progress(body.as_bytes());
    assert!(resp.status.starts_with("200"), "status={}", resp.status);
    let j = get_job(&id).unwrap();
    assert_eq!(j.phase, Phase::Failed);
    assert_eq!(j.error.as_deref(), Some("updater feed 404"));
}

#[test]
fn app_update_progress_rejects_bad_phase() {
    let _g = clear_jobs_for_test();
    let id = create_job("0.40.0");
    let body = serde_json::json!({ "job_id": id, "phase": "bogus" }).to_string();
    let resp = handle_app_update_progress(body.as_bytes());
    assert!(resp.status.starts_with("400"), "status={}", resp.status);
    assert!(resp.body.contains("unknown phase"), "body={}", resp.body);
    // The job's phase must NOT have changed off its initial downloading.
    assert_eq!(get_job(&id).unwrap().phase, Phase::Downloading);
}

#[test]
fn app_update_progress_rejects_unknown_job() {
    let _g = clear_jobs_for_test();
    let body = serde_json::json!({ "job_id": "ghost", "phase": "staged" }).to_string();
    let resp = handle_app_update_progress(body.as_bytes());
    assert!(resp.status.starts_with("400"), "status={}", resp.status);
    assert!(resp.body.contains("unknown job_id"), "body={}", resp.body);
}

#[test]
fn app_update_progress_rejects_bad_body() {
    let resp = handle_app_update_progress(b"{not json");
    assert!(resp.status.starts_with("400"), "status={}", resp.status);
}

// ── Shape A: start_bundled_app_update — no app listening ─────────────

#[test]
fn bundled_start_fails_job_when_no_event_tx() {
    let _g = clear_jobs_for_test();
    // None ⇒ no broadcast sender at all (test harness): the co-located
    // app is definitionally unreachable, so the job must FAIL with the
    // actionable "app isn't running" reason rather than hang.
    let resp = start_bundled_app_update(Some("0.40.0".into()), None);
    assert!(resp.status.starts_with("200"), "status={}", resp.status);
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
    let id = v["job_id"].as_str().expect("job_id");
    let j = get_job(id).unwrap();
    assert_eq!(j.phase, Phase::Failed);
    assert!(
        j.error
            .as_deref()
            .unwrap_or_default()
            .contains("isn't running"),
        "error should explain app not running: {:?}",
        j.error
    );
}

#[test]
fn bundled_start_fails_job_when_no_subscribers() {
    let _g = clear_jobs_for_test();
    // A sender with ZERO receivers ⇒ the app's /events subscriber isn't
    // attached ⇒ same actionable failure.
    let (tx, _) = tokio::sync::broadcast::channel::<crate::events::WireEvent>(4);
    let tx = std::sync::Arc::new(tx);
    let resp = start_bundled_app_update(None, Some(tx));
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
    let id = v["job_id"].as_str().expect("job_id");
    let j = get_job(id).unwrap();
    assert_eq!(j.phase, Phase::Failed);
    assert!(j
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("isn't running"));
}

#[test]
fn bundled_start_emits_trigger_when_app_listening() {
    let _g = clear_jobs_for_test();
    // The desktop app's own subscription (0.46.3: `client=desktop-app`)
    // ⇒ the app is "running": the job is NOT failed and an
    // app:update-trigger frame carrying the job_id is broadcast.
    let _app = crate::events::DesktopAppPresence::mark();
    let (tx, mut rx) = tokio::sync::broadcast::channel::<crate::events::WireEvent>(4);
    let tx = std::sync::Arc::new(tx);
    let resp = start_bundled_app_update(Some("9.9.9".into()), Some(tx));
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
    let id = v["job_id"].as_str().expect("job_id").to_string();
    // Job stays in its initial (downloading) phase — the app drives it.
    assert_eq!(get_job(&id).unwrap().phase, Phase::Downloading);
    let frame = rx.try_recv().expect("trigger frame broadcast");
    assert_eq!(frame.event, "app:update-trigger");
    assert_eq!(frame.payload["job_id"].as_str(), Some(id.as_str()));
}

/// 0.46.3 B4: a phone (or any other client) watching `/events` while
/// the desktop app is closed no longer counts as "the app runs".
#[test]
fn bundled_start_fails_when_only_a_non_app_client_listens() {
    let _g = clear_jobs_for_test();
    let _legacy =
        k2_core::test_env::EnvVar::remove(crate::events::APP_PRESENCE_ANY_SUBSCRIBER_ENV);
    assert_eq!(crate::events::desktop_app_subscribers(), 0, "setup: no app presence");
    let (tx, mut rx) = tokio::sync::broadcast::channel::<crate::events::WireEvent>(4);
    let tx = std::sync::Arc::new(tx);
    let resp = start_bundled_app_update(None, Some(tx));
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
    let id = v["job_id"].as_str().expect("job_id");
    let j = get_job(id).unwrap();
    assert_eq!(j.phase, Phase::Failed, "a phone subscriber is not the app");
    assert!(
        j.error.as_deref().unwrap_or_default().contains("isn't running"),
        "{:?}",
        j.error
    );
    assert!(rx.try_recv().is_err(), "no trigger may be sent into the void");
}

/// The old rule stays behind `K2_APP_PRESENCE_ANY_SUBSCRIBER=1` (for a
/// desktop app too old to name itself).
#[test]
fn bundled_start_any_subscriber_rule_is_behind_a_switch() {
    let _g = clear_jobs_for_test();
    let _legacy =
        k2_core::test_env::EnvVar::set(crate::events::APP_PRESENCE_ANY_SUBSCRIBER_ENV, "1");
    let (tx, mut rx) = tokio::sync::broadcast::channel::<crate::events::WireEvent>(4);
    let tx = std::sync::Arc::new(tx);
    let resp = start_bundled_app_update(None, Some(tx));
    let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
    let id = v["job_id"].as_str().expect("job_id").to_string();
    assert_eq!(get_job(&id).unwrap().phase, Phase::Downloading);
    assert_eq!(rx.try_recv().expect("trigger").event, "app:update-trigger");
}

#[test]
fn desktop_app_subscription_needs_the_flag_and_the_owner_token() {
    use crate::events::is_desktop_app_subscription as is_app;
    let _g = clear_jobs_for_test();
    assert!(is_app("token=t&client=desktop-app", true));
    assert!(is_app("client=desktop-app&token=t", true));
    assert!(!is_app("token=t&client=desktop-app", false), "a login session never counts");
    assert!(!is_app("token=t", true), "no flag: not the app");
    assert!(!is_app("token=t&client=desktop-apps", true));
    assert!(!is_app("token=t&xclient=desktop-app", true));
    let before = crate::events::desktop_app_subscribers();
    {
        let _p = crate::events::DesktopAppPresence::mark();
        assert_eq!(crate::events::desktop_app_subscribers(), before + 1);
    }
    assert_eq!(crate::events::desktop_app_subscribers(), before, "dropping clears it");
}

#[test]
fn phase_wire_strings_match_contract() {
    assert_eq!(Phase::Downloading.as_str(), "downloading");
    assert_eq!(Phase::Verifying.as_str(), "verifying");
    assert_eq!(Phase::Staged.as_str(), "staged");
    assert_eq!(Phase::Applying.as_str(), "applying");
    assert_eq!(Phase::Restarting.as_str(), "restarting");
    assert_eq!(Phase::Done.as_str(), "done");
    assert_eq!(Phase::Failed.as_str(), "failed");
    assert_eq!(Phase::RolledBack.as_str(), "rolled-back");
}

// ── prepare_apply preconditions ─────────────────────────────────

#[test]
fn prepare_apply_rejects_unknown_job() {
    let _g = clear_jobs_for_test();
    let err = prepare_apply("ghost").expect_err("unknown job must reject");
    assert!(err.status.starts_with("400"), "status={}", err.status);
    assert!(err.body.contains("unknown job_id"), "body={}", err.body);
}

#[test]
fn prepare_apply_rejects_non_staged_job() {
    let _g = clear_jobs_for_test();
    let id = create_job("0.40.0"); // phase = Downloading, not Staged
    let err = prepare_apply(&id).expect_err("non-staged job must reject");
    assert!(err.status.starts_with("400"), "status={}", err.status);
    assert!(
        err.body.contains("not 'staged'"),
        "body should explain staged precondition: {}",
        err.body
    );
}

#[test]
fn prepare_apply_rejects_missing_staged_file() {
    let _g = clear_jobs_for_test();
    let id = create_job("0.40.0");
    update_job(&id, |j| {
        j.phase = Phase::Staged;
        j.staged_path = Some(PathBuf::from("/no/such/staged/k2-daemon"));
    });
    let err = prepare_apply(&id).expect_err("missing staged file must reject");
    assert!(
        err.body.contains("staged binary missing"),
        "body={}",
        err.body
    );
}

#[test]
fn prepare_apply_accepts_staged_job_with_existing_file() {
    let _g = clear_jobs_for_test();
    // Create a real staged file in a tempdir so the precondition passes.
    let dir = std::env::temp_dir().join(format!("k2-p3-prep-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mk tmp");
    let staged = dir.join("k2-daemon");
    std::fs::write(&staged, own_brand_bin(b"#!fake binary")).expect("write staged");
    let id = create_job("0.46.999");
    update_job(&id, |j| {
        j.phase = Phase::Staged;
        j.staged_path = Some(staged.clone());
        // From 0.47.0 every target is older than this build in brand k2
        // (0.47.0 and up are K5's) and newer ones are another product:
        // the owner's override reaches the plan; the rollback guard has
        // its own test.
        j.version_override = true;
    });
    let plan = match prepare_apply(&id) {
        Ok(p) => p,
        Err(resp) => panic!("staged + existing file should plan; got {}", resp.status),
    };
    assert_eq!(plan.target_version, "0.46.999");
    assert_eq!(plan.staged_path, staged);
    // The backup holds the RUNNING binary, so it is named for the
    // running version, not the target (0.46.13 rollback test).
    assert_eq!(
        plan.backup_path.file_name().map(|n| n.to_string_lossy().into_owned()),
        Some(format!("backup-{}", current_version())),
        "backup path: {}",
        plan.backup_path.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stand-in daemon carrying this build's brand mark (what a staged
/// file must carry at apply, `crate::update_brand`).
pub(crate) fn own_brand_bin(head: &[u8]) -> Vec<u8> {
    let mut b = head.to_vec();
    b.extend_from_slice(&k2_brand::mark::test_mark(k2_core::brand::BRAND_ID));
    b
}

/// 0.47.3: apply reads the staged file's brand mark again (the stage
/// folder is under the home): another brand's daemon, or one with no
/// mark, is refused 409 `wrong_brand` and nothing is planned; this
/// build's brand plans.
#[test]
fn prepare_apply_refuses_a_staged_daemon_of_another_brand_or_none() {
    let _g = clear_jobs_for_test();
    let dir = std::env::temp_dir().join(format!("k2-p3-brand-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("mk tmp");
    let staged = dir.join("k2-daemon");
    let other = if k2_core::brand::BRAND_ID == "k5" { "k2" } else { "k5" };
    let mut foreign = b"#!fake binary".to_vec();
    foreign.extend_from_slice(&k2_brand::mark::test_mark(other));
    for (what, bytes, want) in [
        ("another brand", foreign, format!("built for brand {other}")),
        ("no mark", b"#!fake binary".to_vec(), "carries no brand mark".to_string()),
    ] {
        std::fs::write(&staged, &bytes).expect("write staged");
        let id = create_job("0.46.999");
        update_job(&id, |j| {
            j.phase = Phase::Staged;
            j.staged_path = Some(staged.clone());
            j.version_override = true;
        });
        let e = prepare_apply(&id).err().unwrap_or_else(|| panic!("{what}: planned"));
        assert_eq!(e.status, "409 Conflict", "{what}: {}", e.body);
        let v: serde_json::Value = serde_json::from_str(&e.body).expect("json");
        assert_eq!(v["code"], "wrong_brand", "{what}: {v}");
        let msg = v["error"].as_str().expect("error");
        assert!(msg.starts_with("the staged daemon refused: ") && msg.contains(&want), "{what}: {msg}");
        assert!(msg.contains(&format!("this daemon is brand {}", k2_core::brand::BRAND_ID)), "{what}: {msg}");
        assert!(v["hint"].as_str().expect("hint").contains("start a new update"), "{what}: {v}");
        // The job failed with it: no 409 again, a plain "not staged".
        let job = get_job(&id).expect("job");
        assert_eq!((job.phase, job.error.as_deref()), (Phase::Failed, Some(msg)), "{what}");
        let again = prepare_apply(&id).err().unwrap_or_else(|| panic!("{what}: planned the second time"));
        assert!(again.status.starts_with("400") && again.body.contains("not 'staged'"), "{what}: {} {}", again.status, again.body);
    }
    std::fs::write(&staged, own_brand_bin(b"#!fake binary")).expect("write staged");
    let id = create_job("0.46.999");
    update_job(&id, |j| {
        j.phase = Phase::Staged;
        j.staged_path = Some(staged.clone());
        j.version_override = true;
    });
    if let Err(e) = prepare_apply(&id) {
        panic!("this build's brand plans: {} {}", e.status, e.body);
    }
    std::fs::remove_dir_all(&dir).expect("rm tmp");
}

/// Plan an apply of `target` from a staged job, the way the route does.
fn plan_for(target: &str, staged: &Path) -> ApplyPlan {
    let id = create_job(target);
    update_job(&id, |j| {
        j.phase = Phase::Staged;
        j.staged_path = Some(staged.to_path_buf());
        j.version_override = true;
    });
    prepare_apply(&id).unwrap_or_else(|e| panic!("plan {target}: {} {}", e.status, e.body))
}

// The home this build reads (brand k5's is `~/.k5`), inside the temp HOME.
fn read_backup(_home: &Path, name: &str) -> Vec<u8> {
    let p = k2_core::paths::k2_home().join("update").join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

// 0.46.13 upgrade-and-rollback test: a downgrade 0.46.13 → 0.46.12 saved
// the running 0.46.13 as `backup-0.46.12`, over the real 0.46.12 backup.
#[test]
fn an_upgrade_then_a_downgrade_keeps_both_backups_named_for_what_they_hold() {
    let home = crate::test_support::TempHome::new();
    let _g = clear_jobs_for_test();
    let cur = current_version();
    let older = "0.0.1";
    let staged = home.path().join("staged-k2-daemon");
    std::fs::write(&staged, own_brand_bin(b"STAGED")).expect("staged");
    let running = home.path().join("k2-daemon");
    std::fs::write(&running, format!("BIN-{cur}")).expect("running");
    // The backup the earlier upgrade older → cur left behind: it holds older.
    let update_dir = k2_core::paths::k2_home().join("update");
    std::fs::create_dir_all(&update_dir).expect("update dir");
    std::fs::write(update_dir.join(format!("backup-{older}")), b"BIN-0.0.1").expect("older backup");

    // Upgrade cur → 0.46.999: the backup holds cur and says so.
    let mut up = plan_for("0.46.999", &staged);
    up.running_path = running.clone();
    back_up_running_binary(&mut up).expect("upgrade backup");
    assert_eq!(up.backup_path, update_dir.join(format!("backup-{cur}")));
    assert_eq!(read_backup(home.path(), &format!("backup-{cur}")), format!("BIN-{cur}").into_bytes());
    assert!(!update_dir.join("backup-0.46.999").exists(), "nothing is named for the target");

    // Downgrade cur → older (the owner's override): older's backup is untouched.
    let mut down = plan_for(older, &staged);
    down.running_path = running.clone();
    back_up_running_binary(&mut down).expect("downgrade backup");
    assert_eq!(down.backup_path, update_dir.join(format!("backup-{cur}")), "same bytes reuse the name");
    assert_eq!(read_backup(home.path(), &format!("backup-{older}")), b"BIN-0.0.1", "older's backup survives");
    assert_eq!(read_backup(home.path(), &format!("backup-{cur}")), format!("BIN-{cur}").into_bytes());
}

// A name that already holds OTHER bytes (an old target-named backup, or
// another build of this version) is kept; the new copy goes beside it.
#[test]
fn a_backup_never_overwrites_a_different_binary_under_the_same_name() {
    let home = crate::test_support::TempHome::new();
    let _g = clear_jobs_for_test();
    let cur = current_version();
    let update_dir = k2_core::paths::k2_home().join("update");
    std::fs::create_dir_all(&update_dir).expect("update dir");
    let name = format!("backup-{cur}");
    // An older daemon upgrading to cur named ITS binary `backup-<cur>`.
    std::fs::write(update_dir.join(&name), b"LEGACY-OLDER-BIN").expect("legacy");
    let running = home.path().join("k2-daemon");
    std::fs::write(&running, b"RUNNING-A").expect("running");
    let mut plan = ApplyPlan {
        job_id: "j".into(),
        target_version: "0.46.999".into(),
        staged_path: home.path().join("staged"),
        running_path: running.clone(),
        backup_path: backup_path(cur),
    };
    back_up_running_binary(&mut plan).expect("backup");
    assert_eq!(plan.backup_path, update_dir.join(format!("{name}.alt1")));
    assert_eq!(read_backup(home.path(), &name), b"LEGACY-OLDER-BIN", "the legacy backup is kept");
    assert_eq!(read_backup(home.path(), &format!("{name}.alt1")), b"RUNNING-A");

    // The same bytes again reuse `.alt1`; different bytes get `.alt2`.
    plan.backup_path = backup_path(cur);
    back_up_running_binary(&mut plan).expect("again");
    assert_eq!(plan.backup_path, update_dir.join(format!("{name}.alt1")));
    std::fs::write(&running, b"RUNNING-B").expect("rebuild");
    plan.backup_path = backup_path(cur);
    back_up_running_binary(&mut plan).expect("other build");
    assert_eq!(plan.backup_path, update_dir.join(format!("{name}.alt2")));
    assert_eq!(read_backup(home.path(), &format!("{name}.alt1")), b"RUNNING-A");
    assert_eq!(read_backup(home.path(), &format!("{name}.alt2")), b"RUNNING-B");
    let strays: Vec<_> = std::fs::read_dir(&update_dir)
        .expect("ls")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".backup.tmp"))
        .collect();
    assert!(strays.is_empty(), "no temp copies left: {strays:?}");
}

#[test]
fn files_identical_compares_bytes_not_just_length() {
    let home = crate::test_support::TempHome::new();
    let (a, b, c) = (home.path().join("a"), home.path().join("b"), home.path().join("c"));
    let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let mut other = big.clone();
    other[150_000] ^= 1;
    std::fs::write(&a, &big).expect("a");
    std::fs::write(&b, &big).expect("b");
    std::fs::write(&c, &other).expect("c");
    assert!(files_identical(&a, &b).expect("a b"));
    assert!(!files_identical(&a, &c).expect("a c"), "a flipped bit past the first chunk differs");
}

// ── handle_apply test seam (None shutdown_tx ⇒ no swap/restart) ──

#[test]
fn handle_apply_none_seam_acks_without_firing() {
    let _g = clear_jobs_for_test();
    let dir = std::env::temp_dir().join(format!("k2-p3-apply-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mk tmp");
    let staged = dir.join("k2-daemon");
    std::fs::write(&staged, own_brand_bin(b"#!fake binary")).expect("write staged");
    let id = create_job("0.46.999");
    update_job(&id, |j| {
        j.phase = Phase::Staged;
        j.staged_path = Some(staged.clone());
        j.version_override = true; // as in prepare_apply_accepts_staged_job_with_existing_file
    });
    let body = serde_json::json!({ "job_id": id }).to_string();
    // None ⇒ test seam: 200 ack, NO real swap/helper/shutdown.
    let resp = handle_apply(body.as_bytes(), None);
    assert!(resp.status.starts_with("200"), "status={}", resp.status);
    assert!(
        resp.body.contains("\"applying\":true"),
        "body={}",
        resp.body
    );
    assert!(
        resp.body.contains("test-seam"),
        "body should note the seam: {}",
        resp.body
    );
    // Phase did NOT advance to applying/restarting — the seam skipped it.
    assert_eq!(
        get_job(&id).unwrap().phase,
        Phase::Staged,
        "None seam must not advance the phase"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn handle_apply_rejects_bad_body() {
    let resp = handle_apply(b"{not json", None);
    assert!(resp.status.starts_with("400"), "status={}", resp.status);
}

/// A unique scratch dir under the system temp dir. std-only (the crate
/// carries no `tempfile` dev-dep); removed by the returned guard.
#[cfg(target_os = "linux")]
struct Scratch(PathBuf);
#[cfg(target_os = "linux")]
impl Scratch {
    fn new(tag: &str) -> Self {
        let p = k2_core::test_env::unique_temp_path(&format!("update-test-{tag}"));
        std::fs::create_dir_all(&p).expect("scratch dir");
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
#[cfg(target_os = "linux")]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ── LINUX in-process swap (0.40.43) ──────────────────────────────
// The helper-process design is unusable under systemd (cgroup kill
// reaps it before it can `mv`), so Linux swaps in-process pre-exit.
// These prove the two halves: the swap itself, and the boot-time
// verifier that rolls a crash-looping binary back.

#[cfg(target_os = "linux")]
#[test]
fn swap_in_place_replaces_the_running_binary_atomically() {
    let dir = Scratch::new("swap");
    let running = dir.path().join("k2-daemon");
    let staged = dir.path().join("staged-k2-daemon");
    std::fs::write(&running, b"OLD").expect("seed running");
    std::fs::write(&staged, b"NEW").expect("seed staged");

    let plan = ApplyPlan {
        job_id: "j1".into(),
        target_version: "9.9.9".into(),
        staged_path: staged,
        running_path: running.clone(),
        backup_path: dir.path().join("backup"),
    };
    swap_in_place(&plan).expect("swap must succeed");

    assert_eq!(
        std::fs::read(&running).unwrap(),
        b"NEW",
        "path now serves the new binary"
    );
    // Executable bit survives the swap — systemd must be able to exec it.
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&running).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "swapped binary must stay executable");
    // No temp litter left in the target dir.
    let strays: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".k2-daemon.new")
        })
        .collect();
    assert!(strays.is_empty(), "swap must not leave temp files behind");
}

#[cfg(target_os = "linux")]
#[test]
fn boot_verifier_clears_marker_when_the_new_version_is_live() {
    // Temp HOME under the ONE shared env lock (taken BEFORE the job
    // lock); restored + removed on drop. The old hand-set HOME here was
    // never restored and left HOME pointing at a deleted scratch dir.
    let home = crate::test_support::TempHome::new();
    let _guard = clear_jobs_for_test();

    let plan = ApplyPlan {
        job_id: "j2".into(),
        target_version: "0.41.0".into(),
        staged_path: home.path().join("staged"),
        running_path: home.path().join("k2-daemon"),
        backup_path: home.path().join("backup"),
    };
    write_pending_update(&plan).expect("arm");
    assert!(pending_update_path().exists(), "marker armed");

    // The daemon that boots IS the target version → success.
    let restored = verify_pending_update("0.41.0");
    assert!(!restored, "a successful update never restores a backup");
    assert!(!pending_update_path().exists(), "marker cleared on success");
}

#[cfg(target_os = "linux")]
#[test]
fn boot_verifier_restores_backup_after_repeated_failed_boots() {
    // Shared env lock first (TempHome), then the job lock.
    let home = crate::test_support::TempHome::new();
    let _guard = clear_jobs_for_test();

    let running = home.path().join("k2-daemon");
    let backup = home.path().join("backup");
    std::fs::write(&running, b"NEW-BROKEN").expect("seed running");
    std::fs::write(&backup, own_brand_bin(b"OLD-GOOD")).expect("seed backup");

    let plan = ApplyPlan {
        job_id: "j3".into(),
        target_version: "0.41.0".into(),
        staged_path: home.path().join("staged"),
        running_path: running.clone(),
        backup_path: backup,
    };
    write_pending_update(&plan).expect("arm");

    // The swapped-in binary never reaches its target version (it's the
    // OLD one booting, or the new one is broken). Attempts accrue…
    assert!(!verify_pending_update("0.40.43"), "boot 1: still trying");
    assert!(!verify_pending_update("0.40.43"), "boot 2: still trying");
    // …until the verifier gives up and puts the known-good binary back.
    let restored = verify_pending_update("0.40.43");
    assert!(restored, "boot 3 must roll back");
    assert_eq!(
        std::fs::read(&running).unwrap(),
        own_brand_bin(b"OLD-GOOD"),
        "the known-good binary is restored"
    );
    assert!(
        !pending_update_path().exists(),
        "marker cleared after rollback"
    );
}

// A marker armed by a 0.46.12 daemon names its backup after the TARGET
// (`backup-0.46.13` holds 0.46.12). Rollback reads the recorded path
// as-is, so a backup made under the old naming is still restored.
#[cfg(target_os = "linux")]
#[test]
fn boot_verifier_restores_a_backup_named_under_the_old_target_naming() {
    let home = crate::test_support::TempHome::new();
    let _guard = clear_jobs_for_test();
    let running = home.path().join("k2-daemon");
    let legacy = k2_core::paths::k2_home().join("update").join("backup-0.46.13");
    std::fs::create_dir_all(legacy.parent().expect("dir")).expect("update dir");
    std::fs::write(&running, b"NEW-BROKEN").expect("seed running");
    std::fs::write(&legacy, own_brand_bin(b"OLD-GOOD-0.46.12")).expect("seed legacy backup");
    // Field for field what a 0.46.12 daemon wrote (no newer fields).
    let marker = serde_json::json!({
        "job_id": "legacy",
        "target_version": "0.46.13",
        "running_path": running,
        "backup_path": legacy,
        "boots": 2,
        "from_version": "0.46.12",
    });
    std::fs::write(pending_update_path(), marker.to_string()).expect("old marker");
    assert!(verify_pending_update("0.46.12"), "the third boot rolls back");
    assert_eq!(std::fs::read(&running).expect("running"), own_brand_bin(b"OLD-GOOD-0.46.12"));
    assert!(!pending_update_path().exists(), "marker cleared after rollback");
}

// 0.47.3: the backup goes back only when it carries this build's brand
// mark (`crate::update_brand`). Another brand's binary, or one with no
// mark, is never copied over the running one: that one stays, the
// marker is cleared and the job says the previous version could not be
// put back.
#[cfg(target_os = "linux")]
#[test]
fn boot_verifier_never_restores_a_backup_of_another_brand_or_none() {
    let other = if k2_core::brand::BRAND_ID == "k5" { "k2" } else { "k5" };
    let mut foreign = b"OTHER-BRAND".to_vec();
    foreign.extend_from_slice(&k2_brand::mark::test_mark(other));
    for (what, bytes) in [("another brand", foreign), ("no mark", b"UNMARKED".to_vec())] {
        let home = crate::test_support::TempHome::new();
        let _guard = clear_jobs_for_test();
        let running = home.path().join("k2-daemon");
        let backup = home.path().join("backup");
        std::fs::write(&running, b"RUNNING-NOW").expect("seed running");
        std::fs::write(&backup, &bytes).expect("seed backup");
        let plan = ApplyPlan {
            job_id: "jr".into(),
            target_version: "0.41.0".into(),
            staged_path: home.path().join("staged"),
            running_path: running.clone(),
            backup_path: backup,
        };
        write_pending_update(&plan).expect("arm");
        write_persisted_job(&rec("restarting", "0.41.0", true, "0.40.43")).expect("persist");
        assert!(!verify_pending_update("0.40.43"), "{what}: boot 1");
        assert!(!verify_pending_update("0.40.43"), "{what}: boot 2");
        assert!(!verify_pending_update("0.40.43"), "{what}: boot 3 restores nothing");
        assert_eq!(std::fs::read(&running).expect("running"), b"RUNNING-NOW", "{what}: the running binary stays");
        assert!(!pending_update_path().exists(), "{what}: marker cleared");
        reconcile_persisted_job("0.40.43");
        assert_eq!(
            status_json("jr")["error"],
            "v0.41.0 did not start after 3 tries; the previous version could not be put back",
            "{what}"
        );
    }
}

// ── A hand-off that never took over ─────────
// "Install & restart … doesn't actually perform the update": the
// successor never said HELLO, the old daemon kept serving, and the job
// sat at `restarting` with the new binary on disk. The undo puts the old
// binary back and fails the job with the reason the client shows.

#[cfg(target_os = "linux")]
fn swapped_and_handing_off(home: &Path, with_backup: bool) -> ApplyPlan {
    let running = home.join("k2-daemon");
    let backup = home.join("backup");
    std::fs::write(&running, b"NEW-NEVER-STARTED").expect("seed running");
    if with_backup {
        std::fs::write(&backup, b"OLD-GOOD").expect("seed backup");
    }
    let id = create_job("9.9.9");
    set_phase(&id, Phase::Restarting);
    persist_job(&id);
    let plan = ApplyPlan {
        job_id: id,
        target_version: "9.9.9".into(),
        staged_path: home.join("staged"),
        running_path: running,
        backup_path: backup,
    };
    write_pending_update(&plan).expect("arm");
    plan
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_handoff_puts_the_old_binary_back_and_fails_the_job_with_the_reason() {
    let home = crate::test_support::TempHome::new();
    let _guard = clear_jobs_for_test();
    let plan = swapped_and_handing_off(home.path(), true);

    undo_swap_after_failed_handoff(&plan, "waiting for HELLO: connection closed");

    assert_eq!(std::fs::read(&plan.running_path).unwrap(), b"OLD-GOOD", "the old binary is back at the boot path");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&plan.running_path).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "the restored binary stays executable");
    assert!(!pending_update_path().exists(), "the boot verifier is disarmed");

    let want = format!(
        "v9.9.9 did not start (waiting for HELLO: connection closed); {} stays on v{}",
        k2_core::brand::PRODUCT_NAME,
        current_version()
    );
    let job = get_job(&plan.job_id).expect("job still served");
    assert_eq!(job.phase, Phase::Failed);
    assert_eq!(job.error.as_deref(), Some(want.as_str()));
    // The status route answers it (what the client's watcher reads).
    let r = handle_status(&plan.job_id);
    assert!(r.status.starts_with("200"), "status={}", r.status);
    let body: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(body["phase"], "failed");
    assert_eq!(body["error"], want.as_str());
    // And it survives a restart.
    let rec = read_persisted_job().expect("persisted");
    assert_eq!(rec.job_id, plan.job_id);
    assert_eq!(rec.phase, "failed");
    assert_eq!(rec.error.as_deref(), Some(want.as_str()));
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_handoff_without_a_backup_keeps_the_verifier_armed_and_says_so() {
    let home = crate::test_support::TempHome::new();
    let _guard = clear_jobs_for_test();
    let plan = swapped_and_handing_off(home.path(), false);

    undo_swap_after_failed_handoff(&plan, "spawn successor: Exec format error");

    assert_eq!(std::fs::read(&plan.running_path).unwrap(), b"NEW-NEVER-STARTED");
    assert!(pending_update_path().exists(), "the verifier settles it at the next restart");
    let job = get_job(&plan.job_id).expect("job");
    assert_eq!(job.phase, Phase::Failed);
    let err = job.error.expect("error");
    assert!(
        err.starts_with("v9.9.9 did not start (spawn successor: Exec format error), and v"),
        "error={err}"
    );
    assert!(err.contains("could not be put back"), "error={err}");
}

// ── swap helper script shape (no spawn) ─────────────────────────
// Non-Linux only: on Linux the helper doesn't exist (in-process swap).

#[cfg(not(target_os = "linux"))]
#[test]
fn swap_helper_script_has_expected_shape() {
    let plan = ApplyPlan {
        job_id: "abc".into(),
        target_version: "0.40.0".into(),
        staged_path: PathBuf::from("/home/u/.k2so/update/abc/k2-daemon"),
        running_path: PathBuf::from("/usr/local/bin/k2-daemon"),
        backup_path: PathBuf::from("/home/u/.k2so/update/backup-0.40.0"),
    };
    let s = render_swap_helper_script(&plan);
    assert!(s.starts_with("#!/bin/sh"), "shebang");
    assert!(s.contains("mv -f"), "atomic rename");
    assert!(s.contains("/boot-status"), "health-check endpoint");
    // K2 never sends a request to its own server through a proxy.
    assert!(
        s.contains("curl -fsS --noproxy '*' \"http://127.0.0.1:$PORT/boot-status\""),
        "the health check skips proxies"
    );
    assert_eq!(s.matches("curl ").count(), s.matches("--noproxy '*'").count(), "every curl skips proxies");
    // The target version is bound to $TARGET and the health-check greps
    // for `"version":"$TARGET"` + `"phase":"ready"`.
    assert!(s.contains("TARGET=\"0.40.0\""), "target version bound");
    assert!(
        s.contains("\\\"version\\\":\\\"$TARGET\\\""),
        "greps version==target"
    );
    assert!(s.contains("\\\"phase\\\":\\\"ready\\\""), "waits for ready");
    assert!(s.contains("cp -f \"$BACKUP\""), "rollback restores backup");
    assert!(s.contains("/usr/local/bin/k2-daemon"), "running path");
}

// ── 0.46.3: the job survives the restart ────────────────────────

fn rec(phase: &str, target: &str, known: bool, from: &str) -> PersistedJob {
    PersistedJob {
        job_id: "jr".into(),
        phase: phase.into(),
        target_version: target.into(),
        target_known: known,
        from_version: from.into(),
        error: None,
    }
}

fn status_json(job_id: &str) -> serde_json::Value {
    let resp = handle_status(job_id);
    assert!(resp.status.starts_with("200"), "status={} body={}", resp.status, resp.body);
    serde_json::from_str(&resp.body).expect("status body is JSON")
}

#[test]
fn after_restart_on_the_target_version_is_done() {
    let (p, err, target) = decide_after_restart(&rec("restarting", "0.46.3", true, "0.46.2"), "0.46.3", false);
    assert_eq!(p, Phase::Done);
    assert_eq!(err, None);
    assert_eq!(target, "0.46.3");
}

#[test]
fn after_restart_on_the_old_version_is_failed_with_the_reason() {
    let (p, err, _) = decide_after_restart(&rec("restarting", "0.46.3", true, "0.46.2"), "0.46.2", false);
    assert_eq!(p, Phase::Failed);
    assert_eq!(
        err,
        Some(format!("{} came back on v0.46.2; the update to v0.46.3 did not install", k2_core::brand::PRODUCT_NAME))
    );
}

#[test]
fn after_restart_on_the_old_version_waits_while_the_linux_verifier_counts() {
    let (p, err, _) = decide_after_restart(&rec("restarting", "0.46.3", true, "0.46.2"), "0.46.2", true);
    assert_eq!(p, Phase::Restarting);
    assert_eq!(err, None);
}

#[test]
fn after_restart_on_another_version_is_failed_naming_both() {
    let (p, err, _) = decide_after_restart(&rec("restarting", "0.46.3", true, "0.46.2"), "0.46.4", false);
    assert_eq!(p, Phase::Failed);
    assert_eq!(err, Some(format!("{} came back on v0.46.4, not v0.46.3", k2_core::brand::PRODUCT_NAME)));
}

#[test]
fn after_restart_with_an_unknown_target_any_new_version_is_done() {
    // Bundled-app job whose app never named its target (placeholder =
    // the version it started on).
    let (p, err, target) = decide_after_restart(&rec("applying", "0.46.2", false, "0.46.2"), "0.46.3", false);
    assert_eq!(p, Phase::Done);
    assert_eq!(err, None);
    assert_eq!(target, "0.46.3", "the version that landed becomes the target");
    let (p, err, _) = decide_after_restart(&rec("applying", "0.46.2", false, "0.46.2"), "0.46.2", false);
    assert_eq!(p, Phase::Failed);
    assert_eq!(err, Some(format!("{} came back on v0.46.2; the update did not install", k2_core::brand::PRODUCT_NAME)));
}

#[test]
fn restarted_daemon_serves_the_persisted_job_as_done() {
    let _home = crate::test_support::TempHome::new();
    let _g = clear_jobs_for_test();
    write_persisted_job(&rec("restarting", current_version(), true, "0.0.1")).expect("persist");

    // A NEW daemon (empty job map) boots on the target version.
    reconcile_persisted_job(current_version());

    let body = status_json("jr");
    assert_eq!(body["phase"], "done");
    assert_eq!(body["target_version"], current_version());
    assert_eq!(body["from_version"], "0.0.1");
    assert_eq!(body["running_version"], current_version());
    assert!(body["error"].is_null(), "no error on success: {body}");
    // The verdict is written back, so a second boot does not re-decide.
    assert_eq!(read_persisted_job().expect("record kept").phase, "done");
}

#[test]
fn restarted_daemon_serves_the_persisted_job_as_failed_when_still_old() {
    let _home = crate::test_support::TempHome::new();
    let _g = clear_jobs_for_test();
    write_persisted_job(&rec("restarting", "99.0.0", true, current_version())).expect("persist");

    reconcile_persisted_job(current_version());

    let body = status_json("jr");
    assert_eq!(body["phase"], "failed");
    assert_eq!(
        body["error"],
        format!(
            "{} came back on v{}; the update to v99.0.0 did not install",
            k2_core::brand::PRODUCT_NAME,
            current_version()
        )
    );
}

#[test]
fn no_persisted_job_means_status_still_404s() {
    let _home = crate::test_support::TempHome::new();
    let _g = clear_jobs_for_test();
    reconcile_persisted_job(current_version());
    assert!(handle_status("jr").status.starts_with("404"));
}

#[test]
fn app_progress_persists_from_applying_with_the_target_the_app_names() {
    let _home = crate::test_support::TempHome::new();
    let _g = clear_jobs_for_test();
    let id = create_job(current_version());
    update_job(&id, |j| j.target_known = false); // bundled-app placeholder

    // `downloading` is not persisted: the daemon is not going away yet.
    let body = serde_json::json!({ "job_id": id, "phase": "downloading" }).to_string();
    assert!(handle_app_update_progress(body.as_bytes()).status.starts_with("200"));
    assert!(read_persisted_job().is_none(), "nothing persisted before applying");

    let body = serde_json::json!({
        "job_id": id,
        "phase": "applying",
        "target_version": "99.0.0",
    })
    .to_string();
    assert!(handle_app_update_progress(body.as_bytes()).status.starts_with("200"));
    let saved = read_persisted_job().expect("persisted at applying");
    assert_eq!(saved.job_id, id);
    assert_eq!(saved.phase, "applying");
    assert_eq!(saved.target_version, "99.0.0");
    assert!(saved.target_known, "the app named the target");

    let body = serde_json::json!({ "job_id": id, "phase": "restarting" }).to_string();
    assert!(handle_app_update_progress(body.as_bytes()).status.starts_with("200"));
    assert_eq!(read_persisted_job().expect("kept current").phase, "restarting");
}

#[cfg(target_os = "linux")]
#[test]
fn boot_verifier_rollback_records_the_reason_on_the_persisted_job() {
    let home = crate::test_support::TempHome::new();
    let _guard = clear_jobs_for_test();
    let running = home.path().join("k2-daemon");
    let backup = home.path().join("backup");
    std::fs::write(&running, b"NEW-BROKEN").expect("seed running");
    std::fs::write(&backup, own_brand_bin(b"OLD-GOOD")).expect("seed backup");
    let plan = ApplyPlan {
        job_id: "jr".into(),
        target_version: "0.41.0".into(),
        staged_path: home.path().join("staged"),
        running_path: running,
        backup_path: backup,
    };
    write_pending_update(&plan).expect("arm");
    write_persisted_job(&rec("restarting", "0.41.0", true, "0.40.43")).expect("persist");

    assert!(!verify_pending_update("0.40.43"));
    assert!(!verify_pending_update("0.40.43"));
    assert!(verify_pending_update("0.40.43"), "boot 3 rolls back");

    reconcile_persisted_job("0.40.43");
    let body = status_json("jr");
    assert_eq!(body["phase"], "failed");
    assert_eq!(
        body["error"],
        "v0.41.0 did not start after 3 tries; the previous version was put back"
    );
}

// ── 0.46.3: package installs, manifest cache, latestKnown ─────────────

fn manifest_with_platform(version: &str) -> DaemonManifest {
    let mut artifacts = std::collections::HashMap::new();
    artifacts.insert(
        platform_key(),
        Artifact { url: "https://x/bin".into(), sig: "https://x/bin.sig".into(), sha256: "00".into(), sig2: None },
    );
    DaemonManifest { version: version.into(), pub_date: String::new(), artifacts, notes: None, successor: None }
}

/// 0.46.20: a manifest naming another product's version (0.47.0 is K5)
/// is no update for any install kind, and the answer says why.
#[test]
fn decide_check_refuses_another_product_s_version() {
    assert_eq!(decide_check("0.46.20", &manifest_with_platform("0.46.21"), "standalone").other_product, None);
    if k2_core::brand::OTHER_PRODUCT_FROM.is_none() {
        return;
    }
    for kind in ["standalone", "bundled-app", "package", "unknown"] {
        let r = decide_check("0.46.20", &manifest_with_platform("0.47.0"), kind);
        assert!(!r.available && !r.newer_via_package && !r.newer_no_artifact, "{kind}: {r:?}");
        let line = r.other_product.as_deref().unwrap_or_else(|| panic!("{kind}: no otherProduct"));
        assert!(line.contains("different product") && line.contains("Use Upgrade to"), "{kind}: {line}");
        assert_eq!(r.latest, "0.47.0");
    }
}

#[test]
fn decide_check_package_install_is_never_available_but_flags_newer() {
    let m = manifest_with_platform("0.46.999");
    let r = decide_check("0.1.0", &m, "package");
    assert!(!r.available, "the daemon never updates a package install");
    assert!(r.newer_via_package, "a newer version must still be flagged");
    assert!(!r.newer_no_artifact, "not the no-artifact state");
    assert_eq!(r.install_kind, "package");
    let wire = serde_json::to_value(&r).expect("serialize");
    assert_eq!(wire["newerViaPackage"], serde_json::json!(true), "{wire}");
    let same = decide_check("0.46.999", &m, "package");
    assert!(!same.newer_via_package, "up to date: no flag");
    let wire = serde_json::to_value(&same).expect("serialize");
    assert!(wire.get("newerViaPackage").is_none(), "omitted when false: {wire}");
    // Standalone is untouched.
    let r = decide_check("0.1.0", &m, "standalone");
    assert!(r.available && !r.newer_via_package);
}

#[test]
fn package_refusal_is_a_clear_409() {
    let r = package_install_refusal();
    assert_eq!(r.status, "409 Conflict");
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["code"], "package_install", "{v}");
    assert_eq!(v["installKind"], "package", "{v}");
    let msg = v["error"].as_str().expect("error string");
    assert!(msg.contains("package manager"), "{msg}");
}

/// A loopback manifest server that counts its requests.
fn counting_manifest_server(body: String) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { continue };
            let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}/daemon-latest.json"), hits)
}

#[test]
fn check_reuses_the_cached_manifest_and_fresh_skips_it() {
    let _home = crate::test_support::TempHome::new();
    let _air = k2_core::test_env::EnvVar::remove("K2_AIRGAP");
    let _ttl = k2_core::test_env::EnvVar::set(CHECK_CACHE_ENV, "600");
    let (url, hits) = counting_manifest_server(SAMPLE_MANIFEST.to_string());
    let _u = k2_core::test_env::EnvVar::set("K2_DAEMON_MANIFEST_URL", &url);
    clear_manifest_cache_for_test();

    let r = handle_check();
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["latest"], "0.40.0", "{v}");
    assert!(v["checkedAt"].as_u64().is_some(), "checkedAt stamped: {v}");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

    let r = handle_check_body(b"{}");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "second check served from the cache");

    let r = handle_check_body(br#"{"fresh":true}"#);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2, "fresh:true fetches");

    let _ttl0 = k2_core::test_env::EnvVar::set(CHECK_CACHE_ENV, "0");
    let _ = handle_check();
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 3, "TTL 0 = no cache");

    // A different manifest URL never reuses the cache.
    let (url2, hits2) = counting_manifest_server(SAMPLE_MANIFEST.replace("0.40.0", "0.41.0"));
    let _u2 = k2_core::test_env::EnvVar::set("K2_DAEMON_MANIFEST_URL", &url2);
    let _ttl2 = k2_core::test_env::EnvVar::set(CHECK_CACHE_ENV, "600");
    let r = handle_check();
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["latest"], "0.41.0", "{v}");
    assert_eq!(hits2.load(std::sync::atomic::Ordering::SeqCst), 1);
    clear_manifest_cache_for_test();
}

#[test]
fn latest_known_is_recorded_persisted_and_served_without_fetching() {
    let _home = crate::test_support::TempHome::new();
    let _air = k2_core::test_env::EnvVar::remove("K2_AIRGAP");
    clear_manifest_cache_for_test();

    // Nothing seen yet: null, and no fetch.
    let _u = k2_core::test_env::EnvVar::set("K2_DAEMON_MANIFEST_URL", "http://127.0.0.1:9/never");
    let r = handle_latest_known();
    assert_eq!(r.status, "200 OK");
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert!(v["latestKnown"].is_null(), "{v}");
    assert_eq!(v["current"], current_version(), "{v}");
    assert!(v["installKind"].as_str().is_some(), "{v}");

    let manifest = SAMPLE_MANIFEST.replace("0.40.0", "9.0.0");
    let (url, hits) = counting_manifest_server(manifest);
    let _u2 = k2_core::test_env::EnvVar::set("K2_DAEMON_MANIFEST_URL", &url);
    let _ = manifest_cached(Duration::ZERO).expect("fetch");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

    let v: serde_json::Value =
        serde_json::from_str(&handle_latest_known().body).expect("json");
    assert_eq!(v["latestKnown"]["version"], "9.0.0", "{v}");
    // 9.0.0 is newer than this build in every brand, but in brand k2
    // anything from 0.47.0 is K5's (OTHER_PRODUCT_FROM), never an update
    // (the old 0.46.1000 here stopped being newer at 0.47.0).
    assert_eq!(v["latestKnown"]["newer"], k2_core::brand::OTHER_PRODUCT_FROM.is_none(), "{v}");
    assert!(v["latestKnown"]["checkedAt"].as_u64().is_some(), "{v}");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "latest never fetches");

    // Survives a restart: memory gone, the file answers.
    let on_disk: LatestKnown = serde_json::from_slice(
        &std::fs::read(latest_known_path()).expect("latest-known.json written"),
    )
    .expect("parse");
    assert_eq!(on_disk.version, "9.0.0");
    clear_manifest_cache_for_test();
    assert_eq!(read_latest_known().map(|k| k.version).as_deref(), Some("9.0.0"));
    clear_manifest_cache_for_test();
}

/// A2: `apply` puts the job's staged k5 program beside the daemon it
/// swaps, and the job's `k5Cli` field (and `/status`) says so. A job
/// with none staged leaves the old program alone.
#[cfg(target_os = "linux")]
#[test]
fn apply_puts_the_staged_k5_program_beside_the_swapped_daemon() {
    let _g = clear_jobs_for_test();
    let dir = std::env::temp_dir().join(format!("k2-apply-k5cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("job")).unwrap();
    std::fs::write(dir.join("bin/k2-daemon"), b"daemon").unwrap();
    std::fs::write(dir.join("bin/k5-cli"), b"old k5").unwrap();
    std::fs::write(dir.join("job/k5-cli"), own_brand_bin(b"new k5")).unwrap();
    let plan_with = |staged: Option<PathBuf>| {
        let id = create_job("999.0.1");
        update_job(&id, |j| j.k5_cli_staged = staged);
        ApplyPlan {
            job_id: id,
            target_version: "999.0.1".into(),
            staged_path: dir.join("job/k2-daemon"),
            running_path: dir.join("bin/k2-daemon"),
            backup_path: dir.join("backup"),
        }
    };
    let none = plan_with(None);
    install_staged_k5_cli(&none);
    assert_eq!(std::fs::read(dir.join("bin/k5-cli")).unwrap(), b"old k5");
    assert_eq!(get_job(&none.job_id).unwrap().k5_cli, None);

    let plan = plan_with(Some(dir.join("job/k5-cli")));
    install_staged_k5_cli(&plan);
    assert_eq!(std::fs::read(dir.join("bin/k5-cli")).unwrap(), own_brand_bin(b"new k5"));
    let want = serde_json::json!({ "staged": true, "installed": true });
    assert_eq!(get_job(&plan.job_id).unwrap().k5_cli, Some(want.clone()));
    let status: serde_json::Value = serde_json::from_str(&handle_status(&plan.job_id).body).unwrap();
    assert_eq!(status["k5Cli"], want);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn latest_known_refresh_runs_at_most_daily() {
    let now = 2_000_000_000u64;
    assert_eq!(latest_known_wait(None, now), Duration::ZERO, "never checked: due now");
    let fresh = LatestKnown { version: "1.0.0".into(), checked_at: now - 3600 };
    assert_eq!(latest_known_wait(Some(&fresh), now), LATEST_KNOWN_MAX_AGE - Duration::from_secs(3600));
    let old = LatestKnown { version: "1.0.0".into(), checked_at: now - 2 * 86_400 };
    assert_eq!(latest_known_wait(Some(&old), now), Duration::ZERO, "a day old: due");
    let future = LatestKnown { version: "1.0.0".into(), checked_at: now + 60 };
    assert_eq!(latest_known_wait(Some(&future), now), LATEST_KNOWN_MAX_AGE, "clock skew: wait a day");
}

// ── "Get beta updates": which feed the daemon reads ──────────────────

/// Off (the default in a release build): the stable pointer, exactly as
/// before. On: the beta feed's `daemon-latest.json` in brand k5; every
/// other brand stays on its stable pointer whatever the file says. Off
/// again: stable. An env override still wins.
#[cfg(not(feature = "airgap"))]
#[test]
fn the_beta_switch_picks_the_daemon_feed() {
    let _home = crate::test_support::TempHome::new();
    let _env = ManifestUrlEnv::unset();
    let rc_build = k2_core::update_channel::is_release_candidate(current_version());
    let stable = k2_core::brand::DAEMON_FEED_URL.to_string();
    let beta_or_stable = k2_core::update_channel::beta_daemon_feed().unwrap_or_else(|| stable.clone());
    // Unset: the build's default.
    assert_eq!(manifest_url(), if rc_build { beta_or_stable.clone() } else { stable.clone() });
    k2_core::app_settings::update(serde_json::json!({"betaUpdates": true})).expect("on");
    assert_eq!(manifest_url(), beta_or_stable);
    assert_eq!(update_channel() == k2_core::update_channel::Channel::Beta, k2_core::update_channel::AVAILABLE);
    if k2_core::update_channel::AVAILABLE {
        assert!(k2_core::update_channel::is_beta_feed_url(&manifest_url()), "{}", manifest_url());
    }
    k2_core::app_settings::update(serde_json::json!({"betaUpdates": false})).expect("off");
    assert_eq!(manifest_url(), stable, "off: the stable pointer, whatever the build");
    assert_eq!(update_channel(), k2_core::update_channel::Channel::Stable);
    k2_core::app_settings::update(serde_json::json!({"betaUpdates": true})).expect("on");
    let _k5 = k2_core::test_env::EnvVar::set("K5_DAEMON_MANIFEST_URL", "http://k5.invalid/m.json");
    assert_eq!(manifest_url(), "http://k5.invalid/m.json", "the override wins over the channel");
}

/// `GET /cli/daemon/update/channel`: what the updaters use, whether a
/// person chose, the build's default, whether the brand has the channel.
#[test]
fn the_channel_route_says_what_the_updaters_read() {
    let sa = "standalone";
    let v = channel_value(None, "0.47.6", sa);
    assert_eq!(v["channel"], "stable");
    assert_eq!(v["beta"], false);
    assert_eq!(v["set"], false);
    assert_eq!(v["default"], false);
    assert_eq!(v["available"], k2_core::update_channel::AVAILABLE);
    assert_eq!((v["appliesHere"].as_bool(), v["installKind"].as_str()), (Some(true), Some(sa)));
    let v = channel_value(None, "0.47.6-rc.1", sa);
    assert_eq!(v["default"], true, "an rc build defaults on");
    assert_eq!(v["beta"], k2_core::update_channel::AVAILABLE);
    assert_eq!(v["set"], false);
    let v = channel_value(Some(false), "0.47.6-rc.1", "bundled-app");
    assert_eq!((v["channel"].as_str(), v["beta"].as_bool(), v["set"].as_bool()), (Some("stable"), Some(false), Some(true)));
    let v = channel_value(Some(true), "0.47.6", "bundled-app");
    assert_eq!(v["channel"], if k2_core::update_channel::AVAILABLE { "beta" } else { "stable" });
    // A package install: always stable, whatever the file or the build says.
    for (stored, running) in [(Some(true), "0.47.6"), (None, "0.47.6-rc.1")] {
        let v = channel_value(stored, running, crate::boot_status::INSTALL_KIND_PACKAGE);
        assert_eq!((v["channel"].as_str(), v["beta"].as_bool()), (Some("stable"), Some(false)), "{v}");
        assert_eq!(v["appliesHere"], false, "{v}");
        assert_eq!(v["installKind"], "package");
    }

    let _home = crate::test_support::TempHome::new();
    let r = handle_channel();
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["set"], false, "{v}");
    assert_eq!(v["channel"], update_channel().as_wire());
    assert_eq!(v["installKind"], crate::boot_status::install_kind());
}

/// A package install refuses turning beta on (409, nothing written): its
/// package manager has no beta channel. Off, another key, another install
/// kind, or a value already stored on, pass.
#[test]
fn a_package_install_refuses_beta_on() {
    let _home = crate::test_support::TempHome::new();
    let pkg = crate::boot_status::INSTALL_KIND_PACKAGE;
    let on = serde_json::json!({"betaUpdates": true});
    let r = beta_updates_write_refusal(&on, pkg).expect("refused");
    assert_eq!(r.status, "409 Conflict");
    assert!(r.body.contains("beta_updates_package") && r.body.contains("package manager"), "{}", r.body);
    assert!(beta_updates_write_refusal(&serde_json::json!({"betaUpdates": false}), pkg).is_none());
    assert!(beta_updates_write_refusal(&serde_json::json!({"defaultAgent": "codex"}), pkg).is_none());
    for kind in ["standalone", "bundled-app", "unknown"] {
        assert!(beta_updates_write_refusal(&on, kind).is_none(), "{kind}");
    }
    k2_core::app_settings::update(on.clone()).expect("stored on before the package install");
    assert!(beta_updates_write_refusal(&on, pkg).is_none(), "an echo of what is stored passes");
}

/// A channel change forgets the other feed's `latestKnown` (memory and
/// file), so "an update is ready" never names a version the new channel
/// doesn't offer.
#[test]
fn a_channel_change_forgets_the_latest_known_version() {
    let _home = crate::test_support::TempHome::new();
    record_latest_known(&LatestKnown { version: "0.47.6-rc.1".into(), checked_at: 1 });
    assert!(latest_known_path().exists());
    assert_eq!(read_latest_known().map(|k| k.version), Some("0.47.6-rc.1".into()));
    channel_changed();
    assert!(!latest_known_path().exists(), "the file is gone");
    assert_eq!(read_latest_known(), None);
    assert_eq!(latest_known_value()["latestKnown"], serde_json::Value::Null);
    assert_eq!(latest_known_value()["channel"], update_channel().as_wire());
    channel_changed(); // no file: fine
}

/// rc versions in the daemon's own order: an installed rc is offered its
/// next rc and its release; a release is never offered an rc of itself.
/// (Below 0.47.0, so brand k2's product ceiling doesn't judge them.)
#[test]
fn decide_check_orders_release_candidates() {
    let m = |v: &str| DaemonManifest::parse(format!(r#"{{"version":"{v}","artifacts":{{}}}}"#).as_bytes()).expect("manifest");
    assert!(decide_check("0.46.5", &m("0.46.6-rc.1"), "bundled-app").available);
    assert!(decide_check("0.46.6-rc.1", &m("0.46.6-rc.2"), "bundled-app").available);
    assert!(decide_check("0.46.6-rc.2", &m("0.46.6"), "bundled-app").available);
    assert!(!decide_check("0.46.6", &m("0.46.6-rc.2"), "bundled-app").available);
    assert!(!decide_check("0.46.6-rc.2", &m("0.46.5"), "bundled-app").available, "off beta: never a downgrade");
}
