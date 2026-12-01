//! The deploy pipeline and the App supervisor (§7.2–7.3, §6.3; S7).
//!
//! A deploy: verify the Seed → start it on a fresh port → health gate →
//! **switch** (the daemon-local route override; never a control-plane
//! write) → the old instance drains and stays **warm** through the
//! **watch window** → when the window passes, the warm one stops.
//!
//! During the window a crash or failing health checks **auto-roll back**
//! to the warm instance. After it, a crash restarts the live Seed with K2
//! backoff (at once, 5 s, 30 s, 2 min, 10 min, 30 min) and the crash-loop
//! breaker (6 restarts in an hour → `crashlooping`, the App's agent told).
//! A deploy that isn't live after `stall_secs` (or that a daemon restart
//! interrupted) is `stalled` and the App's agent is told (litmus L3).
//!
//! One background tick thread drives the watch, health and restarts. Every
//! step writes `deployments` and the hash-chained `deploy_audit`. The
//! leak-aware rollback (memory slope) joins in stage R (S18).
//!
//! Update continuity (prd-app-runtime-update-continuity-v1 S1, 0.46.4):
//! - **Boot order (R40):** every App's front listener opens first; the
//!   engine wait, adopt and restart scheduling then run on the
//!   `apps-supervisor` thread when an engine is installed (boot and routes
//!   never block on it).
//! - **Adopt before any start (D12/A3/R33):** see `engine_gate`.
//! - **K2's faults aren't crashes (A4/R6):** a restart that fails with a
//!   K2-side code (`codes::is_k2_side`) never feeds the backoff or the
//!   breaker; the App waits (`waiting_engine`), retried every 60 s and at
//!   once on an engine change (R43).
//! - **Desired state at boot (R35):** `running`, `restarting`,
//!   `waiting_engine`, and `failed`/`crashlooping` whose every recent
//!   failure was K2's (or came within 10 min before boot) start again.
//! - **Loud (R44):** every failed attempt writes an ERROR line with its next
//!   try; the owner hears once per failure run (`runtime_notes`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::deploy::backoff::{Backoff, Decision};
use k2_core::deploy::engine::{AppSpec, Isolation, Liveness, RunHandle, RuntimeEngine, SeedRef};
use k2_core::deploy::health::{self, ProbeAs};
use k2_core::deploy::manifest::Manifest;
use k2_core::deploy::store::{self, AppRow, DeploymentRow, NewDeployment};
use k2_core::deploy::{self, audit, codes, Timings};
use serde_json::json;

use super::process_engine::ProcessEngine;
use super::router;
use super::runtime_notes::{self as notes, Attempt, Next};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::product_name;

/// Health failures in a row that count as "unhealthy" (watch and after).
const FAILS_TO_UNHEALTHY: u32 = 3;
/// An unwalled instance re-adopted after a daemon restart is probed every
/// second for this long (smoke r6: not once a minute). Failing it is a
/// relaunch, never a crash.
const ADOPT_CHECK_SECS: u64 = 15;
/// Why a restart the daemon's own restart caused is not a crash.
const WHY_DAEMON_RESTARTED: &str = concat!("the ", product_name!(), " daemon restarted");
const WHY_STALE_SINK: &str = concat!("relaunch: its log pipe went with the old ", product_name!(), " daemon");
const WHY_ADOPT_UNHEALTHY: &str = concat!("relaunch: it didn't answer its health check after the ", product_name!(), " daemon restarted");
/// A restart that waits on K2's App engine (A4): not a crash.
const WHY_WAITING_ENGINE: &str = concat!("waiting for ", product_name!(), "'s App engine");
/// R43: the engine changed, so a pending restart runs now.
const WHY_ENGINE_CHANGED: &str = "the App engine changed";
/// S2: a paused re-host's new instance failed; the old Seed starts again.
const WHY_PAUSED_REHOST_FAILED: &str = "the re-host's new instance failed after a pause";
/// R35: a failure this close before boot happened while the box went down.
const SHUTDOWN_GRACE_SECS: i64 = 600;
/// Deployments of an App kept for rollback targets and the sweep.
pub const KEEP_DEPLOYMENTS: usize = 10;

#[derive(Debug, Clone)]
pub struct Instance {
    pub handle: RunHandle,
    pub seed: String,
    pub health_path: String,
    pub probe_as: ProbeAs,
    /// The check is a TCP accept (K5: an old `--cmd` service on the open
    /// path).
    pub probe_tcp: bool,
    pub drain_secs: u64,
    /// `host.clientIp` (0.46.3; default on): the router's client-IP rewrite.
    pub client_ip: bool,
}

#[derive(Debug, Clone)]
struct Watch {
    deployment_id: String,
    until: Instant,
}

#[derive(Debug, Default)]
struct AppRt {
    live: Option<Instance>,
    warm: Option<Instance>,
    watch: Option<Watch>,
    backoff: Backoff,
    busy: bool,
    next_restart_at: Option<i64>,
    live_fails: u32,
    last_probe: Option<Instant>,
    /// Why the pending restart happens (`None`: a crash restart).
    restart_why: Option<&'static str>,
    /// A re-adopted unwalled instance is being checked (every second)
    /// until this deadline.
    adopt_check: Option<Instant>,
    /// Start a fresh instance of the live Seed now (not a crash).
    relaunch: Option<&'static str>,
    /// The next instance to go live replaces the live one outright (no
    /// warm copy, no rollback to it).
    retire_on_live: bool,
    /// S2 (Rosson Q4 + Q16, `pause`): the next pipeline stops the running
    /// instance before it starts the new one (it can't run two copies).
    stop_first: bool,
    /// The running pipeline stopped the old instance first: if it fails,
    /// the live Seed is restarted (the App must not stay down).
    stopped_first: bool,
    /// The deployment whose pipeline thread is running (set once its row
    /// exists, cleared after `busy`): [`wait_done`] returns only once it
    /// is gone, so a caller's next verb never meets this one's lock.
    in_flight: Option<String>,
    /// It waits for K2's App engine (`waiting_engine`, A4): the engine
    /// watch polls `version` while any App does.
    waiting_engine: bool,
}

fn state() -> &'static Mutex<HashMap<String, AppRt>> {
    static S: OnceLock<Mutex<HashMap<String, AppRt>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_rt<R>(app_id: &str, f: impl FnOnce(&mut AppRt) -> R) -> R {
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    f(s.entry(app_id.to_string()).or_default())
}

/// Test-only: an App id may run on a test engine; the background tick and
/// the process's own boot leave such Apps to the test that drives them.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use k2_core::deploy::engine::RuntimeEngine;

    fn engines() -> &'static Mutex<HashMap<String, &'static dyn RuntimeEngine>> {
        static E: OnceLock<Mutex<HashMap<String, &'static dyn RuntimeEngine>>> = OnceLock::new();
        E.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn install(app_id: &str, e: &'static dyn RuntimeEngine) {
        engines().lock().unwrap_or_else(|e| e.into_inner()).insert(app_id.to_string(), e);
    }

    pub fn engine(app_id: &str) -> Option<&'static dyn RuntimeEngine> {
        engines().lock().unwrap_or_else(|e| e.into_inner()).get(app_id).copied()
    }

    /// Runs once inside `begin`, after its first read of the Seed and before
    /// the lock hold that inserts the deployment: where a sweep could get in.
    type SeedReadHook = Box<dyn FnOnce() + Send>;

    fn seed_read_hooks() -> &'static Mutex<HashMap<String, SeedReadHook>> {
        static H: OnceLock<Mutex<HashMap<String, SeedReadHook>>> = OnceLock::new();
        H.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn on_seed_read(app_id: &str, f: impl FnOnce() + Send + 'static) {
        seed_read_hooks().lock().unwrap_or_else(|e| e.into_inner()).insert(app_id.to_string(), Box::new(f));
    }

    pub fn run_seed_read(app_id: &str) {
        let hook = seed_read_hooks().lock().unwrap_or_else(|e| e.into_inner()).remove(app_id);
        if let Some(f) = hook {
            f();
        }
    }

    /// A test-engine App's port, still bound from [`super::free_port`] until
    /// the test engine's start takes it. Released in between, another test
    /// in this binary binding port 0 could be handed the same port first
    /// (`Address already in use` at start: daemon shuffle seed 5, soak
    /// 2026-10-26).
    fn held() -> &'static Mutex<HashMap<u16, std::net::TcpListener>> {
        static H: OnceLock<Mutex<HashMap<u16, std::net::TcpListener>>> = OnceLock::new();
        H.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn hold_port(port: u16, l: std::net::TcpListener) {
        held().lock().unwrap_or_else(|e| e.into_inner()).insert(port, l);
    }

    /// The listener [`super::free_port`] kept for `port`, if it kept one.
    pub fn take_held_port(port: u16) -> Option<std::net::TcpListener> {
        held().lock().unwrap_or_else(|e| e.into_inner()).remove(&port)
    }
}

/// Is `app_id` this tick's (or boot's) business? `only` = a test driving
/// its own Apps; `None` = the process's own loop (which, in test builds,
/// leaves test-engine Apps alone).
fn in_scope(app_id: &str, only: Option<&[String]>) -> bool {
    match only {
        Some(ids) => ids.iter().any(|i| i == app_id),
        None => test_engine(app_id).is_none(),
    }
}

/// The test engine an App runs on (test builds only).
#[cfg(test)]
fn test_engine(app_id: &str) -> Option<&'static dyn RuntimeEngine> {
    test_hooks::engine(app_id)
}

#[cfg(not(test))]
fn test_engine(_app_id: &str) -> Option<&'static dyn RuntimeEngine> {
    None
}

/// The process engine (stage 1; the default isolation).
pub fn engine() -> &'static dyn RuntimeEngine {
    static E: ProcessEngine = ProcessEngine;
    &E
}

/// The engine for an isolation (`None`: no engine on this box gives it;
/// the deploy refuses instead of falling back, AR24). The unwalled process
/// engine only when the owner opted into it (`deploy::process_engine_enabled`,
/// 0.46.3): the default-on Apps switch never runs App code unwalled.
pub fn engine_for(iso: Isolation) -> Option<&'static dyn RuntimeEngine> {
    match iso {
        Isolation::Process if deploy::process_engine_enabled() => Some(engine()),
        Isolation::Container if cfg!(target_os = "linux") => Some(super::guarded::engine()),
        _ => None,
    }
}

/// The engine for an App: its isolation, and for `process` its path —
/// the open path's `process` exception (owner-approved, a sandboxed
/// system unit as `k2appx`) is not stage 1's unwalled process engine.
pub fn engine_for_app(app: &AppRow) -> Option<&'static dyn RuntimeEngine> {
    if let Some(e) = test_engine(&app.app_id) {
        return Some(e);
    }
    if app.is_process_exception() {
        return cfg!(target_os = "linux").then(|| super::process_exception::engine() as &'static dyn RuntimeEngine);
    }
    if app.path == "open" {
        // S13: the open path's relaxed container. `open` + `process`
        // without the owner's exception has no engine (AR24: never run an
        // App behind a different wall than asked).
        return match Isolation::parse(&app.isolation) {
            Some(Isolation::Container) if cfg!(target_os = "linux") => Some(super::open::engine()),
            _ => None,
        };
    }
    engine_for(Isolation::parse(&app.isolation).unwrap_or(Isolation::Process))
}

/// Would this App run on the unwalled stage-1 process engine (guarded path,
/// isolation `process`, not the owner's process exception)? A static App
/// never does: it runs no App code (0.46.7, TA-5).
pub fn runs_unwalled(app: &AppRow) -> bool {
    !app.is_process_exception()
        && app.path != "open"
        && Isolation::parse(&app.isolation).unwrap_or(Isolation::Process) == Isolation::Process
        && !is_static_app(app)
}

/// Is the App's live Seed a static one (`host.mode: "static"`, 0.46.7)?
pub fn is_static_app(app: &AppRow) -> bool {
    app.live_seed.as_deref().is_some_and(|s| db(|c| Ok(super::static_engine::seed_is_static(c, s))).unwrap_or(false))
}

/// The wall `k2 app inspect` / `status` show for an App: a static App's is
/// `none (static: no App code)`, never a weaker wall (TA-5); others show
/// their stored isolation.
pub fn isolation_shown(app: &AppRow) -> String {
    if is_static_app(app) {
        super::static_engine::ISOLATION_NOTE.to_string()
    } else {
        app.isolation.clone()
    }
}

