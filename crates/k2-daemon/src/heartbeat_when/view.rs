//! What a wake-when heartbeat looks like to clients (prd-heartbeat-when-v1
//! §3.4, §4.3, §13): the `when` object on list and show rows, and the lines
//! both CLIs print as they are (one wording, the daemon's).

use chrono::{DateTime, Utc};
use k2_core::brand::CLI_NAME;
use k2_core::db::schema::AgentHeartbeat;
use k2_core::heartbeats::checks::{self, Check};
use k2_core::jobs::{self as store, Job, Schedule};
use serde_json::{json, Value};

/// `15:02` in the heartbeat's zone (else the server's clock); `11-27 15:02`
/// when it isn't today there.
pub fn clock(t: DateTime<Utc>, tz: Option<&str>) -> String {
    clock_at(t, tz, Utc::now())
}

fn clock_at(t: DateTime<Utc>, tz: Option<&str>, now: DateTime<Utc>) -> String {
    let zone = tz.map(str::trim).filter(|z| !z.is_empty()).and_then(|z| z.parse::<chrono_tz::Tz>().ok());
    let (day, today, hm) = match zone {
        Some(z) => {
            let l = t.with_timezone(&z);
            (l.date_naive(), now.with_timezone(&z).date_naive(), l.format("%H:%M").to_string())
        }
        None => {
            let l = t.with_timezone(&chrono::Local);
            (l.date_naive(), now.with_timezone(&chrono::Local).date_naive(), l.format("%H:%M").to_string())
        }
    };
    if day == today {
        hm
    } else {
        format!("{} {hm}", day.format("%m-%d"))
    }
}

