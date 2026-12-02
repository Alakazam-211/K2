//! `/cli/llm/accounts/*` — the LLM login wallet (Settings → LLMs,
//! `k2 llm accounts`).
//!
//! Callers:
//! - the owner token and Connect logins (Member+, the `/cli/agents/*`
//!   floor) may do everything, except changing the server default
//!   (`switch`, `next`), which needs an Admin or Owner login (Rosson
//!   2026-10-20; [`default_change_refusal`]);
//! - a session passport — an agent tab **and** a K2 shell tab (Rosson:
//!   a K2 terminal has its workspace agent's permissions) — is read-only:
//!   `list`, `status`, `usage`, `for`, and sees no email / org;
//! - `for` / `for/refresh`: the token one chat runs on and its chip number
//!   ([`crate::llm_account_for`]); `for/refresh` is a POST for people.
//! - app passes and anything else: refused.
//!
//! No route ever returns a token, a refresh token or a credential file.
//! Mutations are POST-only (`require_post` in the dispatcher arm and
//! `route_policy` rows).

use std::collections::HashMap;

use k2_core::llm_accounts::{self as wallet_core, state, wallet, Entry, Tool, WalletError};
use k2_core::{cli_name, product_name};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::llm_accounts_runtime as rt;
use crate::sidecar_routes::Caller;

pub const LIST: &str = "/cli/llm/accounts/list";
pub const STATUS: &str = "/cli/llm/accounts/status";
pub const USAGE: &str = "/cli/llm/accounts/usage";
pub const LOGIN_STATUS: &str = "/cli/llm/accounts/login/status";
pub const ADD: &str = "/cli/llm/accounts/add";
pub const LOGIN: &str = "/cli/llm/accounts/login";
pub const LOGIN_INPUT: &str = "/cli/llm/accounts/login/input";
pub const LOGIN_CANCEL: &str = "/cli/llm/accounts/login/cancel";
pub const SWITCH: &str = "/cli/llm/accounts/switch";
pub const NEXT: &str = "/cli/llm/accounts/next";
pub const RENAME: &str = "/cli/llm/accounts/rename";
pub const REMOVE: &str = "/cli/llm/accounts/remove";
pub const REFRESH: &str = "/cli/llm/accounts/refresh";
pub const PINS: &str = "/cli/llm/accounts/pins";
pub const PIN: &str = "/cli/llm/accounts/pin";
pub const UNPIN: &str = "/cli/llm/accounts/unpin";
pub const ADD_KEY: &str = "/cli/llm/accounts/add-key";
/// Leave a tool with no server default token (an API token default only).
pub const CLEAR_DEFAULT: &str = "/cli/llm/accounts/clear-default";
/// Where saved logins live (prd-llm-logins-in-vault-v1 §5): the switch,
/// the vault's state, the last seal pass, each login's storage facts.
/// People only (names and labels; never a value).
pub const STORAGE: &str = "/cli/llm/accounts/storage";
/// Flip it (`{"storage":"files"|"vault"}`): Owner or Admin, audited.
pub const STORAGE_SET: &str = "/cli/llm/accounts/storage/set";
/// Auto-rotate ([`k2_core::llm_accounts::auto_next`]): which tools have it
/// on, who turned it on, the loop's last line. People only.
pub const AUTO_NEXT: &str = "/cli/llm/accounts/auto-next";
/// Turn it on (`{"tool","on":true,"confirmToken"}`: Admin and above, with
/// a vault confirm, never an agent) or off (`{"tool","on":false}`).
pub const AUTO_NEXT_SET: &str = "/cli/llm/accounts/auto-next/set";

/// The Claude sign-in warnings due for this caller (owner logins only;
/// everyone else gets none): `{owner, warnings:[…]}`.
pub const WARNINGS: &str = "/cli/llm/accounts/warnings";
/// Put one away (`{id, step, epoch}`): "Later", or "Sign in now".
pub const WARNINGS_DISMISS: &str = "/cli/llm/accounts/warnings/dismiss";

/// The token one chat runs on, with its chip number
/// ([`crate::llm_account_for`]).
pub const FOR: &str = crate::llm_account_for::FOR;
/// Re-read that one token's usage (once a minute per token).
pub const FOR_REFRESH: &str = crate::llm_account_for::FOR_REFRESH;

/// Read routes (passports allowed).
pub const READ_ROUTES: &[&str] = &[LIST, STATUS, USAGE, LOGIN_STATUS, PINS, FOR, STORAGE, WARNINGS, AUTO_NEXT];
/// POST-only routes (humans only).
pub const POST_ROUTES: &[&str] = &[
    ADD, LOGIN, LOGIN_INPUT, LOGIN_CANCEL, SWITCH, NEXT, RENAME, REMOVE, REFRESH, PIN, UNPIN, ADD_KEY, CLEAR_DEFAULT,
    FOR_REFRESH, STORAGE_SET, WARNINGS_DISMISS, AUTO_NEXT_SET,
];

/// Request bodies here are small JSON objects.
pub const MAX_BODY: usize = 16 * 1024;

pub fn is_route(path: &str) -> bool {
    READ_ROUTES.contains(&path) || POST_ROUTES.contains(&path)
}

pub fn is_post_route(path: &str) -> bool {
    POST_ROUTES.contains(&path)
}

enum Who {
    /// Owner token or a Connect login: full access. The key identifies
    /// the starter of a login terminal.
    Human { key: String },
    /// Agent or K2 shell tab passport: read-only.
    Passport,
}

fn who(caller: &Caller) -> Option<Who> {
    match caller {
        Caller::Owner => Some(Who::Human { key: "owner-token".into() }),
        Caller::Login { username } => Some(Who::Human { key: format!("login:{username}") }),
        Caller::Shell { .. } | Caller::Agent(_) => Some(Who::Passport),
        Caller::WrongCredential | Caller::Invalid => None,
    }
}

/// The caller's key when it is one of the server's owners (the owner
/// token, or an Owner login): the sign-in warnings are theirs. Admins,
/// Members and agents get none.
pub fn owner_key(caller: &Caller) -> Option<String> {
    use k2_core::connect_users::Role;
    match caller {
        Caller::Owner => Some("owner-token".into()),
        Caller::Login { username } if k2_core::connect_users::role_for_user(username) == Some(Role::Owner) => Some(format!("login:{username}")),
        _ => None,
    }
}

/// Why this caller may not change the server-wide default token
/// (`switch` / `next`), or `None` when it may. The owner token and Admin
/// or Owner logins may; a Member login may not (Rosson 2026-10-20: the
/// default moves every chat on Server default, so it is Admin and above).
/// Passports never reach a mutation (refused earlier as `owner_only`).
pub fn default_change_blocked(caller: &Caller) -> Option<&'static str> {
    use k2_core::connect_users::Role;
    match caller {
        Caller::Owner => None,
        Caller::Login { username } => {
            match k2_core::connect_users::role_for_user(username) {
                Some(r) if r >= Role::Admin => None,
                _ => Some(DEFAULT_CHANGE_ADMIN_REASON),
            }
        }
        _ => Some(DEFAULT_CHANGE_AGENT_REASON),
    }
}

/// Shown on the refusal and next to the disabled control in Settings.
pub const DEFAULT_CHANGE_ADMIN_REASON: &str =
    "Only an Admin or the Owner can change the server default token. Ask an Admin, or set a token for your own chat instead.";
pub const DEFAULT_CHANGE_AGENT_REASON: &str =
    concat!("Agents and ", product_name!(), " terminals can only read tokens. Change the server default on Settings → Language Models → Subs / Tokens.");

/// Shown when a Member (or a passport) tries to flip where saved logins
/// live.
pub const STORAGE_ADMIN_REASON: &str =
    "Only an Admin or the Owner can change where this server keeps its saved LLM logins.";

/// May this caller flip the storage switch? The owner token and Admin or
/// Owner logins may.
fn storage_change_blocked(caller: &Caller) -> bool {
    !admin_or_owner(caller)
}

/// The owner token, or an Admin or Owner login (local or remote).
fn admin_or_owner(caller: &Caller) -> bool {
    use k2_core::connect_users::Role;
    match caller {
        Caller::Owner => true,
        Caller::Login { username } => matches!(k2_core::connect_users::role_for_user(username), Some(r) if r >= Role::Admin),
        _ => false,
    }
}

/// May this caller's sign-in install a missing CLI on the server? The
/// owner token and Admin or Owner logins may, like the install route; a
/// Member's sign-in is refused (403 `admin_required`) and installs
/// nothing ([`rt::start_login`]).
pub fn may_install(caller: &Caller) -> bool {
    admin_or_owner(caller)
}

/// A sign-in's error as an answer: the install gate is a 403.
fn login_err(e: WalletError) -> CliResponse {
    match e {
        WalletError::Conflict(code, hint) if code == rt::ADMIN_REQUIRED => refuse(403, code, hint),
        e => wallet_err(e),
    }
}

/// Is the token `key` (an id or label) its tool's server default, or the
/// subscription in the tool's own store behind an API-token default?
fn is_server_default(key: &str) -> bool {
    with_conn(|conn| -> Result<bool, WalletError> {
        let e = wallet_core::lookup(conn, None, key.trim())?;
        let Some(tool) = e.tool() else { return Ok(false) };
        Ok(wallet_core::active_id(conn, tool)?.as_deref() == Some(e.id.as_str())
            || wallet_core::live_owner(conn, tool)?.as_deref() == Some(e.id.as_str()))
    })
    .unwrap_or(false)
}

/// Why a Member may not rename or remove this token.
pub const OTHERS_TOKEN_REASON: &str =
    "Only the person who added this token, an Admin or the Owner can rename or remove it.";

/// A Member's rename or remove of a token someone else added: 403
/// `admin_required`. `None` when the token's `created_by` is the caller's
/// own key, and when the body or id is missing or the token doesn't exist
/// (the handler answers those as before). A failed lookup refuses.
fn others_token_refusal(body: &[u8], key: Option<&str>) -> Option<CliResponse> {
    let b = parse_body(body).ok()?;
    let id = b.id.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
    match with_conn(|conn| wallet_core::get(conn, id)) {
        Ok(None) => None,
        Ok(Some(e)) if key.is_some() && e.created_by.as_deref() == key => None,
        Ok(Some(_)) => Some(refuse(403, "admin_required", OTHERS_TOKEN_REASON)),
        Err(e) => Some(wallet_err(e)),
    }
}

fn default_change_refusal(caller: &Caller) -> Option<CliResponse> {
    default_change_blocked(caller).map(|why| refuse(403, "admin_required", why))
}

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        422 => "422 Unprocessable Entity",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn refuse(code: u16, err_code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status: status_line(code),
        content_type: "application/json",
        body: json!({"error": {"code": err_code, "hint": hint.into()}}).to_string(),
    }
}

fn wallet_err(e: WalletError) -> CliResponse {
    let code: u16 = e.http_status()[..3].parse().unwrap_or(500);
    if let WalletError::LockBusy { .. } = e {
        // Another task for that tool holds its lock for a moment (a
        // refresh's write, a sign-in): try again shortly.
        return CliResponse {
            status: status_line(code),
            content_type: "application/json",
            body: json!({"error": {"code": e.code(), "hint": e.to_string(), "retryAfterSecs": BUSY_RETRY_AFTER_SECS}}).to_string(),
        };
    }
    refuse(code, e.code(), e.to_string())
}

/// The retry hint on a `busy` answer.
pub const BUSY_RETRY_AFTER_SECS: u64 = 3;

pub fn too_large() -> CliResponse {
    refuse(413, "body_too_large", "request bodies here are at most 16 KiB")
}

fn ok(v: Value) -> CliResponse {
    CliResponse::ok_json(v.to_string())
}

fn audit(event: &str, user: &str, outcome: &str, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        event,
        user,
        outcome.to_string(),
        ingress,
        "-",
        "cli",
    ));
}

// ── JSON shapes ─────────────────────────────────────────────────────

/// A token's OWN last usage reading (every row, the server default
/// included). The shared probe records the live token's reading on that
/// token only when no switch ran during the check, so a row never shows
/// another account's numbers. `usage.checkedAt` / `usageCheckedAt` say
/// when it was last read successfully; `usage.error` says the last check
/// failed.
///
/// Served decorated, like every other usage route (`/for`,
/// `/cli/usage/subscriptions`, `k2 usage`): the stored row is the probe's
/// raw reading, so `usedPercent`, `resetPassed`, `windowStart`, `state`,
/// `source` and `nextProbeAt` are filled here
/// ([`crate::subscription_usage::decorate_row`]), plus `maxPercent` and
/// each window's `chip`. A stored row that doesn't parse is served as
/// `null`.
fn usage_for(e: &Entry) -> Value {
    usage_for_at(e, chrono::Utc::now())
}

pub(crate) fn usage_for_at(e: &Entry, now: chrono::DateTime<chrono::Utc>) -> Value {
    use crate::subscription_usage as su;
    if crate::usage_store::single_record_on() {
        return crate::usage_store::served(e, now).unwrap_or(Value::Null);
    }
    let Some(row) = e.usage_json.as_deref().and_then(|s| serde_json::from_str::<su::HarnessUsage>(s).ok()) else {
        return Value::Null;
    };
    let row = su::decorate_row(row, now, &format!("acct:{}", e.id));
    su::served_row_json(&row, now)
}

