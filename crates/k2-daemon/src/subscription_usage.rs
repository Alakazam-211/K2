//! Subscription windows for the signed-in Claude, Codex, and Grok logins.
//!
//! The daemon probes. The cache file is `k2_home()/usage/subscriptions.json`
//! and stores windows only — never an access token, refresh token, or
//! `auth.json` body. The renderer reads `GET /cli/usage/subscriptions`
//! and asks for a probe with `POST /cli/usage/subscriptions/refresh`.
//!
//! Air-gap ([`k2_core::airgap::enabled`]) stops every probe: no
//! `api.anthropic.com` GET and no `codex` / `grok` child. Both routes then
//! answer [`airgap_doc`] (`"airgap": true` plus a row per harness whose
//! status is [`STATUS_AIRGAP`]) instead of a stale number or an error.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;

// Speed pass P5: the refresh route that answers at once, and the vendor
// calls that run in parallel, each with its own timeout.
#[path = "subscription_usage_refresh.rs"]
mod refresh_async;
pub use refresh_async::{handle_refresh_route, refresh_pending, FEATURE_REFRESH_ASYNC};
use refresh_async::with_refreshing;
#[cfg(test)]
pub(crate) use refresh_async::wait_refresh_idle;
#[path = "subscription_usage_parallel.rs"]
mod parallel;
// Antigravity limits: the person's own `agy usage --json`, behind "Show
// Antigravity limits" (research-antigravity-usage-v1 §4A).
#[path = "subscription_usage_agy.rs"]
pub mod agy;
use parallel::probe_and_write_mode;
#[cfg(test)]
use parallel::test_vendor_timeout_slot;

/// Background probe period. The first tick waits one full interval;
/// opening the menu is the cold-start probe.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(15 * 60);
const FRESH_FOR: Duration = Duration::from_secs(15);
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const ANTHROPIC_BETA: &str = "oauth-2025-04-20";
/// `expiresAt` above this is unix milliseconds. At or below, unix seconds.
const EXPIRY_UNIT_THRESHOLD: i64 = 1_000_000_000_000;
#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";

pub const STATUS_NOT_SIGNED_IN: &str = "Not signed in";
pub const STATUS_SIGN_IN_EXPIRED: &str = "Sign-in expired";
pub const STATUS_NO_WINDOW: &str = "No usage window";
/// API-key logins and tools with no limits API (Gemini).
pub const STATUS_NOT_SUPPORTED: &str = "Not supported";
/// Row status while air-gap is on. An older renderer prints it as-is.
pub const STATUS_AIRGAP: &str = "Off in air-gap mode";

const HARNESS_CLAUDE: &str = "claude";
const HARNESS_CODEX: &str = "codex";
const HARNESS_GROK: &str = "grok";
const PROBED_HARNESSES: [&str; 3] = [HARNESS_CLAUDE, HARNESS_CODEX, HARNESS_GROK];
/// The tools with a usage reading, in the order the routes list them.
pub(crate) const PROBED_NAMES: [&str; 3] = PROBED_HARNESSES;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    pub label: String,
    /// Fraction used, 0..1.
    pub used: f64,
    pub resets_at: String,
    /// Stable id: `five_hour`, `seven_day`, `seven_day_oauth_apps`,
    /// `model:<name>:<kind>`, `primary`, `secondary`, `credit`, `grok_build`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// `session` · `weekly` · `monthly` · `daily` · `other`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// Percent used, 0..100 (filled when served).
    #[serde(default)]
    pub used_percent: f64,
    /// The window's length, when the vendor says (pace mark).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_secs: Option<i64>,
    /// `resetsAt − windowSecs` (filled when served).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_start: Option<String>,
    /// `resetsAt` is past: a re-check is under way (filled when served).
    #[serde(default)]
    pub reset_passed: bool,
    /// When this window was measured (single-record path; an old row has
    /// none and reads as the row's `checkedAt`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    /// Which reading last set this window: `probe` · `live_statusline` ·
    /// `live_rollout` (single-record path; old rows read as the row's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct HarnessUsage {
    pub harness: String,
    pub plan: String,
    pub windows: Vec<UsageWindow>,
    /// When these windows were last read successfully. A failed check
    /// keeps the old time (never re-stamps old numbers as fresh); `""` =
    /// never read.
    pub checked_at: String,
    pub status: String,
    /// The last check failed: why (status code / transport, never a
    /// body). The windows are the last good reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The wallet token these numbers belong to (shared cache only; set
    /// when no switch happened during the probe).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// When the failed check ran (freshness of the 15 s cache).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempted_at: Option<String>,
    /// Why there are (no) numbers, typed (P8): `ok` · `no_window` ·
    /// `not_signed_in` · `expired` · `probe_failed` · `unsupported` ·
    /// `airgap`. Filled when served ([`derive_state`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
    /// Where the numbers came from: `probe` · `live_statusline` ·
    /// `live_rollout` (Q5).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// The daemon is backing off this check until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_probe_at: Option<String>,
    /// When the vendor last answered for this token (single-record path).
    /// A feed moves `checkedAt`; only an accepted vendor reading moves this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SubscriptionFile {
    pub harnesses: Vec<HarnessUsage>,
}

#[derive(Debug, Clone)]
enum ClaudeLogin {
    Missing,
    Token {
        access_token: String,
        expires_at: Option<i64>,
        plan: String,
    },
}

#[derive(Debug, Clone)]
enum CodexOutcome {
    NotSignedIn,
    /// Transport or timeout. Keep still-open cached windows.
    Failed,
    Ready {
        plan: String,
        windows: Vec<UsageWindow>,
    },
}

#[derive(Debug)]
enum CodexFail {
    NotSignedIn,
    Transport(String),
}

#[derive(Debug)]
struct CodexParsed {
    plan: String,
    windows: Vec<UsageWindow>,
}

#[derive(Debug, Clone)]
enum GrokOutcome {
    NotSignedIn,
    /// Transport or timeout. Keep still-open cached windows.
    Failed,
    Ready {
        plan: String,
        windows: Vec<UsageWindow>,
    },
}

#[derive(Debug)]
enum GrokFail {
    NotSignedIn,
    Transport(String),
}

#[derive(Debug)]
struct GrokParsed {
    plan: String,
    windows: Vec<UsageWindow>,
}

trait UsageIo: Send + Sync {
    fn claude_login(&self) -> ClaudeLogin;
    fn claude_get(&self, access_token: &str) -> Result<String, String>;
    fn codex(&self) -> CodexOutcome;
    fn grok(&self) -> GrokOutcome;
}

struct LiveIo;

fn probe_hits() -> &'static AtomicUsize {
    static HITS: AtomicUsize = AtomicUsize::new(0);
    &HITS
}

fn test_io_slot() -> &'static Mutex<Option<Arc<dyn UsageIo>>> {
    static SLOT: OnceLock<Mutex<Option<Arc<dyn UsageIo>>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[cfg(test)]
fn test_airgap_slot() -> &'static Mutex<Option<bool>> {
    static SLOT: OnceLock<Mutex<Option<bool>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Air-gap gate for every probe path. Tests pin it through
/// `test_airgap_slot` so a parallel test that sets `K2_AIRGAP` cannot flip it.
pub(crate) fn airgap_on() -> bool {
    #[cfg(test)]
    if let Some(on) = *test_airgap_slot().lock().unwrap_or_else(|p| p.into_inner()) {
        return on;
    }
    k2_core::airgap::enabled()
}

/// The answer to both usage routes while air-gap is on. Nothing is probed
/// and the cache is neither read nor written, so no old number shows.
pub fn airgap_doc() -> Value {
    let now = Utc::now().to_rfc3339();
    let harnesses: Vec<HarnessUsage> = PROBED_HARNESSES
        .iter()
        .map(|name| HarnessUsage {
            error: None,
            account_id: None,
            attempted_at: None,
            harness: (*name).to_string(),
            plan: String::new(),
            windows: Vec::new(),
            checked_at: now.clone(),
            status: STATUS_AIRGAP.to_string(),
            ..Default::default()
        })
        .collect();
    json!({
        "airgap": true,
        "reason": STATUS_AIRGAP,
        "harnesses": harnesses,
    })
}

fn airgap_response() -> CliResponse {
    CliResponse::ok_json(airgap_doc().to_string())
}

/// prd-daemon-activity-and-thread-working-v1 A9: the usage probes start
/// real agent CLIs, so they resolve the program through the same spawn
/// guard every PTY spawn uses. Under `K2_TEST_AGENT_SHIM_DIR` only a shim
/// runs; under a temp HOME a real `codex` / `grok` is never started.
fn guarded_program(name: &str) -> Result<String, String> {
    let search = k2_core::terminal::login_path::augmented_path(
        &k2_core::terminal::login_path::process_path(),
    );
    let guard = k2_core::terminal::agent_spawn_guard::GuardEnv::from_process();
    k2_core::terminal::agent_spawn_guard::resolve_program(name, &search, &guard)
}

fn probe_denied() -> bool {
    std::env::var_os("K2_SUBSCRIPTION_PROBE").as_deref() == Some(std::ffi::OsStr::new("deny"))
}

pub fn cache_path() -> PathBuf {
    k2_core::paths::k2_home()
        .join("usage")
        .join("subscriptions.json")
}

