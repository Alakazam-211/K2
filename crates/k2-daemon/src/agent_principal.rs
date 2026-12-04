//! The person an agent acts for (SOC 2 report card R0, build item B-7;
//! migration 0338). **[Steward]**: an access-model change, OK'd by the
//! Steward with the shell-tab rule (SB-7).
//!
//! `POST /cli/agent-principal/set {workspace, principal, confirmToken?}` sets
//! `projects.principal_login` (a Connect login **id**, `ConnectUser.id`,
//! never the username) with `principal_set_by` and `principal_set_at`.
//! `principal: null` (or `""`) clears it. The report card's
//! `agents.named_principal` check and its Member view read it.
//!
//! - **Who may set it:** the owner token, or an Owner or Admin login (the
//!   route's policy row is the Admin floor; the handler checks the role
//!   again at its current value). A Member login is refused.
//! - **The owner token takes this computer's own user check** (Steward,
//!   B-7 fix): any unfenced agent can read the owner token, so without it
//!   an agent could name the person it acts for. Every owner-token call
//!   passes `connect_users_routes::owner_login_gate` (kind `principal`,
//!   bound to `principal:<workspace id>`), the same check as making a login
//!   an owner: a `confirmToken` from `/cli/vault/confirm/finish` for
//!   `owner-login` / `principal:<workspace id>`, or, with none, this
//!   computer's prompt right now (Touch ID or the Mac's password, Windows
//!   Hello). A Linux server takes an owner login's password through the
//!   confirm token. The gate's refusal is returned unchanged (it names the
//!   confirm to get) and audited as a refusal. An Owner or Admin login
//!   doesn't take it: a person signed in with the login's own password.
//! - **Never an agent passport, and never a shell-tab passport.** K2
//!   elsewhere counts a person's shell tab as an Admin
//!   (`app_push::owner_routes::admin_human`), but an agent started in that
//!   tab inherits the tab's passport, so a shell-tab call can't show that a
//!   person set it. The handler refuses `Caller::Shell` and
//!   `Caller::Agent` explicitly, and the route is not an agent verb (a
//!   passport over TCP reads as a wrong credential) and is not served on
//!   the cell socket. An App pass or an API key is refused too.
//! - **Audit:** each change is one `agent-principal-set` line in
//!   `auth-audit.jsonl` (who, the workspace, the old and new login ids);
//!   the owner token's changes read `owner-token+presence`.
//!   A refused call is audited with a `refused:` outcome; an unchanged
//!   value writes nothing.
//! - **Self-reported:** the columns are in `k2.db`, which any unfenced agent
//!   can write, so the report card labels evidence read from them
//!   self-reported while any agent is unfenced. This route can't change
//!   that; it only keeps passports from using the front door.
//! - `.k2/agent/template.lock` (agent-writable) never sets it.

use k2_core::product_name;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::Caller;

pub const ROUTE: &str = "/cli/agent-principal/set";
pub const MAX_BODY: usize = 4 * 1024;
/// The `auth-audit.jsonl` event of every change (and refusal).
pub const AUDIT_EVENT: &str = "agent-principal-set";
/// `owner_login_gate`'s kind for this route: the check is bound to
/// `principal:<workspace id>`.
pub const PRESENCE_KIND: &str = "principal";
/// Who the owner token is on a refusal (no check passed yet).
const OWNER_TOKEN: &str = "owner-token";
/// Who set it, for the owner token: only after this computer's check.
pub const OWNER_TOKEN_PRESENCE: &str = "owner-token+presence";

/// A person who may set the principal.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Setter {
    /// The owner token (a terminal outside K2, the desktop app). It writes
    /// only after this computer's own user check.
    Owner,
    /// An Owner or Admin login.
    Login(String),
}

impl Setter {
    /// `owner-token+presence`, or `login:<ConnectUser.id>`.
    fn label(&self) -> String {
        match self {
            Setter::Owner => OWNER_TOKEN_PRESENCE.to_string(),
            Setter::Login(username) => crate::update_verifications::login_actor(username),
        }
    }
}

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        413 => "413 Payload Too Large",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn answer(code: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(code), content_type: "application/json", body: v.to_string() }
}

