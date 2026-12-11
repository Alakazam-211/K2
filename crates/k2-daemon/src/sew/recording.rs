//! Sew's recorder on K2 (0.46.11, K-a, `prd-k2-bobbin-in-apps-v1` §4):
//! `k2 hostchat recording status|preflight|install|enable|disable|uninstall`.
//!
//! - **Install only** (`prd-home-call-recording-v1` §7, HR-12, HR-24): the
//!   same staging, checks and Sew install as enable, and **never** the org
//!   policy: recording stays off for people until a person turns it on.
//!   For provisioning (step 9c.8): the owner token or an Owner or Admin
//!   login, no confirm (it records nothing; it only uses disk and memory).
//!   Any passport (an agent, a terminal in the app) gets `person_only`.
//!
//! - **Two switches** (Sew 2026-11-10). Sew's own `[recording] enabled`
//!   (`sew recording enable`) means "installed and available"; the org
//!   policy `recording.enabled` turns the feature on for people. Enable
//!   installs when needed (stage, `sew recording install`, `sew recording
//!   enable`), then sets the policy on. Disable sets the policy off only:
//!   live recordings stop, the sidecars stay, every recording is kept.
//!   Uninstall removes the sidecars and the model; recordings stay in Sew.
//! - **Who.** Enable: an Owner or Admin, in person, with a fresh vault
//!   confirm bound to this install ([`CONFIRM_ENABLE`]). An agent, even
//!   with "Manage chat and voice", gets `person_only` and asks on the
//!   `sew.recording-enable` card (Admin floor); it never installs anything.
//!   Disable and uninstall: Manage Sew (they only narrow), uninstall with
//!   `confirm: true`.
//! - **Gate.** Every write is refused `sew_feature_missing` until Sew
//!   reports `app_recording` (Sew 0.9.0), so this is inert on 0.8.x; and
//!   `helper_outdated` on a root helper below protocol 15
//!   (`namespaces.sewrecording`).
//! - **Preflight** (Sew `docs/recording.md`): 8 GiB of RAM, the fit rule on
//!   a `shared` box, voice installed, disk headroom over the App disk
//!   guard's reserve, the pins, and Sew's own `sew recording plan` when it
//!   has one. A failed check names its fix; Sew's install refusals map to
//!   named fixes too ([`refusal_of`]).
//! - **Trust.** Every file is checked against the sha256 in K2's code before
//!   the helper sees it; the helper checks again, then Sew. A model that
//!   isn't the pin is a hard failure: no install, no other model, no retry
//!   (the Kessel Steward's condition R28).
//!
//! Stand-in: Sew's flag `app_recording` is [`FEATURE_APP_RECORDING`] here
//! until the K-h prep slice adds `tool_hook::features::APP_RECORDING`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use k2_root_proto::sew_recording::{self as rec, Sidecar};
use k2_root_proto::version::{SEW_RECORDING_MIN_PROTOCOL, SEW_SET_MODEL_MIN_PROTOCOL};

use super::fetch::ReleaseFile;
use super::routes::{need_manage, PersonFloor, Who};
use super::supervisor::{self as sup, no, Env, Fail, R};
use k2_core::{cli_name, product_name};
use k2_core::brand::CLI_NAME;

/// Sew 0.9.0's flag for Apps' recording and the recorder install (a
/// stand-in for `k2_core::tool_hook::features::APP_RECORDING`, K-h prep).
pub const FEATURE_APP_RECORDING: &str = "app_recording";
/// The four 0.9.0 recording flags `GET /cli/sew/recording` reports.
pub const FLAGS: [&str; 4] = ["app_recording", "voice_record_cap", "recording_required", "mgmt_recording_reads"];

pub const ROUTE: &str = "/cli/sew/recording";
pub const PREFLIGHT_ROUTE: &str = "/cli/sew/recording/preflight";
pub const ENABLE_ROUTE: &str = "/cli/sew/recording/enable";
pub const DISABLE_ROUTE: &str = "/cli/sew/recording/disable";
pub const UNINSTALL_ROUTE: &str = "/cli/sew/recording/uninstall";
/// Install the recorder and leave recording off (prd-home-call-recording-v1 §7).
pub const INSTALL_ROUTE: &str = "/cli/sew/recording/install";
pub const ROUTES: [&str; 6] = [ROUTE, PREFLIGHT_ROUTE, INSTALL_ROUTE, ENABLE_ROUTE, DISABLE_ROUTE, UNINSTALL_ROUTE];
pub const POST_ROUTES: [&str; 4] = [INSTALL_ROUTE, ENABLE_ROUTE, DISABLE_ROUTE, UNINSTALL_ROUTE];

/// The vault confirm a person's enable takes (`secretId` = this install's
/// id, or `none`); the card binds its own to the request id.
pub const CONFIRM_ENABLE: &str = "sew-recording-enable";
/// The card an agent asks on.
pub const CARD: &str = "sew.recording-enable";
/// The org policy K2 sets.
pub const POLICY_ENABLED: &str = "recording.enabled";
const POLICIES: &str = "/mgmt/v1/policies";
/// K2's record (`~/.k2/sew/recording.json`; holds no secret).
pub const RECORD: &str = "recording";
/// Free disk kept for the first recordings beyond the staged files and the
/// disk guard's reserve.
pub const RECORDINGS_HEADROOM: u64 = 2 * sup::GIB;
/// How long a person may leave a recording notice unanswered in one of K2's
/// own rooms before Sew drops them (Rosson 2026-11-10: in K2's rooms people
/// are told and can't stay in unrecorded; declining means not joining).
/// Sew's `[recording] consent_prompt_timeout_ms`; Sew's default is 120000.
/// Sew 0.11.3: the timer drops a person only where declining means not
/// joining (K2's rooms, `require_consent`); DMs have no such setting, so
/// there a person who doesn't answer stays in the call, unrecorded.
pub const CONSENT_TIMEOUT_MS: u64 = 60_000;

/// Where Sew keeps recordings (its blob store) and where the model goes.
pub const DISK_PATH: &str = "/var/lib";

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
}

pub fn is_post_route(p: &str) -> bool {
    POST_ROUTES.contains(&p)
}

// ── the record ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    /// `sew recording install` + `enable` succeeded.
    pub installed: bool,
    /// The org policy `recording.enabled` as K2 last set it.
    pub enabled: bool,
    pub recorder_version: Option<String>,
    pub transcriber_version: Option<String>,
    pub model: Option<String>,
    pub installed_at: Option<i64>,
    /// `{step, result: running|done|error, error?, at, job?}`: `job` is the
    /// id the install or enable route answered with ([`accept`]).
    pub progress: Option<Value>,
    /// Sew's `[recording] consent_prompt_timeout_ms` as K2 last set it
    /// ([`CONSENT_TIMEOUT_MS`]); `None` until it took.
    pub consent_timeout_ms: Option<u64>,
    /// Why the last attempt to set it failed (the enable still succeeds:
    /// Sew's own default, 120 s, still drops a silent person where
    /// declining means not joining: K2's rooms. Sew 0.11.3: the timer only
    /// drops anyone there; in a DM a person who doesn't answer stays in the
    /// call, unrecorded. Settable with `sew config set` since Sew 0.11.3).
    pub consent_timeout_error: Option<String>,
    pub last_error: Option<String>,
    /// Sew 0.11.7's speech model step when it hasn't happened yet
    /// ([`ModelStep`]): `None` once it has (or was never needed).
    pub model_step: Option<ModelStep>,
    pub updated_at: i64,
}

