//! The pair's writes (prd-heartbeat-when-v1 §3.1, §3.2, §4.2, §4.6): add
//! (the heartbeat, its check job and the pairing, or nothing), edit,
//! the purge's cleanup, and the one Thread line per change.

use std::collections::HashMap;
use std::path::Path;

use chrono::Utc;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::db::schema::AgentHeartbeat;
use k2_core::heartbeats::{self as hb, checks};
use k2_core::jobs::{self as store, JobEdit, NewJob, Schedule};
use serde_json::{json, Value};

use super::view::{self, Pair};
use super::Refusal;

/// The request's wake-when fields.
#[derive(Debug, Default, Clone)]
pub struct WhenParams {
    pub when: Option<String>,
    pub when_file: Option<String>,
    pub check_every: Option<String>,
    pub check_cron: Option<String>,
    pub cooldown: Option<String>,
    pub timeout: Option<String>,
    pub fail_after: Option<String>,
    pub cwd: Option<String>,
}

fn get(params: &HashMap<String, String>, k: &str) -> Option<String> {
    params.get(k).cloned()
}

impl WhenParams {
    pub fn from(params: &HashMap<String, String>) -> WhenParams {
        WhenParams {
            when: get(params, "when"),
            when_file: get(params, "whenFile"),
            check_every: get(params, "checkEvery"),
            check_cron: get(params, "checkCron"),
            cooldown: get(params, "cooldown"),
            timeout: get(params, "timeout"),
            fail_after: get(params, "failAfter"),
            cwd: get(params, "cwd"),
        }
    }

    /// `--when` or `--when-file` was given.
    pub fn names_a_check(&self) -> bool {
        self.when.is_some() || self.when_file.is_some()
    }

    /// Any wake-when field at all.
    pub fn any(&self) -> bool {
        self.names_a_check()
            || self.check_every.is_some()
            || self.check_cron.is_some()
            || self.cooldown.is_some()
            || self.timeout.is_some()
            || self.fail_after.is_some()
            || self.cwd.is_some()
    }
}

const NO_CLOCK: &str = "A wake-when heartbeat has no clock: it wakes when its check finds something. Drop --daily, or make two heartbeats.";

fn usage(hint: impl Into<String>) -> Refusal {
    Refusal::new(400, "usage", hint)
}

/// A clock spec came with a check (or a check with a clock row's edit).
fn clock_given(params: &HashMap<String, String>) -> bool {
    params.get("frequency").is_some_and(|f| !f.trim().is_empty())
        || params.get("spec").is_some_and(|s| !matches!(s.trim(), "" | "{}"))
}

/// The check job's argv and kind from `--when` / `--when-file`. A script
/// must be inside the workspace (no symlink out), a file, executable.
fn command_of(w: &WhenParams, root: &str, cwd: &str) -> Result<(Vec<String>, &'static str), Refusal> {
    match (w.when.as_deref(), w.when_file.as_deref()) {
        (Some(_), Some(_)) => Err(usage("give --when '<command>' or --when-file <script>, not both")),
        (Some(cmd), None) => {
            if cmd.trim().is_empty() {
                return Err(usage("--when needs a command, for example --when 'grep -m5 ERROR app.log'"));
            }
            if cfg!(windows) {
                return Err(usage("on Windows, give the check as a script: --when-file <script> (a .cmd or .ps1)"));
            }
            Ok((vec!["sh".into(), "-c".into(), cmd.to_string()], checks::KIND_SHELL))
        }
        (None, Some(file)) => {
            let f = file.trim();
            if f.is_empty() {
                return Err(usage("--when-file needs a script, for example --when-file scripts/check.sh"));
            }
            let root_c = dunce::canonicalize(root).map_err(|_| Refusal::new(409, "workspace_missing", "the workspace folder isn't there"))?;
            let given = Path::new(f);
            let joined = if given.is_absolute() { given.to_path_buf() } else { root_c.join(given) };
            let real = dunce::canonicalize(&joined).map_err(|_| usage(format!("--when-file {f}: no such file in the workspace")))?;
            if !real.starts_with(&root_c) {
                return Err(usage(format!("--when-file {f}: the script must be inside the workspace")));
            }
            if !real.is_file() {
                return Err(usage(format!("--when-file {f}: not a file")));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&real).map(|m| m.permissions().mode()).unwrap_or(0);
                if mode & 0o111 == 0 {
                    return Err(usage(format!("--when-file {f} isn't executable: chmod +x {f}")));
                }
            }
            let rel = real.strip_prefix(&root_c).map(k2_core::paths::slash_rel).unwrap_or_else(|_| real.display().to_string());
            // From the workspace folder the script is `./<path>`; from a
            // --cwd folder inside it, its full path.
            let prog = if cwd.is_empty() { format!("./{rel}") } else { real.display().to_string() };
            Ok((vec![prog], checks::KIND_FILE))
        }
        (None, None) => Err(usage("give the check: --when '<command>' or --when-file <script>")),
    }
}

