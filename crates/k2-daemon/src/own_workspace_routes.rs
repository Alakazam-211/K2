//! An agent's own workspace: the basics an agent
//! manages for itself with its own passport, on its own workspace only.
//! The audit is `.k2/prds/audit-agent-own-workspace-routes-2026-12-04.md`
//! (rows 2a and 2b; the 2b rows a person approves are cards, see
//! [`needs_person`]).
//!
//! **The rule.** Every route here acts on the passport's own workspace,
//! and only on it. The workspace is the server's, never the request's: the
//! query's and the body's workspace keys are pinned to the passport's
//! workspace before the handler runs. A request that names ANOTHER
//! workspace (in the query or in the body, by path, handle or id) is
//! refused with 403 `own_workspace_only`; it is never silently pointed at
//! the agent's own ([`pin`]). Naming its own workspace, or none, is fine.
//!
//! **Doors.** The cell socket ([`crate::cell_server`], the first arm of
//! `dispatch_cell_verb`) and TCP ([`crate::passport_routes::takes`], the
//! same live-passport check as the other passport routes). Both call
//! [`serve`]. The owner token and logins keep their own arms, untouched:
//! this module only ever sees an agent passport.
//!
//! **What an agent can't do here.** A setting that loosens its own rules
//! (the agent switches of `/cli/workspace/set`, [`AGENT_SET_FIELDS`] is
//! the whole list it may write) is refused. Changing its handle, removing
//! or turning off a context layer, and starting its wiki's site ask a
//! person ([`needs_person`]): the refusal names the change, and the
//! permission card a person approves makes it.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value};

use crate::caller_workspace::CLIENT_PROJECT_KEY;
use crate::cli_response::CliResponse;
use crate::session_token::HookPrincipal;
use crate::workspace_msg::{resolve_workspace_detailed, WorkspaceResolve};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Get,
    Post,
}

/// How the route takes its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// Query or form parameters (`need_project`: `project_path`, then
    /// `project`), plus the route's own `keys`.
    Params,
    /// A JSON body; `keys` are the workspace keys its handler reads.
    Body,
}

#[derive(Debug)]
pub(crate) struct Route {
    pub path: &'static str,
    pub method: Method,
    pub shape: Shape,
    /// The workspace keys the handler reads, set to the passport's
    /// workspace (a key ending in `Id`/`_id` gets its id, the others its
    /// folder).
    pub keys: &'static [&'static str],
}

