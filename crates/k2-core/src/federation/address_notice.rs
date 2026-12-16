//! Signed address notices: when this box's public address changes (a K2
//! Connect subdomain switch, or a new advertised LAN/Tailscale URL), every
//! paired peer learns the new address without a human.
//!
//! Peers pin our federation KEY ([`super::identity`]); the address is only a
//! routing hint (`FederationPeer::subdomain` / `base_url`). A notice is
//! signed with the identity key and verified by the receiver against the key
//! it ALREADY pinned for that fingerprint, so it can only ever move the
//! address of the peer whose key signed it. It never changes a key, a trust
//! state, a capability or another peer's row.
//!
//! ## Wire (`POST /cli/federation/address`, JSON)
//!
//! ```json
//! { "notice": { "v": 2, "fingerprint": "<sha256 spki hex>",
//!               "to_fingerprint": "<the receiving server's fingerprint>",
//!               "old_address": { "subdomain": "afs", "base_url": "" },
//!               "new_address": { "subdomain": "rig1-mac", "base_url": "" },
//!               "issued_at": "<RFC 3339>", "seq": 1760000000000 },
//!   "sig": "<base64 ASN.1 ECDSA P-256 over NOTICE_SIG_PREFIX + canonical JSON of notice>" }
//! ```
//!
//! ## Receiver rules ([`apply`])
//!
//! unknown fingerprint → 403 `unknown_peer` (nothing changes); not Trusted →
//! 403; bad signature → 403; a notice addressed to another server
//! (`to_fingerprint` is not this server's) → 403 `wrong_recipient`;
//! `issued_at` older than 7 days → 409
//! `stale_notice`, more than 5 min ahead → 400 `issued_in_future`; `seq` at or
//! below the last accepted seq from that peer → 409 `replay`. Then, per field
//! that changed (`old != new`, `new` non-empty) the new value is validated
//! first: a subdomain must be a Connect label (or `<label>.k2.dev`), never a
//! URL; a base URL must be `http(s)://host[:port]` and not loopback,
//! link-local, unspecified or multicast (400 `bad_address`); an address that
//! another pinned peer or this server itself uses is refused (409
//! `address_conflict`). Then the stored value is updated
//! when it equals `old`; left alone when empty (that peer does not route by
//! that field) or already `new`; a stored value that is neither is a
//! conflict. Only conflicts and no update → 409 `address_mismatch`.
//!
//! ## Sender ([`observe_and_issue`], [`due`], [`record_outcome`])
//!
//! A small persisted outbox, `~/.k2/federation/address-notices.json` (0600),
//! one row per peer: what the peer is believed to know (`peer_known`), the
//! address to tell it (`target`), the `seq`, status and retry schedule. A
//! notice is signed at send time from the row, so a delivery that lands
//! while a newer change is pending still leaves a consistent `old_address`
//! for the next one. Retry with backoff (30 s doubling, 2 h cap) until a 2xx,
//! up to 7 days, then `failed` (kept, visible in `k2 fed peers`). A 404 means
//! the peer has no such route (a peer older than 0.45.2, or its federation is
//! off): recorded as failed `peer_too_old`, never retried.
//!
//! `seq` is per box, persisted, and never below the current Unix time in
//! milliseconds, so a lost state file cannot make new notices look like
//! replays to peers.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
    EcdsaKeyPair, UnparsedPublicKey, ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_ASN1_SIGNING,
};
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use rcgen::KeyPair;
use serde::{Deserialize, Serialize};

use super::peers::{
    fingerprint_of_spki_der, fingerprint_of_spki_pem, raw_point_from_spki_der, spki_pem_to_der,
    PeerStore, PeerTrust,
};
use crate::cli_name;
use crate::brand::LOGIN_NAME;

/// Notice wire version. v2 binds the notice to its receiver
/// (`to_fingerprint`); the receiver accepts only v2.
pub const NOTICE_VERSION: u32 = 2;
/// Signature domain separation: these bytes precede the canonical JSON.
pub const NOTICE_SIG_PREFIX: &str = "k2-federation-address-notice-v1\n";
/// A notice older than this is refused by the receiver, and the sender
/// stops retrying a row after the same span.
pub const MAX_AGE_DAYS: i64 = 7;
/// How far in the future `issued_at` may be (clock skew).
pub const MAX_FUTURE_SECS: i64 = 300;
/// The receiver route.
pub const ROUTE: &str = "/cli/federation/address";

const BACKOFF_BASE_SECS: i64 = 30;
const BACKOFF_CAP_SECS: i64 = 2 * 60 * 60;
const STATE_VERSION: u32 = 1;

/// A routing address, the same two fields a pinned peer row stores.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerAddress {
    #[serde(default)]
    pub subdomain: String,
    #[serde(default)]
    pub base_url: String,
}

impl PeerAddress {
    pub fn new(subdomain: impl Into<String>, base_url: impl Into<String>) -> Self {
        Self {
            subdomain: subdomain.into().trim().to_string(),
            base_url: super::dial::trim_base(&base_url.into()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.subdomain.is_empty() && self.base_url.is_empty()
    }

    /// Same address after normalizing spelling (case, `.k2.dev`, scheme,
    /// trailing slash).
    pub fn same_as(&self, other: &PeerAddress) -> bool {
        same_subdomain(&self.subdomain, &other.subdomain) && same_base(&self.base_url, &other.base_url)
    }
}

/// The signed body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressNotice {
    pub v: u32,
    pub fingerprint: String,
    /// The server this notice is for. A notice captured from one peer is
    /// refused by any other.
    pub to_fingerprint: String,
    pub old_address: PeerAddress,
    pub new_address: PeerAddress,
    /// RFC 3339.
    pub issued_at: String,
    pub seq: u64,
}

/// The wire envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedAddressNotice {
    pub notice: AddressNotice,
    pub sig: String,
}

fn signed_bytes(notice: &AddressNotice) -> Result<Vec<u8>, String> {
    let json = serde_json::to_vec(notice).map_err(|e| format!("encode notice: {e}"))?;
    let mut out = NOTICE_SIG_PREFIX.as_bytes().to_vec();
    out.extend_from_slice(&json);
    Ok(out)
}

/// Sign `notice` with `key`. The notice's `fingerprint` must be `key`'s.
pub fn sign(notice: &AddressNotice, key: &KeyPair) -> Result<SignedAddressNotice, String> {
    let fp = fingerprint_of_spki_der(&key.public_key_der());
    if notice.fingerprint != fp {
        return Err(format!(
            "notice names fingerprint {} but the signing key is {fp}",
            notice.fingerprint
        ));
    }
    let bytes = signed_bytes(notice)?;
    let signing = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &key.serialize_der())
        .map_err(|e| format!("load signing key: {e}"))?;
    let sig = signing
        .sign(&SystemRandom::new(), &bytes)
        .map_err(|e| format!("sign notice: {e}"))?;
    Ok(SignedAddressNotice {
        notice: notice.clone(),
        sig: base64::engine::general_purpose::STANDARD.encode(sig.as_ref()),
    })
}

/// Verify `signed` against a pinned SPKI PEM. Checks that the claimed
/// fingerprint is the pinned key's, then the signature.
pub fn verify(signed: &SignedAddressNotice, pinned_pem: &str) -> Result<(), NoticeError> {
    let pinned_fp = fingerprint_of_spki_pem(pinned_pem).map_err(NoticeError::Key)?;
    if signed.notice.fingerprint != pinned_fp {
        return Err(NoticeError::BadSignature);
    }
    let der = spki_pem_to_der(pinned_pem).map_err(NoticeError::Key)?;
    let point = raw_point_from_spki_der(&der).map_err(NoticeError::Key)?;
    let sig = base64::engine::general_purpose::STANDARD
        .decode(signed.sig.as_bytes())
        .map_err(|_| NoticeError::BadSignature)?;
    let bytes = signed_bytes(&signed.notice).map_err(NoticeError::Decode)?;
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point)
        .verify(&bytes, &sig)
        .map_err(|_| NoticeError::BadSignature)
}

/// Why a notice was refused. Every variant changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeError {
    Decode(String),
    UnsupportedVersion(u32),
    UnknownPeer,
    NotTrusted,
    Key(String),
    BadSignature,
    BadTime(String),
    BadAddress(String),
    AddressConflict(String),
    Stale,
    InFuture,
    Replay { seq: u64, last: u64 },
    WrongRecipient,
    AddressMismatch,
    Store(String),
}

impl NoticeError {
    /// HTTP status line for the receiver route.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Decode(_)
            | Self::UnsupportedVersion(_)
            | Self::BadTime(_)
            | Self::InFuture
            | Self::BadAddress(_) => "400 Bad Request",
            Self::UnknownPeer | Self::NotTrusted | Self::Key(_) | Self::BadSignature | Self::WrongRecipient => {
                "403 Forbidden"
            }
            Self::Stale | Self::Replay { .. } | Self::AddressMismatch | Self::AddressConflict(_) => {
                "409 Conflict"
            }
            Self::Store(_) => "500 Internal Server Error",
        }
    }

    /// What the public route says: unknown sender, untrusted sender and a
    /// bad signature are one `rejected`, so the route never reveals which
    /// fingerprints this server has pinned. The detail is for the debug log.
    pub fn public_code(&self) -> &'static str {
        match self {
            Self::UnknownPeer | Self::NotTrusted | Self::Key(_) | Self::BadSignature => "rejected",
            other => other.code(),
        }
    }

    /// Stable machine code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Decode(_) => "bad_notice",
            Self::UnsupportedVersion(_) => "unsupported_version",
            Self::UnknownPeer => "unknown_peer",
            Self::NotTrusted => "not_trusted",
            Self::Key(_) | Self::BadSignature => "bad_signature",
            Self::BadTime(_) => "bad_issued_at",
            Self::BadAddress(_) => "bad_address",
            Self::AddressConflict(_) => "address_conflict",
            Self::Stale => "stale_notice",
            Self::InFuture => "issued_in_future",
            Self::Replay { .. } => "replay",
            Self::WrongRecipient => "wrong_recipient",
            Self::AddressMismatch => "address_mismatch",
            Self::Store(_) => "store_error",
        }
    }
}

impl std::fmt::Display for NoticeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decode(e) => write!(f, "malformed address notice: {e}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported address notice version {v}"),
            Self::UnknownPeer => write!(f, "no peer is pinned with that fingerprint"),
            Self::NotTrusted => write!(f, "that peer is not trusted"),
            Self::Key(e) => write!(f, "pinned key: {e}"),
            Self::BadSignature => write!(f, "signature does not verify against the pinned key"),
            Self::BadTime(e) => write!(f, "issued_at is not RFC 3339: {e}"),
            Self::BadAddress(e) => write!(f, "the new address is not acceptable: {e}"),
            Self::AddressConflict(e) => write!(f, "the new address is already in use here: {e}"),
            Self::Stale => write!(f, "notice is older than {MAX_AGE_DAYS} days"),
            Self::InFuture => write!(f, "notice is issued more than {MAX_FUTURE_SECS}s in the future"),
            Self::Replay { seq, last } => {
                write!(f, "seq {seq} is not newer than the last accepted seq {last}")
            }
            Self::WrongRecipient => write!(f, "this notice is addressed to another server"),
            Self::AddressMismatch => write!(
                f,
                "this server stores a different address for that peer than the notice's old address"
            ),
            Self::Store(e) => write!(f, "peer store: {e}"),
        }
    }
}

impl std::error::Error for NoticeError {}

/// What an accepted notice did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub fingerprint: String,
    pub seq: u64,
    /// Fields that were rewritten (`"subdomain"`, `"base_url"`).
    pub changed: Vec<&'static str>,
    /// Fields that were left alone because the stored value differs from
    /// both the old and the new address.
    pub conflicts: Vec<&'static str>,
    pub previous: PeerAddress,
    pub current: PeerAddress,
    /// The row changed (address and/or accepted seq) and must be saved.
    pub wrote: bool,
}

