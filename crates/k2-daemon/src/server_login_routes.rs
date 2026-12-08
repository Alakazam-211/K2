//! The server login (0.47.1, agent sudo): the server user's own password,
//! the owner's sudo rule, and "Agents can use sudo without a password".
//!
//! - **The password.** K5 makes it (32 characters from the OS random
//!   source, no ':' or space), keeps it only in the owner's vault as
//!   `SERVER_LOGIN` (kind `server_login`: owner-only, never grantable) and
//!   sets it with the root helper's `login set-password` (stdin). Setup is
//!   idempotent: a password already set and kept is left alone. Rotate
//!   makes a new one. Never logged, never in an answer.
//! - **The owner's sudo rule** (`login sudo-rule on`): sudo asks the
//!   server user's password every time (`login::OWNER_RULE_PATH`).
//! - **"Agents can use sudo without a password"** (Settings → General): the
//!   truth is the drop-in (`login::NOPASSWD_PATH`); `login status` reads it.
//!   Off by default; nothing turns it on by itself. On needs the owner:
//!   the owner token with `confirm: "yes"` (the CLI's `--yes`), or an
//!   Owner login with the fresh owner confirm. Off removes only K5's file;
//!   a NOPASSWD:ALL drop-in K5 didn't write stays, and the answer names it
//!   (`stillGrantedBy`).
//! - **A K2 shell tab** carries the role of the person who opened it
//!   ([`crate::session_origin::opener`]), read again on every request: a
//!   tab the owner token opened is the owner token; a tab an Owner login
//!   opened is that login (so the switch's on needs its fresh owner
//!   confirm); a tab an Admin or a Member opened, or one whose opener K5
//!   doesn't know (it was open before the daemon restarted), changes
//!   nothing (`owner_only`). `status` is a read with no secret in it, so
//!   any valid credential reads it (an agent's `sudo` help uses it).

use std::collections::HashMap;

use k2_root_proto::login::{self, LoginVerb, OnOff, Status as LoginStatus};
use k2_vault::{Actor, Delivery, Kind, Namespace, PutMode, PutRequest, Scope, SecretBytes, SecretStore, Selector};
use serde_json::{json, Value};

use crate::agent_sudo::{host, login_status, nopasswd_word, Host};
use crate::cli_response::CliResponse;
use crate::compute_routes::Who;

pub const STATUS: &str = "/cli/server-login/status";
pub const SETUP: &str = "/cli/server-login/setup";
pub const ROTATE: &str = "/cli/server-login/rotate";
pub const AGENTS_NOPASSWD: &str = "/cli/server-login/agents-nopasswd";
pub const ROUTES: &[&str] = &[STATUS, SETUP, ROTATE, AGENTS_NOPASSWD];
pub const POST_ROUTES: &[&str] = &[SETUP, ROTATE, AGENTS_NOPASSWD];
pub const MAX_BODY: usize = 4 * 1024;

pub const AUDIT_EVENT: &str = "server-login";
/// The owner's vault item.
pub const VAULT_NAME: &str = "SERVER_LOGIN";
pub const PASSWORD_LEN: usize = 32;
/// The password's characters: letters, digits and a few marks a shell, a
/// sudo prompt and `chpasswd` all take as they are (no ':' and no space).
const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789-_.+=@%^";

pub const NOPASSWD_WARNING: &str =
    "Agents can then run any command as root without asking: they have full control of this server. Fenced agents still have no root.";

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
}

pub fn is_post_route(p: &str) -> bool {
    POST_ROUTES.contains(&p)
}

fn status_line(status: u16) -> &'static str {
    match status {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        502 => "502 Bad Gateway",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn answer(status: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(status), content_type: "application/json", body: v.to_string() }
}

fn no(status: u16, code: &str, message: impl Into<String>) -> CliResponse {
    answer(status, json!({ "ok": false, "code": code, "message": message.into() }))
}

pub fn too_large() -> CliResponse {
    no(413, "too_large", format!("a request here is at most {} KiB", MAX_BODY / 1024))
}

/// Who may change the server login: the owner token or an Owner login
/// (`Login(username)`), directly or through a K2 shell tab one of them
/// opened.
#[derive(Debug, PartialEq, Eq)]
enum Owner {
    Token,
    Login(String),
}

