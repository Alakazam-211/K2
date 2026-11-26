//! S-1 (Steward): the vault walk's pass waits for the vault's own full
//! check, started after the walk finished; the follow-up that confirms it;
//! and the header's own reason. Fakes for the vault's full check
//! ([`FullFake`]) and tokio's paused clock for the follow-up timers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::logging::{CHECKING_REASON, UNCONFIRMED_REASON, VAULT_KNOWN_LIMIT};
use super::tests::{evidence, head, rows, FullFake, Rig};
use crate::app_settings::AppSettings;
use crate::compliance::follow_up::FOLLOW_UP_DELAY;
use crate::compliance::runner::{Engine, FollowUp, RunOutcome, RunRequest, RunScope};
use crate::compliance::schedule::Scheduler;
use crate::compliance::store::StoredResult;
use crate::compliance::vault::{BreakKind, ChainCheck, FullCheckOutcome, HEADER_REASON};
use crate::compliance::{ComplianceSettings, Status, Trigger};

const CHECK: &str = "logging.chains_verify";

fn vault_item(out: &RunOutcome) -> &StoredResult {
    rows(out, CHECK).into_iter().find(|r| r.subject_id == "vault").expect("the vault item")
}

/// The stored vault item (the card's latest).
fn stored_vault_item(engine: &Engine) -> StoredResult {
    let store = engine.existing_store().expect("store").expect("a store");
    store.latest_results().expect("results").into_iter().find(|r| r.check_id == CHECK && r.subject_id == "vault").expect("the vault item")
}

/// An engine whose runs are saved; `on` is compliance on / off.
fn saved_engine(rig: &Rig, on: Arc<AtomicBool>) -> Arc<Engine> {
    let mut env = rig.env(true);
    let base = rig.settings.clone();
    let settings: Arc<dyn Fn() -> AppSettings + Send + Sync> = Arc::new(move || {
        let mut s = base.clone();
        s.compliance.enabled = on.load(Ordering::SeqCst);
        s
    });
    env.settings = settings;
    Arc::new(Engine::new(env, rig.collectors()))
}

fn follow_up_runs(engine: &Engine) -> usize {
    match engine.existing_store().expect("store") {
        Some(s) => s.runs(50).expect("runs").iter().filter(|r| r.trigger == Trigger::FollowUp && r.finished_at.is_some()).count(),
        None => 0,
    }
}

/// Walk ok, the vault's own check after it clean: pass, stating the known
/// limit (a header rollback).
#[test]
fn a_walk_passes_once_the_vault_check_after_it_is_clean() {
    let rig = Rig::new();
    let out = rig.run();
    let v = vault_item(&out);
    assert_eq!(v.status, Status::Pass, "{}", v.reason);
    // The known limit, on the pass, in the Steward's words.
    assert!(v.reason.ends_with(VAULT_KNOWN_LIMIT), "{}", v.reason);
    let (st, why) = head(&out, CHECK);
    if st == Status::Pass {
        assert!(why.ends_with(VAULT_KNOWN_LIMIT), "{why}");
    }
    assert_eq!(
        VAULT_KNOWN_LIMIT,
        format!(
            "Someone running as the server's user who saved an earlier copy of the vault's header can roll back its newest record entries to that point, and this check won't see it until a later {} release.",
            crate::brand::PRODUCT_NAME
        )
    );
    let f = &evidence(&out, "logging.chains").facts["vault"]["confirm"];
    assert_eq!(f["state"], "clean", "{f}");
    assert!(out.follow_ups.is_empty(), "nothing to follow up");
}

/// Walk ok, the vault's own check after it found row N: a gap at N (a row
/// changed after the walk read it). Row 0 is the header.
#[test]
fn a_finding_after_the_walk_is_a_gap_at_its_row() {
    let rig = Rig::new();
    rig.set_full(FullFake::After(FullCheckOutcome::Tamper { seq: 41 }));
    let out = rig.run();
    let v = vault_item(&out);
    assert_eq!(v.status, Status::Gap);
    assert!(v.reason.contains("row 41"), "{}", v.reason);
    assert!(v.fix.as_deref().is_some_and(|f| f.contains("row 41")), "{:?}", v.fix);
    assert_eq!(head(&out, CHECK).0, Status::Gap);
    assert_eq!(evidence(&out, "logging.chains").facts["vault"]["confirm"]["seq"], 41);

    rig.set_full(FullFake::After(FullCheckOutcome::Tamper { seq: 0 }));
    let v = vault_item(&rig.run()).clone();
    assert_eq!((v.status, v.reason.as_str()), (Status::Gap, HEADER_REASON));
}

