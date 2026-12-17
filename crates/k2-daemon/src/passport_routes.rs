//! The routes an agent's session passport may use outside the cell socket,
//! scoped to its own workspace.
//!
//! An agent in a session carries its passport (`<sid>.<secret>`). These are
//! the `/cli/*` routes agents are meant to use (their help, skills and
//! templates tell them to) that only the owner token or a person's login
//! reached over TCP before. Every other route keeps refusing a passport.
//!
//! How a passport is admitted over TCP, as `k2 workspace profile` was
//! (`workspace_profile_route`) and as the cell socket stamps one:
//! - the dispatcher's first arm takes a live passport on one of [`ROUTES`]
//!   ([`tcp_passport`]: `session_token::validate_hook`, a live session on
//!   this computer only), so no route's owner-token arm sees it; every other
//!   credential misses that arm and meets the route's arm as before;
//! - never through the tunnel: a request that came in through it misses
//!   the arm whatever it carries (as a chat pass is never minted there), so
//!   a passport there meets the route's own arm, which refuses it;
//! - [`serve_tcp`] strips any identity keys the request sent, keeps its own
//!   `project=` claim (`caller_workspace::keep_client_project`) and stamps
//!   the passport (`caller_workspace::stamp_principal`): `project`,
//!   `project_path`, `project_id` and `from` are the passport's;
//! - before the handler runs, [`refusal`] applies the route's [`Scope`] to
//!   the stamped params (in `cli::dispatch`); after it, [`narrow`] trims a
//!   list to what the passport may see.
//!
//! Tickets (D1b): the same first arm ([`takes`]) admits a live passport on
//! [`TICKET_WRITES`] (`k2 tickets ask|comment|resolve|assign`, JSON bodies)
//! and hands the body to [`ticket_write`]: the agent's own workspace and
//! own tickets only, its identity stamped into the body. `GET
//! /cli/tickets/settings` answers a passport with `canEdit: false`; the
//! POST stays the owner's. The tunnel and the owner token miss that arm as
//! they miss the one for [`ROUTES`].
//!
//! The cell socket is unchanged: these routes are not agent verbs
//! (`session_token::is_agent_verb`), except the profile, which already was.
//! The CLI sends them over TCP.
//!
//! Naming another workspace never retargets a request: it is refused
//! (`own_workspace_only`), or, where the route names a workspace to look up,
//! the name must name exactly one workspace, its own or a connected one;
//! anything else is a plain not-found that lists no candidates.

use std::collections::HashMap;

use tokio::net::TcpStream;

use crate::caller_workspace::{CLIENT_PROJECT_KEY, PRINCIPAL_BOUND_KEY};
use crate::cli_response::CliResponse;
use crate::routes::http;
use crate::session_token::HookPrincipal;
use crate::workspace_msg::{resolve_workspace_detailed, WorkspaceResolve};

/// How a route is kept to the passport's workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The handler reads `project=` / `project_path=`. The stamp sets both
    /// to the passport's workspace; a claim naming any other is refused.
    Own,
    /// The handler looks up the workspace named by `q=`: it runs only when
    /// `q` names exactly one workspace, the passport's own or a connected
    /// one; anything else is a plain not-found ([`one_reachable_workspace`]).
    Named,
    /// A read with no workspace in it (release notes, the glossary, the
    /// preset and focus-group lists, the context catalog, the settings copy
    /// a Member login reads).
    Shared,
    /// `/cli/agent/list`: every workspace's row, narrowed to the passport's
    /// own and its connected workspaces ([`narrow`]).
    AgentList,
    /// [`Scope::Own`], and never the map of every workspace's wiki
    /// (`wiki_routes::is_fleet_scope`).
    WikiIndex,
    /// [`Scope::Own`], and never a note of another workspace or a node of
    /// the map of every workspace (the ids an App pass is refused too).
    WikiNote,
    /// A ticket by id: only one filed in the passport's own workspace.
    /// Any other answers as an unknown id does.
    Ticket,
}

/// One admitted route. `names` are params that name something inside the
/// workspace's own folders (an agent, a work item, a skill): a passport
/// must send a plain name there, never a path.
pub(crate) struct Route {
    pub path: &'static str,
    pub scope: Scope,
    pub names: &'static [&'static str],
}

const fn route(path: &'static str, scope: Scope) -> Route {
    Route { path, scope, names: &[] }
}

