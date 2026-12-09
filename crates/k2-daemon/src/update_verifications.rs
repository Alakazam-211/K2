//! What each update's signature check found, written to `k2.db`'s
//! `update_verifications` (migration 0337; SOC 2 report card R0, build item
//! B-6; store `k2_core::update_verifications`). The report card's
//! `change.binary_verified` check reads it.
//!
//! - **Standalone and unknown installs:** the update start job
//!   (`update_routes::run_download_stage_with`) writes one `start_job` row
//!   for every outcome of its `.sig2` check, failures included. When the
//!   daemon comes back on the version a job installed, [`after_db_open`]
//!   sets that row's `applied_at`.
//! - **Bundled-app installs (macOS):** the update's own check runs in the
//!   app's Tauri updater, which the daemon can't see. So on the daemon's
//!   first start on a new version, a thread off the start path runs
//!   `/usr/bin/codesign --verify --strict` on the installed app with a
//!   requirement that pins K2's Apple Team ID ([`K2_MAC_TEAM_ID`], a
//!   constant in this build, never read from the app), with a timeout. No
//!   notarization check and no `spctl`: those can reach the network. The
//!   row is `app_updater` with `codesign_ok`, `codesign_failed` or
//!   `codesign_error`, never `ok`.
//!
//! **Self-reported.** Any unfenced agent can write `k2.db`, so the report
//! card labels evidence from this table self-reported while any agent on
//! the server is unfenced. Recording is best effort: a failed write is
//! logged and never blocks an update.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use k2_core::update_verifications as store;

/// K2's Apple Developer Team ID: the `(…)` of the Developer ID Application
/// identity `scripts/release.sh` signs the Mac app with (a test holds the
/// two together).
pub const K2_MAC_TEAM_ID: &str = "36B8R93HXV";

/// The only `codesign` the daemon runs (never one found on `PATH`).
pub const CODESIGN: &str = "/usr/bin/codesign";

/// How long `codesign` may take on the installed app before it reads
/// `codesign_error`.
pub const CODESIGN_TIMEOUT: Duration = Duration::from_secs(120);

/// How long after start the bundled-app check waits, so it never competes
/// with the rest of boot.
#[cfg(target_os = "macos")]
const CODESIGN_DELAY: Duration = Duration::from_secs(20);

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Who a person-only request came from, for the record: `owner-token`, or
/// `login:<ConnectUser.id>` for a Connect login (`user:<username>` only
/// when the account has no id yet). `None` for anything else.
pub(crate) fn person_actor(query: &str, owner_token: &str) -> Option<String> {
    let tok = crate::routes::http::extract_token(query).filter(|t| !t.is_empty())?;
    if crate::routes::http::ct_eq_token(tok, owner_token) {
        return Some("owner-token".to_string());
    }
    let username = k2_core::connect_users::validate_session(tok)?;
    Some(login_actor(&username))
}

/// `login:<ConnectUser.id>` for `username` (`user:<username>` when the
/// account has no id).
pub(crate) fn login_actor(username: &str) -> String {
    match k2_core::connect_users::user_uuid(username) {
        Ok(Some(id)) if !id.is_empty() => format!("login:{id}"),
        _ => format!("user:{username}"),
    }
}

/// What `POST /cli/daemon/update/start` takes from its caller: whether it
/// may roll back (the rollback guard: only the owner, by token or an
/// Owner-role login, may ask for an older or the same version,
/// allowDowngrade / reinstall; `routes::http::may_override_daemon_version`)
/// and, for B-6, who started the job ([`person_actor`]).
pub(crate) fn start_caller(query: &str, owner_token: &str) -> (bool, Option<String>) {
    (crate::routes::http::may_override_daemon_version(query, owner_token), person_actor(query, owner_token))
}

/// Why a start job's check didn't pass: its `update_verifications` result,
/// the signing key when the signature had verified, and the job's error.
pub(crate) struct CheckFailed {
    pub(crate) result: &'static str,
    pub(crate) key_id: Option<String>,
    pub(crate) error: String,
}

