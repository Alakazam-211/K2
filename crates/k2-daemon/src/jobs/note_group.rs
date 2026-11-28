//! A job's add and edit lines on the Thread, grouped: the same actor's
//! changes to the same job within 30 minutes post one line, not one each.
//!
//! - The first change of a window posts its full line at once and opens a
//!   group for (job, actor).
//! - A later add or edit by the same actor while the group is open is
//!   folded: no line now, only its Access Audit row (every change keeps its
//!   own audit row).
//! - A change by a different actor posts at once (and opens that actor's
//!   own group).
//! - When the 30 minutes close (the jobs loop looks every tick, so a steady
//!   stream of edits still shows at least every 30 minutes), a group that
//!   folded anything posts one summary: how many changes it covers since
//!   when, and the job's current (redacted) command.
//! - Always at once, never folded: the first change, a removal, an edit
//!   that asks for the job's secrets again, and a new share with the job
//!   (those callers don't come here, or pass `at_once`).

use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::{DateTime, Duration, Utc};
use parking_lot::Mutex;

/// How long a group stays open.
pub const WINDOW_SECS: i64 = 30 * 60;

/// One open group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub workspace_id: String,
    pub job_id: String,
    pub actor: String,
    /// What the summary calls the actor ("this workspace's agent").
    pub label: String,
    pub opened: DateTime<Utc>,
    /// Changes folded since the line that opened it.
    pub folded: u32,
}

/// What to do with one change's line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Post the full line now.
    Post,
    /// Folded into the open group: no line now.
    Folded,
}

/// The groups (pure: the clock is passed in).
#[derive(Debug, Default)]
pub struct Groups {
    open: HashMap<(String, String), Group>,
}

impl Groups {
    /// A change to `job_id` by `actor` at `now`. `at_once`: a change that
    /// always posts (it still opens the group).
    pub fn decide(&mut self, workspace_id: &str, job_id: &str, actor: &str, label: &str, at_once: bool, now: DateTime<Utc>) -> Decision {
        let key = (job_id.to_string(), actor.to_string());
        if let Some(g) = self.open.get_mut(&key) {
            if now - g.opened < Duration::seconds(WINDOW_SECS) && !at_once {
                g.folded += 1;
                return Decision::Folded;
            }
        }
        // A new window (or an at-once change): the line posts, the group
        // starts here. An at-once change in an open window keeps its count.
        let folded = match self.open.get(&key) {
            Some(g) if at_once && now - g.opened < Duration::seconds(WINDOW_SECS) => g.folded,
            _ => 0,
        };
        let opened = match self.open.get(&key) {
            Some(g) if at_once && now - g.opened < Duration::seconds(WINDOW_SECS) => g.opened,
            _ => now,
        };
        self.open.insert(
            key,
            Group { workspace_id: workspace_id.into(), job_id: job_id.into(), actor: actor.into(), label: label.into(), opened, folded },
        );
        Decision::Post
    }

    /// The job is gone: its groups close (returned, for their summaries).
    pub fn close_job(&mut self, job_id: &str) -> Vec<Group> {
        let keys: Vec<_> = self.open.keys().filter(|(j, _)| j == job_id).cloned().collect();
        keys.into_iter().filter_map(|k| self.open.remove(&k)).filter(|g| g.folded > 0).collect()
    }

    /// Groups whose window closed by `now`, removed; the ones that folded
    /// anything are returned for their summary line.
    pub fn due(&mut self, now: DateTime<Utc>) -> Vec<Group> {
        let keys: Vec<_> = self.open.iter().filter(|(_, g)| now - g.opened >= Duration::seconds(WINDOW_SECS)).map(|(k, _)| k.clone()).collect();
        keys.into_iter().filter_map(|k| self.open.remove(&k)).filter(|g| g.folded > 0).collect()
    }
}

static GROUPS: LazyLock<Mutex<Groups>> = LazyLock::new(|| Mutex::new(Groups::default()));

/// [`Groups::decide`] on the daemon's groups.
pub fn decide(workspace_id: &str, job_id: &str, actor: &str, label: &str, at_once: bool) -> Decision {
    GROUPS.lock().decide(workspace_id, job_id, actor, label, at_once, Utc::now())
}

/// A removal: the job's open groups post their summary first.
pub fn close_job(job_id: &str) -> Vec<Group> {
    GROUPS.lock().close_job(job_id)
}

/// Every jobs tick: the groups whose 30 minutes closed post their summary.
pub fn tick() {
    let due = GROUPS.lock().due(Utc::now());
    for g in due {
        summary(&g);
    }
}

/// One group's summary line: how many changes, since when, and what the
/// job runs now.
pub fn summary(g: &Group) -> bool {
    let job = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::jobs::get(&conn, &g.job_id).ok().flatten()
    };
    let Some(job) = job else { return false };
    summary_for(g, &job)
}

/// [`summary`] for a job already in hand (a removal's, gone from the store).
pub fn summary_for(g: &Group, job: &k2_core::jobs::Job) -> bool {
    let Some(path) = crate::vault::workspace_path(&g.workspace_id) else { return false };
    let body = summary_text(g, &job.name, &job.schedule.describe(), &super::routes::argv_line(&job.argv));
    crate::overlay_routes::post_workspace_note(&path, &body, "k2-job", summary_notice(g, &job.name)).is_ok()
}

/// The summary line's code.
pub const SUMMARY_CODE: &str = "job.changes_summary";

/// The summary's notice: [`SUMMARY_CODE`], the job's name, the group's actor.
pub fn summary_notice(g: &Group, job_name: &str) -> k2_core::overlay::SystemNotice {
    super::routes::job_notice(SUMMARY_CODE, job_name, &g.actor)
}