const fn named(path: &'static str, scope: Scope, names: &'static [&'static str]) -> Route {
    Route { path, scope, names }
}

/// Every route this module admits a passport on, sorted by path.
pub(crate) const ROUTES: &[Route] = &[
    // `k2 agent complete` (sub-agent template). Its agent is the
    // passport's own name ([`actor_is_the_passport`]).
    named("/cli/agent/complete", Scope::Own, &["file"]),
    // `k2 agent conf|get|set|retire|restart` and `k2 agent hire` read it first.
    route("/cli/agent/conf", Scope::Named),
    route("/cli/agent/list", Scope::AgentList),
    // `k2 skills remove|list|profile`: the workspace's own skills (its own
    // agent folder is never removed, [`own_agent_folder`]). `agents/create`
    // is `own_workspace_routes`'s (2026-12-04, audit 2b-7).
    named("/cli/agents/delete", Scope::Own, &["name"]),
    route("/cli/agents/list", Scope::Own),
    named("/cli/agents/profile", Scope::Own, &["agent"]),
    // `k2 commit [--merge]` (manager skill); both are a person's
    // ([`needs_person`]): the commit starts the person's default agent
    // preset with the agent's message as its prompt.
    route("/cli/commit", Scope::Own),
    route("/cli/commit-merge", Scope::Own),
    // `k2 agent context list|show|catalog`.
    route("/cli/context/catalog", Scope::Shared),
    route("/cli/context/layers", Scope::Own),
    route("/cli/context/show", Scope::Own),
    // `k2 done` (wakeup templates).
    // Its actor is the passport's own name ([`actor_is_the_passport`]).
    route("/cli/done", Scope::Own),
    // `k2 activity`.
    route("/cli/feed", Scope::Own),
    // `k2 tickets list|show`.
    route("/cli/feedback/list", Scope::Own),
    route("/cli/feedback/show", Scope::Ticket),
    route("/cli/focus-groups/list", Scope::Shared),
    route("/cli/glossary", Scope::Shared),
    route("/cli/glossary/get", Scope::Shared),
    route("/cli/glossary/list", Scope::Shared),
    route("/cli/onboarding/scan", Scope::Own),
    route("/cli/presets/list", Scope::Shared),
    // `k2 review approve|reject|feedback` and `k2 reviews` (manager skill);
    // approving its own branch is a person's ([`needs_person`]).
    named("/cli/review/approve", Scope::Own, &["agent"]),
    named("/cli/review/feedback", Scope::Own, &["agent"]),
    named("/cli/review/reject", Scope::Own, &["agent"]),
    route("/cli/reviews", Scope::Own),
    route("/cli/settings", Scope::Own),
    // `k2 fed status`, `k2 api status`: the copy a Member login reads
    // (credentials taken out); the full one stays the owner token's.
    route("/cli/settings/get", Scope::Shared),
    route("/cli/skills/regenerate", Scope::Own),
    route("/cli/whats_new", Scope::Shared),
    // `k2 wiki index|note|status`.
    route("/cli/wiki/index", Scope::WikiIndex),
    route("/cli/wiki/location", Scope::Own),
    route("/cli/wiki/note", Scope::WikiNote),
    route("/cli/wiki/status", Scope::Own),
    // `k2 workspace profile` (0.46.16; its handler also refuses another
    // workspace: `workspace_profile_route::other_workspace_refusal`).
    route("/cli/workspace/agent-display-name", Scope::Own),
    // Name resolution for `k2 msg`, `k2 workspace …` and friends.
    route("/cli/workspace/resolve", Scope::Named),
    route("/cli/workspace/resume-chat-args", Scope::Own),
];

/// The admitted route for `path`, if any.
pub(crate) fn lookup(path: &str) -> Option<&'static Route> {
    ROUTES.iter().find(|r| r.path == path)
}

/// Whether a passport may use `path` under this module's rules.
pub fn is_route(path: &str) -> bool {
    lookup(path).is_some()
}

/// The passport presented for `path` over TCP, when `path` is one of
/// [`ROUTES`] and the credential is a live passport of a session on this
/// computer ([`local_session`]). `None` for the owner token, a login, an App
/// pass, an API cell's or a sandboxed agent's passport or anything else:
/// those keep the route's existing arm, unchanged.
pub(crate) fn tcp_passport(
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> Option<crate::session_token::ValidatedHook> {
    if !is_route(path) {
        return None;
    }
    local_passport(query, bearer, owner_token)
}

/// The credential a request presents (Bearer, else `token=`) when it is a
/// live passport of a session on this computer ([`local_session`]). The
/// one check every passport arm over TCP makes: [`ROUTES`], the ticket
/// writes and the ticket rules ([`takes`]). `None` for every other
/// credential.
pub(crate) fn local_passport(query: &str, bearer: Option<&str>, owner_token: &str) -> Option<crate::session_token::ValidatedHook> {
    // The owner token and a login keep their arm without a look at the
    // passport store, as `token_or_scoped_hook_auth` does.
    if http::token_ok(query, owner_token) {
        return None;
    }
    let presented = bearer
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| http::extract_token(query))
        .unwrap_or("");
    // A passport is `<sid>.<secret>`; nothing else is looked up.
    if !presented.split_once('.').is_some_and(|(sid, secret)| !sid.is_empty() && !secret.is_empty()) {
        return None;
    }
    crate::session_token::validate_hook(presented).filter(|v| local_session(&v.session_id, &v.principal))
}

/// A passport of a live session on this computer: its session is in the
/// session map now, isn't sandboxed (microVM), isn't an API cell or a
/// remote-session grant shell, and the passport isn't a `k2 job` run's. A
/// passport K2 can't place that way is refused, never assumed local.
pub(crate) fn local_session(session_id: &str, principal: &HookPrincipal) -> bool {
    let live = crate::v2_session_map::snapshot().into_iter().find(|(_, s)| s.session_id.to_string() == session_id);
    live.is_some_and(|(key, s)| {
        local_entry(&key, matches!(s.sandbox, k2_core::terminal::SandboxSpec::Microvm), &principal.agent_address)
    })
}

/// [`local_session`] for a live session's map key, its sandbox and the
/// passport's address (pure: tests).
fn local_entry(key: &str, sandboxed: bool, agent_address: &str) -> bool {
    use k2_core::workspace_session_handles::{is_api_agent_name, is_remote_shell_agent_name};
    !sandboxed
        && !is_api_agent_name(key)
        && !is_remote_shell_agent_name(key)
        && !agent_address.starts_with("api-")
        && !agent_address.starts_with("job:")
}

/// Whether the TCP dispatcher's first arm takes this request: a live
/// passport ([`local_passport`]) on one of [`ROUTES`] ([`tcp_passport`]),
/// on a ticket write (POST, [`TICKET_WRITES`]) or reading the ticket rules
/// (GET `/cli/tickets/settings`). Every other request keeps its route's arm.
pub(crate) fn takes(path: &str, is_post: bool, query: &str, bearer: Option<&str>, owner_token: &str) -> bool {
    let tickets = if is_post { is_ticket_write(path) } else { path == crate::ticket_settings_routes::PATH };
    if tickets || crate::own_workspace_routes::takes_passport(path) {
        return local_passport(query, bearer, owner_token).is_some();
    }
    tcp_passport(path, query, bearer, owner_token).is_some()
}