fn schedule_of(w: &WhenParams) -> Result<Option<Schedule>, Refusal> {
    let every = w.check_every.as_deref().filter(|s| !s.trim().is_empty());
    let cron = w.check_cron.as_deref().filter(|s| !s.trim().is_empty());
    match (every, cron) {
        (Some(_), Some(_)) => Err(usage("give --check-every or --check-cron, not both")),
        (Some(e), None) => Schedule::parse_every(e).map(Some).map_err(|_| usage("--check-every takes a duration like 5m, 1h or 1d (1m to 31d)")),
        (None, Some(c)) => Schedule::parse_cron(c).map(Some).map_err(|e| usage(format!("--check-cron: {}", e.hint))),
        (None, None) => Ok(None),
    }
}

fn opt<T>(v: Option<&str>, f: impl Fn(&str) -> Result<T, String>) -> Result<Option<T>, Refusal> {
    match v.filter(|s| !s.trim().is_empty()) {
        Some(s) => f(s).map(Some).map_err(usage),
        None => Ok(None),
    }
}

fn project_id(path: &str) -> Result<String, Refusal> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace::agent_identity::resolve_project_id(&conn, path)
        .ok_or_else(|| Refusal::new(400, "no_project", format!("Project not found: {path}")))
}

/// Who the Thread line says made the change.
fn who(actor: Option<&str>) -> String {
    match actor {
        Some(a) if a.starts_with("agent:") => "this workspace's agent".into(),
        other => hb::actor_phrase(other),
    }
}

