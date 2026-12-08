//! The successor signal: K5 ships as a NEW app (a new
//! bundle id, a separate download), not an in-place update of K2. A K2
//! release says so in its update manifests (`latest.json` for the app,
//! `daemon-latest.json` for the app's bundled daemon) with an optional
//! top-level block. The shape is K2 Onboarding's (2026-11-17), who owns the
//! words and the flow; K2's copy never bakes in a product name:
//!
//! ```json
//! "successor": {
//!   "name": "K5",
//!   "version": "0.47.0",
//!   "bundleId": "dev.k5.app",
//!   "whyUrl": "https://k5.dev/k2-to-k5",
//!   "notBefore": 1795000000,
//!   "minFrom": "0.46.20",
//!   "minReceiver": "0.47.0",
//!   "platforms": {
//!     "darwin-aarch64": { "url": "https://github.com/Alakazam-211/K5/releases/download/v0.47.0/K5.dmg",
//!                         "signature": "<base64 of the U2 minisig of that file>" }
//!   },
//!   "k2_signatures": { "<U2 key id>": "<base64 of the block's minisig>" }
//! }
//! ```
//!
//! `notBefore` (unix seconds, staged rollout), `minFrom` and `minReceiver`
//! are optional. A target with no `platforms` entry has no successor on that
//! OS yet. There is no free text for people and no "required" flag: the move
//! is never forced.
//!
//! - `minFrom` (`x.y.z`): builds below it ignore the block. The release
//!   script writes the bridge, 0.46.20, the first K2 that can hand over
//!   (`brand/k2-bridge-version.txt`; PRD handover v2 4.1).
//! - `minReceiver` (a SemVer version, `0.47.2` or `0.47.0-rc.3`): the
//!   lowest K5 handover helper `CFBundleVersion` this K2 serves. A daemon
//!   that verified the block raises its stored floor to it and never lowers
//!   it (`k2_client::k5_bridge::version::accept_min_receiver`), so a
//!   replayed older block changes nothing.
//!
//! **Two signatures, both with the update keys ([`crate::UPDATER_KEYS`]).**
//! - `platforms.<target>.signature` covers the new app's download, the same
//!   scheme as an app update (`file:<the URL's file name>`, `version:<the
//!   successor's version>`); [`verify_successor_download`] checks it before
//!   the bridge opens the file.
//! - `k2_signatures` covers the block itself. Neither manifest is signed as
//!   a whole (the update keys sign only the payloads, the app bundle and the
//!   daemon binary), so without this anyone who could serve or alter a
//!   manifest could point every K2 at a fake "What's changing" page or a
//!   fake download. Trusted comment `file:k2-successor.json` and
//!   `version:<the manifest's version>`.
//!
//! **What the block signature covers.** The canonical JSON of the block
//! without `k2_signatures`: keys sorted, no whitespace, every character
//! outside printable ASCII escaped (`\uXXXX`, lowercase hex, UTF-16
//! surrogate pairs), integers only. Byte for byte Python's
//! `json.dumps(block, sort_keys=True, separators=(",", ":"),
//! ensure_ascii=True)`, which `scripts/successor-block.py` uses to make the
//! file release.sh signs. Every key is signed, known or not, so fields
//! Onboarding adds later are covered too, and this version ignores the
//! ones it doesn't know after the check.
//!
//! **What a verifier refuses.** An unsigned or wrongly signed block, a
//! signature for another file or version, a missing `name`, `version`,
//! `bundleId`, `whyUrl` or `platforms`, and any URL that isn't https on an
//! allow-listed host ([`SUCCESSOR_URL_ALLOW`]). Old K2s (0.46.15 and older)
//! don't know the field: their manifest parsers ignore unknown keys, so
//! they keep updating as before.

use std::collections::BTreeMap;

use base64::Engine as _;
use serde_json::{Map, Value};

use crate::{verify_updater_sig_with, version_older_than, TrustedKey, Verified, UPDATER_KEYS};

