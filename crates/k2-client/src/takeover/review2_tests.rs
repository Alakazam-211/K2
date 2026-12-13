//! The Steward's round-2 review of the takeover lane (12-03): two
//! fail-open fixes. Fix 1: the engine's commit check fails closed on a
//! stat error. Fix 2: an app launch whose recovery didn't finish holds
//! K5's home. A child of `tests` (its scene and helpers).

use super::*;

/// Fix 1: an error looking at the new home, the marker, the move journal
/// or the import record (EACCES, EIO, ELOOP) counts as committed.
#[test]
fn r2_a_stat_error_counts_as_committed() {
    let os = scene();
    let t = Takeover::new(plan(), &os, vec![]);
    assert!(!t.committed());
    for part in [NEW, "takeover.json", "move.json", "k2-handover.json"] {
        os.clear_fails();
        os.fail("stat", part);
        assert!(t.committed(), "a stat error on {part}");
    }
    os.clear_fails();
    assert!(!t.committed(), "no error: no commit");
}

/// Fix 1 at the launch: K5's daemon started and the links went to K5's
/// CLI, then a kill; K5 hasn't committed. With a stat error on the
/// marker, the recovery undoes nothing: K5's daemon is never stopped, its
/// job file stays, the links stay K5's and the home move isn't undone.
#[test]
fn r2_a_stat_error_at_launch_undoes_nothing() {
    let os = scene();
    // K5's daemon commits only when it is stopped: here it never is.
    *os.late_commit.borrow_mut() = Some(super::super::fake::LateCommit::AtStop);
    let out = Takeover::new(plan(), &os, vec![]).with_kill_after(Some(RELINK_CLI.into())).run();
    assert_eq!(out, Outcome::Killed(RELINK_CLI.into()));
    os.engine_lock.borrow_mut().take();
    os.gate.borrow_mut().take();
    assert!(!marker::present(&os, Path::new(NEW)), "K5 hasn't committed");
    let before = os.log.borrow().len();
    os.fail("stat", "takeover.json");
    let r = super::super::entry::recover_with(&Takeover::new(plan(), &os, vec![])).expect("a run to recover");
    assert!(!matches!(r.outcome, Outcome::RolledBack { .. }), "{:?}", r.outcome);
    let after: Vec<String> = os.log.borrow()[before..].to_vec();
    assert!(!after.iter().any(|l| l.contains("bootout dev.k5.daemon")), "K5's daemon stopped: {after:?}");
    assert!(!after.iter().any(|l| l.contains(UNDO_HOME_ARG)), "the home move undone: {after:?}");
    assert!(os.job_loaded("dev.k5.daemon"));
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k2")), Some(Node::Link(K5_CLI.into())));
    assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())));
}

/// Fix 1: a journal the launch can't look at is no "nothing in
/// progress": refused, and the app holds (fix 2).
#[test]
fn r2_a_journal_that_cant_be_looked_at_is_refused() {
    let os = scene();
    os.fail("stat", "takeover-progress.json");
    let t = Takeover::new(plan(), &os, vec![]);
    assert!(matches!(t.recover(), Some(Outcome::Refused(_))), "{:?}", t.recover());
}

/// N1 on the real file layer: a `~/.k5` that is itself a link is never
/// K5's, even when it resolves where `~/.k2` does (both linking to K2's
/// home on another disk): the home choice is not K5's name, and the guard
/// counts that account as using K2. The move's own layout (a real `~/.k5`,
/// `~/.k2` linking into it) still is K5's.
#[test]
fn r2_n1_a_k5_that_is_itself_a_link_is_never_k5s() {
    use crate::k5_bridge::home_choice::{decide, k2_links_to_k5, HomeChoice};
    let h = std::env::temp_dir().join(format!("k5-n1-{}", uuid::Uuid::new_v4()));
    let ext = h.join("ext");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("k2.db"), b"db").unwrap();
    std::os::unix::fs::symlink(&ext, h.join(".k2")).unwrap();
    std::os::unix::fs::symlink(&ext, h.join(".k5")).unwrap();
    let both_links = (k2_links_to_k5(&h), decide(&h), super::super::os::home_uses_k2(&h));
    std::fs::remove_file(h.join(".k2")).unwrap();
    std::fs::remove_file(h.join(".k5")).unwrap();
    std::fs::create_dir_all(h.join(".k5")).unwrap();
    std::os::unix::fs::symlink(h.join(".k5"), h.join(".k2")).unwrap();
    let moved = (k2_links_to_k5(&h), decide(&h), super::super::os::home_uses_k2(&h));
    std::fs::remove_dir_all(&h).unwrap();
    assert!(!both_links.0, "a linked ~/.k5 is never K5's");
    assert_eq!(both_links.1, HomeChoice::Undecided, "held, never K5's name");
    assert_eq!(both_links.2, Ok(true), "the guard: K2 in use");
    assert!(moved.0);
    assert_eq!(moved.1, HomeChoice::K2Name);
    assert_eq!(moved.2, Ok(false));
}