/// Walk ok, the vault's own check not yet run after it: unknown
/// ("Checking…"), never pass, and a saved run asks for one follow-up.
#[test]
fn a_walk_waits_for_the_vault_check_and_asks_for_a_follow_up() {
    let rig = Rig::new();
    rig.set_full(FullFake::None);
    let engine = saved_engine(&rig, Arc::new(AtomicBool::new(true)));
    let out = engine.run_now(RunRequest::manual("login:alex", RunScope::All)).expect("run");
    let v = vault_item(&out);
    assert_eq!((v.status, v.reason.as_str()), (Status::Unknown, CHECKING_REASON));
    assert_ne!(head(&out, CHECK).0, Status::Pass);
    assert_eq!(stored_vault_item(&engine).status, Status::Unknown, "stored as unknown, never pass");
    assert_eq!(out.follow_ups, vec![FollowUp { check_id: CHECK.into(), after: FOLLOW_UP_DELAY, attempt: 1 }]);
    assert_eq!(FOLLOW_UP_DELAY, Duration::from_secs(75));
    assert_eq!(CHECKING_REASON, "Checking: waiting for the vault's own full check to agree.");

    // An on-demand run that isn't saved shows the same and asks for none.
    let out = rig.run();
    assert_eq!(vault_item(&out).reason, CHECKING_REASON);
    assert!(out.follow_ups.is_empty());
}

/// A vault check that started before the walk finished doesn't count, even
/// clean: it may have read a row before it was changed.
#[test]
fn a_vault_check_started_before_the_walk_doesnt_count() {
    let rig = Rig::new();
    rig.set_full(FullFake::Before(FullCheckOutcome::Clean));
    let out = rig.run();
    let v = vault_item(&out);
    assert_eq!((v.status, v.reason.as_str()), (Status::Unknown, CHECKING_REASON));
    assert_eq!(evidence(&out, "logging.chains").facts["vault"]["confirm"]["state"], "waiting");
}

/// The follow-up confirms the walk it kept (no second walk): clean after
/// it is a pass.
#[test]
fn a_follow_up_confirms_the_kept_walk() {
    let rig = Rig::new();
    rig.set_full(FullFake::None);
    let engine = saved_engine(&rig, Arc::new(AtomicBool::new(true)));
    engine.run_now(RunRequest::manual("login:alex", RunScope::All)).expect("run");
    rig.set_full(FullFake::After(FullCheckOutcome::Clean));
    let out = engine.run_now(RunRequest::follow_up(CHECK, 1)).expect("follow-up");
    assert_eq!(vault_item(&out).status, Status::Pass, "{}", vault_item(&out).reason);
    assert_eq!(stored_vault_item(&engine).status, Status::Pass);
    assert_eq!(rig.walks.load(Ordering::SeqCst), 1, "the follow-up didn't walk again");
    assert_eq!(evidence(&out, "logging.chains").facts["vault"]["confirm"]["walkReused"], true);
    assert!(out.follow_ups.is_empty());
}

/// Steward: a vault check that never completes. After the first run and
/// both follow-ups the stored result is unknown ("didn't agree in time"), never
/// pass, and no third follow-up is asked for.
#[test]
fn exhausted_follow_ups_never_store_a_pass() {
    let rig = Rig::new();
    rig.set_full(FullFake::None);
    let engine = saved_engine(&rig, Arc::new(AtomicBool::new(true)));
    let first = engine.run_now(RunRequest::manual("login:alex", RunScope::All)).expect("run");
    assert_eq!(first.follow_ups.len(), 1);
    let one = engine.run_now(RunRequest::follow_up(CHECK, 1)).expect("follow-up 1");
    assert_eq!(one.follow_ups, vec![FollowUp { check_id: CHECK.into(), after: FOLLOW_UP_DELAY, attempt: 2 }]);
    assert_eq!(vault_item(&one).reason, CHECKING_REASON);
    let two = engine.run_now(RunRequest::follow_up(CHECK, 2)).expect("follow-up 2");
    assert!(two.follow_ups.is_empty(), "at most two follow-ups");
    let v = stored_vault_item(&engine);
    assert_ne!(v.status, Status::Pass, "never promoted to pass");
    assert_eq!((v.status, v.reason.as_str()), (Status::Unknown, UNCONFIRMED_REASON));
    assert_eq!(UNCONFIRMED_REASON, "The vault's own full check didn't agree in time, so this isn't a pass. Run the checks again.");
    assert_eq!(rig.walks.load(Ordering::SeqCst), 1);
}