pub fn load(env: &Env) -> State {
    env.ops.record_load(RECORD).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

fn save(env: &Env, st: &mut State) {
    st.updated_at = env.ops.now();
    let v = serde_json::to_value(&*st).unwrap_or(Value::Null);
    if let Err(e) = env.ops.record_save(RECORD, Some(&v)) {
        k2_core::log_debug!("[sew] recording record not saved: {e}");
    }
}

fn update(env: &Env, f: impl FnOnce(&mut State)) {
    let mut st = load(env);
    f(&mut st);
    save(env, &mut st);
}

/// Set `progress`, keeping the job marker of the job that set it last
/// ([`accept`]), so a client waiting on its own job can tell it apart.
fn set_progress(st: &mut State, mut p: Value) {
    if let Some(job) = st.progress.as_ref().and_then(|old| old.get("job")).filter(|j| !j.is_null()).cloned() {
        p["job"] = job;
    }
    st.progress = Some(p);
}

fn step(env: &Env, name: &str) {
    let now = env.ops.now();
    update(env, |st| set_progress(st, json!({"step": name, "result": "running", "at": now})));
}

/// An install or enable the route has accepted: `progress` is this job's
/// before the route answers `state: installing`, so the first poll never
/// reads nothing (a fresh box) or an earlier job's `done` or `error`.
/// Returns the job's id (the answer's `job`, and `progress.job` until the
/// next job starts).
fn accept(env: &Env) -> String {
    let job = uuid::Uuid::new_v4().simple().to_string();
    let now = env.ops.now();
    update(env, |st| st.progress = Some(json!({"step": "queued", "result": "running", "at": now, "job": job})));
    job
}

/// The thread a job runs on (the route has [`accept`]ed it).
fn spawn_job(name: &str, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    // Tests: the job waits for [`JOB_GATE`] (so a test reads the route's
    // answer before any step runs) and keeps the test's own database.
    #[cfg(test)]
    let f = {
        let scoped = k2_core::db::scoped_handle_for_test();
        move || {
            let _gate = JOB_GATE.lock().unwrap_or_else(|e| e.into_inner());
            match scoped {
                Some(h) => k2_core::db::with_scoped_handle(h, f),
                None => f(),
            }
        }
    };
    std::thread::Builder::new().name(name.into()).spawn(f).map(|_| ())
}

/// Held by a test to keep a spawned job from starting.
#[cfg(test)]
static JOB_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A job that never started (no thread): its progress says so.
fn spawn_failed(env: &Env, e: std::io::Error) -> Fail {
    let msg = format!("spawn: {e}");
    let now = env.ops.now();
    update(env, |st| {
        set_progress(st, json!({"step": "queued", "result": "error", "error": msg, "at": now}));
        st.last_error = Some(msg.clone());
    });
    no("spawn", 500, e.to_string())
}

/// `k2 hostchat status`'s `recording` (K2's record; no helper call).
pub fn status_brief(env: &Env) -> Value {
    let st = load(env);
    let mut v = json!({"installed": st.installed, "enabled": st.enabled, "version": st.recorder_version});
    if let Some(m) = &st.model_step {
        v["modelStep"] = json!(m);
    }
    v
}

// ── gates ────────────────────────────────────────────────────────────────

/// Sew reports `app_recording`.
pub fn feature_on(env: &Env) -> bool {
    env.ops.sew_features().iter().any(|f| f == FEATURE_APP_RECORDING)
}

fn need_feature(env: &Env) -> R<()> {
    if feature_on(env) {
        return Ok(());
    }
    Err(no(
        "sew_feature_missing",
        409,
        concat!("this server's Sew can't record yet (it needs Sew 0.9.0: app_recording). Nothing changed. Once ", product_name!(), " pins Sew 0.9.0, \
         ", cli_name!(), " hostchat upgrade, then try again"),
    ))
}

/// Root helper protocol 15 with `namespaces.sewrecording`.
pub fn helper_ready(env: &Env) -> bool {
    let st = env.ops.helper_state();
    st.usable(SEW_RECORDING_MIN_PROTOCOL)
        && st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/sewrecording")).and_then(Value::as_bool) == Some(true)
}

fn need_helper(env: &Env) -> R<()> {
    if helper_ready(env) {
        return Ok(());
    }
    let st = env.ops.helper_state();
    Err(no(
        "helper_outdated",
        409,
        format!(
            "{} Nothing changed: this root helper can't install Sew's recorder (it needs protocol {SEW_RECORDING_MIN_PROTOCOL}).",
            crate::root_helper::helper_needed("Recording", SEW_RECORDING_MIN_PROTOCOL, &st)
        ),
    ))
}

/// Everything a write needs that a person can't wave away.
fn gates(env: &Env) -> R<()> {
    sup::need_released(env)?;
    if !env.ops.linux() {
        return Err(no("unsupported", 409, "Chat and voice run on Linux servers only"));
    }
    need_feature(env)?;
    need_helper(env)
}

/// An agent's refusal (`person_only`): its Ask-with line is the card's.
pub fn agent_refusal() -> Fail {
    no(
        "person_only",
        403,
        concat!("nothing changed: an Owner or Admin installs Sew's recorder in person (Touch ID, the vault password or their \
         login), never an agent, even with Manage chat and voice. Ask on a permission card: ", cli_name!(), " permission request \
         sew.recording-enable --why \"<why>\""),
    )
}

// ── preflight ────────────────────────────────────────────────────────────

fn check(id: &str, status: &str, detail: impl Into<String>, hint: impl Into<String>) -> Value {
    json!({"id": id, "status": status, "detail": detail.into(), "hint": hint.into()})
}

const MIB: u64 = 1024 * 1024;

fn gib(b: u64) -> String {
    format!("{:.1} GiB", b as f64 / sup::GIB as f64)
}

/// Read-only checks (`GET /cli/sew/recording/preflight`; enable refuses on
/// any `fail`). Never changes anything.
pub fn preflight(env: &Env) -> Vec<Value> {
    let mut c = Vec::new();
    if !env.ops.linux() {
        c.push(check("os", "fail", "not Linux", "Chat and voice run on Linux servers only"));
        return c;
    }
    if feature_on(env) {
        c.push(check("sew", "ok", "Sew reports app_recording", ""));
    } else {
        c.push(check("sew", "fail", "this Sew has no app_recording", concat!("recording needs Sew 0.9.0: ", cli_name!(), " hostchat upgrade once ", product_name!(), " pins it")));
    }
    if helper_ready(env) {
        c.push(check("helper", "ok", format!("k2-root-helper protocol {}", env.ops.helper_state().protocol), ""));
    } else {
        c.push(check(
            "helper",
            "fail",
            format!("k2-root-helper protocol {} without the recorder verbs", env.ops.helper_state().protocol),
            format!("update it: {CLI_NAME} root-helper update (recording needs protocol {SEW_RECORDING_MIN_PROTOCOL})"),
        ));
    }
    match super::store::load() {
        Some(r) if matches!(r.status.as_str(), "running" | "degraded") => c.push(check("chat", "ok", format!("Chat and voice are {}", r.status), "")),
        Some(r) => c.push(check("chat", "fail", format!("Chat and voice are {}", r.status), concat!("recording needs it running: ", cli_name!(), " hostchat enable"))),
        None => c.push(check("chat", "fail", "Chat and voice are not installed", concat!(cli_name!(), " hostchat enable --voice first"))),
    }
    if super::voice::load(env).installed {
        c.push(check("voice", "ok", "voice is installed", ""));
    } else {
        c.push(check("voice", "fail", "voice is not installed", concat!("the recorder joins calls: ", cli_name!(), " hostchat media install first")));
    }
    let arch = env.ops.arch();
    for s in Sidecar::BOTH {
        match rec::pinned_sidecar(s, &arch) {
            Ok((v, _)) => c.push(check(s.key(), "ok", format!("{} {v}", s.member()), "")),
            Err(e) => c.push(check(s.key(), "fail", e, concat!("this ", product_name!(), " build pins no recorder for this CPU"))),
        }
    }
    let model = rec::pinned_asr_model();
    match &model {
        Ok(m) => c.push(check("model", "ok", format!("speech model {} ({} MB)", m.name, m.size / 1_000_000), "")),
        Err(e) => c.push(check("model", "fail", e, concat!("update ", product_name!(), " once it pins Sew's speech model (", cli_name!(), " update)"))),
    }
    let ram = env.ops.mem_total();
    match ram {
        Some(b) if b >= rec::MIN_RAM_BYTES => c.push(check("ram", "ok", format!("{} of RAM", gib(b)), "")),
        Some(b) => c.push(check(
            "ram",
            "fail",
            format!("{} of RAM", gib(b)),
            "recording needs at least 8 GiB of RAM: move chat and voice to a server with 8 GiB or more",
        )),
        None => c.push(check("ram", "fail", concat!(product_name!(), " couldn't read this box's memory"), "recording needs at least 8 GiB of RAM")),
    }
    c.push(fit_check(env, ram, model.as_ref().ok().copied()));
    c.push(disk_check(env, model.as_ref().ok().copied()));
    if let Some(p) = plan_check(env, &c) {
        c.push(p);
    }
    c
}

/// Sew's fit rule on a `shared` (K2) box, from the live units' MemoryMax.
fn fit_check(env: &Env, ram: Option<u64>, model: Option<&rec::SewAsrModel>) -> Value {
    let (Some(ram), Some(m)) = (ram, model) else {
        return check("fit", "info", "not checked (no RAM reading or no model pin)", "");
    };
    let units: Option<Vec<u64>> =
        [k2_root_proto::sew::UNIT_DB, k2_root_proto::sew::UNIT_SEW, k2_root_proto::sew::UNIT_MEDIA].iter().map(|u| env.ops.unit(u).memory_max).collect();
    let Some(units) = units else {
        return check("fit", "info", concat!(product_name!(), " can't read every Sew unit's MemoryMax (is voice running?)"), "Sew checks the fit itself at install");
    };
    let (fits, sum, budget) = rec::shared_fit(ram / MIB, units.iter().sum::<u64>() / MIB, m.memory_max_mib);
    let detail = format!("Sew's units with the recorder and {} need {sum} MiB; this shared box gives them {budget} MiB", m.name);
    if fits {
        check("fit", "ok", detail, "")
    } else {
        check(
            "fit",
            "fail",
            detail,
            concat!("free memory or move to a bigger box: on a shared box 40% of RAM stays with ", product_name!(), "'s own database, and every Sew \
             unit (chat, its database, voice, the recorder, the transcriber) must fit beside it"),
        )
    }
}

/// The staged files and the first recordings, over the disk guard's reserve.
fn disk_check(env: &Env, model: Option<&rec::SewAsrModel>) -> Value {
    let reserve = env.ops.disk_reserve();
    let need = model.map(|m| m.size).unwrap_or(0) + RECORDINGS_HEADROOM;
    match env.ops.disk_free(DISK_PATH) {
        Some(free) if free >= need + reserve => {
            check("disk", "ok", format!("{} free on {DISK_PATH} (the disk guard keeps {})", gib(free), gib(reserve)), "")
        }
        Some(free) => check(
            "disk",
            "fail",
            format!("{} free on {DISK_PATH}; recording needs {} beyond the disk guard's {} reserve", gib(free), gib(need), gib(reserve)),
            concat!("free disk on /var/lib, where Sew keeps recordings: ", cli_name!(), " app resources shows what uses it"),
        ),
        None => check("disk", "warn", format!("statvfs({DISK_PATH}) failed"), ""),
    }
}

/// Sew's own read-only plan (`sew recording plan`), when the helper and
/// Sew are ready for it. A Sew without the verb is info, never a fail.
fn plan_check(env: &Env, so_far: &[Value]) -> Option<Value> {
    let ready = |id: &str| so_far.iter().any(|c| c["id"] == id && c["status"] == "ok");
    if !(ready("sew") && ready("helper") && ready("chat") && ready("model")) {
        return None;
    }
    let v = match sup::helper_json(env, &["recording", "plan"]) {
        Ok(v) => v,
        Err(e) => return Some(check("plan", "info", format!("Sew's plan didn't answer: {e}"), "Sew checks again at install")),
    };
    Some(match sup::sew_exit(&v) {
        Some(0) => check("plan", "ok", "Sew's own recording plan passes", ""),
        Some(3) => {
            let msg = sup::sew_message(&v);
            let (_, fix) = refusal_of(&msg);
            check("plan", "fail", msg, fix)
        }
        _ => check("plan", "info", "this Sew has no recording plan yet", "Sew checks again at install"),
    })
}

// ── Sew's install refusals, in Sew's order (2026-11-10) ──────────────────

/// `(needles, code, fix)`: the first row whose needles all appear in Sew's
/// message wins. Specific codes first; then Sew's check order.
pub const SEW_REFUSALS: &[(&[&str], &str, &str)] = &[
    (&["k2_managed"], "sew_k2_managed", concat!("this Sew refused ", product_name!(), "'s call without --i-am-k2: update the root helper (", cli_name!(), " root-helper update), then retry")),
    (&["model_sha256_mismatch"], "model_sha256_mismatch", concat!("the speech model isn't the one Sew pins: ", product_name!(), " and Sew disagree, so nothing was installed. ", cli_name!(), " hostchat upgrade so both are the same release")),
    (&["model_does_not_fit"], "model_does_not_fit", concat!("the speech model doesn't fit beside chat and voice on this box: free memory, or move to a box with more RAM (on a shared box 40% stays with ", product_name!(), "'s database)")),
    (&["service_account_unsafe"], "service_account_unsafe", "an existing sew-recorder or sew-transcriber account can log in: lock it (usermod -L <name>; usermod -s /usr/sbin/nologin <name>), then retry"),
    (&["voice is not installed"], "voice_not_installed", concat!("install voice first: ", cli_name!(), " hostchat media install, then ", cli_name!(), " hostchat recording enable")),
    (&["recording_needs_loopback_media"], "recording_needs_loopback_media", concat!("the voice engine must bind 0.0.0.0 or a loopback address (voice.ops.bind_v4) so the recorder can reach it: ", cli_name!(), " hostchat media status, then ", cli_name!(), " hostchat doctor")),
    (&["recording_unpinned_build"], "recording_unpinned_build", concat!("this Sew build carries no recorder pins (a dev build): ", cli_name!(), " hostchat upgrade to the Sew this ", product_name!(), " pins")),
    (&["tarball", "sha256"], "sidecar_sha256_mismatch", concat!("the recorder or transcriber isn't the one this Sew pins: ", cli_name!(), " hostchat upgrade so ", product_name!(), " and Sew are the same release, then retry")),
    (&["8 GiB"], "recording_needs_8gib", "recording needs at least 8 GiB of RAM: move chat and voice to a server with 8 GiB or more"),
    (&["not a pinned, selectable model"], "model_unknown", concat!("this Sew doesn't offer the model ", product_name!(), " pins (or hasn't measured it yet): ", cli_name!(), " hostchat upgrade so ", product_name!(), " and Sew are the same release")),
];

/// Sew's refusal message → K2's code and named fix.
pub fn refusal_of(message: &str) -> (&'static str, &'static str) {
    SEW_REFUSALS
        .iter()
        .find(|(needles, _, _)| needles.iter().all(|n| message.contains(n)))
        .map(|(_, code, fix)| (*code, *fix))
        .unwrap_or(("recording_install_failed", concat!(cli_name!(), " hostchat doctor, and the journal: journalctl -u sew-recorder -u sew-transcriber -e")))
}

fn sew_refused(v: &Value, what: &str) -> Fail {
    let msg = sup::sew_message(v);
    let (code, fix) = refusal_of(&msg);
    let mut f = no(code, 409, format!("{what}: Sew said: {msg}. {fix}"));
    f.extra = Some(json!({"sewExit": sup::sew_exit(v), "step": v["step"]}));
    f
}

// ── the files ────────────────────────────────────────────────────────────

/// Optional local files for an offline box (each absolute); else K2's
/// cache or Sew's release download.
#[derive(Debug, Clone, Default)]
pub struct Files {
    pub recorder: Option<PathBuf>,
    pub transcriber: Option<PathBuf>,
    pub model: Option<PathBuf>,
}

fn sidecar_file(which: Sidecar, arch: &str) -> R<ReleaseFile> {
    let (v, a) = rec::pinned_sidecar(which, arch).map_err(|e| no("recording_unpinned", 409, e))?;
    Ok(ReleaseFile {
        tag: k2_root_proto::sew::pinned().version.into(),
        name: format!("{}-{v}-{}.tar.gz", which.member(), a.triple),
        sha256: a.tarball_sha256.into(),
        cap: k2_root_proto::sew::MAX_TARBALL as u64,
        label: format!("{} {v}", which.member()),
    })
}

fn model_file(m: &rec::SewAsrModel) -> ReleaseFile {
    ReleaseFile {
        tag: m.sew_version.into(),
        name: m.file.into(),
        sha256: m.sha256.into(),
        cap: m.size,
        label: format!("Sew's speech model {}", m.name),
    }
}

/// One of the model's licence files, a release asset beside it.
fn licence_file(m: &rec::SewAsrModel, l: &rec::SewAsrLicence) -> ReleaseFile {
    ReleaseFile {
        tag: m.sew_version.into(),
        name: l.file.into(),
        sha256: l.sha256.into(),
        // The helper's cap, not the pinned size: a wrong file is then a
        // sha256 refusal that names it, never a bare "too large".
        cap: rec::MAX_ASR_LICENCE as u64,
        label: format!("the speech model's licence file {}", l.file),
    }
}

/// The bytes of one pinned file, checked here against the sha256 in K2's
/// code before the helper ever sees them.
fn obtain(env: &Env, f: &ReleaseFile, path: Option<&Path>, flag: &str, code: &'static str) -> R<Vec<u8>> {
    let fetched;
    let p = match path {
        Some(p) => p,
        None => {
            let note = |_: Value| {};
            fetched = sup::obtain_release(env, f, &format!("{CLI_NAME} hostchat recording enable {flag}"), &note)
                .map_err(|e| no("recording_file_needed", 409, e))?;
            fetched.as_path()
        }
    };
    let bytes = env.ops.read_file(p, f.cap as usize).map_err(|e| no("bad_request", 400, e))?;
    if !crate::update_routes::verify_sha256(&bytes, &f.sha256) {
        return Err(no(code, 409, format!("{} is not {} (sha256 {}): nothing was installed", p.display(), f.label, f.sha256)));
    }
    Ok(bytes)
}

/// Every file checked, then staged. The model is a hard failure on a
/// mismatch: no install, no other model, no retry.
fn stage(env: &Env, files: &Files) -> R<&'static rec::SewAsrModel> {
    let arch = env.ops.arch();
    let model = rec::pinned_asr_model().map_err(|e| no("recording_model_unpinned", 409, e))?;
    let rf = sidecar_file(Sidecar::Recorder, &arch)?;
    let tf = sidecar_file(Sidecar::Transcriber, &arch)?;
    let m = obtain(env, &model_file(model), files.model.as_deref(), "--model-file", "model_sha256_mismatch")?;
    // Its licence texts and NOTICE: with --model-file, from the same folder
    // (Sew publishes them beside the model); else downloaded. Each is a
    // hard sha256 check, as the model is.
    let mut licences = Vec::new();
    for l in model.licences {
        let beside = files.model.as_deref().and_then(Path::parent).map(|d| d.join(l.file));
        let b = obtain(env, &licence_file(model, l), beside.as_deref(), "--model-file (its licence files beside it)", "model_sha256_mismatch")?;
        licences.push((l.file, b));
    }
    let r = obtain(env, &rf, files.recorder.as_deref(), "--recorder-tarball", "sha256_mismatch")?;
    let t = obtain(env, &tf, files.transcriber.as_deref(), "--transcriber-tarball", "sha256_mismatch")?;
    for (what, bytes) in [("sew-recorder", &r), ("sew-transcriber", &t), ("speech model", &m)] {
        sup::helper_stdin(env, &["recording", "stage"], bytes).map_err(|e| no("helper_error", 500, format!("staging {what}: {e}")))?;
    }
    for (file, bytes) in &licences {
        sup::helper_stdin(env, &["recording", "stage"], bytes).map_err(|e| no("helper_error", 500, format!("staging {file}: {e}")))?;
    }
    Ok(model)
}