/// The TCP dispatcher's first arm, for a request [`takes`] admits (no
/// route's owner-token arm sees it): stamp the passport and run the same
/// dispatch the cell socket runs, or the tickets one ([`serve_tickets`]).
/// A passport revoked since the arm was chosen gets the plain 403.
/// `false` when the connection must close (a refused oversized body).
pub(crate) async fn serve_tcp(
    stream: &mut TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    if crate::own_workspace_routes::takes_passport(path) {
        return serve_own_workspace(stream, buf, is_post, path, query, bearer, owner_token).await;
    }
    if !is_route(path) {
        return serve_tickets(stream, buf, is_post, path, query, bearer, owner_token).await;
    }
    let mut params = http::read_request_params(stream, buf, is_post, path, query).await;
    let Some(principal) = tcp_passport(path, query, bearer, owner_token).map(|v| v.principal) else {
        let r = CliResponse::forbidden();
        http::send_response(stream, r.status, r.content_type, &r.body).await;
        return true;
    };
    // Identity keys are the server's, never the request's.
    crate::caller_workspace::strip_request_stamps(&mut params);
    crate::caller_workspace::keep_client_project(&mut params);
    crate::caller_workspace::stamp_principal(&mut params, &principal);
    if path == "/cli/feedback/show" {
        pin_own_ticket(&mut params, &principal.workspace_uuid);
    }
    // The workspace scope first (`cli::dispatch` applies it again), then the
    // steps a person makes, then the actor.
    let refused = refusal(path, &params)
        .or_else(|| needs_person(path, &params, &principal))
        .or_else(|| actor_is_the_passport(path, &mut params, &principal));
    if let Some(r) = refused {
        http::send_response(stream, r.status, r.content_type, &r.body).await;
        return true;
    }
    let path = path.to_string();
    let r = crate::rt::blocking(|| {
        let r = crate::caller_workspace::with_request_principal(Some(principal.clone()), || crate::cli::dispatch(&path, &params));
        if r.status.starts_with("200") {
            record_reviewer(&path, &params, &principal);
        }
        r
    });
    http::send_response(stream, r.status, r.content_type, &r.body).await;
    true
}

/// From [`serve_tcp`]: an agent's own-workspace route
/// ([`crate::own_workspace_routes`]). The query and a form body are its
/// params, a JSON body stays the body; the identity keys are the server's
/// (what the request named is kept, so another workspace is refused).
async fn serve_own_workspace(
    stream: &mut TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    let body = if is_post {
        http::read_post_body(stream, buf).await
    } else {
        let _ = http::read_request_params(stream, buf, false, path, query).await;
        Vec::new()
    };
    let Some(v) = local_passport(query, bearer, owner_token) else {
        let r = CliResponse::forbidden();
        http::send_response(stream, r.status, r.content_type, &r.body).await;
        return true;
    };
    let mut params = http::parse_params(path, query);
    let text = String::from_utf8_lossy(&body);
    let t = text.trim_start();
    if is_post && !t.is_empty() && !t.starts_with('{') && !t.starts_with('[') {
        params.extend(http::parse_form_body(&body));
    }
    params.remove("token");
    crate::caller_workspace::strip_request_stamps(&mut params);
    crate::caller_workspace::keep_client_project(&mut params);
    crate::own_workspace_routes::keep_claims(&mut params);
    params.insert(crate::caller_workspace::CELL_SESSION_KEY.to_string(), v.session_id.clone());
    crate::caller_workspace::stamp_principal(&mut params, &v.principal);
    let path = path.to_string();
    let r = crate::rt::blocking(move || {
        crate::caller_workspace::with_request_session(&v.session_id, || crate::own_workspace_routes::serve(&path, is_post, &params, &body, &v.principal))
    });
    http::send_response(stream, r.status, r.content_type, &r.body).await;
    true
}

/// D1b, from [`serve_tcp`]: a ticket write ([`ticket_write`], JSON body;
/// `create` is capped as on the owner's arm, and an oversized body is
/// refused with 413 and the connection closed), or the ticket rules with
/// `canEdit: false` (the POST stays the owner's).
async fn serve_tickets(
    stream: &mut TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    let body = if !is_post {
        let _ = http::read_request_params(stream, buf, false, path, query).await;
        Vec::new()
    } else if path == "/cli/feedback/create" {
        match http::read_post_body_capped(stream, buf, k2_core::feedback_brief::MAX_CREATE_BODY_BYTES).await {
            Ok(b) => b,
            Err(refused) => {
                let r = crate::feedback_routes::create_body_too_large(refused.declared);
                http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
                return false;
            }
        }
    } else {
        http::read_post_body(stream, buf).await
    };
    let r = match local_passport(query, bearer, owner_token) {
        None => CliResponse::forbidden(),
        Some(_) if !is_post => crate::rt::blocking(|| crate::ticket_settings_routes::handle_get(false)),
        Some(v) => crate::rt::blocking(|| {
            crate::caller_workspace::with_request_principal(Some(v.principal.clone()), || {
                ticket_write(path, &body, &v.session_id, &v.principal)
            })
        }),
    };
    http::send_response(stream, r.status, r.content_type, &r.body).await;
    true
}

/// The refusal code of a merge a person makes for the agent; the
/// `git.review-approve` and `git.commit-merge` cards teach it.
pub(crate) const MERGE_NEEDS_PERSON: &str = "merge_needs_person";

/// The refusal code of a plain `k2 commit` a person makes for the agent;
/// the `git.commit` card teaches it.
pub(crate) const COMMIT_NEEDS_PERSON: &str = "commit_needs_person";

/// The steps a person makes for the agent:
/// - a plain `k2 commit`: the desktop starts the person's default agent
///   preset with the message the agent chose as its prompt, a path around
///   the hire switch and the passport's scope (`403 commit_needs_person`);
/// - `k2 commit --merge` always (who wrote what it merges can't be told);
/// - `k2 review approve` of a branch whose author is the passport itself,
///   or can't be told ([`own_branch`]). Approving another agent of the
///   same workspace stays the agent's.
///
/// A merge is `Some(403 merge_needs_person)`, naming the branch. Each
/// refusal is taught by its permission card, which a person allows.
fn needs_person(path: &str, params: &HashMap<String, String>, principal: &HookPrincipal) -> Option<CliResponse> {
    // A fenced agent's commit is its own, in its own terminal: K2 doesn't
    // gather the commit context or start the commit for it, and a person
    // can't allow it on a card.
    if matches!(path, "/cli/commit" | "/cli/commit-merge") && crate::agent_isolation::is_fenced(&principal.workspace_uuid) {
        return Some(crate::agent_isolation::fenced_git_response("the commit context"));
    }
    let error = match path {
        "/cli/commit" => serde_json::json!({
            "code": COMMIT_NEEDS_PERSON,
            "hint": concat!(k2_core::cli_name!(), " commit starts a person's agent preset to make the commit; a person allows it"),
        }),
        "/cli/commit-merge" => serde_json::json!({
            "code": MERGE_NEEDS_PERSON,
            "hint": "an agent commits; merging its work is a person's step",
        }),
        "/cli/review/approve" if own_branch(params, principal) => serde_json::json!({
            "code": MERGE_NEEDS_PERSON,
            "hint": "an agent approves another agent's branch, never its own (or one whose author can't be told); a person approves this one",
            "agent": params.get("agent").map(|s| s.trim()).unwrap_or(""),
            "branch": params.get("branch").map(|s| s.trim()).unwrap_or(""),
        }),
        _ => return None,
    };
    Some(CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": error }).to_string(),
    })
}

