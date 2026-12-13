//! P3 — daemon-side remote self-UPDATE for the STANDALONE `k2-daemon`
//! binary (Shape B: the bare binary that P1/P2 produce + a supervisor
//! that respawns it on exit).
//!
//! GOAL: a remote (Owner/Admin over K2 Connect) or the local CLI can
//! drive the running daemon through:
//!
//!   check  → download+verify+stage → apply (atomic swap + restart)
//!          → health-check → rollback on failure
//!
//! ROUTES (registered in `routes::dispatcher`):
//!   - `POST /cli/daemon/update/check`  → compare running version to the
//!     published `daemon-latest.json`. Read-only.
//!   - `POST /cli/daemon/update/start`  → async job (blocking pool):
//!     download this platform's artifact + `.sig2`, **verify it with the
//!     embedded update keys (`k2_release_keys::UPDATER_KEYS`, MANDATORY;
//!     prd-security-sweep-0464-v1 SS4)**, verify sha256, stage.
//!   - `GET  /cli/daemon/update/status?job_id=` → job phase/progress.
//!   - `POST /cli/daemon/update/apply`  → back up the running binary,
//!     spawn a DETACHED swap/rollback helper, then trigger the P0
//!     graceful shutdown so the supervisor respawns the NEW binary.
//!     **409 `wrong_brand`** (0.47.3, `crate::update_brand`): the staged
//!     file doesn't carry this build's brand mark (another brand's, or
//!     none). The job fails with it (`phase: failed`, the refusal as its
//!     `error`), so another apply on it answers 400 "not staged"; the
//!     answer's `hint` says to start a new update. The download stage
//!     refuses the same at `update/start` (the job fails, `error` names
//!     both brands).
//!
//! ── e2e-SMOKE-TEST-PENDING ──────────────────────────────────────────
//! The real download + atomic swap + supervisor relaunch + `/boot-status`
//! health-check + rollback are NOT exercised by the unit/integration
//! tests in this crate: they would mutate the on-disk binary, spawn a
//! detached process, and KILL the daemon. They are gated behind the SAME
//! `shutdown_tx == None` test seam as #659/#660 (`apply` returns its ack
//! and SKIPS the live shutdown trigger + helper spawn when `shutdown_tx`
//! is `None`). Everything that IS verifiable here is unit-tested:
//! manifest parse, version-compare / `available` decision, the `sig2`
//! verify (throwaway keys: dual-signed, U1-only, tampered), sha256 check,
//! and the job state machine.

use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::cli_response::CliResponse;
use k2_core::brand::PRODUCT_NAME;
use k2_core::product_name;
mod helper_first;
mod versions;
pub use versions::compare_versions;

// The update keys live in `k2_release_keys::UPDATER_KEYS` (SS4): U2 and
// the offline backup U3. The daemon never trusts the retired key U1, and
// never reads the manifest's old `sig` field (that is for installs older
// than 0.46.6).

/// The marketing version this build reports + compares against the
/// manifest. Mirrors what `/boot-status` returns.
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

// ─────────────────────────────────────────────────────────────────────
// Manifest (`daemon-latest.json`)
// ─────────────────────────────────────────────────────────────────────

/// One artifact entry in the manifest, keyed by `<os>-<arch>`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Artifact {
    /// Direct download URL for the `k2-daemon-<os>-<arch>` binary.
    pub url: String,
    /// Direct download URL for the detached minisign `.sig` made with the
    /// retired key U1. Kept in the manifest for installs older than 0.46.6;
    /// this daemon never reads it.
    pub sig: String,
    /// Lowercase hex SHA-256 of the binary (independent integrity check
    /// layered on top of the signature).
    pub sha256: String,
    /// Direct download URL for the `.sig2` (U2/U3, SS4): the only signature
    /// this daemon accepts. Absent on releases before 0.46.6.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sig2: Option<String>,
}

/// `daemon-latest.json` — the release manifest the daemon fetches to
/// decide whether an update exists.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct DaemonManifest {
    pub version: String,
    #[serde(default)]
    pub pub_date: String,
    /// Per-platform artifacts keyed by `<os>-<arch>` (e.g.
    /// `macos-aarch64`, `linux-x86_64`).
    pub artifacts: std::collections::HashMap<String, Artifact>,
    /// Optional human-readable release notes.
    #[serde(default)]
    pub notes: Option<String>,
    /// The successor block, raw (`successor_routes` verifies it); older parsers ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor: Option<serde_json::Value>,
}

impl DaemonManifest {
    /// Parse a manifest from raw bytes, returning a stable error string on
    /// malformed JSON.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|e| format!("invalid daemon-latest.json: {e}"))
    }

    /// The `<os>-<arch>` artifact for THIS running platform, if the
    /// manifest publishes one.
    pub fn artifact_for_current_platform(&self) -> Option<&Artifact> {
        self.artifacts.get(&platform_key())
    }
}

/// The `<os>-<arch>` key for THIS build, matching the publisher's naming.
///
/// `os` ∈ macos | linux | windows ; `arch` ∈ aarch64 | x86_64 | … . We
/// translate Rust's `std::env::consts` to the publisher's vocabulary
/// (`macos` rather than rustc's `target_os = "macos"` which is already
/// "macos"; we normalize anyway so the contract is explicit).
pub fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "linux" => "linux",
        "windows" => "windows",
        other => other,
    };
    let arch = std::env::consts::ARCH; // "aarch64" | "x86_64" | …
    format!("{os}-{arch}")
}

// ─────────────────────────────────────────────────────────────────────
// Version compare / `available` decision
// ─────────────────────────────────────────────────────────────────────

/// Result of `POST /cli/daemon/update/check`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CheckResult {
    pub current: String,
    pub latest: String,
    /// True iff `latest` is a STRICTLY HIGHER semver than `current` AND a
    /// downloadable artifact exists for this platform.
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Install topology of THIS host (`standalone` | `bundled-app` |
    /// `unknown`) so the renderer can route the remote-update mechanism
    /// (Shape B binary swap vs Shape A app-updater trigger) and vary copy;
    /// `update/start` routes on it server-side. PRD §3.1. Always present.
    #[serde(rename = "installKind")]
    pub install_kind: String,
    /// B4: TRUE when a strictly-newer version exists in the manifest but
    /// there is no downloadable artifact for THIS host's platform key (a
    /// Shape-B / standalone host whose `os-arch` wasn't published). This is
    /// DISTINCT from "up to date" — `available` is false (nothing to apply)
    /// but the host is NOT current. The renderer surfaces a "newer exists,
    /// no build for {platform}" message rather than folding it into "up to
    /// date". Bundled-app hosts never set this (their Tauri updater owns the
    /// download, so a missing daemon artifact is irrelevant). Default false;
    /// omitted from the wire when false so older clients ignore it cleanly.
    #[serde(rename = "newerNoArtifact", skip_serializing_if = "is_false")]
    pub newer_no_artifact: bool,
    /// 0.46.3: TRUE when a newer version exists but this host's K2 was
    /// installed by a package manager (`installKind: "package"`), so the
    /// daemon can't update itself: `available` is false and the update
    /// comes from the package manager (pacman / apt). Omitted when false.
    #[serde(rename = "newerViaPackage", skip_serializing_if = "is_false")]
    pub newer_via_package: bool,
    /// 0.46.20: a newer version of another product (0.47.0 is K5) is not an
    /// update: `available` is false and this is the line saying so.
    #[serde(rename = "otherProduct", skip_serializing_if = "Option::is_none")]
    pub other_product: Option<String>,
    /// B4: this host's platform key (`os-arch`, e.g. `linux-aarch64`) — used
    /// to name the missing build in the renderer's `newerNoArtifact` copy.
    #[serde(rename = "platform")]
    pub platform: String,
}

/// serde `skip_serializing_if` predicate for a `bool` field defaulting false.
fn is_false(b: &bool) -> bool {
    !*b
}

/// Decide whether `manifest` offers an upgrade over `current`, building
/// the `CheckResult`.
///
/// `available` rules, keyed on `install_kind`:
///   - `"standalone"` (Shape B): true ONLY when the manifest version is
///     strictly newer AND this platform has a daemon artifact (you can't
///     swap-apply what you can't download).
///   - `"bundled-app"` (Shape A): true whenever the manifest version is
///     strictly newer — the app's OWN Tauri updater (not the daemon
///     artifact) performs the download, so a missing daemon artifact must
///     NOT suppress the offer.
///   - `"unknown"`: conservative — same as standalone (require an artifact).
pub fn decide_check(current: &str, manifest: &DaemonManifest, install_kind: &str) -> CheckResult {
    let newer = compare_versions(&manifest.version, current) == std::cmp::Ordering::Greater;
    let other_product = versions::other_product(&manifest.version, newer);
    let newer = newer && other_product.is_none();
    let artifact = manifest.artifact_for_current_platform();
    let package = install_kind == crate::boot_status::INSTALL_KIND_PACKAGE;
    let available = if install_kind == "bundled-app" {
        newer
    } else if package {
        // 0.46.3: the package manager updates this host, never the daemon.
        false
    } else {
        newer && artifact.is_some()
    };
    // B4: a standalone/unknown host that's behind but has no published
    // artifact for its platform is NOT up to date — flag it distinctly so
    // the UI doesn't read it as "current". Bundled-app hosts never hit this
    // (their own updater downloads, not the daemon artifact).
    let newer_no_artifact =
        newer && artifact.is_none() && install_kind != "bundled-app" && !package;
    let newer_via_package = newer && package;
    CheckResult {
        current: current.to_string(),
        latest: manifest.version.clone(),
        available,
        notes: manifest.notes.clone(),
        url: artifact.map(|a| a.url.clone()),
        install_kind: install_kind.to_string(),
        newer_no_artifact,
        newer_via_package,
        other_product,
        platform: platform_key(),
    }
}

// ─────────────────────────────────────────────────────────────────────
// Verification — minisign + sha256
// ─────────────────────────────────────────────────────────────────────

/// The release asset a platform's daemon signature must name
/// (`file:k2-daemon-<os>-<arch>` in the signed trusted comment).
pub fn daemon_asset_name(platform: &str) -> String {
    format!("k2-daemon-{platform}")
}

/// SS4: verify a daemon update's `.sig2` with `keys` (production:
/// `k2_release_keys::UPDATER_KEYS`). MANDATORY on the update path: an
/// error is a HARD abort — the caller takes NO further action (no sha256
/// check, no staging, no swap). The signature must be prehashed, from a
/// trusted key, and its signed trusted comment must name exactly this
/// platform's daemon asset and exactly `version` (an older signed build
/// can't be served as a newer one; another release file can't be swapped
/// in as the daemon).
pub fn verify_daemon_update(
    keys: &[k2_release_keys::TrustedKey],
    bin: &[u8],
    sig2: &str,
    platform: &str,
    version: &str,
) -> Result<k2_release_keys::Verified, String> {
    k2_release_keys::verify_updater_sig_with(keys, bin, sig2, &daemon_asset_name(platform), version)
}

/// True iff the lowercase-hex SHA-256 of `data` equals `expected_hex`
/// (case-insensitive comparison). A second integrity layer on top of the
/// signature — catches a truncated download whose `.sig` somehow still
/// matched (it never would, but defense in depth is cheap).
pub fn verify_sha256(data: &[u8], expected_hex: &str) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let got = hasher.finalize();
    let got_hex = hex_encode(&got);
    got_hex.eq_ignore_ascii_case(expected_hex.trim())
}

/// Lowercase hex-encode bytes (no external hex crate dependency).
fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

// ─────────────────────────────────────────────────────────────────────
// Job state machine
// ─────────────────────────────────────────────────────────────────────

