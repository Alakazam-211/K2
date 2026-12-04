//! The registry wire layer of the Stalwart management client
//! ([`super::StalwartClient`]): the request envelope and the pure parsers
//! of its replies, moved out of `jmap.rs` as they were.

use super::{
    AdminCredentials, AppPasswordInfo, AuthBanRate, CreatedAppPassword, DkimSignature, IpListEntry,
    SecuritySettings, CREATE_TAG, JMAP_CORE_CAPABILITY, STALWART_CAPABILITY,
};

/// ✔ LIVE-VERIFIED: the Bootstrap object is a singleton whose JMAP id
/// is literally the string `"singleton"`.
pub(super) const BOOTSTRAP_SINGLETON_ID: &str = "singleton";

/// `x:SystemSettings` singleton — live `defaultHostname` (SMTP banner)
/// after bootstrap. Same literal id as Bootstrap / MtaOutboundStrategy.
pub(super) const SYSTEM_SETTINGS_SINGLETON_ID: &str = "singleton";

/// Stalwart 0.16 `x:Certificate/set` create: PEM as Text value +
/// SecretText secret (not File paths — ProtectHome cannot read
/// `~/.k2/certs`).
pub(super) fn certificate_create_args(chain_pem: &str, key_pem: &str) -> serde_json::Value {
    serde_json::json!({
        "create": {
            CREATE_TAG: {
                "certificate": { "@type": "Text", "value": chain_pem },
                "privateKey": { "@type": "Text", "secret": key_pem },
            }
        }
    })
}

/// A Stalwart Domain's `certificateManagement`, as K2 reads it (CAL43).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CertManagement {
    /// No Stalwart ACME for this Domain.
    Manual,
    /// Stalwart ACME. `subject_alternative_names` empty = Stalwart's
    /// default name set (the C24 hazard).
    Automatic {
        acme_provider_id: String,
        subject_alternative_names: Vec<String>,
    },
    /// An `@type` this daemon does not know.
    Other(String),
}

/// Outcome of [`StalwartClient::lock_acme_cert_names_to_mail_host`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CertNamesLock {
    /// The Domain is `Manual` — Stalwart orders nothing for it.
    NotAutomatic,
    /// Already exactly `[host]`; nothing written.
    AlreadyLocked,
    /// Written; `previous` is the list it replaced (empty = default set).
    Locked { previous: Vec<String> },
}

pub(super) fn normalize_cert_host(hostname: &str) -> Result<String, String> {
    let host = hostname.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err("cert-name lock: empty mail hostname".to_string());
    }
    Ok(host)
}

/// True when `sans` is exactly one name equal to `host` (case and
/// trailing dot ignored).
pub fn sans_locked_to(sans: &[String], host: &str) -> bool {
    let want = host.trim().trim_end_matches('.');
    sans.len() == 1 && sans[0].trim().trim_end_matches('.').eq_ignore_ascii_case(want)
}

/// The CAL43 `x:Domain/set` update: `Automatic` with the SAME
/// `acmeProviderId` and exactly one SAN. Stalwart's registry `Map`
/// serializes as a JSON set (`{"name": true}`, `types/map.rs`); a name
/// with a dot is used verbatim (`acme/order.rs` `build_domains`).
pub(super) fn cert_names_lock_update_args(
    domain_id: &str,
    acme_provider_id: &str,
    host: &str,
) -> serde_json::Value {
    let mut sans = serde_json::Map::new();
    sans.insert(host.to_string(), serde_json::Value::Bool(true));
    serde_json::json!({
        "update": {
            domain_id: {
                "certificateManagement": {
                    "@type": "Automatic",
                    "acmeProviderId": acme_provider_id,
                    "subjectAlternativeNames": sans,
                }
            }
        }
    })
}

/// The K2-issuer `x:Domain/set` update: `certificateManagement` →
/// `Manual`, and nothing else on the Domain (Stalwart's `Manual` variant
/// carries no fields — `registry/schema/structs.rs` `CertificateManagement`).
pub(super) fn cert_management_manual_args(domain_id: &str) -> serde_json::Value {
    serde_json::json!({
        "update": {
            domain_id: { "certificateManagement": { "@type": "Manual" } }
        }
    })
}

/// The `id`s of a `*/get` reply's `list` (empty list = Ok(empty)).
pub(super) fn parse_get_list_ids(method: &str, args: &serde_json::Value) -> Result<Vec<String>, String> {
    let list = args
        .get("list")
        .and_then(|v| v.as_array())
        .ok_or_else(|| format!("{method}: reply has no list: {args}"))?;
    Ok(list
        .iter()
        .filter_map(|e| e.get("id").and_then(|v| v.as_str()))
        .map(str::to_string)
        .collect())
}