/// The state line an unwalled App gets when the process engine is off.
const UNWALLED_STOPPED: &str = "stopped: the unwalled process engine is off on this box (deploy it guarded: --engine guarded)";

/// The process engine is off: stop every App instance it runs (live and
/// warm) and mark those Apps stopped with the reason. No-op while it's on
/// or before the supervisor started. Returns the Apps it stopped.
pub fn stop_unwalled_if_off(actor: &str) -> Vec<String> {
    if deploy::process_engine_enabled() {
        return Vec::new();
    }
    let unwalled = |i: &Option<Instance>| i.as_ref().is_some_and(|i| is_process_engine(&i.handle));
    let ids: Vec<String> = state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, rt)| unwalled(&rt.live) || unwalled(&rt.warm))
        .map(|(id, _)| id.clone())
        .collect();
    let mut stopped = Vec::new();
    for id in ids {
        let Ok(Some(app)) = db(|c| store::get_app(c, &id)) else { continue };
        match stop_app(&app, actor) {
            Ok(()) => {
                let _ = db(|c| store::set_state(c, &id, store::STATE_STOPPED, Some(UNWALLED_STOPPED)));
                super::state_events::app_changed(&id);
                audit(&id, "process_engine_off", actor, json!({ "stopped": true }));
                stopped.push(id);
            }
            Err(f) => k2_core::log_debug!("[apps] {id}: stopping it (process engine off): {}", f.message),
        }
    }
    stopped
}

/// [`stop_unwalled_if_off`] on its own thread (a settings write).
pub fn spawn_stop_unwalled_if_off(actor: &'static str) {
    if deploy::process_engine_enabled() {
        return;
    }
    let _ = std::thread::Builder::new().name("apps-unwalled-stop".into()).spawn(move || {
        let _ = stop_unwalled_if_off(actor);
    });
}

fn is_process_engine(h: &RunHandle) -> bool {
    !super::static_engine::owns(h)
        && !super::open::owns(h)
        && !super::guarded::owns(h)
        && !super::process_exception::owns(h)
        && test_engine(&h.app_id).is_none()
}

/// The engine that runs an instance (by its handle). A static instance is
/// the static engine's whatever else the App is set to (TA-5).
pub fn engine_of(h: &RunHandle) -> &'static dyn RuntimeEngine {
    if super::static_engine::owns(h) {
        return super::static_engine::engine();
    }
    if let Some(e) = test_engine(&h.app_id) {
        return e;
    }
    if super::open::owns(h) {
        super::open::engine()
    } else if super::guarded::owns(h) {
        super::guarded::engine()
    } else if super::process_exception::owns(h) {
        super::process_exception::engine()
    } else {
        engine()
    }
}

/// The App front listeners and their splices run on the supervisor's own
/// small runtime, so they never depend on (or die with) a caller's runtime.
fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("apps-front")
            .enable_all()
            .build()
            .map_err(|e| k2_core::log_debug!("[apps] front runtime: {e}"))
            .ok()
    })
    .as_ref()
}

pub fn timings() -> Timings {
    Timings::from_env()
}

fn now() -> i64 {
    deploy::now()
}

/// A refusal the routes turn into JSON.
#[derive(Debug, Clone)]
pub struct Fail {
    pub code: &'static str,
    pub status: u16,
    pub message: String,
}

fn fail(code: &'static str, status: u16, message: impl Into<String>) -> Fail {
    Fail { code, status, message: message.into() }
}

fn db<R>(f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<R>) -> Result<R, Fail> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    f(&conn).map_err(|e| fail("db_error", 500, e.to_string()))
}

fn audit(app_id: &str, event: &str, actor: &str, payload: serde_json::Value) {
    let h = k2_core::db::shared();
    let conn = h.lock();
    if let Err(e) = audit::append(&conn, audit::SUBJECT_APP, app_id, event, actor, None, &payload) {
        k2_core::log_debug!("[apps] audit {app_id} {event}: {e}");
    }
}

// ── start-up ─────────────────────────────────────────────────────────

/// Start the supervisor once per process: mark interrupted deploys
/// stalled, open front listeners (R40: first, so the door exists), re-adopt
/// running instances, schedule restarts, start the tick. Called at daemon
/// boot and lazily by the routes (a test daemon).
///
/// With an App engine installed, the engine wait, adopt and restart
/// scheduling run on the `apps-supervisor` thread (R40/A16): boot and the
/// routes never block on an engine that doesn't answer (R33 waits as long
/// as it takes). Without one nothing can be waited on: boot adopts in line,
/// as before. The unwalled process engine's adopt is always in line (it is
/// local and its children table must be filled before any route runs).
pub fn ensure_started() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    deploy::seed::clean_tmp();
    mark_interrupted();
    let booted_at = now();
    // TA-4 (0.46.7): static Apps need no engine, so they are served again
    // first, before any front takes connections and before the engine is
    // waited on: their routes are set when their doors open, and they
    // never answer 503 after a restart or a hand-off.
    let statics = serve_static_at_boot(booted_at, None);
    // R40: fronts first on a plain boot (the door exists while the engine
    // is waited on). After a hand-off the predecessor's sockets (R19)
    // already queue every connection, so they open once the routes are set
    // (`plan_boot`): a queued request waits a moment instead of meeting 503.
    // A static App's route is already set, so its front opens now.
    if !crate::handoff::booted_from_handoff() {
        open_fronts();
    } else {
        open_fronts_of(&statics);
    }
    let unwalled_ok = deploy::process_engine_enabled();
    let local = engine().adopt().unwrap_or_default();
    if !super::guarded::engine_installed() {
        boot_with(&LiveBoot { start: Instant::now() }, unwalled_ok, local, booted_at, None);
        // S2: the re-host wave (it waits for the heal and the predecessor).
        super::rehost::spawn();
        let _ = std::thread::Builder::new().name("apps-supervisor".into()).spawn(tick_loop);
        return;
    }
    let _ = std::thread::Builder::new().name("apps-supervisor".into()).spawn(move || {
        boot_with(&LiveBoot { start: Instant::now() }, unwalled_ok, local, booted_at, None);
        // S2: the re-host wave (it waits for the heal and the predecessor).
        super::rehost::spawn();
        tick_loop();
    });
}

fn tick_loop() {
    loop {
        std::thread::sleep(Duration::from_millis(250));
        if deploy::enabled() {
            tick();
        }
    }
}

/// R40: every App's front listener, before anything waits on the engine.
/// (S3/R36 seam: after a hand-off this must keep each stored port and
/// retry the bind while the predecessor drains, never fall back to a
/// random one; `ensure_front` is where that rule goes.)
fn open_fronts() {
    for app in db(|c| store::list_apps(c, None)).unwrap_or_default() {
        if in_scope(&app.app_id, None) {
            let _ = ensure_front(&app);
        }
    }
}

/// The front listeners of these Apps only (a hand-off's static Apps).
fn open_fronts_of(ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    for app in db(|c| store::list_apps(c, None)).unwrap_or_default() {
        if ids.contains(&app.app_id) {
            let _ = ensure_front(&app);
        }
    }
}

/// TA-4 (0.46.7): serve every live static App the owner wants running
/// (R35's rule, [`wants_running`]) again now, in line: no engine is
/// involved, so this never waits. Each keeps its live deployment (the same
/// Seed, served again, like an adopted survivor) and gets this daemon's
/// fingerprint, so the re-host wave doesn't move it again. One that can't
/// be served is left to [`plan_boot`], which restarts it through the
/// pipeline (its failure recorded there). Returns the Apps served.
pub(crate) fn serve_static_at_boot(booted_at: i64, only: Option<&[String]>) -> Vec<String> {
    let apps: Vec<AppRow> = db(|c| store::list_apps(c, None)).unwrap_or_default().into_iter().filter(|a| in_scope(&a.app_id, only)).collect();
    let mut served = Vec::new();
    for app in apps {
        let (Some(seed), Some(dep)) = (app.live_seed.clone(), app.live_deployment.clone()) else { continue };
        if !wants_running(&app, booted_at) || with_rt(&app.app_id, |rt| rt.live.is_some() || rt.busy) {
            continue;
        }
        match seed_manifest(&seed) {
            Ok(m) if m.is_static() => {}
            _ => continue,
        }
        let started = free_port(false).map_err(|f| f.message).and_then(|port| {
            let seed_ref = SeedRef { hash: seed.clone(), path: deploy::seed::seed_path(&seed) };
            let s = super::static_engine::served_for(&seed_ref, &app.service_id).map_err(|e| e.to_string())?;
            super::static_engine::serve(&app.app_id, &dep, port, s).map_err(|e| e.to_string())
        });
        let h = match started {
            Ok(h) => h,
            Err(e) => {
                notes::error(&format!("{}: serving the static App at boot: {e} (a restart through the deploy pipeline follows)", app.app_id));
                continue;
            }
        };
        let inst = instance_for(h.clone(), &seed);
        router::switch_with(&app.app_id, h.port, inst.client_ip);
        with_rt(&app.app_id, |rt| rt.live = Some(inst));
        let fp = fingerprint(&h);
        let _ = db(|c| store::set_runtime_json(c, &dep, &serde_json::to_string(&fp).unwrap_or_default()));
        if app.state != store::STATE_RUNNING {
            let _ = db(|c| store::set_state(c, &app.app_id, store::STATE_RUNNING, None));
            super::state_events::app_changed(&app.app_id);
        }
        audit(&app.app_id, "static_served", "system", json!({ "deployment": dep, "port": h.port }));
        served.push(app.app_id.clone());
    }
    served
}

/// Deploys a restart interrupted: stalled, and the agent hears (L3).
fn mark_interrupted() {
    if let Ok(rows) = db(store::unfinished_deployments) {
        for d in rows.into_iter().filter(|d| in_scope(&d.app_id, None)) {
            let _ = db(|c| store::set_result(c, &d.id, store::RESULT_STALLED, Some(concat!("the ", product_name!(), " daemon restarted during this deploy"))));
            // A13: a re-host is K2's own move; `rehost.rs` owns its notices
            // (a handover's re-key: `handover.rs`).
            if !store::is_k2_move(&d.kind) {
                stall_alert(&d, concat!("the ", product_name!(), " daemon restarted during it"));
            }
        }
    }
}

/// What boot needs beyond the DB: the engine adopt wait (`WaitOps`) and
/// the protocol check after it answered (R34). Tests pass a fake.
pub(crate) trait BootEnv: super::engine_gate::WaitOps {
    fn check_protocol(&self);
}

/// The live engines.
struct LiveBoot {
    start: Instant,
}

impl super::engine_gate::WaitOps for LiveBoot {
    fn adopt(&self) -> Result<Vec<RunHandle>, String> {
        let Some(g) = engine_for(Isolation::Container) else { return Ok(Vec::new()) };
        // The guarded engine lists every container: any error is retried
        // (no answer = no start, A3).
        let mut v = g.adopt().map_err(|e| format!("{}: {}", e.code, e.message))?;
        // The process exception reads its units one by one: only K2's own
        // engine faults are retried; an App-specific answer is logged and
        // the rest adopts.
        match super::process_exception::engine().adopt() {
            Ok(mut p) => v.append(&mut p),
            Err(e) if codes::is_k2_side(e.code) => return Err(format!("{}: {}", e.code, e.message)),
            Err(e) => k2_core::log_debug!("[apps] process exception adopt: {}", e.message),
        }
        Ok(v)
    }
    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
    fn not_answering(&self, waited: Duration, last_error: &str) {
        super::engine_gate::report_not_answering(waited, last_error);
    }
}

impl BootEnv for LiveBoot {
    fn check_protocol(&self) {
        if super::guarded::engine_installed() {
            super::engine_gate::observe(&super::guarded::engine_version());
        }
    }
}

/// Boot after the fronts: wait for the engine to answer adopt (R33), check
/// its protocol (R34), then claim survivors and schedule restarts (R35).
/// `local` = the unwalled process engine's own adopt. `only`: a test's Apps.
fn boot_with<E: BootEnv>(env: &E, unwalled_ok: bool, local: Vec<RunHandle>, booted_at: i64, only: Option<&[String]>) {
    let (mut adopted, unwalled_orphans) = if unwalled_ok { (local, Vec::new()) } else { (Vec::new(), local) };
    adopted.extend(super::engine_gate::wait_adopt(env));
    env.check_protocol();
    plan_boot(adopted, unwalled_orphans, unwalled_ok, booted_at, only);
}