/// Windows of `e`'s last reading that are used up and not reset yet:
/// "lumon is at 100% of Weekly until 2026-10-16T00:00:00Z".
fn exhausted_warnings(e: &Entry) -> Vec<String> {
    let Some(u) = e.usage_json.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
        return Vec::new();
    };
    let now = chrono::Utc::now();
    u["windows"]
        .as_array()
        .map(|ws| {
            ws.iter()
                .filter(|w| w["used"].as_f64().is_some_and(|x| x >= 0.995))
                .filter(|w| match w["resetsAt"].as_str().filter(|s| !s.is_empty()) {
                    Some(r) => chrono::DateTime::parse_from_rfc3339(r).map(|t| t > now).unwrap_or(true),
                    None => true,
                })
                .map(|w| {
                    let label = w["label"].as_str().unwrap_or("a usage");
                    match w["resetsAt"].as_str().filter(|s| !s.is_empty()) {
                        Some(r) => format!("{} is at 100% of its {label} limit until {r}", e.label),
                        None => format!("{} is at 100% of its {label} limit", e.label),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// After a switch: read the new default's usage now (its own row) and
/// the outgoing token's (now idle), off the request. Never from tests.
fn recheck_after_switch(tool: Tool, from: Option<String>) {
    if crate::usage_store::single_record_on() {
        recheck_after_switch_single(tool, from);
        return;
    }
    if !rt::vendor_calls_allowed() {
        return;
    }
    let _ = std::thread::Builder::new().name("llm-switch-usage".into()).spawn(move || {
        // A "checking" token the switch made is idle now: name it (LT-A8).
        rt::resolve_checking(tool);
        if let Err(e) = crate::subscription_usage::probe_now(Some(tool.as_str())) {
            k2_core::log_debug!("[llm-accounts] usage after switch ({}): {e}", tool.as_str());
        }
        if let Some(f) = from {
            let prev = with_conn(|conn| wallet_core::get(conn, &f).ok().flatten());
            if let Some(e) = prev.filter(|e| e.state == state::SIGNED_IN && !e.is_api_key()) {
                if let Err(err) = rt::probe_idle_usage(&e) {
                    k2_core::log_debug!("[llm-accounts] usage {}: {err}", e.id);
                }
            }
        }
        crate::session_events::emit_llm_accounts_changed(Some(tool.as_str()));
    });
}

/// After a switch, with the switch on: ask the refresher for the new live
/// token and the outgoing one, as a person's request (U11: a failure
/// back-off must not hide the new number) and detached (U10).
fn recheck_after_switch_single(tool: Tool, from: Option<String>) {
    use crate::usage_refresh::{request, Wait, Why};
    let _ = std::thread::Builder::new().name("llm-switch-usage".into()).spawn(move || {
        rt::resolve_checking(tool);
        let live = with_conn(|conn| wallet_core::live_owner(conn, tool).ok().flatten());
        if let Some(id) = live {
            let _ = request(&id, Why::Person, Wait::None);
        }
        if let Some(f) = from {
            let _ = request(&f, Why::Person, Wait::None);
        }
        crate::session_events::emit_llm_accounts_changed(Some(tool.as_str()));
    });
}

/// A switch in two phases, so the daemon never waits on the network while
/// holding the database:
/// 1. the DB briefly: resolve the target and read the tool's generation;
/// 2. NO DB lock: refresh an expiring incoming slot (its slot lock only)
///    and ask the vendor which accounts the live and incoming
///    credentials belong to (egress gate, 5 s);
/// 3. the DB briefly again: check nothing changed (else `changed`, try
///    again) and commit, using phase 2's answers (no network).
fn switch_two_phase(
    next: bool,
    b: &Body,
    key: &str,
    vendor: &dyn wallet::Refresher,
    exclude: &[String],
) -> Result<(wallet::SwitchOutcome, Tool, Vec<String>), WalletError> {
    let (tool, target) = with_conn(|conn| -> Result<(Tool, Entry), WalletError> {
        let target = if next {
            let tool = Tool::parse(b.tool.as_deref().unwrap_or(""))
                .ok_or_else(|| WalletError::UnknownTool(b.tool.clone().unwrap_or_default()))?;
            wallet_core::next_signed_in_excluding(conn, tool, exclude)?.ok_or_else(|| WalletError::NotFound("no_next".into()))?
        } else {
            let id = b.id.clone().unwrap_or_default();
            let tool_hint = match b.tool.as_deref() {
                Some(t) if !t.trim().is_empty() => Some(Tool::parse(t).ok_or_else(|| WalletError::UnknownTool(t.to_string()))?),
                _ => None,
            };
            wallet_core::lookup(conn, tool_hint, &id)?
        };
        let tool = target.tool().ok_or_else(|| WalletError::UnknownTool(target.tool.clone()))?;
        Ok((tool, target.clone()))
    })?;
    // Phase 0 (LT-A5): settle who is live first, without the network
    // (the credential, Claude's own ~/.claude.json), so a sign-in made
    // outside K2 is its own token before the generation is read (phase 2
    // then doesn't answer `changed` for it). One only the vendor can name
    // is adopted in phase 2 with phase 1's answers. Its notices go out here.
    //
    // Every step that needs the tool lock takes it BEFORE the database and
    // waits at most `ROUTE_TOOL_WAIT` (outside the database), then answers
    // `busy` (409, try again in a moment): another task (a refresh's
    // write, a sign-in) is running. Nothing waits on the database meanwhile.
    let phase0 = match rt::try_reconcile_tool(tool, false, None, rt::ROUTE_TOOL_WAIT) {
        Ok(a) => a,
        Err(e @ (WalletError::LockBusy { .. } | WalletError::KeychainPrompt(_))) => return Err(e),
        Err(e) => {
            k2_core::log_debug!("[llm-accounts] reconcile {}: {}", tool.as_str(), e.code());
            Vec::new()
        }
    };
    let gen = with_conn(|conn| wallet::generation(conn, tool))?;
    let target = with_conn(|conn| wallet_core::lookup(conn, Some(tool), &target.id))?;
    // A sign-in rewriting that slot must finish first.
    if rt::running_for(&target.id).is_some() {
        return Err(WalletError::Conflict(
            "signing_in",
            "that token is signing in right now; finish or cancel that sign-in first".into(),
        ));
    }
    let pre = wallet::precheck(tool, &target, gen, Some(vendor))?;
    let (mut out, warnings) = rt::with_tool_db(tool, rt::ROUTE_TOOL_WAIT, "switching the server default", |conn| -> Result<_, WalletError> {
        // A warning, never a refusal: the person may still want it.
        let warnings = wallet_core::get(conn, &target.id)?.map(|e| exhausted_warnings(&e)).unwrap_or_default();
        Ok((wallet::switch_prechecked(conn, tool, &target.id, Some(key), &pre)?, warnings))
    })?;
    // Phase 2 found more (rare: the live store moved after phase 0): tell
    // about those (never under the database lock: the notice files a
    // ticket); phase 0 told about its own. Both go in the answer.
    rt::notice_adopted(&out.adopted);
    out.adopted.splice(0..0, phase0);
    Ok((out, tool, warnings))
}

#[cfg(test)]
thread_local! {
    /// How many switches went through [`run_switch`] on this thread (tests:
    /// auto-rotate takes the same path as the Next button).
    pub(crate) static RUN_SWITCH_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A switch as the Switch and Next buttons make it, with everything that
/// follows one: the audit and daemon log line, the top-bar chip's event,
/// the usage re-check and the wallet's changed event. Auto-rotate
/// ([`crate::llm_auto_next`]) presses Next through this same function,
/// with `exclude` naming the tokens at their limit.
fn run_switch(
    next: bool,
    b: &Body,
    key: &str,
    ingress: &str,
    vendor: &dyn wallet::Refresher,
    exclude: &[String],
) -> Result<(wallet::SwitchOutcome, Tool, Vec<String>), WalletError> {
    #[cfg(test)]
    RUN_SWITCH_CALLS.with(|c| c.set(c.get() + 1));
    match switch_two_phase(next, b, key, vendor, exclude) {
        Ok((out, tool, warnings)) => {
            if !out.already_active {
                // One line per switch, in the audit log and the
                // daemon log: "llm: claude default A → B by <who>".
                let from = out.from_label.as_deref().unwrap_or("(none)");
                let line = format!("{} default {} → {}", tool.as_str(), from, out.to_label);
                k2_core::log_debug!(
                    "llm: {line} by {key} (saved outgoing: {}, profile: {}, verified: {})",
                    out.saved_outgoing,
                    out.profile_swapped,
                    out.verified_by.map(|s| s.describe()).unwrap_or("no")
                );
                audit("llm_accounts.switch", key, &line, ingress);
                // The top-bar chip shows the new default's numbers
                // now, not the old token's until the re-check
                // lands (the single-record path reads the live
                // token on every GET already).
                if crate::usage_store::single_record_on() || crate::usage_switch::follow_live_owner(tool.as_str()) {
                    crate::session_events::emit_subscription_usage_changed(Some(tool.as_str()), None, "switch");
                }
                // An outgoing token the CLIs lost holds an older
                // copy: not probed (or refreshed) right now.
                recheck_after_switch(tool, out.from.clone().filter(|_| !out.outgoing_unsaved));
            }
            crate::session_events::emit_llm_accounts_changed(Some(tool.as_str()));
            Ok((out, tool, warnings))
        }
        Err(e) => {
            if let WalletError::Moved(_, adopted) = &e {
                rt::notice_adopted(adopted);
            }
            if matches!(e.code(), "account_mismatch" | "account_moved" | "signing_in" | "changed") {
                audit("llm_accounts.switch_refused", key, e.code(), ingress);
                k2_core::log_debug!("llm: switch refused for {key}: {}", e.code());
            }
            Err(e)
        }
    }
}

/// Press Next for `tool` (auto-rotate), leaving out `exclude`.
pub(crate) fn run_next(
    tool: Tool,
    key: &str,
    ingress: &str,
    vendor: &dyn wallet::Refresher,
    exclude: &[String],
) -> Result<(wallet::SwitchOutcome, Tool, Vec<String>), WalletError> {
    let b = Body { tool: Some(tool.as_str().to_string()), ..Default::default() };
    run_switch(true, &b, key, ingress, vendor, exclude)
}

// ── Auto-rotate (opt-in, per person) ────────────────────────────────

use k2_core::llm_accounts::auto_next;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// The vault confirm's actor for a wallet key: `owner` for the owner
/// token, `connect:<name>` for a login (the stamps the vault mints for).
fn confirm_stamp(key: &str) -> Option<String> {
    if key == "owner-token" {
        return Some("owner".into());
    }
    key.strip_prefix("login:").filter(|u| !u.is_empty()).map(|u| format!("connect:{u}"))
}

/// `403 vault_confirm_required`, naming the action and id the confirm
/// binds to (the CLI and Settings ask for it, then send it back).
fn auto_next_confirm_required(tool: Tool) -> CliResponse {
    CliResponse {
        status: status_line(403),
        content_type: "application/json",
        body: json!({"error": {
            "code": "vault_confirm_required",
            "hint": format!(
                "turning on auto-rotate for {} is a person's own decision: confirm it's you (Touch ID, your login or the vault password; a confirm works once, for this step, within 60 seconds). Settings → Language Models → Subs / Tokens, or {CLI_NAME} llm tokens auto-next {} on from a terminal outside {PRODUCT_NAME}",
                tool.display(),
                tool.as_str()
            ),
            "action": auto_next::CONFIRM_ACTION,
            "secretId": tool.as_str(),
        }})
        .to_string(),
    }
}

/// The short form on each tool of the list: on, who turned it on (people
/// only) and the loop's last line.
fn auto_next_brief(s: Option<&auto_next::Setting>, human: bool) -> Value {
    json!({
        "on": s.is_some(),
        "by": if human { json!(s.map(|s| s.person.clone())) } else { Value::Null },
        "lastLine": s.and_then(|s| s.last_line.clone()),
        "lastLineAt": s.and_then(|s| s.last_line_at),
    })
}

/// GET auto-next: every subscription tool's setting.
fn auto_next_doc(key: &str, blocked: Option<&str>) -> Result<Value, WalletError> {
    let rows = with_conn(auto_next::list)?;
    let tools: Vec<Value> = Tool::SUBSCRIPTION
        .iter()
        .map(|t| {
            let s = rows.iter().find(|r| r.tool == t.as_str());
            json!({
                "tool": t.as_str(),
                "display": t.display(),
                "on": s.is_some(),
                "by": s.map(|s| s.person.clone()),
                "byYou": s.is_some_and(|s| s.person == key),
                // The loop acts only while that person may still change
                // the server default.
                "byCanAct": s.map(|s| crate::llm_auto_next::person_may_act(&s.person)),
                "enabledAt": s.map(|s| s.enabled_at),
                "lastSwitchAt": s.and_then(|s| s.last_switch_at),
                "lastLine": s.and_then(|s| s.last_line.clone()),
                "lastLineAt": s.and_then(|s| s.last_line_at),
                "allAtLimitSince": s.and_then(|s| s.exhausted_at),
            })
        })
        .collect();
    Ok(json!({
        "tools": tools,
        "thresholdPercent": auto_next::THRESHOLD_PERCENT,
        "cooldownSecs": auto_next::COOLDOWN_SECS,
        "note": auto_next::TERMS_NOTE,
        "confirmAction": auto_next::CONFIRM_ACTION,
        // May THIS caller turn it on or off? Admin and above (it presses Next).
        "canChange": blocked.is_none(),
        "changeReason": blocked,
    }))
}

/// POST auto-next/set. The caller is a person who may press Next
/// (checked in [`handle`]); turning it ON also needs their vault confirm,
/// so the owner token alone (which an agent can fall back to) can't.
fn set_auto_next(tool: Tool, on: bool, confirm: Option<&str>, key: &str, ingress: &str) -> Result<Value, CliResponse> {
    if !tool.subscription_supported() {
        return Err(refuse(
            409,
            "no_subscriptions",
            format!("{} has API tokens only; auto-rotate moves between subscriptions", tool.display()),
        ));
    }
    if on {
        let Some(stamp) = confirm_stamp(key) else {
            return Err(refuse(403, "person_only", "auto-rotate is turned on by a person"));
        };
        let Some(token) = confirm.map(str::trim).filter(|t| !t.is_empty()) else {
            audit("llm_accounts.auto_next_refused", key, "vault_confirm_required", ingress);
            return Err(auto_next_confirm_required(tool));
        };
        let vault = crate::vault::get().map_err(|_| refuse(503, "vault_closed", "the vault isn't open yet; try again in a moment"))?;
        if vault.confirm.take(token, auto_next::CONFIRM_ACTION, Some(tool.as_str()), &stamp).is_err() {
            audit("llm_accounts.auto_next_refused", key, "vault_confirm_required", ingress);
            return Err(auto_next_confirm_required(tool));
        }
        with_conn(|conn| auto_next::turn_on(conn, tool, key, chrono::Utc::now().timestamp())).map_err(wallet_err)?;
        audit("llm_accounts.auto_next_on", key, tool.as_str(), ingress);
        k2_core::log_debug!("llm: auto-rotate ON for {} by {key}", tool.as_str());
    } else {
        let was = with_conn(|conn| auto_next::turn_off(conn, tool)).map_err(wallet_err)?;
        if was {
            audit("llm_accounts.auto_next_off", key, tool.as_str(), ingress);
            k2_core::log_debug!("llm: auto-rotate off for {} by {key}", tool.as_str());
        }
    }
    crate::session_events::emit_llm_accounts_changed(Some(tool.as_str()));
    if on {
        // Already at the limit? Act now, not at the next tick.
        crate::llm_auto_next::kick();
    }
    auto_next_doc(key, None).map_err(wallet_err)
}

/// `refresh {usage:true}` for every token (Settings → LLMs opening) runs
/// at most once a minute; a refresh of one named token always runs.
const USAGE_REFRESH_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

fn usage_refresh_allowed() -> bool {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if last.is_some_and(|t| t.elapsed() < USAGE_REFRESH_EVERY) {
        return false;
    }
    *last = Some(std::time::Instant::now());
    true
}

pub(crate) fn pin_json(conn: &rusqlite::Connection, p: &k2_core::llm_accounts::pins::Pin) -> Value {
    let label = if p.scope_kind == "workspace" {
        conn.query_row(
            "SELECT COALESCE(NULLIF(handle, ''), name) FROM projects WHERE id = ?1",
            rusqlite::params![p.scope_id],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_else(|_| p.scope_id.clone())
    } else if let Some(cid) = p.scope_id.strip_prefix(k2_core::llm_accounts::pins::CONVERSATION_PREFIX) {
        // A chat pick that follows one conversation: its Chats name, else
        // the start of its id.
        conn.query_row(
            "SELECT custom_name FROM chat_session_names WHERE session_id = ?1 AND TRIM(custom_name) != '' LIMIT 1",
            rusqlite::params![cid],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_else(|_| cid.chars().take(8).collect())
    } else {
        p.scope_id.clone()
    };
    // Ids a client can match on (additive): the workspace of a workspace
    // pin; the conversation of a chat pin that follows one; the session key
    // of a chat pin made on a tab or pinned chat (the pinned chat's key is
    // its workspace id, so that one also names `workspaceId`).
    let (workspace_id, conversation_id, session_key) = pin_ids(conn, p);
    json!({
        "scopeKind": p.scope_kind,
        "scopeId": p.scope_id,
        "tool": p.tool,
        "accountId": p.account_id,
        "label": label,
        "createdAt": p.created_at,
        "workspaceId": workspace_id,
        "conversationId": conversation_id,
        "sessionKey": session_key,
    })
}

/// `(workspaceId, conversationId, sessionKey)` for a pin row.
pub(crate) fn pin_ids(
    conn: &rusqlite::Connection,
    p: &k2_core::llm_accounts::pins::Pin,
) -> (Option<String>, Option<String>, Option<String>) {
    if p.scope_kind == "workspace" {
        return (Some(p.scope_id.clone()), None, None);
    }
    if let Some(cid) = p.scope_id.strip_prefix(k2_core::llm_accounts::pins::CONVERSATION_PREFIX) {
        let ws = k2_core::workspace_session_handles::project_id_for_session_id(conn, cid).ok().flatten();
        return (ws, Some(cid.to_string()), None);
    }
    // A session key: the pinned chat's is its workspace id; a tab's is
    // `tab-<pane>` (its workspace from the tab row).
    let ws = conn
        .query_row("SELECT id FROM projects WHERE id = ?1", rusqlite::params![p.scope_id], |r| r.get::<_, String>(0))
        .ok()
        .or_else(|| {
            conn.query_row(
                "SELECT project_id FROM workspace_tab_sessions WHERE agent_name = ?1 ORDER BY last_seen_at DESC LIMIT 1",
                rusqlite::params![p.scope_id],
                |r| r.get::<_, String>(0),
            )
            .ok()
        });
    (ws, None, Some(p.scope_id.clone()))
}

fn pinned_to(e: &Entry) -> Value {
    with_conn(|conn| {
        let pins = k2_core::llm_accounts::pins::pins_for(conn, &e.id).unwrap_or_default();
        Value::Array(pins.iter().map(|p| pin_json(conn, p)).collect())
    })
}

fn can_apply(e: &Entry) -> bool {
    let Some(tool) = e.tool() else { return false };
    with_conn(|conn| wallet::can_apply_saved(conn, tool, &e.id)).unwrap_or(false)
}

/// The token's plan as served: the one plan name with the switch on (U27).
fn plan_for(e: &Entry) -> Option<String> {
    if !crate::usage_store::single_record_on() {
        return e.plan.clone();
    }
    e.plan.as_deref().map(|p| crate::usage_store::normalize_plan(&e.tool, p))
}

/// How the token's access token stands now ([`wallet_core::access`]): a CLI
/// holds it when it is the tool's live login (the server default) or a
/// running session's pinned token, and then the CLI renews it, not K2.
fn access_json(e: &Entry, in_use: bool) -> (Value, Value) {
    let live = e.tool().is_some_and(|t| with_conn(|conn| wallet_core::live_owner(conn, t)).ok().flatten().as_deref() == Some(e.id.as_str()));
    let v = wallet_core::access::access_of(e, chrono::Utc::now().timestamp(), live || in_use);
    (json!(v.access.map(|a| a.as_str())), json!(v.note))
}

fn account_json(e: &Entry, active: bool, human: bool) -> Value {
    let api = e.is_api_key();
    let in_use = !api && rt::slot_in_use(&e.id);
    let (access, access_note) = access_json(e, in_use);
    json!({
        "id": e.id,
        "tool": e.tool,
        "label": e.label,
        "kind": e.kind,
        "billedPerToken": api,
        "pinnedTo": pinned_to(e),
        "inUse": in_use,
        "active": active,
        "state": e.state,
        "detail": e.detail,
        // `fine`, `expired` (signed in; the access token expired and is
        // renewed on next use: `accessNote` says when and by whom) or
        // `signed_out`; null for API tokens. Never a token value.
        "access": access,
        "accessNote": access_note,
        // Its live sign-in ended but its own saved one is good: one click
        // ("Apply saved sign-in", a switch to it) puts that back.
        "canApply": !api && e.state == state::NEEDS_LOGIN && can_apply(e),
        // Claude: when its sign-in reaches its time limit, and whether that
        // is within the warning window ("sign in again by …").
        "signInEndsAt": e.sign_in_ends_at,
        "signInEndsSoon": k2_core::llm_accounts::warnings::ends_soon(e, chrono::Utc::now().timestamp()),
        "email": if human { json!(e.email) } else { Value::Null },
        "org": if human { json!(e.org) } else { Value::Null },
        "plan": plan_for(e),
        "expiresAt": e.expires_at,
        "refreshedAt": e.refreshed_at,
        "lastUsedAt": e.last_used_at,
        "createdAt": e.created_at,
        "createdBy": e.created_by,
        "addedOutsideK2": e.created_by.as_deref() == Some(wallet::OUTSIDE_K2),
        "usage": usage_for(e),
        "usageCheckedAt": e.usage_checked_at,
    })
}

/// A token's JSON as list and status serve it (tests).
#[cfg(test)]
pub(crate) fn account_json_for_tests(e: &Entry, _now: chrono::DateTime<chrono::Utc>) -> Value {
    account_json(e, false, true)
}

fn with_conn<T>(f: impl FnOnce(&rusqlite::Connection) -> T) -> T {
    let db = k2_core::db::shared();
    let conn = db.lock();
    f(&conn)
}

/// A wallet change to one token: its tool's lock first (outside the
/// database, `busy` after a short wait), then the database.
fn with_token_tool<T>(id: &str, f: impl FnOnce(&rusqlite::Connection) -> Result<T, WalletError>) -> Result<T, WalletError> {
    match with_conn(|conn| wallet_core::lookup(conn, None, id))?.tool() {
        Some(tool) => rt::with_tool_db(tool, rt::ROUTE_TOOL_WAIT, "changing a token", f),
        None => with_conn(f),
    }
}

fn list_doc(human: bool, who_key: Option<&str>, default_blocked: Option<&str>, may_install: bool) -> Result<Value, WalletError> {
    let mut tools = Vec::new();
    let all_pins = with_conn(|conn| -> Result<Vec<Value>, WalletError> {
        Ok(k2_core::llm_accounts::pins::list_pins(conn)?.iter().map(|p| pin_json(conn, p)).collect())
    })?;
    type ToolRows = (Tool, Option<String>, Option<String>, Vec<Entry>, Option<wallet_core::ActiveInfo>);
    let accounts_by_tool = with_conn(|conn| -> Result<Vec<ToolRows>, WalletError> {
        let mut v = Vec::new();
        for tool in Tool::ALL {
            v.push((
                tool,
                wallet_core::active_id(conn, tool)?,
                wallet_core::live_owner(conn, tool)?,
                wallet_core::list_for(conn, tool)?,
                wallet_core::active_info(conn, tool)?,
            ));
        }
        Ok(v)
    })?;
    let auto = with_conn(wallet_core::auto_next::list)?;
    for (tool, active, live, entries, info) in accounts_by_tool {
        let accounts: Vec<Value> = entries
            .iter()
            .map(|e| account_json(e, active.as_deref() == Some(e.id.as_str()), human))
            .collect();
        let pins: Vec<Value> = all_pins.iter().filter(|p| p["tool"] == tool.as_str()).cloned().collect();
        tools.push(json!({
            "tool": tool.as_str(),
            "display": tool.display(),
            "supported": true,
            "subscription": tool.subscription_supported(),
            "apiKeys": true,
            "activeId": active,
            "liveAccountId": live,
            // "Server default since …": when the current default was set,
            // and (people only) by whom.
            "switchedAt": info.as_ref().map(|i| i.switched_at),
            "switchedBy": if human { json!(info.as_ref().and_then(|i| i.switched_by.clone())) } else { Value::Null },
            "loginMethod": if tool.subscription_supported() { json!(wallet::login_method(tool)) } else { Value::Null },
            // Is the tool's CLI on the PATH sign-ins run with, and can the
            // server install it itself for this caller (a sign-in installs
            // it first: Admin and above)?
            "installed": rt::cli_installed(tool),
            "install": may_install && rt::cli_installable(tool),
            "accounts": accounts,
            "pins": pins,
            // Auto-rotate (opt-in, per person): on, and (people only) who
            // turned it on. The full view is GET auto-next.
            "autoNext": auto_next_brief(auto.iter().find(|a| a.tool == tool.as_str()), human),
        }));
    }
    for (id, display) in wallet_core::NOT_YET {
        tools.push(json!({
            "tool": id, "display": display, "supported": false, "subscription": false, "apiKeys": false,
            "activeId": Value::Null, "liveAccountId": Value::Null, "switchedAt": Value::Null, "switchedBy": Value::Null,
            "loginMethod": Value::Null, "installed": false, "install": false, "accounts": [], "pins": [], "autoNext": auto_next_brief(None, human),
        }));
    }
    let logins: Vec<Value> = match who_key {
        Some(k) if human => rt::views(&k.to_string()).iter().map(rt::login_json).collect(),
        _ => Vec::new(),
    };
    // Claude keychain items macOS won't let Claude read without a password
    // dialog (left by 0.45.1/0.45.2), each with its one-line Terminal fix.
    // Checked in process from the item's ACL: never a prompt.
    let keychain_repairs = with_conn(wallet_core::keychain_repairs)?;
    Ok(json!({
        "tools": tools,
        "logins": logins,
        "keychainRepairs": keychain_repairs,
        // What holds a wallet lock now (and for how long), and keychain
        // reads still waiting on a macOS dialog: why a task answers busy.
        "busy": k2_core::llm_accounts::store::lock_report(),
        "airgap": k2_core::airgap::enabled(),
        "switchNote": rt::SWITCH_NOTE,
        // May THIS caller change the server default (switch / next)?
        // Admin and above only; the reason is shown on the disabled control.
        "canChangeDefault": default_blocked.is_none(),
        "changeDefaultReason": default_blocked,
    }))
}

fn entry_json(id: &str, human: bool) -> Result<Value, WalletError> {
    with_conn(|conn| {
        let e = wallet_core::lookup(conn, None, id)?;
        let tool = e.tool().ok_or_else(|| WalletError::UnknownTool(e.tool.clone()))?;
        let active = wallet_core::active_id(conn, tool)?.as_deref() == Some(e.id.as_str());
        Ok(account_json(&e, active, human))
    })
}

// ── Bodies ──────────────────────────────────────────────────────────

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Body {
    tool: Option<String>,
    label: Option<String>,
    id: Option<String>,
    mode: Option<String>,
    login_id: Option<String>,
    text: Option<String>,
    usage: Option<bool>,
    scope: Option<String>,
    scope_id: Option<String>,
    workspace: Option<String>,
    session: Option<String>,
    /// A chat pin's conversation (the provider id), so the pick follows
    /// the conversation into another tab.
    conversation_id: Option<String>,
    key: Option<String>,
    /// `remove`: the person confirmed removing the server default API
    /// token, leaving the tool with no default.
    clear_default: Option<bool>,
    /// `storage/set`: `files` or `vault`.
    storage: Option<String>,
    /// `warnings/dismiss`: the step (`7d`, `1d`, `2h`, `ended`) and the
    /// sign-in it was about.
    step: Option<String>,
    epoch: Option<i64>,
    /// `auto-next/set`: on or off.
    on: Option<bool>,
    /// `auto-next/set` with `on: true`: the person's vault confirm
    /// (action `llm-auto-next`, bound to the tool).
    confirm_token: Option<String>,
}

/// The conversation a chat pin follows: the body's `conversationId`, else
/// the one the live session on that key names in its argv.
fn chat_conversation(b: &Body, session_key: &str) -> Option<String> {
    if let Some(c) = b.conversation_id.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        return Some(c.to_string());
    }
    let live = crate::v2_session_map::lookup_by_agent_name(session_key)?;
    k2_core::workspace::provider_resume::session_id_from_spawn_argv(live.program.as_deref().unwrap_or(""), &live.args)
}

/// A workspace by projects.id, path, handle or name.
fn resolve_workspace(conn: &rusqlite::Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT id FROM projects WHERE id = ?1 OR path = ?1 OR handle = ?1 OR name = ?1 \
         ORDER BY CASE WHEN id = ?1 THEN 0 WHEN path = ?1 THEN 1 WHEN handle = ?1 THEN 2 ELSE 3 END LIMIT 1",
        rusqlite::params![key.trim().trim_end_matches('/')],
        |r| r.get(0),
    )
    .ok()
}

/// The pin scope from a body: `{scope:"workspace", scopeId|workspace}` or
/// `{scope:"session", scopeId|session}` (a session's v2 key; the
/// canonical chat's key is its workspace id).
fn scope_of(b: &Body) -> Result<(k2_core::llm_accounts::pins::ScopeKind, String), CliResponse> {
    use k2_core::llm_accounts::pins::ScopeKind;
    let kind = match (b.scope.as_deref(), &b.workspace, &b.session) {
        (Some(s), _, _) => ScopeKind::parse(s)
            .ok_or_else(|| refuse(400, "bad_request", "scope is workspace or session"))?,
        (None, Some(_), _) => ScopeKind::Workspace,
        (None, None, Some(_)) => ScopeKind::Session,
        _ => return Err(refuse(400, "bad_request", "scope (workspace or session) is required")),
    };
    let raw = b
        .scope_id
        .clone()
        .or_else(|| if kind == ScopeKind::Workspace { b.workspace.clone() } else { b.session.clone() })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| refuse(400, "bad_request", "scopeId is required"))?;
    if kind == ScopeKind::Workspace {
        let id = with_conn(|conn| resolve_workspace(conn, &raw))
            .ok_or_else(|| refuse(404, "not_found", format!("no workspace {raw}")))?;
        return Ok((kind, id));
    }
    Ok((kind, raw))
}

fn parse_body(body: &[u8]) -> Result<Body, CliResponse> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(Body::default());
    }
    serde_json::from_slice::<Body>(body).map_err(|_| refuse(400, "bad_request", "the body must be a JSON object"))
}

fn need<'a>(v: &'a Option<String>, name: &str) -> Result<&'a str, CliResponse> {
    v.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| refuse(400, "bad_request", format!("{name} is required")))
}