/// The `file:` a successor block signature names.
pub const SUCCESSOR_ASSET: &str = "k2-successor.json";

/// Where a successor URL (`whyUrl`, every `platforms.*.url`) may point:
/// `host` (that exact host, any path) or `host/path/` (that host, paths
/// under that prefix). Exact hosts only, never subdomains: `*.k2.dev` and
/// `*.k5.dev` include customers' servers and Apps. `k5.dev` is the public
/// site the K2 → K5 plan names. Keep `scripts/successor-block.py` and
/// `scripts/k2sign/k2sign.py` equal (a test reads both).
pub const SUCCESSOR_URL_ALLOW: &[&str] = &["github.com/Alakazam-211/", "k2.dev", "k5.dev"];

/// Longest values a verifier accepts (characters).
const MAX_NAME: usize = 64;
const MAX_URL: usize = 2048;
const MAX_SIG: usize = 4096;
const MAX_PLATFORMS: usize = 16;
/// The whole signed block, canonical bytes.
const MAX_BLOCK: usize = 32 * 1024;

/// One OS's download of the new app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuccessorPlatform {
    /// https, allow-listed.
    pub url: String,
    /// The update key's minisig of the file (base64-wrapped, as in a Tauri
    /// platforms block). Checked by [`verify_successor_download`].
    pub signature: String,
}

/// A verified successor block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Successor {
    /// The product that replaces this one (`K5`).
    pub name: String,
    /// Its version (`x.y.z`).
    pub version: String,
    /// The new app's bundle id (to tell it is installed).
    pub bundle_id: String,
    /// "What's changing" (https, allow-listed).
    pub why_url: String,
    /// Not offered before this unix time (staged rollout).
    pub not_before: Option<i64>,
    /// Builds below this version ignore the block.
    pub min_from: Option<String>,
    /// The lowest K5 handover helper version this K2 serves (a SemVer
    /// version; the daemon keeps the highest it has seen).
    pub min_receiver: Option<String>,
    /// Per target (`darwin-aarch64`, `windows-x86_64`, `linux-x86_64`, …).
    pub platforms: BTreeMap<String, SuccessorPlatform>,
    /// Every signed field as published (known and unknown), without
    /// `k2_signatures`.
    pub fields: Map<String, Value>,
    /// The update key that signed the block.
    pub key_id: String,
}

/// Why a verified successor is or isn't offered here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuccessorOffer {
    Offered,
    /// No `platforms` entry for this target: no successor on this OS yet.
    NoPlatform,
    /// Before `notBefore`.
    NotYet,
    /// The running build is below `minFrom`.
    BelowMinFrom,
}

impl SuccessorOffer {
    pub fn offered(self) -> bool {
        self == SuccessorOffer::Offered
    }
    /// A short code for logs and routes.
    pub fn code(self) -> &'static str {
        match self {
            SuccessorOffer::Offered => "offered",
            SuccessorOffer::NoPlatform => "no_platform",
            SuccessorOffer::NotYet => "not_yet",
            SuccessorOffer::BelowMinFrom => "below_min_from",
        }
    }
}

impl Successor {
    /// Is it offered to a `target` build at `running_version`, at unix time
    /// `now`? (Platform entry, `notBefore`, `minFrom`.)
    pub fn offer(&self, target: &str, running_version: &str, now: i64) -> SuccessorOffer {
        if !self.platforms.contains_key(target) {
            return SuccessorOffer::NoPlatform;
        }
        if self.not_before.is_some_and(|t| now < t) {
            return SuccessorOffer::NotYet;
        }
        if self.min_from.as_deref().is_some_and(|m| version_older_than(running_version, m)) {
            return SuccessorOffer::BelowMinFrom;
        }
        SuccessorOffer::Offered
    }

    /// The signed fields as published, plus `verifiedBy` (the key id).
    pub fn to_json(&self) -> Value {
        let mut m = self.fields.clone();
        m.insert("verifiedBy".into(), Value::String(self.key_id.clone()));
        Value::Object(m)
    }
}

