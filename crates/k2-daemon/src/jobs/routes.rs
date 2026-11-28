//! `/cli/jobs/*` — `k2 job` (prd-vault-gaps-v1 item 5).
//!
//! Callers (`vault::actor`):
//! - the owner token and Owner/Admin logins: any workspace (name it);
//!   `pause --all` / `resume --all` are theirs only;
//! - an agent or K2 shell-tab passport: its own workspace only (Q14: an
//!   agent may add jobs without a person; every add, edit and removal posts
//!   a line on the workspace's Thread and shows in `k2 job list`);
//! - a job run's own passport: refused (a job never makes jobs);
//! - Member logins: read only (prd-heartbeat-when-v1 §6, K2 Design Q4):
//!   `list` (every workspace's too), `show` and `logs` (redacted); every
//!   write refuses them as before;
//! - app passes, API keys: refused.
//!
//! Every POST route is on the dispatcher's POST list and 405s a GET
//! (`require_post`, mirrored by `route_policy`).

use std::collections::HashMap;

use chrono::Utc;
use k2_core::jobs::{self as store, Job, JobEdit, JobError, NewJob, Schedule};
use k2_vault::{Actor, Consumer, ConsumerKind, Role, SecretStore, VaultError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::vault::actor::VaultCaller;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::cli_name;

pub const LIST: &str = "/cli/jobs/list";
pub const SHOW: &str = "/cli/jobs/show";
pub const LOGS: &str = "/cli/jobs/logs";
pub const ADD: &str = "/cli/jobs/add";
pub const EDIT: &str = "/cli/jobs/edit";
pub const RUN: &str = "/cli/jobs/run";
pub const ENABLE: &str = "/cli/jobs/enable";
pub const DISABLE: &str = "/cli/jobs/disable";
pub const KILL: &str = "/cli/jobs/kill";
pub const REMOVE: &str = "/cli/jobs/remove";
pub const PAUSE: &str = "/cli/jobs/pause";
pub const RESUME: &str = "/cli/jobs/resume";

pub const GET_ROUTES: &[&str] = &[LIST, SHOW, LOGS];
pub const POST_ROUTES: &[&str] = &[ADD, EDIT, RUN, ENABLE, DISABLE, KILL, REMOVE, PAUSE, RESUME];

/// Bodies are small JSON (an argv is at most 16 KiB).
pub const MAX_BODY: usize = 32 * 1024;
/// `logs` returns at most this much of a log (the tail).
const LOGS_MAX: usize = 256 * 1024;

pub fn is_route(path: &str) -> bool {
    GET_ROUTES.contains(&path) || POST_ROUTES.contains(&path)
}

pub fn is_post_route(path: &str) -> bool {
    POST_ROUTES.contains(&path)
}

pub fn refuse(status: u16, code: &str, hint: &str) -> CliResponse {
    let status = match status {
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        _ => "500 Internal Server Error",
    };
    CliResponse { status, content_type: "application/json", body: json!({ "error": { "code": code, "hint": hint } }).to_string() }
}

pub fn too_large() -> CliResponse {
    refuse(413, "body_too_large", "job requests are at most 32 KiB")
}

fn err(code: &'static str, status: u16, hint: impl Into<String>) -> JobError {
    JobError::new(code, status, hint)
}

/// Who is calling, in job terms.
#[derive(Debug, Clone)]
enum Who {
    /// The owner token or an Owner/Admin login.
    Person { stamp: String, label: String },
    /// An agent or shell-tab passport: its own workspace.
    Agent { workspace_id: String, stamp: String },
    /// A Member login: reads any workspace's jobs (name it), changes none.
    Reader,
}

impl Who {
    fn stamp(&self) -> &str {
        match self {
            Who::Person { stamp, .. } | Who::Agent { stamp, .. } => stamp,
            Who::Reader => "",
        }
    }
    fn label(&self) -> String {
        match self {
            Who::Person { label, .. } => label.clone(),
            Who::Agent { .. } => "this workspace's agent".into(),
            Who::Reader => String::new(),
        }
    }
    /// May it add, change, run, stop or remove jobs (in its workspace)?
    fn can_manage(&self) -> bool {
        !matches!(self, Who::Reader)
    }
    /// May it pause or resume every job?
    fn can_pause_all(&self) -> bool {
        matches!(self, Who::Person { .. })
    }
}

const FORBIDDEN_HINT: &str = "jobs are for the owner, an admin, or a workspace's own agent";

/// Every route but `list`, `show` and `logs` changes something.
fn read_only_route(path: &str) -> bool {
    GET_ROUTES.contains(&path)
}

fn who(c: &VaultCaller) -> Result<Who, JobError> {
    if c.is_job() {
        return Err(err("job_cannot_manage_jobs", 403, "a job run can't add, change or run jobs; its workspace's agent or a person can"));
    }
    match &c.actor {
        Actor::Owner => Ok(Who::Person { stamp: "owner".into(), label: "the owner".into() }),
        Actor::Login { username, role: Role::Owner | Role::Admin } => {
            Ok(Who::Person { stamp: c.actor.stamp(), label: username.clone() })
        }
        Actor::Agent(a) => Ok(Who::Agent { workspace_id: a.workspace_id.clone(), stamp: c.actor.stamp() }),
        Actor::Login { role: Role::Member, .. } => Ok(Who::Reader),
        _ => Err(err("forbidden", 403, FORBIDDEN_HINT)),
    }
}

/// `who`, then a Member login only on the read routes.
fn who_for(c: &VaultCaller, path: &str) -> Result<Who, JobError> {
    let w = who(c)?;
    if !w.can_manage() && !read_only_route(path) {
        return Err(err("forbidden", 403, FORBIDDEN_HINT));
    }
    Ok(w)
}

/// Another door that makes or changes a job (a wake-when heartbeat's
/// check, prd-heartbeat-when-v1 §6) asks here, so it applies exactly the
/// rules `path` (`ADD`, `EDIT`, `RUN`) applies: the same `who_for` and
/// `workspace` checks, never a copy. `Ok`: (the workspace id, the stamp a
/// job records as its author).
pub(crate) fn writer(c: &VaultCaller, path: &str, given_ws: Option<&str>) -> Result<(String, String), JobError> {
    let w = who_for(c, path)?;
    let ws = workspace(&w, given_ws)?;
    Ok((ws, w.stamp().to_string()))
}

/// A workspace as people name it (handle, folder or id) → `projects.id`.
fn resolve_ws(given: &str) -> Option<String> {
    let g = given.trim();
    if g.is_empty() {
        return None;
    }
    if crate::vault::workspace_path(g).is_some() {
        return Some(g.to_string());
    }
    crate::vault::workspace_id(g)
}

/// The workspace a request acts on.
fn workspace(w: &Who, given: Option<&str>) -> Result<String, JobError> {
    let given = given.map(str::trim).filter(|s| !s.is_empty());
    match w {
        Who::Agent { workspace_id, .. } => {
            if let Some(g) = given {
                if resolve_ws(g).as_deref() != Some(workspace_id.as_str()) {
                    return Err(err("job_not_yours", 403, "an agent manages its own workspace's jobs only"));
                }
            }
            Ok(workspace_id.clone())
        }
        Who::Person { .. } | Who::Reader => {
            let g = given.ok_or_else(|| err("workspace_required", 400, "name the workspace: --workspace <name>"))?;
            resolve_ws(g).ok_or_else(|| err("no_such_workspace", 404, format!("no workspace named {g} (run from its folder or pass --workspace <name>)")))
        }
    }
}

/// `list --all`: people (the owner, Owner/Admin and Member logins), not
/// an agent.
fn list_all_allowed(w: &Who) -> Result<(), JobError> {
    match w {
        Who::Person { .. } | Who::Reader => Ok(()),
        Who::Agent { .. } => Err(err("owner_only", 403, "listing every workspace's jobs is for people: the owner, an admin or a member")),
    }
}

fn people_only(w: &Who) -> Result<(), JobError> {
    match w {
        Who::Person { .. } => Ok(()),
        Who::Agent { .. } | Who::Reader => Err(err("owner_only", 403, "pausing every job is for the owner or an admin")),
    }
}

/// A wake-when heartbeat's check job (prd-heartbeat-when-v1 §3.2) is
/// changed through its heartbeat, never as a job: `show`, `logs`, `run`
/// (check now) and `kill` work; edit, on/off, pause and removal are 409
/// `paired_check`.
fn refuse_paired(job: &Job) -> Result<(), JobError> {
    let paired = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::heartbeats::checks::paired_heartbeat_for_job(&conn, &job.id).map_err(|e| err("db_error", 500, format!("job store: {e}")))?
    };
    match paired {
        Some(p) => Err(err(
            "paired_check",
            409,
            format!(
                "{} is {}'s check. Change it with {CLI_NAME} heartbeat edit {} (disable, remove)",
                job.name, p.heartbeat_name, p.heartbeat_name
            ),
        )),
        None => Ok(()),
    }
}