/// `POST /cli/heartbeat/add` with `when` / `whenFile`.
pub fn add(path: &str, params: &HashMap<String, String>, actor: Option<&str>, stamp: &str) -> Result<Value, Refusal> {
    let name = params.get("name").map(|n| n.trim().to_string()).unwrap_or_default();
    if name.is_empty() {
        return Err(usage("Missing 'name' parameter"));
    }
    AgentHeartbeat::validate_name(&name).map_err(|e| usage(e.to_string()))?;
    checks::validate_name(&name).map_err(usage)?;
    if clock_given(params) {
        return Err(usage(NO_CLOCK));
    }
    let w = WhenParams::from(params);
    let schedule = schedule_of(&w)?.unwrap_or(Schedule::Every(checks::DEFAULT_CHECK_EVERY_SECS));
    let cooldown = opt(w.cooldown.as_deref(), checks::parse_cooldown)?.unwrap_or(checks::DEFAULT_COOLDOWN_SECS);
    let timeout = opt(w.timeout.as_deref(), checks::parse_timeout)?.unwrap_or(checks::DEFAULT_TIMEOUT_SECS);
    let fail_after = opt(w.fail_after.as_deref(), checks::parse_fail_after)?.unwrap_or(checks::DEFAULT_FAIL_AFTER);
    let cwd = store::validate_cwd(w.cwd.as_deref().unwrap_or("")).map_err(|e| usage(e.hint))?;
    let pid = project_id(path)?;
    crate::jobs::routes::check_cwd(&pid, &cwd).map_err(|e| Refusal::new(e.status, e.code, e.hint))?;
    let (argv, kind) = command_of(&w, path, &cwd)?;
    store::validate_argv(&argv).map_err(|e| usage(e.hint))?;
    let job_name = checks::job_name(&name);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if AgentHeartbeat::get_by_name(&conn, &pid, &name).ok().flatten().is_some() {
            return Err(Refusal::new(409, "heartbeat_exists", format!("a heartbeat named '{name}' already exists in this workspace")));
        }
        if store::get_by_name(&conn, &pid, &job_name).map_err(|e| Refusal::new(500, "db_error", e.hint))?.is_some() {
            return Err(Refusal::new(
                409,
                "job_exists",
                format!("{job_name} is already a job here, so it can't be {name}'s check ({CLI_NAME} job rm {job_name}, or pick another name)"),
            ));
        }
        if store::list(&conn, Some(&pid)).map(|l| l.len()).unwrap_or(0) >= store::MAX_JOBS_PER_WORKSPACE {
            return Err(Refusal::new(409, "too_many_jobs", format!("a workspace has at most {} jobs, and a check is one", store::MAX_JOBS_PER_WORKSPACE)));
        }
    }
    let instructions = params.get("instructions").cloned().filter(|t| !t.trim().is_empty());
    let mut added = hb::k2_heartbeat_add_when(path.to_string(), name.clone(), instructions, params.get("tz").map(String::as_str))
        .map_err(|e| Refusal::new(400, "add_failed", e))?;
    let stamp = stamp.to_string();
    let now = Utc::now();
    let paired = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (|| -> Result<(), Refusal> {
            let hb_row = AgentHeartbeat::get_by_name(&conn, &pid, &name)
                .map_err(|e| Refusal::new(500, "db_error", e.to_string()))?
                .ok_or_else(|| Refusal::new(500, "db_error", "the heartbeat vanished after insert"))?;
            let tx = conn.unchecked_transaction().map_err(|e| Refusal::new(500, "db_error", e.to_string()))?;
            let job = store::insert(
                &tx,
                NewJob { workspace_id: pid.clone(), name: job_name.clone(), schedule, argv, cwd, timeout_secs: timeout, created_by: stamp.clone() },
                now,
            )
            .map_err(|e| Refusal::new(e.status, e.code, e.hint))?;
            checks::insert(
                &tx,
                &checks::NewCheck {
                    heartbeat_id: &hb_row.id,
                    project_id: &pid,
                    job_id: &job.id,
                    kind,
                    cooldown_secs: cooldown,
                    fail_after,
                    created_by: &stamp,
                },
                now,
            )
            .map_err(|e| Refusal::new(500, "db_error", e.to_string()))?;
            tx.commit().map_err(|e| Refusal::new(500, "db_error", e.to_string()))
        })()
    };
    if let Err(e) = paired {
        // Nothing stays: the heartbeat row goes again (its folder is kept,
        // as a removed heartbeat's is; an add of that name reuses it).
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = AgentHeartbeat::delete(&conn, &pid, &name);
        return Err(e);
    }
    let _ = hb::wait::refresh_project(path);
    let hb_row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        AgentHeartbeat::get_by_name(&conn, &pid, &name).ok().flatten()
    }
    .ok_or_else(|| Refusal::new(500, "db_error", "the heartbeat vanished after insert"))?;
    let pair = Pair::load(path, &hb_row).ok_or_else(|| Refusal::new(500, "db_error", "the pairing vanished after insert"))?;
    let noted = note(&pair, &who(actor), "added");
    let when = pair.json(now);
    let first = when["nextCheckAt"].as_str().and_then(checks::parse_ts);
    let mut text = vec![
        format!("Created wake-when heartbeat: {name}"),
        format!(
            "Check:      {}, {} (time limit {}), as job {job_name}",
            view::command(&pair.check, &pair.job, path),
            pair.job.schedule.describe(),
            store::human_secs(pair.job.timeout_secs)
        ),
        if cooldown > 0 {
            format!("Wakes:      when the check exits 0 and prints something; at most once per {}", checks::human_secs(cooldown))
        } else {
            "Wakes:      when the check exits 0 and prints something (no cooldown)".to_string()
        },
        format!("State file: .k2/heartbeats/{name}/check.state  ($K2_CHECK_STATE)"),
        format!("Secrets:    none. Grant one with: {CLI_NAME} vault grant <NAME> --to job:{job_name} --as env"),
        format!("First check: {}", first.map(|t| view::date_time(t, hb_row.tz.as_deref())).unwrap_or_else(|| "-".into())),
    ];
    text.push(if noted { "Posted on this workspace's Thread.".into() } else { "Not posted on a Thread (this workspace has none yet); it's in the Access Audit.".into() });
    if let Some(abs) = added["wakeupAbs"].as_str() {
        text.push(format!("Wakeup file (on the daemon's machine): {abs}"));
    }
    if added["wakeupBodyBytes"].as_u64() == Some(0) {
        text.push(format!(
            "Needs instructions: WAKEUP.md is empty. What the check finds waits until you add them ({CLI_NAME} heartbeat edit {name} --instructions \"...\")."
        ));
    }
    text.push(format!("Try it now without waking anyone: {CLI_NAME} heartbeat signal check {name} --dry-run"));
    added["job"] = json!(job_name);
    added["when"] = when;
    added["threadNote"] = json!(noted);
    added["text"] = json!(text);
    added["waitReason"] = json!(hb_row.wait_reason);
    added["nextFireAt"] = json!(hb_row.next_fire_at);
    Ok(added)
}