/// Lifecycle phase of an update job. The ordered happy path is
/// downloading → verifying → staged → applying → restarting → done.
/// `failed` (with `error`) and `rolled-back` are terminal off-ramps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
// `Done` is set after the restart by `reconcile_persisted_job` (0.46.3: the
// job survives the restart in `~/.k2/update/last-job.json`). `RolledBack`
// stays part of the wire contract (asserted in
// `phase_wire_strings_match_contract`) though no Rust code writes it today.
// Allow the dead-code warning rather than drop contract phases.
#[allow(dead_code)]
pub enum Phase {
    Downloading,
    Verifying,
    Staged,
    Applying,
    Restarting,
    Done,
    Failed,
    RolledBack,
}

impl Phase {
    /// The wire string for this phase (matches the `?job_id=` status
    /// contract: downloading|verifying|staged|applying|restarting|done|
    /// failed|rolled-back).
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Downloading => "downloading",
            Phase::Verifying => "verifying",
            Phase::Staged => "staged",
            Phase::Applying => "applying",
            Phase::Restarting => "restarting",
            Phase::Done => "done",
            Phase::Failed => "failed",
            Phase::RolledBack => "rolled-back",
        }
    }
}

/// A single update job's observable state. The download worker mutates it
/// through the phases; `GET …/status` snapshots it.
#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub job_id: String,
    pub phase: Phase,
    /// Target version this job is moving the daemon TO (from the manifest).
    pub target_version: String,
    /// 0.0–1.0 download progress when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    /// Bytes downloaded so far when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Absolute path the verified binary is staged at (set on `staged`).
    #[serde(skip)]
    pub staged_path: Option<PathBuf>,
    /// The version this daemon was running when the job started. After a
    /// restart, coming back on THIS version means the update did not take.
    pub from_version: String,
    /// False while `target_version` is only a placeholder: a Shape A
    /// (bundled-app) job learns its real target from the app's updater.
    pub target_known: bool,
    /// 0.46.4 (prd-app-runtime-update-continuity-v1 R1): the target
    /// version's App engine, staged beside the daemon when one is installed
    /// here (`{staged, sig, note}`); `None` = no engine on this box (or not
    /// done yet). Never blocks the daemon update.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<serde_json::Value>,
    /// Linux: the target version's k5 program, staged beside the daemon's
    /// binary (`{staged, note}`; [`crate::k5_cli_update`]). Never blocks the
    /// daemon update.
    #[serde(rename = "k5Cli", skip_serializing_if = "Option::is_none")]
    pub k5_cli: Option<serde_json::Value>,
    /// Where that verified program waits for `apply`.
    #[serde(skip)]
    pub k5_cli_staged: Option<PathBuf>,
    /// The owner asked for this older (`allowDowngrade`) or same-version
    /// (`reinstall`) target on purpose; [`prepare_apply`] refuses either
    /// without it.
    #[serde(skip)]
    pub version_override: bool,
    /// B-6: who started this job (`owner-token` or `login:<id>`), for its
    /// `update_verifications` row. `None` for a job no person started (a
    /// job read back after a restart).
    #[serde(skip)]
    pub started_by: Option<String>,
    /// B-6: when the job was made (unix ms).
    #[serde(skip)]
    pub started_at_ms: i64,
}

impl Job {
    fn new(job_id: String, target_version: String) -> Self {
        Job {
            job_id,
            phase: Phase::Downloading,
            target_version,
            progress: None,
            bytes: None,
            error: None,
            staged_path: None,
            from_version: current_version().to_string(),
            target_known: true,
            engine: None,
            k5_cli: None,
            k5_cli_staged: None,
            version_override: false,
            started_by: None,
            started_at_ms: crate::update_verifications::now_ms(),
        }
    }
}

/// Process-wide job registry. Keyed by `job_id`. A single in-flight
/// update at a time is the expected use, but the map supports more.
pub(crate) fn jobs() -> &'static StdMutex<std::collections::HashMap<String, Job>> {
    static JOBS: OnceLock<StdMutex<std::collections::HashMap<String, Job>>> = OnceLock::new();
    JOBS.get_or_init(|| StdMutex::new(std::collections::HashMap::new()))
}

/// Insert a fresh `downloading` job and return its id.
pub fn create_job(target_version: &str) -> String {
    let job_id = new_job_id();
    let job = Job::new(job_id.clone(), target_version.to_string());
    jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(job_id.clone(), job);
    job_id
}

/// The highest target version among update jobs that have a verified
/// binary staged and not yet applied: the daemon that runs after the next
/// apply. `k2 root-helper update` warns when it is newer than the helper it
/// is about to fetch.
pub fn staged_target_version() -> Option<String> {
    use k2_root_proto::version::Semver;
    jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .filter(|j| j.phase == Phase::Staged && j.target_known)
        .filter_map(|j| Semver::parse(&j.target_version).map(|v| (v, j.target_version.clone())))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, v)| v)
}

/// Snapshot a job's state for the status route.
pub fn get_job(job_id: &str) -> Option<Job> {
    jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(job_id)
        .cloned()
}

/// Apply `f` to a job in place (phase transition / progress update). No-op
/// if the job_id is unknown.
pub fn update_job<F: FnOnce(&mut Job)>(job_id: &str, f: F) {
    if let Some(job) = jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(job_id)
    {
        f(job);
    }
}

/// Transition a job to `phase`.
pub(crate) fn set_phase(job_id: &str, phase: Phase) {
    update_job(job_id, |j| j.phase = phase);
}

/// Mark a job `failed` with an error message. Terminal.
fn fail_job(job_id: &str, err: impl Into<String>) {
    let err = err.into();
    // Surface the real failure reason server-side: the host log used to be
    // silent on update failures (the root cause of the 0.39.34 sig bug going
    // undiagnosed). This logs on EVERY failure path before the job flips.
    k2_core::log_debug!("[daemon] P3 update/download — job {job_id} FAILED: {err}");
    update_job(job_id, |j| {
        j.phase = Phase::Failed;
        j.error = Some(err);
    });
}

/// Generate a short, collision-resistant job id (random hex). No uuid dep
/// needed — 16 random bytes via getrandom.
fn new_job_id() -> String {
    let mut bytes = [0u8; 16];
    // getrandom is already a daemon dep; fall back to a timestamp-derived
    // id only if the OS RNG is unavailable (never expected on macOS/Linux).
    if getrandom::getrandom(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        return format!("job-{nanos:x}");
    }
    hex_encode(&bytes)
}

// ─────────────────────────────────────────────────────────────────────
// Job state that survives the restart (0.46.3)
// ─────────────────────────────────────────────────────────────────────
//
// The job map above lives in memory, and the update restarts the daemon. A
// client that polled `status?job_id=` after the restart used to get 404 for
// a job the new daemon had never heard of, so it could not tell "updated"
// from "failed". The job that crosses the restart (apply, or a bundled-app
// job at `applying`/`restarting`) is written to `~/.k2/update/last-job.json`;
// the next daemon reads it at boot ([`reconcile_persisted_job`]), decides
// done or failed from the version it is actually running, and serves the
// verdict on the same job id.

/// `~/.k2/update/last-job.json` — the one update job in flight across a
/// restart. One file: a newer job replaces it.
fn last_job_path() -> PathBuf {
    k2_core::paths::k2_home().join("update").join("last-job.json")
}

/// The on-disk form of a job that crosses a restart.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
struct PersistedJob {
    job_id: String,
    /// Wire phase string (`restarting`, `done`, `failed`, …).
    phase: String,
    target_version: String,
    #[serde(default)]
    target_known: bool,
    from_version: String,
    #[serde(default)]
    error: Option<String>,
}

impl PersistedJob {
    fn from_job(job: &Job) -> Self {
        PersistedJob {
            job_id: job.job_id.clone(),
            phase: job.phase.as_str().to_string(),
            target_version: job.target_version.clone(),
            target_known: job.target_known,
            from_version: job.from_version.clone(),
            error: job.error.clone(),
        }
    }
}

fn read_persisted_job() -> Option<PersistedJob> {
    let raw = std::fs::read(last_job_path()).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn write_persisted_job(rec: &PersistedJob) -> std::io::Result<()> {
    let path = last_job_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_vec_pretty(rec).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(tmp, path)
}

/// Write the in-memory job `job_id` to `last-job.json`. Best effort: a
/// failed write is logged and the update still runs (the client then falls
/// back to comparing `/boot-status` versions).
fn persist_job(job_id: &str) {
    let Some(job) = get_job(job_id) else { return };
    if let Err(e) = write_persisted_job(&PersistedJob::from_job(&job)) {
        k2_core::log_debug!(
            "[daemon] P3 update — job {job_id}: could not persist across restart: {e}"
        );
    }
}

/// True when `last-job.json` holds `job_id` (so its later phases keep the
/// record current).
fn persisted_job_is(job_id: &str) -> bool {
    read_persisted_job().is_some_and(|r| r.job_id == job_id)
}

/// Set the persisted record's phase + error when it is `job_id`. Used by the
/// Linux boot verifier, which runs before the job is back in memory.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn mark_persisted_job(job_id: &str, phase: Phase, error: Option<String>) {
    let Some(mut rec) = read_persisted_job().filter(|r| r.job_id == job_id) else {
        return;
    };
    rec.phase = phase.as_str().to_string();
    rec.error = error;
    if let Err(e) = write_persisted_job(&rec) {
        k2_core::log_debug!(
            "[daemon] P3 update — job {job_id}: could not record {}: {e}",
            phase.as_str()
        );
    }
}

/// The verdict for a job that was `applying`/`restarting` when the daemon
/// went down, from the version the NEW daemon is running. Pure.
///
/// * running == target (or, target unknown, running != from) → `done`.
/// * running == from while the Linux boot verifier is still counting boots
///   → still `restarting` (it confirms or rolls back on a later boot).
/// * running == from → `failed`: the update did not install.
/// * any other version → `failed`, naming both versions.
///
/// Returns `(phase, error, target_version)`.
fn decide_after_restart(
    rec: &PersistedJob,
    running: &str,
    verifier_pending: bool,
) -> (Phase, Option<String>, String) {
    let target = rec.target_version.clone();
    if rec.target_known && running == target {
        return (Phase::Done, None, target);
    }
    if !rec.target_known && running != rec.from_version {
        // A bundled-app job whose app never named its target: any new
        // version is the update landing.
        return (Phase::Done, None, running.to_string());
    }
    if running == rec.from_version {
        if verifier_pending {
            return (Phase::Restarting, None, target);
        }
        let msg = if rec.target_known {
            format!("{PRODUCT_NAME} came back on v{running}; the update to v{target} did not install")
        } else {
            format!("{PRODUCT_NAME} came back on v{running}; the update did not install")
        };
        return (Phase::Failed, Some(msg), target);
    }
    (
        Phase::Failed,
        Some(format!("{PRODUCT_NAME} came back on v{running}, not v{target}")),
        target,
    )
}

/// Boot half of the persisted job: read `last-job.json`, settle a job that
/// was mid-restart against `running_version`, and put it back in the job map
/// so `status?job_id=` answers for it after the restart. Call once at boot,
/// after the Linux boot verifier.
pub fn reconcile_persisted_job(running_version: &str) {
    let path = last_job_path();
    let Ok(raw) = std::fs::read(&path) else {
        return; // no update crossed this restart — the common case
    };
    let Ok(mut rec) = serde_json::from_slice::<PersistedJob>(&raw) else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    let Some(mut phase) = phase_from_str(&rec.phase) else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    if matches!(phase, Phase::Applying | Phase::Restarting) {
        #[cfg(target_os = "linux")]
        let verifier_pending = pending_update_path().exists();
        #[cfg(not(target_os = "linux"))]
        let verifier_pending = false;
        let (p, error, target) = decide_after_restart(&rec, running_version, verifier_pending);
        phase = p;
        if phase == Phase::Done {
            rec.target_known = true;
        }
        rec.phase = phase.as_str().to_string();
        rec.error = error;
        rec.target_version = target;
        k2_core::log_debug!(
            "[daemon] P3 update — job {} after restart: {} (running v{running_version}, target v{}){}",
            rec.job_id,
            rec.phase,
            rec.target_version,
            rec.error.as_deref().map(|e| format!(": {e}")).unwrap_or_default()
        );
        if let Err(e) = write_persisted_job(&rec) {
            k2_core::log_debug!("[daemon] P3 update — could not record the verdict: {e}");
        }
    }
    let job = Job {
        job_id: rec.job_id.clone(),
        phase,
        target_version: rec.target_version.clone(),
        progress: None,
        bytes: None,
        error: rec.error.clone(),
        staged_path: None,
        from_version: rec.from_version.clone(),
        target_known: rec.target_known,
        engine: None,
        k5_cli: None,
        k5_cli_staged: None,
        version_override: false,
        started_by: None,
        started_at_ms: 0,
    };
    jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(rec.job_id, job);
}

