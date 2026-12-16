//! The reboot card (prd-compute-care-0476 item 6a), the pure part.
//!
//! A node whose update needs a reboot no longer sends its own alert every
//! 6 hours. The controller keeps one pending list of every such node and
//! asks a person once, with one card, when no release is running. This
//! module holds that list, the rules for when to ask ([`decide`]) and
//! which cards must be up or down ([`plan`]); the daemon's
//! `compute_reboot_card` gathers the facts, posts and withdraws the cards
//! and reads the answers.
//!
//! The rules:
//! - While a release is active, nothing is asked and every card this
//!   module knows of is withdrawn, until each withdrawal is confirmed.
//! - After a release, the card comes once the controller has seen no
//!   release for [`SETTLE_SECS`] in a row, counted from the first quiet
//!   tick it saw (a watch that was down doesn't shorten it).
//! - Otherwise it comes when a node joins the list (compared with the
//!   list on the last tick), or once a day ([`REPEAT_SECS`]) while nodes
//!   still wait. A node leaving the list replaces the card quietly (no
//!   alert) so the card never names a node that no longer needs a reboot.
//! - "Remind me tomorrow" is quiet for [`DEFER_SECS`]; "Not until after
//!   the next release" is quiet until a release has come and gone.
//!
//! Asking and delivering are kept apart: an ask is a new **generation**
//! (saved first); a card is delivered for a generation to the "alerts go
//! to" workspace, and retried with a backoff until it is. Every card ever
//! posted is remembered by workspace, conversation and id until it is
//! confirmed gone, so a card left on another workspace (the target
//! changed) or another conversation (the pin changed) still comes down.
//! An answer counts only for the current generation's card on the current
//! target.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::admin;

/// The `compute_admin_settings` key that holds [`State`] (JSON).
pub const STATE_KEY: &str = "reboot_round";
/// The same nodes still waiting: ask again after a day.
pub const REPEAT_SECS: i64 = 24 * 3600;
/// After a release ends, this long with no release before asking.
pub const SETTLE_SECS: i64 = 5 * 60;
/// "Remind me tomorrow".
pub const DEFER_SECS: i64 = 24 * 3600;
/// A failed post is tried again after 1, 2, 4 … minutes, at most an hour.
pub const RETRY_FIRST_SECS: i64 = 60;
pub const RETRY_MAX_SECS: i64 = 3600;

/// One node on the pending list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingNode {
    pub id: String,
    pub name: String,
    /// Connected right now.
    #[serde(default)]
    pub online: bool,
    /// Carries this server's `release` label.
    #[serde(default)]
    pub release: bool,
}

/// A card (or, with no Thread, a note) delivered for a generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Posted {
    pub generation: u64,
    /// The workspace it went to.
    pub project: String,
    /// The Thread conversation and card id; `None` for a note (nothing to
    /// withdraw).
    pub conversation: Option<String>,
    pub card: Option<String>,
}

/// What the controller remembers between ticks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    /// Every node that needs a reboot now, by name.
    pub pending: Vec<PendingNode>,
    /// The current card's content: its generation (0 = none yet), node ids
    /// (sorted), and whether it is an alert (`false`: a quiet refresh).
    pub generation: u64,
    pub raised: Vec<String>,
    pub alert: bool,
    /// The reminder clock: when the last alert was asked.
    pub raised_at: Option<i64>,
    /// The generation a person answered (its card closed then).
    pub answered: Option<u64>,
    /// A release was active on the last tick, and when one last was.
    pub release_on: bool,
    pub release_seen_at: Option<i64>,
    pub release_reason: Option<String>,
    /// The first tick with no release after one (the settle starts here).
    pub idle_since: Option<i64>,
    /// "Remind me tomorrow": quiet until then.
    pub deferred_until: Option<i64>,
    /// "Not until after the next release": quiet until a release is seen
    /// after this time and has settled.
    pub dismissed_at: Option<i64>,
    /// Cards and notes delivered and not yet confirmed gone.
    pub posted: Vec<Posted>,
    /// The next post may be tried at; failed tries in a row.
    pub retry_at: Option<i64>,
    pub tries: u32,
}

/// What one tick decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nothing new.
    Quiet,
    /// A release is active, or ended less than [`SETTLE_SECS`] ago.
    Held(String),
    /// No node needs a reboot any more.
    Clear,
    /// A new alert generation for these nodes.
    Ask(Vec<PendingNode>),
    /// A node left the list: a new quiet generation for the rest.
    Refresh(Vec<PendingNode>),
}

impl Decision {
    /// No card may be up (a release, settling, or nothing to reboot).
    pub fn cards_down(&self) -> bool {
        matches!(self, Decision::Held(_) | Decision::Clear)
    }
}

