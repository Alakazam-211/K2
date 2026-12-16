//! The stall warning (CE-10, CE-A21; 0.47.6 `stall-alert`): one
//! `[compute]` message per attempt before a quiet job's stall limit ends
//! it, to its session, else the workspace inbox. Kept apart so
//! compute_ws.rs stays under the ratchet's line limit; compute_ws.rs
//! re-exports these and calls them.
//!
//! - A node that offers [`FEATURE_STALL_ALERT`] sees the job's CPU and
//!   sends a `stall_warning` frame only when the job is silent **and**
//!   idle: [`on_stall_warning`] tells the session. This server's own
//!   watch ([`sweep_stalls`]) leaves that node's jobs alone, so a silent
//!   job that works is never warned about.
//! - Any other node: [`sweep_stalls`] watches the log this server relays
//!   (as before 0.47.6).

use std::sync::atomic::{AtomicI64, Ordering};

use k2_core::brand::CLI_NAME;
use k2_core::compute::proto::frames::{FEATURE_STALL_ALERT, FEATURE_STALL_CPU};
use k2_core::compute::proto::stall::StallWarning;
use k2_core::compute::{self as compute, logs, store};
use k2_core::log_debug;

use crate::compute_ws::{deliver, is_online, live_view};

/// What this server says it takes in its `Welcome.features` (a node
/// sends `stall_warning` only then).
pub const WELCOME_FEATURES: &[&str] = &[FEATURE_STALL_ALERT];

/// When this server last saw a job attempt print (its log file's last
/// write; the start when it printed nothing), unix seconds.
pub fn last_output_at(j: &store::JobRow) -> Option<i64> {
    let written = std::fs::metadata(logs::path(&j.id, j.generation))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    match (written, j.started_at) {
        (Some(w), Some(s)) => Some(w.max(s)),
        (w, s) => w.or(s),
    }
}

/// When the warning goes out: 5 minutes before the stall limit, or at
/// half of it when that is shorter.
pub fn stall_warn_after(stall_secs: i64) -> i64 {
    stall_secs - 300.min(stall_secs / 2)
}

/// The warning's words (controller-made; no log text).
pub fn stall_warning_text(job_id: &str, quiet_secs: i64, stall_secs: i64, cpu_rule: bool) -> String {
    let id = compute::message::short(job_id);
    let ends = if cpu_rule {
        format!("it ends at {} of silence unless it is using CPU", compute::message::duration(stall_secs))
    } else {
        format!("it ends at {} of silence", compute::message::duration(stall_secs))
    };
    format!(
        "[compute] job {id} has printed nothing for about {}; {ends}. A quiet job that is still working: pass --stall-timeout off (or a longer one) next time. {CLI_NAME} compute get {id}",
        compute::message::duration(quiet_secs)
    )
}

/// The words for a node's `stall_warning` (controller-made from the
/// node's numbers and this server's stall limit; no log text).
pub fn node_stall_warning_text(job_id: &str, w: &StallWarning, stall_secs: i64) -> String {
    let id = compute::message::short(job_id);
    let quiet = compute::message::duration(i64::try_from(w.quiet_secs.min(w.idle_secs)).unwrap_or(i64::MAX).min(stall_secs));
    let stall = compute::message::duration(stall_secs);
    let what = if w.cpu_known {
        format!("has printed nothing and used no CPU for about {quiet}; it ends at {stall} of both")
    } else {
        format!("has printed nothing for about {quiet} (its node can't read its CPU); it ends at {stall} of silence")
    };
    format!("[compute] job {id} {what}. A quiet job that is still working: pass --stall-timeout off (or a longer one) next time. {CLI_NAME} compute get {id}")
}

/// Does this server's own watch warn about this job now? `quiet`: its
/// silence so far; `stall`: its plan's limit; `features`: its node's
/// offer this session (`None`: none yet: a node that just reattached
/// hasn't said what it does, so nothing is decided for it). `None`: no;
/// else whether the node's stall rule is CPU-aware (the words say so). A
/// node offering `stall-alert` warns itself.
pub fn sweep_warns(quiet: i64, stall: i64, features: Option<&[String]>) -> Option<bool> {
    let features = features?;
    if features.iter().any(|f| f == FEATURE_STALL_ALERT) {
        return None;
    }
    if quiet < stall_warn_after(stall) || quiet >= stall {
        return None;
    }
    Some(features.iter().any(|f| f == FEATURE_STALL_CPU))
}

