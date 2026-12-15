//! The reboot card (prd-compute-care-0476 item 6a), the pure part.
//!
//! A node whose update needs a reboot no longer sends its own alert every
//! 6 hours. The controller keeps one pending list of every such node and
//! asks a person once, with one card, when no release is running. This
//! module holds that list and the rules for when to ask; the daemon's
//! `compute_reboot_card` gathers the facts, posts the card and reads the
//! answer.
//!
//! The rules:
//! - While a release is active, nothing is asked, and a card that waits
//!   is taken down (no reboot is ever suggested during a release).
//! - After a release, the card comes once the release has been quiet for
//!   [`SETTLE_SECS`].
//! - Otherwise it comes when a node joins the list, or once a day
//!   ([`REPEAT_SECS`]) while the same nodes still wait.
//! - "Remind me tomorrow" is quiet for [`DEFER_SECS`]; "Not until after
//!   the next release" is quiet until a release has come and gone.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::admin;

/// The `compute_admin_settings` key that holds [`State`] (JSON).
pub const STATE_KEY: &str = "reboot_round";
/// The same nodes still waiting: ask again after a day.
pub const REPEAT_SECS: i64 = 24 * 3600;
/// After a release ends, wait this long before asking.
pub const SETTLE_SECS: i64 = 5 * 60;
/// "Remind me tomorrow".
pub const DEFER_SECS: i64 = 24 * 3600;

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

/// What the controller remembers between ticks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    /// Every node that needs a reboot now, by name.
    pub pending: Vec<PendingNode>,
    /// The node ids on the last card, sorted.
    pub raised: Vec<String>,
    pub raised_at: Option<i64>,
    /// A release was active on the last tick.
    pub release_on: bool,
    /// The last tick a release was active, and why.
    pub release_seen_at: Option<i64>,
    pub release_reason: Option<String>,
    /// "Remind me tomorrow": quiet until then.
    pub deferred_until: Option<i64>,
    /// "Not until after the next release": quiet until a release is seen
    /// after this time and has ended.
    pub dismissed_at: Option<i64>,
}

/// What one tick does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nothing to say.
    Quiet,
    /// A release is active or just ended: ask nothing. `take_down`: a
    /// release has just started, so a card that waits comes down.
    Held { reason: String, take_down: bool },
    /// No node needs a reboot any more. `take_down`: one was asked about.
    Clear { take_down: bool },
    /// Ask, with this list.
    Ask(Vec<PendingNode>),
}

