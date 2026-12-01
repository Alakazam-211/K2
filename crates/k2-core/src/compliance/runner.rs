//! The runner (pack §3.2, §3.3): one run at a time, collectors on their own
//! threads (at most 4 at once), a timeout per collector, `catch_unwind`
//! around `collect` and `evaluate`, and a 5 minute cap on the whole run.
//! A failing collector writes an evidence row with `failed` / `timeout` /
//! `unavailable` and a fixed-code error, and its checks read unknown. It
//! never fails the run, the card or the route.
//!
//! **Off by default.** While `compliance.enabled` is false a persisted run
//! (and a prune) is refused with [`EngineError::Disabled`], and nothing
//! touches `~/.k2/compliance/`. An ephemeral run ([`RunRequest::ephemeral`])
//! works either way: it collects and evaluates in memory and returns the
//! results to the caller, writing nothing to disk.
//!
//! Collectors run on dedicated threads rather than tokio's blocking pool: a
//! collector stuck past its timeout is abandoned (its late result is
//! dropped) and never holds a pool slot the daemon needs. SQLite reads
//! opened through [`CollectCtx::open_db_ro`] are interrupted at the deadline.
//!
//! **Follow-ups (S-1).** A collector may ask for one follow-up run of its
//! checks ([`Collector::follow_up_after`]). After a persisted run the engine
//! hands each such ask to its follow-up sink ([`Engine::set_follow_up_sink`],
//! the [`Scheduler`](super::schedule::Scheduler)'s queue) as a
//! [`FollowUp`]; a follow-up run's own ask is the next attempt, and none
//! is made past [`MAX_FOLLOW_UPS`]. Ephemeral runs ask for none.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, Once};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::fence::{FenceSnapshot, FenceSource, NoFenceSource};
use super::framework::{
    apply_self_reported, CheckResult, CollectCtx, CollectError, Collected, Collector, ErrorCode, EvalCtx, Platform, Subject,
    MAX_FOLLOW_UPS,
};
use super::redact::lint_sql;
use super::store::{sha256_hex, EvidenceRow, PruneReport, RunRow, Store, StoreError, StoredResult, STORE_WARN_BYTES};
use super::vault::{NoVaultChainCheck, NoVaultMeta, VaultChainCheck, VaultMetaReader};
use super::view::{build_card, CheckView};
use super::{now_ms, OwnerMode, RunState, Status, Trigger, LABEL_UNSIGNED};
use crate::app_settings::AppSettings;

/// Collector threads are named with this prefix.
pub const THREAD_PREFIX: &str = "k2-compliance-";

/// Concurrency and the run cap (§3.2).
#[derive(Clone, Copy, Debug)]
pub struct RunLimits {
    /// Collectors running at once (4).
    pub max_parallel: usize,
    /// The whole run's cap (5 min).
    pub run_cap: Duration,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self { max_parallel: 4, run_cap: Duration::from_secs(5 * 60) }
    }
}

/// What the daemon hands the engine. Every source is read in-daemon (R-10).
#[derive(Clone)]
pub struct RunEnv {
    /// `~/.k2`
    pub k2_home: PathBuf,
    /// `~/.k2/compliance` (created only by a persisted run, prune or purge).
    pub store_root: PathBuf,
    pub k2_version: String,
    /// `serverId` from `boot_status::server_id()`.
    pub server_id: String,
    pub platform: Platform,
    /// From the hosted-claim marker (§3.7); the daemon reads it. Used when
    /// [`Self::owner_split_now`] is unset.
    pub owner_mode: OwnerMode,
    /// The daemon's live read of the owner split (marker, claim record, and
    /// whether the claim store is there at all), asked at every run and
    /// card read so a claim made, or a claim store removed, after start
    /// counts at once. None: [`Self::owner_mode`] as set.
    pub owner_split_now: Option<Arc<dyn Fn() -> OwnerSplit + Send + Sync>>,
    pub daemon_started_at_ms: Option<i64>,
    pub vault_meta: Arc<dyn VaultMetaReader>,
    pub vault_chain: Arc<dyn VaultChainCheck>,
    pub fences: Arc<dyn FenceSource>,
    /// The current settings (read at the start of each run).
    pub settings: Arc<dyn Fn() -> AppSettings + Send + Sync>,
    /// Unix ms now (tests move the clock).
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl RunEnv {
    /// Defaults: the store under `k2_home`, this crate's version, no server
    /// id, self-hosted, no vault, no fence source, settings from disk.
    pub fn new(k2_home: PathBuf) -> Self {
        Self {
            store_root: k2_home.join(super::DIR_NAME),
            k2_home,
            k2_version: env!("CARGO_PKG_VERSION").to_string(),
            server_id: String::new(),
            platform: Platform::current(),
            owner_mode: OwnerMode::SelfHosted,
            owner_split_now: None,
            daemon_started_at_ms: None,
            vault_meta: Arc::new(NoVaultMeta),
            vault_chain: Arc::new(NoVaultChainCheck),
            fences: Arc::new(NoFenceSource),
            settings: Arc::new(crate::app_settings::load),
            now: Arc::new(now_ms),
        }
    }
}

/// The owner split as read now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnerSplit {
    /// The mode the owner labels and the checks use. `Hosted` when the
    /// split is unknown: no claim that needs "self-hosted" is made.
    pub mode: OwnerMode,
    /// Whether this server is rented can't be told (the login store is
    /// missing and logins were used here). The card shows `unknown`, and no
    /// check whose result depends on the split shows a pass
    /// ([`super::view::hold_split_passes`]).
    pub unknown: bool,
    /// Why, when the reason is one the card should name (the login store
    /// missing or unreadable, or no logins yet).
    pub note: Option<&'static str>,
    /// What this read saw, recorded on each run (`store_seen`,
    /// `claim_seen`); None when the daemon didn't read it (tests).
    pub store_seen: Option<bool>,
    pub claim_seen: Option<bool>,
}

