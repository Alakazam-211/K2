//! `/cli/vault/*` routes that USE a secret on the caller's behalf:
//! `fetch` (V4), `env-file` and `import` (V8). Split from
//! `vault_routes.rs` so delivery lands without touching management.
//!
//! `fetch` (§9.2 as amended by VS3–VS6, KV17): the agent names the secret;
//! K2 checks the URL against the secret's sites, puts the value only where
//! the secret's creator said (sealed injection), makes the call through
//! the egress gate, and returns the response with every echo of the value
//! replaced by `[k2v:NAME]`. Request bodies over 64 KiB, and `-o` output,
//! go through files inside the caller's own workspace.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use k2_vault::fetch::MAX_INLINE_BODY;
use k2_vault::hosts::{Origin, OriginPattern};
use k2_vault::{Actor, LocalVault, Namespace, Requester, Role, Scope, SecretStore, Selector, Use, VaultError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::vault::actor::VaultCaller;
use crate::vault_routes::{refuse, selector, Sel};
use k2_core::brand::{CLI_NAME, LOGIN_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

pub const FETCH: &str = "/cli/vault/fetch";
pub const ENV_FILE: &str = "/cli/vault/env-file";
/// `k2 vault file --secret NAME` (2026-10-28): a short-lived 0600 file
/// holding one secret the caller is delivered as file (or env).
pub const FILE: &str = "/cli/vault/file";
pub const IMPORT: &str = "/cli/vault/import";
/// GET: a published service's env mode and bindings; POST: change them.
pub const SERVICE: &str = "/cli/vault/service";
/// This vault's public carry recipient (clones/migrations, §13.3).
pub const RECIPIENT: &str = "/cli/vault/recipient";
pub const CARRY_EXPORT: &str = "/cli/vault/carry/export";
/// The vault confirm a carry export takes, bound to the target vault id
/// (`secretId`), as the box move's export takes `vault-move`.
pub const CARRY_EXPORT_CONFIRM: &str = "carry-export";
pub const CARRY_IMPORT: &str = "/cli/vault/carry/import";
/// Papercut 8 (0.46.5): write the file secrets the caller's own running
/// session is now granted into its `$K2_SECRETS_DIR` (`k2 vault sync`).
pub const SYNC: &str = "/cli/vault/sync";
/// `k2 vault proxy-url NAME` (prd-vault-for-agents-v1 A3): a placeholder and
/// loopback base URL for the caller's own session.
pub const PROXY_URL: &str = "/cli/vault/proxy-url";
/// A ciphertext snapshot of vault.db for a backup (§13.1).
pub const BACKUP: &str = "/cli/vault/backup";
/// Wrap the data key to a backup's age recipient.
pub const BACKUP_RECIPIENT: &str = "/cli/vault/backup/recipient";

/// Routes this module serves.
pub const ROUTES: &[&str] = &[FETCH, ENV_FILE, FILE, IMPORT, SERVICE, RECIPIENT, CARRY_EXPORT, CARRY_IMPORT, BACKUP, BACKUP_RECIPIENT, SYNC, PROXY_URL];
/// POST-only routes among them (`service` serves both).
pub const POST_ROUTES: &[&str] = &[FETCH, ENV_FILE, FILE, IMPORT, CARRY_EXPORT, CARRY_IMPORT, BACKUP, BACKUP_RECIPIENT, SYNC, PROXY_URL];

pub fn is_route(path: &str) -> bool {
    ROUTES.contains(&path)
}

pub fn is_post_route(path: &str) -> bool {
    POST_ROUTES.contains(&path)
}

pub fn handle(
    vault: &Arc<LocalVault>,
    path: &str,
    c: &VaultCaller,
    body: &[u8],
    params: &HashMap<String, String>,
    ingress: &str,
    not_person: Option<&'static str>,
) -> CliResponse {
    let r = match path {
        FETCH => fetch(vault, c, body),
        ENV_FILE => env_file(vault, c, body),
        FILE => use_file(vault, c, body),
        SYNC => sync(vault, c),
        PROXY_URL => proxy_url(vault, c, body),
        IMPORT => import(vault, c, body),
        SERVICE if body.is_empty() => service_get(vault, c, params),
        SERVICE => service_set(c, body),
        RECIPIENT => recipient(vault, c),
        CARRY_EXPORT => carry_export(vault, c, body, not_person),
        CARRY_IMPORT => carry_import(vault, c, body),
        BACKUP => backup(vault, c, body, ingress, not_person),
        BACKUP_RECIPIENT => backup_recipient(vault, c, body, ingress, not_person),
        _ => Err(VaultError::not_found("no such vault route")),
    };
    match r {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) if e.code == OUT_OF_REACH => refuse_out_of_reach(&e),
        Err(e) => refuse(&e),
    }
}

/// The refusal for a secret outside the caller's own scope it can't see
/// (`k2 vault fetch|file|env-file --scope server|ws:<name>`). The card
/// `vault.use` answers it.
pub const OUT_OF_REACH: &str = "secret_out_of_reach";

thread_local! {
    /// What [`out_of_reach`] names for the refusal `handle` writes.
    static OUT_OF_REACH_NAMES: std::cell::RefCell<Option<(String, String, &'static str)>> = const { std::cell::RefCell::new(None) };
}

/// A resolve refused for a name in another scope the caller can't see: one
/// answer whether or not the name exists, so the fetch, file and env-file
/// routes can't be used to guess names (V20). Everything else (the
/// caller's own secrets, one it was granted and can see, a person's call,
/// a vault fault) is unchanged.
pub(crate) fn out_of_reach(vault: &LocalVault, c: &VaultCaller, sel: &Selector, name: &str, want: k2_vault::Delivery, e: VaultError) -> VaultError {
    let Some(from) = other_scope(c, sel) else { return e };
    match vault.meta(sel, &c.actor) {
        Err(seen) if seen.code == "not_found" => {}
        _ => return e,
    }
    out_of_reach_error(name, from, want)
}

/// `--scope server|ws:<another>` as the refusal names it, when `sel` names
/// a user secret outside the calling agent's own workspace and session.
fn other_scope(c: &VaultCaller, sel: &Selector) -> Option<String> {
    let agent = c.actor.agent()?;
    let Selector::Name { namespace: Namespace::User, scope, .. } = sel else { return None };
    match scope.kind {
        k2_vault::ScopeKind::Server => Some("server".to_string()),
        k2_vault::ScopeKind::Workspace if scope.id != agent.workspace_id => Some(format!("ws:{}", crate::vault::workspace_label(&scope.id))),
        _ => None,
    }
}

/// The one answer for a name in another scope the caller can't see. It is
/// built from what the caller sent (the name, the scope it named, the use)
/// and nothing the vault holds.
fn out_of_reach_error(name: &str, from: String, want: k2_vault::Delivery) -> VaultError {
    let hint = format!("you can't use {name} from {from}: it wasn't shared with you, or there is no secret by that name. A person can let you use it for a while");
    OUT_OF_REACH_NAMES.with(|n| *n.borrow_mut() = Some((name.to_string(), from, want.as_str())));
    VaultError::forbidden(OUT_OF_REACH, hint)
}

/// Before any use (fetch, env-file, file, run, proxy-url, get): a name in another scope
/// the caller can't see is refused with [`out_of_reach_error`] before the
/// vault is asked for its value, so nothing about the secret (disabled,
/// expired, the wrong delivery, a one-time code, a host it isn't for) shapes
/// the answer, and a missing name and a hidden one take the same work
/// ([`k2_vault::LocalVault::can_reach`]: the lookup, the grant check and one
/// refused-use audit row, with no early return on a miss). Its own scope,
/// and a secret it was granted and can see, go on to the use as before.
#[allow(clippy::too_many_arguments)]
pub(crate) fn refuse_unreachable(
    vault: &LocalVault,
    c: &VaultCaller,
    sel: &Selector,
    name: &str,
    want: k2_vault::Delivery,
    action: &str,
    who: &k2_vault::Requester,
    consumer: Option<&str>,
) -> Result<(), VaultError> {
    let Some(from) = other_scope(c, sel) else { return Ok(()) };
    if vault.can_reach(sel, &c.actor, action, who, consumer)? {
        return Ok(());
    }
    Err(out_of_reach_error(name, from, want))
}

/// [`refuse`], with the names the permission-card wrapper needs to teach
/// `k2 permission request vault.use …`.
pub(crate) fn refuse_out_of_reach(e: &VaultError) -> CliResponse {
    let Some((secret, from, how)) = OUT_OF_REACH_NAMES.with(|n| n.borrow_mut().take()) else {
        return refuse(e);
    };
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({ "error": { "code": e.code, "hint": e.hint, "secret": secret, "from": from, "as": how } }).to_string(),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchSecret {
    #[serde(flatten)]
    sel: Sel,
    /// Pick from the secret's sealed `allowedDst` (`header:X`, `query:k`).
    dst: Option<String>,
    fmt: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchBody {
    #[serde(default)]
    secrets: Vec<FetchSecret>,
    /// Shorthand for one secret by name.
    secret: Option<String>,
    method: Option<String>,
    url: Option<String>,
    #[serde(default)]
    headers: Vec<(String, String)>,
    body_b64: Option<String>,
    /// A file inside the caller's workspace (bodies over 64 KiB).
    body_file: Option<String>,
    #[serde(default)]
    max_bytes: usize,
    #[serde(default)]
    timeout_secs: u64,
    #[serde(default)]
    include_headers: bool,
    /// Write the (redacted) body to this workspace file instead.
    out: Option<String>,
}

pub(crate) fn rate() -> &'static crate::vault_fetch::RateLimiter {
    static R: OnceLock<crate::vault_fetch::RateLimiter> = OnceLock::new();
    R.get_or_init(crate::vault_fetch::RateLimiter::for_fetch)
}

/// A path inside the workspace folder (no `..` escape, no symlink escape
/// for the parent). Returns the full path.
pub fn jailed_path(workspace_root: &Path, rel: &str) -> Result<PathBuf, VaultError> {
    let bad = || VaultError::bad_request("path_outside_workspace", "use a path inside your workspace");
    let rel = rel.trim();
    if rel.is_empty() || rel.contains('\0') {
        return Err(bad());
    }
    let p = Path::new(rel);
    let joined = if p.is_absolute() { p.to_path_buf() } else { workspace_root.join(p) };
    let root = dunce::canonicalize(&workspace_root).map_err(|_| bad())?;
    let parent = joined.parent().ok_or_else(bad)?;
    let parent = dunce::canonicalize(&parent).map_err(|_| bad())?;
    if !parent.starts_with(&root) {
        return Err(bad());
    }
    let name = joined.file_name().ok_or_else(bad)?;
    if name == ".." || name == "." {
        return Err(bad());
    }
    Ok(parent.join(name))
}

/// A session secret a guest or a Member gave must not take over a workspace
/// secret of the same name: the agent's calls would run on whoever's key that
/// is. The owner's or an Admin's may, and so may one the agent made itself.
pub(crate) fn session_secret_may_shadow(m: &k2_vault::SecretMeta) -> bool {
    use k2_core::connect_users::Role as R;
    if !m.human_given || m.created_by == "owner" {
        return true;
    }
    m.created_by.strip_prefix("connect:").is_some_and(|u| matches!(k2_core::connect_users::role_for_user(u), Some(R::Owner | R::Admin)))
}

/// The secret a bare NAME means for an agent's own use (fetch, file,
/// env-file): its session's own secret of that name, else what [`selector`]
/// finds. A session-scope card tells the agent `k2 vault fetch --secret NAME`,
/// so a bare name has to reach it, unless that would quietly replace a
/// workspace secret ([`session_secret_may_shadow`]): then `--scope session`.
pub(crate) fn use_selector(vault: &LocalVault, c: &VaultCaller, s: &Sel) -> Result<Selector, VaultError> {
    let sel = selector(c, s)?;
    let bare = s.scope.as_deref().is_none_or(str::is_empty) && s.workspace.is_none();
    if let (true, Selector::Name { namespace: Namespace::User, name, scope }, Some(sid)) = (bare, &sel, c.session_id.as_deref()) {
        let own = Selector::user(Scope::session(sid), name.clone());
        if let Ok(m) = vault.meta(&own, &c.actor) {
            if m.status != k2_vault::SecretStatus::Destroyed && (session_secret_may_shadow(&m) || !vault.user_secret_exists(scope, name)) {
                return Ok(own);
            }
        }
        // A session card's secret that followed this chat here from an earlier
        // session of it (a share to this session; the newest wins).
        let followed = vault
            .list(&k2_vault::ListFilter::default(), &c.actor)
            .ok()
            .and_then(|all| {
                all.into_iter()
                    .filter(|m| m.namespace == Namespace::User && m.scope.kind == k2_vault::ScopeKind::Session && m.scope.id != sid && &m.name == name)
                    .filter(|m| m.status == k2_vault::SecretStatus::Active)
                    .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
            });
        if let Some(m) = followed {
            if session_secret_may_shadow(&m) || !vault.user_secret_exists(scope, name) {
                return Ok(Selector::Id(m.id));
            }
        }
    }
    Ok(sel)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProxyUrlBody {
    #[serde(flatten)]
    sel: Sel,
    /// Shorthand for the secret's name.
    secret: Option<String>,
    /// `2h`, `10m`, or seconds. Absent: until the session ends.
    ttl: Option<Value>,
    ttl_secs: Option<i64>,
}

/// `k2 vault proxy-url NAME`: see [`crate::vault::proxy::mint_for_caller`].
fn proxy_url(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: ProxyUrlBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let mut sel = b.sel;
    if let Some(n) = b.secret.filter(|n| !n.is_empty()) {
        sel.name = Some(n);
    }
    let ttl = k2_vault::duration::body_ttl(b.ttl.as_ref(), b.ttl_secs)?;
    let selector = use_selector(vault, c, &sel)?;
    // A placeholder is a fetch-level use: the card teaches as=fetch.
    if c.actor.agent().is_some() {
        let who = c.requester()?;
        refuse_unreachable(vault, c, &selector, sel.name.as_deref().unwrap_or_default(), k2_vault::Delivery::Fetch, "proxy", &who, None)?;
    }
    crate::vault::proxy::mint_for_caller(vault, c, &selector, ttl, &crate::vault::proxy::session_counts_as_live)
}

fn fetch(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    use crate::vault::oauth_refresh::{post_live_card, Deps};
    let workspace = c.actor.agent().map(|a| a.workspace_id.clone()).unwrap_or_default();
    let http = crate::mail::oauth::EgressHttp::default();
    fetch_with(vault, c, body, &Deps { http: &http, asker_workspace: &workspace, post_card: &post_live_card })
}

/// `deps`: where a refreshing sign-in gets its tokens (a stub in tests).
pub(crate) fn fetch_with(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8], deps: &crate::vault::oauth_refresh::Deps<'_>) -> Result<Value, VaultError> {
    let a = c.actor.agent().ok_or_else(|| {
        VaultError::forbidden("use_fetch_as_agent", concat!(cli_name!(), " vault fetch runs for an agent session; people call the site themselves"))
    })?;
    let b: FetchBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let key = format!("{}/{}", a.workspace_id, c.session_id.clone().unwrap_or_default());
    rate().check(&key)?;
    let url = b.url.clone().ok_or_else(|| VaultError::bad_request("url_required", "give the URL to call"))?;
    let (_, origin): (url::Url, Origin) = Origin::parse_url(&url)?;
    let mut wanted = b.secrets;
    if let Some(n) = b.secret.as_deref().filter(|n| !n.is_empty()) {
        wanted.push(FetchSecret { sel: Sel { name: Some(n.to_string()), ..Default::default() }, dst: None, fmt: None });
    }
    if wanted.is_empty() {
        return Err(VaultError::bad_request("secret_required", "name the secret: --secret NAME"));
    }
    let who = c.requester()?;
    let mut injections = vec![];
    // (position in `injections`, secret id) of each refreshing sign-in.
    let mut sign_ins: Vec<(usize, String)> = vec![];
    for w in &wanted {
        let sel = use_selector(vault, c, &w.sel)?;
        let wanted_name = w.sel.name.as_deref().unwrap_or_default();
        refuse_unreachable(vault, c, &sel, wanted_name, k2_vault::Delivery::Fetch, Use::Fetch(&origin).action(), &who, None)?;
        let r = vault.resolve(&sel, Use::Fetch(&origin), &who).map_err(|e| out_of_reach(vault, c, &sel, wanted_name, k2_vault::Delivery::Fetch, e))?;
        let (dst, fmt) = r.inject.choose(w.dst.as_deref(), w.fmt.as_deref())?;
        let allowed: Vec<OriginPattern> = k2_vault::hosts::parse_stored(&r.meta.hosts);
        let (value, sign) = if crate::vault::oauth_refresh::is_oauth(&r.inject) {
            sign_ins.push((injections.len(), r.meta.id.clone()));
            (crate::vault::oauth_refresh::access_token(vault, &r.meta.id, deps)?, None)
        } else {
            (r.value, r.inject.sign.clone())
        };
        injections.push(crate::vault_fetch::Injection { name: r.meta.name.clone(), value, dst, fmt, allowed, sign });
    }
    let ws_root = crate::vault::workspace_path(&a.workspace_id).map(PathBuf::from);
    let req_body = match (&b.body_b64, &b.body_file) {
        (Some(_), Some(_)) => return Err(VaultError::bad_request("bad_body", "send the body inline or as a file, not both")),
        (Some(s), None) => {
            let v = base64::engine::general_purpose::STANDARD
                .decode(s.trim())
                .map_err(|_| VaultError::bad_request("bad_body", "bodyB64 isn't base64"))?;
            if v.len() > MAX_INLINE_BODY {
                return Err(VaultError::bad_request("body_too_large", "bodies over 64 KiB go as a file (-d @file)"));
            }
            Some(v)
        }
        (None, Some(f)) => {
            let root = ws_root.as_ref().ok_or_else(|| VaultError::not_found("workspace folder not found"))?;
            let p = jailed_path(root, f)?;
            let meta = std::fs::metadata(&p).map_err(|_| VaultError::not_found("body file not found"))?;
            if meta.len() > 10 * 1024 * 1024 {
                return Err(VaultError::bad_request("body_too_large", "request bodies are at most 10 MiB"));
            }
            Some(std::fs::read(&p).map_err(|_| VaultError::not_found("body file not readable"))?)
        }
        (None, None) => None,
    };
    let spec = crate::vault_fetch::FetchSpec {
        method: b.method.clone().unwrap_or_else(|| if req_body.is_some() { "POST".into() } else { "GET".into() }),
        url,
        headers: b.headers.clone(),
        body: req_body,
        max_bytes: b.max_bytes,
        timeout: Duration::from_secs(b.timeout_secs),
        include_headers: b.include_headers,
        purpose: crate::egress::Purpose::VaultFetch,
    };
    let redactor = vault.redactor();
    let allow = crate::vault_fetch::Allowlist::from_injections(&injections);
    let retry = (!sign_ins.is_empty()).then(|| injections.iter().map(crate::vault_fetch::Injection::duplicate).collect::<Vec<_>>());
    let mut res = crate::vault_fetch::execute(spec.clone(), &allow, injections, &redactor)?;
    // A 401 on a sign-in: one refresh, one retry (§6.2).
    if let (401, Some(mut again)) = (res.status, retry) {
        let mut renewed = false;
        for (i, id) in &sign_ins {
            if let Some(t) = crate::vault::oauth_refresh::refresh_after_401(vault, id, &again[*i].value, deps)? {
                again[*i].value = t;
                renewed = true;
            }
        }
        if renewed {
            res = crate::vault_fetch::execute(spec, &allow, again, &vault.redactor())?;
        }
    }
    let headers: Vec<Value> = res.headers.iter().map(|(k, v)| json!([k, v])).collect();
    if let Some(out) = b.out.as_deref() {
        let root = ws_root.as_ref().ok_or_else(|| VaultError::not_found("workspace folder not found"))?;
        let p = jailed_path(root, out)?;
        write_no_follow(&p, &res.body)?;
        let mut v = json!({
            "status": res.status,
            "headers": headers,
            "truncated": res.truncated,
            "redirected": res.redirected,
            "out": p.display().to_string(),
            "bytes": res.body.len(),
        });
        if let Some(c) = res.clock {
            v["clock"] = json!(c);
        }
        return Ok(v);
    }
    let (text, b64) = match String::from_utf8(res.body.clone()) {
        Ok(t) => (Some(t), None),
        Err(_) => (None, Some(base64::engine::general_purpose::STANDARD.encode(&res.body))),
    };
    let mut v = json!({
        "status": res.status,
        "headers": headers,
        "truncated": res.truncated,
        "redirected": res.redirected,
        "body": text,
        "bodyB64": b64,
    });
    // OVH signing: whose clock signed it (server = /1.0/auth/time).
    if let Some(c) = res.clock {
        v["clock"] = json!(c);
    }
    Ok(v)
}

fn write_no_follow(p: &Path, bytes: &[u8]) -> Result<(), VaultError> {
    use std::io::Write;
    let not_writable = |e: std::io::Error| VaultError::bad_request("out_not_writable", format!("can't write the output file ({})", e.kind()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: never write through a planted link.
        o.custom_flags(0x0020_0000);
    }
    let mut f = o.open(p).map_err(not_writable)?;
    // Windows: owner-only before the secret is written (Unix: 0600 at create).
    #[cfg(windows)]
    k2_core::private_fs::make_private_file(p).map_err(not_writable)?;
    f.write_all(bytes).map_err(|e| VaultError::internal(format!("write: {}", e.kind())))
}

// ── env-file (§10.6) ───────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnvFileBody {
    #[serde(default)]
    secrets: Vec<String>,
    /// `session`: this session's own secret of that name.
    scope: Option<String>,
    /// With `workspace`: the workspace that holds a secret shared with this
    /// one (`--scope ws:<name>`).
    workspace: Option<String>,
    /// How long the file stays, as typed (`"90s"`) or seconds.
    ttl: Option<Value>,
    /// The older CLI's number of seconds.
    ttl_secs: Option<u64>,
    /// Remove a file made earlier.
    done: Option<String>,
    /// `k2 vault env-file --wait`: as typed (`"10m"`) or seconds.
    wait: Option<Value>,
    /// The card an earlier `--wait` call is following.
    wait_card: Option<String>,
}

/// A use-file's life from `ttl` (`k2_vault::duration`) or the older
/// `ttlSecs`: default 60 s, kept within 5 s to 1 h. Parsed before anything
/// is written, so a bad `--ttl` is refused, never ignored.
fn use_file_ttl(ttl: Option<&Value>, legacy_secs: Option<u64>) -> Result<u64, VaultError> {
    let legacy = legacy_secs.map(|s| i64::try_from(s).unwrap_or(i64::MAX));
    let secs = k2_vault::duration::body_ttl(ttl, legacy)?.unwrap_or(60);
    Ok(u64::try_from(secs.clamp(5, 3600)).expect("clamped to 5..=3600"))
}

fn env_files_dir() -> Result<PathBuf, VaultError> {
    let root = crate::vault::spawn::secrets_root()
        .ok_or_else(|| VaultError::new("no_memory_fs", 409, "this machine has no memory-backed folder for secret files"))?;
    let d = root.join("env-files");
    k2_vault::fsutil::ensure_private_dir(&root)?;
    k2_vault::fsutil::ensure_private_dir(&d)?;
    Ok(d)
}

/// A 0600 env file for `docker run --env-file` / `podman run --env-file`,
/// removed after `ttlSecs` (default 60) or on `done`.
fn env_file(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    c.actor.agent().ok_or_else(|| VaultError::forbidden("use_env_file_as_agent", "env-file runs for an agent session"))?;
    let b: EnvFileBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let ttl = use_file_ttl(b.ttl.as_ref(), b.ttl_secs)?;
    let dir = env_files_dir()?;
    if let Some(done) = b.done.as_deref() {
        let p = Path::new(done);
        if p.parent() != Some(dir.as_path()) {
            return Err(VaultError::bad_request("not_an_env_file", concat!("that isn't an env file ", product_name!(), " made")));
        }
        let _ = crate::vault::adopt::remove_old_copy(p);
        return Ok(json!({ "ok": true, "removed": done }));
    }
    if b.secrets.is_empty() {
        return Err(VaultError::bad_request("secret_required", "name the secrets: --secret NAME"));
    }
    let who = c.requester()?;
    // Once per ask, before any --wait: a wait that polls must not write
    // another refused-use row each time it looks (another scope's name is
    // never something a card for this session can bring in reach).
    for n in &b.secrets {
        let sel = use_selector(vault, c, &Sel { name: Some(n.clone()), scope: b.scope.clone(), workspace: b.workspace.clone(), ..Default::default() })?;
        refuse_unreachable(vault, c, &sel, n, k2_vault::Delivery::Env, Use::Env.action(), &who, None)?;
    }
    with_wait(vault, c, b.wait.as_ref(), b.wait_card.as_deref(), &b.secrets, || {
        let mut lines = String::new();
        for n in &b.secrets {
            let sel = use_selector(vault, c, &Sel { name: Some(n.clone()), scope: b.scope.clone(), workspace: b.workspace.clone(), ..Default::default() })?;
            let r = vault
                .resolve(&sel, Use::Env, &who)
                .map_err(|e| out_of_reach(vault, c, &sel, n, k2_vault::Delivery::Env, use_refusal(vault, c, &sel, &who, n, e, k2_vault::Delivery::Env)))?;
            k2_vault::delivery::validate_env_file_value(r.value.expose())?;
            let name = r.env_name.clone().unwrap_or_else(|| k2_vault::delivery::default_env_name(&r.meta.name));
            k2_vault::delivery::validate_env_name(&name)?;
            lines.push_str(&name);
            lines.push('=');
            lines.push_str(std::str::from_utf8(r.value.expose()).map_err(|_| VaultError::bad_request("not_text", "env values must be text"))?);
            lines.push('\n');
        }
        let p = dir.join(format!("{}.env", k2_vault::crypto::base62(16)));
        crate::vault::spawn::write_secret_file(&dir, p.file_name().and_then(|f| f.to_str()).unwrap_or("x.env"), lines.as_bytes())
            .map_err(|e| VaultError::internal(format!("env file: {}", e.kind())))?;
        let p2 = p.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(ttl));
            let _ = crate::vault::adopt::remove_old_copy(&p2);
        });
        Ok(json!({ "ok": true, "path": p.display().to_string(), "ttlSecs": ttl }))
    })
}

