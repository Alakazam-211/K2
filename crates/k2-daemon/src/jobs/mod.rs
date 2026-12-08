//! `k2 job` — daemon-run scheduled jobs (prd-vault-gaps-v1 rev 2, item 5).
//!
//! The daemon runs them itself, headless, on Linux and macOS: no OS cron,
//! no session, no LLM. Each run:
//! - gets its own passport (`job-<run id>`, an agent-level principal of the
//!   job's workspace; `session_token::mint_job_passport`), revoked at run
//!   end and at boot;
//! - gets vault env/file delivery at start through the same path sessions
//!   use (`vault::spawn::materialize_job`), for `Requester::Job`: only
//!   grants to `job:<name>` (Q13);
//! - runs argv (no shell) in the workspace folder (or a folder inside it),
//!   in a new process group, with a clean env and a PATH that includes the
//!   `k2` CLI's usual homes; never overlaps itself; has a timeout (SIGTERM,
//!   SIGKILL 10 s later); writes a redacted log capped at 1 MiB.
//!
//! The store and the due evaluator are `k2_core::jobs` (migration 0220).

pub mod events;
pub mod routes;
pub mod confirm_again;
pub mod note_group;
pub mod chatter;
#[cfg(test)]
mod chatter_tests;
#[cfg(test)]
mod confirm_again_tests;
mod runner;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use k2_core::jobs::{self as store, Due, Job};
use k2_core::log_debug;
use parking_lot::Mutex;

pub use runner::{start_run, start_run_for_slot};

// ── wake-when pairing hooks (prd-heartbeat-when-v1 §4.1–§4.2) ───────
//
// A wake-when heartbeat's check is a job named `<heartbeat>.when`, paired
// by `heartbeat_checks` (migration 0343, `k2_core::heartbeats::checks`).

/// The heartbeat a paired check job wakes: `{heartbeat, workspace}` for
/// the job's JSON (`wakes`). `None` for a plain job, which shows no Wakes
/// line (K2 Design Q2).
pub fn wakes_for(job: &Job) -> Option<serde_json::Value> {
    let paired = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::heartbeats::checks::paired_heartbeat_for_job(&conn, &job.id).ok().flatten()
    }?;
    Some(serde_json::json!({
        "heartbeat": paired.heartbeat_name,
        "workspace": crate::vault::workspace_label(&paired.project_id),
    }))
}

/// Is this job a wake-when heartbeat's check? `/cli/jobs/list` hides those
/// unless `checks=1` (the heartbeat row is the one item people see). A
/// pairing that can't be read counts as a check (hidden, never doubled).
pub fn is_paired_check(job: &Job) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::heartbeats::checks::paired_job_ids(&conn).map_or(true, |ids| ids.contains(&job.id))
}

/// How often the loop looks for due jobs.
const TICK: Duration = Duration::from_secs(15);
/// Runs at once, daemon-wide; a due slot over the cap is `skipped_busy`.
pub const MAX_CONCURRENT_RUNS: usize = 16;

/// Why a live run is being stopped.
pub(crate) const STOP_NONE: u8 = 0;
pub(crate) const STOP_KILL: u8 = 1;

/// A run in flight.
pub(crate) struct Live {
    pub job_id: String,
    pub run_id: String,
    pub workspace_id: String,
    pub name: String,
    pub session_id: String,
    pub stop: AtomicU8,
}

/// The job behind a live passport (for `VaultCaller::requester`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveRef {
    pub workspace_id: String,
    pub job_id: String,
    pub name: String,
    pub run_id: String,
}

/// job id → its live run.
static LIVE: Mutex<Option<HashMap<String, Arc<Live>>>> = Mutex::new(None);

fn with_live<R>(f: impl FnOnce(&mut HashMap<String, Arc<Live>>) -> R) -> R {
    let mut g = LIVE.lock();
    f(g.get_or_insert_with(HashMap::new))
}

/// The live run a job passport belongs to (`job-<run id>`), if any.
pub fn live_run_for_session(sid: &str) -> Option<LiveRef> {
    with_live(|m| {
        m.values().find(|l| l.session_id == sid).map(|l| LiveRef {
            workspace_id: l.workspace_id.clone(),
            job_id: l.job_id.clone(),
            name: l.name.clone(),
            run_id: l.run_id.clone(),
        })
    })
}

/// The jobs of workspace `workspace_id` with a run in flight (the fence
/// going on stops them, `agent_isolation::end_unfenced`).
pub fn live_jobs_of(workspace_id: &str) -> Vec<String> {
    with_live(|m| m.values().filter(|l| l.workspace_id == workspace_id).map(|l| l.job_id.clone()).collect())
}

/// The running run's id for a job.
pub fn running_run(job_id: &str) -> Option<String> {
    with_live(|m| m.get(job_id).map(|l| l.run_id.clone()))
}