impl OwnerSplit {
    /// A split from a fixed mode (no live read).
    pub fn fixed(mode: OwnerMode) -> Self {
        Self { mode, unknown: false, note: None, store_seen: None, claim_seen: None }
    }

    /// The card's `ownerSplit`: `self`, `hosted` or `unknown`.
    pub fn wire(&self) -> &'static str {
        if self.unknown {
            "unknown"
        } else {
            self.mode.as_str()
        }
    }
}

impl RunEnv {
    /// The owner split now ([`Self::owner_split_now`], else the set mode).
    pub fn owner_split(&self) -> OwnerSplit {
        match &self.owner_split_now {
            Some(f) => f(),
            None => OwnerSplit::fixed(self.owner_mode),
        }
    }
}

/// What a run covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunScope {
    All,
    /// One check id (its collector runs; all of that collector's checks are
    /// evaluated).
    Check(String),
}

impl RunScope {
    pub fn as_wire(&self) -> &str {
        match self {
            RunScope::All => "all",
            RunScope::Check(id) => id,
        }
    }
}

/// A run request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRequest {
    pub trigger: Trigger,
    /// `daemon` | `owner-token` | `login:<name>`
    pub triggered_by: String,
    pub scope: RunScope,
    /// Store evidence and results. False: an in-memory run whose results go
    /// back to the caller only; nothing is written to disk.
    pub persist: bool,
    /// 0 for a first run; n for the nth follow-up in a row (S-1).
    pub follow_up: u8,
}

impl RunRequest {
    /// A scheduled or startup run (persisted, all checks, by the daemon).
    pub fn scheduled(trigger: Trigger) -> Self {
        Self { trigger, triggered_by: "daemon".into(), scope: RunScope::All, persist: true, follow_up: 0 }
    }

    /// `POST /cli/compliance/run` while compliance is on (persisted).
    pub fn manual(triggered_by: impl Into<String>, scope: RunScope) -> Self {
        Self { trigger: Trigger::Manual, triggered_by: triggered_by.into(), scope, persist: true, follow_up: 0 }
    }

    /// An on-demand run that writes nothing (the card opened while
    /// compliance is off).
    pub fn ephemeral(triggered_by: impl Into<String>, scope: RunScope) -> Self {
        Self { trigger: Trigger::Manual, triggered_by: triggered_by.into(), scope, persist: false, follow_up: 0 }
    }

    /// The `attempt`th follow-up of one check (S-1): persisted, by the
    /// daemon, that check's collector only.
    pub fn follow_up(check_id: impl Into<String>, attempt: u8) -> Self {
        Self {
            trigger: Trigger::FollowUp,
            triggered_by: "daemon".into(),
            scope: RunScope::Check(check_id.into()),
            persist: true,
            follow_up: attempt,
        }
    }
}

/// A follow-up run a collector asked for (S-1): run `check_id` again
/// `after` from now, as follow-up number `attempt` (1..=[`MAX_FOLLOW_UPS`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowUp {
    pub check_id: String,
    pub after: Duration,
    pub attempt: u8,
}

