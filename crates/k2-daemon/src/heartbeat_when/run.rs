//! A wake-when heartbeat's check, as the jobs runner runs it
//! (prd-heartbeat-when-v1 §4.4): the run's extra env, the stdout tee, the
//! result at finish, the failure streak, and the release of what was found.
//!
//! The runner calls [`begin`] before it spawns a paired job's run (a plain
//! job gets `None` and nothing changes), [`finished`] when the run ends,
//! and [`on_result`] once the run's row is closed. The jobs loop calls
//! [`slot_off`] before a due slot and [`tick`] every tick.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use k2_core::heartbeats::checks::{self, Verdict};
use k2_core::jobs::Job;
use k2_core::log_debug;
use parking_lot::Mutex;

/// What a check's stdout keeps (redacted) for its finding.
const TEE_CAP: usize = checks::HELD_MAX_BYTES;

/// The redacted stdout of one run, first [`TEE_CAP`] bytes.
#[derive(Debug, Default)]
pub(crate) struct Tee {
    buf: Vec<u8>,
    total: usize,
}

impl Tee {
    pub(crate) fn push(&mut self, redacted: &[u8]) {
        self.total += redacted.len();
        let room = TEE_CAP.saturating_sub(self.buf.len());
        self.buf.extend_from_slice(&redacted[..redacted.len().min(room)]);
    }
}

/// A paired run, from [`begin`] to [`finished`].
pub(crate) struct CheckRun {
    pub heartbeat_name: String,
    pub last_woke: String,
    pub tee: Arc<Mutex<Tee>>,
}

impl CheckRun {
    /// `K2_HEARTBEAT`, `K2_CHECK_STATE` (its folder made if missing; the
    /// daemon never reads the file) and `K2_CHECK_LAST_WOKE`.
    pub(crate) fn add_env(&self, env: &mut HashMap<String, String>, root: &Path) {
        let dir = k2_core::workspace::agent_identity::workspace_heartbeats_dir(&root.display().to_string()).join(&self.heartbeat_name);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log_debug!("[heartbeat-when] state folder for {}: {e}", self.heartbeat_name);
        }
        env.insert("K2_HEARTBEAT".into(), self.heartbeat_name.clone());
        env.insert("K2_CHECK_STATE".into(), dir.join("check.state").display().to_string());
        env.insert("K2_CHECK_LAST_WOKE".into(), self.last_woke.clone());
    }
}

/// What a run of a check ended as, for its waiter (`signal check`).
#[derive(Debug, Clone)]
pub struct Outcome {
    pub run_id: String,
    pub verdict: Verdict,
    pub exit: Option<i64>,
    pub duration_ms: i64,
    /// The redacted finding (for `--dry-run`, and the reply).
    pub stdout: String,
    pub dry_run: bool,
    /// What the release did (`None`: it didn't run).
    pub release: Option<Release>,
}

struct Live {
    heartbeat_id: String,
    timeout_secs: u64,
    started: Instant,
    tee: Arc<Mutex<Tee>>,
    dry_run: bool,
    waiter: Option<mpsc::Sender<Outcome>>,
}

/// run id → the live check.
static LIVE: LazyLock<Mutex<HashMap<String, Live>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// job id → the `signal check` waiting for its next manual run.
static EXPECT: LazyLock<Mutex<HashMap<String, (bool, mpsc::Sender<Outcome>)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// Heartbeats whose release is going out now (one at a time each).
static RELEASING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// `signal check`: the next manual run of `job_id` reports to the receiver.
pub(crate) fn expect(job_id: &str, dry_run: bool) -> mpsc::Receiver<Outcome> {
    let (tx, rx) = mpsc::channel();
    EXPECT.lock().insert(job_id.to_string(), (dry_run, tx));
    rx
}

/// The run never started: forget the waiter.
pub(crate) fn unexpect(job_id: &str) {
    EXPECT.lock().remove(job_id);
}