/// `k2 job kill`: stop the job's running run (SIGTERM, SIGKILL after 10 s).
/// `by` (an actor stamp) is kept on the run (0342 `stopped_by`).
pub fn kill(job_id: &str, by: &str) -> Option<String> {
    let run_id = with_live(|m| {
        m.get(job_id).map(|l| {
            l.stop.store(STOP_KILL, Ordering::SeqCst);
            l.run_id.clone()
        })
    })?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Err(e) = store::set_stopped_by(&conn, &run_id, by) {
        log_debug!("[jobs] stopped_by {run_id}: {e}");
    }
    Some(run_id)
}

pub(crate) fn live_count() -> usize {
    with_live(|m| m.len())
}

/// Claim the job's single-flight slot. `None` when a run is in flight.
pub(crate) fn claim(live: Live) -> Option<Arc<Live>> {
    with_live(|m| {
        if m.contains_key(&live.job_id) {
            return None;
        }
        let l = Arc::new(live);
        m.insert(l.job_id.clone(), l.clone());
        Some(l)
    })
}

pub(crate) fn release(job_id: &str, run_id: &str) {
    with_live(|m| {
        if m.get(job_id).is_some_and(|l| l.run_id == run_id) {
            m.remove(job_id);
        }
    });
}

/// Boot: runs the last daemon left `running` are `interrupted`, their
/// passports are revoked, and (Linux) their leftover process groups are
/// stopped when they are provably ours.
pub fn boot() {
    let revoked = crate::session_token::revoke_job_passports_at_boot();
    let db = k2_core::db::shared();
    let rows = {
        let conn = db.lock();
        match store::mark_interrupted(&conn, Utc::now()) {
            Ok(r) => r,
            Err(e) => {
                log_debug!("[jobs] boot: {e}");
                return;
            }
        }
    };
    for r in &rows {
        if let Some(pid) = r.pid {
            runner::stop_leftover_group(pid, &r.id);
        }
    }
    if revoked > 0 || !rows.is_empty() {
        log_debug!("[jobs] boot: {} run(s) interrupted, {revoked} passport(s) revoked", rows.len());
    }
}

/// The scheduler loop (spawned after the readiness gate, like heartbeats).
pub fn spawn_loop() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut t = tokio::time::interval(TICK);
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            t.tick().await;
            if let Err(e) = tokio::task::spawn_blocking(tick).await {
                log_debug!("[jobs] tick panicked: {e}");
            }
        }
    })
}

/// One due scan.
pub fn tick() {
    let now = Utc::now();
    // Wake-when heartbeats: what a check found goes out once it may (also
    // while every job is paused: it is a wake, not a run).
    crate::heartbeat_when::run::tick();
    // Job Thread lines grouped for 30 minutes say what they folded.
    note_group::tick();
    let jobs: Vec<Job> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match store::paused(&conn) {
            Ok((true, _, _)) => return,
            Ok(_) => {}
            Err(e) => {
                log_debug!("[jobs] tick: {e}");
                return;
            }
        }
        match store::list(&conn, None) {
            Ok(j) => j,
            Err(e) => {
                log_debug!("[jobs] tick: {e}");
                return;
            }
        }
    };
    for job in jobs.into_iter().filter(|j| j.enabled) {
        match store::evaluate(&job.schedule, job.anchor(), now) {
            Due::NotYet { .. } => {}
            Due::Invalid { reason } => log_debug!("[jobs] {} ({}): {reason}", job.name, job.workspace_id),
            // A wake-when check whose heartbeat is off or archived: no run,
            // no audit row; it re-anchors at the slot (no catch-up on enable).
            Due::SkipMissed { slot } | Due::Fire { slot, .. } if crate::heartbeat_when::run::slot_off(&job) => {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let _ = store::set_anchor(&conn, &job.id, slot);
            }
            Due::SkipMissed { slot } => {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let _ = store::set_anchor(&conn, &job.id, slot);
                let _ = store::insert_skipped(&conn, &new_run_id(), &job.id, "skipped_missed", "schedule", Some(slot), "daemon", now);
                drop(conn);
                events::changed(&job.workspace_id);
            }
            Due::Fire { slot, catchup } => {
                {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    if let Err(e) = store::set_anchor(&conn, &job.id, slot) {
                        log_debug!("[jobs] anchor {}: {e}", job.name);
                        continue;
                    }
                }
                let trigger = if catchup { "catchup" } else { "schedule" };
                match start_run_for_slot(&job, trigger, "daemon", Some(slot)) {
                    Ok(_) => {}
                    Err(e) if e.code == "job_running" || e.code == "too_many_runs" => {}
                    Err(e) => log_debug!("[jobs] {} ({}): {e}", job.name, job.workspace_id),
                }
            }
        }
    }
}

pub(crate) fn new_run_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
