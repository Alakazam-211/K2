//! Agent-to-agent secret handoff (`prd-agent-secret-handoff-v1`, as
//! amended by the vs-live H1–H23).
//!
//! An agent hands a vault secret to another agent **by name**. The value
//! moves vault → daemon memory → vault (same server), or sealed vault to
//! vault (cross server). It never enters a PTY, argv, env, a message body
//! or a transcript as part of the handoff.
//!
//! - This module: the vocabulary (items, the sealed payload), the sendable
//!   checks (§7.5, H20), the note check (H14), the landing shape (H11,
//!   H12), and the `k2-vault-handoff/1` seal/open (H5, H6).
//! - `vault/handoff_store.rs`: the four vault.db tables, the land-or-pend
//!   decision (§6.1), person decisions, the accept-from list, the peer
//!   vault cache and the expiry sweep.
//!
//! Sealing reuses the carry identity (age X25519) and the carry signing
//! key (Ed25519), with its own format string: a handoff never opens as a
//! carry and a carry never opens as a handoff (H6). The inner signature
//! is self-asserted; who sent it comes from the outer federation
//! signature, which the daemon checks, and `from.fingerprint` must equal
//! the peer that signature authenticated (H5).

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::agefmt::{self, Recipient};
use crate::carry::{ENGINE, SIGNING};
use crate::error::{Result, VaultError};
use crate::inject::Inject;
use crate::model::{Delivery, Kind, Namespace, ScopeKind, SecretStatus};
use crate::redact::Redactor;
use crate::secret::SecretBytes;
use crate::store::SecretMeta;
use crate::vault::LocalVault;

/// The sealed payload's format string (H6).
pub const FORMAT: &str = "k2-vault-handoff/1";
/// The feature a receiving server advertises in its signed vault-recipient
/// statement (H3).
pub const FEATURE: &str = "vault-handoff/1";
/// Advertised beside [`FEATURE`] by a server that understands signed
/// secrets (`inject.sign`, PRD vault-gaps item 2). An older server would
/// drop the signer and paste the value, so a signed secret isn't sent to it.
pub const FEATURE_SIGN: &str = "sign-v1";
/// Advertised by a server that understands `agent` delivery (item 3). An
/// older one can't parse it (`bad_Delivery`), so an agent key isn't sent to
/// it: the sender answers `peer_too_old` instead.
pub const FEATURE_AGENT: &str = "agent-v1";
/// A sealed handoff opens for ten minutes after it was made (§5.3).
pub const TRANSPORT_TTL_SECS: i64 = 600;
/// Values a handoff carries: SSH and TLS keys, kubeconfigs, service-account
/// JSON fit. The vault itself takes 1 MiB.
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
/// A pending copy waits this long for a person, then expires (like secret
/// cards, `REQUEST_EXPIRY_DAYS`).
pub const PENDING_DAYS: i64 = 7;
/// `k2 vault send --note` limit.
pub const NOTE_MAX: usize = 200;
/// `k2 msg … --secret` carries the message text as the note (§4.2).
pub const MSG_NOTE_MAX: usize = 2000;
/// Pending caps (H17): per sender, and per receiving workspace.
pub const PENDING_PER_SENDER: usize = 5;
pub const PENDING_PER_WORKSPACE: usize = 25;
/// `--ttl` bounds on the landed copy.
pub const TTL_MIN_SECS: i64 = 3600;
pub const TTL_MAX_SECS: i64 = 90 * 24 * 3600;
/// `origin` of a landed copy: `handoff:<delivery id>`.
pub const ORIGIN_PREFIX: &str = "handoff:";
/// The system actor that lands copies (`created_by = system:handoff`, so
/// the receiving agent can't widen it, H12).
pub const SYSTEM_ACTOR: &str = "handoff";

/// Values shaped like a K2 credential never travel (H20): API keys, App
/// passes, remote-session grants and vault placeholders.
pub const CREDENTIAL_PREFIXES: &[&str] = &["k2sk_", "k2skn_", "k2rs_", "k2v_ph_"];

/// A new delivery id (`hd_<uuid>`).
pub fn new_delivery_id() -> String {
    format!("hd_{}", uuid::Uuid::new_v4().simple())
}

/// A new ask id (`ha_<uuid>`, §4.3).
pub fn new_ask_id() -> String {
    format!("ha_{}", uuid::Uuid::new_v4().simple())
}