fn plan_boot(adopted: Vec<RunHandle>, unwalled_orphans: Vec<RunHandle>, unwalled_ok: bool, booted_at: i64, only: Option<&[String]>) {
    let t = timings();
    let apps: Vec<AppRow> = db(|c| store::list_apps(c, None)).unwrap_or_default().into_iter().filter(|a| in_scope(&a.app_id, only)).collect();
    // Instances this process already runs (a deploy that went live while
    // the engine wait ran) are never orphans and never restarted again.
    let mut claimed: std::collections::BTreeSet<String> = state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .flat_map(|rt| {
            [rt.live.as_ref().map(|i| i.handle.deployment_id.clone()), rt.warm.as_ref().map(|i| i.handle.deployment_id.clone()), rt.in_flight.clone()]
        })
        .flatten()
        .collect();
    for app in &apps {
        if with_rt(&app.app_id, |rt| rt.live.is_some() || rt.busy) {
            continue;
        }
        let live = app
            .live_deployment
            .as_deref()
            .and_then(|d| adopted.iter().find(|h| h.app_id == app.app_id && h.deployment_id == d));
        if let (Some(h), Some(seed)) = (live, app.live_seed.as_deref()) {
            let inst = instance_for(h.clone(), seed);
            router::switch_with(&app.app_id, h.port, inst.client_ip);
            claimed.insert(h.deployment_id.clone());
            // Smoke r6: an unwalled instance outlives a restart (KillMode=
            // process). If its logs went through a pipe to the old daemon it
            // is relaunched now; otherwise it is checked every second for a
            // while. Walled engines adopt as before.
            let unwalled = is_process_engine(h);
            let stale = unwalled && super::process_engine::needs_relaunch(&h.deployment_id);
            with_rt(&app.app_id, |rt| {
                rt.live = Some(inst);
                if stale {
                    rt.relaunch = Some(WHY_STALE_SINK);
                } else if unwalled {
                    rt.adopt_check = Some(Instant::now() + Duration::from_secs(ADOPT_CHECK_SECS));
                }
            });
            // An adopted survivor is running whatever the row said.
            if app.state != store::STATE_RUNNING {
                let _ = db(|c| store::set_state(c, &app.app_id, store::STATE_RUNNING, None));
                super::state_events::app_changed(&app.app_id);
            }
            audit(&app.app_id, "adopted", "system", json!({ "deployment": h.deployment_id, "port": h.port, "relaunch": stale }));
        } else if !unwalled_ok && runs_unwalled(app) && app.state != store::STATE_STOPPED {
            let _ = db(|c| store::set_state(c, &app.app_id, store::STATE_STOPPED, Some(UNWALLED_STOPPED)));
            super::state_events::app_changed(&app.app_id);
            audit(&app.app_id, "process_engine_off", "system", json!({ "stopped": true }));
        } else if app.live_seed.is_some() && wants_running(app, booted_at) {
            // The owner wants it running (R35) and no instance survived:
            // start it now, as the daemon's restart, not a crash.
            with_rt(&app.app_id, |rt| {
                rt.next_restart_at = Some(now());
                rt.restart_why = Some(WHY_DAEMON_RESTARTED);
            });
            audit(&app.app_id, "boot_restart", "system", json!({ "state": app.state }));
        }
    }
    // Every front after the routes are set: after a hand-off the inherited
    // sockets (R19) queue connections until here, so nobody meets a 503
    // while the survivors are adopted.
    for app in &apps {
        let _ = ensure_front(app);
    }
    // Orphans (warm instances from before the restart, uninstalled Apps,
    // and everything on the process engine while it is off).
    let orphans: Vec<RunHandle> = adopted
        .into_iter()
        .filter(|h| !claimed.contains(&h.deployment_id) && in_scope(&h.app_id, only))
        .chain(unwalled_orphans)
        .collect();
    for h in orphans {
        let grace = Duration::from_secs(t.stop_grace_secs);
        let _ = std::thread::Builder::new().name("app-orphan-stop".into()).spawn(move || {
            let _ = engine_of(&h).stop(&h, grace);
        });
    }
}

/// R35: does the owner want this App running after a boot? `running`,
/// `restarting` and `waiting_engine` do. `failed` and `crashlooping` do
/// when every failure in the breaker window was K2's own, or came while the
/// box went down (within 10 min before boot). Stopped, suspended, parked
/// and App-caused crash loops stay down.
pub(crate) fn wants_running(app: &AppRow, booted_at: i64) -> bool {
    if boot_restarts(&app.state) {
        return true;
    }
    if app.state != store::STATE_FAILED && app.state != store::STATE_CRASHLOOPING {
        return false;
    }
    let since = booted_at - k2_core::deploy::backoff::BREAKER_WINDOW_SECS;
    let rows = db(|c| store::bad_endings_since(c, &app.app_id, since)).unwrap_or_default();
    !rows.is_empty() && rows.iter().all(|d| k2_side_row(d) || d.finished_at.unwrap_or(d.started_at) >= booted_at - SHUTDOWN_GRACE_SECS)
}

/// A deployment that failed for K2's own reason: its stored code (0221),
/// or for rows from before 0221 the engine refusal texts K2 wrote then.
fn k2_side_row(d: &DeploymentRow) -> bool {
    if let Some(c) = d.error_code.as_deref() {
        return codes::is_k2_side(c);
    }
    let e = d.error.as_deref().unwrap_or("");
    e.contains("the App engine isn't answering at")
        || e.contains("the App engine speaks protocol")
        || e.contains("the App engine is another version")
        || e.starts_with("engine_caller_refused:")
        || e.starts_with("helper_needed:")
}

/// Open (or re-open) an App's front listener and keep the DB in step.
///
/// R36 (update continuity, 0.46.4): after a hand-off whose predecessor
/// still holds the stored front port (an older daemon that can't pass it
/// over, R19), the port is never moved: a background retry re-binds it
/// every 250 ms until the predecessor lets go, and the DB keeps the stored
/// port (Meet, Caddy names and local users keep working through the
/// predecessor meanwhile). Only once the predecessor is gone and the port
/// is still taken does it fall back to a free one, as on any other boot.
pub fn ensure_front(app: &AppRow) -> Result<u16, Fail> {
    let h = runtime().ok_or_else(|| fail(codes::ENGINE_UNAVAILABLE, 503, "the App front runtime couldn't start"))?.handle();
    let want = app.front_port.and_then(|p| u16::try_from(p).ok()).unwrap_or(0);
    let keep = crate::handoff::booted_from_handoff() && crate::handoff::predecessor_alive();
    let port = match router::ensure_front(h, &app.app_id, want, !keep) {
        Ok(p) => p,
        Err(e) if e.starts_with(router::FRONT_PORT_HELD) => {
            retry_front_while_predecessor_drains(app.clone());
            return Err(fail(codes::ENGINE_UNAVAILABLE, 503, e));
        }
        Err(e) => return Err(fail(codes::ENGINE_UNAVAILABLE, 503, e)),
    };
    record_front(app, want, port)?;
    Ok(port)
}

/// R36: one retry thread per App while the predecessor drains.
fn retry_front_while_predecessor_drains(app: AppRow) {
    static RETRYING: OnceLock<Mutex<std::collections::BTreeSet<String>>> = OnceLock::new();
    let set = RETRYING.get_or_init(|| Mutex::new(std::collections::BTreeSet::new()));
    if !set.lock().unwrap_or_else(|e| e.into_inner()).insert(app.app_id.clone()) {
        return;
    }
    let _ = std::thread::Builder::new().name("apps-front-rebind".into()).spawn(move || {
        let want = app.front_port.and_then(|p| u16::try_from(p).ok()).unwrap_or(0);
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let Some(rt) = runtime() else { break };
            let alive = crate::handoff::predecessor_alive();
            match router::ensure_front(rt.handle(), &app.app_id, want, !alive) {
                Ok(port) => {
                    if let Err(e) = record_front(&app, want, port) {
                        k2_core::log_debug!("[apps] {}: front port {port}: {}", app.app_id, e.message);
                    }
                    k2_core::log_debug!("[apps] {}: front port {port} re-bound after the hand-off", app.app_id);
                    break;
                }
                Err(e) if !alive && !e.starts_with(router::FRONT_PORT_HELD) => {
                    notes::error(&format!("{}: front port {want} after the hand-off: {e}", app.app_id));
                    break;
                }
                Err(_) => {}
            }
        }
        set.lock().unwrap_or_else(|e| e.into_inner()).remove(&app.app_id);
    });
}

/// Keep the DB in step with the port the front listens on.
fn record_front(app: &AppRow, want: u16, port: u16) -> Result<(), Fail> {
    if want != port {
        db(|c| {
            c.execute("UPDATE apps SET front_port = ?2 WHERE app_id = ?1", rusqlite::params![app.app_id, port as i64])?;
            c.execute("UPDATE published_services SET port = ?2 WHERE id = ?1", rusqlite::params![app.service_id, port as i64])
        })?;
        if want != 0 {
            k2_core::log_debug!("[apps] {}: front port {want} was taken; now {port} (repoint the URL)", app.app_id);
        }
    }
    Ok(())
}

/// The App states a daemon boot restarts when no instance survived.
pub(crate) fn boot_restarts(state: &str) -> bool {
    state == store::STATE_RUNNING || state == STATE_RESTARTING || state == store::STATE_WAITING_ENGINE
}

/// `crashed` waits on a restart in this state.
const STATE_RESTARTING: &str = "restarting";

fn instance_for(h: RunHandle, seed: &str) -> Instance {
    let m = seed_manifest(seed).ok();
    Instance {
        handle: h,
        seed: seed.to_string(),
        health_path: m.as_ref().map(|m| m.health_path()).unwrap_or_else(|| "/".into()),
        probe_as: if m.as_ref().is_some_and(|m| m.wants_test_guest_probe()) { ProbeAs::TestGuest } else { ProbeAs::Anonymous },
        probe_tcp: m.as_ref().is_some_and(|m| m.tcp_health()),
        drain_secs: m.as_ref().and_then(|m| m.host.drain_secs).unwrap_or(timings().drain_secs),
        client_ip: m.as_ref().map(|m| m.wants_client_ip()).unwrap_or(true),
    }
}

fn seed_manifest(hash: &str) -> Result<Manifest, Fail> {
    let row = db(|c| store::get_seed(c, hash))?.ok_or_else(|| fail(codes::SEED_NOT_FOUND, 404, format!("no Seed {hash}")))?;
    serde_json::from_value(row.manifest).map_err(|e| fail(codes::SEED_INVALID, 409, format!("stored manifest: {e}")))
}

// ── status ───────────────────────────────────────────────────────────

/// The live instance's port and seed (inspect).
pub fn live_instance(app_id: &str) -> Option<Instance> {
    state().lock().unwrap_or_else(|e| e.into_inner()).get(app_id).and_then(|rt| rt.live.clone())
}

/// `{live, warm, watchUntil, busy, restartAt, recentRestarts}` for inspect.
pub fn runtime_json(app_id: &str) -> serde_json::Value {
    let s = state().lock().unwrap_or_else(|e| e.into_inner());
    let Some(rt) = s.get(app_id) else { return json!({ "live": null, "warm": null, "busy": false }) };
    let inst = |i: &Option<Instance>| {
        i.as_ref().map(|i| json!({ "deployment": i.handle.deployment_id, "seed": i.seed, "port": i.handle.port, "pid": i.handle.pid }))
    };
    json!({
        "live": inst(&rt.live),
        "warm": inst(&rt.warm),
        "watchUntilSecs": rt.watch.as_ref().map(|w| w.until.saturating_duration_since(Instant::now()).as_secs()),
        "busy": rt.busy,
        "restartAt": rt.next_restart_at,
        "recentRestarts": rt.backoff.recent_restarts(),
        // A static instance is K2's file server, not a wall (TA-5).
        "engine": rt.live.as_ref().map(|i| if super::static_engine::owns(&i.handle) { "static" } else { engine_of(&i.handle).isolation().as_str() }),
        "engineCaps": rt.live.as_ref().map(|i| engine_of(&i.handle).caps()),
    })
}