/// One tick. `pending`: the nodes that need a reboot now; `release`: why
/// a release is active, if one is.
pub fn decide(st: &mut State, mut pending: Vec<PendingNode>, release: Option<String>, now: i64) -> Decision {
    pending.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    pending.dedup_by(|a, b| a.id == b.id);
    st.pending = pending;
    if let Some(reason) = release {
        let started = !st.release_on;
        st.release_on = true;
        st.release_seen_at = Some(now);
        st.release_reason = Some(reason.clone());
        return Decision::Held { reason, take_down: started };
    }
    st.release_on = false;
    if st.pending.is_empty() {
        let had = !st.raised.is_empty();
        st.raised.clear();
        st.raised_at = None;
        return Decision::Clear { take_down: had };
    }
    if let Some(t) = st.release_seen_at.filter(|t| now - t < SETTLE_SECS) {
        let reason = st.release_reason.clone().unwrap_or_else(|| "a release".into());
        return Decision::Held { reason: format!("{reason} ended {}s ago", now - t), take_down: false };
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
    let ids: Vec<String> = {
        let mut v: Vec<String> = st.pending.iter().map(|n| n.id.clone()).collect();
        v.sort();
        v
    };
    let joined = ids.iter().any(|i| !st.raised.contains(i));
    let after_release = st.release_seen_at.is_some_and(|r| st.raised_at.is_none_or(|a| a < r));
    let stale = st.raised_at.is_none_or(|a| now - a >= REPEAT_SECS);
    if joined || after_release || stale {
        st.raised = ids;
        st.raised_at = Some(now);
        return Decision::Ask(st.pending.clone());
    }
    Decision::Quiet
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

/// Apply an answer to the state. `Err`: not an answer to this card.
pub fn apply_answer(st: &mut State, answer: &str, now: i64) -> Result<(), String> {
    match answer {
        answer::ACK => {
            st.deferred_until = None;
            st.dismissed_at = None;
        }
        answer::DEFER => st.deferred_until = Some(now + DEFER_SECS),
        answer::AFTER_RELEASE => {
            st.deferred_until = None;
            st.dismissed_at = Some(now);
        }
        other => return Err(format!("'{other}' isn't an answer to this card")),
    }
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

/// The card's question.
pub fn prompt(nodes: &[PendingNode], cli: &str) -> String {
    let how = match nodes {
        [one] => format!(
            "Drain it first ({cli} compute node drain {n}), reboot it at the machine, then {cli} compute node resume {n}.",
            n = one.name
        ),
        _ => format!(
            "Reboot them one at a time: drain each first ({cli} compute node drain <name>), reboot it at the machine, \
             then {cli} compute node resume <name>."
        ),
    };
    let count = if nodes.len() == 1 { "1 compute node needs".to_string() } else { format!("{} compute nodes need", nodes.len()) };
    format!(
        "{count} a reboot to finish installing updates: {}. No release is running. {how} \
         You'll be asked again if another node needs one.",
        names(nodes)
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
mod tests {
    use super::*;

    fn node(id: &str) -> PendingNode {
        PendingNode { id: id.into(), name: format!("node-{id}"), online: true, release: false }
    }

    fn six() -> Vec<PendingNode> {
        ["a", "b", "c", "d", "e", "f"].iter().map(|i| node(i)).collect()
    }

    #[test]
    fn six_nodes_ask_once_and_a_seventh_asks_again() {
        let mut st = State::default();
        match decide(&mut st, six(), None, 1000) {
            Decision::Ask(list) => assert_eq!(list.len(), 6),
            other => panic!("{other:?}"),
        }
        for t in [1060, 1120, 1900] {
            assert_eq!(decide(&mut st, six(), None, t), Decision::Quiet, "the same six: quiet");
        }
        let mut seven = six();
        seven.push(node("g"));
        assert!(matches!(decide(&mut st, seven.clone(), None, 2000), Decision::Ask(l) if l.len() == 7), "a new node asks again");
        assert_eq!(decide(&mut st, seven.clone(), None, 2060), Decision::Quiet);
        assert_eq!(decide(&mut st, seven.clone(), None, 2000 + REPEAT_SECS - 1), Decision::Quiet, "within a day: quiet");
        assert!(matches!(decide(&mut st, seven, None, 2000 + REPEAT_SECS), Decision::Ask(_)), "a day later: once more");
    }

    #[test]
    fn a_node_that_rebooted_leaves_quietly_and_an_empty_list_takes_the_card_down() {
        let mut st = State::default();
        assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
        let five: Vec<_> = six().into_iter().skip(1).collect();
        assert_eq!(decide(&mut st, five, None, 1060), Decision::Quiet, "a shorter list is no news");
        assert_eq!(decide(&mut st, vec![], None, 1120), Decision::Clear { take_down: true });
        assert_eq!(decide(&mut st, vec![], None, 1180), Decision::Clear { take_down: false });
        assert!(matches!(decide(&mut st, vec![node("a")], None, 1240), Decision::Ask(_)), "a fresh list asks at once");
    }

    #[test]
    fn a_release_holds_every_ask_and_the_card_comes_after_it_settles() {
        let mut st = State::default();
        let r = Some("release run 0123abcd is running".to_string());
        assert_eq!(
            decide(&mut st, six(), r.clone(), 1000),
            Decision::Held { reason: "release run 0123abcd is running".into(), take_down: true },
            "the first tick of a release takes a waiting card down"
        );
        for t in [1060, 1120, 1000 + 2 * REPEAT_SECS] {
            assert!(matches!(decide(&mut st, six(), r.clone(), t), Decision::Held { take_down: false, .. }), "no ask during a release, ever");
        }
        let end = 1000 + 2 * REPEAT_SECS;
        assert!(matches!(decide(&mut st, six(), None, end + 60), Decision::Held { take_down: false, .. }), "settling");
        assert!(matches!(decide(&mut st, six(), None, end + SETTLE_SECS), Decision::Ask(l) if l.len() == 6), "after the settle");
        assert_eq!(decide(&mut st, six(), None, end + SETTLE_SECS + 60), Decision::Quiet);
    }

    #[test]
    fn a_release_after_a_card_asks_again_once_it_ends() {
        let mut st = State::default();
        assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
        assert!(matches!(decide(&mut st, six(), Some("r".into()), 2000), Decision::Held { take_down: true, .. }));
        assert!(matches!(decide(&mut st, six(), None, 2000 + SETTLE_SECS), Decision::Ask(_)), "one card after the release");
        assert_eq!(decide(&mut st, six(), None, 2000 + SETTLE_SECS + 60), Decision::Quiet);
    }

    #[test]
    fn answers_defer_and_dismiss_until_the_next_release() {
        let mut st = State::default();
        assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
        apply_answer(&mut st, answer::DEFER, 1100).unwrap();
        let mut seven = six();
        seven.push(node("g"));
        assert_eq!(decide(&mut st, seven.clone(), None, 1200), Decision::Quiet, "deferred: even a new node waits");
        assert!(matches!(decide(&mut st, seven.clone(), None, 1100 + DEFER_SECS), Decision::Ask(_)), "tomorrow");

        apply_answer(&mut st, answer::AFTER_RELEASE, 200_000).unwrap();
        assert_eq!(decide(&mut st, seven.clone(), None, 200_000 + 3 * REPEAT_SECS), Decision::Quiet, "no release yet: quiet");
        let t = 200_000 + 3 * REPEAT_SECS + 100;
        assert!(matches!(decide(&mut st, seven.clone(), Some("r".into()), t), Decision::Held { .. }));
        assert!(matches!(decide(&mut st, seven.clone(), None, t + SETTLE_SECS), Decision::Ask(_)), "after the next release");
        assert_eq!(st.dismissed_at, None);

        assert_eq!(apply_answer(&mut st, "Reboot everything", 1).unwrap_err(), "'Reboot everything' isn't an answer to this card");
    }

    #[test]
    fn the_prompt_names_every_node_once_and_how_to_reboot_them() {
        let mut nodes = vec![node("b"), node("a")];
        nodes[1].online = false;
        let mut st = State::default();
        let Decision::Ask(list) = decide(&mut st, nodes.clone(), None, 1) else { panic!() };
        assert_eq!(list.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["node-a", "node-b"], "sorted by name");
        let p = prompt(&list, "kx");
        assert!(p.starts_with("2 compute nodes need a reboot to finish installing updates: node-a (offline) and node-b."), "{p}");
        assert!(p.contains("No release is running.") && p.contains("kx compute node drain <name>") && p.contains("one at a time"), "{p}");
        let one = prompt(&list[1..], "kx");
        assert!(one.starts_with("1 compute node needs a reboot to finish installing updates: node-b."), "{one}");
        assert!(one.contains("kx compute node drain node-b") && one.contains("kx compute node resume node-b"), "{one}");
        assert_eq!(names(&six()), "node-a, node-b, node-c, node-d, node-e and node-f");
    }

    #[test]
    fn the_state_round_trips_through_the_settings_table() {
        let c = crate::db::isolated_test_connection();
        assert_eq!(load(&c), State::default());
        let mut st = State::default();
        decide(&mut st, six(), None, 5);
        save(&c, &st, 5).unwrap();
        assert_eq!(load(&c), st);
        admin::set_setting(&c, STATE_KEY, Some("not json"), "x", 6).unwrap();
        assert_eq!(load(&c), State::default(), "an unreadable state starts over");
    }
}
