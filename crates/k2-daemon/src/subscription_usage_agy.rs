//! Antigravity limits (research-antigravity-usage-v1 §4A): the person's own
//! `agy usage --json` (agy 1.5.22 or newer), beside the Claude, Codex and
//! Grok probes. A child of [`super`].
//!
//! - **The person's own agy, as the person.** The daemon runs the `agy`
//!   on its PATH with the person's own HOME and sign-in. It never calls
//!   Google's endpoints and never reads, copies or moves agy's token.
//! - **"Show Antigravity limits"** (`usageAntigravityLimits`, on by default
//!   as T3 Code, off by default on macOS until a signed-in Keychain check)
//!   gates everything here: off, agy is never launched and no
//!   row is served. Air-gap and `K2_SUBSCRIPTION_PROBE=deny` stop it too.
//! - **At most every 15 minutes, and only when something changed** (each
//!   agy launch unpacks about 1 GB): a new reading is taken when there is
//!   none, the last check didn't give numbers, agy's conversation index
//!   changed since, or a window's reset passed. `agy --version` runs once
//!   per agy binary (by its size and time).
//! - **Gemini and Claude/GPT are separate limits.** The row carries both
//!   groups' windows, and `chipGroups` gives the top bar one number each.
//! - No auto-switch at the limit: there is no Antigravity login in the
//!   wallet to switch to.
//!
//! The row is kept in its own file (`~/.k2/usage/antigravity.json`), apart
//! from the wallet-keyed subscription cache.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{HarnessUsage, UsageWindow, STATUS_NOT_SIGNED_IN, STATUS_NOT_SUPPORTED};

/// The tool name on the row (the `agy` binary), as the tokens page uses.
pub const HARNESS_AGY: &str = "agy";
/// The first agy with `agy usage`.
pub const MIN_VERSION: (u64, u64, u64) = (1, 5, 22);
/// An agy too old for `agy usage` (the row's status, shown as is).
pub const STATUS_AGY_UPDATE: &str = "Needs agy 1.5.22 or newer";
/// No `agy` on this computer: the row is not served at all.
pub const STATUS_AGY_MISSING: &str = "agy is not installed";
/// The least time between two `agy usage` runs.
pub const MIN_INTERVAL: Duration = Duration::from_secs(15 * 60);
const RUN_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_TIMEOUT: Duration = Duration::from_secs(15);
const STDOUT_CAP: usize = 256 * 1024;
const STDERR_CAP: usize = 16 * 1024;

// ── The switch ──────────────────────────────────────────────────────

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Mirror `usageAntigravityLimits` (boot).
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// A settings write or reset: mirror it, and a switch turned on checks
/// now (still at most every 15 minutes).
pub fn setting_changed(on: bool) {
    let was = ENABLED.swap(on, Ordering::Relaxed);
    if on && !was {
        kick();
    }
}

/// "Show Antigravity limits" is on. Always off in the daemon's own unit
/// tests, so a settings write in one test never starts a background agy
/// check in another; the probe's tests pass the switch in
/// ([`probe_if_due`], [`served_row`]).
pub fn enabled() -> bool {
    #[cfg(test)]
    return false;
    #[cfg(not(test))]
    ENABLED.load(Ordering::Relaxed)
}

// ── What agy says ───────────────────────────────────────────────────

/// One run of a program: exit code (`None` = killed by a signal), capped
/// stdout and stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOut {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Everything the probe does outside itself (tests swap it).
pub(crate) trait AgyIo: Send + Sync {
    /// The `agy` to run, or `None` when there is none.
    fn locate(&self) -> Option<PathBuf>;
    /// `agy --version`.
    fn version(&self, program: &Path) -> Result<RunOut, String>;
    /// `agy usage --json`.
    fn usage(&self, program: &Path) -> Result<RunOut, String>;
    /// agy's conversation index's stamp (the file and its WAL), to tell
    /// whether anything changed since the last reading.
    fn activity_stamp(&self) -> Option<String>;
}

/// `1.5.22` from `agy --version`'s output (the first `x.y.z`).
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_digit() && bytes[i - 1] != b'.') {
            let rest = &text[i..];
            let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
            let parts: Vec<&str> = rest[..end].trim_end_matches('.').split('.').collect();
            if parts.len() >= 3 {
                if let (Ok(a), Ok(b), Ok(c)) = (parts[0].parse(), parts[1].parse(), parts[2].parse()) {
                    return Some((a, b, c));
                }
            }
            i += end.max(1);
        } else {
            i += 1;
        }
    }
    None
}

