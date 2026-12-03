//! `/cli/vault/*` — the K2 vault (`prd-k2-vault-v1.md` §15, §22.3, §23.1).
//!
//! Callers (`vault::actor`):
//! - owner token and Owner/Admin logins: everything on `user` secrets;
//!   widening is audited (KV16; VS1 is deferred, so the owner token keeps
//!   owner rights in 0.45.2). Reveal-class actions need a confirm token.
//! - Member logins: their workspaces' secrets, no widening, no reveal.
//! - agent and K2 shell-tab passports: their own workspace (+ grants);
//!   §11.2 limits; never confirm, reveal, recovery or key operations.
//! - app passes / API keys: refused.
//!
//! Values travel only in POST bodies (`valueB64`), never in a URL; a
//! `value` query parameter is refused (`value_on_argv`). No response
//! carries a `system` value. Responses carry a `user` value only for
//! `get` (an `api` grant) and `reveal` (owner confirm).

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use k2_vault::inject::{self, Enc as SignEnc, Inject, Sign};
use k2_vault::vault::VaultStatus;
use k2_vault::{
    Actor, AuditQuery, Consumer, ConsumerKind, Delivery, GrantRequest, HumanProof, Kind, ListFilter, LocalVault,
    Namespace, PolicyPatch, PutMode, PutRequest, Scope, ScopeKind, SecretBytes, SecretMeta, SecretStore,
    Selector, Use, VaultError,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::vault::actor::{Channel, VaultCaller};
use k2_core::brand::{CLI_NAME, LOGIN_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

/// The computer's own user check for the vault's first-setup steps.
pub(crate) mod presence;
/// The owner answers their own terminal's vault confirm from the phone
/// (0.46.17).
pub(crate) mod phone;

pub const STATUS: &str = "/cli/vault/status";
pub const LIST: &str = "/cli/vault/list";
pub const SHOW: &str = "/cli/vault/show";
pub const REQUESTS: &str = "/cli/vault/requests";
pub const DOCTOR: &str = "/cli/vault/doctor";
pub const AUDIT: &str = "/cli/vault/audit";
pub const PRESETS: &str = "/cli/vault/presets";

pub const SET: &str = "/cli/vault/set";
pub const ROTATE: &str = "/cli/vault/rotate";
pub const POLICY: &str = "/cli/vault/policy";
pub const GRANT: &str = "/cli/vault/grant";
pub const REVOKE: &str = "/cli/vault/revoke";
pub const DISABLE: &str = "/cli/vault/disable";
pub const ENABLE: &str = "/cli/vault/enable";
pub const DESTROY: &str = "/cli/vault/destroy";
pub const GET: &str = "/cli/vault/get";
pub const CONFIRM_START: &str = "/cli/vault/confirm/start";
pub const CONFIRM_FINISH: &str = "/cli/vault/confirm/finish";
pub const CONFIRM_PASSWORD_SET: &str = "/cli/vault/confirm-password/set";
pub const REVEAL: &str = "/cli/vault/reveal";
pub const RECOVERY_SHOW_ONCE: &str = "/cli/vault/recovery/show-once";
pub const RECOVERY_CONFIRM: &str = "/cli/vault/recovery/confirm";
pub const RECOVERY_ROTATE: &str = "/cli/vault/recovery/rotate";
pub const KEK_ROTATE: &str = "/cli/vault/kek/rotate";
pub const REKEY: &str = "/cli/vault/rekey";
pub const ROLLBACK: &str = "/cli/vault/rollback";
pub const RESTORE: &str = "/cli/vault/restore";
/// Open a vault that failed to open at boot, now (people only; it may
/// show the Keychain prompt once). The way back after a cancelled prompt.
pub const OPEN: &str = "/cli/vault/open";
/// prd-vault-gaps-v1 item 3: an ssh key's `.pub` line, and its agent
/// settings (rate limits, forwarded signing).
pub const PUBLIC_KEY: &str = "/cli/vault/public-key";
pub const AGENT_POLICY: &str = "/cli/vault/agent-policy";

/// Readable routes (passports allowed where marked in `is_agent_verb`).
pub const READ_ROUTES: &[&str] = &[STATUS, LIST, SHOW, REQUESTS, DOCTOR, AUDIT, PRESETS, PUBLIC_KEY];

/// POST-only routes.
pub const POST_ROUTES: &[&str] = &[
    SET,
    ROTATE,
    POLICY,
    GRANT,
    REVOKE,
    DISABLE,
    ENABLE,
    DESTROY,
    GET,
    CONFIRM_START,
    CONFIRM_FINISH,
    CONFIRM_PASSWORD_SET,
    REVEAL,
    RECOVERY_SHOW_ONCE,
    RECOVERY_CONFIRM,
    RECOVERY_ROTATE,
    KEK_ROTATE,
    REKEY,
    ROLLBACK,
    RESTORE,
    AGENT_POLICY,
    OPEN,
];

/// Routes no passport (agent or K2 shell tab) may reach (KV14 DENY).
pub const PASSPORT_DENIED: &[&str] = &[
    CONFIRM_START,
    CONFIRM_FINISH,
    CONFIRM_PASSWORD_SET,
    REVEAL,
    RECOVERY_SHOW_ONCE,
    RECOVERY_CONFIRM,
    RECOVERY_ROTATE,
    KEK_ROTATE,
    REKEY,
    ROLLBACK,
    RESTORE,
    OPEN,
    // VU-B1: backups and who can open the vault are a person's.
    crate::vault_use_routes::BACKUP,
    crate::vault_use_routes::BACKUP_RECIPIENT,
    // prd-vault-gaps-v1 item 4: a root unit's credential is a person's call
    // (Q8: no permission card in v1).
    crate::vault_systemd_routes::SYSTEMD_CRED,
    crate::vault_systemd_routes::SYSTEMD_CRED_REMOVE,
];

/// The only vault routes a `k2 job` run's passport may use (item 5).
pub const JOB_ROUTES: &[&str] =
    &[STATUS, GET, crate::vault_use_routes::FETCH, crate::vault_use_routes::ENV_FILE, crate::vault_use_routes::FILE];

/// Request bodies are small JSON (fetch bodies above 64 KiB go by file).
pub const MAX_BODY: usize = 96 * 1024;

pub fn is_route(path: &str) -> bool {
    READ_ROUTES.contains(&path)
        || crate::migrate_secrets_routes::is_route(path)
        || POST_ROUTES.contains(&path)
        || crate::vault_use_routes::is_route(path)
        || crate::vault_run_routes::is_route(path)
        || crate::vault_handoff_routes::is_route(path)
        || crate::vault_systemd_routes::is_route(path)
        || crate::vault_sshkey_routes::is_route(path)
}

pub fn is_post_route(path: &str) -> bool {
    POST_ROUTES.contains(&path)
        || crate::migrate_secrets_routes::is_post_route(path)
        || crate::vault_use_routes::is_post_route(path)
        || crate::vault_run_routes::is_post_route(path)
        || crate::vault_handoff_routes::is_post_route(path)
        || crate::vault_systemd_routes::is_post_route(path)
        || crate::vault_sshkey_routes::is_post_route(path)
}

// ── responses ───────────────────────────────────────────────────────

pub(crate) fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        202 => "202 Accepted",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        410 => "410 Gone",
        413 => "413 Payload Too Large",
        422 => "422 Unprocessable Entity",
        423 => "423 Locked",
        429 => "429 Too Many Requests",
        501 => "501 Not Implemented",
        502 => "502 Bad Gateway",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

pub fn refuse(e: &VaultError) -> CliResponse {
    CliResponse {
        status: status_line(e.status),
        content_type: "application/json",
        body: json!({ "error": { "code": e.code, "hint": e.hint } }).to_string(),
    }
}

/// `k2 vault delivery NAME file|env` refused to an agent that may not widen
/// that secret: the refusal also names the secret and the delivery, so the
/// permission-card wrapper can teach `k2 permission request vault.delivery
/// secret=NAME delivery=…` (2026-10-28). Same code and hint as before; the
/// two extra fields appear only on that refusal.
fn refuse_policy(e: &VaultError, c: &VaultCaller, body: &[u8]) -> CliResponse {
    if e.code != "vault_owner_confirm_required" || !c.is_passport() {
        return refuse(e);
    }
    let b: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let name = b.get("name").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    let d = b.get("delivery").and_then(Value::as_str).filter(|d| crate::permission::actions::vault::CHOICES.contains(d));
    match (name, d) {
        (Some(n), Some(d)) => CliResponse {
            status: status_line(e.status),
            content_type: "application/json",
            body: json!({ "error": { "code": e.code, "hint": e.hint, "secret": n, "delivery": d } }).to_string(),
        },
        _ => refuse(e),
    }
}

/// `k2 publish secret add` / `k2 vault grant --to service:` refused to an
/// agent, where a card can do it ([`share_card_for`]): the refusal also names
/// the secret, the service and the delivery, so the permission-card wrapper
/// can teach `k2 permission request vault.share-service …`. Every other
/// refusal, and this one with cards off, is byte for byte what it was.
fn refuse_grant(vault: &LocalVault, c: &VaultCaller, body: &[u8], e: &VaultError) -> CliResponse {
    if let Some(r) = grant_out_of_reach(c, body, e) {
        return r;
    }
    if e.code != "vault_owner_confirm_required" || !c.is_passport() {
        return refuse(e);
    }
    let asked = (|| {
        let b: GrantBody = parse(body).ok()?;
        let label = b.to.as_deref()?.strip_prefix("service:")?;
        let m = vault.meta(&selector(c, &b.sel).ok()?, &c.actor).ok()?;
        let delivery = grant_delivery(&b, || Ok(m.default_delivery)).ok()?;
        share_card_for(c, &m, delivery).then_some(())?;
        let service = crate::permission::actions::vault::own_service(c.workspace_id()?, label)?.name;
        let mut out = json!({ "code": e.code, "hint": e.hint, "secret": m.name, "service": service, "as": delivery.as_str() });
        if let Some(n) = b.env_name.as_deref() {
            out["envName"] = json!(n);
        }
        if let Some(n) = b.file_name.as_deref() {
            out["fileName"] = json!(n);
        }
        Some(out)
    })();
    match asked {
        Some(error) => CliResponse { status: status_line(e.status), content_type: "application/json", body: json!({ "error": error }).to_string() },
        None => refuse(e),
    }
}

/// The refusal code for an agent's `k2 vault grant NAME --to ws:<itself>`
/// of a secret it can't see (0.46.11): the card `vault.grant-server` asks a
/// person to share a server secret with it.
pub const GRANT_OUT_OF_REACH: &str = "grant_out_of_reach";

/// An agent granting itself a secret it can't see: a server secret no one
/// shared with it, or a name that isn't anywhere it can look. One answer
/// whether or not the server secret exists (V20): this never reads the
/// vault. A secret in the agent's own workspace that isn't there stays
/// `not_found`, with how to ask for a server one. `None`: any other
/// refusal, unchanged.
fn grant_out_of_reach(c: &VaultCaller, body: &[u8], e: &VaultError) -> Option<CliResponse> {
    if e.code != "not_found" || e.hint != "no such secret" {
        return None;
    }
    let own = c.workspace_id()?;
    let b: GrantBody = parse(body).ok()?;
    if b.sel.id.as_deref().is_some_and(|x| !x.is_empty()) || b.sel.reference.as_deref().is_some_and(|x| !x.is_empty()) {
        return None;
    }
    let Ok(Selector::Name { namespace: Namespace::User, scope, name }) = selector(c, &b.sel) else { return None };
    if !(scope.kind == ScopeKind::Server || (scope.kind == ScopeKind::Workspace && scope.id == own)) {
        return None;
    }
    let to = b.to.as_deref()?.trim().strip_prefix("ws:")?;
    if to != own && crate::vault::workspace_id(to).as_deref() != Some(own) {
        return None;
    }
    let how = b.delivery.as_deref().filter(|d| crate::permission::actions::vault_grant_server::HOWS.contains(d));
    let as_flag = how.map(|d| format!(" --as {d}")).unwrap_or_default();
    if scope.kind == ScopeKind::Workspace {
        // Its own workspace has no such secret (it may still be waiting in
        // k2 vault incoming): still not_found, with the way to a server one.
        let mut to_flag = format!(" --to ws:{to}");
        to_flag.push_str(&as_flag);
        let hint = format!(
            "no secret named {name} in your workspace (one sent to you may still be waiting: {CLI_NAME} vault incoming). If a person keeps {name} on the server, ask for it: {CLI_NAME} vault grant {name} --scope server{to_flag}"
        );
        return Some(CliResponse { status: status_line(404), content_type: "application/json", body: json!({ "error": { "code": "not_found", "hint": hint } }).to_string() });
    }
    let label = crate::vault::workspace_label(own);
    let hint = if k2_core::permission::gate::enabled_for(own) {
        format!(
            "you can't see a server secret named {name}: it isn't shared with you, or there is no such secret ({PRODUCT_NAME} doesn't say which). If {name} is in your own workspace, it's yours already: leave out --scope server. A person can share it with you on a card: run the line below. Then {PRODUCT_NAME} says how to use it."
        )
    } else {
        format!(
            "you can't see a server secret named {name}: it isn't shared with you, or there is no such secret ({PRODUCT_NAME} doesn't say which). If {name} is in your own workspace, it's yours already: leave out --scope server. Ask your person (an Owner or Admin) to share it with you: in Settings → Vault, Share on {name}, with {label}; or from their own terminal (Terminal or iTerm, not a {PRODUCT_NAME} terminal): {CLI_NAME} vault grant {name} --scope server --to ws:{label}{as_flag}"
        )
    };
    let mut error = json!({ "code": GRANT_OUT_OF_REACH, "hint": hint, "secret": name });
    if let Some(d) = how {
        error["as"] = json!(d);
    }
    Some(CliResponse { status: status_line(403), content_type: "application/json", body: json!({ "error": error }).to_string() })
}

fn ok(v: Value) -> CliResponse {
    CliResponse::ok_json(v.to_string())
}

pub fn too_large() -> CliResponse {
    refuse(&VaultError::new("body_too_large", 413, "request bodies here are at most 96 KiB; send larger fetch bodies as a file"))
}

fn err(code: &'static str, status: u16, hint: impl Into<String>) -> VaultError {
    VaultError::new(code, status, hint)
}

// ── body shapes ─────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sel {
    pub id: Option<String>,
    pub name: Option<String>,
    /// `workspace` | `server` | `session`
    pub scope: Option<String>,
    pub workspace: Option<String>,
    pub session: Option<String>,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    #[serde(default)]
    pub system: bool,
}

pub(crate) fn parse<T: for<'de> Deserialize<'de> + Default>(body: &[u8]) -> Result<T, VaultError> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| err("bad_json", 400, format!("bad request body: {}", e.classify_str())))
}

trait ClassifyStr {
    fn classify_str(&self) -> &'static str;
}

impl ClassifyStr for serde_json::Error {
    fn classify_str(&self) -> &'static str {
        // Never echo body text (it may hold a value).
        match self.classify() {
            serde_json::error::Category::Io => "io",
            serde_json::error::Category::Syntax => "not valid JSON",
            serde_json::error::Category::Data => "a field has the wrong type",
            serde_json::error::Category::Eof => "truncated JSON",
        }
    }
}

/// The scope a request names, with the caller's defaults.
pub fn scope_for(c: &VaultCaller, scope: Option<&str>, workspace: Option<&str>, session: Option<&str>) -> Result<Scope, VaultError> {
    let ws_id = |w: Option<&str>| -> Result<String, VaultError> {
        match (w, c.workspace_id()) {
            (Some(w), _) if !w.trim().is_empty() => {
                crate::vault::workspace_id(w).ok_or_else(|| VaultError::not_found(format!("no workspace named {w}")))
            }
            (_, Some(own)) => Ok(own.to_string()),
            _ => Err(err("workspace_required", 400, "name the workspace (--scope ws:<name>)")),
        }
    };
    match scope.unwrap_or("") {
        "server" => Ok(Scope::server()),
        "session" => {
            let s = session
                .map(str::to_string)
                .or_else(|| c.session_id.clone())
                .ok_or_else(|| err("session_required", 400, "chat secrets need a session"))?;
            Ok(Scope::session(s))
        }
        "workspace" | "ws" => Ok(Scope::workspace(ws_id(workspace)?)),
        // K2's own secrets by engine (`--scope engine:sew`, voice rooms PRD
        // v1.9 §2.7: `k2 vault reveal sew-launch-key --scope engine:sew`).
        // Always the `system` namespace ([`selector`]); only K2 changes
        // those, and only the listed ones are ever revealed.
        e if e.starts_with("engine:") => {
            let id = &e["engine:".len()..];
            if id.is_empty() || id.len() > 32 || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
                return Err(err("bad_scope", 400, format!("unknown engine in scope {e}")));
            }
            Ok(Scope::engine(id))
        }
        "" => {
            if workspace.is_some() || c.workspace_id().is_some() {
                Ok(Scope::workspace(ws_id(workspace)?))
            } else {
                Ok(Scope::server())
            }
        }
        other => Err(err("bad_scope", 400, format!("unknown scope {other} (workspace, server or session)"))),
    }
}

pub fn selector(c: &VaultCaller, s: &Sel) -> Result<Selector, VaultError> {
    if let Some(id) = s.id.as_deref().filter(|x| !x.is_empty()) {
        return Ok(Selector::Id(id.to_string()));
    }
    if let Some(r) = s.reference.as_deref().filter(|x| !x.is_empty()) {
        return crate::vault::selector_for_ref(r);
    }
    let name = s.name.as_deref().filter(|x| !x.is_empty()).ok_or_else(|| err("name_required", 400, "name the secret"))?;
    let scope = scope_for(c, s.scope.as_deref(), s.workspace.as_deref(), s.session.as_deref())?;
    // An engine scope only ever holds K2's own (`system`) secrets.
    let system = s.system || scope.kind == ScopeKind::Engine;
    Ok(Selector::Name {
        namespace: if system { Namespace::System } else { Namespace::User },
        scope,
        name: name.to_string(),
    })
}

fn decode_value(b64: Option<&str>) -> Result<SecretBytes, VaultError> {
    let s = b64.ok_or_else(|| err("value_required", 400, concat!("send the value on stdin (", cli_name!(), " vault set NAME < file)")))?;
    let v = base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|_| err("bad_value", 400, "valueB64 isn't base64"))?;
    Ok(SecretBytes::new(v))
}

pub fn meta_json(m: &SecretMeta) -> Value {
    let mut v = serde_json::to_value(m).unwrap_or(Value::Null);
    if let Value::Object(o) = &mut v {
        o.insert("ref".into(), json!(crate::vault::display_ref(m)));
        o.insert("agentCanSee".into(), json!(m.agent_can_see()));
        // One of K2's own secrets a person may reveal (Sew's recovery key):
        // Settings → Vault offers Reveal on its row.
        if k2_vault::policy::person_revealable(m.namespace, &m.scope, &m.name) {
            o.insert("personReveal".into(), json!(true));
        }
        if m.scope.kind == ScopeKind::Workspace {
            o.insert("workspace".into(), json!(crate::vault::workspace_label(&m.scope.id)));
        }
        let hosts: Vec<Value> = m
            .hosts
            .iter()
            .map(|h| {
                let host = h.split("://").nth(1).and_then(|x| x.rsplit_once(':')).map(|x| x.0).unwrap_or(h);
                let (_a, u, mixed) = k2_vault::hosts::display_host(host.trim_start_matches("*."));
                json!({ "origin": h, "unicode": u, "mixedScript": mixed })
            })
            .collect();
        o.insert("hostsDisplay".into(), Value::Array(hosts));
        // A refreshing sign-in: whether it still works (§6.2).
        if m.inject.as_ref().and_then(|i| i.sign.as_ref()).is_some_and(Sign::is_oauth_refresh) {
            if let Ok(v) = crate::vault::get() {
                o.insert("oauth".into(), oauth_json(v.oauth_status(&m.id)));
            }
        }
        // A copy another agent sent (prd-agent-secret-handoff-v1 §6.3):
        // who, from where, when, and the delivery id.
        if let Some(id) = m.origin.strip_prefix(k2_vault::handoff::ORIGIN_PREFIX) {
            if let Some(v) = crate::vault::get().ok() {
                if let Ok(r) = v.handoff_get(id, "in") {
                    // A: the ceiling a person accepted it at (absent when
                    // no person decided it).
                    let accepted = v.handoff_accepted_ceiling(m).map(|d| d.as_str());
                    o.insert(
                        "handoff".into(),
                        json!({ "deliveryId": r.delivery_id, "from": r.peer_addr, "at": r.created_at, "decidedBy": r.decided_by, "acceptedCeiling": accepted }),
                    );
                }
            }
        }
    }
    v
}

/// A sign-in's state for `list` and `show`. Never a token.
pub(crate) fn oauth_json(status: Result<Option<k2_vault::vault::OauthStatus>, VaultError>) -> Value {
    match status {
        Ok(Some(s)) if s.is_expired() => json!({ "state": "expired", "message": "expired: sign in again", "lastError": s.last_error, "updatedAt": s.updated_at }),
        Ok(Some(s)) => json!({ "state": "ok", "expiresAt": s.expires_at, "updatedAt": s.updated_at }),
        Ok(None) => json!({ "state": "ok" }),
        Err(e) => json!({ "state": "unreadable", "message": e.hint }),
    }
}

