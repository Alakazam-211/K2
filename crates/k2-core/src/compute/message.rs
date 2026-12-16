//! The completion message (§5.4, CN6): facts only, never log text, so a
//! log can't carry a prompt injection into the agent's session.
use crate::brand::CLI_NAME;

/// `"6m12s"`-style duration.
pub fn duration(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    }
}

/// First 8 characters of a job id (what the CLI prints).
pub fn short(job_id: &str) -> &str {
    &job_id[..job_id.len().min(8)]
}

/// More facts for a completion line (prd-compute-easy-mode-0467). Only
/// controller-made text goes in `detail` (a queue timeout's wait).
#[derive(Debug, Clone, Copy, Default)]
pub struct Extra<'a> {
    /// What a queue timeout waited on (CE-12): the controller's own words.
    pub detail: Option<&'a str>,
    /// CE-5: this server heard of the end this long after the node's own
    /// end time (it was asleep, or the node was cut off).
    pub late_secs: Option<i64>,
    /// CE-4: the Rust version the job ran, when Rust was a need.
    pub rustc: Option<&'a str>,
    /// A stalled job: which stall rule ended it, in this server's own
    /// words ([`super::proto::stall::words_for`]), never the node's text.
    pub stall: Option<&'static str>,
    /// A finished run: the `--expect` its next submission should pass
    /// ([`super::estimate::expect_flag`], `12m`).
    pub next_expect: Option<&'a str>,
    /// 0.47.6: a cancelled job's record: who cancelled it and why
    /// ([`super::cancel_info`]). The why is a person's or a node's words,
    /// so it goes in quoted and cleaned, never as an instruction.
    pub cancel: Option<&'a super::cancel_info::CancelInfo>,
}