/// Pure `x:Domain/get` parser for `certificateManagement`. The SAN
/// list is read from the registry set form (`{"name": true}`); a JSON
/// array of strings is accepted too. Anything else is a loud Err.
pub(super) fn parse_domain_get_cert_management(
    id: &str,
    args: &serde_json::Value,
) -> Result<CertManagement, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)))
        .ok_or_else(|| format!("x:Domain/get: domain '{id}' not in the reply list"))?;
    let cm = entry
        .get("certificateManagement")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            format!("x:Domain/get: domain '{id}' has no certificateManagement object")
        })?;
    let typ = cm.get("@type").and_then(|v| v.as_str()).unwrap_or("");
    match typ {
        "Manual" => Ok(CertManagement::Manual),
        "Automatic" => {
            let provider = cm
                .get("acmeProviderId")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    format!("x:Domain/get: domain '{id}' Automatic cert config has no acmeProviderId")
                })?;
            let sans = match cm.get("subjectAlternativeNames") {
                None | Some(serde_json::Value::Null) => Vec::new(),
                Some(serde_json::Value::Object(m)) => m
                    .iter()
                    .filter(|(_, v)| v.as_bool() == Some(true))
                    .map(|(k, _)| k.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .collect(),
                Some(serde_json::Value::Array(a)) => a
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
                Some(other) => {
                    return Err(format!(
                        "x:Domain/get: domain '{id}' subjectAlternativeNames has an \
                         unexpected shape: {other}"
                    ))
                }
            };
            Ok(CertManagement::Automatic {
                acme_provider_id: provider.to_string(),
                subject_alternative_names: sans,
            })
        }
        "" => Err(format!(
            "x:Domain/get: domain '{id}' certificateManagement has no '@type'"
        )),
        other => Ok(CertManagement::Other(other.to_string())),
    }
}

/// Outcome of [`StalwartClient::default_certificate_state`] (CAL44).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultCertificate {
    /// `defaultCertificateId` names a Certificate that exists.
    Present(String),
    /// `defaultCertificateId` is unset.
    Unset,
    /// `defaultCertificateId` names a Certificate that is gone (Stalwart
    /// deletes expired certificates; the id is then dangling).
    Missing(String),
}

/// One stored Certificate as [`StalwartClient::certificate_list`] reads it.
/// Never carries the private key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateInfo {
    pub id: String,
    /// The certificate's names, as Stalwart parsed them from the PEM.
    pub names: Vec<String>,
    pub not_before: i64,
    pub not_after: i64,
    pub issuer: String,
}

/// Pure `x:Certificate/get` parser. A row K2 can't read is a loud Err: the
/// caller decides what the default certificate should be from these, so it
/// must never decide from half an answer.
pub(super) fn parse_certificate_list(args: &serde_json::Value) -> Result<Vec<CertificateInfo>, String> {
    let list = args
        .get("list")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "x:Certificate/get: no list in the reply".to_string())?;
    list.iter()
        .map(|e| {
            let id = e
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| format!("x:Certificate/get: a row has no id: {e}"))?;
            let date = |key: &str| {
                e.get(key)
                    .and_then(|v| v.as_str())
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.timestamp())
                    .ok_or_else(|| {
                        format!("x:Certificate/get: '{id}' has no readable {key}: {:?}", e.get(key))
                    })
            };
            let names = match e.get("subjectAlternativeNames") {
                Some(serde_json::Value::Object(m)) => m
                    .iter()
                    .filter(|(_, v)| v.as_bool() == Some(true))
                    .map(|(k, _)| k.trim().to_string())
                    .collect(),
                Some(serde_json::Value::Array(a)) => a
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .collect(),
                other => {
                    return Err(format!(
                        "x:Certificate/get: '{id}' subjectAlternativeNames has an unexpected \
                         shape: {other:?}"
                    ))
                }
            };
            Ok(CertificateInfo {
                id: id.to_string(),
                names,
                not_before: date("notValidBefore")?,
                not_after: date("notValidAfter")?,
                issuer: e.get("issuer").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// Pure `x:SystemSettings/get` parser: the singleton's
/// `defaultCertificateId` (null / absent / empty = `None`).
pub(super) fn parse_default_certificate_id(args: &serde_json::Value) -> Result<Option<String>, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| {
            a.iter()
                .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(SYSTEM_SETTINGS_SINGLETON_ID))
                .or_else(|| a.first())
        })
        .ok_or_else(|| "x:SystemSettings/get: no singleton in the reply list".to_string())?;
    match entry.get("defaultCertificateId") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s.trim().to_string())),
        Some(other) => Err(format!(
            "x:SystemSettings/get: defaultCertificateId is not a string id: {other}"
        )),
    }
}