fn find(ws: &str, name: Option<&str>) -> Result<Job, JobError> {
    let name = name.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| err("name_required", 400, "which job? give its name"))?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::get_by_name(&conn, ws, name)?.ok_or_else(|| err("no_such_job", 404, format!("no job named {name} here ({CLI_NAME} job list)")))
}

// ── vault glue (`k2 vault grant NAME --to job:<name>`) ──────────────

/// `job:<name>` (the caller's workspace) or `job:<workspace>/<name>` →
/// (workspace id, job id). The job must exist.
pub fn job_for_grant(c: &VaultCaller, id: &str) -> Result<(String, String), VaultError> {
    let (ws, name) = match id.rsplit_once('/') {
        Some((w, n)) => {
            let ws = resolve_ws(w).ok_or_else(|| VaultError::not_found(format!("no workspace named {w}")))?;
            (ws, n.to_string())
        }
        None => {
            let ws = c
                .workspace_id()
                .map(str::to_string)
                .ok_or_else(|| VaultError::bad_request("bad_consumer", "name the job's workspace: job:<workspace>/<name>"))?;
            (ws, id.to_string())
        }
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let job = store::get_by_name(&conn, &ws, &name)
        .map_err(|e| VaultError::internal(e.hint))?
        .ok_or_else(|| VaultError::not_found(format!("no job named {name} ({CLI_NAME} job add first)")))?;
    Ok((ws, job.id))
}

/// How people see a job grant: `job:collect` in the caller's workspace,
/// else `job:<workspace>/collect`; a removed job's leftover grant says so.
pub fn grant_label(c: &VaultCaller, consumer: &Consumer) -> String {
    let Some((ws, job_id)) = consumer.id.split_once('/') else { return consumer.label() };
    let db = k2_core::db::shared();
    let name = {
        let conn = db.lock();
        store::get(&conn, job_id).ok().flatten().map(|j| j.name)
    };
    match name {
        Some(n) if c.workspace_id() == Some(ws) => format!("job:{n}"),
        Some(n) => format!("job:{}/{n}", crate::vault::workspace_label(ws)),
        None => format!("job:{job_id} (removed)"),
    }
}

/// The job's vault grants (names only), for `show`.
pub(crate) fn job_grants(job: &Job) -> Vec<Value> {
    let Ok(v) = crate::vault::get() else { return vec![] };
    v.grants_to(&Consumer::job(&job.workspace_id, &job.id))
        .unwrap_or_default()
        .into_iter()
        .map(|(g, name)| json!({ "secret": name, "delivery": g.delivery.as_str(), "envName": g.env_name, "fileName": g.file_name }))
        .collect()
}

/// A removed job's grants go with it (as K2, not the caller).
pub(crate) fn revoke_job_grants(job: &Job) -> usize {
    let Ok(v) = crate::vault::get() else { return 0 };
    let sys = Actor::System("jobs".into());
    let mut n = 0;
    for (g, _) in v.grants_to(&Consumer::job(&job.workspace_id, &job.id)).unwrap_or_default() {
        if g.consumer.kind == ConsumerKind::Job && v.revoke(&g.id, &sys).is_ok() {
            n += 1;
        }
    }
    n
}

// ── views ───────────────────────────────────────────────────────────

pub(crate) fn argv_line(argv: &[String]) -> String {
    let parts: Vec<String> = argv
        .iter()
        .map(|a| {
            if !a.is_empty() && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./=:@%+,".contains(&b)) {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', "'\\''"))
            }
        })
        .collect();
    crate::vault::redact_str(&parts.join(" "))
}

