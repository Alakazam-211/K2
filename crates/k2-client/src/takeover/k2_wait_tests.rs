//! 0.47.5: K2 0.46.21 opens its socket at the person's confirm, before its
//! app has handed over the app's own items (one `/boot-status` per saved
//! server, up to 5 seconds each), and answers `no-app-set` until then. K5
//! waits for it, each try a new helper making every check again; anything
//! else ends the switch at once, and who is trusted doesn't change.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;
use crate::k5_bridge::receive::Refused;

/// How one helper's `start` answers at a time on the fake clock.
type Answers = dyn Fn(Duration) -> Answer<Received>;

struct World {
    now: Cell<Duration>,
    spawned: Cell<u32>,
    log: RefCell<Vec<String>>,
}

struct Helper(Rc<World>, Rc<Answers>);
impl HelperPipe for Helper {
    fn start(&mut self) -> Result<Answer<Received>, String> {
        self.0.log.borrow_mut().push(format!("start@{}", self.0.now.get().as_secs()));
        Ok((self.1)(self.0.now.get()))
    }
    fn write_vault(&mut self) -> Result<Answer<VaultWritten>, String> {
        Err("unused".into())
    }
    fn abort_and_close(self: Box<Self>) -> Result<(), String> {
        self.0.log.borrow_mut().push("abort".into());
        Ok(())
    }
    fn close(self: Box<Self>) -> Result<(), String> {
        Ok(())
    }
}

fn got() -> Received {
    Received {
        from_version: crate::takeover_marker::bridge_version().into(),
        hosts: Vec::new(),
        written: vec!["dev.k5.connect.account/session".into()],
        vault: true,
        session_sha256: None,
        k2_version: crate::takeover_marker::bridge_version().into(),
        k2_cdhash: "ab".into(),
    }
}

fn no(reason: &str) -> Answer<Received> {
    Answer::Refused(Refused { reason: reason.into(), detail: "x".into() })
}

fn gathering() -> Answer<Received> {
    no(K2_STILL_GATHERING)
}

fn plan() -> Plan {
    let own = super::super::plan::OwnIds { bundle_id: "dev.k5.app", launch_agents: &["dev.k5.daemon"], cli_names: &["k5"], version: "0.47.5" };
    Plan::for_this_mac(std::path::Path::new("/Users/p"), std::path::Path::new("/Applications/K5.app"), std::path::Path::new("/d"), std::path::Path::new("/c"), &own).unwrap()
}

/// `receive-handover` against `answers`, with K2's app running while
/// `k2_runs` says so. Answers the step's result, how many helpers ran, the
/// fake time it took, and whether the screen was told it waits.
/// The screen's flag is the process's: these tests take turns with it.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn receive(answers: Rc<Answers>, k2_runs: &dyn Fn(Duration) -> bool) -> (Result<String, String>, u32, Duration, bool) {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let w = Rc::new(World { now: Cell::new(Duration::ZERO), spawned: Cell::new(0), log: RefCell::new(Vec::new()) });
    let (w2, a2) = (w.clone(), answers.clone());
    let spawn = move || -> Result<Box<dyn HelperPipe>, String> {
        w2.spawned.set(w2.spawned.get() + 1);
        Ok(Box::new(Helper(w2.clone(), a2.clone())))
    };
    let del = || -> Result<Vec<String>, String> { Ok(Vec::new()) };
    let reads = || -> Result<usize, String> { Ok(0) };
    let now = || 1u64;
    let saw_wait = Cell::new(false);
    let clock = || w.now.get();
    let pause = |d: Duration| {
        saw_wait.set(saw_wait.get() | waiting_for_k2());
        w.now.set(w.now.get() + d);
    };
    let runs = || k2_runs(w.now.get());
    let h = Handover::new(&spawn, &del, &reads, &now, K2Wait { limit: RECEIVE_WAIT, clock: &clock, pause: &pause, k2_app_runs: &runs });
    let (r, _, _) = h.steps();
    let out = r.apply(&plan()).map(|(d, _)| d);
    assert!(!waiting_for_k2(), "the screen's line ends with the wait");
    (out, w.spawned.get(), w.now.get(), saw_wait.get())
}

fn k2_runs(_: Duration) -> bool {
    true
}

fn hands_over_after(secs: u64) -> Rc<Answers> {
    Rc::new(move |t| if t < Duration::from_secs(secs) { gathering() } else { Answer::Ok(got()) })
}