pub(crate) fn check_failed(result: &'static str, key_id: Option<String>, error: impl Into<String>) -> CheckFailed {
    CheckFailed { result, key_id, error: error.into() }
}

/// A start job's check (`update_routes::run_download_stage_with`): download
/// the binary and its `.sig2`, verify the signature with `keys`
/// (MANDATORY), then the SHA-256, then its brand mark
/// (`crate::update_brand`). `Ok((binary, signing key id))` only when all
/// three pass.
pub(crate) fn fetch_and_verify(
    keys: &[k2_release_keys::TrustedKey],
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    job_id: &str,
    artifact: &crate::update_routes::Artifact,
    version: &str,
) -> Result<(Vec<u8>, String), CheckFailed> {
    use crate::update_routes::{platform_key, set_phase, update_job, verify_daemon_update, verify_sha256, Phase};
    use k2_core::update_verifications as uv;
    // SS4: only the U2/U3 signature counts. A manifest without `sig2` is a
    // release before 0.46.6 (or a broken publish): refuse before
    // downloading anything.
    let Some(sig2_url) = artifact.sig2.clone() else {
        return Err(check_failed(
            uv::RESULT_NO_SIG,
            None,
            format!(
                "this release has no sig2 for {}: releases before {} are signed only with the retired update key, which this daemon doesn't trust",
                platform_key(),
                k2_release_keys::FIRST_U2_SIGNED_VERSION
            ),
        ));
    };
    set_phase(job_id, Phase::Downloading);
    k2_core::log_debug!(
        "[daemon] P3 update/download — job {job_id} downloading binary {}",
        artifact.url
    );
    let bin = fetch(artifact.url.as_str()).map_err(|e| check_failed(uv::RESULT_DOWNLOAD_FAILED, None, format!("download binary: {e}")))?;
    update_job(job_id, |j| {
        j.bytes = Some(bin.len() as u64);
        j.progress = Some(1.0);
    });
    k2_core::log_debug!("[daemon] P3 update/download — job {job_id} downloading sig2 {sig2_url}");
    let sig = fetch(sig2_url.as_str()).map_err(|e| check_failed(uv::RESULT_DOWNLOAD_FAILED, None, format!("download sig2: {e}")))?;
    let sig_str = String::from_utf8(sig).map_err(|e| check_failed(uv::RESULT_BAD_SIG, None, format!("sig2 not utf8: {e}")))?;

    // ── MANDATORY verify with the EMBEDDED update keys ──
    // Any failure is a HARD abort: no sha256, no staging, no swap.
    set_phase(job_id, Phase::Verifying);
    k2_core::log_debug!("[daemon] P3 update/download — job {job_id} verifying sig2");
    let v = verify_daemon_update(keys, &bin, &sig_str, &platform_key(), version)
        .map_err(|e| check_failed(uv::RESULT_BAD_SIG, None, format!("signature verify FAILED — aborting: {e}")))?;
    k2_core::log_debug!("[daemon] P3 update/download — job {job_id} signed by {} ({})", v.key_id, v.role);
    // sha256 is the second integrity layer; only reached AFTER the
    // signature already validated.
    k2_core::log_debug!("[daemon] P3 update/download — job {job_id} verifying sha256");
    if !verify_sha256(&bin, &artifact.sha256) {
        return Err(check_failed(uv::RESULT_SHA_MISMATCH, Some(v.key_id), "sha256 mismatch — aborting"));
    }
    // 0.47.3: only this build's brand (`update_brand`). K2 and K5 sign
    // with the same keys, so a signed release of the other brand passes
    // both checks above. The row keeps what the signature check found
    // (`ok`, with its key: the table records signature results and has no
    // word for a brand); the job fails with the refusal and is never
    // applied, so the row never gets `applied_at`.
    if let Err(e) = crate::update_brand::check("the downloaded daemon", &bin) {
        return Err(check_failed(uv::RESULT_OK, Some(v.key_id), e));
    }
    Ok((bin, v.key_id))
}