/// Keep only plain characters of a controller- or node-made fact.
fn plain(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// One line for the requesting session when a job ends. `tests` adds the
/// counts (numbers only: test names are program output and stay out).
#[allow(clippy::too_many_arguments)]
pub fn completion_text(
    job_id: &str,
    node: &str,
    state: &str,
    exit_code: Option<i64>,
    signal: Option<i64>,
    reason: Option<&str>,
    secs: Option<i64>,
    tests: Option<&super::proto::results::TestSummary>,
    extra: &Extra<'_>,
) -> String {
    let id = short(job_id);
    // CE-12: a queue timeout never started: what it waited on, and the
    // next step (it has no log to look at).
    if state == "failed" && reason == Some("queue_timeout") {
        let node = node.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>();
        let waited = extra.detail.map(|d| format!(": {}", plain(d, 300))).unwrap_or_default();
        return format!(
            "[compute] job {id} on {node}: failed (queue_timeout){waited}. Next: {CLI_NAME} compute retry {id}, or submit again with a longer --queue-timeout (e.g. 4h) · {CLI_NAME} compute get {id} --json"
        );
    }
    let after = secs.map(|s| format!(" after {}", duration(s))).unwrap_or_default();
    // A finished run says what to pass next time (design-compute-duration-
    // aware-queue-v1), so the next submission needn't guess.
    let next = extra.next_expect.map(|n| format!("; next time: --expect {}", plain(n, 12))).unwrap_or_default();
    let what = match state {
        "done" => match (exit_code, signal) {
            (Some(c), _) => format!("exit {c}{after}{next}"),
            (None, Some(sig)) => format!("killed by signal {sig}{after}"),
            _ => format!("finished{after}{next}"),
        },
        "failed" => format!("failed ({}){after}", reason.unwrap_or("infrastructure")),
        "timeout" if reason == Some("stalled") => format!(
            "stopped by the stall guard{after}: {}; {}",
            extra.stall.unwrap_or("no output for its whole --stall-timeout"),
            super::proto::stall::HOW_TO_SET
        ),
        "timeout" => format!("timed out{after}"),
        "cancelled" => match reason {
            // A shared node ended it (0.46.3): say why, plainly.
            Some("share_expired") => format!("cancelled (share_expired: this server's share on the node ended){after}"),
            Some("share_revoked") => format!("cancelled (share_revoked: the node's owner removed this server){after}"),
            r => match extra.cancel {
                // 0.47.6: who cancelled it, and why.
                Some(c) => {
                    let by = c.by.chars().filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.' | '@' | '/')).take(80).collect::<String>();
                    let why = c.why.as_deref().map(|w| format!(": \"{}\"", plain(w, super::cancel_info::WHY_MAX).replace('"', "'"))).unwrap_or_default();
                    format!("cancelled by {by} ({}){after}{why}", r.unwrap_or("cancelled"))
                }
                None => format!("cancelled ({}){after}", r.unwrap_or("cancelled")),
            },
        },
        "interrupted" => format!("interrupted ({}){after}", reason.unwrap_or("interrupted")),
        "unknown" => "lost (the node has no record of it; safe to retry)".to_string(),
        other => other.to_string(),
    };
    // Only ids, names and codes we generated or validated go in.
    let node = node.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>();
    let counts = tests
        .map(|t| {
            let mut s = format!("; tests {} passed, {} failed", t.passed, t.failed + t.errors);
            if t.skipped > 0 {
                s.push_str(&format!(", {} skipped", t.skipped));
            }
            s
        })
        .unwrap_or_default();
    let look = match tests {
        Some(t) if !t.passed_all() => format!("{CLI_NAME} compute logs {id} --failures"),
        _ => format!("{CLI_NAME} compute logs {id} --tail 50"),
    };
    let rust = extra.rustc.map(|r| format!(" ({})", plain(r, 60))).unwrap_or_default();
    let late = extra.late_secs.map(|l| format!(" (this server heard of it {} late)", duration(l))).unwrap_or_default();
    format!("[compute] job {id} on {node}: {what}{rust}{counts}{late}. {look} · {CLI_NAME} compute get {id} --json")
}

/// One line when a split run (`--shards`) ends: the combined result.
#[allow(clippy::too_many_arguments)]
pub fn shards_completion_text(
    job_id: &str,
    shards: usize,
    state: &str,
    exit_code: Option<i64>,
    signal: Option<i64>,
    reason: Option<&str>,
    secs: Option<i64>,
    tests: Option<&super::proto::results::TestSummary>,
    cancel: Option<&super::cancel_info::CancelInfo>,
) -> String {
    let one = completion_text(job_id, "x", state, exit_code, signal, reason, secs, tests, &Extra { cancel, ..Extra::default() });
    // Same facts, "on <node>" becomes "(<n> shards)".
    one.replacen(" on x:", &format!(" ({shards} shards):"), 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        assert_eq!(duration(5), "5s");
        assert_eq!(duration(372), "6m12s");
        assert_eq!(duration(7260), "2h01m");
        assert_eq!(
            completion_text("7f3a0000aaaa", "laptop-a", "done", Some(1), None, None, Some(372), None, &Extra::default()),
            format!("[compute] job 7f3a0000 on laptop-a: exit 1 after 6m12s. {CLI_NAME} compute logs 7f3a0000 --tail 50 · {CLI_NAME} compute get 7f3a0000 --json")
        );
        assert!(completion_text("j", "n", "failed", None, None, Some("sync_failed"), None, None, &Extra::default()).contains("failed (sync_failed)"));
        assert!(completion_text("j", "n; rm -rf", "unknown", None, None, None, None, None, &Extra::default()).contains("on nrm-rf:"));
        // A shared node ended it (0.46.3).
        assert!(completion_text("j", "n", "cancelled", None, None, Some("share_expired"), None, None, &Extra::default()).contains("share on the node ended"));
        assert!(completion_text("j", "n", "cancelled", None, None, Some("share_revoked"), None, None, &Extra::default()).contains("removed this server"));
        assert!(completion_text("j", "n", "cancelled", None, None, None, None, None, &Extra::default()).contains("cancelled (cancelled)"));
        // 0.47.6: who cancelled it and why, the why quoted and cleaned.
        let c = super::super::cancel_info::CancelInfo::new("login:pat", 1, "api", Some("freeing node for \"rc.6\""));
        let x = Extra { cancel: Some(&c), ..Default::default() };
        let t = completion_text("jobid123", "n", "cancelled", None, None, Some("cancelled"), Some(65), None, &x);
        assert!(t.starts_with("[compute] job jobid123 on n: cancelled by login:pat (cancelled) after 1m05s: \"freeing node for 'rc.6'\". "), "{t}");
        let c = super::super::cancel_info::CancelInfo::superseded("agent:ws", 1, "newjob99xyz", "ci/main");
        let x = Extra { cancel: Some(&c), ..Default::default() };
        let t = completion_text("jobid123", "n", "cancelled", None, None, Some("replaced"), None, None, &x);
        assert!(t.contains("cancelled by agent:ws (replaced): \"superseded by job newjob99 (key ci/main)\""), "{t}");
        let c = super::super::cancel_info::from_node(super::super::proto::frames::JobState::Cancelled, Some("admin_kill"), Some("stopped by the node's owner: disk"), 1).expect("a record");
        let x = Extra { cancel: Some(&c), ..Default::default() };
        let t = completion_text("jobid123", "n", "cancelled", None, None, Some("admin_kill"), None, None, &x);
        assert!(t.contains("cancelled by node-owner (admin_kill): \"stopped by the node's owner: disk\""), "{t}");
        assert_eq!(
            shards_completion_text("7f3a0000aaaa", 4, "done", Some(0), None, None, Some(61), None, None),
            format!("[compute] job 7f3a0000 (4 shards): exit 0 after 1m01s. {CLI_NAME} compute logs 7f3a0000 --tail 50 · {CLI_NAME} compute get 7f3a0000 --json")
        );
        // NEON P1-3: a cancelled split run says who cancelled it and why.
        let c = super::super::cancel_info::CancelInfo::new("login:pat", 1, "api", Some("rc.6"));
        let t = shards_completion_text("7f3a0000aaaa", 4, "cancelled", None, None, Some("cancelled"), None, None, Some(&c));
        assert!(t.starts_with("[compute] job 7f3a0000 (4 shards): cancelled by login:pat (cancelled): \"rc.6\". "), "{t}");
        let t = super::super::proto::results::TestSummary { total: 415, passed: 410, failed: 2, errors: 1, skipped: 2, ..Default::default() };
        assert_eq!(
            completion_text("7f3a0000aaaa", "mini-1", "done", Some(100), None, None, Some(61), Some(&t), &Extra::default()),
            format!("[compute] job 7f3a0000 on mini-1: exit 100 after 1m01s; tests 410 passed, 3 failed, 2 skipped. {CLI_NAME} compute logs 7f3a0000 --failures · {CLI_NAME} compute get 7f3a0000 --json")
        );
    }

    /// A stall end says the stall guard ended it, which rule fired (the
    /// server's words, from the node's detail) and how to set the limit;
    /// an older node's detail falls back to the plain rule.
    #[test]
    fn a_stall_says_which_rule_fired_and_how_to_set_it() {
        use super::super::proto::stall::{detail, words_for, StallRule, HOW_TO_SET};
        let d = detail(StallRule::NoOutputNoCpu, 1800, 0);
        let x = Extra { stall: Some(words_for(Some(&d))), ..Default::default() };
        assert_eq!(
            completion_text("ab12cd34ffff", "node-4", "timeout", None, None, Some("stalled"), Some(1900), None, &x),
            format!("[compute] job ab12cd34 on node-4: stopped by the stall guard after 31m40s: no output and no CPU for its whole --stall-timeout; {HOW_TO_SET}. {CLI_NAME} compute logs ab12cd34 --tail 50 · {CLI_NAME} compute get ab12cd34 --json")
        );
        let blind = Extra { stall: Some(words_for(Some(&detail(StallRule::CpuUnreadable, 60, 0)))), ..Default::default() };
        assert!(completion_text("j", "n", "timeout", None, None, Some("stalled"), None, None, &blind).contains("the node couldn't read its CPU"));
        let old = completion_text("j", "n", "timeout", None, None, Some("stalled"), None, None, &Extra::default());
        assert!(old.contains("stopped by the stall guard: no output for its whole --stall-timeout; set it with --stall-timeout"), "{old}");
        // A wall-clock timeout is still a timeout.
        assert!(completion_text("j", "n", "timeout", None, None, Some("timeout"), Some(60), None, &Extra::default()).contains("timed out after 1m00s"));
    }

    #[test]
    fn queue_timeout_says_what_it_waited_on_and_the_next_step() {
        // CE-12: the wait and the retry line, never "logs" (it never ran).
        let x = Extra { detail: Some("not started within 30m00s (parallel_full)"), ..Default::default() };
        assert_eq!(
            completion_text("ab12cd34ffff", "rig10-vps", "failed", None, None, Some("queue_timeout"), None, None, &x),
            format!("[compute] job ab12cd34 on rig10-vps: failed (queue_timeout): not started within 30m00s (parallel_full). Next: {CLI_NAME} compute retry ab12cd34, or submit again with a longer --queue-timeout (e.g. 4h) · {CLI_NAME} compute get ab12cd34 --json")
        );
        let bare = completion_text("ab12cd34ffff", "n", "failed", None, None, Some("queue_timeout"), None, None, &Extra::default());
        assert!(bare.contains(&format!("failed (queue_timeout). Next: {CLI_NAME} compute retry ab12cd34")), "{bare}");
    }

    #[test]
    fn late_end_and_rust_version() {
        // CE-5 / CE-4: the node's duration, the late note, the Rust version.
        let x = Extra { late_secs: Some(10_560), rustc: Some("rustc 1.99.1"), ..Default::default() };
        assert_eq!(
            completion_text("7f3a0000aaaa", "rig7-vps", "done", Some(0), None, None, Some(372), None, &x),
            format!("[compute] job 7f3a0000 on rig7-vps: exit 0 after 6m12s (rustc 1.99.1) (this server heard of it 2h56m late). {CLI_NAME} compute logs 7f3a0000 --tail 50 · {CLI_NAME} compute get 7f3a0000 --json")
        );
    }

    /// A finished run says what to pass next time; any other end doesn't.
    #[test]
    fn a_finished_run_says_the_next_expect() {
        let x = Extra { next_expect: Some("12m"), ..Default::default() };
        assert_eq!(
            completion_text("7f3a0000aaaa", "rig7-vps", "done", Some(0), None, None, Some(700), None, &x),
            format!("[compute] job 7f3a0000 on rig7-vps: exit 0 after 11m40s; next time: --expect 12m. {CLI_NAME} compute logs 7f3a0000 --tail 50 · {CLI_NAME} compute get 7f3a0000 --json")
        );
        let failed = completion_text("7f3a0000aaaa", "n", "timeout", None, None, None, Some(700), None, &x);
        assert!(!failed.contains("--expect"), "{failed}");
    }
}