/// Pure `*/get` parser: `true` when `id` is in `list`, `false` when it
/// is in `notFound`; anything else is a loud Err.
pub(super) fn parse_get_has_id(method: &str, id: &str, args: &serde_json::Value) -> Result<bool, String> {
    let listed = args
        .get("list")
        .and_then(|v| v.as_array())
        .is_some_and(|a| a.iter().any(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)));
    if listed {
        return Ok(true);
    }
    let not_found = args
        .get("notFound")
        .and_then(|v| v.as_array())
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(id)));
    if not_found {
        return Ok(false);
    }
    Err(format!("{method}: '{id}' is in neither list nor notFound"))
}

/// Point the SystemSettings singleton at a planted Certificate id.
pub(super) fn default_certificate_id_args(cert_id: &str) -> serde_json::Value {
    serde_json::json!({
        "update": {
            SYSTEM_SETTINGS_SINGLETON_ID: { "defaultCertificateId": cert_id }
        }
    })
}

/// ✔ LIVE-VERIFIED: the MtaOutboundStrategy singleton uses the same
/// literal id.
pub(super) const OUTBOUND_STRATEGY_SINGLETON_ID: &str = "singleton";

/// The loopback bind for the permanent plain-HTTP mgmt listener (the
/// supervisor's `STALWART_MGMT_URL` counterpart).
pub(super) const STALWART_MGMT_BIND: &str = "127.0.0.1:8180";

/// Bootstrap/recovery HTTP bind while we still need :8080.
/// Never `*:8080` / `[::]:8080`.
pub(super) const STALWART_SETUP_BIND: &str = super::supervisor::STALWART_SETUP_BIND;

/// The JMAP `using` capabilities for registry (`x:*`) calls.
/// ✔ LIVE-VERIFIED v0.16.10: `urn:stalwart:jmap`.
const JMAP_REGISTRY_USING: [&str; 2] = [JMAP_CORE_CAPABILITY, STALWART_CAPABILITY];

/// Pure envelope builder for a single registry method call.
pub(super) fn registry_envelope(method: &str, args: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "using": JMAP_REGISTRY_USING,
        "methodCalls": [[method, args, "0"]],
    })
}

/// Pure response unwrapper: extract the first `methodResponses` entry,
/// require it to answer `method` (a JMAP-level failure answers
/// `error`), and return its arguments. Errors are one-line and name
/// the method + the server's error type/description.
pub(super) fn parse_method_response(
    method: &str,
    resp: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let first = resp
        .get("methodResponses")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_array())
        .ok_or_else(|| format!("{method}: reply has no methodResponses — not a JMAP response?"))?;
    let name = first.first().and_then(|v| v.as_str()).unwrap_or("");
    let args = first.get(1).cloned().unwrap_or(serde_json::Value::Null);
    if name == method {
        return Ok(args);
    }
    if name == "error" {
        let etype = args.get("type").and_then(|v| v.as_str()).unwrap_or("unknown");
        let desc = args
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("no description");
        return Err(format!("{method}: JMAP error '{etype}': {desc}"));
    }
    Err(format!("{method}: unexpected method response '{name}'"))
}

/// Format a JMAP SetError (`{type, description?}`) into one line.
pub(super) fn set_error_line(err: &serde_json::Value) -> String {
    let etype = err.get("type").and_then(|v| v.as_str()).unwrap_or("unknown");
    match err.get("description").and_then(|v| v.as_str()) {
        Some(d) => format!("{etype}: {d}"),
        None => etype.to_string(),
    }
}

/// Pure `/set` reply guard: any non-empty `notCreated`/`notUpdated`/
/// `notDestroyed` map is a loud Err carrying the server's SetError
/// excerpt (a partially-applied listener plan must never read as ok).
pub(super) fn expect_set_clean(method: &str, args: &serde_json::Value) -> Result<(), String> {
    for reject in ["notCreated", "notUpdated", "notDestroyed"] {
        if let Some(map) = args.get(reject).and_then(|v| v.as_object()) {
            if !map.is_empty() {
                let detail = serde_json::to_string(map).unwrap_or_default();
                let excerpt: String = detail.chars().take(200).collect();
                return Err(format!("{method}: {reject}: {excerpt}"));
            }
        }
    }
    Ok(())
}

/// Pure `x:Bootstrap/set` reply parser: `updated.singleton` carries
/// the provisioned admin `{username, secret}` (✔ live-verified);
/// `notUpdated` surfaces the server's SetError verbatim.
pub(super) fn parse_bootstrap_updated(args: &serde_json::Value) -> Result<AdminCredentials, String> {
    if let Some(updated) = args
        .get("updated")
        .and_then(|v| v.get(BOOTSTRAP_SINGLETON_ID))
    {
        let username = updated
            .get("username")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let secret = updated
            .get("secret")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        return match (username, secret) {
            (Some(u), Some(s)) => Ok(AdminCredentials {
                username: u.to_string(),
                secret: s.to_string(),
            }),
            _ => Err(
                "x:Bootstrap/set: updated but no admin credentials in the reply — \
                 was an external directory configured?"
                    .to_string(),
            ),
        };
    }
    if let Some(err) = args
        .get("notUpdated")
        .and_then(|v| v.get(BOOTSTRAP_SINGLETON_ID))
    {
        return Err(format!("x:Bootstrap/set rejected — {}", set_error_line(err)));
    }
    Err("x:Bootstrap/set: reply has neither updated nor notUpdated for the singleton".to_string())
}