/// A shell tab whose opener isn't known (the answer's reason).
const SHELL_OPENER_UNKNOWN: &str = concat!(
    k2_core::product_name!(),
    " can't tell who opened this shell tab (it was open before ",
    k2_core::product_name!(),
    " restarted): open a new tab and run it there"
);

/// The owner behind `who`, or why not (`""`: nothing more to say).
fn owner_of(who: &Who) -> Result<Owner, &'static str> {
    match who {
        Who::Owner => Ok(Owner::Token),
        Who::Login { username, role: k2_core::connect_users::Role::Owner } => Ok(Owner::Login(username.clone())),
        Who::Shell { session_id, .. } => shell_owner(shell_opener(session_id).as_deref(), &live_owner_login),
        _ => Err(""),
    }
}

/// Who opened the shell tab `session_id` (`owner` or `login:<username>`),
/// as its own v2 spawn recorded it.
fn shell_opener(session_id: &str) -> Option<String> {
    k2_core::session::SessionId::parse(session_id.trim()).and_then(|id| crate::session_origin::opener(&id))
}

/// Is `username` a live (not disabled) Owner login right now?
fn live_owner_login(username: &str) -> bool {
    k2_core::connect_users::is_active_owner_or_admin(username)
        && k2_core::connect_users::role_for_user(username) == Some(k2_core::connect_users::Role::Owner)
}

/// A K2 shell tab is the person who opened it
/// ([`crate::session_origin::opener_of`]) with that login's role now: only
/// the owner token's tab or a live Owner login's tab is the owner.
fn shell_owner(opener: Option<&str>, is_owner_login: &dyn Fn(&str) -> bool) -> Result<Owner, &'static str> {
    match opener {
        Some("owner") => Ok(Owner::Token),
        Some(o) => match o.strip_prefix("login:") {
            Some(u) if !u.is_empty() && is_owner_login(u) => Ok(Owner::Login(u.to_string())),
            _ => Err(""),
        },
        None => Err(SHELL_OPENER_UNKNOWN),
    }
}

/// The `owner_only` refusal; `why` adds the reason when there is one.
fn owner_only(base: &str, why: &str) -> CliResponse {
    if why.is_empty() {
        no(403, "owner_only", base)
    } else {
        no(403, "owner_only", format!("{base}. {why}"))
    }
}

fn audit_user(who: &Who) -> String {
    match who {
        Who::Owner => "owner".into(),
        Who::Login { username, .. } => username.clone(),
        // A shell tab: the tab and the person who opened it.
        Who::Shell { session_id, .. } => format!("{} opened-by:{}", who.label(), shell_opener(session_id).as_deref().unwrap_or("unknown")),
        other => other.label(),
    }
}

fn audit(who: &Who, outcome: &str, ingress: &str, detail: Value) {
    let ev = k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, &audit_user(who), outcome, ingress, "-", "k2-server-login");
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        k2_core::log_debug!("[server-login] WARN audit row not written: {e}");
    }
}

/// Every `/cli/server-login/*` route.
pub fn handle(path: &str, who: &Who, is_post: bool, body: &[u8], _params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    if is_post_route(path) && !is_post {
        return answer(405, json!({ "error": "POST required" }));
    }
    if matches!(who, Who::Wrong | Who::Invalid) {
        return CliResponse::forbidden();
    }
    let h = host();
    let v: Value = if body.is_empty() { json!({}) } else { serde_json::from_slice(body).unwrap_or(Value::Null) };
    if is_post && !v.is_object() {
        return no(400, "usage", "the body is a JSON object");
    }
    match path {
        STATUS => status(h.as_ref()),
        SETUP => setup(h.as_ref(), who, &v, false, ingress),
        ROTATE => setup(h.as_ref(), who, &v, true, ingress),
        AGENTS_NOPASSWD => agents_nopasswd(h.as_ref(), who, &v, ingress),
        _ => CliResponse::not_found(),
    }
}

fn vault() -> Result<std::sync::Arc<k2_vault::LocalVault>, CliResponse> {
    crate::vault::get().map_err(|e| no(503, "vault_closed", format!("the vault isn't open ({}): {}", e.code, e.hint)))
}

fn selector() -> Selector {
    Selector::user(Scope::server(), VAULT_NAME)
}

fn in_vault(v: &k2_vault::LocalVault) -> bool {
    v.meta(&selector(), &Actor::Owner).is_ok()
}