fn status_json(st: &VaultStatus) -> Value {
    let mut v = serde_json::to_value(st).unwrap_or(Value::Null);
    if let Value::Object(o) = &mut v {
        o.insert("honest".into(), json!(honest_line(&st.key_home)));
        o.insert("nonDumpable".into(), json!(crate::vault::non_dumpable()));
        o.insert(
            "adopted".into(),
            json!(crate::vault::adopted()
                .iter()
                .map(|a| json!({ "store": a.store, "moved": a.moved.len(), "kept": a.kept.len(), "errors": a.errors }))
                .collect::<Vec<_>>()),
        );
        o.insert("agentsCanRead".into(), json!(agents_can_read(&st.key_home)));
        o.insert("proxy".into(), crate::vault::proxy::status_json());
        if let Some(line) = newer_rows_line(&st.counts) {
            o.insert("newerRows".into(), json!(line));
        }
        o.insert(
            "legacyCopies".into(),
            json!(concat!("older copies of secrets ", product_name!(), " kept before 0.45.2 may remain in snapshots and backups made before the move")),
        );
        if st.recovery != "confirmed" {
            o.insert(
                "recoveryHint".into(),
                json!(RECOVERY_HINT),
            );
        }
    }
    v
}

/// R2 (PRD vault-gaps): "N secrets need a newer K2", or None when there are
/// none. Rows a newer K2 wrote are skipped here, not fatal.
pub fn newer_rows_line(c: &k2_vault::vault::Counts) -> Option<String> {
    let plural = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let parts: Vec<String> = [
        (c.newer_secrets > 0).then(|| plural(c.newer_secrets, "secret", "secrets")),
        (c.newer_grants > 0).then(|| plural(c.newer_grants, "share", "shares")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        return None;
    }
    let need = if c.newer_secrets + c.newer_grants == 1 { "needs" } else { "need" };
    Some(format!(
        "{} {need} a newer {PRODUCT_NAME}: a newer version wrote them, so this one skips them (not listed, not delivered). Update {PRODUCT_NAME} to use them.",
        parts.join(" and ")
    ))
}

/// Who sets up the recovery key, and where (VS2). People only.
pub const RECOVERY_HINT: &str = concat!("Only you should do this: in the ", product_name!(), " app, Settings → Vault → Set up recovery key, or from your own SSH login or a terminal outside ", product_name!(), ": ", cli_name!(), " vault recovery show-once. Agents: don't run it; tell your owner.");

/// §18 / VS21 per-mode copy.
pub fn honest_line(key_home: &str) -> &'static str {
    match key_home {
        "keychain" => "Secrets are encrypted and never shown to guests, apps or other servers. A secret bound to a site is only ever sent to that site. Every use is logged. The vault's key is in your Mac's Keychain.",
        "keeper" | "keeper+tpm" => "Secrets are encrypted and never shown to guests, apps or other servers. A secret bound to a site is only ever sent to that site. Every use is logged. The vault's key is held by this server's root helper; agents with admin rights can still reach it.",
        "systemd-creds" => concat!("Secrets are encrypted and never shown to guests, apps or other servers. A secret bound to a site is only ever sent to that site. Every use is logged. The vault's key is a system credential, not a file in the home folder; agents on this server can still read it while ", product_name!(), " runs."),
        _ => concat!("Secrets are encrypted and never shown to guests, apps or other servers. A secret bound to a site is only ever sent to that site. Every use is logged. The vault's key is a file on this server that agents can read, and full-disk copies include it. Secrets stay out of chats, logs and copies ", product_name!(), " makes."),
    }
}

fn agents_can_read(key_home: &str) -> &'static str {
    match key_home {
        "keychain" => "prompt",
        _ => "yes",
    }
}

// ── entry points ────────────────────────────────────────────────────

/// Routes only a person answers (accept cards from Home, prd-accept-cards-
/// from-home-v1 §3.3): a secret handoff's decide, the accept-from list and a
/// vault confirm. Matches `k2_core::contract::lint::PERSON_CARD_ROUTES` (Sew's
/// owner handoff is served elsewhere and refuses tunnel ingress already).
pub const PERSON_CARD_ROUTES: &[&str] = &[
    crate::vault_handoff_routes::DECIDE,
    crate::vault_handoff_routes::ACCEPT_FROM,
    CONFIRM_START,
    CONFIRM_FINISH,
];

/// The belt (§3.3 item 2): a request that carries a Garden widget's
/// `origin` marker (a query param, or a key in the JSON body: the decide
/// body ignores unknown fields, AH-A6) never answers a person's card. The
/// wall is structural (a widget frame has no token and no catalog row
/// reaches these routes, locked by the contract lint); this catches a
/// renderer mistake that forwarded widget code's request.
fn refuse_widget_origin(path: &str, c: &VaultCaller, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> Option<CliResponse> {
    if !PERSON_CARD_ROUTES.contains(&path) {
        return None;
    }
    let in_body = serde_json::from_slice::<Value>(body).ok().is_some_and(|v| v.get("origin").is_some());
    if !params.contains_key("origin") && !in_body {
        return None;
    }
    crate::vault_handoff_routes::audit(&c.actor.stamp(), &format!("deny {path}: widget_origin"), ingress);
    Some(refuse(&err(
        "handoff_person_only",
        403,
        concat!("a Garden widget's own code never answers this card; answer it in the agent's Thread (on Home, in ", product_name!(), "'s conversation widget, or on its server)"),
    )))
}

/// Dispatcher entry (TCP and cell socket).
pub fn handle(path: &str, caller: Result<VaultCaller, VaultError>, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    handle_with_peer(path, caller, body, params, ingress, None)
}

/// Vault-socket entry: `not_person` says why the peer isn't a person.
pub fn handle_with_peer(
    path: &str,
    caller: Result<VaultCaller, VaultError>,
    body: &[u8],
    params: &HashMap<String, String>,
    ingress: &str,
    not_person: Option<&'static str>,
) -> CliResponse {
    if path == OPEN {
        match &caller {
            Ok(c) if !c.is_passport() && !c.is_job() => {}
            Ok(_) => {
                return refuse(&err("owner_only", 403, "opening the vault is for a person, in a terminal on this machine or Settings → Vault"));
            }
            Err(e) => return refuse(e),
        }
        return match crate::vault::open_now() {
            Ok(_) => {
                crate::vault::auth_audit("vault-open", "person", "opened", ingress);
                ok(json!({ "open": true }))
            }
            Err(e) => {
                crate::vault::auth_audit("vault-open", "person", &e.code, ingress);
                refuse(&e)
            }
        };
    }
    // Box moves (prd-box-move-carry-v1): an import must work while the
    // vault is closed (BM-A5), so these never wait for an open vault.
    if crate::migrate_secrets_routes::is_route(path) {
        return crate::migrate_secrets_routes::handle(path, caller, body, params, ingress, not_person);
    }
    let vault = match crate::vault::get() {
        Ok(v) => v,
        Err(e) => {
            if path == STATUS {
                return ok(json!({ "open": false, "error": { "code": e.code, "hint": e.hint }, "retry": crate::vault::retry_state() }));
            }
            return refuse(&e);
        }
    };
    handle_on(&vault, path, caller, body, params, ingress, not_person)
}

/// Pure entry over a given vault (tests).
pub fn handle_on(
    vault: &Arc<LocalVault>,
    path: &str,
    caller: Result<VaultCaller, VaultError>,
    body: &[u8],
    params: &HashMap<String, String>,
    ingress: &str,
    not_person: Option<&'static str>,
) -> CliResponse {
    let c = match caller {
        Ok(c) => c,
        Err(e) => return refuse(&e),
    };
    // Values never ride in a URL.
    if params.keys().any(|k| matches!(k.as_str(), "value" | "valueB64" | "secret" | "password")) {
        return refuse(&err("value_on_argv", 400, "values go on stdin, never on the command line or in a URL"));
    }
    if c.is_passport() && PASSPORT_DENIED.contains(&path) {
        return refuse(&err(
            "owner_only",
            403,
            concat!("this is for the owner, from Settings → Vault or a terminal outside ", product_name!(), "; agents can't do it"),
        ));
    }
    // A `k2 job` run (item 5) uses secrets; it never manages them. Granting
    // itself more, or listing the workspace's secrets, would undo Q13.
    if c.is_job() && !JOB_ROUTES.contains(&path) {
        return refuse(&err(
            "job_use_only",
            403,
            concat!("a job uses its granted secrets (", cli_name!(), " vault fetch, env-file, get); managing them is for its workspace's agent or a person"),
        ));
    }
    if let Some(r) = refuse_widget_origin(path, &c, body, params, ingress) {
        return r;
    }
    if crate::vault_use_routes::is_route(path) {
        return crate::vault_use_routes::handle(vault, path, &c, body, params, ingress, not_person);
    }
    if crate::vault_run_routes::is_route(path) {
        return crate::vault_run_routes::handle(vault, path, &c, body);
    }
    if crate::vault_handoff_routes::is_route(path) {
        return crate::vault_handoff_routes::handle(vault, path, &c, body, params, ingress);
    }
    if crate::vault_systemd_routes::is_route(path) {
        return crate::vault_systemd_routes::handle(vault, path, &c, body, params, ingress);
    }
    if crate::vault_sshkey_routes::is_route(path) {
        return crate::vault_sshkey_routes::handle(vault, path, &c, body, params);
    }
    if path == POLICY {
        return match policy(vault, &c, body) {
            Ok(v) => ok(v),
            Err(e) => refuse_policy(&not_found_elsewhere(vault, &c, &requested_sel(body, params), e), &c, body),
        };
    }
    if path == GRANT {
        return match grant(vault, &c, body) {
            Ok(v) => ok(v),
            Err(e) => refuse_grant(vault, &c, body, &not_found_elsewhere(vault, &c, &requested_sel(body, params), e)),
        };
    }
    let r = match path {
        STATUS => {
            let mut s = status_json(&vault.status());
            // prd-box-move-carry-v1: exported for a box move (reads only).
            if let Some(m) = vault.frozen_marker() {
                s["movedOut"] = json!(m);
            }
            // 0.47.0: what the vault setup form shows (`setupForm`): Owners
            // only; `ownerLogins` = this server's Owner logins (empty on a
            // brand-new server: the form then makes one).
            s["setupForm"] = setup_form(vault, &c);
            Ok(s)
        }
        LIST => list(vault, &c, params),
        SHOW => show(vault, &c, params),
        REQUESTS => requests(vault, &c),
        DOCTOR => match params.get("transcripts").map(String::as_str) {
            None => doctor(vault, &c),
            Some("1") => crate::vault::transcripts::doctor(vault, &c),
            Some(_) => Err(err("bad_transcripts_flag", 400, concat!("the only value of transcripts is 1 (", cli_name!(), " vault doctor --transcripts)"))),
        },
        AUDIT => audit(vault, &c, params),
        PRESETS => Ok(json!({ "presets": inject::PRESETS })),
        PUBLIC_KEY => public_key(vault, &c, params),
        AGENT_POLICY => agent_policy(vault, &c, body),
        SET => set(vault, &c, body),
        ROTATE => rotate(vault, &c, body),
        POLICY => policy(vault, &c, body),
        REVOKE => revoke(vault, &c, body),
        DISABLE | ENABLE | DESTROY => status_change(vault, &c, path, body),
        GET => get_value(vault, &c, body),
        CONFIRM_START => confirm_start(vault, &c, body, ingress),
        CONFIRM_FINISH => confirm_finish(vault, &c, body, ingress),
        CONFIRM_PASSWORD_SET => confirm_password_set(vault, &c, body, ingress, not_person),
        REVEAL => reveal(vault, &c, body, ingress),
        RECOVERY_SHOW_ONCE | RECOVERY_ROTATE => recovery_show(vault, &c, path, body, ingress, not_person),
        RECOVERY_CONFIRM => recovery_confirm(vault, &c, body, ingress, not_person),
        KEK_ROTATE | REKEY => key_op(vault, &c, path, body, ingress),
        ROLLBACK => rollback(vault, &c, body, ingress),
        RESTORE => restore(vault, &c, body, ingress, not_person),
        _ => Err(VaultError::not_found("no such vault route")),
    };
    match r {
        Ok(v) => ok(v),
        Err(e) if e.code == crate::vault_use_routes::OUT_OF_REACH => crate::vault_use_routes::refuse_out_of_reach(&e),
        Err(e) if NAMED_ROUTES.contains(&path) => refuse(&not_found_elsewhere(vault, &c, &requested_sel(body, params), e)),
        // The vault setup form's lock: how long to wait, in the refusal
        // itself (the same number `setupForm.lockoutSeconds` shows).
        Err(e) if path == CONFIRM_PASSWORD_SET && e.code == "confirm_locked" => {
            let mut r = refuse(&e);
            let named = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|b| b.get("ownerLogin").and_then(Value::as_str).map(str::to_string))
                .and_then(|u| k2_core::connect_users::lock_retry_after_secs(&u))
                .map(|s| s.max(1) as u64);
            let secs = setup_form(vault, &c)["lockoutSeconds"].as_u64().into_iter().chain(named).max().unwrap_or(60);
            let mut v: Value = serde_json::from_str(&r.body).unwrap_or_else(|_| json!({ "error": {} }));
            v["error"]["lockoutSeconds"] = json!(secs);
            r.body = v.to_string();
            r
        }
        Err(e) => refuse(&e),
    }
}

/// Routes that name one secret (`name` and an optional scope), whose "no
/// such secret" can say where that name does exist.
const NAMED_ROUTES: &[&str] = &[SHOW, PUBLIC_KEY, ROTATE, GRANT, REVOKE, DISABLE, ENABLE, DESTROY, GET];

/// The secret a request names: the JSON body (POST), else the query.
fn requested_sel(body: &[u8], params: &HashMap<String, String>) -> Sel {
    match serde_json::from_slice::<Sel>(body) {
        Ok(s) if s.name.is_some() || s.id.is_some() || s.reference.is_some() => s,
        _ => sel_from_params(params),
    }
}

/// How `--scope` names a secret's scope (`ws:sales`, `server`,
/// `session:<id>`).
fn scope_flag(s: &Scope) -> Option<String> {
    match s.kind {
        ScopeKind::Workspace => Some(format!("ws:{}", crate::vault::workspace_label(&s.id))),
        ScopeKind::Server => Some("server".into()),
        ScopeKind::Session => Some(format!("session:{}", s.id)),
        _ => None,
    }
}

/// K2 Cores field report (2026-10-28): `k2 publish secret add` and
/// `k2 vault show` said only "no such secret" when the name lives in
/// another scope (with no `--scope`, the owner token looks in server scope
/// and an agent in its own workspace). A by-name "no such secret" now names
/// the other scopes that hold that name, among the secrets this caller can
/// see (`list`, so `policy::can_see`), and the `--scope` that reaches it.
/// It never names a scope the caller can't see. Every other error, and a
/// name found nowhere else, is unchanged.
pub(crate) fn not_found_elsewhere(vault: &LocalVault, c: &VaultCaller, s: &Sel, e: VaultError) -> VaultError {
    if e.code != "not_found" || e.hint != "no such secret" {
        return e;
    }
    if s.id.as_deref().is_some_and(|x| !x.is_empty()) || s.reference.as_deref().is_some_and(|x| !x.is_empty()) {
        return e;
    }
    let Some(name) = s.name.as_deref().filter(|n| !n.is_empty()) else { return e };
    let Ok(Selector::Name { namespace, scope: asked, .. }) = selector(c, s) else { return e };
    let filter = ListFilter { include_system: namespace == Namespace::System, scope: None, include_destroyed: false };
    let Ok(items) = vault.list(&filter, &c.actor) else { return e };
    let mut found: Vec<String> = items
        .iter()
        .filter(|m| m.name == name && m.namespace == namespace && m.scope != asked)
        .filter_map(|m| scope_flag(&m.scope))
        .collect();
    found.sort();
    found.dedup();
    let Some(first) = found.first() else { return e };
    let asked = scope_flag(&asked).map(|s| format!("the {s} scope")).unwrap_or_else(|| "this scope".into());
    let how = if found.len() == 1 { format!("pass --scope {first}") } else { "pass --scope with one of them".to_string() };
    VaultError::not_found(format!("no such secret {name} in {asked}; found in {}: {how}", found.join(", ")))
}

// ── reads ───────────────────────────────────────────────────────────

fn list(vault: &LocalVault, c: &VaultCaller, params: &HashMap<String, String>) -> Result<Value, VaultError> {
    let include_system = params.get("system").is_some_and(|v| v == "1" || v == "true");
    let scope = match params.get("scope").map(String::as_str) {
        None | Some("") | Some("all") => None,
        Some(s) => Some(scope_for(c, Some(s), params.get("workspace").map(String::as_str), params.get("session").map(String::as_str))?),
    };
    let f = ListFilter { include_system, scope, include_destroyed: params.get("destroyed").is_some_and(|v| v == "1") };
    let items = vault.list(&f, &c.actor)?;
    let mut out = json!({ "secrets": items.iter().map(meta_json).collect::<Vec<_>>() });
    // K2's own secrets are visible to the owner and Admins only
    // (`policy::can_see`); an agent asking for them got an empty list
    // while `status` counted them. Say how many are hidden and why.
    if include_system && !(c.actor.is_admin_human() || c.actor.is_system()) {
        out["systemHidden"] = json!({ "count": vault.status().counts.system, "why": SYSTEM_HIDDEN_WHY });
    }
    Ok(out)
}

/// Why `k2 vault list --system` shows an agent (or a Member) no K2 system
/// secrets.
pub const SYSTEM_HIDDEN_WHY: &str = concat!(product_name!(), "'s own secrets (mail and database passwords, login slots, signing keys) are used by the daemon only; agents never see them, not even their names, and can't use, grant or change them. The owner or an Admin can list the names from their own terminal (not a ", product_name!(), " terminal): ", cli_name!(), " vault list --system");

pub(crate) fn sel_from_params(params: &HashMap<String, String>) -> Sel {
    Sel {
        id: params.get("id").cloned(),
        name: params.get("name").cloned(),
        scope: params.get("scope").cloned(),
        workspace: params.get("workspace").cloned(),
        session: params.get("session").cloned(),
        reference: params.get("ref").cloned(),
        system: params.get("system").is_some_and(|v| v == "1" || v == "true"),
    }
}

fn show(vault: &LocalVault, c: &VaultCaller, params: &HashMap<String, String>) -> Result<Value, VaultError> {
    let sel = selector(c, &sel_from_params(params))?;
    let m = vault.meta(&sel, &c.actor).inspect_err(|e| {
        // GH#81: a not_found here is what the field report showed. Which
        // passport asked, by id, settles it next time.
        if e.status == 404 {
            k2_core::log_debug!("[vault] show refused not_found for passport session {:?}", c.session_id);
        }
    })?;
    let grants = vault.grants(&sel, &c.actor)?;
    let audit = vault
        .audit(&AuditQuery { secret_id: Some(m.id.clone()), limit: Some(20), ..Default::default() }, &c.actor)
        .unwrap_or_default();
    let grants: Vec<Value> = grants
        .iter()
        .map(|g| {
            let mut v = serde_json::to_value(g).unwrap_or(Value::Null);
            if let Value::Object(o) = &mut v {
                o.insert("consumerLabel".into(), json!(consumer_label(c, &g.consumer)));
            }
            v
        })
        .collect();
    // Where the value lives outside the vault (systemd credentials K2
    // wrote, places noted by hand): names and places only.
    let placements = crate::vault_systemd_routes::placements_for(vault, &m);
    let mut out = json!({ "secret": meta_json(&m), "grants": grants, "audit": audit, "placements": placements });
    // C (2026-10-30): how to use it at the delivery it has. For an agent,
    // the delivery that reaches it (its grants included); else the
    // secret's own. Fetch is named only for an HTTP key with sites.
    let item = c
        .requester()
        .ok()
        .and_then(|who| vault.spawn_items(&who).ok())
        .and_then(|items| items.into_iter().find(|i| i.secret_id == m.id))
        .map(|i| i.delivery);
    // Field report (0.46.10): an agent that sees a server secret it wasn't
    // shared (its workspace may manage the vault) read the secret's own
    // delivery here as its own. Nothing reaches it: say so, and the share.
    use crate::vault_use_routes::Reach;
    let unreached = match crate::vault_use_routes::reach(vault, c, &sel, &m) {
        Some(Reach::Nothing) if item.is_none() => Some("it isn't shared with this workspace".to_string()),
        Some(Reach::Ended(at)) if item.is_none() => Some(format!("its share with this workspace ended at {at}")),
        _ => None,
    };
    let have = match (&unreached, item) {
        (Some(_), _) => Delivery::None,
        (None, Some(d)) => d,
        (None, None) => m.default_delivery,
    };
    out["use"] = json!(match &unreached {
        Some(why) => format!(
            "nothing reaches you yet: {why}. A person shares it: {}",
            crate::vault_use_routes::share_command(c, &m, if m.default_delivery == Delivery::None { Delivery::Fetch } else { m.default_delivery })
        ),
        None => k2_vault::handoff::use_hint_for(have, &m.name, !m.hosts.is_empty()),
    });
    out["delivered"] = json!(have.as_str());
    // A: a person accepted it into this agent's workspace; what the agent
    // may take itself, no owner needed.
    if let Some(t) = [Delivery::Env, Delivery::File]
        .into_iter()
        .filter(|d| d.level() > have.level())
        .find_map(|d| crate::vault_use_routes::take_yourself(vault, c, &m, d))
    {
        out["canTake"] = json!(t);
    }
    // Item 3: an ssh key's agent settings (the defaults when none are set).
    if m.kind == Kind::SshKey {
        out["agentPolicy"] = json!(vault.agent_policy(&m.id)?);
    }
    Ok(out)
}

