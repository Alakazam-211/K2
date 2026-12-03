//! The Steward's round-1 review of the takeover lane (12-03): M1 (no undo
//! once K5 commits), M2 (the launch recovers an interrupted switch), the
//! SHOULDs and NITs. A child of `tests` (its scene and helpers).

use super::*;

/// M1: a commit in flight when the undo begins (it holds commit.lock, so
/// it lands before the veto returns): the facts see it and nothing is
/// undone; K5's daemon keeps running on the moved home.
#[test]
fn m1_a_commit_landing_as_the_undo_begins_is_finished_not_undone() {
    let os = scene();
    *os.late_commit.borrow_mut() = Some(super::super::fake::LateCommit::AtVeto);
    let out = Takeover::new(plan(), &os, vec![]).run();
    match &out {
        Outcome::Done(notes) => assert!(notes.iter().any(|n| n.contains("failed after the commit")), "{notes:?}"),
        other => panic!("{other:?}"),
    }
    assert!(idx(&os, "k5-commit") < idx(&os, "veto"), "the commit landed first");
    assert!(os.logged("bootout dev.k5.daemon").is_none(), "decided before any undo step: K5's daemon never stopped");
    assert!(os.logged(&format!("run {K5_DAEMON} {UNDO_HOME_ARG}")).is_none(), "the home move was never undone");
    assert!(marker::present(&os, Path::new(NEW)));
    assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())));
    assert!(os.job_loaded("dev.k5.daemon") && !os.job_loaded("dev.k2.daemon"));
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k2")), Some(Node::Link(K5_CLI.into())));
    assert_eq!(handoff_state(&os).as_deref(), Some("committed"));
}

/// M1 and its bite: a commit that lands as the undo stops K5's daemon
/// (after the veto's facts said no commit). The re-check once the daemon
/// is gone sees it: K5's daemon starts again, the links go back to K5's
/// CLI, and the home move is never undone. Take the re-check out of
/// `undo_start_new` (scripts/test/k5-takeover-bites.sh) and this fails.
#[test]
fn m1_a_commit_seen_once_k5s_daemon_stops_stops_the_undo() {
    let os = scene();
    *os.late_commit.borrow_mut() = Some(super::super::fake::LateCommit::AtStop);
    let out = Takeover::new(plan(), &os, vec![]).run();
    assert!(matches!(&out, Outcome::Done(n) if n.iter().any(|n| n.contains("failed after the commit"))), "{out:?}");
    assert!(idx(&os, "veto") < idx(&os, "k5-commit"), "the commit came after the veto's facts");
    assert!(os.logged(&format!("run {K5_DAEMON} {UNDO_HOME_ARG}")).is_none(), "the home move was never undone");
    assert!(marker::present(&os, Path::new(NEW)));
    assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())));
    assert!(os.job_loaded("dev.k5.daemon"), "K5's daemon runs again");
    assert!(os.node(&format!("{AGENTS}/dev.k5.daemon.plist")).is_some(), "its job file stays");
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k2")), Some(Node::Link(K5_CLI.into())), "links back on K5's CLI");
    assert!(os.two_daemons.borrow().is_empty(), "{:?}", os.two_daemons.borrow());
}

/// M1: once the veto is in, K5's daemon commits no more: an undo is a
/// whole undo, and the next run clears the veto so it commits again.
#[test]
fn m1_no_commit_after_the_veto_and_a_new_run_clears_it() {
    let os = scene();
    let out = Takeover::new(plan(), &os, vec![]).with_fail_after(Some(RELEASE_HOME.into())).run();
    assert!(matches!(out, Outcome::RolledBack { .. }), "{out:?}");
    assert!(*os.vetoed.borrow());
    assert_k2_in_charge(&os);
    let again = Takeover::new(plan(), &os, vec![]).run();
    assert!(matches!(again, Outcome::Done(_)), "{again:?}");
    assert!(!*os.vetoed.borrow());
    assert!(marker::present(&os, Path::new(NEW)));
}

