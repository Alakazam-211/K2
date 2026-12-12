//! Agent hire doors (prd-agent-hire-templates-v1, "build A only": the
//! inline recipe through the v1 API). Every door calls `k2_core::hire`.
//!
//! ```text
//! /v1 (an API key with the hire scope, or the owner token):
//!   POST /v1/agents/hire           one agent or a team, all-or-nothing, idempotent
//!   GET  /v1/agents/instances      this key's hires (?instance=<id> for one)
//!   POST /v1/agents/retire         tear down a hire this key made (`retire` scope)
//!   POST /v1/agent-teams/link      "this team serves that workspace" (`link` scope)
//!   POST /v1/agent-teams/unlink
//!   GET  /v1/agent-teams/links     ?instance=<id> | ?workspace=<ws>
//! /cli (owner token, Connect logins, agent passports where noted):
//!   POST /cli/agents/hire          `k2 agent hire <dir>` (converge one path; passports too:
//!                                  the main session, with "Let this agent hire agents" on,
//!                                  and a passport only ever creates a new workspace, inside
//!                                  the hire root; a template's suggested switches go through
//!                                  `hire_permissions`)
//!   GET  /cli/agents/hire-root     the owner-set hire root; POST sets it (Owner)
//!   POST /cli/agent-instances/hire  the recipe (Admin)
//!   GET  /cli/agent-instances       every hire (Admin)
//!   POST /cli/agent-instances/retire (Admin)
//!   POST /cli/agent-teams/link|unlink (Admin)
//!   GET  /cli/agent-teams/links     (Member; a passport sees its own workspace)
//!   GET  /cli/msg/who               sender check for a delivery id (Member; passports for their own)
//!   GET  /cli/msg/verify            the same plus the content check (`crate::msg_verify`, 0.46.16)
//! ```
//!
//! A key without the hire scope gets the uniform `/v1` 404 on every hire
//! path. Agents never hire teams, link, unlink or retire through these
//! routes (HT14). Every hire, link, unlink, retire and hire-key mint writes
//! a `hire_events` row and one `auth-audit.jsonl` line (HT19).

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::hire::apply::{self, RetireOutcome};
use k2_core::hire::converge::{self, ConvergeAuthority, ConvergeOutcome, ConvergeRequest};
use k2_core::hire::limits::HireLimits;
use k2_core::hire::plan::PlanContext;
use k2_core::hire::{ledger, links, HireCaller, HireError};

use crate::cli_response::CliResponse;
use crate::overlay_routes::sender::ChatterFrom;
use crate::compute_routes::Who;
use crate::routes::http::V1Principal;
use k2_core::brand::{CLI_NAME, CLI_SLOT, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

pub const MAX_BODY: usize = 2 * 1024 * 1024;

pub const V1_HIRE: &str = "/v1/agents/hire";
pub const V1_INSTANCES: &str = "/v1/agents/instances";
pub const V1_RETIRE: &str = "/v1/agents/retire";
pub const V1_LINK: &str = "/v1/agent-teams/link";
pub const V1_UNLINK: &str = "/v1/agent-teams/unlink";
pub const V1_LINKS: &str = "/v1/agent-teams/links";

pub const CLI_HIRE: &str = "/cli/agents/hire";
pub const CLI_HIRE_ROOT: &str = "/cli/agents/hire-root";
pub const CLI_INSTANCES: &str = "/cli/agent-instances";
pub const CLI_INSTANCES_HIRE: &str = "/cli/agent-instances/hire";
pub const CLI_INSTANCES_RETIRE: &str = "/cli/agent-instances/retire";
pub const CLI_LINK: &str = "/cli/agent-teams/link";
pub const CLI_UNLINK: &str = "/cli/agent-teams/unlink";
pub const CLI_LINKS: &str = "/cli/agent-teams/links";
pub const CLI_MSG_WHO: &str = "/cli/msg/who";
/// Agent templates (prd-agent-templates-v1 T1): the picker and one card.
/// Member floor; agent passports read them too (Kessel and leads hire).
pub const CLI_TEMPLATES: &str = "/cli/agent-templates";
pub const CLI_TEMPLATES_SHOW: &str = "/cli/agent-templates/show";

/// Every `/v1` hire path (exact).
pub const V1_PATHS: &[&str] = &[V1_HIRE, V1_INSTANCES, V1_RETIRE, V1_LINK, V1_UNLINK, V1_LINKS];
/// The POST ones (`V1_POST_EXACT`).
pub const V1_POST_PATHS: &[&str] = &[V1_HIRE, V1_RETIRE, V1_LINK, V1_UNLINK];

const CLI_PATHS: &[&str] = &[
    CLI_HIRE,
    CLI_HIRE_ROOT,
    CLI_INSTANCES,
    CLI_INSTANCES_HIRE,
    CLI_INSTANCES_RETIRE,
    CLI_LINK,
    CLI_UNLINK,
    CLI_LINKS,
    CLI_MSG_WHO,
    crate::msg_verify::PATH,
    CLI_TEMPLATES,
    CLI_TEMPLATES_SHOW,
];
const CLI_POST_ONLY: &[&str] = &[CLI_HIRE, CLI_INSTANCES_HIRE, CLI_INSTANCES_RETIRE, CLI_LINK, CLI_UNLINK];

pub fn is_route(p: &str) -> bool {
    CLI_PATHS.contains(&p)
        || crate::template_routes::PATHS.contains(&p)
        || crate::msg_log::PATHS.contains(&p)
        || crate::hire_placement::PATHS.contains(&p)
}

pub fn is_post_route(p: &str) -> bool {
    CLI_POST_ONLY.contains(&p) || crate::template_routes::PATHS.contains(&p) || p == crate::hire_placement::HOME_GROUPS_ADD
}

// ── responses ────────────────────────────────────────────────────────

pub(crate) fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        422 => "422 Unprocessable Entity",
        429 => "429 Too Many Requests",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

pub fn hire_error_response(e: &HireError) -> CliResponse {
    CliResponse { status: status_line(e.status), content_type: "application/json", body: e.body().to_string() }
}

fn ok(v: serde_json::Value) -> CliResponse {
    CliResponse::ok_json(v.to_string())
}

fn err(status: u16, code: &'static str, hint: impl Into<String>) -> CliResponse {
    hire_error_response(&HireError::new(status, code, hint))
}

/// The 403 `hire_off` refusal for [`hire_off_hint`]'s template: the hint
/// with this server's names, the template beside it as `hintTemplate`.
fn hire_off(template: &str) -> CliResponse {
    let mut body = HireError::new(403, "hire_off", k2_core::brand::fill_names(template)).body();
    body["error"]["hintTemplate"] = serde_json::json!(template);
    CliResponse { status: status_line(403), content_type: "application/json", body: body.to_string() }
}

/// The `/v1` uniform 404 (same body as an unknown `/v1` path).
fn v1_404() -> CliResponse {
    CliResponse::not_found()
}

pub fn too_large() -> CliResponse {
    err(413, "too_large", format!("hire requests are at most {MAX_BODY} bytes"))
}

fn json_body(body: &[u8]) -> Result<serde_json::Value, HireError> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(body).map_err(|e| HireError::usage(format!("invalid JSON body: {e}")))
}

fn s<'a>(v: &'a serde_json::Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty())
}

// ── audit ────────────────────────────────────────────────────────────

#[cfg(test)]
pub(crate) static AUDIT_SINK: std::sync::Mutex<Vec<(String, String, String)>> = std::sync::Mutex::new(Vec::new());

/// One `auth-audit.jsonl` line (HT19). Unit tests capture instead of
/// writing into the real home.
pub(crate) fn audit(event: &str, actor: &str, outcome: &str) {
    #[cfg(test)]
    {
        AUDIT_SINK
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((event.to_string(), actor.to_string(), outcome.to_string()));
    }
    #[cfg(not(test))]
    {
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            event,
            actor,
            outcome.to_string(),
            "-",
            "-",
            "hire",
        ));
    }
}

// ── key helpers ──────────────────────────────────────────────────────

/// A key's hire envelope, or `None` (no door / unreadable → no hire).
fn key_limits(p: &k2_core::api_keys::ApiPrincipal) -> Option<HireLimits> {
    if !p.capabilities.hire {
        return None;
    }
    HireLimits::parse_stored(k2_core::api_keys::hire_limits_for(&p.id).as_deref())
}

fn key_caller(p: &k2_core::api_keys::ApiPrincipal) -> HireCaller {
    HireCaller::ApiKey { id: p.id.clone(), label: k2_core::api_keys::key_label(&p.id) }
}

/// Quota check for one new workspace on `POST /v1/w` (hire-scoped key).
pub(crate) fn check_single_quota(key_id: &str, l: &HireLimits) -> Result<(), HireError> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let day = ledger::members_created_since(&conn, key_id, now() - 86_400);
    if day.saturating_add(1) > l.max_members_per_day {
        return Err(HireError::new(429, "quota_exceeded", format!("maxMembersPerDay is {}", l.max_members_per_day)));
    }
    let live = ledger::live_members(&conn, key_id);
    if live.saturating_add(1) > l.max_live_members {
        return Err(HireError::new(429, "quota_exceeded", format!("maxLiveMembers is {}", l.max_live_members)));
    }
    Ok(())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Ledger a workspace a key created on `POST /v1/w` (one-member instance),