/// `2026-11-27 15:05 MST` in the heartbeat's zone, else the server's clock.
pub fn date_time(t: DateTime<Utc>, tz: Option<&str>) -> String {
    let zone = tz
        .map(str::trim)
        .filter(|z| !z.is_empty())
        .map(str::to_string)
        .unwrap_or_else(k2_core::heartbeats::when::server_zone_name);
    match zone.parse::<chrono_tz::Tz>() {
        Ok(z) => t.with_timezone(&z).format("%Y-%m-%d %H:%M %Z").to_string(),
        Err(_) => format!("{} ({zone})", t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")),
    }
}

/// `2m ago`.
pub fn ago(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let s = (now - t).num_seconds().max(0);
    match s {
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

/// `0.4s`, `12s`, `1m 5s`.
pub fn took(ms: i64) -> String {
    if ms < 10_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else if ms < 60_000 {
        format!("{}s", ms / 1000)
    } else {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

/// The check as people read it: the script (workspace-relative) or the
/// shell command, redacted.
pub fn command(c: &Check, job: &Job, root: &str) -> String {
    if c.kind == checks::KIND_FILE {
        let p = job.argv.first().cloned().unwrap_or_default();
        let rel = p
            .strip_prefix(&format!("{}/", root.trim_end_matches('/')))
            .or_else(|| p.strip_prefix("./"))
            .unwrap_or(&p)
            .to_string();
        return crate::vault::redact_str(&rel);
    }
    match job.argv.as_slice() {
        [sh, dash_c, cmd] if sh == "sh" && dash_c == "-c" => crate::vault::redact_str(cmd),
        other => crate::jobs::routes::argv_line(other),
    }
}

/// `check every 5m` (the list's Schedule column).
pub fn every(job: &Job) -> String {
    match &job.schedule {
        Schedule::Every(s) => format!("check every {}", store::human_secs(*s)),
        Schedule::Cron(e) => format!("check cron {e}"),
    }
}

/// `Checks every 5m` (K2 Design's schedule words for a wake-when slot).
pub fn schedule_text(job: &Job) -> String {
    match &job.schedule {
        Schedule::Every(3600) => "Checks every hour".into(),
        Schedule::Every(86_400) => "Checks every day".into(),
        Schedule::Every(s) if s % 3600 == 0 && s % 86_400 != 0 => format!("Checks every {}h", s / 3600),
        Schedule::Every(s) if s % 86_400 == 0 => format!("Checks every {} days", s / 86_400),
        Schedule::Every(s) if *s > 3600 && s % 60 == 0 => format!("Checks every {}h {}m", s / 3600, (s % 3600) / 60),
        Schedule::Every(s) => format!("Checks every {}", store::human_secs(*s)),
        Schedule::Cron(e) => format!("Checks {e}"),
    }
}

/// The pair's facts in one place.
pub struct Pair {
    pub hb: AgentHeartbeat,
    pub check: Check,
    pub job: Job,
    pub root: String,
}

impl Pair {
    /// The pairing of `hb` (a wake-when row), with its job.
    pub fn load(root: &str, hb: &AgentHeartbeat) -> Option<Pair> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let check = checks::get(&conn, &hb.id).ok().flatten()?;
        let job = store::get(&conn, &check.job_id).ok().flatten()?;
        Some(Pair { hb: hb.clone(), check, job, root: root.to_string() })
    }

    fn tz(&self) -> Option<&str> {
        self.hb.tz.as_deref()
    }

    fn state_file(&self) -> String {
        format!(".k2/heartbeats/{}/check.state", self.hb.name)
    }

    fn timeout(&self) -> String {
        store::human_secs(self.job.timeout_secs)
    }

    fn cooldown(&self) -> String {
        checks::human_secs(self.check.cooldown_secs)
    }

    /// `held.until`: the cooldown's end, the budget's (the oldest counted
    /// wake + 1 h), or `None` (busy, no instructions).
    fn held_until(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self.check.held_why.as_deref() {
            Some(checks::WHY_COOLDOWN) | None => checks::cooldown_until(&self.check, now),
            Some(checks::WHY_BUDGET) => {
                let db = k2_core::db::shared();
                let conn = db.lock();
                checks::budget_until(&conn, &self.hb.project_id, now).ok().flatten()
            }
            _ => None,
        }
    }

    fn held_why(&self, now: DateTime<Utc>) -> String {
        match self.check.held_why.as_deref() {
            Some(w) if !w.is_empty() => w.to_string(),
            _ if checks::cooldown_until(&self.check, now).is_some() => checks::WHY_COOLDOWN.into(),
            _ => checks::WHY_BUSY.into(),
        }
    }

    fn jobs_paused(&self) -> bool {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::paused(&conn).map(|p| p.0).unwrap_or(false)
    }

    fn next_check(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if !self.hb.enabled || self.hb.archived_at.is_some() || self.jobs_paused() {
            return None;
        }
        store::next_slot(&self.job.schedule, self.job.anchor(), now)
    }

    fn failure_why(&self) -> String {
        match self.check.last_exit {
            Some(e) => format!("exit {e}"),
            None => format!("stopped at its {} limit", self.timeout()),
        }
    }

    /// The status line (the design's words, §3.4 and §13).
    pub fn status(&self, now: DateTime<Utc>) -> String {
        let tz = self.tz();
        let at = |s: &Option<String>| s.as_deref().and_then(checks::parse_ts).map(|t| clock(t, tz)).unwrap_or_else(|| "?".into());
        if self.jobs_paused() {
            return "all jobs are paused, so the check isn't running".into();
        }
        let logs = format!("{CLI_NAME} job logs {}", self.job.name);
        if self.check.consecutive_failures >= self.check.fail_after {
            return format!(
                "the check failed {} times in a row ({}), so the agent was told: {logs}",
                self.check.consecutive_failures,
                self.failure_why()
            );
        }
        if self.check.held_text.is_some() {
            let found = at(&self.check.last_found_at);
            return match self.held_why(now).as_str() {
                checks::WHY_COOLDOWN => match self.held_until(now) {
                    Some(u) => format!("found something at {found}; it goes to the agent at {} with anything else found by then", clock(u, tz)),
                    None => format!("found something at {found}; it goes to the agent at the next tick"),
                },
                checks::WHY_BUDGET => match self.held_until(now) {
                    Some(u) => format!("found something at {found}; the agent has been woken often this hour, so it goes at {}", clock(u, tz)),
                    None => format!("found something at {found}; the agent has been woken often this hour, so it waits"),
                },
                checks::WHY_INSTRUCTIONS => format!(
                    "found something at {found}, but this heartbeat has no instructions, so it's waiting: {CLI_NAME} heartbeat edit {} --instructions \"...\"",
                    self.hb.name
                ),
                _ => format!("found something at {found}; it goes to the agent when it finishes the last wake"),
            };
        }
        if self.check.last_result.as_deref() == Some(checks::RESULT_FAILED) {
            return format!("the check failed at {} ({}): {logs}", at(&self.check.last_check_at), self.failure_why());
        }
        let woke_after_found = match (&self.check.last_woke_at, &self.check.last_found_at) {
            (Some(w), Some(f)) => w >= f,
            _ => false,
        };
        if self.check.last_result.as_deref() == Some(checks::RESULT_FOUND) && woke_after_found {
            return format!("found something at {} and woke the agent", at(&self.check.last_found_at));
        }
        match self.check.last_check_at.as_deref().and_then(checks::parse_ts) {
            Some(t) => format!("last check {}: nothing new", ago(t, now)),
            None => match self.next_check(now) {
                Some(n) => format!("not checked yet: the first check is at {}", clock(n, tz)),
                None => "not checked yet".into(),
            },
        }
    }

    /// The list's sub-lines.
    pub fn list_lines(&self, now: DateTime<Utc>) -> Vec<String> {
        let cooldown = if self.check.cooldown_secs > 0 { format!(" (cooldown {})", self.cooldown()) } else { String::new() };
        vec![
            format!("    when: {} finds something{cooldown}", command(&self.check, &self.job, &self.root)),
            format!("    {}", self.status(now)),
        ]
    }

    /// `show`'s lines, after its own fields.
    pub fn show_lines(&self, now: DateTime<Utc>) -> Vec<String> {
        let tz = self.tz();
        let folder = if self.job.cwd.is_empty() { ".".to_string() } else { self.job.cwd.clone() };
        let mut out = vec![
            format!("When:          {} finds something", command(&self.check, &self.job, &self.root)),
            format!(
                "Check job:     {} ({}, time limit {}, folder {folder})",
                self.job.name,
                self.job.schedule.describe(),
                self.timeout()
            ),
        ];
        let cooldown = match self.check.last_woke_at.as_deref().and_then(checks::parse_ts) {
            Some(w) if self.check.cooldown_secs > 0 => format!(
                "{} (last woke {}; next wake no sooner than {})",
                self.cooldown(),
                clock(w, tz),
                clock(w + chrono::Duration::seconds(self.check.cooldown_secs), tz)
            ),
            Some(w) => format!("none (last woke {})", clock(w, tz)),
            None => self.cooldown(),
        };
        out.push(format!("Cooldown:      {cooldown}"));
        out.push(format!("Fail after:    {} in a row (now: {})", self.check.fail_after, self.check.consecutive_failures));
        let last = match self.check.last_check_at.as_deref().and_then(checks::parse_ts) {
            Some(t) => {
                let what = match self.check.last_result.as_deref() {
                    Some(checks::RESULT_FOUND) => "found something",
                    Some(checks::RESULT_FAILED) => "failed",
                    _ => "nothing new",
                };
                let exit = self.check.last_exit.map_or_else(|| "no exit code".to_string(), |e| format!("exit {e}"));
                let dur = self.check.last_duration_ms.map(took).unwrap_or_else(|| "?".into());
                format!("{}, {what} ({exit}, {dur})", clock(t, tz))
            }
            None => match self.next_check(now) {
                Some(n) => format!("none yet (first check {})", clock(n, tz)),
                None => "none yet".into(),
            },
        };
        out.push(format!("Last check:    {last}"));
        let found = self.check.last_found_at.as_deref().and_then(checks::parse_ts).map(|t| clock(t, tz)).unwrap_or_else(|| "never".into());
        out.push(format!("Last found:    {found}"));
        let held = match &self.check.held_text {
            Some(t) => {
                let until = self.held_until(now).map(|u| format!(" until {}", clock(u, tz))).unwrap_or_default();
                format!("{} bytes ({}{until})", t.len(), self.held_why(now))
            }
            None => "none".into(),
        };
        out.push(format!("Held:          {held}"));
        out.push(format!("Status:        {}", self.status(now)));
        out.push(format!("State file:    {}", self.state_file()));
        let grants = crate::jobs::routes::job_grants(&self.job);
        let secrets = if grants.is_empty() {
            "none".to_string()
        } else {
            grants
                .iter()
                .map(|g| format!("{} ({})", g["secret"].as_str().unwrap_or("?"), g["delivery"].as_str().unwrap_or("?")))
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push(format!("Secrets:       {secrets}"));
        out.push(format!("Logs:          {CLI_NAME} job logs {}", self.job.name));
        out
    }

    /// The `when` object (§4.3).
    pub fn json(&self, now: DateTime<Utc>) -> Value {
        let last = self.check.last_check_at.as_ref().map(|at| {
            json!({
                "at": at,
                "result": self.check.last_result,
                "exitCode": self.check.last_exit,
                "durationMs": self.check.last_duration_ms,
                "runId": self.check.last_run_id,
            })
        });
        let held = self.check.held_text.as_ref().map(|t| {
            json!({
                "since": self.check.held_since,
                "bytes": t.len(),
                "why": self.held_why(now),
                "until": self.held_until(now).map(checks::ts),
            })
        });
        let grants: Vec<Value> = crate::jobs::routes::job_grants(&self.job)
            .into_iter()
            .map(|g| json!({ "secret": g["secret"], "delivery": g["delivery"] }))
            .collect();
        json!({
            "command": command(&self.check, &self.job, &self.root),
            "kind": self.check.kind,
            "job": self.job.name,
            "jobId": self.job.id,
            "schedule": self.job.schedule.describe(),
            "scheduleText": schedule_text(&self.job),
            "timeoutSecs": self.job.timeout_secs,
            "cwd": self.job.cwd,
            "cooldownSecs": self.check.cooldown_secs,
            "failAfter": self.check.fail_after,
            "nextCheckAt": self.next_check(now).map(checks::ts),
            "running": crate::jobs::running_run(&self.job.id),
            "lastCheck": last,
            "lastFoundAt": self.check.last_found_at,
            "lastWokeAt": self.check.last_woke_at,
            "cooldownUntil": checks::cooldown_until(&self.check, now).map(checks::ts),
            "held": held,
            "failures": self.check.consecutive_failures,
            "failingSince": self.check.failing_since,
            "allJobsPaused": self.jobs_paused(),
            "grants": grants,
            "stateFile": self.state_file(),
            "status": self.status(now),
            "lines": self.list_lines(now),
            "showLines": self.show_lines(now),
        })
    }
}

/// `when` on each wake-when row of a list or show reply (a JSON array of
/// rows, or one row). Other rows are left as they are.
pub fn augment(root: &str, body: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(body) else { return body.to_string() };
    let now = Utc::now();
    let rows: Vec<&mut Value> = match &mut v {
        Value::Array(a) => a.iter_mut().collect(),
        o @ Value::Object(_) => vec![o],
        _ => return body.to_string(),
    };
    let mut changed = false;
    for row in rows {
        if row["frequency"].as_str() != Some(checks::FREQUENCY) {
            continue;
        }
        let Some(name) = row["name"].as_str().map(str::to_string) else { continue };
        let Some(pid) = row["projectId"].as_str().map(str::to_string) else { continue };
        let hb = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            AgentHeartbeat::get_by_name(&conn, &pid, &name).ok().flatten()
        };
        let Some(hb) = hb else { continue };
        let root = if root.is_empty() { crate::vault::workspace_path(&pid).unwrap_or_default() } else { root.to_string() };
        row["when"] = match Pair::load(&root, &hb) {
            Some(p) => p.json(now),
            None => json!({ "missing": true, "lines": [format!("    its check job ({}) is missing", checks::job_name(&name))], "showLines": [format!("When:          its check job ({}) is missing", checks::job_name(&name))] }),
        };
        changed = true;
    }
    if changed {
        v.to_string()
    } else {
        body.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn times_read_in_the_heartbeat_zone() {
        let now = Utc.with_ymd_and_hms(2026, 11, 27, 22, 0, 0).unwrap();
        let t = Utc.with_ymd_and_hms(2026, 11, 27, 22, 2, 0).unwrap();
        assert_eq!(clock_at(t, Some("America/Denver"), now), "15:02");
        let yesterday = Utc.with_ymd_and_hms(2026, 11, 26, 22, 2, 0).unwrap();
        assert_eq!(clock_at(yesterday, Some("America/Denver"), now), "11-26 15:02");
        assert_eq!(date_time(t, Some("America/Denver")), "2026-11-27 15:02 MST");
        assert_eq!(ago(now - chrono::Duration::seconds(130), now), "2m ago");
        assert_eq!(ago(now - chrono::Duration::seconds(5), now), "5s ago");
        assert_eq!(took(412), "0.4s");
        assert_eq!(took(1800), "1.8s");
        assert_eq!(took(65_000), "1m 5s");
    }

    #[test]
    fn schedule_words_say_checks() {
        let job = |s| Job {
            id: "j".into(),
            workspace_id: "w".into(),
            name: "n.when".into(),
            schedule: s,
            argv: vec!["sh".into(), "-c".into(), "true".into()],
            cwd: String::new(),
            timeout_secs: 60,
            enabled: true,
            created_by: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            updated_by: String::new(),
            anchor_at: String::new(),
        };
        assert_eq!(schedule_text(&job(Schedule::Every(300))), "Checks every 5m");
        assert_eq!(schedule_text(&job(Schedule::Every(3600))), "Checks every hour");
        assert_eq!(schedule_text(&job(Schedule::Every(7200))), "Checks every 2h");
        assert_eq!(schedule_text(&job(Schedule::Every(5400))), "Checks every 1h 30m");
        assert_eq!(every(&job(Schedule::Every(300))), "check every 5m");
    }
}
