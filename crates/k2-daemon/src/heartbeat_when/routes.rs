//! The `/cli/heartbeat/*` side of wake-when heartbeats (prd-heartbeat-when-v1
//! §3, §4.2, §6). The heartbeat arm calls [`job_guard`] first (a job run's
//! passport may only fire and read heartbeats) and [`intercept`] before its
//! own dispatch: `check`, an add or edit with a check, the `when` object on
//! list and show, a purge's and an archive's pair work. Anything else
//! (`None`) goes on to the heartbeat routes as before.

use std::collections::HashMap;
use std::time::Duration;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::db::schema::AgentHeartbeat;
use k2_core::heartbeats::checks::{self, Verdict};
use k2_core::jobs as store;
use serde_json::{json, Value};

use super::pair::{self, WhenParams};
use super::run::{self, Release};
use super::{view, Refusal};
use crate::cli_response::CliResponse;

/// `POST /cli/heartbeat/check` (`k2 heartbeat signal check NAME [--dry-run]`).
pub const CHECK: &str = "/cli/heartbeat/check";

/// What a job run's passport may reach under `/cli/heartbeat/`: fire, and
/// the reads. Everything else is refused (§6, K2's decision 2).
const JOB_MAY: &[&str] = &[
    "/cli/heartbeat/fire",
    "/cli/heartbeat/launch",
    "/cli/heartbeat/list",
    "/cli/heartbeat/list-archived",
    "/cli/heartbeat/show",
    "/cli/heartbeat/status",
    "/cli/heartbeat/fires-list",
    "/cli/heartbeat/active-session",
    "/cli/heartbeat/scheduler-status",
    "/cli/heartbeat-log",
    "/cli/heartbeat/reminder/list",
    "/cli/heartbeat/reminder/show",
];

/// The job run behind this request's passport: (workspace id, job name).
/// A passport whose run already ended still counts as a job's.
fn job_caller(params: &HashMap<String, String>) -> Option<(String, String)> {
    if let Some(p) = crate::caller_workspace::request_principal() {
        if let Some(name) = p.agent_address.strip_prefix("job:") {
            return Some((p.workspace_uuid, name.to_string()));
        }
    }
    let sid = params.get(crate::caller_workspace::CELL_SESSION_KEY)?;
    if !sid.starts_with(crate::session_token::JOB_SID_PREFIX) {
        return None;
    }
    Some(match crate::jobs::live_run_for_session(sid) {
        Some(l) => (l.workspace_id, l.name),
        None => (String::new(), String::new()),
    })
}

/// A job run's passport: fire and read only; and a check never fires its
/// own heartbeat (it wakes it by exiting 0 and printing what it found).
pub fn job_guard(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    let (ws, job) = job_caller(params)?;
    if !JOB_MAY.contains(&path) {
        return Some(
            Refusal::new(
                403,
                "job_cannot_manage_heartbeats",
                "a job run can fire and read heartbeats, not add, change, pause or remove them, or set reminders; its workspace's agent or a person can (send it a message instead)",
            )
            .response(),
        );
    }
    if matches!(path, "/cli/heartbeat/fire" | "/cli/heartbeat/launch") {
        let name = params.get("name").map(|n| n.rsplit('/').next().unwrap_or(n).trim().to_string()).unwrap_or_default();
        let db = k2_core::db::shared();
        let conn = db.lock();
        let paired = store::get_by_name(&conn, &ws, &job)
            .ok()
            .flatten()
            .and_then(|j| checks::paired_heartbeat_for_job(&conn, &j.id).ok().flatten());
        if paired.is_some_and(|p| p.heartbeat_name == name) {
            return Some(
                Refusal::new(
                    409,
                    "check_fires_itself",
                    format!("your check wakes {name} by exiting 0 and printing what it found; it doesn't fire it (exit 1 when there's nothing new)"),
                )
                .response(),
            );
        }
    }
    None
}