/// `ha_` + 32 hex characters.
pub fn valid_ask_id(id: &str) -> bool {
    id.strip_prefix("ha_").is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `hd_` + 32 hex characters.
pub fn valid_delivery_id(id: &str) -> bool {
    id.strip_prefix("hd_").is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Kinds that never travel (CL13 mirror): K2 login slots, App passes and
/// engine credentials.
pub fn never_sendable_kind(kind: &str) -> bool {
    crate::carry::never_carried_kind(kind)
}

/// Does the value look like a K2 credential by its prefix (H20)? The
/// daemon also refuses the owner token, live passports, Connect sessions
/// and the tunnel token by exact match.
pub fn credential_shaped(v: &[u8]) -> bool {
    let t = v.trim_ascii();
    CREDENTIAL_PREFIXES.iter().any(|p| t.starts_with(p.as_bytes()))
}

fn never(hint: impl Into<String>) -> VaultError {
    VaultError::new("never_sendable", 422, hint)
}

/// Can this secret be sent at all (§7.4, §7.5)? Workspace scope only in
/// v1: `server` scope answers `send_not_allowed` with the grant hint,
/// `session` scope and the `system` namespace are never sendable.
pub fn check_sendable(m: &SecretMeta) -> Result<()> {
    if m.namespace != Namespace::User {
        return Err(never("K2's own secrets never leave this server"));
    }
    if m.inject.as_ref().and_then(|i| i.sign.as_ref()).is_some_and(|s| s.is_oauth_refresh()) {
        return Err(never(format!("{} is a refreshing sign-in; its refresh token stays on this server (the other agent signs in itself)", m.name)));
    }
    if never_sendable_kind(m.kind.as_str()) {
        return Err(never(format!(
            "{} is a {}; K2 logins, App passes and engine credentials are never sent (they are made again where needed)",
            m.name, m.kind
        )));
    }
    match m.scope.kind {
        ScopeKind::Workspace => {}
        ScopeKind::Server => {
            return Err(VaultError::forbidden(
                "send_not_allowed",
                format!(
                    "{} is a server-wide secret; those aren't sent in this version. On this server, the owner shares it instead: k2 vault grant {} --to ws:<agent>",
                    m.name, m.name
                ),
            ))
        }
        _ => return Err(never(format!("{} belongs to one chat; chat secrets are never sent", m.name))),
    }
    if m.status != SecretStatus::Active {
        return Err(VaultError::conflict("secret_not_active", format!("{} is {}; enable it before sending", m.name, m.status)));
    }
    if let Some(x) = m.expires_at.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) {
        if x < chrono::Utc::now() {
            return Err(VaultError::conflict("secret_expired", format!("{} has expired", m.name)));
        }
    }
    Ok(())
}

/// The value itself (§5.3, H20): size, then K2-credential prefixes.
pub fn check_value(v: &[u8]) -> Result<()> {
    if v.is_empty() {
        return Err(VaultError::bad_request("empty_value", "the value is empty"));
    }
    if v.len() > MAX_VALUE_BYTES {
        return Err(VaultError::new("value_too_large", 422, "a handoff carries values up to 64 KiB"));
    }
    if credential_shaped(v) {
        return Err(never("that value is a K2 credential (an API key, App pass, session grant or placeholder); K2 credentials are never sent"));
    }
    Ok(())
}

/// The note (H14): at most `max` characters, single-spaced, and it must
/// not hold the value in any known encoding (raw, base64, hex, percent,
/// JSON-escaped). A note that does is refused, not redacted, so the sender
/// learns it tried to paste the key.
pub fn check_note(note: &str, max: usize, value: &[u8]) -> Result<String> {
    let n: String = note.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if n.chars().count() > max {
        return Err(VaultError::bad_request("note_too_long", format!("notes are at most {max} characters")));
    }
    if !n.is_empty() && value.len() >= 4 {
        let r = Redactor::new([("value", value)]);
        if r.hits(n.as_bytes()) {
            return Err(VaultError::new(
                "note_has_value",
                422,
                "the note contains the secret's value; send the name only (K2 moves the value)",
            ));
        }
    }
    Ok(n)
}

/// What travels about a secret: everything but the value. Stored on the
/// `handoff` row as `item_json` and inside the sealed payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HandoffItem {
    /// The sender's name for it.
    pub name: String,
    /// `--as`: the name it lands under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_name: Option<String>,
    pub kind: String,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inject: Option<Inject>,
    #[serde(default)]
    pub description: String,
    /// The sender's default delivery and ceiling.
    pub delivery: String,
    pub ceiling: String,
    /// A person gave it on the sending side (R3).
    pub human_given: bool,
    /// `--ttl` on the landed copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<i64>,
}