/// Reset the process-global job map and serialize the calling test against
/// every other job-touching test. The returned guard MUST be bound for the
/// test's duration (`let _g = clear_jobs_for_test();`): the `jobs()` map is a
/// crate-wide singleton, so without this lock a concurrent test's reset would
/// wipe a job mid-assertion (`get_job(id)` → `None`). This lock guards the
/// job map only, not the env: a test that also needs `$HOME` takes its
/// `TempHome` (the ONE shared env lock) FIRST, then this.
#[cfg(test)]
#[must_use = "bind the returned guard for the test's duration to serialize against other job tests"]
pub(crate) fn clear_jobs_for_test() -> k2_core::test_env::SerialGuard {
    // Env lock first (see `k2_core::test_env::serial`), then the job lock.
    static TEST_LOCK: StdMutex<()> = StdMutex::new(());
    let guard = k2_core::test_env::serial(&TEST_LOCK);
    jobs().lock().unwrap_or_else(|e| e.into_inner()).clear();
    guard
}

// ─────────────────────────────────────────────────────────────────────
// Filesystem layout
// ─────────────────────────────────────────────────────────────────────

/// `~/.k2so/update/<job_id>/` — the staging dir for one job's downloaded
/// + verified artifacts. Falls back to the system temp dir if `$HOME`
/// can't be resolved.
fn job_stage_dir(job_id: &str) -> PathBuf {
    let base = k2_core::paths::k2_home_opt()
        .map(|h| h.join("update"))
        .unwrap_or_else(|| std::env::temp_dir().join("k2so-update"));
    base.join(job_id)
}

/// `~/.k2/update/backup-<ver>` — the name `apply` prefers for its copy of
/// the CURRENTLY running binary, so a failed update can put it back.
/// `<ver>` is the RUNNING (source) version: the file holds that version.
///
/// Before 0.46.13 the name used the TARGET version, so a downgrade
/// 0.46.13 → 0.46.12 saved the running 0.46.13 as `backup-0.46.12` over the
/// real 0.46.12 backup. Backups made under that naming stay where they are
/// and are still restored: every rollback reads the exact path recorded
/// when the backup was made (the Linux `pending.json`, the helper script),
/// never a name worked out from a version.
fn backup_path(running_version: &str) -> PathBuf {
    let base = k2_core::paths::k2_home_opt()
        .map(|h| h.join("update"))
        .unwrap_or_else(|| std::env::temp_dir().join("k2so-update"));
    base.join(format!("backup-{running_version}"))
}

/// Most alternates [`back_up_running_binary`] tries before it refuses.
const MAX_BACKUP_ALTERNATES: u32 = 99;

/// Copy the running binary to `plan.backup_path` (named for the running
/// version, [`backup_path`]) and point `plan.backup_path` at the file it
/// actually used.
///
/// Never overwrites a DIFFERENT binary: if that name already holds other
/// bytes (a backup made under the old target-version naming, or a different
/// build of the same version), the copy goes to `<name>.alt1`, `.alt2`, …
/// and both are kept. A file that already holds these exact bytes is reused.
/// The copy is written to a temp file and renamed into place, so a name
/// never holds half a binary.
fn back_up_running_binary(plan: &mut ApplyPlan) -> std::io::Result<()> {
    let preferred = plan.backup_path.clone();
    let dir = preferred
        .parent()
        .ok_or_else(|| std::io::Error::other("backup path has no parent dir"))?;
    let name = preferred
        .file_name()
        .ok_or_else(|| std::io::Error::other("backup path has no file name"))?
        .to_string_lossy()
        .into_owned();
    std::fs::create_dir_all(dir)?;
    for n in 0..=MAX_BACKUP_ALTERNATES {
        let candidate = if n == 0 { preferred.clone() } else { dir.join(format!("{name}.alt{n}")) };
        match std::fs::symlink_metadata(&candidate) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                copy_into_place(&plan.running_path, &candidate)?;
                plan.backup_path = candidate;
                return Ok(());
            }
            Err(e) => return Err(e),
            Ok(meta) if meta.is_file() && files_identical(&plan.running_path, &candidate)? => {
                plan.backup_path = candidate;
                return Ok(());
            }
            Ok(_) => continue,
        }
    }
    Err(std::io::Error::other(format!(
        "{} and its {MAX_BACKUP_ALTERNATES} alternates all hold other binaries",
        preferred.display()
    )))
}

/// `src` → a temp file beside `dst` → `rename` onto `dst`.
fn copy_into_place(src: &Path, dst: &Path) -> std::io::Result<()> {
    let dir = dst
        .parent()
        .ok_or_else(|| std::io::Error::other("backup path has no parent dir"))?;
    let tmp = dir.join(format!(".backup.tmp.{}", std::process::id()));
    if let Err(e) = std::fs::copy(src, &tmp).and_then(|_| std::fs::rename(&tmp, dst)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Whether two files hold the same bytes (streamed; the binaries are large).
fn files_identical(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    fn read_full(f: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(n)
    }
    if std::fs::metadata(a)?.len() != std::fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut fa, mut fb) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let (mut ba, mut bb) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let (na, nb) = (read_full(&mut fa, &mut ba)?, read_full(&mut fb, &mut bb)?);
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// HTTP handlers
// ─────────────────────────────────────────────────────────────────────

/// `POST /cli/daemon/update/check` — fetch `daemon-latest.json`, compare
/// to the running version, report whether an update is available for this
/// platform. Read-only (downloads only the small JSON manifest).
///
/// The manifest URL is resolved from the embedded default (overridable via
/// the `K2SO_DAEMON_MANIFEST_URL` env for testing/self-hosting). Network
/// I/O runs on a blocking worker (the dispatcher spawns this on
/// `spawn_blocking`).
pub fn handle_check() -> CliResponse {
    handle_check_body(b"")
}

/// What a build that never updates itself answers to `check` and `start`
/// (its brand's `[package] update_feed` is `""`: a side-by-side build,
/// brand/k5-preview, rebuilt and handed over each release). `None` when
/// it updates itself, as brand/k2 does.
pub fn updates_off_refusal() -> Option<CliResponse> {
    updates_off_refusal_for(k2_core::brand::package::AUTO_UPDATE)
}

fn updates_off_refusal_for(auto_update: bool) -> Option<CliResponse> {
    (!auto_update).then(|| CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "error": {
                "code": "updates_off",
                "hint": "this build never updates itself (its brand has no update feed); install a newer build by hand",
            }
        })
        .to_string(),
    })
}

/// `check` with its (optional) body. 0.46.3: the manifest is cached
/// ([`check_cache_ttl`], default 10 min) so a phone or a page that checks
/// often does not hit GitHub every time; `{"fresh":true}` skips the cache.
/// Any other body (or none) is ignored, as before.
pub fn handle_check_body(body: &[u8]) -> CliResponse {
    if let Some(r) = updates_off_refusal() {
        return r;
    }
    if k2_core::airgap::enabled() {
        return CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: k2_core::airgap::error_json(),
        };
    }
    let fresh = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("fresh").and_then(|f| f.as_bool()))
        .unwrap_or(false);
    let max_age = if fresh { Duration::ZERO } else { check_cache_ttl() };
    let manifest = match manifest_cached(max_age) {
        Ok(m) => m,
        Err(e) => return CliResponse::bad_request(e),
    };
    let result = decide_check(
        current_version(),
        &manifest.manifest,
        crate::boot_status::install_kind(),
    );
    let mut v = serde_json::to_value(&result).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        // When the manifest behind this answer was fetched (unix seconds).
        o.insert("checkedAt".to_string(), serde_json::json!(manifest.fetched_at));
        o.insert("successor".to_string(), crate::successor_routes::summary_json());
        // Which feed this answer came from (`stable` | `beta`).
        o.insert("channel".to_string(), serde_json::json!(update_channel().as_wire()));
    }
    CliResponse::ok_json(v.to_string())
}

/// `POST /cli/daemon/update/start` — body `{version?}`. Create a job,
/// kick off the download+verify+stage pipeline on a DETACHED blocking
/// task, and return `{job_id}` immediately. NEVER blocks the HTTP thread.
///
/// The pipeline:
///   1. fetch the manifest, resolve THIS platform's artifact (404 if the
///      requested/latest version has no artifact for us),
///   2. download the binary + `.sig2`,
///   3. **verify `.sig2` with `k2_release_keys::UPDATER_KEYS` —
///      MANDATORY** ([`verify_daemon_update`]); on any failure the job goes
///      `failed` and NOTHING else happens,
///   4. verify sha256,
///   5. write the binary into `~/.k2so/update/<job_id>/k2-daemon` (mode
///      0755) and mark the job `staged`.
/// `event_tx` is the daemon's `/events` broadcast sender, threaded in so a
/// `"bundled-app"` host can EMIT the `app:update-trigger` frame to its
/// co-located Tauri app (Shape A). `None` in the test harness ⇒ the Shape A
/// branch fails the job with the "app isn't running" reason (receiver_count
/// is 0), which is the correct observable behavior with no app attached.
/// Rollback guard (security review of SS4): a signed release older than
/// the running daemon (an old manifest replayed as "latest", or a pinned
/// old version) is refused, and so is the running version itself, unless
/// the OWNER asks for it on purpose: `allowDowngrade` for an older target,
/// `reinstall` for the same one. "Owner" = the owner token or an Owner-role
/// Connect login (hosted owners). Admins can update, never roll back. An
/// unparsable version counts as older (fail closed).
pub fn rollback_guard(
    target: &str,
    current: &str,
    allow_downgrade: bool,
    reinstall: bool,
    caller_is_owner: bool,
) -> Result<bool, CliResponse> {
    versions::product_guard(target)?;
    let older = k2_release_keys::version_older_than(target, current);
    let same = !older && !k2_release_keys::version_older_than(current, target);
    if !older && !same {
        return Ok(false);
    }
    let (asked, flag, what) = if older {
        (allow_downgrade, r#"{"allowDowngrade": true} in the update/start body"#, "older than")
    } else {
        (reinstall, r#"{"reinstall": true} in the update/start body"#, "the same as")
    };
    if !asked {
        return Err(CliResponse::bad_request(format!(
            "refusing {target}: it is {what} the running {current}. Only the owner can do that on purpose, with {flag}."
        )));
    }
    if !caller_is_owner {
        return Err(CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: serde_json::json!({ "error": format!("only the owner can install {target} over {current}") }).to_string(),
        });
    }
    Ok(true)
}

pub fn handle_start(
    body: &[u8],
    event_tx: Option<std::sync::Arc<tokio::sync::broadcast::Sender<crate::events::WireEvent>>>,
    caller_is_owner: bool,
    started_by: Option<String>,
) -> CliResponse {
    if let Some(r) = updates_off_refusal() {
        return r;
    }
    if k2_core::airgap::enabled() {
        return CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: k2_core::airgap::error_json(),
        };
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase")]
    struct Req {
        #[serde(default)]
        version: Option<String>,
        #[serde(default)]
        allow_downgrade: bool,
        #[serde(default)]
        reinstall: bool,
    }
    let req: Req = if body.is_empty() {
        Req::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(r) => r,
            Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
        }
    };

    // ── Shape selector (0.39.35) ────────────────────────────────────────
    // A "bundled-app" host CANNOT swap its own binary (it's inside a
    // signed/notarized .app); it must remote-trigger its co-located Tauri
    // updater. Branch BEFORE the daemon-manifest fetch — the bundled path
    // doesn't use daemon-latest.json at all (the app has its OWN updater
    // feed); it just needs a job + a trigger.
    if crate::boot_status::install_kind() == "bundled-app" {
        // The app's own updater offers only newer builds; a pinned older or
        // same version is still refused here.
        if let Some(v) = req.version.as_deref() {
            if let Err(r) = rollback_guard(v, current_version(), req.allow_downgrade, req.reinstall, caller_is_owner) {
                return r;
            }
        }
        return start_bundled_app_update(req.version, event_tx);
    }

    // ── Package install (0.46.3) ────────────────────────────────────────
    // A daemon a package manager installed (/usr/bin/k2-daemon from the
    // Arch package or a .deb) can't swap its own binary: the folder is not
    // writable and the package manager owns the file. Refuse before any
    // download.
    if crate::boot_status::install_kind() == crate::boot_status::INSTALL_KIND_PACKAGE {
        return package_install_refusal();
    }

    // ── Shape B (standalone) ────────────────────────────────────────────
    // Resolve the manifest synchronously enough to learn the target
    // version + reject "nothing to do" up front; the heavy download then
    // runs detached. Always a fresh fetch (it also refreshes the cache).
    let manifest = match manifest_cached(Duration::ZERO) {
        Ok(m) => m.manifest,
        Err(e) => return CliResponse::bad_request(e),
    };
    // If the caller pinned a version it must match the manifest's (we only
    // publish one latest); otherwise use the manifest version.
    let target = req.version.unwrap_or_else(|| manifest.version.clone());
    if target != manifest.version {
        return CliResponse::bad_request(format!(
            "requested version {target} != published {}",
            manifest.version
        ));
    }
    let version_override = match rollback_guard(&target, current_version(), req.allow_downgrade, req.reinstall, caller_is_owner) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let artifact = match manifest.artifact_for_current_platform() {
        Some(a) => a.clone(),
        None => {
            return CliResponse::bad_request(format!(
                "no artifact for this platform ({})",
                platform_key()
            ))
        }
    };

    let job_id = create_job(&target);
    update_job(&job_id, |j| {
        j.version_override = version_override;
        j.started_by = started_by;
    });

    // Detached worker: download + verify + stage. Runs on the blocking
    // pool so it NEVER ties up an accept-loop thread. The HTTP thread has
    // already returned `{job_id}` by the time this runs.
    let job_id_for_worker = job_id.clone();
    let version_for_worker = target.clone();
    std::thread::spawn(move || {
        run_download_stage(&job_id_for_worker, &artifact, &version_for_worker);
    });
    // R1: stage the target's App engine beside it (its own thread: the
    // signature may not be published yet, A17; the daemon never waits).
    let job_id_for_engine = job_id.clone();
    let target_for_engine = target.clone();
    std::thread::spawn(move || {
        if let Some(st) = crate::apps::engine_stage::stage_for_update(&manifest, &target_for_engine) {
            k2_core::log_debug!("[daemon] update job {job_id_for_engine}: App engine {}", st.json());
            update_job(&job_id_for_engine, |j| j.engine = Some(st.json()));
        }
    });

    CliResponse::ok_json(serde_json::json!({ "job_id": job_id }).to_string())
}