/// What a rename may not carry: anything that changes what runs or when.
const RENAME_REFUSES: &[&str] = &[
    "when", "whenFile", "checkEvery", "checkCron", "cooldown", "timeout", "failAfter", "cwd", "frequency", "spec", "instructions", "argv", "env", "image",
];

/// Who may make or change a pair's check job, or run it: exactly who may
/// do that through `/cli/jobs/*` (§6, no door around jobs). The caller is
/// read as the jobs routes read it and checked by their own `writer` for
/// `route` (`ADD`, `EDIT`, `RUN`) in this workspace: a Member login, an
/// App pass or a job's run is refused here as there. `Ok`: the job's
/// author stamp.
pub(crate) fn job_writer(project_path: &str, params: &HashMap<String, String>, route: &str) -> Result<String, Refusal> {
    let actor = crate::heartbeat_routes::request_actor();
    let caller = if actor.as_deref().is_some_and(|a| a.starts_with("app:") || a.starts_with("app-token:")) {
        crate::sidecar_routes::Caller::WrongCredential
    } else {
        crate::heartbeat_other::caller_from_params(params)
    };
    let session = params.get(crate::caller_workspace::CELL_SESSION_KEY).cloned();
    let vc = crate::vault::actor::from_caller(caller, session).map_err(|e| Refusal::new(e.status, e.code, e.hint))?;
    let pid = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
    }
    .ok_or_else(|| Refusal::new(400, "no_project", format!("Project not found: {project_path}")))?;
    let (_, stamp) = crate::jobs::routes::writer(&vc, route, Some(&pid)).map_err(|e| Refusal::new(e.status, e.code, e.hint))?;
    Ok(stamp)
}

fn reply(r: Result<Value, Refusal>) -> CliResponse {
    match r {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) => e.response(),
    }
}

/// The heartbeat routes' own answer for `result`, as the arm maps it.
fn routed(result: Result<String, String>) -> CliResponse {
    match result {
        Ok(body) => CliResponse::ok_json(body),
        Err(msg) if k2_core::heartbeats::is_no_such_heartbeat(&msg) => crate::heartbeat_app_routes::no_such_heartbeat_response(&msg),
        Err(msg) if msg.starts_with(crate::heartbeat_routes::USAGE_ERR_PREFIX) => {
            Refusal::new(400, "usage", msg.trim_start_matches(crate::heartbeat_routes::USAGE_ERR_PREFIX)).response()
        }
        Err(msg) => CliResponse::bad_request(msg),
    }
}

fn row_and_check(project_path: &str, name: &str) -> Option<(AgentHeartbeat, checks::Check)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let pid = k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)?;
    checks::for_heartbeat(&conn, &pid, name).ok().flatten()
}

