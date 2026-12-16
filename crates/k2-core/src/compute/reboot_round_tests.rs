//! The reboot card's rules (prd-compute-care-0476 6a), pure.

use super::*;

fn node(id: &str) -> PendingNode {
    PendingNode { id: id.into(), name: format!("node-{id}"), online: true, release: false }
}

fn nodes(ids: &[&str]) -> Vec<PendingNode> {
    ids.iter().map(|i| node(i)).collect()
}

fn six() -> Vec<PendingNode> {
    nodes(&["a", "b", "c", "d", "e", "f"])
}

fn card(generation: u64, project: &str, id: &str) -> Posted {
    Posted { generation, project: project.into(), conversation: Some(format!("conv-{project}")), card: Some(id.into()) }
}

#[test]
fn six_nodes_ask_once_and_a_seventh_asks_again() {
    let mut st = State::default();
    match decide(&mut st, six(), None, 1000) {
        Decision::Ask(list) => assert_eq!(list.len(), 6),
        other => panic!("{other:?}"),
    }
    assert_eq!((st.generation, st.alert), (1, true));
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

/// A node that leaves replaces the card quietly (no alert, the reminder
/// clock unchanged); the same node coming back before a day is a join.
#[test]
fn a_node_leaving_refreshes_quietly_and_coming_back_asks_again() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, nodes(&["a", "b"]), None, 1000), Decision::Ask(_)));
    delivered(&mut st, card(1, "ws-a", "c1"));
    let g = st.generation;
    match decide(&mut st, nodes(&["a"]), None, 1060) {
        Decision::Refresh(l) => assert_eq!(l, nodes(&["a"])),
        other => panic!("a shorter list replaces the card quietly: {other:?}"),
    }
    assert_eq!((st.generation, st.alert, st.raised_at, st.raised.clone()), (g + 1, false, Some(1000), vec!["a".to_string()]));
    assert_eq!(decide(&mut st, nodes(&["a"]), None, 1120), Decision::Quiet);
    assert!(matches!(decide(&mut st, nodes(&["a", "b"]), None, 1180), Decision::Ask(l) if l.len() == 2), "b came back: a join, before a day");
    assert_eq!(st.raised_at, Some(1180));
}

#[test]
fn an_empty_list_clears_and_a_fresh_list_asks_at_once() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
    assert_eq!(decide(&mut st, vec![], None, 1120), Decision::Clear);
    assert!(Decision::Clear.cards_down());
    assert!(matches!(decide(&mut st, nodes(&["a"]), None, 1240), Decision::Ask(_)));
}

/// The settle counts from the first tick that saw no release: +299 s is
/// still held, +300 s asks, and a watch that was down for an hour starts
/// the count when it comes back (never asks on its first quiet tick).
#[test]
fn the_settle_counts_five_quiet_minutes_from_the_first_quiet_tick() {
    let mut st = State::default();
    let r = || Some("release run 0123abcd is running".to_string());
    assert_eq!(decide(&mut st, six(), r(), 1000), Decision::Held("release run 0123abcd is running".into()));
    assert!(decide(&mut st, six(), r(), 1060).cards_down());
    let first_quiet = 1120;
    assert!(decide(&mut st, six(), None, first_quiet).cards_down(), "first quiet tick: held");
    assert!(decide(&mut st, six(), None, first_quiet + SETTLE_SECS - 1).cards_down(), "+299 s: held");
    assert!(matches!(decide(&mut st, six(), None, first_quiet + SETTLE_SECS), Decision::Ask(_)), "+300 s: asks");
    assert_eq!(decide(&mut st, six(), None, first_quiet + SETTLE_SECS + 60), Decision::Quiet);

    // A release, then the watch is down an hour: its first tick is held.
    let t = 100_000;
    assert!(decide(&mut st, six(), r(), t).cards_down());
    assert!(decide(&mut st, six(), None, t + 3600).cards_down(), "a late first quiet tick starts the settle");
    assert!(decide(&mut st, six(), None, t + 3600 + SETTLE_SECS - 1).cards_down());
    assert!(matches!(decide(&mut st, six(), None, t + 3600 + SETTLE_SECS), Decision::Ask(_)));

    // A release coming back during the settle starts it over.
    let u = 200_000;
    assert!(decide(&mut st, six(), r(), u).cards_down());
    assert!(decide(&mut st, six(), None, u + 60).cards_down());
    assert!(decide(&mut st, six(), r(), u + 120).cards_down());
    assert!(decide(&mut st, six(), None, u + 180).cards_down());
    assert!(decide(&mut st, six(), None, u + 180 + SETTLE_SECS - 1).cards_down(), "counted from the new first quiet tick");
    assert!(matches!(decide(&mut st, six(), None, u + 180 + SETTLE_SECS), Decision::Ask(_)));
}