/// `--wait` waits this many callers per session at most; one more is
/// refused rather than parked.
const MAX_WAITERS_PER_SESSION: usize = 8;

static WAITERS: std::sync::LazyLock<parking_lot::Mutex<HashMap<String, usize>>> = std::sync::LazyLock::new(Default::default);

/// One `--wait` slot in a session; given back on drop.
struct WaitSlot(String);

fn wait_slot(session_id: &str) -> Result<WaitSlot, VaultError> {
    let mut w = WAITERS.lock();
    let n = w.entry(session_id.to_string()).or_insert(0);
    if *n >= MAX_WAITERS_PER_SESSION {
        return Err(VaultError::conflict("too_many_waits", "this session already has 8 --wait calls waiting; let one finish"));
    }
    *n += 1;
    Ok(WaitSlot(session_id.to_string()))
}

impl Drop for WaitSlot {
    fn drop(&mut self) {
        let mut w = WAITERS.lock();
        if let Some(n) = w.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                w.remove(&self.0);
            }
        }
    }
}

/// Tests: hold `n` of a session's `--wait` slots until dropped.
#[cfg(test)]
pub(crate) fn hold_wait_slots_for_tests(session_id: &str, n: usize) -> Vec<impl Drop> {
    (0..n).map(|_| wait_slot(session_id).expect("slot")).collect()
}