/// The summary's words.
pub fn summary_text(g: &Group, job: &str, schedule: &str, command: &str) -> String {
    let since = g.opened.with_timezone(&chrono::Local).format("%H:%M");
    let times = if g.folded == 1 { "once more".to_string() } else { format!("{} more times", g.folded) };
    format!(
        "{}: job **{job}** changed {times} by {} since {since}; now {schedule}, runs `{command}`.",
        k2_core::brand::PRODUCT_NAME,
        g.label
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t(min: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 28, 7, 2, 0).unwrap() + Duration::minutes(min)
    }

    #[test]
    fn the_same_actors_changes_to_one_job_post_once_per_window() {
        let mut g = Groups::default();
        assert_eq!(g.decide("w", "j", "agent:a", "this workspace's agent", false, t(0)), Decision::Post, "the first change posts");
        for m in 1..8 {
            assert_eq!(g.decide("w", "j", "agent:a", "x", false, t(m)), Decision::Folded, "change {m} is folded");
        }
        assert!(g.due(t(29)).is_empty(), "still open at 29 minutes");
        let closed = g.due(t(30));
        assert_eq!(closed.len(), 1, "the window closes on time, with no further edit");
        assert_eq!(closed[0].folded, 7);
        let text = summary_text(&closed[0], "collect", "every 15m", "./collect.sh [k2v:KEY]");
        assert!(text.contains("changed 7 more times by this workspace's agent since ") && text.ends_with("now every 15m, runs `./collect.sh [k2v:KEY]`."), "{text}");
        assert_eq!(g.decide("w", "j", "agent:a", "x", false, t(31)), Decision::Post, "a new window posts again");
    }

    #[test]
    fn another_actor_another_job_and_at_once_changes_post_at_once() {
        let mut g = Groups::default();
        assert_eq!(g.decide("w", "j", "agent:a", "x", false, t(0)), Decision::Post);
        assert_eq!(g.decide("w", "j", "user:ann", "ann", false, t(1)), Decision::Post, "a different actor posts at once");
        assert_eq!(g.decide("w", "k", "agent:a", "x", false, t(1)), Decision::Post, "a different job posts at once");
        assert_eq!(g.decide("w", "j", "agent:a", "x", false, t(2)), Decision::Folded);
        assert_eq!(g.decide("w", "j", "agent:a", "x", true, t(3)), Decision::Post, "a change that asks for secrets again posts at once");
        assert_eq!(g.decide("w", "j", "agent:a", "x", false, t(4)), Decision::Folded, "the window is still the first one");
        let gone = g.close_job("j");
        assert_eq!(gone.len(), 1, "a removal closes the job's groups (its folded change gets its summary)");
        assert_eq!(gone[0].folded, 2);
        assert!(g.due(t(60)).iter().all(|x| x.job_id != "j"));
    }

    /// Every job line's notice names the job and who did it (additive
    /// fields for clients that group notices): add, edit, removal, and the
    /// grouped summary.
    #[test]
    fn job_notices_carry_the_subject_and_the_actor() {
        use k2_core::overlay::PostAuthor;
        for code in ["job.added", "job.changed", "job.removed"] {
            let n = super::super::routes::job_notice(code, "collect", "owner");
            assert_eq!((n.code.as_str(), n.subject.as_deref(), n.actor.clone()), (code, Some("collect"), Some(PostAuthor::owner())));
            let n = super::super::routes::job_notice(code, "collect", "connect:ann");
            assert_eq!(n.actor, Some(PostAuthor::user("ann")), "{code}");
        }
        let mut g = Groups::default();
        g.decide("ws-x", "j", "connect:ann", "ann", false, t(0));
        g.decide("ws-x", "j", "connect:ann", "ann", false, t(1));
        let closed = g.due(t(30));
        let n = summary_notice(&closed[0], "collect");
        assert_eq!((n.code.as_str(), n.subject.as_deref(), n.actor.clone()), ("job.changes_summary", Some("collect"), Some(PostAuthor::user("ann"))));
        let v = serde_json::to_value(&n).expect("json");
        assert_eq!(v["subject"], "collect", "{v}");
        assert_eq!(v["actor"], serde_json::json!({ "kind": "user", "login": "ann" }), "shaped like doneBy: {v}");
        // The lines that are never grouped carry their own codes.
        let n = super::super::routes::grant_added_notice("collect", "connect:ann");
        assert_eq!((n.code.as_str(), n.subject.as_deref(), n.actor.clone()), ("job.grant_added", Some("collect"), Some(PostAuthor::user("ann"))));
        let n = super::super::routes::grant_added_notice("collect", "owner");
        assert_eq!((n.code.as_str(), n.actor.clone()), ("job.grant_added", Some(PostAuthor::owner())));
        let n = super::super::routes::secrets_paused_notice("collect");
        assert_eq!((n.code.as_str(), n.subject.as_deref(), n.actor.clone()), ("job.secrets_paused", Some("collect"), Some(PostAuthor::system())));
        assert_eq!(n.kind, k2_core::overlay::SystemNotice::info("x").kind, "the kind stays info");
        let plain = serde_json::to_value(k2_core::overlay::SystemNotice::info("job.added")).expect("json");
        assert!(plain.get("subject").is_none() && plain.get("actor").is_none(), "absent when not set (old readers see nothing new)");
    }

    #[test]
    fn a_window_that_folded_nothing_posts_no_summary() {
        let mut g = Groups::default();
        g.decide("w", "j", "agent:a", "x", false, t(0));
        assert!(g.due(t(31)).is_empty());
    }
}