#[test]
fn answers_defer_and_dismiss_until_the_next_release() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
    apply_answer(&mut st, answer::DEFER, 1100).unwrap();
    assert_eq!(st.answered, Some(st.generation));
    let mut seven = six();
    seven.push(node("g"));
    assert_eq!(decide(&mut st, seven.clone(), None, 1200), Decision::Quiet, "deferred: even a new node waits");
    assert!(matches!(decide(&mut st, seven.clone(), None, 1100 + DEFER_SECS), Decision::Ask(_)), "tomorrow");

    apply_answer(&mut st, answer::AFTER_RELEASE, 200_000).unwrap();
    assert_eq!(decide(&mut st, seven.clone(), None, 200_000 + 3 * REPEAT_SECS), Decision::Quiet, "no release yet: quiet");
    let t = 200_000 + 3 * REPEAT_SECS + 100;
    assert!(decide(&mut st, seven.clone(), Some("r".into()), t).cards_down());
    assert!(decide(&mut st, seven.clone(), None, t + 60).cards_down());
    assert!(matches!(decide(&mut st, seven.clone(), None, t + 60 + SETTLE_SECS), Decision::Ask(_)), "after the next release");
    assert_eq!(st.dismissed_at, None);

    assert_eq!(apply_answer(&mut st, "Reboot everything", 1).unwrap_err(), "'Reboot everything' isn't an answer to this card");
}

/// While a release is active every known card comes down, whatever else
/// changed, and stays listed until its withdrawal is confirmed.
#[test]
fn every_card_comes_down_during_a_release_until_confirmed() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
    let p = plan(&mut st, false, Some("ws-a"), 1000);
    assert_eq!(p.post, Some(("ws-a".into(), 1, true)));
    delivered(&mut st, card(1, "ws-a", "c1"));
    assert_eq!(plan(&mut st, false, Some("ws-a"), 1060), Plan::default(), "delivered: nothing more");

    // The target moves to ws-b: ws-a's card comes down, ws-b gets one.
    let p = plan(&mut st, false, Some("ws-b"), 1120);
    assert_eq!(p.withdraw, vec![card(1, "ws-a", "c1")]);
    assert_eq!(p.post, Some(("ws-b".into(), 1, true)));
    delivered(&mut st, card(1, "ws-b", "c2"));

    // A release: both come down; a failed withdrawal is tried again.
    let d = decide(&mut st, six(), Some("r".into()), 1180);
    let p = plan(&mut st, d.cards_down(), Some("ws-b"), 1180);
    assert_eq!(p.withdraw, vec![card(1, "ws-a", "c1"), card(1, "ws-b", "c2")]);
    assert_eq!(p.post, None);
    withdrawn(&mut st, &card(1, "ws-b", "c2"));
    let d = decide(&mut st, six(), Some("r".into()), 1240);
    let p = plan(&mut st, d.cards_down(), Some("ws-b"), 1240);
    assert_eq!(p.withdraw, vec![card(1, "ws-a", "c1")], "the one not confirmed is tried again");
    withdrawn(&mut st, &card(1, "ws-a", "c1"));
    assert!(st.posted.is_empty());
}

/// A post that fails is retried with a backoff; nothing waits a day for
/// it. Setting the target later delivers the ask that waited. An answered
/// card is never posted again.
#[test]
fn a_failed_or_undeliverable_post_is_retried_and_an_answer_stops_it() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
    assert_eq!(plan(&mut st, false, None, 1000).post, None, "no target: nothing to post yet");
    assert_eq!(plan(&mut st, false, Some("ws-a"), 5000).post, Some(("ws-a".into(), 1, true)), "the target was set: the waiting ask goes");
    failed(&mut st, 5000);
    assert_eq!(st.retry_at, Some(5060));
    assert_eq!(plan(&mut st, false, Some("ws-a"), 5059).post, None, "backing off");
    assert!(plan(&mut st, false, Some("ws-a"), 5060).post.is_some());
    failed(&mut st, 5060);
    assert_eq!(st.retry_at, Some(5180), "then 2 minutes");
    for _ in 0..20 {
        failed(&mut st, 6000);
    }
    assert_eq!(st.retry_at, Some(6000 + RETRY_MAX_SECS), "at most an hour");
    delivered(&mut st, card(1, "ws-a", "c1"));
    assert_eq!((st.retry_at, st.tries), (None, 0));
    apply_answer(&mut st, answer::ACK, 7000).unwrap();
    // The card closed by its answer and the target moved: no post again.
    let p = plan(&mut st, false, Some("ws-b"), 7060);
    assert_eq!(p.post, None, "an answered generation isn't asked again");
    assert_eq!(p.withdraw, vec![card(1, "ws-a", "c1")]);
}

