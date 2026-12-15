//! K2 edge attestation — Ed25519 proof that a request was proxied by a
//! first-party K2 edge (the `*.app.k2.dev` Worker or the k2.dev dashboard).
//!
//! PRD `prd-connect-login-edge-only-v1.md` §3. Pure verification: parse the
//! `X-K2-Edge-Sig` header, rebuild the signed message from the bytes the
//! daemon actually received, and check it against the trusted key set.
//!
//! ## Header
//!
//! ```text
//! X-K2-Edge-Sig: v1;kid=<key id>;ts=<unix seconds>;nonce=<16-32 hex>;ip=<client ip or ->;sig=<base64 std, 64 bytes>
//! ```
//!
//! ## Signed message (exact bytes, `\n`-joined, no trailing newline)
//!
//! ```text
//! k2-edge-v1
//! <METHOD>
//! <path without query>
//! <sub>          # tunnel subdomain label the edge is proxying for, lowercase
//! <ts>
//! <nonce>
//! <ip>
//! <sha256 hex of request body, lowercase; sha256("") for empty>
//! ```
//!
//! ## Checks (A1–A6)
//!
//! - **A1** `kid` in the trusted set = this brand's baked keys (the
//!   dashboard's, `zones.edge_keys` and, in our brands, the k2.dev sign-in
//!   edge's: [`brand_baked_keys`]), never a revoked kid. In a test
//!   build only, plus the `~/.k2/edge-keys.json` override
//!   (`{"keys":[{"kid":"…","pub":"<b64 raw 32>"}]}`; same kid overrides,
//!   new kid extends; malformed → log + ignore the file). A release build
//!   never reads that file (0.47.0, E6): it sits in the daemon user's own
//!   home, and a key there would vouch for a sign-in and for the forwarded
//!   host and client address (`routes::forwarded`).
//! - **A2** `|now − ts| ≤ 120 s`.
//! - **A3** Nonce unseen (bounded in-memory set, evicted by ts).
//! - **A4** `<sub>` equals this daemon's configured tunnel subdomain
//!   (compared lowercase) — a signature minted for another customer's host
//!   never verifies here.
//! - **A5** Body hash recomputed from the received bytes.
//! - **A6** Signature valid. Any failure is a REJECT; the caller renders the
//!   same response as "no header" (no oracle). The reason is only audited.
//!
//! **A7** is the caller's contract: this header is consulted ONLY on tunnel
//! ingress and ONLY for the gated paths. It never grants anything else.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use aws_lc_rs::signature::{UnparsedPublicKey, ED25519};
use base64::Engine;
use sha2::{Digest, Sha256};

/// The attestation header name (case-insensitive on the wire).
pub const HEADER_NAME: &str = "X-K2-Edge-Sig";

/// Fixed first line of the signed message.
pub const MESSAGE_PREFIX: &str = "k2-edge-v1";

/// A2 — maximum |now − ts| accepted, in seconds.
pub const MAX_SKEW_SECS: i64 = 120;

/// A3 — bounded nonce memory (≥ 10k per PRD).
pub const NONCE_CAPACITY: usize = 16_384;

/// Baked first-party PUBLIC keys (safe to commit). Rotation = add the new
/// kid here (release), switch the edge, remove the old kid next release.
/// The relays' login signer for `*.app.k2.dev` off Cloudflare joins here when
/// K2 Web has its kid (custom domains PB-A11, KW-B5; that cut-over is not in
/// 0.46.8); until then `~/.k2/edge-keys.json` can carry it.
pub const BAKED_KEYS: &[(&str, &str)] = &[
    (
        "k2-edge-app-2026-09",
        "fVxnKKXUpYB+h+9WIjLGPZ2yXngDYs04rUak/wQIQxk=",
    ),
    (
        "k2-edge-dash-2026-09",
        "FYeIcpLWpX6Wdc5NquR99Syc6hShaYsppFF9hMiaKVs=",
    ),
];

/// A verified attestation — what the gate hands to the audit record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attestation {
    pub kid: String,
    /// Client IP as asserted by the edge (`-` when the edge had none).
    pub ip: String,
    pub ts: i64,
    pub nonce: String,
}

/// Why verification failed. Every variant is a reject; `reason()` is the
/// audit token (`bad_attest:<reason>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttestError {
    /// No `X-K2-Edge-Sig` header at all (audited as `blocked_ingress`).
    Missing,
    Malformed(&'static str),
    UnknownKid,
    Stale,
    ReplayedNonce,
    WrongSub,
    BadSignature,
    /// This daemon has no tunnel subdomain configured — nothing can be
    /// attested for it.
    NoSubdomain,
}

impl AttestError {
    pub fn reason(&self) -> &'static str {
        match self {
            AttestError::Missing => "missing",
            AttestError::Malformed(_) => "malformed",
            AttestError::UnknownKid => "unknown_kid",
            AttestError::Stale => "stale",
            AttestError::ReplayedNonce => "replay",
            AttestError::WrongSub => "wrong_sub",
            AttestError::BadSignature => "bad_sig",
            AttestError::NoSubdomain => "no_subdomain",
        }
    }
}

impl std::fmt::Display for AttestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AttestError::Malformed(why) => write!(f, "malformed: {why}"),
            other => f.write_str(other.reason()),
        }
    }
}

/// Parsed (not yet verified) header fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHeader {
    pub kid: String,
    pub ts: i64,
    pub nonce: String,
    pub ip: String,
    pub sig: Vec<u8>,
}

/// Lowercase hex SHA-256 of `body` (`sha256("")` for empty).
pub fn body_sha256_hex(body: &[u8]) -> String {
    let digest = Sha256::digest(body);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Rebuild the exact signed message bytes (§3). `path` must already be the
/// path WITHOUT its query string; `sub` must already be lowercase.
pub fn signed_message(
    method: &str,
    path: &str,
    sub: &str,
    ts: i64,
    nonce: &str,
    ip: &str,
    body: &[u8],
) -> Vec<u8> {
    format!(
        "{MESSAGE_PREFIX}\n{method}\n{path}\n{sub}\n{ts}\n{nonce}\n{ip}\n{}",
        body_sha256_hex(body)
    )
    .into_bytes()
}

/// Parse the header value. Strict: `v1` first, every field present exactly
/// once, nonce 16–32 lowercase/uppercase hex, sig 64 raw bytes.
pub fn parse_header(value: &str) -> Result<ParsedHeader, AttestError> {
    let value = value.trim();
    if !value.is_ascii() {
        return Err(AttestError::Malformed("non-ascii"));
    }
    let mut parts = value.split(';');
    if parts.next().map(str::trim) != Some("v1") {
        return Err(AttestError::Malformed("version"));
    }
    let mut kid: Option<String> = None;
    let mut ts: Option<i64> = None;
    let mut nonce: Option<String> = None;
    let mut ip: Option<String> = None;
    let mut sig: Option<Vec<u8>> = None;
    for part in parts {
        let part = part.trim();
        let Some((k, v)) = part.split_once('=') else {
            return Err(AttestError::Malformed("field"));
        };
        let v = v.trim();
        match k.trim() {
            "kid" => {
                if kid.is_some() || v.is_empty() || v.len() > 64 {
                    return Err(AttestError::Malformed("kid"));
                }
                if !v
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
                {
                    return Err(AttestError::Malformed("kid"));
                }
                kid = Some(v.to_string());
            }
            "ts" => {
                if ts.is_some() {
                    return Err(AttestError::Malformed("ts"));
                }
                ts = Some(v.parse::<i64>().map_err(|_| AttestError::Malformed("ts"))?);
            }
            "nonce" => {
                if nonce.is_some()
                    || v.len() < 16
                    || v.len() > 32
                    || !v.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(AttestError::Malformed("nonce"));
                }
                nonce = Some(v.to_string());
            }
            "ip" => {
                if ip.is_some() || v.is_empty() || v.len() > 64 || v.contains('\n') {
                    return Err(AttestError::Malformed("ip"));
                }
                ip = Some(v.to_string());
            }
            "sig" => {
                if sig.is_some() {
                    return Err(AttestError::Malformed("sig"));
                }
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(v)
                    .map_err(|_| AttestError::Malformed("sig"))?;
                if raw.len() != 64 {
                    return Err(AttestError::Malformed("sig"));
                }
                sig = Some(raw);
            }
            _ => return Err(AttestError::Malformed("unknown-field")),
        }
    }
    Ok(ParsedHeader {
        kid: kid.ok_or(AttestError::Malformed("kid"))?,
        ts: ts.ok_or(AttestError::Malformed("ts"))?,
        nonce: nonce.ok_or(AttestError::Malformed("nonce"))?,
        ip: ip.ok_or(AttestError::Malformed("ip"))?,
        sig: sig.ok_or(AttestError::Malformed("sig"))?,
    })
}