/// `GET /cli/vault/public-key?name=` (item 3): the `.pub` line of an ssh
/// key the caller can see. Never the private key.
fn public_key(vault: &LocalVault, c: &VaultCaller, params: &HashMap<String, String>) -> Result<Value, VaultError> {
    let sel = selector(c, &sel_from_params(params))?;
    let (m, line, fp) = vault.agent_public_key(&sel, &c.actor)?;
    Ok(json!({ "name": m.name, "publicKey": line, "fingerprint": fp, "secret": meta_json(&m) }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentPolicyBody {
    #[serde(flatten)]
    sel: Sel,
    burst: Option<u32>,
    per_minute: Option<u32>,
    allow_forwarded: Option<bool>,
}

/// `POST /cli/vault/agent-policy` (item 3, `k2 vault agent-limit`): a
/// secret's burst and per-minute signature limits and forwarded signing.
/// Raising a limit or allowing forwarded signing is loosening (an agent
/// can't loosen a secret a person gave it).
fn agent_policy(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: AgentPolicyBody = parse(body)?;
    let sel = selector(c, &b.sel)?;
    if b.burst.is_none() && b.per_minute.is_none() && b.allow_forwarded.is_none() {
        let m = vault.meta(&sel, &c.actor)?;
        if m.kind != Kind::SshKey {
            return Err(err("agent_policy_not_for_kind", 400, "agent limits are for ssh keys"));
        }
        return Ok(json!({ "ok": true, "secret": meta_json(&m), "agentPolicy": vault.agent_policy(&m.id)? }));
    }
    let patch = k2_vault::vault::AgentPolicyPatch { burst: b.burst, per_minute: b.per_minute, allow_forwarded: b.allow_forwarded };
    let (m, p) = vault.set_agent_policy(&sel, patch, &c.actor)?;
    Ok(json!({ "ok": true, "secret": meta_json(&m), "agentPolicy": p }))
}

fn requests(vault: &LocalVault, c: &VaultCaller) -> Result<Value, VaultError> {
    let ws = c.workspace_id().map(str::to_string);
    if ws.is_none() && !c.actor.is_admin_human() && !c.actor.is_member() {
        return Err(err("forbidden", 403, "not allowed"));
    }
    let list = vault.requests(ws.as_deref())?;
    Ok(json!({ "requests": list }))
}

fn audit(vault: &LocalVault, c: &VaultCaller, params: &HashMap<String, String>) -> Result<Value, VaultError> {
    let secret_id = if params.contains_key("name") || params.contains_key("id") || params.contains_key("ref") {
        let sel = selector(c, &sel_from_params(params))?;
        Some(vault.meta(&sel, &c.actor)?.id)
    } else {
        None
    };
    if c.actor.is_member() {
        return Err(err("role_required", 403, "the vault audit needs an Admin or Owner"));
    }
    let q = AuditQuery {
        secret_id,
        since: params.get("since").cloned(),
        workspace_id: None,
        limit: params.get("limit").and_then(|l| l.parse().ok()),
    };
    vault.flush_rollups();
    Ok(json!({ "audit": vault.audit(&q, &c.actor)? }))
}

/// `k2 vault doctor`: key home, recovery, tamper, rotations due, and
/// plaintext `.env` files with sensitive names in workspaces.
/// `k2 vault doctor`: once rows 0.46.3 can't read exist (agent delivery,
/// job grants) or would misread (signed fetch), going back to 0.46.3
/// breaks the vault for every session.
pub fn downgrade_finding(b: &k2_vault::vault::DowngradeBlockers) -> Option<Value> {
    if !b.any() {
        return None;
    }
    let mut parts = vec![];
    if b.agent > 0 {
        parts.push(format!("{} with agent delivery", b.agent));
    }
    if b.job_grants > 0 {
        parts.push(format!("{} job grant(s)", b.job_grants));
    }
    if b.signed > 0 {
        parts.push(format!("{} signed secret(s)", b.signed));
    }
    let mut why = String::new();
    if b.agent + b.job_grants > 0 {
        why.push_str(" 0.46.3 can't read agent delivery or job grants: every list and every session's secrets fail there.");
    }
    if b.signed > 0 {
        why.push_str(" 0.46.3 would send a signed secret's value as a Bearer token.");
    }
    Some(json!({
        "level": "warning",
        "code": "downgrade_breaks_0463",
        "message": format!("Don't go back to {PRODUCT_NAME} 0.46.3: this vault has {}.{why} Stay on 0.46.4 or later.", parts.join(", ")),
        "counts": b,
    }))
}

/// The doctor as the Owner sees it (every workspace), for the SOC 2 report
/// card's in-process reads (`compliance_reads::LiveReads`). Collectors keep
/// only each finding's level and code (and path, made relative).
pub(crate) fn doctor_for_compliance(vault: &LocalVault) -> Result<Value, VaultError> {
    doctor(vault, &VaultCaller { actor: Actor::Owner, channel: Channel::Plain, session_id: None })
}

fn doctor(vault: &LocalVault, c: &VaultCaller) -> Result<Value, VaultError> {
    let st = vault.status();
    let mut findings: Vec<Value> = vec![];
    if st.recovery != "confirmed" {
        let level = if cfg!(target_os = "linux") { "error" } else { "warning" };
        findings.push(json!({
            "level": level,
            "code": "recovery_unconfirmed",
            "message": format!("The vault has no confirmed recovery key. {RECOVERY_HINT}"),
        }));
    }
    if st.tamper != "ok" {
        findings.push(json!({ "level": "error", "code": "vault_tamper", "message": st.tamper }));
    }
    // VU-B1: a key that can open the vault, added without a person's
    // confirm (K2 before 0.46.6). Reported, never removed here.
    match vault.unconfirmed_holders() {
        Ok(list) => {
            for u in &list {
                findings.push(json!({
                    "level": "warning",
                    "code": "vault_holder_unconfirmed",
                    "holder": u.holder.kind,
                    "fingerprint": u.holder.fingerprint,
                    "addedAt": u.holder.created_at,
                    "addedBy": u.added_by,
                    "message": crate::vault_use_routes::unconfirmed_holder_line(u),
                }));
            }
        }
        Err(e) => findings.push(json!({ "level": "error", "code": "vault_holder_check", "message": format!("couldn't check who can open the vault: {}", e.hint) })),
    }
    if let Some(line) = newer_rows_line(&st.counts) {
        findings.push(json!({ "level": "warning", "code": "needs_newer_k2", "message": line }));
    }
    if st.rollback {
        findings.push(json!({ "level": "error", "code": "vault_rollback", "message": "vault.db looks older than expected; the owner must confirm in Settings → Vault" }));
    }
    if st.key_home == "file" {
        findings.push(json!({ "level": "info", "code": "key_is_a_file", "message": honest_line("file") }));
    }
    if let Some(f) = downgrade_finding(&vault.downgrade_blockers()?) {
        findings.push(f);
    }
    for n in vault.info_notes() {
        findings.push(json!({ "level": "info", "code": "vault_note", "message": n }));
    }
    if let Some(r) = crate::vault::spawn::runtime_logind_risk() {
        findings.push(json!({
            "level": "warning",
            "code": "runtime_dir_logind",
            "message": r.message(),
            "user": r.user,
            "dirs": r.dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
        }));
    }
    for m in vault.list(&ListFilter::default(), &c.actor)? {
        if let (Some(d), Ok(u)) = (m.rotate_every_days, chrono::DateTime::parse_from_rfc3339(&m.updated_at)) {
            if chrono::Utc::now().signed_duration_since(u.with_timezone(&chrono::Utc)) > chrono::Duration::days(i64::from(d)) {
                findings.push(json!({ "level": "warning", "code": "rotation_due", "message": format!("{} is due for rotation", m.name), "secret": m.id }));
            }
        }
        if m.inject.as_ref().and_then(|i| i.sign.as_ref()).is_some_and(Sign::is_oauth_refresh) && vault.oauth_status(&m.id).is_ok_and(|s| s.is_some_and(|s| s.is_expired())) {
            findings.push(json!({ "level": "warning", "code": "oauth_expired", "message": format!("{}: expired: sign in again ({CLI_NAME} vault rotate {} < sign-in.json, or the reconnect card in its Thread)", m.name, m.name), "secret": m.id }));
        }
    }
    for (name, notice) in legacy_env_services(c) {
        findings.push(json!({
            "level": "warning",
            "code": "publish_env_inherited",
            "service": name,
            "message": format!("published service {name}: {notice}"),
        }));
    }
    // 0.46.18: a --cmd service listening beyond this server (the last bind
    // check's answer), unless the owner marked it public.
    for (name, warning) in crate::publish_runtime::bind_doctor_findings(c.workspace_id()) {
        findings.push(json!({
            "level": "warning",
            "code": "publish_listens_beyond_server",
            "service": name,
            "message": format!("published service {warning}"),
        }));
    }
    findings.extend(crate::vault_systemd_routes::doctor_findings(vault, c));
    let roots = doctor_workspace_roots(c);
    let scan = scan_env_files(&roots);
    for f in &scan.files {
        let mut what: Vec<String> = f.names.clone();
        for (name, provider) in &f.by_value {
            what.push(format!("a {provider} key in {name}"));
        }
        findings.push(json!({
            "level": "warning",
            "code": "plaintext_env",
            "path": f.path,
            "message": format!("{} holds {} in plain text; move it in with: {CLI_NAME} vault import {}", f.path, what.join(", "), f.path),
        }));
    }
    if let Some(n) = scan.stopped_after {
        findings.push(json!({
            "level": "info",
            "code": "env_scan_capped",
            "message": format!("stopped after {n} files (the doctor reads at most {ENV_SCAN_MAX_FILES} .env files and {} MiB per run); check the rest yourself", ENV_SCAN_MAX_BYTES / (1024 * 1024)),
        }));
    }
    if let Some(home) = k2_core::paths::home_dir() {
        for f in cli_credential_files(&home, &roots) {
            findings.push(json!({ "level": "info", "code": "cli_credential_file", "path": f.path, "message": f.message }));
        }
    }
    Ok(json!({
        "ok": findings.iter().all(|f| f["level"] != "error"),
        "findings": findings,
        "checkedNames": DOCTOR_CHECKED_NAMES,
    }))
}

/// Which `.env` names the doctor flags, in one line (JSON and CLI text).
pub const DOCTOR_CHECKED_NAMES: &str = concat!("checked names: *SECRET*, *TOKEN*, *PASSWORD*, *_KEY, DATABASE_URL, *_DSN (not NEXT_PUBLIC_*, *_PUBLISHABLE_KEY, *_ANON_KEY), plus any value that looks like a known provider's key (sk_live_, sk-ant-, ghp_, …, see ", cli_name!(), " vault presets) under any name. It reads .env files in each workspace folder and one level of subfolders (not node_modules, .git, target), and lists CLI login files (gh, vercel, npm, ovh.conf, ~/.ssh/id_*). Other names aren't flagged; check them yourself.");

/// The doctor's name rule: does this `.env` name look like a secret?
/// Wider than [`k2_vault::delivery::is_sensitive_name`], which stays strict
/// because it also gates publish bindings and App installs (widening it
/// would refuse things already installed). This one only decides what the
/// doctor reports. Names meant to be public (`NEXT_PUBLIC_*`, publishable
/// and anon keys) are never flagged.
pub fn doctor_flags_name(key: &str) -> bool {
    let k = key.trim().to_ascii_uppercase();
    if k.starts_with("NEXT_PUBLIC_") || k.ends_with("_PUBLISHABLE_KEY") || k.ends_with("_ANON_KEY") {
        return false;
    }
    k2_vault::delivery::is_sensitive_name(&k)
        || k.contains("SECRET")
        || k.contains("TOKEN")
        || k.contains("PASSWORD")
        || k.ends_with("_KEY")
}

/// The names in one `.env` text the doctor flags: a flagged name holding a
/// value that isn't a `k2v://` reference.
pub fn plaintext_env_names(text: &str) -> Vec<String> {
    plaintext_env_findings(text).0
}

/// [`plaintext_env_names`], plus (name, provider) for values under other
/// names that look like a known provider's key (slice 1b, by prefix,
/// `inject::detect`). Never the value.
pub fn plaintext_env_findings(text: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut names = vec![];
    let mut by_value = vec![];
    for l in text.lines() {
        let l = l.trim().trim_start_matches("export ");
        let Some((k, v)) = l.split_once('=') else { continue };
        let k = k.trim();
        let v = v.trim().trim_matches('"').trim_matches('\'');
        if v.is_empty() || k2_vault::refs::VaultRef::is_ref(v) {
            continue;
        }
        if doctor_flags_name(k) {
            names.push(k.to_string());
        } else if let Some(p) = inject::detect(v.as_bytes()) {
            by_value.push((k.to_string(), p.label.to_string()));
        }
    }
    (names, by_value)
}

/// Slice 1b caps per doctor run.
pub const ENV_SCAN_MAX_FILES: usize = 200;
pub const ENV_SCAN_MAX_BYTES: u64 = 4 * 1024 * 1024;
const ENV_FILE_MAX_BYTES: u64 = 256 * 1024;
const ENV_SCAN_SKIP_DIRS: &[&str] = &["node_modules", ".git", "target"];

#[derive(Debug, Default)]
pub struct EnvFileFinding {
    pub path: String,
    pub names: Vec<String>,
    pub by_value: Vec<(String, String)>,
}

#[derive(Debug, Default)]
pub struct EnvScan {
    pub files: Vec<EnvFileFinding>,
    /// Set when a cap stopped the scan: how many files were read.
    pub stopped_after: Option<usize>,
}

fn is_env_candidate(name: &str) -> bool {
    (name == ".env" || name.starts_with(".env.")) && name != ".env.k2" && !name.ends_with(".example") && !name.ends_with(".sample")
}

/// `.env` files in each root and one level of subfolders (clones,
/// worktrees), skipping `node_modules`, `.git`, `target` and symlinked
/// folders; at most [`ENV_SCAN_MAX_FILES`] files and
/// [`ENV_SCAN_MAX_BYTES`] read per run. Files over 256 KiB are skipped.
pub fn scan_env_files(roots: &[std::path::PathBuf]) -> EnvScan {
    let mut out = EnvScan::default();
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut dirs: Vec<std::path::PathBuf> = vec![];
    for r in roots {
        dirs.push(r.clone());
        let Ok(rd) = std::fs::read_dir(r) else { continue };
        let mut subs: Vec<std::path::PathBuf> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
            .filter(|e| !ENV_SCAN_SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()))
            .map(|e| e.path())
            .collect();
        subs.sort();
        dirs.extend(subs);
    }
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut entries: Vec<std::fs::DirEntry> = rd.flatten().filter(|e| is_env_candidate(&e.file_name().to_string_lossy())).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let Ok(meta) = e.metadata() else { continue };
            if !meta.is_file() || meta.len() > ENV_FILE_MAX_BYTES {
                continue;
            }
            if files >= ENV_SCAN_MAX_FILES || bytes + meta.len() > ENV_SCAN_MAX_BYTES {
                out.stopped_after = Some(files);
                return out;
            }
            files += 1;
            bytes += meta.len();
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let (names, by_value) = plaintext_env_findings(&text);
            if !names.is_empty() || !by_value.is_empty() {
                out.files.push(EnvFileFinding { path: e.path().display().to_string(), names, by_value });
            }
        }
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub struct CliCredFinding {
    pub path: String,
    pub message: String,
}

/// Slice 1b: CLI login files in the daemon user's home (and `ovh.conf` in
/// a workspace) that hold a credential in plain text. Each names the vault
/// recipe. Reads only what it must to tell a token from a reference.
pub fn cli_credential_files(home: &std::path::Path, roots: &[std::path::PathBuf]) -> Vec<CliCredFinding> {
    let mut out = vec![];
    let read_small = |p: &std::path::Path| -> Option<String> {
        let m = std::fs::metadata(p).ok()?;
        if !m.is_file() || m.len() > ENV_FILE_MAX_BYTES {
            return None;
        }
        std::fs::read_to_string(p).ok()
    };
    let mut push = |p: std::path::PathBuf, what: &str, recipe: &str| {
        out.push(CliCredFinding { path: p.display().to_string(), message: format!("{} {what}; {recipe}", p.display()) });
    };
    // Paths are joined part by part, so each reads in this OS's spelling.
    let under = |parts: &[&str]| parts.iter().fold(home.to_path_buf(), |p, s| p.join(s));
    // Windows keeps both tools' logins under %APPDATA% (home\AppData\Roaming).
    let mut gh_files = vec![under(&[".config", "gh", "hosts.yml"])];
    if cfg!(windows) {
        gh_files.push(under(&["AppData", "Roaming", "GitHub CLI", "hosts.yml"]));
    }
    for gh in gh_files {
        if read_small(&gh).is_some_and(|t| t.lines().any(|l| l.trim_start().starts_with("oauth_token:"))) {
            push(gh, "holds a gh login token", concat!("use env delivery instead (GH_TOKEN): ", cli_name!(), " study vault, CLI TOOLS"));
        }
    }
    let mut vercel_files = vec![
        under(&[".local", "share", "com.vercel.cli", "auth.json"]),
        under(&["Library", "Application Support", "com.vercel.cli", "auth.json"]),
    ];
    if cfg!(windows) {
        vercel_files.push(under(&["AppData", "Roaming", "com.vercel.cli", "Data", "auth.json"]));
        vercel_files.push(under(&["AppData", "Roaming", "com.vercel.cli", "auth.json"]));
    }
    for v in vercel_files {
        if read_small(&v).is_some_and(|t| t.contains("\"token\"")) {
            push(v, "holds a vercel login token", concat!("use env delivery instead (VERCEL_TOKEN): ", cli_name!(), " study vault, CLI TOOLS"));
        }
    }
    let npmrc = home.join(".npmrc");
    if read_small(&npmrc).is_some_and(|t| {
        t.lines().any(|l| {
            let l = l.trim();
            !l.starts_with('#') && !l.starts_with(';') && l.split_once("_authToken=").is_some_and(|(_, v)| {
                let v = v.trim();
                !v.is_empty() && !v.starts_with("${")
            })
        })
    }) {
        push(npmrc, "holds an npm token in plain text", concat!("write _authToken=${NPM_TOKEN} and give NPM_TOKEN env delivery: ", cli_name!(), " study vault, CLI TOOLS"));
    }
    let mut ovh = vec![home.join(".ovh.conf")];
    ovh.extend(roots.iter().map(|r| r.join("ovh.conf")));
    for o in ovh {
        if read_small(&o).is_some_and(|t| t.lines().any(|l| l.trim_start().starts_with("application_secret"))) {
            push(o, "holds OVH API keys", concat!("store them as one signed secret: ", cli_name!(), " vault set NAME --sign ovh --preset ovh-eu < keys.json (", cli_name!(), " vault set --help)"));
        }
    }
    if let Ok(rd) = std::fs::read_dir(home.join(".ssh")) {
        let mut keys: Vec<std::path::PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                n.starts_with("id_") && !n.ends_with(".pub")
            })
            .filter(|p| read_small(p).is_some_and(|t| t.contains("PRIVATE KEY")))
            .collect();
        keys.sort();
        for k in keys {
            push(k, "is an SSH private key", concat!(cli_name!(), " vault set NAME --kind ssh_key < key (file delivery), then delete the file"));
        }
    }
    out
}

/// Published services still on the inherited environment (deprecated,
/// ends in 0.46.0), as (name, notice). Scoped to the caller's workspace
/// when it has one.
fn legacy_env_services(c: &VaultCaller) -> Vec<(String, String)> {
    let ids = crate::vault::publish_env::legacy_ids();
    if ids.is_empty() {
        return vec![];
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut st = match conn.prepare("SELECT id, project_id, name, kind FROM published_services") {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?.unwrap_or_default(),
        ))
    });
    let mut out = vec![];
    if let Ok(it) = rows {
        for (id, project_id, name, kind) in it.flatten() {
            if kind == k2_core::published_services::KIND_SKIN || !ids.contains(&id) {
                continue;
            }
            if let Some(ws) = c.workspace_id() {
                if ws != project_id {
                    continue;
                }
            }
            let notice = crate::vault::publish_env::legacy_env_notice(&name);
            out.push((name, notice));
        }
    }
    out.sort();
    out
}

/// The workspace folders the doctor reads: the caller's, or every
/// workspace for a person.
fn doctor_workspace_roots(c: &VaultCaller) -> Vec<std::path::PathBuf> {
    let paths: Vec<String> = match c.workspace_id() {
        Some(ws) => crate::vault::workspace_path(ws).into_iter().collect(),
        None => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let mut st = match conn.prepare("SELECT path FROM projects") {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            let rows = st.query_map([], |r| r.get::<_, String>(0));
            match rows {
                Ok(it) => it.flatten().collect(),
                Err(_) => vec![],
            }
        }
    };
    paths.into_iter().map(std::path::PathBuf::from).collect()
}

// ── writes ──────────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InjectBody {
    dst: Option<String>,
    fmt: Option<String>,
    #[serde(default)]
    allowed_dst: Vec<String>,
    #[serde(default)]
    allowed_fmt: Vec<String>,
    /// A signer (PRD vault-gaps item 2).
    sign: Option<SignBody>,
}