/// Cosmetic (Steward): a missing or bad header (a break at seq 0) reads
/// "The vault record's header doesn't verify.", never "row 0 was changed".
#[test]
fn a_bad_header_reads_as_the_header() {
    let mut rig = Rig::new();
    rig.chain = ChainCheck::BrokenAt { seq: 0, kind: BreakKind::Changed };
    let out = rig.run();
    let v = vault_item(&out);
    assert_eq!((v.status, v.reason.as_str()), (Status::Gap, HEADER_REASON));
    assert!(!v.reason.contains("row 0"), "{}", v.reason);
    assert!(v.fix.as_deref().is_some_and(|f| f.contains("header") && !f.contains("row 0")), "{:?}", v.fix);
    assert_eq!(head(&out, CHECK).1, HEADER_REASON);
}

/// Steps paused time in 1 s steps until `done`, for at most 20 s of real
/// time.
async fn until(mut done: impl FnMut() -> bool) {
    let cap = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < cap, "never happened");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// The scheduler runs the follow-ups (paused clock): with a vault check
/// that never completes, exactly two, each confirming the kept walk, and
/// the stored result is never pass.
#[tokio::test(start_paused = true)]
async fn the_scheduler_runs_at_most_two_follow_ups() {
    let rig = Rig::new();
    rig.set_full(FullFake::None);
    let engine = saved_engine(&rig, Arc::new(AtomicBool::new(true)));
    let scheduler = Scheduler::new(Arc::clone(&engine), tokio::runtime::Handle::current());
    let e = Arc::clone(&engine);
    tokio::task::spawn_blocking(move || e.run_now(RunRequest::manual("login:alex", RunScope::All))).await.expect("join").expect("run");
    assert_eq!(scheduler.pending_follow_ups(), 1, "one follow-up queued");
    until(|| follow_up_runs(&engine) >= 2 && scheduler.pending_follow_ups() == 0).await;
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(follow_up_runs(&engine), 2, "two follow-ups, no more");
    assert_eq!(scheduler.pending_follow_ups(), 0);
    assert_eq!(rig.walks.load(Ordering::SeqCst), 1, "follow-ups don't walk again");
    assert_eq!(rig.full_reads.load(Ordering::SeqCst), 3);
    let v = stored_vault_item(&engine);
    assert_eq!((v.status, v.reason.as_str()), (Status::Unknown, UNCONFIRMED_REASON));
}

/// Turning compliance off cancels the waiting follow-up: it never runs.
#[tokio::test(start_paused = true)]
async fn turning_compliance_off_cancels_follow_ups() {
    let rig = Rig::new();
    rig.set_full(FullFake::None);
    let on = Arc::new(AtomicBool::new(true));
    let engine = saved_engine(&rig, Arc::clone(&on));
    let scheduler = Scheduler::new(Arc::clone(&engine), tokio::runtime::Handle::current());
    let e = Arc::clone(&engine);
    tokio::task::spawn_blocking(move || e.run_now(RunRequest::manual("login:alex", RunScope::All))).await.expect("join").expect("run");
    assert_eq!(scheduler.pending_follow_ups(), 1);
    on.store(false, Ordering::SeqCst);
    scheduler.apply(&ComplianceSettings::default());
    assert_eq!(scheduler.pending_follow_ups(), 0, "turning it off cancels it");
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(follow_up_runs(&engine), 0, "the follow-up never ran");
    assert_eq!(rig.full_reads.load(Ordering::SeqCst), 1);
    assert_eq!(stored_vault_item(&engine).reason, CHECKING_REASON);
}