/// Whether `branch=` is the passport's own work, or its author can't be
/// told. An agent's review branch is `agent/<author>/<task>`; it is another
/// agent's only when that author is a skill of this workspace, isn't one of
/// the passport's own names (its address, its workspace's handle), matches
/// `agent=` when the request names one, the workspace folder is its repo's
/// root (not a folder inside a repo above it), and the branch is checked
/// out in one of the repo's worktrees (that agent's worktree branch).
fn own_branch(params: &HashMap<String, String>, principal: &HookPrincipal) -> bool {
    let branch = params.get("branch").map(|s| s.trim()).unwrap_or("");
    let Some(author) = branch.strip_prefix("agent/").and_then(|rest| rest.split_once('/')).map(|(a, _)| a).filter(|a| !a.is_empty()) else {
        return true;
    };
    if params.get("agent").map(|s| s.trim()).is_some_and(|a| !a.is_empty() && a != author) {
        return true;
    }
    let mine = [principal.agent_address.as_str(), params.get("from").map(String::as_str).unwrap_or("")];
    if mine.iter().any(|n| !n.trim().is_empty() && n.trim().eq_ignore_ascii_case(author)) {
        return true;
    }
    let Some(project) = params.get("project").filter(|p| !p.is_empty()) else {
        return true;
    };
    let skill = k2_core::workspace::agent::list(project.clone()).is_ok_and(|l| l.iter().any(|a| a.name == author));
    if !skill {
        return true;
    }
    // The workspace's own repo, never one above it (the merge opens the repo
    // by walking up from the workspace folder).
    if !std::path::Path::new(project).join(".git").exists() {
        return true;
    }
    // That agent's own worktree branch, not any branch of the repo.
    !k2_core::git::list_worktrees(project).iter().any(|w| !w.is_main && w.branch == branch)
}

/// Every record an agent writes about itself names the passport, never a
/// name the request gives: `k2 done` (its actor) and `k2 agent complete`
/// (whose work item moves to done). `agent=` absent takes the passport's
/// name, the same name passes, any other is refused (`not_this_agent`),
/// never replaced. `agent complete` reads that name as a folder, so a
/// passport whose name isn't a plain agent name is refused there.
fn actor_is_the_passport(path: &str, params: &mut HashMap<String, String>, principal: &HookPrincipal) -> Option<CliResponse> {
    let what = match path {
        "/cli/done" => "done",
        "/cli/agent/complete" => "agent complete",
        _ => return None,
    };
    let me = principal.agent_address.trim();
    match params.get("agent").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(named) if named != me => Some(not_this_agent(me, what, None)),
        _ if path == "/cli/agent/complete" && !is_agent_name(me) => {
            Some(own_only("this session's name is not an agent's work folder; a person completes this item"))
        }
        _ => {
            params.insert("agent".to_string(), me.to_string());
            None
        }
    }
}

/// The refusal when a request names an agent other than the passport's own
/// (`403 not_this_agent`), naming the session's agent: `agent=` on `done` and
/// `agent complete`, and a ticket body's identity fields ([`ticket_names_other`],
/// which says which `field` differed).
fn not_this_agent(me: &str, what: &str, field: Option<&str>) -> CliResponse {
    let mut error = serde_json::json!({
        "code": "not_this_agent",
        "hint": format!("this session is '{me}'; {what} records the session's own agent: send that name or none"),
        "agent": me,
    });
    if let Some(field) = field {
        error["field"] = serde_json::json!(field);
    }
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": error }).to_string(),
    }
}

/// Who a review's feedback file names (`assigned_by:`, written by reject
/// and feedback): while a passport's request runs, the passport's own name,
/// the reviewer [`record_reviewer`] puts on the feed, so the file and the
/// log agree; else (the owner, a login) `reviewer`, as before.
pub(crate) fn review_assigned_by() -> String {
    let me = crate::caller_workspace::request_principal().map(|p| p.agent_address.trim().to_string());
    k2_core::workspace::reviews::assigned_by_line(me.as_deref().unwrap_or(""))
}