fn tool_of(v: &Option<String>) -> Result<Tool, CliResponse> {
    let t = need(v, "tool")?;
    Tool::parse(t).ok_or_else(|| wallet_err(WalletError::UnknownTool(t.to_string())))
}

fn opt_tool(v: &Option<String>) -> Result<Option<Tool>, CliResponse> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(t) => Tool::parse(t)
            .map(Some)
            .ok_or_else(|| wallet_err(WalletError::UnknownTool(t.to_string()))),
    }
}

/// An agent's `refresh`: still a person's, but
/// not a dead end. With permission cards on the refusal ends with the
/// `llm.tokens-refresh` card's Ask-with line (a person rechecks it in one
/// click); and most of the time nothing is needed at all.
pub const REFRESH_AGENT_HINT: &str = concat!(
    "Agents and ",
    product_name!(),
    " terminals can't recheck tokens; a person can, in one click on a card (with permission cards on, run the Ask with: line below), or on Settings → Language Models → Subs / Tokens. ",
    "You may not need it: a token whose access token expired (",
    cli_name!(),
    " llm tokens list says access_expired) is still signed in and renews itself the next time its CLI runs, and the server default is never refreshed from here (its CLIs renew it). ",
    "A token that says needs_login needs a person to sign it in again."
);

// ── Entry ───────────────────────────────────────────────────────────