/// The Tauri updater target of this build (`darwin-aarch64`,
/// `windows-x86_64`, `linux-x86_64`, …): the `platforms` key it reads.
pub fn this_target() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// The outcome of checking a manifest's successor block.
///
/// `Verified` is much bigger than the other two (clippy's
/// `large_enum_variant`). Kept unboxed on purpose: one value per update
/// check, never stored in bulk, and boxing it would change the match in
/// every reader (the daemon's successor route, the app's updater and K5
/// download) for no gain.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuccessorCheck {
    /// No `successor` key: behave exactly as before.
    Absent,
    /// Signed by a trusted key and well formed (whether it is offered here
    /// is [`Successor::offer`]).
    Verified(Successor),
    /// Present but refused (the reason, for the log). Show nothing.
    Refused(String),
}

impl SuccessorCheck {
    pub fn verified(&self) -> Option<&Successor> {
        match self {
            SuccessorCheck::Verified(s) => Some(s),
            _ => None,
        }
    }
}

/// Check `manifest`'s successor block with [`UPDATER_KEYS`] and
/// [`SUCCESSOR_URL_ALLOW`].
pub fn check_successor(manifest: &Value) -> SuccessorCheck {
    check_successor_with(UPDATER_KEYS, manifest, SUCCESSOR_URL_ALLOW)
}

/// [`check_successor`] with an explicit key list and allow-list (tests).
pub fn check_successor_with(keys: &[TrustedKey], manifest: &Value, allow: &[&str]) -> SuccessorCheck {
    let Some(block) = manifest.get("successor") else {
        return SuccessorCheck::Absent;
    };
    let Some(version) = manifest.get("version").and_then(|v| v.as_str()).filter(|v| !v.is_empty()) else {
        return SuccessorCheck::Refused("the manifest has no version for the successor signature to name".into());
    };
    match verify_successor_block_with(keys, block, version, allow) {
        Ok(s) => SuccessorCheck::Verified(s),
        Err(e) => SuccessorCheck::Refused(e),
    }
}