/// so quotas, `reach` and retire see it.
pub(crate) fn ledger_single_hire(caller: &HireCaller, out: &ConvergeOutcome) {
    ledger_hire(caller, &caller.actor(), &out.id, &out.handle, &out.path, "/v1/w");
}

/// The hirer as the record names it. A person typing in a shell tab is not
/// the workspace's agent: their hire is `shell:<workspace id>`, which never
/// counts as the agent's own hire (`ledger::hired_by_agent`: no port grants,
/// no acting for the hire from it, for the same
/// reason). Everyone else as their credential says.
pub(crate) fn hire_actor(who: &Who, caller: &HireCaller) -> String {
    match who {
        Who::Shell { project_id, .. } => format!("shell:{project_id}"),
        _ => caller.actor(),
    }
}

/// Ledger one workspace a hire created (a one-member instance) with the
/// hirer as the caller's credential says: the owner, a login, a key, or an
/// agent's passport (`agent:<its workspace id>`). Every hire door that
/// creates a workspace calls it (`POST /v1/w`, `k2 agent hire`, `k2 agent
/// hire --template`; the recipe ledgers its own instance), so who hired
/// whom is on record (`ledger::hired_by_agent`: a hiring agent's port
/// grants rely on it) with a `hire_events` row and an audit line. The
/// record is written here only, from the request's own credential: no
/// route lets an agent write it for itself.
pub(crate) fn ledger_hire(caller: &HireCaller, actor: &str, ws_id: &str, handle: &str, path: &str, via: &str) {
    let id = format!("inst_{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    let conn = db.lock();
    let body = serde_json::json!({ "ok": true, "instance": id, "status": "active", "via": via,
        "members": [{ "workspaceId": ws_id, "handle": handle, "path": path, "lead": true, "role": "agent" }] });
    let hash = via.trim_start_matches('/').replace(['/', ' '], "-");
    if ledger::insert_applying(&conn, &id, caller, None, &hash, None, None, 1).is_ok() {
        if actor != caller.actor() {
            let _ = conn.execute("UPDATE agent_instances SET actor = ?1 WHERE id = ?2", rusqlite::params![actor, id]);
        }
        let _ = ledger::add_member(&conn, &id, ws_id, "agent", handle, path, true);
        ledger::finish(&conn, &id, "active", None, Some(&body.to_string()));
        if actor == caller.actor() {
            ledger::event(&conn, "agent-hire", caller, Some(&id), None, None, "ok", Some(via), None);
        } else {
            ledger::event_by(&conn, "agent-hire", actor, "ok", Some(via), Some(&serde_json::json!({ "instance": id })));
        }
    }
    drop(conn);
    audit("agent-hire", actor, &format!("ok {id} {via} {handle}"));
}

// ── launch + first brief ─────────────────────────────────────────────

/// Start each launched member's chat session and deliver its first brief,
/// off the request thread. Failures are ledgered; the hire stands. A
/// member's template hello is taken through the lock's record first (the
/// step every first start takes, so it goes once) and goes before the
/// brief, from the hirer.
fn run_launches(jobs: Vec<apply::LaunchJob>, caller: HireCaller, instance: String, on_behalf_of: Option<String>) {
    let from = match &caller {
        HireCaller::ApiKey { label: Some(l), .. } => format!("app:{l}"),
        HireCaller::ApiKey { id, .. } => format!("app:{}", &id[..id.len().min(8)]),
        // 0.46.0 stamp rule: the linked username, else `owner`.
        _ => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),
    };
    let mut jobs = jobs;
    jobs.retain(|job| match crate::template_hello::take(&job.workspace_id, &job.path) {
        Some(hello) => {
            crate::template_hello::send(
                &job.path,
                &job.handle,
                hello,
                job.brief.clone(),
                from.clone(),
                Sender::from_hire_caller(&caller, on_behalf_of.clone()),
            );
            let db = k2_core::db::shared();
            let conn = db.lock();
            ledger::event(
                &conn,
                "agent-launch",
                &caller,
                Some(&instance),
                None,
                on_behalf_of.as_deref(),
                "ok",
                None,
                Some(&serde_json::json!({ "handle": job.handle, "brief": job.brief.is_some(), "hello": true })),
            );
            false
        }
        None => true,
    });
    if jobs.is_empty() {
        return;
    }
    // In the daemon's runtime: starting a session needs one (`crate::rt`).
    let instance_for_log = instance.clone();
    let steps = std::sync::Arc::new(DaemonLaunch { from, caller, instance, on_behalf_of });
    let spawned = crate::rt::spawn("hire-launch", move || launch_jobs(steps, jobs));
    if let Err(e) = spawned {
        k2_core::log_debug!("[hire] launches for {instance_for_log} not started: {e}");
    }
}

/// What [`launch_jobs`] does for one job, so the order and the per-brief
/// tasks are testable without sessions ([`DaemonLaunch`] is the daemon's).
pub(crate) trait LaunchSteps: Send + Sync + 'static {
    /// Start the job's chat session; Ok: its PTY session id.
    fn start(&self, path: &str) -> Result<String, String>;
    /// The agent at `session_id` is at its prompt, ready for its brief
    /// (`workspace_msg::hello_may_go`); false: it exited, or no prompt came.
    fn prompt_ready(&self, session_id: &str) -> bool;
    /// Deliver `brief` to `handle`; Err: the reason.
    fn deliver(&self, handle: &str, brief: &str) -> Result<(), String>;
    /// Record the job's `agent-launch` result.
    fn record(&self, handle: &str, brief: bool, result: &'static str, reason: Option<String>);
    /// Run `f` on its own task.
    fn spawn(&self, f: Box<dyn FnOnce() + Send>) -> Result<(), String>;
}

/// Start each job's session one after another, in order. A job with a
/// brief then waits for its own agent's prompt and delivers on its own task
/// (0.46.19): an agent sitting on a startup menu (Claude's Bypass
/// Permissions accept, whose default is "No, exit") holds only its own
/// brief, never a later launch. Every job's result is recorded once.
pub(crate) fn launch_jobs<S: LaunchSteps>(steps: std::sync::Arc<S>, jobs: Vec<apply::LaunchJob>) {
    for job in jobs {
        let session = match steps.start(&job.path) {
            Ok(s) => s,
            Err(e) => {
                steps.record(&job.handle, job.brief.is_some(), "failed", Some(format!("launch {}: {e}", job.handle)));
                continue;
            }
        };
        let Some(brief) = job.brief else {
            steps.record(&job.handle, false, "ok", None);
            continue;
        };
        let handle = job.handle;
        let (task_steps, task_handle) = (steps.clone(), handle.clone());
        let task: Box<dyn FnOnce() + Send> = Box::new(move || {
            let (result, reason) = if !task_steps.prompt_ready(&session) {
                ("failed", Some(format!("brief {task_handle}: its prompt never came (the agent exited, or a startup menu still shows)")))
            } else {
                match task_steps.deliver(&task_handle, &brief) {
                    Ok(()) => ("ok", None),
                    Err(r) => ("failed", Some(format!("brief {task_handle}: {r}"))),
                }
            };
            task_steps.record(&task_handle, true, result, reason);
        });
        if let Err(e) = steps.spawn(task) {
            steps.record(&handle, true, "failed", Some(format!("brief {handle}: not started: {e}")));
        }
    }
}

/// The daemon's [`LaunchSteps`]: the canonical session, the first-prompt
/// wait, a recorded delivery from the hirer, the hire ledger.
struct DaemonLaunch {
    from: String,
    caller: HireCaller,
    instance: String,
    on_behalf_of: Option<String>,
}

impl LaunchSteps for DaemonLaunch {
    fn start(&self, path: &str) -> Result<String, String> {
        crate::canonical_session::ensure_canonical_session(path).map(|o| o.session_id)
    }

    fn prompt_ready(&self, session_id: &str) -> bool {
        crate::workspace_msg::hello_may_go(session_id)
    }

    fn deliver(&self, handle: &str, brief: &str) -> Result<(), String> {
        let (r, _) = deliver_recorded(
            handle,
            brief,
            &self.from,
            "",
            true,
            crate::workspace_msg::DEFAULT_WAKE_TIMEOUT,
            "v1",
            &Sender::from_hire_caller(&self.caller, self.on_behalf_of.clone()),
        );
        if r.success {
            Ok(())
        } else {
            Err(r.reason.unwrap_or_default())
        }
    }

    fn record(&self, handle: &str, brief: bool, result: &'static str, reason: Option<String>) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        ledger::event(
            &conn,
            "agent-launch",
            &self.caller,
            Some(&self.instance),
            None,
            self.on_behalf_of.as_deref(),
            result,
            reason.as_deref(),
            Some(&serde_json::json!({ "handle": handle, "brief": brief })),
        );
    }

    fn spawn(&self, f: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        crate::rt::spawn("hire-brief", f).map(|_| ()).map_err(|e| e.to_string())
    }
}

// ── recorded delivery (S7) ───────────────────────────────────────────

/// Who is sending, from the credential (never the body).
#[derive(Debug, Clone)]
pub struct Sender {
    pub workspace_id: Option<String>,
    pub via: &'static str,
    pub actor: String,
    pub on_behalf_of: Option<String>,
}

