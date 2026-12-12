//! The framework's follow-up addition (S-1): `Collector::follow_up_after`,
//! `CollectCtx::follow_up`, the runner's cap and the queue's rules, with a
//! collector that always asks. The queue's timers run on tokio's paused
//! clock.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::follow_up::{FollowUps, FOLLOW_UP_DELAY};
use super::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx, MAX_FOLLOW_UPS};
use super::runner::{Engine, FollowUp, FollowUpSink, RunEnv, RunRequest, RunScope};
use super::{Area, OwnerLabel, SourceKind, Status};
use crate::app_settings::AppSettings;

const ASK: &str = "test.ask";

static ASK_CHECKS: [CheckDef; 1] = [CheckDef {
    id: ASK,
    area: Area::Logging,
    group: None,
    title: "Asks for a follow-up",
    criteria: &["CC7.2"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Nothing to fix.",
}];

/// Always asks for a follow-up; records the `follow_up` each collect saw.
struct Asker {
    seen: Arc<Mutex<Vec<u8>>>,
}

impl Collector for Asker {
    fn id(&self) -> &'static str {
        "test.asker"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Logging
    }
    fn checks(&self) -> &'static [CheckDef] {
        &ASK_CHECKS
    }
    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        self.seen.lock().expect("seen").push(ctx.follow_up);
        let facts = json!({"followUp": ctx.follow_up});
        Ok(Collected {
            raw: facts.to_string().into_bytes(),
            media_type: "application/json",
            query: "fn test()".into(),
            source_kind: SourceKind::Constant,
            source_ref: "test".into(),
            facts,
            redactions: Vec::new(),
            window: None,
        })
    }
    fn evaluate(&self, _facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        vec![CheckResult::server(ASK, Status::Unknown, "Waiting.")]
    }
    fn follow_up_after(&self, _facts: &Value) -> Option<Duration> {
        Some(FOLLOW_UP_DELAY)
    }
}

struct Rig {
    dir: PathBuf,
    on: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<u8>>>,
    engine: Arc<Engine>,
}

impl Rig {
    fn new() -> Self {
        let dir = crate::test_env::unique_temp_path("compliance-follow-up");
        let home = crate::paths::home_in_use(&dir);
        std::fs::create_dir_all(&home).expect("home");
        let on = Arc::new(AtomicBool::new(true));
        let mut env = RunEnv::new(home);
        let flag = Arc::clone(&on);
        let settings: Arc<dyn Fn() -> AppSettings + Send + Sync> = Arc::new(move || {
            let mut s = AppSettings::default();
            s.compliance.enabled = flag.load(Ordering::SeqCst);
            s
        });
        env.settings = settings;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let asker: Arc<dyn Collector> = Arc::new(Asker { seen: Arc::clone(&seen) });
        let engine = Arc::new(Engine::new(env, vec![asker]));
        Self { dir, on, seen, engine }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ask(attempt: u8) -> FollowUp {
    FollowUp { check_id: ASK.into(), after: FOLLOW_UP_DELAY, attempt }
}

/// One ask per run, saved runs only, the next attempt each time, none
/// after the second follow-up; the collector sees which follow-up it is,
/// and the sink gets each ask.
#[test]
fn the_runner_asks_once_per_run_and_stops_after_two() {
    let rig = Rig::new();
    let got: Arc<Mutex<Vec<FollowUp>>> = Arc::new(Mutex::new(Vec::new()));
    let g = Arc::clone(&got);
    let sink: FollowUpSink = Arc::new(move |f: FollowUp| g.lock().expect("got").push(f));
    rig.engine.set_follow_up_sink(Some(sink));
    assert_eq!(MAX_FOLLOW_UPS, 2);

    let out = rig.engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("run");
    assert_eq!(out.follow_ups, vec![ask(1)]);
    let out = rig.engine.run_now(RunRequest::follow_up(ASK, 1)).expect("follow-up 1");
    assert_eq!(out.follow_ups, vec![ask(2)]);
    let out = rig.engine.run_now(RunRequest::follow_up(ASK, 2)).expect("follow-up 2");
    assert!(out.follow_ups.is_empty(), "no third follow-up");
    let out = rig.engine.run_now(RunRequest::ephemeral("login:alex", RunScope::All)).expect("on demand");
    assert!(out.follow_ups.is_empty(), "a run that isn't saved asks for none");
    assert_eq!(*rig.seen.lock().expect("seen"), vec![0, 1, 2, 0]);
    assert_eq!(*got.lock().expect("got"), vec![ask(1), ask(2)]);
}

/// The queue: one waiting follow-up per check, none past the last
/// attempt, none while compliance is off, and cancel clears it.
#[tokio::test(start_paused = true)]
async fn the_queue_keeps_one_per_check_and_none_while_off() {
    let rig = Rig::new();
    let q = Arc::new(FollowUps::new(Arc::downgrade(&rig.engine), tokio::runtime::Handle::current()));
    q.queue(ask(1));
    assert_eq!(q.pending(), 1);
    q.queue(ask(1));
    assert_eq!(q.pending(), 1, "one waiting per check");
    q.queue(FollowUp { check_id: "other.check".into(), after: FOLLOW_UP_DELAY, attempt: MAX_FOLLOW_UPS + 1 });
    q.queue(FollowUp { check_id: "other.check".into(), after: FOLLOW_UP_DELAY, attempt: 0 });
    assert_eq!(q.pending(), 1, "no attempt past the last, and attempt 0 isn't a follow-up");
    rig.on.store(false, Ordering::SeqCst);
    q.queue(FollowUp { check_id: "third.check".into(), after: FOLLOW_UP_DELAY, attempt: 1 });
    assert_eq!(q.pending(), 1, "none queued while off");
    q.cancel_all();
    assert_eq!(q.pending(), 0);
    tokio::time::sleep(FOLLOW_UP_DELAY * 4).await;
    assert!(rig.seen.lock().expect("seen").is_empty(), "a cancelled follow-up never runs");
}

/// A follow-up whose time comes while compliance is off does nothing.
#[tokio::test(start_paused = true)]
async fn a_follow_up_due_while_off_does_nothing() {
    let rig = Rig::new();
    let q = Arc::new(FollowUps::new(Arc::downgrade(&rig.engine), tokio::runtime::Handle::current()));
    q.queue(ask(1));
    rig.on.store(false, Ordering::SeqCst);
    tokio::time::sleep(FOLLOW_UP_DELAY * 2).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert!(rig.seen.lock().expect("seen").is_empty());
    assert_eq!(q.pending(), 0, "it ended");
}