/// `POST /cli/heartbeat/edit` on a wake-when row (or with check fields on
/// a clock row, which is refused).
pub fn edit(path: &str, params: &HashMap<String, String>, actor: Option<&str>, stamp: &str) -> Result<Option<Value>, Refusal> {
    let name = params.get("name").map(|n| n.trim().to_string()).unwrap_or_default();
    if name.is_empty() {
        return Ok(None);
    }
    let pid = project_id(path)?;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        AgentHeartbeat::get_by_name(&conn, &pid, &name).ok().flatten()
    };
    let Some(row) = row else { return Ok(None) };
    let w = WhenParams::from(params);
    if !checks::is_when(&row) {
        if w.names_a_check() || w.check_every.is_some() || w.check_cron.is_some() || w.cooldown.is_some() || w.fail_after.is_some() {
            return Err(usage(format!(
                "{name} runs on a clock; --when makes a wake-when heartbeat. Remove it and add it again: {CLI_NAME} heartbeat add {name} --when '<command>'"
            )));
        }
        return Ok(None);
    }
    if clock_given(params) {
        return Err(usage(format!("{name} is a wake-when heartbeat and has no clock. Remove it and add it again to give it one.")));
    }
    let Some(pair) = Pair::load(path, &row) else {
        return Err(Refusal::new(409, "check_missing", format!("{name}'s check job ({}) is missing", checks::job_name(&name))));
    };
    let cwd_new = match w.cwd.as_deref() {
        Some(c) => {
            let c = store::validate_cwd(c).map_err(|e| usage(e.hint))?;
            crate::jobs::routes::check_cwd(&pid, &c).map_err(|e| Refusal::new(e.status, e.code, e.hint))?;
            Some(c)
        }
        None => None,
    };
    let cwd_eff = cwd_new.clone().unwrap_or_else(|| pair.job.cwd.clone());
    let command = if w.names_a_check() {
        Some(command_of(&w, path, &cwd_eff)?)
    } else if cwd_new.is_some() && pair.check.kind == checks::KIND_FILE {
        // The script's path follows the new folder (./<path> or its full path).
        let script = view::command(&pair.check, &pair.job, path);
        Some(command_of(&WhenParams { when_file: Some(script), ..Default::default() }, path, &cwd_eff)?)
    } else {
        None
    };
    let schedule = schedule_of(&w)?;
    let timeout = opt(w.timeout.as_deref(), checks::parse_timeout)?;
    let cooldown = opt(w.cooldown.as_deref(), checks::parse_cooldown)?;
    let fail_after = opt(w.fail_after.as_deref(), checks::parse_fail_after)?;
    let instructions = params.get("instructions").cloned();
    if let Some(t) = &instructions {
        if t.trim().is_empty() {
            return Err(usage("instructions_required: instructions cannot be blank"));
        }
    }
    let tz = params.get("tz").cloned();
    let check_changed = command.is_some() || schedule.is_some() || timeout.is_some() || cwd_new.is_some();
    if !check_changed && cooldown.is_none() && fail_after.is_none() && instructions.is_none() && tz.is_none() {
        return Err(usage("nothing to change: give --when, --when-file, --check-every, --check-cron, --cooldown, --timeout, --fail-after, --cwd, --tz or --instructions"));
    }
    let now = Utc::now();
    let mut what: Vec<&str> = vec![];
    let before = pair.job.clone();
    let mut held: Vec<crate::jobs::confirm_again::Held> = vec![];
    if check_changed {
        let e = JobEdit { schedule, argv: command.as_ref().map(|(a, _)| a.clone()), cwd: cwd_new, timeout_secs: timeout };
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::edit(&conn, &pair.job.id, e, stamp, now).map_err(|e| Refusal::new(e.status, e.code, e.hint))?;
        checks::reset_streak(&conn, &row.id).map_err(|e| Refusal::new(500, "db_error", e.to_string()))?;
        let after = store::get(&conn, &pair.job.id).ok().flatten();
        drop(conn);
        // What the check runs changed: its secrets wait for a person's confirm.
        if let Some(after) = after.filter(|a| crate::jobs::confirm_again::runs_changed(&before, a)) {
            held = crate::jobs::confirm_again::hold(&after);
            if !held.is_empty() {
                crate::jobs::routes::held_note(&after, &held);
            }
        }
        what.push("check");
    }
    if command.is_some() || cooldown.is_some() || fail_after.is_some() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        checks::set_settings(&conn, &row.id, command.as_ref().map(|(_, k)| *k), cooldown, fail_after)
            .map_err(|e| Refusal::new(500, "db_error", e.to_string()))?;
        if cooldown.is_some() || fail_after.is_some() {
            what.push("cooldown or fail-after");
        }
    }
    if let Some(text) = instructions {
        hb::k2_heartbeat_set_instructions(path.to_string(), name.clone(), text).map_err(|e| Refusal::new(400, "edit_failed", e))?;
        what.push("instructions");
    }
    if let Some(raw) = tz {
        hb::k2_heartbeat_set_tz(path.to_string(), name.clone(), &raw).map_err(|e| usage(e))?;
        what.push("time zone");
    }
    let _ = hb::wait::refresh_project(path);
    let reason = format!("wake-when {} edited", what.join(", "));
    crate::heartbeat_routes::with_change(path, &name, &reason, Ok(String::new())).ok();
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        AgentHeartbeat::get_by_name(&conn, &pid, &name).ok().flatten()
    }
    .ok_or_else(|| Refusal::new(500, "db_error", "the heartbeat vanished"))?;
    let pair = Pair::load(path, &row).ok_or_else(|| Refusal::new(500, "db_error", "the pairing vanished"))?;
    let noted = if check_changed || cooldown.is_some() { note(&pair, &who(actor), "changed") } else { false };
    let mut text = vec![format!("Updated wake-when heartbeat: {name} ({})", what.join(", "))];
    text.extend(pair.show_lines(now).into_iter().take(3));
    if !held.is_empty() {
        text.push(format!(
            "What the check runs changed, so its secrets wait for a person to confirm them again: {}",
            held.iter().map(|h| crate::jobs::confirm_again::how(&pair.job.name, h)).collect::<Vec<_>>().join("; ")
        ));
    }
    // The reply a clock heartbeat's `--tz` edit gives too (the CLI's zone lines).
    Ok(Some(json!({
        "success": true,
        "name": name,
        "when": pair.json(now),
        "threadNote": noted,
        "text": text,
        "tz": row.tz,
        "tzFrom": if row.tz.is_some() { "flag" } else { "server" },
        "zoneLabel": hb::when::zone_label(row.tz.as_deref()),
        "nextFireAt": row.next_fire_at,
        "grantsSuspended": crate::jobs::confirm_again::json(&pair.job.name, &held),
    })))
}