/// A run of `job` is about to start. `None`: a plain job.
pub(crate) fn begin(job: &Job, run_id: &str, trigger: &str) -> Option<CheckRun> {
    let (check, name) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let c = checks::get_by_job(&conn, &job.id).ok().flatten()?;
        let (hb, _) = checks::heartbeat_by_id(&conn, &c.heartbeat_id).ok().flatten()?;
        (c, hb.name)
    };
    let (dry_run, waiter) = if trigger == "manual" {
        match EXPECT.lock().remove(&job.id) {
            Some((d, tx)) => (d, Some(tx)),
            None => (false, None),
        }
    } else {
        (false, None)
    };
    let tee = Arc::new(Mutex::new(Tee::default()));
    LIVE.lock().insert(
        run_id.to_string(),
        Live { heartbeat_id: check.heartbeat_id.clone(), timeout_secs: job.timeout_secs, started: Instant::now(), tee: tee.clone(), dry_run, waiter },
    );
    Some(CheckRun { heartbeat_name: name, last_woke: check.last_woke_at.clone().unwrap_or_default(), tee })
}

/// A paired run ended.
pub(crate) struct Finished {
    heartbeat_id: String,
    run_id: String,
    outcome: Outcome,
    waiter: Option<mpsc::Sender<Outcome>>,
    /// The job outcome the run's row is stored with (exit 1 is `ok`).
    pub job_outcome: String,
}

/// The run `run_id` ended with `outcome` and `exit`. `None`: not a check.
pub(crate) fn finished(run_id: &str, outcome: &str, exit: Option<i64>) -> Option<Finished> {
    let live = LIVE.lock().remove(run_id)?;
    let stdout = {
        let t = live.tee.lock();
        let mut s = String::from_utf8_lossy(&t.buf).into_owned();
        if t.total > t.buf.len() {
            s.push_str(&format!("\n[\u{2026} {} more bytes not kept]", t.total - t.buf.len()));
        }
        s
    };
    let verdict = checks::classify(outcome, exit, &stdout, live.timeout_secs);
    let duration_ms = live.started.elapsed().as_millis() as i64;
    Some(Finished {
        heartbeat_id: live.heartbeat_id,
        run_id: run_id.to_string(),
        job_outcome: checks::job_outcome(outcome, exit).to_string(),
        outcome: Outcome { run_id: run_id.to_string(), verdict, exit, duration_ms, stdout: stdout.trim().to_string(), dry_run: live.dry_run, release: None },
        waiter: live.waiter,
    })
}

/// After the run's row is closed: the result, the streak, the hold and the
/// release. A dry run changes nothing (no wake, no cooldown, no streak).
pub(crate) fn on_result(f: Finished) {
    // The runner's supervise thread is a plain std thread: a wake spawns a
    // session, which needs the daemon's runtime (`crate::rt`).
    let handle = crate::rt::handle();
    let _rt = handle.as_ref().map(|h| h.enter());
    let Finished { heartbeat_id, run_id, mut outcome, waiter, .. } = f;
    if let Some(result) = outcome.verdict.result() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = checks::set_run_result(&conn, &run_id, result) {
            log_debug!("[heartbeat-when] run {run_id} result: {e}");
        }
    }
    if !outcome.dry_run {
        outcome.release = apply(&heartbeat_id, &run_id, &outcome);
    }
    if let Some(tx) = waiter {
        let _ = tx.send(outcome);
    }
}

/// What a release did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Release {
    /// The agent got it (`how` = where the fire went).
    Woke { how: String },
    /// Still held: why, and until when (RFC 3339) when known.
    Held { why: String, until: Option<String> },
    /// The pair is off (disabled or archived): held until it is on.
    Off,
    /// Nothing was held any more: another release already sent it.
    Gone,
}