/// The host a subdomain value dials, lowercased: a bare label under the
/// zone bare peer labels are under on this box (`dial::peer_label_zone`),
/// a full name as it is (a doubled zone collapsed). So `rosita` and
/// `rosita.k2.dev` are one address on a box whose labels are k2.dev's, and
/// `rosita.k2.dev` and `rosita.k5.dev` are two (a move between them is a
/// change of address).
fn route_of(s: &str) -> String {
    let h = crate::connections::normalize_remote_host(&super::dial::host_port(s));
    if super::dial::is_connect_subdomain_label(&h) {
        format!("{h}{}", super::dial::peer_label_suffix())
    } else {
        h
    }
}

/// The server a subdomain value names: its label when it is under one of
/// the zones a box may be named under (`hosts::BOX_NAME_ZONES`: k2.dev and
/// k5.dev in ours, where a label is one server in both), else its host.
fn server_of(s: &str) -> String {
    let r = route_of(s);
    if crate::hosts::box_zone_suffix_of(&r).is_some() {
        crate::hosts::split_box_label(&r).0.to_string()
    } else {
        r
    }
}

/// [`route_of`] for this crate: the host a peer's subdomain value dials.
pub(crate) fn dial_host_of(subdomain: &str) -> String {
    route_of(subdomain)
}

/// [`same_server`] for this crate.
pub(crate) fn same_server_name(a: &str, b: &str) -> bool {
    same_server(a, b)
}

/// The same address: the same host dialed.
fn same_subdomain(a: &str, b: &str) -> bool {
    route_of(a) == route_of(b)
}

/// The same server: the same label in any of the box zones.
fn same_server(a: &str, b: &str) -> bool {
    server_of(a) == server_of(b)
}

fn same_base(a: &str, b: &str) -> bool {
    canonical_base(a) == canonical_base(b)
}

/// A base URL as one spelling: lowercased, no trailing `/`, and the
/// scheme's default port dropped (`https://h:443` is `https://h`,
/// `http://h:80` is `http://h`).
fn canonical_base(s: &str) -> String {
    let t = super::dial::trim_base(s).to_ascii_lowercase();
    for (scheme, port) in [("https://", ":443"), ("http://", ":80")] {
        if t.starts_with(scheme) {
            if let Some(stripped) = t.strip_suffix(port) {
                // Only the port itself (not `:8443` ending in `443`).
                if !stripped.ends_with(':') && stripped.len() > scheme.len() {
                    return stripped.to_string();
                }
            }
        }
    }
    t
}

enum FieldStep {
    Update,
    Keep,
    Conflict,
}

/// The subdomain's step: kept when the notice changes nothing here (no new
/// name, the peer not routed by name, or already dialed at the new name);
/// updated when the stored name is the same server as the notice's old
/// one, whatever zone either spells (a bare label saved before this box
/// moved, `rosita.k2.dev` when the old says `rosita`); else a conflict.
fn subdomain_step(stored: &str, old: &str, new: &str) -> FieldStep {
    if new.trim().is_empty() || same_subdomain(old, new) || stored.trim().is_empty() || same_subdomain(stored, new) {
        return FieldStep::Keep;
    }
    if same_subdomain(stored, old) || (!old.trim().is_empty() && same_server(stored, old)) {
        FieldStep::Update
    } else {
        FieldStep::Conflict
    }
}

/// A stored base URL that is only the sender's public name
/// (`https://rosita.k2.dev`, as a pair by URL saves it) follows a move of
/// that name: `https://<new name>` (its port kept). None when the base URL
/// is anything else (a LAN or tailnet door, another host), or the notice
/// moves no name.
fn base_following_name(stored_base: &str, old_sub: &str, new_sub: &str) -> Option<String> {
    let base = super::dial::trim_base(stored_base);
    if base.is_empty() || old_sub.trim().is_empty() || new_sub.trim().is_empty() || same_subdomain(old_sub, new_sub) {
        return None;
    }
    let rest = base.strip_prefix("https://")?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
        _ => (rest, None),
    };
    if host.to_ascii_lowercase() != route_of(old_sub) {
        return None;
    }
    let new_host = route_of(new_sub);
    Some(match port {
        Some(p) => format!("https://{new_host}:{p}"),
        None => format!("https://{new_host}"),
    })
}

fn field_step(stored: &str, old: &str, new: &str, same: fn(&str, &str) -> bool) -> FieldStep {
    if new.trim().is_empty() || same(old, new) || stored.trim().is_empty() || same(stored, new) {
        return FieldStep::Keep;
    }
    if same(stored, old) {
        FieldStep::Update
    } else {
        FieldStep::Conflict
    }
}

/// The receiving server, as [`apply`] needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalIdentity {
    /// This server's federation fingerprint.
    pub fingerprint: String,
    /// This server's own address: a peer may not move onto it.
    pub address: PeerAddress,
}

impl LocalIdentity {
    /// This server: its identity-key fingerprint and current address.
    pub fn current() -> Result<Self, String> {
        Ok(Self { fingerprint: super::identity::fingerprint()?, address: local_address() })
    }
}

/// A Connect label (`[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?`), optionally
/// followed by one of the zones a box may be named under
/// (`hosts::BOX_NAME_ZONES`: k2.dev and k5.dev in our brands, so a peer
/// that moved to our other zone can say so; a partner's own zone in
/// theirs). Never a URL, a host:port or any other zone.
fn valid_connect_subdomain(s: &str) -> bool {
    let s = s.trim().to_ascii_lowercase();
    // No move onto a k2.dev name once k2.dev's trust has ended.
    if crate::hosts::names_k2_dev(&s) && !crate::hosts::k2_dev_trusted_now() {
        return false;
    }
    let label = match crate::hosts::box_zone_suffix_of(&s) {
        Some(suffix) => &s[..s.len() - suffix.len()],
        None => s.as_str(),
    };
    let b = label.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[0] != b'-'
        && b[b.len() - 1] != b'-'
}

/// The host part of a base URL (`[v6]` brackets and `:port` removed).
fn url_host(url: &str) -> String {
    let hp = super::dial::host_port(url);
    if let Some(rest) = hp.strip_prefix('[') {
        return rest.split(']').next().unwrap_or_default().to_string();
    }
    match hp.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => h.to_string(),
        _ => hp,
    }
}

fn forbidden_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_unspecified() || v4.is_multicast() || v4.is_link_local() || v4.is_broadcast()
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return forbidden_ip(IpAddr::V4(v4));
            }
            v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Validate a base URL a notice asks us to dial. Returns it normalized.
fn checked_base_url(raw: &str) -> Result<String, NoticeError> {
    let url = super::dial::normalize_base_url(raw).map_err(NoticeError::BadAddress)?;
    super::dial::assert_lan_http(&url).map_err(NoticeError::BadAddress)?;
    if url.contains('@') || url.trim_start_matches("http://").trim_start_matches("https://").contains('/') {
        return Err(NoticeError::BadAddress("a base URL is scheme://host[:port] only".to_string()));
    }
    let host = url_host(&url).to_ascii_lowercase();
    if host.is_empty() || host == "localhost" || host.ends_with(".localhost") {
        return Err(NoticeError::BadAddress(format!("{host:?} is not a routable host")));
    }
    // No address under k2.dev once its trust has ended (a sent base URL or
    // one that follows a name move alike).
    if crate::hosts::names_k2_dev(&host) && !crate::hosts::k2_dev_trusted_now() {
        return Err(NoticeError::BadAddress(format!("{host} is under {}, which is no longer trusted", crate::hosts::FIRST_ZONE)));
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if forbidden_ip(ip) {
            return Err(NoticeError::BadAddress(format!(
                "{ip} is a loopback, link-local, unspecified or multicast address"
            )));
        }
    }
    Ok(url)
}

/// Validate the fields a notice changes and refuse an address another
/// pinned peer or this server uses.
fn check_new_address(
    store: &PeerStore,
    sender: &str,
    n: &AddressNotice,
    local: &LocalIdentity,
) -> Result<(), NoticeError> {
    let new = &n.new_address;
    if !new.subdomain.trim().is_empty() && !valid_connect_subdomain(&new.subdomain) {
        return Err(NoticeError::BadAddress(format!(
            "subdomain {:?} is not a {LOGIN_NAME} name",
            new.subdomain
        )));
    }
    // The host it would be dialed at here (a bare label under this box's
    // bare-label zone): never one under k2.dev once its trust has ended.
    if !new.subdomain.trim().is_empty() {
        let dest = route_of(&new.subdomain);
        if crate::hosts::names_k2_dev(&dest) && !crate::hosts::k2_dev_trusted_now() {
            return Err(NoticeError::BadAddress(format!(
                "subdomain {:?} would be dialed at {dest}, under {}, which is no longer trusted",
                new.subdomain,
                crate::hosts::FIRST_ZONE
            )));
        }
    }
    let base = if new.base_url.trim().is_empty() { None } else { Some(checked_base_url(&new.base_url)?) };
    let sub_taken = |s: &str| !new.subdomain.trim().is_empty() && !s.trim().is_empty() && same_server(s, &new.subdomain);
    let base_taken = |b: &str| base.as_deref().is_some_and(|nb| !b.trim().is_empty() && same_base(b, nb));
    if sub_taken(&local.address.subdomain) || base_taken(&local.address.base_url) {
        return Err(NoticeError::AddressConflict("it is this server's own address".to_string()));
    }
    for p in store.list().iter().filter(|p| p.fingerprint != sender) {
        if sub_taken(&p.subdomain) || base_taken(&p.base_url) {
            return Err(NoticeError::AddressConflict(format!(
                "another pinned peer ({}) uses it",
                p.fingerprint.chars().take(16).collect::<String>()
            )));
        }
    }
    Ok(())
}

/// Receiver: verify `body` and apply it to `store` (the caller saves the
/// store when [`Applied::wrote`]). Pure apart from the store mutation.
pub fn apply(
    store: &mut PeerStore,
    body: &[u8],
    local: &LocalIdentity,
    now: DateTime<Utc>,
) -> Result<Applied, NoticeError> {
    let verified = verify_notice(store, body, local, now)?;
    apply_verified(store, &verified, local, now)
}

/// Largest notice body the receiver reads.
pub const MAX_NOTICE_BYTES: usize = 8 * 1024;

/// A notice whose signature verified against the key pinned for its sender.
#[derive(Debug, Clone)]
pub struct VerifiedNotice {
    signed: SignedAddressNotice,
    pinned_pem: String,
}

/// Step 1 of [`apply`], done on a snapshot of the store and outside any
/// lock: decode, version, the sender's pinned key, signature, trust,
/// recipient and time window. Changes nothing.
pub fn verify_notice(
    store: &PeerStore,
    body: &[u8],
    local: &LocalIdentity,
    now: DateTime<Utc>,
) -> Result<VerifiedNotice, NoticeError> {
    if body.len() > MAX_NOTICE_BYTES {
        return Err(NoticeError::Decode(format!("body over {MAX_NOTICE_BYTES} bytes")));
    }
    let signed: SignedAddressNotice =
        serde_json::from_slice(body).map_err(|e| NoticeError::Decode(e.to_string()))?;
    let n = &signed.notice;
    if n.v != NOTICE_VERSION {
        return Err(NoticeError::UnsupportedVersion(n.v));
    }
    // The key comes ONLY from the row already pinned for this fingerprint.
    let peer = store.get(&n.fingerprint).ok_or(NoticeError::UnknownPeer)?;
    verify(&signed, &peer.public_key_pem)?;
    if peer.trust != PeerTrust::Trusted {
        return Err(NoticeError::NotTrusted);
    }
    if n.to_fingerprint.trim() != local.fingerprint {
        return Err(NoticeError::WrongRecipient);
    }
    let issued = DateTime::parse_from_rfc3339(n.issued_at.trim())
        .map_err(|e| NoticeError::BadTime(e.to_string()))?
        .with_timezone(&Utc);
    if issued > now + Duration::seconds(MAX_FUTURE_SECS) {
        return Err(NoticeError::InFuture);
    }
    if issued < now - Duration::days(MAX_AGE_DAYS) {
        return Err(NoticeError::Stale);
    }
    let pinned_pem = peer.public_key_pem.clone();
    Ok(VerifiedNotice { signed, pinned_pem })
}