/// `GET /cli/usage/subscriptions`. Reads the cache (never probes inline).
/// A window past its reset is marked `resetPassed` and kicks ONE
/// background re-check (P8, B18).
pub fn handle_get() -> CliResponse {
    if airgap_on() {
        return airgap_response();
    }
    if crate::usage_store::single_record_on() {
        let doc = crate::usage_store::subscriptions_doc(Utc::now());
        for rec in doc["harnesses"].as_array().map(Vec::as_slice).unwrap_or_default() {
            if let Some(id) = rec["accountId"].as_str() {
                crate::usage_refresh::kick_if_reset_passed(id, rec);
            }
        }
        return ok_value(&with_refreshing(agy::with_agy(doc)));
    }
    let path = cache_path();
    if !path.is_file() {
        return ok_doc(&SubscriptionFile {
            harnesses: Vec::new(),
        });
    }
    let doc = match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<SubscriptionFile>(&text) {
            Ok(doc) => filter_known(doc),
            Err(_) => return CliResponse::internal_error("subscriptions cache is not valid JSON"),
        },
        Err(e) => return CliResponse::internal_error(format!("subscriptions cache: {e}")),
    };
    let doc = decorate_file(doc, Utc::now());
    if any_reset_passed(&doc) {
        kick_background_probe();
    }
    ok_doc(&doc)
}

/// `POST /cli/usage/subscriptions/refresh?wait=1` (and the callers that
/// need the new numbers before they answer).
/// A cache newer than 15 seconds is returned as-is. Otherwise the probe
/// runs here — the caller must be off the connection task (`spawn_blocking`
/// or the background loop). Concurrent callers share one probe (B19).
pub fn handle_refresh() -> CliResponse {
    if airgap_on() {
        return airgap_response();
    }
    agy::kick();
    if crate::usage_store::single_record_on() {
        crate::llm_accounts_runtime::spawn_adopt_live_logins();
        use crate::usage_refresh::{request_many, Why, PERSON_WAIT};
        request_many(&crate::usage_store::live_token_ids(), Why::Person, PERSON_WAIT);
        return ok_value(&with_refreshing(agy::with_agy(crate::usage_store::subscriptions_doc(Utc::now()))));
    }
    match refresh_shared(None) {
        Ok(doc) => ok_doc(&decorate_file(doc, Utc::now())),
        Err(e) => CliResponse::internal_error(e),
    }
}

/// The shared cache, refreshed when older than 15 s (one tool, or all).
/// Single-flight. Air-gap is the caller's check.
pub fn refresh_shared(only: Option<&str>) -> Result<SubscriptionFile, String> {
    if only.is_none() {
        if let Some(doc) = fresh_cache(Utc::now()) {
            return Ok(doc);
        }
    }
    probe_singleflight(io_for_probe(), only, Mode::Manual)
}

/// How long after boot the first probe may run (lets boot settle).
const BOOT_PROBE_DELAY: Duration = Duration::from_secs(20);

/// Headless 15-minute probe. No webview. Not the heartbeat monitor.
/// At boot it probes once when the cache is missing or older than 15
/// minutes (B18), then every 15 minutes.
pub fn spawn() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        tokio::time::sleep(BOOT_PROBE_DELAY).await;
        // Single-record path: the tick checks each token's own vendor time
        // (U9), and the file is only a view.
        if crate::usage_store::single_record_on() || cache_stale(Utc::now()) {
            let _ = tokio::task::spawn_blocking(background_tick).await;
        }
        let mut interval = tokio::time::interval(PROBE_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await;
        loop {
            interval.tick().await;
            let _ = tokio::task::spawn_blocking(background_tick).await;
        }
    })
}

/// Missing, unreadable, or a tool's row older than [`PROBE_INTERVAL`].
fn cache_stale(now: DateTime<Utc>) -> bool {
    let Ok(doc) = read_cache_file() else { return true };
    PROBED_HARNESSES.iter().any(|name| {
        let Some(h) = doc.harnesses.iter().find(|h| h.harness == *name) else { return true };
        let when = h.attempted_at.as_deref().unwrap_or(&h.checked_at);
        match DateTime::parse_from_rfc3339(when) {
            Ok(t) => now.signed_duration_since(t.with_timezone(&Utc)) > chrono::Duration::from_std(PROBE_INTERVAL).unwrap_or_default(),
            Err(_) => true,
        }
    })
}

/// One background fire: the default logins (skipping live-fresh and
/// backed-off ones), then idle wallet logins whose reading is stale.
/// Returns whether it probed. Air-gap skips it.
fn background_tick() -> bool {
    if airgap_on() {
        return false;
    }
    // Antigravity: its own file and its own "only when due" rule.
    agy::kick();
    if crate::usage_store::single_record_on() {
        crate::usage_refresh::tick();
        return true;
    }
    if let Err(e) = probe_singleflight(io_for_probe(), None, Mode::Background) {
        k2_core::log_debug!("[usage] subscription probe failed: {e}");
    }
    #[cfg(not(test))]
    crate::llm_accounts_runtime::probe_idle_stale(PROBE_INTERVAL);
    true
}

// ── Single flight (B19) ─────────────────────────────────────────────

/// Who asked: the background loop honours every back-off and skips a
/// login with a fresh live reading; a person's refresh only waits out a
/// 429 `Retry-After`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Background,
    Manual,
}

type FlightResult = (Instant, Option<String>, Result<SubscriptionFile, String>);

fn flight_gate() -> &'static Mutex<()> {
    static GATE: Mutex<()> = Mutex::new(());
    &GATE
}

fn flight_last() -> &'static Mutex<Option<FlightResult>> {
    static LAST: Mutex<Option<FlightResult>> = Mutex::new(None);
    &LAST
}

/// One live-store check for the single-record refresher: this tool's
/// probe, with no prior reading and no lock held. The caller decides who
/// the reading belongs to.
pub(crate) fn probe_live_row(name: &str) -> HarnessUsage {
    let io = io_for_probe();
    let (now, wall) = (Utc::now(), SystemTime::now());
    let mut row = match name {
        HARNESS_CLAUDE => probe_claude(io.claude_login(), |token| io.claude_get(token), None, wall, now),
        HARNESS_CODEX => probe_codex(io.codex(), None, now),
        _ => probe_grok(io.grok(), None, now),
    };
    row.source = "probe".into();
    row
}

/// One probe at a time. A caller that waited on a probe which finished
/// after it asked (covering what it wants) takes that result instead of
/// starting another.
fn probe_singleflight(io: Arc<dyn UsageIo>, only: Option<&str>, mode: Mode) -> Result<SubscriptionFile, String> {
    let asked = Instant::now();
    let _gate = flight_gate().lock().unwrap_or_else(|p| p.into_inner());
    if let Some((done, done_only, res)) = flight_last().lock().unwrap_or_else(|p| p.into_inner()).clone() {
        if done >= asked && (done_only.is_none() || done_only.as_deref() == only) {
            return res;
        }
    }
    let res = probe_and_write_mode(io, only, mode);
    *flight_last().lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), only.map(str::to_string), res.clone()));
    res
}

fn background_running() -> &'static AtomicBool {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    &RUNNING
}

#[cfg(test)]
fn kicks() -> &'static AtomicUsize {
    static KICKS: AtomicUsize = AtomicUsize::new(0);
    &KICKS
}

/// Start one background re-check unless one is running. (Tests count the
/// kick instead of starting a thread.)
fn kick_background_probe() {
    if airgap_on() || background_running().swap(true, Ordering::SeqCst) {
        return;
    }
    #[cfg(test)]
    {
        kicks().fetch_add(1, Ordering::SeqCst);
        background_running().store(false, Ordering::SeqCst);
    }
    #[cfg(not(test))]
    {
        let spawned = std::thread::Builder::new().name("usage-recheck".into()).spawn(|| {
            if let Err(e) = probe_singleflight(io_for_probe(), None, Mode::Background) {
                k2_core::log_debug!("[usage] re-check after a reset failed: {e}");
            }
            background_running().store(false, Ordering::SeqCst);
        });
        if spawned.is_err() {
            background_running().store(false, Ordering::SeqCst);
        }
    }
}

/// Start one background re-check of the default logins (the limits
/// document's GET found a window past its reset).
pub(crate) fn kick_recheck() {
    kick_background_probe();
}

fn any_reset_passed(doc: &SubscriptionFile) -> bool {
    doc.harnesses.iter().any(|h| h.windows.iter().any(|w| w.reset_passed))
}

// ── Back-off ────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Backoff {
    failures: u32,
    until: DateTime<Utc>,
    rate_limited: bool,
}

fn backoffs() -> &'static Mutex<std::collections::HashMap<String, Backoff>> {
    static MAP: OnceLock<Mutex<std::collections::HashMap<String, Backoff>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// The longest failure back-off.
const BACKOFF_CAP: Duration = Duration::from_secs(2 * 3600);