/// Route a wallet request. Blocking (DB, file IO, PTY spawn): call from
/// `spawn_blocking`. `params` are the query params.
pub fn handle(
    path: &str,
    caller: Caller,
    body: &[u8],
    params: &HashMap<String, String>,
    ingress: &str,
) -> CliResponse {
    let Some(w) = who(&caller) else {
        return refuse(403, "forbidden", "Invalid or missing auth token");
    };
    let (human, key) = match &w {
        Who::Human { key } => (true, Some(key.clone())),
        Who::Passport => (false, None),
    };
    if is_post_route(path) && !human {
        audit("llm_accounts.refused", "passport", path, ingress);
        if path == REFRESH {
            return refuse(403, "owner_only", REFRESH_AGENT_HINT);
        }
        return refuse(
            403,
            "owner_only",
            concat!("Agents and ", product_name!(), " terminals can only read tokens. Change tokens on Settings → Language Models → Subs / Tokens, or run ", cli_name!(), " from a terminal outside ", product_name!(), "."),
        );
    }
    // Changing the server default: switch, next, clear-default, and a
    // remove that clears it (smoke r6) are Admin and above.
    let clears_default = path == REMOVE && parse_body(body).is_ok_and(|b| b.clear_default == Some(true));
    // Signing the server default in again changes which account every
    // chat on Server default uses: Admin and above, like a switch. Other
    // tokens' sign-ins are not covered by this rule.
    let signs_in_default = path == LOGIN && parse_body(body).is_ok_and(|b| b.id.as_deref().is_some_and(is_server_default));
    // Auto-rotate presses Next by itself: the same gate (on and off).
    if path == SWITCH || path == NEXT || path == CLEAR_DEFAULT || path == AUTO_NEXT_SET || clears_default || signs_in_default {
        if let Some(r) = default_change_refusal(&caller) {
            audit("llm_accounts.switch_refused", key.as_deref().unwrap_or("-"), "admin_required", ingress);
            return r;
        }
    }
    // Where saved logins live: Owner or Admin (Rosson #8, audited, no
    // extra confirm: going back to files restores today's behaviour).
    if path == STORAGE_SET && storage_change_blocked(&caller) {
        audit("llm_accounts.storage_refused", key.as_deref().unwrap_or("-"), "admin_required", ingress);
        return refuse(403, "admin_required", STORAGE_ADMIN_REASON);
    }
    // Renaming or removing a token (0.46.20): a Member only one they added
    // themselves; anyone else's is Admin and above.
    if (path == RENAME || path == REMOVE) && !admin_or_owner(&caller) {
        if let Some(r) = others_token_refusal(body, key.as_deref()) {
            audit("llm_accounts.others_token_refused", key.as_deref().unwrap_or("-"), path, ingress);
            return r;
        }
    }
    if path == WARNINGS_DISMISS {
        let Some(owner) = owner_key(&caller) else {
            return refuse(403, "owner_only", "sign-in warnings are for the server's owners");
        };
        let b = match parse_body(body) {
            Ok(b) => b,
            Err(r) => return r,
        };
        let (Some(id), Some(step), Some(epoch)) = (b.id.as_deref().map(str::trim).filter(|s| !s.is_empty()), b.step.as_deref(), b.epoch) else {
            return refuse(400, "bad_request", "id, step and epoch are required");
        };
        let now = chrono::Utc::now().timestamp();
        return match with_conn(|conn| k2_core::llm_accounts::warnings::dismiss(conn, &owner, id, step, epoch, now)) {
            Ok(()) => {
                crate::session_events::emit_llm_accounts_changed(Some("claude"));
                ok(json!({"dismissed": {"id": id, "step": step, "epoch": epoch}}))
            }
            Err(e) => wallet_err(e),
        };
    }
    match path {
        WARNINGS => {
            let owner = owner_key(&caller);
            let now = chrono::Utc::now().timestamp();
            let res = match owner.as_deref() {
                Some(k) => with_conn(|conn| k2_core::llm_accounts::warnings::pending_for(conn, k, now)),
                None => Ok(Vec::new()),
            };
            match res {
                Ok(w) => ok(json!({"owner": owner.is_some(), "warnings": w})),
                Err(e) => wallet_err(e),
            }
        }
        LIST => match list_doc(human, key.as_deref(), default_change_blocked(&caller), may_install(&caller)) {
            Ok(v) => ok(v),
            Err(e) => wallet_err(e),
        },
        STATUS => {
            let id = params.get("id").map(String::as_str).unwrap_or("").trim();
            if id.is_empty() {
                return refuse(400, "bad_request", "id is required");
            }
            let tool = match opt_tool(&params.get("tool").cloned()) {
                Ok(t) => t,
                Err(r) => return r,
            };
            let res = with_conn(|conn| -> Result<Value, WalletError> {
                let e = wallet_core::lookup(conn, tool, id)?;
                let t = e.tool().ok_or_else(|| WalletError::UnknownTool(e.tool.clone()))?;
                let active = wallet_core::active_id(conn, t)?.as_deref() == Some(e.id.as_str());
                Ok(account_json(&e, active, human))
            });
            match res {
                Ok(a) => ok(json!({"account": a})),
                Err(e) => wallet_err(e),
            }
        }
        USAGE => {
            let res = with_conn(|conn| -> Result<Vec<Value>, WalletError> {
                let mut rows = Vec::new();
                for tool in Tool::ALL {
                    let active = wallet_core::active_id(conn, tool)?;
                    for e in wallet_core::list_for(conn, tool)? {
                        let is_active = active.as_deref() == Some(e.id.as_str());
                        rows.push(json!({
                            "accountId": e.id, "tool": e.tool, "label": e.label,
                            "active": is_active, "usage": usage_for(&e), "usageCheckedAt": e.usage_checked_at,
                        }));
                    }
                }
                Ok(rows)
            });
            match res {
                Ok(rows) => ok(json!({"rows": rows})),
                Err(e) => wallet_err(e),
            }
        }
        FOR => crate::llm_account_for::handle_get(params),
        STORAGE => {
            if !human {
                return refuse(403, "owner_only", "where saved logins live is shown to people only (Settings → Language Models)");
            }
            let items = params.get("items").map(String::as_str) != Some("0");
            ok(rt::storage_status(items))
        }
        AUTO_NEXT => {
            if !human {
                return refuse(403, "owner_only", "auto-rotate is shown to people only (Settings → Language Models → Subs / Tokens)");
            }
            match auto_next_doc(key.as_deref().unwrap_or(""), default_change_blocked(&caller)) {
                Ok(v) => ok(v),
                Err(e) => wallet_err(e),
            }
        }
        PINS => {
            let res = with_conn(|conn| -> Result<Vec<Value>, WalletError> {
                Ok(k2_core::llm_accounts::pins::list_pins(conn)?.iter().map(|p| pin_json(conn, p)).collect())
            });
            match res {
                Ok(p) => ok(json!({"pins": p})),
                Err(e) => wallet_err(e),
            }
        }
        LOGIN_STATUS => {
            if !human {
                return refuse(403, "owner_only", "sign-in terminals are visible to people only");
            }
            let id = params.get("loginId").map(String::as_str).unwrap_or("");
            match rt::view(id, key.as_ref().expect("human key")) {
                Some(v) => ok(json!({"login": rt::login_json(&v)})),
                None => refuse(404, "not_found", "no such sign-in (it may have finished more than 10 minutes ago)"),
            }
        }
        _ => handle_post(path, body, key.expect("human key"), may_install(&caller), ingress),
    }
}