/// The Published drawer's status for an App's service row.
pub fn service_status(service_id: &str) -> Option<&'static str> {
    let app = db(|c| store::get_app_by_service(c, service_id)).ok().flatten()?;
    if router::live(&app.app_id).is_some() {
        return Some("running");
    }
    Some(match app.state.as_str() {
        store::STATE_CRASHLOOPING => "crashlooping",
        store::STATE_FAILED => "exited",
        "restarting" | store::STATE_WAITING_ENGINE => "starting",
        _ => "stopped",
    })
}

// ── the pipeline ─────────────────────────────────────────────────────

/// Start a deploy (or rollback/start/restart) of `seed` and return its
/// deployment id at once; the pipeline runs on its own thread.
pub fn begin(app: &AppRow, seed: &str, kind: &str, actor: &str, reason: Option<&str>) -> Result<String, Fail> {
    if !with_rt(&app.app_id, |rt| {
        if rt.busy {
            false
        } else {
            rt.busy = true;
            true
        }
    }) {
        return Err(fail(codes::DEPLOY_IN_PROGRESS, 409, format!("{} has a deploy in progress; wait for it ({CLI_NAME} app history {})", app.app_id, app.app_id)));
    }
    let release = || with_rt(&app.app_id, |rt| rt.busy = false);
    let seed_row = match db(|c| store::get_seed(c, seed)) {
        Ok(Some(s)) => s,
        Ok(None) => {
            release();
            return Err(fail(codes::SEED_NOT_FOUND, 404, format!("no Seed {seed}")));
        }
        Err(e) => {
            release();
            return Err(e);
        }
    };
    // 0.46.3: a deploy checks the Seed's requires.sew / requires.voice
    // against this box's Sew, and (0.46.4, PA5) requires.postgres against
    // the App's database (rollbacks and restarts don't: they keep or
    // put back what ran).
    if kind == store::KIND_DEPLOY || kind == store::KIND_REHOST {
        let req = serde_json::from_value::<Manifest>(seed_row.manifest.clone()).ok().and_then(|m| m.requires);
        if let Err(r) = super::requires::check_live(&app.app_id, req.as_ref()) {
            release();
            return Err(fail(r.code, r.status, r.msg));
        }
    }
    let commit = seed_row.source_ref.clone().unwrap_or_else(|| seed_row.hash.clone());
    #[cfg(test)]
    test_hooks::run_seed_read(&app.app_id);
    // 0.46.8: one lock hold, the one the sweep's detach checks under. Either
    // the Seed went since the read above (refused here), or this pending row
    // keeps it for as long as the deploy runs. Starting a deploy counts as a
    // use, so a Seed that fails keeps its grace from now.
    let dep = match db(|c| {
        if store::get_seed(c, seed)?.is_none() {
            return Ok(None);
        }
        store::touch_seed(c, seed, now())?;
        store::insert_deployment(
            c,
            &NewDeployment {
                app_id: &app.app_id,
                kind,
                from_seed: app.live_seed.as_deref(),
                to_seed: Some(seed),
                commit_ref: Some(&commit),
                actor,
                reason,
            },
        )
        .map(Some)
    }) {
        Ok(Some(d)) => d,
        Ok(None) => {
            release();
            return Err(fail(codes::SEED_NOT_FOUND, 404, format!("no Seed {seed}")));
        }
        Err(e) => {
            release();
            return Err(e);
        }
    };
    audit(&app.app_id, kind, actor, json!({ "deployment": dep, "from": app.live_seed, "to": seed, "commit": commit, "reason": reason }));
    with_rt(&app.app_id, |rt| rt.in_flight = Some(dep.clone()));
    let app_id = app.app_id.clone();
    let seed = seed.to_string();
    let dep2 = dep.clone();
    let kind = kind.to_string();
    let spawned = std::thread::Builder::new().name(format!("app-deploy-{app_id}")).spawn(move || {
        pipeline(&app_id, &dep2, &seed, &kind);
        let stopped_first = with_rt(&app_id, |rt| std::mem::take(&mut rt.stopped_first));
        with_rt(&app_id, |rt| {
            rt.busy = false;
            // A relaunch that never went live leaves the live one in place.
            rt.retire_on_live = false;
        });
        if stopped_first {
            restart_after_stopped_first(&app_id, &dep2, &seed);
        }
        if kind == store::KIND_RESTART {
            restart_outcome(&app_id, &dep2);
        }
        // Last: the deploy's lock is gone before a waiter hears "done".
        with_rt(&app_id, |rt| {
            if rt.in_flight.as_deref() == Some(dep2.as_str()) {
                rt.in_flight = None;
            }
        });
    });
    if spawned.is_err() {
        with_rt(&app.app_id, |rt| rt.in_flight = None);
        release();
        let _ = db(|c| store::set_result(c, &dep, store::RESULT_FAILED, Some("could not start the deploy thread")));
        return Err(fail(codes::ENGINE_UNAVAILABLE, 503, "could not start the deploy thread"));
    }
    Ok(dep)
}

/// How a running (or starting) instance ended.
#[derive(Debug, Clone, Copy, Default)]
struct Exit {
    exited: bool,
    code: Option<i32>,
    signal: Option<i32>,
    /// The App's own command was started (its output may say why it
    /// failed): the App's state then points at `k2 app logs`.
    ran: bool,
}

impl Exit {
    /// Read before the instance is stopped (the signal is only known while
    /// the engine still holds the child).
    fn of(h: &RunHandle) -> Exit {
        match engine_of(h).liveness(h) {
            Liveness::Exited(code) => Exit { exited: true, code, signal: super::process_engine::exit_signal(&h.deployment_id), ran: true },
            _ => Exit { ran: true, ..Exit::default() },
        }
    }
}

fn pipeline_fail(app_id: &str, dep: &str, code: &str, msg: &str) {
    pipeline_fail_exit(app_id, dep, code, msg, Exit::default());
}

fn pipeline_fail_exit(app_id: &str, dep: &str, code: &str, msg: &str, exit: Exit) {
    // A4: the code is stored structurally (`error` keeps `<code>: <msg>`).
    let _ = db(|c| store::set_failed(c, dep, code, msg));
    audit(app_id, "failed", "system", json!({ "deployment": dep, "code": code, "error": msg }));
    let no_live = with_rt(app_id, |rt| rt.live.is_none());
    if no_live {
        // The App ran: its state says how it ended and where its output is.
        let reason = if exit.ran {
            super::early_exit::state_reason(app_id, dep, msg, super::early_exit::exit_text(exit.exited, exit.code, exit.signal).as_deref())
        } else {
            msg.to_string()
        };
        let _ = db(|c| store::set_state(c, app_id, store::STATE_FAILED, Some(&reason)));
        super::state_events::app_changed(app_id);
    }
    // The failure history, and the App's agent hears (0.46.3). A crash
    // restart's own failure is a crash: `restart_outcome` records it.
    if code == codes::APP_NOT_FOUND {
        return;
    }
    if let Ok(Some(d)) = db(|c| store::get_deployment(c, dep)) {
        // A system restart's line, next try and notice are
        // `restart_outcome`'s (it decides the next try).
        if d.kind == store::KIND_RESTART && d.actor == "system" {
            return;
        }
        // R44: every failed attempt writes a line.
        notes::failed_attempt(&Attempt {
            app_id,
            kind: &d.kind,
            deployment: dep,
            code,
            message: msg,
            system_restart: false,
            next: Next::NotScheduled,
        });
        // A13: a failed re-host wakes nobody; `rehost.rs` counts it for the
        // breaker and owns the owner/agent notes (R17). A handover's re-key
        // likewise (`handover.rs` watches it).
        if store::is_k2_move(&d.kind) {
            return;
        }
        super::failures::deploy_failed(&super::failures::DeployFail {
            app_id,
            deployment: dep,
            deploy_kind: &d.kind,
            actor: &d.actor,
            code,
            reason: msg,
            exit_code: exit.code,
            signal: exit.signal,
        });
    }
}

fn spec_for(app: &AppRow, m: &Manifest, dep: &str) -> AppSpec {
    let dir = deploy::app_dir(&app.app_id);
    let cfg = db(|c| k2_core::app_grace::config::load(c, &app.app_id)).unwrap_or_default();
    let open = app.path == "open";
    AppSpec {
        app_id: app.app_id.clone(),
        service_id: app.service_id.clone(),
        workspace_id: app.owner_workspace.clone(),
        deployment_id: dep.to_string(),
        isolation: Isolation::parse(&app.isolation).unwrap_or(Isolation::Process),
        argv: m.host.start.clone(),
        env: m.env.clone().into_iter().collect(),
        memory_limit_bytes: app.memory_limit_bytes,
        drain_secs: m.host.drain_secs.unwrap_or(timings().drain_secs),
        io_max_json: app.io_max_json.clone(),
        devices: app.devices(),
        // Read from the bindings at every start; labels the App took over
        // from its workspace's legacy services count too (0.46.3).
        public_origins: super::origins::with_taken_labels(super::origins::for_service(&app.service_id, &app.app_id), &super::labels::taken(&app.app_id)),
        data_dir: dir.join("data"),
        cache_dir: dir.join("cache"),
        home_dir: dir.join("home"),
        log_path: deploy::deployment_log_path(&app.app_id, dep),
        wall: k2_core::deploy::engine::WallSpec {
            open,
            // The relaxed container's own port and extra ports are open-path
            // features: a guarded App never gets them, whatever is stored.
            app_port: if open { cfg.app_port } else { None },
            extra_ports: if open { cfg.tcp_ports() } else { Vec::new() },
            tasks: cfg.resources.tasks,
            cpu_weight: cfg.resources.cpu_weight,
        },
    }
}

/// A free loopback port for a new instance, never in K2's reserved App
/// range (38600-38999: gateway links and the proxy; box prep also keeps it
/// out of the ephemeral range). `hold` (unit tests, a test-engine App
/// only): the port stays bound for the test engine's start
/// ([`test_hooks::take_held_port`]).
fn free_port(hold: bool) -> Result<u16, Fail> {
    for _ in 0..32 {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| fail(codes::ENGINE_UNAVAILABLE, 503, format!("no free port: {e}")))?;
        let p = l.local_addr().map_err(|e| fail(codes::ENGINE_UNAVAILABLE, 503, e.to_string()))?.port();
        if k2_root_proto::engine::app_port_ok(p) {
            #[cfg(test)]
            if hold {
                test_hooks::hold_port(p, l);
            }
            #[cfg(not(test))]
            let _ = hold;
            return Ok(p);
        }
    }
    Err(fail(codes::ENGINE_UNAVAILABLE, 503, concat!("no free port outside ", product_name!(), "'s reserved range")))
}

