//! `k2 sidecar` v1 routes (`.k2/prds/prd-k2-sidecar-cli-v1.md`).
//!
//! - `POST /cli/sidecar/new`   — open (or resume) a named sidecar.
//! - `GET  /cli/sidecar/list`  — the workspace's sidecars, live and asleep.
//! - `POST /cli/sidecar/stop`  — stop the process, keep everything else.
//! - `POST /cli/agent-access/set` — the Agent tab's switches, among them
//!   "Let this agent manage its sidecars" (`agents_manage`) and, since
//!   0299, "Let this agent hire agents" (`agents_hire`) (Owner/Admin only;
//!   not an agent verb).
//!
//! The daemon owns the whole job (SC2). A sidecar is an ordinary
//! `tab-<pane group>` harness session spawned in-process through
//! [`crate::spawn::spawn_agent_session_v2_blocking`] (SC29), never through
//! `/cli/sessions/v2/spawn`. The TCP dispatcher and the per-cell socket
//! both build a [`Caller`] and call [`handle`].
//!
//! The per-harness identity and resume rules live in `k2_core::sidecar`
//! (the module doc has the harness table). This file adds the parts that
//! need the live session map: who is calling, the agent gate (§7.3), the
//! cap, stop, the adoption watch for codex/hermes, and the relaunch plan
//! restart recovery and the `k2 msg` wake share (SC48). An agy sidecar's
//! conversation is bound by `crate::agy_pairing`, which follows every agy
//! chat; this file starts no watch for it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use k2_core::{cli_name, log_debug, product_name};
use k2_core::sidecar::{self as core, SidecarError};
use parking_lot::Mutex;

use crate::cli_response::CliResponse;
use crate::session_token::ValidatedHook;
use crate::v2_session_map;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// Who is calling a sidecar route (§7.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// The owner daemon token (a terminal outside K2, a script).
    Owner,
    /// A Connect login. Its role already cleared the route floor
    /// (`route_policy::role_gate`): Admin+ for new/stop/access.
    Login { username: String },
    /// A passport from a plain shell tab (a human typing in K2). Its
    /// workspace's agent on most routes (0.46.20). Remote desktop places
    /// it as the person who opened it, at that person's role now, and a
    /// pinned-chat move from it is stamped with that person
    /// ([`crate::session_origin::tab_acts_as`]).
    Shell { project_id: String },
    /// A passport from a harness session (an agent).
    Agent(AgentCaller),
    /// A K5 Admin Agent's live main session (prd-k5-admin-agent-v3 C-4):
    /// made only by `crate::admin_agent::identify`, after every identity
    /// rule. Never the owner and never a login: every arm that meets it
    /// refuses or treats it as an agent of its own workspace; the static
    /// test in `admin_agent::caller_scan_tests` holds that.
    AdminAgent(crate::admin_agent::AdminAgentCaller),
    /// App pass, API key, API cell passport (`wrong_credential`).
    WrongCredential,
    /// No valid credential.
    Invalid,
}

/// The validated session behind an agent passport (SC36).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCaller {
    pub project_id: String,
    /// `v2_session_map` key of the calling session (`None` when the
    /// session is no longer live).
    pub map_key: Option<String>,
    pub args: Vec<String>,
    pub sandboxed: bool,
}

impl Caller {
    pub(crate) fn audit_user(&self) -> String {
        match self {
            Caller::Owner => "owner".to_string(),
            Caller::Login { username } => format!("login:{username}"),
            Caller::Shell { project_id } => format!("shell:{}", ws_handle(project_id)),
            Caller::Agent(a) => format!("agent:{}", ws_handle(&a.project_id)),
            Caller::AdminAgent(a) => format!("admin-agent:{}", ws_handle(a.workspace_id())),
            Caller::WrongCredential => "wrong-credential".to_string(),
            Caller::Invalid => "-".to_string(),
        }
    }

    /// Human form for `createdBy` / the pointer line. The owner token is
    /// stamped by the 0.46.0 rule (linked username, else `owner`).
    pub(crate) fn display(&self) -> String {
        match self {
            Caller::Owner => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),
            Caller::Login { username } => username.clone(),
            Caller::Shell { project_id } => format!("{} (shell)", ws_handle(project_id)),
            Caller::Agent(a) => format!("{} (agent)", ws_handle(&a.project_id)),
            Caller::AdminAgent(a) => format!("{} (agent)", ws_handle(a.workspace_id())),
            _ => "-".to_string(),
        }
    }

    pub(crate) fn passport_project(&self) -> Option<&str> {
        match self {
            Caller::Shell { project_id } => Some(project_id),
            Caller::Agent(a) => Some(&a.project_id),
            Caller::AdminAgent(a) => Some(a.workspace_id()),
            _ => None,
        }
    }
}

/// Human form of a stored `created_by` label. The handle in an `agent:` /
/// `shell:` label is the one the opener had then; it is shown as that
/// workspace's handle NOW (0.46.19: a renamed workspace's sidecars read
/// `k4-gardener (agent)`, not the old name). A name no workspace has any
/// more (a deleted workspace) is shown as stored.
pub fn created_by_display(raw: &str) -> String {
    if let Some(ws) = raw.strip_prefix("agent:") {
        format!("{} (agent)", current_handle(ws))
    } else if let Some(ws) = raw.strip_prefix("shell:") {
        format!("{} (shell)", current_handle(ws))
    } else if let Some(user) = raw.strip_prefix("login:") {
        user.to_string()
    } else {
        raw.to_string()
    }
}

/// The current handle of the workspace that had (or has) `name`.
fn current_handle(name: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace::handle::current_handle_for_name(&conn, name).unwrap_or_else(|| name.to_string())
}

/// True when a stored `created_by` says an agent of `ws` opened the sidecar:
/// `agent:<handle>` with the handle `ws` has now, or one it had before a
/// rename (its alias; aliases never move to another workspace, and a name
/// another workspace has as its handle never counts).
pub(crate) fn opened_by_agent_of(created_by: Option<&str>, ws: &Workspace) -> bool {
    let Some(name) = created_by.and_then(|c| c.strip_prefix("agent:")) else {
        return false;
    };
    if name == ws.handle {
        return true;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace::handle::current_handle_for_name(&conn, name)
        .is_some_and(|h| h.eq_ignore_ascii_case(&ws.handle))
}

fn ws_handle(project_id: &str) -> String {
    k2_core::workspace_session_handles::workspace_address_name_shared(project_id)
        .unwrap_or_else(|_| project_id.to_string())
}

/// Classify a validated passport by the session it belongs to (SC36):
/// `api-*` → wrong credential; a person's own shell tab (by how K2 started
/// it, [`crate::session_origin`]) → shell; else agent.
pub fn caller_from_hook(v: &ValidatedHook) -> Caller {
    caller_from_session(&v.session_id, &v.principal)
}

/// [`caller_from_hook`] for the per-cell socket, which holds the bound
/// session id and principal.
pub fn caller_from_session(
    session_id: &str,
    principal: &crate::session_token::HookPrincipal,
) -> Caller {
    let v = principal;
    let project_id = v.workspace_uuid.clone();
    let live = v2_session_map::snapshot()
        .into_iter()
        .find(|(_, s)| s.session_id.to_string() == session_id);
    match live {
        Some((key, s)) => {
            if k2_core::workspace_session_handles::is_api_agent_name(&key) {
                return Caller::WrongCredential;
            }
            // 0.46.18: by how K2 started the session, never by the program
            // it runs (an agent's launch block can say `bash`). Only a
            // person's own shell tab is a shell; no recorded origin is an
            // agent (fail closed).
            match crate::session_origin::of(&s.session_id) {
                Some(crate::session_origin::SessionOrigin::PersonShellTab) => Caller::Shell { project_id },
                Some(crate::session_origin::SessionOrigin::Agent) | None => Caller::Agent(AgentCaller {
                    project_id,
                    map_key: Some(key),
                    args: s.args.clone(),
                    sandboxed: matches!(s.sandbox, k2_core::terminal::SandboxSpec::Microvm),
                }),
            }
        }
        None => {
            if v.agent_address.starts_with("api-") {
                return Caller::WrongCredential;
            }
            // A passport whose session is gone: fail closed as an agent
            // that is not the canonical session.
            Caller::Agent(AgentCaller {
                project_id,
                map_key: None,
                args: Vec::new(),
                sandboxed: false,
            })
        }
    }
}

/// Classify a TCP caller. `query` is the dispatcher's effective auth
/// query (Bearer / cookie already folded into `token=`).
pub fn caller_from_tcp(path: &str, query: &str, bearer: Option<&str>, owner_token: &str) -> Caller {
    let presented = crate::routes::http::extract_token(query)
        .filter(|s| !s.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("");
    if presented.is_empty() {
        return Caller::Invalid;
    }
    if k2_core::skin::is_skin_token(presented) || presented.starts_with("k2sk_") {
        return Caller::WrongCredential;
    }
    if crate::routes::http::ct_eq_token(presented, owner_token) {
        return Caller::Owner;
    }
    if let Some(username) = k2_core::connect_users::validate_session(presented) {
        return Caller::Login { username };
    }
    if let Some(v) = crate::session_token::require_hook(presented, path) {
        return caller_from_hook(&v);
    }
    if crate::session_token::validate_hook(presented).is_some() {
        // A real passport on a route that is not an agent verb
        // (`/cli/agent-access/set`).
        return Caller::WrongCredential;
    }
    Caller::Invalid
}

// ── Responses ─────────────────────────────────────────────────────────

pub(crate) fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        410 => "410 Gone",
        413 => "413 Payload Too Large",
        _ => "500 Internal Server Error",
    }
}

pub(crate) fn refusal(e: &SidecarError) -> CliResponse {
    CliResponse {
        status: status_line(e.status),
        content_type: "application/json",
        body: serde_json::json!({ "error": { "code": e.code, "hint": e.hint } }).to_string(),
    }
}

pub(crate) fn err(code: &'static str, status: u16, hint: impl Into<String>) -> SidecarError {
    SidecarError::new(code, status, hint)
}

/// A git step K2 would run for a fenced agent's passport (`what`: a
/// worktree for `sidecar new --worktree`, Land): 403 `fenced_agent_git`,
/// never a card. A person, or an agent without the fence, goes
/// on to the usual checks.
pub(crate) fn fenced_agent_refusal(caller: &Caller, what: &str) -> Option<SidecarError> {
    let Caller::Agent(a) = caller else { return None };
    crate::agent_isolation::is_fenced(&a.project_id)
        .then(|| err(crate::agent_isolation::FENCED_GIT, 403, crate::agent_isolation::fenced_git_hint(what)))
}

/// [`fenced_agent_refusal`] for `sidecar new --worktree`.
pub(crate) fn fenced_worktree_refusal(caller: &Caller) -> Option<SidecarError> {
    fenced_agent_refusal(caller, "a worktree")
}

/// 413 for an over-cap body; the caller closes the socket (SC42).
pub fn too_large(path: &str) -> CliResponse {
    let limit = if path == "/cli/sidecar/new" {
        core::NEW_BODY_MAX_BYTES
    } else {
        core::SMALL_BODY_MAX_BYTES
    };
    refusal(&err(
        "body_too_large",
        413,
        format!("request bodies here are at most {} KiB", limit / 1024),
    ))
}

/// Body cap for a sidecar route.
pub fn body_cap(path: &str) -> usize {
    if path == "/cli/sidecar/new" {
        core::NEW_BODY_MAX_BYTES
    } else {
        core::SMALL_BODY_MAX_BYTES
    }
}

/// Is this one of the sidecar routes? (Workbench W1, 0.46.7, adds
/// review, interrupt, land and retire: `crate::sidecar_worktree`.)
pub fn is_route(path: &str) -> bool {
    matches!(
        path,
        "/cli/sidecar/new"
            | "/cli/sidecar/list"
            | "/cli/sidecar/stop"
            | "/cli/sidecar/archive"
            | "/cli/agent-access/set"
            | "/cli/sidecar/review"
            | "/cli/sidecar/interrupt"
            | "/cli/sidecar/land"
            | "/cli/sidecar/retire"
    )
}

/// POST-only routes (`require_post` → 405).
pub fn is_post_route(path: &str) -> bool {
    matches!(
        path,
        "/cli/sidecar/new"
            | "/cli/sidecar/stop"
            | "/cli/sidecar/archive"
            | "/cli/agent-access/set"
            | "/cli/sidecar/interrupt"
            | "/cli/sidecar/land"
            | "/cli/sidecar/retire"
    )
}

// ── Audit (§7.6, SC46) ───────────────────────────────────────────────

pub(crate) fn audit(event: &str, caller: &Caller, outcome: &str, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        event,
        &caller.audit_user(),
        outcome.to_string(),
        ingress,
        "-",
        "cli",
    ));
}

// ── Entry ─────────────────────────────────────────────────────────────