fn handle_post(path: &str, body: &[u8], key: String, may_install: bool, ingress: &str) -> CliResponse {
    if path == FOR_REFRESH {
        return crate::llm_account_for::handle_refresh(body);
    }
    let b = match parse_body(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    match path {
        STORAGE_SET => {
            let Some(target) = b.storage.as_deref().and_then(k2_core::llm_accounts::slots::Storage::parse) else {
                return refuse(400, "bad_request", "storage must be \"files\" or \"vault\"");
            };
            match rt::set_storage(target, &key, ingress) {
                Ok(v) => ok(v),
                Err((code, err, hint)) => refuse(code, err, hint),
            }
        }
        ADD => {
            let tool = match tool_of(&b.tool) {
                Ok(t) => t,
                Err(r) => return r,
            };
            let label = match need(&b.label, "label") {
                Ok(l) => l.to_string(),
                Err(r) => return r,
            };
            if k2_core::airgap::enabled() {
                return wallet_err(WalletError::AirGap);
            }
            let entry = match with_conn(|conn| wallet::begin_new(conn, tool, &label, Some(&key))) {
                Ok(e) => e,
                Err(e) => return wallet_err(e),
            };
            let mode = rt::LoginMode::parse(b.mode.as_deref());
            match rt::start_login(&entry, true, state::NOT_SET_UP, mode, &key, may_install) {
                Ok(v) => {
                    audit("llm_accounts.add", &key, tool.as_str(), ingress);
                    let account = entry_json(&entry.id, true).unwrap_or(Value::Null);
                    ok(json!({"account": account, "login": rt::login_json(&v)}))
                }
                Err(e) => {
                    let _ = with_conn(|conn| wallet::discard_unfinished(conn, &entry.id));
                    login_err(e)
                }
            }
        }
        LOGIN => {
            let id = match need(&b.id, "id") {
                Ok(i) => i.to_string(),
                Err(r) => return r,
            };
            if k2_core::airgap::enabled() {
                return wallet_err(WalletError::AirGap);
            }
            if let Some(running) = rt::running_for(&id) {
                if let Some(v) = rt::view(&running, &key) {
                    let account = entry_json(&id, true).unwrap_or(Value::Null);
                    return ok(json!({"account": account, "login": rt::login_json(&v)}));
                }
            }
            let prev = match with_conn(|conn| wallet_core::lookup(conn, None, &id)) {
                Ok(e) => e.state,
                Err(e) => return wallet_err(e),
            };
            // Re-adding a token whose sign-in got swapped outside K2 always
            // works: that outside sign-in is saved as its own token first.
            let entry = match with_token_tool(&id, |conn| wallet::begin_relogin_settled(conn, &id, Some(&key))) {
                Ok((e, adopted)) => {
                    rt::notice_adopted(&adopted);
                    e
                }
                Err(e) => return wallet_err(e),
            };
            let mode = rt::LoginMode::parse(b.mode.as_deref());
            match rt::start_login(&entry, false, &prev, mode, &key, may_install) {
                Ok(v) => {
                    audit("llm_accounts.login", &key, &entry.tool, ingress);
                    let account = entry_json(&entry.id, true).unwrap_or(Value::Null);
                    ok(json!({"account": account, "login": rt::login_json(&v)}))
                }
                Err(e) => {
                    let _ = with_conn(|conn| {
                        wallet_core::update_meta(conn, &entry.id, &wallet_core::MetaUpdate { state: Some(prev.clone()), ..Default::default() })
                    });
                    login_err(e)
                }
            }
        }
        LOGIN_INPUT => {
            let id = match need(&b.login_id, "loginId") {
                Ok(i) => i.to_string(),
                Err(r) => return r,
            };
            let text = b.text.unwrap_or_default();
            // The pasted text is never logged or stored.
            match rt::input(&id, &text, &key) {
                Ok(()) => ok(json!({"ok": true})),
                Err((code, c, hint)) => refuse(code, c, hint),
            }
        }
        LOGIN_CANCEL => {
            let id = match need(&b.login_id, "loginId") {
                Ok(i) => i.to_string(),
                Err(r) => return r,
            };
            match rt::cancel(&id, &key) {
                Ok((v, None)) => ok(json!({"login": rt::login_json(&v)})),
                Ok((v, Some(note))) => ok(json!({"login": rt::login_json(&v), "note": note})),
                Err((code, c, hint)) => refuse(code, c, hint),
            }
        }
        SWITCH | NEXT => match run_switch(path == NEXT, &b, &key, ingress, &rt::DaemonRefresher, &[]) {
            Ok((out, _tool, warnings)) => {
                let account = entry_json(&out.to, true).unwrap_or(Value::Null);
                ok(json!({"switch": out, "account": account, "warnings": warnings, "note": rt::SWITCH_NOTE}))
            }
            Err(WalletError::NotFound(k)) if k == "no_next" => refuse(
                404,
                "no_next",
                "there is no other signed-in subscription for that tool; add one on Settings → Language Models → Subs / Tokens",
            ),
            Err(e) => wallet_err(e),
        },
        AUTO_NEXT_SET => {
            let tool = match tool_of(&b.tool) {
                Ok(t) => t,
                Err(r) => return r,
            };
            let Some(on) = b.on else {
                return refuse(400, "bad_request", "on (true or false) is required");
            };
            match set_auto_next(tool, on, b.confirm_token.as_deref(), &key, ingress) {
                Ok(v) => ok(v),
                Err(r) => r,
            }
        }
        ADD_KEY => {
            let tool = match tool_of(&b.tool) {
                Ok(t) => t,
                Err(r) => return r,
            };
            let label = match need(&b.label, "label") {
                Ok(l) => l.to_string(),
                Err(r) => return r,
            };
            // The key is never logged, echoed or returned.
            let key_text = b.key.clone().unwrap_or_default();
            match with_conn(|conn| k2_core::llm_accounts::pins::add_api_key(conn, tool, &label, &key_text, Some(&key))) {
                Ok(e) => {
                    audit("llm_accounts.add_key", &key, tool.as_str(), ingress);
                    crate::session_events::emit_llm_accounts_changed(Some(tool.as_str()));
                    ok(json!({"account": entry_json(&e.id, true).unwrap_or(Value::Null)}))
                }
                Err(e) => wallet_err(e),
            }
        }
        PIN => {
            let (kind, scope_id) = match scope_of(&b) {
                Ok(s) => s,
                Err(r) => return r,
            };
            let id = match need(&b.id, "id") {
                Ok(i) => i.to_string(),
                Err(r) => return r,
            };
            let tool = match opt_tool(&b.tool) {
                Ok(t) => t,
                Err(r) => return r,
            };
            use k2_core::llm_accounts::pins::{self as pins, ScopeKind};
            let chat = kind == ScopeKind::Session;
            let conversation = if chat { chat_conversation(&b, &scope_id) } else { None };
            let res = with_conn(|conn| {
                let p = if chat {
                    pins::pin_chat(conn, &scope_id, conversation.as_deref(), tool, &id, Some(&key))
                } else {
                    pins::pin(conn, kind, &scope_id, tool, &id, Some(&key))
                }?;
                let api = wallet_core::get(conn, &p.account_id)?.is_some_and(|e| e.is_api_key());
                Ok::<_, WalletError>((pin_json(conn, &p), api))
            });
            match res {
                Ok((p, api)) => {
                    audit("llm_accounts.pin", &key, &format!("{}:{}", kind.as_str(), p["tool"].as_str().unwrap_or("")), ingress);
                    crate::session_events::emit_llm_accounts_changed(p["tool"].as_str());
                    let note = match (chat, p["tool"] == "claude" && !api) {
                        (true, true) => concat!("This chat runs on this token from its next start (Refresh restarts it now). ", product_name!(), " copies its Claude history to this subscription first."),
                        (true, false) => "This chat runs on this token from its next start (Refresh restarts it now).",
                        (false, true) => "This chat's Claude history will stay with this subscription. New chats use this token; a resumed chat keeps the token it started on.",
                        (false, false) => "New chats use this token; a resumed chat keeps the token it started on.",
                    };
                    ok(json!({"pin": p, "note": note}))
                }
                Err(e) => wallet_err(e),
            }
        }
        UNPIN => {
            let (kind, scope_id) = match scope_of(&b) {
                Ok(s) => s,
                Err(r) => return r,
            };
            let tool = match tool_of(&b.tool) {
                Ok(t) => t,
                Err(r) => return r,
            };
            use k2_core::llm_accounts::pins::{self as pins, ScopeKind};
            let conversation = if kind == ScopeKind::Session { chat_conversation(&b, &scope_id) } else { None };
            match with_conn(|conn| {
                if kind == ScopeKind::Session {
                    pins::unpin_chat(conn, &scope_id, conversation.as_deref(), tool)
                } else {
                    pins::unpin(conn, kind, &scope_id, tool)
                }
            }) {
                Ok(removed) => {
                    audit("llm_accounts.unpin", &key, tool.as_str(), ingress);
                    crate::session_events::emit_llm_accounts_changed(Some(tool.as_str()));
                    ok(json!({"unpinned": removed}))
                }
                Err(e) => wallet_err(e),
            }
        }
        RENAME => {
            let id = match need(&b.id, "id") {
                Ok(i) => i.to_string(),
                Err(r) => return r,
            };
            let label = match need(&b.label, "label") {
                Ok(l) => l.to_string(),
                Err(r) => return r,
            };
            match with_conn(|conn| wallet_core::rename(conn, &id, &label)) {
                Ok(e) => {
                    crate::session_events::emit_llm_accounts_changed(Some(&e.tool));
                    ok(json!({"account": entry_json(&e.id, true).unwrap_or(Value::Null)}))
                }
                Err(e) => wallet_err(e),
            }
        }
        REMOVE => {
            let id = match need(&b.id, "id") {
                Ok(i) => i.to_string(),
                Err(r) => return r,
            };
            if rt::running_for(&id).is_some() {
                return refuse(409, "busy", "a sign-in is running for that subscription; cancel it first");
            }
            // `clearDefault`: the person confirmed removing the server
            // default API token, leaving no default (Admin and above,
            // checked in `handle`).
            let res = if b.clear_default == Some(true) {
                with_token_tool(&id, |conn| wallet::remove_clearing_default(conn, &id, Some(&key)))
            } else {
                with_token_tool(&id, |conn| wallet::remove(conn, &id))
            };
            match res {
                Ok(out) => {
                    audit("llm_accounts.remove", &key, &out.id, ingress);
                    crate::session_events::emit_llm_accounts_changed(None);
                    ok(json!({"removed": out}))
                }
                Err(e) => wallet_err(e),
            }
        }
        CLEAR_DEFAULT => {
            let tool = match tool_of(&b.tool) {
                Ok(t) => t,
                Err(r) => return r,
            };
            match rt::with_tool_db(tool, rt::ROUTE_TOOL_WAIT, "clearing the server default", |conn| wallet::clear_default(conn, tool, Some(&key))) {
                Ok(out) => {
                    if out.cleared.is_some() {
                        let line = format!(
                            "{} default {} → {}",
                            tool.as_str(),
                            out.cleared_label.as_deref().unwrap_or("(none)"),
                            out.now_default_label.as_deref().unwrap_or("(none)")
                        );
                        k2_core::log_debug!("llm: {line} by {key}");
                        audit("llm_accounts.clear_default", &key, &line, ingress);
                    }
                    crate::session_events::emit_llm_accounts_changed(Some(tool.as_str()));
                    ok(json!({"cleared": out, "note": rt::SWITCH_NOTE}))
                }
                Err(e) => wallet_err(e),
            }
        }
        REFRESH => {
            let ids: Vec<String> = match b.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(id) => match with_conn(|conn| wallet_core::lookup(conn, opt_tool(&b.tool).ok().flatten(), id)) {
                    Ok(e) => vec![e.id],
                    Err(e) => return wallet_err(e),
                },
                None => with_conn(|conn| wallet_core::list(conn))
                    .map(|v| v.into_iter().map(|e| e.id).collect())
                    .unwrap_or_default(),
            };
            let mut out = Vec::new();
            // Who is live, without the network (LT-A5/A6): a sign-in made
            // outside K2 shows as its own token, never as the default's.
            for tool in Tool::SUBSCRIPTION {
                rt::reconcile_tool_with(tool, false, None);
            }
            // Every token's usage at most once a minute (the page asks on
            // open); one named token always.
            let all = b.id.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none();
            let single = crate::usage_store::single_record_on();
            let want_usage = b.usage.unwrap_or(false) && (single || !all || usage_refresh_allowed());
            for id in &ids {
                if rt::running_for(id).is_some() {
                    continue;
                }
                let e = match with_conn(|conn| wallet::recheck(conn, id)) {
                    Ok(e) => e,
                    Err(e) => return wallet_err(e),
                };
                if !single && want_usage && e.state == state::SIGNED_IN {
                    if let Err(err) = rt::probe_idle_usage(&e) {
                        k2_core::log_debug!("[llm-accounts] usage {}: {err}", e.id);
                    }
                }
            }
            if single && want_usage {
                // One request per token, in parallel, 12 s overall (U10).
                use crate::usage_refresh::{request_many, Why, PERSON_WAIT};
                request_many(&ids, Why::Person, PERSON_WAIT);
            }
            if !single && want_usage && !k2_core::airgap::enabled() {
                // The live tokens: the shared probe (top-bar chip), which
                // also records each reading on the token it belongs to.
                let _ = crate::subscription_usage::handle_refresh();
            }
            for id in &ids {
                if let Ok(v) = entry_json(id, true) {
                    out.push(v);
                }
            }
            crate::session_events::emit_llm_accounts_changed(None);
            ok(json!({"accounts": out, "usageChecked": want_usage}))
        }
        _ => CliResponse::not_found(),
    }
}

#[cfg(test)]
mod tests {
    //! The switch never waits on the network while holding the daemon's
    //! database: a slow vendor answer must not stall a concurrent DB read,
    //! and a change made meanwhile aborts the switch (`changed`). Temp
    //! HOME; the process-wide test DB (the concurrent reader must hit the
    //! SAME lock the switch would hold), with this test's Claude rows
    //! cleared before and after; a fake vendor, no network.

    use std::sync::{mpsc, Mutex};
    use std::time::{Duration, Instant};

    use k2_core::llm_accounts::identity::AccountIdentity;
    use k2_core::llm_accounts::store;

    use super::*;

    const MARKER: &str = "K2TEST_SECRET_MARKER";
    const SLOW: Duration = Duration::from_millis(1500);

    struct SlowVendor {
        entered: Mutex<mpsc::Sender<()>>,
    }

    impl wallet::Refresher for SlowVendor {
        fn refresh(&self, _tool: Tool, _id: &str) -> Result<(), String> {
            panic!("no refresh expected: every fake token is far from expiry");
        }
        fn identify(&self, _tool: Tool, b: &[u8]) -> Option<AccountIdentity> {
            let _ = self.entered.lock().unwrap().send(());
            std::thread::sleep(SLOW);
            let v: Value = serde_json::from_slice(b).unwrap();
            let at = v["claudeAiOauth"]["accessToken"].as_str().unwrap();
            let who = if at.ends_with("-a") { "a" } else { "b" };
            Some(AccountIdentity {
                account_uuid: Some(format!("uuid-{who}")),
                email: Some(format!("{who}@example.test")),
                org_uuid: None,
            })
        }
    }