/// One registry network listener (id + name is all the port plan
/// needs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenerInfo {
    pub id: String,
    pub name: String,
}

/// Pure `x:NetworkListener/get` reply parser.
pub(super) fn parse_listeners(args: &serde_json::Value) -> Result<Vec<ListenerInfo>, String> {
    let list = args
        .get("list")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "x:NetworkListener/get: reply has no list".to_string())?;
    list.iter()
        .map(|e| {
            let id = e
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "x:NetworkListener/get: entry without an id".to_string())?;
            let name = e
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            Ok(ListenerInfo { id: id.to_string(), name: name.to_string() })
        })
        .collect()
}

/// One mailbox (folder) of an account — the read path's `--folder`/
/// `--junk` resolution surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailboxInfo {
    pub id: String,
    pub name: String,
    /// The RFC 8621 role (`inbox`/`junk`/`sent`/…) when the mailbox has
    /// one; `None` for user-created folders.
    pub role: Option<String>,
}

/// Pure `Mailbox/get` reply parser: `list` of `{id, name, role}`
/// (roleless folders keep `None`). Entries without an id are skipped
/// (never a hard error — a partial folder list still lets `--folder`
/// resolve).
pub(super) fn parse_mailbox_list(args: &serde_json::Value) -> Vec<MailboxInfo> {
    args.get("list")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|m| {
                    let id = m.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())?;
                    let name = m.get("name").and_then(|v| v.as_str()).unwrap_or_default();
                    let role = m
                        .get("role")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    Some(MailboxInfo { id: id.to_string(), name: name.to_string(), role })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Pure `*/set create` reply parser: our creation tag must appear
/// under `created` with a server-set id — `notCreated` surfaces the
/// server's SetError verbatim.
pub(super) fn parse_set_created_id(method: &str, args: &serde_json::Value) -> Result<String, String> {
    if let Some(created) = args.get("created").and_then(|v| v.get(CREATE_TAG)) {
        return created
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .ok_or_else(|| format!("{method} create: reply has no server-set 'id'"));
    }
    if let Some(err) = args.get("notCreated").and_then(|v| v.get(CREATE_TAG)) {
        return Err(format!("{method} create rejected — {}", set_error_line(err)));
    }
    Err(format!(
        "{method} create: reply has neither created nor notCreated for our tag"
    ))
}

/// Pure `*/set update` reply parser: the id must appear as a key of
/// the `updated` map (RFC 8620: id → server-set props or null);
/// `notUpdated` surfaces the server's SetError.
pub(super) fn parse_set_updated(method: &str, id: &str, args: &serde_json::Value) -> Result<(), String> {
    let updated = args
        .get("updated")
        .and_then(|v| v.as_object())
        .map(|m| m.contains_key(id))
        .unwrap_or(false);
    if updated {
        return Ok(());
    }
    if let Some(err) = args.get("notUpdated").and_then(|v| v.get(id)) {
        return Err(format!("{method} update rejected — {}", set_error_line(err)));
    }
    Err(format!("{method} update: '{id}' not in the updated map"))
}

/// Pure `*/set destroy` reply parser: the id must appear under
/// `destroyed`; `notDestroyed` surfaces the server's SetError.
pub(super) fn parse_set_destroyed(method: &str, id: &str, args: &serde_json::Value) -> Result<(), String> {
    let destroyed = args
        .get("destroyed")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().any(|v| v.as_str() == Some(id)))
        .unwrap_or(false);
    if destroyed {
        return Ok(());
    }
    if let Some(err) = args.get("notDestroyed").and_then(|v| v.get(id)) {
        return Err(format!("{method} destroy rejected — {}", set_error_line(err)));
    }
    Err(format!("{method} destroy: '{id}' not in the destroyed list"))
}

/// Batch destroy: every requested id must land in `destroyed`.
pub(super) fn parse_set_destroyed_many(
    method: &str,
    ids: &[String],
    args: &serde_json::Value,
) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        parse_set_destroyed(method, id, args)?;
        out.push(id.clone());
    }
    Ok(out)
}

