//! The people's K5 Admin Agent routes (prd-k5-admin-agent-v3 §6.1):
//!
//! - `POST /cli/admin-agent/beta {mode: "on"|"off"|"status", confirmToken?}`
//!   and `GET /cli/admin-agent/beta` (status): the server switch
//!   (`adminAgents`). Owner only, both ways, with this computer's owner
//!   check (D-7, C-10.7). Off is never throttled and works from an Owner
//!   login on a checked phone (C-10.8).
//! - `POST /cli/admin-agent/switch {workspace, mode: "on"|"off", direct?,
//!   confirmToken?}`: one agent's switch (C-9). Owner only, both ways.
//! - `GET /cli/admin-agent/list`: the admin agents (an Admin reads it).
//!
//! Every route answers [`super::gate`] first: in this build the rules the
//! switch needs are missing, so each one refuses there (409
//! `admin_agents_not_available`, "Not available on this server yet.")
//! before any other read or write (§4.17 L-1, L-3). The bodies are read
//! with a fixed key list; any other key is refused 400 (C-2.2).

use k2_core::admin_agent::{self as core, codes};
use k2_vault::{Actor, Role};
use serde_json::{json, Map, Value};

use super::{check, Refusal};
use crate::cli_response::CliResponse;
use crate::routes::dispatcher::Ingress;
use crate::sidecar_routes::Caller;
use crate::vault::actor::{Channel, VaultCaller};
use crate::vault_routes::presence;

pub const BETA: &str = "/cli/admin-agent/beta";
pub const SWITCH: &str = "/cli/admin-agent/switch";
pub const LIST: &str = "/cli/admin-agent/list";

/// Every route this family has (the off-state walk visits each).
pub const ROUTES: &[&str] = &[BETA, SWITCH, LIST];

pub const MAX_BODY: usize = 4 * 1024;

const AUDIT_EVENT: &str = "admin_agent.switch";

pub fn is_route(path: &str) -> bool {
    ROUTES.contains(&path)
}

/// One request, as the dispatcher hands it over.
pub struct Request<'a> {
    pub caller: Caller,
    pub is_post: bool,
    pub body: &'a [u8],
    pub ingress: Ingress,
    /// The login's session is a phone paired without its own check
    /// (`connect_users::device_session_needs_own_pairing`, C-9.3).
    pub unchecked_phone: bool,
}

/// Who asks, at their current role.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Who {
    Owner,
    OwnerLogin(String),
    Admin(String),
}

impl Who {
    fn audit_user(&self) -> String {
        match self {
            Who::Owner => "owner".into(),
            Who::OwnerLogin(u) => format!("owner:{u}"),
            Who::Admin(u) => format!("admin:{u}"),
        }
    }

    fn vault_caller(&self) -> VaultCaller {
        match self {
            Who::OwnerLogin(u) => VaultCaller { actor: Actor::Login { username: u.clone(), role: Role::Owner }, channel: Channel::Login, session_id: None },
            Who::Admin(u) => VaultCaller { actor: Actor::Login { username: u.clone(), role: Role::Admin }, channel: Channel::Login, session_id: None },
            Who::Owner => VaultCaller { actor: Actor::Owner, channel: Channel::Plain, session_id: None },
        }
    }
}

fn owner_only() -> Refusal {
    Refusal::new(
        403,
        codes::OWNER_ONLY,
        format!("only the server's owner turns {} Admin Agents on or off, with this computer's owner check. Agents: don't run it; tell your owner.", k2_core::brand::PRODUCT_NAME),
    )
}

/// The owner token, an Owner or Admin login at its current role. Anything
/// else is refused here (a passport never gets further than this).
fn who_of(caller: &Caller) -> Result<Who, Refusal> {
    match caller {
        Caller::Owner => Ok(Who::Owner),
        Caller::Login { username } => match k2_core::connect_users::role_for_user(username) {
            Some(k2_core::connect_users::Role::Owner) => Ok(Who::OwnerLogin(username.clone())),
            Some(k2_core::connect_users::Role::Admin) => Ok(Who::Admin(username.clone())),
            _ => Err(owner_only()),
        },
        Caller::Shell { .. } | Caller::Agent(_) | Caller::AdminAgent(_) | Caller::WrongCredential => Err(owner_only()),
        Caller::Invalid => Err(Refusal::new(401, "unauthorized", "the owner token or an Owner login")),
    }
}

fn owner(who: &Who) -> Result<(), Refusal> {
    match who {
        Who::Owner | Who::OwnerLogin(_) => Ok(()),
        Who::Admin(_) => Err(owner_only()),
    }
}

/// A JSON body with only `allowed` keys (C-2.2).
fn body_of(body: &[u8], allowed: &[&str]) -> Result<Map<String, Value>, Refusal> {
    let v: Value = serde_json::from_slice(body).map_err(|_| Refusal::new(400, "bad_request", "the body is a JSON object"))?;
    let Value::Object(m) = v else {
        return Err(Refusal::new(400, "bad_request", "the body is a JSON object"));
    };
    if let Some(k) = m.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(Refusal::new(400, codes::UNKNOWN_KEY, format!("{k:?} isn't a field here (fields: {})", allowed.join(", "))));
    }
    Ok(m)
}