/// See the module doc. `project_path` is the workspace the arm resolved.
pub fn intercept(path: &str, project_path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    let actor = crate::heartbeat_routes::request_actor();
    let name = params.get("name").map(|n| n.trim().to_string()).unwrap_or_default();
    match path {
        CHECK => Some(reply(job_writer(project_path, params, crate::jobs::routes::RUN).and_then(|stamp| check(project_path, &name, params, &stamp)))),
        "/cli/heartbeat/add" => {
            let w = WhenParams::from(params);
            if w.names_a_check() {
                let r = job_writer(project_path, params, crate::jobs::routes::ADD).and_then(|stamp| pair::add(project_path, params, actor.as_deref(), &stamp));
                if r.is_ok() {
                    crate::heartbeat_routes::with_change(project_path, &name, "added (wake-when)", Ok(String::new())).ok();
                }
                return Some(reply(r));
            }
            if w.any() {
                return Some(
                    Refusal::new(400, "usage", "--check-every, --check-cron, --cooldown, --timeout, --fail-after and --cwd go with --when '<command>' or --when-file <script>")
                        .response(),
                );
            }
            None
        }
        "/cli/heartbeat/edit" => {
            let w = WhenParams::from(params);
            let is_pair = row_and_check(project_path, &name).is_some();
            if !is_pair && !w.any() {
                return None;
            }
            let stamp = match job_writer(project_path, params, crate::jobs::routes::EDIT) {
                Ok(s) => s,
                Err(e) => return Some(e.response()),
            };
            match pair::edit(project_path, params, actor.as_deref(), &stamp) {
                Ok(Some(v)) => Some(CliResponse::ok_json(v.to_string())),
                Ok(None) => None,
                Err(e) => Some(e.response()),
            }
        }
        "/cli/heartbeat/remove" => {
            let (row, check) = row_and_check(project_path, &name)?;
            let r = crate::heartbeat_routes::dispatch_get(path, project_path, params);
            if r.is_err() {
                return Some(routed(r));
            }
            let mut v = pair::purge(project_path, &row, &check, actor.as_deref());
            v["success"] = json!(true);
            Some(CliResponse::ok_json(v.to_string()))
        }
        // A rename takes the check job's name with it (`<new>.when`). Its
        // secret grants are keyed by the job's id, so they move with it: the
        // reply and the Thread line say so, never silently.
        "/cli/heartbeat/rename" => {
            // A rename changes the name only: what runs (the check's command,
            // its folder) or the schedule is an edit, never in the same call.
            if let Some(k) = RENAME_REFUSES.iter().find(|k| params.contains_key(**k)) {
                return Some(
                    Refusal::new(
                        400,
                        "usage",
                        format!("a rename changes the name only ({k} was given): change the check with {CLI_NAME} heartbeat edit, then rename"),
                    )
                    .response(),
                );
            }
            let from = params.get("from").map(|n| n.trim().to_string()).unwrap_or_default();
            let to = params.get("to").map(|n| n.trim().to_string()).unwrap_or_default();
            let (_, check) = row_and_check(project_path, &from)?;
            if let Err(e) = job_writer(project_path, params, crate::jobs::routes::EDIT) {
                return Some(e.response());
            }
            let r = crate::heartbeat_routes::dispatch_get(path, project_path, params);
            if r.is_err() {
                return Some(routed(r));
            }
            let job = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                store::get(&conn, &check.job_id).ok().flatten()
            };
            let grants: Vec<String> = job
                .as_ref()
                .map(|j| crate::jobs::routes::job_grants(j).iter().filter_map(|g| g["secret"].as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            pair::renamed(project_path, &from, &to, &grants, actor.as_deref());
            Some(CliResponse::ok_json(
                json!({ "success": true, "checkJob": checks::job_name(&to), "grantsMoved": grants }).to_string(),
            ))
        }
        "/cli/heartbeat/fire" | "/cli/heartbeat/launch" if job_caller(params).is_some() => Some(job_fire(project_path, &name, params)),
        "/cli/heartbeat/archive" => {
            row_and_check(project_path, &name)?;
            let r = crate::heartbeat_routes::dispatch_get(path, project_path, params);
            if r.is_ok() {
                pair::archived(project_path, &name, actor.as_deref());
            }
            Some(routed(r))
        }
        "/cli/heartbeat/list" | "/cli/heartbeat/show" | "/cli/heartbeat/list-archived" => {
            let r = crate::heartbeat_routes::dispatch_get(path, project_path, params).map(|b| view::augment(project_path, &b));
            Some(routed(r))
        }
        _ => None,
    }
}

/// A job run firing a heartbeat (allowed, §6): it is an automatic wake, so
/// it counts toward the agent's hourly wake budget and is refused once the
/// budget is spent. That bounds a loop (A's check fires B, whose check
/// fires A, `check_fires_itself` catching only A to A): it stops at the
/// budget, one `agent_cap` row per refusal, and one Thread line an hour per
/// heartbeat says why.
fn job_fire(project_path: &str, name: &str, params: &HashMap<String, String>) -> CliResponse {
    let Some((ws, job)) = job_caller(params) else { return CliResponse::forbidden() };
    let now = chrono::Utc::now();
    let room = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::wake_budget::has_room(&conn, &ws, now.timestamp())
    };
    match room {
        Ok(true) => {}
        Ok(false) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = k2_core::db::schema::HeartbeatFire::insert_with_actor(
                &conn,
                &ws,
                None,
                Some(name),
                "job",
                k2_core::wake_budget::DECISION_AGENT_CAP,
                Some(&format!("job {job} fired it with the hourly wake budget spent")),
                None,
                None,
                None,
                Some(&format!("job:{job}")),
            );
            drop(conn);
            pair::loop_note(project_path, name, &job);
            return Refusal::new(
                409,
                "wake_budget",
                format!("the agent has had {} automatic wakes this hour, so a job can't fire {name} now", k2_core::wake_budget::AGENT_WAKES_PER_HOUR),
            )
            .response();
        }
        Err(e) => return Refusal::new(500, "db_error", e.to_string()).response(),
    }
    // Counted as the job's wake (actor `job:<name>`).
    routed(crate::heartbeat_routes::with_request_actor(Some(format!("job:{job}")), || {
        crate::heartbeat_routes::dispatch_get("/cli/heartbeat/fire", project_path, params)
    }))
}