/// `retry-after <secs>` in a probe error (the HTTP header, carried by
/// [`LiveIo::claude_get`]).
fn retry_after_secs(err: &str) -> Option<i64> {
    let lower = err.to_ascii_lowercase();
    let at = lower.find("retry-after")?;
    let digits: String = lower[at + "retry-after".len()..]
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// Record a check's outcome for `key` (a harness, or `acct:<id>`): a
/// success clears the back-off; a failure doubles it from 15 minutes up to
/// two hours, and a 429 `Retry-After` wins when longer.
pub(crate) fn note_outcome(key: &str, row: &HarnessUsage, now: DateTime<Utc>) {
    let mut map = backoffs().lock().unwrap_or_else(|p| p.into_inner());
    let Some(err) = row.error.as_deref() else {
        map.remove(key);
        return;
    };
    let failures = map.get(key).map_or(0, |b| b.failures).saturating_add(1);
    let step = PROBE_INTERVAL.as_secs().saturating_mul(1u64 << (failures - 1).min(8));
    let step = step.min(BACKOFF_CAP.as_secs()) as i64;
    let mut until = now + chrono::Duration::seconds(step);
    // The vendor said when to come back: even a person's refresh waits.
    let rate_limited = err.contains("429") && retry_after_secs(err).is_some();
    if let Some(secs) = retry_after_secs(err) {
        let ra = now + chrono::Duration::seconds(secs);
        if ra > until {
            until = ra;
        }
    }
    map.insert(key.to_string(), Backoff { failures, until, rate_limited });
}

/// `(until, rate_limited)` while `key` is backing off.
pub(crate) fn backing_off(key: &str, now: DateTime<Utc>) -> Option<(DateTime<Utc>, bool)> {
    let map = backoffs().lock().unwrap_or_else(|p| p.into_inner());
    map.get(key).filter(|b| b.until > now).map(|b| (b.until, b.rate_limited))
}

/// A reading from a running session younger than `max_age`.
pub(crate) fn live_fresh(row: &HarnessUsage, now: DateTime<Utc>, max_age: Duration) -> bool {
    if !row.source.starts_with("live") {
        return false;
    }
    DateTime::parse_from_rfc3339(&row.checked_at)
        .map(|t| now.signed_duration_since(t.with_timezone(&Utc)) < chrono::Duration::from_std(max_age).unwrap_or_default())
        .unwrap_or(false)
}

// ── Cache writes ────────────────────────────────────────────────────

/// Serializes read-modify-write of the cache file (a probe's final write
/// and a live feed's row update).
fn cache_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// The cached rows (known harnesses), undecorated. Empty when missing or
/// unreadable.
pub fn cached_rows() -> Vec<HarnessUsage> {
    match load_cache() {
        Loaded::Ready(doc) => filter_known(doc).harnesses,
        _ => Vec::new(),
    }
}

/// Replace one harness's cache row with `f(old)` (`None` = keep). Returns
/// whether it wrote. An unreadable cache is left alone.
pub(crate) fn update_cache_row(harness: &str, f: impl FnOnce(Option<&HarnessUsage>) -> Option<HarnessUsage>) -> bool {
    if !is_known_harness(harness) {
        return false;
    }
    let _g = cache_lock();
    let mut doc = match load_cache() {
        Loaded::Ready(doc) => doc,
        Loaded::Missing => SubscriptionFile { harnesses: Vec::new() },
        Loaded::Unreadable(_) => return false,
    };
    let prev = doc.harnesses.iter().find(|h| h.harness == harness).cloned();
    let Some(row) = f(prev.as_ref()) else { return false };
    match doc.harnesses.iter_mut().find(|h| h.harness == harness) {
        Some(slot) => *slot = row,
        None => {
            doc.harnesses.push(row);
            doc.harnesses.sort_by_key(|h| PROBED_HARNESSES.iter().position(|n| *n == h.harness).unwrap_or(usize::MAX));
        }
    }
    match write_cache(&doc) {
        Ok(()) => true,
        Err(e) => {
            k2_core::log_debug!("[usage] live reading not cached: {e}");
            false
        }
    }
}

/// Forget every back-off (tests of the refresher: the map is process-wide).
#[cfg(test)]
pub(crate) fn tests_clear_backoffs() {
    backoffs().lock().unwrap_or_else(|p| p.into_inner()).clear();
}

// ── Serving ─────────────────────────────────────────────────────────

/// Why a row has (no) numbers (P8).
pub fn derive_state(h: &HarnessUsage) -> &'static str {
    match h.status.as_str() {
        STATUS_AIRGAP => "airgap",
        STATUS_NOT_SIGNED_IN => "not_signed_in",
        STATUS_SIGN_IN_EXPIRED => "expired",
        STATUS_NOT_SUPPORTED => "unsupported",
        _ if h.error.is_some() => "probe_failed",
        _ if h.windows.is_empty() => "no_window",
        _ => "ok",
    }
}

/// Fill the served fields: `state`, `source`, `usedPercent`,
/// `windowStart`, `resetPassed`, `nextProbeAt`.
pub fn decorate_row(mut h: HarnessUsage, now: DateTime<Utc>, backoff_key: &str) -> HarnessUsage {
    h.state = derive_state(&h).to_string();
    if h.source.is_empty() && !h.checked_at.is_empty() {
        h.source = "probe".into();
    }
    h.next_probe_at = backing_off(backoff_key, now).map(|(t, _)| t.to_rfc3339());
    for w in &mut h.windows {
        w.used_percent = (w.used * 10_000.0).round() / 100.0;
        let reset = DateTime::parse_from_rfc3339(&w.resets_at).ok().map(|t| t.with_timezone(&Utc));
        w.reset_passed = reset.is_some_and(|t| t <= now);
        w.window_start = match (reset, w.window_secs) {
            (Some(t), Some(secs)) if secs > 0 => Some((t - chrono::Duration::seconds(secs)).to_rfc3339()),
            _ => None,
        };
    }
    h
}

fn decorate_file(doc: SubscriptionFile, now: DateTime<Utc>) -> SubscriptionFile {
    SubscriptionFile {
        harnesses: doc.harnesses.into_iter().map(|h| {
            let key = h.harness.clone();
            decorate_row(h, now, &key)
        }).collect(),
    }
}

// ── The top-bar chip: ONE number for the desktop and the phone ─────
//
// The desktop top-bar chip and the phone's chat header
// (`GET /cli/llm/accounts/for`) both show the number computed here, served
// as `maxPercent` on each `/cli/usage/subscriptions` row and on the `/for`
// answer, from the same cached readings. The renderer no longer computes
// its own max (it falls back to its old copy only for a daemon that sends
// no `maxPercent`). The parity test pins the same fixture to the same
// numbers on both sides (`tests/fixtures/usage-chip-parity.json`).

/// Claude's chip is the greater of its Session (5-hour) and Weekly
/// windows; model-scoped limits ("Fable Weekly") stay in the menu but never
/// drive it. Other tools use every window.
const CLAUDE_CHIP_LABELS: [&str; 2] = ["Session", "Weekly"];

/// Does this window drive the chip? (Served as the window's `chip`.)
pub fn chip_window(harness: &str, w: &UsageWindow) -> bool {
    harness != HARNESS_CLAUDE || CLAUDE_CHIP_LABELS.contains(&w.label.as_str())
}

/// The whole percent a window counts for: 0 once its reset time has passed
/// (the old number is not shown as current while the re-check runs), else
/// its `usedPercent` (the served 2-decimal rounding of `used`) clamped to
/// 0..100 and rounded.
pub fn window_percent(w: &UsageWindow, now: DateTime<Utc>) -> i64 {
    let reset = w.reset_passed
        || DateTime::parse_from_rfc3339(&w.resets_at).is_ok_and(|t| t.with_timezone(&Utc) <= now);
    if reset {
        return 0;
    }
    let used_percent = (w.used * 10_000.0).round() / 100.0;
    used_percent.clamp(0.0, 100.0).round() as i64
}

/// The chip's number for one row: the highest [`window_percent`] over its
/// [`chip_window`]s. `None` when the chip shows nothing for it: not a
/// probed tool, not signed in, its sign-in expired, or no window at all.
/// Never invented: no reading means `None`, not 0.
pub fn chip_percent(h: &HarnessUsage, now: DateTime<Utc>) -> Option<i64> {
    if !is_known_harness(&h.harness) || h.status == STATUS_NOT_SIGNED_IN || h.status == STATUS_SIGN_IN_EXPIRED {
        return None;
    }
    // A client drops a window whose `used` is not a finite number.
    let windows: Vec<&UsageWindow> = h.windows.iter().filter(|w| w.used.is_finite()).collect();
    if windows.is_empty() {
        return None;
    }
    Some(
        windows
            .iter()
            .filter(|w| chip_window(&h.harness, w))
            .map(|w| window_percent(w, now))
            .max()
            .unwrap_or(0),
    )
}

/// A served row as JSON: the row (already decorated) plus `maxPercent`
/// ([`chip_percent`], `null` = no chip) and each window's `chip`.
pub fn served_row_json(h: &HarnessUsage, now: DateTime<Utc>) -> Value {
    let mut v = serde_json::to_value(h).unwrap_or(Value::Null);
    if let Some(obj) = v.as_object_mut() {
        obj.insert("maxPercent".into(), serde_json::json!(chip_percent(h, now)));
        if let Some(ws) = obj.get_mut("windows").and_then(Value::as_array_mut) {
            for (wv, w) in ws.iter_mut().zip(h.windows.iter()) {
                if let Some(wo) = wv.as_object_mut() {
                    wo.insert("chip".into(), Value::Bool(chip_window(&h.harness, w)));
                }
            }
        }
    }
    v
}

/// The served `/cli/usage/subscriptions` body.
pub fn served_doc_json(doc: &SubscriptionFile, now: DateTime<Utc>) -> Value {
    serde_json::json!({
        "harnesses": doc.harnesses.iter().map(|h| served_row_json(h, now)).collect::<Vec<_>>(),
    })
}

/// The shared cache's row for one tool, decorated as served (the row the
/// top-bar chip reads). `None` when the cache has none.
pub fn served_shared_row(harness: &str, now: DateTime<Utc>) -> Option<HarnessUsage> {
    cached_rows().into_iter().find(|h| h.harness == harness).map(|h| decorate_row(h, now, harness))
}

fn io_for_probe() -> Arc<dyn UsageIo> {
    if let Some(io) = test_io_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
    {
        return io;
    }
    Arc::new(LiveIo)
}

fn ok_value(v: &Value) -> CliResponse {
    CliResponse::ok_json(v.to_string())
}

fn ok_doc(doc: &SubscriptionFile) -> CliResponse {
    match serde_json::to_string(&with_refreshing(agy::with_agy(served_doc_json(doc, Utc::now())))) {
        Ok(body) => CliResponse::ok_json(body),
        Err(e) => CliResponse::internal_error(format!("subscriptions json: {e}")),
    }
}

fn is_known_harness(name: &str) -> bool {
    PROBED_HARNESSES.contains(&name)
}

fn filter_known(doc: SubscriptionFile) -> SubscriptionFile {
    SubscriptionFile {
        harnesses: doc
            .harnesses
            .into_iter()
            .filter(|h| is_known_harness(&h.harness))
            .collect(),
    }
}

fn fresh_cache(now: DateTime<Utc>) -> Option<SubscriptionFile> {
    let doc = read_cache_file().ok()?;
    if !is_fresh(&doc, now) {
        return None;
    }
    Some(filter_known(doc))
}

