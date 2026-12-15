//! The cert broker for a zone other than k2.dev (multi-zone A3): CSR in,
//! chain out, one request per zone.
//!
//! The same `/cert` endpoints as the k2.dev path, in the same order
//! ([`super::cert_broker::broker_urls`], never hard-coded here), the same
//! tunnel bearer, a CSR from the same box key ([`super::zone_certs`]). The
//! k2.dev request is unchanged and never goes through here.
//!
//! **Request** (JSON): `csr`, `subdomain` (the label, as the k2.dev request
//! sends it), `token`, `names` (the zone's names, primary first, exactly the
//! CSR's SANs) and `namesVersion` (the list version the CSR was built from).
//! There is no zone field: the broker takes the zone from the SANs, which
//! are all in one zone. `names` is what selects the per-zone path; a
//! request without it is the k2.dev contract, which never goes through here.
//!
//! **Answers:**
//! - 200: `cert` (the full chain, leaf first, the k2.dev field's name),
//!   `names` (what it covers) and `namesVersion`. Never `missing`: if any
//!   name is refused, nothing is issued.
//! - 409 `names_refused`: nothing issued; `names` (what would issue),
//!   `missing` (`[{name, reason, retryAfter?}]`) and `namesVersion`. The box
//!   makes a fresh CSR from exactly `names`, with the same key, and asks once
//!   more, unless `names` leaves out the zone's own name (a wildcard alone is
//!   never requested) or a reason is outside the set.
//! - Anything else: the structured `{error, detail}` of the k2.dev path.
//! - Never a key: an answer that carries one, in any status, is refused and
//!   nothing is installed.
//!
//! **Our other platform zone** (k5.dev on a k2.dev box, or k2.dev on a
//! k5.dev one: `hosts::is_platform_zone`, not the box's own) never takes
//! this request: the broker refuses a platform zone here. It takes the
//! legacy pair request with `zone` set instead ([`request_platform_pair`]:
//! `{csr, subdomain, token, zone}`, the CSR exactly `<label>.<zone>` and
//! `*.<label>.<zone>`, no `names`), and its answer is the legacy one (200
//! `{cert}`, else `{error, detail}` with the broker's closed codes).
//! [`provision`] picks the path; [`request_zone`] refuses a platform zone
//! before anything is sent.
//!
//! Every attempt logs one line: the zone, the path, and what came of it
//! (the names issued, each name refused and why, or the error's code).
//!
//! **Reasons** (a closed set): retried after `retryAfter` are
//! `rate_limited` (3600), `pending_dns` (60) and `timeout` (30);
//! `challenge_failed` (300) is retried once, then left; `not_assigned`,
//! `zone_not_delegated`, `caa_forbidden` and `tier_required` are not
//! retried (until the names list changes). A reason outside the set stops
//! the zone the same way. Only a retried reason that somehow comes without
//! `retryAfter` waits the box's own 60 s.

use rcgen::KeyPair;
use serde_json::Value;

use super::cert_broker::{self, BrokerError};
use super::zone_certs::{self, Checked, ZoneCertError, ZoneTarget};

/// Why a name was not covered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    RateLimited,
    PendingDns,
    ChallengeFailed,
    Timeout,
    NotAssigned,
    ZoneNotDelegated,
    CaaForbidden,
    TierRequired,
    /// A reason outside the agreed set, kept by name; never retried.
    Other(String),
}

/// How a reason is retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// After `retryAfter` (or the box's backoff), every time.
    Always,
    /// Once after the backoff, then shown and left.
    Once,
    /// Not until the names list changes.
    Never,
}

impl Reason {
    pub fn parse(s: &str) -> Reason {
        match s {
            "rate_limited" => Reason::RateLimited,
            "pending_dns" => Reason::PendingDns,
            "challenge_failed" => Reason::ChallengeFailed,
            "timeout" => Reason::Timeout,
            "not_assigned" => Reason::NotAssigned,
            "zone_not_delegated" => Reason::ZoneNotDelegated,
            "caa_forbidden" => Reason::CaaForbidden,
            "tier_required" => Reason::TierRequired,
            other => Reason::Other(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Reason::RateLimited => "rate_limited",
            Reason::PendingDns => "pending_dns",
            Reason::ChallengeFailed => "challenge_failed",
            Reason::Timeout => "timeout",
            Reason::NotAssigned => "not_assigned",
            Reason::ZoneNotDelegated => "zone_not_delegated",
            Reason::CaaForbidden => "caa_forbidden",
            Reason::TierRequired => "tier_required",
            Reason::Other(s) => s,
        }
    }

    pub fn retry(&self) -> Retry {
        match self {
            Reason::RateLimited | Reason::PendingDns | Reason::Timeout => Retry::Always,
            Reason::ChallengeFailed => Retry::Once,
            _ => Retry::Never,
        }
    }
}

/// One name the broker did not cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub name: String,
    pub reason: Reason,
    /// Seconds to wait before asking again, when the broker said.
    pub retry_after: Option<u64>,
}

/// A chain the box took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issued {
    pub chain: String,
    pub checked: Checked,
    /// What was asked for in the request that was issued.
    pub asked: Vec<String>,
    /// The names not covered, from a 409 on the way or the 200 itself.
    pub missing: Vec<Missing>,
    /// The version the broker issued against, when it said.
    pub names_version: Option<u64>,
}

/// What one zone's request came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneOutcome {
    Issued(Issued),
    /// Nothing issued; why, per name.
    Refused(Vec<Missing>),
}

/// A zone request that failed outright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneBrokerError {
    /// The broker or the transport (the k2.dev path's typed errors).
    Broker(BrokerError),
    /// The chain or the box key (a key in the answer, a chain for another
    /// key, wrong names, out of date).
    Cert(ZoneCertError),
    /// An answer that is not the agreed shape.
    Protocol(String),
    /// The zone was sent to the wrong request: a platform zone to the
    /// label-zone request, or a label zone to the platform pair. Nothing
    /// was sent.
    WrongPath(String),
}

impl ZoneBrokerError {
    /// The code for the log line: the broker's own code (`bad_zone`,
    /// `zone_not_platform`, ...), the chain check's, or a local one.
    pub fn code(&self) -> String {
        match self {
            ZoneBrokerError::Broker(e) => e.code().to_string(),
            ZoneBrokerError::Cert(e) => e.code().to_string(),
            ZoneBrokerError::Protocol(_) => "protocol_error".to_string(),
            ZoneBrokerError::WrongPath(_) => "wrong_cert_path".to_string(),
        }
    }
}

impl std::fmt::Display for ZoneBrokerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZoneBrokerError::Broker(BrokerError::Unreachable(d)) => write!(
                f,
                "cert broker unreachable for a zone certificate ({}): {d}; the zone keeps what it serves and is asked again later",
                cert_broker::broker_url()
            ),
            ZoneBrokerError::Broker(e) => write!(f, "{e}"),
            ZoneBrokerError::Cert(e) => write!(f, "{e}"),
            ZoneBrokerError::Protocol(d) => write!(f, "cert broker protocol error: {d}"),
            ZoneBrokerError::WrongPath(d) => write!(f, "{d}; nothing was sent"),
        }
    }
}

