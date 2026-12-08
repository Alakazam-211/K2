//! Job notices in Chatter, not the Thread (the owner, 12-07).
//!
//! An agent with many jobs flooded its person's Chat with K2's lifecycle
//! lines (added, secret shared, removed: three per one-off job). Those go
//! to the workspace's Chatter now, the place heartbeat fires already land
//! (`record_inject_chatter`, from the product, `senderKind: system`,
//! `via: job`). The daemon makes the call; a client only shows its Chat
//! and its Chatter, which are separate collections.
//!
//! What stays on the Thread (the person's Chat):
//! - a job's failure: the first unattended run that fails after one that
//!   didn't (a failing job every minute posts once, not every minute);
//!   the run that works again is a Chatter line;
//! - an edit whose secrets wait for a person's confirm (`held_note`);
//! - anything a job sends on purpose (`k2 thread` from a run is the run's
//!   own post, untouched here).
//!
//! Chatter is read more widely than the Thread (the server-wide
//! chatterlog), so a Chatter line never names a secret: a share says "a
//! secret", and a command's redaction marks lose their names.

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::jobs::{self as store, Job, Run};
use k2_core::overlay::{PostAuthor, SystemNotice};

use crate::overlay_routes::sender::ChatterFrom;

/// The `via` on a job's Chatter line.
pub const VIA: &str = "job";

/// The code of a failure's Thread line (an action notice: it waits on a
/// person, so it counts as unread).
pub const FAILED_CODE: &str = "job.failed";

/// One K2 line about a job in its workspace's Chatter. `false`: the
/// workspace or its Chatter isn't there (nothing posted).
pub(crate) fn post(workspace_id: &str, body: &str, summary: &str) -> bool {
    let Some(path) = crate::vault::workspace_path(workspace_id) else { return false };
    crate::overlay_routes::record_inject_chatter(&path, ChatterFrom::Server, body, VIA, None, Some(summary)).is_some()
}