/// Fix 2: the app holds K5's home (no writes under `~/.k2`, no daemon)
/// unless the launch's recovery ended Done or RolledBack with the pending
/// flag down; with nothing to recover, the flag alone decides.
#[test]
fn r2_the_app_holds_unless_recovery_finished_with_the_flag_down() {
    use super::super::entry::hold_after_recovery;
    use crate::k5_bridge::pending::Pending;
    let up = Pending::Yes { path: "/Users/p/.k2/takeover-pending.json".into(), record: None, why: None };
    let down = Pending::No;
    let done = Outcome::Done(vec![]);
    let back = Outcome::RolledBack { step: "s".into(), why: "w".into() };
    for o in [&done, &back] {
        assert_eq!(hold_after_recovery(false, Some(o), &down), None, "{o:?}");
        assert!(hold_after_recovery(false, Some(o), &up).is_some(), "{o:?} with the flag up");
    }
    for o in [
        Outcome::Refused("another takeover run is in progress".into()),
        Outcome::RollbackIncomplete { step: "s".into(), why: "w".into(), undo_errors: vec!["e".into()] },
        Outcome::Killed("s".into()),
        Outcome::AlreadyDone,
        Outcome::NothingToTakeOver("n".into()),
    ] {
        assert!(hold_after_recovery(false, Some(&o), &down).is_some(), "{o:?}");
    }
    // Nothing to recover, or the recovery skipped (no install, no plan).
    assert_eq!(hold_after_recovery(false, None, &down), None);
    assert!(hold_after_recovery(false, None, &up).is_some());
    // A home override (a dev run) writes nowhere near ~/.k2.
    assert_eq!(hold_after_recovery(true, None, &up), None);
}

/// Fix 2: the hold covers every home writer (they all ask `writes_held`)
/// even where no K2 home is left to decide on.
#[test]
fn r2_an_unfinished_switch_holds_every_home_write() {
    use crate::k5_bridge::home_choice::writes_held_with;
    let h = std::env::temp_dir().join(format!("k5-unfinished-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&h).unwrap();
    let free = writes_held_with(false, &h);
    let held = writes_held_with(true, &h);
    std::fs::remove_dir_all(&h).unwrap();
    assert!(!free && held);
}

/// Fix 2 in the app: `recover_at_launch` holds on the decision above, and
/// `run()` stops (K5_BRIDGE_STOP) on the hold before anything writes; the
/// window shows K.11's "The switch from K2 isn't finished".
#[test]
fn r2_the_app_holds_after_an_unfinished_recovery() {
    let cmd = include_str!("../../../../src-tauri/src/commands/k5_takeover.rs");
    let body = &cmd[cmd.find("pub fn recover_at_launch()").expect("recover_at_launch")..];
    let body = &body[..body.find("\n}\n").expect("its end")];
    let decide = body.find("hold_after_recovery(").expect("the decision");
    let hold = body.find("hold_unfinished_switch(").expect("the hold");
    assert!(decide < hold);
    let lib = include_str!("../../../../src-tauri/src/lib.rs");
    let run = &lib[lib.find("pub fn run() {").expect("run()")..];
    let recover = run.find("commands::k5_takeover::recover_at_launch();").expect("the recovery");
    let stop = run.find("if k5_home_held() {").expect("the hold check");
    assert!(recover < stop);
    assert!(run[stop..stop + 120].contains("K5_BRIDGE_STOP.store(true"), "the hold stops the app");
    // K.11 (0.47.5): the window's line names this app by PRODUCT_NAME, says
    // what it retries and that nothing was deleted, and is built only in the
    // brand that takes over (a partner's bundle never names K2).
    let ui = include_str!("../../../../src/renderer/lib/k5-k2-import-apply.ts");
    assert!(
        ui.contains("export const SWITCH_UNFINISHED_TEXT: string = import.meta.env.VITE_K2_BRIDGE_RECEIVE === '1' && TAKES_OVER\n  ? `The switch from K2 isn’t finished. Each time ${PRODUCT_NAME} opens, it tries again to finish it or put K2 back. Nothing of yours was deleted."),
        "the window's line"
    );
}