/// Route a sidecar request. Blocking (spawns, DB, file IO): call from
/// `spawn_blocking`. `params` are the query params (list reads
/// `workspace` from there).
pub fn handle(
    path: &str,
    caller: Caller,
    body: &[u8],
    params: &HashMap<String, String>,
    ingress: &str,
) -> CliResponse {
    match path {
        "/cli/sidecar/new" => {
            let (resp, event, outcome) = match handle_new(&caller, body) {
                Ok((v, resumed, outcome)) => (
                    CliResponse::ok_json(v.to_string()),
                    if resumed {
                        "sidecar-resume"
                    } else {
                        "sidecar-new"
                    },
                    outcome,
                ),
                Err(e) => (refusal(&e), "sidecar-new", format!("refused:{}", e.code)),
            };
            audit(event, &caller, &outcome, ingress);
            resp
        }
        "/cli/sidecar/stop" => {
            let (resp, outcome) = match handle_stop(&caller, body) {
                Ok((v, outcome)) => (CliResponse::ok_json(v.to_string()), outcome),
                Err(e) => (refusal(&e), format!("refused:{}", e.code)),
            };
            audit("sidecar-stop", &caller, &outcome, ingress);
            resp
        }
        "/cli/sidecar/archive" => {
            let (resp, outcome) = match handle_archive(&caller, body) {
                Ok((v, outcome)) => (CliResponse::ok_json(v.to_string()), outcome),
                Err(e) => (refusal(&e), format!("refused:{}", e.code)),
            };
            audit("sidecar-archive", &caller, &outcome, ingress);
            resp
        }
        "/cli/sidecar/list" => match handle_list(&caller, params) {
            Ok(v) => CliResponse::ok_json(v.to_string()),
            Err(e) => refusal(&e),
        },
        // Workbench W1 (0.46.7): worktree sidecars.
        "/cli/sidecar/review" | "/cli/sidecar/interrupt" | "/cli/sidecar/land" | "/cli/sidecar/retire" => {
            crate::sidecar_worktree::handle(path, &caller, body, params, ingress)
        }
        "/cli/agent-access/set" => {
            let (resp, outcome) = match handle_access(&caller, body) {
                Ok((v, outcome)) => {
                    // The card answer record (K5 B-3i): a person's direct
                    // change of a card-backed switch. A card's own apply
                    // (`permission-card`) is recorded by the card's row.
                    if ingress != "permission-card" {
                        crate::card_audit::switch_set_directly(&caller, body, params);
                    }
                    (CliResponse::ok_json(v.to_string()), outcome)
                }
                Err(e) => (refusal(&e), format!("refused:{}", e.code)),
            };
            audit("agent-access-set", &caller, &outcome, ingress);
            resp
        }
        _ => CliResponse::not_found(),
    }
}

/// The route-level entry for `POST /cli/agent-access/set` (permission
/// cards, prd-agent-settings-cards-v1 §6.4, C15): the Agent tab's switch
/// writer as the person who answered the card. The route's login floor
/// (route_policy's Admin row, which `role_gate` applies on the Settings
/// door) is checked again here with the login's current role; then the
/// same [`handle`] Settings reaches runs, so `handle_access`'s own rules
/// (`compute_manage` owner-only both ways, the owner-only Apps raises)
/// and its `agent-access-set` audit line are exactly Settings'.
/// `body` is the route's own `{toggle, workspace, value, core?}`.
pub(crate) fn access_entry(who: &crate::permission::actions::Answerer, body: &serde_json::Value) -> CliResponse {
    let caller = match crate::permission::actions::switches::route_floor(who, "/cli/agent-access/set") {
        Ok(c) => c,
        Err(r) => return r,
    };
    // 0.46.20: a loosening here is one the gate passed (a card's confirm,
    // the signed approval), never a write on its own.
    if let Err(r) = crate::agent_access::presence::writer_check(body) {
        return r;
    }
    handle("/cli/agent-access/set", caller, body.to_string().as_bytes(), &HashMap::new(), "permission-card")
}

// ── Shared resolution ────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) struct Workspace {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) handle: String,
}

pub(crate) fn workspace_by_id(id: &str) -> Option<Workspace> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let p = k2_core::db::schema::Project::get(&conn, id).ok()?;
    let handle = k2_core::workspace_session_handles::workspace_address_name(&conn, &p.id)
        .unwrap_or_else(|_| p.id.clone());
    Some(Workspace {
        id: p.id,
        path: p.path,
        handle,
    })
}

pub(crate) fn workspace_by_token(token: &str) -> Option<Workspace> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if let Some(w) = workspace_by_id(token) {
        return Some(w);
    }
    // A path may reach us un-canonicalized (`/var/…` vs the stored
    // `/private/var/…` on macOS): try the canonical form too.
    let path = crate::workspace_msg::resolve_workspace(token).or_else(|| {
        token
            .starts_with('/')
            .then(|| dunce::canonicalize(&token).ok())
            .flatten()
            .and_then(|c| crate::workspace_msg::resolve_workspace(&c.to_string_lossy()))
    })?;
    let id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)?
    };
    workspace_by_id(&id)
}

/// The target workspace. A passport's workspace always comes from the
/// passport; naming a different one is `forbidden` (§5.2 step 1). Owners
/// and logins must name one.
pub(crate) fn target_workspace(caller: &Caller, requested: Option<&str>) -> Result<Workspace, SidecarError> {
    let requested = requested.map(str::trim).filter(|s| !s.is_empty());
    match caller {
        Caller::Agent(_) | Caller::Shell { .. } => {
            let own = caller.passport_project().unwrap_or_default();
            let ws = workspace_by_id(own).ok_or_else(|| {
                err(
                    "workspace_not_found",
                    404,
                    "your workspace is not registered",
                )
            })?;
            if let Some(req) = requested {
                let other = workspace_by_token(req);
                let same = other.as_ref().is_some_and(|o| o.id == ws.id);
                // A K2 shell tab is its workspace's agent (0.46.20):
                // another workspace is a person's, from their own login.
                if !same && matches!(caller, Caller::Shell { .. }) {
                    return Err(err("forbidden", 403, format!("an agent may act only on its own workspace. {}", crate::apps::routes::SHELL_TAB_NOTE)));
                }
                if !same {
                    return Err(err(
                        "forbidden",
                        403,
                        "an agent may act only on its own workspace",
                    ));
                }
            }
            Ok(ws)
        }
        _ => {
            let req = requested
                .ok_or_else(|| err("workspace_not_found", 404, "pass --workspace <workspace>"))?;
            workspace_by_token(req)
                .ok_or_else(|| err("workspace_not_found", 404, format!("no workspace '{req}'")))
        }
    }
}

pub(crate) fn require_credential(caller: &Caller) -> Result<(), SidecarError> {
    match caller {
        Caller::WrongCredential => Err(err(
            "wrong_credential",
            403,
            "app passes, API keys and API sessions cannot manage sidecars",
        )),
        Caller::Invalid => Err(err("forbidden", 403, "invalid or missing token")),
        _ => Ok(()),
    }
}

pub(crate) const GATED_HINT: &str = concat!("Ask your human to turn on 'Let this agent manage its sidecars' in Settings → Workspaces / Agents → {ws} → Permissions (or run ", cli_name!(), " sidecar access on --workspace {ws} as the owner).");

/// The interim agent gate (§7.3 rules 1–3). Rule 5 (no more power) is
/// checked once the preset is known.
pub(crate) fn agent_gate(caller: &Caller, ws: &Workspace) -> Result<(), SidecarError> {
    let Caller::Agent(a) = caller else {
        return Ok(());
    };
    if !k2_core::workspace::settings::agents_can_manage_agents(&a.project_id) {
        return Err(err("gated", 403, GATED_HINT.replace("{ws}", &ws.handle)));
    }
    if a.project_id != ws.id {
        return Err(err(
            "forbidden",
            403,
            "an agent may act only on its own workspace",
        ));
    }
    if a.map_key.as_deref() != Some(a.project_id.as_str()) {
        return Err(err(
            "forbidden",
            403,
            "only the workspace's Primary may open or stop sidecars; sidecars cannot",
        ));
    }
    if a.sandboxed {
        return Err(err(
            "forbidden",
            403,
            "a sandboxed session may not open host sidecars",
        ));
    }
    Ok(())
}

static WORKSPACE_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

pub(crate) fn workspace_lock(project_id: &str) -> Arc<Mutex<()>> {
    let map = WORKSPACE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    map.lock()
        .entry(format!("sidecar:{project_id}"))
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// A live `tab-*` map entry.
pub(crate) fn live_session(agent_name: &str) -> Option<Arc<k2_core::terminal::DaemonPtySession>> {
    v2_session_map::lookup_by_agent_name(agent_name).filter(|s| s.is_child_alive())
}

/// Live sidecars in a workspace (app-made included) — the cap count.
pub(crate) fn live_sidecar_count(ws: &Workspace) -> usize {
    let snapshot = v2_session_map::snapshot();
    let db = k2_core::db::shared();
    let conn = db.lock();
    snapshot
        .into_iter()
        .filter(|(key, s)| {
            k2_core::workspace_session_handles::is_tab_agent_name(key)
                && s.is_child_alive()
                && s.program
                    .as_deref()
                    .and_then(core::supported_provider)
                    .is_some()
                && (k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &ws.id, key)
                    .ok()
                    .flatten()
                    .is_some()
                    || s.cwd
                        .as_ref()
                        .map(|p| p.to_string_lossy() == ws.path)
                        .unwrap_or(false))
        })
        .count()
}

/// Parse a JSON body (`{}` for an empty one).
pub(crate) fn json_body(body: &[u8]) -> Result<serde_json::Value, SidecarError> {
    let text = std::str::from_utf8(body)
        .map_err(|_| err("brief_not_text", 400, "the request is not UTF-8 text"))?;
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str(text)
        .map_err(|e| err("bad_request", 400, format!("request body is not JSON: {e}")))
}

pub(crate) fn str_field<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

/// The durable tab row for a conversation key in a workspace.
pub(crate) fn tab_row_for_key(
    project_id: &str,
    key: &str,
) -> Option<k2_core::db::schema::WorkspaceTabSession> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let by_sid = k2_core::db::schema::WorkspaceTabSession::list_by_project(&conn, project_id)
        .ok()?
        .into_iter()
        .find(|r| {
            r.agent_name.starts_with("tab-")
                && (r.session_id.as_deref().map(str::trim) == Some(key) || r.pane_group_id == key)
        });
    by_sid
}

// ── new (§5.2) ───────────────────────────────────────────────────────

enum Plan {
    New,
    /// Asleep: the tab row is kept.
    Asleep(k2_core::db::schema::WorkspaceTabSession),
    /// Closed: no tab row; `key` is the conversation id.
    Closed {
        key: String,
    },
}