fn apply(heartbeat_id: &str, run_id: &str, o: &Outcome) -> Option<Release> {
    let now = Utc::now();
    let (hb, path, check) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let (hb, path) = checks::heartbeat_by_id(&conn, heartbeat_id).ok().flatten()?;
        let check = checks::get(&conn, heartbeat_id).ok().flatten()?;
        (hb, path, check)
    };
    let Some(result) = o.verdict.result() else { return None };
    let stamp = checks::Stamp { result, exit: o.exit, duration_ms: o.duration_ms, run_id };
    let streak = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match checks::stamp_check(&conn, heartbeat_id, &stamp, now) {
            Ok(n) => n,
            Err(e) => {
                log_debug!("[heartbeat-when] stamp {}: {e}", hb.name);
                return None;
            }
        }
    };
    let release = match &o.verdict {
        Verdict::Neutral | Verdict::Nothing { .. } => None,
        Verdict::Found(text) => {
            let at = super::view::clock(now, hb.tz.as_deref());
            let block = checks::found_block(&hb.name, &at, text.len(), text);
            {
                let db = k2_core::db::shared();
                let conn = db.lock();
                if let Err(e) = checks::hold(&conn, heartbeat_id, &block, now) {
                    log_debug!("[heartbeat-when] hold {}: {e}", hb.name);
                }
            }
            Some(release(heartbeat_id, false))
        }
        Verdict::Failed(why) => failed(&hb, &path, &check, streak, why, run_id),
    };
    after_change(&path);
    release
}

/// A failed check: a `check_failed` row at the first failure of a streak
/// and at the `fail_after`th; at `fail_after`, once per streak, the agent
/// is woken with the error and the person gets a Thread line.
fn failed(
    hb: &k2_core::db::schema::AgentHeartbeat,
    path: &str,
    c: &checks::Check,
    streak: i64,
    why: &str,
    run_id: &str,
) -> Option<Release> {
    let now = Utc::now();
    let agent = k2_core::workspace::agent_identity::resolve_agent_name(path);
    if streak == 1 || streak == c.fail_after {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let reason = format!("the check failed ({why}), {streak} in a row");
        if let Err(e) = k2_core::db::schema::HeartbeatFire::insert_with_actor(
            &conn,
            &hb.project_id,
            agent.as_deref(),
            Some(&hb.name),
            checks::FREQUENCY,
            checks::DECISION_CHECK_FAILED,
            Some(&reason),
            None,
            None,
            None,
            None,
        ) {
            log_debug!("[heartbeat-when] check_failed row for {}: {e}", hb.name);
        }
    }
    if streak < c.fail_after {
        return None;
    }
    let claimed = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        checks::claim_failure_notice(&conn, &hb.id, now).unwrap_or(false)
    };
    if !claimed {
        return None;
    }
    let log = run_log_tail(run_id);
    let text = checks::failure_text(&hb.name, streak, why, &log);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = checks::hold(&conn, &hb.id, &text, now) {
            log_debug!("[heartbeat-when] hold failure of {}: {e}", hb.name);
        }
    }
    super::pair::failure_note(path, &hb.name, streak, why);
    // The failure wake goes now, whatever the cooldown says.
    Some(release(&hb.id, true))
}

/// The end of a run's log, redacted.
fn run_log_tail(run_id: &str) -> String {
    let path = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::jobs::get_run(&conn, run_id).ok().flatten().and_then(|r| r.log_path)
    };
    let Some(p) = path else { return String::new() };
    let raw = std::fs::read(&p).unwrap_or_default();
    let text = String::from_utf8_lossy(&raw);
    crate::vault::redact_str(checks::tail(&text, checks::FAILURE_LOG_TAIL_BYTES))
}

/// The wait state and every client's view of the pair.
fn after_change(path: &str) {
    if let Err(e) = k2_core::heartbeats::wait::refresh_project(path) {
        log_debug!("[heartbeat-when] wait refresh {path}: {e}");
    }
    crate::heartbeat_routes::broadcast_roster(path);
}

/// Try to deliver what `heartbeat_id` holds. `force_now`: the failure
/// wake, which doesn't wait for the cooldown.
pub fn release(heartbeat_id: &str, force_now: bool) -> Release {
    if !RELEASING.lock().insert(heartbeat_id.to_string()) {
        return Release::Held { why: checks::WHY_BUSY.into(), until: None };
    }
    let r = release_once(heartbeat_id, force_now);
    RELEASING.lock().remove(heartbeat_id);
    r
}

