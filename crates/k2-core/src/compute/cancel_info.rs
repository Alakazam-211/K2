//! Who cancelled a job, and why (0.47.6, prd-compute-care-0476 item 4).
//!
//! Every cancel this server makes stamps one [`CancelInfo`] on the job's
//! controller-only options ([`super::store::JobCtl::cancel`], in
//! `plan_json`: no migration): a person's or agent's `k2 compute cancel
//! [--why …]`, a `--supersede` replacement, a node removed or retired, a
//! shared node taken back. A cancel the node reports by itself (its
//! owner's `jobs.kill`, a share that ended there) is stamped when its end
//! arrives, from the node's reason and detail. The job's owner sees it in
//! `get` (and `get --json`'s `result.cancelledBy`), `wait`, `logs` and the
//! `[compute]` message.
//!
//! Privacy: a node never names its owner's people across servers. What a
//! node says becomes `by: "node-owner"` (or `"node"`) plus its own words,
//! cleaned like a `--why`.

use super::proto::frames::JobState;
use super::store::{self, JobCtl, JobRow};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The longest `--why` kept (characters).
pub const WHY_MAX: usize = 240;

/// Where a cancel came from.
pub mod source {
    /// `k2 compute cancel` (one job, or `--all-mine` / `--workspace-all`).
    pub const API: &str = "api";
    /// A newer job with the same `--supersede` key replaced it.
    pub const SUPERSEDE: &str = "supersede";
    /// The node was removed from this server.
    pub const NODE_REMOVED: &str = "node_removed";
    /// "Use compute from this machine" off: the node was retired.
    pub const NODE_RETIRED: &str = "node_retired";
    /// The machine's owner took a shared node back.
    pub const SHARE_REVOKED: &str = "share_revoked";
    /// This server's share on the node ended.
    pub const SHARE_EXPIRED: &str = "share_expired";
    /// The node's owner stopped it there (`jobs.kill`).
    pub const NODE_ADMIN: &str = "node_admin";
    /// The node ended it by itself for another reason.
    pub const NODE: &str = "node";
}

/// Who `by` names when the node, not a caller here, ended the job.
pub const BY_NODE_OWNER: &str = "node-owner";
/// The node itself (no person).
pub const BY_NODE: &str = "node";

/// The node-side reason of its owner's `jobs.kill` (k2-node's
/// `admin::housekeeping::kill`).
pub const ADMIN_KILL: &str = "admin_kill";

/// One cancel: who, when, where it came from, why, and (for a supersede)
/// the job that replaced it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelInfo {
    /// `owner`, `login:<name>`, `agent:<ws>`, `node-owner`, `node`, …
    pub by: String,
    /// Unix seconds.
    pub at: i64,
    /// One of [`source`].
    pub source: String,
    /// The caller's `--why`, or this server's (or the node's) own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// A supersede: the job that replaced this one (its full id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
}

/// A `--why` (or a node's detail) as kept: one line, control characters
/// dropped, spaces folded, at most [`WHY_MAX`] characters. Empty: none.
pub fn clean_why(raw: &str) -> Option<String> {
    let one: String = raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let folded = one.split_whitespace().collect::<Vec<_>>().join(" ");
    let kept: String = folded.chars().take(WHY_MAX).collect();
    let kept = kept.trim().to_string();
    (!kept.is_empty()).then_some(kept)
}

impl CancelInfo {
    pub fn new(by: &str, at: i64, source: &str, why: Option<&str>) -> Self {
        CancelInfo { by: by.to_string(), at, source: source.to_string(), why: why.and_then(clean_why), replaced_by: None }
    }

    /// A `--supersede` replacement by `new_job` (sent by `by`, key `key`).
    pub fn superseded(by: &str, at: i64, new_job: &str, key: &str) -> Self {
        let why = format!("superseded by job {} (key {key})", super::message::short(new_job));
        CancelInfo { replaced_by: Some(new_job.to_string()), ..Self::new(by, at, source::SUPERSEDE, Some(&why)) }
    }

    /// `{by, at, source, why?, replacedBy?}`: what `get`, `logs` and `wait` show.
    pub fn json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// `cancelled by <by> (<source>): <why>`.
    pub fn words(&self) -> String {
        let why = self.why.as_deref().map(|w| format!(": {w}")).unwrap_or_default();
        format!("cancelled by {} ({}){why}", self.by, self.source)
    }
}