/// The request body for one zone: `names` are the CSR's SANs, primary
/// first.
pub fn request_body(csr: &str, label: &str, token: &str, names: &[String], names_version: u64) -> String {
    serde_json::json!({
        "csr": csr,
        "subdomain": label,
        "token": token,
        "names": names,
        "namesVersion": names_version,
    })
    .to_string()
}

/// The 409 code for a per-zone request whose names were not all issuable.
pub const NAMES_REFUSED: &str = "names_refused";

/// One parsed answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Issued { chain: String, names: Vec<String>, names_version: Option<u64> },
    Conflict { names: Vec<String>, missing: Vec<Missing> },
}

/// JSON keys that would carry a key; any of them refuses the answer.
const KEY_FIELDS: &[&str] = &["key", "privateKey", "private_key", "keyPem", "key_pem"];

fn names_of(v: Option<&Value>, what: &str) -> Result<Vec<String>, ZoneBrokerError> {
    match v {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|n| {
                n.as_str()
                    .map(|s| s.trim().trim_end_matches('.').to_ascii_lowercase())
                    .ok_or_else(|| ZoneBrokerError::Protocol(format!("{what} holds a non-string")))
            })
            .collect(),
        Some(_) => Err(ZoneBrokerError::Protocol(format!("{what} is not a list"))),
    }
}

fn missing_of(v: Option<&Value>) -> Result<Vec<Missing>, ZoneBrokerError> {
    let list = match v {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(ZoneBrokerError::Protocol("missing is not a list".into())),
    };
    list.iter()
        .map(|m| {
            let name = m.get("name").and_then(Value::as_str);
            let reason = m.get("reason").and_then(Value::as_str);
            match (name, reason) {
                (Some(n), Some(r)) => Ok(Missing {
                    name: n.trim().trim_end_matches('.').to_ascii_lowercase(),
                    reason: Reason::parse(r),
                    retry_after: m.get("retryAfter").and_then(Value::as_u64),
                }),
                _ => Err(ZoneBrokerError::Protocol("a missing entry without name and reason".into())),
            }
        })
        .collect()
}

/// Read one answer. A private key anywhere in it, in any status, is
/// [`ZoneCertError::KeyInAnswer`].
pub fn parse_answer(status: u16, body: &str) -> Result<Answer, ZoneBrokerError> {
    if zone_certs::holds_private_key(body) {
        return Err(ZoneBrokerError::Cert(ZoneCertError::KeyInAnswer));
    }
    let v: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) if (200..300).contains(&status) || status == 409 => {
            return Err(ZoneBrokerError::Protocol(format!("HTTP {status} with a body that is not JSON")))
        }
        Err(_) => {
            return Err(ZoneBrokerError::Broker(BrokerError::Protocol(format!(
                "broker returned HTTP {status} with unparsable body"
            ))))
        }
    };
    if let Some(obj) = v.as_object() {
        if KEY_FIELDS.iter().any(|k| obj.contains_key(*k)) {
            return Err(ZoneBrokerError::Cert(ZoneCertError::KeyInAnswer));
        }
    }
    match status {
        200..=299 => {
            let chain = v
                .get("cert")
                .and_then(Value::as_str)
                .filter(|c| !c.trim().is_empty())
                .ok_or_else(|| ZoneBrokerError::Protocol("200 without a cert".into()))?;
            if !missing_of(v.get("missing"))?.is_empty() {
                return Err(ZoneBrokerError::Protocol("a 200 that names missing names".into()));
            }
            Ok(Answer::Issued {
                chain: chain.to_string(),
                names: names_of(v.get("names"), "names")?,
                names_version: v.get("namesVersion").and_then(Value::as_u64),
            })
        }
        409 if v.get("error").and_then(Value::as_str) == Some(NAMES_REFUSED) => Ok(Answer::Conflict {
            names: names_of(v.get("names"), "names")?,
            missing: missing_of(v.get("missing"))?,
        }),
        _ => {
            let code = v.get("error").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let detail = v.get("detail").and_then(Value::as_str).unwrap_or("").to_string();
            if code.is_empty() {
                return Err(ZoneBrokerError::Broker(BrokerError::Protocol(format!(
                    "broker returned HTTP {status} with no error code"
                ))));
            }
            Err(ZoneBrokerError::Broker(cert_broker::map_error_code(&code, detail)))
        }
    }
}

/// Ask for `target`'s certificate: CSR from `key`, POST through `post`,
/// one re-ask on a 409, every chain checked at `now_unix` before it is
/// returned. Nothing is installed here. `have`: the names of a chain
/// installed and not yet due for renewal; when a 409's issuable names are
/// exactly those, nothing more is asked (a fresh chain for the same names
/// would only spend the zone's issuance limit).
#[allow(clippy::too_many_arguments)]
pub fn request_zone(
    target: &ZoneTarget,
    label: &str,
    token: &str,
    names_version: u64,
    key: &KeyPair,
    now_unix: i64,
    have: Option<&[String]>,
    post: &mut dyn FnMut(&str) -> Result<(u16, String), BrokerError>,
) -> Result<ZoneOutcome, ZoneBrokerError> {
    if target.is_platform_pair() {
        return Err(ZoneBrokerError::WrongPath(format!(
            "{} is one of our platform zones: its certificate takes the platform pair request (zone set), never the label-zone request",
            target.zone
        )));
    }
    let mut asking = target.clone();
    let mut carried: Vec<Missing> = Vec::new();
    for round in 0..2 {
        let csr = zone_certs::csr_with(&asking, key).map_err(ZoneBrokerError::Cert)?;
        let body = request_body(&csr, label, token, &asking.names, names_version);
        let (status, text) = post(&body).map_err(ZoneBrokerError::Broker)?;
        match parse_answer(status, &text)? {
            Answer::Issued { chain, names, names_version: v } => {
                let as_set = |l: &[String]| l.iter().cloned().collect::<std::collections::BTreeSet<_>>();
                if !names.is_empty() && as_set(&names) != as_set(&asking.names) {
                    return Err(ZoneBrokerError::Protocol(format!(
                        "issued names {names:?} are not the names asked for {:?}",
                        asking.names
                    )));
                }
                let checked = zone_certs::check_chain(&asking, &chain, key, now_unix)
                    .map_err(ZoneBrokerError::Cert)?;
                return Ok(ZoneOutcome::Issued(Issued {
                    chain,
                    checked,
                    asked: asking.names,
                    missing: carried,
                    names_version: v,
                }));
            }
            Answer::Conflict { names, missing } => {
                let would: Vec<String> =
                    asking.names.iter().filter(|n| names.contains(n)).cloned().collect();
                if names.iter().any(|n| !asking.names.contains(n)) {
                    return Err(ZoneBrokerError::Protocol(format!(
                        "409 names {names:?} that were not asked for {:?}",
                        asking.names
                    )));
                }
                carried = missing;
                let outside = carried.iter().any(|m| matches!(m.reason, Reason::Other(_)));
                if round == 1 || outside || !would.contains(&asking.primary) {
                    return Ok(ZoneOutcome::Refused(carried));
                }
                if have.is_some_and(|h| same_names(h, &would)) {
                    return Ok(ZoneOutcome::Refused(carried));
                }
                if would == asking.names {
                    return Err(ZoneBrokerError::Protocol(
                        "409 that would issue every name asked for".into(),
                    ));
                }
                asking.names = would;
            }
        }
    }
    Ok(ZoneOutcome::Refused(carried))
}