/// Where the engine hands follow-ups (the scheduler's queue).
pub type FollowUpSink = Arc<dyn Fn(FollowUp) + Send + Sync>;

/// What a run produced.
#[derive(Clone, Debug)]
pub struct RunOutcome {
    pub run_id: String,
    pub state: RunState,
    pub collectors_ok: u32,
    pub collectors_failed: u32,
    /// False for an ephemeral run.
    pub persisted: bool,
    pub evidence: Vec<EvidenceRow>,
    pub results: Vec<StoredResult>,
    /// The follow-ups this run asked for (handed to the sink as well).
    pub follow_ups: Vec<FollowUp>,
    /// The owner split this run read once, at its start: its collectors,
    /// its checks, its record of what it saw and its card all use this one
    /// value (Steward S3, 0.46.20).
    pub split: OwnerSplit,
}

impl RunOutcome {
    /// The card from this run's results (for an ephemeral run).
    pub fn card(&self, collectors: &[Arc<dyn Collector>], now_ms: i64, mode: OwnerMode) -> Vec<CheckView> {
        build_card(collectors, &self.results, now_ms, mode)
    }

    /// The card from this run's results with the split the run read: an
    /// unknown split holds every split-dependent pass, as the card read does.
    pub fn held_card(&self, collectors: &[Arc<dyn Collector>], now_ms: i64) -> Vec<CheckView> {
        let mut card = build_card(collectors, &self.results, now_ms, self.split.mode);
        if self.split.unknown {
            super::view::hold_split_passes(&mut card, collectors);
        }
        card
    }
}

/// [`Engine::start_run`]'s answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunStart {
    Started(String),
    /// A run is going; its id (the route answers 202 with it).
    AlreadyRunning(String),
}

#[derive(Debug)]
pub enum EngineError {
    /// Compliance is off: persisted runs and prunes are refused.
    Disabled,
    AlreadyRunning(String),
    UnknownCheck,
    Spawn,
    Store(StoreError),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::Disabled => f.write_str("compliance is off on this server"),
            EngineError::AlreadyRunning(id) => write!(f, "run {id} is still going"),
            EngineError::UnknownCheck => f.write_str("unknown check id"),
            EngineError::Spawn => f.write_str("couldn't start the run"),
            EngineError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<StoreError> for EngineError {
    fn from(e: StoreError) -> Self {
        EngineError::Store(e)
    }
}

/// The collector runner. Creating one touches nothing on disk.
pub struct Engine {
    env: RunEnv,
    collectors: Vec<Arc<dyn Collector>>,
    limits: RunLimits,
    current: Mutex<Option<String>>,
    swept: AtomicBool,
    /// When this engine was made (unix ms): the first sweep fails only rows
    /// that started before it (S4).
    born_ms: i64,
    follow_up_sink: Mutex<Option<FollowUpSink>>,
}

struct GateRelease<'a>(&'a Mutex<Option<String>>);

impl Drop for GateRelease<'_> {
    fn drop(&mut self) {
        if let Ok(mut g) = self.0.lock() {
            *g = None;
        }
    }
}

thread_local! {
    static QUIET_PANIC: Cell<bool> = const { Cell::new(false) };
}
static QUIET_HOOK: Once = Once::new();

/// `catch_unwind` whose panic message is never printed: a collector's panic
/// text could hold what it was reading (T-RED-1, daemon logs).
fn quiet_catch<R>(f: impl FnOnce() -> R) -> std::thread::Result<R> {
    QUIET_HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if QUIET_PANIC.with(|q| q.get()) {
                crate::log_debug!("[compliance] a collector panicked; its message is not logged");
            } else {
                prev(info);
            }
        }));
    });
    QUIET_PANIC.with(|q| q.set(true));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    QUIET_PANIC.with(|q| q.set(false));
    r
}

fn collector_name(c: &dyn Collector) -> String {
    format!("{}@{}", c.id(), c.version())
}