fn handle_new(
    caller: &Caller,
    body: &[u8],
) -> Result<(serde_json::Value, bool, String), SidecarError> {
    require_credential(caller)?;
    let v = json_body(body)?;
    let ws = target_workspace(caller, str_field(&v, "workspace"))?;
    agent_gate(caller, &ws)?;

    let name = str_field(&v, "name").unwrap_or("").trim().to_string();
    let mut harness = str_field(&v, "harness").unwrap_or("").trim().to_string();
    // `k2 sessions new` with neither --cli nor --harness (WS-N1): an agent
    // gets its own CLI; a person the workspace main chat's CLI.
    if harness.is_empty() && v.get("defaultHarness").and_then(|d| d.as_bool()) == Some(true) {
        harness = default_harness(caller, &ws).ok_or_else(|| {
            err("harness_unknown", 400, "pass --cli <cli> (claude, codex, grok, gemini, agy, cursor, pi, hermes)")
        })?;
    }
    let model = str_field(&v, "model")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    // The model goes on the harness's command line: a model id, never a flag.
    crate::v1_host_sessions::check_model(model.as_deref()).map_err(|e| err("bad_request", 400, e))?;
    let brief: Option<String> = match v.get("brief") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(err("brief_not_text", 400, "brief must be a string")),
    };
    if let Some(b) = brief.as_deref() {
        core::check_brief(b)?;
    }
    let brief = brief.filter(|b| !b.trim().is_empty());
    // Workbench W1 (0.46.7): `worktree: true` runs the sidecar in its own
    // git worktree (`.worktrees/k2-<name>`, branch `k2/<name>`), cut from
    // `base` (default: the workspace's default branch).
    let want_worktree = match v.get("worktree") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(_) => return Err(err("bad_request", 400, "worktree must be true or false")),
    };
    let base = str_field(&v, "base").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if base.is_some() && !want_worktree {
        return Err(err("bad_request", 400, "--base goes with --worktree (the commit a new worktree starts from)"));
    }

    let lock = workspace_lock(&ws.id);
    let _guard = lock.lock();

    let preset = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::resolve_preset(&conn, &harness)?
    };
    // §7.3 rule 5: every preset's declared skip-approval flags count.
    let all_danger: Vec<String> = match caller {
        Caller::Agent(_) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::db::schema::AgentPreset::list(&conn)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|p| p.danger_flags)
                .filter_map(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                .flatten()
                .collect()
        }
        _ => Vec::new(),
    };
    // An agent may not open a sidecar with more power than itself: checked
    // on the preset here, and again on the argv that really launches (a
    // sleeping sidecar resumes with its own saved arguments).
    let more_power_than = |launch: &[String]| -> Result<(), SidecarError> {
        if let Caller::Agent(a) = caller {
            if core::carries_skip_approvals(launch, &all_danger) && !core::carries_skip_approvals(&a.args, &all_danger) {
                return Err(err(
                    "forbidden",
                    403,
                    format!(
                        "preset '{}' skips approvals and your session does not; an agent may not open a sidecar with more power than itself",
                        preset.label
                    ),
                ));
            }
        }
        Ok(())
    };
    more_power_than(&preset.args)?;

    let slug = core::validate_name(&name, &ws.handle)?;
    let address = k2_core::workspace_session_handles::format_address(&ws.handle, Some(&slug));

    // Collision (§5.2 step 4).
    let resolved = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace_session_handles::resolve_handle(&conn, &ws.id, &slug)
    };
    let plan = match resolved {
        Err(e) if e.contains("more than one") => {
            return Err(err(
                "name_ambiguous",
                409,
                format!("'{slug}' matches more than one chat; rename one in Chats"),
            ))
        }
        Err(_) => {
            // Q7 / TR11: a retired name stays reserved to the chat that had
            // it. Refuse instead of making a stranger, which would also
            // overwrite the renamed sidecar's `.k2/sidecars/<name>/BRIEF.md`
            // (its row still points there).
            let owner = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                k2_core::workspace_session_handles::alias_owner(&conn, &ws.id, &slug)
                    .map(|o| o.map(|key| {
                        let ordinal = k2_core::workspace_session_handles::get(&conn, &ws.id, &key)
                            .ok()
                            .flatten()
                            .map(|r| r.ordinal);
                        let current = k2_core::workspace_session_handles::current_handle_for(&conn, &ws.id, &key)
                            .ok()
                            .flatten();
                        (ordinal, current)
                    }))
            };
            match owner {
                Ok(Some((ordinal, current))) => {
                    let was = match ordinal {
                        Some(n) => format!("{}/{n}", ws.handle),
                        None => "another sidecar".to_string(),
                    };
                    let now = current.clone().unwrap_or_else(|| slug.clone());
                    return Err(err(
                        "name_reserved",
                        409,
                        format!(
                            "{slug} was {was}'s name (now {}/{now}); pick another name, or resume it with `{CLI_NAME} sidecar new {now}`",
                            ws.handle
                        ),
                    ));
                }
                Ok(None) => Plan::New,
                Err(e) => return Err(err("internal", 500, e)),
            }
        }
        Ok(key) => {
            let canonical =
                k2_core::workspace_session_handles::conversation_is_canonical_shared(&ws.id, &key);
            if canonical {
                return Err(err(
                    "name_taken",
                    409,
                    format!("'{slug}' is the workspace's Primary"),
                ));
            }
            match tab_row_for_key(&ws.id, &key) {
                Some(row) => {
                    if live_session(&row.agent_name).is_some() {
                        return Err(err(
                            "sidecar_live",
                            409,
                            format!("{address} is already running; message it with: {CLI_NAME} msg {address} \"…\""),
                        ));
                    }
                    let row_provider = row
                        .command
                        .as_deref()
                        .and_then(core::supported_provider)
                        .map(|p| p.provider);
                    if row_provider != Some(preset.provider) {
                        return Err(err(
                            "name_taken",
                            409,
                            format!(
                                "'{slug}' belongs to a {} chat; pick another name",
                                row_provider.unwrap_or("non-sidecar")
                            ),
                        ));
                    }
                    Plan::Asleep(row)
                }
                None => {
                    let named = {
                        let db = k2_core::db::shared();
                        let conn = db.lock();
                        core::named_provider(&conn, &key)
                    };
                    match named.as_deref() {
                        Some(p) if p == preset.provider => {
                            // A codex / hermes sidecar closed before its id was
                            // discovered (an agy one before it was paired) left
                            // its name on the pane key: there is no conversation
                            // to resume, so open it fresh.
                            let never_adopted = match core::identity_style(p) {
                                Some(core::IdentityStyle::Discover) => {
                                    !core::existing_conversation_ids(p, &ws.path).contains(&key)
                                }
                                Some(core::IdentityStyle::Paired) => !core::conversation_exists(p, &key, &ws.path),
                                _ => false,
                            };
                            if never_adopted {
                                Plan::New
                            } else {
                                Plan::Closed { key }
                            }
                        }
                        Some(p) => {
                            return Err(err(
                                "name_taken",
                                409,
                                format!("'{slug}' belongs to a {p} chat; pick another name"),
                            ))
                        }
                        None => {
                            return Err(err(
                                "name_taken",
                                409,
                                format!("'{slug}' is already used in this workspace"),
                            ))
                        }
                    }
                }
            }
        }
    };

    // Worktree sidecars (Workbench W1): a sleeping one resumes in its own
    // worktree, a retired one keeps its name with its Thread, and an
    // existing plain sidecar is never moved into a worktree (vs-live C2).
    let existing_wt = match &plan {
        Plan::Asleep(row) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::worktree_task::store::get(&conn, &ws.id, &row.pane_group_id)
        }
        _ => None,
    };
    if let Some(m) = &existing_wt {
        if m.retired_at.is_some() {
            return Err(err(
                "sidecar_retired",
                409,
                format!(
                    "{address} was retired ({}); its name stays with its Thread. Pick another name",
                    m.retired_how.as_deref().unwrap_or("retired")
                ),
            ));
        }
    }
    if want_worktree && !matches!(plan, Plan::New) && existing_wt.is_none() {
        return Err(err(
            "name_taken",
            409,
            format!("'{slug}' is a sidecar without a worktree; {PRODUCT_NAME} does not move a sidecar into a worktree. Pick another name"),
        ));
    }
    let make_worktree = want_worktree && matches!(plan, Plan::New);
    // A fenced agent's worktrees are its own, made in its own terminal:
    // K2 doesn't run git's checkout for it.
    if make_worktree {
        if let Some(e) = fenced_worktree_refusal(caller) {
            return Err(e);
        }
    }
    if make_worktree {
        let open = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::worktree_task::store::open_count(&conn, &ws.id)
        };
        let cap = core::cap();
        if open >= cap {
            return Err(err(
                "worktree_cap",
                409,
                format!(
                    "{} already has {open} worktree sidecars (the cap is {cap}; stopped ones count until retired); retire one first ({CLI_NAME} sidecar retire <name>)",
                    ws.handle
                ),
            ));
        }
    }

    // Cap (§8.1).
    let cap = core::cap();
    if live_sidecar_count(&ws) >= cap {
        return Err(err(
            "sidecar_cap",
            409,
            format!(
                "{} already has {cap} live sidecars; stop one first ({CLI_NAME} sidecar stop <name>)",
                ws.handle
            ),
        ));
    }

    // Installed (§5.2 step 6).
    if core::resolve_binary(&preset.program).is_none() {
        return Err(err(
            "harness_not_installed",
            409,
            core::install_hint(&preset.program),
        ));
    }

    // The worktree (Workbench W1), made after every refusal that needs no
    // git. Rolled back (worktree to the Trash, branch, row and name gone)
    // if anything fails before the sidecar runs.
    let mut new_wt = if make_worktree {
        Some(crate::sidecar_worktree::NewWorktree::create(&ws, &slug, base.as_deref(), Some(caller.display()))?)
    } else {
        None
    };
    // Where the harness runs: the new or existing worktree, else the root.
    let run_dir: String = match (&new_wt, &plan) {
        (Some(w), _) => w.created.path.clone(),
        (None, Plan::Asleep(row)) if existing_wt.is_some() => {
            let dir = row.cwd.clone().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| ws.path.clone());
            if !std::path::Path::new(&dir).is_dir() {
                return Err(err(
                    "worktree_missing",
                    409,
                    format!("{address}'s worktree {dir} is gone; retire it ({CLI_NAME} sidecar retire {slug} --discard)"),
                ));
            }
            dir
        }
        _ => ws.path.clone(),
    };
    let run_ws = Workspace { path: run_dir.clone(), ..ws.clone() };
    // A worktree sidecar runs outside the root, where its brief lives: it
    // gets the brief's absolute path (vs-live C4).
    let brief_ref = |rel: &str| -> String {
        if run_dir == ws.path {
            rel.to_string()
        } else {
            std::path::Path::new(&ws.path).join(rel).to_string_lossy().into_owned()
        }
    };

    let started_by = caller.display();
    let created_by_raw = caller.audit_user();
    let resumed = !matches!(plan, Plan::New);

    // Ids + argv.
    let (pg, mut args, cid): (String, Vec<String>, Option<String>) = match &plan {
        Plan::New => {
            let pg = uuid::Uuid::new_v4().to_string();
            let (args, cid) = core::fresh_identity_args(
                preset.provider,
                &preset.program,
                &preset.args,
                &run_dir,
                &preset.env,
            )
            .map_err(|e| err("harness_not_installed", 409, e))?;
            (pg, args, cid)
        }
        Plan::Asleep(row) => {
            let saved: Vec<String> = row
                .args_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_else(|| preset.args.clone());
            let sid = row
                .session_id
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let sid = match sid {
                Some(s) => Some(s),
                None => try_adopt_now(
                    &run_ws,
                    &row.pane_group_id,
                    preset.provider,
                    &address,
                    brief.is_none(),
                ),
            };
            match sid {
                Some(sid) => (
                    row.pane_group_id.clone(),
                    core::resume_argv(&preset.program, &saved, &sid, &run_dir),
                    Some(sid),
                ),
                None => (
                    row.pane_group_id.clone(),
                    core::strip_session_identity(&preset.program, &saved),
                    None,
                ),
            }
        }
        Plan::Closed { key } => {
            let pg = uuid::Uuid::new_v4().to_string();
            (
                pg,
                core::resume_argv(&preset.program, &preset.args, key, &run_dir),
                Some(key.clone()),
            )
        }
    };
    let program = match &plan {
        Plan::Asleep(row) => row
            .command
            .clone()
            .unwrap_or_else(|| preset.program.clone()),
        _ => preset.program.clone(),
    };
    if let Some(m) = model.as_deref() {
        let (ws_default, force) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::workspace::model_splice::load_workspace_model(&conn, &ws.path)
        };
        args = k2_core::workspace::model_splice::decide_and_apply(
            &program,
            &args,
            Some(m),
            ws_default.as_deref(),
            resumed,
            force,
        )
        .args;
    }
    // The argv that really launches (a sleeping sidecar's saved arguments).
    more_power_than(&args)?;

    // Name binding (SC32): new sidecars only; a resume keeps its name.
    if matches!(plan, Plan::New) {
        let key = cid.clone().unwrap_or_else(|| pg.clone());
        // A stale pane-keyed name for a never-adopted (never-paired), closed
        // sidecar. Looked up before the lock below is taken.
        let stale = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::workspace_session_handles::resolve_handle(&conn, &ws.id, &slug).ok()
        }
        .filter(|stale| *stale != key && tab_row_for_key(&ws.id, stale).is_none());
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Some(stale) = stale {
            let _ = conn.execute("DELETE FROM chat_session_names WHERE session_id = ?1", rusqlite::params![stale]);
        }
        core::bind_name(&conn, &ws.id, preset.provider, &key, &slug, &name)?;
        if let Some(w) = new_wt.as_mut() {
            w.name_key = Some(key);
        }
    }
    let display_name = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let key = cid.clone().unwrap_or_else(|| pg.clone());
        k2_core::workspace_session_handles::custom_name_for_session_id(&conn, &key)
            .ok()
            .flatten()
            .unwrap_or_else(|| name.clone())
    };

    // Brief (§6.4).
    let brief_info = match brief.as_deref() {
        Some(text) => Some(
            core::write_brief(std::path::Path::new(&ws.path), &slug, text)
                .map_err(|e| err("bad_request", 400, e))?,
        ),
        None => None,
    };
    let launch_prompt = match (&brief_info, resumed, cid.is_some()) {
        (Some(b), false, _) => Some(core::pointer_message(
            &address,
            &ws.handle,
            &started_by,
            &brief_ref(&b.rel_path),
        )),
        (Some(b), true, true) => Some(core::brief_changed_message(&address, &brief_ref(&b.rel_path))),
        // A resume that could not find the old conversation starts fresh.
        (Some(b), true, false) => Some(core::restarted_message(&address, &ws.handle, &brief_ref(&b.rel_path))),
        (None, true, false) => {
            existing_brief(&ws, &pg).map(|rel| core::restarted_message(&address, &ws.handle, &brief_ref(&rel)))
        }
        (None, _, _) => None,
    };

    // Discover harnesses: ids that exist before the spawn never count.
    let discover = cid.is_none()
        && core::identity_style(preset.provider) == Some(core::IdentityStyle::Discover);
    let exclude = if discover {
        core::existing_conversation_ids(preset.provider, &run_dir)
    } else {
        HashSet::new()
    };
    let since = chrono::Utc::now().timestamp();

    let agent_name = format!("tab-{pg}");
    crate::v2_spawn::clear_closed_tab(&agent_name);
    let outcome =
        crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
            agent_name: agent_name.clone(),
            project_id: Some(ws.id.clone()),
            cwd: run_dir.clone(),
            command: Some(program.clone()),
            args: Some(args.clone()),
            cols: 120,
            rows: 38,
            canonical_key: Some(agent_name.clone()),
            env: preset.env.clone(),
            // the preset's env is owner-set (R8)
            env_owner_set: true,
            launch_prompt: launch_prompt.clone(),
            label: Some(display_name.clone()),
        })
        // Folder trust (SS11): held/denied is its own 409, with the message
        // that says how the owner decides. One runner per conversation
        // (WS-O13): a conversation another live session holds is a 409.
        .map_err(|e| spawn_error(&e))?;
    // The sidecar runs: its worktree stays whatever happens below.
    let worktree_out = new_wt.take().map(|w| w.keep());
    if run_dir != ws.path {
        crate::sidecar_worktree::ensure_tab_row(&ws, &pg, &agent_name, &run_dir)?;
    }

    // Tab-row sidecar columns (SC38).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let created = match &plan {
            Plan::Asleep(_) => None,
            _ => Some(created_by_raw.as_str()),
        };
        core::stamp_meta(
            &conn,
            &ws.id,
            &pg,
            created,
            brief_info.as_ref().map(|b| b.rel_path.as_str()),
            discover.then_some(since),
        )
        .map_err(|e| err("spawn_failed", 500, e))?;
        // Worktree columns (migration 0251).
        if let Some(w) = &worktree_out {
            k2_core::worktree_task::store::stamp_new(
                &conn,
                &ws.id,
                &pg,
                &w.ws_row_id,
                &w.created.branch,
                &w.created.dir,
                w.created.base.onto.as_deref(),
            )
            .map_err(|e| err("spawn_failed", 500, e))?;
        }
    }
    if discover {
        spawn_adoption_watch(AdoptWatch {
            project_id: ws.id.clone(),
            project_path: run_dir.clone(),
            pane_group_id: pg.clone(),
            provider: preset.provider,
            address: address.clone(),
            since,
            exclude,
            has_brief: launch_prompt.is_some(),
        });
    }

    // A harness without a first-turn argument (hermes) gets the pointer
    // pasted once its TUI is ready.
    let delivered = match (&launch_prompt, outcome.launch_prompt_attached) {
        (None, _) => "none",
        (Some(_), true) => "launch_param",
        (Some(p), false) => {
            let sid = outcome.session_id;
            let payload = p.clone();
            let profile = k2_core::workspace::provider_resume::injection_profile_for_provider(
                preset.provider,
            );
            std::thread::spawn(move || {
                let ok = crate::workspace_msg::type_first_turn(
                    &sid,
                    &payload,
                    Duration::from_secs(60),
                    &profile,
                );
                log_debug!("[sidecar] post-spawn pointer inject session={sid} delivered={ok}");
            });
            "inject"
        }
    };

    // Saved layout (SC34) + tab title, every client.
    write_layout_and_title(&ws, &pg, &display_name, &program, cid.as_deref());

    let (brief_json, brief_audit) = match &brief_info {
        Some(b) => (
            serde_json::json!({ "path": b.rel_path, "bytes": b.bytes, "delivered": delivered }),
            format!(" brief_bytes={} brief_sha={}", b.bytes, b.sha12),
        ),
        None => (serde_json::Value::Null, String::new()),
    };
    let created_by_out = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::meta(&conn, &ws.id, &pg).and_then(|m| m.created_by)
    };
    log_debug!(
        "[sidecar] {} {address} pg={pg} harness={} session={}{}",
        if resumed { "resumed" } else { "opened" },
        preset.provider,
        outcome.session_id,
        brief_audit
    );
    let body = serde_json::json!({
        "ok": true,
        "address": address,
        "workspace": ws.handle,
        "handle": slug,
        "name": display_name,
        "harness": preset.provider,
        "preset": preset.label,
        "model": model,
        "sessionId": outcome.session_id.to_string(),
        "conversationId": cid,
        "paneGroupId": pg,
        "brief": brief_json,
        "resumed": resumed,
        "createdBy": created_by_out.as_deref().map(created_by_display),
    });
    // Workbench W1: where a worktree sidecar runs (never on a plain one).
    let mut body = body;
    let mut wt_audit = String::new();
    if let Some(w) = &worktree_out {
        body["worktree"] = serde_json::json!({
            "branch": w.created.branch,
            "dir": w.created.dir,
            "base": w.created.base.name,
            "baseSha": w.created.base.sha,
            "onto": w.created.base.onto,
        });
        wt_audit = format!(" worktree={} base={}", w.created.branch, &w.created.base.sha[..12.min(w.created.base.sha.len())]);
    } else if let (Some(m), Plan::Asleep(_)) = (&existing_wt, &plan) {
        body["worktree"] = serde_json::json!({ "branch": m.branch, "dir": m.dir, "onto": m.base_ref });
    }
    Ok((body, resumed, format!("ok {address}{brief_audit}{wt_audit}")))
}