/// Shape A: remote-trigger the co-located Tauri app's OWN updater.
///
/// Flow:
///   1. Create the job (target version is best-effort — the app's updater
///      resolves the actual version from its own feed; we record what the
///      caller asked for, or the current version as a placeholder).
///   2. Confirm the app is RUNNING: 0.46.3, its own `/events` subscription
///      (`client=desktop-app`, owner token) is open
///      ([`crate::events::desktop_app_present`]); any subscriber counted
///      before, so a phone on `/events` passed for the app. If it isn't
///      open, fail the job with a clear, actionable message rather than
///      emitting a trigger nobody hears.
///   3. Emit `WireEvent { event: "app:update-trigger", payload: {job_id} }`.
///      The app re-emits it through Tauri, runs its updater, and POSTs
///      phases back to `/cli/daemon/app-update/progress` (see
///      [`handle_app_update_progress`]) so `/status` reflects them.
///   4. Return `{job_id}` immediately — the HTTP thread NEVER blocks on the
///      app-side updater.
fn start_bundled_app_update(
    requested_version: Option<String>,
    event_tx: Option<std::sync::Arc<tokio::sync::broadcast::Sender<crate::events::WireEvent>>>,
) -> CliResponse {
    // We don't know the published app version here (the app owns its feed),
    // so record the caller's request or the current version as a placeholder
    // the status route can echo until the app reports its target.
    let target_known = requested_version.is_some();
    let target = requested_version.unwrap_or_else(|| current_version().to_string());
    let job_id = create_job(&target);
    // The placeholder must not count as the target after the restart: the
    // app names the real one in `app-update/progress` (`target_version`).
    update_job(&job_id, |j| j.target_known = target_known);

    let Some(tx) = event_tx else {
        // No broadcast sender (test harness / no app wiring) ⇒ the co-located
        // app definitionally isn't reachable. Surface the same actionable
        // error the receiver_count==0 path does.
        fail_job(&job_id, app_not_running_msg());
        return CliResponse::ok_json(serde_json::json!({ "job_id": job_id }).to_string());
    };

    // 0.46.3: the desktop app's own `/events` subscription (it sends
    // `client=desktop-app`), not just any subscriber: a phone watching
    // `/events` while the app is closed must not count. The old rule is
    // behind `K2_APP_PRESENCE_ANY_SUBSCRIBER=1`.
    if !crate::events::desktop_app_present(tx.receiver_count()) {
        // The co-located app isn't running on this host.
        // Fail the job (the remote client polling /status sees a real
        // reason) but still return {job_id} so the client can read it.
        fail_job(&job_id, app_not_running_msg());
        return CliResponse::ok_json(serde_json::json!({ "job_id": job_id }).to_string());
    }

    // Emit the trigger. The app's daemon_events subscriber re-emits it via
    // Tauri; the renderer drives its updater and POSTs phases back.
    let frame = crate::events::WireEvent {
        event: "app:update-trigger".to_string(),
        payload: serde_json::json!({ "job_id": job_id }),
    };
    let _ = tx.send(frame);

    CliResponse::ok_json(serde_json::json!({ "job_id": job_id }).to_string())
}

/// The names the host's display name override is read under, newest first.
const HOSTNAME_NAMES: &[&str] = k2_core::env_names::HOSTNAME;

/// Actionable "the app isn't open" message surfaced on a bundled-app job
/// when no co-located app is listening to drive the Tauri updater.
fn app_not_running_msg() -> String {
    let host = k2_core::env_names::first_set(HOSTNAME_NAMES)
        .map(|(_, v)| v)
        .or_else(|| hostname_best_effort())
        .unwrap_or_else(|| "this host".to_string());
    format!("K2.app isn't running on {host} — open it there, or update on the machine.")
}

/// Best-effort hostname for the app-not-running message. Falls back to
/// `None` (the caller substitutes "this host") rather than failing.
fn hostname_best_effort() -> Option<String> {
    k2_core::bg_proc::command("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Map a wire phase string (sent by the app over
/// `/cli/daemon/app-update/progress`) to the [`Phase`] enum. Returns `None`
/// for an unrecognized string so the route can 400 a bad request.
pub fn phase_from_str(s: &str) -> Option<Phase> {
    match s {
        "downloading" => Some(Phase::Downloading),
        "verifying" => Some(Phase::Verifying),
        "staged" => Some(Phase::Staged),
        "applying" => Some(Phase::Applying),
        "restarting" => Some(Phase::Restarting),
        "done" => Some(Phase::Done),
        "failed" => Some(Phase::Failed),
        "rolled-back" => Some(Phase::RolledBack),
        _ => None,
    }
}

/// `POST /cli/daemon/app-update/progress` — body
/// `{ job_id, phase, progress?, error? }`. The co-located Tauri app calls
/// this at each step of its OWN updater (Shape A) so the existing
/// `/cli/daemon/update/status` poll surfaces app-side progress uniformly.
///
/// Validates the phase string (bad ⇒ 400) and the job_id (unknown ⇒ 400),
/// then maps phase→[`Phase`] and writes phase/progress/error onto the job.
///
/// 0.46.3: an optional `target_version` names the version the app's updater
/// is installing (the job only had a placeholder). From `applying` on, the
/// app is about to stop this daemon, so the job is persisted
/// ([`persist_job`]) and the next daemon settles it at boot.
pub fn handle_app_update_progress(body: &[u8]) -> CliResponse {
    #[derive(Deserialize)]
    struct Req {
        job_id: String,
        phase: String,
        #[serde(default)]
        progress: Option<f64>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        target_version: Option<String>,
    }
    let req: Req = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
    };
    let phase = match phase_from_str(&req.phase) {
        Some(p) => p,
        None => {
            return CliResponse::bad_request(format!("unknown phase '{}'", req.phase));
        }
    };
    if get_job(&req.job_id).is_none() {
        return CliResponse::bad_request(format!("unknown job_id {}", req.job_id));
    }
    update_job(&req.job_id, |j| {
        j.phase = phase;
        if let Some(p) = req.progress {
            j.progress = Some(p);
        }
        // Only overwrite error when the app actually reported one, so a
        // later non-failed phase doesn't clobber a prior message oddly;
        // the app sends `error` only with the "failed" phase.
        if req.error.is_some() {
            j.error = req.error.clone();
        }
        if let Some(v) = req.target_version.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            j.target_version = v.to_string();
            j.target_known = true;
        }
    });
    if matches!(phase, Phase::Applying | Phase::Restarting) || persisted_job_is(&req.job_id) {
        persist_job(&req.job_id);
    }
    CliResponse::ok_json(serde_json::json!({ "ok": true }).to_string())
}

/// The download → verify → stage pipeline for one job. Mutates the job's
/// phase as it goes; on ANY failure the job goes `failed` and the
/// pipeline aborts (no staging, no further action). Runs on a detached
/// worker thread spawned by [`handle_start`].
fn run_download_stage(job_id: &str, artifact: &Artifact, version: &str) {
    run_download_stage_with(k2_release_keys::UPDATER_KEYS, &fetch_bytes, job_id, artifact, version)
}