const fn get(path: &'static str, keys: &'static [&'static str]) -> Route {
    Route { path, method: Method::Get, shape: Shape::Params, keys }
}
const fn post(path: &'static str, keys: &'static [&'static str]) -> Route {
    Route { path, method: Method::Post, shape: Shape::Params, keys }
}
const fn body(path: &'static str, keys: &'static [&'static str]) -> Route {
    Route { path, method: Method::Post, shape: Shape::Body, keys }
}

const P: &[&str] = &["project", "project_path"];
const PP: &[&str] = &["project_path"];
const PJ: &[&str] = &["project"];

/// Every route an agent passport may call on its own workspace through
/// this module, sorted by path (a test pins the order and that each is an
/// agent verb). The audit row is in the comment.
pub(crate) const ROUTES: &[Route] = &[
    // 2b-6: `k2 agent update`, `k2 workspace update`.
    post("/cli/agent/update", P),
    // 2b-7: `k2 skills create`, `k2 agent set` (scaffold).
    post("/cli/agents/create", P),
    // 2b-10.
    body("/cli/agents/disable-workspace-claude-md", PP),
    // 2a-13.
    post("/cli/agents/generate-claude-md", P),
    // 2b-13: `k2 heartbeat wake`'s launch step (never a command line of
    // the caller's: [`refused_params`]).
    post("/cli/agents/launch", P),
    // 2a-13.
    body("/cli/agents/regenerate-workspace-skill", PP),
    body("/cli/agents/run-workspace-ingest", PP),
    // 2a-16: narrowed to its own workspace's sessions ([`narrow`]).
    get("/cli/agents/running", P),
    // 2b-5: the persona body (`k2 agent set`).
    body("/cli/agents/save-agent-md", PP),
    // 2a-13.
    body("/cli/canonical/detect-state", PP),
    // 2a-6: its own chats only ([`chat_is_own`], [`narrow`]).
    body("/cli/chat/archive", PP),
    get("/cli/chat/custom-names", P),
    get("/cli/chat/list", P),
    get("/cli/chat/pinned", P),
    body("/cli/chat/release-names", PP),
    body("/cli/chat/rename", PP),
    body("/cli/chat/restore", PP),
    body("/cli/chat/toggle-pin", &[]),
    // 2a-7 (and 2b-9: remove, and set-enabled off, ask a person).
    body("/cli/context/add", PJ),
    body("/cli/context/move", PJ),
    body("/cli/context/regen", PJ),
    body("/cli/context/remove", PJ),
    body("/cli/context/set-enabled", PJ),
    // 2a-3.
    body("/cli/heartbeat/set-show-sessions", PP),
    // 2b-8: `k2 settings --mode`, `k2 agent set --mode`.
    post("/cli/mode", P),
    // 2a-12 (adopt: a file inside its own folder).
    post("/cli/onboarding/adopt", P),
    body("/cli/onboarding/agents-md-generate-enabled", PP),
    body("/cli/onboarding/harness-fanout-enabled", PP),
    // 2b-10.
    body("/cli/onboarding/set-agents-md-generate-enabled", PP),
    body("/cli/onboarding/set-harness-fanout-enabled", PP),
    post("/cli/onboarding/skip", P),
    post("/cli/onboarding/start-fresh", P),
    // 2a-15.
    get("/cli/project-config/get", &["project", "path"]),
    get("/cli/project-config/has-run-command", &["project", "path"]),
    get("/cli/project-config/run-command", &["project", "path"]),
    // 2a-14: `k2 reserve`, `k2 release`, `k2 status`.
    post("/cli/release", P),
    post("/cli/reserve", P),
    // 2a-18.
    body("/cli/review-checklist/init", &["workspace_path"]),
    get("/cli/review-checklist/read", &["workspace_path", "workspace"]),
    body("/cli/review-checklist/toggle", &["workspace_path"]),
    body("/cli/review-checklist/write", &["workspace_path"]),
    // 2a-4: a session of its own workspace ([`session_is_own`]).
    post("/cli/sessions/label", P),
    // 2c-11 (a read of its own workspace's sessions, no card).
    get("/cli/sessions/list-for-workspace", &["project", "project_path", "path"]),
    // 2a-8.
    body("/cli/skills/create", PP),
    body("/cli/skills/remove", PP),
    body("/cli/skills/write-opt-in", PP),
    post("/cli/status", P),
    // 2a-9 (and 2b-11: starting the site asks a person).
    post("/cli/wiki/chat", P),
    post("/cli/wiki/chat/off", P),
    post("/cli/wiki/seed", P),
    post("/cli/wiki/serve", P),
    post("/cli/wiki/serve/off", P),
    post("/cli/wiki/serve/on", P),
    get("/cli/wiki/serve/status", P),
    // 2a-17.
    post("/cli/workspace/ensure-canonical-session", P),
    // 2b-4: `k2 agent restart`.
    body("/cli/workspace/ensure-pinned-chat", PJ),
    // 2a-2: `k2 msg` / `k2 thread`'s sender-name lookup.
    get("/cli/workspace/handle", P),
    // 2a-10 and 2b-8: [`AGENT_SET_FIELDS`] only.
    body("/cli/workspace/set", PJ),
    // 2b-1.
    post("/cli/workspace/set-agent-display-name", P),
    // 2b-3.
    post("/cli/workspace/set-chat-session", P),
    // 2b-2: asks a person.
    body("/cli/workspace/set-handle", PJ),
    // 2a-5.
    body("/cli/workspace/set-tab-title", &["project", "projectId"]),
    get("/cli/workspace/tab-titles", P),
    // 2a-11.
    post("/cli/worktree", P),
];

/// The `/cli/workspace/set` fields an agent writes on its own workspace:
/// the display fields (2a-10) and how its agent runs (2b-8). Every other
/// field (the agent switches, [`crate::workspace_routes::AGENT_SWITCH_FIELDS`],
/// among them) is refused with 403: an agent never loosens its own rules.
pub(crate) const AGENT_SET_FIELDS: &[&str] = &[
    "completion_sound_enabled",
    "design_mode_enabled",
    "mobile_tab_enabled",
    "hide_api_sessions",
    "pinned",
    "use_session_stream",
    "worktree_mode",
    "agent_mode",
    "agent_enabled",
    "default_agent",
    "default_model",
    "force_model_on_resume",
];

/// Every key a request names a workspace with. A key ending in `id` /
/// `Id` names it by id (or handle); the others by folder (or handle, or
/// id).
pub(crate) const WORKSPACE_KEYS: &[&str] = &[
    "project",
    "project_path",
    "projectPath",
    "project_id",
    "projectId",
    "workspace",
    "workspace_path",
    "workspacePath",
    "workspace_id",
    "workspaceId",
];

/// Where [`keep_claims`] keeps what the request itself sent under a
/// workspace key (the stamp overwrites `project`, `project_path` and
/// `project_id`). Set only by the server: [`keep_claims`] drops any the
/// request sent.
const CLAIM_PREFIX: &str = "client_claim.";

/// `k` holds what a request itself named as its workspace ([`keep_claims`],
/// [`CLIENT_PROJECT_KEY`]).
pub(crate) fn is_claim_key(k: &str) -> bool {
    k.starts_with(CLAIM_PREFIX) || k == CLIENT_PROJECT_KEY
}

/// The refusal codes of the steps a person makes for the agent (the
/// permission cards teach them).
pub(crate) const HANDLE_NEEDS_PERSON: &str = "handle_needs_person";
pub(crate) const CONTEXT_NEEDS_PERSON: &str = "context_needs_person";
pub(crate) const WIKI_SERVE_NEEDS_PERSON: &str = "wiki_serve_needs_person";

pub(crate) fn lookup(path: &str) -> Option<&'static Route> {
    ROUTES.iter().find(|r| r.path == path)
}

/// Is `path` one of [`ROUTES`]?
pub fn is_route(path: &str) -> bool {
    lookup(path).is_some()
}

/// The passport's own workspace.
#[derive(Debug, Clone)]
pub(crate) struct Own {
    pub id: String,
    pub path: String,
    pub handle: String,
}

impl Own {
    pub(crate) fn of(principal: &HookPrincipal) -> Option<Own> {
        let id = principal.workspace_uuid.trim();
        if id.is_empty() {
            return None;
        }
        let path = crate::workspace_msg::resolve_workspace(id)?;
        let handle = k2_core::workspace_session_handles::workspace_address_name_shared(id).unwrap_or_default();
        Some(Own { id: id.to_string(), path, handle })
    }

    /// Does `value` name this workspace (its folder or a folder inside
    /// it, its id or its handle)? An empty value names nothing.
    /// `path` (inside this folder) is, or is inside, another registered
    /// workspace nested in this one.
    fn nested_other(&self, path: &str) -> bool {
        let own = self.path.trim_end_matches('/');
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Ok(mut st) = conn.prepare("SELECT path FROM projects WHERE id <> ?1") else { return true };
        let Ok(rows) = st.query_map(rusqlite::params![self.id], |r| r.get::<_, String>(0)) else { return true };
        let nested = rows.flatten().any(|p| {
            let p = p.trim_end_matches('/');
            p.starts_with(&format!("{own}/")) && (path == p || path.starts_with(&format!("{p}/")))
        });
        nested
    }

    pub(crate) fn named_by(&self, value: &str) -> bool {
        let v = value.trim();
        if v.is_empty() {
            return true;
        }
        let trimmed = v.trim_end_matches('/');
        let own = self.path.trim_end_matches('/');
        if trimmed == own || v == self.id || (!self.handle.is_empty() && v.eq_ignore_ascii_case(&self.handle)) {
            return true;
        }
        if Path::new(trimmed).is_absolute()
            && !trimmed.contains("/../")
            && !trimmed.ends_with("/..")
            && trimmed.starts_with(&format!("{own}/"))
        {
            // A workspace nested in its folder is another workspace.
            return !self.nested_other(trimmed);
        }
        matches!(resolve_workspace_detailed(v), WorkspaceResolve::Found(p) if p.trim_end_matches('/') == own)
    }

    fn value_for(&self, key: &str) -> String {
        if is_id_key(key) {
            self.id.clone()
        } else {
            self.path.clone()
        }
    }
}

fn is_id_key(key: &str) -> bool {
    key.ends_with("_id") || key.ends_with("Id")
}

/// Before the stamp: keep what the request sent under every workspace key
/// (both doors call this right before
/// [`crate::caller_workspace::stamp_principal`]). Drops any claim key the
/// request itself sent.
pub(crate) fn keep_claims(params: &mut HashMap<String, String>) {
    params.retain(|k, _| !k.starts_with(CLAIM_PREFIX));
    let claims: Vec<(String, String)> = WORKSPACE_KEYS
        .iter()
        .filter_map(|k| params.get(*k).map(|v| (format!("{CLAIM_PREFIX}{k}"), v.trim().to_string())))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    params.extend(claims);
}

pub(crate) fn own_only(hint: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": { "code": "own_workspace_only", "hint": hint } }).to_string(),
    }
}

const OTHER_WORKSPACE: &str = "an agent changes its own workspace only; a person can do this for another workspace";

fn refused(code: &str, hint: impl std::fmt::Display, extra: Value) -> CliResponse {
    let mut err = serde_json::json!({ "code": code, "hint": hint.to_string() });
    if let (Some(e), Value::Object(more)) = (err.as_object_mut(), extra) {
        e.extend(more);
    }
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": err }).to_string(),
    }
}