/// Verify a successor block on its own, as published in a manifest whose
/// `version` is `manifest_version` (a status file re-checks a stored block
/// this way).
pub fn verify_successor_block_with(
    keys: &[TrustedKey],
    block: &Value,
    manifest_version: &str,
    allow: &[&str],
) -> Result<Successor, String> {
    let obj = block.as_object().ok_or("successor is not an object")?;
    let sigs = obj
        .get("k2_signatures")
        .and_then(|s| s.as_object())
        .ok_or("successor has no k2_signatures: an unsigned successor is never shown")?;
    let signed = successor_canonical_bytes(block)?;
    if keys.is_empty() {
        return Err("this build trusts no update key yet; refusing".into());
    }
    let mut verified: Option<Verified> = None;
    for k in keys {
        let Some(s) = sigs.get(k.key_id).and_then(|v| v.as_str()) else { continue };
        let text = base64::engine::general_purpose::STANDARD
            .decode(s.split_whitespace().collect::<String>())
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(|| format!("successor k2_signatures[{}] is not base64 text", k.key_id))?;
        verified = Some(
            verify_updater_sig_with(&[*k], &signed, &text, SUCCESSOR_ASSET, manifest_version)
                .map_err(|e| format!("successor signature: {e}"))?,
        );
        break;
    }
    let v = verified.ok_or_else(|| {
        format!(
            "successor k2_signatures has no signature from a key this build trusts (has {:?})",
            sigs.keys().collect::<Vec<_>>()
        )
    })?;
    // Only now are the fields trustworthy; check their shape.
    let name = text_field(obj, "name", MAX_NAME, true)?.unwrap_or_default();
    let version = text_field(obj, "version", MAX_NAME, true)?.unwrap_or_default();
    if !is_plain_version(&version) {
        return Err(format!("successor version {version:?} is not x.y.z"));
    }
    let bundle_id = text_field(obj, "bundleId", MAX_NAME * 2, true)?.unwrap_or_default();
    if !bundle_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') || !bundle_id.contains('.') {
        return Err(format!("successor bundleId {bundle_id:?} is not a reverse-DNS id"));
    }
    let why_url = text_field(obj, "whyUrl", MAX_URL, true)?.unwrap_or_default();
    successor_url_allowed(&why_url, allow)?;
    let min_from = text_field(obj, "minFrom", MAX_NAME, false)?;
    if let Some(m) = &min_from {
        if !is_plain_version(m) {
            return Err(format!("successor minFrom {m:?} is not x.y.z"));
        }
    }
    let min_receiver = text_field(obj, "minReceiver", MAX_NAME, false)?;
    if let Some(m) = &min_receiver {
        if !is_semver(m) {
            return Err(format!("successor minReceiver {m:?} is not a version (x.y.z, an optional -pre-release, an optional +build)"));
        }
    }
    let not_before = match obj.get("notBefore") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(n.as_i64().filter(|t| *t >= 0).ok_or("successor notBefore is not unix seconds")?),
        Some(_) => return Err("successor notBefore is not unix seconds".into()),
    };
    let plats = obj
        .get("platforms")
        .and_then(|p| p.as_object())
        .ok_or("successor has no platforms object")?;
    if plats.len() > MAX_PLATFORMS {
        return Err(format!("successor lists more than {MAX_PLATFORMS} platforms"));
    }
    let mut platforms = BTreeMap::new();
    for (target, entry) in plats {
        if target.is_empty()
            || !target.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(format!("successor platform {target:?} is not a target name"));
        }
        let e = entry.as_object().ok_or_else(|| format!("successor platforms.{target} is not an object"))?;
        let url = text_field(e, "url", MAX_URL, true)
            .map_err(|m| format!("platforms.{target}: {m}"))?
            .unwrap_or_default();
        successor_url_allowed(&url, allow).map_err(|m| format!("platforms.{target}: {m}"))?;
        if crate::url_asset_name(&url).is_none() {
            return Err(format!("platforms.{target}: the url names no file"));
        }
        let signature = text_field(e, "signature", MAX_SIG, true)
            .map_err(|m| format!("platforms.{target}: {m}"))?
            .unwrap_or_default();
        platforms.insert(target.clone(), SuccessorPlatform { url, signature });
    }
    let mut fields = obj.clone();
    fields.remove("k2_signatures");
    Ok(Successor {
        name,
        version,
        bundle_id,
        why_url,
        not_before,
        min_from,
        min_receiver,
        platforms,
        fields,
        key_id: v.key_id,
    })
}

fn text_field(o: &Map<String, Value>, name: &str, max: usize, required: bool) -> Result<Option<String>, String> {
    match o.get(name) {
        None if required => Err(format!("successor has no {name}")),
        None => Ok(None),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return if required { Err(format!("successor {name} is empty")) } else { Ok(None) };
            }
            if t.chars().count() > max {
                return Err(format!("successor {name} is longer than {max} characters"));
            }
            Ok(Some(t.to_string()))
        }
        Some(_) => Err(format!("successor {name} is not a string")),
    }
}

/// The bridge's check before it opens the new app's download: `data` is
/// `platforms.<target>`'s file, signed by a trusted update key, naming the
/// URL's file name and the successor's version.
pub fn verify_successor_download(successor: &Successor, target: &str, data: &[u8]) -> Result<Verified, String> {
    verify_successor_download_with(UPDATER_KEYS, successor, target, data)
}

/// [`verify_successor_download`] with an explicit key list.
pub fn verify_successor_download_with(
    keys: &[TrustedKey],
    successor: &Successor,
    target: &str,
    data: &[u8],
) -> Result<Verified, String> {
    let p = successor
        .platforms
        .get(target)
        .ok_or_else(|| format!("{} has no download for {target}", successor.name))?;
    let asset = crate::url_asset_name(&p.url).ok_or("the download URL names no file")?;
    verify_updater_sig_with(keys, data, &p.signature, asset, &successor.version)
}