/// Pure `x:BlockedIp/get` / `x:AllowedIp/get` list parser.
pub(super) fn parse_ip_list_get(args: &serde_json::Value) -> Vec<IpListEntry> {
    args.get("list")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    let id = e
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())?;
                    let address = e
                        .get("address")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())?;
                    Some(IpListEntry {
                        id: id.to_string(),
                        address: address.to_string(),
                        reason: e
                            .get("reason")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from),
                        created_at: e
                            .get("createdAt")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null),
                        expires_at: e
                            .get("expiresAt")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Pure `x:Security/get` singleton parser for `authBanRate`.
pub(super) fn parse_security_get(args: &serde_json::Value) -> Result<SecuritySettings, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| {
            a.iter().find(|e| {
                e.get("id").and_then(|v| v.as_str()) == Some(SYSTEM_SETTINGS_SINGLETON_ID)
            })
        });
    let Some(entry) = entry else {
        return Err("x:Security/get: singleton not in the reply list".to_string());
    };
    let auth_ban_rate = match entry.get("authBanRate") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => {
            let count = v
                .get("count")
                .and_then(|c| c.as_u64())
                .ok_or_else(|| "x:Security/get: authBanRate missing count".to_string())?;
            let period = v
                .get("period")
                .and_then(|p| p.as_u64())
                .ok_or_else(|| "x:Security/get: authBanRate missing period".to_string())?;
            Some(AuthBanRate { count, period })
        }
    };
    Ok(SecuritySettings { auth_ban_rate })
}

pub(super) fn parse_domain_get_report_address(
    id: &str,
    args: &serde_json::Value,
) -> Result<Option<String>, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)));
    let Some(entry) = entry else {
        return Err(format!("x:Domain/get: domain '{id}' not in the reply list"));
    };
    match entry.get("reportAddressUri") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => Ok(v
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)),
    }
}

pub(super) fn parse_dkim_get_list(args: &serde_json::Value) -> Result<Vec<DkimSignature>, String> {
    let list = args
        .get("list")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "x:DkimSignature/get: reply has no list".to_string())?;
    let mut out = Vec::with_capacity(list.len());
    for e in list {
        let id = e
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "x:DkimSignature/get: entry has no id".to_string())?;
        let selector = e
            .get("selector")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        let type_name = e
            .get("@type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let stage = e
            .get("stage")
            .and_then(|v| v.as_str())
            .unwrap_or("active")
            .to_string();
        let public_key = e
            .get("publicKey")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let next_transition_at = e
            .get("nextTransitionAt")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        out.push(DkimSignature {
            id: id.to_string(),
            selector,
            type_name,
            stage,
            public_key,
            next_transition_at,
        });
    }
    Ok(out)
}



/// Pure `x:AppPassword/set` create parser: `created.k2` must carry
/// server-set `id` + `secret`. `notCreated` surfaces the SetError.
pub(super) fn parse_app_password_created(args: &serde_json::Value) -> Result<CreatedAppPassword, String> {
    if let Some(created) = args.get("created").and_then(|v| v.get(CREATE_TAG)) {
        let id = created
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "x:AppPassword/set create: no server-set 'id'".to_string())?;
        let secret = created
            .get("secret")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "x:AppPassword/set create: no secret in reply".to_string())?;
        return Ok(CreatedAppPassword {
            id: id.to_string(),
            secret: secret.to_string(),
        });
    }
    if let Some(err) = args.get("notCreated").and_then(|v| v.get(CREATE_TAG)) {
        return Err(format!(
            "x:AppPassword/set create rejected — {}",
            set_error_line(err)
        ));
    }
    Err("x:AppPassword/set create: reply has neither created nor notCreated for our tag".to_string())
}

/// Pure `x:AppPassword/get` list parser. Drops `secret` even if the
/// engine sent it.
pub(super) fn parse_app_password_list(args: &serde_json::Value) -> Vec<AppPasswordInfo> {
    args.get("list")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    let id = e
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())?;
                    Some(AppPasswordInfo {
                        id: id.to_string(),
                        description: e
                            .get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        created_at: e
                            .get("createdAt")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}



/// Pure `x:Domain/get` reply parser: find our id in `list` and return
/// its non-empty `dnsZoneFile`.
pub(super) fn parse_domain_get_zonefile(
    id: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)));
    let Some(entry) = entry else {
        return Err(format!("x:Domain/get: domain '{id}' not in the reply list"));
    };
    entry
        .get("dnsZoneFile")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| format!("x:Domain/get: domain '{id}' has no dnsZoneFile"))
}

/// Pure `x:Account/get` reply parser: our id's `quotas` object.
pub(super) fn parse_account_get_quotas(id: &str, args: &serde_json::Value) -> Result<serde_json::Value, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)));
    let Some(entry) = entry else {
        return Err(format!("x:Account/get: account '{id}' not in the reply list"));
    };
    match entry.get("quotas") {
        Some(q) if q.is_object() => Ok(q.clone()),
        Some(q) if q.is_null() => Ok(serde_json::json!({})),
        _ => Err(format!("x:Account/get: account '{id}' has no quotas object")),
    }
}