/// `inject.sign` on set/policy: `{scheme: ovh}`,
/// `{scheme: hmac-sha256, header, encoding?, prefix?}` or
/// `{scheme: hmac-sha256-ts, header, tsHeader?, template?, valueFmt?, encoding?}`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignBody {
    scheme: String,
    header: Option<String>,
    encoding: Option<String>,
    prefix: Option<String>,
    ts_header: Option<String>,
    template: Option<String>,
    value_fmt: Option<String>,
    token_url: Option<String>,
    client_auth: Option<String>,
}

impl SignBody {
    pub fn build(&self) -> Result<Sign, VaultError> {
        let enc = self.encoding.as_deref().map(SignEnc::parse).transpose()?.unwrap_or_default();
        let header = || {
            self.header.clone().filter(|h| !h.is_empty()).ok_or_else(|| err("bad_inject", 400, "this signer needs a header (--sign-header)"))
        };
        let unused = |what: &str, set: bool| -> Result<(), VaultError> {
            if set {
                Err(err("bad_inject", 400, format!("{what} doesn't apply to the {} signer", self.scheme)))
            } else {
                Ok(())
            }
        };
        if self.scheme != "oauth-refresh" {
            unused("a token URL or client auth", self.token_url.is_some() || self.client_auth.is_some())?;
        }
        let s = match self.scheme.as_str() {
            "oauth-refresh" => {
                unused("a header", self.header.is_some())?;
                unused("an encoding", self.encoding.is_some())?;
                unused("a prefix", self.prefix.is_some())?;
                unused("a timestamp header", self.ts_header.is_some())?;
                unused("a template", self.template.is_some() || self.value_fmt.is_some())?;
                Sign::OauthRefresh {
                    token_url: self
                        .token_url
                        .clone()
                        .filter(|u| !u.is_empty())
                        .ok_or_else(|| err("bad_inject", 400, "a refreshing sign-in needs its token URL (--oauth-token-url)"))?,
                    client_auth: self.client_auth.as_deref().map(k2_vault::inject::ClientAuth::parse).transpose()?.unwrap_or_default(),
                }
            }
            "ovh" => {
                unused("a header", self.header.is_some())?;
                unused("an encoding", self.encoding.is_some())?;
                unused("a prefix", self.prefix.is_some())?;
                unused("a timestamp header", self.ts_header.is_some())?;
                unused("a template", self.template.is_some() || self.value_fmt.is_some())?;
                Sign::Ovh
            }
            "hmac-sha256" => {
                unused("a timestamp header", self.ts_header.is_some())?;
                unused("a template", self.template.is_some() || self.value_fmt.is_some())?;
                Sign::HmacSha256 { header: header()?, encoding: enc, prefix: self.prefix.clone().unwrap_or_default() }
            }
            "hmac-sha256-ts" => {
                unused("a prefix (use --sign-value)", self.prefix.is_some())?;
                Sign::HmacSha256Ts {
                    header: header()?,
                    ts_header: self.ts_header.clone().filter(|h| !h.is_empty()),
                    template: self.template.clone().unwrap_or_else(|| k2_vault::inject::DEFAULT_TS_TEMPLATE.into()),
                    value_fmt: self.value_fmt.clone().unwrap_or_else(|| k2_vault::inject::DEFAULT_SIG_VALUE.into()),
                    encoding: enc,
                }
            }
            other => return Err(err("bad_inject", 400, format!("no signer {other}; use ovh, hmac-sha256, hmac-sha256-ts or oauth-refresh"))),
        };
        s.normalised()
    }
}

