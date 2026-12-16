//! Routes an agent may use itself (0.47.2): the "Let agent" rows of the
//! "It can't be requested" audit (2026-12-04) whose route answers only the
//! owner token or a login today, with no rule of its own for an agent.
//!
//! Each is a read of the server a Member login already reads (with nothing
//! secret in it), a refresh that changes nothing a person decides, or a list
//! narrowed to what the agent may see:
//! - [`View::Shared`]: the answer a Member login gets (`token_ok`'s routes),
//!   or a secret-free read of the server (its public key, the API keys'
//!   names, the remote-session grants without their tokens);
//! - [`View::Reachable`]: every workspace's row, narrowed to the passport's
//!   own and its connected workspaces (as `/cli/agent/list` is);
//! - [`View::OwnProcess`]: which agent owns a process, only when it is the
//!   passport's own workspace's.
//!
//! How a passport is admitted, as `passport_routes` admits one:
//! - TCP: the dispatcher's arm after `passport_routes`' takes a live
//!   passport of a session on this computer ([`takes`];
//!   `passport_routes::local_passport`) on one of [`ROUTES`] with the
//!   route's method; never through the tunnel. Every other credential meets
//!   the route's own arm, unchanged.
//! - The cell socket: only the routes marked `cell` (`k2 workspace list`
//!   and `k2 agent whois` ask the socket first), which are agent verbs for
//!   that reason.
//!
//! The workspace is the passport's, never the request's: a `project`,
//! `project_path`, `project_id`, `workspace`, `workspace_id` or
//! `workspaceId` in the query or the body that names another workspace is
//! refused (403 `own_workspace_only`), never retargeted
//! ([`other_workspace`]). Nothing here acts on a workspace, and nothing
//! loosens a rule: the switches, the vault, logins and keys stay a
//! person's.

use std::collections::HashMap;

use serde_json::Value;
use tokio::net::TcpStream;

use crate::cli_response::CliResponse;
use crate::routes::http;
use crate::session_token::HookPrincipal;
use crate::workspace_msg::{resolve_workspace, resolve_workspace_detailed, WorkspaceResolve};

/// What an admitted passport sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    /// The answer a Member login (or, where the route has no Member view,
    /// the owner) gets: nothing in it is secret or another workspace's.
    Shared,
    /// Every workspace's row, kept to the passport's own and its connected
    /// workspaces ([`reachable`]).
    Reachable,
    /// A process's agent, only when it is the passport's own workspace's
    /// ([`own_process`]).
    OwnProcess,
}

/// One admitted route.
pub(crate) struct Route {
    pub path: &'static str,
    /// `true`: POST only; `false`: GET only.
    pub post: bool,
    pub view: View,
    /// Also served on the cell socket (an agent verb). The cell socket is
    /// Unix-only, so off Unix only the tests read it.
    #[cfg_attr(not(any(unix, test)), allow(dead_code))]
    pub cell: bool,
    /// The audit row it comes from (for people reading the table; the
    /// tests check every route names one).
    #[allow(dead_code)]
    pub row: &'static str,
}

const fn get(path: &'static str, view: View, row: &'static str) -> Route {
    Route { path, post: false, view, cell: false, row }
}

const fn post(path: &'static str, row: &'static str) -> Route {
    Route { path, post: true, view: View::Shared, cell: false, row }
}