/// A review the passport made (approve of another agent's branch, reject,
/// feedback) goes on its workspace's activity feed with the passport as
/// the reviewer; `agent=` there names whose work it reviewed. Its feedback
/// file names the same reviewer ([`review_assigned_by`]).
fn record_reviewer(path: &str, params: &HashMap<String, String>, principal: &HookPrincipal) {
    let (event, verb) = match path {
        "/cli/review/approve" => ("review.approved", "approved"),
        "/cli/review/reject" => ("review.rejected", "rejected"),
        "/cli/review/feedback" => ("review.changes-requested", "asked for changes on"),
        _ => return,
    };
    let me = principal.agent_address.trim();
    let whose = params.get("agent").map(|s| s.trim()).unwrap_or("");
    let branch = params.get("branch").map(|s| s.trim()).filter(|s| !s.is_empty());
    let summary = match branch {
        Some(b) => format!("{me} {verb} {whose}'s branch {b}"),
        None => format!("{me} {verb} {whose}'s work"),
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::log_activity(&conn, &principal.workspace_uuid, Some(me), event, Some(me), Some(whose), None, Some(&summary));
}

/// The passport's workspace (`projects.id`) when `params` were stamped from
/// a passport, else `None` (the owner, a login: nothing to refuse).
fn stamped_workspace(params: &HashMap<String, String>) -> Option<&str> {
    if params.get(PRINCIPAL_BOUND_KEY).map(String::as_str) != Some("1") {
        return None;
    }
    Some(params.get("project_id").map(|s| s.trim()).unwrap_or(""))
}

/// Before the handler: `Some(answer)` when a stamped passport request on
/// one of [`ROUTES`] reaches outside its workspace. `None` lets it run (and
/// always for the owner and logins).
pub(crate) fn refusal(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    let route = lookup(path)?;
    let ws = stamped_workspace(params)?;
    if ws.is_empty() {
        return Some(own_only("this session's workspace is not known"));
    }
    for key in route.names {
        let v = params.get(*key).map(String::as_str).unwrap_or("");
        let ok = if *key == "file" { is_plain_name(v) && !matches!(v, "" | "." | "..") } else { is_agent_name(v) };
        if !ok {
            return Some(own_only(&format!("'{key}' must be a name inside this workspace (letters, digits, - and _), not a path")));
        }
    }
    if let Some(r) = own_agent_folder(path, params) {
        return Some(r);
    }
    match route.scope {
        Scope::Shared | Scope::AgentList => None,
        Scope::Own => other_workspace(params),
        Scope::WikiIndex => {
            let scope = params.get("scope").map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default();
            if crate::wiki_routes::is_fleet_scope(&scope) {
                return Some(own_only("an agent reads its own workspace's wiki; the map of every workspace is a person's"));
            }
            other_workspace(params)
        }
        Scope::WikiNote => {
            let id = params.get("id").map(String::as_str).unwrap_or("");
            if crate::wiki_routes::wiki_id_outside_workspace(id) {
                return Some(own_only("an agent reads its own workspace's wiki notes"));
            }
            other_workspace(params)
        }
        Scope::Ticket => ticket_outside(params, ws),
        Scope::Named => {
            let q = params.get("q").map(|s| s.trim()).unwrap_or("");
            if q.is_empty() {
                return None;
            }
            if one_reachable_workspace(ws, q) {
                None
            } else {
                Some(not_found())
            }
        }
    }
}

/// Whether `q` names exactly one workspace, and that one is the passport's
/// own or one it is connected to. Anything else (a miss, a retired handle,
/// a name more than one workspace answers to, a workspace it isn't
/// connected to) is not, so the passport learns nothing about it.
fn one_reachable_workspace(ws: &str, q: &str) -> bool {
    // `sales/reviewer` is a sidecar address: the workspace is `sales`.
    let token = k2_core::workspace_session_handles::split_workspace_handle(q).map(|(w, _)| w).unwrap_or(q);
    let WorkspaceResolve::Found(path) = resolve_workspace_detailed(token) else {
        return false;
    };
    let id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
    };
    // 0.47.1: and an agent it hired while "Let this agent hire agents" is
    // on (its hire covers placing it: `k2 focus-group add <g> <it>` reads
    // its conf first; `hire_placement`).
    id.is_some_and(|id| id == ws || k2_core::connections::are_local_peers(ws, &id) || crate::hire_placement::own_hire(ws, &id).is_some())
}

/// The not-found a passport gets for a name it can't reach: no candidates,
/// no "did you mean", not even the name it sent.
fn not_found() -> CliResponse {
    CliResponse {
        status: "404 Not Found",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "not_found", "hint": "no workspace by that name that this session can reach" },
        })
        .to_string(),
    }
}

/// After the handler: trim an answer to what the passport may see. Only
/// [`Scope::AgentList`] has anything to trim; everything else passes as is.
pub(crate) fn narrow(path: &str, params: &HashMap<String, String>, resp: CliResponse) -> CliResponse {
    let Some(route) = lookup(path) else { return resp };
    if route.scope != Scope::AgentList {
        return resp;
    }
    let Some(ws) = stamped_workspace(params) else { return resp };
    if !resp.status.starts_with("200") {
        return resp;
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&resp.body) else {
        return CliResponse::internal_error("the agent list was not JSON");
    };
    let Some(agents) = v.get_mut("agents").and_then(|a| a.as_array_mut()) else {
        return CliResponse::internal_error("the agent list had no agents");
    };
    agents.retain(|a| {
        a.get("id")
            .and_then(|id| id.as_str())
            .is_some_and(|id| !ws.is_empty() && (id == ws || k2_core::connections::are_local_peers(ws, id)))
    });
    CliResponse::ok_json(v.to_string())
}

/// A stamped passport whose own `project=` claim (kept under
/// [`CLIENT_PROJECT_KEY`]) names a workspace other than its own: refused.
/// No claim, or a claim naming its own workspace: `None`.
/// The same rule as `workspace_profile_route::other_workspace_refusal`.
fn other_workspace(params: &HashMap<String, String>) -> Option<CliResponse> {
    let hint = "an agent works in its own workspace only; a person can do this for another";
    let found = |token: &str| match resolve_workspace_detailed(token) {
        WorkspaceResolve::Found(path) => Some(path),
        _ => None,
    };
    let Some(own) = params.get("project").map(|s| s.trim()).filter(|s| !s.is_empty()).and_then(found) else {
        return Some(own_only(hint));
    };
    match params.get(CLIENT_PROJECT_KEY).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => None,
        Some(claim) if found(claim).as_deref() == Some(own.as_str()) => None,
        Some(_) => Some(own_only(hint)),
    }
}

/// `GET /cli/feedback/show`: when `id` names exactly one ticket, filed in
/// the passport's own workspace, hand the handler that ticket's full id, so
/// it never resolves the prefix again (and can't list another workspace's
/// ids as candidates). Anything else stays as sent and [`ticket_outside`]
/// refuses it.
fn pin_own_ticket(params: &mut HashMap<String, String>, workspace_id: &str) {
    let id = params.get("id").map(|s| s.trim()).unwrap_or("");
    if let Ok(full) = own_ticket(id, workspace_id) {
        params.insert("id".to_string(), full);
    }
}

/// `GET /cli/feedback/show`: `Some(not found)` unless `id` names one ticket
/// filed in `workspace_id`. Another workspace's ticket, or a prefix that
/// isn't one of its own, answers exactly as an unknown id does. A missing id
/// is the handler's.
fn ticket_outside(params: &HashMap<String, String>, workspace_id: &str) -> Option<CliResponse> {
    let id = params.get("id").map(String::as_str).unwrap_or("");
    if id.is_empty() {
        return None;
    }
    own_ticket(id, workspace_id).err()
}

