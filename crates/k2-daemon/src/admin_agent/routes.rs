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
/// The Owner's setup step for the server's Kessel (C-16).
pub const SETUP: &str = "/cli/admin-agent/setup";
/// A person undoes one of an admin agent's direct changes.
pub const UNDO: &str = "/cli/admin-agent/undo";
/// An admin agent's learned policy, as people read it (`?workspace=`).
pub const RULES: &str = "/cli/admin-agent/rules";
/// A person adds, accepts, rejects or removes a rule (the Owner).
pub const RULES_EDIT: &str = "/cli/admin-agent/rules/edit";

/// The Owner frees a folder and handle an admin agent's retire held (C-8.4).
pub const RELEASE: &str = "/cli/admin-agent/release";

/// The people's routes.
pub const PEOPLE_ROUTES: &[&str] = &[BETA, SWITCH, LIST, SETUP, UNDO, RULES, RULES_EDIT, RELEASE];

/// Every route this family has, the people's and the admin agent's own
/// (the off-state walk visits each).
pub fn routes() -> Vec<&'static str> {
    PEOPLE_ROUTES.iter().copied().chain(super::act::ROUTES.iter().map(|(p, _)| *p)).collect()
}

pub const MAX_BODY: usize = 4 * 1024;

const AUDIT_EVENT: &str = "admin_agent.switch";

pub fn is_route(path: &str) -> bool {
    PEOPLE_ROUTES.contains(&path) || super::act::is_route(path)
}