/// Stalwart 0.16 `EmailAlias` (`name` local-part + `domainId`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailAlias {
    pub name: String,
    pub domain_id: String,
    pub enabled: bool,
}

/// Alias of [`EmailAlias`] — next-cli lists used this name.
pub type AccountAlias = EmailAlias;

/// `x:Account` `@type: User` slice used by alias add/list/remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountUser {
    pub id: String,
    pub name: String,
    pub domain_id: String,
    pub aliases: Vec<EmailAlias>,
}

/// Index-keyed object (`"0"|"1"|…`) — a JSON array is `invalidPatch`.
pub fn aliases_to_index_map(aliases: &[EmailAlias]) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for (i, a) in aliases.iter().enumerate() {
        map.insert(
            i.to_string(),
            serde_json::json!({
                "name": a.name,
                "domainId": a.domain_id,
                "enabled": a.enabled,
            }),
        );
    }
    serde_json::Value::Object(map)
}

pub fn parse_email_aliases(v: Option<&serde_json::Value>) -> Vec<EmailAlias> {
    let Some(v) = v else {
        return Vec::new();
    };
    if v.is_null() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(arr) = v.as_array() {
        for e in arr {
            if let Some(a) = parse_one_email_alias(e) {
                out.push(a);
            }
        }
        return out;
    }
    if let Some(obj) = v.as_object() {
        let mut keys: Vec<&String> = obj.keys().collect();
        keys.sort_by_key(|k| k.parse::<usize>().unwrap_or(usize::MAX));
        for k in keys {
            if let Some(a) = parse_one_email_alias(&obj[k]) {
                out.push(a);
            }
        }
    }
    out
}

fn parse_one_email_alias(v: &serde_json::Value) -> Option<EmailAlias> {
    let name = v
        .get("name")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_ascii_lowercase();
    let domain_id = v
        .get("domainId")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let enabled = v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true);
    Some(EmailAlias {
        name,
        domain_id,
        enabled,
    })
}

/// Collision vs another User's primary `name@domainId` or EmailAlias.
/// Own account id is excluded (idempotent add on self).
pub fn alias_collides(
    mailbox_account_id: &str,
    alias_local: &str,
    domain_id: &str,
    users: &[AccountUser],
) -> bool {
    let local = alias_local.trim().to_ascii_lowercase();
    for u in users {
        if u.id == mailbox_account_id {
            continue;
        }
        if u.name.eq_ignore_ascii_case(&local) && u.domain_id == domain_id {
            return true;
        }
        if u
            .aliases
            .iter()
            .any(|a| a.name == local && a.domain_id == domain_id)
        {
            return true;
        }
    }
    false
}

fn parse_account_user_entry(e: &serde_json::Value) -> Option<AccountUser> {
    let id = e.get("id").and_then(|v| v.as_str())?.to_string();
    let name = e
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let domain_id = e
        .get("domainId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Some(AccountUser {
        id,
        name,
        domain_id,
        aliases: parse_email_aliases(e.get("aliases")),
    })
}

pub(super) fn parse_account_get_user(id: &str, args: &serde_json::Value) -> Result<AccountUser, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)));
    let Some(entry) = entry else {
        return Err(format!("x:Account/get: account '{id}' not in the reply list"));
    };
    parse_account_user_entry(entry)
        .ok_or_else(|| format!("x:Account/get: account '{id}' has no id"))
}

pub(super) fn parse_account_get_users(args: &serde_json::Value) -> Result<Vec<AccountUser>, String> {
    let list = args
        .get("list")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "x:Account/get: reply has no list".to_string())?;
    Ok(list.iter().filter_map(parse_account_user_entry).collect())
}

/// `x:MailingList/get` row. Recipients is a set object on the wire.
#[derive(Debug, Clone, PartialEq)]
pub struct MailingListInfo {
    pub id: String,
    pub name: String,
    pub domain_id: String,
    pub email_address: Option<String>,
    pub recipients: serde_json::Value,
    pub description: Option<String>,
}

/// `x:QueuedMessage/get` row.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedMessageInfo {
    pub id: String,
    pub next_retry: Option<String>,
    pub return_path: Option<String>,
    pub recipients: serde_json::Value,
}

pub(super) fn parse_domain_get_catchall(
    id: &str,
    args: &serde_json::Value,
) -> Result<Option<String>, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)));
    let Some(entry) = entry else {
        return Err(format!("x:Domain/get: domain '{id}' not in the reply list"));
    };
    match entry.get("catchAllAddress") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                Ok(Some(t.to_string()))
            }
        }
        Some(_) => Err(format!(
            "x:Domain/get: domain '{id}' catchAllAddress is not a string or null"
        )),
    }
}