/// Write the row for one outcome of a start job's check
/// (`update_routes::run_download_stage_with`), before the job moves on or
/// fails: `ok` with the signing key, or the failure's own result.
pub(crate) fn record_check(job_id: &str, version: &str, checked: &Result<(Vec<u8>, String), CheckFailed>) {
    match checked {
        Ok((_, key_id)) => record_start(job_id, version, store::RESULT_OK, Some(key_id.as_str())),
        Err(f) => record_start(job_id, version, f.result, f.key_id.as_deref()),
    }
}

/// Write the start job's row for `job_id` (`result` is one of the store's
/// `start_job` results). Who started it and when come from the job.
pub(crate) fn record_start(job_id: &str, version: &str, result: &str, sig_key_id: Option<&str>) {
    let job = crate::update_routes::get_job(job_id);
    let started_by = job.as_ref().and_then(|j| j.started_by.clone());
    let started_at = job.as_ref().map(|j| j.started_at_ms).filter(|t| *t > 0);
    let platform = crate::update_routes::platform_key();
    let asset = crate::update_routes::daemon_asset_name(&platform);
    let row = store::NewVerification {
        job_id: Some(job_id),
        version,
        platform: &platform,
        asset: &asset,
        sig_key_id,
        source: store::SOURCE_START_JOB,
        result,
        started_by: started_by.as_deref(),
        started_at,
        verified_at: now_ms(),
        applied_at: None,
        install_kind: crate::boot_status::install_kind(),
    };
    let Some(db) = k2_core::db::try_shared() else {
        k2_core::log_debug!("ERROR [update] job {job_id}: no database for its verification record ({result})");
        return;
    };
    let conn = db.lock();
    if let Err(e) = store::record(&conn, &row) {
        k2_core::log_debug!("ERROR [update] job {job_id}: could not record its verification ({result}): {e}");
    }
}

/// Boot, right after the database opens: the job read back as `done` on
/// this version gets its row's `applied_at`; on a Mac app install, the
/// first start on a new version checks the installed app's signature on a
/// thread of its own (never on the start path).
pub fn after_db_open() {
    mark_done_jobs_applied(crate::update_routes::current_version());
    #[cfg(target_os = "macos")]
    spawn_app_check();
}

/// Set `applied_at` on the rows of the jobs that came back `done` on
/// `running`. Returns how many rows were set.
pub(crate) fn mark_done_jobs_applied(running: &str) -> usize {
    let ids = done_job_ids(running);
    if ids.is_empty() {
        return 0;
    }
    let Some(db) = k2_core::db::try_shared() else {
        return 0;
    };
    let conn = db.lock();
    let now = now_ms();
    let mut n = 0;
    for id in ids {
        match store::mark_applied(&conn, &id, now) {
            Ok(k) => n += k,
            Err(e) => k2_core::log_debug!("ERROR [update] job {id}: could not mark its verification applied: {e}"),
        }
    }
    n
}

/// The jobs read back after the restart as `done` on `running` (the
/// update they started is the version now running).
pub(crate) fn done_job_ids(running: &str) -> Vec<String> {
    use crate::update_routes::{jobs, Phase};
    jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .filter(|j| j.phase == Phase::Done && j.target_known && j.target_version == running)
        .map(|j| j.job_id.clone())
        .collect()
}