/// Tests: how many of a session's `--wait` calls are waiting on a card now
/// (a call takes its slot once it has found the pending card).
#[cfg(test)]
pub(crate) fn waits_for_tests(session_id: &str) -> usize {
    WAITERS.lock().get(session_id).copied().unwrap_or(0)
}

/// A refusal a pending card could still end: the secret isn't there yet,
/// isn't granted yet, or an earlier one of that name ran out.
fn waitable(e: &VaultError) -> bool {
    e.status == 404 || matches!(e.code, OUT_OF_REACH | "delivery_not_granted" | "not_granted" | "secret_expired" | "secret_not_active" | "secret_destroyed")
}

/// `--wait` (prd-vault-for-agents-v1 §3.4, V7): try `use_` as today; if the
/// refusal is one a pending card could end and a card for this session or
/// its chat is open, block (at most 50 s per call, on the vault's card
/// notifier, holding no lock) and try again when it changes. A timeout
/// answers `{waiting, card, waitSecs}`, and the CLI calls again until its own
/// deadline. No card is exit 4 at once; a card that a person dismissed or
/// that ran out is exit 3.
fn with_wait(
    vault: &Arc<LocalVault>,
    c: &VaultCaller,
    wait: Option<&Value>,
    wait_card: Option<&str>,
    names: &[String],
    mut use_: impl FnMut() -> Result<Value, VaultError>,
) -> Result<Value, VaultError> {
    let Some(wait_secs) = k2_vault::duration::body_ttl(wait, None)? else { return use_() };
    if wait_secs > k2_vault::vault::CARD_WAIT_MAX_SECS {
        return Err(VaultError::bad_request("bad_wait", "--wait is at most 24h"));
    }
    let who = c.requester()?;
    let Requester::Session { workspace_id, session_id: Some(sid) } = &who else {
        return Err(VaultError::forbidden("wait_needs_session", concat!("--wait is for a ", product_name!(), " session; run it in one")));
    };
    if sid.is_empty() {
        return Err(VaultError::forbidden("wait_needs_session", concat!("--wait is for a ", product_name!(), " session; run it in one")));
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(u64::try_from(wait_secs).unwrap_or(0).min(k2_vault::vault::CARD_WAIT_MAX_PER_CALL_SECS));
    let mut card: Option<String> = wait_card.map(str::to_string);
    let mut slot: Option<WaitSlot> = None;
    loop {
        // Read before looking, so a change right after the look isn't missed.
        let seen = vault.card_generation();
        let refusal = match use_() {
            Ok(v) => return Ok(v),
            Err(e) if waitable(&e) => e,
            Err(e) => return Err(e),
        };
        let req = match card.as_deref() {
            Some(id) => match vault.request_get(id) {
                Ok(r) if crate::overlay_routes::card_is_for_session(&r, workspace_id, sid) => r,
                _ => return Err(VaultError::new("no_card", 404, "no such card for this session")),
            },
            None => match crate::overlay_routes::pending_card_for(vault, workspace_id, sid, names) {
                Some(r) => r,
                // Not this session's card to wait on: the `vault.use` refusal
                // teaches what to do instead.
                None if refusal.code == OUT_OF_REACH => return Err(refusal),
                None => {
                    let list = names.join(", ");
                    return Err(VaultError::new("no_card", 404, format!("no card asks for {list}; ask a person with {CLI_NAME} thread secret <addr> --name {list}")));
                }
            },
        };
        match req.status.as_str() {
            "pending" => {}
            // A person dismissed it, or the asking agent withdrew it
            // (prd-popup-close-and-card-dismiss-v1 B5): 410 with who and
            // why, so the wait ends with its own exit code (5). A close with
            // no `closedAs` (a card from before 0.46.11) stays `card_declined`.
            "void" => return Err(closed_card_error(&req.card_id)),
            "expired" => return Err(VaultError::forbidden("card_expired", "the card expired before anyone saved it; nothing was saved")),
            // Saved, and still refused: the answer says why (its delivery,
            // its scope). Nothing more will change while we wait.
            _ => return Err(refusal),
        }
        card = Some(req.card_id.clone());
        if slot.is_none() {
            slot = Some(wait_slot(sid)?);
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Ok(json!({ "ok": true, "waiting": true, "card": req.card_id, "waitSecs": wait_secs }));
        }
        vault.wait_card_change(seen, left);
    }
}

/// Why a waited-on secret card closed without a value: `card_dismissed`
/// (a person, with their reason) or `card_withdrawn` (the asking agent),
/// both 410; else the older `card_declined` (403).
fn closed_card_error(card_id: &str) -> VaultError {
    let secret = k2_core::overlay::store::get_doc(card_id).ok().flatten().and_then(|d| d.secret);
    let Some(s) = secret else {
        return VaultError::forbidden("card_declined", "a person declined; nothing was saved");
    };
    let why = s.close_reason.as_deref().map(|r| format!(": \"{r}\"")).unwrap_or_default();
    let who = s.answered_by.as_ref().map(|a| a.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| a.login.clone()));
    match s.closed_as.as_deref() {
        Some(k2_core::overlay::CLOSED_DISMISSED) => VaultError::new(
            "card_dismissed",
            410,
            format!("{} dismissed card {card_id} without saving a value{why}; nothing was saved", who.unwrap_or_else(|| "a person".to_string())),
        ),
        Some(k2_core::overlay::CLOSED_WITHDRAWN) => VaultError::new("card_withdrawn", 410, format!("card {card_id} was withdrawn by the agent that asked{why}; nothing was saved")),
        _ => VaultError::forbidden("card_declined", "a person declined; nothing was saved"),
    }
}

/// Papercut 8 and the 2026-10-28 handoff fixes: a `delivery_not_granted`
/// from env-file or file says how the secret DOES reach this session and
/// what to run, instead of a bare refusal.
///
/// - a file secret asked for as env: `k2 vault file --secret NAME` (and
///   where the spawn copy is);
/// - an ssh key served by the agent: ssh/git sign with it;
/// - a fetch-only secret: `k2 vault fetch`, or the owner widens it (`k2
///   vault delivery NAME file|env`, or a card: `k2 permission request
///   vault.delivery …`).
pub(crate) fn use_refusal(vault: &LocalVault, c: &VaultCaller, sel: &k2_vault::Selector, who: &Requester, name: &str, e: VaultError, want: k2_vault::Delivery) -> VaultError {
    use k2_vault::Delivery;
    if e.code != "delivery_not_granted" {
        return e;
    }
    let item = vault.spawn_items(who).ok().and_then(|items| items.into_iter().find(|i| i.name == name));
    let refuse = |hint: String| VaultError::forbidden("delivery_not_granted", hint);
    // Accepting is consent (2026-10-30): a copy a person accepted into
    // this workspace can be taken up to the accepted ceiling by the agent
    // itself; say the one command instead of "ask a person".
    let take = vault.meta(sel, &c.actor).ok().and_then(|m| take_yourself(vault, c, &m, want));
    match item.as_ref().map(|i| i.delivery) {
        Some(Delivery::File) => {
            let f = item.as_ref().and_then(|i| i.file_name.clone()).unwrap_or_else(|| name.to_string());
            let also = take.map(|t| format!(" To get it as {want} too: {t}.")).unwrap_or_default();
            return refuse(format!(
                "{name} is delivered to you as a file, not {want}: read $K2_SECRETS_DIR/{f} (not there yet? run {CLI_NAME} vault sync; a session with no $K2_SECRETS_DIR: {}), or run {CLI_NAME} vault file --secret {name} (it prints the path of a short-lived 0600 copy; pass the file, e.g. tool --code - < \"$({CLI_NAME} vault file --secret {name})\").{also}",
                crate::vault::spawn::RESTART_TO_RECEIVE
            ));
        }
        Some(Delivery::Agent) => {
            return refuse(format!("{name} is an ssh key served on $SSH_AUTH_SOCK (ssh and git sign with it), never as {want}"));
        }
        _ => {}
    }
    let Ok(m) = vault.meta(sel, &c.actor) else { return e };
    // Field report (0.46.10): a server secret saved as env and not shared
    // with the caller's workspace was refused with "it is delivered to you
    // as env only ... widen it: k2 vault delivery NAME env". The secret's own
    // delivery is what its own workspace (or a share) gets, not what this
    // caller has. Say what the caller really has, and the one step.
    match reach(vault, c, sel, &m) {
        Some(Reach::Own) | None => {}
        Some(Reach::Shared(d)) if d.level() >= want.level() => {
            if vault.in_rollback() {
                return refuse(format!(
                    "{name} is shared with this workspace as {d}, but {PRODUCT_NAME} holds every share while the vault looks rolled back: the owner confirms it in Settings → Vault"
                ));
            }
            return e;
        }
        Some(Reach::Shared(d)) => {
            let now = if matches!(d, Delivery::Fetch | Delivery::Proxy) && !m.hosts.is_empty() {
                format!(" ({CLI_NAME} vault fetch --secret {name}{} <url> works now: {PRODUCT_NAME} adds it)", scope_arg(&m))
            } else {
                String::new()
            };
            return refuse(format!(
                "{name} is shared with this workspace as {d}, not {want}{now}. To read it as {want}, a person shares it as {want}: {}{}",
                share_command(c, &m, want),
                after_share(want, &m)
            ));
        }
        Some(Reach::Ended(at)) => {
            return refuse(format!(
                "{name}'s share with this workspace ended at {at}. A person shares it again: {}{}",
                share_command(c, &m, want),
                after_share(want, &m)
            ));
        }
        Some(Reach::Nothing) => {
            return refuse(format!(
                "{name} isn't shared with this workspace, so nothing reaches you yet ({}; its delivery, {}, is what a share gives). A person shares it: {} (or Settings → Vault → Share){}",
                if m.scope.kind == k2_vault::ScopeKind::Server { "a server secret".to_string() } else { format!("{}'s secret", scope_words(&m.scope)) },
                m.default_delivery,
                share_command(c, &m, want),
                after_share(want, &m)
            ));
        }
    }
    // Its own workspace's (or chat's) secret, not readable here: fetch only
    // (or a delivery below what was asked). Say how to use it, and who can
    // widen it.
    let how = if matches!(m.default_delivery, Delivery::Fetch | Delivery::Proxy) && !m.hosts.is_empty() {
        format!("it is delivered to you for fetch only: {CLI_NAME} vault fetch --secret {name} <url> ({PRODUCT_NAME} adds it; you never see it). ")
    } else {
        format!("it is delivered to you as {} only. ", m.default_delivery)
    };
    if let Some(t) = take {
        return refuse(format!("{name}: {how}To read it as {want}: {t}"));
    }
    refuse(format!(
        "{name}: {how}To read it as {want}, its delivery must be widened by a person: {CLI_NAME} vault delivery {name} {want} (Settings → Vault); an agent may only widen secrets its own workspace created"
    ))
}

/// What reaches an agent caller of `m` (field report 0.46.10), from what it
/// really has: its own workspace's or chat's secret, a share to its
/// workspace (`ws:<id>`, `ws:*`) or its session at that share's delivery
/// (the highest live one), only shares whose time ran out, or nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reach {
    Own,
    Shared(k2_vault::Delivery),
    /// When the last of them ended.
    Ended(String),
    Nothing,
}

/// [`Reach`] for an agent caller; `None` for anyone else.
pub(crate) fn reach(vault: &LocalVault, c: &VaultCaller, sel: &Selector, m: &k2_vault::SecretMeta) -> Option<Reach> {
    use k2_vault::{ConsumerKind, ScopeKind};
    let ws = c.workspace_id()?;
    let own = match m.scope.kind {
        ScopeKind::Workspace => m.scope.id == ws,
        ScopeKind::Session => c.session_id.as_deref() == Some(m.scope.id.as_str()),
        _ => false,
    };
    if own {
        return Some(Reach::Own);
    }
    let mine: Vec<k2_vault::Grant> = vault
        .grants(sel, &c.actor)
        .unwrap_or_default()
        .into_iter()
        .filter(|g| match g.consumer.kind {
            ConsumerKind::Workspace => g.consumer.id == ws || g.consumer.id == "*",
            ConsumerKind::Session => c.session_id.as_deref() == Some(g.consumer.id.as_str()),
            _ => false,
        })
        .collect();
    let now = chrono::Utc::now();
    let ended_at = |g: &k2_vault::Grant| {
        g.expires_at
            .as_deref()
            .and_then(|x| chrono::DateTime::parse_from_rfc3339(x).ok())
            .map(|x| x.with_timezone(&chrono::Utc))
            .filter(|x| *x < now)
    };
    if let Some(d) = mine.iter().filter(|g| ended_at(*g).is_none()).map(|g| g.delivery).max_by_key(|d| d.level()) {
        return Some(Reach::Shared(d));
    }
    match mine.iter().filter_map(ended_at).max() {
        Some(at) => Some(Reach::Ended(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))),
        None => Some(Reach::Nothing),
    }
}