fn ids_of(nodes: &[PendingNode]) -> Vec<String> {
    let mut v: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
    v.sort();
    v
}

/// One tick. `pending`: the nodes that need a reboot now; `release`: why
/// a release is active, if one is.
pub fn decide(st: &mut State, mut pending: Vec<PendingNode>, release: Option<String>, now: i64) -> Decision {
    pending.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    pending.dedup_by(|a, b| a.id == b.id);
    let before = ids_of(&st.pending);
    st.pending = pending;
    let ids = ids_of(&st.pending);
    if let Some(reason) = release {
        note_release(st, reason.clone(), now);
        return Decision::Held(reason);
    }
    if st.release_on || (st.release_seen_at.is_some() && st.idle_since.is_none()) {
        st.idle_since = Some(now);
    }
    st.release_on = false;
    if st.pending.is_empty() {
        // Nothing waits: an old answer says nothing about the next nodes.
        st.raised.clear();
        st.raised_at = None;
        st.deferred_until = None;
        st.dismissed_at = None;
        return Decision::Clear;
    }
    if let Some(why) = settling(st, now) {
        return Decision::Held(why);
    }
    if st.deferred_until.is_some_and(|d| now < d) {
        return Decision::Quiet;
    }
    if let Some(d) = st.dismissed_at {
        if st.release_seen_at.is_none_or(|r| r <= d) {
            return Decision::Quiet;
        }
        st.dismissed_at = None;
    }
    let joined = ids.iter().any(|i| !before.contains(i));
    let after_release = st.release_seen_at.is_some_and(|r| st.raised_at.is_none_or(|a| a < r));
    let stale = st.raised_at.is_none_or(|a| now - a >= REPEAT_SECS);
    if joined || after_release || stale {
        next_generation(st, ids, true);
        st.raised_at = Some(now);
        return Decision::Ask(st.pending.clone());
    }
    if ids != st.raised && st.answered != Some(st.generation) {
        // An alert never delivered stays an alert: a node leaving before
        // the card went out never drops its push.
        let undelivered_alert = st.alert && !st.posted.iter().any(|p| p.generation == st.generation);
        next_generation(st, ids, undelivered_alert);
        if undelivered_alert {
            return Decision::Ask(st.pending.clone());
        }
        return Decision::Refresh(st.pending.clone());
    }
    Decision::Quiet
}

/// A release is active now (seen by a tick or by an answer).
pub fn note_release(st: &mut State, reason: String, now: i64) {
    st.release_on = true;
    st.release_seen_at = Some(now);
    st.release_reason = Some(reason);
    st.idle_since = None;
}

/// Still settling after a release: why, or `None`. A release seen but no
/// quiet tick yet counts as settling too.
pub fn settling(st: &State, now: i64) -> Option<String> {
    let reason = || st.release_reason.clone().unwrap_or_else(|| "a release".into());
    if st.release_on {
        return Some(reason());
    }
    let t = st.idle_since?;
    let quiet = now.saturating_sub(t).max(0);
    (quiet < SETTLE_SECS).then(|| format!("{} ended; quiet for {quiet}s of {SETTLE_SECS}s", reason()))
}

fn next_generation(st: &mut State, ids: Vec<String>, alert: bool) {
    st.generation += 1;
    st.raised = ids;
    st.alert = alert;
    st.retry_at = None;
    st.tries = 0;
}

/// Is `p` the card that may stay up: the current generation's, on the
/// current target?
fn current(st: &State, p: &Posted, target: Option<&str>) -> bool {
    p.generation == st.generation && Some(p.project.as_str()) == target
}

/// What the daemon does this tick: take these down, and maybe post the
/// current generation (`alert`: with a push).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub withdraw: Vec<Posted>,
    pub post: Option<(String, u64, bool)>,
}

/// The cards that must come down and the post owed. `down`: no card may
/// be up ([`Decision::cards_down`]); `target`: the "alerts go to"
/// workspace. A note is dropped from the list here (nothing to withdraw).
pub fn plan(st: &mut State, down: bool, target: Option<&str>, now: i64) -> Plan {
    let generation = st.generation;
    let cur = |p: &Posted| p.generation == generation && Some(p.project.as_str()) == target;
    st.posted.retain(|p| p.card.is_some() || (!down && cur(p)));
    let withdraw = st.posted.iter().filter(|p| down || !cur(p)).cloned().collect();
    let owed = !down
        && st.generation > 0
        && !st.pending.is_empty()
        && st.answered != Some(st.generation)
        && st.retry_at.is_none_or(|r| now >= r)
        && !st.posted.iter().any(cur);
    let post = match target {
        Some(t) if owed => Some((t.to_string(), st.generation, st.alert)),
        _ => None,
    };
    Plan { withdraw, post }
}