/// One request, as the dispatcher hands it over.
pub struct Request<'a> {
    pub caller: Caller,
    pub is_post: bool,
    pub body: &'a [u8],
    /// The query string (the GET routes' fields).
    pub query: &'a str,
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

    /// The person as the switch writers take them (`undo`, the fence at
    /// setup): never the admin agent.
    fn answerer(&self) -> crate::permission::actions::Answerer {
        use crate::permission::actions::Answerer;
        use k2_core::connect_users::Role as R;
        match self {
            Who::Owner => Answerer::OwnerToken,
            Who::OwnerLogin(u) => Answerer::Login { user: u.clone(), role: R::Owner.as_wire().to_string() },
            Who::Admin(u) => Answerer::Login { user: u.clone(), role: R::Admin.as_wire().to_string() },
        }
    }

    fn vault_caller(&self) -> VaultCaller {
        use k2_vault::{Actor, Role};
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
        format!("only the server's owner turns {} Admin Agents on or off (an Owner login or the owner token; on asks for the owner's own password). Agents: don't run it; tell your owner.", k2_core::brand::PRODUCT_NAME),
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

/// Is `caller` the Owner (the owner token or an Owner login)? Never an
/// Admin, an agent or an admin agent (the role).
pub(crate) fn is_owner(caller: &Caller) -> bool {
    who_of(caller).is_ok_and(|w| owner(&w).is_ok())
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

/// Turning an admin agent ON is the one agent switch that
/// asks for a password: the person's own sign-in password (an Owner
/// login's own password; for the owner token this computer's own check,
/// Touch ID or Windows Hello as its shortcut), through the shared confirm
/// sheet (`confirmToken` from `/cli/vault/confirm/finish`, or this
/// computer's prompt right now). Never the vault password (that method is
/// refused for these steps), never the terminal. Off never asks.
///
/// 0.47.5: a 409 means no check exists here for this caller
/// ([`presence::unavailable`]): the answer carries no `confirm`, so a client
/// never opens a password sheet nobody can answer; it shows the hint.
fn on_check(who: &Who, action: &str, binding: &str, token: Option<&str>, ingress: Ingress) -> Result<(), CliResponse> {
    presence::admin_agent_change(&who.vault_caller(), action, binding, token, ingress.as_str()).map_err(|e| {
        let confirm = if e.status == 409 { Value::Null } else { json!({ "action": action, "secretId": binding }) };
        CliResponse {
            status: super::status_line(e.status),
            content_type: "application/json",
            body: json!({ "ok": false, "error": { "code": e.code, "hint": e.hint }, "confirm": confirm }).to_string(),
        }
    })
}

/// Can `caller` confirm turning Kessel's setup line on here: the Owner
/// (the owner token or an Owner login) with a check this server offers them
/// (this computer's own, or a password: an Owner login's own, or for the
/// owner token an owner login's or the owner's own linked account's).
/// `None` for anyone the line isn't for (an Admin, a Member, an agent) or
/// while the build doesn't take the step. The Kessel sheet reads it from
/// the setup status (`kesselAdminConfirm`) to say up front when it can't.
pub(crate) fn kessel_confirm_available(caller: &Caller) -> Option<bool> {
    if super::gate(false).is_err() {
        return None;
    }
    let who = who_of(caller).ok().filter(|w| owner(w).is_ok())?;
    Some(!presence::methods(&who.vault_caller(), presence::ADMIN_AGENTS).is_empty())
}

/// Kessel's setup line (C-16): the Owner role and the Owner's password,
/// asked up front in `POST /cli/first-run/kessel`, before anything is made
/// (a cancel leaves nothing half-made). Err: the HTTP status and the
/// answer's `adminAgent` field (`error`, and `confirm` for the sheet to ask
/// with; none on a 409, where no check exists for this caller here).
pub(crate) fn kessel_confirm(caller: &Caller, token: Option<&str>) -> Result<(), (u16, Value)> {
    if super::gate(false).is_err() {
        return Err((409, json!({ "on": false, "error": { "code": codes::NOT_AVAILABLE, "hint": core::NOT_AVAILABLE_HINT } })));
    }
    let who = who_of(caller)
        .and_then(|w| owner(&w).map(|()| w))
        .map_err(|r| (r.status, json!({ "on": false, "error": { "code": r.code.unwrap_or(codes::OWNER_ONLY), "hint": r.hint } })))?;
    on_check(&who, presence::ADMIN_AGENTS, super::setup::SETUP_BINDING, token, Ingress::Loopback).map_err(|r| {
        let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        let status = r.status.get(..3).and_then(|c| c.parse().ok()).unwrap_or(403);
        (status, json!({ "on": false, "error": v["error"], "confirm": v["confirm"] }))
    })
}

/// The route: the method, then [`super::gate`], then the caller.
pub fn handle(path: &str, req: Request<'_>) -> CliResponse {
    if super::act::is_route(path) {
        if req.body.len() > MAX_BODY {
            return Refusal::new(413, "body_too_large", "request bodies here are at most 4 KiB").response();
        }
        return super::act::handle(path, &req.caller, req.is_post, req.body, req.query, req.ingress);
    }
    if !method_ok(path, req.is_post) {
        return match path {
            SWITCH | SETUP | UNDO | RULES_EDIT | RELEASE => method_not_allowed("this is a POST"),
            LIST | RULES => method_not_allowed("this is a GET"),
            _ => CliResponse::not_found(),
        };
    }
    let write = req.is_post;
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
        SETUP => setup(&who, &req),
        UNDO => undo(&who, &req),
        RULES => rules(&req),
        RULES_EDIT => rules_edit(&who, &req),
        RELEASE => release(&who, &req),
        _ => list(),
    };
    r.unwrap_or_else(|e| e)
}

/// Does `path` take this method (a route of this family)?
pub fn method_ok(path: &str, is_post: bool) -> bool {
    if let Some((_, post)) = super::act::ROUTES.iter().find(|(p, _)| *p == path) {
        return *post == is_post;
    }
    match path {
        BETA => true,
        SWITCH | SETUP | UNDO | RULES_EDIT | RELEASE => is_post,
        LIST | RULES => !is_post,
        _ => false,
    }
}

/// `POST /cli/admin-agent/setup`: the Owner's step that makes the
/// server's Kessel its admin agent (C-16), both switches (the Owner role
/// and the Owner's password). The Kessel sheet takes the same step inside
/// `POST /cli/first-run/kessel` ([`kessel_step`]).
fn setup(who: &Who, req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    // The Owner role, then the Owner's password (on).
    let m = body_of(req.body, &["confirmToken"]).map_err(|r| r.response())?;
    owner(who).map_err(|r| r.response())?;
    on_check(who, presence::ADMIN_AGENTS, super::setup::SETUP_BINDING, str_of(&m, "confirmToken"), req.ingress)?;
    let person = who.answerer();
    match super::setup::turn_on(&who.audit_user(), &person) {
        Ok(done) => {
            audit(who, &format!("setup {} on", done.workspace_id), req.ingress);
            Ok(ok(json!({ "ok": true, "adminAgent": done.json() })))
        }
        Err((code, hint)) => Err(Refusal::new(409, code, hint).response()),
    }
}

/// The Kessel sheet's line (C-16): after `POST /cli/first-run/kessel` made
/// Kessel, the same request's `adminAgent: true` runs the setup step for
/// `caller` (the owner token or an Owner login; an Admin never: the
/// role), after [`kessel_confirm`] took the Owner's password before
/// Kessel was made. The answer's `adminAgent` field says what happened.
pub(crate) fn kessel_step(caller: &Caller) -> Value {
    let fail = |code: &str, hint: String| json!({ "on": false, "error": { "code": code, "hint": hint } });
    if super::gate(false).is_err() {
        return fail(codes::NOT_AVAILABLE, core::NOT_AVAILABLE_HINT.to_string());
    }
    let who = match who_of(caller).and_then(|w| owner(&w).map(|()| w)) {
        Ok(w) => w,
        Err(r) => return fail(r.code.unwrap_or(codes::OWNER_ONLY), r.hint),
    };
    match super::setup::turn_on(&who.audit_user(), &who.answerer()) {
        Ok(done) => done.json(),
        Err((code, hint)) => fail(code, hint),
    }
}

/// `POST /cli/admin-agent/undo {action}`: a person reverses one of an
/// admin agent's direct switch changes (the Steward's condition d), as
/// themselves, through the same writer (its floor and Owner-only rules).
fn undo(who: &Who, req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let m = body_of(req.body, &["action"]).map_err(|r| r.response())?;
    let Some(id) = m.get("action").and_then(Value::as_i64) else {
        return Err(Refusal::new(400, "bad_request", "action is the change's number (records list them)").response());
    };
    let step = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::action_by_id(&conn, id).map_err(|e| CliResponse::internal_error(e.to_string()))?
    };
    let Some(step) = step.filter(|s| s.outcome == "applied") else {
        return Err(Refusal::new(404, "not_found", format!("no change {id} to undo")).response());
    };
    if step.undone_by.is_some() {
        return Ok(ok(json!({ "ok": true, "action": id, "changed": false, "undoneBy": step.undone_by })));
    }
    let Some(value) = step.value else {
        return Err(Refusal::new(409, "cant_undo", "this change can't be undone from here").response());
    };
    let switch = core::SET_SWITCHES.iter().find(|(_, w)| *w == step.writer).map(|(s, _)| (*s).to_string()).or_else(|| step.writer.strip_prefix("access:").map(str::to_string));
    let (Some(switch), Some(ws)) = (switch, crate::sidecar_routes::workspace_by_id(&step.target)) else {
        return Err(Refusal::new(409, "cant_undo", "this change can't be undone from here").response());
    };
    // An App core's change undoes with its core's name.
    let r = crate::agent_access::write_switch(&who.answerer(), &switch, &ws, step.detail.as_deref(), !value, "admin-agent-undo");
    if !r.status.starts_with("200") {
        return Err(r);
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = core::mark_undone(&conn, id, &who.audit_user(), now());
    }
    audit(who, &format!("undo {id} {} {switch}={}", step.target, !value), req.ingress);
    Ok(ok(json!({ "ok": true, "action": id, "changed": true, "workspace": ws.handle, "switch": switch, "value": !value })))
}