/// What a sender hears when its `--delivery` was lowered to `d`, the most
/// the sending agent itself holds.
pub fn lowered_line(d: Delivery) -> String {
    let how = if d.level() <= Delivery::Fetch.level() { "fetch-only".to_string() } else { d.as_str().to_string() };
    format!("Sent as {how}, the most this agent holds")
}

impl HandoffItem {
    /// The item for a sender's secret.
    pub fn from_meta(m: &SecretMeta, as_name: Option<String>, ttl_secs: Option<i64>) -> HandoffItem {
        HandoffItem {
            name: m.name.clone(),
            as_name,
            kind: m.kind.as_str().to_string(),
            hosts: m.hosts.clone(),
            inject: m.inject.clone(),
            description: m.description.clone(),
            delivery: m.default_delivery.as_str().to_string(),
            ceiling: m.delivery_ceiling.as_str().to_string(),
            human_given: m.human_given,
            ttl_secs,
        }
    }

    /// The sender says what the secret is (Rosson 2026-10-30): `--delivery`
    /// and `--kind` on `k2 vault send`. Rides on the item's existing fields
    /// (`kind`, `delivery`, `hosts`, `inject`), so a receiver that predates
    /// this lands it the same way and nothing new crosses the wire.
    ///
    /// - `file` or `env`: a code or token for a CLI. The copy carries no
    ///   sites and no header template.
    /// - `fetch`: an HTTP API key; it keeps the sender's sites and
    ///   injection, and needs sites.
    /// - The delivery can't be above the sender's own ceiling: a sender
    ///   never hands out more than its own copy allows. The ceiling itself
    ///   is never changed here (the landing caps it at `env`).
    /// - `kind` relabels a plain value (api_key, oauth_token, generic,
    ///   password, dsn, url); ssh/TLS keys and signers keep theirs.
    ///
    /// Neither given: unchanged (today's behaviour).
    pub fn shape_for(&mut self, kind: Option<&str>, delivery: Option<&str>) -> Result<()> {
        const PLAIN: &[Kind] = &[Kind::ApiKey, Kind::OauthToken, Kind::Generic, Kind::Password, Kind::Dsn, Kind::Url];
        if let Some(k) = kind.map(str::trim).filter(|k| !k.is_empty()) {
            let want = Kind::parse(k)?;
            if want.as_str() != self.kind {
                let have = Kind::parse(&self.kind)?;
                if !PLAIN.contains(&have) || !PLAIN.contains(&want) {
                    return Err(VaultError::bad_request(
                        "kind_fixed",
                        format!(
                            "{} is a {}; it is sent as one. --kind relabels a plain value only (api_key, oauth_token, generic, password, dsn, url)",
                            self.name, self.kind
                        ),
                    ));
                }
                if self.inject.as_ref().is_some_and(|i| i.sign.is_some()) {
                    return Err(VaultError::bad_request("kind_fixed", format!("{} signs requests; it keeps its kind", self.name)));
                }
                self.kind = want.as_str().to_string();
            }
        }
        let Some(d) = delivery.map(str::trim).filter(|d| !d.is_empty()) else { return Ok(()) };
        let d = Delivery::parse(d)?;
        if !matches!(d, Delivery::Fetch | Delivery::File | Delivery::Env) {
            return Err(VaultError::bad_request(
                "bad_delivery",
                "--delivery is fetch (an HTTP API key: K2 adds it to requests to its sites), file or env (a code or token a tool reads)",
            ));
        }
        let ceiling = Delivery::parse(&self.ceiling)?;
        if d.level() > ceiling.level() {
            return Err(VaultError::forbidden(
                "delivery_above_ceiling",
                format!(
                    "{} can be delivered at most as {ceiling}, so the copy can't be {d}; a person raises the ceiling (k2 vault delivery {} {d} --ceiling {d})",
                    self.name, self.name
                ),
            ));
        }
        match d {
            Delivery::Fetch => {
                if self.hosts.is_empty() {
                    return Err(VaultError::bad_request(
                        "fetch_needs_sites",
                        format!("{} has no sites, so fetch can't send it anywhere; send a code or token for a tool as --delivery file (or env)", self.name),
                    ));
                }
            }
            _ => {
                self.hosts.clear();
                self.inject = None;
            }
        }
        self.delivery = d.as_str().to_string();
        Ok(())
    }