fn status_json(h: &dyn Host, st: Option<&LoginStatus>) -> Value {
    let kept = crate::vault::get().map(|v| in_vault(&v)).unwrap_or(false);
    json!({
        "user": st.map(|s| s.user.clone()),
        "passwordSet": st.is_some_and(|s| s.password_set),
        "inVault": kept,
        "sudoRule": st.is_some_and(|s| s.sudo_rule),
        "nopasswd": nopasswd_word(st),
        "nopasswdOutside": st.map(|s| s.nopasswd_outside.clone()).unwrap_or_default(),
        "helper": h.gate("login").is_ok(),
    })
}

fn status(h: &dyn Host) -> CliResponse {
    let st = login_status(h);
    answer(200, status_json(h, st.as_ref()))
}

/// 32 characters from [`ALPHABET`], by rejection from the OS random source.
pub(crate) fn new_password() -> String {
    let n = ALPHABET.len();
    let limit = 256 - (256 % n);
    let mut out = String::with_capacity(PASSWORD_LEN);
    while out.len() < PASSWORD_LEN {
        let mut buf = [0u8; 64];
        getrandom::getrandom(&mut buf).expect("the OS random source");
        for b in buf {
            if (b as usize) < limit && out.len() < PASSWORD_LEN {
                out.push(ALPHABET[b as usize % n] as char);
            }
        }
    }
    debug_assert!(login::password_ok(&out));
    out
}

fn helper_gate(h: &dyn Host) -> Result<(), CliResponse> {
    h.gate("login").map_err(|why| no(409, crate::agent_sudo::NO_ROOT_HELPER, format!("The server login can't be set on this server ({why}).")))
}

fn setup(h: &dyn Host, who: &Who, v: &Value, rotate: bool, ingress: &str) -> CliResponse {
    let what = if rotate { "rotate" } else { "setup" };
    if let Err(why) = owner_of(who) {
        audit(who, "refused", ingress, json!({ "change": what, "code": "owner_only" }));
        return owner_only("only the server's owner sets the server login", why);
    }
    if let Err(r) = helper_gate(h) {
        return r;
    }
    let sudo_rule = v.get("sudoRule").and_then(Value::as_bool);
    let vault = match vault() {
        Ok(v) => v,
        Err(r) => return r,
    };
    let before = login_status(h);
    let Some(user) = before.as_ref().map(|s| s.user.clone()) else {
        return no(502, "login_status_failed", "the root helper didn't say whose login this is");
    };
    let kept = in_vault(&vault);
    let fresh = rotate || !(kept && before.as_ref().is_some_and(|s| s.password_set));
    if fresh {
        let pw = new_password();
        // The vault first: a password is never set that isn't kept.
        let mut req = PutRequest::new(Namespace::User, Scope::server(), VAULT_NAME, Kind::ServerLogin);
        req.mode = PutMode::Upsert;
        req.default_delivery = Some(Delivery::None);
        req.delivery_ceiling = Some(Delivery::None);
        req.origin = "system:server-login".into();
        req.description = format!("This server's login password for the user {user} (sudo asks for it). Set by {}.", k2_core::product_name!());
        if let Err(e) = vault.put(req, SecretBytes::from_slice(pw.as_bytes()), &Actor::Owner) {
            audit(who, "failed", ingress, json!({ "change": what, "code": e.code }));
            return no(500, e.code, format!("the vault didn't keep the password: {}", e.hint));
        }
        if let Err(e) = h.login(LoginVerb::SetPassword, Some(pw.as_bytes())) {
            audit(who, "failed", ingress, json!({ "change": what, "step": "set-password" }));
            return no(502, "set_password_failed", format!("the root helper didn't set the password ({}); the vault's copy is not in effect, so run this again", scrub(&e, &pw)));
        }
    }
    if let Some(on) = sudo_rule {
        let w = if on { OnOff::On } else { OnOff::Off };
        if let Err(e) = h.login(LoginVerb::SudoRule(w), None) {
            audit(who, "failed", ingress, json!({ "change": what, "step": format!("sudo-rule {}", w.word()) }));
            return no(502, "sudo_rule_failed", format!("the root helper didn't change the sudo rule: {e}"));
        }
    }
    audit(who, "ok", ingress, json!({ "change": what, "user": user, "newPassword": fresh, "sudoRule": sudo_rule }));
    let st = login_status(h);
    let mut out = status_json(h, st.as_ref());
    out["ok"] = json!(true);
    out["newPassword"] = json!(fresh);
    out["vaultItem"] = json!(VAULT_NAME);
    answer(200, out)
}