impl Sender {
    pub fn from_hire_caller(c: &HireCaller, on_behalf_of: Option<String>) -> Self {
        match c {
            HireCaller::ApiKey { .. } => Sender { workspace_id: None, via: "api-key", actor: c.actor(), on_behalf_of },
            HireCaller::Agent { workspace_id } => Sender {
                workspace_id: Some(workspace_id.clone()),
                via: "passport",
                actor: c.actor(),
                on_behalf_of: None,
            },
            _ => Sender { workspace_id: None, via: "owner", actor: c.actor(), on_behalf_of: None },
        }
    }

    /// The Chatter sender of a line sent as `from`: only the owner token
    /// sends as the owner; anyone else falls back to its audit actor.
    pub(crate) fn chatter<'a>(&'a self, from: &'a str) -> ChatterFrom<'a> {
        if let Some(id) = self.api_key_id() {
            ChatterFrom::ApiKey { from, id }
        } else if self.via == "owner" && self.actor == "owner-token" {
            ChatterFrom::Owner(from)
        } else {
            ChatterFrom::Caller { from, identity: &self.actor }
        }
    }

    /// The API key's id, when an API key sent it (`api-key:<id>`).
    pub(crate) fn api_key_id(&self) -> Option<&str> {
        (self.via == "api-key").then(|| self.actor.strip_prefix("api-key:")).flatten()
    }
}

/// `deliver_live_with_via` plus a `msg_deliveries` row: the recipient's
/// prefix carries the delivery id (`[from x · m_…]`) so it can ask
/// `k2 msg who <id>` who really sent it.
#[allow(clippy::too_many_arguments)]
pub fn deliver_recorded(
    target: &str,
    text: &str,
    from: &str,
    command: &str,
    wake: bool,
    wake_timeout: std::time::Duration,
    via: &str,
    sender: &Sender,
) -> (crate::workspace_msg::MsgResponse, Option<String>) {
    let chatter = sender.chatter(from);
    deliver_recorded_with_summary(target, text, from, command, wake, wake_timeout, via, sender, None, chatter)
}

/// [`deliver_recorded`] with the sender's one-line summary (`k2 msg
/// --summary`), kept on the Chatter line, never injected, and the Chatter
/// sender as the caller's credential vouches.
#[allow(clippy::too_many_arguments)]
pub(crate) fn deliver_recorded_with_summary(
    target: &str,
    text: &str,
    from: &str,
    command: &str,
    wake: bool,
    wake_timeout: std::time::Duration,
    via: &str,
    sender: &Sender,
    summary: Option<&str>,
    chatter: ChatterFrom<'_>,
) -> (crate::workspace_msg::MsgResponse, Option<String>) {
    deliver_recorded_inner(target, text, from, command, wake, wake_timeout, via, sender, summary, chatter, &Outside::default())
}

/// What a delivery's record keeps about a sender outside this server
/// (0310): its address, its key's fingerprint, and a Postal message id.
#[derive(Debug, Clone, Default)]
pub struct Outside {
    /// A Postal address or a federated `agent::host`.
    pub address: Option<String>,
    pub fingerprint: Option<String>,
    /// The Postal message id: one row each (P5, P18).
    pub postal_msg_id: Option<String>,
    /// The label is a Postal one ([`crate::workspace_msg::Sender::Postal`]).
    pub postal: bool,
}

/// A Postal message through the `/v1` door (prd-postal-in-k2-v1 S0):
/// recorded like any delivery, typed in under K2's own `[postal <address> ·
/// m_…]` label with every body line quoted ([`crate::workspace_msg::Sender::Postal`]).
/// `address` is a parsed Postal address; it is never a command.
/// `postal_msg_id` (S2) holds the row to that one Postal message.
pub fn deliver_recorded_postal(
    target: &str,
    text: &str,
    address: &str,
    wake: bool,
    sender: &Sender,
    postal_msg_id: Option<&str>,
) -> (crate::workspace_msg::MsgResponse, Option<String>) {
    let timeout = crate::workspace_msg::DEFAULT_WAKE_TIMEOUT;
    let outside = Outside {
        address: Some(address.to_string()),
        fingerprint: None,
        postal_msg_id: postal_msg_id.map(str::to_string),
        postal: true,
    };
    deliver_recorded_inner(target, text, address, "", wake, timeout, "postal", sender, None, ChatterFrom::as_sent(address), &outside)
}

/// A message from an agent on a paired server (federation), recorded with
/// `via = federation` and the peer's pinned key (0310, P28): its
/// `[from agent::host · m_…]` stamp can be checked like any other.
pub fn deliver_recorded_federated(
    target: &str,
    text: &str,
    from_label: &str,
    peer_fingerprint: &str,
) -> (crate::workspace_msg::MsgResponse, Option<String>) {
    let sender = Sender { workspace_id: None, via: "federation", actor: format!("federation:{from_label}"), on_behalf_of: None };
    let outside = Outside {
        address: Some(from_label.to_string()),
        fingerprint: Some(peer_fingerprint.to_string()),
        ..Outside::default()
    };
    let timeout = crate::workspace_msg::DEFAULT_WAKE_TIMEOUT;
    deliver_recorded_inner(target, text, from_label, "", true, timeout, "msg", &sender, None, sender.chatter(from_label), &outside)
}

#[allow(clippy::too_many_arguments)]
fn deliver_recorded_inner(
    target: &str,
    text: &str,
    from: &str,
    command: &str,
    wake: bool,
    wake_timeout: std::time::Duration,
    via: &str,
    sender: &Sender,
    summary: Option<&str>,
    chatter: ChatterFrom<'_>,
    outside: &Outside,
) -> (crate::workspace_msg::MsgResponse, Option<String>) {
    let postal = if outside.postal { outside.address.as_deref() } else { None };
    let target_ws = crate::workspace_msg::resolve_workspace(target).and_then(|path| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
    });
    // What the recipient sees after `[from` and the sender `msg who` shows: an
    // API key's line always says it came through the key.
    let label = match (postal, sender.api_key_id()) {
        (Some(address), _) => address.to_string(),
        (None, Some(key)) => {
            crate::overlay_routes::sender::api_key_label(from, key, &crate::workspace_msg::resolve_owner_from())
        }
        (None, None) => crate::workspace_msg::humanize_from(from),
    };
    let id = k2_core::hire::deliveries::new_id();
    let recorded = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::hire::deliveries::record(
            &conn,
            &k2_core::hire::deliveries::Delivery {
                id: id.clone(),
                sender_workspace_id: sender.workspace_id.clone(),
                sender_label: Some(label.clone()),
                via: sender.via.to_string(),
                actor: Some(sender.actor.clone()),
                on_behalf_of: sender.on_behalf_of.clone(),
                target_workspace_id: target_ws,
                target: target.to_string(),
                delivered: false,
                at: 0,
                body_sha256: Some(k2_core::hire::deliveries::body_sha256(text)),
                postal_msg_id: outside.postal_msg_id.clone(),
                sender_address: outside.address.clone(),
                sender_fingerprint: outside.fingerprint.clone(),
                // 0355 (`k2 msg log`): the line people and agents see.
                summary: record_summary(summary, text),
                state: Some(k2_core::hire::deliveries::State::Pending.as_str().to_string()),
                ..Default::default()
            },
        )
        .is_ok()
    };
    let resp = match (recorded, postal) {
        (true, Some(address)) => {
            let stamp = crate::workspace_msg::postal_label(address, &id);
            let sender = crate::workspace_msg::Sender::Postal(&stamp);
            crate::workspace_msg::deliver_live_with_receipt(target, text, sender, chatter, Some(&id), "", wake, wake_timeout, via, summary)
        }
        (true, None) => {
            let from_with_id = format!("{label} · {id}");
            let sender = crate::workspace_msg::Sender::Named(&from_with_id);
            crate::workspace_msg::deliver_live_with_receipt(target, text, sender, chatter, Some(&id), command, wake, wake_timeout, via, summary)
        }
        // A Postal message is never typed in without its record: the
        // label's id is how the agent checks it (`k2 msg who`).
        (false, Some(_)) => {
            let mut r = crate::workspace_msg::MsgResponse::fail(crate::workspace_msg::MsgReason::SpawnFailed);
            r.reason = Some("not_recorded".into());
            r.hint = Some("the delivery record couldn't be written, so nothing was typed in; try again".into());
            return (r, None);
        }
        (false, None) => {
            let stamp = crate::workspace_msg::Sender::Named(&label);
            crate::workspace_msg::deliver_live_with_receipt(target, text, stamp, chatter, None, command, wake, wake_timeout, via, None)
        }
    };
    // A held message has no outcome yet: its row was written with the hold,
    // and the release writes the rest, maybe before this line.
    if recorded && !resp.held() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = k2_core::hire::deliveries::finish(&conn, &id, &delivery_outcome(&resp)) {
            k2_core::log_debug!("[msg] delivery {id}: {e}");
            k2_core::hire::deliveries::mark_delivered(&conn, &id, resp.success);
        }
    }
    (resp, recorded.then_some(id))
}

/// A delivery record's summary (0355): the sender's, cleaned, else the
/// text's first prose line.
pub(crate) fn record_summary(sender: Option<&str>, text: &str) -> Option<String> {
    sender
        .and_then(k2_core::overlay::summary::clean_sender_summary)
        .or_else(|| k2_core::overlay::summary::derive_summary(text))
}