/// Ask for a platform pair's certificate (`target` in one of our platform
/// zones other than the box's own): the legacy request with `zone` set,
/// `{csr, subdomain, token, zone}` ([`cert_broker::request_body`]), the
/// CSR from `key` with exactly `<label>.<zone>` and `*.<label>.<zone>`; no
/// `names`, no `namesVersion`, no re-ask. The chain is checked at
/// `now_unix` before it is returned; nothing is installed here.
pub fn request_platform_pair(
    target: &ZoneTarget,
    token: &str,
    key: &KeyPair,
    now_unix: i64,
    post: &mut dyn FnMut(&str) -> Result<(u16, String), BrokerError>,
) -> Result<ZoneOutcome, ZoneBrokerError> {
    let Some(zone) = target.broker_zone() else {
        return Err(ZoneBrokerError::WrongPath(format!(
            "{} is not one of our platform zones: its certificate takes the label-zone request",
            target.zone
        )));
    };
    let label = target
        .label()
        .ok_or_else(|| ZoneBrokerError::Cert(ZoneCertError::BadName(target.primary.clone())))?;
    let pair = vec![format!("{label}.{zone}"), format!("*.{label}.{zone}")];
    if target.names != pair {
        return Err(ZoneBrokerError::Protocol(format!(
            "a platform pair asks for exactly {pair:?}, not {:?}",
            target.names
        )));
    }
    let csr = zone_certs::csr_with(target, key).map_err(ZoneBrokerError::Cert)?;
    let body = cert_broker::request_body(&csr, label, token, Some(zone));
    let (status, text) = post(&body).map_err(ZoneBrokerError::Broker)?;
    match parse_answer(status, &text)? {
        Answer::Issued { chain, names, .. } => {
            if !names.is_empty() && !same_names(&names, &target.names) {
                return Err(ZoneBrokerError::Protocol(format!(
                    "issued names {names:?} are not the pair asked for {:?}",
                    target.names
                )));
            }
            let checked = zone_certs::check_chain(target, &chain, key, now_unix).map_err(ZoneBrokerError::Cert)?;
            Ok(ZoneOutcome::Issued(Issued {
                chain,
                checked,
                asked: target.names.clone(),
                missing: Vec::new(),
                names_version: None,
            }))
        }
        Answer::Conflict { .. } => Err(ZoneBrokerError::Protocol(
            "a 409 names_refused for a platform pair, which names no names".into(),
        )),
    }
}

/// The one line an attempt logs: the zone, the path, and the outcome or
/// the error's code. Never a key, a CSR or a token.
pub fn attempt_line(target: &ZoneTarget, result: &Result<ZoneOutcome, ZoneBrokerError>) -> String {
    let path = match target.broker_zone() {
        Some(z) => format!("platform pair, zone={z}"),
        None => "label zone".to_string(),
    };
    let what = match result {
        Ok(ZoneOutcome::Issued(i)) => {
            let mut w = format!("issued for {} (notAfter {})", i.asked.join(", "), i.checked.not_after);
            if !i.missing.is_empty() {
                w.push_str(&format!("; not covered: {}", missing_text(&i.missing)));
            }
            w
        }
        Ok(ZoneOutcome::Refused(m)) => format!("refused, nothing issued: {}", missing_text(m)),
        Err(e) => format!("failed ({}): {e}", e.code()),
    };
    format!("[tunnel/zone-certs] zone certificate for {} ({path}): {what}", target.zone)
}

fn missing_text(missing: &[Missing]) -> String {
    if missing.is_empty() {
        return "no reason given".to_string();
    }
    missing
        .iter()
        .map(|m| match m.retry_after {
            Some(s) => format!("{} {} (retryAfter {s}s)", m.name, m.reason.as_str()),
            None => format!("{} {}", m.name, m.reason.as_str()),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn same_names(a: &[String], b: &[String]) -> bool {
    let set = |l: &[String]| l.iter().cloned().collect::<std::collections::BTreeSet<_>>();
    set(a) == set(b)
}

/// The real transport: POST `body` to the broker list
/// ([`cert_broker::broker_urls`]) on a fresh thread (the blocking client
/// must not run inside a runtime), with the k2.dev path's client, timeout
/// and header. The status and the body.
pub fn http_post(body: &str) -> Result<(u16, String), BrokerError> {
    let body = body.to_string();
    std::thread::Builder::new()
        .name("k2-zone-cert-broker".to_string())
        .spawn(move || post_in_order(&cert_broker::broker_urls(), &body))
        .map_err(|e| BrokerError::Protocol(format!("spawn cert-broker thread: {e}")))?
        .join()
        .map_err(|_| BrokerError::Protocol("cert-broker request thread panicked".to_string()))?
}

/// POST `body` to each broker in `urls` in turn
/// ([`crate::control_hosts::InOrder::send`]): the next one only when a
/// send failed to connect. Any HTTP answer, a 409 or a 500 too, is the
/// answer, read from the broker that gave it.
fn post_in_order(urls: &crate::control_hosts::InOrder, body: &str) -> Result<(u16, String), BrokerError> {
    let client = cert_broker::http_client()?;
    let mut url = String::new();
    let resp = urls
        .send(|u| {
            url = u.to_string();
            client
                .post(&url)
                .header("Content-Type", "application/json")
                .header(
                    cert_broker::CERT_CLIENT_TIMEOUT_HEADER,
                    cert_broker::CERT_ISSUE_TIMEOUT.as_secs().to_string(),
                )
                .body(body.to_string())
                .send()
        })
        .map_err(|e| BrokerError::Unreachable(format!("POST {url}: {e}")))?;
    let status = resp.status().as_u16();
    let text = cert_broker::read_answer(resp)?;
    Ok((status, text))
}

/// What the box recorded about a zone's installed chain.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ZoneMeta {
    /// The list version the chain was asked for.
    #[serde(rename = "namesVersion")]
    pub names_version: u64,
    /// The names asked for in the request that was issued.
    pub asked: Vec<String>,
}

fn meta_path(zone: &str) -> Option<std::path::PathBuf> {
    zone_certs::chain_path(zone).map(|p| p.with_extension("json"))
}

/// The recorded meta for `zone`, if any.
pub fn read_meta(zone: &str) -> Option<ZoneMeta> {
    serde_json::from_str(&std::fs::read_to_string(meta_path(zone)?).ok()?).ok()
}

/// Record `meta` for `zone` (0600, tmp + rename).
pub fn write_meta(zone: &str, meta: &ZoneMeta) -> Result<(), String> {
    let p = meta_path(zone).ok_or_else(|| format!("{zone:?} is not a zone name"))?;
    let dir = p.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(".{zone}.json.tmp.{}", std::process::id()));
    let body = serde_json::to_string(meta).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    }
    std::fs::rename(&tmp, &p).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename into place {}: {e}", p.display())
    })
}