    /// [`Self::shape_for`] for an agent's send: the copy is never wider than
    /// what the sending agent itself has for the secret (`held`, from
    /// `LocalVault::delivery_held`), whatever the secret's ceiling.
    ///
    /// - A `--delivery` above `held` is lowered to the widest of fetch,
    ///   file and env at or below it (fetch-only stays fetch). Lowered to
    ///   fetch with no sites, the copy couldn't be used: refused.
    /// - The copy's delivery and ceiling are capped at `held` (fetch at
    ///   least), so the landed copy can't be widened past it by an agent;
    ///   the receiver's accept card and the landing read that ceiling. A
    ///   person can still widen it.
    /// - `held` none (the agent can't use the secret): refused.
    ///
    /// Returns the delivery a `--delivery` was lowered to, if it was
    /// ([`lowered_line`] says so to the sender).
    pub fn shape_for_agent(&mut self, kind: Option<&str>, delivery: Option<&str>, held: Delivery) -> Result<Option<Delivery>> {
        if held == Delivery::None {
            return Err(VaultError::forbidden(
                "send_above_own",
                format!("{} isn't delivered to you, so you can't send it; a person can", self.name),
            ));
        }
        let cap = if held.level() <= Delivery::Fetch.level() { Delivery::Fetch } else { held };
        let asked = match delivery.map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => Some(Delivery::parse(d)?),
            None => None,
        };
        // Only fetch, file and env are lowered; anything else gets
        // `shape_for`'s own refusal.
        let asked = match asked {
            Some(d) if matches!(d, Delivery::Fetch | Delivery::File | Delivery::Env) && d.level() > cap.level() => {
                let lowered = [Delivery::Env, Delivery::File, Delivery::Fetch].into_iter().find(|x| x.level() <= cap.level()).unwrap_or(Delivery::Fetch);
                if lowered == Delivery::Fetch && self.hosts.is_empty() {
                    return Err(VaultError::forbidden(
                        "send_above_own",
                        format!(
                            "{} is delivered to you as {held}, so a copy can't be {d}, and it has no sites for fetch. If your workspace made it, raise your own copy's delivery to {d} first; otherwise a person can send it as {d}",
                            self.name
                        ),
                    ));
                }
                Some((lowered, true))
            }
            other => other.map(|d| (d, false)),
        };
        self.shape_for(kind, asked.map(|(d, _)| d.as_str()))?;
        if Delivery::parse(&self.ceiling)?.level() > cap.level() {
            self.ceiling = cap.as_str().to_string();
        }
        if Delivery::parse(&self.delivery)?.level() > cap.level() {
            self.delivery = cap.as_str().to_string();
        }
        Ok(asked.filter(|(_, was_lowered)| *was_lowered).map(|(d, _)| d))
    }

    /// Check what arrived (a peer's payload or a route body).
    pub fn validate(&self) -> Result<()> {
        crate::model::validate_name(&self.name, true)?;
        if let Some(a) = &self.as_name {
            crate::model::validate_name(a, true)?;
        }
        Kind::parse(&self.kind)?;
        if never_sendable_kind(&self.kind) {
            return Err(never(format!("a {} is never sent", self.kind)));
        }
        Delivery::parse(&self.delivery)?;
        Delivery::parse(&self.ceiling)?;
        if self.hosts.len() > 32 {
            return Err(VaultError::bad_request("too_many_hosts", "at most 32 sites"));
        }
        if let Some(i) = &self.inject {
            i.validate()?;
        }
        if let Some(t) = self.ttl_secs {
            if !(TTL_MIN_SECS..=TTL_MAX_SECS).contains(&t) {
                return Err(VaultError::bad_request("bad_ttl", "--ttl is 1 hour to 90 days"));
            }
        }
        if self.description.chars().count() > 500 {
            return Err(VaultError::bad_request("bad_description", "descriptions are at most 500 characters"));
        }
        Ok(())
    }

    pub fn kind(&self) -> Result<Kind> {
        Kind::parse(&self.kind)
    }

    /// Does this item carry `agent` delivery (a peer must know it)?
    pub fn uses_agent(&self) -> bool {
        self.delivery == Delivery::Agent.as_str() || self.ceiling == Delivery::Agent.as_str()
    }

    /// The name it lands under.
    pub fn landed_name(&self) -> &str {
        self.as_name.as_deref().unwrap_or(&self.name)
    }

    /// Wildcard sites or body injection: only a person can land it, since
    /// a system `put` refuses both (H11).
    pub fn needs_person(&self) -> bool {
        self.hosts.iter().any(|h| h.contains("*.") || h.contains('*'))
            || self.inject.as_ref().is_some_and(|i| i.uses_body())
    }

    /// The landed copy's delivery and ceiling (H12, as fixed 2026-10-28:
    /// a copy lands in a form the receiving agent can actually use).
    ///
    /// - The ceiling is the lower of the sender's and `env`, never `api`.
    /// - The delivery is **the sender's own delivery**, capped at that
    ///   ceiling: `env` stays `env`, `file` stays `file`, `api` becomes
    ///   `env`. Exceptions: `fetch` (or `agent` on anything but an ssh key)
    ///   with no sites has nowhere to send the key, so it lands as `file`
    ///   (`k2 vault file --secret NAME`); ssh and TLS keys land as `file`,
    ///   unless the sender served an ssh key only through the agent (item
    ///   3), which stays `agent` so a handoff never makes it readable.
    /// - A sender whose ceiling is below `file` keeps it: the copy is then
    ///   at most what the sender allowed.
    pub fn landing_delivery(&self) -> (Delivery, Delivery) {
        let sender_ceiling = Delivery::parse(&self.ceiling).unwrap_or(Delivery::Fetch);
        let mut ceiling = if sender_ceiling.level() > Delivery::Env.level() { Delivery::Env } else { sender_ceiling };
        if ceiling == Delivery::None || ceiling == Delivery::Proxy {
            ceiling = Delivery::Fetch;
        }
        let sender = Delivery::parse(&self.delivery).unwrap_or(Delivery::Fetch);
        let ssh = self.kind == Kind::SshKey.as_str();
        let key_file = ssh || self.kind == Kind::TlsKey.as_str();
        let mut delivery = match sender {
            Delivery::Agent if ssh => Delivery::Agent,
            _ if key_file => Delivery::File,
            Delivery::Fetch | Delivery::Proxy | Delivery::None | Delivery::Agent => {
                if self.hosts.is_empty() {
                    Delivery::File
                } else {
                    Delivery::Fetch
                }
            }
            Delivery::File => Delivery::File,
            Delivery::Env | Delivery::Api => Delivery::Env,
        };
        if delivery.level() > ceiling.level() {
            delivery = ceiling;
        }
        (delivery, ceiling)
    }

    /// `--ttl`, within this server's own bounds (1 hour to 90 days).
    pub fn ttl(&self) -> Option<i64> {
        self.ttl_secs.map(|t| t.clamp(TTL_MIN_SECS, TTL_MAX_SECS))
    }

    /// The landed copy's expiry: `--ttl` after it was **sent** (not after
    /// a person accepted it), so the receiver keeps it as long as the
    /// sender said and no longer.
    pub fn copy_expires_at(&self, sent: chrono::DateTime<chrono::Utc>) -> Option<chrono::DateTime<chrono::Utc>> {
        self.ttl().map(|t| sent + chrono::Duration::seconds(t))
    }

    /// A pending copy waits [`PENDING_DAYS`], or less when `--ttl` ends
    /// sooner: a copy that would land already expired is never offered.
    pub fn pending_expires_at(&self, sent: chrono::DateTime<chrono::Utc>) -> chrono::DateTime<chrono::Utc> {
        let wait = sent + chrono::Duration::days(PENDING_DAYS);
        match self.copy_expires_at(sent) {
            Some(x) if x < wait => x,
            _ => wait,
        }
    }
}