/// The CLI a `k2 sessions new` without --cli runs: the calling agent's
/// own CLI, else the workspace main chat's.
fn default_harness(caller: &Caller, ws: &Workspace) -> Option<String> {
    if let Caller::Agent(a) = caller {
        let own = a
            .map_key
            .as_deref()
            .and_then(v2_session_map::lookup_by_agent_name)
            .and_then(|s| s.program.clone())
            .and_then(|p| core::supported_provider(&p).map(|r| r.provider.to_string()));
        if own.is_some() {
            return own;
        }
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceSession::get(&conn, &ws.id)
        .ok()
        .flatten()
        .map(|r| r.harness.trim().to_string())
        .filter(|h| !h.is_empty())
}

/// A spawn error as its refusal: folder trust held/denied and the
/// one-runner rule are 409s; anything else is `spawn_failed`.
pub(crate) fn spawn_error(e: &str) -> SidecarError {
    if let Some(sentence) = crate::conversation_owner::spawn_refusal_in(e) {
        return err("conversation_live", 409, sentence.to_string());
    }
    match k2_core::cli_folder_trust::gate::refusal_in_text(e) {
        Some(r) if r.error == k2_core::cli_folder_trust::gate::DENIED => err("folder_trust_denied", 409, r.message),
        Some(r) => err("folder_trust_pending", 409, r.message),
        None => err("spawn_failed", 500, e.to_string()),
    }
}

/// The stored brief path for a pane group, when the file still exists.
pub(crate) fn existing_brief(ws: &Workspace, pg: &str) -> Option<String> {
    let rel = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::meta(&conn, &ws.id, pg).and_then(|m| m.brief_path)
    }?;
    std::path::Path::new(&ws.path)
        .join(&rel)
        .is_file()
        .then_some(rel)
}

pub(crate) fn write_layout_and_title(ws: &Workspace, pg: &str, title: &str, program: &str, cid: Option<&str>) {
    match core::ensure_layout_tab(&ws.id, pg, title, Some(program), cid) {
        Ok(core::LayoutWrite::Wrote {
            workspace_id,
            revision,
        }) => {
            let _ =
                crate::session_events::emit(crate::session_events::SessionEvent::TabOrderChanged {
                    workspace_path: ws.path.clone(),
                    project: ws.id.clone(),
                    workspace: workspace_id,
                    revision,
                });
        }
        Ok(_) => {}
        Err(e) => log_debug!("[sidecar] layout write failed pg={pg}: {e}"),
    }
    let tab_id = core::adopted_tab_id(pg);
    match k2_core::db_ops::tab_title_set(&ws.id, &tab_id, title, true) {
        Ok(()) => {
            let _ =
                crate::session_events::emit(crate::session_events::SessionEvent::TabTitleChanged {
                    workspace_path: ws.path.clone(),
                    project: ws.id.clone(),
                    tab_id,
                    title: title.to_string(),
                    locked: true,
                });
        }
        Err(e) => log_debug!("[sidecar] tab title write failed pg={pg}: {e}"),
    }
}

// ── list (§5.3) ───────────────────────────────────────────────────────

fn handle_list(
    caller: &Caller,
    params: &HashMap<String, String>,
) -> Result<serde_json::Value, SidecarError> {
    require_credential(caller)?;
    let ws = target_workspace(caller, params.get("workspace").map(String::as_str))?;
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::list_rows(&conn, &ws.id).map_err(|e| err("bad_request", 500, e))?
    };
    let mut live = 0usize;
    let sidecars: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|r| {
            let session = live_session(&r.agent_name);
            if session.is_some() {
                live += 1;
            }
            let handle = r.handle.clone();
            // Workbench W1: a worktree sidecar's worktree, git state and
            // inbox state (`worktree`, `taskState`, `activity`).
            let extras = crate::sidecar_worktree::list_extras(&ws, &r.pane_group_id, session.as_deref());
            let mut row = serde_json::json!({
                "address": handle.as_deref().map(|h| k2_core::workspace_session_handles::format_address(&ws.handle, Some(h))),
                "handle": handle,
                "name": r.name,
                "harness": r.provider,
                "state": if session.is_some() { "live" } else { "asleep" },
                "attached": session.as_ref().is_some_and(|s| s.subscriber_count() > 0),
                "sessionId": session.as_ref().map(|s| s.session_id.to_string()),
                "conversationId": r.conversation_id,
                "paneGroupId": r.pane_group_id,
                "createdBy": r.created_by.as_deref().map(created_by_display),
                "brief": r.brief_path,
                "lastSeenAt": r.last_seen_at,
            });
            if let (Some(obj), Some(serde_json::Value::Object(more))) = (row.as_object_mut(), extras) {
                obj.extend(more);
            }
            row
        })
        .collect();
    let open_worktrees = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::worktree_task::store::open_count(&conn, &ws.id)
    };
    Ok(serde_json::json!({
        "ok": true,
        "workspace": ws.handle,
        "cap": core::cap(),
        "live": live,
        "agentsCanManage": k2_core::workspace::settings::agents_can_manage_agents(&ws.id),
        "agentsCanHire": k2_core::workspace::settings::agents_can_hire_agents(&ws.id),
        "worktrees": { "open": open_worktrees, "cap": core::cap() },
        "sidecars": sidecars,
    }))
}

// ── stop (§5.4) ───────────────────────────────────────────────────────

fn handle_stop(caller: &Caller, body: &[u8]) -> Result<(serde_json::Value, String), SidecarError> {
    require_credential(caller)?;
    let v = json_body(body)?;
    let ws = target_workspace(caller, str_field(&v, "workspace"))?;
    agent_gate(caller, &ws)?;
    let force = v.get("force").and_then(|f| f.as_bool()).unwrap_or(false);
    if force && matches!(caller, Caller::Agent(_)) {
        return Err(err("forbidden", 403, "agents may not use --force"));
    }
    let raw = str_field(&v, "name").unwrap_or("").trim().to_string();
    if raw.is_empty() {
        return Err(err("no_such_sidecar", 404, "name the sidecar to stop"));
    }
    // An address `<ws>/<name>` (WS-N3, `k2 sessions stop k2/x`): the
    // workspace half must be this workspace.
    let token = sidecar_token(&ws, &raw, "stop")?;

    let lock = workspace_lock(&ws.id);
    let _guard = lock.lock();

    let key = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace_session_handles::resolve_handle(&conn, &ws.id, &token)
    }
    .map_err(|_| {
        err(
            "no_such_sidecar",
            404,
            format!("no sidecar '{raw}' in {}", ws.handle),
        )
    })?;
    let row = tab_row_for_key(&ws.id, &key)
        .filter(|r| {
            r.command
                .as_deref()
                .and_then(core::supported_provider)
                .is_some()
        })
        .ok_or_else(|| {
            err(
                "no_such_sidecar",
                404,
                format!("no sidecar '{raw}' in {}", ws.handle),
            )
        })?;
    let handle = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::handle_read_only(&conn, &ws.id, &key).unwrap_or(token.clone())
    };
    let address = k2_core::workspace_session_handles::format_address(&ws.handle, Some(&handle));

    let meta = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::meta(&conn, &ws.id, &row.pane_group_id).unwrap_or_default()
    };
    if let Caller::Agent(_) = caller {
        if !opened_by_agent_of(meta.created_by.as_deref(), &ws) {
            return Err(err(
                "forbidden",
                403,
                "an agent may stop only sidecars an agent of this workspace opened; ask your human",
            ));
        }
    }

    let Some(session) = live_session(&row.agent_name) else {
        return Ok((
            serde_json::json!({ "ok": true, "address": address, "stopped": false, "state": "asleep" }),
            format!("ok {address} already-asleep"),
        ));
    };
    if session.subscriber_count() > 0 && !force {
        return Err(err(
            "sidecar_attached",
            409,
            format!("someone is viewing {address}; close its tab or pass --force"),
        ));
    }

    // A codex/hermes sidecar that still waits for its id: look once more
    // before the process goes away.
    if row
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
        && meta.adopt_since.is_some()
    {
        if let Some(provider) = row
            .command
            .as_deref()
            .and_then(core::supported_provider)
            .map(|p| p.provider)
        {
            // A worktree sidecar's conversation lives under its worktree.
            let run_ws = Workspace {
                path: row.cwd.clone().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| ws.path.clone()),
                ..ws.clone()
            };
            let _ = try_adopt_now(
                &run_ws,
                &row.pane_group_id,
                provider,
                &address,
                meta.brief_path.is_none(),
            );
        }
    }

    // agy: the last look for its conversation while it still holds the
    // lock (as closing its tab does).
    crate::agy_pairing::look_now(&session.session_id.to_string(), chrono::Utc::now().timestamp_millis());
    crate::v2_spawn::record_closed_tab(&row.agent_name);
    v2_session_map::unregister(&row.agent_name);
    session.kill();

    match core::remove_layout_tab(&ws.id, &row.pane_group_id) {
        Ok(core::LayoutWrite::Wrote {
            workspace_id,
            revision,
        }) => {
            let _ =
                crate::session_events::emit(crate::session_events::SessionEvent::TabOrderChanged {
                    workspace_path: ws.path.clone(),
                    project: ws.id.clone(),
                    workspace: workspace_id,
                    revision,
                });
        }
        Ok(_) => {}
        Err(e) => log_debug!(
            "[sidecar] layout remove failed pg={}: {e}",
            row.pane_group_id
        ),
    }
    Ok((
        serde_json::json!({ "ok": true, "address": address, "stopped": true, "state": "asleep" }),
        format!("ok {address}"),
    ))
}

