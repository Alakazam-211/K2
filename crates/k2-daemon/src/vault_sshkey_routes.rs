//! `/cli/vault/ssh-key/*`: one noun for an agent's ssh keys
//! (vault-ssh-passport, Rosson 12-06). The key is made in, or brought
//! into, the vault and never comes out: every answer carries the public
//! half and its fingerprint only. Using it needs nothing more: plain ssh
//! in any of the agent's sessions and job runs signs through the passport
//! agent ([`crate::vault::passport_agent`]).
//!
//! - `POST new` `{name, scope?, comment?}`: a fresh ed25519 key, stored as
//!   `kind=ssh_key` with delivery and ceiling `agent` (it can never be
//!   delivered as a file or env, by anyone).
//! - `POST import` `{name, scope?, comment?, valueB64}`: an existing
//!   unencrypted private key (OpenSSH, or RSA PEM). It is parsed and
//!   test-signed first; a key that doesn't sign is refused and nothing is
//!   stored. Never overwrites: a name in use is `name_taken`. The CLI reads
//!   the file and removes it only after this answers `ok` (and only with
//!   `--remove-file` or a yes at its prompt).
//! - `GET list`: the caller's ssh keys: name, scope, fingerprint, the
//!   delivery the caller has, the last signature (when, for whom), and
//!   the passport agent's socket.
//! - `GET public?name=`: the `.pub` line (as `k2 vault public-key`).
//!
//! Who may: what `k2 vault set` / `public-key` allow (an agent its own
//! workspace's keys; people per their role). A `k2 job` run uses keys, it
//! never makes them (the vault arm's `job_use_only`).

use std::collections::HashMap;