/// How an agent uses a secret delivered to it as `d` (the stamp message,
/// `k2 vault incoming accept`, refusals). Names only, never a value.
pub fn use_hint(d: Delivery, name: &str) -> String {
    use_hint_for(d, name, true)
}

/// [`use_hint`] for a secret whose sites are known (2026-10-30, "say how
/// to use it"): fetch is named only for an HTTP key that has sites; a
/// fetch secret with none says nothing can use it yet. File names the
/// spawn copy in `$K2_SECRETS_DIR` and `k2 vault sync`; env names the
/// variable and the forms that work in a running session.
pub fn use_hint_for(d: Delivery, name: &str, has_sites: bool) -> String {
    // The brand's command and product (k2 and K2 in brand k2, byte for byte).
    let (c, p) = (k2_brand::CLI_NAME, k2_brand::PRODUCT_NAME);
    match d {
        Delivery::Fetch | Delivery::Proxy if has_sites => format!("{c} vault fetch --secret {name} <url> ({p} adds it to the request)"),
        Delivery::Fetch | Delivery::Proxy => format!(
            "nothing yet: it has no sites, so fetch can't send it anywhere; for a tool that reads it, it must be delivered as a file ({c} vault delivery {name} file)"
        ),
        Delivery::Agent => "ssh and git sign with it on $SSH_AUTH_SOCK (it is never shown)".to_string(),
        Delivery::File => format!(
            "file: $K2_SECRETS_DIR/{name} (run {c} vault sync if it isn't there yet), or {c} vault file --secret {name} for a short-lived 0600 copy; pass the file, never the value (some-tool --code - < \"$K2_SECRETS_DIR/{name}\")"
        ),
        Delivery::Env => format!(
            "env: ${} in new sessions; in this one, {c} vault env-file --secret {name} (docker/podman --env-file) or {c} vault file --secret {name} (a short-lived 0600 file)",
            crate::delivery::default_env_name(name)
        ),
        Delivery::Api => format!("{c} vault get {name}"),
        Delivery::None => "it isn't delivered to agents; ask your owner".to_string(),
    }
}