/// The unknown reason for a collector that failed.
pub fn failure_reason(c: &dyn Collector, e: &CollectError, timeout: Duration) -> String {
    let name = collector_name(c);
    match e.code {
        ErrorCode::Timeout => format!("Collector `{name}` timed out after {} s.", timeout.as_secs()),
        ErrorCode::RunCap => format!("Collector `{name}` didn't finish within the run's time limit."),
        ErrorCode::Panic => format!("Collector `{name}` stopped with an internal error."),
        ErrorCode::EvaluatePanic => format!("Collector `{name}` failed while checking its results."),
        ErrorCode::Lint => format!("Collector `{name}` recorded a query that selects every column, so its evidence wasn't kept."),
        ErrorCode::SourceMissing => format!("Collector `{name}` can't read its source on this server: {}", e.message),
        _ => format!("Collector `{name}` failed: {}", e.message),
    }
}

/// Reason on a check its collector's `evaluate` left without a result.
pub const NO_RESULT_REASON: &str = "The check returned no result. Run the checks again.";

enum Slot {
    Done(Result<Collected, CollectError>, i64),
}

impl Engine {
    pub fn new(env: RunEnv, collectors: Vec<Arc<dyn Collector>>) -> Self {
        let born_ms = (env.now)();
        Self {
            born_ms,
            env,
            collectors,
            limits: RunLimits::default(),
            current: Mutex::new(None),
            swept: AtomicBool::new(false),
            follow_up_sink: Mutex::new(None),
        }
    }

    /// Where follow-ups go (the scheduler sets its queue). None: they are
    /// only listed in [`RunOutcome::follow_ups`].
    pub fn set_follow_up_sink(&self, sink: Option<FollowUpSink>) {
        if let Ok(mut g) = self.follow_up_sink.lock() {
            *g = sink;
        }
    }