#[test]
fn a_note_has_nothing_to_withdraw_and_is_not_sent_twice() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
    let note = Posted { generation: 1, project: "ws-a".into(), conversation: None, card: None };
    delivered(&mut st, note.clone());
    assert_eq!(plan(&mut st, false, Some("ws-a"), 1060), Plan::default());
    let d = decide(&mut st, six(), Some("r".into()), 1120);
    assert_eq!(plan(&mut st, d.cards_down(), Some("ws-a"), 1120), Plan::default(), "a note is dropped, never withdrawn");
    assert!(st.posted.is_empty());
}

/// Only the current generation's card on the current target may be
/// answered: an old card, a card on the old target or an answered one
/// is refused.
#[test]
fn only_the_live_card_may_be_answered() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, nodes(&["a", "b"]), None, 1000), Decision::Ask(_)));
    delivered(&mut st, card(1, "ws-a", "c1"));
    check_card(&st, 1, "ws-a", Some("ws-a")).unwrap();
    assert!(check_card(&st, 1, "ws-a", Some("ws-b")).is_err(), "the target moved");
    assert!(matches!(decide(&mut st, nodes(&["a"]), None, 1060), Decision::Refresh(_)));
    delivered(&mut st, card(2, "ws-a", "c2"));
    let e = check_card(&st, 1, "ws-a", Some("ws-a")).unwrap_err();
    assert!(e.starts_with("This reboot card is out of date"), "{e}");
    check_card(&st, 2, "ws-a", Some("ws-a")).unwrap();
    apply_answer(&mut st, answer::DEFER, 1100).unwrap();
    assert!(check_card(&st, 2, "ws-a", Some("ws-a")).is_err(), "answered once");
    assert!(check_card(&st, 7, "ws-a", Some("ws-a")).is_err(), "never posted");
}

#[test]
fn the_prompt_names_every_node_and_how_to_reboot_safely() {
    let mut list = vec![node("b"), node("a")];
    list[1].online = false;
    let mut st = State::default();
    let Decision::Ask(list) = decide(&mut st, list, None, 1) else { panic!() };
    assert_eq!(list.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["node-a", "node-b"], "sorted by name");
    let p = prompt(&list, "kx");
    assert!(p.starts_with("2 compute nodes need a reboot to finish installing updates: node-a (offline) and node-b."), "{p}");
    assert!(p.contains("No release was running when this was sent."), "an observation at send time: {p}");
    assert!(p.contains("one at a time") && p.contains("sudo k2-node drain (no new jobs from any server)"), "{p}");
    assert!(p.contains("wait until sudo k2-node status shows no running jobs") && p.contains("no release has started since"), "{p}");
    assert!(p.contains("kx compute node health <name> no longer shows a reboot pending"), "{p}");
    assert!(p.contains("sudo k2-node resume only if the node was taking jobs before you drained it"), "{p}");
    assert!(!p.contains("compute node drain") && !p.contains("compute node resume"), "never the controller-side drain or resume: {p}");
    let one = prompt(&list[1..], "kx");
    assert!(one.starts_with("1 compute node needs a reboot to finish installing updates: node-b."), "{one}");
    assert!(one.contains(" At the machine, run sudo k2-node drain") && one.contains("kx compute node health node-b"), "{one}");
    assert_eq!(names(&six()), "node-a, node-b, node-c, node-d, node-e and node-f");
}

#[test]
fn the_state_round_trips_through_the_settings_table() {
    let c = crate::db::isolated_test_connection();
    assert_eq!(load(&c), State::default());
    let mut st = State::default();
    decide(&mut st, six(), None, 5);
    delivered(&mut st, card(1, "ws-a", "c1"));
    save(&c, &st, 5).unwrap();
    assert_eq!(load(&c), st);
    admin::set_setting(&c, STATE_KEY, Some("not json"), "x", 6).unwrap();
    assert_eq!(load(&c), State::default(), "an unreadable state starts over");
}