fn is_fresh(doc: &SubscriptionFile, now: DateTime<Utc>) -> bool {
    for name in PROBED_HARNESSES {
        let Some(h) = doc.harnesses.iter().find(|h| h.harness == name) else {
            return false;
        };
        // A failed check is "fresh" by when it was tried, so a harness
        // that keeps failing doesn't make every refresh probe again.
        let when = h.attempted_at.as_deref().unwrap_or(&h.checked_at);
        let Ok(checked) = DateTime::parse_from_rfc3339(when) else {
            return false;
        };
        let age = now.signed_duration_since(checked.with_timezone(&Utc));
        if age > chrono::Duration::from_std(FRESH_FOR).unwrap_or(chrono::Duration::seconds(15)) {
            return false;
        }
    }
    true
}

enum Loaded {
    Missing,
    Ready(SubscriptionFile),
    Unreadable(String),
}

fn load_cache() -> Loaded {
    let path = cache_path();
    if !path.exists() {
        return Loaded::Missing;
    }
    if !path.is_file() {
        return Loaded::Unreadable("subscriptions cache is not a file".into());
    }
    match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<SubscriptionFile>(&text) {
            Ok(doc) => Loaded::Ready(doc),
            Err(e) => Loaded::Unreadable(format!("subscriptions cache: {e}")),
        },
        Err(e) => Loaded::Unreadable(format!("subscriptions cache: {e}")),
    }
}

fn read_cache_file() -> Result<SubscriptionFile, String> {
    match load_cache() {
        Loaded::Ready(doc) => Ok(doc),
        Loaded::Missing => Err("missing".into()),
        Loaded::Unreadable(e) => Err(e),
    }
}

/// Probe Claude, Codex, and Grok, then atomic-replace the cache.
/// A failed read of an existing file does not truncate it.
#[cfg(test)]
fn probe_and_write(io: Arc<dyn UsageIo>) -> Result<SubscriptionFile, String> {
    probe_and_write_only(io, None)
}

/// Which wallet token is in a tool's live store, and since when. Read
/// under the DB lock: a switch holds that lock from its live write to its
/// pointer update, so the same answer before and after a probe means no
/// switch happened in between. `None` without a wallet entry.
pub(crate) fn wallet_generation(harness: &str) -> Option<(String, i64)> {
    use k2_core::llm_accounts as w;
    let tool = w::Tool::parse(harness)?;
    let db = k2_core::db::try_shared()?;
    let conn = db.lock();
    let owner = w::live_owner(&conn, tool).ok()??;
    let info = w::active_info(&conn, tool).ok()??;
    Some((owner, info.switched_at))
}

/// The last reading of a wallet token (its own row, never another
/// token's): what a failed check keeps.
pub(crate) fn wallet_row(account_id: &str) -> Option<HarnessUsage> {
    let db = k2_core::db::try_shared()?;
    let conn = db.lock();
    let e = k2_core::llm_accounts::get(&conn, account_id).ok()??;
    serde_json::from_str(e.usage_json.as_deref()?).ok()
}

/// Store a reading on the wallet token it belongs to (Settings → LLMs
/// shows each token's own numbers and their age). A failed check keeps the
/// token's `usage_checked_at`.
pub(crate) fn record_on_wallet(account_id: &str, row: &HarnessUsage, measured: DateTime<Utc>) {
    if crate::usage_store::single_record_on() {
        let reading = crate::usage_store::Reading::from_vendor_row(row, measured);
        if let crate::usage_store::Outcome::Dropped(why) = crate::usage_store::accept(account_id, reading) {
            k2_core::log_debug!("[usage] {account_id}: reading dropped ({why})");
        }
        return;
    }
    let Some(db) = k2_core::db::try_shared() else { return };
    let Ok(text) = serde_json::to_string(row) else { return };
    let conn = db.lock();
    let checked = if row.error.is_none() {
        DateTime::parse_from_rfc3339(&row.checked_at).ok().map(|d| d.timestamp())
    } else {
        None
    };
    let res = k2_core::llm_accounts::update_meta(
        &conn,
        account_id,
        &k2_core::llm_accounts::MetaUpdate { usage_json: Some(text), usage_checked_at: checked, ..Default::default() },
    );
    if let Err(e) = res {
        k2_core::log_debug!("[usage] could not record usage on {account_id}: {e}");
    }
}

/// Probe now, ignoring the 15 s cache: one tool (after a switch) or all.
pub fn probe_now(harness: Option<&str>) -> Result<SubscriptionFile, String> {
    if airgap_on() {
        return Err(k2_core::airgap::TEACHING.to_string());
    }
    probe_singleflight(io_for_probe(), harness, Mode::Manual)
}

/// `only`: probe that harness and keep the others' rows as they are.
#[cfg(test)]
fn probe_and_write_only(io: Arc<dyn UsageIo>, only: Option<&str>) -> Result<SubscriptionFile, String> {
    probe_and_write_mode(io, only, Mode::Manual)
}

/// Why a harness is not probed this time (its cached row is kept).
fn skip_reason(cached: Option<&HarnessUsage>, owner: Option<&str>, name: &str, mode: Mode, now: DateTime<Utc>) -> Option<String> {
    let row = cached?;
    // Only skip when the cached row is this token's own.
    if row.account_id.as_deref() != owner {
        return None;
    }
    if let Some((until, rate_limited)) = backing_off(name, now) {
        if mode == Mode::Background || rate_limited {
            return Some(format!("backing off until {}", until.to_rfc3339()));
        }
    }
    let fresh_for = match mode {
        Mode::Background => PROBE_INTERVAL,
        Mode::Manual => Duration::from_secs(60),
    };
    // A window past its reset needs a new reading even if a session
    // reported lately (the re-check a GET kicks, B18).
    let reset_passed = row.windows.iter().any(|w| {
        DateTime::parse_from_rfc3339(&w.resets_at).is_ok_and(|t| t.with_timezone(&Utc) <= now)
    });
    if !reset_passed && live_fresh(row, now, fresh_for) {
        return Some("a running session reported it".into());
    }
    None
}

fn probe_claude(
    login: ClaudeLogin,
    mut get: impl FnMut(&str) -> Result<String, String>,
    prev: Option<&HarnessUsage>,
    now_wall: SystemTime,
    now: DateTime<Utc>,
) -> HarnessUsage {
    let ClaudeLogin::Token {
        access_token,
        expires_at,
        plan,
    } = login
    else {
        return preserved(HARNESS_CLAUDE, prev, STATUS_NOT_SIGNED_IN, "", now, None);
    };
    if access_token.is_empty() {
        return preserved(HARNESS_CLAUDE, prev, STATUS_NOT_SIGNED_IN, &plan, now, None);
    }
    if !access_token_usable(expires_at, now_wall) {
        return preserved(
            HARNESS_CLAUDE,
            prev,
            STATUS_SIGN_IN_EXPIRED,
            &plan,
            now,
            Some("the access token expired before the check".into()),
        );
    }
    match get(&access_token) {
        Ok(body) => match parse_claude_usage(&body) {
            Ok(windows) => {
                let status = if windows.is_empty() {
                    STATUS_NO_WINDOW.to_string()
                } else {
                    String::new()
                };
                HarnessUsage {
                    error: None,
                    account_id: None,
                    attempted_at: None,
                    harness: HARNESS_CLAUDE.into(),
                    plan,
                    windows,
                    checked_at: now.to_rfc3339(),
                    status,
                    ..Default::default()
                }
            }
            Err(_) => preserved(HARNESS_CLAUDE, prev, prev_status(prev), &plan, now, Some("the usage answer was unreadable".into())),
        },
        Err(e) => preserved(HARNESS_CLAUDE, prev, prev_status(prev), &plan, now, Some(safe_error(&e))),
    }
}

/// A probe error as shown to people: status codes and transport words
/// only (the callers never put a body in it), capped.
fn safe_error(e: &str) -> String {
    let s: String = e.chars().filter(|c| !c.is_control()).take(120).collect();
    if k2_core::llm_accounts::looks_like_secret(&s) {
        "the check failed".into()
    } else {
        s
    }
}

fn probe_codex(
    outcome: CodexOutcome,
    prev: Option<&HarnessUsage>,
    now: DateTime<Utc>,
) -> HarnessUsage {
    match outcome {
        CodexOutcome::NotSignedIn => HarnessUsage {
            error: None,
            account_id: None,
            attempted_at: None,
            harness: HARNESS_CODEX.into(),
            plan: String::new(),
            windows: Vec::new(),
            checked_at: now.to_rfc3339(),
            status: STATUS_NOT_SIGNED_IN.into(),
            ..Default::default()
        },
        CodexOutcome::Failed => preserved(HARNESS_CODEX, prev, prev_status(prev), "", now, Some("codex did not answer".into())),
        CodexOutcome::Ready { plan, windows } => {
            let status = if windows.is_empty() {
                STATUS_NO_WINDOW.to_string()
            } else {
                String::new()
            };
            HarnessUsage {
                error: None,
                account_id: None,
                attempted_at: None,
                harness: HARNESS_CODEX.into(),
                plan,
                windows,
                checked_at: now.to_rfc3339(),
                status,
                ..Default::default()
            }
        }
    }
}