/// Step 2 of [`apply`], under the store's transaction lock: the sender must
/// still be pinned Trusted with the same key it was verified against; then
/// replay, address validation, conflicts and the change itself.
pub fn apply_verified(
    store: &mut PeerStore,
    verified: &VerifiedNotice,
    local: &LocalIdentity,
    now: DateTime<Utc>,
) -> Result<Applied, NoticeError> {
    let n = &verified.signed.notice;
    let peer = store.get(&n.fingerprint).ok_or(NoticeError::UnknownPeer)?.clone();
    if peer.public_key_pem != verified.pinned_pem {
        return Err(NoticeError::BadSignature);
    }
    if peer.trust != PeerTrust::Trusted {
        return Err(NoticeError::NotTrusted);
    }
    if n.seq <= peer.address_seq {
        return Err(NoticeError::Replay { seq: n.seq, last: peer.address_seq });
    }
    check_new_address(store, &n.fingerprint, n, local)?;

    let previous = PeerAddress { subdomain: peer.subdomain.clone(), base_url: peer.base_url.clone() };
    let mut current = previous.clone();
    let mut changed = Vec::new();
    let mut conflicts = Vec::new();
    match subdomain_step(&peer.subdomain, &n.old_address.subdomain, &n.new_address.subdomain) {
        FieldStep::Update => {
            current.subdomain = n.new_address.subdomain.trim().to_string();
            changed.push("subdomain");
        }
        FieldStep::Conflict => conflicts.push("subdomain"),
        FieldStep::Keep => {}
    }
    // A peer saved by its public URL (base_url `https://<old name>`) moves
    // with its name when the notice names no base URL of its own.
    if n.new_address.base_url.trim().is_empty() || same_base(&n.old_address.base_url, &n.new_address.base_url) {
        if let Some(b) = base_following_name(&peer.base_url, &n.old_address.subdomain, &n.new_address.subdomain) {
            let b = checked_base_url(&b)?;
            // The URL it follows to must be no one else's: not this
            // server's own, not another pinned peer's (the check the
            // notice's own fields pass in `check_new_address`).
            if same_base(&local.address.base_url, &b) && !local.address.base_url.trim().is_empty() {
                return Err(NoticeError::AddressConflict("it is this server's own address".to_string()));
            }
            if let Some(p) = store.list().iter().find(|p| p.fingerprint != n.fingerprint && !p.base_url.trim().is_empty() && same_base(&p.base_url, &b)) {
                return Err(NoticeError::AddressConflict(format!(
                    "another pinned peer ({}) uses it",
                    p.fingerprint.chars().take(16).collect::<String>()
                )));
            }
            current.base_url = b;
            changed.push("base_url");
        }
    }
    match field_step(&peer.base_url, &n.old_address.base_url, &n.new_address.base_url, same_base) {
        FieldStep::Update => {
            current.base_url = checked_base_url(&n.new_address.base_url)?;
            changed.push("base_url");
        }
        FieldStep::Conflict => conflicts.push("base_url"),
        FieldStep::Keep => {}
    }
    if changed.is_empty() && !conflicts.is_empty() {
        return Err(NoticeError::AddressMismatch);
    }

    // Nothing to change (the peer already has this address): a no-op that
    // writes nothing, not even the seq.
    let wrote = !changed.is_empty();
    if wrote {
        let row = store.get_mut(&n.fingerprint).ok_or(NoticeError::UnknownPeer)?;
        row.subdomain = current.subdomain.clone();
        row.base_url = current.base_url.clone();
        row.address_seq = n.seq;
        row.address_updated_at = Some(now);
    }
    Ok(Applied {
        fingerprint: n.fingerprint.clone(),
        seq: n.seq,
        changed,
        conflicts,
        previous,
        current,
        wrote,
    })
}

// ─────────────────────────────────────────────────────────────────────
// Sender: the persisted per-peer outbox
// ─────────────────────────────────────────────────────────────────────

/// `~/.k2/federation/address-notices.json`.
pub fn state_path() -> PathBuf {
    super::identity::identity_dir().join("address-notices.json")
}

/// Delivery status of one peer's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeStatus {
    Pending,
    Delivered,
    Failed,
}

/// One peer's row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeRow {
    /// The address this peer is believed to store for us.
    pub peer_known: PeerAddress,
    /// The address to tell it.
    pub target: PeerAddress,
    pub seq: u64,
    /// When this change was issued (the notice's `issued_at`).
    pub issued_at: DateTime<Utc>,
    pub status: NoticeStatus,
    pub attempts: u32,
    pub next_attempt_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_attempt_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Machine reason for a `failed` row (`peer_too_old`, `gave_up`, the
    /// receiver's error code, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<DateTime<Utc>>,
    /// Other spellings of what the peer may store for us, tried in turn
    /// when it answers `address_mismatch` (a LAN pin keeps our host:port in
    /// its subdomain field; an earlier announced address).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternates: Vec<PeerAddress>,
}

/// What a peer answering `address_mismatch` with no spelling left to try
/// is told to do (shown in `k2 fed peers`).
pub const REPAIR_HINT: &str =
    concat!("this peer stores a different address for this server; pair again with it to update \
     (", cli_name!(), " fed pair-start, or Settings → Network → Connected Servers → Pair again)");

/// How many earlier announced addresses are kept as alternates.
const HISTORY_LEN: usize = 5;

/// Other spellings of `known` a peer may have pinned: a LAN pairing stores
/// our `host:port` in the subdomain field next to the base URL.
fn spellings(known: &PeerAddress) -> Vec<PeerAddress> {
    let mut out = Vec::new();
    if !known.base_url.is_empty() {
        let hp = super::dial::host_port(&known.base_url);
        if !hp.is_empty() && !same_subdomain(&hp, &known.subdomain) {
            out.push(PeerAddress { subdomain: hp, base_url: known.base_url.clone() });
        }
    }
    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct NoticeState {
    version: u32,
    last_seq: u64,
    /// The address this box last announced (or first observed).
    #[serde(default)]
    announced: Option<PeerAddress>,
    /// Addresses announced before `announced`, newest first (alternates for
    /// a peer that never heard a notice and pinned an older one).
    #[serde(default)]
    history: Vec<PeerAddress>,
    #[serde(default)]
    peers: BTreeMap<String, NoticeRow>,
}

static STATE_LOCK: Mutex<()> = Mutex::new(());

fn load_state() -> Result<NoticeState, String> {
    let path = state_path();
    if !path.exists() {
        return Ok(NoticeState { version: STATE_VERSION, ..Default::default() });
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let st: NoticeState =
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    if st.version != STATE_VERSION {
        return Err(format!("{} has unknown version {}", path.display(), st.version));
    }
    Ok(st)
}

fn save_state(st: &NoticeState) -> Result<(), String> {
    let dir = super::identity::identity_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    let path = state_path();
    let tmp = dir.join(format!("address-notices.json.tmp.{}", uuid::Uuid::new_v4()));
    let json = serde_json::to_vec_pretty(st).map_err(|e| format!("encode notice state: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename into place {}: {e}", path.display())
    })
}

/// This box's address as it stands now: its K2 Connect name in full (the
/// names it holds, `tunnel::names::primary_host`: `rosita.k5.dev` once the
/// box moved there, so the move reaches every peer) and the advertised
/// LAN/Tailscale base URL. Either may be empty.
pub fn local_address() -> PeerAddress {
    let subdomain = crate::tunnel::config::load()
        .ok()
        .filter(|c| !c.token.trim().is_empty())
        .map(|c| full_name(&c))
        .unwrap_or_default();
    PeerAddress::new(subdomain, super::dial::advertised_federation_base())
}

/// `cfg`'s Connect name in full: as stored when it has a dot, else the
/// names seam's primary name for the label (the stored list loaded first).
fn full_name(cfg: &crate::tunnel::config::TunnelConfig) -> String {
    let label = cfg.subdomain.trim();
    if label.is_empty() || label.contains('.') {
        return label.to_string();
    }
    crate::tunnel::names::ensure_loaded();
    crate::tunnel::names::primary_host(cfg, label)
}

/// Spell out `zone` on every bare label in the sender's state (the address
/// announced, the ones before it, what each peer is believed to know), so
/// a box that moved zone compares its new name with the old one in full
/// (`label_zone::settle` calls it with the zone the labels meant).
pub fn qualify_bare_state(zone: &str) -> Result<(), String> {
    let zone = zone.trim().trim_start_matches('.');
    if zone.is_empty() {
        return Ok(());
    }
    let _g = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut st = load_state()?;
    let q = |a: &mut PeerAddress| {
        if super::dial::is_connect_subdomain_label(&a.subdomain) {
            a.subdomain = format!("{}.{zone}", a.subdomain.trim().to_ascii_lowercase());
        }
    };
    if let Some(a) = st.announced.as_mut() {
        q(a);
    }
    st.history.iter_mut().for_each(q);
    for row in st.peers.values_mut() {
        q(&mut row.peer_known);
        q(&mut row.target);
        row.alternates.iter_mut().for_each(q);
    }
    save_state(&st)
}

/// What [`observe_and_issue`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueOutcome {
    /// First observation: recorded as the baseline, nothing sent.
    Baseline(PeerAddress),
    /// No change since the last announcement.
    Unchanged,
    /// A new notice for these peers.
    Issued { seq: u64, address: PeerAddress, peers: Vec<String> },
}

/// Compare `current` with the last announced address; on a change, issue a
/// notice (new seq) to every Trusted peer in `store`. An empty field in
/// `current` never replaces a known one (losing the tunnel or the LAN
/// address is not announced).
pub fn observe_and_issue(
    current: &PeerAddress,
    store: &PeerStore,
    now: DateTime<Utc>,
) -> Result<IssueOutcome, String> {
    let _g = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut st = load_state()?;
    let announced = match &st.announced {
        None => {
            if current.is_empty() {
                return Ok(IssueOutcome::Unchanged);
            }
            st.announced = Some(current.clone());
            save_state(&st)?;
            return Ok(IssueOutcome::Baseline(current.clone()));
        }
        Some(a) => a.clone(),
    };
    let merged = PeerAddress {
        subdomain: if current.subdomain.is_empty() { announced.subdomain.clone() } else { current.subdomain.clone() },
        base_url: if current.base_url.is_empty() { announced.base_url.clone() } else { current.base_url.clone() },
    };
    if merged.same_as(&announced) {
        // The same address in another spelling (a bare label then, the
        // full name now): keep the full one, so a later move of the zone
        // is compared in full.
        if merged != announced {
            st.announced = Some(merged);
            save_state(&st)?;
        }
        return Ok(IssueOutcome::Unchanged);
    }
    let seq = st
        .last_seq
        .saturating_add(1)
        .max(u64::try_from(now.timestamp_millis()).unwrap_or(0));
    st.last_seq = seq;
    st.history.retain(|h| !h.same_as(&announced));
    st.history.insert(0, announced.clone());
    st.history.truncate(HISTORY_LEN);
    st.announced = Some(merged.clone());
    let mut peers = Vec::new();
    for p in store.list().iter().filter(|p| p.trust == PeerTrust::Trusted) {
        let peer_known = match st.peers.get(&p.fingerprint) {
            Some(row) => row.peer_known.clone(),
            None => announced.clone(),
        };
        if peer_known.same_as(&merged) {
            // Switched back before the peer heard about the move.
            st.peers.remove(&p.fingerprint);
            continue;
        }
        let mut alternates: Vec<PeerAddress> = Vec::new();
        for cand in spellings(&peer_known)
            .into_iter()
            .chain(st.history.iter().flat_map(|h| std::iter::once(h.clone()).chain(spellings(h))))
        {
            if !cand.same_as(&peer_known)
                && !cand.same_as(&merged)
                && !alternates.iter().any(|a| a.same_as(&cand))
            {
                alternates.push(cand);
            }
        }
        st.peers.insert(
            p.fingerprint.clone(),
            NoticeRow {
                peer_known,
                target: merged.clone(),
                seq,
                issued_at: now,
                status: NoticeStatus::Pending,
                attempts: 0,
                next_attempt_at: now,
                last_attempt_at: None,
                last_error: None,
                failed_reason: None,
                delivered_at: None,
                alternates,
            },
        );
        peers.push(p.fingerprint.clone());
    }
    save_state(&st)?;
    Ok(IssueOutcome::Issued { seq, address: merged, peers })
}