/// Remove `zone`'s chain and meta (the box key stays). Idempotent.
pub fn forget(zone: &str) {
    zone_certs::remove(zone);
    if let Some(p) = meta_path(zone) {
        let _ = std::fs::remove_file(p);
    }
}

/// Request `target` from the real broker with `cfg`'s token and the box
/// key, and install what was issued (chain and meta). The outcome either
/// way; nothing is installed on a refusal or an error.
pub fn provision(
    target: &ZoneTarget,
    cfg: &super::config::TunnelConfig,
    names_version: u64,
    have: Option<&[String]>,
) -> Result<ZoneOutcome, ZoneBrokerError> {
    let ready = || -> Result<KeyPair, ZoneBrokerError> {
        if let Some(e) = cfg.token_read_error.as_deref() {
            return Err(ZoneBrokerError::Broker(BrokerError::Protocol(format!(
                "the tunnel token could not be read from the vault ({e})"
            ))));
        }
        if cfg.token.trim().is_empty() {
            return Err(ZoneBrokerError::Broker(BrokerError::InvalidToken("no tunnel bearer token".into())));
        }
        super::tls::load_or_generate_keypair().map_err(|e| ZoneBrokerError::Cert(ZoneCertError::Key(e)))
    };
    match ready() {
        Ok(key) => provision_with(target, cfg.subdomain.trim(), cfg.token.trim(), names_version, &key, have, &mut http_post),
        Err(e) => {
            let result = Err(e);
            crate::log_debug!("{}", attempt_line(target, &result));
            result
        }
    }
}