fn hold_why(heartbeat_id: &str, why: &str, until: Option<chrono::DateTime<Utc>>) -> Release {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = checks::set_held_why(&conn, heartbeat_id, why);
    Release::Held { why: why.into(), until: until.map(checks::ts) }
}

fn release_once(heartbeat_id: &str, force_now: bool) -> Release {
    let now = Utc::now();
    let (hb, path, c, budget_room, budget_until) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Some((hb, path)) = checks::heartbeat_by_id(&conn, heartbeat_id).ok().flatten() else { return Release::Off };
        let Some(c) = checks::get(&conn, heartbeat_id).ok().flatten() else { return Release::Off };
        let room = k2_core::wake_budget::has_room(&conn, &hb.project_id, now.timestamp()).unwrap_or(false);
        let until = if room { None } else { checks::budget_until(&conn, &hb.project_id, now).ok().flatten() };
        (hb, path, c, room, until)
    };
    let Some(held) = c.held_text.clone() else { return Release::Gone };
    if !hb.enabled || hb.archived_at.is_some() {
        return Release::Off;
    }
    if !force_now {
        if let Some(until) = checks::cooldown_until(&c, now) {
            return hold_why(heartbeat_id, checks::WHY_COOLDOWN, Some(until));
        }
    }
    if !budget_room {
        return hold_why(heartbeat_id, checks::WHY_BUDGET, budget_until);
    }
    if hb.next_retry_at.as_deref().and_then(checks::parse_ts).is_some_and(|t| t > now) || hb.in_flight_started_at.is_some() {
        return hold_why(heartbeat_id, checks::WHY_BUSY, None);
    }
    let wakeup = Path::new(&path).join(&hb.wakeup_path);
    if k2_core::workspace::wake_prompts::compose_wake_prompt_from_path(&wakeup).is_none() {
        return hold_why(heartbeat_id, checks::WHY_INSTRUCTIONS, None);
    }
    let text = checks::wake_text(&held, &hb.name);
    let out = crate::heartbeat_launch::launch_when(&path, &hb.project_id, &hb.name, &text);
    if out["success"].as_bool() == Some(true) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = checks::woke(&conn, heartbeat_id, &held, Utc::now()) {
            log_debug!("[heartbeat-when] woke {}: {e}", hb.name);
        }
        let how = if hb.use_workspace_session { "pinned chat" } else { "its own session" };
        drop(conn);
        after_change(&path);
        return Release::Woke { how: how.into() };
    }
    log_debug!("[heartbeat-when] {} not delivered: {}", hb.name, out);
    hold_why(heartbeat_id, checks::WHY_BUSY, None)
}

/// A paired job's due slot while its heartbeat is off, archived or gone:
/// no run (and no audit row: a paused pair would fill `job_runs`).
pub(crate) fn slot_off(job: &Job) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    match checks::paired_heartbeat_for_job(&conn, &job.id) {
        Ok(Some(p)) => !p.enabled || p.archived,
        Ok(None) => false,
        // A pairing that can't be read: don't run what may be off.
        Err(_) => true,
    }
}

/// Every jobs tick: what is held goes out once it may (its own thread
/// each, so a slow wake never holds up the jobs loop). Runs while every
/// job is paused too: it is a wake, not a run.
pub(crate) fn tick() {
    let holding = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        checks::list_holding(&conn).unwrap_or_default()
    };
    for c in holding {
        if RELEASING.lock().contains(&c.heartbeat_id) {
            continue;
        }
        let id = c.heartbeat_id.clone();
        // In the daemon's runtime: a wake spawns a session (`crate::rt`).
        let spawned = crate::rt::spawn("k2-hb-when-release", move || {
            release(&id, false);
        });
        if let Err(e) = spawned {
            log_debug!("[heartbeat-when] release thread: {e}");
        }
    }
}

/// How long `signal check` waits beyond the check's own time limit.
pub(crate) const WAIT_SLACK: Duration = Duration::from_secs(15);