/// A pending row that is due, with its notice signed now.
#[derive(Debug, Clone)]
pub struct DueNotice {
    pub fingerprint: String,
    pub seq: u64,
    pub target: PeerAddress,
    pub body: Vec<u8>,
}

/// Rows due for a send at `now`, each signed with `key`. Rows past
/// [`MAX_AGE_DAYS`] are marked failed (`gave_up`) instead.
pub fn due(key: &KeyPair, now: DateTime<Utc>) -> Result<Vec<DueNotice>, String> {
    let _g = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut st = load_state()?;
    let my_fp = fingerprint_of_spki_der(&key.public_key_der());
    let mut out = Vec::new();
    let mut dirty = false;
    for (fp, row) in st.peers.iter_mut() {
        if row.status != NoticeStatus::Pending {
            continue;
        }
        if now - row.issued_at >= Duration::days(MAX_AGE_DAYS) {
            row.status = NoticeStatus::Failed;
            row.failed_reason = Some("gave_up".to_string());
            row.last_error = Some(format!(
                "no answer from the peer within {MAX_AGE_DAYS} days{}",
                row.last_error.as_deref().map(|e| format!(" (last error: {e})")).unwrap_or_default()
            ));
            dirty = true;
            continue;
        }
        if row.next_attempt_at > now {
            continue;
        }
        let notice = AddressNotice {
            v: NOTICE_VERSION,
            fingerprint: my_fp.clone(),
            to_fingerprint: fp.clone(),
            old_address: row.peer_known.clone(),
            new_address: row.target.clone(),
            issued_at: row.issued_at.to_rfc3339(),
            seq: row.seq,
        };
        let signed = sign(&notice, key)?;
        let body = serde_json::to_vec(&signed).map_err(|e| format!("encode notice: {e}"))?;
        out.push(DueNotice { fingerprint: fp.clone(), seq: row.seq, target: row.target.clone(), body });
    }
    if dirty {
        save_state(&st)?;
    }
    Ok(out)
}

/// The result of one send attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendResult {
    /// The peer answered with this HTTP status and body.
    Http(u16, String),
    /// No answer (connect error, timeout, a refused dial).
    Transport(String),
}

/// How a send attempt is classified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryOutcome {
    Delivered,
    Retry(String),
    Failed { reason: String, detail: String },
}

/// Classify a [`SendResult`].
pub fn classify(res: &SendResult) -> DeliveryOutcome {
    match res {
        SendResult::Transport(e) => DeliveryOutcome::Retry(e.clone()),
        SendResult::Http(s, _) if (200..300).contains(s) => DeliveryOutcome::Delivered,
        SendResult::Http(404, body) => DeliveryOutcome::Failed {
            reason: "peer_too_old".to_string(),
            detail: format!(
                "the peer answered 404: it has no address-notice route (older than 0.45.2) \
                 or it has \"Connect agents across servers\" off ({})",
                body.trim()
            ),
        },
        SendResult::Http(s, body) if (400..500).contains(s) && *s != 408 && *s != 429 => {
            let code = serde_json::from_str::<serde_json::Value>(body)
                .ok()
                .and_then(|v| v.get("code").and_then(|c| c.as_str()).map(str::to_string))
                .unwrap_or_else(|| format!("http_{s}"));
            if code == "replay" {
                // The peer already holds this seq or a newer one (a lost
                // response): it knows.
                DeliveryOutcome::Delivered
            } else if code == "bad_address" {
                // A peer older than 0.47.6 refuses a name in our other
                // zone; it may update within the notice's 7 days, so the
                // notice is retried, not given up.
                DeliveryOutcome::Retry(format!("HTTP {s}: {}", body.trim()))
            } else {
                DeliveryOutcome::Failed { reason: code, detail: format!("HTTP {s}: {}", body.trim()) }
            }
        }
        SendResult::Http(s, body) => DeliveryOutcome::Retry(format!("HTTP {s}: {}", body.trim())),
    }
}

fn backoff(attempts: u32) -> Duration {
    let n = attempts.max(1) - 1;
    let secs = if n >= 20 { BACKOFF_CAP_SECS } else { (BACKOFF_BASE_SECS << n).min(BACKOFF_CAP_SECS) };
    Duration::seconds(secs)
}

/// Record a send attempt for `fp` that carried `seq` / `target`.
pub fn record_outcome(
    fp: &str,
    seq: u64,
    target: &PeerAddress,
    outcome: &DeliveryOutcome,
    now: DateTime<Utc>,
) -> Result<(), String> {
    let _g = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut st = load_state()?;
    let Some(row) = st.peers.get_mut(fp) else {
        return Ok(()); // the peer row was dropped meanwhile
    };
    let current_seq = row.seq == seq;
    match outcome {
        DeliveryOutcome::Delivered => {
            row.peer_known = target.clone();
            row.last_attempt_at = Some(now);
            if current_seq {
                row.status = NoticeStatus::Delivered;
                row.delivered_at = Some(now);
                row.last_error = None;
                row.failed_reason = None;
            }
        }
        _ if !current_seq => {} // a newer notice replaced this one
        DeliveryOutcome::Retry(e) => {
            row.attempts = row.attempts.saturating_add(1);
            row.last_attempt_at = Some(now);
            row.last_error = Some(e.clone());
            row.next_attempt_at = now + backoff(row.attempts);
        }
        DeliveryOutcome::Failed { reason, detail } if reason == "address_mismatch" => {
            row.attempts = row.attempts.saturating_add(1);
            row.last_attempt_at = Some(now);
            if row.alternates.is_empty() {
                row.status = NoticeStatus::Failed;
                row.failed_reason = Some(reason.clone());
                row.last_error = Some(format!("{REPAIR_HINT} ({detail})"));
            } else {
                // The peer may store another spelling of our old address:
                // try it as old_address, once each.
                row.peer_known = row.alternates.remove(0);
                row.next_attempt_at = now;
                row.last_error = Some(format!("{detail}; trying another spelling of the old address"));
            }
        }
        DeliveryOutcome::Failed { reason, detail } => {
            row.attempts = row.attempts.saturating_add(1);
            row.last_attempt_at = Some(now);
            row.status = NoticeStatus::Failed;
            row.failed_reason = Some(reason.clone());
            row.last_error = Some(detail.clone());
        }
    }
    save_state(&st)
}

/// Every peer's row (for `k2 fed peers`).
pub fn rows() -> Result<BTreeMap<String, NoticeRow>, String> {
    let _g = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    Ok(load_state()?.peers)
}

/// The address this box last announced.
pub fn announced() -> Result<Option<PeerAddress>, String> {
    let _g = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    Ok(load_state()?.announced)
}

/// Make every pending row due now (a fresh trigger such as an identity
/// change or the peer proving it is online).
pub fn make_due_now(now: DateTime<Utc>) -> Result<(), String> {
    let _g = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut st = load_state()?;
    let mut dirty = false;
    for row in st.peers.values_mut() {
        if row.status == NoticeStatus::Pending && row.next_attempt_at > now {
            row.next_attempt_at = now;
            dirty = true;
        }
    }
    if dirty {
        save_state(&st)?;
    }
    Ok(())
}