/// The group a bucket belongs to: `gemini` or `3p` (Claude and GPT).
pub fn bucket_group(id: &str) -> &str {
    id.rsplit_once('-').map_or(id, |(g, _)| g)
}

fn group_label(group: &str, named: &str) -> String {
    let named = named.trim();
    if !named.is_empty() {
        return named.to_string();
    }
    match group {
        "gemini" => "Gemini".into(),
        "3p" => "Claude/GPT".into(),
        _ => "Antigravity".into(),
    }
}

/// `agy usage --json` → windows. `Err` when the answer isn't the shape we
/// know (`{status:"SUCCESS", command:{name:"usage", data:{groups:[…]}}}`).
pub fn parse_usage(stdout: &str) -> Result<Vec<UsageWindow>, String> {
    let v: Value = serde_json::from_str(stdout.trim()).map_err(|_| "agy usage did not answer JSON".to_string())?;
    if v.get("status").and_then(Value::as_str) != Some("SUCCESS") {
        return Err("agy usage did not succeed".into());
    }
    if v.pointer("/command/name").and_then(Value::as_str) != Some("usage") {
        return Err("agy usage answered another command".into());
    }
    let groups = v.pointer("/command/data/groups").and_then(Value::as_array).ok_or("agy usage gave no groups")?;
    let mut out = Vec::new();
    for g in groups {
        let gname = g.get("name").and_then(Value::as_str).unwrap_or("");
        for bkt in g.get("buckets").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
            let Some(id) = bkt.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
            let Some(left) = bkt.get("remaining_fraction").and_then(Value::as_f64).filter(|f| f.is_finite()) else { continue };
            let window = bkt.get("window").and_then(Value::as_str).unwrap_or("");
            let (kind, label, secs) = match window {
                "5h" => ("session", "5-hour".to_string(), Some(5 * 3600)),
                "weekly" => ("weekly", "Weekly".to_string(), Some(7 * 86_400)),
                _ => ("other", bkt.get("name").and_then(Value::as_str).unwrap_or("Quota").trim().to_string(), None),
            };
            // A bucket nobody has used reports its reset as the Unix epoch.
            let resets_at = bkt
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .filter(|t| t.timestamp() > 0)
                .map(|t| t.with_timezone(&Utc).to_rfc3339())
                .unwrap_or_default();
            out.push(UsageWindow {
                id: id.to_string(),
                kind: kind.into(),
                label: format!("{} · {label}", group_label(bucket_group(id), gname)),
                used: (1.0 - left).clamp(0.0, 1.0),
                resets_at,
                window_secs: secs,
                ..Default::default()
            });
        }
    }
    Ok(out)
}

fn says_sign_in(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    t.contains("please sign in") || t.contains("not signed in") || t.contains("not logged in")
}

fn says_no_usage_verb(text: &str) -> bool {
    text.contains("unexpected argument \"usage\"") || text.contains("unexpected argument 'usage'") || text.contains("unrecognized subcommand")
}

// ── The cache file ──────────────────────────────────────────────────

/// `~/.k2/usage/antigravity.json`: the last row and when it was taken.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgyCache {
    pub row: HarnessUsage,
    /// When `agy usage` last ran (success or not).
    #[serde(default)]
    pub attempted_at: String,
    /// The activity stamp when it ran.
    #[serde(default)]
    pub stamp: Option<String>,
    /// `<path>|<size>|<mtime>` of the agy binary whose version is below.
    #[serde(default)]
    pub binary: String,
    #[serde(default)]
    pub version: String,
}

pub fn cache_path() -> PathBuf {
    k2_core::paths::k2_home().join("usage").join("antigravity.json")
}