/// Every route this module admits a passport on, sorted by path.
pub(crate) const ROUTES: &[Route] = &[
    // `k2 agent whois <pid>`: its own workspace's processes only (the CLI
    // asks the cell socket first).
    Route { path: "/cli/agent-whois", post: false, view: View::OwnProcess, cell: true, row: "C-353" },
    // `k2 api-key list`: names, scopes and ceilings, never a secret.
    get("/cli/api-keys/hire-ceiling-options", View::Shared, "C-98"),
    get("/cli/api-keys/list", View::Shared, "C-98"),
    // The Claude login's state; refresh-now is retired (it answers so).
    post("/cli/claude-auth/refresh-now", "C-128"),
    get("/cli/claude-auth/status", View::Shared, "C-128"),
    // `k5 cli --json`: counts only.
    get("/cli/cli-usage", View::Shared, "C-140"),
    get("/cli/companion/projects", View::Reachable, "C-19"),
    // `k2 update --check`, an update's progress, the handoff check.
    get("/cli/daemon/handoff/status", View::Shared, "C-107"),
    get("/cli/daemon/update/channel", View::Shared, "C-107"),
    get("/cli/daemon/update/latest", View::Shared, "C-107"),
    get("/cli/daemon/update/status", View::Shared, "C-107"),
    // `k2 db doctor`: the database server's checks, read only.
    post("/cli/db/doctor", "C-112"),
    // `k2 domain refresh`: re-check an attached domain's DNS and
    // certificate (attaching and removing stay the owner's and Admins').
    post("/cli/domains/refresh", "C-114"),
    // This server's public key (the outbox is every workspace's traffic: not here).
    get("/cli/federation/pubkey", View::Shared, "C-106"),
    // `k2 setup status`: the server owner's setup list, read only (Steward,
    // 0.47.2): an agent guiding setup sees where its owner is; hiding,
    // skipping and restarting it stay the person's.
    get("/cli/first-run/status", View::Shared, "C-109"),
    get("/cli/hooks/status", View::Shared, "C-135"),
    // Whether a handover to K5 is armed (arming it stays the owner's). Only
    // a build with the bridge serves the handover (brand k2).
    #[cfg(k2_bridge_serve)]
    get("/cli/k5-handover/status", View::Shared, "C-252"),
    // Whether the Google / Microsoft OAuth clients are set (never the secret).
    get("/cli/mail/oauth-config", View::Shared, "C-240"),
    get("/cli/power/status", View::Shared, "C-124"),
    get("/cli/presence/roster", View::Shared, "C-122"),
    get("/cli/presence/summary", View::Shared, "C-122"),
    // `k2 workspace list`: its own and its connected workspaces.
    Route { path: "/cli/projects/list", post: false, view: View::Reachable, cell: true, row: "C-31" },
    // The phones that get push, the E2E switch and the attempt log: no
    // vendor token, key, title or content in any of them (setting the
    // switch and removing a phone stay the owner's and Admins').
    get("/cli/push/devices", View::Shared, "C-119"),
    get("/cli/push/e2e", View::Shared, "C-119"),
    get("/cli/push/log", View::Shared, "C-119"),
    // Whether remote sessions are on, and the grants (never a token or hash).
    get("/cli/remote-session/grants", View::Shared, "C-104"),
    get("/cli/remote-session/status", View::Shared, "C-104"),
    // `k2 tunnel subdomains`, the account server, the redacted config, and
    // the name map re-pulled (`k2 publish` asks after every change).
    get("/cli/tunnel/account-db", View::Shared, "C-19"),
    get("/cli/tunnel/config", View::Shared, "C-19"),
    get("/cli/tunnel/subdomains", View::Shared, "C-19"),
    post("/cli/tunnel/subdomains/refresh", "C-19"),
    // Subscription windows, and their single-flight re-check.
    get("/cli/usage/subscriptions", View::Shared, "C-25"),
    post("/cli/usage/subscriptions/refresh", "C-25"),
    // Not `k2 users list` or the password policy (C-17): no agent
    // credential reaches a /cli/users arm (the users-admins-only contract,
    // it_contract t1_1); a person reads them.
];

/// The admitted route for `path` with this method.
pub(crate) fn route(path: &str, is_post: bool) -> Option<&'static Route> {
    ROUTES.iter().find(|r| r.path == path && r.post == is_post)
}

/// Whether `path` is one of [`ROUTES`] (either method).
pub(crate) fn is_route(path: &str) -> bool {
    ROUTES.iter().any(|r| r.path == path)
}

/// Whether the cell socket serves `path` from here (an agent verb).
#[cfg(any(unix, test))]
pub(crate) fn on_cell(path: &str) -> bool {
    ROUTES.iter().any(|r| r.path == path && r.cell)
}

/// Whether the TCP dispatcher's arm takes this request: a live passport of
/// a session on this computer on one of [`ROUTES`], with its method. Every
/// other request keeps its route's own arm.
pub(crate) fn takes(path: &str, is_post: bool, query: &str, bearer: Option<&str>, owner_token: &str) -> bool {
    route(path, is_post).is_some() && crate::passport_routes::local_passport(query, bearer, owner_token).is_some()
}

/// The TCP arm, for a request [`takes`] admits: read the request (a POST's
/// form or JSON body apart from its query), then [`serve_request`] off the
/// async threads.
pub(crate) async fn serve_tcp(
    stream: &mut TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) {
    let body = if is_post {
        body_params(&http::read_post_body(stream, buf).await)
    } else {
        let _ = http::read_request_params(stream, buf, false, path, query).await;
        HashMap::new()
    };
    let admitted = route(path, is_post).and_then(|_| crate::passport_routes::local_passport(query, bearer, owner_token));
    let Some(v) = admitted else {
        let r = CliResponse::forbidden();
        http::send_response(stream, r.status, r.content_type, &r.body).await;
        return;
    };
    let (path, query) = (path.to_string(), http::parse_params(path, query));
    let r = crate::rt::blocking(|| serve_request(&path, is_post, query, body, &v.principal));
    http::send_response(stream, r.status, r.content_type, &r.body).await;
}