/// [`run_download_stage`] with the trusted keys and the fetch passed in
/// (tests sign with their own keys and serve the bytes from memory). B-6:
/// every outcome of the check, failures included, is written to
/// `update_verifications` once, before the job moves on or fails.
pub(crate) fn run_download_stage_with(
    keys: &[k2_release_keys::TrustedKey],
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    job_id: &str,
    artifact: &Artifact,
    version: &str,
) {
    let checked = crate::update_verifications::fetch_and_verify(keys, fetch, job_id, artifact, version);
    crate::update_verifications::record_check(job_id, version, &checked);
    let bin = match checked {
        Ok((bin, _)) => bin,
        Err(f) => return fail_job(job_id, f.error),
    };

    // Write the verified binary into the job stage dir (0755).
    let dir = job_stage_dir(job_id);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail_job(job_id, format!("create stage dir: {e}"));
    }
    let staged = dir.join("k2-daemon");
    if let Err(e) = std::fs::write(&staged, &bin) {
        return fail_job(job_id, format!("write staged binary: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755));
    }
    // Helper first on a marked box (update_routes/helper_first.rs).
    if let Err(e) = helper_first::before_stage(version) {
        return fail_job(job_id, e);
    }
    // A2: the target's k5 program, beside the daemon (Linux, 0.46.17 and
    // newer). Verified on its own; whatever happens the daemon goes on.
    let k5 = crate::k5_cli_update::stage(
        &dir,
        &platform_key(),
        version,
        &artifact.url,
        keys,
        fetch,
    );
    k2_core::log_debug!("[daemon] P3 update/download — job {job_id} k5 program: {}", k5.json());
    update_job(job_id, |j| {
        j.phase = Phase::Staged;
        j.staged_path = Some(staged.clone());
        j.k5_cli = Some(k5.json());
        j.k5_cli_staged = k5.path().map(Path::to_path_buf);
    });
    k2_core::log_debug!(
        "[daemon] P3 update/download — job {job_id} staged at {}",
        staged.display()
    );
}

/// Build the status payload for `GET /cli/daemon/update/status?job_id=`.
/// 404s an unknown job_id.
pub fn handle_status(job_id: &str) -> CliResponse {
    match get_job(job_id) {
        Some(job) => {
            let body = serde_json::json!({
                "job_id": job.job_id,
                "phase": job.phase.as_str(),
                "progress": job.progress,
                "bytes": job.bytes,
                "error": job.error,
                "target_version": job.target_version,
                // 0.46.3: what the job started from and what is running
                // now, so a client reading the job after the restart can
                // say "updated to X" or name the version it came back on.
                "from_version": job.from_version,
                "running_version": current_version(),
                // 0.46.4 (update continuity R1/R8): the staged App engine,
                // the App engine as this daemon sees it, and where the
                // re-host wave reports (S2's route).
                "engine": job.engine,
                // A2: the k5 program carried beside the daemon (Linux).
                "k5Cli": job.k5_cli,
                "appEngine": crate::apps::engine_heal::app_engine_json(),
                "appRehost": crate::apps::guarded::engine_installed().then_some(crate::apps::engine_heal::REHOST_ROUTE),
            });
            CliResponse::ok_json(body.to_string())
        }
        None => CliResponse::not_found(),
    }
}

/// Outcome of [`prepare_apply`] — everything the (live) detached helper
/// needs, computed + validated on the HTTP thread so a bad request is
/// rejected with a clean error BEFORE any process work.
#[derive(Debug, Clone)]
pub struct ApplyPlan {
    pub job_id: String,
    pub target_version: String,
    pub staged_path: PathBuf,
    pub running_path: PathBuf,
    pub backup_path: PathBuf,
}

/// Validate an `apply` request and compute the swap plan WITHOUT touching
/// any process state. Separated from [`handle_apply`] so it's unit-
/// testable: it enforces `phase == staged`, that the staged file exists,
/// and resolves the running binary's own path.
///
/// Returns `Err(CliResponse)` (the response to send) on any precondition
/// failure.
pub fn prepare_apply(job_id: &str) -> Result<ApplyPlan, CliResponse> {
    let job = get_job(job_id)
        .ok_or_else(|| CliResponse::bad_request(format!("unknown job_id {job_id}")))?;
    if job.phase != Phase::Staged {
        return Err(CliResponse::bad_request(format!(
            "job {job_id} is '{}', not 'staged' — cannot apply",
            job.phase.as_str()
        )));
    }
    let staged_path = job
        .staged_path
        .clone()
        .ok_or_else(|| CliResponse::bad_request(format!("job {job_id} has no staged binary")))?;
    if !staged_path.exists() {
        return Err(CliResponse::bad_request(format!(
            "staged binary missing at {}",
            staged_path.display()
        )));
    }
    // 0.47.3: the staged file is this build's brand (checked at download;
    // again here, from the file about to be swapped in: the stage folder
    // is under the home, which agents can write). `crate::update_brand`.
    // The job fails with it: a staged file that isn't this build's brand is
    // never applied, so another apply answers "not staged" and a new
    // update/start stages a fresh download.
    if let Err(e) = crate::update_brand::check_file("the staged daemon", &staged_path) {
        fail_job(job_id, e.clone());
        return Err(CliResponse {
            status: "409 Conflict",
            content_type: "application/json",
            body: serde_json::json!({
                "error": e,
                "code": "wrong_brand",
                "hint": "this update job has failed; start a new update (POST /cli/daemon/update/start)",
            })
            .to_string(),
        });
    }
    // Rollback guard again at apply: a staged job never swaps in an older or
    // the same version unless the owner asked for it when it started.
    if !job.version_override {
        rollback_guard(&job.target_version, current_version(), false, false, false)?;
    }
    helper_first::at_apply(&job.target_version)?;
    let running_path = std::env::current_exe()
        .map_err(|e| CliResponse::internal_error(format!("resolve current_exe: {e}")))?;
    Ok(ApplyPlan {
        job_id: job_id.to_string(),
        target_version: job.target_version.clone(),
        staged_path,
        running_path,
        // Named for the version RUNNING now (the bytes it will hold), never
        // the target: a downgrade must not overwrite the target's backup.
        backup_path: backup_path(current_version()),
    })
}

/// How long `apply` waits after its ack before it stops the tunnel (Linux)
/// and shuts down. A remote client's ack travels back through the K2
/// Connect tunnel, so give it time to drain before either goes away.
const APPLY_ACK_DRAIN_MS: u64 = 750;

/// `POST /cli/daemon/update/apply` — body `{job_id}`. Only valid when the
/// job is `staged`. Backs up the running binary, spawns a DETACHED swap/
/// rollback helper, then triggers the P0 graceful shutdown so the
/// supervisor respawns the NEW binary.
///
/// SEAM (#651-parallel): `shutdown_tx` is `Some` only in the LIVE daemon.
/// In the test harness it is `None`, so this handler returns its 200 ack
/// and SKIPS the backup + helper spawn + shutdown trigger entirely — a
/// test NEVER swaps the binary, spawns the helper, or kills the process.
/// The real swap/restart/health-check/rollback is e2e-SMOKE-TEST-PENDING.
pub fn handle_apply(
    body: &[u8],
    shutdown_tx: Option<tokio::sync::broadcast::Sender<()>>,
) -> CliResponse {
    #[derive(Deserialize)]
    struct Req {
        job_id: String,
    }
    let req: Req = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
    };

    // 0.46.3: a package-installed daemon never swaps its own binary.
    if crate::boot_status::install_kind() == crate::boot_status::INSTALL_KIND_PACKAGE {
        return package_install_refusal();
    }

    let mut plan = match prepare_apply(&req.job_id) {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    // ── TEST SEAM ──────────────────────────────────────────────────────
    // `None` ⇒ harness: assert the happy path (200 + would-apply) WITHOUT
    // backing up, spawning the helper, or killing the daemon.
    let Some(tx) = shutdown_tx else {
        return CliResponse::ok_json(
            serde_json::json!({
                "ok": true,
                "applying": true,
                "job_id": plan.job_id,
                "note": "test-seam: shutdown_tx None — no real swap/restart fired",
            })
            .to_string(),
        );
    };

    // ── LIVE PATH (e2e-smoke-test-pending) ─────────────────────────────
    // k2-ptyd P58: decided before anything stops (the session map is live).
    let agents_restart = crate::daemon_stop::agents_restart_on_update();
    // 1. Back up the running binary so we can roll back. This settles the
    // backup's final path (an `.altN` when the name holds another binary)
    // BEFORE the verifier marker / helper script record it.
    if let Err(e) = back_up_running_binary(&mut plan) {
        return CliResponse::internal_error(format!("back up running binary: {e}"));
    }
    set_phase(&plan.job_id, Phase::Applying);

    // 2. Put the new binary in place.
    //
    // LINUX (systemd): the detached-helper pattern CANNOT work. systemd's
    // default `KillMode=control-group` kills every process in the service's
    // cgroup the moment the unit restarts — `setsid()` escapes the process
    // group but NOT the cgroup, so the helper is killed before it can `mv`
    // the staged binary, the supervisor restarts the SAME OLD binary, and
    // the update silently no-ops (the user sees "nothing happened"; found
    // on a live box, 0.40.42 → this fix). So on Linux we swap IN-PROCESS,
    // right here, BEFORE the shutdown: `rename()` over a running executable
    // is legal (the running image keeps its old inode; the path now points
    // at the new binary), and the supervisor's respawn picks up the new one.
    // No helper, no cgroup, no unit-file change — works on boxes exactly as
    // they are already deployed.
    //
    // MACOS (launchd + the Tauri app): the helper genuinely is reparented to
    // init and survives, and it owns the health-check/rollback. Leave the
    // proven path alone.
    #[cfg(target_os = "linux")]
    {
        // Arm the boot-time verifier BEFORE swapping: the next daemon to
        // start reads this and either confirms the new version or restores
        // the backup after repeated failed boots (crash-loop rollback —
        // the safety net the helper used to provide).
        if let Err(e) = write_pending_update(&plan) {
            return CliResponse::internal_error(format!("arm update verifier: {e}"));
        }
        if let Err(e) = swap_in_place(&plan) {
            let _ = clear_pending_update();
            set_phase(&plan.job_id, Phase::Staged);
            return CliResponse::internal_error(format!("swap binary: {e}"));
        }
        k2_core::log_debug!(
            "[daemon] P3 update/apply — swapped {} in place (linux, pre-exit)",
            plan.running_path.display()
        );
        // A2: the k5 program beside it, now, so the next daemon's CLI heal
        // finds the version it carries. A failure keeps the old one (its
        // version check then sends the commands to the script).
        install_staged_k5_cli(&plan);
        // The swap is committed: from here this daemon is replaced. Persist
        // the job BEFORE a successor can boot (hand-off starts it right
        // below), so the new daemon serves the verdict on this job id.
        set_phase(&plan.job_id, Phase::Restarting);
        persist_job(&plan.job_id);
        // Runtime stage H: when this daemon can hand off (systemd unit with
        // the drop-in, or no supervisor), the NEW binary takes the listening
        // sockets over and adopts frpc; this one drains its live App splices
        // — nothing refused, nothing dropped. The successor runs the same
        // boot-time verifier, so a new binary that can't come up fails the
        // hand-off (this daemon keeps serving or restarts plainly) and the
        // crash-loop rollback still applies.
        if crate::handoff::capable().is_ok() {
            // A successor that never takes over leaves THIS (old) daemon
            // serving: put the old binary back and fail the job with the
            // reason, so the client says so instead of waiting for a restart
            // that never comes.
            let undo = plan.clone();
            let on_untouched: crate::handoff::OnUntouched =
                Box::new(move |why| undo_swap_after_failed_handoff(&undo, &why));
            match crate::handoff::start_with(plan.running_path.clone(), Some(tx.clone()), Some(on_untouched)) {
                Ok(()) => {
                    set_phase(&plan.job_id, Phase::Restarting);
                    k2_core::log_debug!("[daemon] P3 update/apply — handing off to the new binary");
                    let mut body = serde_json::json!({
                        "ok": true,
                        "applying": true,
                        "job_id": plan.job_id,
                        "handoff": true,
                    });
                    if let Some(restart) = agents_restart {
                        body["agents_restart"] = restart.into();
                    }
                    return CliResponse::ok_json(body.to_string());
                }
                Err(e) => k2_core::log_debug!(
                    "[daemon] P3 update/apply — hand-off refused ({e}); plain restart"
                ),
            }
        }
        // The frpc reap before shutdown_tx (Bug B defense-in-depth) runs in
        // the delayed shutdown task below, NOT here. Here it ran before this
        // handler returned, so it cut the tunnel carrying THIS request: a
        // remote client never got the apply ack, saw a dropped connection,
        // and reported "failed" for an update that went on to succeed.
    }
    #[cfg(not(target_os = "linux"))]
    if let Err(e) = spawn_swap_helper(&plan) {
        // Couldn't even launch the helper — nothing changed yet, just
        // report. The binary on disk is still the old one.
        return CliResponse::internal_error(format!("spawn swap helper: {e}"));
    }

    // 3. Trigger the P0 graceful shutdown (detached, after the ack drains)
    //    so the supervisor respawns. The helper is already waiting.
    set_phase(&plan.job_id, Phase::Restarting);
    #[cfg(not(target_os = "linux"))]
    persist_job(&plan.job_id);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(APPLY_ACK_DRAIN_MS)).await;
        // Linux: best-effort frpc reap before shutdown_tx (Bug B
        // defense-in-depth), AFTER the ack has drained through the tunnel.
        // stop_tunnel is idempotent; main shutdown calls it again — safe.
        #[cfg(target_os = "linux")]
        {
            let reap = tokio::task::spawn_blocking(|| {
                k2_core::tunnel::stop_tunnel("update apply: binary swapped, pre-shutdown reap")
            })
            .await;
            match reap {
                Ok(Ok(())) => k2_core::log_debug!(
                    "[daemon] P3 update/apply — stop_tunnel after swap (pre-shutdown reap)"
                ),
                Ok(Err(e)) => k2_core::log_debug!(
                    "[daemon] P3 update/apply — stop_tunnel after swap (best-effort): {e}"
                ),
                Err(e) => k2_core::log_debug!(
                    "[daemon] P3 update/apply — stop_tunnel join failed (best-effort): {e}"
                ),
            }
        }
        k2_core::log_debug!("[daemon] P3 update/apply — triggering graceful shutdown for swap");
        let _ = tx.send(());
    });

    let mut body = serde_json::json!({ "ok": true, "applying": true, "job_id": plan.job_id });
    // k2-ptyd P58: whether agents restart (only when ptyd is in play).
    if let Some(restart) = agents_restart {
        body["agents_restart"] = restart.into();
    }
    CliResponse::ok_json(body.to_string())
}