/// Sew's recording status through the helper (`None` when it can't say).
fn live(env: &Env) -> Option<Value> {
    if !helper_ready(env) || super::store::load().is_none() {
        return None;
    }
    sup::helper_json(env, &["recording", "status"]).ok().filter(|v| sup::sew_exit(v) == Some(0))
}

fn version_of(live: &Value, s: Sidecar) -> Option<String> {
    live.pointer(&format!("/versions/{}/version", s.key())).and_then(Value::as_str).map(str::to_string)
}

fn set_policy(env: &Env, on: bool) -> R<()> {
    sup::mgmt(env, "POST", POLICIES, Some(&json!({"changes": {POLICY_ENABLED: on}})))
        .map(|_| ())
        .map_err(|e| no("policy_failed", 502, format!("Sew didn't take {POLICY_ENABLED} = {on}: {e}")))
}

fn policies(env: &Env) -> Value {
    match sup::mgmt(env, "GET", POLICIES, None) {
        Ok(v) => {
            let all = v.get("policies").and_then(Value::as_object).cloned().unwrap_or_default();
            Value::Object(all.into_iter().filter(|(k, _)| k.starts_with("recording.")).collect())
        }
        Err(_) => Value::Null,
    }
}

// ── the verbs ────────────────────────────────────────────────────────────

