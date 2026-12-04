//! The job grant root checks before it starts a pool VM (pool PRD §7.2
//! [K5-15], rev 2.3; the Steward's design read, 12-03).
//!
//! Root takes nothing about a job's account from k2-node. A VM start
//! carries a [`JobGrant`] the pool home signed; [`verify_grant`] is the only
//! maker of a [`VerifiedGrant`], and [`super::vm::plan`] takes nothing
//! else, so an unsigned or widened ask never reaches a cache path, a size
//! or a network. Checks, in order:
//! - the grant's kid is one of the (at most [`GRANT_KEYS_MAX`]) keys pinned
//!   in root's `jobs.toml` (`grant_key_unknown`);
//! - its signature over every field, domain-separated
//!   ([`GRANT_DOMAIN`]), checks out against that key (`grant_bad_signature`);
//! - it names this host (`grant_wrong_host`);
//! - time: issued at most [`GRANT_SKEW_SECS`] in root's future
//!   (`grant_not_yet_valid`), a lifetime of at most
//!   [`GRANT_LIFETIME_MAX_SECS`] (`grant_lifetime`), not expired
//!   (`grant_expired`). The executor checks the clock is synced first;
//! - every [`VmStart`] field is the grant's (`grant_mismatch`): key,
//!   account, ws_key, caches (same order), size, image, network, max_secs;
//! - one grant, one VM: its key isn't in the used set (`grant_replayed`).
//!   The used set ([`UsedGrants`]) is written (0600, fsynced, its directory
//!   too) before the VM starts. If root comes up without it (missing or
//!   unreadable), it refuses every grant issued before it came up, so a
//!   restart inside a grant's lifetime can't reopen a replay.
//!
//! The key is ECDSA P-256, like every K2 signature (`k2_node_proto::crypto`'s
//! `sign_domain`/`verify_domain`), and used for grants only.

use std::collections::BTreeMap;
use std::path::Path;

use k2_node_proto::admin::AdminRefusal;
use serde::{Deserialize, Serialize};

use super::vm::{VmNetwork, VmSize, VmStart};

/// The signature's domain.
pub const GRANT_DOMAIN: &str = "k2-pool-grant-v1";
/// A grant lives at most this long (issued to expires).
pub const GRANT_LIFETIME_MAX_SECS: i64 = 600;
/// How far in root's future `issued_at` may be.
pub const GRANT_SKEW_SECS: i64 = 30;
/// Pinned grant keys: the current one and the next.
pub const GRANT_KEYS_MAX: usize = 2;
/// Root's used-grant set, in the executor's state dir.
pub const USED_FILE: &str = "vm-grants-used.json";
/// A kid: 1-32 of `a-z 0-9 -`.
pub const KID_MAX: usize = 32;
/// A host id: 1-128 of `A-Z a-z 0-9 . _ : -`.
pub const HOST_MAX: usize = 128;

pub const GRANT_KEY_UNKNOWN: &str = "grant_key_unknown";
pub const GRANT_BAD_SIGNATURE: &str = "grant_bad_signature";
pub const GRANT_WRONG_HOST: &str = "grant_wrong_host";
pub const GRANT_NOT_YET_VALID: &str = "grant_not_yet_valid";
pub const GRANT_LIFETIME: &str = "grant_lifetime";
pub const GRANT_EXPIRED: &str = "grant_expired";
pub const GRANT_MISMATCH: &str = "grant_mismatch";
pub const GRANT_REPLAYED: &str = "grant_replayed";
pub const GRANT_KEYS_BAD: &str = "grant_keys_bad";

/// One pinned key: `[[microvm.grant_keys]]`, and the image keys
/// (`[[microvm.image_keys]]`, [`super::vmimage`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantKey {
    pub kid: String,
    /// The public key, SPKI PEM (`-----BEGIN PUBLIC KEY-----`).
    pub public_key: String,
}