/// The workspace keys a request sent that name another workspace.
fn other_in_params(route: &Route, params: &HashMap<String, String>, own: &Own) -> bool {
    let claimed = params
        .iter()
        .filter(|(k, _)| k.starts_with(CLAIM_PREFIX))
        .map(|(_, v)| v.as_str())
        .chain(params.get(CLIENT_PROJECT_KEY).map(String::as_str));
    let route_keys = route
        .keys
        .iter()
        .filter(|k| !matches!(**k, "project" | "project_path" | "project_id"))
        .filter_map(|k| params.get(*k).map(String::as_str));
    claimed.chain(route_keys).any(|v| !own.named_by(v))
}

/// The query's (and a form body's) workspace keys, pinned: refused when
/// one names another workspace, else set to the passport's workspace.
fn pin_params(route: &Route, params: &mut HashMap<String, String>, own: &Own) -> Result<(), CliResponse> {
    if other_in_params(route, params, own) {
        return Err(own_only(OTHER_WORKSPACE));
    }
    for k in route.keys {
        params.insert((*k).to_string(), own.value_for(k));
    }
    params.insert("project".into(), own.path.clone());
    params.insert("project_path".into(), own.path.clone());
    params.insert("project_id".into(), own.id.clone());
    Ok(())
}

/// The JSON body's workspace keys, pinned the same way. An empty body is
/// `{}`; a body that isn't a JSON object is the route's 400.
fn pin_body(route: &Route, raw: &[u8], own: &Own) -> Result<Vec<u8>, CliResponse> {
    let mut obj: Map<String, Value> = if raw.iter().all(u8::is_ascii_whitespace) {
        Map::new()
    } else {
        match serde_json::from_slice::<Value>(raw) {
            Ok(Value::Object(o)) => o,
            Ok(_) => return Err(CliResponse::bad_request("the body must be a JSON object")),
            Err(e) => return Err(CliResponse::bad_request(format!("invalid JSON body: {e}"))),
        }
    };
    for k in WORKSPACE_KEYS {
        match obj.get(*k) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if own.named_by(s) => {}
            Some(_) => return Err(own_only(OTHER_WORKSPACE)),
        }
    }
    for k in route.keys {
        obj.insert((*k).to_string(), Value::String(own.value_for(k)));
    }
    Ok(Value::Object(obj).to_string().into_bytes())
}