/// `text` with every `[k2v:NAME]` redaction mark as `[k2v]`: a command
/// line for Chatter keeps where a secret was, never its name.
pub fn hide_secret_names(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("[k2v:") {
        out.push_str(&rest[..i]);
        match rest[i..].find(']') {
            Some(j) => {
                out.push_str("[k2v]");
                rest = &rest[i + j + 1..];
            }
            None => {
                // No closing bracket: drop the rest rather than a name.
                out.push_str("[k2v]");
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// What a finished run says, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunNote {
    /// Nothing: an ok run after an ok run, a failure in a streak, a run a
    /// person or agent started by hand (they see its result), a kill.
    Quiet,
    /// The first failure of a streak: a Thread line.
    Failed,
    /// The first ok run after a failure: a Chatter line.
    WorksAgain,
}

/// A run outcome that is a failure: it ran and failed, ran out of time, or
/// couldn't start. A kill, an interrupted run and a skipped slot are not.
pub fn is_failure(outcome: &str) -> bool {
    matches!(outcome, "failed" | "timeout" | "spawn_failed")
}

/// What `this` (finished) says, given the job's runs newest first (`this`
/// may be among them). Only unattended runs (schedule, catch-up) count, on
/// both sides: a run by hand never starts or ends a streak.
pub fn decide(this: &Run, runs: &[Run]) -> RunNote {
    if this.trigger == "manual" {
        return RunNote::Quiet;
    }
    let before = runs
        .iter()
        .filter(|r| r.id != this.id && r.trigger != "manual" && r.outcome != "running" && !r.outcome.starts_with("skipped_"))
        .find(|r| r.started_at <= this.started_at);
    let was_failing = before.is_some_and(|r| is_failure(&r.outcome));
    match (is_failure(&this.outcome), was_failing) {
        (true, false) => RunNote::Failed,
        (false, true) if this.outcome == "ok" => RunNote::WorksAgain,
        _ => RunNote::Quiet,
    }
}

/// The failure line's words.
pub fn failed_text(job: &Job, run: &Run) -> String {
    let why = match run.outcome.as_str() {
        "timeout" => format!("it ran past its {} time limit", store::human_secs(job.timeout_secs)),
        "spawn_failed" => "it couldn't start".to_string(),
        _ => match run.exit_code {
            Some(c) => format!("exit {c}"),
            None => "it was stopped by a signal".to_string(),
        },
    };
    format!(
        "{PRODUCT_NAME}: job **{}** failed ({why}). `{CLI_NAME} job logs {}` shows its output. It keeps its schedule; later failures in a row aren't posted here, and a line in Chatter says when it works again.",
        job.name, job.name
    )
}

/// A run ended (the row is closed): the first failure of a streak posts a
/// Thread line, the first ok run after one posts a Chatter line. Errors
/// are logged; the run's own record never depends on them.
pub(crate) fn run_finished(job_id: &str, run_id: &str) -> RunNote {
    let (job, this, runs) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let job = store::get(&conn, job_id).ok().flatten();
        let this = store::get_run(&conn, run_id).ok().flatten();
        let runs = store::list_runs(&conn, job_id, 50).unwrap_or_default();
        (job, this, runs)
    };
    let (Some(job), Some(this)) = (job, this) else { return RunNote::Quiet };
    let note = decide(&this, &runs);
    match note {
        RunNote::Quiet => {}
        RunNote::Failed => {
            let posted = crate::vault::workspace_path(&job.workspace_id).map(|path| {
                let notice = SystemNotice::action(FAILED_CODE).about(&job.name, PostAuthor::system());
                crate::overlay_routes::post_workspace_note(&path, &failed_text(&job, &this), "k2-job", notice)
            });
            if let Some(Err(e)) = posted {
                k2_core::log_debug!("[jobs] failure line for {}: {e}", job.name);
            }
        }
        RunNote::WorksAgain => {
            let body = format!("{PRODUCT_NAME}: job **{}** works again: its {} run ended ok after a failure.", job.name, job.schedule.describe());
            post(&job.workspace_id, &body, &format!("job {} works again", job.name));
        }
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, at: &str, outcome: &str, trigger: &str) -> Run {
        Run {
            id: id.into(),
            job_id: "j".into(),
            started_at: format!("2026-12-07T10:{at}:00Z"),
            ended_at: Some(format!("2026-12-07T10:{at}:30Z")),
            outcome: outcome.into(),
            trigger: trigger.into(),
            exit_code: if outcome == "failed" { Some(1) } else { Some(0) },
            log_path: None,
            bytes: 0,
            pid: None,
            started_by: "daemon".into(),
            stopped_by: None,
            slot_at: None,
        }
    }

    #[test]
    fn a_failure_posts_once_per_streak_and_working_again_once() {
        let r1 = run("r1", "01", "ok", "schedule");
        let r2 = run("r2", "02", "failed", "schedule");
        let r3 = run("r3", "03", "timeout", "schedule");
        let r4 = run("r4", "04", "ok", "catchup");
        let r5 = run("r5", "05", "ok", "schedule");
        assert_eq!(decide(&r1, &[r1.clone()]), RunNote::Quiet, "a first ok run says nothing");
        assert_eq!(decide(&r2, &[r2.clone(), r1.clone()]), RunNote::Failed, "the first failure posts");
        assert_eq!(decide(&r3, &[r3.clone(), r2.clone(), r1.clone()]), RunNote::Quiet, "the next failure in a row doesn't");
        assert_eq!(decide(&r4, &[r4.clone(), r3.clone(), r2.clone()]), RunNote::WorksAgain, "the run that works again says so");
        assert_eq!(decide(&r5, &[r5.clone(), r4.clone(), r3.clone()]), RunNote::Quiet, "then quiet");
        let first = run("r0", "00", "spawn_failed", "schedule");
        assert_eq!(decide(&first, &[first.clone()]), RunNote::Failed, "a job whose first run fails posts");
    }

    #[test]
    fn runs_by_hand_kills_and_skips_neither_post_nor_break_a_streak() {
        let failed = run("r1", "01", "failed", "schedule");
        let manual_fail = run("m", "02", "failed", "manual");
        assert_eq!(decide(&manual_fail, &[manual_fail.clone(), failed.clone()]), RunNote::Quiet, "a run by hand: its caller sees it");
        let manual_ok = run("m2", "02", "ok", "manual");
        let skipped = run("s", "03", "skipped_overlap", "schedule");
        let again = run("r2", "04", "failed", "schedule");
        assert_eq!(
            decide(&again, &[again.clone(), skipped, manual_ok, failed.clone()]),
            RunNote::Quiet,
            "a run by hand and a skipped slot between two failures keep the streak"
        );
        let killed = run("k", "05", "killed", "schedule");
        assert_eq!(decide(&killed, &[killed.clone(), again.clone()]), RunNote::Quiet, "a kill is not a failure, nor working again");
        assert!(!is_failure("killed") && !is_failure("interrupted") && !is_failure("skipped_busy") && !is_failure("ok"));
    }

    #[test]
    fn chatter_lines_never_name_a_secret() {
        assert_eq!(hide_secret_names("curl -H 'Bearer [k2v:STRIPE_KEY]' x"), "curl -H 'Bearer [k2v]' x");
        assert_eq!(hide_secret_names("a [k2v:A] b [k2v:B_2]"), "a [k2v] b [k2v]");
        assert_eq!(hide_secret_names("[k2v:CUT"), "[k2v]");
        assert_eq!(hide_secret_names("./collect.sh --since 15m"), "./collect.sh --since 15m");
    }
}