/// `when` on every wake-when row of `/cli/heartbeat/list-all` (Settings).
pub fn augment_all(body: String) -> String {
    view::augment("", &body)
}

/// `signal check NAME [--dry-run]`: run the check now, wait for it (up to
/// its time limit + 15 s) and say what it found and did.
fn check(project_path: &str, name: &str, params: &HashMap<String, String>, stamp: &str) -> Result<Value, Refusal> {
    if name.is_empty() {
        return Err(Refusal::new(400, "usage", "Missing 'name' parameter"));
    }
    let dry = params.get("dryRun").is_some_and(|v| v == "1" || v == "true");
    let (row, c) = match row_and_check(project_path, name) {
        Some(p) => p,
        None => {
            let exists = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
                    .and_then(|pid| AgentHeartbeat::get_by_name(&conn, &pid, name).ok().flatten())
                    .is_some()
            };
            return Err(if exists {
                Refusal::new(400, "usage", format!("{name} runs on a clock and has no check; {CLI_NAME} heartbeat signal fire {name} fires it now"))
            } else {
                Refusal::new(404, k2_core::heartbeats::NO_SUCH_HEARTBEAT, format!("no heartbeat named {name} here ({CLI_NAME} heartbeat list)"))
            });
        }
    };
    let (job, paused) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (store::get(&conn, &c.job_id).ok().flatten(), store::paused(&conn).map(|p| p.0).unwrap_or(false))
    };
    let job = job.ok_or_else(|| Refusal::new(409, "check_missing", format!("{name}'s check job ({}) is missing", checks::job_name(name))))?;
    if paused {
        return Err(Refusal::new(409, "jobs_paused", format!("every job is paused, so the check can't run ({CLI_NAME} job resume --all, people only)")));
    }
    if !dry && (!row.enabled || row.archived_at.is_some()) {
        return Err(Refusal::new(
            409,
            "heartbeat_off",
            format!("{name} is off ({CLI_NAME} heartbeat enable {name}); --dry-run tries the check without waking anyone"),
        ));
    }
    let rx = run::expect(&job.id, dry);
    let run_id = match crate::jobs::start_run(&job, "manual", stamp) {
        Ok(id) => id,
        Err(e) => {
            run::unexpect(&job.id);
            let hint = if e.code == "job_running" { format!("{name}'s check is running now; try again when it ends") } else { e.hint };
            return Err(Refusal::new(e.status, e.code, hint));
        }
    };
    let o = rx
        .recv_timeout(Duration::from_secs(job.timeout_secs) + run::WAIT_SLACK)
        .map_err(|_| Refusal::new(500, "no_result", format!("the check ({run_id}) didn't report back in time: {CLI_NAME} job logs {}", job.name)))?;
    Ok(check_reply(&row, &job, &o))
}