fn probe_grok(
    outcome: GrokOutcome,
    prev: Option<&HarnessUsage>,
    now: DateTime<Utc>,
) -> HarnessUsage {
    match outcome {
        GrokOutcome::NotSignedIn => HarnessUsage {
            error: None,
            account_id: None,
            attempted_at: None,
            harness: HARNESS_GROK.into(),
            plan: String::new(),
            windows: Vec::new(),
            checked_at: now.to_rfc3339(),
            status: STATUS_NOT_SIGNED_IN.into(),
            ..Default::default()
        },
        GrokOutcome::Failed => preserved(HARNESS_GROK, prev, prev_status(prev), "", now, Some("grok did not answer".into())),
        GrokOutcome::Ready { plan, windows } => {
            let status = if windows.is_empty() {
                STATUS_NO_WINDOW.to_string()
            } else {
                String::new()
            };
            HarnessUsage {
                error: None,
                account_id: None,
                attempted_at: None,
                harness: HARNESS_GROK.into(),
                plan,
                windows,
                checked_at: now.to_rfc3339(),
                status,
                ..Default::default()
            }
        }
    }
}

fn prev_status(prev: Option<&HarnessUsage>) -> &str {
    prev.map(|p| p.status.as_str()).unwrap_or("")
}

/// The previous reading's still-open windows. `error: None` = a state K2
/// knows now (not signed in): stamped now. `error: Some` = the check
/// failed: the last good reading keeps ITS time and says why, so old
/// numbers are never shown as just checked.
fn preserved(
    harness: &str,
    prev: Option<&HarnessUsage>,
    status: &str,
    plan: &str,
    now: DateTime<Utc>,
    error: Option<String>,
) -> HarnessUsage {
    let windows = prev
        .map(|p| {
            p.windows
                .iter()
                .filter(|w| window_still_open(w, now))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let plan = if !plan.is_empty() {
        plan.to_string()
    } else {
        prev.map(|p| p.plan.clone()).unwrap_or_default()
    };
    let (checked_at, attempted_at) = match &error {
        None => (now.to_rfc3339(), None),
        Some(_) => (prev.map(|p| p.checked_at.clone()).unwrap_or_default(), Some(now.to_rfc3339())),
    };
    HarnessUsage {
        error,
        account_id: None,
        attempted_at,
        harness: harness.to_string(),
        plan,
        windows,
        checked_at,
        status: status.to_string(),
        ..Default::default()
    }
}

fn window_still_open(window: &UsageWindow, now: DateTime<Utc>) -> bool {
    if window.resets_at.is_empty() {
        return true;
    }
    match DateTime::parse_from_rfc3339(&window.resets_at) {
        Ok(t) => t.with_timezone(&Utc) > now,
        Err(_) => true,
    }
}

/// Still-valid access token. Millisecond expiries compare to milliseconds.
/// The five-minute expiring buffer is still valid and may GET. Never refreshes.
fn access_token_usable(expires_at: Option<i64>, now: SystemTime) -> bool {
    let Some(exp) = expires_at else {
        return true;
    };
    if exp <= 0 {
        return false;
    }
    let now_secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let now_ms = now_secs.saturating_mul(1000);
    if exp > EXPIRY_UNIT_THRESHOLD {
        exp > now_ms
    } else {
        exp > now_secs
    }
}

pub(crate) fn plan_label(tier: &str, subscription: &str) -> String {
    let lower = tier.to_ascii_lowercase();
    // Anthropic renamed Max 20x to Ultra (10-31); older logins still report
    // `max_20x`, newer ones may report `ultra` as the tier.
    if lower == "ultra" || lower.ends_with("_ultra") {
        return "Ultra".to_string();
    }
    if let Some(rest) = lower.strip_prefix("max_") {
        if let Some(digits) = rest.strip_suffix('x') {
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                if digits == "20" {
                    return "Ultra".to_string();
                }
                return format!("Max {rest}");
            }
        }
    }
    if !subscription.is_empty() {
        let mut chars = subscription.chars();
        if let Some(first) = chars.next() {
            return format!("{}{}", first.to_uppercase(), chars.as_str());
        }
    }
    if !tier.is_empty() {
        return tier.to_string();
    }
    String::new()
}

fn parse_claude_login(raw: &str) -> ClaudeLogin {
    let json: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return ClaudeLogin::Missing,
    };
    let Some(oauth) = json.get("claudeAiOauth") else {
        return ClaudeLogin::Missing;
    };
    let access = oauth
        .get("accessToken")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if access.is_empty() {
        return ClaudeLogin::Missing;
    }
    // A sign-in that has ended (Claude's time limit, `loginEnded`, no
    // refresh token) is signed out, though the block is still there.
    if k2_core::llm_accounts::store::claude_login_ended(oauth, chrono::Utc::now().timestamp()).is_some() {
        return ClaudeLogin::Missing;
    }
    let expires_at = oauth.get("expiresAt").and_then(|v| v.as_i64());
    let tier = oauth
        .get("rateLimitTier")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let sub = oauth
        .get("subscriptionType")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    ClaudeLogin::Token {
        access_token: access.to_string(),
        expires_at,
        plan: plan_label(tier, sub),
    }
}

/// Keychain first on macOS, then `CLAUDE_CONFIG_DIR` when set, then
/// `~/.claude/.credentials.json`. An empty access token is not a login,
/// nor is one whose sign-in has ended (no refresh token, `loginEnded`,
/// or a past `refreshTokenExpiresAt`).
fn login_from_sources(keychain: Option<&str>, files: &[Option<&str>]) -> ClaudeLogin {
    if let Some(raw) = keychain {
        let login = parse_claude_login(raw);
        if matches!(login, ClaudeLogin::Token { .. }) {
            return login;
        }
    }
    for raw in files.iter().flatten() {
        let login = parse_claude_login(raw);
        if matches!(login, ClaudeLogin::Token { .. }) {
            return login;
        }
    }
    ClaudeLogin::Missing
}

fn credential_file_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        if !dir.is_empty() {
            paths.push(PathBuf::from(dir).join(".credentials.json"));
        }
    }
    if let Some(home) = k2_core::paths::home_dir() {
        let fallback = home.join(".claude").join(".credentials.json");
        if !paths.iter().any(|p| p == &fallback) {
            paths.push(fallback);
        }
    }
    paths
}

/// Window lengths, for the pace mark.
const FIVE_HOURS_SECS: i64 = 5 * 3600;
const WEEK_SECS: i64 = 7 * 86_400;
const MONTH_SECS: i64 = 30 * 86_400;
const DAY_SECS: i64 = 86_400;

/// A window with its id, kind and length.
pub fn window(id: &str, label: &str, kind: &str, used: f64, resets_at: String, window_secs: Option<i64>) -> UsageWindow {
    UsageWindow {
        id: id.to_string(),
        label: label.to_string(),
        kind: kind.to_string(),
        used,
        resets_at,
        window_secs,
        ..Default::default()
    }
}

fn kind_secs(kind: &str) -> Option<i64> {
    match kind {
        "session" => Some(FIVE_HOURS_SECS),
        "weekly" => Some(WEEK_SECS),
        "monthly" => Some(MONTH_SECS),
        "daily" => Some(DAY_SECS),
        _ => None,
    }
}

/// Claude `api/oauth/usage` (P7): `utilization` is always a percent
/// (B5: 0.4 is 0.4 %, never 40 %). Weekly is `seven_day`, the all-models
/// week `/usage` shows (B6); the third-party-app allowance
/// `seven_day_oauth_apps` is its own row, only when it is above 0.
fn parse_claude_usage(body: &str) -> Result<Vec<UsageWindow>, String> {
    let payload: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let mut windows = Vec::new();
    let buckets = [
        ("five_hour", "Session", "session", false),
        ("seven_day", "Weekly", "weekly", false),
        ("seven_day_oauth_apps", "Weekly (apps)", "weekly", true),
    ];
    for (key, label, kind, only_when_used) in buckets {
        let Some(bucket) = object_bucket(&payload, key) else { continue };
        let Some(used) = normalize_used(util_number(bucket.get("utilization"))) else { continue };
        if only_when_used && used <= 0.0 {
            continue;
        }
        windows.push(window(key, label, kind, used, reset_of(bucket), kind_secs(kind)));
    }
    let limits = payload.get("limits").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    for entry in &limits {
        let Some(name) = scoped_model_name(entry) else {
            continue;
        };
        let kind = entry.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        if !seen.insert((name.clone(), kind.to_string())) {
            continue;
        }
        let Some(used) = normalize_used(util_number(entry.get("percent").or_else(|| entry.get("utilization")))) else {
            continue;
        };
        let k = scoped_kind(kind);
        windows.push(window(
            &format!("model:{}:{}", name.to_ascii_lowercase(), if k.is_empty() { "other" } else { k }),
            &scoped_title(&name, kind),
            if k.is_empty() { "other" } else { k },
            used,
            reset_of(entry),
            kind_secs(k),
        ));
    }
    Ok(windows)
}

fn object_bucket<'a>(payload: &'a Value, key: &str) -> Option<&'a Value> {
    payload.get(key).filter(|v| v.is_object())
}

fn util_number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    if let Some(n) = value.as_f64() {
        return Some(n);
    }
    let text = value.as_str()?.trim().trim_end_matches('%');
    text.parse::<f64>().ok()
}

/// A vendor percent (0..100) as a fraction. Never guesses the scale.
fn normalize_used(raw: Option<f64>) -> Option<f64> {
    let n = raw?;
    if !n.is_finite() || n < 0.0 {
        return None;
    }
    Some((n / 100.0).clamp(0.0, 1.0))
}

fn scoped_model_name(entry: &Value) -> Option<String> {
    let model = entry.pointer("/scope/model")?;
    let name = model
        .get("display_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            model
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
        })?;
    Some(name.trim().to_string())
}

fn scoped_kind(kind: &str) -> &'static str {
    let text = kind.to_ascii_lowercase();
    if text.contains("month") {
        "monthly"
    } else if text.contains("week") || text.contains("day") {
        "weekly"
    } else if text.contains("hour") || text.contains("session") {
        "session"
    } else {
        ""
    }
}

fn scoped_title(name: &str, kind: &str) -> String {
    let window = match scoped_kind(kind) {
        "monthly" => "Monthly",
        "weekly" => "Weekly",
        "session" => "Session",
        _ => "",
    };
    if window.is_empty() {
        name.to_string()
    } else {
        format!("{name} {window}")
    }
}