/// What a send's answer writes onto its delivery record (0355). A message
/// typed in while the recipient's screen showed it mid-turn is
/// `typed_in_busy`: the agent CLI queued it, out of K2's sight.
pub(crate) fn delivery_outcome(resp: &crate::workspace_msg::MsgResponse) -> k2_core::hire::deliveries::Outcome {
    use k2_core::hire::deliveries::{Outcome, State};
    let state = match (resp.success, resp.recipient_busy) {
        (false, _) => State::Failed,
        (true, Some(true)) => State::TypedInBusy,
        (true, _) => State::TypedIn,
    };
    Outcome {
        delivered: resp.success,
        state: Some(state),
        attempts: Some(i64::from(resp.attempts)),
        woke: resp.woke,
        wake_ms: resp.wake_ms.map(|ms| ms as i64),
        target_session_id: resp.target_session_id.clone(),
        reason: resp.reason.clone(),
        hint: resp.hint.clone(),
        branch: resp.branch.clone(),
        recipient_busy: resp.recipient_busy,
        chatter_doc_id: resp.chatter_doc_id.clone(),
    }
}

// ── /v1 ──────────────────────────────────────────────────────────────

/// `/v1/agents/*` + `/v1/agent-teams/*`. The dispatcher already checked the
/// `/v1` surface switch and resolved the principal.
pub(crate) fn handle_v1(
    path: &str,
    principal: &V1Principal,
    is_post: bool,
    body: &[u8],
    params: &HashMap<String, String>,
    idem_header: Option<&str>,
) -> CliResponse {
    let (caller, limits, key_has_db) = match principal {
        V1Principal::Owner => (HireCaller::Owner, None, true),
        V1Principal::Api(p) => match key_limits(p) {
            Some(l) => (key_caller(p), Some(l), p.capabilities.db),
            None => return v1_404(),
        },
    };
    let wants_post = V1_POST_PATHS.contains(&path);
    if wants_post != is_post {
        return CliResponse::method_not_allowed();
    }
    match path {
        V1_HIRE => hire_recipe(body, idem_header, PlanContext { caller, limits, key_has_db }),
        V1_INSTANCES => list_instances(&caller, params),
        V1_RETIRE => {
            if let Some(l) = limits.as_ref() {
                if !l.retire {
                    return err(403, "exceeds_key", "this key has no retire scope");
                }
            }
            retire(body, &caller, false)
        }
        V1_LINK => {
            if limits.as_ref().is_some_and(|l| !l.link) {
                return err(403, "exceeds_key", "this key has no link scope");
            }
            link(body, &caller, limits.as_ref())
        }
        V1_UNLINK => {
            if limits.as_ref().is_some_and(|l| !l.link) {
                return err(403, "exceeds_key", "this key has no link scope");
            }
            unlink(body, &caller, limits.as_ref())
        }
        V1_LINKS => links_for(&caller, limits.as_ref(), params),
        _ => v1_404(),
    }
}

fn hire_recipe(body: &[u8], idem_header: Option<&str>, ctx: PlanContext) -> CliResponse {
    let raw = match json_body(body) {
        Ok(v) => v,
        Err(e) => return hire_error_response(&e),
    };
    // 0.47.0: a person's recipe makes its members with the switches it asks
    // for (each still behind its own role floor), as in 0.46.19.
    hire_recipe_run(&raw, idem_header, ctx)
}

fn hire_recipe_run(raw: &serde_json::Value, idem_header: Option<&str>, ctx: PlanContext) -> CliResponse {
    let caller = ctx.caller.clone();
    match apply::instantiate(raw, idem_header, &ctx) {
        Ok(inst) => {
            if inst.changed {
                crate::v1_hire::emit_hire_watches();
                let id = inst.body["instance"].as_str().unwrap_or_default().to_string();
                let handles: Vec<String> = inst.body["members"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|m| m["handle"].as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                audit("agent-hire", &caller.actor(), &format!("ok {id} {}", handles.join(",")));
                for l in inst.body["links"].as_array().into_iter().flatten() {
                    audit("agent-link", &caller.actor(), &format!("ok {} {id}", l["id"].as_str().unwrap_or("")));
                }
                let on_behalf = inst.body["onBehalfOf"]["value"].as_str().map(str::to_string);
                let mut body = inst.body.clone();
                if !inst.launches.is_empty() {
                    body["launch"] = serde_json::json!({
                        "queued": inst.launches.iter().map(|j| j.handle.clone()).collect::<Vec<_>>(),
                    });
                }
                run_launches(inst.launches, caller, id, on_behalf);
                ok(body)
            } else {
                ok(inst.body)
            }
        }
        Err(e) => {
            if e.status != 404 {
                audit("agent-hire", &caller.actor(), &format!("deny {}: {}", e.code, e.hint.chars().take(160).collect::<String>()));
            }
            hire_error_response(&e)
        }
    }
}

fn list_instances(caller: &HireCaller, params: &HashMap<String, String>) -> CliResponse {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let key_filter = match caller {
        HireCaller::ApiKey { id, .. } => Some(id.clone()),
        _ => params.get("key").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
    };
    if let Some(id) = params.get("instance").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return match ledger::get(&conn, id) {
            Some(inst) if key_filter.as_deref().is_none_or(|k| inst.api_key_id.as_deref() == Some(k)) => {
                let events = ledger::events_for_instance(&conn, &inst.id);
                let links = links::links_of_instance(&conn, &inst.id);
                ok(serde_json::json!({ "ok": true, "instance": inst, "links": links, "events": events }))
            }
            _ => err(404, "not_found", format!("no hire instance {id}")),
        };
    }
    let limit = params.get("limit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(100).clamp(1, 500);
    let list = ledger::list(&conn, key_filter.as_deref(), limit);
    ok(serde_json::json!({ "ok": true, "instances": list }))
}

/// `GET /cli/agent-instances` for a passport (C-145): only the hires whose
/// actor is its own workspace (`agent:<workspace id>`). Another's, or an
/// id that isn't one, answers as an unknown id does.
fn own_instances(ws: &str, params: &HashMap<String, String>) -> CliResponse {
    let actor = format!("agent:{}", ws.trim());
    let mine = |i: &ledger::Instance| !ws.trim().is_empty() && i.actor == actor;
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Some(id) = params.get("instance").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return match ledger::get(&conn, id).filter(|i| mine(i)) {
            Some(inst) => {
                let events = ledger::events_for_instance(&conn, &inst.id);
                let links = links::links_of_instance(&conn, &inst.id);
                ok(serde_json::json!({ "ok": true, "instance": inst, "links": links, "events": events }))
            }
            None => err(404, "not_found", format!("no hire instance {id}")),
        };
    }
    let limit = params.get("limit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(100).clamp(1, 500);
    let list: Vec<ledger::Instance> = ledger::list(&conn, None, 5000).into_iter().filter(|i| mine(i)).take(limit).collect();
    ok(serde_json::json!({ "ok": true, "instances": list }))
}

fn retire_member(path: &str, force: bool) -> RetireOutcome {
    let body = serde_json::json!({ "q": path, "force": force }).to_string();
    let r = crate::agent_retire::handle_agent_retire(body.as_bytes());
    if r.status.starts_with("200") {
        return RetireOutcome::Retired;
    }
    if r.status.starts_with("404") {
        return RetireOutcome::Gone;
    }
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_default();
    let hint = v["error"]["hint"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .or_else(|| v["message"].as_str())
        .unwrap_or(&r.body)
        .chars()
        .take(400)
        .collect();
    RetireOutcome::Blocked(hint)
}

/// Teardown. `force` only for the owner/Admin on `/cli` (a key never forces, HT13).
fn retire(body: &[u8], caller: &HireCaller, allow_force: bool) -> CliResponse {
    let v = match json_body(body) {
        Ok(v) => v,
        Err(e) => return hire_error_response(&e),
    };
    let Some(instance) = s(&v, "instance") else {
        return err(400, "usage", "missing 'instance'");
    };
    let force = allow_force && v.get("force").and_then(|x| x.as_bool()).unwrap_or(false);
    match apply::teardown(instance, caller, &|p| retire_member(p, force)) {
        Ok(out) => {
            crate::v1_hire::emit_hire_watches();
            audit("agent-retire", &caller.actor(), &format!("{} {instance}", out["status"].as_str().unwrap_or("")));
            ok(out)
        }
        Err(e) => hire_error_response(&e),
    }
}

/// The team side of a link: an instance id, or any workspace token.
struct TeamSide {
    instance_id: Option<String>,
    group_id: Option<String>,
    lead: String,
    members: Vec<String>,
}

fn resolve_team(conn: &rusqlite::Connection, token: &str) -> Option<TeamSide> {
    if token.starts_with("inst_") {
        let inst = ledger::get(conn, token)?;
        if inst.status != "active" {
            return None;
        }
        let live: Vec<&ledger::InstanceMember> = inst.members.iter().filter(|m| m.status == "live").collect();
        let lead = live.iter().find(|m| m.lead).or(live.first())?.workspace_id.clone();
        let members = live.iter().filter(|m| m.workspace_id != lead).map(|m| m.workspace_id.clone()).collect();
        return Some(TeamSide { instance_id: Some(inst.id), group_id: inst.group_id, lead, members });
    }
    let ws = links::resolve_workspace(conn, token)?;
    let instance_id = ledger::instance_of_workspace(conn, &ws.id);
    let (group_id, members) = match instance_id.as_deref().and_then(|i| ledger::get(conn, i)) {
        Some(inst) => (
            inst.group_id.clone(),
            inst.members.iter().filter(|m| m.status == "live" && m.workspace_id != ws.id).map(|m| m.workspace_id.clone()).collect(),
        ),
        None => (None, Vec::new()),
    };
    Some(TeamSide { instance_id, group_id, lead: ws.id, members })
}

fn link(body: &[u8], caller: &HireCaller, limits: Option<&HireLimits>) -> CliResponse {
    let v = match json_body(body) {
        Ok(v) => v,
        Err(e) => return hire_error_response(&e),
    };
    let (Some(team_tok), Some(ws_tok)) = (s(&v, "team"), s(&v, "workspace")) else {
        return err(400, "usage", "pass {team: <instance id | workspace>, workspace: <the workspace it serves>, kind?, scope?}");
    };
    let kind = match links::parse_kind(s(&v, "kind")) {
        Ok(k) => k,
        Err(e) => return hire_error_response(&e),
    };
    let topology: &'static str = match s(&v, "topology") {
        None | Some("lead") => "lead",
        Some("mesh") => "mesh",
        Some(_) => return err(400, "usage", "topology: lead or mesh"),
    };
    let on_behalf_of = s(&v, "onBehalfOf").map(|o| o.chars().take(200).collect::<String>());
    let db = k2_core::db::shared();
    let conn = db.lock();
    let team = resolve_team(&conn, team_tok);
    let consumer = links::resolve_workspace(&conn, ws_tok);
    let (team, consumer) = match (caller, limits, team, consumer) {
        (HireCaller::ApiKey { id, .. }, Some(l), Some(t), Some(c))
            if k2_core::hire::plan::key_may_link(&conn, id, l, &t.lead)
                && k2_core::hire::plan::key_may_link(&conn, id, l, &c.id) =>
        {
            (t, c)
        }
        (HireCaller::ApiKey { .. }, _, _, _) => {
            return err(403, "exceeds_key", "this key may link only workspaces it created or the owner named (linkTargets)");
        }
        (_, _, Some(t), Some(c)) => (t, c),
        _ => return err(404, "not_found", "no such team or workspace (or the name is ambiguous)"),
    };
    let scope = v.get("scope").filter(|x| !x.is_null()).cloned();
    match links::create(
        &conn,
        caller,
        &links::NewLink {
            instance_id: team.instance_id.as_deref(),
            team_group_id: team.group_id.as_deref(),
            team_lead: &team.lead,
            team_members: team.members.clone(),
            consumer: &consumer.id,
            kind,
            topology,
            scope: scope.as_ref(),
            on_behalf_of: on_behalf_of.as_deref(),
        },
    ) {
        Ok((l, created)) => {
            if created {
                ledger::event(&conn, "agent-link", caller, l.instance_id.as_deref(), Some(&l.id), on_behalf_of.as_deref(), "ok", None, None);
                drop(conn);
                audit("agent-link", &caller.actor(), &format!("ok {}", l.id));
                refresh_rosters(&[&team.lead, &consumer.id]);
            }
            ok(serde_json::json!({ "ok": true, "changed": created, "link": l }))
        }
        Err(e) => hire_error_response(&e),
    }
}

fn refresh_rosters(ids: &[&str]) {
    let paths: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        ids.iter()
            .filter_map(|id| {
                conn.query_row("SELECT path FROM projects WHERE id = ?1", rusqlite::params![id], |r| r.get::<_, String>(0)).ok()
            })
            .collect()
    };
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    k2_core::workspace::context_layers::refresh_roster_after_connection_change(&refs);
}