/// `POST /cli/admin-agent/release {name}`: the Owner (the owner token or an
/// Owner login; an Admin never) frees a folder and handle an admin agent's
/// retire held (C-8.4), logged.
fn release(who: &Who, req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let m = body_of(req.body, &["name"]).map_err(|r| r.response())?;
    owner(who).map_err(|r| r.response())?;
    let name = str_of(&m, "name").ok_or_else(|| Refusal::new(400, "usage", "name the handle or folder to release").response())?;
    let freed = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::release_name(&conn, name, &who.audit_user(), now()).map_err(|e| CliResponse::internal_error(e.to_string()))?
    };
    audit(who, &format!("release {name} freed={freed}"), req.ingress);
    Ok(ok(json!({ "ok": true, "name": name, "released": freed > 0 })))
}

/// `GET /cli/admin-agent/rules?workspace=`: an admin agent's learned
/// policy, every rule with its state (an Owner or Admin reads it).
fn rules(req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let token = crate::routes::http::parse_params("/", req.query).remove("workspace").unwrap_or_default();
    let Some((_, ws)) = crate::comms::resolve_target_project(token.trim()) else {
        return Err(Refusal::new(404, "workspace_not_found", format!("no workspace {token:?} on this server")).response());
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let rules = core::rules_of(&conn, &ws, true).map_err(|e| CliResponse::internal_error(e.to_string()))?;
    Ok(ok(json!({ "ok": true, "workspace": ws, "rules": rules })))
}

/// `POST /cli/admin-agent/rules/edit {workspace, op, id?, text?}`: the
/// Owner adds a rule, accepts or rejects a proposed one, or removes one
/// (the Steward's condition c: the agent never edits its own policy).
fn rules_edit(who: &Who, req: &Request<'_>) -> Result<CliResponse, CliResponse> {
    let m = body_of(req.body, &["workspace", "op", "id", "text", "scope"]).map_err(|r| r.response())?;
    owner(who).map_err(|r| r.response())?;
    // A rule a person adds carries its scope too (M1); read before the lock.
    let scope = if str_of(&m, "op") == Some("add") {
        Some(super::act::scope_of(m.get("scope")).map_err(|e| Refusal::new(400, "bad_request", e).response())?)
    } else {
        None
    };
    let token = str_of(&m, "workspace").unwrap_or("");
    let Some((_, ws)) = crate::comms::resolve_target_project(token) else {
        return Err(Refusal::new(404, "workspace_not_found", format!("no workspace {token:?} on this server")).response());
    };
    let id = m.get("id").and_then(Value::as_i64);
    let by = who.audit_user();
    let at = now();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let bad = |e: String| Refusal::new(400, "bad_request", e).response();
    let need_id = || id.ok_or_else(|| Refusal::new(400, "bad_request", "id names the rule").response());
    let (changed, rule) = match str_of(&m, "op") {
        Some("add") => {
            let scope = scope.as_ref().ok_or_else(|| Refusal::new(400, "bad_request", "a rule names its scope").response())?;
            (true, Some(core::add_rule(&conn, &ws, str_of(&m, "text").unwrap_or(""), scope, &by, at).map_err(bad)?))
        }
        Some("accept") => (core::decide_rule(&conn, &ws, need_id()?, true, &by, at).map_err(bad)?, id),
        Some("reject") => (core::decide_rule(&conn, &ws, need_id()?, false, &by, at).map_err(bad)?, id),
        Some("remove") => (core::remove_rule(&conn, &ws, need_id()?, &by, at).map_err(bad)?, id),
        other => return Err(Refusal::new(400, "bad_request", format!("op is add, accept, reject or remove (got {other:?})")).response()),
    };
    let text = rule.and_then(|id| core::rules_of(&conn, &ws, true).ok()?.into_iter().find(|r| r.id == id)).map(|r| r.text);
    drop(conn);
    audit(who, &format!("rules {ws} {} {}", str_of(&m, "op").unwrap_or("-"), rule.unwrap_or(0)), req.ingress);
    // The admin agent hears it (a message from K2, never its person's
    // words): an accepted rule is a source it may name from now on.
    if changed {
        if let (Some(id), Some(text)) = (rule, text) {
            let what = match str_of(&m, "op") {
                Some("add") | Some("accept") => format!("Your person accepted rule {id} for your policy: \u{201c}{text}\u{201d}. Name it as --source policy:{id}."),
                Some("reject") => format!("Your person rejected the rule you proposed ({id}): \u{201c}{text}\u{201d}. Until they say otherwise, ask them first for that."),
                _ => format!("Your person removed rule {id} from your policy: \u{201c}{text}\u{201d}. Ask them first for that from now on."),
            };
            crate::apps::alerts::notify(&ws, &format!("[{} admin agent policy] {what}", k2_core::brand::PRODUCT_NAME));
        }
    }
    Ok(ok(json!({ "ok": true, "workspace": ws, "id": rule, "changed": changed })))
}

fn beta_status() -> CliResponse {
    ok(json!({ "ok": true, "on": core::server_on(), "available": core::prereqs::met(), "ready": not_ready().is_empty(), "notReady": not_ready(), "hire": core::prereqs::fenced_hirer_rule() }))
}

/// Why this server can't have an admin agent now, in plain words (empty:
/// it can). Each agent's own fence is checked when it is turned on.
pub(crate) fn not_ready() -> Vec<&'static str> {
    let mut why = Vec::new();
    if !core::prereqs::met() {
        why.push("agent sessions on this server can still reach the owner's token");
    }
    if !super::box_can_fence() {
        why.push(super::CANT_FENCE_HINT);
    }
    why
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
            on_check(who, presence::ADMIN_AGENTS, check::BETA_ON, token, req.ingress)?;
            set_server(who, true, req.ingress)
        }
        "off" => {
            // C-10.8: the emergency stop is never harder than on: no
            // throttle, no cap, nothing pending blocks it.
            owner(who).map_err(|r| r.response())?;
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
    if !on {
        let was = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            core::agent_flag(&conn, &ws).unwrap_or(true)
        };
        if !was {
            return Ok(ok(json!({ "ok": true, "workspace": ws, "on": false, "changed": false })));
        }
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
    on_check(who, presence::ADMIN_AGENT, &check::agent_binding(&ws, true, &ticks), str_of(&m, "confirmToken"), req.ingress)?;
    set_agent(who, &ws, true, &ticks, req.ingress)
}