fn pipeline(app_id: &str, dep: &str, seed: &str, kind: &str) {
    let t = timings();
    let app = match db(|c| store::get_app(c, app_id)) {
        Ok(Some(a)) => a,
        _ => return pipeline_fail(app_id, dep, codes::APP_NOT_FOUND, "the App was removed"),
    };
    if let Err(e) = deploy::seed::verify(seed) {
        return pipeline_fail(app_id, dep, e.code, &e.message);
    }
    let m = match seed_manifest(seed) {
        Ok(m) => m,
        Err(e) => return pipeline_fail(app_id, dep, e.code, &e.message),
    };
    // 0.46.7 (TC-1/TC-2, TA-1): `static` deploys on the runtime.
    let static_mode = m.is_static();
    if !static_mode && !matches!(m.host.mode.as_str(), "cmd" | "next") {
        return pipeline_fail(app_id, dep, codes::MANIFEST_INVALID, &format!("host.mode \"{}\": use static, cmd or next", m.host.mode));
    }
    let probe_as = if m.wants_test_guest_probe() { ProbeAs::TestGuest } else { ProbeAs::Anonymous };
    let headers = match health::probe_headers(app_id, probe_as) {
        Ok(h) => h,
        Err((code, msg)) => return pipeline_fail(app_id, dep, code, &msg),
    };
    // TA-5: a static Seed takes the static engine by its mode, **before**
    // the isolation check: no App code runs, so there is no wall to
    // weaken (never `engine_unavailable`, never a fallback). Every other
    // Seed gets the engine of the App's isolation, or none (AR24).
    let eng: &'static dyn RuntimeEngine = if static_mode {
        super::static_engine::engine()
    } else {
        let wanted = Isolation::parse(&app.isolation).unwrap_or(Isolation::Process);
        let Some(eng) = engine_for_app(&app) else {
            if runs_unwalled(&app) {
                return pipeline_fail(app_id, dep, codes::ENGINE_UNAVAILABLE, &format!("{app_id}: {}", deploy::PROCESS_ENGINE_OFF_HINT));
            }
            return pipeline_fail(
                app_id,
                dep,
                codes::ENGINE_UNAVAILABLE,
                &format!(
                    "no engine on this box gives path={} isolation={} (the guarded engine and the process exception run on Linux boxes)",
                    app.path,
                    wanted.as_str()
                ),
            );
        };
        if let Err(e) = k2_core::deploy::engine::require_isolation(eng, wanted) {
            return pipeline_fail(app_id, dep, e.code, &e.message);
        }
        eng
    };
    // K-M3: the App's seal key exists and is granted before the engine
    // reads the vault grants (every start: deploy, restart, rollback). A
    // static App reads no vault grants.
    if !static_mode && test_engine(&app.app_id).is_none() {
        super::seal::ensure_for_start(&app.app_id, &app.service_id);
    }
    let spec = spec_for(&app, &m, dep);
    let seed_ref = SeedRef { hash: seed.to_string(), path: deploy::seed::seed_path(seed) };
    let prepared = match eng.prepare(&seed_ref, &spec) {
        Ok(p) => p,
        Err(e) => return pipeline_fail(app_id, dep, e.code, &e.message),
    };
    let port = match free_port(!static_mode && test_engine(app_id).is_some()) {
        Ok(p) => p,
        Err(e) => return pipeline_fail(app_id, dep, e.code, &e.message),
    };
    // An open-path App's extra ports sit on host loopback under their own
    // numbers: two instances can't hold them at once, so the running one
    // stops before the new one starts (no zero-downtime switch for an App
    // with extra ports; its front port answers 503 in between).
    //
    // S2 (Rosson Q4 + Q16): a re-host of an App that can't run two copies
    // (no room for both, `handover`) with "pause briefly and update" does
    // the same: a short pause, then the new instance.
    // A static instance holds no extra ports and two copies always fit.
    let pause = with_rt(app_id, |rt| std::mem::take(&mut rt.stop_first)) && !static_mode;
    if (!spec.wall.extra_ports.is_empty() && !static_mode) || pause {
        let (live, warm) = with_rt(app_id, |rt| {
            rt.watch = None;
            let had = rt.live.is_some();
            // A failed start after this must bring the live Seed back.
            rt.stopped_first = had && store::is_k2_move(kind);
            (rt.live.take(), rt.warm.take())
        });
        for inst in [live, warm].into_iter().flatten() {
            let grace = Duration::from_secs(inst.drain_secs.min(t.stop_grace_secs.max(1)));
            if let Err(e) = engine_of(&inst.handle).stop(&inst.handle, grace) {
                k2_core::log_debug!("[apps] {app_id}: stopping {} before a restart with extra ports: {}", inst.handle.deployment_id, e.message);
            }
        }
    }
    let h = match eng.start(&spec, &prepared, port) {
        Ok(h) => h,
        // A4: K2's own engine faults never ran the App.
        Err(e) if codes::is_k2_side(e.code) => return pipeline_fail(app_id, dep, e.code, &e.message),
        Err(e) => return pipeline_fail_exit(app_id, dep, e.code, &e.message, Exit { ran: true, ..Exit::default() }),
    };
    let _ = db(|c| store::set_started(c, dep, port, h.pid.map(i64::from)));
    let path = m.health_path();
    let gate = Duration::from_secs(m.host.health.as_ref().and_then(|h| h.timeout_secs).unwrap_or(t.deploy_timeout_secs));
    let tcp = m.tcp_health();
    let healthy = health::wait_healthy_as(
        tcp,
        port,
        &path,
        &headers,
        Duration::from_millis(t.probe_every_ms),
        Duration::from_millis(t.probe_timeout_ms),
        gate,
        || !matches!(eng.liveness(&h), Liveness::Exited(_)),
    );
    if let Err(g) = healthy {
        let exit = Exit::of(&h);
        let _ = eng.stop(&h, Duration::from_secs(2));
        return pipeline_fail_exit(app_id, dep, g.code, &g.message, exit);
    }
    // R32: readiness once after the gate, logged, never a gate (Sew D/E).
    if let Some(rp) = m.ready_path() {
        let answer = health::probe_as(false, port, &rp, &headers, Duration::from_millis(t.probe_timeout_ms));
        let ready = answer.healthy();
        let v = json!({ "path": rp, "ready": ready, "at": now(), "answer": format!("{answer:?}") });
        let _ = db(|c| store::set_ready_json(c, dep, &v.to_string()));
        k2_core::log_debug!("[apps] {app_id} {dep}: readiness {rp}: {}", if ready { "ready" } else { "not ready (logged only)" });
    }
    let inst = Instance {
        handle: h,
        seed: seed.to_string(),
        health_path: path,
        probe_as,
        probe_tcp: tcp,
        drain_secs: m.host.drain_secs.unwrap_or(t.drain_secs),
        client_ip: m.wants_client_ip(),
    };
    with_rt(app_id, |rt| rt.stopped_first = false);
    go_live(&app, dep, inst, kind, &t);
}

/// The switch: route new connections to `inst`, drain the old one, keep it
/// warm for the watch window.
fn go_live(app: &AppRow, dep: &str, inst: Instance, kind: &str, t: &Timings) {
    // R10 (A8): the fingerprint, from the `version` prepare checked.
    let fp = fingerprint(&inst.handle);
    let _ = db(|c| store::set_runtime_json(c, dep, &serde_json::to_string(&fp).unwrap_or_default()));
    let (_, prev_be) = router::switch_with(&app.app_id, inst.handle.port, inst.client_ip);
    // App phone pairing (V6): a deploy may turn the client-IP front off
    // (no link files) or change the App's labels: rebuild its snapshot.
    crate::app_pairing::refresh_links(&app.service_id);
    let watch_secs = t.watch_secs;
    let (older_warm, prev_live, replace) = with_rt(&app.app_id, |rt| {
        let older = rt.warm.take();
        let prev = rt.live.take();
        let replace = std::mem::take(&mut rt.retire_on_live);
        rt.live = Some(inst.clone());
        // A relaunch replaces the instance outright: nothing to roll back to.
        rt.warm = if replace { None } else { prev.clone() };
        rt.watch = Some(Watch { deployment_id: dep.to_string(), until: Instant::now() + Duration::from_secs(watch_secs) });
        rt.next_restart_at = None;
        rt.restart_why = None;
        rt.adopt_check = None;
        rt.live_fails = 0;
        rt.last_probe = None;
        rt.waiting_engine = false;
        (older, prev, replace)
    });
    // R44: the failure run (if any) is over.
    notes::went_live(&app.app_id);
    let _ = db(|c| {
        store::set_went_live(c, dep, now() + watch_secs as i64)?;
        store::set_live(c, &app.app_id, Some(&inst.seed), Some(dep))?;
        store::set_state(c, &app.app_id, store::STATE_RUNNING, None)?;
        store::touch_seed(c, &inst.seed, now())
    });
    audit(
        &app.app_id,
        "live",
        "system",
        json!({ "deployment": dep, "kind": kind, "seed": inst.seed, "port": inst.handle.port, "warm": prev_live.as_ref().map(|p| p.handle.deployment_id.clone()) }),
    );
    super::surfaces::emit_deployed(&app.app_id, kind);
    // TC-16: the live Seed's host.checks, once, recorded on this deployment
    // (never a gate; a failure wakes the App's agent). Its own thread.
    super::checks::after_switch(app, &inst.seed, dep, inst.handle.port);
    // Old connections drain in the background; the old instance stays up
    // (a relaunch stops it once they have drained).
    let drain = prev_live.as_ref().map(|p| p.drain_secs).unwrap_or(t.drain_secs);
    let replaced = if replace { prev_live.clone() } else { None };
    if prev_be.is_some() || replaced.is_some() {
        let grace = Duration::from_secs(t.stop_grace_secs);
        let app_id = app.app_id.clone();
        let _ = std::thread::Builder::new().name("app-drain".into()).spawn(move || {
            if let Some(be) = prev_be {
                router::drain_blocking(&be, Duration::from_secs(drain));
            }
            if let Some(old) = replaced {
                let _ = engine_of(&old.handle).stop(&old.handle, grace);
                let _ = db(|c| store::set_result(c, &old.handle.deployment_id, store::RESULT_SUPERSEDED, None));
                audit(&app_id, "stopped", "system", json!({ "deployment": old.handle.deployment_id, "result": store::RESULT_SUPERSEDED, "relaunch": true }));
            }
        });
    }
    // A deploy inside the watch window replaces the older warm one.
    if let Some(old) = older_warm {
        retire(&app.app_id, old, store::RESULT_SUPERSEDED, t);
    }
}

/// Stop an instance in the background and record its deployment's result.
/// It stops only once the connections that reached it before it left the
/// route have drained (a rollback retires the instance it just switched
/// away from: stopping it at once dropped a request in flight).
fn retire(app_id: &str, inst: Instance, result: &'static str, t: &Timings) {
    let grace = Duration::from_secs(t.stop_grace_secs);
    let app_id = app_id.to_string();
    let _ = std::thread::Builder::new().name("app-retire".into()).spawn(move || {
        router::drain_port_blocking(&app_id, inst.handle.port, Duration::from_secs(inst.drain_secs));
        let _ = engine_of(&inst.handle).stop(&inst.handle, grace);
        let _ = db(|c| store::set_result(c, &inst.handle.deployment_id, result, None));
        audit(&app_id, "stopped", "system", json!({ "deployment": inst.handle.deployment_id, "result": result }));
    });
}

// ── the tick ─────────────────────────────────────────────────────────

fn probe(inst: &Instance, t: &Timings) -> bool {
    let headers = match health::probe_headers(&inst.handle.app_id, inst.probe_as) {
        Ok(h) => h,
        Err(_) => return false,
    };
    health::probe_as(inst.probe_tcp, inst.handle.port, &inst.health_path, &headers, Duration::from_millis(t.probe_timeout_ms)).healthy()
}

/// The engine-change generation the process's own tick has acted on.
static TICK_SEEN: AtomicU64 = AtomicU64::new(0);

fn tick() {
    // R18 (update continuity): a daemon that handed off only drains; the
    // successor owns the Apps now, so this one never acts on them.
    if k2_core::handoff_state::draining() {
        return;
    }
    tick_with(&TICK_SEEN, None);
}

/// One tick over the Apps in scope. `seen`: the last engine-change
/// generation acted on (R43); `only`: a test's Apps.
fn tick_with(seen: &AtomicU64, only: Option<&[String]>) {
    let t = timings();
    if only.is_none() {
        engine_watch();
    }
    let gen = super::engine_gate::generation();
    if seen.swap(gen, Ordering::SeqCst) != gen {
        let why = super::engine_gate::snapshot().last_change.unwrap_or_else(|| "the App engine changed".into());
        kick_pending(&why, only);
        if only.is_none() {
            // S2: an engine change can make Apps due (or ready to move).
            super::rehost::wake();
        }
    }
    let apps: Vec<String> =
        state().lock().unwrap_or_else(|e| e.into_inner()).keys().filter(|a| in_scope(a, only)).cloned().collect();
    for app_id in apps {
        tick_app(&app_id, &t);
    }
    if only.is_none() {
        stall_check(&t);
    }
}

/// While an App waits on the engine (or the engine was last seen
/// mismatched or silent), poll its `version` every [`WATCH_EVERY`]: a
/// protocol that starts matching kicks every pending restart (R43), a new
/// mismatch is reported (R34). Quiet otherwise (each request is an engine
/// journal line).
///
/// [`WATCH_EVERY`]: super::engine_gate::WATCH_EVERY
fn engine_watch() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !super::guarded::engine_installed() {
        return;
    }
    let g = super::engine_gate::snapshot();
    let waiting = state().lock().unwrap_or_else(|e| e.into_inner()).values().any(|rt| rt.waiting_engine);
    if !(waiting || g.matching == Some(false) || g.not_answering) {
        return;
    }
    // Fast while an App waits on it; once a minute while only the engine
    // itself is off (each request is an engine journal line).
    let every = if waiting { super::engine_gate::WATCH_EVERY } else { Duration::from_secs(60) };
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|l| l.elapsed() < every) {
            return;
        }
        *last = Some(Instant::now());
    }
    super::engine_gate::observe(&super::guarded::engine_version());
}