/// An answer for nodes that have all rebooted says nothing about the next
/// ones: an empty list forgets "remind me tomorrow" and "not until after
/// the next release".
#[test]
fn an_empty_list_forgets_deferrals_and_dismissals() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, nodes(&["a"]), None, 1000), Decision::Ask(_)));
    apply_answer(&mut st, answer::AFTER_RELEASE, 1100).unwrap();
    assert_eq!(decide(&mut st, vec![], None, 1200), Decision::Clear);
    assert!(matches!(decide(&mut st, six(), None, 50 * 86_400), Decision::Ask(_)), "new nodes weeks later, no release in between: asked");
    apply_answer(&mut st, answer::DEFER, 50 * 86_400 + 10).unwrap();
    assert_eq!(decide(&mut st, vec![], None, 50 * 86_400 + 20), Decision::Clear);
    assert!(matches!(decide(&mut st, nodes(&["a"]), None, 50 * 86_400 + 80), Decision::Ask(_)), "the deferral went with the list");
}

/// "I'll reboot them" restarts the reminder clock: no new ask a minute
/// after an answer given just before the day was up.
#[test]
fn an_acknowledgement_restarts_the_reminder() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
    apply_answer(&mut st, answer::ACK, 1000 + REPEAT_SECS - 60).unwrap();
    assert_eq!(decide(&mut st, six(), None, 1000 + REPEAT_SECS + 60), Decision::Quiet);
    assert!(matches!(decide(&mut st, six(), None, 1000 + 2 * REPEAT_SECS - 60), Decision::Ask(_)));
}

/// A release an answer saw (between ticks) counts like one a tick saw: it
/// holds, and the card comes back once it has settled.
#[test]
fn a_release_seen_by_an_answer_holds_and_settles() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, six(), None, 1000), Decision::Ask(_)));
    assert_eq!(settling(&st, 1010), None);
    note_release(&mut st, "job abcd1234 for 1.0.0 is running".into(), 1020);
    assert_eq!(settling(&st, 1021).as_deref(), Some("job abcd1234 for 1.0.0 is running"));
    assert!(decide(&mut st, six(), None, 1060).cards_down(), "the release ended before the tick: settling starts");
    assert!(settling(&st, 1060 + SETTLE_SECS - 1).is_some());
    assert!(matches!(decide(&mut st, six(), None, 1060 + SETTLE_SECS), Decision::Ask(_)), "asked again after it");
    assert_eq!(settling(&st, 1060 + SETTLE_SECS), None);
    st.idle_since = Some(5000);
    assert!(settling(&st, 4000).is_some_and(|w| w.contains("quiet for 0s")), "a clock that went back never underflows");
}

/// A node leaving before the alert went out (no target yet, or a post
/// backing off) keeps the alert: the replacement still pushes.
#[test]
fn an_undelivered_alert_stays_an_alert_when_a_node_leaves() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, nodes(&["a", "b"]), None, 1000), Decision::Ask(_)));
    match decide(&mut st, nodes(&["a"]), None, 1060) {
        Decision::Ask(l) => assert_eq!(l, nodes(&["a"])),
        other => panic!("never delivered: still an alert, {other:?}"),
    }
    assert_eq!((st.generation, st.alert, st.raised_at), (2, true, Some(1000)), "the reminder clock is the first ask's");
    assert_eq!(plan(&mut st, false, Some("ws-a"), 1060).post, Some(("ws-a".into(), 2, true)));
    delivered(&mut st, card(2, "ws-a", "c2"));
    assert!(matches!(decide(&mut st, nodes(&["a", "c"]), None, 1120), Decision::Ask(_)));
    delivered(&mut st, card(3, "ws-a", "c3"));
    assert!(matches!(decide(&mut st, nodes(&["a"]), None, 1180), Decision::Refresh(_)), "delivered: a quiet refresh");
    assert!(!st.alert);
}

/// A card left up by a failed withdrawal after the list emptied can't be
/// answered.
#[test]
fn a_card_for_an_empty_list_cant_be_answered() {
    let mut st = State::default();
    assert!(matches!(decide(&mut st, nodes(&["a"]), None, 1000), Decision::Ask(_)));
    delivered(&mut st, card(1, "ws-a", "c1"));
    check_card(&st, 1, "ws-a", Some("ws-a")).unwrap();
    assert_eq!(decide(&mut st, vec![], None, 1060), Decision::Clear);
    assert!(check_card(&st, 1, "ws-a", Some("ws-a")).is_err());
}