// ─────────────────────────────────────────────────────────────────────
// Linux in-process swap + boot-time verification (no helper process)
// ─────────────────────────────────────────────────────────────────────

/// The armed-update marker. Written BEFORE the binary is swapped, read by
/// the next daemon at boot ([`verify_pending_update`]), deleted once the
/// new version confirms itself. Its presence means "a swap is in flight".
#[cfg(target_os = "linux")]
fn pending_update_path() -> PathBuf {
    k2_home().join("update").join("pending.json")
}

#[cfg(target_os = "linux")]
fn k2_home() -> PathBuf {
    k2_core::paths::k2_home_opt().unwrap_or_else(|| k2_core::paths::home_in_use("/"))
}

#[cfg(target_os = "linux")]
#[derive(Serialize, Deserialize, Debug, Clone)]
struct PendingUpdate {
    job_id: String,
    target_version: String,
    running_path: PathBuf,
    backup_path: PathBuf,
    /// Boots observed since the swap. Incremented by the STARTING daemon
    /// before it does anything risky, so a binary that crash-loops still
    /// counts its attempts and gets rolled back.
    boots: u32,
    /// k2-ptyd P62: the version that armed the marker — the binary a
    /// rollback restores. `None`: armed by a daemon before 0.46.4.
    #[serde(default)]
    from_version: Option<String>,
}

#[cfg(target_os = "linux")]
fn write_pending_update(plan: &ApplyPlan) -> std::io::Result<()> {
    let path = pending_update_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let pending = PendingUpdate {
        job_id: plan.job_id.clone(),
        target_version: plan.target_version.clone(),
        running_path: plan.running_path.clone(),
        backup_path: plan.backup_path.clone(),
        boots: 0,
        from_version: Some(env!("CARGO_PKG_VERSION").to_string()),
    };
    let json = serde_json::to_vec_pretty(&pending)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(tmp, path)
}

#[cfg(target_os = "linux")]
fn clear_pending_update() -> std::io::Result<()> {
    match std::fs::remove_file(pending_update_path()) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// Replace the running binary with the staged one, atomically.
///
/// `rename(2)` over a live executable is legal on Linux — the running
/// process keeps the old inode open, while the path resolves to the new
/// file for the supervisor's next spawn. The temp copy is written INTO THE
/// TARGET'S OWN DIRECTORY so the rename is same-filesystem (the staging dir
/// may live on a different mount).
#[cfg(target_os = "linux")]
fn swap_in_place(plan: &ApplyPlan) -> std::io::Result<()> {
    replace_binary(&plan.staged_path, &plan.running_path)
}

/// Copy `src` over `dst` atomically: an executable temp copy in `dst`'s own
/// directory, then `rename(2)`. A failure leaves `dst` as it was.
#[cfg(target_os = "linux")]
fn replace_binary(src: &Path, dst: &Path) -> std::io::Result<()> {
    let dir = dst
        .parent()
        .ok_or_else(|| std::io::Error::other("running binary has no parent dir"))?;
    let tmp = dir.join(format!(".k2-daemon.new.{}", std::process::id()));

    std::fs::copy(src, &tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    // Atomic: after this the path points at the new binary. A failure here
    // leaves the OLD binary intact (the caller reports and stays staged).
    if let Err(e) = std::fs::rename(&tmp, dst) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// A2: rename the job's staged k5 program over the one beside the running
/// daemon, and say so in the job's `k5Cli` field.
#[cfg(target_os = "linux")]
fn install_staged_k5_cli(plan: &ApplyPlan) {
    let Some(staged) = get_job(&plan.job_id).and_then(|j| j.k5_cli_staged) else {
        return;
    };
    let field = match crate::k5_cli_update::install_beside(&staged, &plan.running_path) {
        Ok(at) => {
            k2_core::log_debug!("[daemon] P3 update/apply — k5 program in place at {}", at.display());
            serde_json::json!({ "staged": true, "installed": true })
        }
        Err(e) => {
            k2_core::log_debug!("[daemon] P3 update/apply — k5 program not put in place: {e}");
            serde_json::json!({ "staged": true, "installed": false, "note": format!("k5 program not put in place: {e}") })
        }
    };
    update_job(&plan.job_id, |j| j.k5_cli = Some(field));
}

/// The hand-off to the swapped-in binary failed before it took anything
/// over (it never said HELLO: it crashed, couldn't load, or took longer than
/// the hand-off waits), so THIS daemon — still the old version — keeps
/// serving. Before nothing else happened: the job sat at
/// `restarting`, the client waited ten minutes for a restart that never
/// came, and the next restart (any time later) would quietly start the
/// binary that had just failed to. Now: put the old binary back at the boot
/// path, disarm the boot verifier, and fail the job with the reason, which
/// the client shows. If the old binary can't be put back, the verifier stays
/// armed (the next restart tries the new one, and rolls back if it
/// crash-loops) and the job says so.
#[cfg(target_os = "linux")]
fn undo_swap_after_failed_handoff(plan: &ApplyPlan, why: &str) {
    let from = current_version();
    let target = &plan.target_version;
    let error = match replace_binary(&plan.backup_path, &plan.running_path) {
        Ok(()) => {
            if let Err(e) = clear_pending_update() {
                k2_core::log_debug!("[daemon] P3 update/apply — could not disarm the update verifier: {e}");
            }
            format!("v{target} did not start ({why}); {PRODUCT_NAME} stays on v{from}")
        }
        Err(e) => format!(
            "v{target} did not start ({why}), and v{from} could not be put back ({e}); \
             the next restart tries v{target} again and rolls back if it can't start"
        ),
    };
    fail_job(&plan.job_id, error);
    persist_job(&plan.job_id);
}

/// Boot-time half of the Linux update path. Called EARLY in daemon startup
/// (before any risky init) so that a new binary which crash-loops still
/// increments its attempt count and eventually gets rolled back.
///
/// * new version matches the target  → success: clear the marker.
/// * still the old version after `MAX_BOOTS` → the swap didn't take (or the
///   new binary can't run): restore the backup so the supervisor's next
///   restart brings the KNOWN-GOOD binary back.
///
/// Returns `true` if it restored a backup (caller should exit so the
/// supervisor respawns the old binary).
#[cfg(target_os = "linux")]
pub fn verify_pending_update(running_version: &str) -> bool {
    const MAX_BOOTS: u32 = 3;

    let path = pending_update_path();
    let Ok(raw) = std::fs::read(&path) else {
        return false; // no update in flight — the overwhelmingly common case
    };
    let Ok(mut pending) = serde_json::from_slice::<PendingUpdate>(&raw) else {
        let _ = clear_pending_update();
        return false;
    };

    if running_version == pending.target_version {
        k2_core::log_debug!(
            "[daemon] update verified: now running {} — clearing pending marker",
            running_version
        );
        let _ = clear_pending_update();
        set_phase(&pending.job_id, Phase::Done);
        return false;
    }

    pending.boots += 1;
    if pending.boots < MAX_BOOTS {
        k2_core::log_debug!(
            "[daemon] pending update to {} not yet active (running {}, boot {}/{})",
            pending.target_version,
            running_version,
            pending.boots,
            MAX_BOOTS
        );
        if let Ok(json) = serde_json::to_vec_pretty(&pending) {
            let _ = std::fs::write(&path, json);
        }
        return false;
    }

    // Out of attempts: put the known-good binary back.
    k2_core::log_debug!(
        "[daemon] update to {} FAILED after {} boots — restoring backup {}",
        pending.target_version,
        pending.boots,
        pending.backup_path.display()
    );
    // k2-ptyd P62: a binary before the first adopting release can't take
    // the surviving agent sessions back, and would resume their
    // conversations a second time. End them before putting it back.
    if pending.backup_path.exists() && crate::daemon_stop::is_pre_adoption(pending.from_version.as_deref()) {
        let n = crate::daemon_stop::end_ptyd_sessions_for_downgrade();
        if n > 0 {
            k2_core::log_debug!("[daemon] rollback to a pre-adoption daemon: ended {n} k2-ptyd agent session(s) first");
        }
    }
    // 0.47.3: the backup goes back only when it is this build's brand
    // (`crate::update_brand`; it sits under the home, which agents can
    // write). Refused, the binary that is running now stays.
    let brand_ok = match crate::update_brand::check_file("the backup", &pending.backup_path) {
        Ok(()) => true,
        Err(e) => {
            k2_core::log_debug!("[daemon] update to {}: {e}; the running binary stays", pending.target_version);
            false
        }
    };
    let restored = brand_ok
        && pending.backup_path.exists()
        && std::fs::copy(&pending.backup_path, &pending.running_path).is_ok();
    let _ = clear_pending_update();
    set_phase(&pending.job_id, Phase::Failed);
    // The job is not in memory yet at this point of boot: record the real
    // reason on the persisted job so the client reads it after the restart.
    mark_persisted_job(
        &pending.job_id,
        Phase::Failed,
        Some(format!(
            "v{} did not start after {} tries; {}",
            pending.target_version,
            pending.boots,
            if restored {
                "the previous version was put back"
            } else {
                "the previous version could not be put back"
            }
        )),
    );
    restored
}

/// Spawn the DETACHED swap/rollback helper process.
///
/// NOT COMPILED ON LINUX: there the daemon swaps in-process before exiting
/// (see `swap_in_place`) because systemd's cgroup kill would reap this
/// helper before it could run.
#[cfg(not(target_os = "linux"))]
///
/// e2e-SMOKE-TEST-PENDING — this is only reached on the LIVE path (never
/// in tests, which take the `shutdown_tx == None` seam in [`handle_apply`]).
///
/// CONTRACT the helper implements (a tiny shell program, generated here so
/// it survives the daemon dying — same detached pattern as the app's
/// relaunch helper):
///   1. Poll until the running daemon's PID has exited (the graceful
///      shutdown is in flight).
///   2. `mv <staged> <running>` — an atomic rename on the SAME volume
///      (the stage dir is under `~/.k2so`, the running binary is wherever
///      the supervisor launches it; if they straddle volumes the helper
///      falls back to copy+fsync+rename-temp).
///   3. Let the supervisor (launchd KeepAlive / systemd Restart=always)
///      respawn the new binary; poll `/boot-status` until
///      `version == target && phase == ready`, up to a timeout.
///   4. On timeout/failure: restore `<backup>` onto `<running>`, let the
///      supervisor restart the OLD binary, and mark the job `rolled-back`.
///
/// We write the helper as a self-contained shell script into the job dir
/// and `setsid`-detach it so it has no controlling terminal and is
/// reparented to init when the daemon dies.
fn spawn_swap_helper(plan: &ApplyPlan) -> std::io::Result<()> {
    let script = render_swap_helper_script(plan);
    let helper = plan
        .staged_path
        .parent()
        .unwrap_or(Path::new("/tmp"))
        .join("swap-helper.sh");
    std::fs::write(&helper, script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755))?;
    }
    // Detach: new session, no stdio inherited, so it survives the daemon's
    // exit. `setsid` reparents it to init.
    let mut cmd = k2_core::bg_proc::command("/bin/sh");
    cmd.arg(&helper)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                // Detach from the daemon's process group / session.
                libc::setsid();
                Ok(())
            });
        }
    }
    cmd.spawn()?;
    Ok(())
}