/// The full id of the ticket `id` (an id or a unique prefix) names, when it
/// was filed in `workspace_id`. Anything else, another workspace's ticket
/// included, is the answer an unknown id gets.
///
/// A ticket's workspace is its creator: an agent files in its own
/// workspace only (a passport's `create` is stamped there), and a person's
/// words on it are delivered to that workspace's agent. The assignees are
/// people (server user names), never an agent, so no ticket is "assigned
/// to" a passport by any other field.
fn own_ticket(id: &str, workspace_id: &str) -> Result<String, CliResponse> {
    use k2_core::feedback::{get_item, resolve_id_prefix, PrefixError};
    resolve_id_prefix(id)
        .ok()
        .filter(|full| get_item(full).is_some_and(|i| !workspace_id.is_empty() && i.project_id == workspace_id))
        .ok_or_else(|| crate::feedback_routes::prefix_error_response(id, PrefixError::NotFound))
}

/// The ticket writes a passport may make over TCP (`k2 tickets ask`,
/// `comment`, `resolve`, `assign`), as the agent and in its own workspace.
/// Their bodies are JSON, so [`serve_tcp`] hands them to [`ticket_write`],
/// not to `cli::dispatch`. `answer` (a person's), the host-wide list, the
/// badge count and the files door keep refusing a passport.
pub(crate) const TICKET_WRITES: &[&str] =
    &["/cli/feedback/assign", "/cli/feedback/comment", "/cli/feedback/create", "/cli/feedback/resolve"];

/// Whether `path` is one of [`TICKET_WRITES`].
pub fn is_ticket_write(path: &str) -> bool {
    TICKET_WRITES.contains(&path)
}

/// A ticket write from a live passport ([`local_passport`]), as that agent:
/// - `create`: filed in its own workspace (a `project` naming another is
///   refused, `own_workspace_only`), under its own name and session; the
///   ticket rules apply as on every agent ticket;
/// - `comment`: on its own ticket ([`own_ticket`]), always the agent's own
///   words (never a person's answer or option pick, whatever the body says);
/// - `resolve`: its own ticket, to `resolved` or `answered` with the agreed
///   outcome under its own name; dismissing, planning or reopening are a
///   person's steps (`person_only`);
/// - `assign`: its own ticket, as a Connect login may on any ticket.
///
/// Another workspace's ticket answers as an unknown id does. The body's
/// identity fields (`agentName`, `sessionId`, `author`) are the passport's:
/// the same value or none is stamped, another is refused (`not_this_agent`,
/// [`ticket_names_other`]). An `optionPick` never makes a comment a person's.
pub(crate) fn ticket_write(path: &str, body: &[u8], session_id: &str, principal: &HookPrincipal) -> CliResponse {
    use crate::feedback_routes::usage_error;
    if !is_ticket_write(path) {
        return CliResponse::forbidden();
    }
    let mut v = match serde_json::from_slice::<serde_json::Value>(body) {
        Ok(v @ serde_json::Value::Object(_)) => v,
        Ok(_) => return usage_error("invalid JSON body: expected an object"),
        Err(e) => return usage_error(format!("invalid JSON body: {e}")),
    };
    // Stamp the passport the way every passport arm does: `project`,
    // `project_id` and `from` are the server's. The validated session id
    // names a sidecar by its own handle (`ws/handle`) in `from`.
    let mut params = HashMap::new();
    if let Some(claim) = v.get("project").and_then(|p| p.as_str()).map(str::trim).filter(|p| !p.is_empty()) {
        params.insert("project".to_string(), claim.to_string());
    }
    params.insert(crate::caller_workspace::CELL_SESSION_KEY.to_string(), session_id.to_string());
    crate::caller_workspace::keep_client_project(&mut params);
    crate::caller_workspace::stamp_principal(&mut params, principal);
    let ws = params.get("project_id").map(|s| s.trim().to_string()).unwrap_or_default();
    let agent = params.get("from").cloned().unwrap_or_default();
    if ws.is_empty() || agent.trim().is_empty() {
        return own_only("this session's workspace is not known");
    }
    if path == "/cli/feedback/create" {
        if let Some(refused) = other_workspace(&params) {
            return refused;
        }
        let own_path = params.get("project").cloned().unwrap_or_default();
        v["project"] = serde_json::json!(own_path);
    } else {
        let id = v.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
        if !id.is_empty() {
            match own_ticket(&id, &ws) {
                Ok(full) => v["id"] = serde_json::json!(full),
                Err(not_found) => return not_found,
            }
        }
        if path == "/cli/feedback/resolve" {
            let status = v.get("status").and_then(|s| s.as_str()).unwrap_or("resolved");
            if !matches!(status, "resolved" | "answered") {
                return person_only(&format!(
                    "an agent resolves its own ticket ({} tickets resolve <id>) or settles it \
                     (--answered \"<outcome>\"); dismissing, planning or reopening a ticket is a person's step",
                    k2_core::cli_name!()
                ));
            }
        }
    }
    if let Some(refused) = ticket_names_other(path, &v, agent.trim(), session_id) {
        return refused;
    }
    if path == "/cli/feedback/create" {
        v["agentName"] = serde_json::json!(agent);
        v["sessionId"] = serde_json::json!(session_id);
    } else if path == "/cli/feedback/resolve" {
        v["author"] = serde_json::json!(agent);
    }
    dispatch_post_as_agent(path, v.to_string().as_bytes(), &agent)
}

/// A ticket body's identity fields are the passport's, as `agent=` is on
/// `done` and `agent complete`: `agentName` and `sessionId` on `ask`,
/// `author` on `comment` and `resolve`. One that names another agent or
/// session (a non-empty string that differs once trimmed, or any value that
/// isn't a string) is refused (`not_this_agent`), never replaced. The same
/// name, or none, is stamped by [`ticket_write`].
fn ticket_names_other(path: &str, v: &serde_json::Value, me: &str, session_id: &str) -> Option<CliResponse> {
    let (what, fields) = match path {
        "/cli/feedback/create" => ("tickets ask", vec![("agentName", me), ("sessionId", session_id)]),
        "/cli/feedback/comment" => ("tickets comment", vec![("author", me)]),
        "/cli/feedback/resolve" => ("tickets resolve", vec![("author", me)]),
        _ => return None,
    };
    let differs = |key: &str, mine: &str| match v.get(key) {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::String(s)) => !s.trim().is_empty() && s.trim() != mine.trim(),
        Some(_) => true,
    };
    fields.into_iter().find(|&(key, mine)| differs(key, mine)).map(|(key, _)| not_this_agent(me, what, Some(key)))
}