fn reset_of(bucket: &Value) -> String {
    let value = bucket
        .get("resets_at")
        .or_else(|| bucket.get("resetsAt"))
        .unwrap_or(&Value::Null);
    reset_to_rfc3339(value)
}

fn reset_to_rfc3339(value: &Value) -> String {
    if let Some(n) = value.as_i64() {
        return unix_to_rfc3339(n);
    }
    if let Some(n) = value.as_f64() {
        if n.is_finite() {
            return unix_to_rfc3339(n as i64);
        }
    }
    if let Some(text) = value.as_str() {
        let text = text.trim();
        if text.is_empty() {
            return String::new();
        }
        if let Ok(n) = text.parse::<i64>() {
            return unix_to_rfc3339(n);
        }
        return text.to_string();
    }
    String::new()
}

fn unix_to_rfc3339(n: i64) -> String {
    let ms = if n > EXPIRY_UNIT_THRESHOLD {
        n
    } else {
        n.saturating_mul(1000)
    };
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

fn codex_label(mins: i64) -> String {
    if mins == 10080 {
        "Weekly".into()
    } else if mins > 0 && mins % 60 == 0 {
        format!("{}h", mins / 60)
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        "Limit".into()
    }
}

fn kind_of_secs(secs: i64) -> &'static str {
    if secs >= MONTH_SECS - DAY_SECS {
        "monthly"
    } else if secs >= WEEK_SECS {
        "weekly"
    } else if secs >= DAY_SECS {
        "daily"
    } else if secs > 0 {
        "session"
    } else {
        "other"
    }
}

/// One Codex window. Reads the app-server shape (`usedPercent`,
/// `windowDurationMins`, `resetsAt`) and the session-log shape
/// (`used_percent`, `window_minutes`, `resets_at` or `resets_in_seconds`
/// from `observed_ms`).
pub(crate) fn codex_window(id: &str, window: &Value, observed_ms: Option<i64>) -> Option<UsageWindow> {
    if !window.is_object() {
        return None;
    }
    let used_percent = window.get("usedPercent").or_else(|| window.get("used_percent"))?.as_f64()?;
    let mins = window
        .get("windowDurationMins")
        .or_else(|| window.get("window_minutes"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let mut resets_at = window
        .get("resetsAt")
        .or_else(|| window.get("resets_at"))
        .map(reset_to_rfc3339)
        .unwrap_or_default();
    if resets_at.is_empty() {
        if let (Some(secs), Some(at)) = (
            window.get("resets_in_seconds").or_else(|| window.get("resetsInSeconds")).and_then(|v| v.as_i64()),
            observed_ms,
        ) {
            resets_at = DateTime::<Utc>::from_timestamp_millis(at + secs * 1000).map(|d| d.to_rfc3339()).unwrap_or_default();
        }
    }
    let secs = (mins > 0).then_some(mins * 60);
    Some(window_of(id, &codex_label(mins), kind_of_secs(mins * 60), (used_percent / 100.0).clamp(0.0, 1.0), resets_at, secs))
}

fn window_of(id: &str, label: &str, kind: &str, used: f64, resets_at: String, secs: Option<i64>) -> UsageWindow {
    window(id, label, kind, used, resets_at, secs)
}

/// The `primary` / `secondary` windows and plan of a Codex rate-limit
/// snapshot (app-server `rateLimits` or a session log's `rate_limits`).
pub(crate) fn codex_windows(snapshot: &Value, observed_ms: Option<i64>) -> (String, Vec<UsageWindow>) {
    let plan = snapshot
        .get("planType")
        .or_else(|| snapshot.get("plan_type"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let windows = ["primary", "secondary"]
        .iter()
        .filter_map(|key| snapshot.get(*key).and_then(|w| codex_window(key, w, observed_ms)))
        .collect();
    (plan, windows)
}

fn parse_codex_results(account_msg: &Value, limits_msg: &Value) -> Result<CodexParsed, CodexFail> {
    if account_msg.get("result").is_none() && account_msg.get("error").is_some() {
        return Err(CodexFail::NotSignedIn);
    }
    let account = account_msg.pointer("/result/account");
    let signed_out = match account {
        None | Some(Value::Null) => true,
        Some(_) => false,
    };
    if limits_msg.get("result").is_none() && limits_msg.get("error").is_some() {
        if signed_out {
            return Err(CodexFail::NotSignedIn);
        }
        return Err(CodexFail::Transport("codex rate limits unavailable".into()));
    }
    let limits = limits_msg.pointer("/result/rateLimits");
    if signed_out {
        return Err(CodexFail::NotSignedIn);
    }
    let plan = limits
        .and_then(|v| v.get("planType"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            account
                .and_then(|v| v.get("planType"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("")
        .to_string();
    let windows = limits.map(|l| codex_windows(l, None).1).unwrap_or_default();
    Ok(CodexParsed { plan, windows })
}

trait CodexTransport {
    fn write_line(&mut self, line: &str) -> Result<(), String>;
    fn read_matching(&mut self, id: i64, timeout: Duration) -> Result<Value, String>;
}

fn rpc_line(id: i64, method: &str, params: Value) -> Result<String, String> {
    serde_json::to_string(&json!({
        "method": method,
        "id": id,
        "params": params,
    }))
    .map_err(|e| e.to_string())
}

fn codex_line(id: i64, method: &str, params: Value) -> Result<String, CodexFail> {
    rpc_line(id, method, params).map_err(CodexFail::Transport)
}

/// One-shot app-server conversation. No resume, no session id, no login refresh.
fn codex_exchange(io: &mut dyn CodexTransport) -> Result<CodexParsed, CodexFail> {
    let timeout = Duration::from_secs(8);
    io.write_line(&codex_line(
        1,
        "initialize",
        json!({
            "clientInfo": {"name": "k2", "title": "K2", "version": "0"}
        }),
    )?)
    .map_err(CodexFail::Transport)?;
    let _init = io.read_matching(1, timeout).map_err(CodexFail::Transport)?;
    let initialized = serde_json::to_string(&json!({"method": "initialized", "params": {}}))
        .map_err(|e| CodexFail::Transport(e.to_string()))?;
    io.write_line(&initialized).map_err(CodexFail::Transport)?;
    io.write_line(&codex_line(
        2,
        "account/read",
        json!({"refreshToken": false}),
    )?)
    .map_err(CodexFail::Transport)?;
    let account = match io.read_matching(2, timeout) {
        Ok(msg) => msg,
        // A signed-out Codex exits app-server before account/read returns.
        Err(err) if err.contains("closed") => return Err(CodexFail::NotSignedIn),
        Err(err) => return Err(CodexFail::Transport(err)),
    };
    io.write_line(&codex_line(3, "account/rateLimits/read", json!({}))?)
        .map_err(CodexFail::Transport)?;
    let limits = io.read_matching(3, timeout).map_err(CodexFail::Transport)?;
    parse_codex_results(&account, &limits)
}

fn codex_command(program: &str) -> Command {
    let mut cmd = k2_core::bg_proc::command(program);
    cmd.arg("app-server");
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::null());
    cmd
}

struct ProcessTransport {
    stdin: std::process::ChildStdin,
    rx: std::sync::mpsc::Receiver<String>,
}

impl CodexTransport for ProcessTransport {
    fn write_line(&mut self, line: &str) -> Result<(), String> {
        self.stdin
            .write_all(line.as_bytes())
            .map_err(|e| e.to_string())?;
        self.stdin.write_all(b"\n").map_err(|e| e.to_string())?;
        self.stdin.flush().map_err(|e| e.to_string())
    }

    fn read_matching(&mut self, id: i64, timeout: Duration) -> Result<Value, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("codex app-server timed out".into());
            }
            match self.rx.recv_timeout(left) {
                Ok(line) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let msg: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if msg.get("id").and_then(|v| v.as_i64()) == Some(id) {
                        return Ok(msg);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Err("codex app-server timed out".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("codex app-server closed".into());
                }
            }
        }
    }
}

struct ChildGuard(Option<std::process::Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn map_spawn_err(err: std::io::Error) -> CodexFail {
    if err.kind() == std::io::ErrorKind::NotFound {
        CodexFail::NotSignedIn
    } else {
        CodexFail::Transport(err.to_string())
    }
}

fn run_codex_process(program: &str) -> Result<CodexParsed, CodexFail> {
    run_codex_process_in(program, None, codex_exchange)
}

/// `codex app-server` pointed at a wallet slot (`CODEX_HOME=<slot>`, file
/// credential store so the OS keyring is never involved). `None` = the
/// live home (today's probe).
fn codex_command_in(program: &str, slot: Option<&Path>) -> Command {
    let mut cmd = codex_command(program);
    if let Some(slot) = slot {
        cmd.args(["-c", "cli_auth_credentials_store=\"file\""]);
        cmd.env("CODEX_HOME", slot);
    }
    cmd
}

fn run_codex_process_in<T>(
    program: &str,
    slot: Option<&Path>,
    exchange: fn(&mut dyn CodexTransport) -> Result<T, CodexFail>,
) -> Result<T, CodexFail> {
    let mut child = codex_command_in(program, slot).spawn().map_err(map_spawn_err)?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| CodexFail::Transport("codex stdin missing".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| CodexFail::Transport("codex stdout missing".into()))?;
    let guard = ChildGuard(Some(child));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(line) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let mut transport = ProcessTransport { stdin, rx };
    let parsed = exchange(&mut transport);
    drop(transport);
    drop(guard);
    parsed
}

trait GrokTransport {
    fn write_line(&mut self, line: &str) -> Result<(), String>;
    fn read_matching(&mut self, id: i64, timeout: Duration) -> Result<Value, String>;
    fn close_stdin(&mut self) -> Result<(), String>;
}

fn grok_line(id: i64, method: &str, params: Value) -> Result<String, GrokFail> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
    .map_err(|e| GrokFail::Transport(e.to_string()))
}

fn grok_notification(method: &str) -> Result<String, GrokFail> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "method": method,
    }))
    .map_err(|e| GrokFail::Transport(e.to_string()))
}

/// One-shot `grok agent stdio` exchange. Initialize, then `_x.ai/billing`.
/// Stdin closes after that request. No login refresh and no billing URL.
///
/// grok 1.0.41 rejects `clientInfo` alone (`Invalid params`) and rejects
/// `--no-leader`. The handshake that returns `creditUsagePercent` is ACP
/// `protocolVersion` 1, then `notifications/initialized`, then billing.
fn grok_exchange(io: &mut dyn GrokTransport) -> Result<GrokParsed, GrokFail> {
    let timeout = Duration::from_secs(8);
    io.write_line(&grok_line(
        1,
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false
            },
            "clientInfo": {"name": "k2", "title": "K2", "version": "0"}
        }),
    )?)
    .map_err(GrokFail::Transport)?;
    let init = io.read_matching(1, timeout).map_err(GrokFail::Transport)?;
    if is_grok_auth_message(&init) {
        return Err(GrokFail::NotSignedIn);
    }
    if init.get("error").is_some() {
        return Err(GrokFail::Transport("grok initialize failed".into()));
    }
    io.write_line(&grok_notification("notifications/initialized")?)
        .map_err(GrokFail::Transport)?;
    io.write_line(&grok_line(2, "_x.ai/billing", json!({}))?)
        .map_err(GrokFail::Transport)?;
    // Read the billing result before closing stdin. grok 1.0.41 exits on
    // stdin EOF and drops the reply if the pipe closes first.
    let billing = io.read_matching(2, timeout);
    io.close_stdin().map_err(GrokFail::Transport)?;
    parse_grok_billing(&billing.map_err(GrokFail::Transport)?)
}