/// Render the detached swap/rollback shell helper for `plan`. Factored out
/// (pure string-building) so its shape is inspectable in a unit test
/// without spawning anything.
#[cfg(not(target_os = "linux"))]
fn render_swap_helper_script(plan: &ApplyPlan) -> String {
    let pid = std::process::id();
    let staged = plan.staged_path.display();
    let running = plan.running_path.display();
    let backup = plan.backup_path.display();
    let port = daemon_port_hint();
    let target = &plan.target_version;
    // The script is intentionally dependency-light POSIX sh.
    format!(
        r#"#!/bin/sh
# P3 daemon swap/rollback helper — detached; survives the daemon exit.
# Generated by k2-daemon update/apply. e2e-smoke-test-pending.
set -u
DAEMON_PID={pid}
STAGED="{staged}"
RUNNING="{running}"
BACKUP="{backup}"
PORT="{port}"
TARGET="{target}"

# 1. Wait for the old daemon to exit (graceful shutdown in flight).
i=0
while kill -0 "$DAEMON_PID" 2>/dev/null; do
  i=$((i+1)); [ "$i" -ge 100 ] && break; sleep 0.1
done

# 2. Atomic swap (same-volume rename; fall back to cp if cross-volume).
if ! mv -f "$STAGED" "$RUNNING" 2>/dev/null; then
  cp -f "$STAGED" "$RUNNING" || exit 1
fi
chmod 0755 "$RUNNING" 2>/dev/null

# 3. Supervisor (launchd/systemd) respawns the new binary. Health-check.
ok=0
i=0
while [ "$i" -lt 60 ]; do
  i=$((i+1)); sleep 1
  body=$(curl -fsS --noproxy '*' "http://127.0.0.1:$PORT/boot-status" 2>/dev/null) || continue
  echo "$body" | grep -q "\"version\":\"$TARGET\"" || continue
  echo "$body" | grep -q "\"phase\":\"ready\"" || continue
  ok=1; break
done

# 4. Rollback on failure: restore the backup, let the supervisor restart.
if [ "$ok" -ne 1 ]; then
  cp -f "$BACKUP" "$RUNNING" 2>/dev/null
  chmod 0755 "$RUNNING" 2>/dev/null
fi
exit 0
"#,
    )
}

/// Best-effort read of the daemon's bound port from `~/.k2so/daemon.port`
/// for the helper's health-check. Defaults to a placeholder the helper
/// tolerates if unreadable (the health-check just won't match → rollback,
/// which is the safe direction).
#[cfg(not(target_os = "linux"))]
fn daemon_port_hint() -> String {
    k2_core::paths::k2_home_opt()
        .map(|h| h.join("daemon.port"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "0".to_string())
}

// ─────────────────────────────────────────────────────────────────────
// Network + config
// ─────────────────────────────────────────────────────────────────────

/// Default GitHub ping URL for `POST /cli/daemon/update/check`.
///
/// Compiled **out** of `--features airgap` so a custom/enterprise daemon
/// cannot phone GitHub for update availability (`strings` will not find
/// this URL). Cloud / GitHub-shipped daemons keep it.
#[cfg(not(feature = "airgap"))]
const DEFAULT_MANIFEST_URL: &str = k2_core::brand::DAEMON_FEED_URL;

/// The `daemon-latest.json` URL. Overridable via `K5_DAEMON_MANIFEST_URL`,
/// `K2_DAEMON_MANIFEST_URL` or `K2SO_DAEMON_MANIFEST_URL`, read in that
/// order (self-hosting / tests). The default points at the public release
/// channel; P1 owns the canonical value, so this is a placeholder the
/// parent reconciles.
fn manifest_url() -> String {
    // Prefer the K2-named override; fall back to the legacy K2SO_ name so
    // existing self-hosted setups keep working. Default points at the NEW
    // repo (k2_core::brand::RELEASE_REPO) where release.sh publishes daemon-latest.json.
    // An airgap-tagged build has no default URL — env override still exists
    // for tests, but `handle_check` refuses before fetch because air-gap is
    // baked on.
    if let Some((_, u)) = k2_core::env_names::first_set(k2_core::env_names::DAEMON_MANIFEST_URL) {
        return u;
    }
    #[cfg(feature = "airgap")]
    {
        String::new()
    }
    #[cfg(not(feature = "airgap"))]
    {
        manifest_url_for(update_channel())
    }
}

/// The daemon's pointer for `channel`: the beta feed's `daemon-latest.json`
/// (brand k5, `k2_core::update_channel`), else the stable one, exactly as
/// before the switch existed.
#[cfg(not(feature = "airgap"))]
fn manifest_url_for(channel: k2_core::update_channel::Channel) -> String {
    match (channel, k2_core::update_channel::beta_daemon_feed()) {
        (k2_core::update_channel::Channel::Beta, Some(beta)) => beta,
        _ => DEFAULT_MANIFEST_URL.to_string(),
    }
}

/// Which feed this daemon's updates come from: beta when "Get beta
/// updates" is on (the `betaUpdates` setting, or an rc build that leaves
/// it unset) and the brand has a beta channel; stable otherwise.
pub fn update_channel() -> k2_core::update_channel::Channel {
    channel_for(k2_core::app_settings::load().beta_updates, current_version(), crate::boot_status::install_kind())
}

/// [`update_channel`] for an install of `kind`: a package install (apt,
/// dnf, pacman) is always stable, whatever the setting says; its updates
/// come from the package manager, which has no beta channel.
fn channel_for(stored: Option<bool>, running: &str, kind: &str) -> k2_core::update_channel::Channel {
    if kind == crate::boot_status::INSTALL_KIND_PACKAGE {
        return k2_core::update_channel::Channel::Stable;
    }
    k2_core::update_channel::channel(stored, running)
}

/// Blocking HTTP GET returning the body bytes. Reuses the daemon's
/// existing `reqwest` blocking client (already a dep for Claude Auth).
/// Connect is bounded at 15s; the full request (body) is budgeted at
/// 5 minutes so a large daemon binary can finish without a hung TCP
/// handshake holding the job forever.
fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    fetch_bytes_sourced(url).map(|(bytes, _)| bytes)
}

/// [`fetch_bytes`], and where the bytes came from. Brand k5 only: when
/// `url` (a feed pointer or a release file on its own download host)
/// doesn't answer, the same file from the K5 repo's GitHub releases
/// (`k2_core::update_fallback`). Every check after the fetch is the
/// caller's, the same for both. Other brands: the primary alone, as before.
fn fetch_bytes_sourced(url: &str) -> Result<(Vec<u8>, k2_core::update_fallback::Source), String> {
    use k2_core::update_fallback as fb;
    // The beta feed and the GitHub release files its manifests name (brand
    // k5): one fetch with the GitHub rules (https, the release repo's
    // download paths and GitHub's asset hosts only), no fallback. Every
    // check after the fetch is the stable path's.
    if k2_core::update_channel::AVAILABLE && k2_core::update_channel::beta_url_allowed(url) {
        return fetch_once_by(url, FetchRule::Beta).map(|b| (b, fb::Source::Primary)).map_err(|f| f.message().to_string());
    }
    let got = fb::fetch_with_fallback(url, fb::fallback_for, |u| fetch_once(u, false), |u| fetch_once(u, true))?;
    if got.1 == fb::Source::GithubFallback {
        k2_core::log_debug!("[daemon/update] {url}: fetched from the github fallback");
    }
    Ok(got)
}

/// One GET. `fallback`: redirects only to the release repo's download
/// paths and GitHub's asset hosts, https only; the primary keeps its
/// redirect rule (any, at most 10). The error strings are the ones
/// `fetch_bytes` always gave.
fn fetch_once(url: &str, fallback: bool) -> Result<Vec<u8>, k2_core::update_fallback::FetchFail> {
    fetch_once_by(url, if fallback { FetchRule::Fallback } else { FetchRule::Primary })
}

/// Which redirects a fetch follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchRule {
    /// Any, at most 10 (the brand's own feed and download host).
    Primary,
    /// The GitHub fallback's: the release repo's download paths and
    /// GitHub's asset hosts, https only.
    Fallback,
    /// The beta feed's: its pointers, the release repo's release files and
    /// GitHub's asset hosts, https only.
    Beta,
}

fn fetch_once_by(url: &str, rule: FetchRule) -> Result<Vec<u8>, k2_core::update_fallback::FetchFail> {
    use k2_core::update_fallback::{fallback_redirect_allowed, FetchFail};
    let strict = |allowed: fn(&str) -> bool, why: &'static str| {
        reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if allowed(attempt.url().as_str()) {
                attempt.follow()
            } else {
                attempt.error(why)
            }
        })
    };
    let redirect = match rule {
        FetchRule::Fallback => strict(fallback_redirect_allowed, "redirected off the release repo's GitHub downloads"),
        FetchRule::Beta => strict(k2_core::update_channel::beta_redirect_allowed, "redirected off the beta feed's GitHub downloads"),
        // GitHub release assets 302 → a CDN host; follow redirects so the
        // .sig / binary URLs resolve to their final location.
        FetchRule::Primary => reqwest::redirect::Policy::limited(10),
    };
    let https_only = rule != FetchRule::Primary;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .https_only(https_only)
        .redirect(redirect)
        .build()
        .map_err(|e| FetchFail::Answered(format!("build http client: {e}")))?;
    let resp = client
        .get(url)
        .send()
        .map_err(|e| FetchFail::Unanswered(format!("request failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(FetchFail::from_status(resp.status().as_u16(), format!("http status {}", resp.status())));
    }
    resp.bytes()
        .map(|b| b.to_vec())
        .map_err(|e| FetchFail::Unanswered(format!("read body: {e}")))
}

// ─────────────────────────────────────────────────────────────────────
// Package installs (0.46.3)
// ─────────────────────────────────────────────────────────────────────

/// The refusal `start` / `apply` send on a package-installed host. 409:
/// the request is fine, this host just isn't updated this way.
fn package_install_refusal() -> CliResponse {
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "error": concat!("This ", product_name!(), " was installed by a package manager, so it can't update itself. \
                      Update it with the package manager on that machine (for example \
                      `sudo pacman -Syu k2` on Arch, or `sudo apt upgrade` for a .deb)."),
            "code": "package_install",
            "installKind": crate::boot_status::INSTALL_KIND_PACKAGE,
        })
        .to_string(),
    }
}

// ─────────────────────────────────────────────────────────────────────
// Manifest cache + latestKnown (0.46.3)
// ─────────────────────────────────────────────────────────────────────
//
// `check` used to fetch `daemon-latest.json` from GitHub on every call, and
// nothing below Admin could learn that an update exists. Now:
//
//   - one in-memory manifest cache: `check` reuses a fetch younger than
//     [`check_cache_ttl`] (default 10 min, `{"fresh":true}` skips it);
//     `start` always fetches fresh and refreshes the cache;
//   - every real fetch records `latestKnown` ({version, checkedAt}) in
//     memory and in `~/.k2/update/latest-known.json`;
//   - a background thread refreshes it at most once a day (also across
//     restarts: a recent file is not refetched), starting a few minutes
//     after boot — never on the boot path, never with air-gap on;
//   - `GET /cli/daemon/update/latest` (Member) reads it. It never fetches.

/// Env override for the `check` cache, in seconds (`0` = no cache).
pub const CHECK_CACHE_ENV: &str = "K2_UPDATE_CHECK_CACHE_SECS";
const CHECK_CACHE_DEFAULT: Duration = Duration::from_secs(10 * 60);
/// The background `latestKnown` refresh runs at most this often.
pub const LATEST_KNOWN_MAX_AGE: Duration = Duration::from_secs(24 * 3600);
/// First background refresh after boot (off the boot path).
const LATEST_KNOWN_FIRST_DELAY: Duration = Duration::from_secs(5 * 60);
/// Retry gap after a failed background refresh.
const LATEST_KNOWN_RETRY: Duration = Duration::from_secs(6 * 3600);