/// The steps a person makes for the agent (2b-2, 2b-9, 2b-11): the
/// refusal names the change, and its permission card makes it.
pub(crate) fn needs_person(path: &str, params: &HashMap<String, String>, body: &Value, own: &Own) -> Option<CliResponse> {
    match path {
        "/cli/workspace/set-handle" => {
            let handle = body.get("handle").and_then(Value::as_str).unwrap_or("").trim().to_string();
            Some(refused(
                HANDLE_NEEDS_PERSON,
                format!("a person changes this workspace's handle (other agents and servers reach it by {}); ask with a card", own.handle),
                serde_json::json!({ "handle": handle, "workspace": own.handle }),
            ))
        }
        "/cli/context/remove" => {
            let id = body.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            Some(refused(
                CONTEXT_NEEDS_PERSON,
                "a person removes a context layer; ask with a card",
                serde_json::json!({ "layer": id, "change": "remove", "workspace": own.handle }),
            ))
        }
        "/cli/context/set-enabled" if body.get("enabled").and_then(Value::as_bool) == Some(false) => {
            let id = body.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            Some(refused(
                CONTEXT_NEEDS_PERSON,
                "a person turns a context layer off; ask with a card",
                serde_json::json!({ "layer": id, "change": "off", "workspace": own.handle }),
            ))
        }
        // Steward M2: every serve and chat door, read the way its handler
        // reads it (alias, then mode, action, enabled, the public-chat
        // keys): starting the site is a card; public chat stays off.
        // Turning either off is the agent's own.
        p if p.starts_with("/cli/wiki/serve") || p.starts_with("/cli/wiki/chat") => {
            match crate::wiki_routes::turns_on(p, params) {
                Some(crate::wiki_routes::TurnsOn::Site) => Some(wiki_serve_refusal(own)),
                Some(crate::wiki_routes::TurnsOn::PublicChat) => Some(crate::wiki_routes::public_chat_unavailable_response()),
                None => None,
            }
        }
        _ => None,
    }
}

fn wiki_serve_refusal(own: &Own) -> CliResponse {
    refused(
        WIKI_SERVE_NEEDS_PERSON,
        "a person starts this workspace's wiki site (it publishes the notes); ask with a card",
        serde_json::json!({ "workspace": own.handle }),
    )
}