fn parse_grok_billing(msg: &Value) -> Result<GrokParsed, GrokFail> {
    if is_grok_auth_message(msg) {
        return Err(GrokFail::NotSignedIn);
    }
    if msg.get("error").is_some() {
        return Err(GrokFail::Transport("grok billing failed".into()));
    }
    let Some(result) = msg.get("result").filter(|v| v.is_object()) else {
        return Err(GrokFail::Transport("grok billing missing result".into()));
    };
    Ok(grok_from_result(result))
}

fn grok_from_result(result: &Value) -> GrokParsed {
    let plan = grok_plan(result);
    let config = result
        .get("config")
        .filter(|v| v.is_object())
        .unwrap_or(result);
    // The billing reply is protobuf-style JSON, which leaves out zero
    // values: right after a reset `creditUsagePercent` is simply absent.
    // A missing percent with a real current period (an object with `type`
    // or `end`) is 0% used. A missing percent with no current period is
    // "no window", not a made-up 0%.
    let has_period = config
        .get("currentPeriod")
        .and_then(|v| v.as_object())
        .is_some_and(|p| p.contains_key("type") || p.contains_key("end"));
    let credit = match util_number(config.get("creditUsagePercent")) {
        Some(n) => Some(n),
        None if has_period => Some(0.0),
        None => None,
    };
    let build = grok_build_percent(result);
    let resets_at = config
        .pointer("/currentPeriod/end")
        .map(reset_to_rfc3339)
        .unwrap_or_default();
    let started = config.pointer("/currentPeriod/start").map(reset_to_rfc3339).unwrap_or_default();
    let period_type = config
        .pointer("/currentPeriod/type")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let label = grok_period_label(period_type);
    let secs = match (DateTime::parse_from_rfc3339(&started), DateTime::parse_from_rfc3339(&resets_at)) {
        (Ok(a), Ok(b)) if b > a => Some((b - a).num_seconds()),
        _ => kind_secs(grok_period_kind(period_type)),
    };
    let kind = secs.map(kind_of_secs).unwrap_or_else(|| grok_period_kind(period_type));
    let mut windows = Vec::new();
    // `credit` is None only when there is no percent and no period.
    // Percent always (B5): 0.22 is 0.22 %, never 22 %.
    if let Some(used) = normalize_used(credit) {
        windows.push(window("credit", &label, kind, used, resets_at.clone(), secs));
    }
    if credit.is_some() {
        if let Some(used) = normalize_used(build) {
            windows.push(window("grok_build", "Grok Build", kind, used, resets_at, secs));
        }
    }
    GrokParsed { plan, windows }
}

fn grok_period_kind(kind: &str) -> &'static str {
    let text = kind.to_ascii_uppercase();
    if text.contains("WEEK") || text.is_empty() {
        "weekly"
    } else if text.contains("MONTH") {
        "monthly"
    } else if text.contains("DAY") {
        "daily"
    } else if text.contains("HOUR") {
        "session"
    } else {
        "other"
    }
}

fn grok_plan(result: &Value) -> String {
    for key in ["subscription_tier", "subscriptionTier"] {
        if let Some(text) = json_string(result, key) {
            return text;
        }
    }
    if let Some(config) = result.get("config") {
        for key in ["subscription_tier", "subscriptionTier"] {
            if let Some(text) = json_string(config, key) {
                return text;
            }
        }
    }
    String::new()
}

fn json_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Grok Build percent. `GrokBuild` present without `usagePercent` is 0%,
/// because protobuf-style JSON leaves out zero values. No `GrokBuild` at
/// all is no Build window: we can't tell whether the plan has Build.
fn grok_build_percent(result: &Value) -> Option<f64> {
    let build = result
        .pointer("/config/productUsage/GrokBuild")
        .or_else(|| result.pointer("/productUsage/GrokBuild"))
        .filter(|v| v.is_object())?;
    match build.get("usagePercent") {
        Some(value) => util_number(Some(value)),
        None => Some(0.0),
    }
}

fn grok_period_label(kind: &str) -> String {
    let text = kind.to_ascii_uppercase();
    if text.contains("WEEK") || text.is_empty() {
        "Weekly".into()
    } else if text.contains("MONTH") {
        "Monthly".into()
    } else if text.contains("DAY") {
        "Daily".into()
    } else if text.contains("HOUR") {
        "Hourly".into()
    } else {
        "Limit".into()
    }
}

fn is_grok_auth_message(msg: &Value) -> bool {
    let Some(error) = msg.get("error") else {
        return false;
    };
    if error.is_null() {
        return false;
    }
    grok_auth_error(error)
}

fn grok_auth_error(error: &Value) -> bool {
    if let Some(text) = error.as_str() {
        return grok_auth_words(text);
    }
    if matches!(error.get("code").and_then(|c| c.as_i64()), Some(401 | 403)) {
        return true;
    }
    if error
        .get("message")
        .and_then(|m| m.as_str())
        .is_some_and(grok_auth_words)
    {
        return true;
    }
    let Some(data) = error.get("data") else {
        return false;
    };
    if data.as_str().is_some_and(grok_auth_words) {
        return true;
    }
    data.get("message")
        .and_then(|m| m.as_str())
        .is_some_and(grok_auth_words)
}

fn grok_auth_words(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("auth")
        || lower.contains("forbidden")
        || lower.contains("sign in")
        || lower.contains("signed out")
        || lower.contains("not logged")
        || lower.contains("login required")
        || lower.contains("credential")
}

fn grok_command(program: &str) -> Command {
    let mut cmd = k2_core::bg_proc::command(program);
    cmd.args(["agent", "stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Its own session (bg_proc), so its own process group: the killpg
    // below takes the whole tree.
    cmd
}

struct GrokProcessTransport {
    stdin: Option<std::process::ChildStdin>,
    rx: std::sync::mpsc::Receiver<String>,
}

impl GrokTransport for GrokProcessTransport {
    fn write_line(&mut self, line: &str) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "grok stdin closed".to_string())?;
        stdin
            .write_all(line.as_bytes())
            .map_err(|e| e.to_string())?;
        stdin.write_all(b"\n").map_err(|e| e.to_string())?;
        stdin.flush().map_err(|e| e.to_string())
    }

    fn close_stdin(&mut self) -> Result<(), String> {
        self.stdin.take();
        Ok(())
    }

    fn read_matching(&mut self, id: i64, timeout: Duration) -> Result<Value, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("grok billing timed out".into());
            }
            match self.rx.recv_timeout(left) {
                Ok(line) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let msg: Value = match serde_json::from_str(&line) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if msg.get("id").and_then(|v| v.as_i64()) == Some(id) {
                        return Ok(msg);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Err("grok billing timed out".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("grok billing closed".into());
                }
            }
        }
    }
}

/// Kills the grok process group on drop, including when a read times out.
struct GrokGuard {
    child: Option<std::process::Child>,
}