// ─────────────────────────────────────────────────────────────────────
// Trusted key set (A1)
// ─────────────────────────────────────────────────────────────────────

/// `~/.k2/edge-keys.json` — optional operator override / extension.
pub fn override_path() -> PathBuf {
    crate::paths::k2_home()
        .join("edge-keys.json")
}

fn decode_pub(b64: &str) -> Option<[u8; 32]> {
    let raw = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    raw.try_into().ok()
}

/// The kid the `*.app.k2.dev` sign-in edge (the k2.dev Cloudflare
/// Worker) signs with; its public half is in [`BAKED_KEYS`].
pub const K2_DEV_APP_EDGE_KID: &str = "k2-edge-app-2026-09";

/// The baked half of [`trusted_keys`], per brand: the k2.dev dashboard's
/// keys ([`BAKED_KEYS`] with [`DASH_KID_PREFIX`]; our shared dashboard),
/// in our brands (k2, k5) the k2.dev sign-in edge's key
/// ([`K2_DEV_APP_EDGE_KID`]), and this brand's own sign-in edge keys
/// (`zones.edge_keys`, `hosts::EDGE_KEYS`). Brand k2's edge key is that
/// same kid, so its set is [`BAKED_KEYS`] exactly. Brand k5 trusts its own
/// edge (app.k5.dev) and also the k2.dev edge: a Mac switched from K2 to K5
/// keeps its `<label>.k2.dev` name, so its remote password sign-ins, session
/// revivals and phone sign-ins come through `<label>.app.k2.dev`, signed
/// with K2's app key. That trust stays until k2.dev's untrust release
/// (k2.dev ends 2027-05-24). It is never in a brand
/// file (`zones.edge_keys` holds only the brand's own keys, and a partner's
/// may never hold ours), and a brand that isn't ours never trusts it: its
/// set is the dashboard's and its own. The dashboard steps
/// ([`dashboard_keys`]) and the claim keys ([`claim_keys`]) never hold it.
pub fn brand_baked_keys() -> Vec<(&'static str, &'static str)> {
    brand_baked_keys_with(crate::hosts::EDGE_KEYS, crate::brand::IS_OURS)
}

/// [`brand_baked_keys`] for a given edge key list; `ours`: whether the
/// brand is one of ours (it then also trusts [`K2_DEV_APP_EDGE_KID`]).
fn brand_baked_keys_with(edge: &[crate::hosts::EdgeKey], ours: bool) -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<(&'static str, &'static str)> =
        BAKED_KEYS.iter().filter(|(kid, _)| kid.starts_with(DASH_KID_PREFIX)).copied().collect();
    if ours {
        // Until k2.dev's untrust release (k2.dev ends 2027-05-24).
        out.extend(BAKED_KEYS.iter().filter(|(kid, _)| *kid == K2_DEV_APP_EDGE_KID).copied());
    }
    for k in edge {
        if !out.iter().any(|(kid, _)| *kid == k.kid) {
            out.push((k.kid, k.pubkey));
        }
    }
    out
}

/// The trusted `kid → raw 32-byte public key` map: the brand's baked keys
/// and, in a test build only ([`crate::TEST_BUILD`]), the override file
/// layered on top (same kid replaces, new kid extends). A malformed file is
/// logged and IGNORED — the baked set always stands. A revoked kid is never
/// in it ([`kid_revoked`]).
pub fn trusted_keys() -> HashMap<String, [u8; 32]> {
    trusted_key_set(crate::TEST_BUILD)
}

/// [`trusted_keys`]; `with_file`: also the override file's entries (only a
/// test build passes `true`).
fn trusted_key_set(with_file: bool) -> HashMap<String, [u8; 32]> {
    let mut keys = baked_and_override(with_file);
    keys.retain(|kid, _| !kid_revoked(kid));
    keys
}

fn baked_and_override(with_file: bool) -> HashMap<String, [u8; 32]> {
    let mut keys: HashMap<String, [u8; 32]> = HashMap::new();
    for (kid, b64) in brand_baked_keys() {
        match decode_pub(b64) {
            Some(k) => {
                keys.insert((*kid).to_string(), k);
            }
            None => crate::log_debug!("[edge_attest] BUG: baked key {kid} does not decode"),
        }
    }
    let path = override_path();
    if !with_file {
        if path.exists() {
            crate::log_debug!(
                "[edge_attest] {} is not read by a release build: edge keys come from the brand file only",
                path.display()
            );
        }
        return keys;
    }
    if !path.exists() {
        return keys;
    }
    let raw = match std::fs::read_to_string(&path) {
        Ok(r) => r,
        Err(e) => {
            crate::log_debug!("[edge_attest] WARN read {}: {e} — using baked keys only", path.display());
            return keys;
        }
    };
    let parsed: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            crate::log_debug!("[edge_attest] WARN malformed {}: {e} — ignoring file", path.display());
            return keys;
        }
    };
    let Some(list) = parsed.get("keys").and_then(|k| k.as_array()) else {
        crate::log_debug!("[edge_attest] WARN {} has no \"keys\" array — ignoring file", path.display());
        return keys;
    };
    for entry in list {
        let kid = entry.get("kid").and_then(|k| k.as_str()).unwrap_or("").trim();
        let pub_b64 = entry.get("pub").and_then(|k| k.as_str()).unwrap_or("").trim();
        if kid.is_empty() {
            crate::log_debug!("[edge_attest] WARN {}: entry without kid — skipped", path.display());
            continue;
        }
        match decode_pub(pub_b64) {
            Some(k) => {
                keys.insert(kid.to_string(), k);
            }
            None => crate::log_debug!(
                "[edge_attest] WARN {}: kid {kid} pub is not base64 of 32 bytes — skipped",
                path.display()
            ),
        }
    }
    keys
}

// ─────────────────────────────────────────────────────────────────────
// Nonce memory (A3)
// ─────────────────────────────────────────────────────────────────────

struct NonceSet {
    seen: HashMap<String, i64>,
    order: VecDeque<String>,
}