/// R43: the engine changed. Every App with a pending K2-side restart
/// (`waiting_engine`, `restarting`, or `failed` whose last attempt failed
/// K2-side) restarts now with its backoff reset. Owner-stopped, suspended,
/// parked and live Apps are untouched.
fn kick_pending(why: &str, only: Option<&[String]>) {
    let apps = db(|c| store::list_apps(c, None)).unwrap_or_default();
    let mut kicked = Vec::new();
    for app in apps.iter().filter(|a| in_scope(&a.app_id, only) && a.live_seed.is_some()) {
        let eligible = match app.state.as_str() {
            store::STATE_WAITING_ENGINE | STATE_RESTARTING => true,
            store::STATE_FAILED => db(|c| store::last_deployment(c, &app.app_id)).ok().flatten().is_some_and(|d| k2_side_row(&d)),
            _ => false,
        };
        if !eligible {
            continue;
        }
        let did = with_rt(&app.app_id, |rt| {
            if rt.live.is_some() || rt.busy {
                return false;
            }
            rt.backoff.reset();
            rt.next_restart_at = Some(now());
            rt.restart_why = Some(WHY_ENGINE_CHANGED);
            true
        });
        if did {
            audit(&app.app_id, "engine_kick", "system", json!({ "why": why, "state": app.state }));
            kicked.push(app.app_id.clone());
        }
    }
    if !kicked.is_empty() {
        k2_core::log_debug!("[apps] {why}: restarting now: {}", kicked.join(", "));
    }
}

fn tick_app(app_id: &str, t: &Timings) {
    let (busy, live, watch, warm, restart_at, last_probe) = with_rt(app_id, |rt| {
        (rt.busy, rt.live.clone(), rt.watch.clone(), rt.warm.clone(), rt.next_restart_at, rt.last_probe)
    });
    if busy {
        return;
    }
    let Some(live) = live else {
        if restart_at.is_some_and(|at| now() >= at) {
            let why = with_rt(app_id, |rt| {
                rt.next_restart_at = None;
                rt.restart_why.take()
            });
            if let Ok(Some(app)) = db(|c| store::get_app(c, app_id)) {
                if let Some(seed) = app.live_seed.clone() {
                    let reason = why.map(|w| format!("restart: {w}")).unwrap_or_else(|| "restart after a crash".to_string());
                    if let Err(e) = begin(&app, &seed, store::KIND_RESTART, "system", Some(&reason)) {
                        k2_core::log_debug!("[apps] {app_id}: restart failed to begin: {}", e.message);
                    }
                }
            }
        }
        return;
    };
    let exit = Exit::of(&live.handle);
    let exited = exit.exited;
    // A relaunch the boot asked for (an adopted instance whose logs went
    // through a pipe to the old daemon), or one the adopt check decided.
    if !exited {
        if let Some(why) = with_rt(app_id, |rt| rt.relaunch.take()) {
            return relaunch(app_id, &live, why);
        }
        if let Some(until) = with_rt(app_id, |rt| rt.adopt_check) {
            if last_probe.is_none_or(|p| p.elapsed() >= Duration::from_secs(1)) {
                let ok = probe(&live, t);
                let fails = with_rt(app_id, |rt| {
                    rt.last_probe = Some(Instant::now());
                    if ok {
                        rt.adopt_check = None;
                        rt.live_fails = 0;
                    } else {
                        rt.live_fails += 1;
                    }
                    rt.live_fails
                });
                if !ok && (fails >= FAILS_TO_UNHEALTHY || Instant::now() >= until) {
                    with_rt(app_id, |rt| {
                        rt.adopt_check = None;
                        rt.live_fails = 0;
                    });
                    return relaunch(app_id, &live, WHY_ADOPT_UNHEALTHY);
                }
            }
            return;
        }
    }
    // Health: every second in the watch window, every live_probe_secs after.
    let every = if watch.is_some() { Duration::from_secs(1) } else { Duration::from_secs(t.live_probe_secs.max(1)) };
    let due = t.live_probe_secs > 0 || watch.is_some();
    let mut unhealthy = false;
    if !exited && due && last_probe.is_none_or(|p| p.elapsed() >= every) {
        let ok = probe(&live, t);
        unhealthy = with_rt(app_id, |rt| {
            rt.last_probe = Some(Instant::now());
            if ok {
                rt.live_fails = 0;
                rt.backoff.on_healthy(now());
                false
            } else {
                rt.live_fails += 1;
                rt.live_fails >= FAILS_TO_UNHEALTHY
            }
        });
    }
    if exited || unhealthy {
        let why = if exited { "exited" } else { "failed its health checks" };
        if let Some(w) = watch {
            if let Some(prev) = warm.filter(|p| !matches!(engine_of(&p.handle).liveness(&p.handle), Liveness::Exited(_))) {
                return auto_rollback(app_id, &w, live, prev, why, exit, t);
            }
        }
        return crashed(app_id, live, why, exit, t);
    }
    if let Some(w) = watch {
        if Instant::now() >= w.until {
            let prev = with_rt(app_id, |rt| {
                rt.watch = None;
                rt.warm.take()
            });
            audit(app_id, "watch_passed", "system", json!({ "deployment": w.deployment_id }));
            if let Some(p) = prev {
                retire(app_id, p, store::RESULT_SUPERSEDED, t);
            }
        }
    }
}

/// Start a fresh instance of the live Seed beside `live` (still routed until
/// the new one passes its gate, then stopped). The daemon's restart, not
/// the App's crash: no backoff, no crash record, no agent woken. A fresh
/// instance that fails its gate leaves `live` as it is (the normal health
/// checks then decide).
fn relaunch(app_id: &str, live: &Instance, why: &'static str) {
    let Ok(Some(app)) = db(|c| store::get_app(c, app_id)) else { return };
    with_rt(app_id, |rt| rt.retire_on_live = true);
    if let Err(e) = begin(&app, &live.seed, store::KIND_RESTART, "system", Some(why)) {
        with_rt(app_id, |rt| rt.retire_on_live = false);
        k2_core::log_debug!("[apps] {app_id}: relaunch failed to begin: {}", e.message);
    } else {
        audit(app_id, "relaunch", "system", json!({ "deployment": live.handle.deployment_id, "why": why }));
    }
}

fn auto_rollback(app_id: &str, w: &Watch, bad: Instance, prev: Instance, why: &str, exit: Exit, t: &Timings) {
    let (_, bad_be) = router::switch_with(app_id, prev.handle.port, prev.client_ip);
    with_rt(app_id, |rt| {
        rt.live = Some(prev.clone());
        rt.warm = None;
        rt.watch = None;
        rt.live_fails = 0;
        rt.last_probe = None;
    });
    let msg = format!("{why} inside the watch window; rolled back to {}", &prev.seed[..12.min(prev.seed.len())]);
    let row = db(|c| {
        store::set_result(c, &w.deployment_id, store::RESULT_ROLLED_BACK, Some(&msg))?;
        let id = store::insert_deployment(
            c,
            &NewDeployment {
                app_id,
                kind: store::KIND_AUTO_ROLLBACK,
                from_seed: Some(&bad.seed),
                to_seed: Some(&prev.seed),
                commit_ref: None,
                actor: "system",
                reason: Some(&msg),
            },
        )?;
        store::set_went_live(c, &id, now())?;
        store::set_live(c, app_id, Some(&prev.seed), Some(&prev.handle.deployment_id))?;
        store::set_state(c, app_id, store::STATE_RUNNING, None)?;
        Ok(id)
    });
    audit(app_id, "auto_rollback", "system", json!({ "deployment": row.as_ref().ok(), "from": bad.seed, "to": prev.seed, "why": why }));
    // A13: an auto-rollback of a re-host wakes nobody; the wave's breaker
    // counts it and holds the App at `rehost_failed` (R17).
    let kind = db(|c| store::get_deployment(c, &w.deployment_id)).ok().flatten().map(|d| d.kind).unwrap_or_default();
    let rehost = store::is_k2_move(&kind);
    if kind == store::KIND_REHOST {
        super::rehost::on_auto_rollback(app_id, &w.deployment_id, why);
    } else if kind != store::KIND_HANDOVER {
        super::failures::rolled_back(app_id, &w.deployment_id, exit.exited, exit.code, exit.signal);
    }
    super::surfaces::emit_deployed(app_id, store::KIND_AUTO_ROLLBACK);
    if let Some(be) = bad_be {
        let d = bad.drain_secs;
        let _ = std::thread::Builder::new().name("app-drain".into()).spawn(move || {
            router::drain_blocking(&be, Duration::from_secs(d));
        });
    }
    let grace = Duration::from_secs(t.stop_grace_secs);
    let app = app_id.to_string();
    let _ = std::thread::Builder::new().name("app-rollback-stop".into()).spawn(move || {
        // Requests it was still answering finish first (an unhealthy one
        // may still answer some; an exited one has none).
        router::drain_port_blocking(&app, bad.handle.port, Duration::from_secs(bad.drain_secs));
        let _ = engine_of(&bad.handle).stop(&bad.handle, grace);
    });
    if rehost {
        return;
    }
    if let Ok(Some(app)) = db(|c| store::get_app(c, app_id)) {
        super::alerts::notify(
            &app.owner_workspace,
            &format!(
                "[k2 apps] App {app_id}: the new deploy {why} inside its watch window, so {PRODUCT_NAME} rolled it back to the previous Seed. \
                 Read why: {CLI_NAME} app errors {app_id} ; history: {CLI_NAME} app history {app_id}"
            ),
        );
    }
}

/// R10: what an instance runs on, from the `version` its `prepare` checked
/// (never a later answer; never on adopt).
fn fingerprint(h: &RunHandle) -> k2_core::deploy::rehost::Fingerprint {
    let checked = super::guarded::take_checked(&h.deployment_id);
    let arch = std::env::consts::ARCH;
    let (wall, image) = if super::static_engine::owns(h) {
        ("static", None)
    } else if super::open::owns(h) {
        ("relaxed", super::guarded::full_image_for(arch).map(|b| b.digest.to_string()))
    } else if super::guarded::owns(h) {
        ("guarded", super::guarded::base_image_for(arch).map(|b| b.digest.to_string()))
    } else if super::process_exception::owns(h) {
        ("process", None)
    } else {
        ("unwalled", None)
    };
    k2_core::deploy::rehost::Fingerprint {
        k2_version: env!("CARGO_PKG_VERSION").to_string(),
        engine_version: checked.as_ref().and_then(|v| v["version"].as_str().map(str::to_string)),
        engine_protocol: checked.as_ref().and_then(|v| v["protocol"].as_u64()),
        image_digest: image,
        wall: wall.to_string(),
    }
}

/// S2 "pause" (and extra ports): the re-host stopped the running instance
/// first and its new one never went live. The App must not stay down: its
/// live Seed starts again now (the daemon's restart, not a crash).
fn restart_after_stopped_first(app_id: &str, dep: &str, seed: &str) {
    let failed = db(|c| store::get_deployment(c, dep)).ok().flatten().is_some_and(|d| d.result != store::RESULT_LIVE);
    if !failed || with_rt(app_id, |rt| rt.live.is_some()) {
        return;
    }
    with_rt(app_id, |rt| {
        rt.next_restart_at = Some(now());
        rt.restart_why = Some(WHY_PAUSED_REHOST_FAILED);
    });
    let _ = db(|c| store::set_state(c, app_id, STATE_RESTARTING, Some("the re-host's new instance failed; the previous one starts again")));
    super::state_events::app_changed(app_id);
    audit(app_id, "rehost_restore", "system", json!({ "deployment": dep, "seed": seed }));
}

/// R10/R11: the fingerprint of an App's live deployment (`None` = none
/// written: due).
pub fn live_fingerprint(app: &AppRow) -> Option<k2_core::deploy::rehost::Fingerprint> {
    let dep = app.live_deployment.as_deref()?;
    let s = db(|c| store::runtime_json(c, dep)).ok().flatten();
    k2_core::deploy::rehost::Fingerprint::parse(s.as_deref())
}

/// S2: the next pipeline of this App stops the running one first.
pub(crate) fn set_stop_first(app_id: &str) {
    with_rt(app_id, |rt| rt.stop_first = true);
}