fn refuse(code: u16, err: &str, hint: impl Into<String>) -> CliResponse {
    answer(code, json!({ "error": { "code": err, "hint": hint.into() } }))
}

fn audit(user: &str, outcome: impl Into<String>, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, user, outcome, ingress, "-", "cli"));
}

const PERSON_ONLY: &str = concat!(
    "the person an agent acts for is set by the server's owner or an admin, from their own login or a terminal outside ",
    product_name!(),
    " (Settings → Workspaces / Agents → <agent>). Never from an agent's session or a shell tab inside ",
    product_name!(),
    ": an agent started there carries the same passport"
);

/// The caller, at its current role. Every caller kind is named (no
/// wildcard): a new kind fails to compile until it is placed here.
fn setter_of(caller: &Caller) -> Result<Setter, (u16, &'static str, String)> {
    use k2_core::connect_users::Role;
    match caller {
        Caller::Owner => Ok(Setter::Owner),
        Caller::Login { username } => match k2_core::connect_users::role_for_user(username) {
            Some(Role::Owner | Role::Admin) => Ok(Setter::Login(username.clone())),
            _ => Err((403, "forbidden", "only the server's owner or an admin login sets the person an agent acts for".to_string())),
        },
        // SB-7: refused even though `admin_human` counts a shell tab as an
        // Admin elsewhere.
        Caller::Shell { .. } => Err((403, "forbidden", PERSON_ONLY.to_string())),
        Caller::Agent(_) | Caller::AdminAgent(_) => Err((403, "forbidden", PERSON_ONLY.to_string())),
        Caller::WrongCredential => Err((403, "wrong_credential", PERSON_ONLY.to_string())),
        Caller::Invalid => Err((401, "unauthorized", "the owner token or an owner or admin login".to_string())),
    }
}

/// A login named by id or username: `(id, username)`. `None`: no such
/// account.
fn resolve_login(raw: &str) -> Result<Option<(String, String)>, String> {
    let raw = raw.trim();
    let lower = raw.to_ascii_lowercase();
    let facts = k2_core::connect_users::chat_member_facts()?;
    if let Some((id, username, _)) = facts.iter().find(|(id, username, _)| id == raw || *username == lower) {
        return Ok(Some((id.clone(), username.clone())));
    }
    // An older account with no id yet gets one here (K7 backfill).
    match k2_core::connect_users::user_uuid(raw) {
        Ok(Some(id)) if !id.is_empty() => Ok(Some((id, lower))),
        _ => Ok(None),
    }
}

/// The username of login `id`, for the answer (`None`: not found).
fn username_of(id: &str) -> Option<String> {
    k2_core::connect_users::chat_member_facts().ok()?.into_iter().find(|(i, _, _)| i == id).map(|(_, u, _)| u)
}