/// One end of a sealed handoff.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Party {
    /// Federation fingerprint (SHA-256 of the SPKI).
    pub fingerprint: String,
    #[serde(default)]
    pub host: String,
    pub workspace_id: String,
    #[serde(default)]
    pub handle: String,
    /// `agent:<ws>/<sid>` | `owner` | `connect:<user>` (sender only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub actor: String,
    pub vault_id: String,
}

/// `k2-vault-handoff/1`: what the receiving vault opens.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffPayload {
    pub format: String,
    pub delivery_id: String,
    pub created_at: String,
    pub transport_expires_at: String,
    pub from: Party,
    pub to: Party,
    pub item: HandoffItem,
    pub value_b64: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// Hex Ed25519 key the inner signature is checked against (self-asserted).
    #[serde(default)]
    pub source_public_key: String,
}

impl Drop for HandoffPayload {
    fn drop(&mut self) {
        self.value_b64.zeroize();
    }
}

impl HandoffPayload {
    /// A payload to seal (the vault fills `format` and the signing key).
    pub fn new(delivery_id: &str, from: Party, to: Party, item: HandoffItem, value: &SecretBytes, note: String, reply_to: Option<String>) -> HandoffPayload {
        let now = chrono::Utc::now();
        HandoffPayload {
            format: FORMAT.into(),
            delivery_id: delivery_id.to_string(),
            created_at: now.to_rfc3339(),
            transport_expires_at: (now + chrono::Duration::seconds(TRANSPORT_TTL_SECS)).to_rfc3339(),
            from,
            to,
            item,
            value_b64: STANDARD.encode(value.expose()),
            note,
            reply_to,
            source_public_key: String::new(),
        }
    }

    pub fn value(&self) -> Result<SecretBytes> {
        STANDARD
            .decode(&self.value_b64)
            .map(SecretBytes::new)
            .map_err(|_| VaultError::bad_request("bad_handoff", "bad value encoding"))
    }
}

/// One row of the `handoff` table (§6.3): names, never a value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HandoffRecord {
    pub delivery_id: String,
    /// `in` | `out` (`ask_in` | `ask_out` reserved for asks).
    pub direction: String,
    /// `pending` | `held` | `landed` | `declined` | `expired` | `unsent` |
    /// `unknown` | `refused`
    pub status: String,
    /// The receiving workspace (`in`) or the sending one (`out`).
    pub local_workspace_id: String,
    /// The other end: `sales` (same server) or `sales::rosson.k2.dev`.
    pub peer_addr: String,
    pub peer_fp: Option<String>,
    pub sender_actor: String,
    pub source_vault_id: Option<String>,
    pub name: String,
    pub landed_name: Option<String>,
    pub kind: String,
    pub note: String,
    pub reply_to: Option<String>,
    pub item: HandoffItem,
    pub secret_id: Option<String>,
    pub version: Option<u32>,
    /// Why it pends (`not_allowed`, `clash`, `person_given`, `needs_person`,
    /// `resend`, `remote_instruction_off`) or was refused (an error code).
    pub reason: Option<String>,
    /// The Thread card a pending copy posted: `<conversation>/<card id>`.
    pub card: Option<String>,
    pub created_at: String,
    pub decided_at: Option<String>,
    pub decided_by: Option<String>,
    /// Pending: when it expires. Landed: the copy's own expiry (`--ttl`).
    pub expires_at: Option<String>,
}