/// The record for a cancel the node made by itself (its end arrived with
/// `state` and `reason` and no cancel asked here), or `None`.
pub fn from_node(state: JobState, reason: Option<&str>, detail: Option<&str>, at: i64) -> Option<CancelInfo> {
    if state != JobState::Cancelled {
        return None;
    }
    let reason = reason.unwrap_or("cancelled");
    let (by, src) = match reason {
        ADMIN_KILL => (BY_NODE_OWNER, source::NODE_ADMIN),
        super::proto::share::codes::SHARE_REVOKED => (BY_NODE_OWNER, source::SHARE_REVOKED),
        super::proto::share::codes::SHARE_EXPIRED => (BY_NODE, source::SHARE_EXPIRED),
        _ => (BY_NODE, source::NODE),
    };
    Some(CancelInfo::new(by, at, src, detail))
}

/// Stamp `info` on `ctl` unless a cancel is already recorded (the first
/// cancel says who). True when it was stamped.
pub fn stamp(ctl: &mut JobCtl, info: CancelInfo) -> bool {
    if ctl.cancel.is_some() {
        return false;
    }
    ctl.cancel = Some(info);
    true
}

/// [`stamp`] on the stored job (under the caller's lock).
pub fn stamp_job(conn: &rusqlite::Connection, job_id: &str, info: CancelInfo) {
    let Some(j) = store::job_by_id(conn, job_id) else { return };
    let mut ctl = j.ctl.clone();
    if stamp(&mut ctl, info) {
        let _ = store::set_job_ctl(conn, job_id, &ctl);
    }
}

/// Record `info` on the stored job, replacing any earlier record: a
/// caller's cancel that takes (under the caller's lock).
pub fn set_job(conn: &rusqlite::Connection, job_id: &str, info: CancelInfo) {
    let Some(j) = store::job_by_id(conn, job_id) else { return };
    let mut ctl = j.ctl.clone();
    ctl.cancel = Some(info);
    let _ = store::set_job_ctl(conn, job_id, &ctl);
}

/// A node reported `state` (with `reason`, `detail`) for a job whose
/// reason here was `asked`: the record as it stands after that.
///
/// - The node ended it `cancelled` with no cancel asked here (its
///   owner's `jobs.kill`, a share that ended): the node's record
///   ([`from_node`]) replaces any earlier one.
/// - A cancel asked here: its record stays.
/// - An "only if not started" cancel that lost the race (the job runs
///   on): its record goes, as no cancel took.
pub fn on_node_state(ctl: &mut JobCtl, asked: Option<&str>, state: JobState, reason: Option<&str>, detail: Option<&str>, at: i64) {
    let cancel_asked = matches!(asked, Some("cancel_requested") | Some(super::share::pending::CANCEL));
    if !cancel_asked {
        if let Some(info) = from_node(state, reason, detail, at) {
            ctl.cancel = Some(info);
        }
    } else if asked == Some(super::share::pending::CANCEL) && !state.is_terminal() && state != JobState::Queued {
        ctl.cancel = None;
    }
}

/// End a job `cancelled` with `reason` here (a node removed or retired, a
/// share taken back) and stamp who did it.
pub fn end_cancelled(conn: &rusqlite::Connection, job_id: &str, reason: &str, by: &str, why: Option<&str>, at: i64) -> Result<(), String> {
    store::set_job_state(conn, job_id, JobState::Cancelled, Some(reason), None, at)?;
    stamp_job(conn, job_id, CancelInfo::new(by, at, reason, why));
    Ok(())
}

/// Whether a job's view shows its cancel: it ended cancelled, or a cancel
/// is on its way to the node.
pub fn shows(j: &JobRow) -> bool {
    j.state == "cancelled" || j.reason.as_deref() == Some("cancel_requested")
}

/// The `cancelledBy` object for a job's views, from its record; a job
/// from before 0.47.6 has none (the caller may read the audit log).
pub fn view(j: &JobRow) -> Option<Value> {
    shows(j).then(|| j.ctl.cancel.as_ref().map(CancelInfo::json)).flatten()
}