/// The route. `ingress` goes on the audit line.
pub fn handle(caller: Caller, is_post: bool, body: &[u8], ingress: &str) -> CliResponse {
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    let setter = match setter_of(&caller) {
        Ok(s) => s,
        Err((code, err, hint)) => {
            if !matches!(caller, Caller::Invalid) {
                audit(&caller.audit_user(), format!("refused: {err}"), ingress);
            }
            return refuse(code, err, hint);
        }
    };
    let v: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return refuse(400, "bad_request", "the body is JSON: {\"workspace\": \"<agent>\", \"principal\": \"<login>\" | null}"),
    };
    let Some(ws_name) = v.get("workspace").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return refuse(400, "bad_request", "name the agent: {\"workspace\": \"<agent>\"}");
    };
    let principal = match v.get("principal") {
        None => return refuse(400, "bad_request", "name the login the agent acts for (\"principal\"), or null to clear it"),
        Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => match resolve_login(s) {
            Ok(Some(found)) => Some(found),
            Ok(None) => return refuse(404, "not_found", format!("no login '{}' on this server", s.trim())),
            Err(e) => return refuse(503, "store_unavailable", format!("the logins can't be read: {e}")),
        },
        Some(_) => return refuse(400, "bad_request", "\"principal\" is a login (its username or id), or null"),
    };
    let confirm_token = v.get("confirmToken").and_then(Value::as_str);
    let Some(ws) = crate::sidecar_routes::workspace_by_token(ws_name) else {
        return refuse(404, "workspace_not_found", format!("no workspace '{ws_name}'"));
    };
    // The owner token: this computer's own user check first, before the
    // store is locked (the prompt can wait on a person).
    if setter == Setter::Owner {
        if let Err(r) = crate::connect_users_routes::owner_login_gate(PRESENCE_KIND, &ws.id, confirm_token) {
            let code = serde_json::from_str::<Value>(&r.body)
                .ok()
                .and_then(|b| b.pointer("/error/code").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| "presence".to_string());
            audit(OWNER_TOKEN, format!("refused: {code} {} ({})", ws.handle, ws.id), ingress);
            return r;
        }
    }
    let new_id = principal.as_ref().map(|(id, _)| id.clone());
    let set_by = setter.label();
    let set_at = crate::update_verifications::now_ms();
    let old_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let old: Option<String> = match conn.query_row("SELECT principal_login FROM projects WHERE id = ?1", [&ws.id], |r| r.get(0)) {
            Ok(o) => o,
            Err(rusqlite::Error::QueryReturnedNoRows) => return refuse(404, "workspace_not_found", format!("no workspace '{ws_name}'")),
            Err(e) => return refuse(503, "store_unavailable", e.to_string()),
        };
        if old == new_id {
            return answer(
                200,
                json!({
                    "ok": true,
                    "changed": false,
                    "workspace": ws.handle,
                    "workspaceId": ws.id,
                    "principal": principal.as_ref().map(|(id, username)| json!({ "id": id, "username": username })),
                }),
            );
        }
        match conn.execute(
            "UPDATE projects SET principal_login = ?1, principal_set_by = ?2, principal_set_at = ?3 WHERE id = ?4",
            rusqlite::params![new_id, set_by, set_at, ws.id],
        ) {
            Ok(1) => {}
            Ok(_) => return refuse(404, "workspace_not_found", format!("no workspace '{ws_name}'")),
            Err(e) => return refuse(503, "store_unavailable", e.to_string()),
        }
        old
    };
    audit(
        &set_by,
        format!(
            "ok {} ({}): {} -> {}",
            ws.handle,
            ws.id,
            old_id.as_deref().unwrap_or("none"),
            new_id.as_deref().unwrap_or("none")
        ),
        ingress,
    );
    answer(
        200,
        json!({
            "ok": true,
            "changed": true,
            "workspace": ws.handle,
            "workspaceId": ws.id,
            "principal": principal.as_ref().map(|(id, username)| json!({ "id": id, "username": username })),
            "previous": old_id.as_deref().map(|id| json!({ "id": id, "username": username_of(id) })),
            "setBy": set_by,
            "setAt": set_at,
        }),
    )
}

/// The TCP door's arm for [`ROUTE`] (`routes/dispatcher.rs`). `true`: the
/// dispatcher ends the connection (an over-cap body).
pub(crate) async fn serve_tcp(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    is_post: bool,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    use tokio::io::AsyncReadExt;
    if !is_post {
        let _ = stream.read(buf).await;
        let r = CliResponse::method_not_allowed();
        crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
        return false;
    }
    let body = match crate::routes::http::read_post_body_capped(&mut *stream, buf, MAX_BODY).await {
        Ok(b) => b,
        Err(refused) => {
            let r = refuse(413, "body_too_large", "request bodies here are at most 4 KiB");
            crate::routes::http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
            return true;
        }
    };
    let caller = crate::sidecar_routes::caller_from_tcp(ROUTE, query, bearer, owner_token);
    let r = tokio::task::spawn_blocking(move || handle(caller, true, &body, "cli"))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
    false
}

#[cfg(test)]
#[path = "agent_principal_tests.rs"]
mod tests;