fn is_plain_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// A SemVer 2.0 version, as `k2_client::k5_bridge::version` parses it: no
/// leading `v`, numbers without leading zeros, then an optional pre-release
/// and optional build metadata of dot-separated `[0-9A-Za-z-]` parts (a
/// numeric pre-release part has no leading zero either).
fn is_semver(v: &str) -> bool {
    fn number(s: &str) -> bool {
        !s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit()) && !(s.len() > 1 && s.starts_with('0'))
    }
    fn ident(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }
    let (rest, build) = match v.split_once('+') {
        Some((r, b)) => (r, Some(b)),
        None => (v, None),
    };
    if build.is_some_and(|b| !b.split('.').all(ident)) {
        return false;
    }
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (rest, None),
    };
    let nums: Vec<&str> = core.split('.').collect();
    if nums.len() != 3 || !nums.iter().all(|n| number(n)) {
        return false;
    }
    pre.is_none_or(|p| {
        p.split('.').all(|part| ident(part) && (!part.bytes().all(|b| b.is_ascii_digit()) || number(part)))
    })
}

/// The bytes a successor signature covers: the canonical JSON of the block
/// without `k2_signatures` (see the module docs).
pub fn successor_canonical_bytes(block: &Value) -> Result<Vec<u8>, String> {
    let mut obj = block.as_object().ok_or("successor is not an object")?.clone();
    obj.remove("k2_signatures");
    let s = canonical_json(&Value::Object(obj))?;
    if s.len() > MAX_BLOCK {
        return Err(format!("successor is larger than {MAX_BLOCK} bytes"));
    }
    Ok(s.into_bytes())
}

/// Python's `json.dumps(v, sort_keys=True, separators=(",", ":"),
/// ensure_ascii=True)`, refusing floats (their text differs between the
/// two languages).
pub fn canonical_json(v: &Value) -> Result<String, String> {
    let mut out = String::new();
    write_canonical(v, &mut out)?;
    Ok(out)
}

fn write_canonical(v: &Value, out: &mut String) -> Result<(), String> {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                out.push_str(&n.to_string());
            } else {
                return Err(format!("successor holds a non-integer number ({n}); only integers are signed"));
            }
        }
        Value::String(s) => write_canonical_str(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(x, out)?;
            }
            out.push(']');
        }
        Value::Object(m) => {
            // Python sorts str keys by code point; UTF-8 byte order is the
            // same order.
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical_str(k, out);
                out.push(':');
                write_canonical(&m[k.as_str()], out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

fn write_canonical_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// `url` is https on an allow-listed host (and path prefix), with no
/// user, port, odd characters or dot segments.
pub fn successor_url_allowed(url: &str, allow: &[&str]) -> Result<(), String> {
    let refuse = |why: &str| Err(format!("successor URL {url:?} refused: {why}"));
    let Some(rest) = url.strip_prefix("https://") else {
        return refuse("not an https URL");
    };
    if url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return refuse("it holds whitespace, control characters or a backslash");
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-') {
        return refuse("the host is empty or not a plain lowercase name (no user, no port)");
    }
    let path_only = path.split(['?', '#']).next().unwrap_or("");
    let lower = path_only.to_ascii_lowercase();
    if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        return refuse("encoded dots or slashes in the path");
    }
    if path_only.split('/').any(|seg| seg == "." || seg == "..") {
        return refuse("dot segments in the path");
    }
    for entry in allow {
        let (h, prefix) = match entry.find('/') {
            Some(i) => (&entry[..i], &entry[i..]),
            None => (*entry, ""),
        };
        if host == h && path_only.starts_with(prefix) {
            return Ok(());
        }
    }
    refuse(&format!("not on an allow-listed host ({})", allow.join(", ")))
}