/// After `POST /cli/heartbeat/remove` (a person's purge) removed the
/// heartbeat: its check job goes too, with a run in progress, its logs and
/// its grants, and the pairing.
pub fn purge(path: &str, removed: &AgentHeartbeat, check: &checks::Check, actor: Option<&str>) -> Value {
    let job = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get(&conn, &check.job_id).ok().flatten()
    };
    let mut out = json!({ "success": true, "job": Value::Null, "grantsRevoked": 0 });
    if let Some(job) = job {
        let killed = crate::jobs::kill(&job.id, actor.unwrap_or("owner-token"));
        let logs = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            store::remove(&conn, &job.id).unwrap_or_default()
        };
        for l in logs {
            let _ = std::fs::remove_file(l);
        }
        let revoked = crate::jobs::routes::revoke_job_grants(&job);
        crate::jobs::confirm_again::forget(&job.id);
        out = json!({ "success": true, "job": job.name, "killedRun": killed, "grantsRevoked": revoked });
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = checks::delete(&conn, &check.heartbeat_id);
    }
    line(path, &removed.name, &format!("{PRODUCT_NAME}: **{}** (wake-when) removed by {}; its check, logs and secret grants went with it.", removed.name, who(actor)), "removed");
    out
}

/// After an archive: the pair is off; its job and grants stay.
pub fn archived(path: &str, name: &str, actor: Option<&str>) {
    line(
        path,
        name,
        &format!("{PRODUCT_NAME}: **{name}** (wake-when) archived by {}; its check stopped. `{CLI_NAME} heartbeat unarchive {name}` brings both back.", who(actor)),
        "archived",
    );
}