/// How long `check` reuses a manifest fetch.
pub fn check_cache_ttl() -> Duration {
    std::env::var(CHECK_CACHE_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(CHECK_CACHE_DEFAULT)
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A manifest and when it was fetched (unix seconds).
#[derive(Debug, Clone)]
pub struct CachedManifest {
    pub manifest: DaemonManifest,
    pub fetched_at: u64,
    /// The manifest URL it came from: a changed URL (self-hosting, tests)
    /// never reuses another URL's manifest.
    pub url: String,
}

fn manifest_cache() -> &'static StdMutex<Option<CachedManifest>> {
    static C: OnceLock<StdMutex<Option<CachedManifest>>> = OnceLock::new();
    C.get_or_init(|| StdMutex::new(None))
}

/// The manifest, from the cache when it is younger than `max_age`, else
/// fetched (and cached, and recorded as `latestKnown`). `Duration::ZERO`
/// always fetches. Errors are the strings `check` / `start` answered with
/// before (`fetch manifest: …` / `invalid daemon-latest.json: …`).
pub fn manifest_cached(max_age: Duration) -> Result<CachedManifest, String> {
    let now = now_unix();
    let url = manifest_url();
    if !max_age.is_zero() {
        let cache = manifest_cache().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(c) = cache.as_ref() {
            if c.url == url && now.saturating_sub(c.fetched_at) < max_age.as_secs() {
                return Ok(c.clone());
            }
        }
    }
    let (bytes, source) = fetch_bytes_sourced(&url).map_err(|e| format!("fetch manifest: {e}"))?;
    let manifest = DaemonManifest::parse(&bytes)?;
    if k2_core::update_channel::is_beta_feed_url(&url) {
        // The beta feed is on GitHub, which holds K2's releases too.
        k2_core::update_channel::check_beta_manifest_version(&manifest.version)
            .map_err(|e| format!("invalid daemon-latest.json: {e}"))?;
    }
    if source == k2_core::update_fallback::Source::GithubFallback {
        // GitHub holds K2's releases too: a manifest from there must name
        // a K5 version, whatever else it says.
        k2_core::update_fallback::check_fallback_manifest_version(&manifest.version)
            .map_err(|e| format!("invalid daemon-latest.json: {e}"))?;
    }
    if k2_core::update_fallback::ENABLED {
        k2_core::log_debug!("[daemon/update] daemon-latest.json {} from {}", manifest.version, source.label(&url));
    }
    crate::successor_routes::record_from_manifest_bytes(&bytes); // never fails the fetch
    let fresh = CachedManifest { manifest, fetched_at: now, url };
    *manifest_cache().lock().unwrap_or_else(|p| p.into_inner()) = Some(fresh.clone());
    record_latest_known(&LatestKnown {
        version: fresh.manifest.version.clone(),
        checked_at: now,
    });
    Ok(fresh)
}

/// Forget the cached manifest and `latestKnown` (tests).
#[cfg(test)]
fn clear_manifest_cache_for_test() {
    *manifest_cache().lock().unwrap_or_else(|p| p.into_inner()) = None;
    *latest_known_mem().lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// The newest published version this daemon has seen, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatestKnown {
    pub version: String,
    /// Unix seconds of the fetch that saw it.
    #[serde(rename = "checkedAt")]
    pub checked_at: u64,
}

fn latest_known_mem() -> &'static StdMutex<Option<LatestKnown>> {
    static L: OnceLock<StdMutex<Option<LatestKnown>>> = OnceLock::new();
    L.get_or_init(|| StdMutex::new(None))
}

/// `~/.k2/update/latest-known.json`.
fn latest_known_path() -> PathBuf {
    k2_core::paths::k2_home().join("update").join("latest-known.json")
}

/// Remember `k` in memory and on disk (atomic, best-effort: a failed write
/// only means the next boot fetches once more).
fn record_latest_known(k: &LatestKnown) {
    *latest_known_mem().lock().unwrap_or_else(|p| p.into_inner()) = Some(k.clone());
    let path = latest_known_path();
    let Some(dir) = path.parent() else { return };
    if let Err(e) = std::fs::create_dir_all(dir) {
        k2_core::log_debug!("[daemon/update] latest-known: create {}: {e}", dir.display());
        return;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec(k).unwrap_or_default();
    if let Err(e) = std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, &path)) {
        let _ = std::fs::remove_file(&tmp);
        k2_core::log_debug!("[daemon/update] latest-known: write {}: {e}", path.display());
    }
}

/// The last `latestKnown`: this process's, else the file from an earlier
/// run, else `None`. No network.
pub fn read_latest_known() -> Option<LatestKnown> {
    if let Some(k) = latest_known_mem().lock().unwrap_or_else(|p| p.into_inner()).clone() {
        return Some(k);
    }
    let raw = std::fs::read(latest_known_path()).ok()?;
    let k: LatestKnown = serde_json::from_slice(&raw).ok()?;
    if k.version.trim().is_empty() {
        return None;
    }
    *latest_known_mem().lock().unwrap_or_else(|p| p.into_inner()) = Some(k.clone());
    Some(k)
}

/// `GET /cli/daemon/update/latest` (Member) — the cheap "is there an
/// update?" signal: `{current, installKind, latestKnown: {version,
/// checkedAt, newer} | null}`. Never fetches; `latestKnown` is null until
/// a check (or the daily background refresh) has run.
pub fn handle_latest_known() -> CliResponse {
    CliResponse::ok_json(latest_known_value().to_string())
}

/// [`handle_latest_known`]'s body as JSON. Never fetches: memory, else
/// `latest-known.json`. The SOC 2 report card reads it in-process
/// (`compliance_reads::LiveReads`).
pub fn latest_known_value() -> serde_json::Value {
    let current = current_version();
    let latest = read_latest_known().map(|k| {
        serde_json::json!({
            "version": k.version,
            "checkedAt": k.checked_at,
            "newer": versions::newer_update(&k.version, current),
        })
    });
    serde_json::json!({
        "current": current,
        "installKind": crate::boot_status::install_kind(),
        "latestKnown": latest,
        "successor": crate::successor_routes::summary_json(),
        "channel": update_channel().as_wire(),
    })
}

/// `GET /cli/daemon/update/channel` (Member) — "Get beta updates" as this
/// daemon reads it: `{channel, beta, set, default, available, appliesHere,
/// installKind}`. `beta` is what the updaters use; `set` whether a person
/// chose (`betaUpdates` in the file), else `default` (on in an rc build);
/// `available` false where the brand has no beta channel (then always
/// stable); `appliesHere` false on a package install (its package manager
/// updates it: always stable, and turning it on is refused). Changed with
/// `POST /cli/settings/update {"betaUpdates": true|false}` (Owner or Admin).
pub fn handle_channel() -> CliResponse {
    let kind = crate::boot_status::install_kind();
    CliResponse::ok_json(channel_value(k2_core::app_settings::load().beta_updates, current_version(), kind).to_string())
}

fn channel_value(stored: Option<bool>, running: &str, kind: &str) -> serde_json::Value {
    let channel = channel_for(stored, running, kind);
    serde_json::json!({
        "channel": channel.as_wire(),
        "beta": channel == k2_core::update_channel::Channel::Beta,
        "set": stored.is_some(),
        "default": k2_core::update_channel::default_for(running),
        "available": k2_core::update_channel::AVAILABLE,
        "appliesHere": kind != crate::boot_status::INSTALL_KIND_PACKAGE,
        "installKind": kind,
    })
}

/// A settings write turning "Get beta updates" on where it can't apply (a
/// package install, whose package manager has no beta channel): 409
/// `beta_updates_package`, nothing written. Off, or a value already stored
/// on, passes.
pub fn beta_updates_write_refusal(partial: &serde_json::Value, kind: &str) -> Option<CliResponse> {
    let turning_on = partial.get(k2_core::update_channel::SETTING_KEY) == Some(&serde_json::Value::Bool(true));
    if !turning_on || kind != crate::boot_status::INSTALL_KIND_PACKAGE || k2_core::app_settings::load().beta_updates == Some(true) {
        return None;
    }
    Some(CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "error": {
                "code": "beta_updates_package",
                "hint": concat!("This ", product_name!(), " was installed by a package manager, so its updates come from the package manager, which has no beta updates. Nothing was changed."),
            }
        })
        .to_string(),
    })
}

/// After a settings write that changed `betaUpdates` (or a reset): the
/// other feed's `latestKnown` is forgotten, so "an update is ready" never
/// names a version the new channel doesn't offer (the next check or the
/// daily refresh reads the new feed). The manifest cache is keyed by its
/// URL already.
pub fn channel_changed() {
    *manifest_cache().lock().unwrap_or_else(|p| p.into_inner()) = None;
    *latest_known_mem().lock().unwrap_or_else(|p| p.into_inner()) = None;
    let path = latest_known_path();
    if let Err(e) = std::fs::remove_file(&path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            k2_core::log_debug!("[daemon/update] latest-known: remove {}: {e}", path.display());
        }
    }
}

/// When the next background refresh is due, from the last `latestKnown`.
fn latest_known_wait(last: Option<&LatestKnown>, now: u64) -> Duration {
    match last {
        Some(k) => {
            let age = now.saturating_sub(k.checked_at);
            LATEST_KNOWN_MAX_AGE.saturating_sub(Duration::from_secs(age))
        }
        None => Duration::ZERO,
    }
}

/// Daemon boot: "Get beta updates" for a test release (an rc build writes
/// `betaUpdates: true` once into a settings file that doesn't say, so its
/// tester stays on test releases after the release reaches them; it never
/// makes a file, so a new server's own first-file pass is untouched), then
/// the `latestKnown` refresher ([`spawn_latest_known_refresher`]).
pub fn boot() {
    match k2_core::app_settings::apply_beta_updates_rc_default(current_version()) {
        Ok(k2_core::app_settings::BetaUpdatesRcDefault::TurnedOn) => {
            k2_core::log_debug!("[daemon/update] a test release: beta updates on (Settings → General → Advanced turns them off)")
        }
        Ok(_) => {}
        Err(e) => k2_core::log_debug!("ERROR [daemon/update] beta updates default: {e}"),
    }
    spawn_latest_known_refresher();
}

/// Daemon boot: the background `latestKnown` refresher. A plain thread that
/// first sleeps [`LATEST_KNOWN_FIRST_DELAY`] (never on the boot path), then
/// fetches only when the last `latestKnown` is a day old, so restarts don't
/// add fetches. Skips air-gap. Call once.
pub fn spawn_latest_known_refresher() {
    if !k2_core::brand::package::AUTO_UPDATE {
        k2_core::log_debug!("[daemon/update] no latest-known refresher: this build never updates itself");
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("k2-update-latest".to_string())
        .spawn(|| {
            std::thread::sleep(LATEST_KNOWN_FIRST_DELAY);
            loop {
                let wait = latest_known_wait(read_latest_known().as_ref(), now_unix());
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                    continue;
                }
                if k2_core::airgap::enabled() {
                    std::thread::sleep(LATEST_KNOWN_MAX_AGE);
                    continue;
                }
                match manifest_cached(Duration::ZERO) {
                    Ok(m) => k2_core::log_debug!(
                        "[daemon/update] latest known: {} (running {})",
                        m.manifest.version,
                        current_version()
                    ),
                    Err(e) => {
                        k2_core::log_debug!("[daemon/update] latest-known refresh failed: {e}");
                        std::thread::sleep(LATEST_KNOWN_RETRY);
                    }
                }
            }
        });
    if let Err(e) = spawned {
        k2_core::log_debug!("[daemon/update] WARN: latest-known refresher: {e}");
    }
}

// ─────────────────────────────────────────────────────────────────────
// Unit tests — manifest parse, version decision, verify, state machine
// ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
#[path = "update_routes_tests.rs"]
mod tests;