/// `GET /cli/sew/recording`: installed, version, org policies, flags.
pub fn status(env: &Env) -> Value {
    let st = load(env);
    let features = env.ops.sew_features();
    let flags: serde_json::Map<String, Value> = FLAGS.iter().map(|f| (f.to_string(), json!(features.iter().any(|x| x == f)))).collect();
    let live = live(env);
    let pol = if live.is_some() || st.installed { policies(env) } else { Value::Null };
    let installed = live.as_ref().and_then(|l| l.pointer("/sew/installed")).and_then(Value::as_bool).unwrap_or(st.installed);
    let enabled = pol.get(POLICY_ENABLED).and_then(Value::as_bool).unwrap_or(st.enabled);
    let version = |s: Sidecar| live.as_ref().and_then(|l| version_of(l, s)).or(match s {
        Sidecar::Recorder => st.recorder_version.clone(),
        Sidecar::Transcriber => st.transcriber_version.clone(),
    });
    let ready = match gates(env) {
        Ok(()) => json!({"ok": true}),
        Err(f) => json!({"ok": false, "code": f.code, "hint": f.hint}),
    };
    json!({
        "ok": true,
        "installed": installed,
        "enabled": enabled,
        "version": {"recorder": version(Sidecar::Recorder), "transcriber": version(Sidecar::Transcriber)},
        "model": live.as_ref().and_then(|l| l.pointer("/sew/model").cloned()).filter(|m| !m.is_null()).or(st.model.clone().map(Value::from)),
        "units": live.as_ref().map(|l| json!({"recorder": l.pointer("/sew/recorder"), "transcriber": l.pointer("/sew/transcriber")})),
        "policies": pol,
        "flags": flags,
        "helper": {"protocol": env.ops.helper_state().protocol, "recording": helper_ready(env)},
        "ready": ready,
        "progress": st.progress,
        "lastError": st.last_error,
        // Sew 0.11.7's model step, while it is pending or failed.
        "modelStep": st.model_step,
        // K2's own rooms: a silent person is dropped after this long.
        "consentTimeoutMs": st.consent_timeout_ms,
        "consentTimeoutError": st.consent_timeout_error,
        "rules": "recording needs 8 GiB of RAM; disable keeps the recorder and every recording; uninstall removes the recorder and never deletes recordings",
    })
}