fn nonces() -> &'static Mutex<NonceSet> {
    static NONCES: OnceLock<Mutex<NonceSet>> = OnceLock::new();
    NONCES.get_or_init(|| {
        Mutex::new(NonceSet {
            seen: HashMap::new(),
            order: VecDeque::new(),
        })
    })
}

/// Atomically record `nonce` (stamped `ts`). Returns `false` when it was
/// already present within the window (replay). Evicts entries older than
/// the skew window (by ts) and caps the set at [`NONCE_CAPACITY`].
fn record_nonce(nonce: &str, ts: i64, now: i64) -> bool {
    let mut g = nonces().lock().unwrap_or_else(|p| p.into_inner());
    // Evict by ts: anything outside the accept window can never be
    // replayed successfully (A2 rejects it first), so it need not be kept.
    let cutoff = now - MAX_SKEW_SECS - 1;
    while let Some(front) = g.order.front() {
        let stale = g.seen.get(front).map(|t| *t < cutoff).unwrap_or(true);
        if !stale {
            break;
        }
        let k = g.order.pop_front().expect("front exists");
        g.seen.remove(&k);
    }
    while g.order.len() >= NONCE_CAPACITY {
        if let Some(k) = g.order.pop_front() {
            g.seen.remove(&k);
        }
    }
    if g.seen.contains_key(nonce) {
        return false;
    }
    g.seen.insert(nonce.to_string(), ts);
    g.order.push_back(nonce.to_string());
    true
}

// ─────────────────────────────────────────────────────────────────────
// Verify
// ─────────────────────────────────────────────────────────────────────

/// Current unix seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Verify `header` (the raw `X-K2-Edge-Sig` value, or `None` when absent)
/// for a request `method path` whose received body is `body`, against this
/// daemon's tunnel subdomain `expected_sub` (any case; compared lowercase)
/// at time `now` (unix seconds). Every failure is a reject.
pub fn verify(
    header: Option<&str>,
    method: &str,
    path: &str,
    body: &[u8],
    expected_sub: &str,
    now: i64,
) -> Result<Attestation, AttestError> {
    verify_with_keys(header, method, path, body, expected_sub, now, &trusted_keys())
}

/// The k2.dev dashboard's key-id prefix (`k2-edge-dash-2026-09`, …). Only
/// k2.dev's own server holds these private halves; the `*.app.k2.dev`
/// Worker's keys (`k2-edge-app-…`) proxy any browser and never count.
pub const DASH_KID_PREFIX: &str = "k2-edge-dash-";

/// The keys a dashboard-only step ([`verify_dashboard`]) trusts: the BAKED
/// dashboard keys only. `~/.k2/edge-keys.json` never adds or replaces one
/// in a release build: that file is in the daemon user's own home, so a
/// process on this box (an agent) could otherwise trust a key of its own.
/// A test build (`test-util`) also reads the file's dashboard-prefixed
/// entries, so tests sign with an ephemeral key.
pub fn dashboard_keys() -> HashMap<String, [u8; 32]> {
    dashboard_key_set(crate::TEST_BUILD)
}

/// [`dashboard_keys`]; `with_file`: also the override file's dashboard
/// entries (test builds only).
fn dashboard_key_set(with_file: bool) -> HashMap<String, [u8; 32]> {
    let mut keys: HashMap<String, [u8; 32]> = BAKED_KEYS
        .iter()
        .filter(|(kid, _)| kid.starts_with(DASH_KID_PREFIX) && !kid_revoked(kid))
        .filter_map(|(kid, b64)| decode_pub(b64).map(|k| ((*kid).to_string(), k)))
        .collect();
    if with_file {
        keys.extend(trusted_keys().into_iter().filter(|(kid, _)| kid.starts_with(DASH_KID_PREFIX)));
    }
    keys
}

/// Whether `kid` is revoked. The edge-key revocation list
/// (`edge-revocations.json`) is its own later step; until it lands no kid
/// is revoked. Every key set built here asks this (the dashboard's and
/// the claim keys), so that step adds its reader in this one place and
/// covers claim kids as well as edge kids.
pub fn kid_revoked(kid: &str) -> bool {
    let _ = kid;
    false
}

/// The keys a first-owner claim for a brand that isn't ours is signed
/// with: the brand file's `control.claim_keys`, baked into the build
/// (`hosts::CLAIM_KEYS`; none in ours). Never `~/.k2/edge-keys.json`, in
/// any build, never one of our baked keys, never one of the brand's
/// sign-in edge keys, never a revoked kid ([`claim_key_set`]).
pub fn claim_keys() -> HashMap<String, [u8; 32]> {
    let pairs = |l: &[crate::hosts::EdgeKey]| l.iter().map(|k| (k.kid, k.pubkey)).collect::<Vec<_>>();
    claim_key_set(&pairs(crate::hosts::CLAIM_KEYS), &pairs(crate::hosts::EDGE_KEYS), BAKED_KEYS)
}

/// [`claim_keys`] from the lists given (kid, standard base64): each claim
/// key that decodes, less any that shares its kid or its key with one of
/// `edge` (the brand's sign-in edge keys: the sign-in edge's key never
/// signs a claim) or `baked` (our dashboard and app keys), and any revoked
/// kid. The brand file's reader refuses such a key already; this keeps a
/// build that slipped past it from trusting one.
pub fn claim_key_set(claim: &[(&str, &str)], edge: &[(&str, &str)], baked: &[(&str, &str)]) -> HashMap<String, [u8; 32]> {
    let others: Vec<(&str, Option<[u8; 32]>)> = edge.iter().chain(baked).map(|(k, p)| (*k, decode_pub(p))).collect();
    claim
        .iter()
        .filter(|(kid, _)| !kid_revoked(kid))
        .filter_map(|(kid, b64)| decode_pub(b64).map(|key| (*kid, key)))
        .filter(|(kid, key)| !others.iter().any(|(k, p)| k == kid || *p == Some(*key)))
        .map(|(kid, key)| (kid.to_string(), key))
        .collect()
}

/// [`verify`] for a step only the k2.dev dashboard may sign
/// ([`dashboard_keys`]): an app-Worker key, or a key added in
/// `edge-keys.json`, is `UnknownKid`.
pub fn verify_dashboard(
    header: Option<&str>,
    method: &str,
    path: &str,
    body: &[u8],
    expected_sub: &str,
    now: i64,
) -> Result<Attestation, AttestError> {
    verify_with_keys(header, method, path, body, expected_sub, now, &dashboard_keys())
}

/// [`verify`] against a given `kid → key` set.
pub fn verify_with_keys(
    header: Option<&str>,
    method: &str,
    path: &str,
    body: &[u8],
    expected_sub: &str,
    now: i64,
    keys: &HashMap<String, [u8; 32]>,
) -> Result<Attestation, AttestError> {
    let header = header.ok_or(AttestError::Missing)?;
    let parsed = parse_header(header)?;
    // A1
    let pub_key = keys.get(&parsed.kid).ok_or(AttestError::UnknownKid)?;
    // A2
    if now.abs_diff(parsed.ts) > MAX_SKEW_SECS as u64 {
        return Err(AttestError::Stale);
    }
    // A4 — a daemon with no subdomain cannot be behind the edge.
    let sub = expected_sub.trim().to_ascii_lowercase();
    if sub.is_empty() {
        return Err(AttestError::NoSubdomain);
    }
    // A5 + A6 — path without query (caller strips), body hash recomputed.
    let path = path.split_once('?').map(|(p, _)| p).unwrap_or(path);
    let msg = signed_message(method, path, &sub, parsed.ts, &parsed.nonce, &parsed.ip, body);
    if UnparsedPublicKey::new(&ED25519, pub_key.as_slice())
        .verify(&msg, &parsed.sig)
        .is_err()
    {
        // The signature covers `sub`, so an envelope minted for another
        // customer's host fails HERE. The header carries no sub of its own
        // (v1 derives it from the daemon), so without a hint the honest
        // reason is `bad_sig`; `verify_with_host_hint` refines it to
        // `wrong_sub` when the caller knows the label the edge signed for.
        return Err(AttestError::BadSignature);
    }
    // A3 — only after the signature verified, so unauthenticated garbage
    // cannot pollute the nonce memory. Atomic check-and-insert.
    if !record_nonce(&parsed.nonce, parsed.ts, now) {
        return Err(AttestError::ReplayedNonce);
    }
    Ok(Attestation {
        kid: parsed.kid,
        ip: parsed.ip,
        ts: parsed.ts,
        nonce: parsed.nonce,
    })
}