/// Sieve body for `k2-forward`. Dest is quoted; keep uses `:copy`.
#[cfg(test)]
pub fn k2_forward_script(dest: &str, keep: bool) -> String {
    let quoted = sieve_quote(dest);
    if keep {
        format!("require [\"copy\"];\nredirect :copy {quoted};\n")
    } else {
        format!("redirect {quoted};\n")
    }
}

#[cfg(test)]
fn sieve_quote(addr: &str) -> String {
    let escaped = addr.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

#[cfg(test)]
fn sieve_unquote(s: &str) -> Option<String> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        return Some(inner.replace("\\\"", "\"").replace("\\\\", "\\"));
    }
    if !s.is_empty() {
        return Some(s.to_string());
    }
    None
}

#[cfg(test)]
pub fn parse_k2_forward_script(src: &str) -> Option<(String, bool)> {
    let mut dest = None;
    let mut keep = false;
    for line in src.lines() {
        let t = line.trim().trim_end_matches(';').trim();
        if let Some(rest) = t.strip_prefix("redirect") {
            let rest = rest.trim();
            if let Some(addr) = rest.strip_prefix(":copy") {
                keep = true;
                dest = sieve_unquote(addr.trim());
            } else {
                dest = sieve_unquote(rest);
            }
        }
    }
    dest.map(|d| (d, keep))
}

pub(super) fn parse_account_get_aliases(
    id: &str,
    args: &serde_json::Value,
) -> Result<Vec<AccountAlias>, String> {
    let entry = args
        .get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)));
    let Some(entry) = entry else {
        return Err(format!("x:Account/get: account '{id}' not in the reply list"));
    };
    Ok(parse_alias_list(entry.get("aliases")))
}

fn parse_alias_list(v: Option<&serde_json::Value>) -> Vec<AccountAlias> {
    let Some(v) = v else {
        return Vec::new();
    };
    if let Some(arr) = v.as_array() {
        return arr.iter().filter_map(parse_one_alias).collect();
    }
    if let Some(obj) = v.as_object() {
        return obj.values().filter_map(parse_one_alias).collect();
    }
    Vec::new()
}

fn parse_one_alias(v: &serde_json::Value) -> Option<AccountAlias> {
    let name = v.get("name").and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty())?;
    let domain_id = v
        .get("domainId")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let enabled = v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true);
    Some(AccountAlias {
        name: name.to_string(),
        domain_id,
        enabled,
    })
}

pub(super) fn parse_mailing_list_get(args: &serde_json::Value) -> Vec<MailingListInfo> {
    args.get("list")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    let id = e.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())?;
                    Some(MailingListInfo {
                        id: id.to_string(),
                        name: e
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        domain_id: e
                            .get("domainId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        email_address: e
                            .get("emailAddress")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string),
                        recipients: e
                            .get("recipients")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({})),
                        description: e
                            .get("description")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `x:QueuedMessage/get` reply → the `envId` of `id` (absent, `null`,
/// empty or `notFound`: `None`).
pub(super) fn parse_queued_env_id(id: &str, args: &serde_json::Value) -> Option<String> {
    args.get("list")?
        .as_array()?
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id))?
        .get("envId")?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn parse_queued_message_get(args: &serde_json::Value) -> Vec<QueuedMessageInfo> {
    args.get("list")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    let id = e.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())?;
                    Some(QueuedMessageInfo {
                        id: id.to_string(),
                        next_retry: e
                            .get("nextRetry")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        return_path: e
                            .get("returnPath")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        recipients: e
                            .get("recipients")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({})),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn parse_mailbox_share_with(id: &str, args: &serde_json::Value) -> Option<serde_json::Value> {
    let entry = args.get("list").and_then(|v| v.as_array()).and_then(|a| {
        a.iter()
            .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id))
    })?;
    entry.get("shareWith").cloned()
}

/// Recipients set-object `{addr: true, …}` — never a JSON array.
pub fn recipients_set_object(addrs: &[String]) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for a in addrs {
        map.insert(a.clone(), serde_json::json!(true));
    }
    serde_json::Value::Object(map)
}

/// Parse recipients whether the engine served a set object or (wrongly)
/// an array. Always return unique lowercase addresses.
pub fn recipients_addrs(v: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            if val.as_bool() == Some(true) || val.is_object() {
                let t = k.trim().to_ascii_lowercase();
                if !t.is_empty() && !out.contains(&t) {
                    out.push(t);
                }
            }
        }
    } else if let Some(arr) = v.as_array() {
        for e in arr {
            if let Some(s) = e.as_str() {
                let t = s.trim().to_ascii_lowercase();
                if !t.is_empty() && !out.contains(&t) {
                    out.push(t);
                }
            }
        }
    }
    out
}