/// The enable machine: install when needed (stage, `sew recording install`
/// + `enable`), then the org policy on.
pub fn enable_machine(env: &Env, files: &Files) -> R<Value> {
    let r = enable_steps(env, files);
    let now = env.ops.now();
    match &r {
        Ok(_) => {
            update(env, |st| {
                set_progress(st, json!({"step": null, "result": "done", "at": now}));
                st.last_error = None;
            });
            sup::changed("recording-enabled");
        }
        Err(f) => {
            let msg = format!("{}: {}", f.code, f.hint);
            update(env, |st| {
                let step = st.progress.as_ref().and_then(|p| p.get("step").cloned());
                set_progress(st, json!({"step": step, "result": "error", "error": msg, "at": now}));
                st.last_error = Some(msg.clone());
            });
            sup::changed("recording-failed");
        }
    }
    r
}

/// What [`install_steps`] did.
struct Installed {
    pin_v: &'static str,
    already: bool,
    model: Option<String>,
}

/// Stage and install the recorder when it isn't on the pin yet, then
/// Sew's consent timeout. Never the org policy: that is a person's choice.
fn install_steps(env: &Env, files: &Files) -> R<Installed> {
    let arch = env.ops.arch();
    let (pin_v, _) = rec::pinned_sidecar(Sidecar::Recorder, &arch).map_err(|e| no("recording_unpinned", 409, e))?;
    let current = live(env);
    let installed = current.as_ref().is_some_and(|l| {
        l.pointer("/sew/installed").and_then(Value::as_bool) == Some(true) && version_of(l, Sidecar::Recorder).as_deref() == Some(pin_v)
    });
    let mut model = current.as_ref().and_then(|l| l.pointer("/sew/model")).and_then(Value::as_str).map(str::to_string);
    if !installed {
        step(env, "stage");
        let m = stage(env, files)?;
        step(env, "install");
        let body = json!({"model": m.name}).to_string();
        let v = sup::helper_stdin(env, &["recording", "install"], body.as_bytes()).map_err(|e| no("helper_error", 500, e))?;
        if sup::sew_exit(&v) != Some(0) {
            return Err(sew_refused(&v, "the recorder wasn't installed"));
        }
        model = Some(m.name.to_string());
    }
    step(env, "consent-timeout");
    set_consent_timeout(env);
    Ok(Installed { pin_v, already: installed, model })
}

/// The record after an install: installed, on the pin.
fn note_installed(env: &Env, i: &Installed, enabled: Option<bool>) {
    let after = live(env);
    let now = env.ops.now();
    update(env, |st| {
        st.installed = true;
        if let Some(on) = enabled {
            st.enabled = on;
        }
        st.recorder_version = after.as_ref().and_then(|l| version_of(l, Sidecar::Recorder)).or(Some(i.pin_v.into()));
        st.transcriber_version = after.as_ref().and_then(|l| version_of(l, Sidecar::Transcriber)).or(st.transcriber_version.clone());
        st.model = i.model.clone();
        st.installed_at = st.installed_at.or(Some(now));
    });
}

fn enable_steps(env: &Env, files: &Files) -> R<Value> {
    let i = install_steps(env, files)?;
    step(env, "policy");
    set_policy(env, true)?;
    note_installed(env, &i, Some(true));
    let (pin_v, installed, model) = (i.pin_v, i.already, i.model);
    Ok(json!({
        "ok": true,
        "state": "enabled",
        "installed": true,
        "enabled": true,
        "alreadyInstalled": installed,
        "version": pin_v,
        "model": model,
        "next": "Apps and K5 rooms still choose who may record (Settings → Cores → Chat / Voice → Recording); each person consents for themselves",
    }))
}

/// The install-only machine (`POST /cli/sew/recording/install`): stage,
/// install and the consent timeout, as enable does, and **never** the org
/// policy `recording.enabled` (HR-24: installed, still off for people).
pub fn install_machine(env: &Env, files: &Files) -> R<Value> {
    let r = install_steps(env, files).map(|i| {
        note_installed(env, &i, None);
        i
    });
    let now = env.ops.now();
    match r {
        Ok(i) => {
            update(env, |st| {
                set_progress(st, json!({"step": null, "result": "done", "at": now}));
                st.last_error = None;
            });
            sup::changed("recording-installed");
            Ok(json!({
                "ok": true,
                "state": "installed",
                "installed": true,
                "enabled": load(env).enabled,
                "alreadyInstalled": i.already,
                "version": i.pin_v,
                "model": i.model,
                "next": concat!("recording stays off until the owner or an admin turns it on (Settings → Chat Hosting → Recording, or ", cli_name!(), " hostchat recording enable)"),
            }))
        }
        Err(f) => {
            let msg = format!("{}: {}", f.code, f.hint);
            update(env, |st| {
                let step = st.progress.as_ref().and_then(|p| p.get("step").cloned());
                set_progress(st, json!({"step": step, "result": "error", "error": msg, "at": now}));
                st.last_error = Some(msg.clone());
            });
            sup::changed("recording-failed");
            Err(f)
        }
    }
}