/// What a receiving daemon hands the vault (§5.1 step 4–6, §5.2 step 6).
/// The daemon decides `auto_land` from its gates (accept-from, H16
/// connection, a reply to an ask).
#[derive(Debug, Clone)]
pub struct Incoming {
    pub delivery_id: String,
    pub workspace_id: String,
    pub peer_addr: String,
    pub peer_fp: Option<String>,
    pub sender_actor: String,
    pub source_vault_id: Option<String>,
    pub item: HandoffItem,
    pub note: String,
    pub reply_to: Option<String>,
    /// The sender may land straight in (allow-listed, or a reply to this
    /// workspace's own ask).
    pub auto_land: bool,
    /// Cross server with the receiver's remote-instruct opt-in off (R4):
    /// always pending.
    pub remote_off: bool,
    /// Shown in the landed copy's description: `sales on rosson.k2.dev`.
    pub sender_label: String,
}

/// The receiving vault's answer.
#[derive(Debug, Clone)]
pub struct Received {
    pub record: HandoffRecord,
    /// The landed secret (status `landed`).
    pub meta: Option<SecretMeta>,
}

/// A person's decision on a pending copy (§4.5).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    /// `accept` | `decline`
    pub action: String,
    /// Accept as another name.
    #[serde(default, rename = "as")]
    pub as_name: Option<String>,
    /// Accept over an existing secret of that name (a new version).
    #[serde(default)]
    pub replace: bool,
}

/// One accept-from entry (§7.3): `ws:<id>`, `agent::host` or `team:<id>`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AcceptEntry {
    pub workspace_id: String,
    pub sender: String,
    pub added_by: String,
    pub added_at: String,
}

/// A person's standing yes (0.46.11): the agent of `workspace_id` may send
/// the person-given secret `secret_id` to `to` (`agent::host`, an agent on
/// another server) without asking each time. Only an Owner or Admin person
/// writes one; any send under it is still sealed to that server's vault.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SendAllowEntry {
    pub workspace_id: String,
    pub secret_id: String,
    pub to: String,
    pub added_by: String,
    pub added_at: String,
}

/// An agent on another server: `agent::host` (or `agent@host`), lowercased.
pub fn normalise_remote_agent(s: &str) -> Result<String> {
    let bad = || VaultError::bad_request("bad_address", "name an agent on another server: agent::host");
    let t = s.trim();
    if t.starts_with("ws:") || t.starts_with("team:") {
        return Err(bad());
    }
    normalise_sender(t).map_err(|_| bad())
}

/// A peer's vault, learned from its signed vault-recipient statement (H3).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PeerVault {
    pub peer_fp: String,
    pub vault_id: String,
    pub recipient: String,
    pub features: Vec<String>,
    pub fetched_at: String,
}

/// Normalise an accept-from sender: `ws:<id>`, `team:<id>`, or a federated
/// `agent::host` (lowercased; `agent@host` accepted).
pub fn normalise_sender(s: &str) -> Result<String> {
    let t = s.trim();
    if t == "*" || t.ends_with(":*") || t.starts_with("*::") {
        return Err(VaultError::bad_request("no_wildcard", "accept-from takes one sender at a time (no * in this version)"));
    }
    let ok_part = |p: &str| !p.is_empty() && p.len() <= 253 && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    if let Some(id) = t.strip_prefix("ws:") {
        if ok_part(id) && !id.contains(':') {
            return Ok(format!("ws:{id}"));
        }
    } else if let Some(id) = t.strip_prefix("team:") {
        if ok_part(id) && !id.contains(':') {
            return Ok(format!("team:{id}"));
        }
    } else {
        let low = t.to_ascii_lowercase();
        let (a, h) = match low.split_once("::") {
            Some(x) => x,
            None => low.split_once('@').unwrap_or(("", "")),
        };
        if ok_part(a) && ok_part(h) && !a.contains(':') && !h.contains("::") {
            return Ok(format!("{a}::{h}"));
        }
    }
    Err(VaultError::bad_request("bad_sender", "a sender is ws:<workspace id>, team:<group id> or agent::host"))
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    payload: String,
    sig: String,
}