pub fn load(path: &Path) -> Option<AgyCache> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn save(path: &Path, c: &AgyCache) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("usage dir: {e}"))?;
    }
    let bytes = serde_json::to_vec_pretty(c).map_err(|e| e.to_string())?;
    k2_core::fs_atomic::atomic_write(path, &bytes).map_err(|e| format!("antigravity usage write: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn binary_key(program: &Path) -> String {
    let meta = fs::metadata(program).ok();
    let size = meta.as_ref().map_or(0, |m| m.len());
    let mtime = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    format!("{}|{size}|{mtime}", program.display())
}

// ── The probe ───────────────────────────────────────────────────────

fn row(status: &str, windows: Vec<UsageWindow>, checked_at: String) -> HarnessUsage {
    HarnessUsage {
        harness: HARNESS_AGY.into(),
        status: status.into(),
        windows,
        checked_at,
        source: "probe".into(),
        ..Default::default()
    }
}

/// Keep the last good numbers, say why this check failed.
fn failed(prev: Option<&AgyCache>, why: &str, now: DateTime<Utc>) -> HarnessUsage {
    let mut r = match prev {
        Some(p) if !p.row.windows.is_empty() && p.row.status.is_empty() => p.row.clone(),
        _ => row("", Vec::new(), String::new()),
    };
    r.error = Some(why.to_string());
    r.attempted_at = Some(now.to_rfc3339());
    r
}

/// Is a new `agy usage` run due? At most every [`MIN_INTERVAL`], and then
/// only when there's no reading, the last check gave no numbers, agy's
/// conversations changed, or a window's reset passed.
pub(crate) fn due(prev: Option<&AgyCache>, stamp: Option<&str>, now: DateTime<Utc>) -> bool {
    let Some(p) = prev else { return true };
    if let Ok(t) = DateTime::parse_from_rfc3339(&p.attempted_at) {
        if now.signed_duration_since(t.with_timezone(&Utc)) < chrono::Duration::from_std(MIN_INTERVAL).unwrap_or_default() {
            return false;
        }
    }
    if p.row.windows.is_empty() || p.row.error.is_some() || !p.row.status.is_empty() {
        return true;
    }
    if p.stamp.as_deref() != stamp {
        return true;
    }
    p.row.windows.iter().any(|w| DateTime::parse_from_rfc3339(&w.resets_at).is_ok_and(|t| t.with_timezone(&Utc) <= now))
}

/// What one probe did.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Probed {
    /// Off, air-gapped or denied: nothing ran.
    Off,
    /// Not due: nothing ran.
    NotDue,
    /// A new row was written.
    Wrote(Box<HarnessUsage>),
}

/// One probe, if due. `enabled` is the switch (passed in so tests don't
/// share the process-wide one).
pub(crate) fn probe_if_due(io: &dyn AgyIo, path: &Path, enabled: bool, now: DateTime<Utc>) -> Probed {
    if !enabled || super::airgap_on() || super::probe_denied() {
        return Probed::Off;
    }
    let prev = load(path);
    let Some(program) = io.locate() else {
        let mut c = prev.unwrap_or_default();
        if c.row.status == STATUS_AGY_MISSING {
            return Probed::NotDue;
        }
        c.row = row(STATUS_AGY_MISSING, Vec::new(), String::new());
        if let Err(e) = save(path, &c) {
            k2_core::log_debug!("[usage] agy: {e}");
        }
        return Probed::Wrote(Box::new(c.row));
    };
    let stamp = io.activity_stamp();
    // A binary that changed (installed, updated) is checked again now.
    let key = binary_key(&program);
    let same_binary = prev.as_ref().is_some_and(|p| p.binary == key);
    if same_binary && !due(prev.as_ref(), stamp.as_deref(), now) {
        return Probed::NotDue;
    }
    let mut cache = prev.clone().unwrap_or_default();
    cache.attempted_at = now.to_rfc3339();
    if !same_binary || cache.version.is_empty() {
        cache.binary = key;
        cache.version = match io.version(&program) {
            Ok(out) => parse_version(&format!("{}\n{}", out.stdout, out.stderr)).map(|(a, b, c)| format!("{a}.{b}.{c}")).unwrap_or_default(),
            Err(_) => String::new(),
        };
    }
    let old = parse_version(&cache.version).is_some_and(|v| v < MIN_VERSION);
    cache.row = if old {
        row(STATUS_AGY_UPDATE, Vec::new(), now.to_rfc3339())
    } else {
        match io.usage(&program) {
            Err(e) => failed(prev.as_ref(), &e, now),
            Ok(out) if out.code == Some(0) => match parse_usage(&out.stdout) {
                Ok(w) if w.is_empty() => row(STATUS_NOT_SUPPORTED, Vec::new(), now.to_rfc3339()),
                Ok(w) => row("", w, now.to_rfc3339()),
                Err(e) => failed(prev.as_ref(), &e, now),
            },
            Ok(out) => {
                let both = format!("{}\n{}", out.stderr, out.stdout);
                if says_sign_in(&both) {
                    row(STATUS_NOT_SIGNED_IN, Vec::new(), now.to_rfc3339())
                } else if says_no_usage_verb(&both) {
                    row(STATUS_AGY_UPDATE, Vec::new(), now.to_rfc3339())
                } else {
                    // Only the exit code: never agy's output.
                    let code = out.code.map_or("a signal".to_string(), |c| c.to_string());
                    failed(prev.as_ref(), &format!("agy usage exited {code}"), now)
                }
            }
        }
    };
    // The stamp after the run: agy writes its own files when it starts, and
    // that must not count as new activity next time.
    cache.stamp = io.activity_stamp();
    if let Err(e) = save(path, &cache) {
        k2_core::log_debug!("[usage] agy: {e}");
    }
    Probed::Wrote(Box::new(cache.row))
}