fn is_plain_name(v: &str) -> bool {
    !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The other workspace a display name would pass for: its name, handle or
/// a handle alias, case-insensitive (Steward, 2026-12-04: an agent never
/// names itself like another, e.g. "Postal Bot"). `None` = free.
pub(crate) fn name_taken_by_other(name: &str, own_id: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let hit = |sql: &str| -> Option<String> {
        conn.query_row(sql, rusqlite::params![name, own_id], |r| r.get::<_, String>(0)).ok()
    };
    hit("SELECT COALESCE(NULLIF(handle, ''), name) FROM projects WHERE id <> ?2 AND (name = ?1 COLLATE NOCASE OR handle = ?1 COLLATE NOCASE) LIMIT 1")
        .or_else(|| hit("SELECT alias FROM project_handle_aliases WHERE project_id <> ?2 AND alias = ?1 COLLATE NOCASE LIMIT 1"))
}

/// The refusal for [`name_taken_by_other`].
pub(crate) fn name_taken(taken: &str) -> CliResponse {
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "error": {
                "code": "name_taken",
                "hint": format!("another workspace goes by '{taken}'; an agent picks a name no other workspace uses"),
            }
        })
        .to_string(),
    }
}

/// Route checks on the query beyond the workspace.
fn refused_params(path: &str, params: &HashMap<String, String>, own: &Own) -> Option<CliResponse> {
    let name_of = |key: &str| params.get(key).map(|s| s.trim()).unwrap_or("");
    match path {
        // A session started with a command line of the caller's is a
        // person's (fs_scope: Admin).
        "/cli/agents/launch" if params.get("command").is_some_and(|c| !c.trim().is_empty()) => Some(own_only(
            "an agent launches its workspace's agents as they are set up; starting one with a command line of your own is a person's",
        )),
        "/cli/agents/create" | "/cli/agent/update" | "/cli/agents/generate-claude-md" | "/cli/agents/launch"
        | "/cli/status" | "/cli/reserve" | "/cli/release" => {
            let key = if path == "/cli/agents/create" { "name" } else { "agent" };
            let v = name_of(key);
            (!v.is_empty() && !is_plain_name(v))
                .then(|| own_only(&format!("'{key}' must be a name inside this workspace (letters, digits, - and _), not a path")))
        }
        "/cli/onboarding/adopt" => {
            let source = name_of("source");
            (!source.is_empty() && !inside(source, &own.path))
                .then(|| own_only("an agent adopts a file inside its own workspace folder"))
        }
        // Steward M1: the conversation it pins is one of its own (the
        // provider saved with it chooses the preset).
        "/cli/workspace/set-chat-session" => {
            let sid = name_of("session_id");
            let provider = name_of("provider");
            (!sid.is_empty() && !own_chats(own).iter().any(|(p, s)| s == sid && (provider.is_empty() || p == provider)))
                .then(|| own_only("an agent pins one of its own workspace's conversations as its Primary"))
        }
        "/cli/workspace/set-agent-display-name" => {
            let name = name_of("name");
            name_taken_by_other(name, &own.id).map(|taken| name_taken(&taken))
        }
        "/cli/sessions/label" => {
            let id = params.get("id").or_else(|| params.get("session")).map(|s| s.trim()).unwrap_or("");
            (!id.is_empty() && !session_is_own(id, own)).then(|| own_only("an agent labels its own workspace's sessions"))
        }
        _ => None,
    }
}

/// Route checks on the body beyond the workspace.
fn refused_body(path: &str, body: &Value, own: &Own) -> Option<CliResponse> {
    match path {
        "/cli/workspace/set" => {
            let fields = body.get("fields").and_then(Value::as_object)?;
            let bad: Vec<&str> = fields.keys().map(String::as_str).filter(|f| !AGENT_SET_FIELDS.contains(f)).collect();
            (!bad.is_empty()).then(|| {
                refused(
                    "agent_set_field_refused",
                    format!(
                        "an agent sets only these fields on its own workspace: {}. A person changes {} (an agent never loosens its own rules)",
                        AGENT_SET_FIELDS.join(", "),
                        bad.join(", ")
                    ),
                    serde_json::json!({ "fields": bad }),
                )
            })
        }
        "/cli/chat/rename" | "/cli/chat/release-names" | "/cli/chat/toggle-pin" | "/cli/chat/archive" | "/cli/chat/restore" => {
            let provider = body.get("provider").and_then(Value::as_str).unwrap_or("");
            let sid = body.get("session_id").and_then(Value::as_str).unwrap_or("");
            (!provider.is_empty() && !sid.is_empty() && !chat_is_own(provider, sid, own))
                .then(|| own_only("an agent changes its own workspace's chats only"))
        }
        _ => None,
    }
}