fn set_agent(who: &Who, ws: &str, on: bool, ticks: &[String], ingress: Ingress) -> Result<CliResponse, CliResponse> {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::set_agent(&conn, ws, on, &who.audit_user(), now(), ticks).map_err(|e| CliResponse::internal_error(format!("the switch can't be written: {e}")))?;
    }
    audit(who, &format!("agent {ws} {}", if on { "on" } else { "off" }), ingress);
    // Turning it on adds the "Overseeing the agents on this server"
    // context layer once (never again after a person removes it); off
    // leaves the layer and a person's edits alone.
    let mut layer_added = false;
    if on {
        // Rules accepted in an earlier turn go back to proposed, for a
        // person to look at again (the Steward's nit).
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = core::reshow_rules(&conn, ws);
        }
        let path = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row("SELECT path FROM projects WHERE id = ?1", [ws], |r| r.get::<_, String>(0)).ok()
        };
        if let Some(path) = path {
            match core::ensure_oversight_layer(ws, &path, &super::name_of(ws), &crate::permission::present::workspace_handle(ws), now()) {
                Ok(added) => layer_added = added,
                Err(e) => k2_core::log_debug!("ERROR [admin-agent] the oversight layer for {ws}: {e}"),
            }
        }
    }
    teach(ws);
    Ok(ok(json!({ "ok": true, "workspace": ws, "on": on, "changed": true, "direct": ticks, "contextLayerAdded": layer_added })))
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
    let q = query.to_string();
    let r = tokio::task::spawn_blocking(move || {
        let unchecked_phone = presented.as_deref().is_some_and(k2_core::connect_users::device_session_needs_own_pairing);
        handle(&p, Request { caller, is_post, body: &body, query: &q, ingress, unchecked_phone })
    })
    .await
    .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
}
