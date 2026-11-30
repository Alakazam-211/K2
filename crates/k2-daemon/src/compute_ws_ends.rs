//! How the controller settles attempts a node reports that it can't take
//! at face value (GH#91, 0.46.20). Kept apart so compute_ws.rs stays under
//! the ratchet's line limit; compute_ws.rs calls these.
//!
//! - [`attempt_is_stale`]: a node's live attempt this controller is done
//!   with, including one it has **no record of at all**. A node once kept
//!   reserving 8 CPUs and 20 GB for a job the controller had lost; `cancel`
//!   and `logs` said `job_not_found`, so nobody could free the slot.
//! - [`without_its_log`]: an end a node's snapshot reported whose log never
//!   reached this server (a lossy uplink, a stale tunnel). A `done` there
//!   ends `failed/log_incomplete`, never a clean exit 0: a submitter once
//!   took a run whose log stopped mid-way for a pass.

use k2_core::compute::proto::frames::{self, JobState};
use k2_core::compute::retry::LOG_INCOMPLETE;
use k2_core::compute::store;

/// A held snapshot end applied without its log (after `waited_secs`):
/// a `done` becomes `failed/log_incomplete` with a detail that says what
/// the node reported (its exit stays on the row); any other end keeps its
/// own state and reason (none of them reads as a pass).
pub fn without_its_log(j: &frames::LedgerJob, waited_secs: u64) -> (frames::LedgerJob, Option<String>) {
    if j.state != JobState::Done {
        return (j.clone(), None);
    }
    let said = match j.exit.as_ref().map(|x| (x.code, x.signal)) {
        Some((Some(c), _)) => format!("exit {c}"),
        Some((None, Some(s))) => format!("killed by signal {s}"),
        _ => "an end".to_string(),
    };
    let detail = format!(
        "the node reported {said}, but the job's log didn't reach this server within {waited_secs} s of that end (the stored log stops short), \
         so this is not reported as a pass; rerun it"
    );
    (frames::LedgerJob { state: JobState::Failed, reason: Some(LOG_INCOMPLETE.to_string()), ..j.clone() }, Some(detail))
}

/// Is a node's live (non-terminal) attempt one this controller is done
/// with? A newer generation, another node, an attempt already ended here,
/// or a job with no row at all. A row is always written before its assign
/// is sent, so a job a node runs with no row here is never one this
/// controller still wants: the node is told to stop it (`superseded`).
pub fn attempt_is_stale(row: Option<&store::JobRow>, node_id: &str, generation: u32) -> bool {
    match row {
        None => true,
        Some(row) => (row.generation as u32) > generation || row.node_id != node_id || (row.generation as u32 == generation && row.is_terminal()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(node: &str, generation: i64, state: &str) -> store::JobRow {
        store::JobRow { id: "abcd1234ffff".into(), node_id: node.into(), generation, state: state.into(), ..Default::default() }
    }

    /// GH#91: an attempt the controller has no row for is stale (the node
    /// is told to stop it and frees its slot); the cases that were stale
    /// before still are, and the attempt this controller runs is not.
    #[test]
    fn an_attempt_with_no_record_here_is_stale() {
        assert!(attempt_is_stale(None, "n1", 1), "no row: the controller lost it, so the node stops it");
        assert!(!attempt_is_stale(Some(&row("n1", 1, "running")), "n1", 1), "the attempt this server runs");
        assert!(!attempt_is_stale(Some(&row("n1", 1, "assigned")), "n1", 1));
        assert!(attempt_is_stale(Some(&row("n1", 2, "running")), "n1", 1), "a newer generation replaced it");
        assert!(attempt_is_stale(Some(&row("n2", 1, "running")), "n1", 1), "moved to another node");
        assert!(attempt_is_stale(Some(&row("n1", 1, "done")), "n1", 1), "already ended here");
        assert!(!attempt_is_stale(Some(&row("n1", 1, "queued")), "n1", 2), "a newer generation than this server's is never stopped here");
    }

    fn end(state: JobState, code: Option<i32>) -> frames::LedgerJob {
        frames::LedgerJob {
            job_id: "abcd1234ffff".into(),
            generation: 1,
            attempt: 1,
            plan_digest: String::new(),
            state,
            reason: None,
            started_at: Some(100),
            ended_at: Some(200),
            exit: code.map(|c| frames::ExitInfo { code: Some(c), signal: None }),
            log_seq: 223,
            boot_id: "b".into(),
        }
    }

    /// GH#91: a `done` whose log never came is `failed/log_incomplete`,
    /// saying what the node reported; the exit is kept for the row. Other
    /// ends pass through unchanged.
    #[test]
    fn a_done_without_its_log_is_never_a_clean_pass() {
        let (e, detail) = without_its_log(&end(JobState::Done, Some(0)), 120);
        assert_eq!((e.state, e.reason.as_deref()), (JobState::Failed, Some("log_incomplete")));
        assert_eq!(e.exit, Some(frames::ExitInfo { code: Some(0), signal: None }), "the node's exit stays on the row");
        assert_eq!((e.job_id.as_str(), e.generation, e.ended_at, e.log_seq), ("abcd1234ffff", 1, Some(200), 223));
        let d = detail.expect("a detail");
        assert!(d.contains("reported exit 0") && d.contains("within 120 s") && d.contains("not reported as a pass") && d.contains("rerun it"), "{d}");
        assert!(!k2_core::compute::retry::counts_against_node(e.state, e.reason.as_deref()), "a lost log is the link's, not the node's");
        for s in [JobState::Failed, JobState::Timeout, JobState::Cancelled, JobState::Interrupted] {
            let (e, d) = without_its_log(&end(s, None), 120);
            assert_eq!((e.state, e.reason, d), (s, None, None), "{s:?} keeps its own end");
        }
    }
}