/// [`provision`] with the label, token and box key given and the transport
/// `post`: the path by the zone ([`ZoneTarget::is_platform_pair`]), one
/// log line per attempt ([`attempt_line`]), and what was issued installed.
pub fn provision_with(
    target: &ZoneTarget,
    label: &str,
    token: &str,
    names_version: u64,
    key: &KeyPair,
    have: Option<&[String]>,
    post: &mut dyn FnMut(&str) -> Result<(u16, String), BrokerError>,
) -> Result<ZoneOutcome, ZoneBrokerError> {
    let now = cert_broker::now_unix();
    let result = if target.is_platform_pair() {
        request_platform_pair(target, token, key, now, post)
    } else {
        request_zone(target, label, token, names_version, key, now, have, post)
    };
    crate::log_debug!("{}", attempt_line(target, &result));
    let outcome = result?;
    if let ZoneOutcome::Issued(i) = &outcome {
        zone_certs::install(&target.zone, &i.chain).map_err(ZoneBrokerError::Cert)?;
        let meta = ZoneMeta { names_version: i.names_version.unwrap_or(names_version), asked: i.asked.clone() };
        if let Err(e) = write_meta(&target.zone, &meta) {
            crate::log_debug!("[tunnel/zone-certs] WARN meta for {} not saved: {e}", target.zone);
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::names::NameEntry;

    fn target() -> ZoneTarget {
        zone_certs::target_of(&NameEntry {
            zone: "partner.example".into(),
            fqdn: "alice.partner.example".into(),
            features: vec![],
            turn: None,
        })
    }

    // ── Our other platform zone: the platform pair (12-09) ───────────

    fn k5_target() -> ZoneTarget {
        zone_certs::target_of(&NameEntry {
            zone: "k5.dev".into(),
            fqdn: "z3thon.k5.dev".into(),
            features: vec![],
            turn: None,
        })
    }

    fn k2_target() -> ZoneTarget {
        zone_certs::target_of(&NameEntry {
            zone: "k2.dev".into(),
            fqdn: "z3thon.k2.dev".into(),
            features: vec![],
            turn: None,
        })
    }

    /// A CSR's common name and DNS SANs.
    fn read_csr(pem: &str) -> (String, Vec<String>) {
        use x509_parser::prelude::FromDer;
        let der = rustls_pemfile::csr(&mut pem.as_bytes()).expect("csr pem").expect("a csr");
        let (_, req) = x509_parser::certification_request::X509CertificationRequest::from_der(der.as_ref())
            .expect("parse csr");
        let cn = req
            .certification_request_info
            .subject
            .iter_common_name()
            .next()
            .expect("a CN")
            .as_str()
            .unwrap()
            .to_string();
        let mut sans = Vec::new();
        for ext in req.requested_extensions().expect("extensions") {
            if let x509_parser::extensions::ParsedExtension::SubjectAlternativeName(s) = ext {
                for n in &s.general_names {
                    if let x509_parser::extensions::GeneralName::DNSName(d) = n {
                        sans.push(d.to_string());
                    }
                }
            }
        }
        (cn, sans)
    }

    /// A chain for `names` over `key`'s public key, signed by a test CA,
    /// valid from yesterday for `days`.
    fn chain_over(names: &[String], key: &KeyPair, days: i64) -> String {
        use rcgen::{CertificateParams, DnType};
        let ca_key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name.push(DnType::CommonName, "Acme Test CA");
        let ca = ca.self_signed(&ca_key).unwrap();
        let mut leaf = CertificateParams::new(names.to_vec()).unwrap();
        let now = time::OffsetDateTime::now_utc();
        leaf.not_before = now - time::Duration::days(1);
        leaf.not_after = now + time::Duration::days(days);
        let leaf = leaf.signed_by(key, &ca, &ca_key).unwrap();
        format!("{}{}", leaf.pem(), ca.pem())
    }

    /// The k5.dev request on a k2.dev box: the legacy pair body, `zone`
    /// set, the label as `subdomain`, no `names` and no `namesVersion`, and
    /// a CSR of exactly the two SANs (CN the name). A refusal comes back
    /// with the broker's closed code, and the attempt's log line names it.
    #[test]
    fn brand_rule_the_k5_dev_pair_body_has_its_zone_and_only_the_two_sans() {
        let t = k5_target();
        if !crate::brand::IS_OURS {
            assert!(!t.is_platform_pair(), "a brand that isn't ours has no platform zones");
            return;
        }
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut bodies: Vec<Value> = Vec::new();
        let out = request_platform_pair(&t, "tok", &key, cert_broker::now_unix(), &mut |b| {
            bodies.push(serde_json::from_str(b).unwrap());
            Ok((400, r#"{"error":"zone_not_platform","detail":"stub"}"#.into()))
        });
        assert_eq!(bodies.len(), 1, "one request, no re-ask");
        let b = &bodies[0];
        let mut keys: Vec<&str> = b.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["csr", "subdomain", "token", "zone"], "{b}");
        assert_eq!(b["zone"], "k5.dev");
        assert_eq!(b["subdomain"], "z3thon");
        assert_eq!(b["token"], "tok");
        let (cn, sans) = read_csr(b["csr"].as_str().unwrap());
        assert_eq!(cn, "z3thon.k5.dev");
        assert_eq!(sans, ["z3thon.k5.dev", "*.z3thon.k5.dev"]);
        let err = out.expect_err("a 400 is an error");
        assert_eq!(err.code(), "zone_not_platform");
        let line = attempt_line(&t, &Err(err));
        assert!(
            line.contains("zone certificate for k5.dev (platform pair, zone=k5.dev): failed (zone_not_platform)"),
            "{line}"
        );
        // The legacy path's own body, given the zone.
        assert_eq!(
            serde_json::from_str::<Value>(&cert_broker::request_body("C", "z3thon", "tok", Some("k5.dev"))).unwrap(),
            serde_json::json!({"csr": "C", "subdomain": "z3thon", "token": "tok", "zone": "k5.dev"})
        );
    }

    /// A platform zone (k5.dev, and k2.dev too) never reaches the
    /// label-zone request: refused before anything is sent. Through
    /// [`provision_with`] it takes the pair instead. A label zone never
    /// takes the pair.
    #[test]
    fn brand_rule_a_platform_zone_never_reaches_the_label_request() {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        if !crate::brand::IS_OURS {
            assert!(!k5_target().is_platform_pair() && !k2_target().is_platform_pair());
            return;
        }
        for t in [k5_target(), k2_target()] {
            let mut calls = 0;
            let out = request_zone(&t, "z3thon", "tok", 3, &key, 0, None, &mut |_| {
                calls += 1;
                Ok((200, "{}".into()))
            });
            assert!(matches!(&out, Err(ZoneBrokerError::WrongPath(_))), "{}: {out:?}", t.zone);
            assert_eq!(out.unwrap_err().code(), "wrong_cert_path");
            assert_eq!(calls, 0, "{}: nothing is sent", t.zone);
        }
        let mut calls = 0;
        let out = request_platform_pair(&target(), "tok", &key, 0, &mut |_| {
            calls += 1;
            Ok((200, "{}".into()))
        });
        assert!(matches!(out, Err(ZoneBrokerError::WrongPath(_))), "{out:?}");
        assert_eq!(calls, 0);
        crate::tunnel::test_support::with_temp_home(|| {
            let mut bodies: Vec<Value> = Vec::new();
            let r = provision_with(&k5_target(), "z3thon", "tok", 3, &key, None, &mut |b| {
                bodies.push(serde_json::from_str(b).unwrap());
                Ok((403, r#"{"error":"zone_disabled","detail":"stub"}"#.into()))
            });
            assert_eq!(r.unwrap_err().code(), "zone_disabled");
            assert_eq!(bodies.len(), 1);
            assert_eq!(bodies[0]["zone"], "k5.dev");
            assert!(bodies[0].get("names").is_none() && bodies[0].get("namesVersion").is_none(), "{}", bodies[0]);
            let mut bodies: Vec<Value> = Vec::new();
            let r = provision_with(&target(), "alice", "tok", 3, &key, None, &mut |b| {
                bodies.push(serde_json::from_str(b).unwrap());
                Ok((500, r#"{"error":"issuance_failed","detail":"stub"}"#.into()))
            });
            assert_eq!(r.unwrap_err().code(), "issuance_failed");
            assert_eq!(bodies.len(), 1);
            assert!(bodies[0].get("zone").is_none(), "{}", bodies[0]);
            assert_eq!(bodies[0]["names"], serde_json::json!(["alice.partner.example", "*.alice.partner.example"]));
        });
    }

    /// The pair's chain is checked (its names exactly the two, over the box
    /// key), installed per zone with its meta, and on a renewal replaced in
    /// place; a chain naming more, or for another key, is refused and the
    /// installed one stays.
    #[test]
    fn brand_rule_the_pair_s_chain_is_checked_installed_per_zone_and_renewed() {
        if !crate::brand::IS_OURS {
            assert!(!k5_target().is_platform_pair());
            return;
        }
        crate::tunnel::test_support::with_temp_home(|| {
            let key = super::super::tls::load_or_generate_keypair().unwrap();
            let t = k5_target();
            let first = chain_over(&t.names, &key, 89);
            let answer = |c: &str| -> Result<(u16, String), BrokerError> {
                Ok((200, serde_json::json!({ "cert": c }).to_string()))
            };
            let out = provision_with(&t, "z3thon", "tok", 3, &key, None, &mut |_| answer(&first)).expect("issued");
            let ZoneOutcome::Issued(i) = &out else { panic!("{out:?}") };
            assert_eq!(i.asked, t.names);
            assert_eq!(zone_certs::installed("k5.dev").as_deref(), Some(first.as_str()));
            assert_eq!(zone_certs::installed("k2.dev"), None, "nothing under the legacy zone's name");
            assert!(!super::super::tls::cert_path().exists(), "the legacy tunnel-cert.pem is untouched");
            assert_eq!(read_meta("k5.dev").map(|m| m.asked), Some(t.names.clone()));
            let line = attempt_line(&t, &Ok(out.clone()));
            assert!(
                line.contains("zone certificate for k5.dev (platform pair, zone=k5.dev): issued for z3thon.k5.dev, *.z3thon.k5.dev"),
                "{line}"
            );

            // Renewal: a fresh chain for the same pair replaces it.
            let second = chain_over(&t.names, &key, 60);
            assert_ne!(first, second);
            provision_with(&t, "z3thon", "tok", 3, &key, None, &mut |_| answer(&second)).expect("renewed");
            assert_eq!(zone_certs::installed("k5.dev").as_deref(), Some(second.as_str()));

            // More than the pair, or another key: refused, the installed one stays.
            let mut more = t.names.clone();
            more.push("other.k5.dev".into());
            let extra = chain_over(&more, &key, 89);
            let r = provision_with(&t, "z3thon", "tok", 3, &key, None, &mut |_| answer(&extra));
            assert!(matches!(r, Err(ZoneBrokerError::Cert(ZoneCertError::ExtraNames(_)))), "{r:?}");
            let other = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
            let foreign = chain_over(&t.names, &other, 89);
            let r = provision_with(&t, "z3thon", "tok", 3, &key, None, &mut |_| answer(&foreign));
            assert_eq!(r.unwrap_err().code(), "key_mismatch");
            assert_eq!(zone_certs::installed("k5.dev").as_deref(), Some(second.as_str()));
        });
    }

    /// A label zone's refusal reads in its log line: each name, its reason
    /// and its retryAfter; an error, its code.
    #[test]
    fn a_label_zone_refusal_is_spelled_out_in_its_log_line() {
        let r = Ok(ZoneOutcome::Refused(vec![
            Missing { name: "alice.partner.example".into(), reason: Reason::PendingDns, retry_after: Some(60) },
            Missing { name: "*.alice.partner.example".into(), reason: Reason::NotAssigned, retry_after: None },
        ]));
        assert_eq!(
            attempt_line(&target(), &r),
            "[tunnel/zone-certs] zone certificate for partner.example (label zone): refused, nothing issued: \
             alice.partner.example pending_dns (retryAfter 60s); *.alice.partner.example not_assigned"
        );
        let e: Result<ZoneOutcome, ZoneBrokerError> =
            Err(ZoneBrokerError::Broker(cert_broker::map_error_code("bad_zone", "x".into())));
        let line = attempt_line(&target(), &e);
        assert!(line.ends_with("(label zone): failed (bad_zone): cert broker error (bad_zone): x"), "{line}");
    }

    #[test]
    fn the_eight_reasons_and_how_each_is_retried() {
        for (s, r) in [
            ("rate_limited", Retry::Always),
            ("pending_dns", Retry::Always),
            ("timeout", Retry::Always),
            ("challenge_failed", Retry::Once),
            ("not_assigned", Retry::Never),
            ("zone_not_delegated", Retry::Never),
            ("caa_forbidden", Retry::Never),
            ("tier_required", Retry::Never),
        ] {
            let reason = Reason::parse(s);
            assert!(!matches!(reason, Reason::Other(_)), "{s} is in the set");
            assert_eq!(reason.as_str(), s);
            assert_eq!(reason.retry(), r, "{s}");
        }
        assert_eq!(Reason::parse("teapot"), Reason::Other("teapot".into()));
        assert_eq!(Reason::parse("teapot").retry(), Retry::Never);
    }

    /// A key in any answer, as PEM or as a JSON field, is refused.
    #[test]
    fn a_key_in_any_answer_is_refused() {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap().serialize_pem();
        let pem_in_200 = serde_json::json!({ "cert": "x", "names": [], "extra": key }).to_string();
        let field_in_200 = r#"{"cert":"x","names":[],"privateKey":"redacted"}"#;
        let pem_in_409 =
            serde_json::json!({ "error": "names_refused", "names": [], "missing": [], "key": key }).to_string();
        for (status, body) in [(200, pem_in_200.as_str()), (200, field_in_200), (409, pem_in_409.as_str())] {
            assert_eq!(
                parse_answer(status, body),
                Err(ZoneBrokerError::Cert(ZoneCertError::KeyInAnswer)),
                "{status} {body}"
            );
        }
    }

    #[test]
    fn answers_parse_to_the_agreed_shapes() {
        let a = parse_answer(
            409,
            r#"{"error":"names_refused","detail":"d","names":["Alice.partner.example."],"missing":[{"name":"*.alice.partner.example","reason":"not_assigned"},{"name":"x","reason":"rate_limited","retryAfter":120}],"namesVersion":3}"#,
        )
        .unwrap();
        assert_eq!(
            a,
            Answer::Conflict {
                names: vec!["alice.partner.example".into()],
                missing: vec![
                    Missing { name: "*.alice.partner.example".into(), reason: Reason::NotAssigned, retry_after: None },
                    Missing { name: "x".into(), reason: Reason::RateLimited, retry_after: Some(120) },
                ],
            }
        );
        assert!(matches!(parse_answer(200, r#"{"names":[]}"#), Err(ZoneBrokerError::Protocol(_))));
        assert!(
            matches!(parse_answer(200, r#"{"chain":"x","names":[]}"#), Err(ZoneBrokerError::Protocol(_))),
            "the agreed field is cert, not chain"
        );
        assert_eq!(
            parse_answer(200, r#"{"cert":"x","names":["a.partner.example"],"namesVersion":4}"#),
            Ok(Answer::Issued { chain: "x".into(), names: vec!["a.partner.example".into()], names_version: Some(4) })
        );
        assert!(
            matches!(
                parse_answer(200, r#"{"cert":"x","names":[],"missing":[{"name":"a","reason":"timeout"}]}"#),
                Err(ZoneBrokerError::Protocol(_))
            ),
            "a 200 never carries missing"
        );
        assert!(
            matches!(parse_answer(409, r#"{"error":"conflict","detail":"d"}"#), Err(ZoneBrokerError::Broker(_))),
            "a 409 that is not names_refused is the k2.dev error mapping"
        );
        assert!(matches!(
            parse_answer(403, r#"{"error":"subdomain_not_owned","detail":"d"}"#),
            Err(ZoneBrokerError::Broker(BrokerError::SubdomainNotOwned(_)))
        ));
        assert!(matches!(parse_answer(409, "nope"), Err(ZoneBrokerError::Protocol(_))));
        assert!(matches!(
            parse_answer(409, r#"{"error":"names_refused","missing":[{"name":"a"}]}"#),
            Err(ZoneBrokerError::Protocol(_))
        ));
    }

    #[test]
    fn the_body_carries_the_names_the_label_and_the_version_and_no_zone() {
        let names = vec!["alice.partner.example".to_string(), "*.alice.partner.example".to_string()];
        let b: Value = serde_json::from_str(&request_body("CSR", "alice", "tok", &names, 7)).unwrap();
        assert_eq!(b["names"], serde_json::json!(names));
        assert!(b.get("zone").is_none(), "the broker takes the zone from the SANs");
        assert_eq!(b["subdomain"], "alice");
        assert_eq!(b["namesVersion"], 7);
        assert_eq!(b["csr"], "CSR");
        assert_eq!(b["token"], "tok");
    }

    /// A 409 whose names leave out the zone's own name asks nothing more.
    #[test]
    fn a_409_without_the_primary_asks_nothing_more() {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut calls = 0;
        let out = request_zone(&target(), "alice", "tok", 1, &key, 0, None, &mut |_| {
            calls += 1;
            Ok((409, r#"{"error":"names_refused","names":["*.alice.partner.example"],"missing":[{"name":"alice.partner.example","reason":"pending_dns","retryAfter":60}]}"#.into()))
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(
            out,
            ZoneOutcome::Refused(vec![Missing {
                name: "alice.partner.example".into(),
                reason: Reason::PendingDns,
                retry_after: Some(60)
            }])
        );
    }

    /// A reason outside the closed set stops the zone: no second request,
    /// even when the issuable names hold the primary.
    #[test]
    fn a_reason_outside_the_set_stops_without_asking_again() {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut calls = 0;
        let out = request_zone(&target(), "alice", "tok", 1, &key, 0, None, &mut |_| {
            calls += 1;
            Ok((409, r#"{"error":"names_refused","names":["alice.partner.example"],"missing":[{"name":"*.alice.partner.example","reason":"moon_phase"}]}"#.into()))
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert!(matches!(&out, ZoneOutcome::Refused(m) if m[0].reason == Reason::Other("moon_phase".into())), "{out:?}");
    }

    /// The re-ask carries exactly the 409's names, as the CSR's SANs and as
    /// `names`, primary first.
    #[test]
    fn the_reask_sends_exactly_the_issuable_names() {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut bodies: Vec<Value> = Vec::new();
        let _ = request_zone(&target(), "alice", "tok", 1, &key, 0, None, &mut |b| {
            bodies.push(serde_json::from_str(b).unwrap());
            if bodies.len() == 1 {
                Ok((409, r#"{"error":"names_refused","names":["alice.partner.example"],"missing":[{"name":"*.alice.partner.example","reason":"not_assigned"}]}"#.into()))
            } else {
                Ok((500, r#"{"error":"issuance_failed","detail":"stop here"}"#.into()))
            }
        });
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["names"], serde_json::json!(["alice.partner.example", "*.alice.partner.example"]));
        assert_eq!(bodies[1]["names"], serde_json::json!(["alice.partner.example"]));
    }

    /// A 409 that would issue everything asked for is not the agreed wire:
    /// an error, never a loop.
    #[test]
    fn a_409_that_trims_nothing_is_an_error() {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut calls = 0;
        let out = request_zone(&target(), "alice", "tok", 1, &key, 0, None, &mut |_| {
            calls += 1;
            Ok((409, r#"{"error":"names_refused","names":["alice.partner.example","*.alice.partner.example"],"missing":[]}"#.into()))
        });
        assert!(matches!(out, Err(ZoneBrokerError::Protocol(_))), "{out:?}");
        assert_eq!(calls, 1);
    }

    /// F1: when the installed chain (not yet due) already covers what a 409
    /// would issue, nothing more is asked: no fresh chain for the same
    /// names. With no such chain, the re-ask goes out as before.
    #[test]
    fn a_409_for_names_already_held_asks_nothing_more() {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let held = vec!["alice.partner.example".to_string()];
        let refused = r#"{"error":"names_refused","names":["alice.partner.example"],"missing":[{"name":"*.alice.partner.example","reason":"pending_dns","retryAfter":60}]}"#;
        let mut calls = 0;
        let out = request_zone(&target(), "alice", "tok", 1, &key, 0, Some(&held), &mut |_| {
            calls += 1;
            Ok((409, refused.into()))
        })
        .unwrap();
        assert_eq!(calls, 1, "the held names are not asked for again");
        assert!(matches!(&out, ZoneOutcome::Refused(m) if m[0].reason == Reason::PendingDns), "{out:?}");
        let mut calls = 0;
        let _ = request_zone(&target(), "alice", "tok", 1, &key, 0, None, &mut |_| {
            calls += 1;
            Ok((409, refused.into()))
        });
        assert_eq!(calls, 2, "with nothing held the box asks once more");
    }

    /// One server that answers every request with `answer` and counts the
    /// requests it read.
    fn serve(answer: String) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}/cert", l.local_addr().unwrap().port());
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for sock in l.incoming() {
                let Ok(mut sock) = sock else { continue };
                let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let Ok(n) = sock.read(&mut chunk) else { break };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let t = String::from_utf8_lossy(&buf).to_string();
                    if let Some(end) = t.find("\r\n\r\n") {
                        let len: usize = t[..end]
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = sock.write_all(answer.as_bytes());
            }
        });
        (url, hits)
    }

    fn http(status: &str, extra: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    /// Note 3: a 307 or 308 from the broker is not followed, on the k2.dev
    /// path and the zone path alike, so the token in the body never reaches
    /// the redirect target.
    #[test]
    fn a_redirect_is_never_followed_with_the_token() {
        let (target_url, target_hits) = serve(http("200 OK", "", r#"{"cert":"x","names":[]}"#));
        for code in ["307 Temporary Redirect", "308 Permanent Redirect"] {
            let (url, hits) = serve(http(code, &format!("Location: {target_url}\r\n"), ""));
            let _url = crate::test_env::EnvVar::set(cert_broker::BROKER_URL_ENV, &url);
            let k2 = cert_broker::request_cert("CSR", "alice", "tok_secret");
            assert!(k2.is_err(), "{code}: the k2.dev path reads a redirect as an error: {k2:?}");
            let zone = http_post(&request_body("CSR", "alice", "tok_secret", &[], 1));
            assert!(
                matches!(zone, Err(BrokerError::Unreachable(_))),
                "{code}: the zone path refuses the redirect too (control_hosts::refuse_redirects): {zone:?}"
            );
            assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2, "{code}");
        }
        assert_eq!(target_hits.load(std::sync::atomic::Ordering::SeqCst), 0, "the redirect target got no request");
    }

    /// Note 3: an answer longer than the cap is refused on both paths.
    #[test]
    fn an_oversized_answer_is_refused() {
        let big = format!(r#"{{"cert":"{}"}}"#, "A".repeat(cert_broker::MAX_ANSWER as usize));
        let (url, _) = serve(http("200 OK", "", &big));
        let _url = crate::test_env::EnvVar::set(cert_broker::BROKER_URL_ENV, &url);
        match cert_broker::request_cert("CSR", "alice", "tok") {
            Err(BrokerError::Protocol(d)) => assert!(d.contains("longer than"), "{d}"),
            other => panic!("the k2.dev path must refuse it: {other:?}"),
        }
        match http_post("{}") {
            Err(BrokerError::Protocol(d)) => assert!(d.contains("longer than"), "{d}"),
            other => panic!("the zone path must refuse it: {other:?}"),
        }
    }

    /// The k5 twin list (control hosts): EVERY host request_cert reaches,
    /// the second one after the first fails to connect too, is asked
    /// through the one no-redirect, capped client. A redirect from the
    /// second host is an error and its target gets nothing; an oversized
    /// answer from it is refused; a redirect from the FIRST host is refused
    /// and moves on to the second (0.47.6: a forwarded name never answers
    /// for the broker), whose answer is read; the target still gets nothing.
    #[test]
    fn every_host_in_the_broker_list_uses_the_no_redirect_capped_client() {
        use crate::control_hosts::InOrder;
        use std::sync::atomic::Ordering::SeqCst;
        let closed = crate::test_env::ClosedPort::new();
        let dead = format!("http://127.0.0.1:{}/cert", closed.port());
        let (target_url, target_hits) = serve(http("200 OK", "", r#"{"cert":"x","names":[]}"#));
        for code in ["307 Temporary Redirect", "308 Permanent Redirect"] {
            let (url, hits) = serve(http(code, &format!("Location: {target_url}\r\n"), ""));
            let r = cert_broker::request_cert_at(&InOrder::new(vec![dead.clone(), url]), "CSR", "alice", "tok_secret");
            assert!(r.is_err(), "{code}: the second host's redirect is an error: {r:?}");
            assert_eq!(hits.load(SeqCst), 1, "{code}: the second host was asked once");
        }
        assert_eq!(target_hits.load(SeqCst), 0, "the redirect target got no request");

        let big = format!(r#"{{"cert":"{}"}}"#, "A".repeat(cert_broker::MAX_ANSWER as usize));
        let (url, hits) = serve(http("200 OK", "", &big));
        match cert_broker::request_cert_at(&InOrder::new(vec![dead.clone(), url]), "CSR", "alice", "tok") {
            Err(BrokerError::Protocol(d)) => assert!(d.contains("longer than"), "{d}"),
            other => panic!("the second host's oversized answer must be refused: {other:?}"),
        }
        assert_eq!(hits.load(SeqCst), 1);

        let (first, first_hits) = serve(http("307 Temporary Redirect", &format!("Location: {target_url}\r\n"), ""));
        let (second, second_hits) = serve(http("200 OK", "", r#"{"cert":"x"}"#));
        let _ = cert_broker::request_cert_at(&InOrder::new(vec![first, second]), "CSR", "alice", "tok_secret");
        assert_eq!(first_hits.load(SeqCst), 1);
        assert_eq!(second_hits.load(SeqCst), 1, "a refused redirect moves on to the next host");
        assert_eq!(target_hits.load(SeqCst), 0, "the redirect target got no request");
    }

    /// Note 4: an unreachable broker on a zone request says so in the zone's
    /// words, never the k2.dev path's "refusing to start E2E TLS".
    #[test]
    fn an_unreachable_broker_on_a_zone_request_reads_as_a_zone_retry() {
        let e = ZoneBrokerError::Broker(BrokerError::Unreachable("connect refused".into())).to_string();
        assert!(e.contains("zone certificate") && e.contains("asked again later"), "{e}");
        assert!(!e.contains("refusing to start"), "{e}");
    }

    /// A loopback URL nothing listens on: a connect there is refused.
    /// The port stays reserved while the returned guard lives, so keep it
    /// until after the request (docs/testing.md rule 8).
    fn closed() -> (crate::test_env::ClosedPort, String) {
        let port = crate::test_env::ClosedPort::new();
        let url = format!("http://127.0.0.1:{}/cert", port.port());
        (port, url)
    }

    fn list<S: AsRef<str>>(urls: &[S]) -> crate::control_hosts::InOrder {
        crate::control_hosts::InOrder::new(urls.iter().map(|u| u.as_ref().to_string()).collect())
    }

    fn hits(h: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> usize {
        h.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The zone request asks k2's broker first and its twin only when k2's
    /// failed to connect; the twin's answer is then the answer.
    #[test]
    fn the_zone_request_tries_k2_first_and_the_twin_only_on_a_failed_connect() {
        let ok = r#"{"cert":"x","names":[]}"#;
        let (first, first_hits) = serve(http("200 OK", "", ok));
        let (second, second_hits) = serve(http("200 OK", "", r#"{"cert":"twin","names":[]}"#));
        let got = post_in_order(&list(&[&first, &second]), "{}").expect("k2's broker answers");
        assert_eq!(got, (200, ok.to_string()));
        assert_eq!((hits(&first_hits), hits(&second_hits)), (1, 0), "the twin is not asked when k2 answers");

        let (second, second_hits) = serve(http("200 OK", "", ok));
        let (_first_port, first) = closed();
        let got = post_in_order(&list(&[&first, &second]), "{}").expect("the twin answers");
        assert_eq!(got, (200, ok.to_string()));
        assert_eq!(hits(&second_hits), 1);

        let (_first_port, first) = closed();
        let (_second_port, second) = closed();
        match post_in_order(&list(&[&first, &second]), "{}") {
            Err(BrokerError::Unreachable(d)) => assert!(d.starts_with("POST http://127.0.0.1:"), "{d}"),
            other => panic!("nothing connects: {other:?}"),
        }
    }

    /// An HTTP answer from k2's broker is the answer, an error status too:
    /// the twin is never asked.
    #[test]
    fn an_http_error_from_k2_s_broker_is_not_failed_over() {
        for status in [
            "400 Bad Request",
            "401 Unauthorized",
            "404 Not Found",
            "409 Conflict",
            "500 Internal Server Error",
            "503 Service Unavailable",
        ] {
            let body = format!(r#"{{"error":"from_k2","detail":"{status}"}}"#);
            let (first, first_hits) = serve(http(status, "", &body));
            let (second, second_hits) = serve(http("200 OK", "", r#"{"cert":"twin","names":[]}"#));
            let got = post_in_order(&list(&[&first, &second]), "{}").expect("k2's broker answers");
            assert_eq!(got, (status[..3].parse::<u16>().unwrap(), body), "{status}");
            assert_eq!(hits(&first_hits), 1, "{status}");
            assert_eq!(hits(&second_hits), 0, "{status}: the twin must not be asked");
        }
    }

    /// A 409 `names_refused` from k2's broker reaches the 409 logic from
    /// that broker: the re-ask goes to it again, and the twin is never asked.
    #[test]
    fn a_409_from_k2_s_broker_reaches_the_409_logic_from_k2() {
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let refused = r#"{"error":"names_refused","names":["alice.partner.example"],"missing":[{"name":"*.alice.partner.example","reason":"pending_dns","retryAfter":60}]}"#;
        let (first, first_hits) = serve(http("409 Conflict", "", refused));
        let (second, second_hits) = serve(http("200 OK", "", r#"{"cert":"twin","names":[]}"#));
        let urls = list(&[&first, &second]);
        let out = request_zone(&target(), "alice", "tok", 1, &key, 0, None, &mut |b| post_in_order(&urls, b))
            .expect("a 409 is an outcome");
        assert!(matches!(&out, ZoneOutcome::Refused(m) if m.len() == 1 && m[0].reason == Reason::PendingDns), "{out:?}");
        assert_eq!(hits(&first_hits), 2, "the first ask and the re-ask both go to k2's broker");
        assert_eq!(hits(&second_hits), 0, "the twin must not be asked");
    }

    /// The switch off: the zone request's list is k2's broker alone, so k5
    /// is never dialled. On: k2, then k5. An override is used alone either
    /// way, and the zone transport sends to it once.
    #[test]
    fn the_switch_off_is_one_host_and_no_k5_dial() {
        use crate::control_hosts::SWITCH_ENV;
        let _no_url = crate::test_env::EnvVar::remove(cert_broker::BROKER_URL_ENV);
        let with = |on: bool| -> Vec<String> {
            std::iter::once(cert_broker::DEFAULT_BROKER_URL)
                .chain(crate::control_hosts::twins_now(crate::hosts::CERT_BROKER_FALLBACKS, on))
                .map(str::to_string)
                .collect()
        };
        let off = crate::test_env::EnvVar::set(SWITCH_ENV, "0");
        assert_eq!(cert_broker::broker_urls().all(), with(false).as_slice());
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(cert_broker::broker_urls().all(), [cert_broker::DEFAULT_BROKER_URL]);
            assert_eq!(cert_broker::DEFAULT_BROKER_URL, "https://cert.k2.dev/cert");
        }
        drop(off);
        let _on = crate::test_env::EnvVar::set(SWITCH_ENV, "1");
        assert_eq!(cert_broker::broker_urls().all(), with(true).as_slice());
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(cert_broker::broker_urls().all(), ["https://cert.k2.dev/cert", "https://cert.k5.dev/cert"]);
        }

        let (url, url_hits) = serve(http("500 Internal Server Error", "", r#"{"error":"x","detail":"y"}"#));
        let _url = crate::test_env::EnvVar::set(cert_broker::BROKER_URL_ENV, &url);
        assert_eq!(cert_broker::broker_urls().all(), [url.as_str()], "an override is alone");
        let got = http_post("{}").expect("the override answers");
        assert_eq!(got.0, 500);
        assert_eq!(hits(&url_hits), 1);
    }
}