fn str_of<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    m.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn ok(v: Value) -> CliResponse {
    CliResponse { status: "200 OK", content_type: "application/json", body: v.to_string() }
}

fn method_not_allowed(hint: &str) -> CliResponse {
    Refusal::new(405, "method_not_allowed", hint).response()
}

fn audit(who: &Who, outcome: &str, ingress: Ingress) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, &who.audit_user(), outcome, ingress.as_str(), "-", "cli"));
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The owner check for `binding`, refused with the confirm the CLI asks
/// for (`confirm.action`, `confirm.secretId`).
fn owner_check(who: &Who, action: &str, binding: &str, token: Option<&str>, ingress: Ingress) -> Result<(), CliResponse> {
    presence::admin_agent_change(&who.vault_caller(), action, binding, token, ingress.as_str()).map_err(|e| CliResponse {
        status: super::status_line(e.status),
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": { "code": e.code, "hint": e.hint },
            "confirm": { "action": action, "secretId": binding },
        })
        .to_string(),
    })
}

/// The route: the method, then [`super::gate`], then the caller.
pub fn handle(path: &str, req: Request<'_>) -> CliResponse {
    let write = match path {
        BETA => req.is_post,
        SWITCH if !req.is_post => return method_not_allowed("turning an agent's switch on or off is a POST"),
        SWITCH => true,
        LIST if req.is_post => return method_not_allowed("the list is a GET"),
        LIST => false,
        _ => return CliResponse::not_found(),
    };
    if req.body.len() > MAX_BODY {
        return Refusal::new(413, "body_too_large", "request bodies here are at most 4 KiB").response();
    }
    if let Err(r) = super::gate(false) {
        return r.response();
    }
    let who = match who_of(&req.caller) {
        Ok(w) => w,
        Err(r) => return r.response(),
    };
    if req.unchecked_phone {
        return Refusal::new(
            403,
            "device_session_needs_own_pairing",
            "this phone was paired without its own check: pair it again from your own sign-in, or have the owner keep it, then try again",
        )
        .response();
    }
    let r = match path {
        BETA if write => beta(&who, &req),
        BETA => Ok(beta_status()),
        SWITCH => switch(&who, &req),
        _ => list(),
    };
    r.unwrap_or_else(|e| e)
}

fn beta_status() -> CliResponse {
    ok(json!({ "ok": true, "on": core::server_on(), "available": core::prereqs::met() }))
}

fn beta(who: &Who, req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let m = body_of(req.body, &["mode", "confirmToken"]).map_err(|r| r.response())?;
    let token = str_of(&m, "confirmToken");
    match str_of(&m, "mode").unwrap_or("") {
        "status" => Ok(beta_status()),
        "on" => {
            owner(who).map_err(|r| r.response())?;
            if core::server_on() {
                return Ok(ok(json!({ "ok": true, "on": true, "changed": false })));
            }
            owner_check(who, presence::ADMIN_AGENTS, check::BETA_ON, token, req.ingress)?;
            set_server(who, true, req.ingress)
        }
        "off" => {
            // C-10.8: the emergency stop is never harder than on: no
            // throttle, no cap, nothing pending blocks it.
            owner(who).map_err(|r| r.response())?;
            owner_check(who, presence::ADMIN_AGENTS, check::BETA_OFF, token, req.ingress)?;
            set_server(who, false, req.ingress)
        }
        other => Err(Refusal::new(400, "bad_request", format!("mode is on, off or status (got {other:?})")).response()),
    }
}

fn set_server(who: &Who, on: bool, ingress: Ingress) -> Result<CliResponse, CliResponse> {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::set_server(&conn, on, &who.audit_user(), now()).map_err(|e| CliResponse::internal_error(format!("the switch can't be written: {e}")))?;
    }
    audit(who, &format!("server {}", if on { "on" } else { "off" }), ingress);
    // What admin agents read follows the switch (their AGENTS.md pointer
    // and skill), off the request's thread.
    if !cfg!(test) {
        let _ = std::thread::Builder::new().name("admin-agent-teaching".into()).spawn(|| {
            k2_core::workspace::skill_regen::sync_admin_agent_teaching_everywhere();
        });
    }
    Ok(ok(json!({ "ok": true, "on": on, "changed": true })))
}