/// This server's own awake clock for the stall watch: a gap of over a
/// minute between sweeps means it slept, and no output could arrive.
static STALL_AWAKE: AtomicI64 = AtomicI64::new(0);
static STALL_LAST: AtomicI64 = AtomicI64::new(0);

/// The output-only watch for jobs on nodes that don't send the warning
/// themselves (no `stall-alert`). The node enforces the limit
/// (`plan.stall_secs`), this server only watches the log it relays.
/// Silence is counted from the later of the last output, the start and
/// this server waking, and only while the node is attached, so a sleep or
/// a cut-off never warns.
pub fn sweep_stalls(now: i64) {
    // Every 15 s is plenty for a warning minutes ahead.
    let last = STALL_LAST.load(Ordering::Relaxed);
    if last != 0 && (0..15).contains(&(now - last)) {
        return;
    }
    STALL_LAST.store(now, Ordering::Relaxed);
    if last == 0 || now - last > 60 {
        STALL_AWAKE.store(now, Ordering::Relaxed);
    }
    let awake = STALL_AWAKE.load(Ordering::Relaxed);
    let running = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::list_jobs(&conn, &store::JobFilter { state: Some("running"), limit: 500, ..Default::default() })
    };
    for j in running {
        let Some(stall) = j.plan().and_then(|p| p.stall_secs).map(|s| s as i64).filter(|s| *s > 0) else { continue };
        if j.ctl.stall_warned_gen == Some(j.generation) || !is_online(&j.node_id) {
            continue;
        }
        let Some(since) = last_output_at(&j) else { continue };
        let quiet = now - since.max(awake);
        let offer = live_view(&j.node_id).2;
        let Some(cpu_rule) = sweep_warns(quiet, stall, offer.as_ref().map(|o| o.features.as_slice())) else { continue };
        let text = stall_warning_text(&j.id, quiet, stall, cpu_rule);
        warn_once(&j.id, j.generation, serde_json::json!({"quietSecs": quiet, "stallSecs": stall}), text);
    }
}

/// A node's `stall_warning` (`stall-alert`): tell the job's session once
/// per attempt. Only for this node's running attempt of that generation
/// with a stall limit; anything else (a stale or foreign frame, a repeat)
/// is dropped.
pub fn on_stall_warning(node_id: &str, w: StallWarning) {
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::job_by_id(&conn, &w.job_id)
    };
    let Some(j) = row else { return };
    if j.node_id != node_id || j.generation != i64::from(w.generation) || j.state != "running" {
        log_debug!("[compute] node {node_id}: stall_warning for {} g{} dropped (not its running attempt)", w.job_id, w.generation);
        return;
    }
    let Some(stall) = j.plan().and_then(|p| p.stall_secs).map(|s| s as i64).filter(|s| *s > 0) else { return };
    let text = node_stall_warning_text(&j.id, &w, stall);
    warn_once(&j.id, j.generation, serde_json::json!({"quietSecs": w.quiet_secs, "idleSecs": w.idle_secs, "cpuKnown": w.cpu_known, "stallSecs": stall, "from": "node"}), text);
}

/// Mark the attempt warned (once, under the lock on a fresh row), record
/// the event and deliver `text` in the background.
fn warn_once(job_id: &str, generation: i64, detail: serde_json::Value, text: String) {
    let (session, ws_path) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Some(row) = store::job_by_id(&conn, job_id) else { return };
        if row.generation != generation || row.state != "running" || row.ctl.stall_warned_gen == Some(row.generation) {
            return;
        }
        let mut ctl = row.ctl.clone();
        ctl.stall_warned_gen = Some(row.generation);
        if store::set_job_ctl(&conn, &row.id, &ctl).is_err() {
            return;
        }
        store::record_event(&conn, "controller", "job_stall_warning", Some(&row.node_id), Some(&row.workspace_id), Some(&row.id), detail);
        (row.session_id.clone(), k2_core::db::schema::Project::get(&conn, &row.workspace_id).ok().map(|p| p.path))
    };
    let id = job_id.to_string();
    let title = format!("compute job {} is quiet", compute::message::short(job_id));
    if let Err(e) = crate::rt::spawn("compute-stall", move || deliver(&title, &id, session.as_deref(), ws_path.as_deref(), &text)) {
        log_debug!("[compute] stall warning for {job_id} not delivered: {e}");
    }
}

#[cfg(test)]
#[path = "compute_stall_tests.rs"]
mod tests;