/// The handler for a ticket write [`ticket_write`] checked and stamped.
/// `agent` is the stamped name: a comment is always stored as the agent's
/// own words (no option pick, no answer, no delivery back to itself), and a
/// create meets the ticket rules as on the owner token's door.
fn dispatch_post_as_agent(path: &str, body: &[u8], agent: &str) -> CliResponse {
    use crate::feedback_routes as fb;
    match path {
        "/cli/feedback/create" => fb::handle_create_gated(body, None, fb::CreateDoor::Owner),
        "/cli/feedback/comment" => fb::handle_comment_gated(body, agent, None, Some(agent)),
        "/cli/feedback/resolve" => fb::handle_resolve_gated(body, None),
        "/cli/feedback/assign" => fb::handle_assign_gated(body, None),
        _ => CliResponse::forbidden(),
    }
}

fn person_only(hint: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "person_only", "hint": hint }
        })
        .to_string(),
    }
}

/// An agent's or a skill's name, as `agents/create` itself requires
/// (`k2_core::workspace::agent::create`): letters, digits, `-` and `_`.
fn is_agent_name(v: &str) -> bool {
    !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Removing a skill never reaches the workspace's own agent folder
/// (`.k2/agent/`): `agents/delete` resolves to it whenever the workspace
/// has a persona (`agent_identity::agent_dir`). A person does that.
/// Reading it (`agents/profile`) is the agent's own (2026-12-04 audit 3.4:
/// its persona is already in its context and on its disk).
fn own_agent_folder(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    use k2_core::workspace::agent_identity::{agent_dir, workspace_agent_path};
    let key = match path {
        "/cli/agents/delete" => "name",
        _ => return None,
    };
    let project = params.get("project").map(String::as_str).unwrap_or("");
    let own = workspace_agent_path(project);
    let target = agent_dir(project, params.get(key).map(String::as_str).unwrap_or(""));
    (target == own).then(|| own_only("this is the workspace's own agent folder; a person changes or reads it"))
}

/// A name, not a path: no separator, no `..`, no NUL.
fn is_plain_name(v: &str) -> bool {
    !(v.contains('/') || v.contains('\\') || v.contains("..") || v.contains('\0'))
}

fn own_only(hint: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "error": { "code": "own_workspace_only", "hint": hint }
        })
        .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fenced agent's `k2 commit` is refused before any card
    /// (`fenced_agent_git`: K2 doesn't gather the commit context for it);
    /// unfenced it is the person's step it always was (the bite).
    #[test]
    fn a_fenced_passports_commit_is_refused_before_any_card() {
        let _db = k2_core::db::scoped_for_test();
        let (off, on) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for (id, mode) in [(&off, "off"), (&on, "fence")] {
                conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, format!("commit-{mode}"), format!("/fixture/{id}")]).unwrap();
                conn.execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![mode, id]).unwrap();
            }
        }
        let code = |ws: &str, path: &str| -> String {
            let p = HookPrincipal { workspace_uuid: ws.to_string(), agent_address: "a".into() };
            let r = needs_person(path, &HashMap::new(), &p).expect("refused");
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            v["code"].as_str().or_else(|| v["error"]["code"].as_str()).unwrap_or_default().to_string()
        };
        for path in ["/cli/commit", "/cli/commit-merge"] {
            assert_eq!(code(&on, path), crate::agent_isolation::FENCED_GIT, "{path}");
        }
        assert_eq!(code(&off, "/cli/commit"), COMMIT_NEEDS_PERSON, "unfenced: a person's step, as before");
        assert_eq!(code(&off, "/cli/commit-merge"), MERGE_NEEDS_PERSON);
    }

    #[test]
    fn routes_are_sorted_unique_and_classified() {
        for w in ROUTES.windows(2) {
            assert!(w[0].path < w[1].path, "ROUTES must be sorted and unique: {} then {}", w[0].path, w[1].path);
        }
        for r in ROUTES {
            let row = crate::routes::route_policy::lookup(r.path)
                .unwrap_or_else(|| panic!("{} has no route policy row", r.path));
            // A write takes its params from the query or a form body, which
            // the TCP arm folds in (`read_request_params`): a formerly-GET
            // write, never a JSON-body route.
            if row.get.is_none() {
                assert!(
                    crate::routes::route_policy::FORMERLY_GET_WRITES.contains(&r.path),
                    "{} is POST-only and not a formerly-GET write",
                    r.path
                );
            }
        }
    }

    #[test]
    fn the_cell_socket_is_unchanged_and_owner_routes_stay_out() {
        // Not agent verbs: the cell socket answers these as before. The
        // profile was one before D1.
        for r in ROUTES {
            let before = r.path == "/cli/workspace/agent-display-name";
            assert_eq!(crate::session_token::is_agent_verb(r.path), before, "{}", r.path);
        }
        // The owner-only surface stays closed whatever this table says.
        // `agents/create` always writes the workspace's own agent folder.
        for p in ["/cli/tunnel/status", "/cli/workspace/set", "/cli/feedback/create", "/cli/context/add", "/cli/projects/list", "/cli/agents/create"] {
            assert!(!is_route(p), "{p} must not be admitted here");
        }
    }

    #[test]
    fn only_a_live_local_session_is_admitted() {
        assert!(local_entry("tab-pane-1", false, "Acme"), "a K2 terminal or harness tab");
        assert!(local_entry("0f8a2c1e-0000-4000-8000-000000000000", false, "Acme"), "a pinned chat");
        assert!(!local_entry("tab-pane-1", true, "Acme"), "a microVM agent");
        assert!(!local_entry("api-key1-abc", false, "Acme"), "an API cell");
        assert!(!local_entry("remote-shell-g1-abc", false, "Acme"), "a remote-session grant shell");
        assert!(!local_entry("tab-pane-1", false, "api-key1"), "an API cell's passport");
        assert!(!local_entry("tab-pane-1", false, "job:nightly"), "a k2 job run's passport");
        assert!(!local_session("no-such-session", &HookPrincipal { workspace_uuid: "w".into(), agent_address: "Acme".into() }), "no live session");
    }

    #[test]
    fn done_and_agent_complete_take_the_passports_name() {
        let me = HookPrincipal { workspace_uuid: "w".into(), agent_address: "d1-agent".into() };
        for path in ["/cli/done", "/cli/agent/complete"] {
            let mut p = HashMap::new();
            assert!(actor_is_the_passport(path, &mut p, &me).is_none(), "{path}: no agent= runs");
            assert_eq!(p.get("agent").map(String::as_str), Some("d1-agent"), "{path}: the passport's name");
            assert!(actor_is_the_passport(path, &mut p, &me).is_none(), "{path}: its own name runs");
            for other in ["backend", "../x"] {
                p.insert("agent".into(), other.into());
                let r = actor_is_the_passport(path, &mut p, &me).unwrap_or_else(|| panic!("{path}: {other} must be refused"));
                assert!(r.status.starts_with("403") && r.body.contains("not_this_agent"), "{path} {other}: {}", r.body);
                assert_eq!(p.get("agent").map(String::as_str), Some(other), "{path}: a refused name is never replaced");
            }
        }
        // `agent complete` reads the name as a folder.
        let odd = HookPrincipal { workspace_uuid: "w".into(), agent_address: "acme/scout".into() };
        let r = actor_is_the_passport("/cli/agent/complete", &mut HashMap::new(), &odd).expect("not a folder name");
        assert!(r.body.contains("own_workspace_only"), "{}", r.body);
        assert!(actor_is_the_passport("/cli/review/approve", &mut HashMap::new(), &me).is_none(), "not a record about itself");
    }

    #[test]
    fn agent_names_are_create_rule_names() {
        for ok in ["backend", "agent-1", "a_b", "X9"] {
            assert!(is_agent_name(ok), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "a b", "a.b", "../x", "x\0"] {
            assert!(!is_agent_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn ticket_writes_are_post_routes_off_the_cell_socket_and_answer_stays_out() {
        for w in TICKET_WRITES.windows(2) {
            assert!(w[0] < w[1], "TICKET_WRITES must be sorted and unique: {} then {}", w[0], w[1]);
        }
        for p in TICKET_WRITES {
            let row = crate::routes::route_policy::lookup(p).unwrap_or_else(|| panic!("{p} has no route policy row"));
            assert!(row.post.is_some(), "{p} is a POST route");
            assert!(!is_route(p), "{p} is a ticket write, not one of ROUTES");
            assert!(!crate::session_token::is_agent_verb(p), "{p}: the cell socket is unchanged");
        }
        for p in ["/cli/feedback/answer", "/cli/feedback/list-all", "/cli/feedback/waiting-count", "/cli/feedback/attachment", "/cli/tickets/settings"] {
            assert!(!is_ticket_write(p), "{p} must not be a passport ticket write");
        }
    }

    #[test]
    fn a_ticket_body_names_only_the_passport() {
        let me = "d1-agent";
        let sid = "0f8a2c1e-0000-4000-8000-000000000000";
        let refused = |path: &str, body: serde_json::Value| ticket_names_other(path, &body, me, sid);
        // Absent, null, empty or the same: nothing to refuse.
        for body in [
            serde_json::json!({}),
            serde_json::json!({ "agentName": null, "sessionId": "" }),
            serde_json::json!({ "agentName": " d1-agent ", "sessionId": sid }),
        ] {
            assert!(refused("/cli/feedback/create", body.clone()).is_none(), "{body}");
        }
        for path in ["/cli/feedback/comment", "/cli/feedback/resolve"] {
            assert!(refused(path, serde_json::json!({ "author": me })).is_none(), "{path}");
            assert!(refused(path, serde_json::json!({})).is_none(), "{path}");
        }
        // Another name or session, or a value that isn't a string: refused,
        // with D1's code and wording, naming the field.
        for (path, body, field) in [
            ("/cli/feedback/create", serde_json::json!({ "agentName": "owner" }), "agentName"),
            ("/cli/feedback/create", serde_json::json!({ "agentName": 7 }), "agentName"),
            ("/cli/feedback/create", serde_json::json!({ "sessionId": "forged-session" }), "sessionId"),
            ("/cli/feedback/comment", serde_json::json!({ "author": "owner" }), "author"),
            ("/cli/feedback/resolve", serde_json::json!({ "status": "answered", "author": "backend" }), "author"),
        ] {
            let r = refused(path, body.clone()).unwrap_or_else(|| panic!("{path} {body} must be refused"));
            assert!(r.status.starts_with("403"), "{path} {body}: {}", r.status);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["error"]["code"], "not_this_agent", "{}", r.body);
            assert_eq!(v["error"]["field"], field, "{}", r.body);
            assert_eq!(v["error"]["agent"], me, "{}", r.body);
            assert!(v["error"]["hint"].as_str().expect("hint").contains("send that name or none"), "{}", r.body);
        }
        // assign has no identity field.
        assert!(refused("/cli/feedback/assign", serde_json::json!({ "author": "owner" })).is_none());
    }

    #[test]
    fn plain_names_refuse_paths() {
        for ok in ["backend", "agent-1", "task_2.md", "a.b"] {
            assert!(is_plain_name(ok), "{ok}");
        }
        for bad in ["../x", "a/b", "a\\b", "..", "x\0"] {
            assert!(!is_plain_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn nothing_is_refused_without_a_stamped_passport() {
        let mut p = HashMap::new();
        p.insert("project".to_string(), "/somewhere/else".to_string());
        p.insert("agent".to_string(), "../../x".to_string());
        assert!(refusal("/cli/agent/conf", &p).is_none(), "the owner's request runs as before");
        p.insert(PRINCIPAL_BOUND_KEY.to_string(), "1".to_string());
        p.insert("project_id".to_string(), String::new());
        let r = refusal("/cli/agent/conf", &p).expect("a passport with no workspace is refused");
        assert!(r.status.starts_with("403"), "{}", r.status);
    }
}
