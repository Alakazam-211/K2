//! Bypass-permissions consent routes (plan 4b v6), beside the Agent tab's
//! switches (`/cli/agent-access/set`).
//!
//! - `GET /cli/agent-access/bypass-consent?workspace=<w>`: the workspace's
//!   accept (`accepted`, `by`, `at`), its tool, and whether this caller may
//!   change it (`canDecide`). The owner token or a Member, Admin or Owner
//!   login reads it (the route floor, checked here again with the login's
//!   current role); a Voice & Chat only login is 403 `role_required`.
//! - `POST /cli/agent-access/bypass-consent/accept {workspace}`: record the
//!   caller's accept (Claude). Its next Claude spawn carries
//!   `--settings <const>` (`k2_core::cli_folder_trust::bypass_consent`).
//! - `POST /cli/agent-access/bypass-consent/ask-again {workspace}`: remove
//!   the record under the workspace's lock; Claude asks in its terminal
//!   again from its next start.
//!
//! **Who.** The writes: the owner token, or an Owner or Admin login (the
//! Agent tab's floor, `route_policy`'s Admin row; checked here again with
//! the login's current role). A Member login: 403 `admin_only`. A
//! passport (an agent's, the admin agent's or a shell tab's), an app pass or an API key: 403
//! `wrong_credential` (none of these is an agent verb). Every accept,
//! removal and refused write leaves an auth-audit line `bypass-consent`.

use std::collections::HashMap;

use serde_json::{json, Value};

use k2_core::cli_folder_trust::bypass_consent::{self, Record, AUDIT_EVENT, TOOL_CLAUDE};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::{Caller, Workspace};

/// The state.
pub const STATE_PATH: &str = "/cli/agent-access/bypass-consent";
/// The accept.
pub const ACCEPT_PATH: &str = "/cli/agent-access/bypass-consent/accept";
/// "Ask again".
pub const ASK_AGAIN_PATH: &str = "/cli/agent-access/bypass-consent/ask-again";
/// Bodies are one workspace name.
pub const MAX_BODY: usize = 4 * 1024;

/// One of these routes.
pub fn is_route(path: &str) -> bool {
    matches!(path, STATE_PATH | ACCEPT_PATH | ASK_AGAIN_PATH)
}

/// The POST-only ones.
pub fn is_post_route(path: &str) -> bool {
    matches!(path, ACCEPT_PATH | ASK_AGAIN_PATH)
}

fn refused(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "error": { "code": code, "hint": hint.into() } }).to_string(),
    }
}

fn audit(caller_label: &str, outcome: String, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, caller_label, outcome, ingress, "-", "cli"));
}

/// The audit line for an accept or removal made outside these routes (the
/// first-run sheet's accept, which makes Kessel and accepts in one call).
pub fn audit_change(caller_label: &str, accepted: bool, handle: &str, ingress: &str) {
    audit(caller_label, format!("{} {handle}", if accepted { "accepted" } else { "removed" }), ingress);
}

/// A person who may change the accept: the owner token, an Owner or Admin
/// login. `Ok(who)`: the name the record keeps.
fn person_at_floor(caller: &Caller) -> Result<String, CliResponse> {
    match caller {
        Caller::Owner => Ok(k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken)),
        Caller::Login { username } => {
            use k2_core::connect_users::Role;
            match k2_core::connect_users::role_for_user(username) {
                Some(Role::Owner) | Some(Role::Admin) => Ok(username.clone()),
                other => Err(refused(
                    "403 Forbidden",
                    "admin_only",
                    format!(
                        "accepting or removing this needs the owner or an Admin login; you are signed in as {}",
                        other.map(|r| r.as_wire()).unwrap_or("unknown")
                    ),
                )),
            }
        }
        Caller::Invalid => Err(refused("403 Forbidden", "invalid_token", "invalid or missing token")),
        // An agent of any kind, the admin agent too (it is an agent, and
        // this is a person's accept), a shell passport, an app pass or an
        // API key. No catch-all: a new kind of caller must be placed here.
        Caller::Agent(_) | Caller::AdminAgent(_) | Caller::Shell { .. } | Caller::WrongCredential => Err(wrong_credential()),
    }
}

/// A login at the state's floor: Member, Admin or Owner, by its current
/// role. A Voice & Chat only login (or one gone): 403 `role_required`.
fn member_or_above(username: &str) -> Result<(), CliResponse> {
    use k2_core::connect_users::Role;
    match k2_core::connect_users::role_for_user(username) {
        Some(r) if r >= Role::Member => Ok(()),
        other => Err(refused(
            "403 Forbidden",
            "role_required",
            format!(
                "this needs a member login on this server; you are signed in as {}",
                other.map(|r| r.as_wire()).unwrap_or("unknown")
            ),
        )),
    }
}