/// After a rename: the check job's new name, and the grants that moved
/// with it (keyed by the job's id), said out loud.
pub fn renamed(path: &str, from: &str, to: &str, grants: &[String], actor: Option<&str>) {
    let moved = match grants.len() {
        0 => "it has no secret grants".to_string(),
        n => format!("its {n} secret grant{} ({}) now go to job:{}", if n == 1 { "" } else { "s" }, grants.join(", "), checks::job_name(to)),
    };
    line(
        path,
        to,
        &format!(
            "{PRODUCT_NAME}: wake-when heartbeat **{from}** renamed **{to}** by {}; its check is now job {}, and {moved}.",
            who(actor),
            checks::job_name(to)
        ),
        "renamed",
    );
}

/// Jobs firing heartbeats ran into the agent's hourly wake budget (a loop
/// between checks, say). One line an hour per heartbeat.
pub fn loop_note(path: &str, name: &str, job: &str) {
    static NOTED: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashMap<String, std::time::Instant>>> =
        std::sync::LazyLock::new(Default::default);
    let key = format!("{path}\u{0}{name}");
    {
        let mut m = NOTED.lock();
        if m.get(&key).is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(3600)) {
            return;
        }
        m.insert(key, std::time::Instant::now());
    }
    line(
        path,
        name,
        &format!(
            "{PRODUCT_NAME}: job **{job}** keeps firing heartbeat **{name}**, and the agent has had its {} automatic wakes this hour, so {PRODUCT_NAME} stopped the fires until the hour has room. Checks that fire each other loop: `{CLI_NAME} heartbeat disable {name}` breaks it.",
            k2_core::wake_budget::AGENT_WAKES_PER_HOUR
        ),
        "loop",
    );
}

/// The person hears a check failed `streak` times in a row.
pub fn failure_note(path: &str, name: &str, streak: i64, why: &str) {
    line(
        path,
        name,
        &format!(
            "{PRODUCT_NAME}: **{name}**'s check failed {streak} times in a row ({why}). It woke the agent once to look. Log: `{CLI_NAME} job logs {}`.",
            checks::job_name(name)
        ),
        "failed",
    );
}

/// The add / change line.
fn note(pair: &Pair, by: &str, verb: &str) -> bool {
    let cooldown = if pair.check.cooldown_secs > 0 {
        format!(", at most once per {}", checks::human_secs(pair.check.cooldown_secs))
    } else {
        String::new()
    };
    let body = format!(
        "{PRODUCT_NAME}: wake-when heartbeat **{}** {verb} by {by}: checks {} with `{}` (time limit {}) and wakes the agent when it finds something{cooldown}. The check runs unattended with only the secrets granted to job:{}. `{CLI_NAME} heartbeat disable {}` pauses both.",
        pair.hb.name,
        pair.job.schedule.describe(),
        view::command(&pair.check, &pair.job, &pair.root),
        store::human_secs(pair.job.timeout_secs),
        pair.job.name,
        pair.hb.name,
    );
    line(&pair.root, &pair.hb.name, &body, verb)
}

/// One Thread line plus its Access Audit row (written even when the
/// workspace has no pinned Thread yet).
fn line(path: &str, name: &str, body: &str, verb: &str) -> bool {
    crate::vault::auth_audit(&format!("heartbeat-when-{verb}"), &crate::heartbeat_routes::request_actor().unwrap_or_else(|| "daemon".into()), &format!("ok {path} {name}"), "-");
    let actor = crate::jobs::routes::notice_actor(&crate::heartbeat_routes::request_actor().unwrap_or_else(|| "daemon".into()));
    let notice = k2_core::overlay::SystemNotice::info(&format!("heartbeat.when.{verb}")).about(&checks::job_name(name), actor);
    match crate::overlay_routes::post_workspace_note(path, body, "k2-heartbeat", notice) {
        Ok(()) => true,
        Err(e) => {
            k2_core::log_debug!("[heartbeat-when] Thread note for {name}: {e}");
            false
        }
    }
}