fn valid_kid(k: &str) -> bool {
    (1..=KID_MAX).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

pub fn valid_host(h: &str) -> bool {
    (1..=HOST_MAX).contains(&h.len()) && h.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'))
}

/// The pinned grant keys, each parsed: at most [`GRANT_KEYS_MAX`],
/// distinct kids.
pub fn check_keys(keys: &[GrantKey]) -> Result<Vec<(String, Vec<u8>)>, AdminRefusal> {
    check_pinned(keys, "grant", GRANT_KEYS_BAD)
}

/// Pinned P-256 keys (grant or image), each parsed: at most
/// [`GRANT_KEYS_MAX`], distinct kids; refused with `code`.
pub fn check_pinned(keys: &[GrantKey], what: &str, code: &str) -> Result<Vec<(String, Vec<u8>)>, AdminRefusal> {
    if keys.len() > GRANT_KEYS_MAX {
        return Err(AdminRefusal::new(code, format!("at most {GRANT_KEYS_MAX} {what} keys")));
    }
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    for k in keys {
        if !valid_kid(&k.kid) || out.iter().any(|(kid, _)| *kid == k.kid) {
            return Err(AdminRefusal::new(
                code,
                format!("{what} key id {:?}: 1-{KID_MAX} of a-z 0-9 -, no repeats", k.kid),
            ));
        }
        let der = k2_node_proto::crypto::pem_decode("PUBLIC KEY", &k.public_key).map_err(|e| AdminRefusal::new(code, format!("{what} key {}: {e}", k.kid)))?;
        k2_node_proto::crypto::p256_point_from_spki(&der).map_err(|e| AdminRefusal::new(code, format!("{what} key {}: {e}", k.kid)))?;
        out.push((k.kid.clone(), der));
    }
    Ok(out)
}

/// What the pool home grants one VM, and its signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobGrant {
    pub key: String,
    /// The host it may run on (root's own id for itself).
    pub host: String,
    pub account: String,
    pub ws_key: String,
    #[serde(default)]
    pub caches: Vec<String>,
    pub size: VmSize,
    pub image: String,
    pub network: VmNetwork,
    pub max_secs: u64,
    /// Unix seconds.
    pub issued_at: i64,
    pub expires_at: i64,
    pub kid: String,
    /// Base64 ECDSA P-256 (ASN.1) over [`JobGrant::signed_parts`].
    pub sig: String,
}

fn network_label(n: VmNetwork) -> &'static str {
    match n {
        VmNetwork::Public => "public",
        VmNetwork::None => "none",
    }
}

impl JobGrant {
    /// Every field but `sig`, in a fixed order, each length-prefixed by
    /// `signed_bytes` (so no field can run into the next).
    pub fn signed_parts(&self) -> Vec<Vec<u8>> {
        let mut p: Vec<Vec<u8>> = vec![
            self.key.as_bytes().to_vec(),
            self.host.as_bytes().to_vec(),
            self.account.as_bytes().to_vec(),
            self.ws_key.as_bytes().to_vec(),
            self.caches.len().to_string().into_bytes(),
        ];
        p.extend(self.caches.iter().map(|c| c.as_bytes().to_vec()));
        p.extend([
            self.size.label().as_bytes().to_vec(),
            self.image.as_bytes().to_vec(),
            network_label(self.network).as_bytes().to_vec(),
            self.max_secs.to_string().into_bytes(),
            self.issued_at.to_string().into_bytes(),
            self.expires_at.to_string().into_bytes(),
            self.kid.as_bytes().to_vec(),
        ]);
        p
    }

    /// The pool home's side (and tests'): sign with the grant key.
    pub fn sign(&mut self, key: &k2_node_proto::crypto::SigningKey) -> Result<(), String> {
        let parts = self.signed_parts();
        let refs: Vec<&[u8]> = parts.iter().map(|p| p.as_slice()).collect();
        self.sig = key.sign_domain(GRANT_DOMAIN, &refs)?;
        Ok(())
    }
}