/// A POST body's params: a form, or a JSON object's string values. Its
/// `token` is never honoured (credentials come from the query or Bearer).
pub(crate) fn body_params(body: &[u8]) -> HashMap<String, String> {
    let mut out = if String::from_utf8_lossy(body).trim_start().starts_with('{') {
        match serde_json::from_slice::<serde_json::Map<String, Value>>(body) {
            Ok(m) => m.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string()))).collect(),
            Err(_) => HashMap::new(),
        }
    } else {
        http::parse_form_body(body)
    };
    out.remove("token");
    out
}

/// A request as it sent it (TCP): a claim on another workspace in the query
/// or the body is refused; then the two are merged (the query wins, as on
/// every TCP arm), the passport stamped (`project`, `project_path`,
/// `project_id` and `from` are its own) and the route answered.
pub(crate) fn serve_request(
    path: &str,
    is_post: bool,
    query: HashMap<String, String>,
    body: HashMap<String, String>,
    principal: &HookPrincipal,
) -> CliResponse {
    let Some(route) = route(path, is_post) else {
        return wrong_method(path);
    };
    if let Some(refused) = other_workspace(&query, principal).or_else(|| other_workspace(&body, principal)) {
        return refused;
    }
    let mut params = body;
    params.extend(query);
    crate::caller_workspace::strip_request_stamps(&mut params);
    crate::caller_workspace::keep_client_project(&mut params);
    crate::caller_workspace::stamp_principal(&mut params, principal);
    crate::caller_workspace::with_request_principal(Some(principal.clone()), || answer(route, &params, principal))
}

/// The cell socket's arm: its params are already stamped (the request's
/// own `project=` kept under `caller_workspace::CLIENT_PROJECT_KEY`).
#[cfg(any(unix, test))]
pub(crate) fn serve_cell(path: &str, is_post: bool, params: &HashMap<String, String>, principal: &HookPrincipal) -> CliResponse {
    let Some(route) = route(path, is_post).filter(|r| r.cell) else {
        return wrong_method(path);
    };
    if let Some(refused) = other_workspace(params, principal) {
        return refused;
    }
    answer(route, params, principal)
}

fn wrong_method(path: &str) -> CliResponse {
    if is_route(path) {
        CliResponse::method_not_allowed()
    } else {
        CliResponse::forbidden()
    }
}

/// The params that name a workspace. `client_project` is the request's own
/// `project=` the cell socket kept before it stamped the passport.
const CLAIM_KEYS: &[&str] =
    &["project", "project_path", "project_id", crate::caller_workspace::CLIENT_PROJECT_KEY, "workspace", "workspace_id", "workspaceId"];

/// `Some(403 own_workspace_only)` when any of [`CLAIM_KEYS`] names exactly
/// one workspace and it isn't the passport's own (by id or path). A value
/// that names no workspace (a folder inside it, a typo, a name several
/// workspaces answer to) names nothing to act on, so it is not refused;
/// a passport whose own workspace isn't known is.
pub(crate) fn other_workspace(params: &HashMap<String, String>, principal: &HookPrincipal) -> Option<CliResponse> {
    let ws = principal.workspace_uuid.trim();
    let Some(own) = (!ws.is_empty()).then(|| resolve_workspace(ws)).flatten() else {
        return Some(own_only("this session's workspace is not known"));
    };
    for key in CLAIM_KEYS {
        let Some(claim) = params.get(*key).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            continue;
        };
        if claim == ws || claim == own {
            continue;
        }
        if let WorkspaceResolve::Found(path) = resolve_workspace_detailed(claim) {
            if path != own {
                return Some(own_only(&format!(
                    "'{key}' names another workspace; an agent reads this for its own workspace only, and a person asks for another"
                )));
            }
        }
    }
    None
}