    pub fn with_limits(mut self, limits: RunLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn collectors(&self) -> &[Arc<dyn Collector>] {
        &self.collectors
    }

    pub fn env(&self) -> &RunEnv {
        &self.env
    }

    /// `compliance.enabled` right now.
    pub fn enabled(&self) -> bool {
        (self.env.settings)().compliance.enabled
    }

    /// The id of the run that is going, if any.
    pub fn running_run_id(&self) -> Option<String> {
        self.current.lock().ok().and_then(|g| g.clone())
    }

    fn acquire(&self, run_id: &str) -> Result<(), String> {
        let mut g = self.current.lock().map_err(|_| String::new())?;
        if let Some(id) = g.as_ref() {
            return Err(id.clone());
        }
        *g = Some(run_id.to_string());
        Ok(())
    }

    /// Open the store (creating it). Never called while compliance is off,
    /// except by an explicit purge.
    pub fn open_store(&self) -> Result<Store, EngineError> {
        let store = Store::open(&self.env.store_root)?;
        if !self.swept.swap(true, Ordering::SeqCst) {
            store.mark_interrupted_before((self.env.now)(), self.born_ms)?;
        }
        Ok(store)
    }

    /// The store if it exists; never creates it. The first open in this
    /// process (this one or [`Self::open_store`]) marks runs a stopped daemon
    /// left `running` as failed, so the card never shows one as current
    /// after a restart, even before the next run.
    pub fn existing_store(&self) -> Result<Option<Store>, EngineError> {
        let store = Store::open_existing(&self.env.store_root)?;
        if let Some(s) = &store {
            if !self.swept.swap(true, Ordering::SeqCst) {
                s.mark_interrupted_before((self.env.now)(), self.born_ms)?;
            }
        }
        Ok(store)
    }

    /// Unix ms the newest full run finished; None if never (or no store).
    pub fn last_full_run_finished(&self) -> Result<Option<i64>, EngineError> {
        Ok(match self.existing_store()? {
            Some(s) => s.last_full_run()?.and_then(|r| r.finished_at),
            None => None,
        })
    }

    /// The stored card (staleness applied). With no store, every check reads
    /// "haven't run yet"; nothing is created.
    pub fn read_card(&self) -> Result<Vec<CheckView>, EngineError> {
        self.read_card_and_split().map(|(card, _)| card)
    }

    /// [`Self::read_card`] and the owner split it was built with, read once,
    /// so the card's labels and notes can't disagree with its checks (a
    /// store deleted between two reads; Steward SHOULD, 0.46.20).
    pub fn read_card_and_split(&self) -> Result<(Vec<CheckView>, OwnerSplit), EngineError> {
        let rows = match self.existing_store()? {
            Some(s) => s.latest_results()?,
            None => Vec::new(),
        };
        let split = self.env.owner_split();
        let mut card = build_card(&self.collectors, &rows, (self.env.now)(), split.mode);
        if split.unknown {
            super::view::hold_split_passes(&mut card, &self.collectors);
        }
        Ok((card, split))
    }

    /// Start a run in the background; returns its id at once. A second
    /// request while one is going returns the running id (§3.2).
    pub fn start_run(self: &Arc<Self>, req: RunRequest) -> Result<RunStart, EngineError> {
        if req.persist && !self.enabled() {
            return Err(EngineError::Disabled);
        }
        self.validate_scope(&req.scope)?;
        let run_id = format!("cr_{}", ulid::Ulid::new());
        if let Err(id) = self.acquire(&run_id) {
            return Ok(RunStart::AlreadyRunning(id));
        }
        let me = Arc::clone(self);
        let id = run_id.clone();
        let spawned = std::thread::Builder::new().name(format!("{THREAD_PREFIX}run")).spawn(move || {
            let _release = GateRelease(&me.current);
            if let Err(e) = me.execute(&id, &req) {
                crate::log_debug!("[compliance] run {id} ended early: {e}");
            }
        });
        if spawned.is_err() {
            let _ = GateRelease(&self.current);
            return Err(EngineError::Spawn);
        }
        Ok(RunStart::Started(run_id))
    }

    /// Run now, on this thread (the scheduler calls it from
    /// `spawn_blocking`; tests call it directly).
    pub fn run_now(&self, req: RunRequest) -> Result<RunOutcome, EngineError> {
        if req.persist && !self.enabled() {
            return Err(EngineError::Disabled);
        }
        self.validate_scope(&req.scope)?;
        let run_id = format!("cr_{}", ulid::Ulid::new());
        self.acquire(&run_id).map_err(EngineError::AlreadyRunning)?;
        let _release = GateRelease(&self.current);
        self.execute(&run_id, &req)
    }

    /// The daily prune (§2.6), under the same one-at-a-time gate. Refused
    /// while compliance is off (evidence is kept as it is).
    pub fn prune_now(&self) -> Result<PruneReport, EngineError> {
        let settings = (self.env.settings)();
        if !settings.compliance.enabled {
            return Err(EngineError::Disabled);
        }
        let gate_id = format!("cr_{}", ulid::Ulid::new());
        self.acquire(&gate_id).map_err(EngineError::AlreadyRunning)?;
        let _release = GateRelease(&self.current);
        let store = self.open_store()?;
        Ok(store.prune(
            (self.env.now)(),
            settings.compliance.retention_days,
            &self.env.k2_version,
            &self.env.server_id,
        )?)
    }

    fn validate_scope(&self, scope: &RunScope) -> Result<(), EngineError> {
        match scope {
            RunScope::All => Ok(()),
            RunScope::Check(id) => {
                if self.collectors.iter().any(|c| c.checks().iter().any(|d| d.id == id)) {
                    Ok(())
                } else {
                    Err(EngineError::UnknownCheck)
                }
            }
        }
    }

    fn execute(&self, run_id: &str, req: &RunRequest) -> Result<RunOutcome, EngineError> {
        let settings = Arc::new((self.env.settings)());
        if req.persist && !settings.compliance.enabled {
            return Err(EngineError::Disabled);
        }
        let started = (self.env.now)();
        // Read once per run (S3): the login store, compliance.db and the
        // sign-in log are scanned once, and the run can't mix two modes.
        let split = self.env.owner_split();
        let selected: Vec<Arc<dyn Collector>> = match &req.scope {
            RunScope::All => self.collectors.clone(),
            RunScope::Check(id) => {
                self.collectors.iter().filter(|c| c.checks().iter().any(|d| d.id == id)).cloned().collect()
            }
        };
        let store = if req.persist { Some(self.open_store()?) } else { None };
        if let Some(s) = &store {
            // This engine's gate is held, so no other run of it is going: a
            // row still `running` is one whose final write failed (or a
            // stopped daemon's), and it is marked failed before this run.
            s.mark_interrupted(started)?;
            s.insert_run(&RunRow {
                run_id: run_id.to_string(),
                trigger: req.trigger,
                triggered_by: req.triggered_by.clone(),
                scope: req.scope.as_wire().to_string(),
                started_at: started,
                finished_at: None,
                state: RunState::Running,
                collectors_ok: 0,
                collectors_failed: 0,
                k2_version: self.env.k2_version.clone(),
                server_id: self.env.server_id.clone(),
                note: None,
            })?;
            // What the login store looked like at this run, so a later
            // missing store isn't taken for a box that never had logins.
            s.record_run_seen(run_id, split.store_seen, split.claim_seen)?;
        }
        let mut out = RunOutcome {
            run_id: run_id.to_string(),
            state: RunState::Ok,
            collectors_ok: 0,
            collectors_failed: 0,
            persisted: req.persist,
            evidence: Vec::new(),
            results: Vec::new(),
            follow_ups: Vec::new(),
            split,
        };
        // A store error past the run row (a blob write or rename, a row
        // write) ends the run recorded as failed with its error, never a
        // row left running or a run missing from the card.
        if let Err(e) = self.execute_body(run_id, req, &selected, &settings, started, store.as_ref(), &mut out) {
            if let Some(s) = &store {
                let failed = (selected.len() as u32).saturating_sub(out.collectors_ok);
                let note = json!({"error": e.to_string()});
                let _ = s.finish_run(run_id, (self.env.now)(), RunState::Failed, out.collectors_ok, failed, Some(&note.to_string()));
            }
            return Err(e);
        }
        if !out.follow_ups.is_empty() {
            let sink = self.follow_up_sink.lock().ok().and_then(|g| g.clone());
            if let Some(sink) = sink {
                for f in &out.follow_ups {
                    sink(f.clone());
                }
            }
        }
        Ok(out)
    }

    /// Everything after the run row: collect, write evidence and results,
    /// finish the run. An error here is recorded on the run by [`Self::execute`].
    #[allow(clippy::too_many_arguments)]
    fn execute_body(
        &self,
        run_id: &str,
        req: &RunRequest,
        selected: &[Arc<dyn Collector>],
        settings: &Arc<AppSettings>,
        started: i64,
        store: Option<&Store>,
        out: &mut RunOutcome,
    ) -> Result<(), EngineError> {
        let fence = Arc::new(FenceSnapshot::read(&*self.env.fences, self.env.platform));
        let mode = out.split.mode;
        let slots = self.collect_all(selected, settings, &fence, started, req.follow_up, mode);

        // Evidence ids, and the facts other collectors may read.
        let ev_ids: Vec<String> = selected.iter().map(|_| format!("ev_{}", ulid::Ulid::new())).collect();
        let mut others: HashMap<String, (String, Value)> = HashMap::new();
        for ((c, slot), ev) in selected.iter().zip(&slots).zip(&ev_ids) {
            if let Slot::Done(Ok(col), _) = slot {
                if lint_sql(&col.query).is_ok() {
                    others.insert(c.id().to_string(), (ev.clone(), col.facts.clone()));
                }
            }
        }
        if let (Some(s), RunScope::Check(_)) = (store, &req.scope) {
            for c in &self.collectors {
                if others.contains_key(c.id()) {
                    continue;
                }
                if let Some(e) = s.latest_ok_evidence(c.id())? {
                    others.insert(c.id().to_string(), (e.id, e.facts));
                }
            }
        }

        for ((c, slot), ev_id) in selected.iter().zip(slots).zip(ev_ids) {
            let Slot::Done(res, collected_at) = slot;
            let res = res.and_then(|col| match lint_sql(&col.query) {
                Ok(()) => Ok(col),
                Err(_) => Err(CollectError::new(ErrorCode::Lint, "the recorded query selects every column")),
            });
            let (evidence, results, ok, raw) =
                self.finish_collector(run_id, c.as_ref(), res, collected_at, &ev_id, &others, settings, &fence, store, mode)?;
            if let Some(s) = store {
                s.write_collector(&evidence, &results)?;
                // Heal a blob a concurrent purge removed between write and row.
                if let Some(raw) = raw {
                    s.put_blob(&raw)?;
                }
            }
            if ok {
                out.collectors_ok += 1;
                // One ask per collector per run, persisted runs only, and
                // none past the last follow-up.
                if req.persist && req.follow_up < MAX_FOLLOW_UPS {
                    if let (Some(after), Some(def)) = (c.follow_up_after(&evidence.facts), c.checks().first()) {
                        out.follow_ups.push(FollowUp { check_id: def.id.to_string(), after, attempt: req.follow_up + 1 });
                    }
                }
            } else {
                out.collectors_failed += 1;
            }
            out.evidence.push(evidence);
            out.results.extend(results);
        }
        out.state = match (out.collectors_ok, out.collectors_failed) {
            (_, 0) => RunState::Ok,
            (0, _) => RunState::Failed,
            _ => RunState::Partial,
        };
        if let Some(s) = store {
            let bytes = s.bytes_on_disk();
            let note = if bytes > STORE_WARN_BYTES {
                json!({"storeBytes": bytes, "warning": "store_over_1gib"})
            } else {
                json!({"storeBytes": bytes})
            };
            s.finish_run(run_id, (self.env.now)(), out.state, out.collectors_ok, out.collectors_failed, Some(&note.to_string()))?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_collector(
        &self,
        run_id: &str,
        c: &dyn Collector,
        res: Result<Collected, CollectError>,
        collected_at: i64,
        ev_id: &str,
        others: &HashMap<String, (String, Value)>,
        settings: &Arc<AppSettings>,
        fence: &Arc<FenceSnapshot>,
        store: Option<&Store>,
        mode: OwnerMode,
    ) -> Result<(EvidenceRow, Vec<StoredResult>, bool, Option<Vec<u8>>), EngineError> {
        let stale_after = collected_at + c.window().as_millis() as i64;
        let mut ev = EvidenceRow {
            id: ev_id.to_string(),
            run_id: run_id.to_string(),
            collector_id: c.id().to_string(),
            collector_version: c.version(),
            area: c.area(),
            query: String::new(),
            source_kind: super::SourceKind::Function,
            source_ref: String::new(),
            collected_at,
            stale_after,
            window_start: None,
            window_end: None,
            outcome: super::Outcome::Ok,
            error: None,
            raw_sha256: None,
            raw_size: None,
            raw_media_type: None,
            facts: json!({}),
            redactions: Vec::new(),
            self_reported: false,
            label: LABEL_UNSIGNED.to_string(),
        };
        let stored = |r: CheckResult, related: &[String]| StoredResult {
            run_id: run_id.to_string(),
            check_id: r.check_id.to_string(),
            subject_kind: r.subject.kind,
            subject_id: r.subject.id,
            subject_name: r.subject.name,
            subject_owner: r.subject.owner,
            status: r.status,
            reason: r.reason,
            fix: r.fix,
            evidence_id: Some(ev_id.to_string()),
            related_evidence: related.to_vec(),
            self_reported: r.self_reported,
            collected_at,
            stale_after,
            collector_id: Some(c.id().to_string()),
            collector_version: Some(c.version()),
        };
        let unknown_all = |why: &str| -> Vec<StoredResult> {
            c.checks()
                .iter()
                .map(|d| stored(CheckResult::server(d.id, Status::Unknown, why), &[]))
                .collect()
        };
        let col = match res {
            Ok(col) => col,
            Err(e) => {
                ev.outcome = e.code.outcome();
                ev.error = Some(e.column_text());
                let why = failure_reason(c, &e, c.timeout());
                return Ok((ev, unknown_all(&why), false, None));
            }
        };
        ev.query = col.query.clone();
        ev.source_kind = col.source_kind;
        ev.source_ref = col.source_ref.clone();
        ev.window_start = col.window.map(|w| w.0);
        ev.window_end = col.window.map(|w| w.1);
        ev.raw_size = Some(col.raw.len() as i64);
        ev.raw_media_type = Some(col.media_type.to_string());
        ev.redactions = col.redactions.clone();
        ev.facts = col.facts.clone();
        let hash = match store {
            Some(s) => s.put_blob(&col.raw)?,
            None => sha256_hex(&col.raw),
        };
        ev.raw_sha256 = Some(hash);

        let mut others = others.clone();
        others.remove(c.id());
        let mut ectx = EvalCtx::new(collected_at)
            .with_owner_mode(mode)
            .with_settings(Arc::clone(settings))
            .with_fence(Arc::clone(fence));
        for (id, (ev, facts)) in others {
            ectx = ectx.with_facts(&id, &ev, facts);
        }
        let evaluated = quiet_catch(|| c.evaluate(&col.facts, &ectx));
        let results = match evaluated {
            Ok(r) => r,
            Err(_) => {
                let e = CollectError::new(ErrorCode::EvaluatePanic, "evaluate panicked");
                ev.outcome = super::Outcome::Failed;
                ev.error = Some(e.column_text());
                let why = failure_reason(c, &e, c.timeout());
                return Ok((ev, unknown_all(&why), false, None));
            }
        };
        let related = ectx.related_evidence();
        let defs = c.checks();
        let mut seen: HashSet<(String, String, String)> = HashSet::new();
        let mut rows = Vec::new();
        for mut r in results {
            if !defs.iter().any(|d| d.id == r.check_id) {
                continue;
            }
            let key = (r.check_id.to_string(), r.subject.kind.as_str().to_string(), r.subject.id.clone());
            if !seen.insert(key) {
                continue;
            }
            apply_self_reported(c.area(), &mut r);
            rows.push(stored(r, &related));
        }
        for d in defs {
            if !rows.iter().any(|r| r.check_id == d.id) {
                rows.push(stored(CheckResult::item(d.id, Subject::server(), Status::Unknown, NO_RESULT_REASON), &related));
            }
        }
        ev.self_reported = rows.iter().any(|r| r.self_reported);
        let raw = store.is_some().then_some(col.raw);
        Ok((ev, rows, true, raw))
    }

    /// Run `selected` collectors, at most `max_parallel` at once, each with
    /// its timeout, all within the run cap. One slot per collector, in order.
    fn collect_all(
        &self,
        selected: &[Arc<dyn Collector>],
        settings: &Arc<AppSettings>,
        fence: &Arc<FenceSnapshot>,
        now: i64,
        follow_up: u8,
        owner_mode: OwnerMode,
    ) -> Vec<Slot> {
        type Msg = (usize, std::thread::Result<Result<Collected, CollectError>>);
        let (tx, rx) = mpsc::channel::<Msg>();
        let run_deadline = Instant::now() + self.limits.run_cap;
        let mut pending: VecDeque<usize> = (0..selected.len()).collect();
        let mut running: HashMap<usize, (Instant, Arc<CollectCtx>)> = HashMap::new();
        let mut slots: Vec<Option<Slot>> = (0..selected.len()).map(|_| None).collect();
        let finish = |slots: &mut Vec<Option<Slot>>, i: usize, r: Result<Collected, CollectError>| {
            slots[i] = Some(Slot::Done(r, (self.env.now)()));
        };
        loop {
            while running.len() < self.limits.max_parallel.max(1) && Instant::now() < run_deadline {
                let Some(i) = pending.pop_front() else { break };
                let c = Arc::clone(&selected[i]);
                let deadline = (Instant::now() + c.timeout()).min(run_deadline);
                let ctx = Arc::new(CollectCtx::new(
                    self.env.k2_home.clone(),
                    now,
                    self.env.platform,
                    Arc::clone(settings),
                    owner_mode,
                    self.env.daemon_started_at_ms,
                    Arc::clone(&self.env.vault_meta),
                    Arc::clone(&self.env.vault_chain),
                    Arc::clone(fence),
                    deadline,
                )
                .with_follow_up(follow_up));
                let tctx = Arc::clone(&ctx);
                let ttx = tx.clone();
                let spawned = std::thread::Builder::new().name(format!("{THREAD_PREFIX}{}", c.id())).spawn(move || {
                    let r = quiet_catch(|| c.collect(&tctx));
                    let _ = ttx.send((i, r));
                });
                match spawned {
                    Ok(_) => {
                        running.insert(i, (deadline, ctx));
                    }
                    Err(_) => finish(&mut slots, i, Err(CollectError::new(ErrorCode::Internal, "couldn't start the collector"))),
                }
            }
            if running.is_empty() {
                break;
            }
            let next = running.values().map(|(d, _)| *d).min().unwrap_or(run_deadline);
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok((i, r)) => {
                    // A late answer from a collector already timed out is dropped.
                    if running.remove(&i).is_some() {
                        let r = match r {
                            Ok(r) => r,
                            Err(_) => Err(CollectError::new(ErrorCode::Panic, "collect panicked")),
                        };
                        finish(&mut slots, i, r);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let now_i = Instant::now();
                    let late: Vec<usize> = running.iter().filter(|(_, (d, _))| *d <= now_i).map(|(i, _)| *i).collect();
                    for i in late {
                        if let Some((deadline_i, ctx)) = running.remove(&i) {
                            ctx.interrupt_all();
                            let code = if deadline_i >= run_deadline { ErrorCode::RunCap } else { ErrorCode::Timeout };
                            let msg = if code == ErrorCode::RunCap { "the run hit its time limit" } else { "the collector timed out" };
                            finish(&mut slots, i, Err(CollectError::new(code, msg)));
                        }
                    }
                }
            }
        }
        // Collectors never started before the run cap.
        for i in pending {
            finish(&mut slots, i, Err(CollectError::new(ErrorCode::RunCap, "the run hit its time limit")));
        }
        slots
            .into_iter()
            .map(|s| s.unwrap_or(Slot::Done(Err(CollectError::new(ErrorCode::Internal, "no result")), (self.env.now)())))
            .collect()
    }
}