/// Root's used-grant set: each used grant's key until it expires.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsedGrants {
    /// Job key -> the grant's `expires_at`.
    #[serde(default)]
    pub used: BTreeMap<String, i64>,
    /// Set when root came up without its file: grants issued before this
    /// are refused (never written; a read sets it).
    #[serde(skip)]
    pub since: Option<i64>,
}

impl UsedGrants {
    /// Record a grant before its VM starts; forget expired ones.
    pub fn record(&mut self, key: &str, expires_at: i64, now: i64) {
        self.used.retain(|_, exp| *exp + GRANT_SKEW_SECS >= now);
        self.used.insert(key.to_string(), expires_at);
    }
}

/// The used set, or (missing or unreadable) an empty one that refuses
/// every grant issued before `root_started_at`.
pub fn read_used(path: &Path, root_started_at: i64) -> UsedGrants {
    match std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<UsedGrants>(&b).ok()) {
        Some(u) => u,
        None => UsedGrants {
            used: BTreeMap::new(),
            since: Some(root_started_at),
        },
    }
}

/// 0600, the file fsynced before the rename and the directory after.
pub fn write_used(path: &Path, u: &UsedGrants) -> Result<(), String> {
    let b = serde_json::to_vec_pretty(u).map_err(|e| e.to_string())?;
    crate::util::atomic_write(path, &b, 0o600)?;
    let dir = path.parent().ok_or_else(|| format!("{} has no parent", path.display()))?;
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| format!("sync {}: {e}", dir.display()))
}

/// A grant root checked: the only way to a [`super::vm::plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedGrant {
    start: VmStart,
    expires_at: i64,
}

impl VerifiedGrant {
    pub fn start(&self) -> &VmStart {
        &self.start
    }
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }
    /// Tests elsewhere in the crate (the plan's goldens).
    #[cfg(test)]
    pub(crate) fn for_test(start: VmStart) -> Self {
        VerifiedGrant { start, expires_at: i64::MAX }
    }
}

fn refuse(code: &str, m: impl Into<String>) -> AdminRefusal {
    AdminRefusal::new(code, m)
}