/// Like [`verify`] but also classifies a signature that WOULD verify for
/// `signed_sub` (the label the edge actually signed for, when the caller
/// knows it — e.g. from the request's Host) as [`AttestError::WrongSub`]
/// instead of `bad_sig`. Purely an audit-quality refinement; the response
/// is identical. When `signed_sub` is `None` this is exactly [`verify`].
pub fn verify_with_host_hint(
    header: Option<&str>,
    method: &str,
    path: &str,
    body: &[u8],
    expected_sub: &str,
    signed_sub_hint: Option<&str>,
    now: i64,
) -> Result<Attestation, AttestError> {
    match verify(header, method, path, body, expected_sub, now) {
        Err(AttestError::BadSignature) => {
            if let (Some(hint), Some(h)) = (signed_sub_hint, header) {
                let hint = hint.trim().to_ascii_lowercase();
                if !hint.is_empty() && hint != expected_sub.trim().to_ascii_lowercase() {
                    if let Ok(parsed) = parse_header(h) {
                        let keys = trusted_keys();
                        if let Some(pub_key) = keys.get(&parsed.kid) {
                            let path = path.split_once('?').map(|(p, _)| p).unwrap_or(path);
                            let msg = signed_message(
                                method,
                                path,
                                &hint,
                                parsed.ts,
                                &parsed.nonce,
                                &parsed.ip,
                                body,
                            );
                            if UnparsedPublicKey::new(&ED25519, pub_key.as_slice())
                                .verify(&msg, &parsed.sig)
                                .is_ok()
                            {
                                return Err(AttestError::WrongSub);
                            }
                        }
                    }
                }
            }
            Err(AttestError::BadSignature)
        }
        other => other,
    }
}

// ─────────────────────────────────────────────────────────────────────
// Signer — an Ed25519 edge signer (ephemeral keys for tests; the same
// message builder a Rust edge would use). Never holds a baked private key.
// ─────────────────────────────────────────────────────────────────────

/// An Ed25519 signer that mints `X-K2-Edge-Sig` headers for a `kid`.
/// Tests generate an EPHEMERAL keypair and trust it through the
/// `~/.k2/edge-keys.json` override — the real private halves never enter
/// the repo.
pub struct EdgeSigner {
    kid: String,
    key: aws_lc_rs::signature::Ed25519KeyPair,
}

impl EdgeSigner {
    /// Generate a fresh keypair for `kid`.
    pub fn generate(kid: &str) -> Result<Self, String> {
        let rng = aws_lc_rs::rand::SystemRandom::new();
        let doc = aws_lc_rs::signature::Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|e| format!("generate ed25519 keypair: {e}"))?;
        let key = aws_lc_rs::signature::Ed25519KeyPair::from_pkcs8(doc.as_ref())
            .map_err(|e| format!("parse generated keypair: {e}"))?;
        Ok(Self {
            kid: kid.to_string(),
            key,
        })
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// Raw 32-byte public key, base64 (standard) — the `pub` field of the
    /// override file.
    pub fn public_key_b64(&self) -> String {
        use aws_lc_rs::signature::KeyPair;
        base64::engine::general_purpose::STANDARD.encode(self.key.public_key().as_ref())
    }

    /// The `~/.k2/edge-keys.json` document that trusts this signer.
    pub fn trust_file_json(&self) -> String {
        serde_json::json!({
            "keys": [ { "kid": self.kid, "pub": self.public_key_b64() } ]
        })
        .to_string()
    }

    /// Write [`Self::trust_file_json`] to [`override_path`] (0600).
    pub fn install_trust_file(&self) -> Result<(), String> {
        let path = override_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        }
        std::fs::write(&path, self.trust_file_json())
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("chmod {}: {e}", path.display()))?;
        }
        Ok(())
    }

    /// Sign the §3 message and render the full header VALUE.
    pub fn header(
        &self,
        method: &str,
        path: &str,
        sub: &str,
        ts: i64,
        nonce: &str,
        ip: &str,
        body: &[u8],
    ) -> String {
        let path = path.split_once('?').map(|(p, _)| p).unwrap_or(path);
        let msg = signed_message(method, path, &sub.to_ascii_lowercase(), ts, nonce, ip, body);
        let sig = self.key.sign(&msg);
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_ref());
        format!("v1;kid={};ts={ts};nonce={nonce};ip={ip};sig={sig_b64}", self.kid)
    }
}