fn unlink(body: &[u8], caller: &HireCaller, limits: Option<&HireLimits>) -> CliResponse {
    let v = match json_body(body) {
        Ok(v) => v,
        Err(e) => return hire_error_response(&e),
    };
    let Some(id) = s(&v, "link") else {
        return err(400, "usage", "missing 'link' (a link id, lnk_…)");
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(l) = links::get(&conn, id) else {
        return err(404, "not_found", format!("no link {id}"));
    };
    if let (HireCaller::ApiKey { id: key, .. }, Some(lim)) = (caller, limits) {
        let mine = l.api_key_id.as_deref() == Some(key.as_str())
            || (k2_core::hire::plan::key_may_link(&conn, key, lim, &l.team_lead_workspace_id)
                && k2_core::hire::plan::key_may_link(&conn, key, lim, &l.consumer_workspace_id));
        if !mine {
            return err(404, "not_found", format!("no link {id}"));
        }
    }
    match links::remove(&conn, &l.id) {
        Ok(changed) => {
            if changed {
                ledger::event(&conn, "agent-unlink", caller, l.instance_id.as_deref(), Some(&l.id), None, "ok", None, None);
                drop(conn);
                audit("agent-unlink", &caller.actor(), &format!("ok {}", l.id));
                refresh_rosters(&[&l.team_lead_workspace_id, &l.consumer_workspace_id]);
            }
            ok(serde_json::json!({ "ok": true, "changed": changed, "link": l.id }))
        }
        Err(e) => hire_error_response(&e),
    }
}

/// `GET …/links`: by instance, or by workspace (out = "served by", in =
/// "serves"). A key sees only its own instances/workspaces.
fn links_for(caller: &HireCaller, limits: Option<&HireLimits>, params: &HashMap<String, String>) -> CliResponse {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Some(inst) = params.get("instance").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if let HireCaller::ApiKey { id, .. } = caller {
            if ledger::get(&conn, inst).and_then(|i| i.api_key_id).as_deref() != Some(id.as_str()) {
                return err(404, "not_found", format!("no hire instance {inst}"));
            }
        }
        return ok(serde_json::json!({ "ok": true, "instance": inst, "links": links::links_of_instance(&conn, inst) }));
    }
    let Some(tok) = params.get("workspace").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return match caller {
            HireCaller::ApiKey { id, .. } => ok(serde_json::json!({ "ok": true, "links": links::links_of_key(&conn, id) })),
            _ => err(400, "usage", "pass ?instance=<id> or ?workspace=<ws>"),
        };
    };
    let Some(ws) = links::resolve_workspace(&conn, tok) else {
        return err(404, "not_found", format!("no workspace {tok}"));
    };
    if let (HireCaller::ApiKey { id, .. }, Some(l)) = (caller, limits) {
        if !k2_core::hire::plan::key_may_link(&conn, id, l, &ws.id) {
            return err(404, "not_found", format!("no workspace {tok}"));
        }
    }
    ok(team_view(&conn, &ws))
}

/// The "who serves me / who do I serve / my team" view of one workspace.
fn team_view(conn: &rusqlite::Connection, ws: &links::Ws) -> serde_json::Value {
    let instance = ledger::instance_of_workspace(conn, &ws.id).and_then(|i| ledger::get(conn, &i));
    serde_json::json!({
        "ok": true,
        "workspace": { "id": ws.id, "handle": ws.handle },
        "team": instance.map(|i| serde_json::json!({
            "instance": i.id,
            "name": i.team_name,
            "groupId": i.group_id,
            "members": i.members.into_iter().filter(|m| m.status == "live").collect::<Vec<_>>(),
        })),
        "servedBy": links::links_out(conn, &ws.id),
        "serves": links::links_in(conn, &ws.id),
    })
}

// ── /cli ─────────────────────────────────────────────────────────────

fn owner_only() -> CliResponse {
    err(403, "owner_only", concat!("only a person can do this (owner token or an Owner/Admin login); an agent never hires teams, links or retires through ", product_name!()))
}

fn is_admin(who: &Who) -> bool {
    matches!(who, Who::Owner | Who::Login { role: Role::Owner | Role::Admin, .. })
}

fn human_caller(who: &Who) -> Option<HireCaller> {
    match who {
        Who::Owner => Some(HireCaller::Owner),
        Who::Login { username, .. } => Some(HireCaller::Login { username: username.clone() }),
        _ => None,
    }
}

/// The person answering a card, as the team routes' caller. An admin agent
/// is never a person here: it answers no team card (person_only), as the
/// card writers refuse it (`admin_agent::person_only_applied`).
fn answerer_caller(who: &crate::permission::actions::Answerer) -> Result<HireCaller, CliResponse> {
    match who {
        crate::permission::actions::Answerer::OwnerToken => Ok(HireCaller::Owner),
        crate::permission::actions::Answerer::Login { user, .. } => Ok(HireCaller::Login { username: user.clone() }),
        crate::permission::actions::Answerer::AdminAgent(_) => {
            Err(err(403, k2_core::admin_agent::codes::PERSON_ONLY, "a person answers this card; an admin agent can't"))
        }
    }
}

/// `POST /cli/agent-teams/link {team, workspace}` as the person answering
/// the agent's `team.link` card (0.47.0). The route's Admin floor is the
/// card's (`permission::actions::held::route_floor`, at the click).
pub(crate) fn link_as(who: &crate::permission::actions::Answerer, body: &[u8]) -> CliResponse {
    match answerer_caller(who) {
        Ok(caller) => link(body, &caller, None),
        Err(refused) => refused,
    }
}

/// `POST /cli/agent-teams/unlink {link}` as the person answering the
/// agent's `team.unlink` card (0.47.0).
pub(crate) fn unlink_as(who: &crate::permission::actions::Answerer, body: &[u8]) -> CliResponse {
    match answerer_caller(who) {
        Ok(caller) => unlink(body, &caller, None),
        Err(refused) => refused,
    }
}