fn run_json(r: &store::Run) -> Value {
    json!({
        "id": r.id,
        "startedAt": r.started_at,
        "endedAt": r.ended_at,
        "outcome": r.outcome,
        "trigger": r.trigger,
        "exitCode": r.exit_code,
        "bytes": r.bytes,
        "startedBy": r.started_by,
        // 0342: who stopped a killed run; the slot a skipped row stands for.
        "stoppedBy": r.stopped_by,
        "slotAt": r.slot_at,
        // Why a run couldn't start (the log's one line), for "Couldn't start: …".
        "startError": start_error(r),
        "hasLog": r.log_path.is_some(),
    })
}

/// The runner's own line in a `spawn_failed` run's log.
const START_ERROR_PREFIX: &str = "[k2] the job didn't start: ";

/// That line's reason, redacted, or `None`.
fn start_error(r: &store::Run) -> Option<String> {
    if r.outcome != "spawn_failed" {
        return None;
    }
    let mut buf = vec![0u8; 2048];
    let n = {
        use std::io::Read;
        let mut f = std::fs::File::open(r.log_path.as_deref()?).ok()?;
        f.read(&mut buf).ok()?
    };
    let text = String::from_utf8_lossy(&buf[..n]).into_owned();
    let line = text.lines().next()?.strip_prefix(START_ERROR_PREFIX)?.trim().to_string();
    (!line.is_empty()).then(|| crate::vault::redact_str(&line))
}

fn job_json(job: &Job, runs: usize) -> Value {
    let db = k2_core::db::shared();
    let (recent, paused) = {
        let conn = db.lock();
        (store::list_runs(&conn, &job.id, runs.max(1)).unwrap_or_default(), store::paused(&conn).map(|p| p.0).unwrap_or(false))
    };
    let next = if job.enabled && !paused { store::next_slot(&job.schedule, job.anchor(), Utc::now()).map(store::ts) } else { None };
    let live = Live { workspace: crate::vault::workspace_label(&job.workspace_id), running: crate::jobs::running_run(&job.id), next };
    job_view(job, &recent, runs, live)
}

/// What a job's view reads from outside its row.
struct Live {
    workspace: String,
    running: Option<String>,
    next: Option<String>,
}

/// A job as every reply shows it (list, show, add, edit, enable). Every
/// text that came from the job's owner goes through the vault redactor
/// (Steward, 0.46.19): the command, each argument and the folder; a run's
/// start error is redacted in `run_json`. Names and stamps leave as they are.
fn job_view(job: &Job, recent: &[store::Run], runs: usize, live: Live) -> Value {
    let redact = crate::vault::redact_str;
    let mut v = json!({
        "id": job.id,
        "name": job.name,
        "workspaceId": job.workspace_id,
        "workspace": live.workspace,
        "schedule": job.schedule.describe(),
        // 0.46.19: the schedule in words (`k2_core::schedule_text`).
        "scheduleText": k2_core::schedule_text::for_job(&job.schedule),
        "command": argv_line(&job.argv),
        "argv": job.argv.iter().map(|a| redact(a)).collect::<Vec<_>>(),
        "cwd": redact(&job.cwd),
        "timeoutSecs": job.timeout_secs,
        "enabled": job.enabled,
        "createdBy": job.created_by,
        "createdAt": job.created_at,
        "updatedBy": job.updated_by,
        "updatedAt": job.updated_at,
        "running": live.running,
        "next": live.next,
        "lastRun": recent.first().map(run_json),
    });
    if runs > 1 {
        v["runs"] = Value::Array(recent.iter().map(run_json).collect());
    }
    // Only a wake-when check carries `wakes` (absent on plain jobs).
    if let Some(wakes) = crate::jobs::wakes_for(job) {
        v["wakes"] = wakes;
    }
    v
}

/// The `logs` reply. The log on disk was written through the redactor;
/// it is redacted again here, so a secret added to the vault after the run
/// is hidden too. Two flags (vs-live V34): `truncated` = this reply is the
/// log's last 256 KiB; `capped` = the run wrote more than the log keeps
/// (its first 1 MiB).
fn logs_reply(job: &Job, run: &store::Run, tail: &str, truncated: bool) -> Value {
    let capped = run.bytes > super::runner::LOG_CAP_BYTES;
    json!({ "job": job.name, "run": run_json(run), "log": crate::vault::redact_str(tail), "truncated": truncated, "capped": capped })
}

/// `show` sends this many runs by default; `runs=` asks for 1 to 50.
const SHOW_RUNS_DEFAULT: usize = 10;
const SHOW_RUNS_MAX: usize = 50;

/// `runs=` for `show`: a number from 1 to 50 (more is 50), else 400.
fn runs_param(given: Option<&str>) -> Result<usize, JobError> {
    match given.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(SHOW_RUNS_DEFAULT),
        Some(s) => match s.parse::<usize>() {
            Ok(n) if n >= 1 => Ok(n.min(SHOW_RUNS_MAX)),
            _ => Err(err("bad_runs", 400, format!("runs is how many runs to show: 1 to {SHOW_RUNS_MAX}"))),
        },
    }
}

/// `list?runs=` asks for at most this many runs per job.
const LIST_RUNS_MAX: usize = 20;

/// A job view whose `runs` holds exactly its `n` newest runs (`job_json`
/// adds the list from 2 up, so it was asked for with at least 2).
fn with_runs(mut v: Value, n: usize) -> Value {
    let kept: Vec<Value> = v["runs"].as_array().cloned().unwrap_or_default().into_iter().take(n).collect();
    v["runs"] = Value::Array(kept);
    v
}

/// What the caller may do, for clients that hide what they can't use.
fn powers(w: &Who, v: &mut Value) {
    v["canManage"] = Value::Bool(w.can_manage());
    v["canPauseAll"] = Value::Bool(w.can_pause_all());
}