/// `child` is `parent` or a path inside it, once resolved (a path that
/// doesn't exist yet is read as given, `..` refused).
fn inside(child: &str, parent: &str) -> bool {
    let canon = |p: &str| dunce::canonicalize(p).ok().map(|c| c.to_string_lossy().into_owned());
    let child = canon(child).unwrap_or_else(|| child.to_string());
    if child.split('/').any(|c| c == "..") {
        return false;
    }
    let parent = canon(parent).unwrap_or_else(|| parent.to_string());
    let parent = parent.trim_end_matches('/');
    child == parent || child.starts_with(&format!("{parent}/"))
}

/// A live session whose folder is in this workspace.
fn session_is_own(id: &str, own: &Own) -> bool {
    let Some(sid) = k2_core::session::SessionId::parse(id) else { return false };
    let Some(s) = crate::v2_session_map::lookup_by_session_id(&sid) else { return false };
    cwd_is_own(s.cwd.as_deref(), own)
}

fn cwd_is_own(cwd: Option<&Path>, own: &Own) -> bool {
    cwd.and_then(|c| crate::git_notes_routes::owning_project(&c.to_string_lossy())).is_some_and(|(id, _)| id == own.id)
}

/// The chats of this workspace's folder.
fn own_chats(own: &Own) -> Vec<(String, String)> {
    k2_core::chat_history::list_all_sessions(Some(&own.path))
        .map(|v| v.into_iter().map(|s| (s.provider, s.session_id)).collect())
        .unwrap_or_default()
}

fn chat_is_own(provider: &str, session_id: &str, own: &Own) -> bool {
    own_chats(own).iter().any(|(p, s)| p == provider && s == session_id)
}

/// After the handler: a read that lists more than this workspace keeps
/// only this workspace's rows.
fn narrow(path: &str, resp: CliResponse, own: &Own) -> CliResponse {
    if !resp.status.starts_with("200") {
        return resp;
    }
    let Ok(v) = serde_json::from_str::<Value>(&resp.body) else { return resp };
    let kept = match (path, v) {
        ("/cli/agents/running", Value::Array(rows)) => Value::Array(
            rows.into_iter()
                .filter(|r| cwd_is_own(r.get("cwd").and_then(Value::as_str).map(Path::new), own))
                .collect(),
        ),
        ("/cli/chat/custom-names", Value::Object(map)) => {
            let mine: Vec<String> = own_chats(own).into_iter().map(|(p, s)| format!("{p}:{s}")).collect();
            Value::Object(map.into_iter().filter(|(k, _)| mine.contains(k)).collect())
        }
        ("/cli/chat/pinned", Value::Array(rows)) => {
            let mine: Vec<String> = own_chats(own).into_iter().map(|(p, s)| format!("{p}:{s}")).collect();
            Value::Array(rows.into_iter().filter(|r| r.as_str().is_some_and(|k| mine.iter().any(|m| m == k))).collect())
        }
        _ => return resp,
    };
    CliResponse::ok_json(kept.to_string())
}

/// The handler, with the workspace pinned.
fn run(path: &str, params: &HashMap<String, String>, body: &[u8]) -> CliResponse {
    match path {
        "/cli/agents/disable-workspace-claude-md" => crate::agents_routes::handle_disable_workspace_claude_md(body),
        "/cli/agents/regenerate-workspace-skill" => crate::agents_routes::handle_regenerate_workspace_skill(body),
        "/cli/agents/run-workspace-ingest" => crate::agents_routes::handle_run_workspace_ingest(body),
        "/cli/agents/save-agent-md" => crate::agents_routes::handle_save_agent_md(body),
        "/cli/canonical/detect-state" => crate::skills_routes::handle_detect_canonical_state(body),
        "/cli/chat/archive" => crate::chat_routes::handle_archive(body),
        "/cli/chat/release-names" => crate::chat_routes::handle_release_names(true, body),
        "/cli/chat/rename" => crate::chat_routes::handle_rename(body),
        "/cli/chat/restore" => crate::chat_routes::handle_restore(body),
        "/cli/chat/toggle-pin" => crate::chat_routes::handle_toggle_pin(body),
        p if p.starts_with("/cli/context/") => crate::context_routes::dispatch_post(p, body),
        "/cli/heartbeat/set-show-sessions" => crate::heartbeat_routes::handle_set_show_heartbeat_sessions(body),
        "/cli/onboarding/agents-md-generate-enabled" => crate::skills_routes::handle_agents_md_generate_enabled(body),
        "/cli/onboarding/harness-fanout-enabled" => crate::skills_routes::handle_harness_fanout_enabled(body),
        "/cli/onboarding/set-agents-md-generate-enabled" => crate::skills_routes::handle_set_agents_md_generate_enabled(body),
        "/cli/onboarding/set-harness-fanout-enabled" => crate::skills_routes::handle_set_harness_fanout_enabled(body),
        "/cli/review-checklist/init" => crate::review_checklist_routes::handle_init(body),
        "/cli/review-checklist/toggle" => crate::review_checklist_routes::handle_toggle(body),
        "/cli/review-checklist/write" => crate::review_checklist_routes::handle_write(body),
        "/cli/skills/create" => crate::skills_routes::handle_create(body),
        "/cli/skills/remove" => crate::skills_routes::handle_remove(body),
        "/cli/skills/write-opt-in" => crate::skills_routes::handle_write_opt_in(body),
        "/cli/wiki/chat" | "/cli/wiki/chat/off" | "/cli/wiki/seed" | "/cli/wiki/serve" | "/cli/wiki/serve/off"
        | "/cli/wiki/serve/on" => crate::wiki_routes::dispatch_post(path, params),
        "/cli/workspace/ensure-pinned-chat" => crate::pinned_chat::handle_ensure_pinned_chat_gated(body, None),
        "/cli/workspace/set" => crate::workspace_routes::handle_workspace_set(body),
        "/cli/workspace/set-handle" => crate::workspace_routes::handle_set_handle(body),
        "/cli/workspace/set-tab-title" => crate::db_routes::handle_set_tab_title(body),
        _ => crate::cli::dispatch(path, params),
    }
}