// ── archive ───────────────────────────────────────────────────────────

/// `k2 sidecar archive <name>` / `--all-stopped` (0.46.8): take stopped
/// sidecars off `k2 sidecar list`. What a tab close with `clear_index` does:
/// the tab row goes. The transcript stays on disk (`k2 sessions --past`), the
/// Thread stays, and the name stays with its conversation, so `k2 sidecar new`
/// on that name resumes it. The same gate as stop. A live sidecar is refused
/// (stop it first), and so is a worktree sidecar, whose worktree `retire` must
/// deal with; a retired one has no worktree left, so it may go.
fn handle_archive(caller: &Caller, body: &[u8]) -> Result<(serde_json::Value, String), SidecarError> {
    require_credential(caller)?;
    let v = json_body(body)?;
    let ws = target_workspace(caller, str_field(&v, "workspace"))?;
    agent_gate(caller, &ws)?;
    let all = v.get("allStopped").and_then(|a| a.as_bool()).unwrap_or(false);
    let raw = str_field(&v, "name").unwrap_or("").trim().to_string();
    if all == !raw.is_empty() {
        return Err(err("bad_request", 400, "name one sidecar, or pass --all-stopped"));
    }

    let lock = workspace_lock(&ws.id);
    let _guard = lock.lock();
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::list_rows(&conn, &ws.id).map_err(|e| err("bad_request", 500, e))?
    };

    if all {
        let mut archived = Vec::new();
        let mut skipped = Vec::new();
        for r in &rows {
            let address = sidecar_address(&ws, r);
            if conversation_live(&ws.id, &r.conversation_key) {
                continue;
            }
            match archive_row(caller, &ws, r, &address) {
                Ok(()) => archived.push(address),
                Err(e) => skipped.push(serde_json::json!({ "address": address, "code": e.code, "hint": e.hint })),
            }
        }
        let count = archived.len();
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "archived": archived, "skipped": skipped, "count": count }),
            format!("ok {} archived={count}", ws.handle),
        ));
    }

    let token = sidecar_token(&ws, &raw, "archive")?;
    let key = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace_session_handles::resolve_handle(&conn, &ws.id, &token)
    }
    .map_err(|_| err("no_such_sidecar", 404, format!("no sidecar '{raw}' in {}", ws.handle)))?;
    let Some(row) = rows.iter().find(|r| r.conversation_key == key) else {
        return Err(err("no_such_sidecar", 404, format!("no sidecar '{raw}' in {}: nothing to archive ({CLI_NAME} sidecar list)", ws.handle)));
    };
    let address = sidecar_address(&ws, row);
    if conversation_live(&ws.id, &key) {
        return Err(err("sidecar_live", 409, format!("{address} is running; stop it first: {CLI_NAME} sidecar stop {token}")));
    }
    archive_row(caller, &ws, row, &address)?;
    Ok((serde_json::json!({ "ok": true, "address": address, "archived": true }), format!("ok {address}")))
}

fn sidecar_address(ws: &Workspace, row: &core::SidecarRow) -> String {
    k2_core::workspace_session_handles::format_address(&ws.handle, Some(row.handle.as_deref().unwrap_or(&row.pane_group_id)))
}

/// A sidecar named by the caller, as stop and archive take it: its handle, or
/// its `<ws>/<name>` address in this workspace. Never the main session.
fn sidecar_token(ws: &Workspace, raw: &str, verb: &str) -> Result<String, SidecarError> {
    let mut raw = raw.to_string();
    if let Some((ws_part, handle)) = k2_core::workspace_session_handles::split_workspace_handle(&raw) {
        if !k2_core::workspace_session_handles::address_tokens_match(ws_part, &ws.handle) {
            return Err(err(
                "forbidden",
                403,
                format!("{raw} is not in {}; an agent may act only on its own workspace", ws.handle),
            ));
        }
        raw = handle.to_string();
    }
    if raw == ws.handle {
        return Err(err(
            "forbidden",
            403,
            format!("{raw} is Primary; {verb} only sidecars ({CLI_NAME} sessions shows them)"),
        ));
    }
    Ok(k2_core::workspace_session_handles::slugify_custom_name(&raw).unwrap_or_else(|_| raw.to_lowercase()))
}

/// Is any tab row of this conversation running? (`list_rows` folds them.)
fn conversation_live(project_id: &str, key: &str) -> bool {
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceTabSession::list_by_project(&conn, project_id).unwrap_or_default()
    };
    rows.iter()
        .filter(|r| r.session_id.as_deref().map(str::trim) == Some(key) || r.pane_group_id == key)
        .any(|r| live_session(&r.agent_name).is_some())
}

/// The refusals, then the removal. The caller checked it isn't running.
fn archive_row(caller: &Caller, ws: &Workspace, row: &core::SidecarRow, address: &str) -> Result<(), SidecarError> {
    if let Caller::Agent(_) = caller {
        if !opened_by_agent_of(row.created_by.as_deref(), ws) {
            return Err(err(
                "forbidden",
                403,
                "an agent may archive only sidecars an agent of this workspace opened; ask your human",
            ));
        }
    }
    let worktree = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::worktree_task::store::get(&conn, &ws.id, &row.pane_group_id)
    };
    if worktree.is_some_and(|m| m.retired_at.is_none()) {
        return Err(err(
            "worktree_sidecar",
            409,
            format!("{address} has its own git worktree, so it wasn't archived. Nothing more is needed unless you want it gone: retiring it removes the worktree, so a person does that ({CLI_NAME} sidecar review {address}, then {CLI_NAME} sidecar retire {address}; an agent that runs retire is refused and gets the line to ask with)."),
        ));
    }
    crate::v2_spawn::record_closed_tab(&row.agent_name);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "DELETE FROM workspace_tab_sessions WHERE project_id = ?1 AND (pane_group_id = ?2 OR (session_id IS NOT NULL AND TRIM(session_id) = ?3))",
            rusqlite::params![ws.id, row.pane_group_id, row.conversation_key],
        )
        .map_err(|e| err("bad_request", 500, format!("archive {address}: {e}")))?;
    }
    match core::remove_layout_tab(&ws.id, &row.pane_group_id) {
        Ok(core::LayoutWrite::Wrote { workspace_id, revision }) => {
            let _ = crate::session_events::emit(crate::session_events::SessionEvent::TabOrderChanged {
                workspace_path: ws.path.clone(),
                project: ws.id.clone(),
                workspace: workspace_id,
                revision,
            });
        }
        Ok(_) => {}
        Err(e) => log_debug!("[sidecar] layout remove failed pg={}: {e}", row.pane_group_id),
    }
    Ok(())
}

// ── access (§5.5) ─────────────────────────────────────────────────────

/// The owner token or an Owner-role Connect login (an Admin is not, and a
/// K5 Admin Agent never is, C-4.2).
pub(crate) fn caller_is_owner(caller: &Caller) -> bool {
    match caller {
        Caller::Owner => true,
        Caller::Login { username } => {
            k2_core::connect_users::role_for_user(username) == Some(k2_core::connect_users::Role::Owner)
        }
        Caller::AdminAgent(_) => false,
        _ => false,
    }
}

/// `owner:<u>` / `admin:<u>` for a login, else the audit user: who the
/// agent's App access note names.
fn access_by(caller: &Caller) -> String {
    match caller {
        Caller::Login { username } => match k2_core::connect_users::role_for_user(username) {
            Some(k2_core::connect_users::Role::Owner) => format!("owner:{username}"),
            Some(k2_core::connect_users::Role::Admin) => format!("admin:{username}"),
            _ => format!("user:{username}"),
        },
        other => other.audit_user(),
    }
}

/// App cores (prd-agent-app-permissions-v1 §3, slice B) and the Q4 review
/// list. `app_core`: `{workspace, core, value}` or `{workspace, cores:
/// {db: true, files: false, …}}` — the owner ticks, an Admin only unticks
/// (`apps::cores::set_cores`). `app_review`: `{workspace, value: false}`
/// takes that agent off the one-time review list (Settings → Apps banner,
/// owner or Admin).
fn handle_app_core(
    caller: &Caller,
    v: &serde_json::Value,
    toggle: &str,
    owner_like: bool,
) -> Result<(serde_json::Value, String), SidecarError> {
    let ws = target_workspace(caller, str_field(v, "workspace"))?;
    if toggle == "app_review" {
        if v.get("value") != Some(&serde_json::Value::Bool(false)) {
            return Err(err("bad_request", 400, "app_review takes value false (reviewed: off the list)"));
        }
        let removed = crate::apps::access::review_done(&ws.id);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": toggle, "reviewed": true, "changed": removed }),
            format!("ok {} app_review done", ws.handle),
        ));
    }
    let as_bool = |x: &serde_json::Value| match x {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::Number(n) if n.as_i64() == Some(1) => Some(true),
        serde_json::Value::Number(n) if n.as_i64() == Some(0) => Some(false),
        serde_json::Value::String(s) if s == "on" => Some(true),
        serde_json::Value::String(s) if s == "off" => Some(false),
        _ => None,
    };
    let mut changes: Vec<(String, bool)> = Vec::new();
    if let Some(serde_json::Value::Object(m)) = v.get("cores") {
        for (core, on) in m {
            let on = as_bool(on).ok_or_else(|| err("bad_request", 400, format!("cores.{core} must be true or false")))?;
            changes.push((core.clone(), on));
        }
    } else {
        let core = str_field(v, "core").ok_or_else(|| err("bad_request", 400, "give core (db, files, thread, mail, sew) and value, or cores {…}"))?;
        let on = v.get("value").and_then(as_bool).ok_or_else(|| err("bad_request", 400, "value must be true or false"))?;
        changes.push((core.to_string(), on));
    }
    let out = crate::apps::cores::set_cores(&ws.id, &changes, owner_like, &access_by(caller))
        .map_err(|r| err(r.code, r.status, r.hint))?;
    let summary: Vec<String> = changes.iter().map(|(c, on)| format!("{c}={}", if *on { "on" } else { "off" })).collect();
    let mut out = out;
    out["toggle"] = serde_json::json!(toggle);
    Ok((out, format!("ok {} app_core {}", ws.handle, summary.join(","))))
}

/// Agent Isolation M1: an agent's folder fence (Landlock, Linux; off by
/// default, `projects.isolation_mode`). The owner turns it on or off; an
/// Admin login may only turn it on (tightening); a passport never reaches
/// here (`/cli/agent-access/set` is not an agent verb), so an agent can't
/// loosen its own. On: what the agent runs without the fence (its
/// terminals, job runs and `--cmd` services started before it, where a
/// set-uid `sudo` still works) is ended before the answer says on
/// (`agent_isolation::end_unfenced`); new ones start fenced. Off: running
/// fenced ones keep their fence (Landlock only ever narrows).
fn set_fence(caller: &Caller, ws: &Workspace, on: bool) -> Result<(serde_json::Value, String), SidecarError> {
    if !on && !caller_is_owner(caller) {
        return Err(err(
            "owner_only",
            403,
            format!("only the server's owner turns an agent's folder fence off ({} agent isolation <agent> off, from a terminal of their own); an Admin may turn it on", k2_core::brand::CLI_NAME),
        ));
    }
    if on {
        k2_core::agent_fence::landlock_abi().map_err(|e| {
            err("fence_unavailable", 409, format!("this machine can't fence an agent's folders: {e}. On Linux the fence needs Landlock (Ubuntu 24.04's kernel has it on); Macs get theirs in a later release"))
        })?;
        let home = k2_core::paths::home_dir().unwrap_or_default();
        let k2_home = k2_core::paths::k2_home();
        let env = std::collections::BTreeMap::new();
        let tmp = k2_home.join("agents").join(&ws.id).join("tmp");
        k2_core::agent_fence::default_view(&k2_core::agent_fence::ViewInputs {
            home: &home,
            k2_home: &k2_home,
            workspace: std::path::Path::new(&ws.path),
            tmp_dir: &tmp,
            given: &env,
            own_secrets: None,
            launchers: &[],
            workspaces: None,
        })
        .map_err(|e| err("fence_unavailable", 409, e))?;
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let n = conn
            .execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![if on { "fence" } else { "off" }, ws.id])
            .map_err(|e| err("store_unavailable", 503, e.to_string()))?;
        if n == 0 {
            return Err(err("workspace_not_found", 404, format!("no workspace '{}'", ws.handle)));
        }
        // K5 Admin Agent (C-3.1): its fence off turns its admin switch off
        // in the same step.
        if !on && k2_core::admin_agent::agent_flag(&conn, &ws.id).unwrap_or(false) {
            k2_core::admin_agent::set_agent(&conn, &ws.id, false, &caller.audit_user(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0), &[]).map_err(|e| err("store_unavailable", 503, e.to_string()))?;
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                "admin_agent.switch",
                &caller.audit_user(),
                format!("agent {} off: its fence went off", ws.id),
                "-",
                "-",
                "cli",
            ));
            crate::admin_agent::routes::teach(&ws.id);
        }
    }
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        "agent.fence_switch",
        &caller.audit_user(),
        format!("agent {} fence {}", ws.handle, if on { "on" } else { "off" }),
        "-",
        "-",
        "cli",
    ));
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
    if !on {
        return Ok((
            serde_json::json!({
                "ok": true,
                "workspace": ws.handle,
                "toggle": "fence",
                "fence": false,
                "appliesTo": "the agent's next terminals (running ones keep what they started with)",
            }),
            format!("ok {} fence=false", ws.handle),
        ));
    }
    // The kernel checks' default (on where the server supports them and
    // agent scopes are placed), now that this agent's fence is on.
    crate::agent_isolation_kernel::default_on_change();
    // Steward MUST 2: what runs without the fence (started before it, so a
    // set-uid sudo still works there) is ended before the switch says on;
    // later passes catch a spawn that raced the switch.
    let ended = crate::agent_isolation::end_unfenced(&ws.id, &ws.path, &caller.audit_user(), true, &crate::agent_isolation::no_new_privs);
    crate::agent_isolation::end_unfenced_later(ws.id.clone(), ws.path.clone(), caller.audit_user());
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        "agent.fence_on_ended",
        &caller.audit_user(),
        format!(
            "agent {} fence on: ended {} session(s), {} job run(s), restarted {} service(s){}",
            ws.handle,
            ended.sessions.len(),
            ended.job_runs.len(),
            ended.services.len(),
            if ended.failed.is_empty() { String::new() } else { format!("; not ended: {}", ended.failed.join("; ")) }
        ),
        "-",
        "-",
        "cli",
    ));
    if !ended.failed.is_empty() {
        return Err(err(
            "fence_not_applied",
            500,
            format!(
                "{}'s fence is on for its new terminals, but this still runs without it: {}. Stop it yourself; until then it isn't fenced",
                ws.handle,
                ended.failed.join("; ")
            ),
        ));
    }
    Ok((
        serde_json::json!({
            "ok": true,
            "workspace": ws.handle,
            "toggle": "fence",
            "fence": true,
            "appliesTo": "the agent's terminals, job runs and services: the ones running without the fence were ended (services started again); new ones start fenced",
            "ended": {
                "sessions": ended.sessions.len(),
                "jobRuns": ended.job_runs,
                "services": ended.services,
            },
        }),
        format!("ok {} fence=true ended={}", ws.handle, ended.sessions.len()),
    ))
}