/// Keys of a registry set object (`{"<id>": true}`; also accepts an
/// array of ids). Ids are case-sensitive — never lowercased.
pub fn set_object_keys(v: Option<&serde_json::Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    match v {
        Some(serde_json::Value::Object(obj)) => {
            for (k, val) in obj {
                if val.as_bool() != Some(false) && !val.is_null() && !out.contains(k) {
                    out.push(k.clone());
                }
            }
        }
        Some(serde_json::Value::Array(arr)) => {
            for e in arr {
                if let Some(s) = e.as_str() {
                    if !out.iter().any(|o| o == s) {
                        out.push(s.to_string());
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Pure `x:Account/get` reply parser: our id's `name`.
pub(super) fn parse_account_get_name(id: &str, args: &serde_json::Value) -> Result<String, String> {
    args.get("list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id)))
        .and_then(|e| e.get("name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| format!("x:Account/get: account '{id}' not found or has no name"))
}

/// The marker the retire rename embeds (idempotence + recognizability
/// in Stalwart's own admin views).
pub(super) const RETIRED_MARKER: &str = "-k2r-";

/// Pure retire-rename builder: `<local>-k2r-<unix>` truncated so the
/// local part stays within the RFC's 64-char budget (⚠ module-header
/// item a: the server-side limit itself was not probed).
pub fn retired_local_part(local: &str, unix: i64) -> String {
    let suffix = format!("{RETIRED_MARKER}{unix}");
    let keep = 64usize.saturating_sub(suffix.len());
    let base: String = local.chars().take(keep).collect();
    format!("{base}{suffix}")
}

pub(super) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A Stalwart domain the S2 create call just made: the server-set id;
/// `dns_zone_file` is filled by the engine impl's post-create poll
/// (the create reply itself carries only the id — ✔ live-verified).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedDomain {
    pub id: String,
    pub dns_zone_file: Option<String>,
}

/// One smart-host outbound route (PRD §8.3): what Stalwart needs to
/// relay a domain's outbound mail through the owner's SMTP provider.
/// The password is the RESOLVED secret (the caller resolves the
/// `mail_relay_configs.secret_ref` through the secret store) — it
/// lives only for the duration of the apply call and is never logged.
pub struct RelayRoute {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    /// true = implicit TLS (:465-style); false = STARTTLS.
    pub implicit_tls: bool,
}

/// The MtaRoute object name for one domain's relay (dots → dashes so
/// the name reads cleanly in Stalwart's own views; also the expression
/// literal).
pub fn relay_route_name(domain: &str) -> String {
    format!("k2-relay-{}", domain.replace('.', "-"))
}

/// Pure parser: find a named object's id in a `*/get` reply list.
pub(super) fn parse_named_object_id(args: &serde_json::Value, name: &str) -> Option<String> {
    args.get("list")?
        .as_array()?
        .iter()
        .find(|e| e.get("name").and_then(|v| v.as_str()) == Some(name))
        .and_then(|e| e.get("id"))
        .and_then(|v| v.as_str())
        .map(String::from)
}

/// Pure rewrite of the outbound strategy `route` expression
/// (`{match: {"0": {if, then}, …}, else}` — ✔ live-verified shape):
/// drop any existing match for `domain`, then (when `route_name` is
/// `Some`) append `sender_domain == '<domain>'` → `'<route_name>'`.
/// Existing rules (the `is_local_domain(rcpt_domain)` local rule
/// first) keep their relative order.
pub fn rewrite_route_expression(
    expr: &serde_json::Value,
    domain: &str,
    route_name: Option<&str>,
) -> Result<serde_json::Value, String> {
    let else_ = expr
        .get("else")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "route expression has no 'else'".to_string())?;
    let our_if = format!("sender_domain == '{domain}'");
    let mut matches: Vec<(usize, serde_json::Value)> = Vec::new();
    if let Some(m) = expr.get("match").and_then(|v| v.as_object()) {
        for (k, v) in m {
            let idx: usize = k.parse().map_err(|_| {
                format!("route expression match has a non-numeric key '{k}'")
            })?;
            matches.push((idx, v.clone()));
        }
    }
    matches.sort_by_key(|(i, _)| *i);
    let mut kept: Vec<serde_json::Value> = matches
        .into_iter()
        .map(|(_, v)| v)
        .filter(|v| v.get("if").and_then(|s| s.as_str()) != Some(our_if.as_str()))
        .collect();
    if let Some(name) = route_name {
        kept.push(serde_json::json!({ "if": our_if, "then": format!("'{name}'") }));
    }
    let map: serde_json::Map<String, serde_json::Value> = kept
        .into_iter()
        .enumerate()
        .map(|(i, v)| (i.to_string(), v))
        .collect();
    Ok(serde_json::json!({ "match": map, "else": else_ }))
}