fn switch(who: &Who, req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let m = body_of(req.body, &["workspace", "mode", "direct", "confirmToken"]).map_err(|r| r.response())?;
    owner(who).map_err(|r| r.response())?;
    let on = match str_of(&m, "mode") {
        Some("on") => true,
        Some("off") => false,
        other => return Err(Refusal::new(400, "bad_request", format!("mode is on or off (got {other:?})")).response()),
    };
    let ticks: Vec<String> = match m.get("direct") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.iter().map(|v| v.as_str().map(str::to_string).ok_or(())).collect::<Result<_, _>>().map_err(|()| Refusal::new(400, "bad_request", "direct is a list of item names").response())?,
        Some(_) => return Err(Refusal::new(400, "bad_request", "direct is a list of item names").response()),
    };
    if !on && !ticks.is_empty() {
        return Err(Refusal::new(400, "bad_request", "direct goes with mode on").response());
    }
    if on {
        // C-10.5: the server switch is read again at the step.
        super::gate(true).map_err(|r| r.response())?;
    }
    let target = str_of(&m, "workspace").unwrap_or("");
    let Some((_, ws)) = crate::comms::resolve_target_project(target) else {
        return Err(Refusal::new(404, "workspace_not_found", format!("no workspace {target:?} on this server")).response());
    };
    let token = str_of(&m, "confirmToken");
    if !on {
        let was = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            core::agent_flag(&conn, &ws).unwrap_or(true)
        };
        if !was {
            return Ok(ok(json!({ "ok": true, "workspace": ws, "on": false, "changed": false })));
        }
        owner_check(who, presence::ADMIN_AGENT, &check::agent_binding(&ws, false, &[]), token, req.ingress)?;
        return set_agent(who, &ws, false, &[], req.ingress);
    }
    if let Some(x) = ticks.iter().find(|x| !core::tickable(x)) {
        return Err(Refusal::new(400, codes::TICK_NOT_CLEARED, format!("{x} can't be ticked for direct action on this server")).response());
    }
    // C-5.4: it doesn't hold "Manage the org chart" (a person turns it off first).
    let holds_org = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::org_chart::store::agents_can_manage(&conn, &ws)
    };
    if holds_org {
        return Err(Refusal::new(409, codes::HOLDS_ORG_MANAGE, "this agent holds \"Manage the org chart\": turn that off first; an admin agent can't hold it").response());
    }
    // C-3.1 / C-3.4: fenced where this box can fence, and its running chat
    // started fenced.
    let main = crate::v2_session_map::lookup_by_agent_name(&crate::canonical_session::canonical_key_for(&ws)).map(|s| s.session_id);
    if let Some(r) = super::fence_refusal(&ws, main.as_ref()) {
        return Err(r.response());
    }
    owner_check(who, presence::ADMIN_AGENT, &check::agent_binding(&ws, true, &ticks), token, req.ingress)?;
    set_agent(who, &ws, true, &ticks, req.ingress)
}

fn set_agent(who: &Who, ws: &str, on: bool, ticks: &[String], ingress: Ingress) -> Result<CliResponse, CliResponse> {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::set_agent(&conn, ws, on, &who.audit_user(), now(), ticks).map_err(|e| CliResponse::internal_error(format!("the switch can't be written: {e}")))?;
    }
    audit(who, &format!("agent {ws} {}", if on { "on" } else { "off" }), ingress);
    teach(ws);
    Ok(ok(json!({ "ok": true, "workspace": ws, "on": on, "changed": true, "direct": ticks })))
}

/// The agent's AGENTS.md pointer and skill follow its switch, off the
/// request's thread.
/// Safe to call while holding the database lock: the lookup runs on the
/// new thread.
pub(crate) fn teach(ws: &str) {
    // Unit tests run on a per-thread database; a thread of its own would
    // write another one (k2-core tests the teaching itself).
    if cfg!(test) {
        return;
    }
    let ws = ws.to_string();
    let _ = std::thread::Builder::new().name("admin-agent-teaching".into()).spawn(move || {
        let path = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row("SELECT path FROM projects WHERE id = ?1", [&ws], |r| r.get::<_, String>(0)).ok()
        };
        if let Some(path) = path {
            k2_core::workspace::skill_regen::sync_admin_agent_teaching(&path);
        }
    });
}

fn list() -> Result<CliResponse, CliResponse> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let ids = core::stored_admin_agents(&conn).map_err(|e| CliResponse::internal_error(format!("the list can't be read: {e}")))?;
    let agents: Vec<Value> = ids
        .iter()
        .map(|id| json!({ "workspace": id, "direct": core::ticks_of(&conn, id) }))
        .collect();
    Ok(ok(json!({ "ok": true, "on": core::server_on_with(&conn), "agents": agents })))
}

/// The route over TCP (`serve_tcp`), on this daemon.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve_tcp(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
    ingress: Ingress,
) {
    use tokio::io::AsyncReadExt;
    let body = if is_post {
        match crate::routes::http::read_post_body_capped(&mut *stream, buf, MAX_BODY).await {
            Ok(b) => b,
            Err(refused) => {
                let r = Refusal::new(413, "body_too_large", "request bodies here are at most 4 KiB").response();
                crate::routes::http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
                return;
            }
        }
    } else {
        let _ = stream.read(buf).await;
        Vec::new()
    };
    let caller = crate::sidecar_routes::caller_from_tcp(path, query, bearer, owner_token);
    let presented = crate::routes::http::extract_token(query).filter(|s| !s.is_empty()).or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty())).map(str::to_string);
    let p = path.split('?').next().unwrap_or(path).to_string();
    let r = tokio::task::spawn_blocking(move || {
        let unchecked_phone = presented.as_deref().is_some_and(k2_core::connect_users::device_session_needs_own_pairing);
        handle(&p, Request { caller, is_post, body: &body, ingress, unchecked_phone })
    })
    .await
    .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
}