/// How people name where a secret lives (`ws:sales`, `server`).
fn scope_words(s: &Scope) -> String {
    match s.kind {
        k2_vault::ScopeKind::Workspace => format!("ws:{}", crate::vault::workspace_label(&s.id)),
        k2_vault::ScopeKind::Server => "server".to_string(),
        k2_vault::ScopeKind::Session => "another chat".to_string(),
        _ => s.id.clone(),
    }
}

/// The share a person runs so the caller's workspace gets `m` as `want`.
pub(crate) fn share_command(c: &VaultCaller, m: &k2_vault::SecretMeta, want: k2_vault::Delivery) -> String {
    let ws = c.workspace_id().map(crate::vault::workspace_label).unwrap_or_else(|| "<name>".to_string());
    format!("{CLI_NAME} vault grant {} --to ws:{ws} --as {want}{}", m.name, scope_arg(m))
}

/// ` --scope server` / ` --scope ws:<name>`: an agent's bare name means its
/// own workspace's secret, so a shared one is named with its scope.
fn scope_arg(m: &k2_vault::SecretMeta) -> String {
    match m.scope.kind {
        k2_vault::ScopeKind::Server | k2_vault::ScopeKind::Workspace => format!(" --scope {}", scope_words(&m.scope)),
        _ => String::new(),
    }
}

/// What a share of another scope's secret gives at once ([`after_grant`]
/// with the `--scope` the agent then needs).
fn after_share(d: k2_vault::Delivery, m: &k2_vault::SecretMeta) -> String {
    match d {
        k2_vault::Delivery::Env => format!(
            " (then {CLI_NAME} vault env-file --secret {}{} works at once; ${} in new sessions)",
            m.name,
            scope_arg(m),
            k2_vault::delivery::default_env_name(&m.name)
        ),
        _ => after_grant(d, &m.name),
    }
}

/// Accepting is consent (2026-10-30): when a person accepted `m` into the
/// caller's own workspace up to a ceiling that covers `want`, the one
/// command the agent runs itself. `None` otherwise (the vault decides the
/// same rule again when it runs; this only words the hint).
pub(crate) fn take_yourself(vault: &LocalVault, c: &VaultCaller, m: &k2_vault::SecretMeta, want: k2_vault::Delivery) -> Option<String> {
    let ws = c.workspace_id()?;
    if m.scope.kind != k2_vault::ScopeKind::Workspace || m.scope.id != ws || want == k2_vault::Delivery::None {
        return None;
    }
    let ceiling = vault.handoff_accepted_ceiling(m)?;
    if want.level() > ceiling.level() || want.level() > m.delivery_ceiling.level() {
        return None;
    }
    Some(format!(
        "a person accepted it into this workspace (at most {ceiling}), so take it yourself, no owner needed: {CLI_NAME} vault grant {} --to ws:{} --as {want}{}",
        m.name,
        crate::vault::workspace_label(ws),
        after_grant(want, &m.name)
    ))
}

/// What a self-grant gives at once (blind check, 2026-10-30: "does
/// env-file work after the grant?").
pub(crate) fn after_grant(d: k2_vault::Delivery, name: &str) -> String {
    match d {
        k2_vault::Delivery::Env => format!(
            " (then {CLI_NAME} vault env-file --secret {name} works at once; ${} in new sessions)",
            k2_vault::delivery::default_env_name(name)
        ),
        k2_vault::Delivery::File => concat!(" (it arrives in $K2_SECRETS_DIR within a minute; ", cli_name!(), " vault sync: now)").to_string(),
        _ => String::new(),
    }
}

/// D (2026-10-30): how this caller CAN use a secret right now, for a
/// refusal that would otherwise only say no: a file in $K2_SECRETS_DIR,
/// env, the ssh agent, or fetch (only for an HTTP key with sites). With a
/// person's accept, what the agent may also take itself. `None` when the
/// caller isn't an agent or has no way in (the refusal stays as it was).
pub(crate) fn what_works(vault: &LocalVault, c: &VaultCaller, sel: &k2_vault::Selector) -> Option<String> {
    use k2_vault::Delivery;
    let who = c.requester().ok()?;
    let m = vault.meta(sel, &c.actor).ok()?;
    let item = vault.spawn_items(&who).ok().and_then(|items| items.into_iter().find(|i| i.secret_id == m.id));
    let own = m.scope.kind == k2_vault::ScopeKind::Workspace && c.workspace_id() == Some(m.scope.id.as_str());
    let have = match &item {
        Some(i) => i.delivery,
        None if own && matches!(m.default_delivery, Delivery::Fetch | Delivery::Proxy) && !m.hosts.is_empty() => Delivery::Fetch,
        None => return None,
    };
    let name = &m.name;
    let how = match have {
        Delivery::File => {
            let f = item.as_ref().and_then(|i| i.file_name.clone()).unwrap_or_else(|| name.clone());
            format!("{name} is delivered to you as a file: $K2_SECRETS_DIR/{f} (run {CLI_NAME} vault sync if it isn't there yet; or {CLI_NAME} vault file --secret {name})")
        }
        Delivery::Env => {
            let n = item.as_ref().and_then(|i| i.env_name.clone()).unwrap_or_else(|| k2_vault::delivery::default_env_name(name));
            format!("{name} is delivered to you as env: ${n} in new sessions, or now {CLI_NAME} vault env-file --secret {name} (or {CLI_NAME} vault file --secret {name})")
        }
        Delivery::Agent => format!("{name} is an ssh key on $SSH_AUTH_SOCK: ssh and git sign with it"),
        _ => format!("{name} is delivered to you for fetch: {CLI_NAME} vault fetch --secret {name} <url> ({PRODUCT_NAME} adds it)"),
    };
    let more = [Delivery::Env, Delivery::File]
        .into_iter()
        .filter(|d| d.level() > have.level())
        .find_map(|d| take_yourself(vault, c, &m, d))
        .map(|t| format!(". More: {t}"))
        .unwrap_or_default();
    Some(format!("{how}{more}"))
}

// ── file (2026-10-28) ──────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileBody {
    secret: Option<String>,
    /// `session`: this session's own secret of that name.
    scope: Option<String>,
    /// With `workspace`: the workspace that holds a secret shared with this
    /// one (`--scope ws:<name>`).
    workspace: Option<String>,
    /// How long the file stays, as typed (`"90s"`) or seconds.
    ttl: Option<Value>,
    /// The older CLI's number of seconds.
    ttl_secs: Option<u64>,
    /// Remove a file made earlier.
    done: Option<String>,
    /// `k2 vault file --wait`: as typed (`"10m"`) or seconds.
    wait: Option<Value>,
    /// The card an earlier `--wait` call is following.
    wait_card: Option<String>,
}

fn use_files_dir() -> Result<PathBuf, VaultError> {
    let root = crate::vault::spawn::secrets_root()
        .ok_or_else(|| VaultError::new("no_memory_fs", 409, "this machine has no memory-backed folder for secret files"))?;
    let d = root.join("use-files");
    k2_vault::fsutil::ensure_private_dir(&root)?;
    k2_vault::fsutil::ensure_private_dir(&d)?;
    Ok(d)
}

/// `k2 vault file --secret NAME`: the value, as is, in a short-lived 0600
/// file in a memory-backed folder, for a tool that reads a secret from a
/// file or stdin (`tool --code - < "$(k2 vault file --secret NAME)"`).
/// Needs file (or env) delivery for the caller, the same check and audit
/// as the session's spawn copy. Removed after `ttlSecs` (default 60, 5 to
/// 3600) or on `done`. The answer names the path, never the value.
fn use_file(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    c.actor.agent().ok_or_else(|| VaultError::forbidden("use_file_as_agent", concat!(cli_name!(), " vault file runs for an agent session; people use ", cli_name!(), " vault reveal")))?;
    let b: FileBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let ttl = use_file_ttl(b.ttl.as_ref(), b.ttl_secs)?;
    let dir = use_files_dir()?;
    if let Some(done) = b.done.as_deref() {
        let p = Path::new(done);
        if p.parent() != Some(dir.as_path()) {
            return Err(VaultError::bad_request("not_a_secret_file", concat!("that isn't a secret file ", product_name!(), " made")));
        }
        let _ = crate::vault::adopt::remove_old_copy(p);
        return Ok(json!({ "ok": true, "removed": done }));
    }
    let n = b.secret.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| VaultError::bad_request("secret_required", "name the secret: --secret NAME"))?;
    let who = c.requester()?;
    let names = [n.to_string()];
    // The usual 0600 file; a one-time secret is destroyed right after it's written.
    let write = |r: &k2_vault::Resolved| -> Result<Value, VaultError> {
        let tag: String = r.meta.name.chars().filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')).take(40).collect();
        let file = format!("{}-{tag}", k2_vault::crypto::base62(16));
        crate::vault::spawn::write_secret_file(&dir, &file, r.value.expose()).map_err(|e| VaultError::internal(format!("secret file: {}", e.kind())))?;
        let p = dir.join(&file);
        let p2 = p.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(ttl));
            let _ = crate::vault::adopt::remove_old_copy(&p2);
        });
        Ok(json!({ "ok": true, "path": p.display().to_string(), "name": r.meta.name, "ttlSecs": ttl }))
    };
    // Once per ask, before any --wait (as env-file).
    let asked = use_selector(vault, c, &Sel { name: Some(n.to_string()), scope: b.scope.clone(), workspace: b.workspace.clone(), ..Default::default() })?;
    refuse_unreachable(vault, c, &asked, n, k2_vault::Delivery::File, Use::File.action(), &who, None)?;
    with_wait(vault, c, b.wait.as_ref(), b.wait_card.as_deref(), &names, || {
        let sel = use_selector(vault, c, &Sel { name: Some(n.to_string()), scope: b.scope.clone(), workspace: b.workspace.clone(), ..Default::default() })?;
        if vault.meta(&sel, &c.actor).is_ok_and(|m| vault.is_once(&m.id)) {
            return vault.take_once(&sel, &who, &write).map_err(|e| use_refusal(vault, c, &sel, &who, n, e, k2_vault::Delivery::File));
        }
        let r = vault.resolve(&sel, Use::File, &who).map_err(|e| {
            // GH#81: a not_found here is what the field report showed. Which
            // passport asked, by id, settles it next time.
            if e.status == 404 {
                k2_core::log_debug!("[vault] {CLI_NAME} vault file {n}: not_found for passport session {:?}", c.session_id);
            }
            out_of_reach(vault, c, &sel, n, k2_vault::Delivery::File, use_refusal(vault, c, &sel, &who, n, e, k2_vault::Delivery::File))
        })?;
        write(&r)
    })
}

/// `POST /cli/vault/sync` (`k2 vault sync`, papercut 8): the caller's own
/// running session gets the files it is granted now and doesn't have yet,
/// and hears which secrets need a restart (env, ssh keys, or no
/// `$K2_SECRETS_DIR`). The same grant check and audit as at spawn.
fn sync(vault: &Arc<LocalVault>, c: &VaultCaller) -> Result<Value, VaultError> {
    let who = c.requester()?;
    let (ws, sid) = match &who {
        Requester::Session { workspace_id, session_id: Some(sid) } if !sid.is_empty() => (workspace_id.clone(), sid.clone()),
        _ => {
            return Err(VaultError::forbidden(
                "sync_needs_session",
                concat!(cli_name!(), " vault sync fills the secrets dir of the ", product_name!(), " session it runs in; run it there"),
            ))
        }
    };
    // A session card's secret follows its chat here first (after a restart).
    crate::overlay_routes::follow_session_cards(vault);
    let t = crate::vault::spawn::top_up(vault, &sid, &ws);
    Ok(sync_json(&t))
}

/// The `k2 vault sync` answer.
pub(crate) fn sync_json(t: &crate::vault::spawn::TopUp) -> Value {
    let restart = crate::vault::spawn::RESTART_TO_RECEIVE;
    let hint = if t.dir.is_none() {
        format!("this session has no $K2_SECRETS_DIR (it started before 0.46.5, runs sandboxed, or this machine has no memory-backed folder): {restart}")
    } else if !t.restart.is_empty() {
        format!("the files are in $K2_SECRETS_DIR; the rest can't reach a running session: {restart}")
    } else {
        "every file you are granted is in $K2_SECRETS_DIR".to_string()
    };
    json!({
        "ok": true,
        "dir": t.dir.as_ref().map(|d| d.display().to_string()),
        "delivered": t.delivered,
        "present": t.present,
        "restart": t.restart,
        "skipped": t.skipped,
        "hint": hint,
    })
}

// ── import (§10.5) ─────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportBody {
    path: Option<String>,
    scope: Option<String>,
    workspace: Option<String>,
    delivery: Option<String>,
    #[serde(default)]
    remove_original: bool,
}