/// An agent's or an app terminal's install: refused, nothing staged.
pub fn install_refusal() -> Fail {
    no(
        "person_only",
        403,
        "nothing changed: installing Sew's recorder is the server's owner's or an admin's (the owner token in provisioning, or their own login), never an agent's or an app terminal's. Ask your human in your Thread",
    )
}

/// Set Sew's `[recording] consent_prompt_timeout_ms` to [`CONSENT_TIMEOUT_MS`]
/// once (the root helper's `engine sew config`, protocol 15), then restart
/// Sew if it runs so the value takes. A refusal is recorded and shown in
/// `k2 hostchat recording status`, never the enable's failure.
pub fn set_consent_timeout(env: &Env) {
    if load(env).consent_timeout_ms == Some(CONSENT_TIMEOUT_MS) {
        return;
    }
    let body = json!({ "recording.consent_prompt_timeout_ms": CONSENT_TIMEOUT_MS.to_string() });
    let r = (|| -> Result<(), String> {
        let out = sup::helper_stdin(env, &["config"], body.to_string().as_bytes())?;
        if let Some(n) = sup::sew_exit(&out).filter(|n| *n != 0) {
            return Err(format!("Sew refused recording.consent_prompt_timeout_ms (exit {n}): {}", sup::sew_message(&out)));
        }
        if env.ops.unit(k2_root_proto::sew::UNIT_SEW).is_active() {
            sup::helper_json(env, &["systemctl", "restart"])?;
        }
        Ok(())
    })();
    update(env, |st| match r {
        Ok(()) => {
            st.consent_timeout_ms = Some(CONSENT_TIMEOUT_MS);
            st.consent_timeout_error = None;
        }
        Err(e) => {
            k2_core::log_debug!("[sew] recording consent timeout: {e}");
            st.consent_timeout_error = Some(e);
        }
    });
}

/// `POST /cli/sew/recording/disable`: the org policy off. The sidecars stay
/// and every recording is kept.
pub fn disable(env: &Env) -> R<Value> {
    gates(env)?;
    set_policy(env, false)?;
    update(env, |st| st.enabled = false);
    sup::changed("recording-disabled");
    Ok(json!({
        "ok": true,
        "enabled": false,
        "installed": load(env).installed,
        "kept": "the recorder stays installed and every recording is kept; live recordings stopped",
    }))
}

/// `POST /cli/sew/recording/uninstall {confirm: true}`: the policy off,
/// then `sew recording uninstall`. Recordings stay in Sew.
pub fn uninstall(env: &Env) -> R<Value> {
    gates(env)?;
    let mut warnings = Vec::new();
    if let Err(f) = set_policy(env, false) {
        warnings.push(f.hint);
    }
    let v = sup::helper_json(env, &["recording", "uninstall"]).map_err(|e| no("helper_error", 500, e))?;
    if sup::sew_exit(&v) != Some(0) {
        return Err(sew_refused(&v, "the recorder wasn't removed"));
    }
    update(env, |st| {
        st.installed = false;
        st.enabled = false;
        st.recorder_version = None;
        st.transcriber_version = None;
        st.model = None;
    });
    sup::changed("recording-uninstalled");
    Ok(json!({
        "ok": true,
        "installed": false,
        "enabled": false,
        "kept": concat!("every recording stays in Sew (", cli_name!(), " hostchat recording enable puts the recorder back)"),
        "warnings": warnings,
    }))
}

/// After a Sew upgrade on a box with the recorder (Sew 2026-11-10): the
/// new release's sidecars, `sew recording upgrade --when-idle`. `Ok(None)`:
/// nothing to do. A Sew without the verb is a note, never a failed upgrade
/// (`sew doctor` flags the mismatch).
pub fn after_upgrade(env: &Env) -> Result<Option<String>, String> {
    recording_step(env, MODEL_IDLE_WAIT_S)
}

/// [`after_upgrade`] with a given wait for no live recording (the retries
/// ask once: [`model_retry_tick`]). The model step's outcome is recorded:
/// a deferral as `modelStep: pending` (retried), a hard verification
/// failure as `modelStep: failed` (not retried), success clears it.
fn recording_step(env: &Env, wait_s: u64) -> Result<Option<String>, String> {
    if !load(env).installed || !helper_ready(env) {
        return Ok(None);
    }
    // The new release's transcriber only loads the model its own pin names,
    // and `sew recording upgrade` refuses while the installed model isn't
    // one (Sew 0.11.7's base-q8_0 is a new file): the model first.
    let model = match model_step(env, wait_s) {
        Ok(m) => {
            if load(env).model_step.is_some() {
                update(env, |st| st.model_step = None);
            }
            m
        }
        Err(e) => {
            note_model_step(env, &e);
            return Err(e.reason().to_string());
        }
    };
    let arch = env.ops.arch();
    let mut staged = Vec::new();
    for s in Sidecar::BOTH {
        let f = sidecar_file(s, &arch).map_err(|f| f.hint)?;
        let b = obtain(env, &f, None, "", "sha256_mismatch").map_err(|f| f.hint)?;
        staged.push(b);
    }
    for b in &staged {
        sup::helper_stdin(env, &["recording", "stage"], b)?;
    }
    let v = sup::helper_json(env, &["recording", "upgrade"])?;
    match sup::sew_exit(&v) {
        Some(0) => {
            let after = live(env);
            update(env, |st| {
                st.recorder_version = after.as_ref().and_then(|l| version_of(l, Sidecar::Recorder));
                st.transcriber_version = after.as_ref().and_then(|l| version_of(l, Sidecar::Transcriber));
            });
            Ok(Some(match model {
                Some(m) => format!("{m}; the recorder and transcriber are upgraded (when idle)"),
                None => "the recorder and transcriber are upgraded (when idle)".into(),
            }))
        }
        Some(2) => Ok(Some(concat!("this Sew has no recording upgrade yet: the recorder stays on its version; ", cli_name!(), " hostchat doctor shows it").into())),
        _ => Err(format!("the recorder wasn't upgraded: {}", sup::sew_message(&v))),
    }
}

/// How long the model step of an upgrade waits for no live recording
/// before it defers (Sew's own recorder wait, `recording.ops.
/// upgrade_idle_wait_s`, defaults to the same 30 minutes).
pub const MODEL_IDLE_WAIT_S: u64 = 30 * 60;
/// How often it asks.
pub const MODEL_IDLE_POLL_MS: u64 = 5_000;
/// A pending model step is tried again at most this often by the health
/// loop (at once at the daemon's start and on every `hostchat upgrade`).
pub const MODEL_RETRY_EVERY_S: i64 = 10 * 60;

/// The model step that hasn't happened yet (K2's recording record, so it
/// survives a daemon restart). `pending`: deferred (live recordings, a
/// download that didn't come, an older root helper, Sew not ready): tried
/// again. `failed`: a file that isn't the pin (a hard verification
/// failure): not retried, a person looks. Either way the old model and the
/// transcriber's unit keep working.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelStep {
    pub state: String,
    pub reason: String,
    pub since: i64,
    pub next_try: i64,
    pub attempts: u32,
}