    fn cred(tag: &str) -> String {
        format!(r#"{{"claudeAiOauth":{{"accessToken":"{MARKER}-at-{tag}","refreshToken":"{MARKER}-rt-{tag}","expiresAt":4102444800000}}}}"#)
    }

    fn clear_claude_rows() {
        with_conn(|conn| {
            conn.execute("DELETE FROM llm_active WHERE tool = 'claude'", []).unwrap();
            conn.execute("DELETE FROM llm_accounts WHERE tool = 'claude'", []).unwrap();
        });
    }

    /// Live = A (imported); B signed in to its slot with B's profile.
    fn setup(home: &std::path::Path) -> (String, String) {
        clear_claude_rows();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(home.join(".claude/.credentials.json"), cred("a")).unwrap();
        std::fs::write(home.join(".claude.json"), r#"{"oauthAccount":{"accountUuid":"uuid-a","emailAddress":"a@example.test"}}"#).unwrap();
        let a = with_conn(|conn| wallet::import_live(conn, Tool::Claude, None)).unwrap().unwrap();
        let b = with_conn(|conn| wallet_core::create(conn, Tool::Claude, "b", None)).unwrap();
        let dir = store::slot_dir(Tool::Claude, &b.id);
        store::ensure_private_dir(&dir).unwrap();
        std::fs::write(dir.join(".credentials.json"), cred("b")).unwrap();
        std::fs::write(dir.join(".claude.json"), r#"{"oauthAccount":{"accountUuid":"uuid-b","emailAddress":"b@example.test"}}"#).unwrap();
        with_conn(|conn| {
            wallet_core::update_meta(conn, &b.id, &wallet_core::MetaUpdate { state: Some(state::SIGNED_IN.into()), ..Default::default() })
        })
        .unwrap();
        (a.id, b.id)
    }

    type SwitchResult = Result<(wallet::SwitchOutcome, Tool, Vec<String>), WalletError>;

    /// The switch on its own thread, on the calling test's scoped DB (the
    /// test holds one: in a run of every test in one process, the shared
    /// DB is busy with other tests' work, and a read timed against the
    /// vendor call would also wait on theirs).
    fn start_switch(b_id: &str) -> (mpsc::Receiver<()>, std::thread::JoinHandle<SwitchResult>) {
        let (tx, rx) = mpsc::channel();
        let body = Body { id: Some(b_id.to_string()), ..Default::default() };
        let db = k2_core::db::scoped_handle_for_test().expect("the test holds a scoped DB");
        let handle = std::thread::spawn(move || {
            let vendor = SlowVendor { entered: Mutex::new(tx) };
            k2_core::db::with_scoped_handle(db, || switch_two_phase(false, &body, "owner-token", &vendor, &[]))
        });
        (rx, handle)
    }

    #[test]
    fn the_database_is_free_while_the_vendor_answers_slowly() {
        let home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (_a, b) = setup(home.path());
        let (entered, switching) = start_switch(&b);
        entered.recv_timeout(Duration::from_secs(10)).expect("the switch asked the vendor");
        // Mid-call: a DB read on another thread must not wait for it.
        let t0 = Instant::now();
        let n: i64 = with_conn(|conn| conn.query_row("SELECT COUNT(*) FROM llm_accounts WHERE tool = 'claude'", [], |r| r.get(0)))
            .unwrap();
        let waited = t0.elapsed();
        assert_eq!(n, 2);
        assert!(waited < Duration::from_millis(400), "a DB read waited {waited:?} on the vendor call");
        let (out, tool, _) = switching.join().unwrap().expect("switch");
        assert_eq!(tool, Tool::Claude);
        assert_eq!(out.to, b);
        assert_eq!(out.verified_by, Some(k2_core::llm_accounts::identity::Source::Vendor));
        assert_eq!(std::fs::read_to_string(home.path().join(".claude/.credentials.json")).unwrap(), cred("b"));
        clear_claude_rows();
    }

    #[test]
    fn a_change_while_the_vendor_answers_aborts_with_changed() {
        let home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (a, b) = setup(home.path());
        let (entered, switching) = start_switch(&b);
        entered.recv_timeout(Duration::from_secs(10)).expect("the switch asked the vendor");
        // Another switch landed meanwhile (the default's generation moved).
        with_conn(|conn| conn.execute("UPDATE llm_active SET switched_at = switched_at + 7 WHERE tool = 'claude'", [])).unwrap();
        let err = switching.join().unwrap().expect_err("must abort");
        assert_eq!(err.code(), "changed", "{err}");
        assert!(err.to_string().contains("try again"), "{err}");
        assert_eq!(std::fs::read_to_string(home.path().join(".claude/.credentials.json")).unwrap(), cred("a"), "live untouched");
        assert_eq!(std::fs::read_to_string(store::slot_cred_path(Tool::Claude, &a)).unwrap(), cred("a"), "A's slot untouched");
        let active = with_conn(|conn| wallet_core::active_id(conn, Tool::Claude)).unwrap();
        assert_eq!(active.as_deref(), Some(a.as_str()));
        clear_claude_rows();
    }

    // ── #7: the server default is Admin and above ────────────────────

    fn login(name: &str, role: k2_core::connect_users::Role) -> Caller {
        k2_core::connect_users::add_user(name, "password123").expect("add_user");
        if role != k2_core::connect_users::Role::Member {
            k2_core::connect_users::set_role(name, role).expect("set_role");
        }
        Caller::Login { username: name.into() }
    }

    fn agent() -> Caller {
        Caller::Agent(crate::sidecar_routes::AgentCaller {
            project_id: "ws-test".into(),
            map_key: None,
            args: vec![],
            sandboxed: false,
        })
    }

    fn call(path: &str, caller: Caller, body: &str) -> (String, Value) {
        let r = handle(path, caller, body.as_bytes(), &HashMap::new(), "test");
        (r.status.to_string(), serde_json::from_str(&r.body).expect("json body"))
    }

    #[test]
    fn a_member_cannot_change_the_server_default_but_admin_and_owner_can() {
        use k2_core::connect_users::Role;
        let _home = crate::test_support::TempHome::new();
        clear_claude_rows();
        let member = login("llmdef_member", Role::Member);
        let admin = login("llmdef_admin", Role::Admin);
        let owner_login = login("llmdef_owner", Role::Owner);
        let body = r#"{"id":"acc_nope","tool":"claude"}"#;
        for path in [SWITCH, NEXT] {
            let (st, v) = call(path, member.clone(), body);
            assert_eq!(st, "403 Forbidden", "{path}: {v}");
            assert_eq!(v["error"]["code"], "admin_required", "{path}: {v}");
            assert_eq!(v["error"]["hint"], DEFAULT_CHANGE_ADMIN_REASON, "{v}");
            // Admin, an Owner login and the owner token clear the gate and
            // get the wallet's own answer (no such token / no next).
            for c in [admin.clone(), owner_login.clone(), Caller::Owner] {
                let (st, v) = call(path, c.clone(), body);
                assert_ne!(v["error"]["code"], "admin_required", "{path} {c:?}: {st} {v}");
                assert_eq!(st, "404 Not Found", "{path} {c:?}: {v}");
            }
        }
        // The list stays readable for a Member and says why the control is off.
        let (st, v) = call(LIST, member, "");
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(v["canChangeDefault"], false, "{v}");
        assert_eq!(v["changeDefaultReason"], DEFAULT_CHANGE_ADMIN_REASON);
        for c in [admin, owner_login, Caller::Owner] {
            let (st, v) = call(LIST, c.clone(), "");
            assert_eq!(st, "200 OK", "{v}");
            assert_eq!(v["canChangeDefault"], true, "{c:?}: {v}");
            assert!(v["changeDefaultReason"].is_null(), "{c:?}: {v}");
        }
    }

    // ── A sign-in that would install a CLI is Admin and above ────────

    #[cfg(unix)]
    /// Puts the real installer back when a test ends (even on a panic).
    struct RealInstaller;

    #[cfg(unix)]
    impl Drop for RealInstaller {
        fn drop(&mut self) {
            rt::set_cli_installer_for_tests(None);
        }
    }

    #[cfg(unix)]
    /// The installer seam counts its runs and installs nothing.
    fn counting_installer() -> (std::sync::Arc<std::sync::atomic::AtomicUsize>, RealInstaller) {
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = ran.clone();
        rt::set_cli_installer_for_tests(Some(std::sync::Arc::new(move |_program: &str| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("fake installer: nothing installed".to_string())
        })));
        (ran, RealInstaller)
    }

    #[cfg(unix)]
    fn wait_for_quiet() {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while rt::login_watchers() > 0 {
            assert!(std::time::Instant::now() < deadline, "the install thread never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    fn claude_doc(v: &Value) -> Value {
        v["tools"].as_array().expect("tools").iter().find(|t| t["tool"] == "claude").cloned().expect("claude")
    }

    #[cfg(unix)]
    #[test]
    fn only_an_admin_or_the_owner_starts_an_install_at_sign_in() {
        use k2_core::connect_users::Role;
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::test_support::TempHome::new();
        clear_claude_rows();
        // Claude is missing from the only place the login terminal looks.
        let shims = k2_core::test_env::AgentShim::install();
        std::fs::remove_file(shims.dir().join("claude")).unwrap();
        let (ran, _real) = counting_installer();
        let member = login("llminst_member", Role::Member);
        let admin = login("llminst_admin", Role::Admin);
        let owner_login = login("llminst_owner", Role::Owner);

        let (st, v) = call(ADD, member.clone(), r#"{"tool":"claude","label":"m1","mode":"other_device"}"#);
        assert_eq!(st, "403 Forbidden", "{v}");
        assert_eq!(v["error"]["code"], "admin_required", "{v}");
        assert_eq!(v["error"]["hint"], "Ask an Admin to install Claude.", "{v}");
        let (st, v) = call(LIST, member.clone(), "");
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(claude_doc(&v)["installed"], false, "{v}");
        assert_eq!(claude_doc(&v)["install"], false, "a Member's sign-in never installs: {v}");
        assert!(claude_doc(&v)["accounts"].as_array().unwrap().is_empty(), "no half-made token: {v}");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(rt::login_watchers(), 0, "nothing started in the background");
        assert_eq!(ran.load(SeqCst), 0, "the installer never ran for a Member");

        for (c, label) in [(admin, "a1"), (owner_login, "ol1"), (Caller::Owner, "o1")] {
            let before = ran.load(SeqCst);
            let (st, v) = call(LIST, c.clone(), "");
            assert_eq!(st, "200 OK", "{v}");
            assert_eq!(claude_doc(&v)["install"], true, "{c:?}: {v}");
            let (st, v) = call(ADD, c.clone(), &format!(r#"{{"tool":"claude","label":"{label}","mode":"other_device"}}"#));
            assert_eq!(st, "200 OK", "{c:?}: {v}");
            assert_eq!(v["login"]["state"], "installing", "{c:?}: {v}");
            wait_for_quiet();
            assert_eq!(ran.load(SeqCst), before + 1, "{c:?}: the install ran once");
        }
        clear_claude_rows();
    }

    /// The sign-in warning pop-up is for the server's owners only: the
    /// owner token and Owner logins get it, and put it away each for
    /// themselves; an Admin, a Member and agents get none and can't.
    #[test]
    fn sign_in_warnings_are_served_to_owners_only_and_put_away_per_owner() {
        use k2_core::connect_users::Role;
        let _home = crate::test_support::TempHome::new();
        clear_claude_rows();
        let member = login("llmwarn_member", Role::Member);
        let admin = login("llmwarn_admin", Role::Admin);
        let owner_login = login("llmwarn_owner", Role::Owner);
        let now = chrono::Utc::now().timestamp();
        let ends = now + 3600;
        let id = with_conn(|conn| {
            let e = wallet_core::create(conn, Tool::Claude, "JeffsToken", None).expect("create");
            wallet_core::update_meta(conn, &e.id, &wallet_core::MetaUpdate {
                state: Some(state::SIGNED_IN.into()),
                sign_in_ends_at: Some(Some(ends)),
                ..Default::default()
            })
            .expect("meta");
            e.id
        });
        let steps = |c: Caller| -> Vec<(String, String)> {
            let (st, v) = call(WARNINGS, c, "");
            assert_eq!(st, "200 OK", "{v}");
            v["warnings"].as_array().expect("warnings").iter().map(|w| (w["label"].as_str().unwrap().to_string(), w["step"].as_str().unwrap().to_string())).collect()
        };
        for c in [Caller::Owner, owner_login.clone()] {
            assert_eq!(steps(c), vec![("JeffsToken".to_string(), "2h".to_string())]);
        }
        for c in [admin.clone(), member.clone(), agent()] {
            let (_, v) = call(WARNINGS, c.clone(), "");
            assert_eq!(v["owner"], false, "{c:?}: {v}");
            assert_eq!(v["warnings"], json!([]), "{c:?}: {v}");
        }
        let body = format!(r#"{{"id":"{id}","step":"2h","epoch":{ends}}}"#);
        for c in [admin, member] {
            let (st, v) = call(WARNINGS_DISMISS, c, &body);
            assert_eq!(st, "403 Forbidden", "{v}");
            assert_eq!(v["error"]["code"], "owner_only");
        }
        let (st, v) = call(WARNINGS_DISMISS, Caller::Owner, &body);
        assert_eq!(st, "200 OK", "{v}");
        assert!(steps(Caller::Owner).is_empty(), "put away for the owner token");
        assert_eq!(steps(owner_login).len(), 1, "still there for the other owner");
        let (st, _) = call(WARNINGS_DISMISS, Caller::Owner, r#"{"id":"x"}"#);
        assert_eq!(st, "400 Bad Request");
        clear_claude_rows();
    }

    /// Signing the server default in again is Admin and above (it changes
    /// the account every chat on Server default uses), also in the warning
    /// window before its sign-in ends; another token's sign-in is not.
    /// Air-gap stops each allowed call right after the rule, before any
    /// sign-in starts.
    #[test]
    fn signing_in_the_server_default_again_is_admin_and_above() {
        use k2_core::connect_users::Role;
        let home = crate::test_support::TempHome::new();
        let (a, b) = setup(home.path());
        // The default's live sign-in ends in two days (inside the window).
        let ends_ms = (chrono::Utc::now().timestamp() + 2 * 86_400) * 1000;
        std::fs::write(
            home.path().join(".claude/.credentials.json"),
            format!(r#"{{"claudeAiOauth":{{"accessToken":"{MARKER}-at-a","refreshToken":"{MARKER}-rt-a","expiresAt":4102444800000,"refreshTokenExpiresAt":{ends_ms}}}}}"#),
        )
        .unwrap();
        let member = login("llmrelogin_member", Role::Member);
        let admin = login("llmrelogin_admin", Role::Admin);
        k2_core::airgap::set_setting_enabled(true);
        let on_default = format!(r#"{{"id":"{a}"}}"#);
        let (st, v) = call(LOGIN, member.clone(), &on_default);
        assert_eq!(st, "403 Forbidden", "{v}");
        assert_eq!(v["error"]["code"], "admin_required", "{v}");
        for c in [admin, Caller::Owner] {
            let (st, v) = call(LOGIN, c.clone(), &on_default);
            assert_ne!(v["error"]["code"], "admin_required", "{c:?}: {st} {v}");
            assert_eq!(v["error"]["code"], "airgap", "{c:?}: past the rule: {st} {v}");
        }
        // Another token: a Member's sign-in is as before.
        let (st, v) = call(LOGIN, member, &format!(r#"{{"id":"{b}"}}"#));
        assert_eq!(v["error"]["code"], "airgap", "past the rule: {st} {v}");
        k2_core::airgap::set_setting_enabled(false);
        clear_claude_rows();
    }

    #[test]
    fn an_agent_passport_stays_read_only() {
        let _home = crate::test_support::TempHome::new();
        let (st, v) = call(LIST, agent(), "");
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(v["canChangeDefault"], false, "{v}");
        assert_eq!(v["changeDefaultReason"], DEFAULT_CHANGE_AGENT_REASON);
        for path in [SWITCH, NEXT, ADD, REMOVE, PIN, CLEAR_DEFAULT] {
            let (st, v) = call(path, agent(), r#"{"id":"acc_nope","tool":"claude"}"#);
            assert_eq!(st, "403 Forbidden", "{path}: {v}");
            assert_eq!(v["error"]["code"], "owner_only", "{path}: {v}");
        }
    }

    /// Smoke r6: the only token (an API token) is the server default.
    /// Clearing the default is Admin and above (the wallet rule for the
    /// default); a plain remove says how; with the confirm it goes, and
    /// the tool is left with no default.
    #[test]
    fn the_server_default_api_token_can_be_cleared_and_removed_by_an_admin() {
        use k2_core::connect_users::Role;
        let _home = crate::test_support::TempHome::new();
        clear_claude_rows();
        let member = login("llmclr_member", Role::Member);
        let admin = login("llmclr_admin", Role::Admin);
        let key = with_conn(|conn| {
            let k = k2_core::llm_accounts::pins::add_api_key(conn, Tool::Claude, "smokekey", "sk-test-0123456789abcdef", None).unwrap();
            wallet::switch(conn, Tool::Claude, &k.id, Some("owner"), None).unwrap();
            k.id
        });
        let active = || with_conn(|conn| wallet_core::active_id(conn, Tool::Claude)).unwrap();
        assert_eq!(active().as_deref(), Some(key.as_str()));
        // A Member: refused on both ways of clearing, and on a plain remove
        // (0.46.20: the token isn't one they added).
        let (st, v) = call(CLEAR_DEFAULT, member.clone(), r#"{"tool":"claude"}"#);
        assert_eq!((st.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("admin_required")), "{v}");
        let clear_body = format!(r#"{{"id":"{key}","clearDefault":true}}"#);
        let (st, v) = call(REMOVE, member.clone(), &clear_body);
        assert_eq!((st.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("admin_required")), "{v}");
        let (st, v) = call(REMOVE, member, &format!(r#"{{"id":"{key}"}}"#));
        assert_eq!((st.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("admin_required")), "{v}");
        assert_eq!(active().as_deref(), Some(key.as_str()), "nothing changed");
        // An Admin's plain remove is refused by the wallet with the way out.
        let (st, v) = call(REMOVE, admin.clone(), &format!(r#"{{"id":"{key}"}}"#));
        assert_eq!(st, "409 Conflict", "{v}");
        assert_eq!(v["error"]["code"], "active_login");
        assert!(v["error"]["hint"].as_str().unwrap().contains("--clear-default"), "{v}");
        assert_eq!(active().as_deref(), Some(key.as_str()), "nothing changed");
        // An Admin clears the default: no default for Claude.
        let (st, v) = call(CLEAR_DEFAULT, admin.clone(), r#"{"tool":"claude"}"#);
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(v["cleared"]["cleared"], json!(key));
        assert!(v["cleared"]["nowDefault"].is_null(), "{v}");
        assert_eq!(active(), None);
        let (_, v) = call(LIST, admin.clone(), "");
        let claude = v["tools"].as_array().unwrap().iter().find(|t| t["tool"] == "claude").unwrap().clone();
        assert!(claude["activeId"].is_null(), "{claude}");
        // Back to default, then removed in one step with the confirm.
        with_conn(|conn| wallet::switch(conn, Tool::Claude, &key, Some("owner"), None)).unwrap();
        let (st, v) = call(REMOVE, admin, &clear_body);
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(v["removed"]["id"], json!(key));
        assert_eq!(active(), None);
        clear_claude_rows();
    }

    // ── Saved logins in the vault (prd-llm-logins-in-vault-v1) ───────

    /// Puts the storage switch back to the default even when an assert
    /// fails, so no other test in this binary runs in vault mode.
    struct StorageReset;
    impl Drop for StorageReset {
        fn drop(&mut self) {
            k2_core::llm_accounts::slots::set_setting(None);
        }
    }

    #[test]
    fn an_admin_moves_saved_logins_into_the_vault_and_back_with_nothing_lost() {
        use k2_core::connect_users::Role;
        use k2_core::llm_accounts::slots;
        use k2_core::sealed_slots::{SealedState, SecretSealer};
        let home = crate::test_support::TempHome::new();
        let _reset = StorageReset;
        crate::vault::ensure_test_vault();
        slots::install_sealer(std::sync::Arc::new(crate::vault::sealer::VaultSealer));
        slots::set_setting(None);
        let (a, b) = setup(home.path());
        let member = login("llmsto_member", Role::Member);
        let admin = login("llmsto_admin", Role::Admin);

        // Who may: Admin and Owner flip it; a Member and a passport can't;
        // a passport can't even read it.
        let (st, v) = call(STORAGE_SET, member.clone(), r#"{"storage":"vault"}"#);
        assert_eq!((st.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("admin_required")), "{v}");
        assert_eq!(v["error"]["hint"], STORAGE_ADMIN_REASON);
        for path in [STORAGE, STORAGE_SET] {
            let (st, v) = call(path, agent(), r#"{"storage":"vault"}"#);
            assert_eq!((st.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("owner_only")), "{path}: {v}");
        }
        let (st, v) = call(STORAGE_SET, admin.clone(), r#"{"storage":"both"}"#);
        assert_eq!(st, "400 Bad Request", "{v}");
        let (st, v) = call(STORAGE, member, "");
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(v["storage"], "files");
        assert_eq!(v["source"], "default");
        assert_eq!(slots::storage(), slots::Storage::Files, "a refusal changed nothing");

        // To the vault: every saved login sealed, the files kept.
        let (st, v) = call(STORAGE_SET, admin.clone(), r#"{"storage":"vault"}"#);
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(v["storage"], "vault");
        assert_eq!(v["source"], "setting");
        assert_eq!(v["vaultOpen"], true, "{v}");
        assert_eq!(v["wipesPlainCopies"], false);
        assert!(v["sync"]["sealed"].as_u64().unwrap() >= 2, "{v}");
        assert!(!v.to_string().contains(MARKER), "a token reached a route answer");
        assert_eq!(k2_core::app_settings::load().llm_accounts_storage, "vault", "persisted");
        let sealer = crate::vault::sealer::VaultSealer;
        assert_eq!(sealer.get_sealed(&slots::addr(Tool::Claude, &b)).unwrap().unwrap(), cred("b").into_bytes());
        assert_eq!(sealer.get_sealed(&slots::addr(Tool::Claude, &a)).unwrap().unwrap(), cred("a").into_bytes());
        assert_eq!(std::fs::read_to_string(store::slot_cred_path(Tool::Claude, &b)).unwrap(), cred("b"), "file kept");
        // The vault never reveals a system item, even to the owner.
        let (st, v) = call(STORAGE, Caller::Owner, "");
        assert_eq!(st, "200 OK", "{v}");
        assert!(!v.to_string().contains(MARKER));
        let item = v["items"].as_array().unwrap().iter().find(|i| i["id"] == json!(b)).unwrap().clone();
        assert_eq!((&item["file"], &item["vault"], &item["inStep"]), (&json!(true), &json!("active"), &json!(true)), "{item}");
        // A plain settings write can't flip it around the audit.
        let r = crate::settings_routes::handle_settings_update(br#"{"llmAccountsStorage":"files"}"#, crate::settings_routes::SettingsActor::Owner);
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert_eq!(slots::storage(), slots::Storage::Vault);

        // Work in vault mode: switch to B, then remove A (kept disabled).
        let body = Body { id: Some(b.clone()), ..Default::default() };
        let vendor = NoVendor;
        switch_two_phase(false, &body, "owner-token", &vendor, &[]).expect("switch in vault mode");
        assert_eq!(std::fs::read_to_string(home.path().join(".claude/.credentials.json")).unwrap(), cred("b"));
        let (st, v) = call(REMOVE, admin.clone(), &format!(r#"{{"id":"{a}"}}"#));
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(sealer.sealed_state(&slots::addr(Tool::Claude, &a)).unwrap(), Some(SealedState::Disabled));

        // Back to files: instant, nothing lost.
        let (st, v) = call(STORAGE_SET, admin, r#"{"storage":"files"}"#);
        assert_eq!(st, "200 OK", "{v}");
        assert_eq!(v["storage"], "files");
        assert_eq!(v["export"]["failed"], json!([]), "{v}");
        assert_eq!(slots::storage(), slots::Storage::Files);
        let removed = std::fs::read_dir(store::removed_root()).unwrap().flatten().find(|d| d.file_name().to_string_lossy().contains(&a)).expect("A in Trash");
        assert_eq!(std::fs::read_to_string(removed.path().join(".credentials.json")).unwrap(), cred("a"), "A's file kept in Trash");
        clear_claude_rows();
    }

    // ── A token's usage is served decorated (sewlab 10-28) ───────────

    /// A stored reading as the probe saves it: `used` only; the served
    /// fields (`usedPercent`, `resetPassed`, …) are left at their defaults.
    fn stored_reading(session_resets: &str, weekly_resets: &str) -> String {
        use crate::subscription_usage::{window, HarnessUsage};
        let row = HarnessUsage {
            harness: "claude".into(),
            plan: "max".into(),
            windows: vec![
                window("five_hour", "Session", "session", 0.42, session_resets.into(), Some(5 * 3600)),
                window("seven_day", "Weekly", "weekly", 0.84, weekly_resets.into(), Some(7 * 86_400)),
            ],
            checked_at: "2026-10-28T08:00:00Z".into(),
            status: "ok".into(),
            ..Default::default()
        };
        let text = serde_json::to_string(&row).expect("serialise the stored row");
        let stored: Value = serde_json::from_str(&text).expect("stored row is json");
        assert_eq!(stored["windows"][1]["usedPercent"], json!(0.0), "precondition: the stored row is undecorated");
        assert_eq!(stored["windows"][0]["resetPassed"], json!(false), "precondition: the stored row is undecorated");
        text
    }

    fn call_with(path: &str, params: &[(&str, &str)]) -> Value {
        let params: HashMap<String, String> = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let r = handle(path, Caller::Owner, b"", &params, "test");
        assert_eq!(r.status, "200 OK", "{path}: {}", r.body);
        serde_json::from_str(&r.body).expect("json body")
    }

    fn window_named<'a>(usage: &'a Value, label: &str) -> &'a Value {
        usage["windows"]
            .as_array()
            .expect("usage.windows is an array")
            .iter()
            .find(|w| w["label"] == json!(label))
            .expect("the window is served")
    }

    fn pct(w: &Value) -> f64 {
        w["usedPercent"].as_f64().expect("usedPercent is a number")
    }

    #[test]
    fn status_list_and_usage_serve_used_percent_and_reset_passed_from_the_stored_row() {
        let _home = crate::test_support::TempHome::new();
        clear_claude_rows();
        // Session's reset is past; Weekly's is still ahead.
        let past = "2020-01-01T00:00:00Z";
        let future = "2099-01-07T00:00:00Z";
        let id = with_conn(|conn| {
            let e = wallet_core::create(conn, Tool::Claude, "afsrow", None).expect("create");
            wallet_core::update_meta(
                conn,
                &e.id,
                &wallet_core::MetaUpdate {
                    state: Some(state::SIGNED_IN.into()),
                    usage_json: Some(stored_reading(past, future)),
                    usage_checked_at: Some(1_800_000_000),
                    ..Default::default()
                },
            )
            .expect("store the reading");
            e.id
        });

        let check = |usage: &Value, from: &str| {
            let weekly = window_named(usage, "Weekly");
            assert_eq!(pct(weekly), 84.0, "{from}: weekly usedPercent: {usage}");
            assert_eq!(weekly["used"].as_f64().expect("used"), 0.84, "{from}: {usage}");
            assert_eq!(weekly["resetPassed"], json!(false), "{from}: a future resetsAt is not passed: {usage}");
            assert_eq!(weekly["windowStart"], json!("2098-12-31T00:00:00+00:00"), "{from}: {usage}");
            assert_eq!(weekly["chip"], json!(true), "{from}: {usage}");
            let session = window_named(usage, "Session");
            assert_eq!(pct(session), 42.0, "{from}: session usedPercent: {usage}");
            assert_eq!(session["resetPassed"], json!(true), "{from}: a past resetsAt is passed: {usage}");
            assert_eq!(usage["state"], json!("ok"), "{from}: {usage}");
            assert_eq!(usage["source"], json!("probe"), "{from}: {usage}");
            // The chip skips the reset Session window: Weekly's 84.
            assert_eq!(usage["maxPercent"], json!(84), "{from}: {usage}");
        };

        let v = call_with(STATUS, &[("id", id.as_str())]);
        check(&v["account"]["usage"], "status");

        let v = call_with(LIST, &[]);
        let claude = v["tools"].as_array().expect("tools").iter().find(|t| t["tool"] == "claude").expect("claude").clone();
        let acct = claude["accounts"].as_array().expect("accounts").iter().find(|a| a["id"] == json!(id)).expect("listed").clone();
        check(&acct["usage"], "list");

        let v = call_with(USAGE, &[]);
        let row = v["rows"].as_array().expect("rows").iter().find(|r| r["accountId"] == json!(id)).expect("usage row").clone();
        check(&row["usage"], "usage");

        // Both resets ahead: neither window is passed; both reset: both are.
        for (session_at, weekly_at, passed) in [(future, future, false), (past, past, true)] {
            with_conn(|conn| {
                wallet_core::update_meta(
                    conn,
                    &id,
                    &wallet_core::MetaUpdate { usage_json: Some(stored_reading(session_at, weekly_at)), ..Default::default() },
                )
            })
            .expect("store the reading");
            let v = call_with(STATUS, &[("id", id.as_str())]);
            let usage = &v["account"]["usage"];
            for label in ["Session", "Weekly"] {
                assert_eq!(window_named(usage, label)["resetPassed"], json!(passed), "{label}: {usage}");
            }
            assert_eq!(pct(window_named(usage, "Weekly")), 84.0, "{usage}");
            assert_eq!(usage["maxPercent"], json!(if passed { 0 } else { 84 }), "{usage}");
        }

        // A stored row that doesn't parse is served as null, no panic.
        with_conn(|conn| {
            wallet_core::update_meta(conn, &id, &wallet_core::MetaUpdate { usage_json: Some("{not json".into()), ..Default::default() })
        })
        .expect("store a broken reading");
        let v = call_with(STATUS, &[("id", id.as_str())]);
        assert!(v["account"]["usage"].is_null(), "{v}");
        clear_claude_rows();
    }

    /// A vendor that can't be asked (offline): no identity, no refresh.
    struct NoVendor;
    impl wallet::Refresher for NoVendor {
        fn refresh(&self, _tool: Tool, _id: &str) -> Result<(), String> {
            panic!("no refresh expected");
        }
    }

    // ── Subscription switch froze the daemon (0.46.10, 2026-11-09) ───
    //
    // A vendor call (refresh, usage check) ran while holding the Claude
    // tool lock, and the switch / reconcile waited 20 s for that lock
    // while holding the database: every route stalled. These hang a fake
    // vendor call and check that the database and a switch don't wait on
    // it. Every waiting thread is released and joined before any assert,
    // so a failure never leaves a thread running past the temp HOME.

    /// A vendor call that hangs until the test releases it (or drops the
    /// release side, as a failing test does).
    struct Gate {
        entered: Mutex<mpsc::Sender<()>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl Gate {
        fn hold(&self) {
            let _ = self.entered.lock().unwrap().send(());
            let _ = self.release.lock().unwrap().recv_timeout(Duration::from_secs(90));
        }
    }

    fn gate() -> (Gate, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (etx, erx) = mpsc::channel();
        let (rtx, rrx) = mpsc::channel();
        (Gate { entered: Mutex::new(etx), release: Mutex::new(rrx) }, erx, rtx)
    }

    /// Work on another thread, timed; the answer is read with a deadline.
    struct Timed<T> {
        rx: mpsc::Receiver<(T, Duration)>,
        handle: std::thread::JoinHandle<()>,
    }

    fn timed<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Timed<T> {
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let t0 = Instant::now();
            let out = f();
            let _ = tx.send((out, t0.elapsed()));
        });
        Timed { rx, handle }
    }

    impl<T> Timed<T> {
        /// The answer if it came within `limit`; `None` while it still waits.
        fn within(&self, limit: Duration) -> Option<(T, Duration)> {
            self.rx.recv_timeout(limit).ok()
        }
    }

    /// An unrelated database read (any `/cli/*` route does one).
    fn db_read() -> Timed<i64> {
        timed(|| with_conn(|conn| conn.query_row("SELECT COUNT(*) FROM llm_accounts", [], |r| r.get(0))).unwrap())
    }

    fn switch_to(id: &str) -> Timed<SwitchResult> {
        let body = Body { id: Some(id.to_string()), ..Default::default() };
        timed(move || switch_two_phase(false, &body, "owner-token", &NoVendor, &[]))
    }

    /// An idle Claude token signed in to its slot with its own profile.
    fn add_idle(tag: &str) -> String {
        let e = with_conn(|conn| wallet_core::create(conn, Tool::Claude, tag, None)).unwrap();
        let dir = store::slot_dir(Tool::Claude, &e.id);
        store::ensure_private_dir(&dir).unwrap();
        std::fs::write(dir.join(".credentials.json"), cred(tag)).unwrap();
        std::fs::write(
            dir.join(".claude.json"),
            format!(r#"{{"oauthAccount":{{"accountUuid":"uuid-{tag}","emailAddress":"{tag}@example.test"}}}}"#),
        )
        .unwrap();
        with_conn(|conn| {
            wallet_core::update_meta(conn, &e.id, &wallet_core::MetaUpdate { state: Some(state::SIGNED_IN.into()), ..Default::default() })
        })
        .unwrap();
        e.id
    }

    /// Keep-warm's vendor: B's refresh hangs; any other token's fails.
    struct HangingRefresher {
        gate: Gate,
        id: String,
    }

    impl wallet::Refresher for HangingRefresher {
        fn refresh(&self, _tool: Tool, id: &str) -> Result<(), String> {
            if id != self.id {
                return Err("not this test's token".into());
            }
            self.gate.hold();
            Ok(())
        }
    }

    #[test]
    fn a_hanging_keep_warm_refresh_blocks_neither_the_database_nor_a_switch() {
        let home = crate::test_support::TempHome::new();
        let (_a, b) = setup(home.path());
        let c = add_idle("c");
        // B is due: its access token expires within the hour.
        let soon = (chrono::Utc::now().timestamp() + 1800) * 1000;
        std::fs::write(
            store::slot_cred_path(Tool::Claude, &b),
            format!(r#"{{"claudeAiOauth":{{"accessToken":"{MARKER}-at-b","refreshToken":"{MARKER}-rt-b","expiresAt":{soon}}}}}"#),
        )
        .unwrap();
        let (g, entered, release) = gate();
        let refresher = HangingRefresher { gate: g, id: b.clone() };
        let warming = timed(move || rt::keep_warm_pass(&refresher));
        let reached = entered.recv_timeout(Duration::from_secs(10));
        let read = db_read();
        let read_answer = read.within(Duration::from_secs(2));
        let to_c = switch_to(&c);
        let to_c_answer = to_c.within(Duration::from_secs(8));
        let to_b = switch_to(&b);
        let to_b_answer = to_b.within(Duration::from_secs(8));
        drop(release);
        let warmed = warming.within(Duration::from_secs(90));
        for t in [read.handle, to_c.handle, to_b.handle, warming.handle] {
            t.join().expect("thread");
        }

        reached.expect("keep-warm reached B's refresh");
        let (_, waited) = read_answer.expect("a database read finished while keep-warm's refresh hung");
        assert!(waited < Duration::from_secs(1), "a database read waited {waited:?} on keep-warm's refresh");
        let (res, took) = to_c_answer.expect("a switch to another token finished while keep-warm's refresh hung");
        let out = res.expect("switch to C");
        assert_eq!(out.0.to, c);
        assert!(took < Duration::from_secs(6), "the switch took {took:?}");
        let (res, took) = to_b_answer.expect("a switch to the token being refreshed answered while its refresh hung");
        let err = res.expect_err("B is being refreshed: busy");
        assert_eq!(err.code(), "busy", "{err}");
        assert!(took < Duration::from_secs(7), "busy took {took:?}");
        let (res, _) = warmed.expect("keep-warm finished once released");
        let results = res.expect("keep-warm pass");
        let r = results.iter().find(|r| r.id == b).expect("B was warmed");
        assert!(r.refreshed, "{r:?}");
        assert_eq!(std::fs::read_to_string(home.path().join(".claude/.credentials.json")).unwrap(), cred("c"));
        clear_claude_rows();
    }

    #[test]
    fn a_hanging_usage_check_of_an_idle_token_does_not_hold_up_a_switch() {
        let home = crate::test_support::TempHome::new();
        let (_a, b) = setup(home.path());
        let c = add_idle("c");
        let entry_b = with_conn(|conn| wallet_core::get(conn, &b)).unwrap().unwrap();
        let (g, entered, release) = gate();
        let probing = timed(move || {
            rt::probe_idle_usage_with(&entry_b, &|_token| {
                g.hold();
                Err("usage endpoint status 503".into())
            })
        });
        let reached = entered.recv_timeout(Duration::from_secs(10));
        let to_c = switch_to(&c);
        std::thread::sleep(Duration::from_millis(300));
        let read = db_read();
        let read_answer = read.within(Duration::from_secs(2));
        let to_c_answer = to_c.within(Duration::from_secs(8));
        drop(release);
        let probed = probing.within(Duration::from_secs(90));
        for t in [read.handle, to_c.handle, probing.handle] {
            t.join().expect("thread");
        }

        reached.expect("the usage check reached the vendor");
        let (_, waited) = read_answer.expect("a database read finished while a usage check hung");
        assert!(waited < Duration::from_secs(1), "a database read waited {waited:?}");
        let (res, took) = to_c_answer.expect("the switch finished while a usage check hung");
        assert_eq!(res.expect("switch to C").0.to, c);
        assert!(took < Duration::from_secs(6), "the switch took {took:?}");
        probed.expect("the usage check finished once released").0.expect("probe");
        clear_claude_rows();
    }

    #[test]
    fn a_switch_while_another_task_holds_the_claude_lock_answers_busy_fast() {
        let home = crate::test_support::TempHome::new();
        let (a, b) = setup(home.path());
        let (held_tx, held_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _l = store::lock_tool(Tool::Claude, Duration::from_secs(1)).expect("the Claude lock is free");
            held_tx.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(90));
        });
        let held = held_rx.recv_timeout(Duration::from_secs(5));
        let switching = switch_to(&b);
        std::thread::sleep(Duration::from_millis(300));
        let read = db_read();
        let read_answer = read.within(Duration::from_secs(2));
        let answer = switching.within(Duration::from_secs(8));
        drop(release);
        holder.join().expect("holder");
        for t in [read.handle, switching.handle] {
            t.join().expect("thread");
        }

        held.expect("the holder took the Claude lock");
        let (_, waited) = read_answer.expect("a database read finished while a switch waited for the Claude lock");
        assert!(waited < Duration::from_secs(1), "a database read waited {waited:?}");
        let (res, took) = answer.expect("the switch answered while the lock was held");
        let err = res.expect_err("busy");
        assert_eq!(err.code(), "busy", "{err}");
        assert!(err.to_string().contains("try again in a moment"), "{err}");
        assert!(took < Duration::from_secs(6), "busy took {took:?}");
        let active = with_conn(|conn| wallet_core::active_id(conn, Tool::Claude)).unwrap();
        assert_eq!(active.as_deref(), Some(a.as_str()), "nothing switched");
        assert_eq!(std::fs::read_to_string(home.path().join(".claude/.credentials.json")).unwrap(), cred("a"));
        clear_claude_rows();
    }

    #[test]
    fn the_claude_lock_is_never_waited_for_while_the_database_is_held() {
        let _home = crate::test_support::TempHome::new();
        let (held_tx, held_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _l = store::lock_tool(Tool::Claude, Duration::from_secs(1)).expect("the Claude lock is free");
            held_tx.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(90));
        });
        let held = held_rx.recv_timeout(Duration::from_secs(5));
        let t0 = Instant::now();
        let res = with_conn(|_conn| store::lock_tool(Tool::Claude, Duration::from_secs(20)).map(|_| ()));
        let took = t0.elapsed();
        drop(release);
        holder.join().expect("holder");

        held.expect("the holder took the Claude lock");
        let err = res.expect_err("busy while another task holds it");
        assert_eq!(err.code(), "busy");
        // The bug waited out the whole 20 s. `took` also covers opening a new
        // test database, which alone can take most of a second on a busy node.
        assert!(took < Duration::from_secs(5), "waited {took:?} for the Claude lock while holding the database");
    }

    #[test]
    fn a_busy_answer_is_409_with_a_retry_hint() {
        let r = wallet_err(WalletError::busy("Claude"));
        assert_eq!(r.status, "409 Conflict");
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["error"]["code"], "busy", "{v}");
        assert_eq!(v["error"]["retryAfterSecs"], json!(3), "{v}");
        assert_eq!(v["error"]["hint"], json!("Another Claude account task is running; try again in a moment."), "{v}");
    }

    #[test]
    fn a_busy_answer_names_what_holds_the_lock() {
        let r = wallet_err(WalletError::LockBusy { tool: "Claude".into(), holder: Some("saving a new sign-in, for 4 s".into()) });
        assert_eq!(r.status, "409 Conflict");
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["error"]["code"], "busy", "{v}");
        assert_eq!(
            v["error"]["hint"],
            json!("Another Claude account task is running (saving a new sign-in, for 4 s); try again in a moment."),
            "{v}"
        );
    }

    /// macOS holding a read of Claude's login on a dialog is its own
    /// answer, with the words shown as they are, never `busy`.
    #[test]
    fn a_keychain_dialog_answer_is_its_own_code_with_the_hint_as_is() {
        let r = wallet_err(WalletError::KeychainPrompt(store::KEYCHAIN_PROMPT_HINT.into()));
        assert_eq!(r.status, "409 Conflict");
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(
            v,
            json!({"error": {
                "code": "keychain_prompt",
                "hint": "macOS is asking to let K2 read Claude's login. Answer the keychain dialog (it may be behind other windows), then try again."
            }}),
            "{v}"
        );
    }
}