/// A card is confirmed gone (withdrawn, or no longer waiting).
pub fn withdrawn(st: &mut State, p: &Posted) {
    st.posted.retain(|x| x != p);
}

/// A post went out.
pub fn delivered(st: &mut State, p: Posted) {
    st.retry_at = None;
    st.tries = 0;
    st.posted.push(p);
}

/// A post failed: try again after a backoff.
pub fn failed(st: &mut State, now: i64) {
    st.tries = st.tries.saturating_add(1);
    let wait = RETRY_FIRST_SECS.saturating_mul(1i64 << st.tries.saturating_sub(1).min(10)).min(RETRY_MAX_SECS);
    st.retry_at = Some(now + wait);
}

/// The answers.
pub mod answer {
    /// Acknowledge: the person reboots them (there is no remote reboot yet).
    pub const ACK: &str = "I'll reboot them";
    /// Quiet for [`super::DEFER_SECS`].
    pub const DEFER: &str = "Remind me tomorrow";
    /// Quiet until a release has come and gone.
    pub const AFTER_RELEASE: &str = "Not until after the next release";
    pub const ALL: [&str; 3] = [ACK, DEFER, AFTER_RELEASE];
}

/// Is this answer for the card that may be up now? `generation` and
/// `project` are the card's own (its action params).
pub fn check_card(st: &State, generation: u64, project: &str, target: Option<&str>) -> Result<(), String> {
    let p = Posted { generation, project: project.to_string(), conversation: None, card: None };
    let live = st.posted.iter().any(|x| x.generation == generation && x.project == project);
    if !live || !current(st, &p, target) || st.answered == Some(generation) || st.pending.is_empty() || st.raised.is_empty() {
        return Err("This reboot card is out of date (a newer one replaced it, or it no longer applies), so nothing was changed.".into());
    }
    Ok(())
}

/// Apply an answer to the state. `Err`: not an answer to this card.
pub fn apply_answer(st: &mut State, answer: &str, now: i64) -> Result<(), String> {
    match answer {
        answer::ACK => {
            st.deferred_until = None;
            st.dismissed_at = None;
            // The reminder counts from the answer, not from the ask.
            st.raised_at = Some(now);
        }
        answer::DEFER => st.deferred_until = Some(now + DEFER_SECS),
        answer::AFTER_RELEASE => {
            st.deferred_until = None;
            st.dismissed_at = Some(now);
        }
        other => return Err(format!("'{other}' isn't an answer to this card")),
    }
    st.answered = Some(st.generation);
    Ok(())
}

/// The node list in words: `a, b and c` (an offline node says so).
pub fn names(nodes: &[PendingNode]) -> String {
    let words: Vec<String> = nodes.iter().map(|n| if n.online { n.name.clone() } else { format!("{} (offline)", n.name) }).collect();
    match words.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// How to reboot safely, by hand. A controller-side drain only stops
/// this server's new work and returns at once; the machine's own drain
/// stops new work from every server that uses it. Resume only what was
/// paused for the reboot.
pub fn how(nodes: &[PendingNode], cli: &str) -> String {
    let steps = "at the machine, run sudo k2-node drain (no new jobs from any server), wait until sudo k2-node status \
         shows no running jobs, and check that no release has started since; then reboot it. When it is back, check that \
         {cli} compute node health {node} no longer shows a reboot pending, and run sudo k2-node resume only if the node \
         was taking jobs before you drained it.";
    match nodes {
        [one] => {
            let s = steps.replace("{cli}", cli).replace("{node}", &one.name);
            let mut c = s.chars();
            match c.next() {
                Some(f) => format!("{}{}", f.to_uppercase(), c.as_str()),
                None => s,
            }
        }
        _ => format!(
            "Reboot them one at a time, finishing each before the next. For each: {}",
            steps.replace("{cli}", cli).replace("{node}", "<name>")
        ),
    }
}

/// The card's question (a note says the same). The release state is what
/// the controller saw when it was sent.
pub fn prompt(nodes: &[PendingNode], cli: &str) -> String {
    let count = if nodes.len() == 1 { "1 compute node needs".to_string() } else { format!("{} compute nodes need", nodes.len()) };
    format!(
        "{count} a reboot to finish installing updates: {}. No release was running when this was sent. {} \
         You'll be asked again if another node needs one.",
        names(nodes),
        how(nodes, cli)
    )
}

/// Read the state (an unreadable one starts over).
pub fn load(conn: &Connection) -> State {
    admin::setting(conn, STATE_KEY).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

pub fn save(conn: &Connection, st: &State, at: i64) -> Result<(), String> {
    let v = serde_json::to_string(st).map_err(|e| e.to_string())?;
    admin::set_setting(conn, STATE_KEY, Some(&v), "controller", at)
}

#[cfg(test)]
#[path = "reboot_round_tests.rs"]
mod tests;
