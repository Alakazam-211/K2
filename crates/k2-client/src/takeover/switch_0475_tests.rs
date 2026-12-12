//! K5's first screen redrawn for the restart flow (K.11, 0.47.5): what
//! K2's answers to it ask of the engine and the app. A child of `tests`
//! (its scene and helpers).
//!
//! - Answer 3: "K5 tries again each time it opens" is only said because
//!   the launch's recovery tries again at every launch while the undo
//!   can't finish, and finishes it once it can.
//! - Answer 2: a failed switch writes its import record (the app's side).

use super::*;

/// Answer 3, the engine: a switch whose undo can't finish keeps its
/// progress record and its pending flag, so every later launch's
/// `recover()` undoes again (never "nothing in progress" while it is
/// unfinished), and the first launch where the undo can finish puts K2
/// back and leaves nothing to recover.
#[test]
fn the_launch_recovery_tries_again_at_every_launch_until_it_finishes() {
    let os = scene();
    os.k5_daemons.borrow_mut().get_mut("dev.k5.daemon").unwrap().commits = false;
    os.fail("run", "k5-daemon");
    let out = Takeover::new(plan(), &os, vec![]).with_fail_after(Some(START_NEW.into())).run();
    assert!(matches!(&out, Outcome::RollbackIncomplete { .. }), "{out:?}");
    // The process ends; each launch is a new engine on the same machine.
    os.engine_lock.borrow_mut().take();
    os.gate.borrow_mut().take();
    for launch in 1..=3 {
        let again = Takeover::new(plan(), &os, vec![]).recover();
        assert!(matches!(&again, Some(Outcome::RollbackIncomplete { .. })), "launch {launch}: {again:?}");
        assert!(os.node(JOURNAL).is_some(), "launch {launch}: the progress record stays for the next launch");
        assert!(os.kind(Path::new(FLAG_OLD)) != Kind::Missing, "launch {launch}: the flag keeps K2 off");
        let held = entry::hold_after_recovery(false, again.as_ref(), &crate::k5_bridge::pending::Pending::No);
        assert!(held.is_some(), "launch {launch}: the app holds its home (k11-unfinished)");
        os.engine_lock.borrow_mut().take();
        os.gate.borrow_mut().take();
    }
    // What stopped the undo is gone: the next launch finishes it.
    os.clear_fails();
    let fixed = Takeover::new(plan(), &os, vec![]).recover();
    assert!(matches!(&fixed, Some(Outcome::RolledBack { .. })), "{fixed:?}");
    assert_k2_in_charge(&os);
    assert_eq!(Takeover::new(plan(), &os, vec![]).recover(), None, "nothing left to recover");
}

/// Answer 3, the app: `run()` calls the recovery at every launch, first
/// and with no condition (no once-only file, no flag that skips it), and
/// the hold it leaves is this process's only (an atomic, never a file).
#[test]
fn the_app_recovers_at_every_launch_with_no_condition() {
    let lib = include_str!("../../../../src-tauri/src/lib.rs");
    let run = &lib[lib.find("pub fn run() {").expect("run()")..];
    let run = &run[..run.find("\n}\n").expect("run's end")];
    let call = "commands::k5_takeover::recover_at_launch();";
    assert_eq!(run.matches(call).count(), 1, "one recovery per launch");
    let line = run.lines().find(|l| l.contains(call)).expect("the call's line");
    assert_eq!(line.trim(), call, "the call stands alone, under no condition");
    let before = &run[..run.find(call).unwrap()];
    // Only brand k2's own boot check comes first, in its own cfg block.
    let opened = before.matches('{').count();
    let closed = before.matches('}').count();
    assert_eq!(opened, closed + 1, "the call is at run()'s top level, inside no block");
    let cmd = include_str!("../../../../src-tauri/src/commands/k5_takeover.rs");
    let rec = &cmd[cmd.find("pub fn recover_at_launch()").expect("recover_at_launch")..];
    let rec = &rec[..rec.find("\n}\n").expect("its end")];
    for skip in ["return;", "OnceLock", "once(", "fs::write", "write_atomic"] {
        assert!(!rec.contains(skip), "recover_at_launch must not skip a later launch ({skip})");
    }
    let hc = include_str!("../k5_bridge/home_choice.rs");
    let hold = &hc[hc.find("pub fn hold_unfinished_switch(").expect("the hold")..];
    let hold = &hold[..hold.find("\n}\n").expect("its end")];
    assert!(hold.contains("SWITCH_UNFINISHED.store(true"), "{hold}");
    assert!(!hold.contains("fs::"), "the hold is this process's, never written down: {hold}");
}