/// One request on [`ROUTES`] from `principal`'s passport. `params` are
/// the query's (and a form body's), already stamped
/// ([`crate::caller_workspace::stamp_principal`], after [`keep_claims`]);
/// `body` is the raw body.
/// The cell socket's door to [`ROUTES`] (Steward M3): the placement the
/// TCP passport door checks (`passport_routes::local_session`) first. A
/// microVM agent, an API cell (`/v1` host sessions bind a cell socket
/// too), a remote-session grant shell or a `k2 job` run's passport never
/// changes its workspace's own agent; the workspace's own sessions on this
/// computer do.
#[cfg(any(unix, test))]
pub(crate) fn serve_cell(
    path: &str,
    is_post: bool,
    params: &HashMap<String, String>,
    body: &[u8],
    principal: &HookPrincipal,
    session_id: &str,
) -> CliResponse {
    if !crate::passport_routes::local_session(session_id, principal) {
        return refused(
            "not_this_computers_agent",
            "an API, sandboxed, remote-shell or job session doesn't change its workspace's own agent; its sessions on this computer do",
            Value::Null,
        );
    }
    serve(path, is_post, params, body, principal)
}

pub(crate) fn serve(
    path: &str,
    is_post: bool,
    params: &HashMap<String, String>,
    body: &[u8],
    principal: &HookPrincipal,
) -> CliResponse {
    if is_person_route(path) {
        if let Some(r) = remote_instruct_off(path, is_post, params, body, principal) {
            return r;
        }
        return person_refusal(is_post, params, body, principal);
    }
    let Some(route) = lookup(path) else { return CliResponse::not_found() };
    match (route.method, is_post) {
        (Method::Post, false) => return CliResponse::method_not_allowed(),
        (Method::Get, true) => {
            return CliResponse {
                status: "405 Method Not Allowed",
                content_type: "application/json",
                body: r#"{"error":"GET required"}"#.to_string(),
            }
        }
        _ => {}
    }
    let Some(own) = Own::of(principal) else {
        return own_only("this session's workspace is not known");
    };
    let mut params = params.clone();
    if let Err(r) = pin_params(route, &mut params, &own) {
        return r;
    }
    if let Some(r) = refused_params(path, &params, &own) {
        return r;
    }
    let body = match route.shape {
        Shape::Params => body.to_vec(),
        Shape::Body => match pin_body(route, body, &own) {
            Ok(b) => b,
            Err(r) => return r,
        },
    };
    let parsed: Value = if route.shape == Shape::Body { serde_json::from_slice(&body).unwrap_or(Value::Null) } else { Value::Null };
    if let Some(r) = refused_body(path, &parsed, &own) {
        return r;
    }
    if let Some(r) = needs_person(path, &params, &parsed, &own) {
        return r;
    }
    let resp = crate::caller_workspace::with_request_principal(Some(principal.clone()), || run(path, &params, &body));
    narrow(path, resp, &own)
}

// ── 2c: the steps a person makes for the agent's own workspace ──────