fn check_reply(hb: &AgentHeartbeat, job: &store::Job, o: &run::Outcome) -> Value {
    let name = &hb.name;
    let took = view::took(o.duration_ms);
    let tz = hb.tz.as_deref();
    let mut text = vec![];
    let (result, found, failure) = match &o.verdict {
        Verdict::Found(t) => {
            text.push(format!("Check {name}: found something (exit 0, {} bytes, {took})", t.len()));
            let shown = checks::head(t, checks::WAKE_MAX_BYTES);
            for l in shown.lines() {
                text.push(format!("  {l}"));
            }
            (checks::RESULT_FOUND, Some(t.clone()), None)
        }
        Verdict::Nothing { printed_nothing: true } => {
            text.push(format!("Check {name}: nothing new (exit 0 but printed nothing, {took})"));
            text.push("To wake the agent, print what you found (grep -m5 ERROR app.log), don't just exit 0.".into());
            (checks::RESULT_NOTHING, None, None)
        }
        Verdict::Nothing { .. } => {
            text.push(format!("Check {name}: nothing new (exit 1, {took})"));
            (checks::RESULT_NOTHING, None, None)
        }
        Verdict::Failed(why) => {
            text.push(format!("Check {name}: the check failed ({why}, {took}). Log: {CLI_NAME} job logs {}", job.name));
            (checks::RESULT_FAILED, None, Some(why.clone()))
        }
        Verdict::Neutral => {
            text.push(format!("Check {name}: the run was interrupted when {PRODUCT_NAME} restarted; nothing changed."));
            ("interrupted", None, None)
        }
    };
    let at = |u: &Option<String>| u.as_deref().and_then(checks::parse_ts).map(|t| view::clock(t, tz));
    if o.dry_run {
        text.push("This was a try (--dry-run), so nobody was woken and the cooldown and failure count are as they were (the script may still have written its state file).".into());
    } else {
        match &o.release {
            Some(Release::Woke { how }) => text.push(format!("Woke the agent ({how}).")),
            Some(Release::Held { why, until }) => text.push(match why.as_str() {
                checks::WHY_COOLDOWN => match at(until) {
                    Some(u) => format!("Held: it goes to the agent at {u}, with anything else found by then (cooldown)."),
                    None => "Held for the cooldown.".to_string(),
                },
                checks::WHY_BUDGET => match at(until) {
                    Some(u) => format!("Held: the agent has been woken often this hour, so it goes at {u}."),
                    None => "Held: the agent has been woken often this hour.".to_string(),
                },
                checks::WHY_INSTRUCTIONS => format!(
                    "Held: this heartbeat has no instructions yet; it goes once you add them ({CLI_NAME} heartbeat edit {name} --instructions \"...\")."
                ),
                _ => "Held: it goes to the agent when it finishes the last wake.".to_string(),
            }),
            Some(Release::Off) => text.push("Held: the heartbeat is off; it goes when it's on again.".into()),
            Some(Release::Gone) => text.push("It already went to the agent with the last wake.".into()),
            None => {}
        }
    }
    let release = match &o.release {
        Some(Release::Woke { how }) => json!({ "woke": true, "how": how }),
        Some(Release::Held { why, until }) => json!({ "woke": false, "held": { "why": why, "until": until } }),
        Some(Release::Off) => json!({ "woke": false, "held": { "why": "off", "until": Value::Null } }),
        Some(Release::Gone) => json!({ "woke": true, "how": "an earlier wake" }),
        None => Value::Null,
    };
    json!({
        "ok": true,
        "name": name,
        "job": job.name,
        "runId": o.run_id,
        "dryRun": o.dry_run,
        "result": result,
        "exitCode": o.exit,
        "durationMs": o.duration_ms,
        "bytes": found.as_ref().map(|f| f.len()),
        "found": found,
        "failure": failure,
        "release": release,
        "text": text,
    })
}