/// Why the model step didn't happen.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelErr {
    /// Deferred: tried again.
    Retry(String),
    /// A file that isn't the pin: not retried.
    Hard(String),
}

impl ModelErr {
    pub fn reason(&self) -> &str {
        match self {
            ModelErr::Retry(r) | ModelErr::Hard(r) => r,
        }
    }
}

fn note_model_step(env: &Env, e: &ModelErr) {
    let now = env.ops.now();
    update(env, |st| {
        let prev = st.model_step.take().unwrap_or_default();
        let (state, next_try) = match e {
            ModelErr::Retry(_) => ("pending", now + MODEL_RETRY_EVERY_S),
            ModelErr::Hard(_) => ("failed", 0),
        };
        st.model_step = Some(ModelStep {
            state: state.into(),
            reason: e.reason().to_string(),
            since: if prev.since > 0 { prev.since } else { now },
            next_try,
            attempts: prev.attempts + 1,
        });
    });
}

/// Whether an upgrade with the core already at the pin still has the
/// recording step to do: a model step recorded as pending, or a model Sew
/// reports that isn't this build's pin ("already current" is then false).
pub fn model_behind(env: &Env) -> bool {
    let st = load(env);
    if !st.installed || !helper_ready(env) {
        return false;
    }
    if st.model_step.as_ref().is_some_and(|m| m.state == "pending") {
        return true;
    }
    let Ok(m) = rec::pinned_asr_model() else { return false };
    live(env)
        .and_then(|l| l.pointer("/sew/model_detail/sha256").and_then(Value::as_str).map(str::to_string))
        .is_some_and(|have| !have.eq_ignore_ascii_case(m.sha256))
}

/// The pending model step, tried again: at the daemon's start (`at_start`,
/// at once) and from the health loop (no sooner than its `nextTry`). Only
/// with the core at the pin and no lifecycle step running; it asks once
/// whether a recording is live (no wait: the next try comes). `Some`: what
/// happened.
pub fn model_retry_tick(env: &Env, at_start: bool) -> Option<String> {
    let st = load(env);
    let ms = st.model_step.as_ref().filter(|m| m.state == "pending")?;
    if !at_start && env.ops.now() < ms.next_try {
        return None;
    }
    let row = super::store::load()?;
    if row.installed_version.as_deref() != Some(k2_root_proto::sew::pinned().version) {
        return None; // the next upgrade does it
    }
    let _latch = sup::begin(env).ok()?;
    Some(match recording_step(env, 0) {
        Ok(note) => note.unwrap_or_else(|| "the speech model step is done".into()),
        Err(why) => why,
    })
}

/// Root helper protocol 20 with `namespaces.sewsetmodel`.
pub fn helper_sets_model(env: &Env) -> bool {
    let st = env.ops.helper_state();
    st.usable(SEW_SET_MODEL_MIN_PROTOCOL)
        && st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/sewsetmodel")).and_then(Value::as_bool) == Some(true)
}

/// Sew's count of live recordings (`GET /mgmt/v1/status`, `recording.active`).
fn live_recordings(env: &Env) -> Result<u64, String> {
    let st = sup::mgmt(env, "GET", "/mgmt/v1/status", None).map_err(|e| format!("Sew's status: {e}"))?;
    st.pointer("/recording/active").and_then(Value::as_u64).ok_or_else(|| "Sew's status doesn't say how many recordings are live".into())
}

/// Waits until no recording is live (at most `wait_s`; 0: asks once).
fn wait_no_recording(env: &Env, wait_s: u64) -> Result<(), String> {
    let polls = (wait_s * 1000).div_ceil(MODEL_IDLE_POLL_MS);
    let mut last = String::new();
    for i in 0..=polls {
        match live_recordings(env) {
            Ok(0) => return Ok(()),
            Ok(n) => last = format!("{n} recording(s) live"),
            Err(e) => last = e,
        }
        if i < polls {
            env.ops.sleep_ms(MODEL_IDLE_POLL_MS);
        }
    }
    let waited = if wait_s == 0 { "now".to_string() } else { format!("after {} minutes", wait_s / 60) };
    Err(format!("the transcriber restarts only with no live recording, and {waited}: {last}; it is tried again"))
}

/// One pinned release file for the model step, checked against the
/// sha256 in K2's code: a download that didn't come is a retry, bytes that
/// aren't the pin a hard failure.
fn fetch_pinned(env: &Env, f: &ReleaseFile) -> Result<Vec<u8>, ModelErr> {
    use super::fetch::FetchError;
    let o = super::fetch::obtain(&env.ops.release_source(), f, &|_, _| {}).map_err(|e| match e {
        FetchError::Mismatch(m) => ModelErr::Hard(m),
        other => ModelErr::Retry(other.to_string()),
    })?;
    let bytes = env.ops.read_file(&o.path, f.cap as usize).map_err(ModelErr::Retry)?;
    if !crate::update_routes::verify_sha256(&bytes, &f.sha256) {
        return Err(ModelErr::Hard(format!("{} is not {} (sha256 {})", o.path.display(), f.label, f.sha256)));
    }
    Ok(bytes)
}

/// The speech model step of an upgrade (Sew 0.11.7: a new base-q8_0 file,
/// the same weights). When the model Sew reports installed isn't the one
/// this build pins for the new release: the pinned file and its licence
/// files from the release (each checked against the sha256 in K2's code),
/// then, with no live recording (at most `wait_s`), `engine sew recording
/// set-model` (Sew puts the file in place atomically, rewrites the
/// transcriber's unit with the new sha256 and restarts the transcriber).
/// `Ok(None)`: nothing to do (the same model, or a Sew that doesn't say).
/// `Err`: nothing was changed, so the old model, the transcriber's unit and
/// both sidecars keep working; the reason says why.
fn model_step(env: &Env, wait_s: u64) -> Result<Option<String>, ModelErr> {
    let m = rec::pinned_asr_model().map_err(|e| ModelErr::Hard(format!("the recorder wasn't upgraded: {e}")))?;
    let Some(have) = live(env).and_then(|l| l.pointer("/sew/model_detail/sha256").and_then(Value::as_str).map(str::to_string)) else {
        return Ok(None);
    };
    if have.eq_ignore_ascii_case(m.sha256) {
        return Ok(None);
    }
    let kept = "the recorder, the transcriber and the speech model stay as they were, so transcription keeps working";
    let head = format!("the speech model on this box (sha256 {have}) is not Sew {}'s {} ({})", m.sew_version, m.name, m.sha256);
    let retry = |why: String| ModelErr::Retry(format!("{head}, {why}; {kept}"));
    if !helper_sets_model(env) {
        return Err(retry(format!(
            "and this root helper can't replace it (it is older than protocol {SEW_SET_MODEL_MIN_PROTOCOL}; {CLI_NAME} root-helper update)"
        )));
    }
    let wrap = |what: &str, e: ModelErr| match e {
        ModelErr::Retry(r) => retry(format!("and {what} was not fetched: {r}")),
        ModelErr::Hard(r) => ModelErr::Hard(format!("{head}, and {what} is not the pin: {r}; {kept}")),
    };
    let bytes = fetch_pinned(env, &model_file(m)).map_err(|e| wrap("the new file", e))?;
    let mut licences = Vec::new();
    for l in m.licences {
        licences.push(fetch_pinned(env, &licence_file(m, l)).map_err(|e| wrap(&format!("its licence file {}", l.file), e))?);
    }
    wait_no_recording(env, wait_s).map_err(|e| retry(e))?;
    for b in std::iter::once(&bytes).chain(&licences) {
        sup::helper_stdin(env, &["recording", "stage"], b).map_err(|e| retry(format!("and staging the new one failed: {e}")))?;
    }
    let v = sup::helper_json(env, &["recording", "set-model"]).map_err(|e| retry(format!("and the root helper didn't replace it: {e}")))?;
    match sup::sew_exit(&v) {
        Some(0) => Ok(Some(format!("the speech model is Sew {}'s {} ({})", m.sew_version, m.name, m.sha256))),
        // Sew checks the file against its own pin before it writes anything:
        // a mismatch there is a hard failure; anything else (Sew not ready,
        // the transcriber's restart) is tried again.
        _ => {
            let msg = sup::sew_message(&v);
            let why = format!(
                "{head}, and Sew's set-model failed: {msg}; the recorder and transcriber binaries stay as they were ({CLI_NAME} hostchat doctor shows the transcriber)"
            );
            Err(if msg.contains("model_sha256_mismatch") { ModelErr::Hard(why) } else { ModelErr::Retry(why) })
        }
    }
}