/// `/cli/*` hire routes. `who` is the classified caller.
pub fn handle_cli(
    path: &str,
    who: Who,
    is_post: bool,
    body: &[u8],
    params: &HashMap<String, String>,
    idem_header: Option<&str>,
) -> CliResponse {
    if is_post_route(path) && !is_post {
        return CliResponse::method_not_allowed();
    }
    if matches!(who, Who::Invalid | Who::Wrong) {
        return CliResponse::forbidden();
    }
    match path {
        CLI_HIRE => cli_converge(&who, body),
        CLI_HIRE_ROOT => hire_root(&who, is_post, body),
        CLI_MSG_WHO => msg_who(&who, params),
        crate::msg_verify::PATH => crate::msg_verify::handle(&who, is_post, params),
        // 0.47.5 `k2 msg log` / `k2 msg show`: a workspace's own messages.
        p if crate::msg_log::PATHS.contains(&p) => crate::msg_log::handle(p, &who, is_post, params),
        // prd-agent-templates-v1 T6/T5: save, add, remove, upgrade, diff.
        p if crate::template_routes::PATHS.contains(&p) => crate::template_routes::handle(p, &who, is_post, body),
        // 0.47.1: a hire's Home group (`--home-group`), and after the hire.
        p if crate::hire_placement::PATHS.contains(&p) => crate::hire_placement::handle(p, &who, is_post, body),
        CLI_TEMPLATES | CLI_TEMPLATES_SHOW => {
            if is_post {
                return CliResponse::method_not_allowed();
            }
            templates_read(path, params)
        }
        CLI_LINKS => {
            if is_post {
                return CliResponse::method_not_allowed();
            }
            match who.passport() {
                // An agent sees its own workspace's links only.
                Some((ws, _)) => {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    match links::resolve_workspace(&conn, ws) {
                        Some(w) => ok(team_view(&conn, &w)),
                        None => err(404, "not_found", "your workspace isn't registered"),
                    }
                }
                None => links_for(&HireCaller::Owner, None, params),
            }
        }
        // 0.47.2 (C-145): an agent reads the hires its own workspace made
        // (`agent:<its workspace id>`), never another's (as `CLI_LINKS`).
        CLI_INSTANCES if who.passport().is_some() => {
            if is_post {
                return CliResponse::method_not_allowed();
            }
            match who.passport() {
                Some((ws, _)) => own_instances(ws, params),
                None => owner_only(),
            }
        }
        _ => {
            // Admin-floor team routes: people only.
            if !is_admin(&who) {
                return owner_only();
            }
            let caller = human_caller(&who).unwrap_or(HireCaller::Owner);
            match path {
                CLI_INSTANCES => {
                    if is_post {
                        return CliResponse::method_not_allowed();
                    }
                    list_instances(&caller, params)
                }
                CLI_INSTANCES_HIRE => hire_recipe(body, idem_header, PlanContext { caller, limits: None, key_has_db: true }),
                CLI_INSTANCES_RETIRE => retire(body, &caller, true),
                CLI_LINK => link(body, &caller, None),
                CLI_UNLINK => unlink(body, &caller, None),
                _ => CliResponse::not_found(),
            }
        }
    }
}

/// `POST /cli/agents/hire` — `k2 agent hire <dir>`'s daemon half: converge
/// one workspace at a path on the shared core. Owner, any login, or a
/// passport (in-cell): a passport never raises `dbAccess` (the 0.44.4
/// self-grant check, now daemon-side).
fn cli_converge(who: &Who, body: &[u8]) -> CliResponse {
    if let Err(r) = agent_hire_gate(who, body) {
        return r;
    }
    // A person's hire makes the agent's switches off
    // (`agent_access::hire_gate`): the answer names them and the one
    // confirm that turns them on.
    let (r, left) = crate::agent_access::hire_gate::with_switches_off(|| cli_converge_steps(who, body));
    crate::agent_access::hire_gate::with_notice(r, &left)
}

/// A K5 Admin Agent's hire (prd-k5-admin-agent-v3 §3.1, `admin_agent::act`):
/// the same converge as its passport's `k2 agent hire` (create only, its
/// own lineage in the ledger, never a raised switch), with every switch of
/// the new agent made off. Its own "hire agents" switch isn't asked: the
/// admin agent's policy step decided, and checked its main session.
pub(crate) fn admin_agent_hire(admin_ws: &str, session_id: &str, body: &[u8]) -> CliResponse {
    let who = Who::Agent { project_id: admin_ws.to_string(), session_id: session_id.to_string() };
    let (r, left) = crate::agent_access::hire_gate::with_switches_off(|| cli_converge_steps(&who, body));
    crate::agent_access::hire_gate::with_notice(r, &left)
}

fn cli_converge_steps(who: &Who, body: &[u8]) -> CliResponse {
    let caller = match who {
        Who::Owner => HireCaller::Owner,
        Who::Login { username, .. } => HireCaller::Login { username: username.clone() },
        Who::Agent { project_id, .. } | Who::Shell { project_id, .. } => {
            HireCaller::Agent { workspace_id: project_id.clone() }
        }
        _ => return CliResponse::forbidden(),
    };
    let mut req: ConvergeRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return err(400, "usage", format!("invalid JSON body: {e}")),
    };
    // A person's `dbAccess` is set after the agent is made, through the
    // gate; a passport's stays on the request (converge refuses a raise).
    let cred = crate::agent_access::hire_gate::credential_of(who);
    // The request's own checks first (a Member's read or write is refused
    // before anything is written, 0.46.19), then it comes off the request.
    if let Err(e) = k2_core::hire::converge::check_db_access(&caller, req.db_access.as_deref(), None) {
        return hire_error_response(&e);
    }
    let db_access = match who {
        Who::Owner | Who::Login { .. } => crate::agent_access::hire_gate::take_db_access(&mut req.db_access),
        _ => None,
    };
    // 0.46.5 `--take-app` (prd-app-handoff-v1 §4.13, A14): never inline.
    // The hire converges first; only a hire that succeeded files the App's
    // handover to the new agent (auto-accepted, Q1). A failed hire files
    // nothing.
    let extra: serde_json::Value = serde_json::from_slice(body).unwrap_or(serde_json::Value::Null);
    let take_app = extra.get("takeApp").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let brief = extra.get("brief").and_then(|v| v.as_str()).map(str::to_string);
    // prd-agent-templates-v1 T2: a template hire runs `apply` (the one
    // front door: optional path, dry run as the review, the lock).
    if req.template.as_deref().is_some_and(|t| !t.trim().is_empty()) {
        let r = cli_template_hire(who, &caller, &req, &extra, take_app.as_deref(), brief.as_deref());
        if let (Some(d), true) = (db_access.as_deref(), r.status.starts_with('2')) {
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_default();
            if v["dryRun"] != serde_json::json!(true) {
                if let (Some(id), Some(path)) = (v["id"].as_str(), v["path"].as_str()) {
                    crate::agent_access::hire_gate::db_access_after(&cred, id, path, d);
                }
            }
        }
        return r;
    }
    // A plain dry run (`dryRun: true`, no template; 0.46.16): the gate
    // above is the whole answer. It refused already (hire_off / main_only,
    // taught like the real hire) or the real hire would pass it. Nothing
    // else in the body is read and nothing is written; `k2 agent hire
    // --dry-run` sends it without a path, so a daemon from before this
    // answers `usage: missing path` instead of hiring. A `preset` in the
    // body gets the real hire's check: one this server doesn't have is the
    // same usage refusal, and one it has comes back as the value the hire
    // would save (a label as its preset's id).
    if extra.get("dryRun").and_then(|v| v.as_bool()) == Some(true) {
        let mut v = serde_json::json!({ "ok": true, "dryRun": true, "hire": "allowed" });
        // 0.47.1: whether the hirer asks its person for a focus group too.
        v["focusGroupsOn"] = serde_json::json!(k2_core::app_settings::load().focus_groups_enabled);
        match k2_core::hire::steps::check_preset(req.preset.as_deref()) {
            Ok(Some(preset)) => v["preset"] = serde_json::Value::String(preset),
            Ok(None) => {}
            Err(e) => return hire_error_response(&e),
        }
        return ok(v);
    }
    let auth = match passport_authority(who) {
        Ok(a) => a,
        Err(e) => return hire_error_response(&e),
    };
    match converge::converge(&req, &caller, &auth) {
        Ok(out) => {
            if out.changed || out.created {
                crate::v1_hire::emit_hire_watches();
            }
            // Who hired whom, from the caller's credential.
            if out.created {
                ledger_hire(&caller, &hire_actor(who, &caller), &out.id, &out.handle, &out.path, "agent hire");
            }
            if let Some(d) = db_access.as_deref() {
                crate::agent_access::hire_gate::db_access_after(&cred, &out.id, &out.path, d);
            }
            let mut v = serde_json::json!({
                "ok": true,
                "path": out.path,
                "id": out.id,
                "handle": out.handle,
                "name": out.name,
                "changed": out.changed,
                "created": out.created,
                "steps": out.steps,
            });
            if let Some(app) = take_app {
                v["handover"] = match crate::apps::handover::hire_take(who, &app, &out.id, brief.as_deref(), out.created) {
                    Ok(h) => h,
                    Err(e) => serde_json::json!({ "error": { "code": e.code, "hint": e.hint } }),
                };
            }
            ok(v)
        }
        Err(e) => hire_error_response(&e),
    }
}