/// The audit-log fallback for a job cancelled before 0.47.6: `{by, at}`.
pub fn legacy_view(by: &str, at: i64) -> Value {
    json!({"by": by, "at": at})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_why_is_one_clean_line_of_at_most_240_characters() {
        assert_eq!(clean_why("  freeing node\nfor rc.6\t\u{1b}[31m "), Some("freeing node for rc.6 [31m".to_string()));
        assert_eq!(clean_why(" \n\t "), None);
        let long = "é".repeat(300);
        assert_eq!(clean_why(&long).map(|w| w.chars().count()), Some(WHY_MAX));
    }

    #[test]
    fn the_first_cancel_says_who_and_a_later_one_never_overwrites_it() {
        let mut ctl = JobCtl::default();
        assert!(stamp(&mut ctl, CancelInfo::new("agent:ws", 10, source::API, Some("freeing node for rc.6"))));
        assert!(!stamp(&mut ctl, CancelInfo::new("owner", 11, source::NODE_REMOVED, None)));
        let c = ctl.cancel.as_ref().expect("stamped");
        assert_eq!((c.by.as_str(), c.at, c.source.as_str(), c.why.as_deref()), ("agent:ws", 10, "api", Some("freeing node for rc.6")));
        assert_eq!(c.words(), "cancelled by agent:ws (api): freeing node for rc.6");
        assert_eq!(c.json(), json!({"by": "agent:ws", "at": 10, "source": "api", "why": "freeing node for rc.6"}));
    }

    #[test]
    fn a_supersede_names_the_new_job_and_its_key() {
        let c = CancelInfo::superseded("agent:ws", 5, "0123456789abcdef", "ci/main/test");
        assert_eq!(c.json(), json!({"by": "agent:ws", "at": 5, "source": "supersede", "why": "superseded by job 01234567 (key ci/main/test)", "replacedBy": "0123456789abcdef"}));
    }

    /// Privacy: whatever the node's text, `by` is never a name it sent.
    #[test]
    fn a_node_kill_is_the_node_owner_with_its_words_and_names_nobody() {
        let c = from_node(JobState::Cancelled, Some(ADMIN_KILL), Some("stopped by the node's owner: disk full\n"), 7).expect("a record");
        assert_eq!((c.by.as_str(), c.source.as_str(), c.why.as_deref()), (BY_NODE_OWNER, source::NODE_ADMIN, Some("stopped by the node's owner: disk full")));
        let c = from_node(JobState::Cancelled, Some("share_revoked"), None, 7).expect("a record");
        assert_eq!((c.by.as_str(), c.source.as_str()), (BY_NODE_OWNER, source::SHARE_REVOKED));
        let c = from_node(JobState::Cancelled, Some("share_expired"), None, 7).expect("a record");
        assert_eq!((c.by.as_str(), c.source.as_str()), (BY_NODE, source::SHARE_EXPIRED));
        assert_eq!(from_node(JobState::Interrupted, Some("node_reboot"), None, 7), None);
        assert_eq!(from_node(JobState::Done, Some(ADMIN_KILL), None, 7), None);
    }

    #[test]
    fn a_node_end_keeps_a_cancel_asked_here_and_a_lost_race_drops_it() {
        let asked = CancelInfo::new("login:pat", 3, source::API, Some("rc"));
        // Asked here, then the node ended it: the asker stays.
        let mut ctl = JobCtl { cancel: Some(asked.clone()), ..Default::default() };
        on_node_state(&mut ctl, Some("cancel_requested"), JobState::Cancelled, Some(ADMIN_KILL), None, 9);
        assert_eq!(ctl.cancel.as_ref(), Some(&asked));
        // Nobody here asked: the node's owner did.
        let mut ctl = JobCtl::default();
        on_node_state(&mut ctl, Some("node_queued"), JobState::Cancelled, Some(ADMIN_KILL), Some("stopped by the node's owner"), 9);
        assert_eq!(ctl.cancel.as_ref().map(|c| (c.by.as_str(), c.at)), Some((BY_NODE_OWNER, 9)));
        // "Only if not started" lost the race: the job runs on, no cancel.
        let mut ctl = JobCtl { cancel: Some(asked.clone()), ..Default::default() };
        on_node_state(&mut ctl, Some(crate::compute::share::pending::CANCEL), JobState::Running, None, None, 9);
        assert_eq!(ctl.cancel, None);
        // A running job's ordinary update changes nothing.
        let mut ctl = JobCtl { cancel: Some(asked.clone()), ..Default::default() };
        on_node_state(&mut ctl, Some("cancel_requested"), JobState::Running, None, None, 9);
        assert_eq!(ctl.cancel.as_ref(), Some(&asked));
    }

    #[test]
    fn only_a_cancelled_job_or_one_being_cancelled_shows_it() {
        let mut j = JobRow { state: "done".into(), ..Default::default() };
        j.ctl.cancel = Some(CancelInfo::new("owner", 1, source::API, None));
        assert_eq!(view(&j), None);
        j.reason = Some("cancel_requested".into());
        assert_eq!(view(&j), Some(json!({"by": "owner", "at": 1, "source": "api"})));
        j.state = "cancelled".into();
        j.reason = Some("cancelled".into());
        j.ctl.cancel = None;
        assert_eq!(view(&j), None);
    }
}