/// The route's answer for an admitted, stamped passport request.
fn answer(route: &Route, params: &HashMap<String, String>, principal: &HookPrincipal) -> CliResponse {
    let flag = |k: &str| params.get(k).is_some_and(|v| matches!(v.trim(), "1" | "true"));
    let r = match route.path {
        "/cli/agent-whois" => crate::agent_isolation::handle_whois(params, true, false),
        "/cli/api-keys/hire-ceiling-options" => crate::misc_routes::handle_api_key_hire_ceiling_options(),
        "/cli/api-keys/list" => crate::misc_routes::handle_api_key_list(),
        "/cli/claude-auth/refresh-now" => crate::claude_auth_host::handle_refresh_now(),
        "/cli/claude-auth/status" => crate::claude_auth_host::handle_status(),
        "/cli/cli-usage" => crate::cli_usage::rows(),
        "/cli/daemon/handoff/status" => CliResponse::ok_json(crate::handoff_setup::status_json().to_string()),
        "/cli/daemon/update/channel" => crate::update_routes::handle_channel(),
        "/cli/daemon/update/latest" => crate::update_routes::handle_latest_known(),
        "/cli/daemon/update/status" => crate::update_routes::handle_status(params.get("job_id").map(String::as_str).unwrap_or("")),
        "/cli/db/doctor" => crate::sql::routes::handle_doctor_run(b""),
        "/cli/domains/refresh" => crate::domains::routes::handle_refresh(params),
        "/cli/federation/pubkey" => crate::federation_routes::handle_pubkey(),
        // `k2 setup` asks `?format=text` for its plain lines.
        "/cli/first-run/status" => crate::first_run_routes::handle_as(
            false,
            crate::first_run_routes::STATUS_PATH,
            b"",
            &crate::notify_routes::Actor::owner_token(),
            params.get("format").is_some_and(|f| f == "text"),
        ),
        #[cfg(k2_bridge_serve)]
        "/cli/k5-handover/status" => crate::k5_handover::arm::route(crate::k5_handover::arm::STATUS_ROUTE, false, b""),
        "/cli/power/status" => crate::power::keep_awake::handle_status(crate::power::HelperCaller { local: false, admin: false }),
        "/cli/presence/roster" => crate::presence::handle_roster(),
        "/cli/presence/summary" => crate::presence::handle_summary(false, None),
        "/cli/push/devices" | "/cli/push/e2e" => crate::push_routes::handle_owner_get(route.path, true),
        "/cli/push/log" => crate::push_routes::handle_log_get(params, true),
        "/cli/remote-session/grants" => crate::remote_session_routes::handle_grants_list(),
        "/cli/remote-session/status" => crate::remote_session_routes::handle_status(),
        "/cli/tunnel/account-db" => CliResponse::ok_json(k2_core::connect_db::view(flag("check")).to_string()),
        "/cli/tunnel/config" => match k2_core::tunnel::get_config_view() {
            Ok(view) => match serde_json::to_string(&view) {
                Ok(body) => CliResponse::ok_json(body),
                Err(e) => CliResponse::internal_error(format!("tunnel config view: {e}")),
            },
            Err(e) => CliResponse::bad_request(e),
        },
        "/cli/tunnel/subdomains/refresh" => crate::misc_routes::handle_subdomain_refresh(),
        "/cli/usage/subscriptions" => crate::subscription_usage::handle_get(),
        "/cli/usage/subscriptions/refresh" => crate::subscription_usage::handle_refresh_route(if flag("wait") { "wait=1" } else { "" }),
        // `misc_routes` / `mail_routes` reads, the same handler the
        // catch-all runs for a login: companion/projects, hooks/status,
        // mail/oauth-config, projects/list, tunnel/subdomains.
        p => crate::cli::dispatch(p, params),
    };
    match route.view {
        View::Shared => r,
        View::Reachable => reachable(&principal.workspace_uuid, r),
        View::OwnProcess => own_process(&principal.workspace_uuid, r),
    }
}

/// [`View::Reachable`]: keep the rows (a top-level array, or `projects`)
/// whose `id` is `ws` or a workspace connected to it. An answer that isn't
/// a 200 passes as it is; one with no rows to keep is an error, never the
/// whole list.
pub(crate) fn reachable(ws: &str, r: CliResponse) -> CliResponse {
    if !r.status.starts_with("200") {
        return r;
    }
    let Ok(mut v) = serde_json::from_str::<Value>(&r.body) else {
        return CliResponse::internal_error("the workspace list was not JSON");
    };
    let ws = ws.trim();
    let rows = if v.is_array() { v.as_array_mut() } else { v.get_mut("projects").and_then(Value::as_array_mut) };
    let Some(rows) = rows else {
        return CliResponse::internal_error("the workspace list had no rows");
    };
    rows.retain(|row| {
        row.get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| !ws.is_empty() && (id == ws || k2_core::connections::are_local_peers(ws, id)))
    });
    CliResponse::ok_json(v.to_string())
}

/// [`View::OwnProcess`]: a whois answer stands only when the process is
/// the passport's own workspace's agent; any other (another workspace's,
/// no agent's, or identity unavailable) is `own_workspace_only` and says
/// nothing about it.
pub(crate) fn own_process(ws: &str, r: CliResponse) -> CliResponse {
    if !r.status.starts_with("200") {
        return r;
    }
    let mine = serde_json::from_str::<Value>(&r.body)
        .ok()
        .and_then(|v| v.get("workspaceId").and_then(Value::as_str).map(str::to_string))
        .is_some_and(|id| !ws.trim().is_empty() && id == ws.trim());
    if mine {
        r
    } else {
        own_only("an agent asks about its own workspace's processes only; this one isn't one of them (a person asks about any)")
    }
}

fn own_only(hint: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": { "code": "own_workspace_only", "hint": hint } }).to_string(),
    }
}

#[cfg(test)]
#[path = "agent_allow_tests.rs"]
mod tests;