#[test]
fn k2_hands_over_after_a_second_or_twenty_and_the_switch_goes_on() {
    for secs in [1u64, 20, 100] {
        let (out, helpers, took, waited) = receive(hands_over_after(secs), &k2_runs);
        let detail = out.unwrap_or_else(|e| panic!("{secs}s: {e}"));
        assert!(detail.starts_with("received from K2"), "{detail}");
        assert!(took >= Duration::from_secs(secs) && took < Duration::from_secs(secs + 4), "{secs}s: took {took:?}");
        assert!(helpers >= 2, "{secs}s: a new helper per try");
        assert!(waited, "{secs}s: the screen said it waits");
    }
    // Handed over at once: one helper, no wait at all.
    let (out, helpers, took, waited) = receive(hands_over_after(0), &k2_runs);
    assert!(out.is_ok() && helpers == 1 && took.is_zero() && !waited);
}

#[test]
fn k2_never_hands_over_the_wait_ends_with_its_own_reason() {
    let (out, _, took, _) = receive(Rc::new(|_| gathering()), &k2_runs);
    let e = out.unwrap_err();
    assert!(e.starts_with(NOT_HANDED_OVER), "{e}");
    assert!(took >= RECEIVE_WAIT && took < RECEIVE_WAIT + Duration::from_secs(4), "{took:?}");
    let rec = super::super::switch_error::SwitchError { outcome: "rolled-back", step: Some("receive-handover".into()), error: e, undo_errors: vec![] };
    assert_eq!(rec.import_record("0.46.21", 1).reason.unwrap().code, crate::k5_bridge::import_record::reason::K2_NOT_HANDED_OVER);
}

#[test]
fn k2_quits_while_k5_waits() {
    // K2's daemon stopped: its socket went.
    let (out, helpers, _, _) = receive(Rc::new(|t| if t < Duration::from_secs(5) { gathering() } else { no("k2-not-armed") }), &k2_runs);
    let e = out.unwrap_err();
    assert!(e.starts_with(K2_CLOSED), "{e}");
    assert!(helpers >= 3);
    // K2's app quit: its daemon would wait the 15 minutes for nothing.
    let (out, _, took, _) = receive(Rc::new(|_| gathering()), &|t| t < Duration::from_secs(8));
    assert!(out.unwrap_err().starts_with(K2_CLOSED));
    assert!(took < Duration::from_secs(12), "{took:?}");
    let rec = super::super::switch_error::SwitchError { outcome: "rolled-back", step: None, error: format!("{K2_CLOSED}: x"), undo_errors: vec![] };
    assert_eq!(rec.import_record("0.46.21", 1).reason.unwrap().code, crate::k5_bridge::import_record::reason::K2_CLOSED);
    // K2's app never found (not in Applications): the wait goes on.
    let (out, _, _, _) = receive(hands_over_after(20), &|_| false);
    assert!(out.is_ok());
}

/// Who is trusted doesn't change: a program on K2's socket, another user, a
/// K2 that refuses this K5, a confirm the person didn't give, anything K2
/// says but "still gathering": the switch ends at the first answer, or at
/// the try where it appears, with that reason.
#[test]
fn any_other_answer_ends_it_at_once() {
    for reason in ["peer-check:requirement", "peer-check:uid", "k2-too-old", "k2-refused:peer-check:flags", "k2-refused:already-served", "k5-readers-not-ours", "k2-not-armed", "bad-bundle"] {
        let (out, helpers, took, _) = receive(Rc::new(move |_| no(reason)), &k2_runs);
        assert!(out.unwrap_err().starts_with(reason), "{reason}");
        assert_eq!((helpers, took), (1, Duration::ZERO), "{reason}: no second try");
    }
    // A fake listener takes the socket while K5 waits: its check fails and
    // nothing more is tried.
    let (out, helpers, _, _) = receive(Rc::new(|t| if t < Duration::from_secs(3) { gathering() } else { no("peer-check:requirement") }), &k2_runs);
    assert!(out.unwrap_err().starts_with("peer-check:requirement"));
    assert!(helpers >= 2, "it was asked again before the fake came");
}

/// The word this waits on is the one K2's serve (0.46.20 and 0.46.21, the
/// same code) sends, as the helper passes it up.
#[test]
fn the_word_is_k2s() {
    let serve = include_str!("../k5_bridge/serve.rs");
    assert!(serve.contains("refusal(\"no-app-set\", \"the app hasn't sent its items for this arm\")"));
    let receive = include_str!("../k5_bridge/receive.rs");
    assert!(receive.contains("refused(format!(\"k2-refused:{why}\")"));
    assert_eq!(K2_STILL_GATHERING, "k2-refused:no-app-set");
}