/// M1: the facts fail closed. Anything at the marker's name, the move
/// journal at done or unreadable, the import record stored or unreadable:
/// committed (no undo).
#[test]
fn m1_the_commit_facts_fail_closed() {
    let os = scene();
    let t = Takeover::new(plan(), &os, vec![]);
    let record = format!("{OLD}/app-state/k2-handover.json");
    let journal = format!("{OLD}/run/k5-move/move.json");
    assert!(!t.committed());
    os.put(&record, r#"{"v":1,"result":"received"}"#);
    assert!(!t.committed(), "received is not a commit");
    os.put(&record, "{garbage");
    assert!(t.committed(), "an unreadable import record");
    os.put(&record, r#"{"v":1,"result":"stored"}"#);
    assert!(t.committed(), "stored");
    os.put(&record, r#"{"v":1,"result":"received"}"#);
    os.put(&journal, r#"{"phase":"rewritten"}"#);
    assert!(!t.committed());
    os.put(&journal, r#"{"phase":"done"}"#);
    assert!(t.committed(), "the move journal at done");
    os.put(&journal, "{");
    assert!(t.committed(), "an unreadable move journal");
    os.put(&journal, r#"{"phase":"planned"}"#);
    assert!(!t.committed());
    os.put(&format!("{NEW}/takeover.json"), "not a marker");
    assert!(t.committed(), "anything at the marker's name");
}

/// M2: a kill at every step, then K5's next launch (the app's launch
/// recovery, `entry::recover_with`, no K2 socket): before the commit K2 is
/// back in charge; after it the takeover is finished. Never K5's daemon
/// on K2's home with the switch half done.
#[test]
fn m2_the_launch_recovers_a_kill_at_every_step() {
    let names = Takeover::new(plan(), &scene(), vec![]).step_names();
    for step in names {
        let os = scene();
        let out = Takeover::new(plan(), &os, vec![]).with_kill_after(Some(step.into())).run();
        assert_eq!(out, Outcome::Killed(step.into()));
        // The process died.
        os.engine_lock.borrow_mut().take();
        os.gate.borrow_mut().take();
        let committed = marker::present(&os, Path::new(NEW));
        if step == AWAIT_MARKER {
            // The journal says finished before the kill: nothing to recover.
            assert!(super::super::entry::recover_with(&Takeover::new(plan(), &os, vec![])).is_none());
            assert!(committed && os.job_loaded("dev.k5.daemon"));
            continue;
        }
        let r = super::super::entry::recover_with(&Takeover::new(plan(), &os, vec![])).unwrap_or_else(|| panic!("{step}: nothing recovered"));
        if committed {
            assert!(matches!(r.outcome, Outcome::Done(_)), "{step}: {:?}", r.outcome);
            assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())), "{step}");
            assert!(os.job_loaded("dev.k5.daemon"), "{step}");
        } else {
            assert!(matches!(r.outcome, Outcome::RolledBack { .. }), "{step}: {:?}", r.outcome);
            assert_k2_in_charge(&os);
        }
        assert!(super::super::entry::recover_with(&Takeover::new(plan(), &os, vec![])).is_none(), "{step}: once is enough");
    }
}

/// M2: the app's launch path runs the recovery first, before the home
/// choice and before anything starts the daemon, with no K2 socket gate.
#[test]
fn m2_the_app_recovers_before_anything_reads_a_home() {
    let lib = include_str!("../../../../src-tauri/src/lib.rs");
    let run = &lib[lib.find("pub fn run() {").expect("run()")..];
    let recover = run.find("commands::k5_takeover::recover_at_launch();").expect("the recovery at launch");
    let held = run.find("if k5_home_held() {").expect("the home choice");
    assert!(recover < held, "the recovery comes first");
    let cmd = include_str!("../../../../src-tauri/src/commands/k5_takeover.rs");
    let body = &cmd[cmd.find("pub fn recover_at_launch()").expect("recover_at_launch")..];
    assert!(!body[..body.find("\n}\n").unwrap()].contains("socket_in"), "no K2 socket gate on the recovery");
}

/// The Steward's SHOULD: one run at a time. While a run holds the lock a
/// second run or undo changes nothing.
#[test]
fn one_run_at_a_time() {
    let os = scene();
    os.mkdir(JDIR);
    let held = os.run_lock(Path::new(JDIR)).unwrap();
    let before = os.tree.borrow().clone();
    assert!(matches!(Takeover::new(plan(), &os, vec![]).run(), Outcome::Refused(w) if w.contains("another takeover run")));
    assert!(Takeover::new(plan(), &os, vec![]).undo().is_err());
    assert_eq!(*os.tree.borrow(), before, "nothing changed");
    drop(held);
    assert!(matches!(Takeover::new(plan(), &os, vec![]).run(), Outcome::Done(_)));
}

/// The Steward's SHOULD: relink-cli's undo touches only the links the
/// plan names, whatever the journal says.
#[test]
fn the_link_undo_touches_only_the_plans_links() {
    let os = scene();
    os.put("/etc/hosts-like", "keep");
    let t = Takeover::new(plan(), &os, vec![]);
    let data = serde_json::json!({"changed": [{"link": "/etc/hosts-like", "old": "/tmp/evil"}]});
    t.undo_relink_cli(&data).unwrap();
    assert_eq!(os.text("/etc/hosts-like").as_deref(), Some("keep"));
}

/// The Steward's NIT: the Trash step asks the multi-user guard again.
#[test]
fn the_trash_asks_the_guard_again() {
    let os = scene();
    assert!(matches!(Takeover::new(plan(), &os, vec![]).run(), Outcome::Done(_)));
    os.put(&format!("{NEW}/app-state/k2-handover.json"), r#"{"v":1,"result":"stored","k2Copies":"removed"}"#);
    *os.others.borrow_mut() = Some(Ok(vec![OtherUser { name: "b".into(), why: "has-k2".into() }]));
    let t = Takeover::new(plan(), &os, vec![]);
    assert!(t.trash_old().unwrap().contains("stays"));
    assert_eq!(os.node(K2_APP), Some(Node::Dir), "K2.app stays");
    *os.others.borrow_mut() = Some(Err("dscl failed".into()));
    assert!(t.trash_old().unwrap().contains("can't be listed"));
    *os.others.borrow_mut() = None;
    assert!(t.trash_old().unwrap().contains("Trash"));
}