/// The Thread line for an add / edit / removal (Q14), plus an Access
/// Audit row (Settings → Logs) that is written even when the workspace has
/// no pinned Thread yet.
/// A notice's `actor` (`systemNotice.actor`, shaped like `doneBy`) from an
/// audit stamp: the owner token (`owner`, `owner-token`), a login
/// (`connect:<u>`, `user:<u>`), an agent or its K2 shell (`agent:<ws>[/s]`,
/// `shell:<ws>`: `login` is the workspace's handle), K2 itself (`system:…`).
pub(crate) fn notice_actor(stamp: &str) -> k2_core::overlay::PostAuthor {
    use k2_core::overlay::PostAuthor;
    if stamp == "owner" || stamp == "owner-token" {
        return PostAuthor::owner();
    }
    if let Some(u) = stamp.strip_prefix("connect:").or_else(|| stamp.strip_prefix("user:")) {
        return PostAuthor::user(u);
    }
    if let Some(rest) = stamp.strip_prefix("agent:").or_else(|| stamp.strip_prefix("shell:")) {
        let ws = rest.split('/').next().unwrap_or(rest);
        return PostAuthor::agent(&crate::vault::workspace_label(ws));
    }
    if stamp.starts_with("system:") || stamp == "daemon" {
        return PostAuthor::system();
    }
    PostAuthor { kind: k2_core::overlay::doc::AUTHOR_UNKNOWN.to_string(), login: stamp.to_string(), name: None }
}

/// A job's notice: its code, the job's name and who did it.
pub(crate) fn job_notice(code: &str, job_name: &str, stamp: &str) -> k2_core::overlay::SystemNotice {
    k2_core::overlay::SystemNotice::info(code).about(job_name, notice_actor(stamp))
}

/// A secret shared with a job (a person's share, or an agent's share of its
/// own secret): its own code, so a client never groups it with the job's
/// add and edit lines.
pub(crate) fn grant_added_notice(job_name: &str, stamp: &str) -> k2_core::overlay::SystemNotice {
    job_notice("job.grant_added", job_name, stamp)
}

/// An edit that asks for the job's secrets again: its own line and code
/// beside the edit's `job.changed` line, never grouped. Written by K2.
pub(crate) fn secrets_paused_notice(job_name: &str) -> k2_core::overlay::SystemNotice {
    job_notice("job.secrets_paused", job_name, "system:jobs")
}

/// What became of a change's Thread line: `posted` (or not: no Thread),
/// or `grouped` into the same actor's open group for this job
/// (`note_group`). Every change keeps its own Access Audit row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Line {
    Posted(bool),
    Grouped,
}

impl Line {
    fn posted(self) -> bool {
        matches!(self, Line::Posted(true))
    }
    fn word(self) -> &'static str {
        match self {
            Line::Posted(_) => "posted",
            Line::Grouped => "grouped",
        }
    }
}

/// The add / edit / removal line. `at_once`: an edit that asks for the
/// job's secrets again (posted, never grouped). A removal always posts.
fn note(job: &Job, w: &Who, verb: &str, at_once: bool) -> Line {
    crate::vault::auth_audit(
        &format!("job-{verb}"),
        w.stamp(),
        &format!("ok {}/{} {}", crate::vault::workspace_label(&job.workspace_id), job.name, job.schedule.describe()),
        "-",
    );
    if verb == "removed" {
        // The job's open groups say what they folded first.
        for g in super::note_group::close_job(&job.id) {
            super::note_group::summary_for(&g, job);
        }
    } else if super::note_group::decide(&job.workspace_id, &job.id, w.stamp(), &w.label(), at_once) == super::note_group::Decision::Folded {
        return Line::Grouped;
    }
    let Some(path) = crate::vault::workspace_path(&job.workspace_id) else { return Line::Posted(false) };
    // The sentence about secrets only when the job has any.
    let secrets = if job_grants(job).is_empty() {
        String::new()
    } else {
        format!(" It runs unattended with only the secrets granted to job:{}.", job.name)
    };
    let body = match verb {
        "removed" => format!("{PRODUCT_NAME}: job **{}** removed by {}.", job.name, w.label()),
        _ => format!(
            "{PRODUCT_NAME}: job **{}** {verb} by {}: {}, runs `{}` (timeout {}).{secrets} `{CLI_NAME} job disable {}` stops it.",
            job.name,
            w.label(),
            job.schedule.describe(),
            argv_line(&job.argv),
            store::human_secs(job.timeout_secs),
            job.name
        ),
    };
    match crate::overlay_routes::post_workspace_note(&path, &body, "k2-job", job_notice(&format!("job.{verb}"), &job.name, w.stamp())) {
        Ok(()) => Line::Posted(true),
        Err(e) => {
            k2_core::log_debug!("[jobs] Thread note for {}: {e}", job.name);
            Line::Posted(false)
        }
    }
}

/// A secret shared with a job: one line at once (never grouped), and its
/// Access Audit row.
pub(crate) fn grant_note(consumer: &Consumer, secret: &str, delivery: &str, actor: &Actor) -> bool {
    let Some((ws, job_id)) = consumer.id.split_once('/') else { return false };
    let job = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get(&conn, job_id).ok().flatten()
    };
    let Some(job) = job else { return false };
    crate::vault::auth_audit("job-grant", &actor.stamp(), &format!("ok {}/{} {secret} as {delivery}", crate::vault::workspace_label(ws), job.name), "-");
    let who = match actor {
        Actor::Agent(_) => "this workspace's agent".to_string(),
        Actor::Owner => "the owner".to_string(),
        other => other.stamp(),
    };
    let Some(path) = crate::vault::workspace_path(ws) else { return false };
    let body = format!("{PRODUCT_NAME}: secret {secret} shared with job **{}** ({delivery}) by {who}.", job.name);
    crate::overlay_routes::post_workspace_note(&path, &body, "k2-job", grant_added_notice(&job.name, &actor.stamp())).is_ok()
}