/// What a caller may do on the hire core. A passport (an agent's, or a
/// shell tab's) only ever creates, inside the hire root: it never renames,
/// re-tools or adds context to a workspace that is already there (403
/// `owner_only`), and never makes one elsewhere (403 `outside_hire_root`).
/// The owner token and logins converge any path, as before.
fn passport_authority(who: &Who) -> Result<ConvergeAuthority, HireError> {
    if who.passport().is_some() {
        ConvergeAuthority::create_only()
    } else if matches!(who, Who::Login { role, .. } if *role < Role::Admin) {
        // 0.46.20: a Member hires, but a new hire's folder is made only in
        // the hire root, never at a folder the Member names.
        ConvergeAuthority::in_hire_root()
    } else {
        Ok(ConvergeAuthority::unrestricted())
    }
}

/// The refusal an agent gets when its workspace's "Let this agent hire
/// agents" is off (`hire_off`; the walls map teaches `agents.hire`), as a
/// template: `{cli}` is the command's name ([`hire_off_hint`]).
pub(crate) const HIRE_OFF_HINT: &str = "Ask your human to turn on 'Let this agent hire agents' in Settings → Workspaces / Agents → {ws} → Permissions (or run {cli} agent access set {ws} agents_hire on as the owner). Opening your own sidecars is a separate switch.";

/// The card an agent asks with for "Let this agent hire agents".
const HIRE_ACTION: &str = "agents.hire";

/// The `hire_off` hint for workspace `workspace_id` (address `ws`). With
/// permission cards on for that agent (both switches) the refusal wrapper
/// adds `Ask with: k2 permission request agents.hire …` under it. Off,
/// `k2 permission` is an unknown command for it (`k2 study permissions`,
/// "Off"), so the hint says what the person clicks and how they turn cards
/// on so the next ask is a card (0.46.16: an agent that had hired before
/// 0.46.12 got `hire_off` with neither). A template: the command's name is
/// `{cli}` ([`k2_core::brand::CLI_SLOT`]); the hint sent is it filled with
/// this server's name, the template beside it as `hintTemplate`
/// ([`hire_off`]), so a CLI of another brand names its own (C5).
pub(crate) fn hire_off_hint(workspace_id: &str, ws: &str) -> String {
    let base = HIRE_OFF_HINT.replace("{ws}", ws);
    if k2_core::permission::gate::enabled_for(workspace_id) {
        base
    } else {
        format!(
            "{base} Permission cards are off for you, so no card can go up: to approve from a card instead, your human turns them on ({}) and you ask with {CLI_SLOT} permission request {HIRE_ACTION}.",
            crate::apps::user_hold::PERMISSION_CARDS_ON_PATH
        )
    }
}

/// What the real hire still needs, for a template dry run that skipped the
/// switch (`hireSwitch` in its answer): `None` when the caller isn't an
/// agent or its switch is on. `command` is the card to ask with and `tail`
/// the same line after the command's name, present only while permission
/// cards are on for that agent.
fn hire_switch_note(who: &Who) -> Option<serde_json::Value> {
    let Who::Agent { project_id, .. } = who else {
        return None;
    };
    if k2_core::workspace::settings::agents_can_hire_agents(project_id) {
        return None;
    }
    let ws = k2_core::workspace_session_handles::workspace_address_name_shared(project_id).unwrap_or_else(|_| project_id.clone());
    let template = hire_off_hint(project_id, &ws);
    let mut v = serde_json::json!({
        "on": false,
        "code": "hire_off",
        "hint": k2_core::brand::fill_names(&template),
        "hintTemplate": template,
    });
    if k2_core::permission::gate::enabled_for(project_id) {
        v["command"] = serde_json::json!(crate::permission::walls::ask_command(HIRE_ACTION, &serde_json::Map::new()));
        v["tail"] = serde_json::json!(crate::permission::walls::ask_tail(HIRE_ACTION, &serde_json::Map::new()));
    }
    Some(v)
}

/// "Let this agent hire agents" (0299, 0.46.12; prd-agent-templates-v1
/// AT5): an agent's own `k2 agent hire` needs its workspace's switch, and
/// only the workspace's main session may hire (a sidecar never can, switch
/// or not). A template dry run writes nothing, so it needs only the main
/// session: the agent can show its person the hire before asking (its
/// answer's `hireSwitch` says the real hire needs the switch). A plain dry
/// run (no template) answers exactly as the real hire would here, so
/// `k2 agent hire --dry-run` never shows "would apply" for a hire the
/// daemon refuses. A plain shell tab is a person typing (as for sidecars);
/// the owner token and logins have their route floor; keys use `/v1`.
fn agent_hire_gate(who: &Who, body: &[u8]) -> Result<(), CliResponse> {
    let Who::Agent { project_id, session_id } = who else {
        return Ok(());
    };
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or(serde_json::Value::Null);
    let template = v.get("template").and_then(|t| t.as_str()).is_some_and(|t| !t.trim().is_empty());
    let dry_run = v.get("dryRun").and_then(|d| d.as_bool()).unwrap_or(false);
    // A dry run is audited as one, not as a refused hire.
    let outcome = |code: &str| if dry_run { format!("dry-run:{code}") } else { format!("refused:{code}") };
    let ws = k2_core::workspace_session_handles::workspace_address_name_shared(project_id).unwrap_or_else(|_| project_id.clone());
    if !(template && dry_run) && !k2_core::workspace::settings::agents_can_hire_agents(project_id) {
        audit("agent-hire", &who.label(), &outcome("hire_off"));
        return Err(hire_off(&hire_off_hint(project_id, &ws)));
    }
    if !is_main_session(project_id, session_id) {
        audit("agent-hire", &who.label(), &outcome("main_only"));
        return Err(err(
            403,
            "main_only",
            format!("only the workspace's Primary may hire agents; a sidecar can't. Ask it: {CLI_NAME} msg {ws} \"please hire …\""),
        ));
    }
    Ok(())
}

/// Is this passport's session the workspace's main session (its live
/// `v2_session_map` key is the workspace id)? A sidecar's key is `tab-…`; a
/// session that is gone fails closed (as `sidecar_routes::agent_gate` does).
fn is_main_session(project_id: &str, session_id: &str) -> bool {
    #[cfg(test)]
    {
        if TEST_MAIN_SESSIONS.with(|m| m.borrow().contains(session_id)) {
            return true;
        }
    }
    crate::v2_session_map::snapshot()
        .into_iter()
        .any(|(key, s)| key == project_id && s.session_id.to_string() == session_id)
}

#[cfg(test)]
thread_local! {
    static TEST_MAIN_SESSIONS: std::cell::RefCell<std::collections::HashSet<String>> = std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Unit tests: treat this passport session as its workspace's main session
/// (no PTY is spawned; the integration tests use real sessions).
#[cfg(test)]
pub(crate) fn test_main_session(session_id: &str) {
    TEST_MAIN_SESSIONS.with(|m| m.borrow_mut().insert(session_id.to_string()));
}

/// The daemon's V1 action catalog, for the template loader (AT6).
pub fn template_action_kind(id: &str) -> k2_core::hire::template::ActionKind {
    use k2_core::hire::template::ActionKind;
    use k2_core::permission::catalog::Grant;
    match crate::permission::actions::find(id) {
        Some(r) if r.spec.grant == Grant::Standing => ActionKind::Standing,
        Some(_) => ActionKind::OneTime,
        None => ActionKind::Unknown,
    }
}

pub fn install_template_action_check() {
    k2_core::hire::template::install_action_check(template_action_kind);
}

/// `GET /cli/agent-templates[?all=1]` and `GET /cli/agent-templates/show?id=<id>[&files=1]`.
fn templates_read(path: &str, params: &HashMap<String, String>) -> CliResponse {
    let flag = |k: &str| params.get(k).is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes"));
    let r = if path == CLI_TEMPLATES {
        k2_core::hire::template::list_json(flag("all"))
    } else {
        match params.get("id").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(id) => k2_core::hire::template::show_json(id, flag("files")),
            None => Err(HireError::usage(concat!("missing ?id=<template id> (see: ", cli_name!(), " agent template list)"))),
        }
    };
    match r {
        Ok(v) => ok(v),
        Err(e) => hire_error_response(&e),
    }
}