#[cfg(target_os = "macos")]
fn spawn_app_check() {
    if crate::boot_status::install_kind() != "bundled-app" {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let spawned = std::thread::Builder::new().name("update-codesign".into()).spawn(move || {
        std::thread::sleep(CODESIGN_DELAY);
        match check_installed_app(Path::new(CODESIGN), &exe, crate::update_routes::current_version(), K2_MAC_TEAM_ID, CODESIGN_TIMEOUT) {
            Ok(Some(result)) => k2_core::log_debug!("[update] the installed app's signature on this version: {result}"),
            Ok(None) => {}
            Err(e) => k2_core::log_debug!("ERROR [update] the installed app's signature check: {e}"),
        }
    });
    if let Err(e) = spawned {
        k2_core::log_debug!("ERROR [update] could not start the app signature check: {e}");
    }
}

/// The outermost `.app` bundle `exe` is inside (the daemon sits at
/// `K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon`; the
/// installed app is `K2.app`). `None` outside a bundle.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn installed_app_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .last()
        .map(Path::to_path_buf)
}

/// The code requirement the installed app must meet: Apple's anchor, a
/// Developer ID Application certificate, issued to `team_id`.
pub fn codesign_requirement(team_id: &str) -> String {
    format!(
        "=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{team_id}\""
    )
}

/// `codesign`'s arguments: verify, strict, against the requirement. No
/// `--check-notarization` (it can reach the network).
pub fn codesign_args(app: &Path, team_id: &str) -> Vec<OsString> {
    vec![
        OsString::from("--verify"),
        OsString::from("--strict"),
        OsString::from("-R"),
        OsString::from(codesign_requirement(team_id)),
        app.as_os_str().to_os_string(),
    ]
}

/// Run `program` (production: [`CODESIGN`]) on `app` and read its answer:
/// exit 0 → `codesign_ok`; 1 (the signature is bad) or 3 (the requirement
/// isn't met: not K2's team) → `codesign_failed`; anything else (it didn't
/// start, usage errors, a signal, past `timeout`, when it is killed) →
/// `codesign_error`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn codesign_result(program: &Path, app: &Path, team_id: &str, timeout: Duration) -> &'static str {
    let mut cmd = k2_core::bg_proc::command(program);
    cmd.args(codesign_args(app, team_id))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            k2_core::log_debug!("[update] {} didn't start: {e}", program.display());
            return store::RESULT_CODESIGN_ERROR;
        }
    };
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                k2_core::log_debug!("[update] {} took longer than {}s", program.display(), timeout.as_secs());
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                k2_core::log_debug!("[update] {}: {e}", program.display());
                break None;
            }
        }
    };
    match status.and_then(|s| s.code()) {
        Some(0) => store::RESULT_CODESIGN_OK,
        Some(1) | Some(3) => store::RESULT_CODESIGN_FAILED,
        _ => store::RESULT_CODESIGN_ERROR,
    }
}

/// The bundled-app check for `version`: nothing when `exe` isn't inside an
/// app bundle, or when this version already has an `app_updater` row (only
/// the first start on a version checks). Else run `program` and write the
/// row. The database lock is never held while `program` runs. Returns the
/// result written.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn check_installed_app(
    program: &Path,
    exe: &Path,
    version: &str,
    team_id: &str,
    timeout: Duration,
) -> Result<Option<&'static str>, String> {
    let Some(app) = installed_app_bundle(exe) else {
        return Ok(None);
    };
    let db = k2_core::db::try_shared().ok_or("no database")?;
    if store::has_for_version(&db.lock(), store::SOURCE_APP_UPDATER, version)? {
        return Ok(None);
    }
    let result = codesign_result(program, &app, team_id, timeout);
    let platform = crate::update_routes::platform_key();
    let asset = app.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let now = now_ms();
    let row = store::NewVerification {
        job_id: None,
        version,
        platform: &platform,
        asset: &asset,
        sig_key_id: None,
        source: store::SOURCE_APP_UPDATER,
        result,
        started_by: None,
        started_at: None,
        verified_at: now,
        // The app is this version already: it is running.
        applied_at: Some(now),
        install_kind: "bundled-app",
    };
    store::record(&db.lock(), &row)?;
    Ok(Some(result))
}

#[cfg(test)]
#[path = "update_verifications_tests.rs"]
mod tests;