// ── Running agy ─────────────────────────────────────────────────────

struct LiveIo;

fn search_path() -> String {
    k2_core::terminal::login_path::augmented_path(&k2_core::terminal::login_path::process_path())
}

/// Read up to `cap` bytes, then drain the rest so the child never blocks.
fn read_capped(mut r: impl Read + Send + 'static, cap: usize) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = cap.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
            }
        }
        String::from_utf8_lossy(&kept).into_owned()
    })
}

fn kill_group(pid: u32) {
    #[cfg(unix)]
    // SAFETY: plain signal calls on our own child's process group.
    unsafe {
        let pgid = pid as libc::pid_t;
        if libc::killpg(pgid, libc::SIGKILL) != 0 {
            libc::kill(pgid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Run `program args…` in its own session with stdin closed, the person's
/// HOME and environment, auto-update off, output capped, and a hard
/// timeout that kills the whole process group.
pub(crate) fn run(program: &Path, args: &[&str], timeout: Duration) -> Result<RunOut, String> {
    let mut cmd = k2_core::bg_proc::command(program);
    cmd.args(args)
        .env("PATH", search_path())
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("agy did not start ({})", e.kind()))?;
    let out = read_capped(child.stdout.take().ok_or("agy stdout missing")?, STDOUT_CAP);
    let err = read_capped(child.stderr.take().ok_or("agy stderr missing")?, STDERR_CAP);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => {
                kill_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("agy {} timed out", args.first().copied().unwrap_or("")));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                kill_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("agy wait: {}", e.kind()));
            }
        }
    };
    Ok(RunOut { code: status.code(), stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

impl AgyIo for LiveIo {
    fn locate(&self) -> Option<PathBuf> {
        // The same spawn guard every agent CLI goes through: under a test
        // shim dir only a shim runs, and a test build never finds a real agy.
        let name = super::guarded_program(HARNESS_AGY).ok()?;
        let p = Path::new(&name);
        if p.is_absolute() {
            return p.is_file().then(|| p.to_path_buf());
        }
        k2_core::terminal::agent_spawn_guard::locate_on_path(&name, &search_path())
    }

    fn version(&self, program: &Path) -> Result<RunOut, String> {
        run(program, &["--version"], VERSION_TIMEOUT)
    }

    fn usage(&self, program: &Path) -> Result<RunOut, String> {
        run(program, &["usage", "--json"], RUN_TIMEOUT)
    }

    fn activity_stamp(&self) -> Option<String> {
        let dir = k2_core::paths::home_dir()?.join(".gemini").join("antigravity-cli");
        let part = |name: &str| {
            fs::metadata(dir.join(name)).ok().map(|m| {
                let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                format!("{}:{t}", m.len())
            })
        };
        let main = part("conversation_summaries.db");
        let wal = part("conversation_summaries.db-wal");
        if main.is_none() && wal.is_none() {
            return None;
        }
        Some(format!("{}/{}", main.unwrap_or_default(), wal.unwrap_or_default()))
    }
}

fn io() -> Arc<dyn AgyIo> {
    Arc::new(LiveIo)
}

fn running() -> &'static AtomicBool {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    &RUNNING
}

/// Check in the background if due (the 15-minute tick, a person opening the
/// usage menu, the switch turned on). One at a time; never waits.
pub fn kick() {
    if !enabled() || super::airgap_on() || super::probe_denied() {
        return;
    }
    if running().swap(true, Ordering::SeqCst) {
        return;
    }
    let io = io();
    let spawned = std::thread::Builder::new().name("agy-usage".into()).spawn(move || {
        let before = load(&cache_path()).map(|c| c.row);
        let got = probe_if_due(io.as_ref(), &cache_path(), true, Utc::now());
        running().store(false, Ordering::SeqCst);
        if let Probed::Wrote(r) = got {
            if before.as_ref() != Some(&*r) {
                crate::session_events::emit_subscription_usage_changed(Some(HARNESS_AGY), None, "agy");
            }
        }
    });
    if spawned.is_err() {
        running().store(false, Ordering::SeqCst);
    }
}

// ── Serving ─────────────────────────────────────────────────────────

/// The row the usage bar shows, decorated, or `None`: the switch is off,
/// air-gap is on, no check ran yet, or agy isn't installed.
pub fn served_row(path: &Path, enabled: bool, now: DateTime<Utc>) -> Option<HarnessUsage> {
    if !enabled || super::airgap_on() {
        return None;
    }
    let c = load(path)?;
    if c.row.status == STATUS_AGY_MISSING {
        return None;
    }
    Some(super::decorate_row(c.row, now, HARNESS_AGY))
}

/// One top-bar number per group (Gemini, Claude/GPT): the highest window
/// of each, by the same reset rule as every chip. Groups in the order the
/// row lists them.
pub fn chip_groups(row: &HarnessUsage, now: DateTime<Utc>) -> Vec<Value> {
    if row.status == STATUS_NOT_SIGNED_IN || row.windows.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<String> = Vec::new();
    for w in &row.windows {
        let g = bucket_group(&w.id).to_string();
        if !order.contains(&g) {
            order.push(g);
        }
    }
    order
        .iter()
        .map(|g| {
            let ws: Vec<&UsageWindow> = row.windows.iter().filter(|w| bucket_group(&w.id) == g && w.used.is_finite()).collect();
            let label = ws.first().and_then(|w| w.label.split(" · ").next()).unwrap_or("Antigravity").to_string();
            let percent = ws.iter().map(|w| super::window_percent(w, now)).max().unwrap_or(0);
            json!({ "group": g, "label": label, "percent": percent })
        })
        .collect()
}

/// The served row as JSON (`chipGroups`, and `maxPercent` the highest group).
pub fn served_json(row: &HarnessUsage, now: DateTime<Utc>) -> Value {
    let mut v = super::served_row_json(row, now);
    let groups = chip_groups(row, now);
    let max = groups.iter().filter_map(|g| g["percent"].as_i64()).max();
    if let Some(o) = v.as_object_mut() {
        o.insert("maxPercent".into(), json!(max));
        o.insert("chipGroups".into(), Value::Array(groups));
    }
    v
}

/// Add the Antigravity row to a served `/cli/usage/subscriptions` body.
pub fn with_agy(mut doc: Value) -> Value {
    let now = Utc::now();
    if let Some(r) = served_row(&cache_path(), enabled(), now) {
        if let Some(list) = doc.get_mut("harnesses").and_then(Value::as_array_mut) {
            list.push(served_json(&r, now));
        }
    }
    doc
}

/// `GET /cli/usage/antigravity`'s limits half: the switch (`on`, the stored
/// setting), the agy found (no launch: a PATH lookup and the cached
/// version) and the row.
pub fn status_json(on: bool) -> Value {
    let now = Utc::now();
    let found = io().locate();
    let c = load(&cache_path());
    let version = c.as_ref().map(|c| c.version.clone()).filter(|v| !v.is_empty());
    let supported = version.as_deref().and_then(parse_version).map(|v| v >= MIN_VERSION);
    json!({
        "enabled": on,
        // Off by default on macOS for now (a renderer says why).
        "defaultOn": k2_core::app_settings::default_antigravity_limits(),
        "agy": {
            "found": found.is_some(),
            "version": version,
            "supported": supported,
            "minVersion": format!("{}.{}.{}", MIN_VERSION.0, MIN_VERSION.1, MIN_VERSION.2),
        },
        "row": served_row(&cache_path(), on, now).map(|r| served_json(&r, now)),
        "lastRunAt": c.as_ref().map(|c| c.attempted_at.clone()).filter(|s| !s.is_empty()),
    })
}

#[cfg(test)]
#[path = "subscription_usage_agy_tests.rs"]
mod tests;