/// Every toggle `POST /cli/agent-access/set` writes. The K5 Admin Agent's
/// writer table covers each one (`k2_core::admin_agent::TABLE`, C-2.1).
pub(crate) const AGENT_ACCESS_TOGGLES: &[&str] = &[
    "agents_manage",
    "agents_hire",
    "compute",
    "vault_manage",
    "compute_operate",
    "projects_manage",
    "apps_manage",
    "apps_open",
    "apps_build",
    "apps_manage_full",
    "chat_manage",
    "gardens_manage",
    "compute_manage",
    "app_core",
    "app_review",
    "db_upgrade",
    "permission_cards",
    "general_cards",
    "chat_refresh",
    "app_users",
    "sim",
    "desktop",
    "org_chart_manage",
    "voice_transcripts",
    "fence",
];

fn handle_access(
    caller: &Caller,
    body: &[u8],
) -> Result<(serde_json::Value, String), SidecarError> {
    let admin_agent = match caller {
        Caller::Owner | Caller::Login { .. } => None,
        // A K5 Admin Agent: only for the one change its policy step holds a
        // ticket for (checked below, once the toggle and value are read).
        Caller::AdminAgent(a) => Some(a),
        Caller::Invalid => return Err(err("forbidden", 403, "invalid or missing token")),
        _ => {
            return Err(err(
                "forbidden",
                403,
                "only the owner or an admin login may change agent access",
            ))
        }
    };
    let v = json_body(body)?;
    let toggle = str_field(&v, "toggle").unwrap_or("");
    if !AGENT_ACCESS_TOGGLES.contains(&toggle) {
        return Err(err(
            "bad_request",
            400,
            "toggle must be 'agents_hire', 'agents_manage', 'app_core', 'app_review', 'apps_build', 'apps_manage_full', 'chat_manage', 'chat_refresh', 'compute', 'compute_manage', 'compute_operate', 'db_upgrade', 'desktop', 'app_users', 'fence', 'gardens_manage', 'org_chart_manage', 'permission_cards', 'general_cards', 'projects_manage', 'sim', 'vault_manage' or 'voice_transcripts'",
        ));
    }
    // C-4.2: the writer checks the admin agent explicitly, per toggle: the
    // ticket names this exact toggle, workspace and value (a fence off
    // never). Admitted, it may do what the policy allowed, which the
    // Owner-only checks below read as `owner_like`; it is still never the
    // owner (`caller_is_owner` stays false for it).
    if let Some(a) = admin_agent {
        let value = v.get("value").and_then(serde_json::Value::as_bool);
        let ws = str_field(&v, "workspace").unwrap_or("");
        let core = str_field(&v, "core");
        if !value.is_some_and(|val| crate::admin_agent::ticket::admits(a, toggle, ws, val, core)) {
            return Err(err("forbidden", 403, "only the owner or an admin login may change agent access"));
        }
    }
    let owner_like = caller_is_owner(caller) || admin_agent.is_some();
    if toggle == "app_core" || toggle == "app_review" {
        return handle_app_core(caller, &v, toggle, owner_like);
    }
    if toggle == "app_users" && !owner_like {
        // "Let this agent manage its Apps' users" (0225):
        // the owner flips it, both ways (an Admin login
        // can't, a passport never reaches here).
        return Err(err(
            "owner_only",
            403,
            "only the server's owner turns \"Let this agent manage its Apps' users\" on or off (Settings → Workspaces / Agents → <agent> → Permissions → Apps)",
        ));
    }
    if toggle == "compute_manage" && !owner_like {
        // "Allow managing compute nodes" hands an agent owner verbs (node
        // add/confirm/retire), so only the owner flips it: the owner token
        // or an Owner login. An Admin login can't (it would hand out more
        // than an Admin holds); a passport never reaches here.
        return Err(err(
            "owner_only",
            403,
            concat!("only the server's owner may turn \"Let this agent manage compute nodes\" on or off (Settings → Workspaces / Agents → <agent> → Permissions → Compute, or ", cli_name!(), " compute manage on|off --workspace <ws> from a terminal outside ", product_name!(), ")"),
        ));
    }
    let value = match v.get("value") {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) if n.as_i64() == Some(1) => true,
        Some(serde_json::Value::Number(n)) if n.as_i64() == Some(0) => false,
        _ => return Err(err("bad_request", 400, "value must be true or false")),
    };
    let ws = target_workspace(caller, str_field(&v, "workspace"))?;
    if toggle == "fence" {
        return set_fence(caller, &ws, value);
    }
    if toggle == "voice_transcripts" {
        // "Read call transcripts" (0.46.11: off by
        // default, the Owner turns it on). The owner raises; the owner or an
        // Admin lowers. A passport never reaches here (`/cli/agent-access/set`
        // is not an agent verb). Off also drops the agent's room notes.
        if value && !owner_like {
            return Err(err(
                "owner_only",
                403,
                "only the server's owner turns on \"Read call transcripts\" (Settings → Workspaces / Agents → <agent> → Permissions → Calls); an Admin may turn it off",
            ));
        }
        k2_core::voice_transcripts::set_reader(&ws.id, value, &caller.audit_user()).map_err(|e| err("store_unavailable", 503, e))?;
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            "voice.transcripts_read_switch",
            &caller.audit_user(),
            format!("agent {} {}", ws.handle, if value { "on" } else { "off" }),
            "-",
            "-",
            "cli",
        ));
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "voice_transcripts", "agentsCanReadTranscripts": value }),
            format!("ok {} voice_transcripts={value}", ws.handle),
        ));
    }
    if toggle == "org_chart_manage" {
        // "Manage the org chart" (0283, prd-org-chart-v1 §7:
        // off by default, the Owner turns it on). The owner
        // raises; the owner or an Admin lowers. A passport never reaches
        // here (`/cli/agent-access/set` is not an agent verb).
        if value && !owner_like {
            return Err(err(
                "owner_only",
                403,
                "only the server's owner turns on \"Manage the org chart\" (Settings → Workspaces / Agents → <agent> → Permissions → Org Chart); an Admin may turn it off",
            ));
        }
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::org_chart::store::set_agents_can_manage(&conn, &ws.id, value).map_err(|e| err("workspace_not_found", 404, e))?;
        }
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            "org_chart.manage_switch",
            &caller.audit_user(),
            format!("agent {} {}", ws.handle, if value { "on" } else { "off" }),
            "-",
            "-",
            "cli",
        ));
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "org_chart_manage", "agentsCanManageOrgChart": value }),
            format!("ok {} org_chart_manage={value}", ws.handle),
        ));
    }
    if toggle == "desktop" {
        // Virtual desktops (prd-linux-virtual-desktop-v1 LD-38, 0301):
        // "Allow a virtual desktop", beside "Allow mobile devices". Off by
        // default; Owner/Admin flip it (route floor Admin); a passport never
        // reaches here. Off leaves a running desktop alone (an Owner closes
        // it with k2 desktop stop); the agent just can't ask for it again.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::desktop::store::set_agents_can_use_desktop(&conn, &ws.id, value).map_err(|e| err("workspace_not_found", 404, e))?;
        }
        let line = k2_core::desktop::audit::AuditLine::new(
            k2_core::desktop::audit::Event::AgentSwitch,
            &k2_core::desktop::virtual_desktop::agent_desktop(&ws.id).unwrap_or_default(),
            &caller.audit_user(),
        )
        .target(&ws.handle)
        .outcome(if value { "on" } else { "off" });
        if let Err(e) = k2_core::desktop::audit::write(&line) {
            k2_core::log_debug!("[desktop] audit write failed (agent switch): {e}");
        }
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, serde_json::json!({"desktop": "agent_access"}));
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "desktop", "agentsCanUseDesktop": value }),
            format!("ok {} desktop={value}", ws.handle),
        ));
    }
    if toggle == "sim" {
        // Mobile dev (prd-mobile-dev-v1 §8, M-A11, 0233): "Allow mobile
        // devices". Off by default; Owner/Admin flip
        // it (route floor Admin); a passport never reaches here.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::sim::store::set_agents_can_use_sim(&conn, &ws.id, value).map_err(|e| err("workspace_not_found", 404, e))?;
            k2_core::sim::store::audit(
                &conn,
                chrono::Utc::now().timestamp(),
                &caller.audit_user(),
                Some(&ws.id),
                None,
                if value { "agent_sim_on" } else { "agent_sim_off" },
                serde_json::json!({}),
            );
        }
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, serde_json::json!({"sim": "agent_access"}));
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "sim", "agentsCanUseSim": value }),
            format!("ok {} sim={value}", ws.handle),
        ));
    }
    if toggle == "compute" {
        // K2 compute nodes (CN20): the Agent tab's
        // "Allow compute nodes" is the single control. Written only here
        // (Owner/Admin), never through workspace/set. On also grants every
        // active machine with default limits, and machines added later are
        // granted on confirm; off removes the workspace's grants.
        let out = crate::compute_routes::set_agent_compute(
            &ws.id,
            &ws.handle,
            value,
            &k2_core::compute::store::GrantLimits::default(),
            &caller.audit_user(),
        )
        .map_err(|e| err("workspace_not_found", 404, e))?;
        return Ok((out, format!("ok {} compute={value}", ws.handle)));
    }
    if toggle == "db_upgrade" {
        // "Allow this agent to manage Postgres versions" (0201, prd-pg17-
        // and-db-upgrade-v1 §12). Default OFF. The
        // owner raises; the owner or an Admin lowers (the Apps-switch
        // floor). `/cli/agent-access/set` is not an agent verb, so an agent
        // never sets it. `versions_access::set_switch` is the one writer
        // (its own audit line, the agent's note); the caller writes the
        // `agent-access-set` line.
        let out = crate::sql::versions_access::set_switch(&ws.id, value, owner_like, &access_by(caller))
            .map_err(|r| err(r.code, r.status, r.hint))?;
        return Ok((out, format!("ok {} db_upgrade={value}", ws.handle)));
    }
    if toggle == "chat_refresh" {
        // "Can refresh its own pinned chat" (0263, 0.46.8). Default OFF. The
        // owner token or an Owner/Admin login, both ways (the route's Admin
        // floor; a passport never reaches here: `/cli/agent-access/set` is
        // not an agent verb). "Always" on the `chat.refresh` card comes
        // through here as the person who clicked. A card still open goes
        // stale at the click: with the switch on the agent needs no card.
        k2_core::workspace::settings::set_agents_can_refresh_chat(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "chat_refresh", "agentsCanRefreshChat": value }),
            format!("ok {} chat_refresh={value}", ws.handle),
        ));
    }
    if toggle == "general_cards" {
        // "Can ask its person" (prd-permission-card-tiers-v1 §3.1, 0339):
        // the agent's general-tier switch, default on. The owner token or
        // an Owner/Admin login only (the caller check above; a passport
        // never reaches here, T-GATE-7). Read only while `cardTiers` is on.
        k2_core::workspace::settings::set_agents_can_ask_person(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        // §3.3: turning it off closes this agent's pending general cards.
        if !value && k2_core::permission::gate::tiers_on() {
            crate::general_cards::close_for_switch_off(Some(&ws.id), &caller.audit_user());
        }
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            crate::card_tiers::AUDIT_SWITCH,
            &caller.audit_user(),
            format!("agent {} general {}", ws.handle, if value { "on" } else { "off" }),
            "-",
            "-",
            "cli",
        ));
        k2_core::agent_hooks::emit(
            k2_core::agent_hooks::HookEvent::SyncSettings,
            serde_json::json!({ "generalCards": "agent", "workspace": ws.id }),
        );
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "general_cards", "agentsCanAskPerson": value }),
            format!("ok {} general_cards={value}", ws.handle),
        ));
    }
    if toggle == "permission_cards" {
        // "Can ask for permission cards" (Beta, 0218, prd-agent-settings-
        // cards-v1 §2.2). Default OFF. The owner token or an Owner/Admin
        // login (the route's Admin floor; a passport never reaches here:
        // `/cli/agent-access/set` is not an agent verb, so no agent turns it
        // on for itself). It counts only while the server's own switch is
        // on too, and may be set either way while that is off. Same single
        // writer; the caller writes the `agent-access-set` line, this the
        // `permission-switch` one.
        k2_core::workspace::settings::set_agents_can_request_permissions(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        // §2.5: this agent's open requests close, with one turn each.
        if !value {
            crate::permission::answer::close_for_switch_off(Some(&ws.id));
        }
        // This agent's teaching follows its switch (§11.4, lane C): the
        // `k2-permissions` skill and the AGENTS.md pointer, written only
        // while both switches are on. One workspace, so inline (this
        // handler already runs on the blocking pool).
        k2_core::workspace::skill_regen::sync_permission_teaching(&ws.path);
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            k2_core::permission::audit_event::SWITCH,
            &caller.audit_user(),
            format!("agent {} {}", ws.handle, if value { "on" } else { "off" }),
            "-",
            "-",
            "cli",
        ));
        k2_core::agent_hooks::emit(
            k2_core::agent_hooks::HookEvent::SyncSettings,
            serde_json::json!({ "permissionCards": "agent", "workspace": ws.id }),
        );
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "permission_cards", "agentsCanRequestPermissions": value }),
            format!("ok {} permission_cards={value}", ws.handle),
        ));
    }
    if toggle == "compute_operate" {
        // Node admin (prd-k2-node-admin-v1 Q14, 0156): "Allow this agent
        // to operate compute nodes" — the owner's standing approval for
        // the operate class only (narrow, pause, update, restart). Root
        // actions still wait for the owner every time.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::compute::admin::set_agents_can_operate_compute(&conn, &ws.id, value)
                .map_err(|e| err("workspace_not_found", 404, e))?;
            k2_core::compute::store::record_event(
                &conn,
                &caller.audit_user(),
                if value { "agent_operate_on" } else { "agent_operate_off" },
                None,
                Some(&ws.id),
                None,
                serde_json::json!({}),
            );
        }
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, serde_json::json!({"compute": "agent_access"}));
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "compute_operate", "agentsCanOperateCompute": value }),
            format!("ok {} compute_operate={value}", ws.handle),
        ));
    }
    if toggle == "projects_manage" {
        // K2 projects (0162): "Manage K2 projects".
        // Default ON. Off refuses this workspace's agent sessions on every
        // project mutation (`project_group_routes::agent_gate`); reads and
        // its project chat stay open. Same single writer, same Admin floor.
        k2_core::workspace::settings::set_agents_can_manage_projects(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        k2_core::agent_hooks::emit(
            k2_core::agent_hooks::HookEvent::SyncProjects,
            serde_json::Value::Null,
        );
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "projects_manage", "agentsCanManageProjects": value }),
            format!("ok {} projects_manage={value}", ws.handle),
        ));
    }
    if toggle == "apps_open" {
        // N1 (prd-agent-app-permissions-v1): the
        // "…and publish open Apps" standing approval is retired. Every
        // open-path move (a new agent `k2 publish run --cmd` service,
        // `path=open`, extra ports, broad egress) is a held request the
        // owner confirms in person. Turning it off still clears the old
        // column (Apps already open keep running).
        if value {
            return Err(err(
                crate::apps::access::OPEN_RETIRED,
                410,
                concat!("\"…and publish open Apps\" is retired: each open-path move is held for the owner, who approves it in \
                 person (", cli_name!(), " app approvals, then ", cli_name!(), " app approve <id> from a terminal outside ", product_name!(), ")"),
            ));
        }
        k2_core::workspace::settings::set_agents_can_publish_open_apps(&ws.id, false)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": toggle, "agentsCanPublishOpenApps": false, "retired": true }),
            format!("ok {} apps_open=false (retired)", ws.handle),
        ));
    }
    if toggle == "apps_manage" || toggle == "apps_build" || toggle == "apps_manage_full" {
        // Per-agent App permissions (prd-agent-app-permissions-v1 §2, 0197):
        // switch 1 "Build and run Apps" (`apps_build`; `apps_manage` is its
        // pre-0.46.3 name) and the nested switch 2 "…and manage them end to
        // end" (`apps_manage_full`). The owner raises; an Admin may only
        // lower (Q2, F5); `access::set_switches` is the one writer (audit
        // rows, the agent's inbox note).
        let change = if toggle == "apps_manage_full" {
            crate::apps::access::SwitchChange { build: None, full: Some(value) }
        } else {
            crate::apps::access::SwitchChange { build: Some(value), full: None }
        };
        let before = crate::apps::access::level(&ws.id);
        // The agent's note names who changed it: `owner:<u>` / `admin:<u>`.
        let by = access_by(caller);
        let mut out = crate::apps::access::set_switches(&ws.id, change, owner_like, &by)
            .map_err(|r| err(r.code, r.status, r.hint))?;
        out["toggle"] = serde_json::json!(toggle);
        if toggle == "apps_manage" {
            out["deprecated"] = serde_json::json!("apps_manage is now apps_build (\"Build and run Apps\")");
        }
        let after = out["level"].as_str().unwrap_or("?").to_string();
        return Ok((out, format!("ok {} {toggle}={value} apps {}→{after}", ws.handle, before.as_str())));
    }
    if toggle == "chat_manage" {
        // Sew on K2 (0166): "Manage Sew" — this
        // workspace's agent may run `k2 hostchat` (the server on this box)
        // and the community-management verbs. Off by default. Same single
        // writer, same Owner/Admin floor: an agent never turns it on for
        // itself (this route is not an agent verb).
        k2_core::workspace::settings::set_agents_can_manage_chat(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        k2_core::agent_hooks::emit(
            k2_core::agent_hooks::HookEvent::SyncProjects,
            serde_json::Value::Null,
        );
        // S30 K21: the chat teaching follows the switch (AGENTS.md line,
        // `k2-chat` skill, `k2 hostchat` shown or hidden).
        crate::sew_chat::routes_admin::teach_refresh(&ws.path);
        // The switch brings the agent's own chat account.
        // It never fails the switch: with chat off or a bad
        // handle, the worker's sweep tries again and `k2 chat` says why.
        // Turning it off keeps the account.
        let mut chat_account = false;
        if value {
            match k2_core::sew_chat::person::ensure_chat_manage_account(&ws.id, k2_core::sew_chat::person::AutoAccount::SwitchedOn) {
                Ok(made) => chat_account = made,
                Err(e) => k2_core::log_debug!("[chat] the automatic chat account for {}: {e}", ws.handle),
            }
        }
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "chat_manage", "agentsCanManageChat": value, "chatAccountMade": chat_account }),
            format!("ok {} chat_manage={value}", ws.handle),
        ));
    }
    if toggle == "compute_manage" {
        // Agents manage compute nodes (0194): "Allow
        // managing compute nodes". Default OFF. Owner only (checked above).
        // `/cli/agent-access/set` is not an agent verb, so an agent can
        // never turn it on, for itself or anyone. The caller writes the
        // `agent-access-set` Access Audit line; the compute event log gets
        // one too.
        k2_core::workspace::settings::set_agents_can_manage_compute(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::compute::store::record_event(
                &conn,
                &caller.audit_user(),
                if value { "agent_manage_on" } else { "agent_manage_off" },
                None,
                Some(&ws.id),
                None,
                serde_json::json!({}),
            );
        }
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "compute_manage", "agentsCanManageCompute": value }),
            format!("ok {} compute_manage={value}", ws.handle),
        ));
    }
    if toggle == "app_users" {
        // "Let this agent manage its Apps' users" (`apps.manage-users`,
        // 0225). Default OFF. The single writer; the caller writes the
        // `agent-access-set` Access Audit line. The agent hears it (a note,
        // no wake), like the App switches.
        k2_core::workspace::settings::set_agents_can_manage_app_users(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        crate::apps::access::tell_agent(&ws.id, &ws.handle, &access_by(caller));
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "app_users", "agentsCanManageAppUsers": value }),
            format!("ok {} app_users={value}", ws.handle),
        ));
    }
    if toggle == "gardens_manage" {
        // Agents run Gardens end to end (0181): "Manage
        // Gardens and data sources". Default OFF. Same single writer, same
        // Owner/Admin floor: `/cli/agent-access/set` is not an agent verb,
        // so an agent can never turn it on, for itself or anyone. The
        // caller writes the `agent-access-set` Access Audit line.
        k2_core::workspace::settings::set_agents_can_manage_gardens(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "gardens_manage", "agentsCanManageGardens": value }),
            format!("ok {} gardens_manage={value}", ws.handle),
        ));
    }
    if toggle == "agents_hire" {
        // "Let this agent hire agents" (0299, 0.46.12): split from
        // `agents_manage`, which now covers only its sidecars. Same single
        // writer, same Owner/Admin floor; an agent never reaches here.
        k2_core::workspace::settings::set_agents_can_hire_agents(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, serde_json::Value::Null);
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "agents_hire", "agentsCanHire": value }),
            format!("ok {} agents_hire={value}", ws.handle),
        ));
    }
    if toggle == "vault_manage" {
        // K2 vault (prd-k2-vault-v1 §8.2, 0149): "Allow managing
        // server-wide secrets". Same single writer, same Admin floor.
        k2_core::workspace::settings::set_agents_can_manage_vault(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
    } else {
        k2_core::workspace::settings::set_agents_can_manage_agents(&ws.id, value)
            .map_err(|e| err("workspace_not_found", 404, e))?;
    }
    k2_core::agent_hooks::emit(
        k2_core::agent_hooks::HookEvent::SyncProjects,
        serde_json::Value::Null,
    );
    if toggle == "vault_manage" {
        return Ok((
            serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "vault_manage", "agentsCanManageVault": value }),
            format!("ok {} vault_manage={value}", ws.handle),
        ));
    }
    Ok((
        serde_json::json!({ "ok": true, "workspace": ws.handle, "toggle": "agents_manage", "agentsCanManage": value }),
        format!("ok {} agents_manage={value}", ws.handle),
    ))
}