/// The person's line when an edit's secrets wait for their confirm (it is
/// in the Access Audit too).
pub(crate) fn held_note(job: &Job, held: &[super::confirm_again::Held]) -> bool {
    let names: Vec<&str> = held.iter().map(|h| h.secret.as_str()).collect();
    crate::vault::auth_audit("job-grants-held", "jobs", &format!("ok {}/{} {}", crate::vault::workspace_label(&job.workspace_id), job.name, names.join(",")), "-");
    let Some(path) = crate::vault::workspace_path(&job.workspace_id) else { return false };
    let body = format!("{PRODUCT_NAME}: job **{}**: {}", job.name, super::confirm_again::sentence(&job.name, held));
    crate::overlay_routes::post_workspace_note(&path, &body, "k2-job", secrets_paused_notice(&job.name)).is_ok()
}

// ── handlers ────────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body {
    workspace: Option<String>,
    name: Option<String>,
    every: Option<String>,
    cron: Option<String>,
    timeout: Option<String>,
    cwd: Option<String>,
    argv: Option<Vec<String>>,
    #[serde(default)]
    all: bool,
}

fn parse_body(body: &[u8]) -> Result<Body, JobError> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(Body::default());
    }
    serde_json::from_slice(body).map_err(|_| err("bad_json", 400, "bad request body"))
}

fn schedule_of(b: &Body) -> Result<Option<Schedule>, JobError> {
    match (b.every.as_deref().filter(|s| !s.is_empty()), b.cron.as_deref().filter(|s| !s.is_empty())) {
        (Some(_), Some(_)) => Err(err("bad_schedule", 400, "give --every or --cron, not both")),
        (Some(e), None) => Ok(Some(Schedule::parse_every(e)?)),
        (None, Some(c)) => Ok(Some(Schedule::parse_cron(c)?)),
        (None, None) => Ok(None),
    }
}

pub fn handle(path: &str, caller: Result<VaultCaller, VaultError>, body: &[u8], params: &HashMap<String, String>) -> CliResponse {
    let c = match caller {
        Ok(c) => c,
        Err(e) => return refuse(e.status, e.code, &e.hint),
    };
    match dispatch(path, &c, body, params) {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) => refuse(e.status, e.code, &e.hint),
    }
}