/// `POST /cli/agents/hire {template, params?, answers?, path?, …}` (T2). `path` is
/// optional: `<hire root>/<handle>`. `dryRun` returns the review rows and
/// writes nothing. The response carries `hello` on the first create; the
/// caller launches the agent and delivers it.
fn cli_template_hire(
    who: &Who,
    caller: &HireCaller,
    req: &ConvergeRequest,
    extra: &serde_json::Value,
    take_app: Option<&str>,
    brief: Option<&str>,
) -> CliResponse {
    let flag = |k: &str| extra.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    let opt = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let areq = k2_core::hire::template::ApplyRequest {
        template: req.template.clone().unwrap_or_default(),
        params: req.params.clone().unwrap_or_default(),
        answers: req.answers.clone().unwrap_or_default(),
        path: opt(&Some(req.path.clone())),
        name: opt(&req.name),
        handle: extra.get("handle").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
        tool: opt(&req.preset),
        model: opt(&req.default_model),
        dry_run: flag("dryRun"),
        db_access: opt(&req.db_access),
        no_wiki: req.no_wiki.unwrap_or(false),
        no_agents_md: req.no_agents_md.unwrap_or(false),
        fanout: req.fanout.unwrap_or(false),
        // 0.46.19: `git: false` (`--no-git`, the sheet's box unticked).
        no_git: req.git == Some(false),
        // T3: what the person unticked on the Review step (`--decline`).
        declined: req.decline_permissions.clone().unwrap_or_default(),
        allowed: req.allow_permissions.clone().unwrap_or_default(),
        permissions_by_door: false,
    };
    let has = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.trim().is_empty());
    if has(&req.persona) || has(&req.persona_raw) {
        return err(400, "usage", "template and persona are mutually exclusive — pass one or the other");
    }
    let auth = match passport_authority(who) {
        Ok(a) => a,
        Err(e) => return hire_error_response(&e),
    };
    match k2_core::hire::template::apply_with(&areq, caller, &auth) {
        Ok(out) => {
            if !out.dry_run && (out.changed || out.created) {
                crate::v1_hire::emit_hire_watches();
            }
            if !out.dry_run && out.created {
                ledger_hire(caller, &hire_actor(who, caller), &out.workspace_id, &out.handle, &out.path, "agent hire --template");
            }
            let mut v = out.to_json();
            v["id"] = serde_json::json!(out.workspace_id);
            // The dry run skipped "Let this agent hire agents": say the
            // real hire needs it (and the card to ask with).
            if out.dry_run {
                // 0.47.1: whether the hirer asks its person for a focus group too.
                v["focusGroupsOn"] = serde_json::json!(k2_core::app_settings::load().focus_groups_enabled);
                if let Some(note) = hire_switch_note(who) {
                    v["hireSwitch"] = note;
                }
            }
            // Daemon-first hello (PRD §3, the Hello row): with `launch: true`,
            // on the first create the daemon starts the agent and delivers its
            // hello, then the hirer's `onboard` message after it. Absent or
            // false: nothing starts (agents hire from scripts; a surprise
            // launch spends someone's tokens) and the hello is only returned.
            let launch = extra.get("launch").and_then(|v| v.as_bool()) == Some(true);
            let onboard = extra.get("onboard").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            // T9: the hello waits in the lock until the agent first starts.
            // A launch takes it (first create or a later re-run) BEFORE the
            // session starts, so the start hook finds nothing and it goes
            // once, ahead of `onboard`.
            let mut delivered = false;
            if !out.dry_run && launch {
                if let Some(hello) = crate::template_hello::take(&out.workspace_id, &out.path) {
                    queue_hello(&out.path, &out.handle, hello, onboard.clone(), who, caller);
                    delivered = true;
                }
            }
            v["helloDelivered"] = serde_json::json!(delivered);
            if delivered && onboard.is_some() {
                v["onboardQueued"] = serde_json::json!(true);
            }
            if let (Some(app), false) = (take_app, out.dry_run) {
                v["handover"] = match crate::apps::handover::hire_take(who, app, &out.workspace_id, brief, out.created) {
                    Ok(h) => h,
                    Err(e) => serde_json::json!({ "error": { "code": e.code, "hint": e.hint } }),
                };
            }
            ok(v)
        }
        Err(e) => hire_error_response(&e),
    }
}

/// Deliver a template agent's hello as the hirer (see
/// [`crate::template_hello`]): start its session if needed, then the hello,
/// then the hirer's `onboard` message after it, off the request thread.
fn queue_hello(path: &str, handle: &str, hello: String, onboard: Option<String>, who: &Who, caller: &HireCaller) {
    let from = match who {
        Who::Login { username, .. } => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::Login(username)),
        Who::Agent { project_id, .. } | Who::Shell { project_id, .. } => crate::compute_routes::ws_handle(project_id),
        _ => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),
    };
    crate::template_hello::send(path, handle, hello, onboard, from, Sender::from_hire_caller(caller, None));
}

fn hire_root(who: &Who, is_post: bool, body: &[u8]) -> CliResponse {
    if !is_post {
        // 0.47.2 (C-26): an agent may hire (`agents.hire`), so it reads
        // where to; a plain path, and no doctor lines about other
        // workspaces (those are an owner's or admin's).
        let stored = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::hire::root::stored_root(&conn)
        };
        // Doctor notes: a folder another user could change on the way to
        // the root, and (for an owner or admin) each workspace under it.
        let doctor = k2_core::hire::root::doctor_notes(who.is_admin());
        return match k2_core::hire::root::hire_root() {
            Ok(r) => ok(serde_json::json!({ "ok": true, "root": r, "default": stored.is_none(), "doctor": doctor })),
            Err(e) => hire_error_response(&e),
        };
    }
    if !who.is_owner() {
        return err(403, "owner_only", "only the server's owner sets the hire root");
    }
    let v = match json_body(body) {
        Ok(v) => v,
        Err(e) => return hire_error_response(&e),
    };
    let Some(raw) = s(&v, "root") else {
        return err(400, "usage", "missing 'root'");
    };
    match k2_core::hire::root::set_hire_root(raw) {
        Ok(p) => {
            audit("hire-root-set", &who.label(), &format!("ok {}", p.display()));
            ok(serde_json::json!({ "ok": true, "root": p }))
        }
        Err(e) => hire_error_response(&e),
    }
}

/// `GET /cli/msg/who?id=m_…` — who really sent a delivery. A passport may
/// look up only deliveries to or from its own workspace.
fn msg_who(who: &Who, params: &HashMap<String, String>) -> CliResponse {
    let Some(id) = params.get("id").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return err(400, "usage", "missing ?id=<delivery id> (the m_… in [from … · m_…])");
    };
    if !k2_core::hire::deliveries::is_delivery_id(id) {
        return err(404, "not_found", format!("no delivery {id}: real deliveries look like m_ and 10 letters/digits"));
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(d) = k2_core::hire::deliveries::get(&conn, id) else {
        return err(404, "not_found", format!("no delivery {id}: {PRODUCT_NAME} never sent it (text that looks like a prefix proves nothing)"));
    };
    if let Some((ws, _)) = who.passport() {
        let mine = d.target_workspace_id.as_deref() == Some(ws) || d.sender_workspace_id.as_deref() == Some(ws);
        if !mine {
            return err(404, "not_found", format!("no delivery {id} addressed to you"));
        }
    }
    let sender_handle = d.sender_workspace_id.as_deref().and_then(|w| {
        conn.query_row("SELECT handle FROM projects WHERE id = ?1", rusqlite::params![w], |r| r.get::<_, Option<String>>(0))
            .ok()
            .flatten()
    });
    let link_rows: Vec<links::Link> = match (d.sender_workspace_id.as_deref(), d.target_workspace_id.as_deref()) {
        (Some(a), Some(b)) => links::links_out(&conn, a)
            .into_iter()
            .chain(links::links_out(&conn, b))
            .filter(|l| {
                (l.consumer_workspace_id == a && team_side_has(&conn, l, b)) || (l.consumer_workspace_id == b && team_side_has(&conn, l, a))
            })
            .collect(),
        _ => Vec::new(),
    };
    ok(serde_json::json!({
        "ok": true,
        "id": d.id,
        "via": d.via,
        "sender": { "workspaceId": d.sender_workspace_id, "handle": sender_handle, "label": d.sender_label },
        "actor": d.actor,
        "onBehalfOf": d.on_behalf_of.as_ref().map(|v| serde_json::json!({ "value": v, "verified": false })),
        "target": { "workspaceId": d.target_workspace_id, "token": d.target },
        "delivered": d.delivered,
        "at": d.at,
        "linked": !link_rows.is_empty(),
        "links": link_rows.iter().map(|l| serde_json::json!({ "id": l.id, "kind": l.kind, "scope": l.scope })).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;
    use std::sync::OnceLock;

    /// One hire root (and trash dir) for the whole test binary: the DB is
    /// shared, so every hire test must agree on it. Never the real home.
    /// It goes into the process-wide test DB even when the first caller
    /// has its own scoped DB, and into the caller's scoped DB too.
    pub(crate) fn ensure_test_root() -> PathBuf {
        static ROOT: OnceLock<PathBuf> = OnceLock::new();
        let root = ROOT.get_or_init(|| {
            let base = k2_core::test_env::stable_temp_dir().join(format!("k2-hire-tests-{}", std::process::id()));
            let root = base.join("agents");
            std::fs::create_dir_all(&root).expect("mkdir hire test root");
            // Only this user can change the base and the root; the base
            // counts as the owner's (the temp dir above it may not).
            #[cfg(unix)]
            for d in [&base, &root] {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).expect("chmod hire test root");
            }
            k2_core::hire::root::set_owner_base_override(Some(base.clone()));
            k2_core::hire::apply::set_trash_override(Some(base.join("trash")));
            // Not into a caller's scoped DB only: then every later hire
            // test would find no stored root and fall back to the
            // <cli>-agents folder of its own temp home.
            k2_core::db::without_scoped_for_test(|| {
                k2_core::db::init_for_tests();
                k2_core::hire::root::set_hire_root(&root.to_string_lossy()).expect("set hire root")
            })
        })
        .clone();
        if k2_core::db::scoped_handle_for_test().is_some() {
            k2_core::hire::root::set_hire_root(&root.to_string_lossy()).expect("set hire root in the test's own DB");
        }
        root
    }
}

#[cfg(test)]
#[path = "hire_routes_tests.rs"]
mod tests;

fn team_side_has(conn: &rusqlite::Connection, l: &links::Link, ws: &str) -> bool {
    if l.team_lead_workspace_id == ws {
        return true;
    }
    l.instance_id
        .as_deref()
        .and_then(|i| ledger::get(conn, i))
        .is_some_and(|i| i.members.iter().any(|m| m.workspace_id == ws && m.status == "live"))
}