// ── Discovery: codex / hermes (k2_core::sidecar::discover_conversation) ──

/// No other live, unadopted session of this harness runs in the
/// workspace — the only case an unmarked conversation may be adopted.
fn alone_in_workspace(ws: &Workspace, own_pg: &str, provider: &str) -> bool {
    let own_key = format!("tab-{own_pg}");
    let snapshot = v2_session_map::snapshot();
    let db = k2_core::db::shared();
    let conn = db.lock();
    !snapshot.into_iter().any(|(key, s)| {
        if key == own_key || !s.is_child_alive() {
            return false;
        }
        let same_provider = s
            .program
            .as_deref()
            .and_then(core::supported_provider)
            .is_some_and(|p| p.provider == provider);
        let in_ws = s
            .cwd
            .as_ref()
            .map(|p| p.to_string_lossy() == ws.path)
            .unwrap_or(false);
        if !same_provider || !in_ws {
            return false;
        }
        let known = k2_core::workspace::provider_resume::session_id_from_spawn_argv(
            s.program.as_deref().unwrap_or(""),
            &s.args,
        )
        .is_some()
            || k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &ws.id, &key)
                .ok()
                .flatten()
                .and_then(|r| r.session_id)
                .is_some();
        !known
    })
}

/// One discovery attempt for a pane group; adopts and returns the id.
fn try_adopt_now(
    ws: &Workspace,
    pg: &str,
    provider: &str,
    address: &str,
    no_brief: bool,
) -> Option<String> {
    if core::identity_style(provider) != Some(core::IdentityStyle::Discover) {
        return None;
    }
    let since = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::meta(&conn, &ws.id, pg).and_then(|m| m.adopt_since)
    }?;
    let claimed = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::claimed_conversation_ids(&conn)
    };
    let allow_unmarked = no_brief && alone_in_workspace(ws, pg, provider);
    let cid = core::discover_conversation(
        provider,
        &ws.path,
        address,
        since,
        &HashSet::new(),
        &claimed,
        allow_unmarked,
    )?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    match core::adopt_conversation(&conn, &ws.id, pg, provider, &cid) {
        Ok(()) => {
            log_debug!("[sidecar] adopted {provider} conversation {cid} for {address}");
            Some(cid)
        }
        Err(e) => {
            log_debug!("[sidecar] adopt failed for {address}: {e}");
            None
        }
    }
}