fn wrong_credential() -> CliResponse {
    refused(
        "403 Forbidden",
        "wrong_credential",
        "only a person accepts this, in Workspace settings → Agent: the owner token or an Owner or Admin login (not a session passport, an app pass or an API key)",
    )
}

/// The workspace named in the query or the body.
fn workspace_of(params: &HashMap<String, String>, body: &[u8]) -> Result<Workspace, CliResponse> {
    let from_body = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        ["workspace", "project", "path"].iter().find_map(|k| v.get(*k).and_then(Value::as_str).map(str::to_string))
    });
    let named = from_body
        .or_else(|| ["workspace", "project", "path"].iter().find_map(|k| params.get(*k).cloned()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(named) = named else {
        return Err(refused("400 Bad Request", "usage", "name the workspace: {\"workspace\": <handle, path or id>}"));
    };
    crate::sidecar_routes::workspace_by_token(&named)
        .ok_or_else(|| refused("404 Not Found", "workspace_not_found", format!("no workspace '{named}'")))
}

/// The tool the workspace's agent runs: its pinned chat's harness, else
/// its default agent.
fn agent_tool(id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let pinned = k2_core::db::schema::WorkspaceSession::get(&conn, id).ok().flatten().map(|s| s.harness);
    let tool = pinned
        .filter(|h| !h.trim().is_empty())
        .or_else(|| k2_core::db::schema::Project::get(&conn, id).ok().and_then(|p| p.default_agent));
    tool.map(|t| {
        let first = t.split_whitespace().next().unwrap_or_default().to_string();
        std::path::Path::new(&first).file_name().and_then(|s| s.to_str()).unwrap_or(&first).to_ascii_lowercase()
    })
}

fn state_json(ws: &Workspace, rec: Option<&Record>, can_decide: bool) -> Value {
    let tool = agent_tool(&ws.id);
    json!({
        "workspace": ws.id,
        "handle": ws.handle,
        "tool": TOOL_CLAUDE,
        "agentTool": tool,
        "applies": tool.as_deref() == Some(TOOL_CLAUDE),
        "accepted": rec.is_some(),
        "by": rec.map(|r| r.by.clone()),
        "at": rec.map(|r| r.at),
        "canDecide": can_decide,
    })
}

/// Route a request. Blocking (database): call from `spawn_blocking`.
pub fn handle(is_post: bool, path: &str, caller: &Caller, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    match path {
        STATE_PATH => {
            if is_post {
                return CliResponse::method_not_allowed();
            }
            match caller {
                Caller::Owner => {}
                // Who sees a workspace: K2 has no per-workspace rule for
                // logins; a Member and above reaches every workspace through
                // the Member routes (the workspace list, the Agent tab's
                // switches in `projects/list`), and a Voice & Chat only login
                // reaches none of them (`route_policy`'s Member floor;
                // `connect_users::Shares`). The same floor again here, with
                // the login's current role.
                Caller::Login { username } => {
                    if let Err(r) = member_or_above(username) {
                        return r;
                    }
                }
                Caller::Invalid => return refused("403 Forbidden", "invalid_token", "invalid or missing token"),
                Caller::Agent(_) | Caller::AdminAgent(_) | Caller::Shell { .. } | Caller::WrongCredential => return wrong_credential(),
            }
            let ws = match workspace_of(params, body) {
                Ok(w) => w,
                Err(r) => return r,
            };
            match bypass_consent::read(&ws.id) {
                Ok(rec) => CliResponse::ok_json(state_json(&ws, rec.as_ref(), person_at_floor(caller).is_ok()).to_string()),
                Err(e) => CliResponse::internal_error(e),
            }
        }
        ACCEPT_PATH | ASK_AGAIN_PATH => {
            if !is_post {
                return CliResponse::method_not_allowed();
            }
            let accept = path == ACCEPT_PATH;
            let verb = if accept { "accept" } else { "ask-again" };
            let who = match person_at_floor(caller) {
                Ok(w) => w,
                Err(r) => {
                    let code = serde_json::from_str::<Value>(&r.body).ok().and_then(|v| v["error"]["code"].as_str().map(str::to_string)).unwrap_or_default();
                    audit(&caller.audit_user(), format!("refused:{code} {verb}"), ingress);
                    return r;
                }
            };
            let ws = match workspace_of(params, body) {
                Ok(w) => w,
                Err(r) => return r,
            };
            let result = if accept { bypass_consent::accept(&ws.id, &who).map(Some) } else { bypass_consent::remove(&ws.id).map(|_| None) };
            match result {
                Ok(rec) => {
                    audit_change(&caller.audit_user(), accept, &ws.handle, ingress);
                    CliResponse::ok_json(state_json(&ws, rec.as_ref(), true).to_string())
                }
                Err(e) => CliResponse::internal_error(e),
            }
        }
        _ => CliResponse::not_found(),
    }
}

#[cfg(test)]
#[path = "bypass_consent_routes_tests.rs"]
mod tests;