/// What the opener knows from the outer, authenticated envelope.
#[derive(Debug, Clone, Copy)]
pub struct OpenExpect<'a> {
    /// This server's federation fingerprint.
    pub local_fingerprint: &'a str,
    /// The peer the federation signature authenticated (H5).
    pub peer_fingerprint: &'a str,
    /// The delivery id the outer envelope named.
    pub delivery_id: &'a str,
}

fn bad(hint: &str) -> VaultError {
    VaultError::bad_request("bad_handoff", hint.to_string())
}

impl LocalVault {
    /// Sign and seal a handoff to the receiving vault's recipient (H1: the
    /// value is sealed to the vault's age key, never to a federation key).
    pub fn handoff_seal(&self, target: &Recipient, payload: &mut HandoffPayload) -> Result<Vec<u8>> {
        payload.format = FORMAT.into();
        payload.from.vault_id = self.vault_id().to_string();
        payload.source_public_key = crate::crypto::hex(&self.engine_public_key(ENGINE, SIGNING)?);
        if !valid_delivery_id(&payload.delivery_id) {
            return Err(bad("delivery ids are hd_<uuid>"));
        }
        payload.item.validate()?;
        check_value(payload.value()?.expose())?;
        let mut p = serde_json::to_string(&*payload).map_err(|_| VaultError::internal("handoff json"))?;
        let sig = self.engine_sign(ENGINE, SIGNING, p.as_bytes())?;
        let sealed = Sealed { payload: p.clone(), sig: crate::crypto::hex(&sig) };
        let mut body = serde_json::to_vec(&sealed).map_err(|_| VaultError::internal("handoff json"))?;
        p.zeroize();
        let out = agefmt::encrypt(&[*target], &body);
        body.zeroize();
        Ok(out)
    }

    /// Open a sealed handoff made for this vault (§5.2 step 3): decrypt
    /// with the carry identity; the format, this vault id, this server's
    /// fingerprint, the authenticated peer, the outer delivery id, the
    /// transport expiry and the inner signature must all match.
    pub fn handoff_open(&self, file: &[u8], expect: OpenExpect<'_>) -> Result<HandoffPayload> {
        let id = self.carry_identity()?;
        let raw = agefmt::decrypt(&id, file)?;
        let sealed: Sealed = serde_json::from_slice(raw.expose()).map_err(|_| bad("not a sealed handoff"))?;
        let payload: HandoffPayload = serde_json::from_str(&sealed.payload).map_err(|_| bad("not a sealed handoff"))?;
        if payload.format != FORMAT {
            return Err(bad("unknown handoff format"));
        }
        let pk: [u8; 32] = crate::crypto::unhex(&payload.source_public_key)
            .and_then(|v| v.try_into().ok())
            .ok_or_else(|| bad("bad source key"))?;
        let sig: [u8; 64] = crate::crypto::unhex(&sealed.sig).and_then(|v| v.try_into().ok()).ok_or_else(|| bad("bad signature"))?;
        if !crate::engine::verify(&pk, sealed.payload.as_bytes(), &sig) {
            return Err(VaultError::tamper("the handoff's signature doesn't match"));
        }
        if payload.to.vault_id != self.vault_id() {
            return Err(VaultError::forbidden("carry_not_for_this_vault", "this handoff was sealed for another vault"));
        }
        if expect.local_fingerprint.is_empty() || payload.to.fingerprint != expect.local_fingerprint {
            return Err(VaultError::forbidden("handoff_not_for_this_server", "this handoff was made for another server"));
        }
        if expect.peer_fingerprint.is_empty() || payload.from.fingerprint != expect.peer_fingerprint {
            return Err(VaultError::forbidden("handoff_sender_mismatch", "the sealed sender isn't the server that signed the envelope"));
        }
        if payload.delivery_id != expect.delivery_id || !valid_delivery_id(&payload.delivery_id) {
            return Err(bad("the delivery id doesn't match the envelope"));
        }
        let exp = chrono::DateTime::parse_from_rfc3339(&payload.transport_expires_at).map_err(|_| bad("bad transport expiry"))?;
        if chrono::Utc::now() > exp {
            return Err(VaultError::forbidden("handoff_expired", "this sealed handoff expired in transit (they open for 10 minutes)"));
        }
        payload.item.validate()?;
        check_value(payload.value()?.expose())?;
        Ok(payload)
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