/// Move each sensitive line of a `.env` into the vault and write `.env.k2`
/// beside it (references + the non-secret lines). Never deletes the
/// original unless asked (Q11).
fn import(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: ImportBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let rel = b.path.clone().ok_or_else(|| VaultError::bad_request("path_required", "which .env?"))?;
    let ws_id = match (c.workspace_id(), b.workspace.as_deref()) {
        (Some(own), _) => own.to_string(),
        (None, Some(w)) => crate::vault::workspace_id(w).ok_or_else(|| VaultError::not_found(format!("no workspace named {w}")))?,
        (None, None) => return Err(VaultError::bad_request("workspace_required", "name the workspace the .env belongs to")),
    };
    let root = crate::vault::workspace_path(&ws_id).map(PathBuf::from).ok_or_else(|| VaultError::not_found("workspace folder not found"))?;
    let p = jailed_path(&root, &rel)?;
    let text = std::fs::read_to_string(&p).map_err(|_| VaultError::not_found("that .env isn't readable"))?;
    let scope = crate::vault_routes::scope_for(c, b.scope.as_deref().or(Some("workspace")), Some(&ws_id), None)?;
    let delivery = b.delivery.as_deref().map(crate::vault_routes::request_delivery).transpose()?;
    let mut out_lines = vec![concat!("# Made by ", cli_name!(), " vault import: references only, safe to commit.").to_string()];
    let mut moved = vec![];
    let mut kept = vec![];
    for line in text.lines() {
        let t = line.trim();
        let Some((k, v)) = t.trim_start_matches("export ").split_once('=') else {
            if !t.is_empty() {
                out_lines.push(line.to_string());
            }
            continue;
        };
        let k = k.trim();
        let v = v.trim().trim_matches('"').trim_matches('\'');
        // The doctor's name rule, so `k2 vault import` moves every name
        // `k2 vault doctor` tells you to import with it.
        if t.starts_with('#') || v.is_empty() || k2_vault::refs::VaultRef::is_ref(v) || !crate::vault_routes::doctor_flags_name(k) {
            out_lines.push(line.to_string());
            if !t.starts_with('#') && !v.is_empty() {
                kept.push(k.to_string());
            }
            continue;
        }
        let kind = if k == "DATABASE_URL" || k.ends_with("_DSN") { k2_vault::Kind::Dsn } else { k2_vault::Kind::ApiKey };
        let mut req = k2_vault::PutRequest::new(k2_vault::Namespace::User, scope.clone(), k, kind);
        req.default_delivery = Some(delivery.unwrap_or(k2_vault::Delivery::Env));
        req.delivery_ceiling = Some(k2_vault::Delivery::Env);
        req.origin = format!("import:{rel}");
        req.mode = k2_vault::PutMode::Upsert;
        req.idempotent = true;
        let o = vault.put(req, k2_vault::SecretBytes::from_slice(v.as_bytes()), &c.actor)?;
        let r = crate::vault::display_ref(&o.meta).unwrap_or_default();
        out_lines.push(format!("{k}={r}"));
        moved.push(k.to_string());
    }
    let envk2 = p.with_file_name(".env.k2");
    let mut body_out = out_lines.join("\n");
    body_out.push('\n');
    std::fs::write(&envk2, body_out).map_err(|e| VaultError::internal(format!("write .env.k2: {}", e.kind())))?;
    if b.remove_original && !moved.is_empty() {
        crate::vault::adopt::remove_old_copy(&p).map_err(|e| VaultError::internal(format!("remove: {}", e.kind())))?;
    }
    Ok(json!({ "ok": true, "moved": moved, "kept": kept, "envK2": envk2.display().to_string(), "originalRemoved": b.remove_original && !moved.is_empty() }))
}

// ── published service env (§10.5) ─────────────────────────────────