/// A fresh random 32-hex nonce.
pub fn random_nonce() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUB: &str = "acme";

    fn now() -> i64 {
        now_unix()
    }

    /// Cross-check vector shared with the edge Worker implementer: the
    /// message + body hash are fixed regardless of key.
    #[test]
    fn cross_check_vector_message_and_body_hash() {
        let body = br#"{"username":"a","password":"b"}"#;
        assert_eq!(
            body_sha256_hex(body),
            "270bf84dcb14ea407cf5c7d0fc096be15a5ac43afff03775642c33f4ee944718"
        );
        assert_eq!(
            body_sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let msg = signed_message(
            "POST",
            "/cli/auth/login",
            "acme",
            1757700000,
            "00112233445566778899aabbccddeeff",
            "203.0.113.9",
            body,
        );
        let expected = "k2-edge-v1\nPOST\n/cli/auth/login\nacme\n1757700000\n00112233445566778899aabbccddeeff\n203.0.113.9\n270bf84dcb14ea407cf5c7d0fc096be15a5ac43afff03775642c33f4ee944718";
        assert_eq!(std::str::from_utf8(&msg).unwrap(), expected);
        assert!(!msg.ends_with(b"\n"), "no trailing newline");
        // Header shape.
        let s = EdgeSigner::generate("k2-edge-test").unwrap();
        let h = s.header(
            "POST",
            "/cli/auth/login?x=1",
            "acme",
            1757700000,
            "00112233445566778899aabbccddeeff",
            "203.0.113.9",
            body,
        );
        assert!(
            h.starts_with("v1;kid=k2-edge-test;ts=1757700000;nonce=00112233445566778899aabbccddeeff;ip=203.0.113.9;sig="),
            "{h}"
        );
        let parsed = parse_header(&h).unwrap();
        assert_eq!(parsed.sig.len(), 64);
        // The header signed the path WITHOUT the query string: verify
        // against the bare path with the signer's key.
        use aws_lc_rs::signature::KeyPair;
        UnparsedPublicKey::new(&ED25519, s.key.public_key().as_ref())
            .verify(&msg, &parsed.sig)
            .expect("signature over query-stripped path");
    }

    #[test]
    fn baked_keys_decode_to_32_bytes() {
        for (kid, b64) in BAKED_KEYS {
            assert!(decode_pub(b64).is_some(), "baked key {kid} must be 32 raw bytes");
        }
        crate::tunnel::test_support::with_temp_home(|| {
            let keys = trusted_keys();
            // This brand's baked set: the dashboard's keys and its own edge
            // keys (brand k2: BAKED_KEYS exactly).
            assert_eq!(keys.len(), brand_baked_keys().len());
            for (kid, _) in brand_baked_keys() {
                assert!(keys.contains_key(kid), "{kid}");
            }
            assert!(keys.contains_key("k2-edge-dash-2026-09"));
            if crate::brand::BRAND_ID == "k2" {
                assert_eq!(keys.len(), BAKED_KEYS.len());
            }
            // Our brands (k2, k5) take the k2.dev sign-in edge; a partner's never.
            assert_eq!(keys.contains_key(K2_DEV_APP_EDGE_KID), crate::brand::IS_OURS);
        });
    }

    /// brand/k5's two relays' edge keys (public halves, K2 Web's custody
    /// records), spelled out: the brand file test holds brand/k5 to them.
    const K5_RELAY_KEYS: &[crate::hosts::EdgeKey] = &[
        crate::hosts::EdgeKey { kid: "k5-edge-app-k2e-02-2026-11", pubkey: "5OfiZMoYdtI54M38byvkGMc6wvdHsSWZNpe2bVmjwBo=" },
        crate::hosts::EdgeKey { kid: "k5-edge-app-k2e-03-2026-11", pubkey: "cbRYcMPK+FcSgk5gD7IDRe1SxCKcMPSWyyEBd/VFfzg=" },
    ];

    /// A k5 box takes an edge signature from each relay's kid and refuses
    /// an unknown kid. The relays' private halves are never here, so each
    /// kid is signed with a key made for this test and put in the trust set
    /// the same way the brand's keys are (`brand_baked_keys_with`); against
    /// the real set, the same signature is refused (BadSignature): the
    /// real public key is the one checked. The k2.dev edge's kid is known
    /// there too (a Mac switched from K2 keeps its k2.dev name), checked
    /// against its baked key.
    #[test]
    fn brand_rule_a_k5_box_takes_each_relay_kid_and_refuses_an_unknown_one() {
        let now = now_unix();
        let set_of = |keys: &[crate::hosts::EdgeKey]| -> HashMap<String, [u8; 32]> {
            brand_baked_keys_with(keys, true)
                .iter()
                .filter_map(|(k, b)| decode_pub(b).map(|p| ((*k).to_string(), p)))
                .collect()
        };
        let real = set_of(K5_RELAY_KEYS);
        for k in K5_RELAY_KEYS {
            assert!(real.contains_key(k.kid), "{}", k.kid);
            let signer = EdgeSigner::generate(k.kid).unwrap();
            let pubkey: &'static str = Box::leak(signer.public_key_b64().into_boxed_str());
            let test_set = set_of(&[crate::hosts::EdgeKey { kid: k.kid, pubkey }]);
            let h = signer.header("POST", "/cli/auth/login", "zoe", now, &random_nonce(), "-", b"{}");
            let ok = verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"{}", "zoe", now, &test_set).expect("the kid's signature is taken");
            assert_eq!(ok.kid, k.kid);
            let h = signer.header("POST", "/cli/auth/login", "zoe", now, &random_nonce(), "-", b"{}");
            assert_eq!(
                verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"{}", "zoe", now, &real),
                Err(AttestError::BadSignature),
                "{}: only the relay's own key signs for its kid",
                k.kid
            );
        }
        for unknown in ["k5-edge-app-k2e-04-2026-11", "k5-edge-app-placeholder", "k2-edge-app-2026-10", "k2-edge-app-placeholder"] {
            let signer = EdgeSigner::generate(unknown).unwrap();
            let h = signer.header("POST", "/cli/auth/login", "zoe", now, &random_nonce(), "-", b"{}");
            assert_eq!(verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"{}", "zoe", now, &real), Err(AttestError::UnknownKid), "{unknown}");
        }
        // The k2.dev edge's kid is known on a k5 box: a signature not made
        // with its real key is a bad signature, not an unknown kid.
        let k2_signer = EdgeSigner::generate(K2_DEV_APP_EDGE_KID).unwrap();
        let h = k2_signer.header("POST", "/cli/auth/login", "zoe", now, &random_nonce(), "-", b"{}");
        assert_eq!(verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"{}", "zoe", now, &real), Err(AttestError::BadSignature));
        if crate::brand::BRAND_ID == "k5" {
            let mut mine: Vec<(&str, &str)> = crate::hosts::EDGE_KEYS.iter().map(|k| (k.kid, k.pubkey)).collect();
            let mut want: Vec<(&str, &str)> = K5_RELAY_KEYS.iter().map(|k| (k.kid, k.pubkey)).collect();
            mine.sort();
            want.sort();
            assert_eq!(mine, want, "brand k5 compiles in exactly the two relays' keys");
        }
    }

    /// The baked trust set per brand: the dashboard's keys, in ours the
    /// k2.dev sign-in edge's key, and the brand's own sign-in edge keys.
    /// Brand k2's is BAKED_KEYS exactly; brand k5's is the dashboard's, the
    /// k2.dev edge's (a Mac switched from K2 keeps its `<label>.k2.dev`
    /// name and signs in through app.k2.dev) and its own two relays'. A
    /// brand that isn't ours holds no `k2-edge-app-*` key, so a signature
    /// made with K2's app kid is UnknownKid on a partner box.
    #[test]
    fn brand_rule_the_edge_trust_set_is_the_brand_s_own_edge() {
        let k2_pub = BAKED_KEYS.iter().find(|(k, _)| *k == K2_DEV_APP_EDGE_KID).expect("the k2.dev edge key is baked").1;
        let k2_app = crate::hosts::EdgeKey { kid: "k2-edge-app-2026-09", pubkey: "fVxnKKXUpYB+h+9WIjLGPZ2yXngDYs04rUak/wQIQxk=" };
        assert_eq!((k2_app.kid, k2_app.pubkey), (K2_DEV_APP_EDGE_KID, k2_pub), "the kid and key brand/k2 names");
        let mut k2_set = brand_baked_keys_with(&[k2_app], true);
        let mut baked = BAKED_KEYS.to_vec();
        k2_set.sort();
        baked.sort();
        assert_eq!(k2_set, baked, "brand k2 trusts exactly what it always did");

        // Brand k5 (ours): the dashboard's, the k2.dev edge's and its own two
        // relays', nothing else.
        let mut k5_set = brand_baked_keys_with(K5_RELAY_KEYS, true);
        k5_set.sort();
        let mut want: Vec<(&str, &str)> = BAKED_KEYS.to_vec();
        want.extend(K5_RELAY_KEYS.iter().map(|k| (k.kid, k.pubkey)));
        want.sort();
        assert_eq!(k5_set, want, "brand k5: the dashboard, the k2.dev edge and its own relays");
        let set_of = |l: &[(&str, &str)]| -> HashMap<String, [u8; 32]> {
            l.iter().filter_map(|(k, b)| decode_pub(b).map(|p| ((*k).to_string(), p))).collect()
        };
        let k5_keys = set_of(&k5_set);
        assert_eq!(k5_keys.get(K2_DEV_APP_EDGE_KID), decode_pub(k2_pub).as_ref(), "checked against the baked k2.dev edge key");
        let now = now_unix();
        let k2_signer = EdgeSigner::generate(K2_DEV_APP_EDGE_KID).unwrap();
        let h = k2_signer.header("POST", "/cli/auth/login", "acme", now, &random_nonce(), "-", b"{}");
        assert_eq!(
            verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"{}", "acme", now, &k5_keys),
            Err(AttestError::BadSignature),
            "a k5 box knows the k2.dev edge's kid; only its real key signs for it"
        );

        // A brand that isn't ours: the dashboard's and its own, never the
        // k2.dev edge's.
        let partner = EdgeSigner::generate("xy-edge-app-2026-11").unwrap();
        let partner_pub: &'static str = Box::leak(partner.public_key_b64().into_boxed_str());
        let partner_edge = [crate::hosts::EdgeKey { kid: "xy-edge-app-2026-11", pubkey: partner_pub }];
        let xy_set = brand_baked_keys_with(&partner_edge, false);
        assert!(!xy_set.iter().any(|(k, _)| k.starts_with("k2-edge-app-")), "{xy_set:?}");
        assert!(xy_set.iter().all(|(k, _)| k.starts_with(DASH_KID_PREFIX) || *k == "xy-edge-app-2026-11"), "{xy_set:?}");
        let xy_keys = set_of(&xy_set);
        let h = k2_signer.header("POST", "/cli/auth/login", "acme", now, &random_nonce(), "-", b"{}");
        assert_eq!(verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"{}", "acme", now, &xy_keys), Err(AttestError::UnknownKid));
        let h = partner.header("POST", "/cli/auth/login", "acme", now, &random_nonce(), "-", b"{}");
        assert_eq!(
            verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"{}", "acme", now, &xy_keys).map(|a| a.kid),
            Ok("xy-edge-app-2026-11".to_string())
        );

        // This build's own set: the k2.dev edge's key in ours only, never
        // from the brand file in k5, never in the dashboard's set.
        let mine = brand_baked_keys();
        assert_eq!(mine.contains(&(K2_DEV_APP_EDGE_KID, k2_pub)), crate::brand::IS_OURS, "{mine:?}");
        if !crate::brand::IS_OURS {
            assert!(!mine.iter().any(|(k, _)| k.starts_with("k2-edge-app-")), "{mine:?}");
        }
        if crate::brand::BRAND_ID == "k5" {
            assert_eq!(crate::hosts::APP_ZONE, "app.k5.dev");
            assert!(!crate::hosts::EDGE_KEYS.iter().any(|k| k.kid == K2_DEV_APP_EDGE_KID), "not in brand/k5's file");
        }
        assert!(!dashboard_key_set(false).contains_key(K2_DEV_APP_EDGE_KID));
    }

    #[test]
    fn parse_header_rejects_bad_shapes() {
        let good = EdgeSigner::generate("k").unwrap().header(
            "POST",
            "/cli/auth/login",
            SUB,
            1,
            "00112233445566778899aabbccddeeff",
            "-",
            b"",
        );
        assert!(parse_header(&good).is_ok());
        let cases = [
            "",
            "v2;kid=k;ts=1;nonce=00112233445566778899aabbccddeeff;ip=-;sig=AAAA",
            "v1;ts=1;nonce=00112233445566778899aabbccddeeff;ip=-;sig=AAAA",
            "v1;kid=k;ts=abc;nonce=00112233445566778899aabbccddeeff;ip=-;sig=AAAA",
            "v1;kid=k;ts=1;nonce=zz;ip=-;sig=AAAA",
            "v1;kid=k;ts=1;nonce=00112233445566778899aabbccddeeff;ip=-;sig=AAAA",
            "v1;kid=k;ts=1;nonce=00112233445566778899aabbccddeeff;ip=-;sig=AAAA;extra=1",
            "v1;kid=k;kid=k;ts=1;nonce=00112233445566778899aabbccddeeff;ip=-;sig=AAAA",
        ];
        for c in cases {
            assert!(
                matches!(parse_header(c), Err(AttestError::Malformed(_))),
                "must reject {c:?}"
            );
        }
    }

    #[test]
    fn a_relay_signed_login_verifies_through_the_override_and_a_wrong_sub_does_not() {
        // PB-A11: a relay's login signer (a new kid beside the Worker's).
        crate::tunnel::test_support::with_temp_home(|| {
            let signer = EdgeSigner::generate("k2-edge-relay-test").unwrap();
            let body = br#"{"username":"a","password":"b"}"#;
            let t = now();
            let h = signer.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "203.0.113.9", body);
            assert_eq!(
                verify(Some(&h), "POST", "/cli/auth/login", body, SUB, t),
                Err(AttestError::UnknownKid),
                "an unknown signer is refused until it is trusted"
            );
            signer.install_trust_file().unwrap();
            let att = verify(Some(&h), "POST", "/cli/auth/login", body, SUB, t).expect("trusted");
            assert_eq!(att.kid, "k2-edge-relay-test");
            // Minted for another box: never verifies here.
            let other = signer.header("POST", "/cli/auth/login", "someone-else", t, &random_nonce(), "-", body);
            assert!(verify(Some(&other), "POST", "/cli/auth/login", body, SUB, t).is_err());
        });
    }

    #[test]
    fn dashboard_steps_trust_only_the_baked_dashboard_keys_in_a_release_build() {
        const BOX: &str = "box-a";
        crate::tunnel::test_support::with_temp_home(|| {
            // No file: the baked dashboard key alone, never the app Worker's.
            let keys = dashboard_key_set(false);
            assert_eq!(keys.keys().cloned().collect::<Vec<_>>(), vec!["k2-edge-dash-2026-09".to_string()]);
            // A file on this box naming a dashboard kid, a new one and a
            // replacement for the baked one: a release build ignores both.
            let mine = EdgeSigner::generate("k2-edge-dash-2026-09").unwrap();
            let extra = EdgeSigner::generate("k2-edge-dash-mine").unwrap();
            let file = serde_json::json!({"keys": [
                {"kid": mine.kid(), "pub": mine.public_key_b64()},
                {"kid": extra.kid(), "pub": extra.public_key_b64()},
            ]});
            std::fs::write(override_path(), file.to_string()).unwrap();
            let release = dashboard_key_set(false);
            assert_eq!(release.len(), 1, "{:?}", release.keys());
            assert_eq!(
                release["k2-edge-dash-2026-09"],
                decode_pub(BAKED_KEYS.iter().find(|(k, _)| *k == "k2-edge-dash-2026-09").unwrap().1).unwrap(),
                "the file never replaces the baked dashboard key"
            );
            let body = b"{}";
            let t = now();
            let h = mine.header("POST", "/cli/users/claim-first-owner", BOX, t, &random_nonce(), "-", body);
            assert_eq!(
                verify_with_keys(Some(&h), "POST", "/cli/users/claim-first-owner", body, BOX, t, &release),
                Err(AttestError::BadSignature),
                "a key planted under the dashboard's kid doesn't verify"
            );
            let h = extra.header("POST", "/cli/users/claim-first-owner", BOX, t, &random_nonce(), "-", body);
            assert_eq!(
                verify_with_keys(Some(&h), "POST", "/cli/users/claim-first-owner", body, BOX, t, &release),
                Err(AttestError::UnknownKid)
            );
            // The ordinary trusted set takes the file (login keeps working).
            assert!(trusted_keys().contains_key("k2-edge-dash-mine"));
            // An app Worker kid is never a dashboard key, even in a test build.
            let app = EdgeSigner::generate("k2-edge-app-test").unwrap();
            app.install_trust_file().unwrap();
            assert!(!dashboard_keys().contains_key("k2-edge-app-test"));
            let h = app.header("POST", "/cli/users/claim-first-owner", BOX, t, &random_nonce(), "-", body);
            assert_eq!(verify_dashboard(Some(&h), "POST", "/cli/users/claim-first-owner", body, BOX, t), Err(AttestError::UnknownKid));
        });
    }

    #[test]
    fn verify_matrix_with_ephemeral_key() {
        crate::tunnel::test_support::with_temp_home(|| {
            let signer = EdgeSigner::generate("k2-edge-test").unwrap();
            signer.install_trust_file().unwrap();
            let body = br#"{"username":"a","password":"b"}"#;
            let t = now();

            // Good.
            let h = signer.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "203.0.113.9", body);
            let att = verify(Some(&h), "POST", "/cli/auth/login", body, "Acme", t).expect("good sig");
            assert_eq!(att.kid, "k2-edge-test");
            assert_eq!(att.ip, "203.0.113.9");

            // Replay of the same header → replay.
            assert_eq!(
                verify(Some(&h), "POST", "/cli/auth/login", body, SUB, t),
                Err(AttestError::ReplayedNonce)
            );

            // Missing header.
            assert_eq!(
                verify(None, "POST", "/cli/auth/login", body, SUB, t),
                Err(AttestError::Missing)
            );

            // Stale (121 s old) and future (121 s ahead).
            let h = signer.header("POST", "/cli/auth/login", SUB, t - 121, &random_nonce(), "-", body);
            assert_eq!(verify(Some(&h), "POST", "/cli/auth/login", body, SUB, t), Err(AttestError::Stale));
            let h = signer.header("POST", "/cli/auth/login", SUB, t + 121, &random_nonce(), "-", body);
            assert_eq!(verify(Some(&h), "POST", "/cli/auth/login", body, SUB, t), Err(AttestError::Stale));
            // Exactly 120 s is still accepted.
            let h = signer.header("POST", "/cli/auth/login", SUB, t - 120, &random_nonce(), "-", body);
            assert!(verify(Some(&h), "POST", "/cli/auth/login", body, SUB, t).is_ok());

            // Wrong sub: signed for another customer's host.
            let h = signer.header("POST", "/cli/auth/login", "julie", t, &random_nonce(), "-", body);
            assert_eq!(
                verify(Some(&h), "POST", "/cli/auth/login", body, SUB, t),
                Err(AttestError::BadSignature)
            );
            assert_eq!(
                verify_with_host_hint(Some(&h), "POST", "/cli/auth/login", body, SUB, Some("julie"), t),
                Err(AttestError::WrongSub)
            );

            // Unknown kid.
            let other = EdgeSigner::generate("k2-edge-unknown").unwrap();
            let h = other.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "-", body);
            assert_eq!(
                verify(Some(&h), "POST", "/cli/auth/login", body, SUB, t),
                Err(AttestError::UnknownKid)
            );

            // Tampered body.
            let h = signer.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "-", body);
            assert_eq!(
                verify(Some(&h), "POST", "/cli/auth/login", b"{}", SUB, t),
                Err(AttestError::BadSignature)
            );

            // Wrong path / method.
            let h = signer.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "-", body);
            assert_eq!(
                verify(Some(&h), "POST", "/cli/auth/logout", body, SUB, t),
                Err(AttestError::BadSignature)
            );
            assert_eq!(
                verify(Some(&h), "GET", "/cli/auth/login", body, SUB, t),
                Err(AttestError::BadSignature)
            );

            // Query string is ignored on the daemon side too.
            let h = signer.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "-", body);
            assert!(verify(Some(&h), "POST", "/cli/auth/login?token=x", body, SUB, t).is_ok());

            // No subdomain configured → nothing can be attested.
            let h = signer.header("POST", "/cli/auth/login", "", t, &random_nonce(), "-", body);
            assert_eq!(
                verify(Some(&h), "POST", "/cli/auth/login", body, "", t),
                Err(AttestError::NoSubdomain)
            );
        });
    }

    /// E6 (0.47.0): a release build trusts the brand's baked edge keys
    /// only. A key someone writes into `~/.k2/edge-keys.json` neither adds
    /// a kid nor replaces one, so it can't vouch for a sign-in or for the
    /// forwarded headers; the test build's reader still takes it.
    #[test]
    fn a_release_build_never_reads_the_override_file() {
        crate::tunnel::test_support::with_temp_home(|| {
            let baked = trusted_key_set(false);
            let n = EdgeSigner::generate("k2-edge-local").unwrap();
            let (first_kid, _) = brand_baked_keys().into_iter().next().expect("a baked key");
            let s = EdgeSigner::generate(first_kid).unwrap();
            let path = override_path();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let doc = serde_json::json!({"keys": [
                {"kid": "k2-edge-local", "pub": n.public_key_b64()},
                {"kid": first_kid, "pub": s.public_key_b64()},
            ]});
            std::fs::write(&path, doc.to_string()).unwrap();
            let release = trusted_key_set(false);
            assert_eq!(release, baked, "the file changes nothing in a release build");
            assert!(!release.contains_key("k2-edge-local"));
            let t = now();
            let h = n.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "-", b"");
            assert_eq!(
                verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"", SUB, t, &release),
                Err(AttestError::UnknownKid),
                "a local key's signature is unsigned"
            );
            let h = s.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "-", b"");
            assert_eq!(
                verify_with_keys(Some(&h), "POST", "/cli/auth/login", b"", SUB, t, &release),
                Err(AttestError::BadSignature),
                "a local key under a baked kid doesn't replace it"
            );
            // The test build's reader (what the integration tests sign with).
            assert!(trusted_key_set(true).contains_key("k2-edge-local"));
            assert_eq!(trusted_keys().contains_key("k2-edge-local"), crate::TEST_BUILD);
        });
    }

    #[test]
    fn override_file_extends_and_replaces_but_malformed_is_ignored() {
        // Pinned to brand k2's baked app kid (it replaces it); another
        // brand's trust set is brand_rule_the_edge_trust_set_is_the_brand_s_own_edge's.
        if crate::brand::BRAND_ID != "k2" {
            return;
        }
        crate::tunnel::test_support::with_temp_home(|| {
            // Malformed file → baked set intact.
            let path = override_path();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "{not json").unwrap();
            let keys = trusted_keys();
            assert_eq!(keys.len(), BAKED_KEYS.len(), "malformed override must be ignored");

            // Replace a baked kid + add a new one; a bad entry is skipped.
            let s = EdgeSigner::generate("k2-edge-app-2026-09").unwrap();
            let n = EdgeSigner::generate("k2-edge-new").unwrap();
            let doc = serde_json::json!({"keys": [
                {"kid": "k2-edge-app-2026-09", "pub": s.public_key_b64()},
                {"kid": "k2-edge-new", "pub": n.public_key_b64()},
                {"kid": "broken", "pub": "AAAA"},
                {"pub": n.public_key_b64()},
            ]});
            std::fs::write(&path, doc.to_string()).unwrap();
            let keys = trusted_keys();
            assert_eq!(keys.len(), BAKED_KEYS.len() + 1);
            assert!(!keys.contains_key("broken"));
            let replaced = keys.get("k2-edge-app-2026-09").unwrap();
            assert_eq!(
                base64::engine::general_purpose::STANDARD.encode(replaced),
                s.public_key_b64()
            );
            // The replaced kid now verifies with the override key, and the
            // baked key for that kid no longer does.
            let t = now();
            let h = s.header("POST", "/cli/auth/login", SUB, t, &random_nonce(), "-", b"");
            assert!(verify(Some(&h), "POST", "/cli/auth/login", b"", SUB, t).is_ok());
        });
    }

    #[test]
    fn nonce_memory_evicts_by_ts_and_caps() {
        // Distinct nonces in-window all record; an old-ts nonce is evicted
        // once a newer `now` moves the window past it.
        let base = 5_000_000_000i64;
        let n1 = format!("{:032x}", 0xabc_u128);
        assert!(record_nonce(&n1, base, base));
        assert!(!record_nonce(&n1, base, base), "second record is a replay");
        // Advance `now` past the window: n1 gets evicted, can record again.
        assert!(record_nonce(&n1, base + 400, base + 400));
        // Capacity cap: insert many and ensure the set never exceeds it.
        for i in 0..(NONCE_CAPACITY + 10) {
            let n = format!("{:032x}", 0x1000_0000_u128 + i as u128);
            assert!(record_nonce(&n, base + 400, base + 400));
        }
        let g = nonces().lock().unwrap();
        assert!(g.order.len() <= NONCE_CAPACITY);
        assert_eq!(g.order.len(), g.seen.len());
    }

    // ── Claim keys (a partner server's first-owner claim) ──

    /// The claim key set drops a key that shares its kid or its key with a
    /// sign-in edge key or one of our baked keys, and one that doesn't
    /// decode: the sign-in edge's key never signs a claim.
    #[test]
    fn brand_rule_claim_keys_never_hold_a_baked_or_sign_in_edge_key() {
        let claim = EdgeSigner::generate("xy-claim-a").unwrap();
        let edge = EdgeSigner::generate("xy-edge-app").unwrap();
        let (cp, ep) = (claim.public_key_b64(), edge.public_key_b64());
        let dash_pub = BAKED_KEYS.iter().find(|(k, _)| k.starts_with(DASH_KID_PREFIX)).expect("a baked dashboard key").1;
        let list = [
            ("xy-claim-a", cp.as_str()),
            ("xy-edge-app", cp.as_str()),
            ("xy-claim-b", ep.as_str()),
            ("xy-claim-c", dash_pub),
            ("k2-edge-dash-2026-09", cp.as_str()),
            ("xy-claim-d", "not base64"),
        ];
        let set = claim_key_set(&list, &[("xy-edge-app", ep.as_str())], BAKED_KEYS);
        let kids: Vec<&str> = set.keys().map(String::as_str).collect();
        assert_eq!(kids, vec!["xy-claim-a"], "{kids:?}");
        // The compiled set: none in ours; never a baked or sign-in edge key.
        let compiled = claim_keys();
        if crate::brand::IS_OURS {
            assert!(compiled.is_empty(), "ours hold no claim keys");
        }
        for kid in compiled.keys() {
            assert!(!BAKED_KEYS.iter().any(|(k, _)| *k == kid.as_str()), "{kid}");
            assert!(!crate::hosts::EDGE_KEYS.iter().any(|e| e.kid == kid.as_str()), "{kid}");
        }
        assert_eq!(compiled.len(), crate::hosts::CLAIM_KEYS.len(), "every claim key of the brand file is taken");
    }

    /// A claim signed with the brand's own sign-in edge key names a kid the
    /// claim set does not hold: `UnknownKid`, whatever else is right.
    #[test]
    fn brand_rule_a_claim_signed_with_the_sign_in_edge_key_is_unknown() {
        let claim = EdgeSigner::generate("xy-claim-a").unwrap();
        let edge = EdgeSigner::generate("xy-edge-app").unwrap();
        let (cp, ep) = (claim.public_key_b64(), edge.public_key_b64());
        let set = claim_key_set(&[("xy-claim-a", cp.as_str()), ("xy-edge-app", ep.as_str())], &[("xy-edge-app", ep.as_str())], BAKED_KEYS);
        let body = br#"{"box":"zoe.box.desk.example.invalid"}"#;
        let now = now_unix();
        let h = edge.header("POST", "/cli/users/claim-first-owner", "zoe", now, &random_nonce(), "-", body);
        assert_eq!(verify_with_keys(Some(&h), "POST", "/cli/users/claim-first-owner", body, "zoe", now, &set), Err(AttestError::UnknownKid));
        let h = claim.header("POST", "/cli/users/claim-first-owner", "zoe", now, &random_nonce(), "-", body);
        assert_eq!(verify_with_keys(Some(&h), "POST", "/cli/users/claim-first-owner", body, "zoe", now, &set).map(|a| a.kid), Ok("xy-claim-a".to_string()));
    }

    /// The brand file's reader refuses our dashboard's keys as claim keys
    /// from its own list (`OUR_DASHBOARD_PUBKEYS` in k2-brand): it holds
    /// every baked dashboard key.
    #[test]
    fn the_brand_readers_dashboard_keys_are_the_baked_ones() {
        let src = include_str!("../../k2-brand/src/brand_file_hosts.rs");
        let line = src.lines().find(|l| l.starts_with("pub const OUR_DASHBOARD_PUBKEYS")).expect("the list");
        for (kid, b64) in BAKED_KEYS.iter().filter(|(k, _)| k.starts_with(DASH_KID_PREFIX)) {
            assert!(line.contains(&format!("{b64:?}")), "{kid} is not in k2-brand's OUR_DASHBOARD_PUBKEYS");
        }
        assert!(BAKED_KEYS.iter().all(|(k, _)| k.starts_with("k2-edge-")), "every baked kid starts with a prefix k2-brand refuses for a claim key");
    }

    /// No kid is revoked until the revocation list lands; every set asks.
    #[test]
    fn no_kid_is_revoked_until_the_revocation_list_lands() {
        for (kid, _) in BAKED_KEYS {
            assert!(!kid_revoked(kid), "{kid}");
        }
        assert!(!kid_revoked("xy-claim-test"));
    }

    /// A timestamp at either end of i64 is stale, never an overflow: the
    /// window is compared as an unsigned distance.
    #[test]
    fn brand_rule_an_extreme_timestamp_is_stale_without_overflow() {
        let s = EdgeSigner::generate("xy-claim-a").unwrap();
        let keys: HashMap<String, [u8; 32]> =
            [(s.kid().to_string(), decode_pub(&s.public_key_b64()).expect("a key"))].into_iter().collect();
        let body = br#"{"box":"zoe.box.desk.example.invalid"}"#;
        let path = "/cli/users/claim-first-owner";
        for (now, ts) in [(now_unix(), i64::MIN), (now_unix(), i64::MAX), (i64::MAX, i64::MIN), (i64::MIN, i64::MAX)] {
            let h = s.header("POST", path, "zoe", ts, &random_nonce(), "-", body);
            assert_eq!(verify_with_keys(Some(&h), "POST", path, body, "zoe", now, &keys), Err(AttestError::Stale), "now {now}, ts {ts}");
        }
        let now = now_unix();
        let h = s.header("POST", path, "zoe", now - MAX_SKEW_SECS, &random_nonce(), "-", body);
        assert!(verify_with_keys(Some(&h), "POST", path, body, "zoe", now, &keys).is_ok(), "the window's edge is taken");
    }
}