fn dispatch(path: &str, c: &VaultCaller, body: &[u8], params: &HashMap<String, String>) -> Result<Value, JobError> {
    let w = who_for(c, path)?;
    let db = k2_core::db::shared();
    let now = Utc::now();
    let p = |k: &str| params.get(k).map(String::as_str);
    match path {
        LIST => {
            let all = matches!(p("all"), Some("1" | "true"));
            let ws = if all {
                list_all_allowed(&w)?;
                None
            } else {
                Some(workspace(&w, p("workspace"))?)
            };
            // A wake-when heartbeat's check is listed with its heartbeat,
            // not here (unless `checks=1`).
            let checks = matches!(p("checks"), Some("1" | "true"));
            // `runs=N` (1–20): each job carries its N newest runs too, so
            // Settings → Jobs builds its Recent runs from one request.
            let runs = match p("runs").filter(|s| !s.trim().is_empty()) {
                Some(r) => Some(runs_param(Some(r))?.min(LIST_RUNS_MAX)),
                None => None,
            };
            let (jobs, paused) = {
                let conn = db.lock();
                (store::list(&conn, ws.as_deref())?, store::paused(&conn)?)
            };
            let view = |j: &Job| match runs {
                Some(n) => with_runs(job_json(j, n.max(2)), n),
                None => job_json(j, 1),
            };
            let mut v = json!({
                "jobs": jobs.iter().filter(|j| checks || !crate::jobs::is_paired_check(j)).map(view).collect::<Vec<_>>(),
                "paused": paused.0,
                "pausedBy": if paused.0 { Some(paused.1) } else { None },
                "pausedAt": if paused.0 { paused.2 } else { None },
            });
            powers(&w, &mut v);
            Ok(v)
        }
        SHOW => {
            let ws = workspace(&w, p("workspace"))?;
            let runs = runs_param(p("runs"))?;
            let job = find(&ws, p("name"))?;
            let mut v = with_runs(job_json(&job, runs.max(2)), runs);
            v["grants"] = Value::Array(job_grants(&job));
            let mut out = json!({ "job": v });
            powers(&w, &mut out);
            Ok(out)
        }
        LOGS => {
            let ws = workspace(&w, p("workspace"))?;
            let job = find(&ws, p("name"))?;
            let run = {
                let conn = db.lock();
                match p("run").filter(|s| !s.is_empty()) {
                    Some(id) => store::get_run(&conn, id)?.filter(|r| r.job_id == job.id),
                    None => store::list_runs(&conn, &job.id, 50)?.into_iter().find(|r| r.log_path.is_some()),
                }
            };
            let run = run.ok_or_else(|| err("no_such_run", 404, format!("{} has no run log yet", job.name)))?;
            let text = match &run.log_path {
                Some(lp) => read_tail(lp)?,
                None => (String::new(), false),
            };
            Ok(logs_reply(&job, &run, &text.0, text.1))
        }
        ADD => {
            let b = parse_body(body)?;
            let ws = workspace(&w, b.workspace.as_deref())?;
            let schedule = schedule_of(&b)?.ok_or_else(|| err("schedule_required", 400, "when does it run? --every 15m or --cron '*/15 * * * *'"))?;
            let timeout = match b.timeout.as_deref().filter(|s| !s.is_empty()) {
                Some(t) => store::parse_timeout(t)?,
                None => store::DEFAULT_TIMEOUT_SECS,
            };
            let argv = b.argv.clone().unwrap_or_default();
            let cwd = b.cwd.clone().unwrap_or_default();
            check_cwd(&ws, &cwd)?;
            let job = {
                let conn = db.lock();
                store::insert(
                    &conn,
                    NewJob {
                        workspace_id: ws,
                        name: b.name.clone().unwrap_or_default().trim().to_string(),
                        schedule,
                        argv,
                        cwd,
                        timeout_secs: timeout,
                        created_by: w.stamp().to_string(),
                    },
                    now,
                )?
            };
            let line = note(&job, &w, "added", false);
            super::events::changed(&job.workspace_id);
            Ok(json!({ "ok": true, "job": job_json(&job, 1), "threadNote": line.posted(), "threadLine": line.word() }))
        }
        EDIT => {
            let b = parse_body(body)?;
            let ws = workspace(&w, b.workspace.as_deref())?;
            let job = find(&ws, b.name.as_deref())?;
            refuse_paired(&job)?;
            let timeout = match b.timeout.as_deref().filter(|s| !s.is_empty()) {
                Some(t) => Some(store::parse_timeout(t)?),
                None => None,
            };
            if let Some(cwd) = &b.cwd {
                check_cwd(&ws, cwd)?;
            }
            let before = job.clone();
            let e = JobEdit { schedule: schedule_of(&b)?, argv: b.argv.clone().filter(|a| !a.is_empty()), cwd: b.cwd.clone(), timeout_secs: timeout };
            let job = {
                let conn = db.lock();
                store::edit(&conn, &job.id, e, w.stamp(), now)?
            };
            // What it runs changed: its secrets wait for a person's confirm.
            let held = if super::confirm_again::runs_changed(&before, &job) { super::confirm_again::hold(&job) } else { vec![] };
            let line = note(&job, &w, "changed", !held.is_empty());
            if !held.is_empty() {
                held_note(&job, &held);
            }
            super::events::changed(&job.workspace_id);
            let mut v = json!({ "ok": true, "job": job_json(&job, 1), "threadNote": line.posted(), "threadLine": line.word() });
            if !held.is_empty() {
                v["grantsSuspended"] = super::confirm_again::json(&job.name, &held);
            }
            Ok(v)
        }
        RUN => {
            let b = parse_body(body)?;
            let ws = workspace(&w, b.workspace.as_deref())?;
            let job = find(&ws, b.name.as_deref())?;
            if !job.enabled {
                return Err(err("job_disabled", 409, format!("{} is off ({CLI_NAME} job enable {})", job.name, job.name)));
            }
            let paused = store::paused(&db.lock())?.0;
            if paused {
                return Err(err("jobs_paused", 409, concat!("every job is paused (", cli_name!(), " job resume --all, people only)")));
            }
            let run = crate::jobs::start_run(&job, "manual", w.stamp())?;
            Ok(json!({ "ok": true, "job": job.name, "run": run }))
        }
        ENABLE | DISABLE => {
            let b = parse_body(body)?;
            let ws = workspace(&w, b.workspace.as_deref())?;
            let job = find(&ws, b.name.as_deref())?;
            refuse_paired(&job)?;
            let job = {
                let conn = db.lock();
                store::set_enabled(&conn, &job.id, path == ENABLE, w.stamp(), now)?
            };
            super::events::changed(&job.workspace_id);
            Ok(json!({ "ok": true, "job": job_json(&job, 1) }))
        }
        KILL => {
            let b = parse_body(body)?;
            let ws = workspace(&w, b.workspace.as_deref())?;
            let job = find(&ws, b.name.as_deref())?;
            let run = crate::jobs::kill(&job.id, w.stamp()).ok_or_else(|| err("not_running", 409, format!("{} isn't running", job.name)))?;
            Ok(json!({ "ok": true, "job": job.name, "run": run }))
        }
        REMOVE => {
            let b = parse_body(body)?;
            let ws = workspace(&w, b.workspace.as_deref())?;
            let job = find(&ws, b.name.as_deref())?;
            refuse_paired(&job)?;
            let killed = crate::jobs::kill(&job.id, w.stamp());
            let logs = {
                let conn = db.lock();
                store::remove(&conn, &job.id)?
            };
            for l in logs {
                let _ = std::fs::remove_file(l);
            }
            let revoked = revoke_job_grants(&job);
            super::confirm_again::forget(&job.id);
            let line = note(&job, &w, "removed", true);
            super::events::changed(&job.workspace_id);
            Ok(json!({ "ok": true, "removed": job.name, "killedRun": killed, "grantsRevoked": revoked, "threadNote": line.posted(), "threadLine": line.word() }))
        }
        PAUSE | RESUME => {
            let b = parse_body(body)?;
            if b.all {
                people_only(&w)?;
                let conn = db.lock();
                store::set_paused(&conn, path == PAUSE, w.stamp(), now)?;
                drop(conn);
                // Every workspace's jobs (an empty path and id).
                super::events::changed("");
                return Ok(json!({ "ok": true, "paused": path == PAUSE }));
            }
            // `pause NAME` / `resume NAME` = disable / enable.
            let ws = workspace(&w, b.workspace.as_deref())?;
            let job = find(&ws, b.name.as_deref())?;
            refuse_paired(&job)?;
            let job = {
                let conn = db.lock();
                store::set_enabled(&conn, &job.id, path == RESUME, w.stamp(), now)?
            };
            super::events::changed(&job.workspace_id);
            Ok(json!({ "ok": true, "job": job_json(&job, 1) }))
        }
        _ => Err(err("not_found", 404, "no such job route")),
    }
}

/// A `--cwd` must be a folder inside the workspace now (checked again at
/// every run).
pub(crate) fn check_cwd(ws: &str, cwd: &str) -> Result<(), JobError> {
    let root = crate::vault::workspace_path(ws).ok_or_else(|| err("workspace_missing", 409, "the workspace folder isn't there"))?;
    super::runner::run_dir(std::path::Path::new(&root), cwd).map(|_| ())
}