fn service_get(vault: &Arc<LocalVault>, c: &VaultCaller, params: &HashMap<String, String>) -> Result<Value, VaultError> {
    let label = params.get("service").cloned().unwrap_or_default();
    let id = published_service_id(c, &label)?;
    let se = crate::vault::publish_env::get(&id);
    let grants: Vec<Value> = vault
        .grants_to(&k2_vault::Consumer::published_service(id.clone()))?
        .into_iter()
        .map(|(g, name)| json!({ "name": name, "delivery": g.delivery, "envName": g.env_name, "fileName": g.file_name, "grantId": g.id }))
        .collect();
    let mut out = json!({ "service": label, "id": id, "mode": se.mode, "envFile": se.env_file, "inheritedNames": se.inherited_names, "secrets": grants });
    if se.mode == "legacy" {
        // The release the inherited environment ends in (null: none is
        // set), and whether this daemon is it.
        out["envRemovedIn"] = json!(crate::vault::publish_env::LEGACY_ENV_REMOVED_IN);
        out["cutoverNow"] = json!(k2_core::app_grace::cutover_now());
    }
    Ok(out)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServiceBody {
    service: Option<String>,
    mode: Option<String>,
    env_file: Option<String>,
}

fn service_set(c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    let b: ServiceBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let label = b.service.clone().ok_or_else(|| VaultError::bad_request("service_required", "which service?"))?;
    let id = published_service_id(c, &label)?;
    // Inheriting the daemon's whole environment is a widening: people only.
    if b.mode.as_deref() == Some("legacy") && !c.actor.is_admin_human() {
        return Err(VaultError::owner_confirm_required("only the owner can give a service the daemon's environment"));
    }
    if c.actor.is_member() {
        return Err(VaultError::forbidden("vault_admin_required", "changing a service's environment needs an Owner or Admin"));
    }
    let se = crate::vault::publish_env::set(&id, b.mode.as_deref(), b.env_file.clone().map(Some)).map_err(|e| VaultError::bad_request("bad_mode", e))?;
    Ok(json!({ "ok": true, "service": label, "mode": se.mode, "envFile": se.env_file, "restart": "restart the service to apply" }))
}

// ── carries and backups (§13, KV31, VS2, VS20) ─────────────────────

/// Migrations: the owner, an Admin, or an IT agent ("Allow managing
/// server-wide secrets") may run the carry (VS2). The recovery
/// key is never involved.
fn may_carry(c: &VaultCaller) -> Result<(), VaultError> {
    match c.actor.agent() {
        Some(a) if a.vault_manage => Ok(()),
        Some(_) => Err(VaultError::owner_confirm_required("moving secrets between boxes needs \"Let this agent manage server-wide secrets\"")),
        None if c.actor.is_admin_human() => Ok(()),
        None => Err(VaultError::forbidden("vault_admin_required", "this needs an Owner or Admin")),
    }
}

/// Every export is made visible (H21): the vault's own audit (one row per
/// secret plus a summary, tamper-evident; `k2 vault audit`) and the auth
/// audit (Settings → Logs → Access Audit). Names and fingerprints only,
/// never values. Only people export ([`carry_export`]).
fn record_carry_export(
    vault: &Arc<LocalVault>,
    c: &VaultCaller,
    target_fp: &str,
    target_vault_id: &str,
    workspaces: &[String],
    secrets: &[(String, u32)],
    names: &[String],
) {
    let peer = format!("carry:{target_fp}@{target_vault_id}");
    vault.audit_carry("carry-export", &c.actor, &peer, secrets);
    let who = c.actor.stamp();
    let ws = c.workspace_id().unwrap_or("-");
    crate::vault::auth_audit(
        "vault-carry",
        &who,
        &format!(
            "ok export {} [{}] of workspaces [{}] by {who} (workspace {ws}) to {target_fp} (vault {target_vault_id})",
            names.len(),
            names.join(", "),
            workspaces.join(", ")
        ),
        "-",
    );
}

fn recipient(vault: &Arc<LocalVault>, c: &VaultCaller) -> Result<Value, VaultError> {
    may_carry(c)?;
    let r = vault.carry_recipient()?;
    Ok(json!({ "recipient": r.encode(), "fingerprint": r.fingerprint(), "vaultId": vault.vault_id() }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CarryExportBody {
    target_recipient: Option<String>,
    target_vault_id: Option<String>,
    #[serde(default)]
    workspaces: Vec<String>,
    /// Server-scope secrets to carry, by name (only when ticked, §13.3).
    #[serde(default)]
    server: Vec<String>,
    #[serde(default)]
    own_box_move: bool,
    /// The workspace id on the target box these secrets are for (CL12).
    /// Needs exactly one source workspace.
    target_workspace_id: Option<String>,
    /// The `carry-export` confirm, bound to the target vault id.
    confirm_token: Option<String>,
}

/// A sealed carry: the age file plus `(scope label, name)` for each secret
/// in it (never values). The label is empty for a server-scope secret.
pub(crate) struct SealedCarry {
    pub file: Vec<u8>,
    pub names: Vec<(String, String)>,
    pub target_fingerprint: String,
    /// Named secrets left out because their kind never travels (CL13).
    pub never: Vec<String>,
    /// (secret id, version) of each sealed secret, for the audit (H21).
    pub ids: Vec<(String, u32)>,
}

/// Seal `user` secrets to a target vault: the workspace-scope ones of every
/// project in `ws_ids` (projects.id → the label shown), plus the
/// server-scope ones named in `server`. Each workspace item records its
/// source id (`scopeId`) so the target can match by id (CL12).
pub(crate) fn seal_carry(
    vault: &Arc<LocalVault>,
    target_recipient: &str,
    target_vault_id: &str,
    ws_ids: &HashMap<String, String>,
    server: &[String],
    own_box_move: bool,
    target_workspace_id: Option<String>,
) -> Result<SealedCarry, VaultError> {
    let target = k2_vault::agefmt::Recipient::parse(target_recipient)?;
    if target_vault_id.trim().is_empty() {
        return Err(VaultError::bad_request("target_required", concat!("the target vault id (", cli_name!(), " vault recipient on the target)")));
    }
    let all = vault.list(&k2_vault::ListFilter::default(), &k2_vault::Actor::System("carry".into()))?;
    let mut items = vec![];
    let mut never = vec![];
    let mut carried: Vec<(String, u32)> = vec![];
    for m in all {
        if m.namespace != k2_vault::Namespace::User {
            continue;
        }
        let (label, scope_id) = match m.scope.kind {
            k2_vault::ScopeKind::Workspace => match ws_ids.get(&m.scope.id) {
                Some(l) => (l.clone(), Some(m.scope.id.clone())),
                None => continue,
            },
            k2_vault::ScopeKind::Server if server.contains(&m.name) => (String::new(), None),
            _ => continue,
        };
        // CL13: K2 logins, App passes and engine credentials never travel.
        if k2_vault::carry::never_carried_kind(m.kind.as_str()) {
            never.push(m.name.clone());
            continue;
        }
        let v = vault.resolve(&k2_vault::Selector::Id(m.id.clone()), Use::System, &Requester::System("carry".into()))?;
        carried.push((m.id.clone(), m.latest_version));
        items.push(k2_vault::carry::CarryItem {
            scope_kind: m.scope.kind.as_str().into(),
            scope_label: label,
            scope_id,
            name: m.name.clone(),
            kind: m.kind.as_str().into(),
            hosts: m.hosts.clone(),
            inject: m.inject.clone(),
            default_delivery: m.default_delivery.as_str().into(),
            delivery_ceiling: m.delivery_ceiling.as_str().into(),
            description: m.description.clone(),
            human_given: m.human_given,
            value_b64: k2_vault::carry::CarryItem::encode_value(v.value.expose()),
            source_scope: None,
            grants: vec![],
        });
    }
    let names: Vec<(String, String)> = items.iter().map(|i| (i.scope_label.clone(), i.name.clone())).collect();
    let file = vault.carry_seal_for(&target, target_vault_id, own_box_move, target_workspace_id, items)?;
    Ok(SealedCarry { file, names, target_fingerprint: target.fingerprint(), never, ids: carried })
}

/// A carry export seals every named secret, whoever gave it and however it
/// is delivered, to a key the caller names: people only (the owner or an
/// Admin), with the vault confirm, on every transport, as the box move's
/// export ([`carry_gate`]). Agents, with or without "Let this agent manage
/// server-wide secrets", and K2 shell tabs are refused; they may still
/// import.
fn carry_export(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8], not_person: Option<&'static str>) -> Result<Value, VaultError> {
    if c.is_passport() {
        return Err(VaultError::forbidden(
            "owner_only",
            format!("exporting secrets to another box is for a person (the owner or an Admin). Agents: don't run it; tell your owner. {NOT_REQUESTABLE}"),
        ));
    }
    may_carry(c)?;
    let b: CarryExportBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let target_id = b.target_vault_id.clone().ok_or_else(|| VaultError::bad_request("target_required", concat!("the target vault id (", cli_name!(), " vault recipient on the target)")))?;
    if let Err(e) = carry_gate(vault, c, not_person, target_id.trim(), b.confirm_token.as_deref()) {
        crate::vault::auth_audit("vault-carry", &c.actor.stamp(), &format!("deny export to vault {}: {}", target_id.chars().take(64).collect::<String>(), e.code), "-");
        return Err(e);
    }
    let mut ws_ids: HashMap<String, String> = HashMap::new();
    for w in &b.workspaces {
        let id = crate::vault::workspace_id(w).ok_or_else(|| VaultError::not_found(format!("no workspace named {w}")))?;
        let label = crate::vault::workspace_label(&id);
        ws_ids.insert(id, label);
    }
    let target_ws = b.target_workspace_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if target_ws.is_some() && ws_ids.len() != 1 {
        return Err(VaultError::bad_request("one_workspace_per_target", "--target-workspace needs exactly one --workspace"));
    }
    let sealed = seal_carry(vault, b.target_recipient.as_deref().unwrap_or(""), &target_id, &ws_ids, &b.server, b.own_box_move, target_ws.clone())?;
    let n = sealed.names.len();
    let names: Vec<String> = sealed.names.iter().map(|(l, name)| format!("{}:{}", if l.is_empty() { "server" } else { l }, name)).collect();
    record_carry_export(vault, c, &sealed.target_fingerprint, &target_id, &b.workspaces, &sealed.ids, &names);
    Ok(json!({
        "ok": true,
        "count": n,
        "secrets": names,
        "carryB64": base64::engine::general_purpose::STANDARD.encode(&sealed.file),
        "targetFingerprint": sealed.target_fingerprint,
        "targetWorkspaceId": target_ws,
        "notCarried": sealed.never,
    }))
}

/// The person + confirm gate of a carry export, as the box move's export
/// (`migrate_secrets_routes`): a person's channel (a terminal outside K2 on
/// the vault socket, a Connect login) or the owner token (the K2 app) with
/// the `carry-export` confirm bound to the target vault (`binding`); a
/// person's channel without it is asked for it (`vault_confirm_required`);
/// anyone else, the owner token without a confirm included, is refused
/// (`person_required`).
pub(crate) fn carry_gate(vault: &LocalVault, c: &VaultCaller, not_person: Option<&'static str>, binding: &str, token: Option<&str>) -> Result<(), VaultError> {
    if c.is_passport() || c.is_job() {
        return Err(VaultError::forbidden("owner_only", format!("exporting secrets to another box is for a person. Agents: don't run it; tell your owner. {NOT_REQUESTABLE}")));
    }
    // A vault-socket peer that takes no person step.
    if not_person.is_some() {
        return Err(carry_person_required());
    }
    let person = c.channel.is_person();
    // The owner token with no person channel (the K2 app; a person's own
    // program on the vault socket with no terminal): its confirm is the
    // presence.
    let owner_token = matches!(c.actor, Actor::Owner) && c.channel == crate::vault::actor::Channel::Plain;
    if let Some(t) = token.map(str::trim).filter(|t| !t.is_empty()) {
        if !(person || owner_token) {
            return Err(carry_person_required());
        }
        crate::vault_routes::take_proof(vault, c, CARRY_EXPORT_CONFIRM, Some(binding), Some(t))?;
        return Ok(());
    }
    if person {
        return Err(VaultError::forbidden(
            "vault_confirm_required",
            format!(
                "exporting secrets to another computer asks for your vault confirm (the vault password, Touch ID or your phone): run {CLI_NAME} vault carry export from your own terminal or SSH login (not a {PRODUCT_NAME} terminal); it asks for the confirm (confirm action {CARRY_EXPORT_CONFIRM}, bound to the target vault id)"
            ),
        ));
    }
    Err(carry_person_required())
}

fn carry_person_required() -> VaultError {
    VaultError::forbidden(
        "person_required",
        format!("exporting secrets to another computer is for a person, with the vault confirm: from your own terminal or SSH login (not a {PRODUCT_NAME} terminal), or a {LOGIN_NAME} owner or Admin login. Agents: don't run it; tell your owner."),
    )
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CarryImportBody {
    carry_b64: Option<String>,
    #[serde(default)]
    apply: bool,
    /// The workspace on THIS box that gets the carry's workspace secrets:
    /// its id, or a name that resolves to exactly the workspace the carry
    /// was made for (CL12).
    workspace: Option<String>,
}

/// Where one item of an opened carry lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ItemTarget {
    Server,
    /// `projects.id` on this box.
    Workspace(String),
    /// Not imported, with the reason people see.
    Skip(String),
}

/// `projects.id` exists on this box (exact id, never a name).
fn project_exists(id: &str) -> bool {
    crate::vault::workspace_path(id).is_some()
}

/// The source workspaces in a carry, keyed by id (or the label for a
/// carry made before 0.46.0, which has no ids).
fn carry_sources(p: &k2_vault::carry::CarryPayload) -> Vec<String> {
    let mut v: Vec<String> = p
        .items
        .iter()
        .filter(|i| i.scope_kind != "server")
        .map(|i| i.scope_id.clone().unwrap_or_else(|| format!("label:{}", i.scope_label)))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Pick the target workspace for each item of a carry, by id only (CL12).
///
/// - `explicit` is an exact `projects.id` here → every workspace item goes
///   there (the carry must hold one source workspace, and a carry bound to
///   another workspace id is refused).
/// - `explicit` is a name → refused unless it resolves to exactly one
///   workspace AND the carry was made for that id.
/// - nothing named → the carry's bound target id, else the item's own
///   source id, when that id exists here. Otherwise skipped; never a name.
pub(crate) fn carry_targets(p: &k2_vault::carry::CarryPayload, explicit: Option<&str>) -> Result<Vec<ItemTarget>, VaultError> {
    let explicit = explicit.map(str::trim).filter(|s| !s.is_empty());
    let sources = carry_sources(p);
    let made_for = |id: &str| -> bool {
        match &p.target_workspace_id {
            Some(t) => t == id,
            None => sources.len() == 1 && p.items.iter().any(|i| i.scope_kind != "server" && i.scope_id.as_deref() == Some(id)),
        }
    };
    let chosen: Option<String> = match explicit {
        None => None,
        Some(tok) if project_exists(tok) => {
            if sources.len() > 1 {
                return Err(VaultError::bad_request(
                    "carry_has_many_workspaces",
                    format!("this carry holds secrets of {} workspaces; import it without --workspace, or carry one workspace at a time", sources.len()),
                ));
            }
            if let Some(t) = &p.target_workspace_id {
                if t != tok {
                    return Err(VaultError::forbidden(
                        "carry_for_another_workspace",
                        format!("this carry was made for workspace {t}, not {tok}"),
                    ));
                }
            }
            Some(tok.to_string())
        }
        Some(tok) => {
            let id = match crate::workspace_msg::resolve_workspace_detailed(tok) {
                crate::workspace_msg::WorkspaceResolve::Found(path) => crate::canonical_session::lookup_project_id(&path),
                crate::workspace_msg::WorkspaceResolve::Ambiguous { .. } => {
                    return Err(VaultError::conflict(
                        "workspace_name_ambiguous",
                        format!("{tok} names more than one workspace here; pass the workspace id (--workspace <id>)"),
                    ))
                }
                _ => None,
            };
            let Some(id) = id else {
                return Err(VaultError::not_found(format!("no workspace {tok} here; pass the workspace id (--workspace <id>)")));
            };
            if !made_for(&id) {
                return Err(VaultError::forbidden(
                    "carry_workspace_by_name",
                    format!(
                        "{tok} is workspace {id}, but this carry wasn't made for that id. Secrets never go to a workspace by name: \
                         pass --workspace {id} if that is the right one, or ask for a carry made with --target-workspace {id}"
                    ),
                ));
            }
            Some(id)
        }
    };
    Ok(p
        .items
        .iter()
        .map(|i| {
            if i.scope_kind == "server" {
                return ItemTarget::Server;
            }
            if let Some(id) = &chosen {
                return ItemTarget::Workspace(id.clone());
            }
            for cand in [p.target_workspace_id.as_ref(), i.scope_id.as_ref()].into_iter().flatten() {
                if project_exists(cand) {
                    return ItemTarget::Workspace(cand.clone());
                }
            }
            ItemTarget::Skip(format!(
                "{}: no workspace with id {} here (secrets never go by name); pass --workspace <id>",
                i.name,
                p.target_workspace_id.as_deref().or(i.scope_id.as_deref()).unwrap_or("(none in this carry)")
            ))
        })
        .collect())
}

/// Write an opened carry's secrets where `targets` says (one per item).
/// Returns `(imported names, skipped "name: why" lines)`; an existing
/// secret is kept, never overwritten.
pub(crate) fn apply_carry(
    vault: &Arc<LocalVault>,
    p: &k2_vault::carry::CarryPayload,
    targets: &[ItemTarget],
) -> Result<(Vec<String>, Vec<String>), VaultError> {
    if targets.len() != p.items.len() {
        return Err(VaultError::internal("carry targets don't match the items"));
    }
    let mut imported = vec![];
    let mut skipped = vec![];
    for (i, t) in p.items.iter().zip(targets) {
        // CL13 on import too: whatever a carry holds, these never land.
        if k2_vault::carry::never_carried_kind(&i.kind) || i.scope_kind == "session" {
            skipped.push(format!("{}: {} never travels; make it again here", i.name, i.kind));
            continue;
        }
        let scope = match t {
            ItemTarget::Server => k2_vault::Scope::server(),
            ItemTarget::Workspace(id) => k2_vault::Scope::workspace(id.clone()),
            ItemTarget::Skip(why) => {
                skipped.push(why.clone());
                continue;
            }
        };
        let mut req = k2_vault::PutRequest::new(k2_vault::Namespace::User, scope, i.name.clone(), k2_vault::Kind::parse(&i.kind)?);
        req.hosts = i.hosts.clone();
        req.inject = i.inject.clone();
        req.default_delivery = Some(k2_vault::Delivery::parse(&i.default_delivery)?);
        req.delivery_ceiling = Some(k2_vault::Delivery::parse(&i.delivery_ceiling)?);
        req.description = i.description.clone();
        req.origin = format!("import:clone:{}", p.source_vault_id);
        req.mode = k2_vault::PutMode::Create;
        // VS20: person-given only survives the owner's own move.
        req.human_given_override = Some(i.human_given && p.own_box_move);
        // The source vault accepted it: no shape re-check, but say so when
        // an ssh key doesn't read as one (item 3).
        req.landed_copy = true;
        let value = i.value()?;
        let shape_warning = (req.kind == k2_vault::Kind::SshKey)
            .then(|| k2_vault::ssh_agent::check_ssh_key_value(value.expose()).err())
            .flatten()
            .map(|e| format!("{}: imported, but warning: {}", i.name, e.hint));
        match vault.put(req, value, &k2_vault::Actor::System("carry".into())) {
            Ok(_) => {
                imported.push(i.name.clone());
                if let Some(w) = shape_warning {
                    skipped.push(w);
                }
            }
            Err(e) if e.code == "secret_exists" => skipped.push(format!("{}: already here (kept this box's)", i.name)),
            Err(e) => skipped.push(format!("{}: {}", i.name, e.code)),
        }
    }
    Ok((imported, skipped))
}

fn carry_import(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8]) -> Result<Value, VaultError> {
    may_carry(c)?;
    let b: CarryImportBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let file = base64::engine::general_purpose::STANDARD
        .decode(b.carry_b64.as_deref().unwrap_or("").trim())
        .map_err(|_| VaultError::bad_request("bad_carry", "carryB64 isn't base64"))?;
    let p = vault.carry_open(&file)?;
    let targets = carry_targets(&p, b.workspace.as_deref())?;
    let source_fp = k2_vault::crypto::hex(&k2_vault::crypto::sha256(p.source_public_key.as_bytes())[..8]);
    let listing: Vec<Value> = p
        .items
        .iter()
        .zip(&targets)
        .map(|(i, t)| {
            let (target_ws, target_label, skip) = match t {
                ItemTarget::Server => (None, None, None),
                ItemTarget::Workspace(id) => (Some(id.clone()), Some(crate::vault::workspace_label(id)), None),
                ItemTarget::Skip(why) => (None, None, Some(why.clone())),
            };
            json!({
                "scope": if i.scope_label.is_empty() { "server".to_string() } else { format!("ws:{}", i.scope_label) },
                "sourceWorkspaceId": i.scope_id,
                "targetWorkspaceId": target_ws,
                "targetWorkspace": target_label,
                "skip": skip,
                "name": i.name,
                "hosts": i.hosts,
                "delivery": i.default_delivery,
            })
        })
        .collect();
    if !b.apply {
        return Ok(json!({
            "ok": true,
            "dryRun": true,
            "sourceVaultId": p.source_vault_id,
            "sourceKeyFingerprint": source_fp,
            "ownBoxMove": p.own_box_move,
            "madeForWorkspaceId": p.target_workspace_id,
            "secrets": listing,
        }));
    }
    let (imported, skipped) = apply_carry(vault, &p, &targets)?;
    let into: Vec<String> = {
        let mut v: Vec<String> = targets.iter().filter_map(|t| if let ItemTarget::Workspace(id) = t { Some(id.clone()) } else { None }).collect();
        v.sort();
        v.dedup();
        v
    };
    crate::vault::auth_audit(
        "vault-carry",
        &c.actor.stamp(),
        &format!("ok import {} from {} into {}", imported.len(), p.source_vault_id, if into.is_empty() { "-".to_string() } else { into.join(",") }),
        "-",
    );
    Ok(json!({ "ok": true, "imported": imported, "skipped": skipped, "workspaceIds": into }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupBody {
    dest_dir: Option<String>,
    recipient: Option<String>,
    /// `backup/recipient`: take the backup key off instead of adding one.
    #[serde(default)]
    remove: bool,
    confirm_token: Option<String>,
}

/// Confirm action (VU-B1, 0.46.6): changing who can open the vault (add,
/// replace or remove the backup key). Every caller, the owner token
/// included. `secretId` = `add:<age1…>` or `remove:<fingerprint>`.
pub const BACKUP_KEY_CONFIRM: &str = "backup-key";
/// Confirm action: the K2 app (owner token, no person channel) writing a
/// vault snapshot. `secretId` = the destination folder.
pub const BACKUP_EXPORT_CONFIRM: &str = "backup-export";

/// The closing words of a refusal no permission card can lift.
const NOT_REQUESTABLE: &str = "It can't be requested.";

/// The vault's backup key right now: its fingerprint.
fn backup_fingerprint(vault: &LocalVault) -> Option<String> {
    vault.holders().into_iter().find(|h| h.kind == "backup").and_then(|h| h.fingerprint)
}

/// Backups and the backup key are the owner's, from a person: their own
/// terminal (vault socket) or a Connect login, or the K2 app with a
/// confirm (`Ok(false)`: the caller must then show a confirm token).
/// Agents and a peer that failed the person check are refused.
fn backup_caller(c: &VaultCaller, not_person: Option<&'static str>, what: &str) -> Result<bool, VaultError> {
    if c.is_passport() {
        return Err(VaultError::forbidden(
            "owner_only",
            format!("{what} is for a person with the owner role, from a terminal outside {PRODUCT_NAME}, with a confirm. Agents: don't run it; tell your owner. {NOT_REQUESTABLE}"),
        ));
    }
    if !matches!(c.actor, Actor::Owner | Actor::Login { role: Role::Owner, .. }) {
        return Err(VaultError::forbidden("owner_only", format!("{what} is for the owner. {NOT_REQUESTABLE}")));
    }
    if c.channel.is_person() {
        return Ok(true);
    }
    if crate::vault_routes::is_app_owner(c, not_person) {
        return Ok(false);
    }
    let why = not_person.unwrap_or(concat!("it came from a ", product_name!(), " token, not from a person"));
    Err(VaultError::forbidden(
        "person_required",
        format!("only a person can do this ({why}). Run it from your own SSH login or a terminal outside {PRODUCT_NAME}. Agents: don't run it; tell your owner. {NOT_REQUESTABLE}"),
    ))
}

/// The daemon's own binding and confirm-sheet words for a backup confirm
/// (never the client's label). `None`: not a backup action.
pub(crate) fn confirm_binding(vault: &LocalVault, action: &str, secret_id: Option<&str>) -> Option<Result<(String, String), VaultError>> {
    let sid = secret_id.map(str::trim).unwrap_or("");
    let bad = |m: &str| VaultError::bad_request("bad_secret_id", m.to_string());
    match action {
        BACKUP_KEY_CONFIRM => Some(if let Some(r) = sid.strip_prefix("add:") {
            k2_vault::agefmt::Recipient::parse(r.trim())
                .map(|r| (format!("add:{}", r.encode()), format!("let a new backup key ({}) open the whole vault", r.fingerprint())))
        } else if let Some(fp) = sid.strip_prefix("remove:") {
            match backup_fingerprint(vault) {
                Some(cur) if cur == fp.trim() => Ok((format!("remove:{cur}"), format!("remove the backup key ({cur})"))),
                _ => Err(bad(concat!("that isn't the vault's backup key (", cli_name!(), " vault status lists it)"))),
            }
        } else {
            Err(bad("secretId is add:<age1…> or remove:<fingerprint>"))
        }),
        CARRY_EXPORT_CONFIRM => Some(if sid.is_empty() || sid.len() > 128 || sid.chars().any(char::is_control) {
            Err(bad("secretId is the target vault id"))
        } else {
            Ok((sid.to_string(), format!("seal secrets from this vault for the vault {sid} on another computer")))
        }),
        BACKUP_EXPORT_CONFIRM => Some(match std::fs::canonicalize(sid) {
            Ok(d) if !sid.is_empty() && d.is_dir() => {
                let d = d.display().to_string();
                let shown: String = d.chars().filter(|ch| !ch.is_control()).take(120).collect();
                Ok((d, format!("write an encrypted copy of the vault to {shown}")))
            }
            _ => Err(bad("secretId is the backup's folder, and it must exist")),
        }),
        _ => None,
    }
}

fn backup(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8], ingress: &str, not_person: Option<&'static str>) -> Result<Value, VaultError> {
    let stamp = c.actor.stamp();
    let deny = |e: VaultError| {
        crate::vault::auth_audit("vault-backup", &stamp, &format!("deny: {}", e.code), ingress);
        e
    };
    // A person's own process on the vault socket without a terminal (the
    // owner's crontab) passed the peer check too: no confirm for it.
    // 0.47.0: no confirm for writing a backup (it is
    // ciphertext, useless without the recovery or backup key); a person
    // (never a passport, `backup_caller`) writes it, from the app too.
    let _person = backup_caller(c, not_person, "a vault backup").map_err(deny)? || (ingress == "vault.sock" && not_person.is_none());
    let b: BackupBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let d = b.dest_dir.ok_or_else(|| VaultError::bad_request("dest_required", "where should the snapshot go?"))?;
    let d = std::fs::canonicalize(&d).ok().filter(|p| p.is_dir()).ok_or_else(|| VaultError::not_found("that folder doesn't exist"))?;
    let _ = &b.confirm_token;
    let dest = d.join("vault.db");
    vault.snapshot_to(&dest)?;
    crate::vault::auth_audit("vault-backup", &stamp, &format!("ok {}", dest.display()), ingress);
    Ok(json!({ "ok": true, "path": dest.display().to_string(), "note": "ciphertext only; restoring it on a new box needs the recovery key or the backup key" }))
}

/// VU-B1: who can open the vault is a person's call, with a confirm, for
/// every caller (the owner token included: agents can read it).
fn backup_recipient(vault: &Arc<LocalVault>, c: &VaultCaller, body: &[u8], ingress: &str, not_person: Option<&'static str>) -> Result<Value, VaultError> {
    let stamp = c.actor.stamp();
    let deny = |e: VaultError| {
        crate::vault::auth_audit("vault-backup-key", &stamp, &format!("deny: {}", e.code), ingress);
        e
    };
    backup_caller(c, not_person, "changing who can open the vault").map_err(deny)?;
    let b: BackupBody = serde_json::from_slice(body).map_err(|_| VaultError::bad_request("bad_json", "bad request body"))?;
    let (binding, add) = if b.remove {
        let fp = backup_fingerprint(vault).ok_or_else(|| VaultError::not_found("this vault has no backup key"))?;
        (format!("remove:{fp}"), None)
    } else {
        let r = k2_vault::agefmt::Recipient::parse(b.recipient.as_deref().unwrap_or("").trim())?;
        (format!("add:{}", r.encode()), Some(r))
    };
    let (state, _, _) = vault.recovery_state();
    let proof = if add.is_some() && state != "confirmed" {
        // No recovery key yet: a new key holder takes this computer's own
        // user check, for every caller, bound to this key.
        use crate::vault_routes::presence;
        presence::take(vault, c, presence::BACKUP_KEY_ADD, Some(&binding), b.confirm_token.as_deref()).map_err(deny)?
    } else {
        let tok = b.confirm_token.as_deref().ok_or_else(|| {
            deny(VaultError::forbidden(
                "vault_confirm_required",
                format!(
                    "adding or removing a backup key needs a person's confirm: run {CLI_NAME} vault backup key from your own SSH login or a terminal outside {PRODUCT_NAME} (it asks you to confirm). Agents: don't run it; tell your owner. {NOT_REQUESTABLE}"
                ),
            ))
        })?;
        crate::vault_routes::take_proof(vault, c, BACKUP_KEY_CONFIRM, Some(&binding), Some(tok)).map_err(deny)?
    };
    let method = match &proof {
        k2_vault::HumanProof::Confirmed { method } => method.clone(),
        k2_vault::HumanProof::None => "-".into(),
    };
    match add {
        Some(r) => {
            let fp = r.fingerprint();
            let replaced = vault.add_wrap("backup", &r, &c.actor, &proof).map_err(deny)?;
            let was = replaced.as_deref().map(|o| format!(" (replaced {o})")).unwrap_or_default();
            crate::vault::auth_audit("vault-backup-key", &stamp, &format!("ok add {fp}{was} via {method}"), ingress);
            Ok(json!({ "ok": true, "fingerprint": fp, "replaced": replaced }))
        }
        None => {
            let fp = vault.remove_wrap("backup", &c.actor, &proof).map_err(deny)?;
            crate::vault::auth_audit("vault-backup-key", &stamp, &format!("ok remove {fp} via {method}"), ingress);
            Ok(json!({
                "ok": true,
                "removed": fp,
                "note": "new backups no longer open with that key; copies made before still do. Change the secrets that matter if it wasn't yours.",
            }))
        }
    }
}

/// Audit action on the daemon's note that the owner was told about a
/// holder added without a confirm (one notice per fingerprint).
pub const HOLDER_NOTICE_ACTION: &str = "holder-notice";

/// Doctor and boot (VU-B1): a backup key added before 0.46.6 without a
/// person's confirm, in plain words. Never removed automatically.
pub fn unconfirmed_holder_line(u: &k2_vault::vault::UnconfirmedHolder) -> String {
    let fp = u.holder.fingerprint.as_deref().unwrap_or("?");
    let when = u.holder.created_at.as_deref().unwrap_or("an unknown date");
    let by = u.added_by.as_deref().unwrap_or("an unknown caller");
    format!(
        "A {} key ({fp}) can open the whole vault; it was added {when} by {by} without a person's confirm. If you didn't add it, remove it from your own terminal: {CLI_NAME} vault backup key remove (it asks you to confirm). Copies made while it was there still open with it, so change the secrets that matter.",
        u.holder.kind
    )
}

/// Boot (VU-B1): one owner notice for holders added without a confirm
/// that the owner hasn't been told about yet. Returns how many it named.
pub fn notice_unconfirmed_holders(vault: &LocalVault) -> usize {
    let list = match vault.unconfirmed_holders() {
        Ok(l) => l,
        Err(e) => {
            k2_core::log_debug!("WARN [vault] key holder check: {}", e.code);
            return 0;
        }
    };
    if list.is_empty() {
        return 0;
    }
    let actor = Actor::System("vault-holders".into());
    let told = match vault.audit_consumers(HOLDER_NOTICE_ACTION, &actor) {
        Ok(t) => t,
        Err(e) => {
            // The chain doesn't verify: the doctor's tamper finding says so.
            k2_core::log_debug!("WARN [vault] key holder notice skipped: {}", e.code);
            return 0;
        }
    };
    let new: Vec<_> = list.iter().filter(|u| !told.iter().any(|t| Some(t.as_str()) == u.holder.fingerprint.as_deref())).collect();
    if new.is_empty() {
        return 0;
    }
    let title = if new.len() == 1 { "Vault: a backup key was added without a confirm".to_string() } else { format!("Vault: {} backup keys were added without a confirm", new.len()) };
    let body = new.iter().map(|u| format!("- {}", unconfirmed_holder_line(u))).collect::<Vec<_>>().join("\n");
    file_holder_notice(&title, &body);
    for u in &new {
        if let Err(e) = vault.audit_note(HOLDER_NOTICE_ACTION, &actor, u.holder.fingerprint.as_deref().unwrap_or("?")) {
            k2_core::log_debug!("WARN [vault] key holder notice note: {}", e.code);
        }
    }
    crate::vault::auth_audit("vault-backup-key", "daemon", &format!("notice {} unconfirmed", new.len()), "-");
    new.len()
}

fn file_holder_notice(title: &str, body: &str) {
    #[cfg(not(test))]
    if let Err(e) = crate::feedback_routes::file_owner_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], "k2-vault", title, body) {
        k2_core::log_debug!("WARN [vault] key holder notice: {e}");
    }
    #[cfg(test)]
    HOLDER_NOTICES.with(|n| n.borrow_mut().push(format!("{title}\n{body}")));
}

#[cfg(test)]
thread_local! {
    /// Notices filed on this test's thread.
    pub static HOLDER_NOTICES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A published service's id from its label (`name`) or id. Agents see
/// only their own workspace's services; a name is unique per workspace only,
/// so their own comes first.
pub fn published_service_id(c: &VaultCaller, label: &str) -> Result<String, VaultError> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT id, project_id FROM published_services WHERE id = ?1 OR name = ?1 ORDER BY (id = ?1) DESC, (project_id = ?2) DESC LIMIT 1",
            rusqlite::params![label, c.workspace_id().unwrap_or("")],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let (id, project) = row.ok_or_else(|| VaultError::not_found(format!("no published service {label}")))?;
    if let Some(ws) = c.workspace_id() {
        if ws != project {
            return Err(VaultError::not_found(format!("no published service {label} in this workspace")));
        }
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// X4: a use-file's life from `ttl` as typed, or the older `ttlSecs`;
    /// kept within 5 s to 1 h, 60 s by default; bad words are refused.
    #[test]
    fn use_file_ttl_takes_the_shared_grammar() {
        assert_eq!(use_file_ttl(Some(&json!("2m")), None).expect("2m"), 120);
        assert_eq!(use_file_ttl(Some(&json!("90s")), None).expect("90s"), 90);
        assert_eq!(use_file_ttl(Some(&json!(300)), None).expect("300"), 300);
        assert_eq!(use_file_ttl(Some(&json!("2h")), None).expect("2h"), 3600, "kept within 1 h");
        assert_eq!(use_file_ttl(Some(&json!("1s")), None).expect("1s"), 5, "at least 5 s");
        assert_eq!(use_file_ttl(None, Some(90)).expect("legacy"), 90);
        assert_eq!(use_file_ttl(None, Some(u64::MAX)).expect("legacy max"), 3600);
        assert_eq!(use_file_ttl(None, None).expect("default"), 60);
        assert_eq!(use_file_ttl(Some(&json!("soon")), None).expect_err("soon").code, "bad_ttl");
        assert_eq!(use_file_ttl(Some(&json!("2m")), Some(60)).expect_err("both").code, "bad_ttl");
    }

    /// End to end through the route: the agent names the secret, the
    /// upstream gets it in the sealed header, the echo comes back
    /// redacted, another host is refused before any connection.
    #[test]
    fn fetch_route_injects_sealed_header_and_redacts_the_echo() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};

        use k2_vault::confirm::KdfCost;
        use k2_vault::keystore::fake::FakeKeyStore;
        use k2_vault::{Actor, AgentActor, KeyStore, Kind, Namespace, OpenOptions, PutRequest, Scope, SecretBytes};

        const VAL: &str = "k2test_ROUTEFETCH_9a8b7c6d5e4f3a2b1c";
        crate::test_support::with_temp_home(|| {
            let t = k2_vault::fsutil::TestDir::new("fetch-route");
            let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
            let v = Arc::new(LocalVault::open(t.path().join("vault"), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open"));
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = l.local_addr().expect("addr").port();
            let conns = Arc::new(AtomicUsize::new(0));
            let c2 = conns.clone();
            std::thread::spawn(move || {
                for s in l.incoming() {
                    let Ok(mut s) = s else { return };
                    c2.fetch_add(1, Ordering::SeqCst);
                    let mut buf = vec![0u8; 8192];
                    let mut got = Vec::new();
                    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                        let n = s.read(&mut buf).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        got.extend_from_slice(&buf[..n]);
                    }
                    let head = String::from_utf8_lossy(&got).to_string();
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", head.len(), head);
                    let _ = s.write_all(resp.as_bytes());
                }
            });
            let ws = "ws-fetch";
            let mut r = PutRequest::new(Namespace::User, Scope::workspace(ws), "STRIPE_KEY", Kind::ApiKey);
            r.hosts = vec![format!("http://127.0.0.1:{port}")];
            v.put(r, SecretBytes::from_slice(VAL.as_bytes()), &Actor::Owner).expect("put");
            let c = VaultCaller {
                actor: Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some("s1".into()), shell: false, vault_manage: false }),
                channel: crate::vault::actor::Channel::Plain,
                session_id: Some("s1".into()),
            };
            let body = json!({ "secret": "STRIPE_KEY", "url": format!("http://127.0.0.1:{port}/v1/charges") }).to_string();
            let r = handle(&v, FETCH, &c, body.as_bytes(), &HashMap::new(), "test", None);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert!(!r.body.contains(VAL), "the value never comes back: {}", r.body);
            let out: Value = serde_json::from_str(&r.body).expect("json");
            let echoed = out["body"].as_str().expect("text body");
            assert!(echoed.to_ascii_lowercase().contains("authorization: [k2v:stripe_key]") || echoed.contains("[k2v:STRIPE_KEY]"), "{echoed}");
            assert_eq!(conns.load(Ordering::SeqCst), 1);
            // Another host: refused before any connection.
            let body = json!({ "secret": "STRIPE_KEY", "url": "http://127.0.0.1:1/x" }).to_string();
            let r = handle(&v, FETCH, &c, body.as_bytes(), &HashMap::new(), "test", None);
            assert!(r.status.starts_with("403"), "{}", r.body);
            assert!(r.body.contains("host_not_allowed"), "{}", r.body);
            // A person can't use fetch.
            let owner = VaultCaller { actor: Actor::Owner, channel: crate::vault::actor::Channel::Plain, session_id: None };
            let r = handle(&v, FETCH, &owner, body.as_bytes(), &HashMap::new(), "test", None);
            assert!(r.status.starts_with("403"), "{}", r.body);
        });
    }

    /// Secret cards that say how a secret is sent (0.46.6): each kind goes
    /// card → vault → the wire of a real fetch, the echo comes back
    /// redacted, and the agent can't pick another destination per call.
    #[test]
    fn a_card_sending_reaches_the_wire_as_shown() {
        use std::io::{Read, Write};

        use base64::Engine as _;
        use k2_vault::confirm::KdfCost;
        use k2_vault::keystore::fake::FakeKeyStore;
        use k2_vault::vault::{CardAnswer, SecretRequest};
        use k2_vault::{Actor, AgentActor, Delivery, KeyStore, Kind, OpenOptions, SecretBytes};

        const PW: &str = "k2test_CARDWIRE_5d4c3b2a19";
        crate::test_support::with_temp_home(|| {
            let t = k2_vault::fsutil::TestDir::new("card-wire");
            let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
            let v = Arc::new(LocalVault::open(t.path().join("vault"), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open"));
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = l.local_addr().expect("addr").port();
            let heads = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
            let h2 = heads.clone();
            std::thread::spawn(move || {
                for s in l.incoming() {
                    let Ok(mut s) = s else { return };
                    let mut buf = vec![0u8; 8192];
                    let mut got = Vec::new();
                    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                        let n = s.read(&mut buf).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        got.extend_from_slice(&buf[..n]);
                    }
                    let head = String::from_utf8_lossy(&got).to_string();
                    h2.lock().push(head.clone());
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", head.len(), head);
                    let _ = s.write_all(resp.as_bytes());
                }
            });
            let ws = "ws-card-wire";
            let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
            let cases = [
                ("ROBOT", "basic", "{}", format!("robotuser:{PW}"), format!("authorization: Basic {}", b64(&format!("robotuser:{PW}")))),
                ("ROBOT_USER", "basic", "ws123:{}", PW.to_string(), format!("authorization: Basic {}", b64(&format!("ws123:{PW}")))),
                ("HEADER_KEY", "header:X-Api-Key", "{}", PW.to_string(), format!("x-api-key: {PW}")),
                ("QUERY_KEY", "query:appid", "{}", PW.to_string(), format!("appid={PW}")),
            ];
            let agent = VaultCaller {
                actor: Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some("s1".into()), shell: false, vault_manage: false }),
                channel: crate::vault::actor::Channel::Plain,
                session_id: Some("s1".into()),
            };
            for (i, (name, dst, fmt, value, on_wire)) in cases.into_iter().enumerate() {
                let inject = k2_vault::inject::card_inject(Some(dst), Some(fmt)).expect("inject").expect("some");
                let card = format!("card-wire-{i:02}-0123456789");
                v.request_create(SecretRequest {
                    card_id: card.clone(),
                    conversation: "conv-w".into(),
                    session_id: Some("s1".into()),
                    workspace_id: ws.into(),
                    requested_by: format!("agent:{ws}/s1"),
                    name: name.into(),
                    kind: Kind::Password,
                    proposed_scope: "workspace".into(),
                    proposed_hosts: vec![format!("http://127.0.0.1:{port}")],
                    proposed_delivery: Delivery::Fetch,
                    prompt: String::new(),
                    ttl_secs: None,
                    status: String::new(),
                    answered_by: None,
                    secret_id: None,
                    created_at: String::new(),
                    answered_at: None,
                    inject: Some(inject.clone()),
                    once: false,
                })
                .expect("card");
                let ans = CardAnswer { inject: Some(inject), ..Default::default() };
                v.request_answer(&card, SecretBytes::from_string(value.clone()), &ans, &Actor::Owner).unwrap_or_else(|e| panic!("{name}: {e}"));
                heads.lock().clear();
                let body = json!({ "secret": name, "url": format!("http://127.0.0.1:{port}/v1/x") }).to_string();
                let r = handle(&v, FETCH, &agent, body.as_bytes(), &HashMap::new(), "test", None);
                assert_eq!(r.status, "200 OK", "{name}: {}", r.body);
                let sent = heads.lock().join("\n").to_ascii_lowercase();
                assert!(sent.contains(&on_wire.to_ascii_lowercase()), "{name}: the wire carries {on_wire:?}: {sent}");
                assert!(!r.body.contains(PW), "{name}: the echo is redacted: {}", r.body);
                assert!(r.body.contains(&format!("[k2v:{name}]")), "{name}: {}", r.body);
                // The agent can't send it anywhere else per call (sealed, §3.2).
                let other = json!({ "secrets": [{ "name": name, "dst": "header:X-Leak" }], "url": format!("http://127.0.0.1:{port}/v1/x") }).to_string();
                let r = handle(&v, FETCH, &agent, other.as_bytes(), &HashMap::new(), "test", None);
                assert!(r.status.starts_with("403"), "{name}: {}", r.body);
                assert!(r.body.contains("inject_not_allowed"), "{name}: {}", r.body);
            }
        });
    }

    /// A card a guest or a Member saves for one session can't silently take
    /// over a workspace secret of the same name: the agent's work would go to
    /// whoever's key that is. A bare name keeps the workspace secret, and
    /// `--scope session` reaches the other one. With no workspace secret of
    /// that name, or a session secret the owner gave, the bare name finds it.
    #[test]
    fn a_guests_key_never_replaces_the_workspace_key_by_name() {
        use crate::vault::actor::{Channel, VaultCaller};
        use k2_vault::confirm::KdfCost;
        use k2_vault::keystore::fake::FakeKeyStore;
        use k2_vault::vault::{CardAnswer, SecretRequest};
        use k2_vault::{AgentActor, Delivery, KeyStore, Kind, Namespace, OpenOptions, PutRequest, SecretBytes};
        crate::test_support::with_temp_home(|| {
            let t = k2_vault::fsutil::TestDir::new("guest-shadow");
            let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
            let v = Arc::new(LocalVault::open(t.path().join("vault"), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open"));
            let (ws, sid) = ("ws-sh", "sess-sh");
            let card = |id: &str, name: &str, delivery: Delivery| SecretRequest {
                card_id: id.into(),
                conversation: "conv".into(),
                session_id: Some(sid.into()),
                workspace_id: ws.into(),
                requested_by: "k2".into(),
                name: name.into(),
                kind: Kind::ApiKey,
                proposed_scope: "session".into(),
                proposed_hosts: if delivery == Delivery::Fetch { vec!["api.example.com".into()] } else { vec![] },
                proposed_delivery: delivery,
                prompt: String::new(),
                ttl_secs: None,
                status: String::new(),
                answered_by: None,
                secret_id: None,
                created_at: String::new(),
                answered_at: None,
                inject: None,
                once: false,
            };
            let workspace_secret = |name: &str, delivery: Delivery| {
                let mut r = PutRequest::new(Namespace::User, Scope::workspace(ws), name, Kind::ApiKey);
                if delivery == Delivery::Fetch {
                    r.hosts = vec!["api.example.com".into()];
                }
                r.default_delivery = Some(delivery);
                r.delivery_ceiling = Some(Delivery::Env);
                v.put(r, SecretBytes::from_string("OWNER-VALUE".into()), &Actor::Owner).expect("owner secret");
            };
            let ans = CardAnswer { session_id: Some(sid.into()), readable_disclosed: true, ..Default::default() };
            let c = VaultCaller {
                actor: Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some(sid.into()), shell: false, vault_manage: false }),
                channel: Channel::Plain,
                session_id: Some(sid.into()),
            };
            let origin = k2_vault::hosts::Origin::parse_url("https://api.example.com/").expect("url").1;
            let who = c.requester().expect("who");
            let value_by = |s: &Sel| v.resolve(&use_selector(&v, &c, s).expect("selector"), Use::Fetch(&origin), &who).expect("resolve").value.expose().to_vec();
            let bare = |n: &str| Sel { name: Some(n.into()), ..Default::default() };
            let scoped = |n: &str| Sel { name: Some(n.into()), scope: Some("session".into()), ..Default::default() };
            let guest = Actor::Guest { username: "gail".into(), workspace_id: ws.into() };

            // A guest's key, with a workspace key of that name.
            workspace_secret("SHADOWED", Delivery::Fetch);
            v.request_create(card("card-sh-1-0123456789ab", "SHADOWED", Delivery::Fetch)).expect("card");
            v.request_answer("card-sh-1-0123456789ab", SecretBytes::from_string("GUEST-VALUE".into()), &ans, &guest).expect("guest saves");
            assert_eq!(value_by(&bare("SHADOWED")), b"OWNER-VALUE", "a bare name keeps the workspace secret");
            assert_eq!(value_by(&scoped("SHADOWED")), b"GUEST-VALUE", "--scope session reaches the guest's");

            // A guest's key with no workspace key of that name: nothing to replace.
            v.request_create(card("card-sh-2-0123456789ab", "ONLY_GUEST", Delivery::Fetch)).expect("card");
            v.request_answer("card-sh-2-0123456789ab", SecretBytes::from_string("GUEST-VALUE".into()), &ans, &guest).expect("guest saves");
            assert_eq!(value_by(&bare("ONLY_GUEST")), b"GUEST-VALUE");

            // The owner's own session secret: the owner chose it.
            workspace_secret("OWNER_SESSION", Delivery::Fetch);
            v.request_create(card("card-sh-3-0123456789ab", "OWNER_SESSION", Delivery::Fetch)).expect("card");
            v.request_answer("card-sh-3-0123456789ab", SecretBytes::from_string("OWNER-SESSION".into()), &ans, &Actor::Owner).expect("owner saves");
            assert_eq!(value_by(&bare("OWNER_SESSION")), b"OWNER-SESSION");

            // A Member's: `k2 vault file` by name and with --scope session.
            let member = Actor::Login { username: "mia".into(), role: k2_vault::Role::Member };
            workspace_secret("MEMBER_FILE", Delivery::File);
            v.request_create(card("card-sh-4-0123456789ab", "MEMBER_FILE", Delivery::File)).expect("card");
            v.request_answer("card-sh-4-0123456789ab", SecretBytes::from_string("MEMBER-VALUE".into()), &ans, &member).expect("member saves");
            let file_of = |body: Value| {
                let r = handle(&v, FILE, &c, body.to_string().as_bytes(), &HashMap::new(), "test", None);
                assert_eq!(r.status, "200 OK", "{}", r.body);
                let path = serde_json::from_str::<Value>(&r.body).expect("json")["path"].as_str().expect("path").to_string();
                std::fs::read(path).expect("file")
            };
            assert_eq!(file_of(json!({ "secret": "MEMBER_FILE" })), b"OWNER-VALUE");
            assert_eq!(file_of(json!({ "secret": "MEMBER_FILE", "scope": "session" })), b"MEMBER-VALUE");
        });
    }

    #[test]
    fn jail_keeps_paths_inside_the_workspace() {
        let t = k2_vault::fsutil::TestDir::new("jail");
        let ws = t.path().join("ws");
        std::fs::create_dir_all(ws.join("sub")).expect("dirs");
        jailed_path(&ws, "out.json").expect("inside");
        jailed_path(&ws, "sub/out.json").expect("inside");
        assert!(jailed_path(&ws, "../escape.json").is_err());
        assert!(jailed_path(&ws, "/etc/passwd").is_err());
        k2_core::test_env::symlink(t.path(), ws.join("link")).expect("symlink");
        assert!(jailed_path(&ws, "link/x").is_err(), "a symlinked folder can't lead outside");
    }
}