struct AdoptWatch {
    project_id: String,
    project_path: String,
    pane_group_id: String,
    provider: &'static str,
    address: String,
    since: i64,
    exclude: HashSet<String>,
    has_brief: bool,
}

/// Poll for the conversation a codex / hermes sidecar writes: every 2 s
/// for a minute, every 10 s to 10 min, every 30 s to 30 min. Stops once
/// the row has an id (adopted here or elsewhere) or `adopt_since` is
/// cleared.
fn spawn_adoption_watch(w: AdoptWatch) {
    let _ = std::thread::Builder::new()
        .name("k2-sidecar-adopt".to_string())
        .spawn(move || {
            let ws = Workspace {
                id: w.project_id.clone(),
                path: w.project_path.clone(),
                handle: String::new(),
            };
            let start = std::time::Instant::now();
            loop {
                let elapsed = start.elapsed();
                if elapsed > Duration::from_secs(30 * 60) {
                    log_debug!("[sidecar] adoption watch gave up for {}", w.address);
                    return;
                }
                let step = if elapsed < Duration::from_secs(60) {
                    Duration::from_secs(2)
                } else if elapsed < Duration::from_secs(600) {
                    Duration::from_secs(10)
                } else {
                    Duration::from_secs(30)
                };
                std::thread::sleep(step);
                let (waiting, claimed) = {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    let row = k2_core::db::schema::WorkspaceTabSession::get(
                        &conn,
                        &w.project_id,
                        &w.pane_group_id,
                    )
                    .ok()
                    .flatten();
                    let waiting = row.is_some_and(|r| {
                        r.session_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .is_none()
                    }) && core::meta(&conn, &w.project_id, &w.pane_group_id)
                        .and_then(|m| m.adopt_since)
                        .is_some();
                    (waiting, core::claimed_conversation_ids(&conn))
                };
                if !waiting {
                    return;
                }
                let allow_unmarked =
                    !w.has_brief && alone_in_workspace(&ws, &w.pane_group_id, w.provider);
                if let Some(cid) = core::discover_conversation(
                    w.provider,
                    &w.project_path,
                    &w.address,
                    w.since,
                    &w.exclude,
                    &claimed,
                    allow_unmarked,
                ) {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    match core::adopt_conversation(
                        &conn,
                        &w.project_id,
                        &w.pane_group_id,
                        w.provider,
                        &cid,
                    ) {
                        Ok(()) => log_debug!(
                            "[sidecar] adopted {} conversation {cid} for {}",
                            w.provider,
                            w.address
                        ),
                        Err(e) => log_debug!("[sidecar] adopt failed for {}: {e}", w.address),
                    }
                    return;
                }
            }
        });
}

// ── A client label's sidecar (`crate::client_label`) ─────────────────

/// What a discover harness (codex, hermes) needs from before its spawn:
/// the provider, when it started, and the conversation ids already on
/// disk (they never count). `None` for every other harness, and for an
/// argv that already names its conversation.
pub(crate) struct LabelDiscover {
    provider: &'static str,
    since: i64,
    exclude: HashSet<String>,
}

pub(crate) fn label_discover(command: &str, args: &[String], cwd: &str) -> Option<LabelDiscover> {
    let provider = core::supported_provider(command)?.provider;
    if core::identity_style(provider) != Some(core::IdentityStyle::Discover) {
        return None;
    }
    if crate::v2_spawn::conversation_id_from_args(Some(command), args).is_some() {
        return None;
    }
    Some(LabelDiscover {
        provider,
        since: chrono::Utc::now().timestamp(),
        exclude: core::existing_conversation_ids(provider, cwd),
    })
}

/// After a client label's sidecar spawned under `tab-<pane_group_id>`: the
/// CLI sidecar row columns `k2 sidecar new` stamps (`created_by`, and
/// `adopt_since` for a discover harness, so restart recovery and the wake
/// bring it back as its own CLI), then the same adoption watch, so a codex
/// sidecar finds its conversation and resumes it later.
pub(crate) fn finish_label_sidecar(
    project_id: &str,
    cwd: &str,
    pane_group_id: &str,
    address: &str,
    created_by: &str,
    discover: Option<LabelDiscover>,
) -> Result<(), String> {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::stamp_meta(&conn, project_id, pane_group_id, Some(created_by), None, discover.as_ref().map(|d| d.since))?;
        // A Companion without `sidecarSpawnAddress` makes the Thread
        // address from `agentName`: `<ws>/tab-<pane group>`. That keeps
        // reaching this sidecar as one of its old names (Thread routes
        // answer `movedFrom` with the real address), and the name follows
        // the conversation when codex's id is adopted.
        let provider_sid = k2_core::db::schema::WorkspaceTabSession::get(&conn, project_id, pane_group_id)
            .ok()
            .flatten()
            .and_then(|r| r.session_id);
        let key = k2_core::workspace_session_handles::conversation_key_for(provider_sid.as_deref(), pane_group_id);
        k2_core::workspace_session_handles::retire_slug(&conn, project_id, &format!("tab-{pane_group_id}"), &key)?;
    }
    if let Some(d) = discover {
        spawn_adoption_watch(AdoptWatch {
            project_id: project_id.to_string(),
            project_path: cwd.to_string(),
            pane_group_id: pane_group_id.to_string(),
            provider: d.provider,
            address: address.to_string(),
            since: d.since,
            exclude: d.exclude,
            has_brief: false,
        });
    }
    Ok(())
}

// ── Relaunch plan: restart recovery + msg wake (SC48) ────────────────

/// How to bring a sleeping sidecar back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relaunch {
    pub args: Vec<String>,
    /// Fire-once first turn (only for a fresh restart with a brief).
    pub launch_prompt: Option<String>,
}

/// Build the argv that brings tab row `(project_id, pane_group_id)` back
/// as its own harness. Shared by `v2_spawn::recovered_launch` and the
/// `k2 msg` sidecar wake.
///
/// - Stored conversation id → [`core::resume_argv`] (SC48).
/// - No id, a CLI sidecar of a discover harness (codex / hermes) → one
///   discovery attempt; if found, adopt + resume. Otherwise a fresh
///   session of the same harness that re-reads BRIEF.md, with a new
///   adoption watch.
/// - No id, a CLI sidecar of agy (not paired yet) → a fresh agy that
///   re-reads BRIEF.md; agy pairing binds its new conversation.
/// - Anything else without an id → `None` (callers keep today's rule:
///   an app tab with no id comes back as a shell).
pub fn relaunch_plan(
    project_id: &str,
    pane_group_id: &str,
    cwd: &str,
    command: &str,
    saved_args: &[String],
    session_id: Option<&str>,
) -> Option<Relaunch> {
    let sid = session_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(sid) = sid {
        return Some(Relaunch {
            args: core::resume_argv(command, saved_args, sid, cwd),
            launch_prompt: None,
        });
    }
    let provider = core::supported_provider(command)?.provider;
    let style = core::identity_style(provider);
    if !matches!(style, Some(core::IdentityStyle::Discover | core::IdentityStyle::Paired)) {
        return None;
    }
    let meta = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::meta(&conn, project_id, pane_group_id)
    }?;
    // Only CLI sidecars (created_by set) get the fresh fallback.
    meta.created_by.as_ref()?;
    let ws = workspace_by_id(project_id)?;
    let handle = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::handle_read_only(&conn, project_id, pane_group_id)
    };
    let address = k2_core::workspace_session_handles::format_address(&ws.handle, handle.as_deref());
    // Discovery looks where the harness runs (a worktree sidecar's own
    // folder); the brief stays under the workspace root.
    let run_ws = Workspace { path: cwd.to_string(), ..ws.clone() };
    if let Some(cid) = try_adopt_now(
        &run_ws,
        pane_group_id,
        provider,
        &address,
        meta.brief_path.is_none(),
    ) {
        return Some(Relaunch {
            args: core::resume_argv(command, saved_args, &cid, cwd),
            launch_prompt: None,
        });
    }
    // Fresh restart: a new conversation of the same harness.
    let launch_prompt = existing_brief(&ws, pane_group_id).map(|rel| {
        let shown = if cwd == ws.path {
            rel
        } else {
            std::path::Path::new(&ws.path).join(&rel).to_string_lossy().into_owned()
        };
        core::restarted_message(&address, &ws.handle, &shown)
    });
    // agy: its pairing follows the new process from its spawn.
    if style == Some(core::IdentityStyle::Paired) {
        return Some(Relaunch {
            args: core::strip_session_identity(command, saved_args),
            launch_prompt,
        });
    }
    let since = chrono::Utc::now().timestamp();
    let exclude = core::existing_conversation_ids(provider, cwd);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute(
            "UPDATE workspace_tab_sessions SET adopt_since = ?3 WHERE project_id = ?1 AND pane_group_id = ?2",
            rusqlite::params![project_id, pane_group_id, since],
        );
    }
    spawn_adoption_watch(AdoptWatch {
        project_id: project_id.to_string(),
        project_path: cwd.to_string(),
        pane_group_id: pane_group_id.to_string(),
        provider,
        address,
        since,
        exclude,
        has_brief: launch_prompt.is_some(),
    });
    Some(Relaunch {
        args: core::strip_session_identity(command, saved_args),
        launch_prompt,
    })
}

/// The Chats display name of a `tab-*` sidecar (SC30), for its label.
pub fn sidecar_display_name(pane_group_id: &str, session_id: Option<&str>) -> Option<String> {
    let key = k2_core::workspace_session_handles::conversation_key_for(session_id, pane_group_id);
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace_session_handles::custom_name_for_session_id(&conn, &key)
        .ok()
        .flatten()
}

#[cfg(test)]
#[path = "sidecar_archive_tests.rs"]
mod archive_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// `sidecar new --worktree` from a fenced agent's passport is refused
    /// (`fenced_agent_git`, 403); an unfenced agent and a person go on (the
    /// bite: the fence is what refuses it).
    /// 0.46.20: a K2 shell tab is its workspace's agent: it acts only on
    /// its own workspace (another is a person's, from their own login).
    #[test]
    fn shell_tab_acts_only_on_its_own_workspace() {
        let _db = k2_core::db::scoped_for_test();
        let (a, b) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for id in [&a, &b] {
                conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![id, format!("/fixture/{id}")]).unwrap();
            }
        }
        let shell = Caller::Shell { project_id: a.clone() };
        let e = target_workspace(&shell, Some(&b)).expect_err("another workspace");
        assert_eq!((e.code, e.status), ("forbidden", 403));
        assert!(e.hint.contains("shell tab counts as its workspace's agent"), "{}", e.hint);
        assert_eq!(target_workspace(&shell, Some(&a)).expect("its own").id, a);
        assert_eq!(target_workspace(&shell, None).expect("its own, unnamed").id, a);
        assert_eq!(target_workspace(&Caller::Owner, Some(&b)).expect("the owner names any").id, b);
    }

    #[test]
    fn a_fenced_agents_worktree_sidecar_is_refused() {
        let _db = k2_core::db::scoped_for_test();
        let (off, on) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for (id, mode) in [(&off, "off"), (&on, "fence")] {
                conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, format!("wt-{mode}"), format!("/fixture/{id}")]).unwrap();
                conn.execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![mode, id]).unwrap();
            }
        }
        let agent = |id: &str| Caller::Agent(AgentCaller { project_id: id.to_string(), map_key: None, args: Vec::new(), sandboxed: false });
        let e = fenced_worktree_refusal(&agent(&on)).expect("a fenced agent's worktree is refused");
        assert_eq!((e.code, e.status), (crate::agent_isolation::FENCED_GIT, 403), "{}", e.hint);
        assert!(fenced_worktree_refusal(&agent(&off)).is_none(), "an unfenced agent goes on");
        assert!(fenced_worktree_refusal(&Caller::Owner).is_none(), "a person goes on");
        // Land (handle_land asks the same before its land_needs_person card).
        let e = fenced_agent_refusal(&agent(&on), "Land").expect("a fenced agent's Land is refused");
        assert_eq!((e.code, e.status), (crate::agent_isolation::FENCED_GIT, 403), "{}", e.hint);
        assert!(fenced_agent_refusal(&agent(&off), "Land").is_none(), "unfenced: the land_needs_person card, as before");
    }

    #[test]
    fn created_by_display_forms() {
        // Its own database: a name another test's workspace has as an
        // alias would show as that workspace's handle.
        let _db = k2_core::db::scoped_for_test();
        assert_eq!(created_by_display("agent:k2"), "k2 (agent)");
        assert_eq!(created_by_display("shell:k2"), "k2 (shell)");
        assert_eq!(created_by_display("login:ana"), "ana");
        assert_eq!(created_by_display("owner"), "owner");
    }

    #[test]
    fn route_shapes() {
        assert!(is_route("/cli/sidecar/new"));
        assert!(is_route("/cli/agent-access/set"));
        assert!(!is_route("/cli/sidecar/other"));
        assert!(is_post_route("/cli/sidecar/stop"));
        assert!(is_post_route("/cli/sidecar/archive"));
        assert!(is_route("/cli/sidecar/archive"));
        assert!(!is_post_route("/cli/sidecar/list"));
        assert_eq!(body_cap("/cli/sidecar/new"), 96 * 1024);
        assert_eq!(body_cap("/cli/sidecar/stop"), 4 * 1024);
    }
}