/// An error text with the password taken out (belt: the helper never
/// echoes it).
fn scrub(e: &str, pw: &str) -> String {
    e.replace(pw, "<password>")
}

fn vault_caller(owner: &Owner) -> crate::vault::actor::VaultCaller {
    use crate::vault::actor::{Channel, VaultCaller};
    match owner {
        Owner::Login(u) => VaultCaller { actor: Actor::Login { username: u.clone(), role: k2_vault::Role::Owner }, channel: Channel::Login, session_id: None },
        Owner::Token => VaultCaller { actor: Actor::Owner, channel: Channel::Plain, session_id: None },
    }
}

fn agents_nopasswd(h: &dyn Host, who: &Who, v: &Value, ingress: &str) -> CliResponse {
    let Some(on) = v.get("on").and_then(Value::as_bool) else {
        return no(400, "usage", "on: true or false");
    };
    let owner = match owner_of(who) {
        Ok(o) => o,
        Err(why) => {
            audit(who, "refused", ingress, json!({ "change": "agents-nopasswd", "on": on, "code": "owner_only" }));
            return owner_only("only the server's owner changes whether agents may use sudo without a password", why);
        }
    };
    if on {
        match &owner {
            Owner::Token if v.get("confirm").and_then(Value::as_str) != Some("yes") => {
                return answer(403, json!({ "ok": false, "code": "confirm_required", "message": format!("{NOPASSWD_WARNING} Say yes to turn it on."), "warning": NOPASSWD_WARNING }));
            }
            Owner::Token => {}
            Owner::Login(_) => {
                let token = v.get("confirmToken").and_then(Value::as_str);
                if let Err(e) = crate::vault_routes::presence::agents_nopasswd_on(&vault_caller(&owner), token, ingress) {
                    audit(who, "refused", ingress, json!({ "change": "agents-nopasswd", "on": true, "code": e.code }));
                    return answer(
                        403,
                        json!({
                            "ok": false,
                            "code": e.code,
                            "message": e.hint,
                            "warning": NOPASSWD_WARNING,
                            "confirm": { "action": crate::vault_routes::presence::AGENTS_NOPASSWD, "secretId": crate::vault_routes::presence::AGENTS_NOPASSWD_BINDING },
                        }),
                    );
                }
            }
        }
    }
    if let Err(r) = helper_gate(h) {
        return r;
    }
    let w = if on { OnOff::On } else { OnOff::Off };
    let said = match h.login(LoginVerb::Nopasswd(w), None) {
        Ok(s) => s,
        Err(e) => {
            k2_core::log_debug!("[server-login] nopasswd {}: {e}", w.word());
            audit(who, "failed", ingress, json!({ "change": "agents-nopasswd", "on": on }));
            return no(502, "nopasswd_failed", "the root helper didn't change it (the server's log says why)");
        }
    };
    // The helper names every file that still grants it after `off`
    // (`still_granted_by`, /etc/sudoers itself included); `login status`
    // lists the drop-ins. Both, once each.
    let mut still: Vec<String> = serde_json::from_str::<Value>(&said)
        .ok()
        .and_then(|v| v.get("still_granted_by").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|p| p.as_str().map(str::to_string))
        .collect();
    let st = login_status(h);
    for p in st.as_ref().map(|s| s.nopasswd_outside.clone()).unwrap_or_default() {
        if !still.contains(&p) {
            still.push(p);
        }
    }
    audit(who, "ok", ingress, json!({ "change": "agents-nopasswd", "on": on, "now": nopasswd_word(st.as_ref()) }));
    let mut out = status_json(h, st.as_ref());
    out["ok"] = json!(true);
    if on {
        out["warning"] = json!(NOPASSWD_WARNING);
    } else if !still.is_empty() {
        let outside = still;
        out["message"] = json!(format!(
            "{}'s switch is off, but agents can still use sudo without a password: {} grants it, and {} never changes a file it didn't write.",
            k2_core::product_name!(),
            outside.join(" and "),
            k2_core::product_name!()
        ));
        out["stillGrantedBy"] = json!(outside);
        out["nopasswd"] = json!("on-outside");
    }
    answer(200, out)
}

#[cfg(test)]
#[path = "server_login_routes_tests.rs"]
mod tests;