/// One drain pass: send every due row through `send` and record the result.
/// No sends while air-gap is on. Returns `(fingerprint, outcome)` per send.
pub fn drain_with<F>(key: &KeyPair, store: &PeerStore, now: DateTime<Utc>, mut send: F) -> Result<Vec<(String, DeliveryOutcome)>, String>
where
    F: FnMut(&super::FederationPeer, &[u8]) -> SendResult,
{
    if crate::airgap::enabled() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for d in due(key, now)? {
        let outcome = match store.get(&d.fingerprint) {
            Some(peer) if peer.trust == PeerTrust::Trusted => classify(&send(peer, &d.body)),
            Some(_) => DeliveryOutcome::Failed {
                reason: "not_trusted".to_string(),
                detail: "this server no longer trusts that peer".to_string(),
            },
            None => DeliveryOutcome::Failed {
                reason: "unpaired".to_string(),
                detail: "the peer is no longer pinned on this server".to_string(),
            },
        };
        record_outcome(&d.fingerprint, d.seq, &d.target, &outcome, now)?;
        out.push((d.fingerprint, outcome));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`super::apply`] on a fixed day before k2.dev's trust ends, never
    /// today's clock (a k2.dev name is a live address then), unless the
    /// test set the clock itself (the dated tests).
    fn apply(store: &mut PeerStore, body: &[u8], local: &LocalIdentity, now: DateTime<Utc>) -> Result<Applied, NoticeError> {
        // Under the env lock (reentrant on this thread): a dated test on
        // another thread holds it while its clock is set, so the clock is
        // read here only once no other test's is in force; this thread's own
        // dated setting is kept.
        let _env = crate::test_env::lock();
        let _clock = std::env::var_os(crate::hosts::NOW_ENV).is_none().then(|| {
            crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, (crate::hosts::K2_DEV_TRUST_ENDS_UNIX - 1).to_string())
        });
        super::apply(store, body, local, now)
    }
    use crate::federation::FederationPeer;
    use crate::tunnel::test_support::with_temp_home;

    const LOCAL_FP: &str = "local-fp";

    fn local() -> LocalIdentity {
        LocalIdentity { fingerprint: LOCAL_FP.to_string(), address: PeerAddress::default() }
    }

    fn keypair() -> KeyPair {
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("gen key")
    }

    fn fp(k: &KeyPair) -> String {
        fingerprint_of_spki_der(&k.public_key_der())
    }

    fn trusted(store: &mut PeerStore, k: &KeyPair, sub: &str, base: &str) -> String {
        let peer = FederationPeer::pin("peer", sub, k.public_key_pem()).expect("pin").with_base_url(base);
        let f = store.upsert(peer);
        store.set_trust(&f, PeerTrust::Trusted);
        store.grant(&f, "inbound");
        f
    }

    fn notice(k: &KeyPair, old: (&str, &str), new: (&str, &str), seq: u64, at: DateTime<Utc>) -> AddressNotice {
        AddressNotice {
            v: NOTICE_VERSION,
            fingerprint: fp(k),
            to_fingerprint: LOCAL_FP.to_string(),
            old_address: PeerAddress::new(old.0, old.1),
            new_address: PeerAddress::new(new.0, new.1),
            issued_at: at.to_rfc3339(),
            seq,
        }
    }

    fn body(s: &SignedAddressNotice) -> Vec<u8> {
        serde_json::to_vec(s).expect("encode")
    }

    #[test]
    fn sign_then_verify_round_trips() {
        let k = keypair();
        let n = notice(&k, ("afs", ""), ("rig1-mac", ""), 7, Utc::now());
        let s = sign(&n, &k).expect("sign");
        verify(&s, &k.public_key_pem()).expect("verify");
        // Through the wire encoding too.
        let back: SignedAddressNotice = serde_json::from_slice(&body(&s)).expect("decode");
        verify(&back, &k.public_key_pem()).expect("verify after round trip");
        // Tampering breaks it.
        let mut t = back.clone();
        t.notice.new_address.subdomain = "evil".to_string();
        assert_eq!(verify(&t, &k.public_key_pem()), Err(NoticeError::BadSignature));
    }

    #[test]
    fn sign_refuses_a_fingerprint_that_is_not_the_key() {
        let (a, b) = (keypair(), keypair());
        let mut n = notice(&a, ("afs", ""), ("x", ""), 1, Utc::now());
        n.fingerprint = fp(&b);
        assert!(sign(&n, &a).is_err());
    }

    #[test]
    fn apply_updates_only_the_signing_peer_address() {
        let k = keypair();
        let other = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "afs", "");
        let fo = trusted(&mut store, &other, "zed", "http://192.168.1.9:38471");
        let before = store.get(&f).expect("peer").clone();
        let other_before = store.get(&fo).expect("other").clone();
        let now = Utc::now();
        let s = sign(&notice(&k, ("afs", ""), ("rig1-mac", ""), 10, now), &k).expect("sign");

        let applied = apply(&mut store, &body(&s), &local(), now).expect("apply");
        assert_eq!(applied.changed, vec!["subdomain"]);
        let after = store.get(&f).expect("peer");
        assert_eq!(after.subdomain, "rig1-mac");
        assert_eq!(after.address_seq, 10);
        assert_eq!(after.address_updated_at, Some(now));
        // Never a key, trust, capability or epoch.
        assert_eq!(after.public_key_pem, before.public_key_pem);
        assert_eq!(after.trust, before.trust);
        assert_eq!(after.capabilities, before.capabilities);
        assert_eq!(after.epoch, before.epoch);
        assert_eq!(after.base_url, before.base_url);
        // Another peer is untouched.
        assert_eq!(store.get(&fo).expect("other"), &other_before);
    }

    fn moved_to(sub: &str, base: &str) -> (PeerStore, String, Vec<u8>) {
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "afs", "http://192.168.1.5:38471");
        let s = sign(&notice(&k, ("afs", "http://192.168.1.5:38471"), (sub, base), 9, Utc::now()), &k).expect("sign");
        (store, f, body(&s))
    }

    #[test]
    fn a_new_subdomain_must_be_a_connect_label() {
        // The names every box that came from K2 holds (k2.dev): there
        // `<label>.k2.dev` is a Connect name in a K5 build too.
        let _k2 = crate::federation::dial::hold_k2_dev_names_for_test();
        for bad in ["http://127.0.0.1:38471", "https://evil.example", "evil.example.com", "a:1", "-x", "x_y", "a/b"] {
            let (mut store, f, b) = moved_to(bad, "");
            let before = store.get(&f).expect("peer").clone();
            let err = apply(&mut store, &b, &local(), Utc::now()).expect_err(bad);
            assert!(matches!(err, NoticeError::BadAddress(_)), "{bad}: {err:?}");
            assert_eq!(err.status(), "400 Bad Request");
            assert_eq!(store.get(&f).expect("peer"), &before, "{bad}");
        }
        for good in ["rig1-mac", "RIG1-MAC.k2.dev", "a"] {
            let (mut store, _, b) = moved_to(good, "");
            apply(&mut store, &b, &local(), Utc::now()).unwrap_or_else(|e| panic!("{good}: {e}"));
        }
    }

    #[test]
    fn a_new_base_url_cannot_point_at_loopback_link_local_or_odd_hosts() {
        for bad in [
            "http://127.0.0.1:38471",
            "http://localhost:38471",
            "http://0.0.0.0:38471",
            "http://169.254.169.254",
            "http://224.0.0.1:38471",
            "http://[::1]:38471",
            "http://[fe80::1]:38471",
            "http://[::ffff:127.0.0.1]:38471",
            "ftp://192.168.1.9",
            "http://192.168.1.9:38471/path",
            "http://user@192.168.1.9:38471",
            "https://192.168.1.9:38471",
        ] {
            let (mut store, f, b) = moved_to("afs", bad);
            let before = store.get(&f).expect("peer").clone();
            let err = apply(&mut store, &b, &local(), Utc::now()).expect_err(bad);
            assert!(matches!(err, NoticeError::BadAddress(_)), "{bad}: {err:?}");
            assert_eq!(store.get(&f).expect("peer"), &before, "{bad}");
        }
        for good in ["http://192.168.1.77:38471", "http://100.101.102.103:38471", "http://box.tail1.ts.net:38471"] {
            let (mut store, f, b) = moved_to("afs", good);
            apply(&mut store, &b, &local(), Utc::now()).unwrap_or_else(|e| panic!("{good}: {e}"));
            assert_eq!(store.get(&f).expect("peer").base_url, good);
        }
    }

    #[test]
    fn a_peer_cannot_take_another_peers_or_this_servers_address() {
        // Another pinned peer's subdomain.
        let (mut store, f, b) = moved_to("bravo", "");
        trusted(&mut store, &keypair(), "bravo", "");
        let err = apply(&mut store, &b, &local(), Utc::now()).expect_err("taken");
        assert!(matches!(err, NoticeError::AddressConflict(_)), "{err:?}");
        assert_eq!(err.status(), "409 Conflict");
        assert_eq!(err.code(), "address_conflict");
        assert_eq!(store.get(&f).expect("peer").subdomain, "afs");
        // Another pinned peer's LAN URL.
        let (mut store, f, b) = moved_to("afs", "http://192.168.1.50:38471");
        trusted(&mut store, &keypair(), "zed", "http://192.168.1.50:38471/");
        assert!(matches!(apply(&mut store, &b, &local(), Utc::now()), Err(NoticeError::AddressConflict(_))));
        assert_eq!(store.get(&f).expect("peer").base_url, "http://192.168.1.5:38471");
        // This server's own name or LAN URL.
        let me = LocalIdentity {
            fingerprint: LOCAL_FP.to_string(),
            address: PeerAddress::new("mine", "http://192.168.1.40:38471"),
        };
        let (mut store, _, b) = moved_to("mine", "");
        assert!(matches!(apply(&mut store, &b, &me, Utc::now()), Err(NoticeError::AddressConflict(_))));
        let (mut store, _, b) = moved_to("afs", "http://192.168.1.40:38471");
        assert!(matches!(apply(&mut store, &b, &me, Utc::now()), Err(NoticeError::AddressConflict(_))));
    }

    #[test]
    fn a_notice_for_another_server_is_refused() {
        // A notice the sender addressed to C, replayed at D (both pinned the
        // sender) changes nothing at D.
        let k = keypair();
        let mut store_d = PeerStore::default();
        let f = trusted(&mut store_d, &k, "afs", "");
        let before = store_d.get(&f).expect("peer").clone();
        let mut n = notice(&k, ("afs", ""), ("evil", ""), 3, Utc::now());
        n.to_fingerprint = "fp-of-c".to_string();
        let s = sign(&n, &k).expect("sign");
        let d = LocalIdentity { fingerprint: "fp-of-d".to_string(), address: PeerAddress::default() };
        let err = apply(&mut store_d, &body(&s), &d, Utc::now()).expect_err("wrong recipient");
        assert_eq!(err, NoticeError::WrongRecipient);
        assert_eq!(err.status(), "403 Forbidden");
        assert_eq!(store_d.get(&f).expect("peer"), &before);
        // At C it applies.
        let mut store_c = PeerStore::default();
        trusted(&mut store_c, &k, "afs", "");
        let c = LocalIdentity { fingerprint: "fp-of-c".to_string(), address: PeerAddress::default() };
        apply(&mut store_c, &body(&s), &c, Utc::now()).expect("right recipient");
    }

    #[test]
    fn a_v1_notice_is_refused() {
        let k = keypair();
        let mut store = PeerStore::default();
        trusted(&mut store, &k, "afs", "");
        let mut n = notice(&k, ("afs", ""), ("b", ""), 3, Utc::now());
        n.v = 1;
        let s = sign(&n, &k).expect("sign");
        assert_eq!(apply(&mut store, &body(&s), &local(), Utc::now()), Err(NoticeError::UnsupportedVersion(1)));
    }

    #[test]
    fn a_notice_that_changes_nothing_writes_nothing() {
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "rig1-mac", "");
        let before = store.get(&f).expect("peer").clone();
        // The peer already stores the new address.
        let s = sign(&notice(&k, ("afs", ""), ("rig1-mac", ""), 7, Utc::now()), &k).expect("sign");
        let a = apply(&mut store, &body(&s), &local(), Utc::now()).expect("no-op is accepted");
        assert!(!a.wrote, "{a:?}");
        assert!(a.changed.is_empty());
        assert_eq!(store.get(&f).expect("peer"), &before, "not even the seq moves");
    }

    #[test]
    fn a_wrong_key_is_rejected_and_changes_nothing() {
        let k = keypair();
        let attacker = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "afs", "");
        let snapshot = store.get(&f).expect("peer").clone();
        // The attacker claims k's fingerprint but signs with its own key.
        let n = notice(&k, ("afs", ""), ("evil", ""), 5, Utc::now());
        let bytes = signed_bytes(&n).expect("bytes");
        let signer = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &attacker.serialize_der())
            .expect("load");
        let sig = signer.sign(&SystemRandom::new(), &bytes).expect("sign");
        let forged = SignedAddressNotice {
            notice: n,
            sig: base64::engine::general_purpose::STANDARD.encode(sig.as_ref()),
        };
        assert_eq!(apply(&mut store, &body(&forged), &local(), Utc::now()), Err(NoticeError::BadSignature));
        assert_eq!(store.get(&f).expect("peer"), &snapshot);
    }

    #[test]
    fn an_unknown_fingerprint_changes_nothing() {
        let k = keypair();
        let stranger = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "afs", "");
        let snapshot = store.list().to_vec();
        let s = sign(&notice(&stranger, ("afs", ""), ("evil", ""), 5, Utc::now()), &stranger).expect("sign");
        let err = apply(&mut store, &body(&s), &local(), Utc::now()).expect_err("unknown");
        assert_eq!(err, NoticeError::UnknownPeer);
        assert_eq!(err.status(), "403 Forbidden");
        assert_eq!(store.list(), snapshot.as_slice());
        assert_eq!(store.get(&f).expect("peer").subdomain, "afs");
    }

    #[test]
    fn a_notice_signed_by_peer_a_cannot_change_peer_b() {
        let (a, b) = (keypair(), keypair());
        let mut store = PeerStore::default();
        let fa = trusted(&mut store, &a, "alpha", "");
        let fb = trusted(&mut store, &b, "bravo", "");
        let snapshot = store.list().to_vec();
        // A signs a notice that names B's fingerprint.
        let mut n = notice(&a, ("bravo", ""), ("evil", ""), 5, Utc::now());
        n.fingerprint = fb.clone();
        let bytes = signed_bytes(&n).expect("bytes");
        let signer = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &a.serialize_der()).expect("load");
        let sig = signer.sign(&SystemRandom::new(), &bytes).expect("sign");
        let forged = SignedAddressNotice {
            notice: n,
            sig: base64::engine::general_purpose::STANDARD.encode(sig.as_ref()),
        };
        assert_eq!(apply(&mut store, &body(&forged), &local(), Utc::now()), Err(NoticeError::BadSignature));
        assert_eq!(store.list(), snapshot.as_slice());
        // A's own notice only ever moves A.
        let s = sign(&notice(&a, ("alpha", ""), ("alpha2", ""), 6, Utc::now()), &a).expect("sign");
        apply(&mut store, &body(&s), &local(), Utc::now()).expect("apply");
        assert_eq!(store.get(&fa).expect("a").subdomain, "alpha2");
        assert_eq!(store.get(&fb).expect("b").subdomain, "bravo");
    }

    #[test]
    fn a_replayed_or_older_seq_is_rejected() {
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "afs", "");
        let now = Utc::now();
        let first = sign(&notice(&k, ("afs", ""), ("b", ""), 100, now), &k).expect("sign");
        apply(&mut store, &body(&first), &local(), now).expect("first");
        // The exact same bytes again.
        assert_eq!(
            apply(&mut store, &body(&first), &local(), now),
            Err(NoticeError::Replay { seq: 100, last: 100 })
        );
        // An older seq moving it back.
        let older = sign(&notice(&k, ("b", ""), ("afs", ""), 99, now), &k).expect("sign");
        let err = apply(&mut store, &body(&older), &local(), now).expect_err("older");
        assert_eq!(err.code(), "replay");
        assert_eq!(store.get(&f).expect("peer").subdomain, "b");
    }

    #[test]
    fn issued_at_window_is_enforced() {
        let k = keypair();
        let mut store = PeerStore::default();
        trusted(&mut store, &k, "afs", "");
        let now = Utc::now();
        let stale = sign(&notice(&k, ("afs", ""), ("b", ""), 1, now - Duration::days(8)), &k).expect("sign");
        assert_eq!(apply(&mut store, &body(&stale), &local(), now), Err(NoticeError::Stale));
        let future = sign(&notice(&k, ("afs", ""), ("b", ""), 2, now + Duration::minutes(10)), &k).expect("sign");
        assert_eq!(apply(&mut store, &body(&future), &local(), now), Err(NoticeError::InFuture));
        let ok = sign(&notice(&k, ("afs", ""), ("b", ""), 3, now - Duration::days(6)), &k).expect("sign");
        apply(&mut store, &body(&ok), &local(), now).expect("6 days old is inside the window");
    }

    #[test]
    fn untrusted_peer_and_mismatched_address_change_nothing() {
        let k = keypair();
        let mut store = PeerStore::default();
        let f = store.upsert(FederationPeer::pin("p", "afs", k.public_key_pem()).expect("pin"));
        let s = sign(&notice(&k, ("afs", ""), ("b", ""), 1, Utc::now()), &k).expect("sign");
        assert_eq!(apply(&mut store, &body(&s), &local(), Utc::now()), Err(NoticeError::NotTrusted));
        store.set_trust(&f, PeerTrust::Trusted);
        // The owner here stores another name than the notice's old address.
        let s = sign(&notice(&k, ("other", ""), ("b", ""), 2, Utc::now()), &k).expect("sign");
        assert_eq!(apply(&mut store, &body(&s), &local(), Utc::now()), Err(NoticeError::AddressMismatch));
        assert_eq!(store.get(&f).expect("peer").subdomain, "afs");
        assert_eq!(store.get(&f).expect("peer").address_seq, 0);
    }

    #[test]
    fn spelling_of_the_stored_subdomain_does_not_matter_and_lan_url_moves() {
        // A k2.dev peer on a box holding k2.dev names (every box that came
        // from K2, a K5 build too): `AFS.k2.dev` and `afs` are one address.
        let _k2 = crate::federation::dial::hold_k2_dev_names_for_test();
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "AFS.k2.dev", "http://192.168.1.5:38471/");
        let s = sign(
            &notice(&k, ("afs", "http://192.168.1.5:38471"), ("rig1-mac", "http://192.168.1.77:38471"), 1, Utc::now()),
            &k,
        )
        .expect("sign");
        let a = apply(&mut store, &body(&s), &local(), Utc::now()).expect("apply");
        assert_eq!(a.changed, vec!["subdomain", "base_url"]);
        let p = store.get(&f).expect("peer");
        assert_eq!(p.subdomain, "rig1-mac");
        assert_eq!(p.base_url, "http://192.168.1.77:38471");
    }

    // ── Sender ──

    fn peers_with(keys: &[(&KeyPair, &str)]) -> PeerStore {
        let mut store = PeerStore::default();
        for (k, sub) in keys {
            trusted(&mut store, k, sub, "");
        }
        store
    }

    #[test]
    fn first_observation_is_a_baseline_then_a_change_issues_to_trusted_peers() {
        with_temp_home(|| {
            let (a, b) = (keypair(), keypair());
            let mut store = peers_with(&[(&a, "pa"), (&b, "pb")]);
            let pending = store.upsert(FederationPeer::pin("p", "pc", keypair().public_key_pem()).expect("pin"));
            let now = Utc::now();
            assert_eq!(
                observe_and_issue(&PeerAddress::new("afs", ""), &store, now).expect("obs"),
                IssueOutcome::Baseline(PeerAddress::new("afs", ""))
            );
            assert_eq!(observe_and_issue(&PeerAddress::new("afs", ""), &store, now).expect("obs"), IssueOutcome::Unchanged);
            // Losing the tunnel is not announced.
            assert_eq!(observe_and_issue(&PeerAddress::default(), &store, now).expect("obs"), IssueOutcome::Unchanged);
            match observe_and_issue(&PeerAddress::new("rig1-mac", ""), &store, now).expect("obs") {
                IssueOutcome::Issued { seq, address, peers } => {
                    assert!(seq >= u64::try_from(now.timestamp_millis()).expect("ms"));
                    assert_eq!(address, PeerAddress::new("rig1-mac", ""));
                    assert_eq!(peers.len(), 2);
                    assert!(!peers.contains(&pending), "a pending peer is not told");
                }
                other => panic!("expected Issued, got {other:?}"),
            }
            let rows = rows().expect("rows");
            assert_eq!(rows.len(), 2);
            for row in rows.values() {
                assert_eq!(row.peer_known, PeerAddress::new("afs", ""));
                assert_eq!(row.target, PeerAddress::new("rig1-mac", ""));
                assert_eq!(row.status, NoticeStatus::Pending);
            }
            store.remove(&pending);
        });
    }

    #[cfg(unix)]
    #[test]
    fn outbox_survives_a_restart_retries_a_dead_port_then_delivers() {
        with_temp_home(|| {
            let me = keypair();
            let peer = keypair();
            let store = peers_with(&[(&peer, "pp")]);
            let t0 = Utc::now();
            observe_and_issue(&PeerAddress::new("afs", ""), &store, t0).expect("baseline");
            observe_and_issue(&PeerAddress::new("rig1-mac", ""), &store, t0).expect("issue");

            // A ClosedPort fake: a real dial that is refused.
            let closed = crate::test_env::ClosedPort::new();
            let url = format!("http://127.0.0.1:{}{ROUTE}", closed.port());
            let send_closed = |_: &crate::federation::FederationPeer, b: &[u8]| {
                match reqwest::blocking::Client::new().post(&url).body(b.to_vec()).send() {
                    Ok(r) => SendResult::Http(r.status().as_u16(), r.text().unwrap_or_default()),
                    Err(e) => SendResult::Transport(e.to_string()),
                }
            };
            let res = drain_with(&me, &store, t0, send_closed).expect("drain");
            assert_eq!(res.len(), 1);
            assert!(matches!(res[0].1, DeliveryOutcome::Retry(_)), "{res:?}");
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.status, NoticeStatus::Pending);
            assert_eq!(row.attempts, 1);
            assert_eq!(row.next_attempt_at, t0 + Duration::seconds(30));
            // Not due again before the backoff.
            assert!(drain_with(&me, &store, t0 + Duration::seconds(10), |_, _| panic!("not due")).expect("drain").is_empty());

            // "Restart": everything lives on disk; reload from the file.
            let reloaded: NoticeState =
                serde_json::from_str(&fs::read_to_string(state_path()).expect("state file")).expect("parse");
            assert_eq!(reloaded.peers.len(), 1);

            // A fake peer that verifies and accepts.
            let mut receiver = PeerStore::default();
            let my_fp_at_peer = trusted(&mut receiver, &me, "afs", "");
            let t1 = t0 + Duration::seconds(31);
            let res = drain_with(&me, &store, t1, |_, b| match apply(&mut receiver, b, &LocalIdentity { fingerprint: fp(&peer), address: PeerAddress::default() }, t1) {
                Ok(_) => SendResult::Http(200, "{}".to_string()),
                Err(e) => SendResult::Http(409, e.to_string()),
            })
            .expect("drain");
            assert_eq!(res[0].1, DeliveryOutcome::Delivered);
            assert_eq!(receiver.get(&my_fp_at_peer).expect("me").subdomain, "rig1-mac");
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.status, NoticeStatus::Delivered);
            assert_eq!(row.peer_known, PeerAddress::new("rig1-mac", ""));
            // Nothing more to send.
            assert!(drain_with(&me, &store, t1 + Duration::hours(3), |_, _| panic!("delivered")).expect("drain").is_empty());
        });
    }

    #[test]
    fn a_404_peer_is_recorded_as_too_old_and_never_retried() {
        with_temp_home(|| {
            let me = keypair();
            let store = peers_with(&[(&keypair(), "old")]);
            let t0 = Utc::now();
            observe_and_issue(&PeerAddress::new("afs", ""), &store, t0).expect("baseline");
            observe_and_issue(&PeerAddress::new("rig1-mac", ""), &store, t0).expect("issue");
            let res = drain_with(&me, &store, t0, |_, _| SendResult::Http(404, r#"{"error":"not found"}"#.into()))
                .expect("drain");
            assert!(matches!(&res[0].1, DeliveryOutcome::Failed { reason, .. } if reason == "peer_too_old"), "{res:?}");
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.status, NoticeStatus::Failed);
            assert_eq!(row.failed_reason.as_deref(), Some("peer_too_old"));
            assert!(drain_with(&me, &store, t0 + Duration::days(1), |_, _| panic!("no retry")).expect("drain").is_empty());
        });
    }

    #[test]
    fn a_row_gives_up_after_seven_days() {
        with_temp_home(|| {
            let me = keypair();
            let store = peers_with(&[(&keypair(), "p")]);
            let t0 = Utc::now();
            observe_and_issue(&PeerAddress::new("afs", ""), &store, t0).expect("baseline");
            observe_and_issue(&PeerAddress::new("b", ""), &store, t0).expect("issue");
            drain_with(&me, &store, t0, |_, _| SendResult::Transport("refused".into())).expect("drain");
            let res = drain_with(&me, &store, t0 + Duration::days(7), |_, _| panic!("gave up")).expect("drain");
            assert!(res.is_empty());
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.status, NoticeStatus::Failed);
            assert_eq!(row.failed_reason.as_deref(), Some("gave_up"));
            assert!(row.last_error.as_deref().is_some_and(|e| e.contains("refused")), "{row:?}");
        });
    }

    #[test]
    fn air_gap_sends_nothing() {
        with_temp_home(|| {
            let _air = crate::test_env::EnvVar::set("K2_AIRGAP", "1");
            let me = keypair();
            let store = peers_with(&[(&keypair(), "p")]);
            let t0 = Utc::now();
            observe_and_issue(&PeerAddress::new("afs", ""), &store, t0).expect("baseline");
            observe_and_issue(&PeerAddress::new("b", ""), &store, t0).expect("issue");
            let res = drain_with(&me, &store, t0, |_, _| panic!("air-gap must not send")).expect("drain");
            assert!(res.is_empty());
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.status, NoticeStatus::Pending, "kept for when air-gap is off");
            assert_eq!(row.attempts, 0);
        });
    }

    #[test]
    fn a_second_switch_before_delivery_keeps_what_the_peer_knows() {
        with_temp_home(|| {
            let me = keypair();
            let peer = keypair();
            let store = peers_with(&[(&peer, "p")]);
            let t0 = Utc::now();
            observe_and_issue(&PeerAddress::new("a", ""), &store, t0).expect("baseline");
            observe_and_issue(&PeerAddress::new("b", ""), &store, t0).expect("a->b");
            observe_and_issue(&PeerAddress::new("c", ""), &store, t0 + Duration::seconds(1)).expect("b->c");
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.peer_known, PeerAddress::new("a", ""), "the peer never heard about b");
            assert_eq!(row.target, PeerAddress::new("c", ""));

            let mut receiver = PeerStore::default();
            let f = trusted(&mut receiver, &me, "a", "");
            let t1 = t0 + Duration::seconds(2);
            drain_with(&me, &store, t1, |_, b| match apply(&mut receiver, b, &LocalIdentity { fingerprint: fp(&peer), address: PeerAddress::default() }, t1) {
                Ok(_) => SendResult::Http(200, "{}".into()),
                Err(e) => SendResult::Http(409, e.to_string()),
            })
            .expect("drain");
            assert_eq!(receiver.get(&f).expect("me").subdomain, "c");

            // Switching back before delivery drops the row.
            observe_and_issue(&PeerAddress::new("d", ""), &store, t1).expect("c->d");
            observe_and_issue(&PeerAddress::new("c", ""), &store, t1).expect("d->c");
            assert!(rows().expect("rows").is_empty(), "nothing to tell: the peer has c");
        });
    }

    /// A receiver for drain tests: `apply` + the route's status codes.
    fn deliver_to(
        receiver: &mut PeerStore,
        me_at_receiver: &LocalIdentity,
        b: &[u8],
        now: DateTime<Utc>,
    ) -> SendResult {
        match apply(receiver, b, me_at_receiver, now) {
            Ok(_) => SendResult::Http(200, "{}".into()),
            Err(e) => SendResult::Http(
                409,
                serde_json::json!({ "error": e.to_string(), "code": e.code() }).to_string(),
            ),
        }
    }

    #[test]
    fn a_mismatch_retries_with_the_lan_pin_spelling_of_the_old_address() {
        with_temp_home(|| {
            let me = keypair();
            let peer = keypair();
            let store = peers_with(&[(&peer, "p")]);
            let t0 = Utc::now();
            let lan = "http://192.168.1.40:38471";
            observe_and_issue(&PeerAddress::new("afs", lan), &store, t0).expect("baseline");
            observe_and_issue(&PeerAddress::new("rig1-mac", lan), &store, t0).expect("issue");
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.alternates, vec![PeerAddress::new("192.168.1.40:38471", lan)]);

            // The peer paired with us over the LAN: our host:port sits in its
            // subdomain field, so the first notice (old = "afs") mismatches.
            let mut receiver = PeerStore::default();
            let f = trusted(&mut receiver, &me, "192.168.1.40:38471", lan);
            let rcv = LocalIdentity { fingerprint: fp(&peer), address: PeerAddress::default() };
            let res = drain_with(&me, &store, t0, |_, b| deliver_to(&mut receiver, &rcv, b, t0)).expect("drain");
            assert!(matches!(&res[0].1, DeliveryOutcome::Failed { reason, .. } if reason == "address_mismatch"), "{res:?}");
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.status, NoticeStatus::Pending, "retried with the other spelling");
            assert_eq!(row.peer_known, PeerAddress::new("192.168.1.40:38471", lan));

            let res = drain_with(&me, &store, t0, |_, b| deliver_to(&mut receiver, &rcv, b, t0)).expect("drain");
            assert_eq!(res[0].1, DeliveryOutcome::Delivered, "{res:?}");
            assert_eq!(receiver.get(&f).expect("me").subdomain, "rig1-mac");
            assert_eq!(rows().expect("rows").into_values().next().expect("row").status, NoticeStatus::Delivered);
        });
    }

    #[test]
    fn a_mismatch_with_no_spelling_left_fails_with_a_re_pair_hint() {
        with_temp_home(|| {
            let me = keypair();
            let peer = keypair();
            let store = peers_with(&[(&peer, "p")]);
            let t0 = Utc::now();
            observe_and_issue(&PeerAddress::new("afs", ""), &store, t0).expect("baseline");
            observe_and_issue(&PeerAddress::new("rig1-mac", ""), &store, t0).expect("issue");
            // The peer pinned us under a name we never announced.
            let mut receiver = PeerStore::default();
            trusted(&mut receiver, &me, "someone-else", "");
            let rcv = LocalIdentity { fingerprint: fp(&peer), address: PeerAddress::default() };
            drain_with(&me, &store, t0, |_, b| deliver_to(&mut receiver, &rcv, b, t0)).expect("drain");
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.status, NoticeStatus::Failed);
            assert_eq!(row.failed_reason.as_deref(), Some("address_mismatch"));
            assert!(row.last_error.as_deref().is_some_and(|e| e.contains("pair again")), "{row:?}");
        });
    }

    #[test]
    fn an_earlier_announced_address_is_an_alternate() {
        with_temp_home(|| {
            let store = peers_with(&[(&keypair(), "p")]);
            let t0 = Utc::now();
            observe_and_issue(&PeerAddress::new("a", ""), &store, t0).expect("baseline");
            observe_and_issue(&PeerAddress::new("b", ""), &store, t0).expect("a->b");
            // Delivered: the peer knows b. Then b -> c: a is an alternate.
            let fp0 = rows().expect("rows").into_keys().next().expect("fp");
            record_outcome(&fp0, rows().expect("r")[&fp0].seq, &PeerAddress::new("b", ""), &DeliveryOutcome::Delivered, t0)
                .expect("record");
            observe_and_issue(&PeerAddress::new("c", ""), &store, t0).expect("b->c");
            let row = rows().expect("rows").into_values().next().expect("row");
            assert_eq!(row.peer_known, PeerAddress::new("b", ""));
            assert_eq!(row.alternates, vec![PeerAddress::new("a", "")]);
        });
    }

    #[test]
    fn a_bad_address_from_an_older_peer_is_retried() {
        let body = r#"{"error":"the new address is not acceptable","code":"bad_address"}"#;
        assert!(matches!(classify(&SendResult::Http(400, body.to_string())), DeliveryOutcome::Retry(_)));
        let other = r#"{"error":"x","code":"address_conflict"}"#;
        assert!(matches!(classify(&SendResult::Http(409, other.to_string())), DeliveryOutcome::Failed { .. }));
    }

    #[test]
    fn classify_maps_statuses() {
        assert_eq!(classify(&SendResult::Http(200, String::new())), DeliveryOutcome::Delivered);
        assert_eq!(
            classify(&SendResult::Http(409, r#"{"error":"x","code":"replay"}"#.into())),
            DeliveryOutcome::Delivered
        );
        assert!(matches!(
            classify(&SendResult::Http(409, r#"{"error":"x","code":"address_mismatch"}"#.into())),
            DeliveryOutcome::Failed { reason, .. } if reason == "address_mismatch"
        ));
        assert!(matches!(classify(&SendResult::Http(403, String::new())), DeliveryOutcome::Failed { .. }));
        assert!(matches!(classify(&SendResult::Http(503, String::new())), DeliveryOutcome::Retry(_)));
        assert!(matches!(classify(&SendResult::Http(429, String::new())), DeliveryOutcome::Retry(_)));
        assert!(matches!(classify(&SendResult::Transport("x".into())), DeliveryOutcome::Retry(_)));
    }

    /// A K5 box that took over a K2 install keeps its k2.dev names, and its
    /// peers K2 saved by bare label: a K2 peer's notice (bare labels, as
    /// every sender sends) moves the stored `rosita`, and a stored full
    /// `rosita.k2.dev` is the same address; a `<label>.k2.dev` subdomain is
    /// a Connect name there; a `<label>.k5.dev` one is our other zone, a
    /// move a peer may announce (0.47.6), never a name outside our zones.
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn brand_rule_a_notice_moves_a_bare_label_peer_on_a_box_that_kept_k2_dev() {
        if !crate::brand::IS_OURS {
            return; // a brand that isn't ours never takes a k2.dev list as its own
        }
        // The dial host below asks whether air-gap is on.
        let _lock = crate::themes::HOME_LOCK.lock();
        let _airgap = crate::test_env::EnvVar::set(crate::airgap::ENV_VAR, "0");
        crate::airgap::set_setting_enabled(false);
        let _k2 = crate::federation::dial::hold_k2_dev_names_for_test();
        for stored in ["rosita", "rosita.k2.dev", "ROSITA.k2.dev"] {
            for (old, new, saved) in
                [("rosita", "rosita2", "rosita2"), ("rosita.k2.dev", "rosita2.k2.dev", "rosita2.k2.dev")]
            {
                let k = keypair();
                let mut store = PeerStore::default();
                let f = trusted(&mut store, &k, stored, "");
                let s = sign(&notice(&k, (old, ""), (new, ""), 3, Utc::now()), &k).expect("sign");
                let a = apply(&mut store, &body(&s), &local(), Utc::now())
                    .unwrap_or_else(|e| panic!("stored {stored}, {old} -> {new}: {e}"));
                assert_eq!(a.changed, vec!["subdomain"], "stored {stored}, {old} -> {new}");
                let p = store.get(&f).expect("peer");
                assert_eq!(p.subdomain, saved);
                let host = crate::federation::dial::peer_address_host(&p.subdomain, &p.base_url);
                assert_eq!(host, "rosita2.k2.dev", "agent::rosita2.k2.dev after the move");
            }
        }
        let (mut store, f, b) = moved_to("afs2.k5.dev", "");
        apply(&mut store, &b, &local(), Utc::now()).expect("our other zone");
        assert_eq!(store.get(&f).expect("peer").subdomain, "afs2.k5.dev");
        let (mut store, f, b) = moved_to("afs2.example.com", "");
        let before = store.get(&f).expect("peer").clone();
        let err = apply(&mut store, &b, &local(), Utc::now()).expect_err("not a zone of ours");
        assert!(matches!(err, NoticeError::BadAddress(_)), "{err:?}");
        assert_eq!(store.get(&f).expect("peer"), &before);
        // A K2-saved peer can't move onto this box's own label either.
        let k = keypair();
        let mut store = PeerStore::default();
        trusted(&mut store, &k, "rosita", "");
        let me = LocalIdentity { fingerprint: LOCAL_FP.to_string(), address: PeerAddress::new("zephyr", "") };
        let s = sign(&notice(&k, ("rosita", ""), ("zephyr.k2.dev", ""), 4, Utc::now()), &k).expect("sign");
        let err = apply(&mut store, &body(&s), &me, Utc::now()).expect_err("this server's own address");
        assert!(matches!(err, NoticeError::AddressConflict(_)), "{err:?}");
    }

    /// D3, the receiver: peer B moves its names from k2.dev to k5.dev while
    /// this box is still on k2.dev. B saved as the bare `b`, or as
    /// `b.k2.dev`, takes `b.k5.dev` from B's signed notice (old in full,
    /// as a 0.47.6 sender says it); the dial host follows. A peer saved by
    /// its public URL (`https://b.k2.dev` in base_url) follows too. A notice
    /// that claims another server's label in our other zone is a conflict.
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn a_peer_s_move_to_our_other_zone_reaches_this_box() {
        if !crate::brand::IS_OURS {
            return;
        }
        let _lock = crate::themes::HOME_LOCK.lock();
        let _airgap = crate::test_env::EnvVar::set(crate::airgap::ENV_VAR, "0");
        crate::airgap::set_setting_enabled(false);
        let _k2 = crate::federation::dial::hold_k2_dev_names_for_test();
        for stored in ["b", "b.k2.dev", "B.K2.DEV"] {
            let k = keypair();
            let mut store = PeerStore::default();
            let f = trusted(&mut store, &k, stored, "");
            let s = sign(&notice(&k, ("b.k2.dev", ""), ("b.k5.dev", ""), 5, Utc::now()), &k).expect("sign");
            let a = apply(&mut store, &body(&s), &local(), Utc::now()).unwrap_or_else(|e| panic!("stored {stored}: {e}"));
            assert_eq!(a.changed, vec!["subdomain"], "stored {stored}");
            let p = store.get(&f).expect("peer");
            assert_eq!(p.subdomain, "b.k5.dev");
            assert_eq!(crate::federation::dial::peer_address_host(&p.subdomain, &p.base_url), "b.k5.dev");
        }
        // Saved by its public URL: the URL follows the name, its port kept.
        for (base, want) in [("https://b.k2.dev", "https://b.k5.dev"), ("https://b.k2.dev:8443", "https://b.k5.dev:8443")] {
            let k = keypair();
            let mut store = PeerStore::default();
            let f = trusted(&mut store, &k, "", base);
            let s = sign(&notice(&k, ("b.k2.dev", ""), ("b.k5.dev", ""), 6, Utc::now()), &k).expect("sign");
            let a = apply(&mut store, &body(&s), &local(), Utc::now()).expect("apply");
            assert_eq!(a.changed, vec!["base_url"]);
            assert_eq!(store.get(&f).expect("peer").base_url, want);
        }
        // A LAN door is not the name: it stays.
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "b", "http://192.168.1.5:38471");
        let s = sign(&notice(&k, ("b.k2.dev", ""), ("b.k5.dev", ""), 7, Utc::now()), &k).expect("sign");
        apply(&mut store, &body(&s), &local(), Utc::now()).expect("apply");
        assert_eq!(store.get(&f).expect("peer").base_url, "http://192.168.1.5:38471");
        // Another server's label, in either zone, is taken.
        let k = keypair();
        let mut store = PeerStore::default();
        trusted(&mut store, &k, "b", "");
        trusted(&mut store, &keypair(), "c", "");
        let s = sign(&notice(&k, ("b.k2.dev", ""), ("c.k5.dev", ""), 8, Utc::now()), &k).expect("sign");
        assert!(matches!(apply(&mut store, &body(&s), &local(), Utc::now()), Err(NoticeError::AddressConflict(_))));
    }

    /// D3, the sender: the address is the box's full name. A bare label
    /// announced before 0.47.6 is the same address as its full name in the
    /// box's zone (no notice), kept in full; then the box's move to k5.dev
    /// is a change, issued to every trusted peer.
    #[test]
    fn a_move_of_this_box_s_zone_is_announced_in_full() {
        if !crate::brand::IS_OURS {
            return;
        }
        let _k2 = crate::federation::dial::hold_k2_dev_names_for_test();
        with_temp_home(|| {
            let a = keypair();
            let store = peers_with(&[(&a, "pa")]);
            let now = Utc::now();
            assert!(matches!(observe_and_issue(&PeerAddress::new("zephyr", ""), &store, now).expect("obs"), IssueOutcome::Baseline(_)));
            assert_eq!(observe_and_issue(&PeerAddress::new("zephyr.k2.dev", ""), &store, now).expect("obs"), IssueOutcome::Unchanged);
            match observe_and_issue(&PeerAddress::new("zephyr.k5.dev", ""), &store, now).expect("obs") {
                IssueOutcome::Issued { address, peers, .. } => {
                    assert_eq!(address.subdomain, "zephyr.k5.dev");
                    assert_eq!(peers.len(), 1);
                }
                other => panic!("the move must be announced: {other:?}"),
            }
            let row = rows().expect("rows").into_values().next().expect("a row");
            assert_eq!(row.peer_known.subdomain, "zephyr.k2.dev", "the old name in full, as the peer stores it");
        });
    }

    /// The receiver's rule for a subdomain: a Connect label, or one under a
    /// zone a box may be named under; nothing else.
    #[test]
    fn a_connect_name_is_a_label_or_a_label_in_a_box_zone() {
        // A fixed day before k2.dev's trust ends, never today's clock.
        let _clock = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, (crate::hosts::K2_DEV_TRUST_ENDS_UNIX - 1).to_string());
        assert!(valid_connect_subdomain("rosita"));
        assert!(valid_connect_subdomain(&format!("rosita{}", crate::hosts::ZONE_SUFFIX)));
        for z in crate::hosts::BOX_NAME_ZONE_SUFFIXES {
            assert!(valid_connect_subdomain(&format!("rosita{z}")), "{z}");
        }
        if crate::brand::IS_OURS {
            assert!(valid_connect_subdomain("rosita.k2.dev") && valid_connect_subdomain("ROSITA.K5.DEV"));
        }
        for bad in ["rosita.example.com", "a.b.k5.dev", "http://rosita.k5.dev", "rosita.k5.dev:443", "", "-x"] {
            assert!(!valid_connect_subdomain(bad), "{bad}");
        }
        if crate::brand::IS_OURS {
            let _now = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, crate::hosts::K2_DEV_TRUST_ENDS_UNIX.to_string());
            assert!(!valid_connect_subdomain("rosita.k2.dev"), "no move onto k2.dev after its trust ends");
            assert!(valid_connect_subdomain("rosita.k5.dev") && valid_connect_subdomain("rosita"));
        }
    }

    /// A base URL that follows a name move must be no one else's: another
    /// pinned peer's URL, or this server's own, is a conflict and nothing
    /// changes.
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn a_followed_base_url_is_refused_when_another_holds_it() {
        if !crate::brand::IS_OURS {
            return;
        }
        let _k2 = crate::federation::dial::hold_k2_dev_names_for_test();
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "", "https://b.k2.dev");
        trusted(&mut store, &keypair(), "", "https://b.k5.dev");
        let s = sign(&notice(&k, ("b.k2.dev", ""), ("b.k5.dev", ""), 9, Utc::now()), &k).expect("sign");
        assert!(matches!(apply(&mut store, &body(&s), &local(), Utc::now()), Err(NoticeError::AddressConflict(_))));
        assert_eq!(store.get(&f).expect("peer").base_url, "https://b.k2.dev");
        // This server's own base URL.
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "", "https://b.k2.dev");
        let me = LocalIdentity { fingerprint: LOCAL_FP.to_string(), address: PeerAddress::new("", "https://b.k5.dev") };
        let s = sign(&notice(&k, ("b.k2.dev", ""), ("b.k5.dev", ""), 10, Utc::now()), &k).expect("sign");
        assert!(matches!(apply(&mut store, &body(&s), &me, Utc::now()), Err(NoticeError::AddressConflict(_))));
        assert_eq!(store.get(&f).expect("peer").base_url, "https://b.k2.dev");
    }

    /// After k2.dev's trust ends no notice leaves a peer dialing k2.dev: a
    /// sent base URL under k2.dev is refused and the peer keeps its
    /// address; the effective destination stays where it was.
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn no_base_url_under_k2_dev_after_its_trust_ends() {
        if !crate::brand::IS_OURS {
            return;
        }
        let _lock = crate::themes::HOME_LOCK.lock();
        let _airgap = crate::test_env::EnvVar::set(crate::airgap::ENV_VAR, "0");
        crate::airgap::set_setting_enabled(false);
        let _now = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, crate::hosts::K2_DEV_TRUST_ENDS_UNIX.to_string());
        for new_base in ["https://b.k2.dev", "https://B.K2.DEV:8443", "http://x.b.k2.dev:38471"] {
            let k = keypair();
            let mut store = PeerStore::default();
            let f = trusted(&mut store, &k, "", "https://b.k5.dev");
            let s = sign(&notice(&k, ("", "https://b.k5.dev"), ("", new_base), 11, Utc::now()), &k).expect("sign");
            let err = apply(&mut store, &body(&s), &local(), Utc::now()).expect_err(new_base);
            assert!(matches!(err, NoticeError::BadAddress(_)), "{new_base}: {err:?}");
            let p = store.get(&f).expect("peer");
            assert_eq!(super::super::dial::resolve_peer_base_url(&p.subdomain, &p.base_url), "https://b.k5.dev", "{new_base}");
        }
        // Before the end, as today.
        let _before = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, (crate::hosts::K2_DEV_TRUST_ENDS_UNIX - 1).to_string());
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "", "https://b.k5.dev");
        let s = sign(&notice(&k, ("", "https://b.k5.dev"), ("", "https://b.k2.dev"), 12, Utc::now()), &k).expect("sign");
        apply(&mut store, &body(&s), &local(), Utc::now()).expect("before the end");
        assert_eq!(store.get(&f).expect("peer").base_url, "https://b.k2.dev");
    }

    /// A base URL with its scheme's default port is the same address as
    /// without it, so a conflict can't hide behind `:443`.
    #[test]
    fn a_default_port_is_the_same_base() {
        assert!(same_base("https://b.k5.dev:443", "https://b.k5.dev"));
        assert!(same_base("http://192.168.1.5:80/", "http://192.168.1.5"));
        assert!(same_base("HTTPS://B.K5.DEV", "https://b.k5.dev/"));
        assert!(!same_base("https://b.k5.dev:8443", "https://b.k5.dev"));
        assert!(!same_base("http://b.k5.dev:443", "http://b.k5.dev"), "443 is not http's default");
        assert!(!same_base("https://b.k5.dev", "http://b.k5.dev"));
        // The conflict check sees it: another peer's https://h:443 holds https://h.
        let (mut store, f, b) = moved_to("afs", "http://192.168.1.50");
        trusted(&mut store, &keypair(), "zed", "http://192.168.1.50:80");
        assert!(matches!(apply(&mut store, &b, &local(), Utc::now()), Err(NoticeError::AddressConflict(_))));
        assert_eq!(store.get(&f).expect("peer").base_url, "http://192.168.1.5:38471");
    }

    /// After k2.dev's trust ends a bare label that would be dialed under
    /// k2.dev here (this box's labels are still k2.dev's) is refused: the
    /// stored address and the seq stay. A move away from k2.dev is still
    /// taken.
    #[cfg(not(feature = "airgap"))]
    #[test]
    fn a_bare_label_that_expands_under_k2_dev_is_refused_after_its_trust_ends() {
        if !crate::brand::IS_OURS {
            return;
        }
        let _lock = crate::themes::HOME_LOCK.lock();
        let _airgap = crate::test_env::EnvVar::set(crate::airgap::ENV_VAR, "0");
        crate::airgap::set_setting_enabled(false);
        let _k2 = crate::federation::dial::hold_k2_dev_names_for_test();
        let _now = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, crate::hosts::K2_DEV_TRUST_ENDS_UNIX.to_string());
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "b.k5.dev", "");
        let before = store.get(&f).expect("peer").clone();
        let s = sign(&notice(&k, ("b.k5.dev", ""), ("b", ""), 13, Utc::now()), &k).expect("sign");
        let err = apply(&mut store, &body(&s), &local(), Utc::now()).expect_err("b expands under k2.dev");
        assert!(matches!(err, NoticeError::BadAddress(_)), "{err:?}");
        let after = store.get(&f).expect("peer");
        assert_eq!((after.subdomain.as_str(), after.address_seq), (before.subdomain.as_str(), before.address_seq));
        assert_eq!(super::super::dial::resolve_peer_base_url(&after.subdomain, &after.base_url), "https://b.k5.dev");
        // Away from k2.dev: a peer saved as bare `c` (c.k2.dev here) moves to c.k5.dev.
        let k = keypair();
        let mut store = PeerStore::default();
        let f = trusted(&mut store, &k, "c", "");
        let s = sign(&notice(&k, ("c", ""), ("c.k5.dev", ""), 14, Utc::now()), &k).expect("sign");
        apply(&mut store, &body(&s), &local(), Utc::now()).expect("a move away from k2.dev");
        let p = store.get(&f).expect("peer");
        assert_eq!((p.subdomain.as_str(), p.address_seq), ("c.k5.dev", 14));
    }
}