use base64::Engine as _;
use k2_vault::{Delivery, Kind, ListFilter, LocalVault, Namespace, PutMode, PutRequest, SecretMeta, SecretStore, Selector, VaultError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::vault::actor::VaultCaller;
use crate::vault_routes::{meta_json, parse, refuse, scope_for, sel_from_params, selector, Sel};
use k2_core::brand::CLI_NAME;

pub const NEW: &str = "/cli/vault/ssh-key/new";
pub const IMPORT: &str = "/cli/vault/ssh-key/import";
pub const LIST: &str = "/cli/vault/ssh-key/list";
pub const PUBLIC: &str = "/cli/vault/ssh-key/public";
/// The hosts a key signs for: `{name, scope?, hosts: [...]}` (empty: any).
pub const BIND: &str = "/cli/vault/ssh-key/bind";
/// The managed ssh config: its state (GET), and a person's choice (POST
/// `{mode: auto|on|off}`).
pub const CONFIG: &str = "/cli/vault/ssh-config";
pub const CONFIG_SET: &str = "/cli/vault/ssh-config/set";

pub const ROUTES: &[&str] = &[NEW, IMPORT, LIST, PUBLIC, BIND, CONFIG, CONFIG_SET];
pub const POST_ROUTES: &[&str] = &[NEW, IMPORT, BIND, CONFIG_SET];

/// Longest comment kept on a key.
pub const COMMENT_MAX: usize = 200;

pub fn is_route(path: &str) -> bool {
    ROUTES.contains(&path)
}

pub fn is_post_route(path: &str) -> bool {
    POST_ROUTES.contains(&path)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyBody {
    #[serde(flatten)]
    sel: Sel,
    comment: Option<String>,
    value_b64: Option<String>,
}

fn err(code: &'static str, status: u16, hint: impl Into<String>) -> VaultError {
    VaultError::new(code, status, hint)
}

pub fn handle(vault: &LocalVault, path: &str, c: &VaultCaller, body: &[u8], params: &HashMap<String, String>) -> CliResponse {
    let r = match path {
        NEW => new_key(vault, c, body),
        IMPORT => import_key(vault, c, body),
        LIST => list(vault, c),
        PUBLIC => public(vault, c, params),
        BIND => bind(vault, c, body),
        CONFIG => Ok(config_status(vault)),
        CONFIG_SET => config_set(vault, c, body),
        _ => Err(VaultError::not_found("no such vault route")),
    };
    match r {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) => refuse(&e),
    }
}

/// A comment is one printable line (it ends up in authorized_keys).
fn comment_of(b: &KeyBody, name: &str) -> Result<String, VaultError> {
    let c = b.comment.as_deref().map(str::trim).filter(|c| !c.is_empty()).unwrap_or(name);
    if c.len() > COMMENT_MAX || c.chars().any(|ch| ch.is_control()) {
        return Err(err("bad_comment", 400, format!("a comment is one line of at most {COMMENT_MAX} characters")));
    }
    Ok(c.to_string())
}

/// The `.pub` line with the key's own comment (kept as its description).
fn pub_line(line: &str, m: &SecretMeta) -> String {
    let comment = m.description.trim();
    if comment.is_empty() {
        return line.to_string();
    }
    let mut parts = line.splitn(3, ' ');
    match (parts.next(), parts.next()) {
        (Some(t), Some(b)) => format!("{t} {b} {comment}"),
        _ => line.to_string(),
    }
}

/// Where the caller's ssh finds the key, said once in each answer.
fn use_line() -> String {
    match crate::vault::passport_socket() {
        Some(p) => format!(
            "plain ssh, scp, rsync and git sign with it from any of your sessions and job runs through {} (the managed ssh config points there: {CLI_NAME} vault ssh-config); put the public key in a host's authorized_keys",
            p.display()
        ),
        None => format!("the passport agent isn't running on this daemon ({CLI_NAME} vault status says why); the key is stored"),
    }
}

fn store(vault: &LocalVault, c: &VaultCaller, b: &KeyBody, value: k2_vault::SecretBytes, how: &str) -> Result<Value, VaultError> {
    let name = b.sel.name.clone().filter(|n| !n.trim().is_empty()).ok_or_else(|| err("name_required", 400, "name the key"))?;
    let comment = comment_of(b, &name)?;
    let scope = scope_for(c, b.sel.scope.as_deref(), b.sel.workspace.as_deref(), b.sel.session.as_deref())?;
    if scope.kind == k2_vault::ScopeKind::Session {
        return Err(err("bad_scope", 400, "an ssh key belongs to a workspace (or the server), not one chat"));
    }
    let mut req = PutRequest::new(Namespace::User, scope, name.clone(), Kind::SshKey);
    req.default_delivery = Some(Delivery::Agent);
    req.delivery_ceiling = Some(Delivery::Agent);
    req.description = comment;
    req.mode = PutMode::Create;
    let out = match vault.put(req, value, &c.actor) {
        Ok(o) => o,
        Err(e) if e.code == "secret_exists" => {
            return Err(err(
                "name_taken",
                409,
                format!("a secret named {name} is already in this scope; pick another name (nothing was stored, nothing was removed)"),
            ))
        }
        Err(e) => return Err(e),
    };
    let (m, line, fp) = vault.agent_public_key(&Selector::Id(out.meta.id.clone()), &c.actor)?;
    // The managed ssh config lists every key's stub: this one too, now.
    crate::vault::refresh_ssh_config(vault);
    Ok(json!({
        "ok": true,
        "how": how,
        "name": m.name,
        "publicKey": pub_line(&line, &m),
        "fingerprint": fp,
        "agentSocket": crate::vault::passport_socket().map(|p| p.display().to_string()),
        "use": use_line(),
        "secret": meta_json(&m),
    }))
}

/// `k2 vault ssh-key new NAME [--comment C]`.
fn new_key(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: KeyBody = parse(body)?;
    if b.value_b64.is_some() {
        return Err(err("value_not_taken", 400, format!("new makes the key in the vault; to bring one in: {CLI_NAME} vault ssh-key import NAME --from <file>")));
    }
    let name = b.sel.name.clone().unwrap_or_default();
    let comment = comment_of(&b, &name)?;
    let value = k2_vault::ssh_agent::generate_ed25519(&comment)?;
    store(vault, c, &b, value, "new")
}

/// `k2 vault ssh-key import NAME --from <file>`: parsed and test-signed
/// before anything is stored.
fn import_key(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: KeyBody = parse(body)?;
    let s = b.value_b64.as_deref().ok_or_else(|| err("value_required", 400, format!("{CLI_NAME} vault ssh-key import NAME --from <file> sends the key")))?;
    let value = k2_vault::SecretBytes::new(
        base64::engine::general_purpose::STANDARD.decode(s.trim()).map_err(|_| err("bad_value", 400, "valueB64 isn't base64"))?,
    );
    let key = k2_vault::ssh_agent::AgentKey::parse(value.expose())?;
    key.self_test()?;
    drop(key);
    store(vault, c, &b, value, "import")
}

/// `k2 vault ssh-key list`.
fn list(vault: &LocalVault, c: &VaultCaller) -> Result<Value, VaultError> {
    let metas = vault.list(&ListFilter::default(), &c.actor)?;
    let who = c.requester().ok();
    let mut keys = vec![];
    for m in metas.into_iter().filter(|m| m.kind == Kind::SshKey && m.status == k2_vault::SecretStatus::Active) {
        let sel = Selector::Id(m.id.clone());
        // A key K2 can't read the public half of (a passphrase key it
        // can't parse) is still listed, without a fingerprint.
        let (line, fp) = match vault.agent_public_key(&sel, &c.actor) {
            Ok((m2, line, fp)) => (Some(pub_line(&line, &m2)), Some(fp)),
            Err(_) => (None, None),
        };
        let held = who.as_ref().and_then(|w| vault.delivery_held(&sel, w).ok());
        let last = vault.agent_last_sign(&m.id)?;
        let bound = vault.agent_hosts(&m.id)?;
        keys.push(json!({
            "name": m.name,
            "scope": meta_json(&m)["scope"],
            "fingerprint": fp,
            "publicKey": line,
            "delivery": m.default_delivery.as_str(),
            "ceiling": m.delivery_ceiling.as_str(),
            "yours": held.map(|d| d.level() >= Delivery::Agent.level()),
            "lastUse": last.as_ref().map(|(ts, by, host)| json!({ "at": ts, "by": by, "host": host })),
            "hosts": hosts_json(&bound),
        }));
    }
    Ok(json!({
        "keys": keys,
        "agentSocket": crate::vault::passport_socket().map(|p| p.display().to_string()),
    }))
}

/// `k2 vault ssh-key public NAME`.
fn public(vault: &LocalVault, c: &VaultCaller, params: &HashMap<String, String>) -> Result<Value, VaultError> {
    let sel = selector(c, &sel_from_params(params))?;
    let (m, line, fp) = vault.agent_public_key(&sel, &c.actor)?;
    Ok(json!({ "name": m.name, "publicKey": pub_line(&line, &m), "fingerprint": fp, "secret": meta_json(&m) }))
}

/// `k2 vault ssh-config`: the mode, whether the block is on and why, the
/// file, and what couldn't be done. Brings the file up to date first.
fn config_status(vault: &LocalVault) -> Value {
    #[cfg(unix)]
    {
        match crate::vault::ssh_config::refresh(vault) {
            Some((m, why, a)) => json!({
                "mode": m.as_str(),
                "why": why,
                "on": a.on,
                "file": a.file,
                "included": a.included,
                "keys": a.keys,
                "problem": a.problem,
                "agentSocket": crate::vault::passport_socket().map(|p| p.display().to_string()),
            }),
            None => json!({ "mode": null, "on": false, "why": "this daemon didn't open its vault at boot, so it writes no ssh config" }),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = vault;
        json!({ "mode": null, "on": false, "why": "not on Windows yet (the passport agent is a Unix socket)" })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BindBody {
    #[serde(flatten)]
    sel: Sel,
    hosts: Option<Vec<String>>,
}

/// The binding as answers carry it: `"any"`, the patterns, or
/// `"untrusted"` (signs for no host until set again).
fn hosts_json(b: &k2_vault::vault::HostBinding) -> Value {
    match b {
        k2_vault::vault::HostBinding::Any => json!("any"),
        k2_vault::vault::HostBinding::Only(h) => json!(h),
        k2_vault::vault::HostBinding::Untrusted => json!("untrusted"),
    }
}

/// `k2 vault ssh-key bind NAME --hosts …|--any`.
fn bind(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: BindBody = parse(body)?;
    let hosts = b.hosts.ok_or_else(|| err("hosts_required", 400, format!("{CLI_NAME} vault ssh-key bind NAME --hosts <patterns> (or --any)")))?;
    let sel = selector(c, &b.sel)?;
    let (m, now) = vault.set_agent_hosts(&sel, hosts, &c.actor)?;
    Ok(json!({ "ok": true, "name": m.name, "hosts": hosts_json(&now), "secret": meta_json(&m) }))
}

#[derive(Debug, Default, Deserialize)]
struct ModeBody {
    mode: Option<String>,
}

/// `k2 vault ssh-config on|off|auto`: a person's choice (on a person's
/// computer, never an agent's: it changes what their own ssh does).
fn config_set(vault: &LocalVault, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    if c.is_passport() {
        return Err(err(
            "owner_only",
            403,
            format!("the managed ssh config is a person's choice on this computer: ask your person to run {CLI_NAME} vault ssh-config on in their own terminal (on an agent's server it is on already)"),
        ));
    }
    let b: ModeBody = parse(body)?;
    let raw = b.mode.unwrap_or_default();
    #[cfg(unix)]
    {
        let m = crate::vault::ssh_config::Mode::parse(raw.trim()).ok_or_else(|| err("bad_mode", 400, "on, off or auto"))?;
        let home = crate::vault::boot_home().ok_or_else(|| err("vault_not_booted", 503, "this daemon didn't open its vault at boot"))?;
        crate::vault::ssh_config::set_mode(&home, m).map_err(|e| err("write_failed", 500, format!("couldn't save the choice: {}", e.kind())))?;
        Ok(config_status(vault))
    }
    #[cfg(not(unix))]
    {
        let _ = (vault, raw);
        Err(err("not_supported", 501, "not on Windows yet"))
    }
}

#[cfg(test)]
#[path = "vault_sshkey_routes_tests.rs"]
mod tests;