impl Drop for GrokGuard {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            kill_grok_group(child.id());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn kill_grok_group(pid: u32) {
    #[cfg(unix)]
    unsafe {
        let pgid = pid as libc::pid_t;
        if libc::killpg(pgid, libc::SIGKILL) != 0 {
            libc::kill(pgid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}

fn map_grok_spawn_err(err: std::io::Error) -> GrokFail {
    if err.kind() == std::io::ErrorKind::NotFound {
        GrokFail::NotSignedIn
    } else {
        GrokFail::Transport(err.to_string())
    }
}

fn run_grok_process(program: &str) -> Result<GrokParsed, GrokFail> {
    run_grok_process_in(program, None)
}

fn run_grok_process_in(program: &str, slot: Option<&Path>) -> Result<GrokParsed, GrokFail> {
    let mut cmd = grok_command(program);
    if let Some(slot) = slot {
        cmd.env("GROK_HOME", slot);
    }
    let mut child = cmd.spawn().map_err(map_grok_spawn_err)?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| GrokFail::Transport("grok stdin missing".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| GrokFail::Transport("grok stdout missing".into()))?;
    let guard = GrokGuard { child: Some(child) };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(line) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let mut transport = GrokProcessTransport {
        stdin: Some(stdin),
        rx,
    };
    let parsed = grok_exchange(&mut transport);
    drop(transport);
    drop(guard);
    parsed
}

fn write_cache(doc: &SubscriptionFile) -> Result<(), String> {
    let path = cache_path();
    let bytes = serde_json::to_vec_pretty(doc).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    if text.contains("accessToken")
        || text.contains("refreshToken")
        || text.contains("Authorization")
    {
        return Err("refusing to write a subscription cache that contains credentials".into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("usage dir: {e}"))?;
    }
    k2_core::fs_atomic::atomic_write(&path, &bytes).map_err(|e| format!("usage write: {e}"))?;
    restrict_cache(&path)
}

fn restrict_cache(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = path.parent() {
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("usage dir mode: {e}"))?;
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("usage file mode: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

impl UsageIo for LiveIo {
    fn claude_login(&self) -> ClaudeLogin {
        if probe_denied() {
            return ClaudeLogin::Missing;
        }
        live_claude_login()
    }

    fn claude_get(&self, access_token: &str) -> Result<String, String> {
        if probe_denied() {
            return Err("subscription probe denied".into());
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(k2_core::control_hosts::same_host_redirects())
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        let response = client
            .get(USAGE_URL)
            .bearer_auth(access_token)
            .header("anthropic-beta", ANTHROPIC_BETA)
            .header("Accept", "application/json")
            .send()
            .map_err(|_| "usage get failed".to_string())?;
        let status = response.status();
        if !status.is_success() {
            // A 429 says when to come back; the back-off honours it.
            let retry = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<i64>().ok());
            return Err(match retry {
                Some(secs) => format!("usage endpoint status {} retry-after {secs}", status.as_u16()),
                None => format!("usage endpoint status {}", status.as_u16()),
            });
        }
        response
            .text()
            .map_err(|_| "usage body unreadable".to_string())
    }

    fn codex(&self) -> CodexOutcome {
        if probe_denied() {
            return CodexOutcome::Failed;
        }
        let program = match guarded_program("codex") {
            Ok(p) => p,
            Err(msg) => {
                k2_core::log_debug!("[usage] codex probe refused: {msg}");
                return CodexOutcome::Failed;
            }
        };
        match run_codex_process(&program) {
            Ok(parsed) => CodexOutcome::Ready {
                plan: parsed.plan,
                windows: parsed.windows,
            },
            Err(CodexFail::NotSignedIn) => CodexOutcome::NotSignedIn,
            Err(CodexFail::Transport(err)) => {
                k2_core::log_debug!("[usage] codex probe failed: {err}");
                CodexOutcome::Failed
            }
        }
    }

    fn grok(&self) -> GrokOutcome {
        if probe_denied() {
            return GrokOutcome::Failed;
        }
        let program = match guarded_program("grok") {
            Ok(p) => p,
            Err(msg) => {
                k2_core::log_debug!("[usage] grok probe refused: {msg}");
                return GrokOutcome::Failed;
            }
        };
        match run_grok_process(&program) {
            Ok(parsed) => GrokOutcome::Ready {
                plan: parsed.plan,
                windows: parsed.windows,
            },
            Err(GrokFail::NotSignedIn) => GrokOutcome::NotSignedIn,
            Err(GrokFail::Transport(err)) => {
                k2_core::log_debug!("[usage] grok probe failed: {err}");
                GrokOutcome::Failed
            }
        }
    }
}

fn live_claude_login() -> ClaudeLogin {
    #[cfg(target_os = "macos")]
    let keychain = read_keychain();
    #[cfg(not(target_os = "macos"))]
    let keychain: Option<String> = None;
    let files: Vec<Option<String>> = credential_file_paths()
        .iter()
        .map(|path| fs::read_to_string(path).ok())
        .collect();
    let file_refs: Vec<Option<&str>> = files.iter().map(|raw| raw.as_deref()).collect();
    login_from_sources(keychain.as_deref(), &file_refs)
}

#[cfg(target_os = "macos")]
fn read_keychain() -> Option<String> {
    let output = k2_core::bg_proc::command("security")
        .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-w"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// ── Wallet slots (Settings → LLMs, `k2 llm accounts usage`) ──────────

/// The token-refresh exchange for an idle Codex slot: the CLI's own
/// `account/read {refreshToken:true}` (no model tokens spent).
fn codex_refresh_exchange(io: &mut dyn CodexTransport) -> Result<(), CodexFail> {
    let timeout = Duration::from_secs(20);
    io.write_line(&codex_line(
        1,
        "initialize",
        json!({"clientInfo": {"name": "k2", "title": "K2", "version": "0"}}),
    )?)
    .map_err(CodexFail::Transport)?;
    let _init = io.read_matching(1, timeout).map_err(CodexFail::Transport)?;
    let initialized = serde_json::to_string(&json!({"method": "initialized", "params": {}}))
        .map_err(|e| CodexFail::Transport(e.to_string()))?;
    io.write_line(&initialized).map_err(CodexFail::Transport)?;
    io.write_line(&codex_line(2, "account/read", json!({"refreshToken": true}))?)
        .map_err(CodexFail::Transport)?;
    let msg = match io.read_matching(2, timeout) {
        Ok(m) => m,
        Err(err) if err.contains("closed") => return Err(CodexFail::NotSignedIn),
        Err(err) => return Err(CodexFail::Transport(err)),
    };
    if let Some(e) = msg.get("error") {
        let text = e.get("message").and_then(|m| m.as_str()).unwrap_or("account/read error");
        return Err(CodexFail::Transport(text.chars().take(160).collect()));
    }
    match msg.pointer("/result/account") {
        Some(a) if !a.is_null() => Ok(()),
        _ => Err(CodexFail::NotSignedIn),
    }
}

/// Have Codex refresh an idle wallet slot's token itself (`CODEX_HOME`
/// = the slot). The caller holds the wallet's Codex lock.
pub fn codex_refresh_slot(slot: &Path) -> Result<(), String> {
    if airgap_on() {
        return Err(k2_core::airgap::TEACHING.to_string());
    }
    let program = guarded_program("codex")?;
    match run_codex_process_in(&program, Some(slot), codex_refresh_exchange) {
        Ok(()) => Ok(()),
        Err(CodexFail::NotSignedIn) => Err("401 not signed in (refresh token rejected)".into()),
        Err(CodexFail::Transport(e)) => Err(e),
    }
}

/// Usage for an idle wallet slot. Same row shape as the shared cache
/// (`harness` = the tool), never written to the shared cache. The caller
/// holds the wallet's lock for that tool. `claude_token` is the slot's
/// access token (Claude only), read by the wallet store. `prev` is the
/// slot's own last reading: a failed check keeps it, with its old time
/// and the error.
pub fn probe_wallet_slot(
    tool: &str,
    slot: &Path,
    claude_token: Option<(String, Option<i64>, String)>,
    prev: Option<&HarnessUsage>,
) -> HarnessUsage {
    probe_wallet_slot_with(tool, slot, claude_token, prev, &|t| LiveIo.claude_get(t))
}

/// The Claude usage GET with an access token (the shared probe's own).
pub fn claude_usage_get(access_token: &str) -> Result<String, String> {
    LiveIo.claude_get(access_token)
}

/// [`probe_wallet_slot`] with a given Claude usage GET (tests pass a fake).
pub fn probe_wallet_slot_with(
    tool: &str,
    slot: &Path,
    claude_token: Option<(String, Option<i64>, String)>,
    prev: Option<&HarnessUsage>,
    claude_get: &dyn Fn(&str) -> Result<String, String>,
) -> HarnessUsage {
    let now = Utc::now();
    if airgap_on() {
        return HarnessUsage {
            error: None,
            account_id: None,
            attempted_at: None,
            harness: tool.to_string(),
            plan: String::new(),
            windows: Vec::new(),
            checked_at: now.to_rfc3339(),
            status: STATUS_AIRGAP.into(),
            ..Default::default()
        };
    }
    match tool {
        HARNESS_CLAUDE => {
            let login = match claude_token {
                Some((access_token, expires_at, plan)) => ClaudeLogin::Token { access_token, expires_at, plan },
                None => ClaudeLogin::Missing,
            };
            probe_claude(login, claude_get, prev, SystemTime::now(), now)
        }
        HARNESS_CODEX => {
            let outcome = match guarded_program("codex") {
                Err(_) => CodexOutcome::Failed,
                Ok(program) => match run_codex_process_in(&program, Some(slot), codex_exchange) {
                    Ok(parsed) => CodexOutcome::Ready { plan: parsed.plan, windows: parsed.windows },
                    Err(CodexFail::NotSignedIn) => CodexOutcome::NotSignedIn,
                    Err(CodexFail::Transport(_)) => CodexOutcome::Failed,
                },
            };
            probe_codex(outcome, prev, now)
        }
        HARNESS_GROK => {
            let outcome = match guarded_program("grok") {
                Err(_) => GrokOutcome::Failed,
                Ok(program) => match run_grok_process_in(&program, Some(slot)) {
                    Ok(parsed) => GrokOutcome::Ready { plan: parsed.plan, windows: parsed.windows },
                    Err(GrokFail::NotSignedIn) => GrokOutcome::NotSignedIn,
                    Err(GrokFail::Transport(_)) => GrokOutcome::Failed,
                },
            };
            probe_grok(outcome, prev, now)
        }
        other => HarnessUsage {
            error: None,
            account_id: None,
            attempted_at: None,
            harness: other.to_string(),
            plan: String::new(),
            windows: Vec::new(),
            checked_at: now.to_rfc3339(),
            status: STATUS_NOT_SUPPORTED.into(),
            ..Default::default()
        },
    }
}

#[cfg(test)]
#[path = "subscription_usage_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "subscription_usage_p5_tests.rs"]
mod p5_tests;