/// Check `g` for the ask `s` on `host` at `now` (see the module doc). Pure:
/// the caller records the key in `used` and writes it before the VM starts.
pub fn verify_grant(s: &VmStart, g: &JobGrant, keys: &[GrantKey], host: &str, now: i64, used: &UsedGrants) -> Result<VerifiedGrant, AdminRefusal> {
    s.check()?;
    let keys = check_keys(keys)?;
    let Some((_, der)) = keys.iter().find(|(kid, _)| *kid == g.kid) else {
        return Err(refuse(GRANT_KEY_UNKNOWN, format!("grant key {:?} is not pinned here", g.kid)));
    };
    let parts = g.signed_parts();
    let refs: Vec<&[u8]> = parts.iter().map(|p| p.as_slice()).collect();
    if !k2_node_proto::crypto::verify_domain(der, GRANT_DOMAIN, &refs, &g.sig) {
        return Err(refuse(GRANT_BAD_SIGNATURE, "the grant's signature doesn't check out"));
    }
    if !valid_host(host) || g.host != host {
        return Err(refuse(GRANT_WRONG_HOST, "the grant is for another host"));
    }
    if g.issued_at > now + GRANT_SKEW_SECS {
        return Err(refuse(GRANT_NOT_YET_VALID, "the grant is issued in the future"));
    }
    if g.expires_at <= g.issued_at || g.expires_at - g.issued_at > GRANT_LIFETIME_MAX_SECS {
        return Err(refuse(GRANT_LIFETIME, format!("a grant lives 1-{GRANT_LIFETIME_MAX_SECS} s")));
    }
    if now >= g.expires_at {
        return Err(refuse(GRANT_EXPIRED, "the grant has expired"));
    }
    let same = s.key == g.key
        && s.account == g.account
        && s.ws_key == g.ws_key
        && s.caches == g.caches
        && s.size == g.size
        && s.image == g.image
        && s.network == g.network
        && s.max_secs == g.max_secs;
    if !same {
        return Err(refuse(GRANT_MISMATCH, "the VM asked for differs from the grant"));
    }
    if used.used.contains_key(&g.key) {
        return Err(refuse(GRANT_REPLAYED, "this grant's key already had a VM"));
    }
    if let Some(since) = used.since {
        if g.issued_at < since {
            return Err(refuse(GRANT_REPLAYED, "issued before root came up without its used-grant record"));
        }
    }
    Ok(VerifiedGrant {
        start: s.clone(),
        expires_at: g.expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_node_proto::crypto::SigningKey;

    const NOW: i64 = 1_800_000_000;
    const HOST: &str = "pool-host-1";

    fn start() -> VmStart {
        VmStart {
            key: "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1".into(),
            size: VmSize::M,
            image: "2026.12.03-1".into(),
            network: VmNetwork::None,
            account: "acct-42".into(),
            ws_key: "0123456789abcdef".into(),
            caches: vec!["cargo".into()],
            max_secs: 3600,
            secrets: false,
        }
    }

    fn grant_for(s: &VmStart, key: &SigningKey, kid: &str) -> JobGrant {
        let mut g = JobGrant {
            key: s.key.clone(),
            host: HOST.into(),
            account: s.account.clone(),
            ws_key: s.ws_key.clone(),
            caches: s.caches.clone(),
            size: s.size,
            image: s.image.clone(),
            network: s.network,
            max_secs: s.max_secs,
            issued_at: NOW - 5,
            expires_at: NOW + 295,
            kid: kid.into(),
            sig: String::new(),
        };
        g.sign(key).unwrap();
        g
    }

    fn pinned(key: &SigningKey, kid: &str) -> GrantKey {
        GrantKey {
            kid: kid.into(),
            public_key: key.spki_pem(),
        }
    }

    fn code(r: Result<VerifiedGrant, AdminRefusal>) -> String {
        r.unwrap_err().code
    }

    #[test]
    fn a_signed_matching_grant_verifies() {
        let k = SigningKey::generate().unwrap();
        let g = grant_for(&start(), &k, "g1");
        let v = verify_grant(&start(), &g, &[pinned(&k, "g1")], HOST, NOW, &UsedGrants::default()).unwrap();
        assert_eq!(v.start(), &start());
        assert_eq!(v.expires_at(), NOW + 295);
    }

    #[test]
    fn only_a_pinned_key_counts() {
        let k = SigningKey::generate().unwrap();
        let other = SigningKey::generate().unwrap();
        let g = grant_for(&start(), &k, "g1");
        assert_eq!(
            code(verify_grant(&start(), &g, &[pinned(&other, "g2")], HOST, NOW, &Default::default())),
            GRANT_KEY_UNKNOWN
        );
        // The right kid, the wrong key: the signature fails.
        assert_eq!(
            code(verify_grant(&start(), &g, &[pinned(&other, "g1")], HOST, NOW, &Default::default())),
            GRANT_BAD_SIGNATURE
        );
        // Rotation: old and next pinned together, either verifies.
        let next = SigningKey::generate().unwrap();
        let both = [pinned(&k, "g1"), pinned(&next, "g2")];
        assert!(verify_grant(&start(), &g, &both, HOST, NOW, &Default::default()).is_ok());
        assert!(verify_grant(&start(), &grant_for(&start(), &next, "g2"), &both, HOST, NOW, &Default::default()).is_ok());
        // More than two, a repeated kid or a bad key: refused outright.
        let three = [pinned(&k, "g1"), pinned(&next, "g2"), pinned(&other, "g3")];
        assert_eq!(code(verify_grant(&start(), &g, &three, HOST, NOW, &Default::default())), GRANT_KEYS_BAD);
        assert_eq!(
            code(verify_grant(
                &start(),
                &g,
                &[pinned(&k, "g1"), pinned(&next, "g1")],
                HOST,
                NOW,
                &Default::default()
            )),
            GRANT_KEYS_BAD
        );
        let junk = GrantKey {
            kid: "g1".into(),
            public_key: "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n".into(),
        };
        assert_eq!(code(verify_grant(&start(), &g, &[junk], HOST, NOW, &Default::default())), GRANT_KEYS_BAD);
    }

    #[test]
    fn every_signed_field_is_covered() {
        let k = SigningKey::generate().unwrap();
        let keys = [pinned(&k, "g1")];
        let g = grant_for(&start(), &k, "g1");
        // Change any one field after signing: the signature no longer holds.
        type Tweak = Box<dyn Fn(&mut JobGrant)>;
        let tweaks: Vec<(&str, Tweak)> = vec![
            ("key", Box::new(|g| g.key.push('x'))),
            ("host", Box::new(|g| g.host.push('x'))),
            ("account", Box::new(|g| g.account.push('x'))),
            ("ws_key", Box::new(|g| g.ws_key = "fedcba9876543210".into())),
            ("caches", Box::new(|g| g.caches.push("npm".into()))),
            ("size", Box::new(|g| g.size = VmSize::L)),
            ("image", Box::new(|g| g.image = "2026.12.04-1".into())),
            ("network", Box::new(|g| g.network = VmNetwork::Public)),
            ("max_secs", Box::new(|g| g.max_secs += 1)),
            ("issued_at", Box::new(|g| g.issued_at -= 1)),
            ("expires_at", Box::new(|g| g.expires_at += 1)),
        ];
        for (what, t) in tweaks {
            let mut bad = g.clone();
            t(&mut bad);
            assert_eq!(
                code(verify_grant(&start(), &bad, &keys, HOST, NOW, &Default::default())),
                GRANT_BAD_SIGNATURE,
                "{what}"
            );
        }
        // Moving a byte across a field boundary (host "pool-host-1" +
        // account "acct-42" to "pool-host-1a" + "cct-42") changes the signed
        // bytes too: each field is length-prefixed.
        let s2 = VmStart {
            account: "cct-42".into(),
            ..start()
        };
        let mut shifted = g.clone();
        shifted.host = format!("{HOST}a");
        shifted.account = s2.account.clone();
        assert_eq!(
            code(verify_grant(&s2, &shifted, &keys, &shifted.host, NOW, &Default::default())),
            GRANT_BAD_SIGNATURE
        );
    }

    #[test]
    fn the_ask_must_be_the_grant() {
        let k = SigningKey::generate().unwrap();
        let keys = [pinned(&k, "g1")];
        let g = grant_for(&start(), &k, "g1");
        let asks: Vec<(&str, VmStart)> = vec![
            (
                "network none to public",
                VmStart {
                    network: VmNetwork::Public,
                    ..start()
                },
            ),
            (
                "another account's cache dir",
                VmStart {
                    account: "acct-7".into(),
                    ..start()
                },
            ),
            (
                "another workspace",
                VmStart {
                    ws_key: "fedcba9876543210".into(),
                    ..start()
                },
            ),
            (
                "one more cache",
                VmStart {
                    caches: vec!["cargo".into(), "npm".into()],
                    ..start()
                },
            ),
            ("no cache", VmStart { caches: vec![], ..start() }),
            ("a bigger size", VmStart { size: VmSize::L, ..start() }),
            ("longer", VmStart { max_secs: 7200, ..start() }),
            (
                "another image",
                VmStart {
                    image: "2026.12.04-1".into(),
                    ..start()
                },
            ),
            (
                "another key",
                VmStart {
                    key: "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g2".into(),
                    ..start()
                },
            ),
        ];
        for (what, s) in asks {
            assert_eq!(code(verify_grant(&s, &g, &keys, HOST, NOW, &Default::default())), GRANT_MISMATCH, "{what}");
        }
    }

    #[test]
    fn host_and_time_are_checked() {
        let k = SigningKey::generate().unwrap();
        let keys = [pinned(&k, "g1")];
        let g = grant_for(&start(), &k, "g1");
        let v = |g: &JobGrant, host: &str, now: i64| verify_grant(&start(), g, &keys, host, now, &Default::default());
        assert_eq!(code(v(&g, "pool-host-2", NOW)), GRANT_WRONG_HOST);
        assert_eq!(code(v(&g, "", NOW)), GRANT_WRONG_HOST);
        assert_eq!(code(v(&g, HOST, NOW + 295)), GRANT_EXPIRED);
        assert!(v(&g, HOST, NOW + 294).is_ok());
        // Issued in root's future: up to the skew is fine.
        assert!(v(&g, HOST, NOW - 5 - GRANT_SKEW_SECS).is_ok());
        assert_eq!(code(v(&g, HOST, NOW - 6 - GRANT_SKEW_SECS)), GRANT_NOT_YET_VALID);
        // A key holder can't mint a long-lived grant.
        let mut long = grant_for(&start(), &k, "g1");
        long.expires_at = long.issued_at + GRANT_LIFETIME_MAX_SECS + 1;
        long.sign(&k).unwrap();
        assert_eq!(code(v(&long, HOST, NOW)), GRANT_LIFETIME);
        let mut backwards = grant_for(&start(), &k, "g1");
        backwards.expires_at = backwards.issued_at;
        backwards.sign(&k).unwrap();
        assert_eq!(code(v(&backwards, HOST, NOW)), GRANT_LIFETIME);
    }

    #[test]
    fn one_grant_one_vm_even_across_a_restart() {
        let k = SigningKey::generate().unwrap();
        let keys = [pinned(&k, "g1")];
        let g = grant_for(&start(), &k, "g1");
        let dir = std::env::temp_dir().join(format!("k2-vmgrant-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(USED_FILE);
        // First use: recorded and written before the VM would start.
        let mut used = read_used(&path, NOW - 1000);
        assert_eq!(used.since, Some(NOW - 1000), "no file: grants from before root came up are refused");
        verify_grant(&start(), &g, &keys, HOST, NOW, &used).unwrap();
        used.record(&g.key, g.expires_at, NOW);
        write_used(&path, &used).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        // Root restarts: the file says it was used.
        let after = read_used(&path, NOW + 10);
        assert_eq!(after.since, None);
        assert_eq!(code(verify_grant(&start(), &g, &keys, HOST, NOW + 20, &after)), GRANT_REPLAYED);
        // The file is lost: anything issued before the restart is refused,
        // a fresh grant isn't.
        std::fs::remove_file(&path).unwrap();
        let lost = read_used(&path, NOW + 10);
        assert_eq!(code(verify_grant(&start(), &g, &keys, HOST, NOW + 20, &lost)), GRANT_REPLAYED);
        let mut fresh = grant_for(&start(), &k, "g1");
        fresh.issued_at = NOW + 15;
        fresh.expires_at = NOW + 300;
        fresh.sign(&k).unwrap();
        assert!(verify_grant(&start(), &fresh, &keys, HOST, NOW + 20, &lost).is_ok());
        // An unreadable file reads like a lost one.
        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(read_used(&path, NOW + 10).since, Some(NOW + 10));
        // Expired keys are forgotten as new ones are recorded.
        let mut u = UsedGrants::default();
        u.record("old", NOW - 100, NOW - 200);
        u.record("new", NOW + 300, NOW);
        assert_eq!(u.used.keys().collect::<Vec<_>>(), ["new"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_grant_parses_strictly() {
        let k = SigningKey::generate().unwrap();
        let g = grant_for(&start(), &k, "g1");
        let mut v = serde_json::to_value(&g).unwrap();
        assert_eq!(serde_json::from_value::<JobGrant>(v.clone()).unwrap(), g);
        v["uid"] = serde_json::json!(0);
        assert!(serde_json::from_value::<JobGrant>(v).is_err());
    }
}