// ── the database switch re-host (prd-app-pg-choice-dualrun-v1 PA10–PA12) ──

/// The reason a database switch's re-host carries: `db-switch <move id>`.
/// The move id is the deployment's database epoch (PA11): any later
/// instance, a rollback by Seed included, reads the vaulted DSN of its
/// own start, so it lands on the current major.
pub const DB_SWITCH_REASON: &str = "db-switch";
/// `k2 app rollback` with no `--to` right after a database switch (PA11).
pub const DB_SWITCHED: &str = "db_switched";

pub fn db_switch_reason(epoch: &str) -> String {
    format!("{DB_SWITCH_REASON} {epoch}")
}

/// The move id when this deployment is a database switch's re-host.
pub fn db_switch_epoch(d: &DeploymentRow) -> Option<String> {
    if d.kind != store::KIND_REHOST {
        return None;
    }
    let r = d.reason.as_deref()?;
    let rest = r.strip_prefix(DB_SWITCH_REASON)?;
    if rest.is_empty() {
        return Some(String::new());
    }
    rest.strip_prefix(' ').map(str::to_string)
}

/// The App's live deployment is a database switch's re-host: its epoch.
pub fn live_db_switch(app: &AppRow) -> Option<String> {
    let dep = app.live_deployment.as_deref()?;
    db(|c| store::get_deployment(c, dep)).ok().flatten().as_ref().and_then(db_switch_epoch)
}

/// PA10/PA11: re-host the live Seed so a fresh instance reads the new
/// DSN at start, through the health gate, then the old one drains and
/// stops. Nothing stays warm (the old instance holds the closed source's
/// DSN), so it is never an auto-rollback target; an older warm instance is
/// retired too. `stop_first`: the App can't run two copies (PA10).
/// An App handover's re-key (prd-app-handoff-v1 §4.10): the live Seed on
/// a fresh instance (new App keys, a new DSN, a pass in the new room);
/// health gate, switch, drain; the old instance retires once the new one
/// is live (it holds the old keys). `stop_first`: the App can't run two
/// copies (`pause`).
pub fn begin_handover_rekey(app: &AppRow, actor: &str, handover: &str, stop_first: bool) -> Result<String, Fail> {
    let Some(seed) = app.live_seed.clone() else {
        return Err(fail(codes::SEED_NOT_FOUND, 409, format!("{} has no live Seed to re-key", app.app_id)));
    };
    with_rt(&app.app_id, |rt| {
        rt.retire_on_live = true;
        if stop_first {
            rt.stop_first = true;
        }
    });
    reset_backoff(&app.app_id);
    let r = begin(app, &seed, store::KIND_HANDOVER, actor, Some(&format!("handover {handover}: new keys")));
    if r.is_err() {
        with_rt(&app.app_id, |rt| {
            rt.retire_on_live = false;
            rt.stop_first = false;
        });
    }
    r
}

pub fn begin_db_switch(app: &AppRow, actor: &str, epoch: &str, stop_first: bool) -> Result<String, Fail> {
    let Some(seed) = app.live_seed.clone() else {
        return Err(fail(codes::SEED_NOT_FOUND, 409, format!("{} has no live Seed to re-host", app.app_id)));
    };
    with_rt(&app.app_id, |rt| {
        rt.retire_on_live = true;
        if stop_first {
            rt.stop_first = true;
        }
    });
    reset_backoff(&app.app_id);
    let r = begin(app, &seed, store::KIND_REHOST, actor, Some(&db_switch_reason(epoch)));
    if r.is_err() {
        with_rt(&app.app_id, |rt| {
            rt.retire_on_live = false;
            rt.stop_first = false;
        });
    }
    r
}

/// PA12: the kind of the deployment whose pipeline is running for this
/// App right now (`rehost`, `deploy`, …).
pub fn in_flight_kind(app_id: &str) -> Option<String> {
    let dep = with_rt(app_id, |rt| if rt.busy { rt.in_flight.clone() } else { None })?;
    db(|c| store::get_deployment(c, &dep)).ok().flatten().map(|d| d.kind)
}

/// R12: the live instance's measured memory (engine `stats`).
pub(crate) fn live_mem_current(app_id: &str) -> Option<u64> {
    let live = live_instance(app_id)?;
    engine_of(&live.handle).stats(&live.handle).ok().and_then(|s| s.mem_current)
}

/// The wave skips an App whose deploy is in flight.
pub(crate) fn is_busy(app_id: &str) -> bool {
    with_rt(app_id, |rt| rt.busy)
}

/// R11 order: connections spliced to the live backend right now.
pub(crate) fn active_connections(app_id: &str) -> usize {
    router::live(app_id).map(|b| b.active()).unwrap_or(0)
}

fn crashed(app_id: &str, inst: Instance, why: &str, exit: Exit, t: &Timings) {
    router::clear(app_id);
    let (decision, restarts) = with_rt(app_id, |rt| {
        rt.live = None;
        rt.watch = None;
        rt.live_fails = 0;
        rt.last_probe = None;
        let d = rt.backoff.on_crash(now());
        if let Decision::Restart { after_secs } = d {
            rt.next_restart_at = Some(now() + after_secs);
        }
        (d, rt.backoff.recent_restarts())
    });
    // The failure history; the first crash in the breaker window wakes the
    // App's agent, the rest fold into the crash-loop alert (0.46.3).
    super::failures::crash(&super::failures::Crash {
        app_id,
        deployment: &inst.handle.deployment_id,
        exited: exit.exited,
        exit_code: exit.code,
        signal: exit.signal,
        restart_count: restarts as u32,
        restart_in_secs: match decision {
            Decision::Restart { after_secs } => Some(after_secs),
            Decision::Breaker => None,
        },
        what: None,
    });
    let grace = Duration::from_secs(t.stop_grace_secs.min(5));
    let h = inst.handle.clone();
    let _ = std::thread::Builder::new().name("app-crash-stop".into()).spawn(move || {
        let _ = engine_of(&h).stop(&h, grace);
    });
    let _ = db(|c| store::set_result(c, &inst.handle.deployment_id, store::RESULT_EXITED, Some(why)));
    // R44: each backoff step writes the delay it chose.
    notes::error(&format!(
        "{app_id} {} {why}; {}",
        inst.handle.deployment_id,
        match decision {
            Decision::Restart { after_secs } => Next::In(after_secs).words(),
            Decision::Breaker => "crash-looping: next try not scheduled".into(),
        }
    ));
    match decision {
        Decision::Restart { after_secs } => {
            let ended = super::early_exit::exit_text(exit.exited, exit.code, exit.signal).unwrap_or_else(|| why.to_string());
            let reason = super::early_exit::state_reason(app_id, &inst.handle.deployment_id, &ended, None);
            let _ = db(|c| store::set_state(c, app_id, STATE_RESTARTING, Some(&reason)));
            super::state_events::app_changed(app_id);
            audit(app_id, "crashed", "system", json!({ "deployment": inst.handle.deployment_id, "why": why, "restartInSecs": after_secs }));
        }
        Decision::Breaker => breaker(app_id, why),
    }
}

/// A crash restart that failed its gate counts as another crash (backoff
/// and the breaker apply), so a broken Seed can't restart forever. A
/// restart that failed for K2's own reason (A4: the engine isn't answering,
/// speaks another protocol, refuses the caller; the helper is missing) is
/// never a crash: the App waits for the engine (`waiting_engine`), retried
/// every minute and at once when the engine changes (R43). Every failed
/// attempt writes its line (R44).
fn restart_outcome(app_id: &str, dep: &str) {
    let Some(d) = db(|c| store::get_deployment(c, dep)).ok().flatten() else { return };
    if d.result != store::RESULT_FAILED {
        return;
    }
    let code = d.error_code.clone().unwrap_or_else(|| codes::ENGINE_UNAVAILABLE.to_string());
    let error = d.error.clone().unwrap_or_default();
    let msg = error.strip_prefix(&format!("{code}: ")).unwrap_or(&error).to_string();
    let attempt = |system_restart: bool, next: Next| {
        notes::failed_attempt(&Attempt { app_id, kind: &d.kind, deployment: dep, code: &code, message: &msg, system_restart, next });
    };
    if with_rt(app_id, |rt| rt.live.is_some()) {
        // A relaunch beside a live instance: the live one keeps serving.
        attempt(false, Next::NotScheduled);
        return;
    }
    if k2_side_row(&d) {
        let retry = super::engine_gate::WAITING_RETRY_SECS;
        with_rt(app_id, |rt| {
            rt.next_restart_at = Some(now() + retry);
            rt.restart_why = Some(WHY_WAITING_ENGINE);
            rt.waiting_engine = true;
        });
        let why = format!("waiting for {PRODUCT_NAME}'s App engine ({code}); it starts when the engine answers");
        let _ = db(|c| store::set_state(c, app_id, store::STATE_WAITING_ENGINE, Some(&why)));
        super::state_events::app_changed(app_id);
        audit(app_id, "waiting_engine", "system", json!({ "deployment": dep, "code": code, "retryInSecs": retry }));
        attempt(true, Next::OnEngineChange { retry_secs: retry });
        return;
    }
    with_rt(app_id, |rt| rt.waiting_engine = false);
    let (decision, restarts) = with_rt(app_id, |rt| {
        let d = rt.backoff.on_crash(now());
        if let Decision::Restart { after_secs } = d {
            rt.next_restart_at = Some(now() + after_secs);
        }
        (d, rt.backoff.recent_restarts())
    });
    super::failures::crash(&super::failures::Crash {
        app_id,
        deployment: dep,
        restart_count: restarts as u32,
        restart_in_secs: match decision {
            Decision::Restart { after_secs } => Some(after_secs),
            Decision::Breaker => None,
        },
        what: Some(concat!("failed the health gate when ", product_name!(), " restarted it")),
        ..Default::default()
    });
    attempt(
        true,
        match decision {
            Decision::Restart { after_secs } => Next::In(after_secs),
            Decision::Breaker => Next::NotScheduled,
        },
    );
    match decision {
        Decision::Restart { .. } => {
            // The failed start's own reason (how it ended, its logs) when
            // the pipeline wrote one for this deployment.
            let hint = super::early_exit::logs_hint(app_id, dep);
            let failed = db(|c| store::get_app(c, app_id)).ok().flatten().and_then(|a| a.state_reason).filter(|r| r.contains(&hint));
            let why = match failed {
                Some(r) => format!("the restart failed its health gate: {r}"),
                None => super::early_exit::state_reason(app_id, dep, &format!("the restart failed its health gate: {msg}"), None),
            };
            let _ = db(|c| store::set_state(c, app_id, "restarting", Some(&why)));
            super::state_events::app_changed(app_id);
        }
        Decision::Breaker => breaker(app_id, "its restarts keep failing the health gate"),
    }
}

fn breaker(app_id: &str, why: &str) {
    let msg = format!("{why}; restarted 6 times within an hour, so {PRODUCT_NAME} stopped restarting it. Why: {CLI_NAME} app errors {app_id} --kind crash");
    let _ = db(|c| store::set_state(c, app_id, store::STATE_CRASHLOOPING, Some(&msg)));
    super::state_events::app_changed(app_id);
    audit(app_id, "crashlooping", "system", json!({ "why": why }));
    if let Ok(Some(app)) = db(|c| store::get_app(c, app_id)) {
        super::alerts::notify(
            &app.owner_workspace,
            &format!(
                "[k2 apps] App {app_id} is crash-looping ({why}) and {PRODUCT_NAME} stopped restarting it. \
                 Read why: {CLI_NAME} app errors {app_id} --kind crash ; fix and deploy, or {CLI_NAME} app start {app_id}"
            ),
        );
    }
}

fn stall_alert(d: &DeploymentRow, why: &str) {
    audit(&d.app_id, "stalled", "system", json!({ "deployment": d.id, "why": why }));
    if let Ok(Some(app)) = db(|c| store::get_app(c, &d.app_id)) {
        super::alerts::notify(
            &app.owner_workspace,
            &format!(
                "[k2 apps] App {}: deploy {} by {} (commit {}) stalled: {why}. It is not live. \
                 Check: {CLI_NAME} app history {} ; logs: {CLI_NAME} app logs {} --deployment {}",
                d.app_id,
                d.id,
                d.actor,
                d.commit_ref.as_deref().unwrap_or("-"),
                d.app_id,
                d.app_id,
                d.id
            ),
        );
    }
}