/// Answer 2, the app: every failure the app records also writes the
/// failed import record (the takeover's and the launch recovery's, through
/// `record_failure`, and K2's refusal seen by the wait), and a new switch
/// clears an earlier one first.
#[test]
fn the_app_writes_the_failed_record_for_every_failure() {
    let cmd = include_str!("../../../../src-tauri/src/commands/k5_takeover.rs");
    let body = |name: &str| -> &str {
        let at = &cmd[cmd.find(name).unwrap_or_else(|| panic!("{name}"))..];
        &at[..at.find("\n}\n").expect("its end")]
    };
    let rf = body("fn record_failure(");
    assert!(rf.contains("write_failed_record(&e.import_record("), "{rf}");
    let wf = body("fn write_failed_record(");
    assert!(wf.contains("import_record::write_failed(rec)"), "{wf}");
    let wait = body("pub fn k5_switch_wait(");
    let failed = &wait[wait.find("WaitState::Failed").expect("the failed state")..];
    assert!(failed.contains("failed_in_k2(&reason") && failed.contains("write_failed_record(&rec)"), "{failed}");
    assert!(failed.contains("\"code\"") && failed.contains("\"item\""), "the screen gets the classified reason: {failed}");
    let start = body("pub async fn k5_takeover_start(");
    let clear = start.find("clear_failed_in(").expect("an earlier failure is cleared");
    assert!(clear < start.find("spawn_blocking").expect("the run"), "cleared before the run, so its own failure stays");
    for f in ["fn start_blocking(", "pub fn recover_at_launch()"] {
        let mut rest = cmd;
        let mut seen = 0;
        while let Some(i) = rest.find(f) {
            let b = &rest[i..];
            let b = &b[..b.find("\n}\n").expect("its end")];
            if b.contains("SwitchError::from_outcome(") {
                assert!(b.contains("record_failure(SwitchError::from_outcome("), "{f}: {b}");
            }
            seen += 1;
            rest = &rest[i + f.len()..];
        }
        assert!(seen > 0, "{f}");
    }
}

/// Answer 5: the Mac's `nothing` detail names this app by the build's
/// PRODUCT_NAME, never a written-out "K5".
#[test]
fn the_macs_nothing_detail_names_this_app_by_the_brand() {
    let cmd = include_str!("../../../../src-tauri/src/commands/k5_takeover.rs");
    let at = cmd.find("outcome: \"nothing\"").expect("the Mac's nothing answer");
    let answer = &cmd[at..at + cmd[at..].find("});").expect("its end")];
    assert!(answer.contains("Download {}") && answer.contains("brand::PRODUCT_NAME"), "{answer}");
    assert!(!answer.contains("K5"), "{answer}");
}

/// "You're in K5 now" (0.47.5) follows a switch this version finished here,
/// and nothing else: not an unfinished one, not a new install or "Start
/// fresh" (no record), not the first start after a normal update.
#[test]
fn only_a_finished_switch_by_this_version_is_one_to_tell_of() {
    use super::super::journal::{switched_by, Journal};
    let mut j = Journal::new(1_800_000_000);
    assert_eq!(switched_by(Some(&j), Some("0.47.5"), "0.47.5"), None, "not finished");
    j.finished = true;
    assert_eq!(switched_by(Some(&j), Some("0.47.5"), "0.47.5"), Some(1_800_000_000));
    assert_eq!(switched_by(Some(&j), Some("0.47.4"), "0.47.5"), None, "switched by 0.47.4, updated since");
    assert_eq!(switched_by(Some(&j), None, "0.47.5"), None, "no commit marker");
    assert_eq!(switched_by(None, Some("0.47.5"), "0.47.5"), None, "no switch here");

    // The app answers it from the engine's record and K5's marker.
    let cmd = include_str!("../../../../src-tauri/src/commands/k5_takeover.rs");
    let f = &cmd[cmd.find("pub fn k5_takeover_status(").expect("the status")..];
    let f = &f[..f.find("\n}\n").expect("its end")];
    for part in ["JOURNAL_FILE", "MARKER_FILE", "read_marker_at(", "journal::switched_by(", "\"switchedAt\""] {
        assert!(f.contains(part), "{part}: {f}");
    }
}