// ── routes ───────────────────────────────────────────────────────────────

fn abs(v: &Value, k: &str) -> R<Option<PathBuf>> {
    match v.get(k).and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty()) {
        None => Ok(None),
        Some(p) if p.starts_with('/') && !p.split('/').any(|seg| seg == "..") => Ok(Some(PathBuf::from(p))),
        Some(_) => Err(no("bad_request", 400, format!("{k} must be an absolute path"))),
    }
}

fn need_credential(who: &Who) -> R<()> {
    match who {
        Who::Invalid => Err(no("forbidden", 403, "invalid or missing token")),
        Who::Wrong => Err(no("wrong_credential", 403, "App passes, API keys and API sessions can't manage chat and voice")),
        _ => Ok(()),
    }
}

/// `/cli/sew/recording*`. `background = false` runs enable inline (tests).
pub fn route(env: Env<'static>, path: &str, who: &Who, v: &Value, background: bool) -> R<Value> {
    match path {
        ROUTE => {
            need_credential(who)?;
            Ok(status(&env))
        }
        PREFLIGHT_ROUTE => {
            need_credential(who)?;
            let checks = preflight(&env);
            let ready = !checks.iter().any(|c| c["status"] == "fail");
            Ok(json!({"ok": true, "ready": ready, "checks": checks}))
        }
        INSTALL_ROUTE => {
            // prd-home-call-recording-v1 §7: the owner token or an Owner or
            // Admin login; any passport is person_only. No confirm: it turns
            // nothing on.
            need_credential(who)?;
            if who.passport().is_some() {
                return Err(install_refusal());
            }
            need_manage(who)?;
            gates(&env)?;
            let files = Files { recorder: abs(v, "recorderTarballPath")?, transcriber: abs(v, "transcriberTarballPath")?, model: abs(v, "modelFilePath")? };
            let latch = sup::begin(&env)?;
            let checks = preflight(&env);
            if checks.iter().any(|c| c["status"] == "fail") {
                let why: Vec<String> = checks
                    .iter()
                    .filter(|c| c["status"] == "fail")
                    .map(|c| format!("{}. {}", c["detail"].as_str().unwrap_or(""), c["hint"].as_str().unwrap_or("")))
                    .collect();
                let mut f = no("preflight_failed", 409, format!("the box isn't ready for the recorder; nothing was installed. {}", why.join(" ")));
                f.extra = Some(json!({"report": checks}));
                return Err(f);
            }
            crate::vault::auth_audit("sew-recording-install", &who.label(), "install only (recording stays off)", "cli");
            let job = accept(&env);
            if background {
                spawn_job("sew-recording-install", move || {
                    let _l = latch;
                    if let Err(f) = install_machine(&env, &files) {
                        k2_core::log_debug!("[sew] recording install: {}", f.code);
                    }
                })
                .map_err(|e| spawn_failed(&env, e))?;
                return Ok(json!({"ok": true, "state": "installing", "job": job, "hint": "poll GET /cli/sew/recording until progress.job is this job and its result is done or error"}));
            }
            let mut r = install_machine(&env, &files)?;
            drop(latch);
            r["job"] = json!(job);
            Ok(r)
        }
        ENABLE_ROUTE => {
            // An agent never installs, Manage Sew or not: the card.
            if who.passport().is_some() {
                need_manage(who)?;
                return Err(agent_refusal());
            }
            need_manage(who)?;
            gates(&env)?;
            let files = Files { recorder: abs(v, "recorderTarballPath")?, transcriber: abs(v, "transcriberTarballPath")?, model: abs(v, "modelFilePath")? };
            let audit = |outcome: &str| crate::vault::auth_audit(CONFIRM_ENABLE, &who.label(), outcome, "cli");
            let method = match super::routes::need_person_role(who, PersonFloor::Admin) {
                Ok(m) => m,
                Err(f) => {
                    audit(&format!("refused {}", f.code));
                    return Err(f);
                }
            };
            audit(&format!("confirmed via {method}"));
            let latch = sup::begin(&env)?;
            let checks = preflight(&env);
            if checks.iter().any(|c| c["status"] == "fail") {
                let why: Vec<String> = checks
                    .iter()
                    .filter(|c| c["status"] == "fail")
                    .map(|c| format!("{}. {}", c["detail"].as_str().unwrap_or(""), c["hint"].as_str().unwrap_or("")))
                    .collect();
                let mut f = no("preflight_failed", 409, format!("the box isn't ready for recording; nothing was changed. {}", why.join(" ")));
                f.extra = Some(json!({"report": checks}));
                return Err(f);
            }
            let job = accept(&env);
            if background {
                spawn_job("sew-recording", move || {
                    let _l = latch;
                    if let Err(f) = enable_machine(&env, &files) {
                        k2_core::log_debug!("[sew] recording enable: {}", f.code);
                    }
                })
                .map_err(|e| spawn_failed(&env, e))?;
                return Ok(json!({"ok": true, "state": "installing", "job": job, "confirmedBy": method, "hint": "poll GET /cli/sew/recording until progress.job is this job and its result is done or error"}));
            }
            let mut r = enable_machine(&env, &files)?;
            drop(latch);
            r["confirmedBy"] = json!(method);
            r["job"] = json!(job);
            Ok(r)
        }
        DISABLE_ROUTE => {
            need_manage(who)?;
            disable(&env)
        }
        UNINSTALL_ROUTE => {
            need_manage(who)?;
            if v.get("confirm").and_then(Value::as_bool) != Some(true) {
                return Err(no(
                    "confirm_required",
                    409,
                    concat!("Remove Sew's recorder? Live recordings stop; every recording is kept. Send {\"confirm\": true} \
                     (", cli_name!(), " hostchat recording uninstall --yes)"),
                ));
            }
            let _latch = sup::begin(&env)?;
            uninstall(&env)
        }
        _ => Err(no("not_found", 404, "no such Sew route")),
    }
}

#[cfg(all(test, unix))]
#[path = "recording_tests.rs"]
mod tests;