impl InjectBody {
    fn build(&self) -> Result<Option<Inject>, VaultError> {
        if self.dst.is_none() && self.fmt.is_none() && self.sign.is_none() {
            return Ok(None);
        }
        let dst = k2_vault::inject::Dst::parse(self.dst.as_deref().unwrap_or("header:Authorization"))?;
        let default_fmt = if self.dst.is_none() && self.fmt.is_none() { "Bearer {}" } else { "{}" };
        let mut i = Inject {
            dst,
            fmt: self.fmt.clone().unwrap_or_else(|| default_fmt.into()),
            allowed_dst: vec![],
            allowed_fmt: self.allowed_fmt.clone(),
            sign: self.sign.as_ref().map(SignBody::build).transpose()?,
        };
        for d in &self.allowed_dst {
            i.allowed_dst.push(k2_vault::inject::Dst::parse(d)?);
        }
        i.validate()?;
        Ok(Some(i))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetBody {
    #[serde(flatten)]
    sel: Sel,
    kind: Option<String>,
    #[serde(default)]
    hosts: Vec<String>,
    inject: Option<InjectBody>,
    preset: Option<String>,
    delivery: Option<String>,
    ceiling: Option<String>,
    description: Option<String>,
    rotate_every_days: Option<u32>,
    /// Session scope: how long it lasts, as typed (`"2h"`) or seconds
    /// (`k2_vault::duration`). `ttlSecs` is the older CLI's number.
    ttl: Option<Value>,
    ttl_secs: Option<i64>,
    value_b64: Option<String>,
    /// `create` | `rotate` | `upsert` (default upsert)
    mode: Option<String>,
}

fn delivery_opt(s: Option<&str>) -> Result<Option<Delivery>, VaultError> {
    s.map(request_delivery).transpose()
}

/// A delivery named in a request. `proxy` means "put the placeholder and
/// base URL in every new session's env" (prd-vault-for-agents-v1 A3); the
/// on-demand form, `k2 vault proxy-url`, needs only fetch.
pub fn request_delivery(s: &str) -> Result<Delivery, VaultError> {
    Delivery::parse(s)
}

/// Preset hosts + inject for a named provider (VS3: people confirm).
fn apply_preset(preset: Option<&str>, hosts: &mut Vec<String>, inject: &mut Option<Inject>) -> Result<(), VaultError> {
    if let Some(p) = preset.filter(|p| !p.is_empty()) {
        let p = inject::preset(p).ok_or_else(|| err("unknown_preset", 400, format!("no preset {p}; see {CLI_NAME} vault presets")))?;
        if hosts.is_empty() {
            *hosts = p.host_list();
        }
        if inject.is_none() {
            *inject = Some(p.inject());
        }
    }
    Ok(())
}

fn set(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: SetBody = parse(body)?;
    let value = decode_value(b.value_b64.as_deref())?;
    let name = b.sel.name.clone().ok_or_else(|| err("name_required", 400, "name the secret"))?;
    let scope = scope_for(c, b.sel.scope.as_deref(), b.sel.workspace.as_deref(), b.sel.session.as_deref())?;
    let mut hosts = b.hosts.clone();
    let mut inj = b.inject.as_ref().map(InjectBody::build).transpose()?.flatten();
    apply_preset(b.preset.as_deref(), &mut hosts, &mut inj)?;
    // Item 2: a signer's kind defaults to what it holds: OVH's JSON is
    // generic (api_key would trim), an HMAC key is hmac_key.
    let default_kind = match inj.as_ref().and_then(|i| i.sign.as_ref()) {
        Some(Sign::Ovh) => Kind::Generic,
        Some(Sign::OauthRefresh { .. }) => Kind::OauthToken,
        Some(_) => Kind::HmacKey,
        None => Kind::ApiKey,
    };
    let kind = b.kind.as_deref().map(Kind::parse).transpose()?.unwrap_or(default_kind);
    let mut req = PutRequest::new(Namespace::User, scope.clone(), name, kind);
    req.hosts = hosts;
    req.inject = inj;
    req.default_delivery = delivery_opt(b.delivery.as_deref())?;
    req.delivery_ceiling = delivery_opt(b.ceiling.as_deref())?;
    req.description = b.description.clone().unwrap_or_default();
    req.rotate_every_days = b.rotate_every_days;
    req.mode = match b.mode.as_deref() {
        Some("create") => PutMode::Create,
        Some("rotate") => PutMode::Rotate,
        _ => PutMode::Upsert,
    };
    let ttl = k2_vault::duration::body_ttl(b.ttl.as_ref(), b.ttl_secs)?;
    let mut ttl_cut = false;
    if scope.kind == ScopeKind::Session {
        let wanted = ttl.unwrap_or(24 * 3600);
        ttl_cut = wanted > k2_vault::vault::SESSION_TTL_MAX_SECS;
        let ttl = wanted.clamp(60, k2_vault::vault::SESSION_TTL_MAX_SECS);
        req.expires_at = Some((chrono::Utc::now() + chrono::Duration::seconds(ttl)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    }
    let out = vault.put(req, value, &c.actor)?;
    if out.owner_notice {
        owner_notice(&c.actor, &out.meta);
    }
    let placed = if out.new_version && !out.created {
        crate::vault_systemd_routes::after_new_version(vault, &out.meta, &c.actor, crate::vault_systemd_routes::Replacer::NotConfirmed)
    } else {
        vec![]
    };
    // Papercut 8: a new file secret reaches its live sessions now.
    if out.created && out.meta.default_delivery == Delivery::File {
        crate::vault::spawn::top_up_all(vault);
    }
    let r = crate::vault::display_ref(&out.meta);
    Ok(json!({
        "ok": true,
        "created": out.created,
        "newVersion": out.new_version,
        "trimmed": out.trimmed,
        "ref": r,
        "secret": meta_json(&out.meta),
        "use": use_hint(&out.meta),
        "replaced": placed,
        "ttlCut": ttl_cut,
        "ttlNote": ttl_cut.then_some("kept for 7 d (the most for one session)"),
    }))
}

/// One line telling an agent how to use what it just got.
pub fn use_hint(m: &SecretMeta) -> String {
    match m.default_delivery {
        Delivery::Proxy if !m.hosts.is_empty() => {
            format!("{CLI_NAME} vault proxy-url {} prints a placeholder key and base URL for this session; new sessions get them in their env", m.name)
        }
        Delivery::Fetch | Delivery::Proxy if !m.hosts.is_empty() => {
            format!("{CLI_NAME} vault fetch --secret {} https://{}/…", m.name, m.hosts[0].split("://").nth(1).and_then(|h| h.rsplit_once(':')).map(|h| h.0).unwrap_or(""))
        }
        Delivery::Fetch | Delivery::Proxy => concat!("add a site first: ask the owner, or ", cli_name!(), " vault hosts").into(),
        Delivery::Agent => format!("$SSH_AUTH_SOCK in new sessions: ssh and git sign with {}; nobody sees the key", m.name),
        Delivery::File => format!(
            "$K2_SECRETS_DIR/{} (read the file; a running session gets it within a minute, or now with {CLI_NAME} vault sync), or {CLI_NAME} vault file --secret {} for a 0600 copy now",
            m.name, m.name
        ),
        // The name the spawn really uses (SC-A7): `hetzner-robot` → `$HETZNER_ROBOT`.
        Delivery::Env => format!("${} in new sessions ({})", k2_vault::delivery::default_env_name(&m.name), crate::vault::spawn::RESTART_TO_RECEIVE),
        Delivery::Api => format!("{CLI_NAME} vault get {}", m.name),
        Delivery::None => "not delivered".into(),
    }
}

/// VS11: an agent replaced a person's value. The owner sees it, with undo.
fn owner_notice(actor: &Actor, m: &SecretMeta) {
    let who = actor.stamp();
    crate::vault::auth_audit("vault-agent-rotate", &who, &format!("ok {} v{} (undo: {CLI_NAME} vault rollback {} --to {})", m.name, m.latest_version, m.name, m.latest_version.saturating_sub(1)), "-");
    k2_core::agent_hooks::emit(
        k2_core::agent_hooks::HookEvent::SyncProjects,
        json!({ "vaultNotice": { "secret": m.id, "name": m.name, "by": who, "version": m.latest_version } }),
    );
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RotateBody {
    #[serde(flatten)]
    sel: Sel,
    value_b64: Option<String>,
}

fn rotate(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: RotateBody = parse(body)?;
    let value = decode_value(b.value_b64.as_deref())?;
    let sel = selector(c, &b.sel)?;
    let out = vault.rotate(&sel, value, &c.actor)?;
    if out.owner_notice {
        owner_notice(&c.actor, &out.meta);
    }
    // A new version never reaches a root unit by itself (security review
    // A-C1 / B-H1): systemd credentials go stale and the owner is told; a
    // person re-places with a confirm (k2 vault systemd-cred NAME --replace).
    let placed = crate::vault_systemd_routes::after_new_version(vault, &out.meta, &c.actor, crate::vault_systemd_routes::Replacer::NotConfirmed);
    Ok(json!({ "ok": true, "version": out.meta.latest_version, "trimmed": out.trimmed, "secret": meta_json(&out.meta), "replaced": placed }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PolicyBody {
    #[serde(flatten)]
    sel: Sel,
    hosts: Option<Vec<String>>,
    #[serde(default)]
    add_hosts: Vec<String>,
    #[serde(default)]
    remove_hosts: Vec<String>,
    delivery: Option<String>,
    ceiling: Option<String>,
    inject: Option<InjectBody>,
    preset: Option<String>,
    description: Option<String>,
    rotate_every_days: Option<u32>,
    /// `k2 vault sign`: a signer object, or `"none"` to remove it. Keeps the
    /// secret's other inject settings.
    sign: Option<Value>,
}

fn policy(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: PolicyBody = parse(body)?;
    let sel = selector(c, &b.sel)?;
    let mut inject = b.inject.as_ref().map(InjectBody::build).transpose()?.flatten();
    if let Some(sv) = &b.sign {
        if inject.is_some() || b.preset.is_some() {
            return Err(err("bad_inject", 400, concat!("change the signer on its own (", cli_name!(), " vault sign), not with --inject-* or --preset")));
        }
        let sign = match sv {
            Value::String(s) if s == "none" => None,
            Value::Object(_) => Some(
                serde_json::from_value::<SignBody>(sv.clone())
                    .map_err(|_| err("bad_inject", 400, "sign is {scheme, header, …} or \"none\""))?
                    .build()?,
            ),
            _ => return Err(err("bad_inject", 400, "sign is {scheme, header, …} or \"none\"")),
        };
        let current = vault.meta(&sel, &c.actor)?;
        let mut i = current.inject.unwrap_or_default();
        i.sign = sign;
        inject = Some(i);
    }
    let mut preset_hosts = vec![];
    apply_preset(b.preset.as_deref(), &mut preset_hosts, &mut inject)?;
    let mut add = b.add_hosts.clone();
    add.extend(preset_hosts);
    let p = PolicyPatch {
        hosts: b.hosts.clone(),
        add_hosts: add,
        remove_hosts: b.remove_hosts.clone(),
        default_delivery: delivery_opt(b.delivery.as_deref())?,
        delivery_ceiling: delivery_opt(b.ceiling.as_deref())?,
        inject,
        description: b.description.clone(),
        rotate_every_days: b.rotate_every_days,
    };
    let m = vault.set_policy(&sel, p, &c.actor).map_err(|e| with_what_works(vault, c, &sel, e))?;
    Ok(json!({ "ok": true, "secret": meta_json(&m) }))
}

/// D (2026-10-30): a passport's refused grant or delivery change also says
/// how it CAN use the secret now (a file in $K2_SECRETS_DIR, env, fetch
/// for an HTTP key with sites), and what a person's accept lets it take
/// itself. Same code and status; only the hint grows, and only when the
/// caller has a way in.
fn with_what_works(vault: &LocalVault, c: &VaultCaller, sel: &Selector, e: VaultError) -> VaultError {
    if !c.is_passport() || !matches!(e.code, "vault_owner_confirm_required" | "delivery_above_ceiling") {
        return e;
    }
    match crate::vault_use_routes::what_works(vault, c, sel) {
        Some(w) => VaultError::new(e.code, e.status, format!("{}. {w}", e.hint.trim_end_matches('.'))),
        None => e,
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GrantBody {
    #[serde(flatten)]
    sel: Sel,
    /// `ws:<name>` | `ws:*` | `session:<id>` | `service:<label or id>`
    to: Option<String>,
    #[serde(rename = "as")]
    delivery: Option<String>,
    env_name: Option<String>,
    file_name: Option<String>,
    hosts: Option<Vec<String>>,
    expires_at: Option<String>,
    /// `k2 vault grant --ttl 2h` (V9): the share ends that long from now.
    /// As typed or seconds (`k2_vault::duration`); not with `expiresAt`.
    ttl: Option<Value>,
    version: Option<u32>,
    /// VC-B2: a `grant-read` confirm, for a readable grant from the owner
    /// token.
    confirm_token: Option<String>,
}

/// When a grant ends: `expiresAt` as given, or `ttl` from now (V9: before
/// 0.46.11 the CLI parsed `--ttl` on grant and never sent it, so a share
/// the agent thought was time-boxed never ended). Both is refused.
fn grant_expiry(b: &GrantBody) -> Result<Option<String>, VaultError> {
    match (b.expires_at.as_deref(), b.ttl.as_ref().filter(|v| !v.is_null())) {
        (Some(_), Some(_)) => Err(err(k2_vault::duration::BAD_TTL, 400, "give --ttl or expiresAt, not both")),
        (Some(x), None) => Ok(Some(x.to_string())),
        (None, Some(v)) => {
            let secs = k2_vault::duration::from_json(v)?;
            Ok(Some((chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
        }
        (None, None) => Ok(None),
    }
}

/// VC-B2: the confirm action for a grant that lets the grantee read the
/// value (`file`, `env`, `api`), bound to the secret's id.
pub const GRANT_READ_CONFIRM_ACTION: &str = "grant-read";

/// VC-B2: does this grant need a person's confirm? The owner token alone
/// (the desktop app, a script, anything that read the token) may not hand
/// out a value someone can read without one, the same as reveal. Grants
/// that never show the value (`fetch`, `proxy`, `agent`) don't; nor do
/// Connect logins (a person signed in with a password) or K2's own
/// subsystems, which never come through this route.
pub fn grant_needs_confirm(actor: &Actor, namespace: Namespace, delivery: Delivery) -> bool {
    matches!(actor, Actor::Owner) && namespace == Namespace::User && delivery.readable()
}

/// What a grant delivers: `--env-name X` alone means env delivery (and
/// `--file-name` file): a name on a fetch grant would be stored and never
/// used. With neither, the secret's own default.
fn grant_delivery(b: &GrantBody, default: impl FnOnce() -> Result<Delivery, VaultError>) -> Result<Delivery, VaultError> {
    match (b.delivery.as_deref(), &b.env_name, &b.file_name) {
        (Some(d), _, _) => request_delivery(d),
        (None, Some(_), None) => Ok(Delivery::Env),
        (None, None, Some(_)) => Ok(Delivery::File),
        (None, _, _) => default(),
    }
}

pub fn consumer_for(c: &VaultCaller, to: &str) -> Result<Consumer, VaultError> {
    let (kind, id) = to.split_once(':').ok_or_else(|| err("bad_consumer", 400, "use ws:<name>, ws:*, session:<id> or service:<label>"))?;
    match kind {
        "ws" | "workspace" if id == "*" => Ok(Consumer::all_workspaces()),
        "ws" | "workspace" => {
            let id = crate::vault::workspace_id(id).ok_or_else(|| VaultError::not_found(format!("no workspace named {id}")))?;
            Ok(Consumer::workspace(id))
        }
        "session" => Ok(Consumer::session(id)),
        "service" => {
            let sid = crate::vault_use_routes::published_service_id(c, id)?;
            Ok(Consumer::published_service(sid))
        }
        "job" => {
            let (ws, job) = crate::jobs::routes::job_for_grant(c, id)?;
            Ok(Consumer::job(&ws, &job))
        }
        // Compute secret-env (SE13): `compute:[<ws>/]<node|*>`.
        "compute" => crate::compute_secrets::consumer(id, c.workspace_id()),
        _ => Err(err("bad_consumer", 400, "use ws:<name>, ws:*, session:<id>, service:<label>, job:<name> or compute:<ws>/<node>")),
    }
}

/// How people see a grant's consumer (`ws:sales`, `job:collect`).
fn consumer_label(c: &VaultCaller, consumer: &Consumer) -> String {
    match consumer.kind {
        ConsumerKind::Workspace if consumer.id != "*" => format!("ws:{}", crate::vault::workspace_label(&consumer.id)),
        ConsumerKind::Job => crate::jobs::routes::grant_label(c, consumer),
        ConsumerKind::Compute => crate::compute_secrets::label(consumer),
        _ => consumer.label(),
    }
}

fn grant(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: GrantBody = parse(body)?;
    let expires_at = grant_expiry(&b)?;
    let sel = selector(c, &b.sel)?;
    let to = b.to.as_deref().ok_or_else(|| err("consumer_required", 400, "who gets it? --to ws:<name>"))?;
    let consumer = consumer_for(c, to)?;
    // 0.46.11: an agent granting itself a server secret it can't see gets
    // one answer whether or not it exists (V20), before anything else about
    // the secret is checked; `refuse_grant` turns it into the card's wall.
    if let (Some(own), Selector::Name { namespace: Namespace::User, scope, .. }) = (c.workspace_id(), &sel) {
        if scope.kind == ScopeKind::Server && consumer.kind == ConsumerKind::Workspace && consumer.id == own {
            if let Err(e) = vault.meta(&sel, &c.actor) {
                if e.code == "not_found" {
                    return Err(VaultError::not_found("no such secret"));
                }
            }
        }
    }
    let delivery = grant_delivery(&b, || Ok(vault.meta(&sel, &c.actor)?.default_delivery))?;
    // A job whose run changed since this secret was shared with it waits
    // for a person to confirm the share again (`jobs::confirm_again`): the
    // owner token confirms as for a readable share, a person's login shares
    // it as any share. An agent may share back only its own session's
    // secret that no person gave and that it can read right now (it can
    // already read it); any other (a person's, a workspace's, a server's,
    // one it can't read any more) is refused.
    let held_job = if consumer.kind == ConsumerKind::Job {
        let job_id = consumer.id.split_once('/').map(|x| x.1).unwrap_or("").to_string();
        let sid = vault.meta(&sel, &c.actor)?.id;
        crate::jobs::confirm_again::is_held(&job_id, &sid).then_some((job_id, sid))
    } else {
        None
    };
    let agents_own = |a: &k2_vault::AgentActor| -> bool {
        match vault.meta(&sel, &c.actor) {
            Ok(m) => {
                !m.human_given
                    && m.status == k2_vault::SecretStatus::Active
                    && m.scope.kind == ScopeKind::Session
                    && a.session_id.as_deref() == Some(m.scope.id.as_str())
            }
            Err(_) => false,
        }
    };
    if held_job.is_some() && c.actor.agent().is_some_and(|a| !agents_own(a)) {
        return Err(err(
            "vault_confirm_required",
            403,
            format!(
                "what this job runs changed since the secret was shared with it, so a person confirms the share again: they run {CLI_NAME} vault grant from their own terminal, or share it in Settings → Vault. Agents: don't retry; tell your owner."
            ),
        ));
    }
    if consumer.kind == ConsumerKind::Session && c.actor.agent().is_some_and(|a| a.vault_manage) {
        let scope = vault.meta(&sel, &c.actor)?.scope.kind;
        session_self_grant(&c.actor, scope, session_workspace(&consumer.id))?;
    }
    // Only for someone who may share at all (the share below refuses the
    // rest, and audits it): this answer says which ids are running sessions.
    if consumer.kind == ConsumerKind::Session && vault.may_grant(&sel, &consumer, delivery, &c.actor) {
        session_can_receive(c, &consumer.id)?;
    }
    if matches!(c.actor, Actor::Owner) && (delivery.readable() || held_job.is_some()) {
        let m = vault.meta(&sel, &c.actor)?;
        if grant_needs_confirm(&c.actor, m.namespace, delivery) || held_job.is_some() {
            let stamp = c.actor.stamp();
            let proof = match b.confirm_token.as_deref() {
                None => Err(err(
                    "vault_confirm_required",
                    403,
                    format!(
                        "sharing {} with {} as {} lets them read the value, so a person confirms it first (Touch ID or your password), as for {CLI_NAME} vault reveal. Share it in Settings → Vault, or run {CLI_NAME} vault grant from your own terminal outside {PRODUCT_NAME} (a {PRODUCT_NAME} terminal can't confirm). Agents: don't retry; tell your owner.",
                        m.name,
                        consumer_label(c, &consumer),
                        delivery.as_str()
                    ),
                )),
                Some(t) => phone::check_grant(vault, t, &phone::grant_detail(&m.id, &consumer, delivery, b.env_name.as_deref(), b.file_name.as_deref()))
                    .and_then(|()| take_proof(vault, c, GRANT_READ_CONFIRM_ACTION, Some(&m.id), Some(t)).map(|_| ())),
            };
            if let Err(e) = proof {
                crate::vault::auth_audit("vault-grant-read", &stamp, &format!("deny {}: {}", m.name, e.code), "-");
                return Err(e);
            }
            crate::vault::auth_audit("vault-grant-read", &stamp, &format!("ok {} as {}", m.name, delivery.as_str()), "-");
        }
    }
    let service = (consumer.kind == ConsumerKind::PublishedService).then(|| to.split_once(':').map(|x| x.1).unwrap_or(to).to_string());
    let g = vault
        .grant(
            GrantRequest {
                selector: sel.clone(),
                consumer,
                delivery,
                env_name: b.env_name.clone(),
                file_name: b.file_name.clone(),
                hosts_narrowed: b.hosts.clone(),
                expires_at,
                version: b.version,
            },
            &c.actor,
        )
        .map_err(|e| match &service {
            Some(label) => service_share_refusal(vault, c, &sel, label, delivery, b.env_name.as_deref(), e),
            None => with_what_works(vault, c, &sel, e),
        })?;
    if delivery == Delivery::Api {
        crate::vault::auth_audit("vault-api-grant", &c.actor.stamp(), &format!("ok {}", g.secret_id), "-");
    }
    if let Some((job_id, sid)) = &held_job {
        crate::jobs::confirm_again::confirmed(job_id, sid);
    }
    // A share with a job is said on its workspace's Thread at once.
    if g.consumer.kind == ConsumerKind::Job {
        crate::jobs::routes::grant_note(&g.consumer, &vault.meta(&sel, &c.actor).map(|m| m.name).unwrap_or_default(), delivery.as_str(), &c.actor);
    }
    let mut out = json!({ "ok": true, "grant": g });
    // Papercut 8: what a running session gets from this grant. A file
    // reaches the live sessions it covers now; env and ssh-agent items
    // can't reach a running process.
    if let Some(reach) = grant_reach(vault, &g.consumer, delivery) {
        out["reach"] = reach.into();
    }
    // 0.46.11 field report: a secret granted to an App reaches it at its
    // next start. Say so (and to its agent), re-host an idle App whose
    // DATABASE_URL it is, and re-send its nft rule when that URL names
    // another database.
    if g.consumer.kind == ConsumerKind::PublishedService && matches!(delivery, Delivery::Env | Delivery::File) {
        let env = (delivery == Delivery::Env).then(|| {
            g.env_name.clone().or_else(|| vault.meta(&sel, &c.actor).ok().map(|m| k2_vault::delivery::default_env_name(&m.name))).unwrap_or_default()
        });
        if let Some(app) = crate::apps::reach::after_service_grant(&g.consumer.id, env.as_deref()) {
            if let Some(n) = app["note"].as_str() {
                out["reach"] = n.into();
            }
            out["app"] = app;
        }
    }
    // A compute grant to a node another K2 server owns (review B-L3).
    if let Some(w) = crate::compute_secrets::grant_warning(&g.consumer) {
        out["warning"] = w.into();
    }
    Ok(out)
}

/// K2 Cores field report (2026-10-28): an agent's share with its own
/// published service, refused because a person gave the secret
/// (`vault_owner_confirm_required`), ended "ask the owner to change it in
/// Settings → Vault", and Settings → Vault can't share with a service. The
/// refusal keeps its code and reason and names the command the owner runs
/// instead, from their own terminal (that grant asks for a person's
/// confirm, VC-B2). Only for a passport; any other refusal is unchanged.
fn service_share_refusal(
    vault: &LocalVault,
    c: &VaultCaller,
    sel: &Selector,
    service: &str,
    delivery: Delivery,
    env_name: Option<&str>,
    e: VaultError,
) -> VaultError {
    if e.code != "vault_owner_confirm_required" || !c.is_passport() {
        return e;
    }
    let Ok(m) = vault.meta(sel, &c.actor) else { return e };
    let Some(scope) = scope_flag(&m.scope) else { return e };
    let reason = e.hint.strip_suffix(k2_vault::error::OWNER_CONFIRM_SUFFIX).unwrap_or(&e.hint);
    let env = env_name.map(|n| format!(" --env-name {n}")).unwrap_or_default();
    // With a card available the closing line asks; the terminal stays the
    // way to do it without one. Without a card this text is unchanged.
    let how = if share_card_for(c, &m, delivery) {
        "The owner or an Admin can allow it on a permission card: run the line below to ask them. They could also run this in their own terminal"
    } else {
        "Settings → Vault can't share with a service, so ask the owner or an Admin to run this in their own terminal"
    };
    VaultError::new(
        e.code,
        e.status,
        format!(
            "{reason}. {how} (Terminal or iTerm, not a {PRODUCT_NAME} terminal; it asks for Touch ID or your password; --scope is there because their default scope is server): {CLI_NAME} publish secret add {service} {} --scope {scope} --as {}{env}",
            m.name,
            delivery.as_str()
        ),
    )
}

/// Can a `vault.share-service` card do what this agent was refused? Cards on
/// for its workspace, the secret is that workspace's own, and the delivery is
/// one a card gives (`file`, `env`).
fn share_card_for(c: &VaultCaller, m: &k2_vault::SecretMeta, delivery: Delivery) -> bool {
    let Some(ws) = c.workspace_id() else { return false };
    m.scope.kind == ScopeKind::Workspace
        && m.scope.id == ws
        && crate::permission::actions::vault::CHOICES.contains(&delivery.as_str())
        && k2_core::permission::gate::enabled_for(ws)
}

/// Papercut 8: what a grant to agent sessions means for the ones already
/// running. A `file` grant is written into every live session it covers
/// now ([`crate::vault::spawn::top_up_all`]); env and ssh-agent grants
/// can't reach a running process. `None` for other consumers (services,
/// jobs, compute) and other deliveries.
pub(crate) fn grant_reach(vault: &LocalVault, consumer: &k2_vault::Consumer, delivery: Delivery) -> Option<String> {
    if !matches!(consumer.kind, ConsumerKind::Workspace | ConsumerKind::Session) {
        return None;
    }
    let restart = crate::vault::spawn::RESTART_TO_RECEIVE;
    match delivery {
        Delivery::File => {
            let n = crate::vault::spawn::top_up_all(vault);
            Some(format!(
                "running sessions get the file in $K2_SECRETS_DIR now ({n} written); one started before 0.46.5 may have no $K2_SECRETS_DIR: {restart} ({CLI_NAME} vault sync says)"
            ))
        }
        Delivery::Env => Some(format!("env arrives in new sessions only: {restart}")),
        Delivery::Agent => Some(format!("ssh keys arrive on $SSH_AUTH_SOCK in new sessions: {restart}")),
        _ => None,
    }
}

/// The workspace a `session:<id>` consumer belongs to: a live passport's
/// session, else the session tables. `None`: K2 can't tell.
fn session_workspace(session_id: &str) -> Option<String> {
    if let Some(ws) = crate::session_token::workspace_for_session(session_id) {
        return Some(ws);
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace_session_handles::project_id_for_session_id(&conn, session_id).ok().flatten()
}

/// A share with a session reaches only the id a running session's passport
/// holds. `k2 whoami` and `$K2_SESSION_ID` show the chat's id, which is another
/// id, and an ended session never comes back: refused, so a share can't
/// silently reach nothing. Revoking is never refused.
fn session_can_receive(c: &VaultCaller, id: &str) -> Result<(), VaultError> {
    let known = c.session_id.as_deref() == Some(id)
        || crate::session_token::workspace_for_session(id).is_some()
        || crate::session_liveness::is_live(id);
    if known {
        return Ok(());
    }
    let is_a_chat = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace_session_handles::project_id_for_session_id(&conn, id).ok().flatten().is_some()
    };
    let what = if is_a_chat {
        format!("{id} is a chat's id (the one {CLI_NAME} whoami shows), not a running session's")
    } else {
        format!("no running session has the id {id}")
    };
    Err(err(
        "session_not_running",
        400,
        format!("{what}, so this share would reach nothing. Share with ws:<name>, or ask the owner for the id ({CLI_NAME} sessions live <workspace>, owner only)"),
    ))
}

/// R8 review fix 3: an IT agent ("Allow managing server-wide secrets") may
/// grant a server secret to another workspace's session, never to any
/// session of its own workspace (its sidecars, pinned chat, heartbeat
/// sessions), and not to a session K2 can't place (fail closed; grant to
/// `ws:<name>` instead). `vault_self_grant` only covered its current
/// session before.
pub(crate) fn session_self_grant(actor: &Actor, scope: ScopeKind, session_ws: Option<String>) -> Result<(), VaultError> {
    let Some(a) = actor.agent() else { return Ok(()) };
    if !a.vault_manage || scope != ScopeKind::Server {
        return Ok(());
    }
    match session_ws {
        Some(ws) if ws != a.workspace_id => Ok(()),
        Some(_) => Err(VaultError::forbidden(
            "vault_self_grant",
            "an agent can't grant a server secret to a session of its own workspace; ask the owner",
        )),
        None => Err(VaultError::forbidden(
            "vault_self_grant",
            concat!(product_name!(), " can't tell which workspace that session belongs to; grant to ws:<name> instead"),
        )),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeBody {
    #[serde(flatten)]
    sel: Sel,
    grant_id: Option<String>,
    from: Option<String>,
}

fn revoke(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: RevokeBody = parse(body)?;
    if let Some(id) = b.grant_id.as_deref() {
        // Secret-env (SE28): a compute grant's running jobs keep what they
        // got; say which ones.
        let before = vault.grant_info(id);
        let names = recall_names(vault, before.iter().map(|g| g.secret_id.as_str()));
        vault.revoke(id, &c.actor)?;
        let running: Vec<Value> = before.iter().flat_map(|g| crate::compute_secrets::running_with(&g.secret_id, &g.consumer)).collect();
        let mut out = revoked_json(&[id.to_string()], running);
        let secret_ids: Vec<String> = before.iter().map(|g| g.secret_id.clone()).collect();
        recall_files(vault, &secret_ids, &names, true, &mut out);
        return Ok(out);
    }
    let sel = selector(c, &b.sel)?;
    let from = b.from.as_deref().ok_or_else(|| err("consumer_required", 400, "--from ws:<name> or a grant id"))?;
    let consumer = consumer_for(c, from)?;
    let mut done = vec![];
    let mut running = vec![];
    let mut secret_ids = vec![];
    let grants = vault.grants(&sel, &c.actor)?;
    let names = recall_names(vault, grants.iter().map(|g| g.secret_id.as_str()));
    for g in grants {
        if g.consumer == consumer {
            vault.revoke(&g.id, &c.actor)?;
            running.extend(crate::compute_secrets::running_with(&g.secret_id, &g.consumer));
            secret_ids.push(g.secret_id);
            done.push(g.id);
        }
    }
    if done.is_empty() {
        return Err(VaultError::not_found("no share to remove"));
    }
    let mut out = revoked_json(&done, running);
    recall_files(vault, &secret_ids, &names, true, &mut out);
    Ok(out)
}

/// The file names a secret can have in a session's dir: its name, and any a
/// share gave it. Read before the secret or the share goes.
fn recall_names<'a>(vault: &LocalVault, ids: impl Iterator<Item = &'a str>) -> Vec<String> {
    let system = Actor::System("vault-recall".into());
    let mut names = vec![];
    for id in ids {
        let sel = Selector::Id(id.to_string());
        if let Ok(m) = vault.meta(&sel, &system) {
            names.push(m.name);
        }
        if let Ok(grants) = vault.grants(&sel, &system) {
            names.extend(grants.into_iter().filter_map(|g| g.file_name));
        }
    }
    names
}

/// "1 running session", "2 running sessions".
fn running_sessions(n: usize) -> String {
    format!("{n} running session{}", if n == 1 { "" } else { "s" })
}

/// After a secret stopped reaching someone: take its file out of every live
/// session that no longer gets it, and say what that did, what K2 couldn't
/// check and what it can't do. It never says "no session had it" unless K2
/// checked every session that could have. Every count is about this secret:
/// a session counts when its record or its files name it. `share_only`: a
/// revoke, so other sessions may keep it.
fn recall_files(vault: &LocalVault, secret_ids: &[String], names: &[String], share_only: bool, out: &mut Value) {
    let swept = crate::vault::spawn::sweep_live(vault);
    let of_this = |v: &[(String, String)]| v.iter().filter(|(_, id)| secret_ids.contains(id)).count();
    let removed = of_this(&swept.removed);
    let not_removed = of_this(&swept.not_removed);
    let unchecked_here: Vec<&String> = swept.unchecked.iter().filter(|(_, ids)| ids.iter().any(|i| secret_ids.contains(i))).map(|(code, _)| code).collect();
    let unchecked = unchecked_here.len();
    let untracked = swept.untracked.iter().filter(|files| files.iter().any(|f| names.contains(f))).count();
    let jobs = crate::vault::spawn::job_runs_holding(secret_ids);
    let mut words: Vec<String> = vec![];
    if removed > 0 {
        let who = if share_only { " that no longer get it" } else { "" };
        words.push(format!("{PRODUCT_NAME} removed its file from {}{who}.", running_sessions(removed)));
    } else if not_removed + unchecked + untracked + jobs == 0 {
        words.push(if share_only { "No file had to be removed from a running session." } else { "No running session had it as a file." }.to_string());
    }
    if not_removed > 0 {
        words.push(format!(
            "{PRODUCT_NAME} couldn't remove its file from {}: {PRODUCT_NAME} tries again within a minute. Until then the file can still be read in $K2_SECRETS_DIR there.",
            running_sessions(not_removed)
        ));
    }
    if let Some(code) = unchecked_here.first() {
        words.push(format!(
            "{PRODUCT_NAME} couldn't check {} ({code}), so its file may still be in $K2_SECRETS_DIR there. {PRODUCT_NAME} tries again within a minute. To be sure now, delete the file there, or restart those sessions.",
            running_sessions(unchecked)
        ));
    }
    if untracked > 0 {
        words.push(format!(
            "{PRODUCT_NAME} has no record of the files in {} (they started before this {PRODUCT_NAME} update), so it left them alone. A file in $K2_SECRETS_DIR there named after this secret may be its copy: delete it, or restart those sessions.",
            running_sessions(untracked)
        ));
    }
    if jobs > 0 {
        words.push(format!("{jobs} running {CLI_NAME} job run{} keep{} its file until {} ended.", if jobs == 1 { "" } else { "s" }, if jobs == 1 { "s" } else { "" }, if jobs == 1 { "it has" } else { "they have" }));
    }
    if share_only {
        words.push("Sessions it is still shared with keep their file.".to_string());
    }
    words.push(concat!(product_name!(), " can't take back a value a session already read or copied, or an environment variable in a running session (it stays until that session restarts). Copies made with ", cli_name!(), " vault file or env-file can stay for up to an hour. If the key may have leaked, change it at the provider.").to_string());
    out["filesRemoved"] = json!(removed);
    out["filesNotRemoved"] = json!(not_removed);
    out["sessionsUnchecked"] = json!(unchecked);
    out["sessionsUntracked"] = json!(untracked);
    out["jobRunsHolding"] = json!(jobs);
    out["recall"] = json!(words.join(" "));
}

/// The revoke answer. `stillRunning` (compute grants, SE28): jobs that
/// already got the value keep it until they end; only later attempts are
/// refused. Absent when none, so other revokes answer as before.
fn revoked_json(done: &[String], running: Vec<Value>) -> Value {
    let mut v = json!({ "ok": true, "revoked": done });
    if !running.is_empty() {
        v["stillRunning"] = Value::Array(running);
        v["note"] = concat!("these jobs already have the value in their environment; revoking stops the next attempt, not them (", cli_name!(), " compute cancel <job> stops one)").into();
    }
    v
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusBody {
    #[serde(flatten)]
    sel: Sel,
    #[serde(default)]
    yes: bool,
}

fn status_change(vault: &LocalVault, c: &VaultCaller, path: &str, body: &[u8]) -> Result<Value, VaultError> {
    let b: StatusBody = parse(body)?;
    let sel = selector(c, &b.sel)?;
    // Its id, before a destroy takes it. Only to count its files below: the
    // calls that follow make the caller's own checks.
    let secret_id = vault.meta(&sel, &Actor::System("vault-recall".into())).map(|m| m.id);
    let names = recall_names(vault, secret_id.as_deref().into_iter());
    match path {
        DISABLE => vault.disable(&sel, &c.actor)?,
        ENABLE => {
            vault.enable(&sel, &c.actor)?;
            return Ok(json!({ "ok": true }));
        }
        _ => {
            if !b.yes {
                return Err(err("confirm_destroy", 400, "destroying removes every version; add --yes"));
            }
            vault.destroy(&sel, &c.actor)?
        }
    }
    let mut out = json!({ "ok": true });
    recall_files(vault, &secret_id.into_iter().collect::<Vec<_>>(), &names, false, &mut out);
    Ok(out)
}

fn get_value(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: Sel = parse(body)?;
    if c.actor.agent().is_none() {
        return Err(err("use_reveal", 403, concat!("people see a value with reveal (it needs a confirm): ", cli_name!(), " vault reveal NAME from a terminal outside ", product_name!())));
    }
    let sel = selector(c, &b)?;
    let who = c.requester()?;
    // D (2026-10-30): a refusal names the delivery that does work.
    let name = b.name.clone().unwrap_or_default();
    // Another scope's name it can't reach: the one answer the use routes
    // give. The card it teaches is for env (none grants api): the way to
    // use such a secret is run or env-file, never into a transcript.
    crate::vault_use_routes::refuse_unreachable(vault, c, &sel, &name, Delivery::Env, Use::Api.action(), &who, None)?;
    let r = vault
        .resolve(&sel, Use::Api, &who)
        .map_err(|e| crate::vault_use_routes::use_refusal(vault, c, &sel, &who, &name, e, Delivery::Api))?;
    Ok(json!({
        "valueB64": base64::engine::general_purpose::STANDARD.encode(r.value.expose()),
        "version": r.version,
        "note": concat!("this value is now in your transcript; prefer ", cli_name!(), " vault fetch"),
    }))
}

// ── confirm, reveal, recovery, keys ─────────────────────────────────

pub(crate) fn human_admin(c: &VaultCaller) -> Result<(), VaultError> {
    if c.is_passport() || !c.actor.is_admin_human() {
        return Err(err("owner_only", 403, "this needs the owner or an admin"));
    }
    Ok(())
}

/// Confirm methods this caller can use now (the clone plan shows them).
pub(crate) fn confirm_methods(vault: &LocalVault, c: &VaultCaller) -> Vec<&'static str> {
    methods(vault, c)
}

/// The vault password as a confirm method: refused since 0.47.0.
pub(crate) const VAULT_PASSWORD_METHOD: &str = "vault-password";

/// The refusal for a confirm sent with the vault password (0.47.0).
pub(crate) fn vault_password_refused() -> VaultError {
    err(
        "bad_method",
        400,
        "a confirm takes your own sign-in password (or Touch ID or Windows Hello where this computer offers it), not the vault password",
    )
}

/// Confirm methods this caller can use now (0.47.0): the
/// person's own sign-in password (a login's own; for the owner token, an
/// owner login's), or this computer's own check where it has one (Touch ID
/// or the Mac's password, Windows Hello). Never the vault password.
fn methods(_vault: &LocalVault, c: &VaultCaller) -> Vec<&'static str> {
    let mut m = vec![];
    match &c.actor {
        Actor::Login { .. } => m.push(presence::CONNECT_PASSWORD),
        Actor::Owner if c.channel != Channel::Login && !c.is_passport() => {
            if cfg!(target_os = "macos") {
                m.push(presence::LOCAL_AUTH);
            }
            if cfg!(windows) {
                m.push(presence::WINDOWS_HELLO);
            }
            if !presence::owner_logins().is_empty() {
                m.push(presence::OWNER_LOGIN_PASSWORD);
            }
        }
        _ => {}
    }
    m
}

/// The owner's purges (0.46.18): `k2 app uninstall --purge` and
/// `k2 hostchat purge`. Field report: a headless Linux server with no owner
/// login and no vault password refused both with `no_confirm_method` and
/// no way forward. The Steward's ruling: no terminal-outside-K2 shortcut
/// (anything running as the server's user can leave K2's process tree on
/// purpose). Instead the owner token confirms them with an owner login's
/// own sign-in password ([`owner_password_ok`]); with no owner login the
/// refusal names the one command that makes one, and that command is
/// the owner-login change with this computer's own check
/// (`connect_users_routes::owner_login_gate`), which no agent passport can
/// reach.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const OWNER_PASSWORD_ACTIONS: &[&str] =
    &[crate::apps::access::PURGE_CONFIRM, crate::sew::routes::CONFIRM_PURGE, crate::cross_brand_clients::CONFIRM_ACTION];

/// The refusal for a confirm on a server with no way to confirm at all
/// (the owner token, no owner login, no Touch ID or Windows Hello).
pub(crate) fn no_owner_password_hint() -> String {
    format!(
        "this needs your own sign-in password, and this server has no owner login yet (and no Touch ID or Windows Hello). Make one from your own terminal on this server (not a {PRODUCT_NAME} terminal): {CLI_NAME} users add <your-name> --role owner --keep-password, or sign in with your own login. Then try again: it asks for that password. On a server with no owner yet, creating the first owner login is only as strong as access to this server's terminal. Agents: don't run it; tell your owner.",
    )
}

/// May the owner token confirm with an owner login's password? Any step
/// since 0.47.0 (the person's own sign-in password): only the owner token
/// (not a passport, not a Connect login, which has its own password), once
/// an owner login exists. The password is the proof, whatever the channel.
fn owner_password_ok(_vault: &LocalVault, c: &VaultCaller, _action: &str) -> bool {
    !c.is_passport() && matches!(c.actor, Actor::Owner) && c.channel != Channel::Login && !presence::owner_logins().is_empty()
}

/// [`methods`] for one step.
fn methods_for(vault: &LocalVault, c: &VaultCaller, _action: &str) -> Vec<&'static str> {
    methods(vault, c)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmBody {
    action: Option<String>,
    secret_id: Option<String>,
    method: Option<String>,
    password: Option<String>,
    /// `owner-login-password` only: which owner login (the only one when
    /// absent).
    username: Option<String>,
    /// Shown in the macOS sheet ("reveal STRIPE_KEY").
    label: Option<String>,
    /// `clone-carry` only: the clone request the confirm is for. The
    /// daemon rebuilds the plan from it, binds the token to its digest and
    /// writes the sheet's reason itself (CL14); `label` is ignored.
    clone_plan: Option<crate::clone_vault::CarryAsk>,
    /// `systemd-cred` only: the plan the confirm is for (op, secret, unit,
    /// cred, restart). The daemon binds the token to its digest and writes
    /// the sheet's text itself (security review A-M2 / B-L1); `label` and
    /// `secretId` are ignored.
    systemd_cred: Option<crate::vault_systemd_routes::CredPlan>,
    /// `rollback` only: the rollback (secret + target version). When root
    /// units load the secret, the token binds to it and the text lists them
    /// (review A2-N3 / B2-N2).
    rollback_plan: Option<crate::vault_systemd_routes::RollbackPlan>,
    /// `clone-carry` with `clonePlan` only (0.46.1): the agent's clone
    /// proposal this clone runs. The one check then also mints its
    /// `clone-approve` token (`approveToken`), so approving and copying is
    /// one person interaction (`clone_vault::confirm_for_proposal`).
    proposal: Option<String>,
    /// `confirm/start` from the owner's terminal (0.46.17): also raise the
    /// phone card for this step (`phone::raise`).
    phone: Option<bool>,
    /// `confirm/finish`: the phone card raised for this step (`pr_…`); the
    /// computer's own check and the card at once (`phone::finish`).
    phone_request: Option<String>,
    /// `phone: true`: the terminal's folder; the card goes on the Thread of
    /// the workspace it is in.
    workspace_path: Option<String>,
    /// `phone: true`: a workspace to put the card on instead.
    thread: Option<String>,
    /// `phone: true` for `grant-read`: the share itself (the grant body),
    /// named on the card and bound to the token.
    grant: Option<Value>,
}

/// Sending a person-given secret to another server (prd-agent-secret-
/// handoff-v1 §7.6); `secretId` = the source secret's id.
pub const HANDOFF_CONFIRM_ACTION: &str = "handoff-send";

pub(crate) const CONFIRM_ACTIONS: &[&str] = &[
    HANDOFF_CONFIRM_ACTION,
    // 0.46.20: loosening one of an agent's switches (`agent_access::
    // presence`), bound to `<workspace>:<toggle>[:<core>]` or the card's
    // request; and enrolling a phone's approver keys (bound to
    // `<login>:<device id>`). Every caller, the owner token included.
    crate::agent_access::presence::CONFIRM_ACTION,
    crate::agent_access::keys::ENROL_CONFIRM,
    // Box moves (prd-box-move-carry-v1 §3.3): export, import, undo,
    // unfreeze and a held step's approval; bound to the step (or `mv_…`).
    crate::migrate_secrets_routes::CONFIRM_ACTION,
    "reveal",
    // VC-B2: a grant that lets the grantee read the value, from the owner
    // token (`secretId` = the secret's id).
    GRANT_READ_CONFIRM_ACTION,
    // The `vault.share-service` card: bound to the permission request.
    crate::permission::actions::vault::SHARE_CONFIRM,
    // The `apps.chat-key` and `sew.space-governance` cards (0.46.7): bound
    // to the permission request; Allow turns each into the route's own
    // confirm (`chat-key`, `chat-governance`) for the same person.
    crate::permission::actions::chat_cards::KEY_CONFIRM,
    crate::permission::actions::chat_cards::GOV_CONFIRM,
    // Sew 0.9.0 recording in Apps: the `apps.recording` card (bound to the
    // request; Allow turns it into `app-recording-owner` for the same
    // person), an App's widening (`app-recording`, bound to the App), a
    // Space's override (`recording-space`, `<app>:<space>`), the CUI/FCI
    // lock (`recording-lock`, the Space) and org policies
    // (`recording-policy`, this install).
    crate::permission::actions::recording::CONFIRM,
    crate::apps::recording_routes::CONFIRM_WIDEN,
    crate::apps::recording_routes::CONFIRM_OWNER,
    crate::sew::recording_settings::CONFIRM_SPACE,
    crate::sew::recording_settings::CONFIRM_LOCK,
    crate::sew::recording_settings::CONFIRM_POLICY,
    // 0.46.17: the `voice.recording-start-level` and `voice.recording-dm`
    // cards, bound to the request; the dm card's Allow turns it into
    // `recording-policy` for the same person.
    crate::permission::actions::voice_recording::START_CONFIRM,
    crate::permission::actions::voice_recording::DM_CONFIRM,
    "kek-rotate",
    "rekey",
    "rollback",
    "restore",
    // Minted only by this computer's own user check (`presence`), never by
    // the vault password.
    presence::RECOVERY_SETUP,
    presence::PASSWORD_SET,
    presence::BACKUP_EXPORT_INITIAL,
    presence::BOX_MOVE_EXPORT,
    presence::BACKUP_KEY_ADD,
    presence::OWNER_LOGIN,
    presence::ISOLATION_LAYOUT,
    presence::KERNEL_CHECKS,
    presence::AGENTS_NOPASSWD,
    "recovery-rotate",
    "confirm-password-change",
    "legacy-export",
    // VU-B1 (0.46.6): adding, replacing or removing the backup key (who can
    // open the vault), and the K2 app writing a vault snapshot. Every
    // caller, the owner token included (agents can read it).
    crate::vault_use_routes::BACKUP_KEY_CONFIRM,
    crate::vault_use_routes::BACKUP_EXPORT_CONFIRM,
    // A carry export (secrets sealed for another computer's vault), bound
    // to the target vault id; every caller that may export (people only).
    crate::vault_use_routes::CARRY_EXPORT_CONFIRM,
    // Node admin (prd-k2-node-admin-v1 §7.4): approving a held request;
    // the token is bound to the request id (`secretId`).
    "node-admin",
    // Node rosters, lanes, seats (0.46.10 C1/C3a): a person approving a
    // held trust request (`secretId` = the `ctr_…` id) or turning a node
    // owner's secrets consent on (`consent:<roster key fp>`); and signer
    // pairing (`ci-signer`: `add:<signer fp prefix>`, then the `csp_…`
    // pairing id to read the SAS). Every caller, the owner token included.
    k2_core::compute::trust::CONFIRM_TRUST,
    k2_core::compute::trust::CONFIRM_SIGNER,
    // Garden v3 data sources (contract-sources-v1 §4.3): binding a secret
    // to one source (`secretId` = the source id), and one confirm for a
    // batch approval (`secretId` = the batch hash).
    "source-secret",
    "source-batch",
    // Agent hire (prd-agent-hire-templates-v1 HT5/T18): minting an API key
    // that can hire agents, for every caller (owner token included).
    "hire-key-mint",
    // App runtime (prd-k2-app-runtime-v1 §5.6): approving a held App
    // request (0.46.0 grace kinds and S15 egress widenings; `secretId` =
    // the request id), and minting an App-scoped key (`secretId` = the
    // App's service id). Every caller, the owner token included (AR14).
    "app-approve",
    "app-key-mint",
    // Custom App push (prd-custom-app-push-v1 CP13, CP17): setting or
    // removing an App's Apple/Google push keys, every caller (the owner
    // token included: agents can read it). `secretId` = the service id.
    crate::app_push::creds::CONFIRM_ACTION,
    crate::app_push::CONFIRM_ON,
    // App phone pairing (prd-app-phone-pairing-v1 CP22, V22): which phone
    // apps open an App's sign-in codes, every caller (the owner token
    // included: agents can read it). `secretId` = the service id.
    crate::app_pairing::CONFIRM_ACTION,
    // App-governed Spaces S1 (0.46.7): giving an App a chat key or widening
    // it (vs-live AG-6), every caller, the owner token included (agents can
    // read it). `secretId` = the service id.
    crate::apps::chat_key_routes::CONFIRM_ACTION,
    // App runtime (prd-k2-app-runtime-v1 §4.3): moving one App out of its
    // guarded container into the process exception (`secretId` = App id).
    "app-process-exception",
    // Per-agent App permissions (prd-agent-app-permissions-v1 slice E):
    // `k2 app uninstall --purge` deletes the App's data, so it needs the
    // person every time, owner token included (`secretId` = App id).
    crate::apps::access::PURGE_CONFIRM,
    // App hand-over (prd-app-handoff-v1 H19): giving an App to another
    // workspace (handover / unpark; `secretId` = App id, or
    // `release:<workspace id>` for a whole release). Every caller, the
    // owner token included (agents can read it).
    crate::apps::handover_guard::CONFIRM_ACTION,
    // Sew on K2 (S29 K12, person-only steps): purging all Sew data,
    // revealing the master recovery key, dropping the retiring master key
    // after a rotation. `secretId` = the Sew install id (or `none`).
    "sew-purge",
    "sew-recovery-key",
    "sew-drop-prev",
    // item 12 (0.46.5): upgrading Sew FROM a binary K2 doesn't know,
    // accepted by its sha256 (`secretId` = `<install id>:<sha256>`).
    crate::sew::routes::CONFIRM_ACCEPT_BINARY,
    // The emergency Sew rollback across a schema change:
    // chat written since the upgrade leaves the live chat
    // (`secretId` = `<install id>:<bundle>`; the card binds its own to the
    // request id).
    crate::sew::supervisor::CONFIRM_ROLLBACK_DATA_LOSS,
    // Sew's recorder install (0.46.11 K-a): an Owner or Admin in person
    // (`secretId` = the Sew install id; the card binds its own to the
    // request id).
    crate::sew::recording::CONFIRM_ENABLE,
    // Clone carries vault secrets (prd-clone-carries-threads-and-vault-v1
    // §6.4, CL14): copying secrets (or sending .env files) to a clone;
    // `secretId` = `clone:<sha256(plan)>`, reason written by the daemon.
    crate::clone_vault::CONFIRM_ACTION,
    // Clone proposals (prd-clone-carries-threads-and-vault-v1 CL14):
    // approving an agent's clone proposal (`secretId` = the proposal id).
    "clone-approve",
    // Sew chat passes (S28 §7.4, KM13): an emergency wipe of the chat-pass
    // signing keys needs a person, not the owner token alone.
    "chat-keys-emergency",
    // App-governed Spaces (Sew 0.6.0, AG-7): switching who governs a Space
    // (`app` | `sew`) is the owner's or an Admin's, in person, never an
    // agent's "Manage Sew" (`secretId` = `<app>:<space>:<governance>`).
    crate::sew::governed::CONFIRM_GOVERNANCE,
    // Sew owner handoff (S32 §11.1): minting a code
    // that opens Sew as its install owner needs a person.
    "chat-owner-handoff",
    // Ending owner chat sessions a handoff opened (`k2 hostchat
    // owner-sessions end`): a person, never an agent (`secretId` = the
    // `own_` sid, or `all`).
    crate::chat_pass::handoff::END_CONFIRM_ACTION,
    // Sew chat S30 (K18, KM13 person-proof): approving one queued agent
    // post (`secretId` = the `out_…` id) or a batch (`secretId` = the
    // batch hash), and a person approving after the fact a post an
    // assistant made on their behalf (`secretId` = the write's `act_…` id).
    k2_core::sew_chat::CONFIRM_APPROVE,
    k2_core::sew_chat::CONFIRM_APPROVE_BATCH,
    k2_core::sew_chat::CONFIRM_BEHALF_APPROVE,
    // RS-A15 (0.46.1): a Garden widget's `guests.setRooms`, confirmed on
    // K2's sheet outside the frame (`secretId` = the change's hash).
    crate::garden_data::guest_rooms::CONFIRM_ACTION,
    // prd-vault-gaps-v1 item 4: putting a secret into a root unit's
    // systemd credential, or taking it off (`secretId` = the secret id).
    crate::vault_systemd_routes::CONFIRM_ACTION,
    // Email Notifications (prd-email-notifications-core-v1 §5.3, 0.46.5):
    // adding a sender (`secretId` = its address), the system sender (its
    // address), a relay login (host|fromDomain|username, L11), a test send (the sender's
    // address), turning an App's email on and its any-address scope
    // (serviceId|senderAddress, L11). Every caller, the owner token included.
    crate::email_notify::CONFIRM_SENDER,
    crate::email_notify::CONFIRM_SYSTEM_SENDER,
    crate::email_notify::CONFIRM_RELAY,
    crate::email_notify::CONFIRM_TEST,
    crate::email_notify::CONFIRM_APP_ON,
    crate::email_notify::CONFIRM_APP_ANY,
    // N6 (0.46.6): resuming an auto-paused sender (`secretId` = its address).
    crate::email_notify::CONFIRM_RESUME,
    // N10 (0.46.6): a workspace's agent email notices (`secretId` =
    // projectId|senderAddress).
    crate::email_notify::CONFIRM_AGENT_ON,
    // LLM subscription auto-rotate: turning it on is a
    // person's own decision (it may conflict with the provider's terms), so
    // never the owner token alone (`secretId` = the tool).
    k2_core::llm_accounts::auto_next::CONFIRM_ACTION,
    // The owner answering their own terminal's vault confirm from the phone
    // (0.46.17, the `vault.owner-confirm` card): bound to the request id.
    phone::CARD_CONFIRM,
    // SOC 2 report card B-4 (§2.7): purging compliance evidence, bound to
    // the stored pending purge (`secretId` = its `cp_…` id). Every caller,
    // the owner token included (agents can read it).
    crate::compliance_routes::PURGE_CONFIRM_ACTION,
    // Cross-brand sign-in (0.46.20, Steward condition 5): turning on "Let
    // other brands' apps sign in here" needs the person every time, the
    // owner token included (agents can read it). No `secretId`.
    crate::cross_brand_clients::CONFIRM_ACTION,
    // Agent sudo (0.47.1, the `root.run` card): one root command an agent
    // typed, bound to the request id (`secretId`). People only.
    crate::agent_sudo::CONFIRM_ACTION,
];

/// The words a person approves for a confirm whose action has no builder
/// of its own (`bound_step`'s last branch), each a verb phrase: macOS
/// shows its sheet as "<app> is trying to <text>" ([`sheet_text`]), and
/// the phone card and the CLI print the same words. A client's label
/// follows in brackets. Every other action's words come from its builder.
const CONFIRM_WORDS: &[(&str, &str)] = &[
    (HANDOFF_CONFIRM_ACTION, "send a secret you gave to another server"),
    (crate::migrate_secrets_routes::CONFIRM_ACTION, "move this vault's secrets between servers (a step of a box move)"),
    ("reveal", "reveal a secret"),
    (GRANT_READ_CONFIRM_ACTION, "let a grant read a secret's value"),
    (crate::sew::recording_settings::CONFIRM_SPACE, "change call recording in a chat Space"),
    (crate::sew::recording_settings::CONFIRM_LOCK, "lock call recording in a chat Space"),
    (crate::sew::recording_settings::CONFIRM_POLICY, "change this server's call recording policy"),
    ("kek-rotate", "rotate the vault's key"),
    ("rekey", "re-key the vault"),
    ("rollback", "roll a secret back to an earlier version"),
    ("restore", "restore the vault from a backup, or accept an older copy of it"),
    ("recovery-rotate", "replace the vault's recovery key"),
    ("confirm-password-change", "change the vault password"),
    ("legacy-export", "export the vault's secrets the old way"),
    (k2_core::compute::admin::CONFIRM_ACTION, "approve a held compute node request"),
    ("source-secret", "bind a secret to a Garden data source"),
    ("source-batch", "approve a batch of Garden data source requests"),
    ("hire-key-mint", "make an API key that can hire agents"),
    ("app-approve", "approve a held App request"),
    ("app-key-mint", "make a key for an App"),
    (crate::apps::exception::CONFIRM_ACTION, "loosen an App's wall (its process exception)"),
    (crate::apps::access::PURGE_CONFIRM, "delete an App and its data"),
    (crate::apps::handover_guard::CONFIRM_ACTION, "hand an App to another agent"),
    (crate::cross_brand_clients::CONFIRM_ACTION, "let other brands' apps sign in to this server"),
    ("sew-purge", "remove Sew and its data from this server"),
    ("sew-recovery-key", "show Sew's recovery key"),
    ("sew-drop-prev", "finish a Sew master key change (drop the old key)"),
    (crate::sew::routes::CONFIRM_ACCEPT_BINARY, "accept a Sew program this server doesn't know"),
    (crate::sew::supervisor::CONFIRM_ROLLBACK_DATA_LOSS, "roll Sew back to a version that loses data"),
    (crate::sew::recording::CONFIRM_ENABLE, "turn on call recording in Sew"),
    ("clone-approve", "approve a workspace clone"),
    ("chat-keys-emergency", "wipe the chat keys in an emergency"),
    (crate::sew::governed::CONFIRM_GOVERNANCE, "change who governs a chat Space"),
    ("chat-owner-handoff", "open Sew as its owner in your browser (a one-time code)"),
    (crate::chat_pass::handoff::END_CONFIRM_ACTION, "end the owner's chat sessions"),
    (k2_core::sew_chat::CONFIRM_APPROVE, "approve a queued chat post"),
    (k2_core::sew_chat::CONFIRM_APPROVE_BATCH, "approve a batch of queued chat posts"),
    (k2_core::sew_chat::CONFIRM_BEHALF_APPROVE, "approve a post an assistant made for you"),
    (crate::garden_data::guest_rooms::CONFIRM_ACTION, "change a Garden's guest rooms"),
    (k2_core::llm_accounts::auto_next::CONFIRM_ACTION, "let your AI subscriptions switch to the next one by themselves"),
    (crate::agent_sudo::CONFIRM_ACTION, "run a command as root on this server for an agent (the card shows the exact command)"),
];

/// [`CONFIRM_WORDS`]' words for `action`. Every action that reaches
/// `bound_step`'s last branch has a row (a test holds them to the list).
fn confirm_words(action: &str) -> &'static str {
    CONFIRM_WORDS.iter().find(|(a, _)| *a == action).map_or("approve a vault confirm", |(_, w)| *w)
}

/// The text of this computer's own person check for a vault confirm
/// (Touch ID or the login password on a Mac, Windows Hello on Windows).
/// macOS shows "<app> is trying to <text>", so the text starts with a
/// verb and names the vault: "use your <product> vault to <the words>",
/// the words being a builder's or [`CONFIRM_WORDS`]' (control characters
/// dropped, at most 160 characters, a capitalised first verb in lower
/// case). `presence::prompt` words the person checks of its own actions.
pub(crate) fn sheet_text(reason: &str) -> String {
    let words: String = reason.chars().filter(|ch| !ch.is_control()).take(160).collect();
    let words = words.trim();
    let mut chars = words.chars();
    let words = match (chars.next(), chars.next()) {
        // "Give …" reads "give …"; "SMTP …" or "WARNING" is left alone.
        (Some(a), Some(b)) if a.is_uppercase() && b.is_lowercase() => format!("{}{}", a.to_lowercase(), &words[a.len_utf8()..]),
        _ => words.to_string(),
    };
    format!("use your {PRODUCT_NAME} vault to {words}")
}

fn confirm_start(vault: &LocalVault, c: &VaultCaller, body: &[u8], ingress: &str) -> Result<Value, VaultError> {
    human_admin(c)?;
    let b: ConfirmBody = parse(body)?;
    let action = b.action.as_deref().unwrap_or("");
    // The K5 Admin Agent steps exist only once the rules they need are in
    // the build (until then: today's unknown action).
    if !CONFIRM_ACTIONS.contains(&action) && !presence::admin_action_live(action) {
        return Err(err("bad_action", 400, "unknown confirm action"));
    }
    if action == phone::CARD_CONFIRM {
        return phone::card_start(vault, c, b.secret_id.as_deref());
    }
    if b.phone == Some(true) {
        return phone::raise(vault, c, action, &b, ingress);
    }
    let mut out = match confirm_start_here(vault, c, action, &b) {
        Ok(v) => v,
        // 0.46.17: a server with no check of its own for the owner token (a
        // Linux server with no vault password): the owner's phone is its
        // confirm, answered with an owner login's own password.
        Err(e) if e.code == "no_confirm_method" && phone::only_path(c, action) && !phone::desk_only(action, b.secret_id.as_deref()) => {
            let (server, login) = confirm_identity(c);
            json!({ "methods": [], "expiresIn": 60, "confirmText": null, "server": server, "login": login, "phoneOnly": true })
        }
        Err(e) => return Err(e),
    };
    // 0.46.17: whether the owner's terminal may also ask the phone.
    out["phoneOffered"] = json!(phone::offered(c, action).is_ok() && !phone::desk_only(action, b.secret_id.as_deref()));
    Ok(out)
}

/// `/cli/vault/confirm/start` without the phone: the checks here.
fn confirm_start_here(vault: &LocalVault, c: &VaultCaller, action: &str, b: &ConfirmBody) -> Result<Value, VaultError> {
    if presence::is_action(action) {
        return presence::start(c, action, b.secret_id.as_deref());
    }
    let m = methods_for(vault, c, action);
    if m.is_empty() {
        // Fail closed, with the one step that makes a confirm: the owner's
        // own sign-in (0.46.18 for the purges; every step since 0.47.0).
        return Err(err("no_confirm_method", 409, no_owner_password_hint()));
    }
    let mut owners = None;
    let mut only_owner = None;
    if m.contains(&presence::OWNER_LOGIN_PASSWORD) {
        // The CLI names the login it asks for; with several, it asks which.
        let o = presence::owner_logins();
        only_owner = (o.len() == 1).then(|| o[0].clone());
        owners = Some(o.len());
    }
    // The daemon's own words for what the person approves, shown before
    // they type (systemd-cred plans, rollbacks of placed secrets).
    let text = match (action, b.systemd_cred.as_ref(), b.rollback_plan.as_ref()) {
        (crate::vault_systemd_routes::CONFIRM_ACTION, Some(plan), _) => Some(crate::vault_systemd_routes::confirm_binding(vault, c, plan)?.1),
        ("rollback", _, Some(plan)) => crate::vault_systemd_routes::rollback_binding(vault, c, plan)?.map(|(_, t)| t),
        // A compliance purge: the stored pending purge's words (§2.7).
        (crate::compliance_routes::PURGE_CONFIRM_ACTION, _, _) => match crate::compliance_routes::confirm_reason(action, b.secret_id.as_deref()) {
            Some(r) => Some(r.map_err(|m| err("bad_secret_id", 400, m))?),
            None => None,
        },
        // Turning an agent's permissions on (0.46.20): which agent and which
        // switches, from the server's own records, as the Touch ID text.
        (crate::agent_access::presence::CONFIRM_ACTION, _, _) => match crate::agent_access::presence::confirm_reason(action, b.secret_id.as_deref()) {
            Some(r) => Some(r.map_err(|m| err("bad_secret_id", 400, m))?),
            None => None,
        },
        // Agent sudo (0.47.1): the exact root command and the agent, from
        // the stored request.
        (crate::agent_sudo::CONFIRM_ACTION, _, _) => crate::agent_sudo::confirm_text(b.secret_id.as_deref()),
        _ => None,
    };
    let (server, login) = confirm_identity(c);
    let login = login.or(only_owner);
    let mut out = json!({ "methods": m, "expiresIn": 60, "confirmText": text, "server": server, "login": login });
    if let Some(n) = owners {
        out["ownerLogins"] = json!(n);
    }
    Ok(out)
}

/// Who confirms where, for the password prompt's words (0.46.13 field
/// report: "Your K2 Connect password" read as the k2.dev account's, and the
/// browser offered that saved entry): this server's public name (none
/// without a tunnel) and the Connect login confirming (none for the owner
/// token, which confirms with Touch ID or your password).
pub(crate) fn confirm_identity(c: &VaultCaller) -> (Option<String>, Option<String>) {
    let login = match &c.actor {
        Actor::Login { username, .. } => Some(username.clone()),
        _ => None,
    };
    (crate::boot_status::public_host(), login)
}

/// A login's wrong password at a confirm: which login, and the lockout it
/// counts toward (the sign-in lockout: the same failures count there).
pub(crate) fn confirm_failed_hint(username: &str) -> String {
    format!(
        "that isn't the sign-in password for login {username} on this server. {} misses in 15 minutes lock sign-in from this device for {} minutes",
        k2_core::connect_users::LOCKOUT_THRESHOLD,
        k2_core::connect_users::LOCKOUT_DURATION_MINUTES
    )
}

fn confirm_finish(vault: &LocalVault, c: &VaultCaller, body: &[u8], ingress: &str) -> Result<Value, VaultError> {
    human_admin(c)?;
    let b: ConfirmBody = parse(body)?;
    let action = b.action.as_deref().unwrap_or("");
    if !CONFIRM_ACTIONS.contains(&action) && !presence::admin_action_live(action) {
        return Err(err("bad_action", 400, "unknown confirm action"));
    }
    if action == phone::CARD_CONFIRM {
        return phone::card_finish(vault, c, &b, ingress);
    }
    if let Some(request) = b.phone_request.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        // The phone path (0.46.17): this computer's own check and the
        // owner's phone card at once; the first answer wins.
        if b.proposal.as_deref().is_some_and(|p| !p.trim().is_empty()) {
            return Err(err("bad_method", 400, "a clone proposal's confirm is answered at the computer"));
        }
        let (secret_id, reason, stamp) = phone::step_of(vault, c, action, &b)?;
        let method = b.method.as_deref().unwrap_or("");
        let (t, on) = phone::finish(vault, c, action, secret_id.as_deref(), &reason, &stamp, method, request, ingress)?;
        let mut out = json!({ "token": t, "expiresIn": 60, "confirmedOn": on });
        if action == crate::vault_systemd_routes::CONFIRM_ACTION || b.rollback_plan.is_some() {
            out["reason"] = json!(reason);
        }
        if let Some(s) = secret_id.filter(|_| action == crate::clone_vault::CONFIRM_ACTION) {
            out["secretId"] = json!(s);
        }
        return Ok(out);
    }
    if presence::is_action(action) {
        // Bound to the daemon's own form of the folder, key or login.
        let method = b.method.as_deref().unwrap_or("");
        let t = presence::finish(vault, c, action, b.secret_id.as_deref(), method, b.username.as_deref(), b.password.as_deref(), ingress)?;
        return Ok(json!({ "token": t, "expiresIn": 60 }));
    }
    if action == crate::clone_vault::CONFIRM_ACTION {
        if let Some(pid) = b.proposal.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let ask = b.clone_plan.as_ref().ok_or_else(|| err("clone_plan_required", 400, "a clone-carry confirm needs the clone request (clonePlan)"))?;
            return crate::clone_vault::confirm_for_proposal(vault, c, ask, pid, b.method.as_deref().unwrap_or(""), b.password.as_deref(), ingress);
        }
    }
    let (secret_id, reason) = bound_step(vault, c, action, &b)?;
    let t = confirm_check_as(
        vault,
        c,
        action,
        secret_id.as_deref(),
        b.method.as_deref().unwrap_or(""),
        b.username.as_deref(),
        b.password.as_deref(),
        &reason,
        ingress,
    )?;
    let mut out = json!({ "token": t, "expiresIn": 60 });
    if action == crate::vault_systemd_routes::CONFIRM_ACTION || b.rollback_plan.is_some() {
        out["reason"] = json!(reason);
    }
    if let Some(s) = secret_id.filter(|_| action == crate::clone_vault::CONFIRM_ACTION) {
        out["secretId"] = json!(s);
    }
    Ok(out)
}

/// What a confirm for `action` is bound to and the words the person reads:
/// the daemon's own form of `secretId` (a folder, a key, a plan's digest,
/// a stored request), never the client's label where the daemon knows
/// better. Shared by the computer's own check (`confirm_finish`) and the
/// phone (`phone`), so both bind the same step to the same words.
fn bound_step(vault: &LocalVault, c: &VaultCaller, action: &str, b: &ConfirmBody) -> Result<(Option<String>, String), VaultError> {
    // CL14: a clone-carry confirm is bound to the plan the daemon builds
    // from the request, and the sheet says what the plan does.
    let rollback_bound = match (action, b.rollback_plan.as_ref()) {
        ("rollback", Some(plan)) => crate::vault_systemd_routes::rollback_binding(vault, c, plan)?,
        _ => None,
    };
    Ok(if let Some((digest, text)) = rollback_bound {
        (Some(digest), text)
    } else if let Some(bound) = crate::vault_use_routes::confirm_binding(vault, action, b.secret_id.as_deref()) {
        // Backup key / backup export (VU-B1): the daemon names the key's
        // fingerprint or the folder, and binds the token to it.
        let (sid, reason) = bound?;
        (Some(sid), reason)
    } else if action == crate::vault_systemd_routes::CONFIRM_ACTION {
        let plan = b.systemd_cred.as_ref().ok_or_else(|| err("plan_required", 400, "a systemd-cred confirm needs its plan (systemdCred)"))?;
        let (digest, reason) = crate::vault_systemd_routes::confirm_binding(vault, c, plan)?;
        (Some(digest), reason)
    } else if action == crate::clone_vault::CONFIRM_ACTION {
        let ask = b.clone_plan.as_ref().ok_or_else(|| err("clone_plan_required", 400, "a clone-carry confirm needs the clone request (clonePlan)"))?;
        let (sid, reason, _) = crate::clone_vault::confirm_binding(vault, c, ask)?;
        if b.secret_id.as_deref().is_some_and(|s| s != sid) {
            return Err(err("clone_plan_mismatch", 400, "the plan changed; preview the clone again"));
        }
        (Some(sid), reason)
    } else if let Some(reason) = crate::permission::actions::vault::confirm_reason(action, b.secret_id.as_deref()) {
        // The share card: the sheet says what's being shared with whom from
        // the request's stored values, never from the client's label.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::permission::actions::chat_cards::confirm_reason(action, b.secret_id.as_deref()) {
        // The chat key and Space governance cards: the sheet says what
        // changes from the request's stored values.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::app_push::confirm_reason(action, b.secret_id.as_deref()) {
        // App push: the sheet names the App from the daemon's own record,
        // never from the client's label (review A-L1).
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::app_pairing::confirm_reason(action, b.secret_id.as_deref()) {
        // App phone pairing: the same rule (V22).
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::permission::actions::recording::confirm_reason(action, b.secret_id.as_deref()) {
        // The apps.recording card: the sheet says what changes from the
        // request's stored values.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::permission::actions::voice_recording::confirm_reason(action, b.secret_id.as_deref()) {
        // The voice recording cards (0.46.17): the same, for who starts
        // recordings and recording in direct messages.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::apps::recording_routes::confirm_reason(action, b.secret_id.as_deref()) {
        // Recording in Apps: the sheet names the App from its record.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::apps::chat_key_routes::confirm_reason(action, b.secret_id.as_deref()) {
        // App-governed Spaces S1: the sheet names the App from its record.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::email_notify::confirm_reason(action, b.secret_id.as_deref()) {
        // Email Notifications: the daemon writes the sheet's words (the
        // address, the App's real name), never the client's label.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::agent_access::presence::confirm_reason(action, b.secret_id.as_deref()) {
        // An agent's switch, or a phone's approver keys: the sheet names
        // the agent, the switch or the phone from this server's records.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::compute_trust::confirm_reason(action, b.secret_id.as_deref()) {
        // Node rosters, lanes, seats, secrets consent and signer pairing
        // (11-07 review H1): the sheet says the stored request, the pinned
        // owner or the waiting pairing, never the client's label; nothing
        // waiting under that id gets no token.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.clone(), reason)
    } else if let Some(reason) = crate::compliance_routes::confirm_reason(action, b.secret_id.as_deref()) {
        // A compliance purge (§2.7): the sheet says what is removed, how
        // much, the reason code and who asked, from the stored pending
        // purge, never the client's label or the note. No pending purge
        // under that id gets no token.
        let reason = reason.map_err(|m| err("bad_secret_id", 400, m))?;
        (b.secret_id.as_deref().map(|s| s.trim().to_string()), reason)
    } else {
        // An action with no builder: its own words, then the client's label.
        let label: String = b.label.as_deref().unwrap_or("").chars().filter(|ch| !ch.is_control()).take(64).collect();
        let label = label.trim();
        let label = if label.is_empty() { String::new() } else { format!(" ({label})") };
        (b.secret_id.clone(), format!("{}{label}", confirm_words(action)))
    })
}

/// Check one person-confirm method and mint a token bound to (action,
/// secret, caller). `reason` is the step's words; the macOS sheet shows
/// them through [`sheet_text`].
/// Shared by `/cli/vault/confirm/finish` and `/cli/clone/vault/confirm`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn confirm_check(
    vault: &LocalVault,
    c: &VaultCaller,
    action: &str,
    secret_id: Option<&str>,
    method: &str,
    password: Option<&str>,
    reason: &str,
    ingress: &str,
) -> Result<String, VaultError> {
    confirm_check_as(vault, c, action, secret_id, method, None, password, reason, ingress)
}

/// [`confirm_check`] with the owner login named for `owner-login-password`
/// (an owner purge, [`owner_password_ok`]).
#[allow(clippy::too_many_arguments)]
fn confirm_check_as(
    vault: &LocalVault,
    c: &VaultCaller,
    action: &str,
    secret_id: Option<&str>,
    method: &str,
    username: Option<&str>,
    password: Option<&str>,
    reason: &str,
    ingress: &str,
) -> Result<String, VaultError> {
    human_admin(c)?;
    if !CONFIRM_ACTIONS.contains(&action) {
        return Err(err("bad_action", 400, "unknown confirm action"));
    }
    if presence::is_action(action) {
        // Only this computer's own user check mints these (`presence`).
        return Err(presence::required(action));
    }
    if action == phone::CARD_CONFIRM {
        // Only the card's own confirm mints these (`phone::card_finish`).
        return Err(err("bad_action", 400, "this confirm is the phone card's own"));
    }
    let stamp = c.actor.stamp();
    let res: Result<(), VaultError> = match method {
        // 0.47.0: a confirm takes the person's own sign-in password, never
        // the vault password.
        VAULT_PASSWORD_METHOD => Err(vault_password_refused()),
        "connect-password" => match &c.actor {
            Actor::Login { username, .. } => check_connect_password(vault, username, password.unwrap_or("")),
            _ => Err(err("bad_method", 400, "connect-password is for a Connect login")),
        },
        // Touch ID is the owner's own check at the server's Mac (the
        // methods it is offered with): a login, whoever holds its session,
        // confirms with its own password and never makes the Mac ask.
        "local-auth" if !matches!(c.actor, Actor::Owner) || c.channel == Channel::Login => {
            Err(err("bad_method", 400, "Touch ID confirms only the owner at the server's own Mac; a login confirms with its own password"))
        }
        "local-auth" => local_auth(&sheet_text(reason)),
        presence::OWNER_LOGIN_PASSWORD if owner_password_ok(vault, c, action) => {
            presence::owner_login_check(vault, action, username, password.unwrap_or(""))
        }
        presence::OWNER_LOGIN_PASSWORD => Err(err(
            "bad_method",
            400,
            "an owner login's password confirms for the owner token; a login confirms with its own password (connect-password)",
        )),
        presence::WINDOWS_HELLO if matches!(c.actor, Actor::Owner) && c.channel != Channel::Login && !c.is_passport() => {
            presence::os_check(action, presence::WINDOWS_HELLO, &sheet_text(reason))
        }
        _ => Err(err("bad_method", 400, "method is connect-password, owner-login-password, local-auth or windows-hello")),
    };
    match res {
        Ok(()) => {
            let t = vault.confirm.mint(action, secret_id, &stamp, method);
            crate::vault::auth_audit("vault-confirm", &stamp, &format!("ok {action} via {method}"), ingress);
            Ok(t)
        }
        Err(e) => {
            crate::vault::auth_audit("vault-confirm", &stamp, &format!("deny {action} via {method}: {}", e.code), ingress);
            Err(e)
        }
    }
}

/// A Connect login's sign-in password (its lockout counts the misses).
fn check_connect_password(vault: &LocalVault, username: &str, password: &str) -> Result<(), VaultError> {
    vault.throttle.check()?;
    match k2_core::connect_users::check_and_record(username, password) {
        k2_core::connect_users::LoginOutcome::Ok => {
            vault.throttle.record(true);
            Ok(())
        }
        k2_core::connect_users::LoginOutcome::LockedOut => Err(err("confirm_locked", 429, "this login is locked for now")),
        k2_core::connect_users::LoginOutcome::BadCreds => {
            vault.throttle.record(false);
            Err(err("confirm_failed", 403, confirm_failed_hint(username)))
        }
    }
}

#[cfg(target_os = "macos")]
fn local_auth(reason: &str) -> Result<(), VaultError> {
    if let Some(f) = test_hooks::local_auth_fake() {
        return f(reason);
    }
    use crate::vault::local_auth::{ask, Answer};
    match ask(reason) {
        Answer::Approved => Ok(()),
        Answer::Declined(h) => Err(err("confirm_failed", 403, h)),
        // 0.46.17: nobody could answer here (no one at the screen, or two
        // minutes passed): the owner's terminal may ask the phone next.
        Answer::Unavailable(h) => Err(err(phone::UNANSWERED, 409, h)),
    }
}

#[cfg(not(target_os = "macos"))]
fn local_auth(reason: &str) -> Result<(), VaultError> {
    if let Some(f) = test_hooks::local_auth_fake() {
        return f(reason);
    }
    Err(err("bad_method", 400, "local-auth is only on a Mac"))
}

/// Test seam: a fake LocalAuthentication (never a real sheet in tests).
pub mod test_hooks {
    use super::VaultError;
    #[cfg(test)]
    use std::sync::Mutex;

    pub type LaFake = fn(&str) -> Result<(), VaultError>;

    #[cfg(test)]
    static FAKE: Mutex<Option<LaFake>> = Mutex::new(None);

    #[cfg(test)]
    pub fn set_local_auth_fake(f: Option<LaFake>) {
        *FAKE.lock().expect("fake lock") = f;
    }

    pub fn local_auth_fake() -> Option<LaFake> {
        #[cfg(test)]
        {
            *FAKE.lock().expect("fake lock")
        }
        #[cfg(not(test))]
        {
            None
        }
    }
}

pub(crate) fn take_proof(vault: &LocalVault, c: &VaultCaller, action: &str, secret: Option<&str>, token: Option<&str>) -> Result<HumanProof, VaultError> {
    let t = token.ok_or_else(|| err("vault_confirm_required", 403, concat!("this needs a confirm first (", cli_name!(), " vault confirm)")))?;
    vault.confirm.take(t, action, secret, &c.actor.stamp())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevealBody {
    #[serde(flatten)]
    sel: Sel,
    confirm_token: Option<String>,
}

fn reveal(vault: &LocalVault, c: &VaultCaller, body: &[u8], ingress: &str) -> Result<Value, VaultError> {
    human_admin(c)?;
    let b: RevealBody = parse(body)?;
    let sel = selector(c, &b.sel)?;
    let m = vault.meta(&sel, &c.actor)?;
    let stamp = c.actor.stamp();
    let proof = match take_proof(vault, c, "reveal", Some(&m.id), b.confirm_token.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            crate::vault::auth_audit("vault-reveal", &stamp, &format!("deny {}: {}", m.name, e.code), ingress);
            return Err(e);
        }
    };
    let v = vault.reveal(&Selector::Id(m.id.clone()), &c.actor, &proof);
    match v {
        Ok(v) => {
            crate::vault::auth_audit("vault-reveal", &stamp, &format!("ok {}", m.name), ingress);
            Ok(json!({ "valueB64": base64::engine::general_purpose::STANDARD.encode(v.expose()), "version": m.latest_version }))
        }
        Err(e) => {
            crate::vault::auth_audit("vault-reveal", &stamp, &format!("deny {}: {}", m.name, e.code), ingress);
            Err(e)
        }
    }
}

/// VS2: recovery and the confirm password are for people only.
fn require_person(c: &VaultCaller, not_person: Option<&'static str>) -> Result<(), VaultError> {
    if c.is_passport() {
        return Err(err("owner_only", 403, "agents can't do this; tell your owner"));
    }
    if c.channel.is_person() {
        return Ok(());
    }
    let why = not_person.unwrap_or(concat!("it came from a ", product_name!(), " token, not from a person"));
    Err(err(
        "person_required",
        403,
        format!(
            "only a person can do this ({why}). Run it from your own SSH login or a terminal outside {PRODUCT_NAME}, or sign in to {LOGIN_NAME}. Agents: don't run it; tell your owner."
        ),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryBody {
    id: Option<String>,
    #[serde(default)]
    words: Vec<String>,
    confirm_token: Option<String>,
}

/// The K2 app: the owner token on its own, no person channel (VS1 is
/// deferred, so the app has no attested socket yet). Not the vault socket:
/// a peer there that failed the person check stays refused.
pub(crate) fn is_app_owner(c: &VaultCaller, not_person: Option<&'static str>) -> bool {
    not_person.is_none() && !c.is_passport() && matches!(c.actor, Actor::Owner) && c.channel == Channel::Plain
}

fn recovery_show(vault: &LocalVault, c: &VaultCaller, path: &str, body: &[u8], ingress: &str, not_person: Option<&'static str>) -> Result<Value, VaultError> {
    let stamp = c.actor.stamp();
    let b: RecoveryBody = parse(body)?;
    let (state, _, _) = vault.recovery_state();
    let confirmed = state == "confirmed";
    let deny = |e: VaultError| {
        crate::vault::auth_audit("vault-recovery", &stamp, &format!("deny show: {}", e.code), ingress);
        e
    };
    match require_person(c, not_person) {
        Ok(()) => human_admin(c)?,
        // Settings → Vault (0.45.4): the owner token alone isn't a person;
        // the single-use token for this exact action stands in for the
        // person channel. Agents (passports) never get here, and neither
        // does a peer on the vault socket that isn't a person at a terminal:
        // the words go only to the K2 app, a terminal or a Connect login.
        Err(e) if is_app_owner(c, not_person) && ingress != crate::vault::human::SOCKET_NAME => {
            if b.confirm_token.is_none() {
                let _ = deny(e);
                return Err(err(
                    "person_required",
                    403,
                    concat!("only a person can do this. In the ", product_name!(), " app use Settings → Vault → Set up recovery key (it asks you to confirm), or run ", cli_name!(), " vault recovery show-once from your own SSH login or a terminal outside ", product_name!(), ". Agents: don't run it; tell your owner."),
                ));
            }
        }
        Err(e) => return Err(deny(e)),
    }
    if !confirmed {
        // No recovery key yet: this computer's own user check, for every
        // caller.
        presence::take(vault, c, presence::RECOVERY_SETUP, None, b.confirm_token.as_deref()).map_err(deny)?;
    } else {
        // A new key replaces the old one: confirm first (§12, VS2).
        if path != RECOVERY_ROTATE {
            return Err(err(
                "recovery_exists",
                409,
                concat!("a recovery key is already confirmed; to replace it run ", cli_name!(), " vault recovery rotate (needs a confirm)"),
            ));
        }
        take_proof(vault, c, "recovery-rotate", None, b.confirm_token.as_deref()).map_err(deny)?;
    }
    let ch = vault.recovery_begin(&c.actor)?;
    crate::vault::auth_audit("vault-recovery", &stamp, "ok shown once", ingress);
    Ok(json!({
        "id": ch.id,
        "phrase": ch.phrase.expose_str().unwrap_or_default(),
        "checkWords": ch.check_words,
        "recipient": ch.recipient,
        "note": concat!("Write these 24 words down and keep them offline. ", product_name!(), " keeps only the public half. Then type back words 3, 11 and 20."),
    }))
}

fn recovery_confirm(vault: &LocalVault, c: &VaultCaller, body: &[u8], ingress: &str, not_person: Option<&'static str>) -> Result<Value, VaultError> {
    let stamp = c.actor.stamp();
    // The app (owner token) may finish what it started: the show-once id
    // is random, held 15 minutes, bound to the same actor, and only handed
    // out after a person check or a confirm; the words were only on screen.
    if let Err(e) = require_person(c, not_person) {
        if !is_app_owner(c, not_person) {
            return Err(e);
        }
    }
    human_admin(c)?;
    let b: RecoveryBody = parse(body)?;
    let id = b.id.as_deref().ok_or_else(|| err("id_required", 400, "which show-once?"))?;
    match vault.recovery_confirm(id, &b.words, &c.actor) {
        Ok(r) => {
            crate::vault::auth_audit("vault-recovery", &stamp, "ok confirmed", ingress);
            Ok(json!({ "ok": true, "recovery": "confirmed", "recipient": r }))
        }
        Err(e) => {
            crate::vault::auth_audit("vault-recovery", &stamp, &format!("deny confirm: {}", e.code), ingress);
            Err(e)
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmPasswordBody {
    /// The new vault password.
    password: Option<String>,
    /// The Owner's own sign-in password, typed in the same form (0.47.0).
    owner_password: Option<String>,
    /// Which Owner login `owner_password` is for: needed only when the
    /// owner token sets it up on a server with several Owner logins, or
    /// with none yet (then this login is made, as an Owner, with that
    /// password).
    owner_login: Option<String>,
    /// An older client's confirm token (changing the password only).
    confirm_token: Option<String>,
}

/// The one refusal for anyone but an Owner.
pub(crate) const ONLY_AN_OWNER: &str = "Only an Owner can set up the vault.";

/// Setting up the vault, or changing its password (0.47.0):
/// an Owner only, in one form: the new vault password and the Owner's own
/// sign-in password together, one submit. Never the vault password as the
/// check.
/// - An Owner login: its own password.
/// - The owner token (the app, `k2 vault` on the server): an Owner login's
///   password (name it with `ownerLogin` when there are several). On a
///   brand-new server with no Owner login yet, `ownerLogin` and
///   `ownerPassword` make that Owner login in the same step, so setup
///   never dead-ends.
/// - Admins, Members, agents and shell tabs: `owner_only`, "Only an Owner
///   can set up the vault."
fn confirm_password_set(vault: &LocalVault, c: &VaultCaller, body: &[u8], ingress: &str, not_person: Option<&'static str>) -> Result<Value, VaultError> {
    let _ = not_person;
    let stamp = c.actor.stamp();
    let deny = |e: VaultError| {
        crate::vault::auth_audit("vault-confirm-password", &stamp, &format!("deny: {}", e.code), ingress);
        e
    };
    if c.is_passport() || !c.actor.is_owner_human() {
        return Err(deny(err("owner_only", 403, ONLY_AN_OWNER)));
    }
    let b: ConfirmPasswordBody = parse(body)?;
    let pw = b.password.as_deref().filter(|p| !p.is_empty()).ok_or_else(|| err("password_required", 400, "type the new vault password"))?;
    let changing = vault.has_confirm_password();
    // An older client changing it with a confirm token (the person's own
    // sign-in confirm, never the old vault password) still works.
    let old_client_change = changing && b.owner_password.is_none() && b.confirm_token.as_deref().is_some_and(|t| !t.trim().is_empty());
    let mut made = None;
    if old_client_change {
        take_proof(vault, c, "confirm-password-change", None, b.confirm_token.as_deref()).map_err(deny)?;
    } else {
        let own = b.owner_password.as_deref().filter(|p| !p.is_empty()).ok_or_else(|| {
            err("owner_password_required", 400, "type your own sign-in password (your Owner login's) next to the new vault password")
        })?;
        made = owner_password_check(vault, c, b.owner_login.as_deref(), own, pw).map_err(deny)?;
    }
    vault.set_confirm_password(pw, &c.actor)?;
    crate::vault::auth_audit("vault-confirm-password", &stamp, if changing { "ok change" } else { "ok set" }, ingress);
    let mut out = json!({ "ok": true, "note": concat!(product_name!(), " only asks for your vault password inside the ", product_name!(), " window or your own terminal.") });
    if let Some(u) = made {
        out["ownerLoginCreated"] = json!(u);
    }
    Ok(out)
}

/// What the vault setup form shows (`vault status`'s `setupForm`, 0.47.0):
/// - An Owner: `mayAnswer: true`; `ownerLogins` (an Owner login gets only
///   itself, since it always answers with its own password, so no picker;
///   the owner token gets every Owner login, none on a brand-new server);
///   `minPasswordLen` (the sign-in password rule) and
///   `minVaultPasswordLen`; `lockoutSeconds` while the password check is
///   locked for this caller.
/// - Anyone else: `mayAnswer: false` and `why`. A signed-in Admin login
///   also gets `whyOwnerNames` (who to ask; Admins already see usernames
///   and roles in Admin access). Members, agents and anonymous callers
///   never get names.
fn setup_form(vault: &LocalVault, c: &VaultCaller) -> Value {
    if c.is_passport() || !c.actor.is_owner_human() {
        let mut f = json!({ "mayAnswer": false, "why": ONLY_AN_OWNER });
        if matches!(c.actor, Actor::Login { role: k2_vault::Role::Admin, .. }) && !c.is_passport() {
            f["whyOwnerNames"] = json!(presence::owner_logins());
        }
        return f;
    }
    let owners = presence::owner_logins();
    let logins: Vec<String> = match &c.actor {
        Actor::Login { username, .. } => vec![username.clone()],
        _ => owners,
    };
    let policy = k2_core::connect_users::get_policy();
    let mut f = json!({
        "mayAnswer": true,
        "ownerLogins": logins,
        "minPasswordLen": policy.min_length,
        "passwordRules": {
            "minLen": policy.min_length,
            "needsNumber": policy.require_number,
            "needsUpper": policy.require_uppercase,
            "needsSymbol": policy.require_special,
        },
        "passwordRulesText": password_rules_text(&policy),
        "minVaultPasswordLen": k2_vault::confirm::MIN_PASSWORD_LEN,
    });
    // Locked: the vault's own counter, or the one login this caller
    // answers for (itself, or the server's only Owner login).
    let login_lock = match logins.as_slice() {
        [one] => k2_core::connect_users::lock_retry_after_secs(one).map(|s| s.max(1) as u64),
        _ => None,
    };
    if let Some(secs) = vault.throttle.locked_secs().into_iter().chain(login_lock).max() {
        f["lockoutSeconds"] = json!(secs);
    }
    f
}

/// The sign-in password rules in one plain line ("10 characters or more,
/// with a number and a capital letter").
fn password_rules_text(p: &k2_core::connect_users::PasswordPolicy) -> String {
    let mut needs: Vec<&str> = Vec::new();
    if p.require_number {
        needs.push("a number");
    }
    if p.require_uppercase {
        needs.push("a capital letter");
    }
    if p.require_special {
        needs.push("a symbol");
    }
    let mut s = format!("{} characters or more", p.min_length);
    match needs.as_slice() {
        [] => {}
        [one] => s.push_str(&format!(", with {one}")),
        [rest @ .., last] => s.push_str(&format!(", with {} and {last}", rest.join(", "))),
    }
    s
}

/// The Owner's own password, from the vault setup form. `Ok(Some(name))`
/// when a brand-new server's first Owner login was made with it.
fn owner_password_check(vault: &LocalVault, c: &VaultCaller, login: Option<&str>, own: &str, vault_pw: &str) -> Result<Option<String>, VaultError> {
    let login = login.map(str::trim).filter(|u| !u.is_empty());
    if let Actor::Login { username, .. } = &c.actor {
        // An Owner login: its own password (never someone else's).
        return check_connect_password(vault, username, own).map(|()| None);
    }
    let owners = presence::owner_logins();
    if owners.is_empty() {
        // A brand-new server: this form makes the first Owner login.
        let Some(name) = login else {
            return Err(err(
                "owner_login_needed",
                400,
                "this server has no Owner login yet: choose your name and your own password in the same form; they become your Owner login",
            ));
        };
        if own == vault_pw {
            return Err(err("bad_request", 400, "your sign-in password and the vault password must differ"));
        }
        let name = k2_core::connect_users::normalize_username(name).map_err(|e| err("bad_request", 400, e))?;
        let new = k2_core::connect_users::NewLogin { role: Some(k2_core::connect_users::Role::Owner), ..Default::default() };
        k2_core::connect_users::add_user_with_role(&name, own, None, None, &new).map_err(|e| err("bad_request", 400, e))?;
        crate::vault::auth_audit("users-add", &c.actor.stamp(), &format!("ok {name} owner (vault setup)"), "vault");
        return Ok(Some(name));
    }
    let user = match login {
        Some(u) => {
            let u = k2_core::connect_users::normalize_username(u).unwrap_or_else(|_| u.to_lowercase());
            if !owners.contains(&u) {
                return Err(err("confirm_failed", 403, format!("{u} isn't an Owner login on this server")));
            }
            u
        }
        None if owners.len() == 1 => owners[0].clone(),
        None => return Err(err("owner_login_required", 400, "this server has more than one Owner login: say which one is yours")),
    };
    check_connect_password(vault, &user, own).map(|()| None)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyOpBody {
    confirm_token: Option<String>,
}

fn key_op(vault: &LocalVault, c: &VaultCaller, path: &str, body: &[u8], ingress: &str) -> Result<Value, VaultError> {
    human_admin(c)?;
    if !matches!(c.actor, Actor::Owner | Actor::Login { role: k2_vault::Role::Owner, .. }) {
        return Err(err("owner_only", 403, "key operations are for the owner"));
    }
    let b: KeyOpBody = parse(body)?;
    let action = if path == KEK_ROTATE { "kek-rotate" } else { "rekey" };
    let stamp = c.actor.stamp();
    let proof = take_proof(vault, c, action, None, b.confirm_token.as_deref())?;
    let r = if path == KEK_ROTATE { vault.kek_rotate(&c.actor, &proof) } else { vault.rekey(&c.actor, &proof) };
    match r {
        Ok(()) => {
            crate::vault::auth_audit("vault-key", &stamp, &format!("ok {action}"), ingress);
            Ok(json!({ "ok": true }))
        }
        Err(e) => {
            crate::vault::auth_audit("vault-key", &stamp, &format!("deny {action}: {}", e.code), ingress);
            Err(e)
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollbackBody {
    #[serde(flatten)]
    sel: Sel,
    version: Option<u32>,
    confirm_token: Option<String>,
    /// Rolling a secret root units load back to a version no person wrote.
    #[serde(default)]
    accept_agent_value: bool,
}

fn rollback(vault: &LocalVault, c: &VaultCaller, body: &[u8], ingress: &str) -> Result<Value, VaultError> {
    human_admin(c)?;
    let b: RollbackBody = parse(body)?;
    let sel = selector(c, &b.sel)?;
    let m = vault.meta(&sel, &c.actor)?;
    let v = b.version.ok_or_else(|| err("version_required", 400, "--to <version>"))?;
    // A secret root units load: the confirm must be the one bound to this
    // target version and those units (A2-N3 / B2-N2).
    let plan = crate::vault_systemd_routes::RollbackPlan {
        sel: Sel { id: Some(m.id.clone()), ..Default::default() },
        version: Some(v),
        accept_agent_value: b.accept_agent_value,
    };
    // 0.47.0: no confirm; a person (the owner or an Admin,
    // never a passport) rolls back. The plan is still checked.
    crate::vault_systemd_routes::rollback_binding(vault, c, &plan)?;
    let _ = &b.confirm_token;
    let m2 = vault.rollback_to(&Selector::Id(m.id.clone()), v, &c.actor)?;
    crate::vault::auth_audit("vault-rollback", &c.actor.stamp(), &format!("ok {} to v{v}", m.name), ingress);
    // The undo reaches the box too: a person with a fresh confirm (this
    // rollback's) re-places the restored value into its systemd
    // credentials (security review A-C1).
    let placed = crate::vault_systemd_routes::after_new_version(vault, &m2, &c.actor, crate::vault_systemd_routes::Replacer::ConfirmedPerson);
    Ok(json!({ "ok": true, "secret": meta_json(&m2), "replaced": placed }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreBody {
    #[serde(default)]
    acknowledge_rollback: bool,
    confirm_token: Option<String>,
    /// Restore from a backup folder holding `vault.db`.
    from_dir: Option<String>,
    /// `recovery` (24 words) or `backup` (`AGE-SECRET-KEY-1…`).
    holder: Option<String>,
    phrase: Option<String>,
    identity: Option<String>,
    #[serde(default)]
    dry_run: bool,
    /// Replace a vault that already holds secrets (needs a confirm).
    #[serde(default)]
    replace: bool,
}

/// Restore on a new box (§13.2): person only (VS2), checked before
/// anything is overwritten.
fn restore_from(vault: &LocalVault, c: &VaultCaller, b: &RestoreBody, ingress: &str, not_person: Option<&'static str>) -> Result<Value, VaultError> {
    require_person(c, not_person)?;
    let holder = b.holder.as_deref().unwrap_or("recovery");
    let identity = match holder {
        "recovery" => k2_vault::recovery::RecoverySeed::from_phrase(b.phrase.as_deref().unwrap_or(""))?.identity(),
        "backup" => k2_vault::agefmt::Identity::parse(b.identity.as_deref().unwrap_or(""))?,
        _ => return Err(err("bad_holder", 400, "holder is recovery or backup")),
    };
    let from = std::path::PathBuf::from(b.from_dir.clone().unwrap_or_default());
    let (vid, n) = LocalVault::check_identity(&from, &identity, holder)?;
    if b.dry_run {
        return Ok(json!({ "ok": true, "dryRun": true, "vaultId": vid, "secrets": n }));
    }
    if vault.user_secret_count() > 0 {
        if !b.replace {
            return Err(err("vault_not_empty", 409, "this box's vault already holds secrets; restoring replaces it (add --replace; it needs a confirm)"));
        }
        take_proof(vault, c, "restore", None, b.confirm_token.as_deref())?;
    }
    let dir = vault.dir().to_path_buf();
    let ks = vault.key_store().clone();
    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S").to_string();
    let aside = dir.join(format!("replaced-{stamp}"));
    k2_vault::fsutil::ensure_private_dir(&aside)?;
    let put_back = || {
        for f in ["vault.db", "vault.db-wal", "vault.db-shm"] {
            let _ = std::fs::rename(aside.join(f), dir.join(f));
        }
    };
    // Windows: the served vault (this one) lets go of vault.db first; any
    // failure below puts the files back and opens them again.
    let released = crate::vault::release_for_replace(Some(vault))?;
    let reopen = || {
        if released {
            crate::vault::reopen_after_failed_replace(&dir, ks.clone());
        }
    };
    for f in ["vault.db", "vault.db-wal", "vault.db-shm"] {
        let p = dir.join(f);
        if p.exists() {
            if let Err(e) = std::fs::rename(&p, aside.join(f)) {
                if released {
                    put_back();
                    reopen();
                }
                return Err(err("restore_failed", 500, format!("move aside: {}", e.kind())));
            }
        }
    }
    if let Err(e) = std::fs::copy(from.join("vault.db"), dir.join("vault.db")) {
        put_back();
        reopen();
        return Err(err("restore_failed", 500, format!("copy: {}", e.kind())));
    }
    match LocalVault::adopt_with_identity(&dir, ks.clone(), &identity, holder, k2_vault::OpenOptions::default()) {
        Ok(v) => {
            crate::vault::replace(std::sync::Arc::new(v));
            // Saved logins: forget what the old file held; the next read
            // or seal pass compares again (the slot files are newest).
            k2_core::llm_accounts::slots::forget_known();
            crate::vault::auth_audit("vault-restore", &c.actor.stamp(), &format!("ok from {holder} ({n} secrets)"), ingress);
            Ok(json!({ "ok": true, "vaultId": vid, "secrets": n, "previous": aside.display().to_string() }))
        }
        Err(e) => {
            let _ = std::fs::remove_file(dir.join("vault.db"));
            put_back();
            reopen();
            Err(e)
        }
    }
}

fn restore(vault: &LocalVault, c: &VaultCaller, body: &[u8], ingress: &str, not_person: Option<&'static str>) -> Result<Value, VaultError> {
    human_admin(c)?;
    let b: RestoreBody = parse(body)?;
    if b.from_dir.is_some() {
        return restore_from(vault, c, &b, ingress, not_person);
    }
    if !b.acknowledge_rollback {
        return Err(err(
            "restore_from_backup",
            400,
            concat!("to restore a vault from a backup: ", cli_name!(), " vault restore --from <dir> (with the recovery phrase), from a terminal outside ", product_name!()),
        ));
    }
    let proof = take_proof(vault, c, "restore", None, b.confirm_token.as_deref())?;
    vault.acknowledge_rollback(&c.actor, &proof)?;
    crate::vault::auth_audit("vault-restore", &c.actor.stamp(), "ok rollback acknowledged", ingress);
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests;