/// Audit rows 2c-1/2c-3 (the remote-instruct and Apps doors), 2c-8 (remove
/// or retire itself) and 2c-10 (approve its wiki's location): a person's
/// steps. A passport reaches these routes only to be
/// refused, never their handler: naming another workspace is
/// `own_workspace_only`; its own workspace (or none) is `owner_only`,
/// which the walls teach as the card a person approves
/// (`crate::permission::actions::own_workspace`, and the switch cards).
/// Never on [`ROUTES`] or the agent verbs. Sorted.
pub(crate) const PERSON_ROUTES: &[&str] = &[
    "/cli/agent/retire",
    "/cli/agents-manage-skin",
    "/cli/remote-instruct",
    "/cli/wiki/location/approve",
    "/cli/workspace/remove",
];

/// The keys these routes name a workspace with, beside [`WORKSPACE_KEYS`]
/// (`agent/retire {q}`, `workspace/remove ?path=`).
const PERSON_KEYS: &[&str] = &["q", "path"];

/// The hint of a [`PERSON_ROUTES`] refusal. The Ask line under it names
/// the card.
pub(crate) const PERSON_HINT: &str = "a person does this for this workspace (the owner, or an admin): ask with the card below";

pub fn is_person_route(path: &str) -> bool {
    PERSON_ROUTES.contains(&path)
}

/// The routes a passport's own-workspace door takes: [`ROUTES`] and
/// [`PERSON_ROUTES`].
pub fn takes_passport(path: &str) -> bool {
    is_route(path) || is_person_route(path)
}

/// Does the request (query or form `params`, JSON `body`) name a
/// workspace other than `own`?
fn person_names_other(params: &HashMap<String, String>, body: &[u8], own: &Own) -> bool {
    let keys = || WORKSPACE_KEYS.iter().chain(PERSON_KEYS);
    // What the request itself sent: the keys as they came (the cell
    // socket, before the stamp), and the claims [`keep_claims`] kept (TCP,
    // after it).
    let claimed = params
        .iter()
        .filter(|(k, _)| k.starts_with(CLAIM_PREFIX) || k.as_str() == CLIENT_PROJECT_KEY)
        .map(|(_, v)| v);
    if keys().filter_map(|k| params.get(*k)).chain(claimed).any(|v| !own.named_by(v)) {
        return true;
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(o)) => keys().filter_map(|k| o.get(*k)).any(|v| match v {
            Value::Null => false,
            Value::String(s) => !own.named_by(s),
            _ => true,
        }),
        _ => false,
    }
}

/// A passport on a [`PERSON_ROUTES`] route: refused, with the card when it
/// names its own workspace.
/// Turning "let agents on other servers message this agent" OFF is the
/// agent's own (it only narrows who reaches it): its own workspace, a
/// POST with `enable` off, through the route's own handler. On asks a
/// person (the `remote.instruct` card).
fn remote_instruct_off(
    path: &str,
    is_post: bool,
    params: &HashMap<String, String>,
    body: &[u8],
    principal: &HookPrincipal,
) -> Option<CliResponse> {
    if path != "/cli/remote-instruct" || !is_post {
        return None;
    }
    let off = params.get("enable").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"));
    if !off {
        return None;
    }
    let own = Own::of(principal)?;
    if person_names_other(params, body, &own) {
        return None;
    }
    let p: HashMap<String, String> =
        [("project".to_string(), own.path.clone()), ("enable".to_string(), "0".to_string())].into_iter().collect();
    Some(crate::misc_routes::dispatch(path, &p).unwrap_or_else(CliResponse::not_found))
}

fn person_refusal(is_post: bool, params: &HashMap<String, String>, body: &[u8], principal: &HookPrincipal) -> CliResponse {
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    let Some(own) = Own::of(principal) else {
        return own_only("this session's workspace is not known");
    };
    if person_names_other(params, body, &own) {
        return own_only(OTHER_WORKSPACE);
    }
    refused("owner_only", PERSON_HINT, serde_json::json!({ "workspace": own.handle }))
}

/// The cell socket's half: a [`PERSON_ROUTES`] request that names another
/// workspace than the passport's gets `own_workspace_only` (its body),
/// never a card for its own.
pub(crate) fn cell_names_other(path: &str, params: &HashMap<String, String>, body: &[u8], workspace_id: &str) -> Option<String> {
    if !is_person_route(path) {
        return None;
    }
    let principal = HookPrincipal { workspace_uuid: workspace_id.to_string(), agent_address: String::new() };
    let Some(own) = Own::of(&principal) else {
        return Some(own_only("this session's workspace is not known").body);
    };
    person_names_other(params, body, &own).then(|| own_only(OTHER_WORKSPACE).body)
}

#[cfg(test)]
#[path = "own_workspace_routes_tests.rs"]
mod tests;