fn stall_check(t: &Timings) {
    let Ok(rows) = db(store::unfinished_deployments) else { return };
    for d in rows {
        if now() - d.started_at >= t.stall_secs as i64 {
            let _ = db(|c| store::set_result(c, &d.id, store::RESULT_STALLED, Some(&format!("not live after {}s", t.stall_secs))));
            if !store::is_k2_move(&d.kind) {
                stall_alert(&d, &format!("not live after {} minutes", t.stall_secs / 60));
            }
        }
    }
}

// ── verbs ────────────────────────────────────────────────────────────

/// The Seed a rollback goes to: `to`, else the newest earlier Seed that
/// went live.
pub fn rollback_target(app: &AppRow, to: Option<&str>) -> Result<String, Fail> {
    if let Some(t) = to {
        return match db(|c| store::find_seed(c, t))? {
            Some(row) => Ok(row.hash),
            None => Err(seed_gone_or_unknown(app, t)?),
        };
    }
    // Two: the newest that isn't the live one is one of the first two.
    let seeds = db(|c| store::went_live_seeds(c, &app.app_id, 2))?;
    let target = seeds
        .into_iter()
        .find(|s| Some(s) != app.live_seed.as_ref())
        .ok_or_else(|| fail(codes::NOTHING_TO_ROLL_BACK, 409, format!("{} has no earlier Seed that went live", app.app_id)))?;
    // The sweep keeps this one; a box swept by an older K2 may not have it.
    // Refuse rather than go further back than asked.
    if db(|c| store::get_seed(c, &target))?.is_none() {
        return Err(seed_gone_or_unknown(app, &target)?);
    }
    Ok(target)
}

fn short_seed(h: &str) -> &str {
    h.get(..12).unwrap_or(h)
}

fn day(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_else(|| "an unknown day".into())
}

/// The refusal for a rollback to a Seed that isn't stored: freed, when it
/// ran on this App (saying how to get the old code back), else plainly
/// unknown. Both name each Seed K2 is keeping that a rollback would accept,
/// never one about to be freed or across a migration.
fn seed_gone_or_unknown(app: &AppRow, token: &str) -> Result<Fail, Fail> {
    let id = &app.app_id;
    let (ran, targets) = db(|c| {
        Ok((store::freed_deployment_of_seed(c, id, token)?, store::rollback_targets(c, id, app.live_seed.as_deref(), store::SWEEP_KEEP_DEPLOYMENTS)?))
    })?;
    let usable: Vec<String> = targets.iter().filter(|t| t.usable()).map(|t| format!("{} ({})", short_seed(&t.seed), day(t.started_at))).collect();
    let reach = if !usable.is_empty() {
        format!("You can go back to {}: {CLI_NAME} app rollback {id} --to <seed>.", usable.join(", "))
    } else if targets.iter().any(|t| t.kept && t.crosses_migration) {
        format!("{id} has nothing to go back to: the Seeds {PRODUCT_NAME} keeps are across a data migration.")
    } else {
        format!("{id} has nothing older than its live Seed to go back to.")
    };
    let Some(d) = ran else {
        return Ok(fail(codes::SEED_NOT_FOUND, 404, format!("no Seed '{token}' on this server. {reach} Every one: {CLI_NAME} app history {id}")));
    };
    let seed = d.to_seed.as_deref().unwrap_or(token);
    let source = match d.commit_ref.as_deref().filter(|c| Some(*c) != d.to_seed.as_deref()) {
        Some(commit) => format!("its source (commit {})", short_seed(commit)),
        None => "its source".to_string(),
    };
    Ok(fail(
        codes::ROLLBACK_SEED_GONE,
        409,
        format!(
            "{} last ran on {id} on {} and its Seed has been freed: {PRODUCT_NAME} keeps the Seeds of an App's last {} deployments and frees \
             older ones {} days after they last ran. {reach} Every one: {CLI_NAME} app history {id}. To run it again, deploy {source}: {CLI_NAME} app deploy {id} <folder>",
            short_seed(seed),
            day(d.started_at),
            store::SWEEP_KEEP_DEPLOYMENTS,
            store::SWEEP_MAX_AGE_SECS / 86_400,
        ),
    ))
}

/// Refuse a rollback across an applied data migration (§7.3) unless the
/// newer Seed declares a down step.
pub fn check_data_revision(app: &AppRow, target: &str) -> Result<(), Fail> {
    let Some(live) = app.live_seed.as_deref() else { return Ok(()) };
    let cur = db(|c| store::get_seed(c, live))?;
    let tgt = db(|c| store::get_seed(c, target))?;
    let (Some(cur), Some(tgt)) = (cur, tgt) else { return Ok(()) };
    if store::crosses_migration(&cur, tgt.data_revision) {
        return Err(fail(
            codes::ROLLBACK_CROSSES_MIGRATION,
            409,
            format!(
                "the live Seed is at data revision {} and the target at {}; code rollback isn't data rollback. \
                 Deploy a Seed that declares dataDown, or roll the data back first",
                cur.data_revision, tgt.data_revision
            ),
        ));
    }
    Ok(())
}

/// Instant rollback to the warm instance when it holds `target`.
/// `Ok(Some(deployment))` when it switched; `Ok(None)` when there is no
/// warm instance for that Seed (the caller runs the pipeline).
pub fn rollback_to_warm(app: &AppRow, target: &str, actor: &str) -> Result<Option<String>, Fail> {
    rollback_to_warm_where(app, actor, |w| w.seed == target)
}

/// A7 (update continuity): `k2 app rollback` with no `--to` after a
/// re-host or a relaunch (the warm instance runs the live Seed): back to
/// that warm instance by its deployment id. `Ok(None)` when there is none.
pub fn rollback_to_same_seed_warm(app: &AppRow, actor: &str) -> Result<Option<String>, Fail> {
    let Some(live) = app.live_seed.clone() else { return Ok(None) };
    rollback_to_warm_where(app, actor, |w| w.seed == live)
}

/// The kind of the App's live deployment (`rehost`, `deploy`, …).
pub fn live_kind(app: &AppRow) -> Option<String> {
    let dep = app.live_deployment.as_deref()?;
    db(|c| store::get_deployment(c, dep)).ok().flatten().map(|d| d.kind)
}

fn rollback_to_warm_where(app: &AppRow, actor: &str, pick: impl Fn(&Instance) -> bool) -> Result<Option<String>, Fail> {
    let t = timings();
    let warm = with_rt(&app.app_id, |rt| {
        if rt.busy {
            return Err(fail(codes::DEPLOY_IN_PROGRESS, 409, "a deploy is in progress"));
        }
        Ok(rt.warm.clone().filter(|w| pick(w)))
    })?;
    let target = match &warm {
        Some(w) => w.seed.clone(),
        None => return Ok(None),
    };
    let target = target.as_str();
    let Some(warm) = warm else { return Ok(None) };
    if matches!(engine_of(&warm.handle).liveness(&warm.handle), Liveness::Exited(_)) || !probe(&warm, &t) {
        return Ok(None);
    }
    let (_, bad_be) = router::switch_with(&app.app_id, warm.handle.port, warm.client_ip);
    let bad = with_rt(&app.app_id, |rt| {
        let bad = rt.live.take();
        rt.live = Some(warm.clone());
        rt.warm = None;
        rt.watch = None;
        bad
    });
    let id = db(|c| {
        let id = store::insert_deployment(
            c,
            &NewDeployment {
                app_id: &app.app_id,
                kind: store::KIND_ROLLBACK,
                from_seed: app.live_seed.as_deref(),
                to_seed: Some(target),
                commit_ref: None,
                actor,
                reason: Some("rollback to the warm previous instance"),
            },
        )?;
        // 0.46.16: this row is now the ONE live row of the warm instance
        // (its port and pid; the instance's own row and any earlier rollback
        // row carrying it step aside as `superseded`). The instance keeps its
        // deployment id: the engine and `live_deployment` know it by that.
        store::carry_live(c, &app.app_id, &warm.handle.deployment_id, warm.handle.port, warm.handle.pid.map(i64::from), &id, now())?;
        if let Some(b) = &bad {
            // Left by choice: it ran fine, so no error (never in `k2 app errors`).
            store::set_result(c, &b.handle.deployment_id, store::RESULT_ROLLED_BACK, None)?;
        }
        store::set_live(c, &app.app_id, Some(target), Some(&warm.handle.deployment_id))?;
        store::set_state(c, &app.app_id, store::STATE_RUNNING, None)?;
        Ok(id)
    })?;
    audit(&app.app_id, "rollback", actor, json!({ "deployment": id, "to": target, "instant": true }));
    super::surfaces::emit_deployed(&app.app_id, store::KIND_ROLLBACK);
    if let Some(be) = bad_be {
        let d = bad.as_ref().map(|b| b.drain_secs).unwrap_or(t.drain_secs);
        let _ = std::thread::Builder::new().name("app-drain".into()).spawn(move || {
            router::drain_blocking(&be, Duration::from_secs(d));
        });
    }
    if let Some(b) = bad {
        retire(&app.app_id, b, store::RESULT_ROLLED_BACK, &t);
    }
    Ok(Some(id))
}

/// Stop every instance and the route (blocking; drains first).
pub fn stop_app(app: &AppRow, actor: &str) -> Result<(), Fail> {
    let t = timings();
    let (live, warm) = with_rt(&app.app_id, |rt| {
        if rt.busy {
            return Err(fail(codes::DEPLOY_IN_PROGRESS, 409, "a deploy is in progress; stop after it ends"));
        }
        rt.watch = None;
        rt.next_restart_at = None;
        rt.waiting_engine = false;
        Ok((rt.live.take(), rt.warm.take()))
    })?;
    if let Some(be) = router::clear(&app.app_id) {
        let d = live.as_ref().map(|l| l.drain_secs).unwrap_or(t.drain_secs);
        router::drain_blocking(&be, Duration::from_secs(d));
    }
    for inst in [live, warm].into_iter().flatten() {
        // The warm one may still be draining from its own switch.
        router::drain_port_blocking(&app.app_id, inst.handle.port, Duration::from_secs(inst.drain_secs));
        let _ = engine_of(&inst.handle).stop(&inst.handle, Duration::from_secs(t.stop_grace_secs));
        let _ = db(|c| store::set_result(c, &inst.handle.deployment_id, store::RESULT_STOPPED, None));
    }
    db(|c| store::set_state(c, &app.app_id, store::STATE_STOPPED, None))?;
    super::state_events::app_changed(&app.app_id);
    // S14: a stopped App has no gateway link and no live pass.
    let revoked = super::gateway::close(&app.app_id, Some(&app.service_id), true);
    audit(&app.app_id, "stop", actor, json!({ "passesRevoked": revoked }));
    Ok(())
}

/// Clear the crash-loop state (an owner `start` after `crashlooping`).
pub fn reset_backoff(app_id: &str) {
    with_rt(app_id, |rt| rt.backoff.reset());
    super::failures::clear_crash(app_id);
}

/// Forget an App's runtime state (uninstall; after `stop_app`).
pub fn forget(app_id: &str) {
    state().lock().unwrap_or_else(|e| e.into_inner()).remove(app_id);
    router::clear(app_id);
    router::close_front(app_id);
    super::gateway::close(app_id, None, false);
}

/// Wait (bounded) for a deployment to leave pending/starting.
pub fn wait_done(id: &str, secs: u64) -> Option<DeploymentRow> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let row = db(|c| store::get_deployment(c, id)).ok().flatten()?;
        // Done = a final result AND its pipeline thread has let go of the
        // App. The row goes live inside the pipeline, before `busy` clears:
        // a deploy (or start/stop) right after the answer used to meet a
        // false 409 deploy_in_progress (s7 flake, Linux).
        let finished = !matches!(row.result.as_str(), store::RESULT_PENDING | store::RESULT_STARTING)
            && !with_rt(&row.app_id, |rt| rt.in_flight.as_deref() == Some(id));
        if finished || Instant::now() >= end {
            return Some(row);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Shared for tests: the backend live for an App right now.
pub fn live_port(app_id: &str) -> Option<u16> {
    router::live(app_id).map(|b| b.port)
}

/// prd-app-runtime-update-continuity-v1 S1: boot, adopt, K2-side failures,
/// the engine-change kick and the loud failure lines (T25, T27, T31, T35, T36).
#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