/// The last [`LOGS_MAX`] bytes of a log, on a char boundary.
fn read_tail(path: &str) -> Result<(String, bool), JobError> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((String::new(), false)),
        Err(e) => return Err(err("log_unreadable", 500, format!("log: {}", e.kind()))),
    };
    if bytes.len() <= LOGS_MAX {
        return Ok((String::from_utf8_lossy(&bytes).into_owned(), false));
    }
    let tail = &bytes[bytes.len() - LOGS_MAX..];
    Ok((String::from_utf8_lossy(tail).into_owned(), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(ws: &str, sid: &str) -> VaultCaller {
        VaultCaller {
            actor: Actor::Agent(k2_vault::AgentActor {
                workspace_id: ws.into(),
                session_id: Some(sid.into()),
                shell: false,
                vault_manage: false,
            }),
            channel: crate::vault::actor::Channel::Plain,
            session_id: Some(sid.into()),
        }
    }

    fn login(role: Role) -> VaultCaller {
        VaultCaller {
            actor: Actor::Login { username: "m".into(), role },
            channel: crate::vault::actor::Channel::Login,
            session_id: None,
        }
    }

    #[test]
    fn job_passports_are_refused_and_members_only_read() {
        let job = agent("ws-1", "job-run-1");
        assert_eq!(who(&job).expect_err("job").code, "job_cannot_manage_jobs");
        assert_eq!(who_for(&job, LIST).expect_err("job reads").code, "job_cannot_manage_jobs");
        assert!(matches!(who(&agent("ws-1", "s-1")).expect("agent"), Who::Agent { .. }));
        let owner = VaultCaller { actor: Actor::Owner, channel: crate::vault::actor::Channel::Plain, session_id: None };
        assert!(matches!(who(&owner).expect("owner"), Who::Person { .. }));

        // prd-heartbeat-when-v1 §6 (K2 Design Q4): a Member login reads
        // list, show and logs, and every write refuses it as before.
        let member = login(Role::Member);
        assert!(matches!(who(&member).expect("member"), Who::Reader));
        for path in GET_ROUTES {
            assert!(matches!(who_for(&member, path).unwrap_or_else(|e| panic!("{path}: {e}")), Who::Reader), "{path}");
        }
        for path in POST_ROUTES {
            let e = who_for(&member, path).expect_err(path);
            assert_eq!((e.code, e.status), ("forbidden", 403), "{path}");
            assert_eq!(e.hint, FORBIDDEN_HINT, "{path}: the refusal's words are unchanged");
        }
        assert_eq!(GET_ROUTES, &[LIST, SHOW, LOGS], "the read routes are exactly these three");
        assert_eq!(POST_ROUTES.len(), 9, "every write is on the POST list");
        // An Admin still does everything.
        for path in GET_ROUTES.iter().chain(POST_ROUTES) {
            assert!(matches!(who_for(&login(Role::Admin), path).expect("admin"), Who::Person { .. }), "{path}");
        }
    }

    #[test]
    fn who_may_list_every_workspace_and_pause_all() {
        let reader = Who::Reader;
        let agent_w = Who::Agent { workspace_id: "ws-own".into(), stamp: "agent:ws-own/s".into() };
        let person = Who::Person { stamp: "owner".into(), label: "the owner".into() };
        list_all_allowed(&reader).expect("a member lists every workspace's jobs");
        list_all_allowed(&person).expect("people do");
        assert_eq!(list_all_allowed(&agent_w).expect_err("agent").code, "owner_only");
        assert_eq!(people_only(&reader).expect_err("member pause all").code, "owner_only");
        assert_eq!(workspace(&reader, None).expect_err("must name").code, "workspace_required");

        let powers_of = |w: &Who| {
            let mut v = json!({});
            powers(w, &mut v);
            (v["canManage"].as_bool().expect("canManage"), v["canPauseAll"].as_bool().expect("canPauseAll"))
        };
        assert_eq!(powers_of(&reader), (false, false));
        assert_eq!(powers_of(&agent_w), (true, false));
        assert_eq!(powers_of(&person), (true, true));
    }

    /// A vault secret and a job that carries it everywhere a person could
    /// type one: in an argument, the folder, and what a run printed.
    fn secret_job(name: &str) -> (String, Job, store::Run, k2_vault::fsutil::TestDir) {
        use k2_vault::{Actor as A, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore as _};
        let v = crate::vault::ensure_test_vault();
        let val = format!("k2test_JOBS_UI_{}", uuid::Uuid::new_v4().simple());
        let mut r = PutRequest::new(Namespace::User, Scope::server(), name, Kind::ApiKey);
        r.hosts = vec!["api.example.com".into()];
        v.put(r, SecretBytes::from_slice(val.as_bytes()), &A::Owner).expect("put");
        let job = Job {
            id: "j".into(),
            workspace_id: "ws-1".into(),
            name: "collect".into(),
            schedule: Schedule::Every(900),
            argv: vec!["sh".into(), "-c".into(), format!("curl -H 'Authorization: Bearer {val}' https://api.example.com")],
            cwd: format!("out-{val}"),
            timeout_secs: 600,
            enabled: true,
            created_by: "owner".into(),
            created_at: "2026-11-28T10:00:00Z".into(),
            updated_at: "2026-11-28T10:00:00Z".into(),
            updated_by: "owner".into(),
            anchor_at: "2026-11-28T10:00:00Z".into(),
        };
        let dir = k2_vault::fsutil::TestDir::new("jobs-ui-redact");
        let log = dir.path().join("r.log");
        std::fs::write(&log, format!("{START_ERROR_PREFIX}couldn't start with {val}\n")).expect("log");
        let run = store::Run {
            id: "r".into(),
            job_id: "j".into(),
            started_at: "2026-11-28T10:15:00Z".into(),
            ended_at: Some("2026-11-28T10:15:00Z".into()),
            outcome: "spawn_failed".into(),
            trigger: "schedule".into(),
            exit_code: None,
            log_path: Some(log.display().to_string()),
            bytes: 0,
            pid: None,
            started_by: "daemon".into(),
            stopped_by: None,
            slot_at: None,
        };
        (val, job, run, dir)
    }

    fn live() -> Live {
        Live { workspace: "ws".into(), running: None, next: None }
    }

    /// Steward (0.46.19): `list` (one job's view) never carries a secret
    /// value: the command, every argument, the folder and a run's start
    /// error are `[k2v:NAME]`.
    #[test]
    fn list_view_redacts_every_secret() {
        let (val, job, run, _dir) = secret_job("JOBS_UI_LIST");
        let v = job_view(&job, std::slice::from_ref(&run), 1, live());
        let text = v.to_string();
        assert!(!text.contains(&val), "{text}");
        for (field, got) in [("command", &v["command"]), ("argv", &v["argv"][2]), ("cwd", &v["cwd"]), ("lastRun.startError", &v["lastRun"]["startError"])] {
            assert!(got.as_str().is_some_and(|s| s.contains("[k2v:JOBS_UI_LIST]")), "{field}: {got}");
        }
    }

    /// The same for `show` (the sheet: its runs list).
    #[test]
    fn show_view_redacts_every_secret() {
        let (val, job, run, _dir) = secret_job("JOBS_UI_SHOW");
        let v = with_runs(job_view(&job, std::slice::from_ref(&run), 20, live()), 20);
        let text = v.to_string();
        assert!(!text.contains(&val), "{text}");
        assert!(v["runs"][0]["startError"].as_str().is_some_and(|s| s.contains("[k2v:JOBS_UI_SHOW]")), "{v}");
        assert!(v["command"].as_str().is_some_and(|s| s.contains("[k2v:JOBS_UI_SHOW]")), "{v}");
    }

    /// `logs`: the log is redacted again on the way out (a log written
    /// before the secret was in the vault, or bytes the stream missed).
    #[test]
    fn logs_reply_redacts_the_log() {
        let (val, job, run, _dir) = secret_job("JOBS_UI_LOGS");
        let v = logs_reply(&job, &run, &format!("fetched with token={val}\nok\n"), false);
        let text = v.to_string();
        assert!(!text.contains(&val), "{text}");
        assert_eq!(v["log"], "fetched with token=[k2v:JOBS_UI_LOGS]\nok\n", "{v}");
        assert!(v["run"]["startError"].as_str().is_some_and(|s| s.contains("[k2v:JOBS_UI_LOGS]")), "{v}");
    }

    /// The Thread line for an add or edit (a person's copy of the command)
    /// is the same redacted command line.
    #[test]
    fn the_thread_line_command_is_redacted() {
        let (val, job, _run, _dir) = secret_job("JOBS_UI_NOTE");
        let line = argv_line(&job.argv);
        assert!(!line.contains(&val) && line.contains("[k2v:JOBS_UI_NOTE]"), "{line}");
    }

    #[test]
    fn show_takes_runs_1_to_50() {
        assert_eq!(runs_param(None).expect("default"), 10);
        assert_eq!(runs_param(Some("")).expect("blank"), 10);
        assert_eq!(runs_param(Some("20")).expect("the sheet's 20"), 20);
        assert_eq!(runs_param(Some("1")).expect("one"), 1);
        assert_eq!(runs_param(Some("500")).expect("capped"), 50);
        assert_eq!(runs_param(Some("0")).expect_err("zero").code, "bad_runs");
        assert_eq!(runs_param(Some("-3")).expect_err("negative").code, "bad_runs");
        assert_eq!(runs_param(Some("ten")).expect_err("words").code, "bad_runs");
    }

    #[test]
    fn a_spawn_failed_run_says_why() {
        let dir = std::env::temp_dir().join(format!("k2-job-start-error-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let log = dir.join("r.log");
        std::fs::write(&log, format!("{START_ERROR_PREFIX}couldn't start ./collect.sh: No such file\n")).expect("log");
        let mut r = store::Run {
            id: "r".into(),
            job_id: "j".into(),
            started_at: "2026-11-27T15:00:00Z".into(),
            ended_at: Some("2026-11-27T15:00:00Z".into()),
            outcome: "spawn_failed".into(),
            trigger: "schedule".into(),
            exit_code: None,
            log_path: Some(log.display().to_string()),
            bytes: 0,
            pid: None,
            started_by: "daemon".into(),
            stopped_by: None,
            slot_at: None,
        };
        assert_eq!(start_error(&r).as_deref(), Some("couldn't start ./collect.sh: No such file"));
        let v = run_json(&r);
        assert_eq!(v["startError"], "couldn't start ./collect.sh: No such file");
        assert_eq!(v["stoppedBy"], Value::Null);
        assert_eq!(v["slotAt"], Value::Null);
        r.outcome = "failed".into();
        assert_eq!(start_error(&r), None, "only a run that didn't start has one");
        r.outcome = "killed".into();
        r.stopped_by = Some("login:ann".into());
        assert_eq!(run_json(&r)["stoppedBy"], "login:ann");
        r.outcome = "skipped_missed".into();
        r.slot_at = Some("2026-11-27T03:30:00Z".into());
        assert_eq!(run_json(&r)["slotAt"], "2026-11-27T03:30:00Z");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn agents_stay_in_their_workspace_and_people_name_one() {
        let w = Who::Agent { workspace_id: "ws-own".into(), stamp: "agent:ws-own/s".into() };
        assert_eq!(workspace(&w, None).expect("own"), "ws-own");
        assert_eq!(workspace(&w, Some("")).expect("blank = own"), "ws-own");
        assert_eq!(workspace(&w, Some("somebody-else-entirely")).expect_err("other").code, "job_not_yours");
        assert_eq!(people_only(&w).expect_err("pause all").code, "owner_only");
        let p = Who::Person { stamp: "owner".into(), label: "the owner".into() };
        assert_eq!(workspace(&p, None).expect_err("must name").code, "workspace_required");
        people_only(&p).expect("people may pause all");
    }

    #[test]
    fn argv_lines_quote_what_needs_it() {
        assert_eq!(argv_line(&["./collect.sh".into(), "--since".into(), "15m".into()]), "./collect.sh --since 15m");
        assert_eq!(argv_line(&["sh".into(), "-c".into(), "echo $X | wc -c".into()]), "sh -c 'echo $X | wc -c'");
        assert_eq!(argv_line(&["it's".into()]), "'it'\\''s'");
    }

    #[test]
    fn schedules_are_one_or_the_other() {
        let b = Body { every: Some("15m".into()), cron: Some("* * * * *".into()), ..Default::default() };
        assert_eq!(schedule_of(&b).expect_err("both").code, "bad_schedule");
        let b = Body { every: Some("15m".into()), ..Default::default() };
        assert_eq!(schedule_of(&b).expect("every"), Some(Schedule::Every(900)));
        assert_eq!(schedule_of(&Body::default()).expect("none"), None);
    }
}
