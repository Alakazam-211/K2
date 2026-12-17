//! The Sew supervisor (Sew S29 §10–§17, K12): preflight, the resumable
//! enable machine, status reconcile + verdict, the health loop, disable /
//! uninstall / purge, upgrade with health check and automatic rollback,
//! manual rollback, backups and restore, master-key rotation and the
//! recovery key.
//!
//! Every machine takes an [`Env`]: the side effects ([`SewOps`]), the vault
//! store ([`SewSecrets`]), the lifecycle latch and the mgmt-token cache.
//! [`live`] is production; tests build one over fakes, so they never share
//! a latch or touch a real box.
//!
//! Rules kept from hosted mail (and S29):
//! - `ok` in a status body is the envelope, never the verdict; the state
//!   is never `running`/`degraded` unless BOTH `sew-db` and `sew` are active.
//! - One latch for every lifecycle step; a second call is 409.
//! - Enable is resumable: master key, stage, install-bin and install are
//!   marked and skipped on resume; the systemd steps run on EVERY enable
//!   (the hostmail H4 lesson).
//! - Upgrades only when a person or a Manage-Sew agent asks, only to this
//!   build's pin, never from an auto-update path.
//! - The master key reaches Sew only as helper stdin; it never enters
//!   argv, a log line, a progress record, an event or a route body (except
//!   the person-only recovery-key reveal).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};

use k2_core::{cli_name, product_name};

use k2_root_proto::sew::{
    self as pin, pinned, pinned_artifact, version_cmp, MAX_TARBALL, SEW_CLIENT_PORT, SEW_CONFIG_DIR, SEW_DATA_DIR,
    SEW_MEDIA_LOOPBACK_PORT, SEW_MEDIA_TCP_PORT, SEW_MEDIA_UDP_PORT, SEW_TURN_TLS_PORT, SEW_UPGRADE_STATE, UNIT_DB,
    UNIT_MEDIA, UNIT_MIGRATE, UNIT_SEW,
};
use k2_root_proto::version::SEW_MIN_PROTOCOL;

use super::fetch::{self, FetchError, ReleaseFile};
use super::ops::{MgmtError, RealOps, SewOps, UnitInfo};
use super::secrets::{kek_id, SewSecrets, VaultSecrets};
use super::sew_wire as wire;
use super::store::{self, Row};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

// ── environment ──────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
pub struct Env<'a> {
    pub ops: &'a dyn SewOps,
    pub secrets: &'a dyn SewSecrets,
    pub latch: &'a AtomicBool,
    pub token: &'a Mutex<Option<String>>,
}

static LATCH: AtomicBool = AtomicBool::new(false);
static TOKEN: Mutex<Option<String>> = Mutex::new(None);
static REAL: RealOps = RealOps;
static VAULT: VaultSecrets = VaultSecrets;

/// A Sew lifecycle step (enable, upgrade, rollback, restore, …) is running
/// now. The App re-host wave waits for it (update continuity R29).
pub fn lifecycle_busy() -> bool {
    LATCH.load(std::sync::atomic::Ordering::SeqCst)
}

/// A newer pinned Sew waits to install on this box: this build pins a
/// released Sew newer than the one installed (status `upgradeAvailable`).
/// The App re-host wave waits for it as for a running upgrade (update
/// continuity R29, Sew C). `None`: no Sew here, it is current, or this
/// build pins no released Sew (nothing could install it).
pub fn pin_pending() -> Option<String> {
    if !k2_root_proto::sew::sew_release_pinned() {
        return None;
    }
    k2_core::db::try_shared()?;
    pin_pending_for(store::load().as_ref(), pinned().version)
}

/// [`pin_pending`] over a row and a pin (tests).
pub fn pin_pending_for(row: Option<&Row>, pin_version: &str) -> Option<String> {
    let row = row?;
    if !matches!(row.status.as_str(), "running" | "degraded" | "stopped" | "upgrading") {
        return None;
    }
    let have = row.installed_version.as_deref()?;
    (version_cmp(have, pin_version) == Some(std::cmp::Ordering::Less))
        .then(|| format!("a pending Sew upgrade ({have} to the pinned {pin_version})"))
}

/// Production: the real box, the open vault, the process-wide latch.
pub fn live() -> Env<'static> {
    Env { ops: &REAL, secrets: &VAULT, latch: &LATCH, token: &TOKEN }
}

// ── refusals ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct Fail {
    pub code: &'static str,
    pub status: u16,
    pub hint: String,
    pub extra: Option<Value>,
}

pub type R<T> = Result<T, Fail>;

pub fn no(code: &'static str, status: u16, hint: impl Into<String>) -> Fail {
    Fail { code, status, hint: hint.into(), extra: None }
}

fn with(mut f: Fail, extra: Value) -> Fail {
    f.extra = Some(extra);
    f
}

/// The lifecycle latch, released on drop.
pub struct Latch<'a>(&'a AtomicBool);

impl Drop for Latch<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub fn begin<'a>(env: &Env<'a>) -> R<Latch<'a>> {
    env.latch
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map(|_| Latch(env.latch))
        .map_err(|_| {
            no(
                "lifecycle_in_progress",
                409,
                concat!("another Sew step (enable, upgrade, rollback, restore, rotation, disable, uninstall) is running: \
                 wait for it (", cli_name!(), " hostchat status), then retry"),
            )
        })
}

/// `sew_not_released` (409): this K2 release pins no published Sew
/// release yet (placeholder pins), so nothing installs.
pub fn not_released() -> Fail {
    no(pin::SEW_NOT_RELEASED, 409, pin::SEW_NOT_RELEASED_MESSAGE)
}

/// Refuse every install path (enable, preflight, upgrade, voice install)
/// before any effect while this build has no Sew release pinned.
pub fn need_released(env: &Env) -> R<()> {
    if env.ops.sew_released() {
        Ok(())
    } else {
        Err(not_released())
    }
}

pub(super) fn unsupported() -> Fail {
    no("unsupported", 409, "Chat and voice run on Linux servers only (Ubuntu 24.04 / Debian 12+, systemd 250 or newer)")
}

// ── the root helper ──────────────────────────────────────────────────────

fn argv(tail: &[&str]) -> Vec<String> {
    let mut v = vec!["engine".to_string(), "sew".to_string()];
    v.extend(tail.iter().map(|s| s.to_string()));
    v
}

fn helper(env: &Env, tail: &[&str], stdin: Option<&[u8]>) -> Result<Value, String> {
    let v = env.ops.helper(&argv(tail), stdin)?;
    // 0.46.8 voice rooms §6.6 M11: a (re)started Sew holds media-path `up`.
    if matches!(tail, ["systemctl", "start" | "restart"]) { super::media_path::sew_started(); }
    let w = sew_warnings(&v);
    if !w.is_empty() {
        k2_core::log_debug!("[sew] sew {}: Sew warns {} ({})", tail.join(" "), w.join(","), v["stderrTail"].as_str().unwrap_or(""));
    }
    Ok(v)
}

/// The `warnings` of Sew's `--json` answer inside an `engine sew` answer
/// (Sew 0.5.1+ on a box with `/etc/k2-root-helper/daemon.toml`:
/// `["k2_managed"]`, S54). Logged, never an error: the verb ran and keeps
/// its exit code. Anything that isn't a list of strings reads as none.
pub fn sew_warnings(v: &Value) -> Vec<String> {
    v.pointer("/sew/warnings")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

/// Sew's exit code from an `engine sew` answer (`None` = not a Sew run).
pub(crate) fn sew_exit(v: &Value) -> Option<i64> {
    v.get("sewExit").and_then(Value::as_i64)
}

/// Why Sew said no, never empty: the helper's `reason` (protocol 8: Sew's
/// `--json` error message, else its stderr, else its stdout), else the
/// same fields read here (an older helper), else the bare exit code.
pub(crate) fn sew_message(v: &Value) -> String {
    let field = |p: &str| v.pointer(p).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let m = field("/reason")
        .or_else(|| field("/sew/error/message"))
        .or_else(|| field("/sew/error/hint"))
        .or_else(|| field("/stderrTail"))
        .or_else(|| field("/stdoutTail"))
        .unwrap_or_else(|| match sew_exit(v) {
            Some(n) => format!("Sew exited {n} and gave no reason (helper answer: {})", short(v)),
            None => format!("the helper answered no Sew exit code: {}", short(v)),
        });
    m.chars().take(600).collect()
}

/// A bounded rendering of a helper answer for an error message.
fn short(v: &Value) -> String {
    v.to_string().chars().take(200).collect()
}

/// A Sew run that must exit 0.
fn sew_ok(env: &Env, tail: &[&str], stdin: Option<&[u8]>) -> Result<Value, String> {
    let v = helper(env, tail, stdin)?;
    match sew_exit(&v) {
        Some(0) | None => Ok(v),
        Some(n) => Err(format!("sew {}: exit {n}: {}", tail.join(" "), sew_message(&v))),
    }
}

/// `engine sew <tail>` with no stdin (voice, users).
pub fn helper_json(env: &Env, tail: &[&str]) -> Result<Value, String> {
    helper(env, tail, None)
}

/// `engine sew <tail>` with `stdin` bytes.
pub fn helper_stdin(env: &Env, tail: &[&str], stdin: &[u8]) -> Result<Value, String> {
    helper(env, tail, Some(stdin))
}

/// A Sew run through the helper that must exit 0.
pub fn sew_run(env: &Env, tail: &[&str], stdin: Option<&[u8]>) -> Result<Value, String> {
    sew_ok(env, tail, stdin)
}

/// Wait until every unit is active (`secs` one-second polls).
pub fn poll_units(env: &Env, units: &[&str], secs: u32) -> Result<(), String> {
    poll_active(env, units, secs)
}

/// Tell every client the Sew server changed (`sew:changed` hook, mirrored
/// as the app-level `sew_changed` session event). A refetch signal: the
/// reason only, never a link, a key or a token.
pub fn changed(reason: &str) {
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SewChanged, json!({"reason": reason}));
}

/// Protocol 7 AND the `sew` namespace AND this daemon's pin.
pub fn helper_check(env: &Env) -> R<()> {
    let st = env.ops.helper_state();
    let ns = st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/sew")).and_then(Value::as_bool) == Some(true);
    if !st.usable(SEW_MIN_PROTOCOL) || !ns {
        return Err(no("helper_needed", 409, crate::root_helper::helper_needed("Setting up chat and voice", SEW_MIN_PROTOCOL, &st)));
    }
    let theirs = st.version_json.as_ref().and_then(|v| v.get("sewPin")).and_then(Value::as_str).unwrap_or("");
    if theirs != pinned().version {
        return Err(no(
            "helper_outdated",
            409,
            format!(
                "the root helper pins Sew {theirs}, this daemon pins {}: update the helper to this daemon's version \
                 ({CLI_NAME} root-helper update)",
                pinned().version
            ),
        ));
    }
    Ok(())
}

fn helper_pin_matches(env: &Env) -> bool {
    helper_check(env).is_ok()
}

/// `engine sew status` (open, read-only).
pub(super) fn box_status(env: &Env) -> Option<Value> {
    helper(env, &["status"], None).ok()
}

/// The upgrade-only build (item 12) the helper says is on disk: its
/// version and label (`known` stays false: not a release).
pub(super) fn on_disk_upgrade_only(st: &Value) -> Option<(String, String)> {
    let u = st.pointer("/binary/upgradeOnly")?;
    Some((u.get("version")?.as_str()?.to_string(), u.get("label")?.as_str()?.to_string()))
}

/// Is `v` a Sew release this build pins (or ever pinned)? An upgrade-only
/// build's version or an accepted binary's label is not: K2 never rolls
/// back onto one, never health-checks for its version as a target.
pub fn is_release(v: &str) -> bool {
    k2_root_proto::sew::releases().iter().any(|r| r.version == v)
}

/// The `from` an owner-accepted unknown binary upgrades from (no version
/// K2 can vouch for): `accepted-<first 12 hex of its sha256>`.
fn accepted_label(sha: &str) -> String {
    format!("accepted-{}", &sha[..12.min(sha.len())])
}

/// (present, known version) of `/usr/local/bin/sew`.
pub(super) fn on_disk(st: &Value) -> (bool, Option<String>, bool) {
    let present = st.pointer("/binary/present").and_then(Value::as_bool).unwrap_or(false);
    let known = st.pointer("/binary/known").and_then(Value::as_bool).unwrap_or(false);
    let v = st.pointer("/binary/version").and_then(Value::as_str).map(str::to_string);
    (present, v, known)
}

// ── mgmt (token from the helper, cached; one refresh on 401) ─────────────

fn fetch_token(env: &Env) -> Result<String, String> {
    let v = helper(env, &["token"], None)?;
    let t = v.get("token").and_then(Value::as_str).filter(|t| pin::mgmt_token_ok(t)).ok_or("the root helper returned no usable Sew mgmt token")?;
    *env.token.lock().unwrap_or_else(|p| p.into_inner()) = Some(t.to_string());
    Ok(t.to_string())
}

/// The mgmt token for other mgmt clients (S27's grant-hook worker): the
/// cached one, or a fresh one from the helper when there is none or
/// `refresh` (Sew answered 401). Never logged, never on disk.
pub fn mgmt_token(env: &Env, refresh: bool) -> Result<String, String> {
    if !refresh {
        if let Some(t) = env.token.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            return Ok(t);
        }
    }
    fetch_token(env)
}

pub fn mgmt(env: &Env, method: &str, path: &str, body: Option<&Value>) -> Result<Value, MgmtError> {
    let cached = env.token.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let token = match cached {
        Some(t) => t,
        None => fetch_token(env).map_err(MgmtError::Unreachable)?,
    };
    match env.ops.mgmt(method, path, &token, body) {
        Err(MgmtError::Unauthorized) => {
            let t = fetch_token(env).map_err(MgmtError::Unreachable)?;
            env.ops.mgmt(method, path, &t, body)
        }
        r => r,
    }
}

// ── preflight ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct EnableRequest {
    pub tarball_path: Option<std::path::PathBuf>,
    pub recovery_key_file: Option<std::path::PathBuf>,
    /// `k2` (default) or `standalone` (Sew's own password logins). Fixed
    /// for the life of an install: switching is a fresh install.
    pub provider: Option<String>,
    /// Also set up voice once chat runs (K13).
    pub voice: Option<super::voice::InstallRequest>,
    /// S6 (voice rooms PRD v1.9 §7.2): stop after Sew's own `install`
    /// (master key, launch key, binary, config, units): units stay stopped,
    /// no database runs; the row is left `disabled` with
    /// `enableProgress.setupOnly`. A later normal enable starts it.
    pub setup_only: bool,
    /// K2 started this itself (S6's set-up or its Pro start): the RAM and
    /// disk checks are the small-box floor's ([`super::autosetup::floor`],
    /// checked before), so they warn here instead of refusing.
    pub auto: bool,
}

impl EnableRequest {
    pub fn provider(&self) -> &str {
        self.provider.as_deref().unwrap_or(pin::PROVIDER_K2)
    }
}

/// The identity provider an install was made with (recorded in the enable
/// progress; `k2` for installs from before the choice existed).
pub fn row_provider(row: &Row) -> String {
    row.enable_progress
        .as_ref()
        .and_then(|p| p.get("provider"))
        .and_then(Value::as_str)
        .unwrap_or(pin::PROVIDER_K2)
        .to_string()
}

pub const GIB: u64 = 1024 * 1024 * 1024;

fn check(id: &str, status: &str, detail: impl Into<String>, hint: impl Into<String>) -> Value {
    json!({"id": id, "status": status, "detail": detail.into(), "hint": hint.into()})
}

/// Sew's `shared` profile split on this box (S6 §13): `sew` 15% (1–8 GiB),
/// `sew-db` 15% (1–16 GiB).
pub fn memory_split(total: u64) -> Value {
    let pct = total / 100 * 15;
    let sew = pct.clamp(GIB, 8 * GIB);
    let db = pct.clamp(GIB, 16 * GIB);
    json!({"totalBytes": total, "sewBytes": sew, "sewDbBytes": db})
}

fn gib(b: u64) -> String {
    format!("{:.1} GiB", b as f64 / GIB as f64)
}

fn master_key_present(env: &Env, row: Option<&Row>) -> bool {
    row.and_then(|r| r.master_key_ref.as_deref())
        .is_some_and(|r| matches!(env.secrets.resolve(r), Ok(Some(_))))
}

/// The read-only checks (`GET /cli/sew/preflight`; enable refuses on any
/// `fail`). Never changes anything.
pub fn preflight(env: &Env, req: &EnableRequest) -> Vec<Value> {
    let mut c = Vec::new();
    if !env.ops.linux() {
        c.push(check("os", "fail", "not Linux", "Chat and voice run on Linux servers only"));
        return c;
    }
    c.push(check("os", "ok", "Linux", ""));
    let arch = env.ops.arch();
    if k2_root_proto::version::arch_ok(&arch) {
        c.push(check("arch", "ok", &arch, ""));
    } else {
        c.push(check("arch", "fail", &arch, "Sew ships x86_64 and aarch64"));
    }
    match env.ops.systemd_version() {
        Some(v) if v >= 250 => c.push(check("systemd", "ok", format!("systemd {v}"), "")),
        Some(v) => c.push(check(
            "systemd",
            "fail",
            format!("systemd {v}"),
            "Sew needs systemd 250 or newer (encrypted credentials): Ubuntu 24.04 or Debian 12+",
        )),
        None => c.push(check("systemd", "fail", "systemctl --version unreadable", "Sew needs systemd 250 or newer")),
    }
    // A first install: exactly the major `sew install` is told (`pg_major`),
    // never "any ≥ 16": K2's own PGDG 17 next to it must not satisfy this
    // check. Once Sew has written its install (the enable step `install`
    // is done, so enable never runs `sew install` again and reconfigure
    // names no major), the install's sew.toml keeps its own major, which
    // may differ (sewlab's sew-db runs on 17): any complete major passes.
    let pg = env.ops.pg_majors();
    let want = pin::SEW_PG_MAJOR;
    let installed = store::load().is_some_and(|r| step_done(&r.enable_progress, "install"));
    if pg.contains(&want) {
        c.push(check("postgres", "ok", format!("PostgreSQL {want} binaries (sew-db)"), ""));
    } else if installed && !pg.is_empty() {
        c.push(check(
            "postgres",
            "ok",
            format!("PostgreSQL {pg:?} binaries; this Sew install's own config names its major (sew-db)"),
            "",
        ));
    } else if !installed && helper_adds_pg_majors(env) {
        // The enable machine asks the helper for it, once every other check passed.
        c.push(check(
            "postgres",
            "ok",
            format!(
                "PostgreSQL {want} binaries missing: {PRODUCT_NAME} installs them through the root helper, with no second cluster \
                 ({PG_SOURCE_WORDS})"
            ),
            "",
        ));
    } else {
        // `pg add-major` answers only the daemon (caller_not_daemon, root too),
        // so a person never runs it: the way on is a helper K2 can ask, or apt.
        let by_hand = format!(
            "Sew needs the postgresql-{want} package (/usr/lib/postgresql/{want}/bin/postgres, initdb, pg_dump, pg_restore) \
             without a second cluster: as root, install postgresql-{want} and postgresql-client-{want} ({PG_SOURCE_WORDS}) \
             with create_main_cluster = false in /etc/postgresql-common/createcluster.conf, then run this again. Keep it \
             installed while Sew is"
        );
        c.push(check(
            "postgres",
            "fail",
            if pg.is_empty() {
                "no PostgreSQL server binaries under /usr/lib/postgresql".to_string()
            } else {
                format!("PostgreSQL {pg:?} found, not {want}")
            },
            if installed {
                by_hand
            } else {
                format!("{PRODUCT_NAME} installs it itself through a current root helper: {CLI_NAME} root-helper update, then run this again. {by_hand}")
            },
        ));
    }
    let helper_ok = match helper_check(env) {
        Ok(()) => {
            c.push(check("helper", "ok", format!("k2-root-helper protocol {}", env.ops.helper_state().protocol), ""));
            true
        }
        Err(f) => {
            c.push(check("helper", "fail", f.code, f.hint));
            false
        }
    };
    match pinned_artifact(&arch) {
        Ok(_) => c.push(check("pin", "ok", format!("Sew {}", pinned().version), "")),
        Err(e) => c.push(check("pin", "fail", e, concat!("this ", product_name!(), " build pins no Sew release for this CPU"))),
    }
    let st = if helper_ok { box_status(env) } else { None };
    let (present, version, known) = st.as_ref().map(on_disk).unwrap_or((false, None, false));
    let pin_v = pinned().version;
    if present && !known {
        // The helper's own words when it refused the file itself (owner,
        // mode, not a regular file), else an unknown sha.
        match st.as_ref().and_then(|s| s.pointer("/binary/error")).and_then(Value::as_str) {
            Some(why) => c.push(check(
                "binary",
                "fail",
                why.trim_start_matches("sew helper: ").to_string(),
                "Sew's binary must be root:root and not group/other-writable: reinstall it from a pinned release",
            )),
            None => c.push(check("binary", "fail", concat!("/usr/local/bin/sew is not a Sew release this ", product_name!(), " knows"), "remove it or reinstall from a pinned release")),
        }
    } else if let Some(v) = &version {
        if v == pin_v {
            c.push(check("binary", "ok", format!("Sew {v} installed"), ""));
        } else {
            c.push(check("binary", "fail", format!("Sew {v} installed, the pin is {pin_v}"), concat!("enable installs nothing over it: ", cli_name!(), " hostchat upgrade")));
        }
    } else {
        c.push(check("binary", "ok", "not installed", ""));
    }
    let have_bin = version.as_deref() == Some(pin_v);
    match (&req.tarball_path, have_bin) {
        (_, true) => c.push(check("source", "ok", "the pinned binary is already installed", "")),
        (Some(p), _) => c.push(check("source", "ok", format!("--tarball {}", p.display()), "")),
        (None, false) => c.push(source_check(env, &arch)),
    }
    // S6: K2's own set-up and Pro start check the small-box floor
    // (`autosetup::floor`) before they get here; these two only warn then.
    let fail = if req.auto { "warn" } else { "fail" };
    match env.ops.mem_total() {
        Some(m) if m < 4 * GIB => c.push(check("ram", fail, gib(m), concat!("Sew on a ", product_name!(), " box needs at least 4 GiB of RAM"))),
        Some(m) => {
            let split = memory_split(m);
            let detail = format!(
                "{} total; sew {}, sew-db {}",
                gib(m),
                gib(split["sewBytes"].as_u64().unwrap_or(0)),
                gib(split["sewDbBytes"].as_u64().unwrap_or(0))
            );
            if m < 8 * GIB {
                c.push(check("ram", "warn", detail, "under 8 GiB the 1 GiB floors give Sew a large share of the box"));
            } else {
                c.push(check("ram", "ok", detail, ""));
            }
        }
        None => c.push(check("ram", "warn", "MemTotal unreadable", "")),
    }
    match env.ops.disk_free("/var/lib") {
        Some(f) if f < 10 * GIB => c.push(check("disk", fail, format!("{} free on /var/lib", gib(f)), "Sew needs 10 GiB free on /var/lib")),
        Some(f) if f < 20 * GIB => c.push(check("disk", "warn", format!("{} free on /var/lib", gib(f)), "20 GiB or more is safer")),
        Some(f) => c.push(check("disk", "ok", format!("{} free on /var/lib", gib(f)), "")),
        None => c.push(check("disk", "warn", "statvfs(/var/lib) failed", "")),
    }
    let sew_active = env.ops.unit(UNIT_SEW).is_active();
    if !sew_active && env.ops.port_taken("127.0.0.1", SEW_CLIENT_PORT, false) {
        // A set-up that starts nothing doesn't need the port yet (the start
        // checks it again).
        let st = if req.setup_only { "warn" } else { "fail" };
        c.push(check("port", st, format!("127.0.0.1:{SEW_CLIENT_PORT} is taken"), "Sew's client API listens there"));
    } else {
        c.push(check("port", "ok", format!("127.0.0.1:{SEW_CLIENT_PORT}"), ""));
    }
    // Voice (K13): reported now so the owner sees it before turning voice
    // on; never a hard stop for chat.
    let media_taken: Vec<String> = [
        ("127.0.0.1", SEW_MEDIA_LOOPBACK_PORT, false),
        ("0.0.0.0", SEW_MEDIA_TCP_PORT, false),
        ("0.0.0.0", SEW_MEDIA_UDP_PORT, true),
        ("0.0.0.0", SEW_TURN_TLS_PORT, false),
    ]
    .iter()
    .filter(|(a, p, u)| env.ops.port_taken(a, *p, *u))
    .map(|(_, p, u)| format!("{} {p}", if *u { "UDP" } else { "TCP" }))
    .collect();
    if media_taken.is_empty() {
        c.push(check("voice_ports", "ok", "TCP 7880 (loopback), TCP 7881, UDP 7882, TCP 5349 free", "open 7881/tcp, 7882/udp and 5349/tcp in the host and provider firewalls for voice"));
    } else {
        c.push(check("voice_ports", "warn", format!("taken: {}", media_taken.join(", ")), "voice needs these ports; chat does not"));
    }
    if env.ops.port_taken("0.0.0.0", 443, false) {
        c.push(check("turn_443", "info", ":443 is taken on this box (Stalwart or Caddy)", "TURN on 443 is not offered here; TURN-TLS uses 5349"));
    } else {
        c.push(check("turn_443", "info", ":443 is free", "TURN on 443 could be offered (voice)"));
    }
    // Sew adopts an existing `sew` user as its service account: never a
    // login account (sewlab 2026-10-16). Sew's own account passes.
    c.push(super::service_user::preflight_check(env.ops));
    let row = store::load();
    let has_key = master_key_present(env, row.as_ref());
    let data = env.ops.path_exists(SEW_DATA_DIR) || env.ops.path_exists(SEW_CONFIG_DIR);
    if data && !has_key && req.recovery_key_file.is_none() {
        c.push(check(
            "existing_data",
            "fail",
            concat!("Sew data or config is on this box and the ", product_name!(), " vault holds no Sew master key"),
            concat!("give the recovery key: ", cli_name!(), " hostchat enable --recovery-key-file <file>"),
        ));
    } else {
        c.push(check("existing_data", "ok", if data { "existing Sew data will be adopted" } else { "no Sew data" }, ""));
    }
    match env.ops.daemon_port() {
        Some(p) => c.push(check("daemon_port", "ok", format!("JWKS at http://127.0.0.1:{p}/v1/chat/jwks"), "")),
        None => c.push(check("daemon_port", "fail", "the daemon's HTTP port is unknown", "retry once the daemon is ready")),
    }
    // A read probe: never writes the vault.
    if !has_key && env.secrets.resolve("sewsec_probe_000000000000").is_err() {
        c.push(check("vault", "fail", concat!("the ", product_name!(), " vault isn't open"), concat!("Sew's master key lives in the vault: open it first (", cli_name!(), " vault status)")));
    } else if has_key {
        c.push(check("vault", "ok", concat!("the ", product_name!(), " vault holds Sew's master key"), ""));
    } else {
        c.push(check("vault", "ok", concat!("the ", product_name!(), " vault is open (enable stores a new Sew master key there)"), ""));
    }
    c
}

/// The `source` check with no `--tarball` (0.46.7): the pinned release is
/// in K2's cache, or its download answers (a HEAD, a few seconds), or the
/// words for fetching it by hand.
fn source_check(env: &Env, arch: &str) -> Value {
    let Ok(art) = pinned_artifact(arch) else {
        return check("source", "fail", "no pinned Sew release for this CPU", "");
    };
    let f = ReleaseFile::core(pinned().version, art);
    let src = env.ops.release_source();
    if fetch::cached(&src, &f).is_some() {
        return check("source", "ok", format!("{} is in {PRODUCT_NAME}'s download cache", f.label), "");
    }
    match fetch::probe(&src, &f) {
        Ok(Some(n)) => check("source", "ok", format!("will download {} ({}) from Sew's GitHub releases on enable", f.label, fetch::size_words(n)), ""),
        Ok(None) => check("source", "ok", format!("will download {} from Sew's GitHub releases on enable", f.label), ""),
        Err(e) => check("source", "fail", format!("can't download {}: {e}", f.label), f.by_hand(concat!(cli_name!(), " hostchat enable --tarball"))),
    }
}

// ── release files (0.46.7) ───────────────────────────────────────────────

/// Download progress for `f`, handed to `save` at most twice a second and
/// at the end (`{file, label, url, bytes, total, source}`).
fn download_note<'a>(f: &'a ReleaseFile, save: &'a dyn Fn(Value)) -> impl Fn(u64, Option<u64>) + 'a {
    let last = std::cell::Cell::new(None::<std::time::Instant>);
    move |n, total| {
        let now = std::time::Instant::now();
        let end = total == Some(n);
        if !end && last.get().is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(500)) {
            return;
        }
        last.set(Some(now));
        save(json!({"file": f.name, "label": f.label, "url": f.url(), "bytes": n, "total": total, "source": "download"}));
    }
}

/// Why a pinned file could not be had, with what to fetch by hand (`cmd`
/// is the command that takes the file).
pub(crate) fn fetch_refusal(f: &ReleaseFile, e: &FetchError, cmd: &str) -> String {
    match e {
        FetchError::Unreachable(why) => format!("could not download {} ({why}). {}", f.label, f.by_hand(cmd)),
        FetchError::Cache(why) => format!("could not keep {} ({why}). {}", f.label, f.by_hand(cmd)),
        FetchError::Mismatch(m) => format!("{m}. {}", f.by_hand(cmd)),
        FetchError::Refused(m) => format!("{m}; nothing was installed. {}", f.by_hand(cmd)),
    }
}

/// The pinned file `f` with no path given: K2's cache, else a download
/// into it (progress to `save`). Verified against the pin either way.
pub(crate) fn obtain_release(env: &Env, f: &ReleaseFile, cmd: &str, save: &dyn Fn(Value)) -> Result<std::path::PathBuf, String> {
    let o = fetch::obtain(&env.ops.release_source(), f, &download_note(f, save)).map_err(|e| fetch_refusal(f, &e, cmd))?;
    if o.how == "cache" {
        save(json!({"file": f.name, "label": f.label, "url": f.url(), "source": "cache"}));
    }
    k2_core::log_debug!("[sew] {} from {}: {}", f.label, o.how, o.path.display());
    Ok(o.path)
}

fn failed(checks: &[Value]) -> bool {
    checks.iter().any(|c| c["status"] == "fail")
}

/// The enable refusal's hint: the failing checks in words, so `k2 hostchat
/// enable` says why without the report.
fn refusal_hint(checks: &[Value]) -> String {
    let why: Vec<String> = checks
        .iter()
        .filter(|c| c["status"] == "fail")
        .map(|c| {
            let d = c["detail"].as_str().unwrap_or_default().trim_end_matches('.');
            match c["hint"].as_str().unwrap_or_default() {
                "" => format!("{d}."),
                h => format!("{d}. {h}"),
            }
        })
        .collect();
    format!("the box is not ready for chat and voice; nothing was changed. {}", why.join(" "))
}

// ── progress ─────────────────────────────────────────────────────────────

fn step_done(p: &Option<Value>, step: &str) -> bool {
    p.as_ref().and_then(|p| p.pointer(&format!("/steps/{step}"))).is_some()
}

fn mark(p: &mut Option<Value>, step: &str, now: i64) {
    let v = p.get_or_insert_with(|| json!({"steps": {}, "current": null}));
    if !v["steps"].is_object() {
        v["steps"] = json!({});
    }
    v["steps"][step] = json!({"at": now});
}

fn set_current(p: &mut Option<Value>, step: Option<&str>) {
    let v = p.get_or_insert_with(|| json!({"steps": {}, "current": null}));
    v["current"] = json!(step);
}

fn save_enable(env: &Env, f: impl FnOnce(&mut Row)) {
    if let Err(e) = store::update(env.ops.now(), f) {
        k2_core::log_debug!("[sew] {e}");
    }
}

// ── enable ───────────────────────────────────────────────────────────────

/// The synchronous part of `POST /cli/sew/server/enable`: already-healthy
/// no-op, latch, preflight, row. `Ok(Err(body))` = answered without a
/// machine (already enabled).
pub fn enable_begin<'a>(env: &Env<'a>, req: &EnableRequest) -> R<Result<Latch<'a>, Value>> {
    need_released(env)?;
    if !env.ops.linux() {
        return Err(unsupported());
    }
    if let Some(r) = store::load() {
        if matches!(r.status.as_str(), "running" | "degraded")
            && r.installed_version.as_deref() == Some(pinned().version)
            && env.ops.unit(UNIT_DB).is_active()
            && env.ops.unit(UNIT_SEW).is_active()
        {
            return Ok(Err(json!({"ok": true, "alreadyEnabled": true, "state": r.status})));
        }
        if r.status == "upgrading" {
            return Err(no("upgrade_in_progress", 409, concat!("a Sew upgrade is recorded as running: wait for it or check ", cli_name!(), " hostchat status")));
        }
        let had = row_provider(&r);
        let installed_once = r.install_id.is_some() || step_done(&r.enable_progress, "install");
        if installed_once && had != req.provider() {
            return Err(no(
                "provider_fixed",
                409,
                format!(
                    "this Sew install uses identity '{had}'; it can only change with a fresh install \
                     ({CLI_NAME} hostchat purge --confirm-hostname <host>, then {CLI_NAME} hostchat enable --identity {})",
                    req.provider()
                ),
            ));
        }
    }
    if !matches!(req.provider(), pin::PROVIDER_K2 | pin::PROVIDER_STANDALONE) {
        return Err(no("bad_request", 400, "identity is k2 or standalone"));
    }
    let latch = begin(env)?;
    let checks = preflight(env, req);
    if failed(&checks) {
        return Err(with(no("preflight_failed", 409, refusal_hint(&checks)), json!({"report": checks})));
    }
    let now = env.ops.now();
    let mut row = store::load().unwrap_or_else(|| Row::new(pinned().version, now));
    row.status = "installing".into();
    row.pinned_version = pinned().version.into();
    row.last_error = None;
    row.updated_at = now;
    set_current(&mut row.enable_progress, Some("master-key"));
    if let Some(p) = row.enable_progress.as_mut() {
        p["provider"] = json!(req.provider());
        // S6: who started this run (K2's set-up / Pro start, or a person),
        // and whether it stops once Sew is installed.
        p["auto"] = json!(req.auto);
        p["setupOnly"] = json!(req.setup_only);
    }
    store::save(&row).map_err(|e| no("db_error", 500, e))?;
    Ok(Ok(latch))
}

/// The enable machine (S29 §11.3). Records progress; any failure leaves
/// `status = error` with `last_error = "<step>: <why>"`; re-POST resumes.
pub fn enable_machine(env: &Env, req: &EnableRequest) -> Result<(), String> {
    let res = enable_steps(env, req);
    if let Err((step, e)) = &res {
        let msg = format!("{step}: {e}");
        save_enable(env, |r| {
            r.status = "error".into();
            r.last_error = Some(msg.clone());
        });
        changed("enable-failed");
        return Err(msg);
    }
    changed(if req.setup_only { "set-up" } else { "enabled" });
    Ok(())
}

type StepErr = (&'static str, String);

fn step(env: &Env, name: &'static str) {
    save_enable(env, |r| set_current(&mut r.enable_progress, Some(name)));
}

/// Where `pg add-major 16` takes Sew's Postgres from: the distro's own package
/// where the distro's major is 16 (`k2_root_proto::pg_major::CODENAMES`: Ubuntu
/// 24.04), else apt.postgresql.org with K2's pinned key. A test holds it to the table.
pub const PG_SOURCE_WORDS: &str = "Ubuntu 24.04's own package; on Ubuntu 22.04 and Debian, apt.postgresql.org";

/// The helper serves `pg add-major`: protocol 9 AND `namespaces.pgmajor`.
fn helper_adds_pg_majors(env: &Env) -> bool {
    let st = env.ops.helper_state();
    st.usable(k2_root_proto::version::PGMAJOR_MIN_PROTOCOL)
        && st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/pgmajor")).and_then(Value::as_bool) == Some(true)
}

/// A first install on a box without Sew's Postgres binaries: the helper installs
/// the major (the distro's own package where that is the major, else
/// apt.postgresql.org with K2's pinned key; it never makes a cluster). Nothing is asked
/// of a box that has them, and the binaries themselves are the answer.
fn ensure_pg_major(env: &Env) -> Result<(), String> {
    let want = pin::SEW_PG_MAJOR;
    if env.ops.pg_majors().contains(&want) {
        return Ok(());
    }
    let argv = ["pg".to_string(), "add-major".to_string(), want.to_string()];
    let v = env.ops.helper(&argv, None).map_err(|e| format!("{PRODUCT_NAME} could not install PostgreSQL {want} through the root helper: {e}"))?;
    if !env.ops.pg_majors().contains(&want) {
        return Err(format!("the root helper answered {} but the PostgreSQL {want} binaries are still missing", short(&v)));
    }
    Ok(())
}

fn done(env: &Env, name: &'static str) {
    let now = env.ops.now();
    save_enable(env, |r| mark(&mut r.enable_progress, name, now));
}

fn poll_active(env: &Env, units: &[&str], secs: u32) -> Result<(), String> {
    for _ in 0..secs {
        let infos: Vec<UnitInfo> = units.iter().map(|u| env.ops.unit(u)).collect();
        if infos.iter().all(UnitInfo::is_active) {
            return Ok(());
        }
        if let Some((u, i)) = units.iter().zip(&infos).find(|(_, i)| i.active == "failed") {
            if i.exec_main_status == 78 {
                return Err(format!("{u} refused its config or credentials (exit 78): journalctl -u {u}"));
            }
            return Err(format!("{u} failed ({}): journalctl -u {u}", if i.result.is_empty() { "failed" } else { &i.result }));
        }
        env.ops.sleep_ms(1000);
    }
    Err(format!("{} not active after {secs} s", units.join(" + ")))
}

/// The pinned core tarball, staged through the helper. Source order
/// (0.46.7): the `--tarball` the owner named, else K2's cache, else Sew's
/// GitHub release ([`fetch`]); `cmd` is the command an offline box runs
/// instead. The bytes are checked against the pin before the helper sees
/// them; the App kit comes from beside `--tarball`, or with the download.
fn stage_tarball(env: &Env, path: Option<&std::path::Path>, cmd: &str, save: &dyn Fn(Value)) -> Result<(), String> {
    let art = pinned_artifact(&env.ops.arch())?;
    let f = ReleaseFile::core(pinned().version, art);
    let (p, given) = match path {
        Some(p) => {
            if !p.is_absolute() {
                return Err("--tarball must be an absolute path".into());
            }
            save(json!({"file": f.name, "label": f.label, "source": "tarball", "path": p.display().to_string()}));
            (p.to_path_buf(), true)
        }
        None => (obtain_release(env, &f, cmd, save)?, false),
    };
    let bytes = env.ops.read_file(&p, MAX_TARBALL)?;
    if !crate::update_routes::verify_sha256(&bytes, art.tarball_sha256) {
        return Err(format!("sha256 mismatch: {} is not Sew {} for {} — NOT installing", p.display(), pinned().version, art.triple));
    }
    if given {
        keep_app_kit_beside(env, &p)?;
    } else {
        fetch_app_kit(env, save)?;
    }
    helper(env, &["stage"], Some(&bytes)).map(|_| ())
}

/// With no `--tarball`: the pinned release's App kit from K2's cache or
/// Sew's GitHub release, verified and kept for `k2 app sdk add --sew`.
/// Unreachable is logged and skipped (chat does not need the kit, and
/// `k2 app sdk add --sew` says how to add it); bytes that are not the
/// pinned kit stop the install before any change.
fn fetch_app_kit(env: &Env, save: &dyn Fn(Value)) -> Result<(), String> {
    let pin_v = pinned().version;
    let Some(kit) = pin::app_kit(pin_v) else { return Ok(()) };
    if matches!(k2_core::app_sdk::load_kit(kit.version, kit.sha256), Ok(Some(_))) {
        return Ok(());
    }
    let f = ReleaseFile::app_kit(pin_v, kit);
    let o = match fetch::obtain(&env.ops.release_source(), &f, &download_note(&f, save)) {
        Ok(o) => o,
        Err(e @ (FetchError::Mismatch(_) | FetchError::Refused(_))) => return Err(fetch_refusal(&f, &e, concat!(cli_name!(), " app sdk kit"))),
        Err(e) => {
            k2_core::log_debug!("[sew] {} not fetched ({e}); {CLI_NAME} app sdk add --sew waits for {CLI_NAME} app sdk kit", f.label);
            return Ok(());
        }
    };
    let bytes = env.ops.read_file(&o.path, k2_core::app_sdk::sew_kit::MAX_KIT)?;
    k2_core::app_sdk::store_kit(&bytes, kit.version, kit.sha256)
        .map(|_| ())
        .map_err(|e| format!("{} is not Sew's App kit {} ({e}) — NOT installing", o.path.display(), kit.version))
}

/// 0.46.6: Sew's App kit (`sew-app-kit-<pin>.tar.gz`, Sew 0.5.0 on) beside
/// the release tarball: verified against its pinned sha256 and kept,
/// read-only, for `k2 app sdk add --sew` (`k2_core::app_sdk::store_kit`).
/// No kit pinned for this release, or none beside the tarball: nothing to
/// do (`--sew` says how to add it later). A kit that doesn't match its pin
/// stops the install or upgrade before any change.
pub(crate) fn keep_app_kit_beside(env: &Env, tarball: &std::path::Path) -> Result<(), String> {
    let pin = pinned().version;
    let Some(kit) = pin::app_kit(pin) else { return Ok(()) };
    let Some(path) = tarball.parent().map(|d| d.join(k2_core::app_sdk::sew_kit::file_name(kit.version))) else {
        return Ok(());
    };
    let bytes = match env.ops.read_file(&path, k2_core::app_sdk::sew_kit::MAX_KIT) {
        Ok(b) => b,
        Err(e) if e.contains("No such file") => {
            k2_core::log_debug!("[sew] no App kit beside the tarball ({}): {CLI_NAME} app sdk add --sew waits for {CLI_NAME} app sdk kit", path.display());
            return Ok(());
        }
        Err(e) => return Err(format!("Sew's App kit: {e}")),
    };
    k2_core::app_sdk::store_kit(&bytes, kit.version, kit.sha256)
        .map(|_| ())
        .map_err(|e| format!("{} is not Sew's App kit {} ({e}) — NOT installing", path.display(), kit.version))
}

fn enable_steps(env: &Env, req: &EnableRequest) -> Result<(), StepErr> {
    let pin_v = pinned().version;
    let row = store::load().ok_or(("row", "the sew_server row vanished".to_string()))?;
    let marked = |s: &str| step_done(&row.enable_progress, s);

    if !marked("install") {
        step(env, "postgres");
        ensure_pg_major(env).map_err(|e| ("postgres", e))?;
    }

    // 1. master-key (marked): keep the vault's, adopt a recovery key, or make one.
    step(env, "master-key");
    if !marked("master-key") || !master_key_present(env, Some(&row)) {
        let existing = row.master_key_ref.as_deref().and_then(|r| env.secrets.resolve(r).ok().flatten());
        let from_file = match &req.recovery_key_file {
            Some(p) => {
                let raw = env.ops.read_file(p, 64).map_err(|e| ("master-key", e))?;
                let text = String::from_utf8(raw).map_err(|_| ("master-key", "the recovery key file is not text".to_string()))?;
                let text = text.strip_suffix('\n').unwrap_or(&text).to_string();
                if !pin::master_key_text_ok(&text) {
                    return Err(("master-key", "the recovery key file does not hold a Sew recovery key (43 base64url characters)".into()));
                }
                Some(text)
            }
            None => None,
        };
        let key_ref = match (existing, from_file) {
            (Some(k), Some(f)) if k != f => {
                return Err(("master-key", concat!("the vault already holds a different Sew master key; ", product_name!(), " will not replace it").into()))
            }
            (Some(_), _) => row.master_key_ref.clone().expect("resolved above"),
            (None, Some(f)) => env.secrets.store("master", &f).map_err(|e| ("master-key", e))?,
            (None, None) => {
                let k = super::secrets::generate_master_key().map_err(|e| ("master-key", e))?;
                env.secrets.store("master", &k).map_err(|e| ("master-key", e))?
            }
        };
        let now = env.ops.now();
        let fresh = row.master_key_ref.as_deref() != Some(key_ref.as_str());
        save_enable(env, |r| {
            if fresh {
                r.master_key_created_at = Some(now);
                r.recovery_shown_at = None;
            }
            r.master_key_ref = Some(key_ref.clone());
        });
    }
    done(env, "master-key");
    let row = store::load().ok_or(("row", "the sew_server row vanished".to_string()))?;
    let key = row
        .master_key_ref
        .as_deref()
        .and_then(|r| env.secrets.resolve(r).ok().flatten())
        .ok_or(("master-key", "the vault lost Sew's master key".to_string()))?;
    // The recovery key stays in the vault for the owner (`sew-launch-key`,
    // every enable: a new key, an adopted --recovery-key-file, or a re-run).
    put_recovery_copy(env, &key).map_err(|e| ("master-key", e))?;

    // 2–3. stage + install-bin (marked; skipped when the pin is on disk).
    let st = box_status(env).ok_or(("stage", "engine sew status failed".to_string()))?;
    let (_, on_disk_v, _) = on_disk(&st);
    if on_disk_v.as_deref() != Some(pin_v) {
        step(env, "stage");
        let note = |d: Value| {
            save_enable(env, |r| {
                let p = r.enable_progress.get_or_insert_with(|| json!({"steps": {}, "current": null}));
                p["download"] = d.clone();
            })
        };
        stage_tarball(env, req.tarball_path.as_deref(), concat!(cli_name!(), " hostchat enable --tarball"), &note).map_err(|e| ("stage", e))?;
        done(env, "stage");
        step(env, "install-bin");
        helper(env, &["install-bin"], None).map_err(|e| ("install-bin", e))?;
    } else {
        done(env, "stage");
    }
    done(env, "install-bin");

    // 4. install (marked): Sew writes its config, units and credential.
    let mut allow_changed = false;
    if !marked("install") {
        step(env, "install");
        let port = env.ops.daemon_port().ok_or(("install", "the daemon's HTTP port is unknown".to_string()))?;
        let body = if req.provider() == pin::PROVIDER_STANDALONE {
            json!({"provider": pin::PROVIDER_STANDALONE, "masterKey": key})
        } else {
            json!({"jwksUrl": format!("http://127.0.0.1:{port}/v1/chat/jwks"), "masterKey": key})
        };
        let out = helper(env, &["install"], Some(body.to_string().as_bytes())).map_err(|e| ("install", e))?;
        if let Some(n) = sew_exit(&out).filter(|n| *n != 0) {
            return Err(("install", install_refusal(n, &out)));
        }
        let installed = out.pointer("/sew/versions/sew").and_then(Value::as_str).unwrap_or(pin_v);
        if installed.split('+').next() != Some(pin_v) {
            return Err(("install", format!("Sew reports version {installed}, the pin is {pin_v}")));
        }
        // SW5: Sew wrote the daemon's uid to [mgmt] allow_uids itself; a
        // sew.service that was already up must restart to read it.
        allow_changed = out.pointer("/allowUid/restartNeeded").and_then(Value::as_bool).unwrap_or(false);
        done(env, "install");
    }

    // S6 (voice rooms PRD v1.9 §7.2): set up, not started. Units stay
    // stopped and no database runs until a normal enable (the Pro start or
    // a person) resumes from here: master-key, stage and install are marked.
    if req.setup_only {
        let _ = helper(env, &["unstage"], None);
        let now = env.ops.now();
        save_enable(env, |r| {
            r.status = "disabled".into();
            r.installed_version = Some(pin_v.into());
            r.installed_at = r.installed_at.or(Some(now));
            r.last_error = None;
            set_current(&mut r.enable_progress, None);
            if let Some(p) = r.enable_progress.as_mut() {
                p["result"] = json!("set-up");
                p["setupOnly"] = json!(true);
            }
        });
        return Ok(());
    }

    // 5+. systemd and the links: EVERY enable.
    step(env, "enable-units");
    helper(env, &["systemctl", "enable"], None).map_err(|e| ("enable-units", e))?;
    done(env, "enable-units");

    step(env, "db");
    helper(env, &["systemctl", "start-db"], None).map_err(|e| ("db", e))?;
    poll_active(env, &[UNIT_DB], 120).map_err(|e| ("db", e))?;
    done(env, "db");

    step(env, "migrate");
    helper(env, &["systemctl", "migrate"], None).map_err(|e| ("migrate", e))?;
    let m = env.ops.unit(UNIT_MIGRATE);
    if m.exec_main_status == 78 {
        return Err(("migrate", "the database schema is newer than this binary or a migration checksum changed (exit 78)".into()));
    }
    if m.active == "failed" {
        return Err(("migrate", "sew-migrate.service failed: journalctl -u sew-migrate.service".into()));
    }
    done(env, "migrate");

    step(env, "start");
    helper(env, &["systemctl", "start"], None).map_err(|e| ("start", e))?;
    if allow_changed {
        // SW7: Sew reads [mgmt] allow_uids at start; a sew that was already
        // running must restart to let the daemon onto the socket.
        helper(env, &["systemctl", "restart"], None).map_err(|e| ("start", e))?;
    }
    poll_active(env, &[UNIT_DB, UNIT_SEW], 120).map_err(|e| ("start", e))?;
    done(env, "start");

    step(env, "token");
    fetch_token(env).map_err(|e| ("token", e))?;
    done(env, "token");

    step(env, "health");
    wait_health(env, 30).map_err(|e| ("health", e))?;
    done(env, "health");

    step(env, "link");
    let status = mgmt(env, "GET", "/mgmt/v1/status", None).map_err(|e| ("link", e.to_string()))?;
    let install_id = link_check(&status, pin_v, &key, req.provider()).map_err(|e| ("link", e))?;
    done(env, "link");

    let _ = helper(env, &["unstage"], None);
    let now = env.ops.now();
    save_enable(env, |r| {
        r.status = "running".into();
        r.installed_version = Some(pin_v.into());
        r.install_id = Some(install_id.clone());
        r.installed_at = r.installed_at.or(Some(now));
        r.last_error = None;
        set_current(&mut r.enable_progress, None);
        if let Some(p) = r.enable_progress.as_mut() {
            p["result"] = json!("done");
        }
    });
    // S27: the grant hook now points at this install; `k2:owner` and the
    // chat grants provision through its outbox. Recorded, never a failure.
    if let Some(row) = store::load() {
        let hook = grant_hook_on(env, &row);
        save_enable(env, |r| {
            if let Some(p) = r.enable_progress.as_mut() {
                p["grantHook"] = hook.clone();
                p["owner"] = json!(if hook["target"] == "on" { "queued" } else { "pending" });
            }
        });
    }
    Ok(())
}

/// The link checks (S29 §11.3 step 11): provider k2, version = pin, an
/// install id, and the KEK id Sew reports = the vault key's.
pub fn link_check(status: &Value, pin_v: &str, key: &str, want_provider: &str) -> Result<String, String> {
    let provider = status.get("provider").and_then(Value::as_str).unwrap_or("");
    if provider == "standalone" && want_provider != "standalone" {
        return Err(concat!("a standalone Sew install is on this box; ", product_name!(), " will not adopt it").into());
    }
    if provider != want_provider {
        return Err(format!("Sew reports provider '{provider}', expected {want_provider}"));
    }
    let v = status.get("version").and_then(Value::as_str).unwrap_or("");
    if v.split('+').next() != Some(pin_v) {
        return Err(format!("Sew reports version {v}, the pin is {pin_v}"));
    }
    let id = status
        .get("install_id")
        .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))
        .filter(|s| s != "none" && pin::install_id_ok(s))
        .ok_or("Sew reports no install id")?;
    if let Some(kek) = status.pointer("/keys/kek_id").and_then(Value::as_str) {
        if kek != kek_id(key)? {
            return Err(concat!("Sew's KEK id does not match the master key in the ", product_name!(), " vault (k2_vault_key_mismatch)").into());
        }
    }
    Ok(id)
}

fn wait_health(env: &Env, tries: u32) -> Result<(), String> {
    let mut last = String::new();
    for i in 0..tries {
        match mgmt(env, "GET", "/mgmt/v1/health", None) {
            Ok(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => return Ok(()),
            Ok(v) => last = format!("health answered {v}"),
            Err(e) => last = e.to_string(),
        }
        if i + 1 < tries {
            env.ops.sleep_ms(1000);
        }
    }
    Err(format!("Sew never reported healthy: {last}"))
}

/// Why `sew install` (or `install --reconfigure`) said no, with K2's fix
/// for the refusals it knows. Sew 0.3.1 refuses `pg_major_ambiguous`
/// (exit 3) when it can't tell which Postgres major to use.
fn install_refusal(exit: i64, out: &Value) -> String {
    let m = sew_message(out);
    let code = out.pointer("/sew/error/code").and_then(Value::as_str).unwrap_or("");
    if code == "pg_major_ambiguous" || m.contains("pg_major_ambiguous") {
        return format!(
            "exit {exit}: Sew can't tell which Postgres major to use (pg_major_ambiguous): {m}. A first install asks \
             for Postgres {}; make sure /usr/lib/postgresql/{}/bin is complete ({CLI_NAME} hostchat preflight). A reconfigure \
             names no major (the install's own sew.toml does): check that Sew's config is still on the box",
            pin::SEW_PG_MAJOR,
            pin::SEW_PG_MAJOR
        );
    }
    format!("exit {exit}: {m}")
}

// ── install reconfigure (protocol 11, Sew 2026-10-27) ───────────────────

/// After an upgrade FROM a release below [`pin::SEW_RECONFIGURE_BELOW`]
/// (Sew 0.3.0) to one at or above it, K2 runs `sew install --reconfigure`.
pub fn needs_reconfigure(from: &str, to: &str) -> bool {
    let below = pin::SEW_RECONFIGURE_BELOW;
    version_cmp(from, below) == Some(std::cmp::Ordering::Less) && version_cmp(to, below) != Some(std::cmp::Ordering::Less)
}

// Sew 0.11.7's upgrade steps (the units note, the recording-only run).
#[path = "supervisor_upgrade.rs"]
mod upgrade_steps;
pub use upgrade_steps::units_note;
use upgrade_steps::{recording_only_machine, restore_failed_words, with_recorder_note};
pub use upgrade_steps::RECORDING_NEEDS_OLD_RELEASE;

/// The helper serves `engine sew install reconfigure`: protocol 11 AND
/// `namespaces.sewreconf`.
pub fn helper_reconfigures(env: &Env) -> bool {
    let st = env.ops.helper_state();
    st.usable(k2_root_proto::version::SEW_RECONFIGURE_MIN_PROTOCOL)
        && st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/sewreconf")).and_then(Value::as_bool) == Some(true)
}

/// K2's record of a reconfigure that did not happen (`~/.k2/sew/
/// reconfigure.json`): `{state: "reconfigure_blocked"|"reconfigure_failed",
/// code, hint, at, from, to, noticed}`. Status shows it; a successful
/// reconfigure removes it.
pub const RECONFIGURE_RECORD: &str = "reconfigure";
/// The alarm while a reconfigure is blocked on a person.
pub const ALARM_RECONFIGURE_BLOCKED: &str = "k2_reconfigure_blocked";
/// Sew 0.3.1's refusal when it adopted a pre-existing login account named
/// `sew` (uid ≥ UID_MIN, or a home outside /var/lib/sew): exit 3, nothing
/// changed. Fixing the account in place is a person step.
pub const SERVICE_ACCOUNT_UNSAFE: &str = "service_account_unsafe";

/// Why a reconfigure did not happen.
#[derive(Debug, Clone, PartialEq)]
pub enum ReconfErr {
    /// Sew refused for a reason only a person can fix (the upgrade stands).
    Blocked { code: String, hint: String },
    Failed(String),
}

impl std::fmt::Display for ReconfErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReconfErr::Blocked { code, hint } => write!(f, "reconfigure blocked ({code}): {hint}"),
            ReconfErr::Failed(m) => write!(f, "{m}"),
        }
    }
}

fn blocked_hint(code: &str) -> String {
    match code {
        SERVICE_ACCOUNT_UNSAFE => concat!("Sew runs as a pre-existing login account named `sew` (a uid at or above UID_MIN, or a \
            home outside /var/lib/sew), so `sew install --reconfigure` changed nothing. The upgrade itself is done and \
            chat keeps running. A person fixes the account in place (sew doctor shows service_accounts: fail), then runs \
            ", cli_name!(), " hostchat reconfigure.")
            .into(),
        other => format!("Sew refused to reconfigure ({other}); a person must look ({CLI_NAME} hostchat doctor), then run {CLI_NAME} hostchat reconfigure"),
    }
}

/// `sew install --reconfigure` through the helper (install's inputs, no
/// master key), then restart `sew` and K2's health check. The binary itself
/// is fine either way: never a rollback.
pub fn reconfigure_step(env: &Env) -> Result<Value, ReconfErr> {
    let failed = ReconfErr::Failed;
    if !helper_reconfigures(env) {
        return Err(failed(format!(
            "the root helper is older than protocol {}: {CLI_NAME} root-helper update, then {CLI_NAME} hostchat reconfigure",
            k2_root_proto::version::SEW_RECONFIGURE_MIN_PROTOCOL
        )));
    }
    let row = store::load().ok_or_else(|| failed("Chat and voice are not installed".into()))?;
    let body = if row_provider(&row) == pin::PROVIDER_STANDALONE {
        json!({"provider": pin::PROVIDER_STANDALONE})
    } else {
        let port = env.ops.daemon_port().ok_or_else(|| failed("the daemon's HTTP port is unknown".into()))?;
        json!({"jwksUrl": jwks_url_for(port)})
    };
    let out = helper(env, &["install", "reconfigure"], Some(body.to_string().as_bytes())).map_err(failed)?;
    match sew_exit(&out) {
        Some(0) => {}
        Some(3) if sew_code(&out).as_deref() == Some(SERVICE_ACCOUNT_UNSAFE) => {
            return Err(ReconfErr::Blocked { code: SERVICE_ACCOUNT_UNSAFE.into(), hint: blocked_hint(SERVICE_ACCOUNT_UNSAFE) });
        }
        Some(n) => return Err(failed(format!("sew install --reconfigure: {}", install_refusal(n, &out)))),
        None => {
            return Err(failed(format!("sew install --reconfigure: the helper answered without Sew's exit code: {}", short(&out))))
        }
    }
    helper(env, &["systemctl", "restart"], None).map_err(failed)?;
    health_check(env, pinned().version).map_err(failed)?;
    if let Err(e) = env.ops.record_save(RECONFIGURE_RECORD, None) {
        k2_core::log_debug!("[sew] reconfigure record: {e}");
    }
    Ok(out)
}

/// Sew's error code in an `engine sew` answer (`sew.error.code`, else a
/// known code named in the reason).
fn sew_code(v: &Value) -> Option<String> {
    if let Some(c) = v.pointer("/sew/error/code").and_then(Value::as_str) {
        return Some(c.to_string());
    }
    let m = sew_message(v);
    [SERVICE_ACCOUNT_UNSAFE, "pg_major_ambiguous"].iter().find(|c| m.contains(**c)).map(|c| c.to_string())
}

/// Record a reconfigure that did not happen. A block sends ONE owner
/// notice per code (the same block again is quiet); nothing retries.
pub fn note_reconfigure(env: &Env, e: &ReconfErr, from: &str, to: &str) {
    let prev = env.ops.record_load(RECONFIGURE_RECORD);
    let now = env.ops.now();
    let rec = match e {
        ReconfErr::Blocked { code, hint } => {
            let already = prev.as_ref().is_some_and(|p| p["state"] == "reconfigure_blocked" && p["code"] == code.as_str());
            if !already {
                env.ops.owner_notice(&format!("Sew upgraded to {to}; its reconfigure needs you ({code})"), hint);
            }
            json!({"state": "reconfigure_blocked", "code": code, "hint": hint, "at": now, "from": from, "to": to, "noticed": true})
        }
        ReconfErr::Failed(why) => json!({"state": "reconfigure_failed", "hint": why, "at": now, "from": from, "to": to}),
    };
    if let Err(err) = env.ops.record_save(RECONFIGURE_RECORD, Some(&rec)) {
        k2_core::log_debug!("[sew] reconfigure record: {err}");
    }
    changed("state");
}

/// `k2 hostchat restart` (S32 Q2, Sew's design; provisional until
/// the answer): bring Sew back in order — clear systemd's start limit
/// (protocol 11; skipped on an older helper), `sew-db`, then `sew`, then
/// wait for readiness (through an upgrade), then voice if installed. A
/// person or a Manage-Sew agent runs it; nothing calls it on its own.
pub fn restart(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(false)?;
    if matches!(row.status.as_str(), "disabled" | "installing" | "upgrading") {
        return Err(no(
            "not_restartable",
            409,
            format!("Chat and voice are {}: {CLI_NAME} hostchat enable (or wait for the running step)", row.status),
        ));
    }
    helper_check(env)?;
    let _l = begin(env)?;
    let mut steps = Vec::new();
    if helper_reconfigures(env) {
        helper(env, &["systemctl", "reset-failed"], None).map_err(|e| no("restart_failed", 500, e))?;
        steps.push("reset-failed");
    }
    helper(env, &["systemctl", "start-db"], None).map_err(|e| no("restart_failed", 500, e))?;
    poll_active(env, &[UNIT_DB], 120).map_err(|e| no("restart_failed", 500, e))?;
    steps.push("sew-db");
    helper(env, &["systemctl", "restart"], None).map_err(|e| no("restart_failed", 500, e))?;
    poll_active(env, &[UNIT_SEW], 60).map_err(|e| no("restart_failed", 500, e))?;
    steps.push("sew");
    let h = super::health::wait_ready(env, 60_000);
    if !h.ready {
        return Err(super::health::unavailable(&h));
    }
    if super::voice::load(env).installed && !env.ops.unit(UNIT_MEDIA).is_active() {
        helper(env, &["media", "enable"], None).map_err(|e| no("restart_failed", 500, format!("sew-media: {e}")))?;
        steps.push("sew-media");
    }
    changed("state");
    Ok(json!({"ok": true, "steps": steps, "apiHealth": h.json()}))
}

/// `POST /cli/sew/server/reconfigure` (Manage Sew): the same step by hand
/// (after a root-helper update, when the upgrade could not run it).
pub fn reconfigure(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    need_row(false)?;
    helper_check(env)?;
    let _l = begin(env)?;
    let v = store::load().and_then(|r| r.installed_version).unwrap_or_default();
    match reconfigure_step(env) {
        Ok(out) => {
            store::update(env.ops.now(), |r| {
                if r.last_error.as_deref().is_some_and(|e| e.contains("reconfigure")) {
                    r.last_error = None;
                }
            })
            .map_err(|e| no("db_error", 500, e))?;
            changed("state");
            Ok(json!({"ok": true, "sew": out["sew"]}))
        }
        Err(e) => {
            note_reconfigure(env, &e, &v, &v);
            Err(match e {
                ReconfErr::Blocked { code, hint } => {
                    let mut f = no("reconfigure_blocked", 409, hint);
                    f.extra = Some(json!({"state": "reconfigure_blocked", "code": code}));
                    f
                }
                ReconfErr::Failed(why) => no("reconfigure_failed", 500, why),
            })
        }
    }
}

/// Units active + mgmt healthy + Sew's version = `want`.
fn health_check(env: &Env, want: &str) -> Result<Value, String> {
    poll_active(env, &[UNIT_DB, UNIT_SEW], 60)?;
    *env.token.lock().unwrap_or_else(|p| p.into_inner()) = None;
    wait_health(env, 30)?;
    let st = mgmt(env, "GET", "/mgmt/v1/status", None).map_err(|e| e.to_string())?;
    let v = st.get("version").and_then(Value::as_str).unwrap_or("");
    if v.split('+').next() != Some(want) {
        return Err(format!("Sew reports version {v}, expected {want}"));
    }
    Ok(st)
}

// ── status ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciled {
    pub state: String,
    pub consistent: bool,
    pub note: Option<String>,
}

/// S29 §12.2: never `running`/`degraded` unless both units are active.
/// `verdict` is `running`/`degraded` from §12.3 (used only when both are
/// active and the row says the server should be up).
pub fn reconcile(row: &str, db: &UnitInfo, sew: &UnitInfo, verdict: &str) -> Reconciled {
    let both = db.is_active() && sew.is_active();
    let r = |state: &str, consistent: bool, note: Option<String>| Reconciled { state: state.into(), consistent, note };
    match row {
        "installing" | "upgrading" | "removed" => r(row, true, None),
        "disabled" => {
            if both {
                r("disabled", false, Some("systemd reports sew active while disabled".into()))
            } else {
                r("disabled", true, None)
            }
        }
        // A `stopped` row whose units came back (systemd restarted Sew)
        // takes the verdict: the health loop moves across running /
        // degraded / stopped (S29 §12.4).
        "running" | "degraded" | "stopped" => {
            if both {
                r(verdict, true, None)
            } else if row == "stopped" {
                r("stopped", true, None)
            } else if !db.is_active() {
                let st = if db.active == "failed" { "error" } else { "stopped" };
                r(st, false, Some(format!("systemd reports sew-db.service is '{}'", db.active)))
            } else if sew.active == "failed" && sew.exec_main_status == 78 {
                r("error", false, Some("sew.service refused its config or credentials (exit 78)".into()))
            } else {
                let st = if sew.active == "failed" { "error" } else { "stopped" };
                r(st, false, Some(format!("systemd reports sew.service is '{}'", sew.active)))
            }
        }
        // error: only a person's enable clears it.
        other => {
            if both {
                let note = if other == "error" {
                    concat!("systemd reports Sew running; the record says otherwise (when Sew is healthy, \
                     ", cli_name!(), " hostchat adopt clears the error)")
                } else {
                    "systemd reports Sew running; the record says otherwise"
                };
                r(other, false, Some(note.into()))
            } else {
                r(other, true, None)
            }
        }
    }
}

/// K2-side alarms (prefix `k2_`, S29 §12.3).
pub fn k2_alarms(env: &Env, row: &Row, sew_status: Option<&Value>, now: i64) -> Vec<String> {
    let mut a = Vec::new();
    // The recovery key lives in the vault; the alarm now
    // means the vault's copy is missing or stale (K2 retries on its own).
    if row.master_key_ref.is_some() && !recovery_in_vault(env, row) {
        a.push("k2_recovery_key_not_saved".into());
    }
    if row.master_key_created_at.is_some_and(|t| now - t > 180 * 86_400) {
        a.push("k2_master_key_due".into());
    }
    if let (Some(kek), Some(r)) = (sew_status.and_then(|s| s.pointer("/keys/kek_id")).and_then(Value::as_str), row.master_key_ref.as_deref()) {
        let ours = env.secrets.resolve(r).ok().flatten().and_then(|k| kek_id(&k).ok());
        if ours.as_deref() != Some(kek) {
            a.push("k2_vault_key_mismatch".into());
        }
    }
    if !helper_pin_matches(env) {
        a.push("k2_helper_pin_mismatch".into());
    }
    if env.ops.record_load(JWKS_RECORD).is_some() {
        a.push(ALARM_JWKS_DRIFT.into());
    }
    // `k2_backup_offbox_none` / `_stale`: the box backup carrying Sew's
    // bundles clears it while its newest snapshot is fresh (0.46.17).
    a.extend(super::offbox::alarms(env, row));
    if row.upgrade_progress.as_ref().and_then(|p| p.get("result")).and_then(Value::as_str) == Some("rollback_failed") {
        a.push("k2_upgrade_rollback_failed".into());
    }
    a.extend(super::s32::k2_alarms(env, row));
    a
}

/// `status.backup`: K2's off-box ship setting plus Sew's own backup state
/// (SW15 `status.backup`; null fields while Sew is down or has none).
fn backup_status(env: &Env, row: &Row, sew_status: Option<&Value>) -> Value {
    let b: wire::StatusBackup = sew_status
        .and_then(|s| s.get("backup"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    json!({
        "ship": ship_json(env, row),
        "lastOkAt": b.last_ok_at,
        "lastId": b.last_id,
        "lastKind": b.last_kind,
        "ageMs": b.age_ms,
        "lastError": b.last_error,
        "lastErrorAt": b.last_error_at,
        "alarms": sew_alarms(sew_status, &["backup_failed", "backup_stale"]),
    })
}

/// The ship setting for status and `backups`: `{kind, path}`, plus the
/// box backup's evidence and the external ship ([`super::offbox::decorate_ship`]).
pub fn ship_json(env: &Env, row: &Row) -> Value {
    let mut v = json!({"kind": row.ship_kind, "path": row.ship_path});
    super::offbox::decorate_ship(env, row, &mut v);
    v
}

/// `status.drill`: Sew's restore-drill state (SW15 `status.drill`).
fn drill_status(sew_status: Option<&Value>) -> Value {
    let d: wire::StatusDrill = sew_status
        .and_then(|s| s.get("drill"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    json!({
        "lastOkAt": d.last_ok_at,
        "lastOk": d.last_ok,
        "lastError": d.last_error,
        "ageMs": d.age_ms,
        "alarms": sew_alarms(sew_status, &["drill_failed", "drill_stale"]),
    })
}

/// Sew's alarm for a keyring mirror that is stale or missing.
pub const ALARM_KEYS_MIRROR_STALE: &str = "keys_mirror_stale";

/// Setup warnings: Sew alarms that describe a choice not made yet rather
/// than something broken, so they never make the verdict `degraded`.
/// Today one: `keys_mirror_stale` while `keys.mirror.kind` is `none`
/// (Sew, intended: the keyring is never inside bundles, so with no
/// off-box key copy the bundles are unreadable after a disk loss). A dir
/// mirror that went stale (kind != none) stays an alarm. Removes the
/// warned alarms from `alarms` and returns `[{code, alarm, message}]`.
pub fn split_setup_warnings(alarms: &mut Vec<String>, sew_status: Option<&Value>) -> Vec<Value> {
    let kind = sew_status.and_then(|s| s.pointer("/keys/mirror/kind")).and_then(Value::as_str);
    let mut w = Vec::new();
    if kind == Some("none") && alarms.iter().any(|a| a == ALARM_KEYS_MIRROR_STALE) {
        alarms.retain(|a| a != ALARM_KEYS_MIRROR_STALE);
        w.push(json!({
            "code": "no_offbox_key_copy",
            "alarm": ALARM_KEYS_MIRROR_STALE,
            "message": concat!("no off-box key copy: backups can't be read after a disk loss without one; \
                        set a keyring mirror (keys.mirror) or back up the ", product_name!(), " vault off the box \
                        (", cli_name!(), " vault backup <dir>; it holds the recovery key)"),
        }));
    }
    w
}

/// "Ready to move off K2" (voice rooms PRD v1.9 §6.6 2.3, SW-8; vs-live
/// V18): Sew's export from a backup bundle into a fresh standalone install
/// needs an off-box backup (ship) folder, the keyring mirror (off the box)
/// and the owner's `sew-launch-key` in the vault, revealable by the owner.
/// `launch_key` = the vault's `sew-launch-key` holds the current master
/// key. Answers `{ready, missing: [ship_folder|keyring_mirror|launch_key],
/// line}`; without a ship folder (the default) only the "the box still
/// runs" path works, and the line says what to set. `box_backup` = K2
/// sees the box backup carry Sew's bundles ([`super::offbox::carries`],
/// setting `none` or `box-backup`): that counts as the off-box bundle copy
/// and the line names it (`offbox`).
pub fn move_off_k2(row: &Row, launch_key: bool, box_backup: bool) -> Value {
    let mut missing: Vec<&str> = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    let boxed = row.ship_kind == super::box_backup::KIND;
    let external = box_backup && row.ship_kind != "dir";
    if row.ship_kind != "dir" && !external {
        missing.push("ship_folder");
        words.push(if boxed {
            concat!("the box backup carrying Sew's bundles (", cli_name!(), " hostchat status says what ", product_name!(), " can't see)")
        } else {
            concat!("an off-box backup folder (", cli_name!(), " hostchat ship dir <folder on another disk>)")
        });
    }
    if row.mirror_kind != "dir" {
        missing.push("keyring_mirror");
        words.push(if row.ship_kind == "dir" {
            concat!("the keyring mirror (", product_name!(), " sets it in the backup folder on its own; ", cli_name!(), " hostchat status shows why it waits)")
        } else if external {
            concat!(
                "the keyring mirror (",
                product_name!(),
                " backups (restic) leave the keys out until key escrow lands: ",
                cli_name!(),
                " hostchat mirror dir <folder on another disk>)"
            )
        } else if boxed {
            concat!("the keyring mirror (the box backup doesn't set it: ", cli_name!(), " hostchat mirror dir <folder on another disk>)")
        } else {
            "the keyring mirror (it follows the backup folder)"
        });
    }
    if !launch_key {
        missing.push("launch_key");
        words.push(concat!("the launch key in the ", product_name!(), " vault (sew-launch-key; ", product_name!(), " copies it on its own once the vault is open)"));
    }
    let copy = if external { format!(" (bundles off the box in {})", super::offbox::LABEL) } else { String::new() };
    let line = if missing.is_empty() {
        format!("Ready to move off {PRODUCT_NAME}: a backup bundle{copy}, the keyring mirror and the owner's sew-launch-key are enough (for a Sew of the same version or newer)")
    } else {
        format!("Not ready to move off {PRODUCT_NAME}{copy}: missing {}", words.join("; "))
    };
    json!({"ready": missing.is_empty(), "missing": missing, "line": line, "offbox": external.then_some(super::offbox::LABEL)})
}

/// The subset of Sew's alarms named in `which`.
fn sew_alarms(sew_status: Option<&Value>, which: &[&str]) -> Vec<String> {
    debug_assert!(which.iter().all(|w| wire::BACKUP_ALARMS.contains(w)));
    sew_status
        .and_then(|s| s.get("alarms"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter(|x| which.contains(x)).map(str::to_string).collect())
        .unwrap_or_default()
}

/// What a purge must be confirmed with (K2's lean on the open
/// question, 2026-10-15): Sew's public host — the S29 §18 chat host, else
/// the host of the `server.public_url` K2 set (`k2 hostchat config`), the
/// name people reach Sew by — else the box's hostname.
pub fn purge_hostname(env: &Env, row: &Row) -> String {
    row.host
        .clone()
        .filter(|h| !h.is_empty())
        .or_else(|| public_url(env).and_then(|u| url_host_of(&u)))
        .unwrap_or_else(|| env.ops.hostname())
}

/// `https://host[:port][/…]` → `host` (lowercase); `None` when empty.
fn url_host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    let host = host.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// `GET /cli/sew/status[?health=1]`. `ok` is the envelope.
/// `GET /cli/sew/status`. `released: false` (with `notice`) while this
/// build pins no published Sew release: `k2 hostchat status` says so
/// plainly instead of an error.
pub fn status(env: &Env, with_health: bool) -> Value {
    let mut body = status_body(env, with_health);
    // The meet label binds without Sew installed (Meet can run standalone).
    body["meet"] = super::meet::status(env);
    let released = env.ops.sew_released();
    body["released"] = json!(released);
    if !released {
        body["notice"] = json!(pin::SEW_NOT_RELEASED_MESSAGE);
    }
    body
}

pub(super) fn status_body(env: &Env, with_health: bool) -> Value {
    if !env.ops.linux() {
        return json!({"ok": true, "supported": false, "state": "not-installed", "pinnedVersion": pinned().version});
    }
    let helper_json = {
        let st = env.ops.helper_state();
        json!({"protocol": st.protocol, "sew": helper_check(env).is_ok(), "error": helper_check(env).err().map(|f| f.code)})
    };
    let Some(row) = store::load() else {
        let mut body = json!({
            "ok": true, "supported": true, "state": "not-installed", "consistent": true,
            "pinnedVersion": pinned().version, "pinPlaceholder": pinned_artifact(&env.ops.arch()).is_err(),
            "helper": helper_json,
        });
        // Voice rooms S6 (dark unless the preview is on).
        if let Some(a) = super::autosetup::status(env) {
            body["autoSetup"] = a;
        }
        return body;
    };
    let now = env.ops.now();
    let db = env.ops.unit(UNIT_DB);
    let sew = env.ops.unit(UNIT_SEW);
    // A `stopped` row whose units came back is judged like a running one
    // (the health loop then records running / degraded).
    let up = matches!(row.status.as_str(), "running" | "degraded" | "stopped") && db.is_active() && sew.is_active();
    let (sew_status, health_err) = if up {
        match mgmt(env, "GET", "/mgmt/v1/status", None) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e.to_string())),
        }
    } else {
        (None, None)
    };
    let health_ok = up && health_err.is_none() && mgmt(env, "GET", "/mgmt/v1/health", None).is_ok_and(|v| v["ok"] == true);
    // Sew 0.3.1 readiness on the client listener (`upgrading`, `stopping`,
    // `db`, `migrations`, …): shown as `apiHealth`; not ready = an alarm.
    let api_health = up.then(|| super::health::read(env));
    let mut alarms: Vec<String> = sew_status
        .as_ref()
        .and_then(|s| s.get("alarms"))
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect())
        .unwrap_or_default();
    let warnings = split_setup_warnings(&mut alarms, sew_status.as_ref());
    if up && (health_err.is_some() || !health_ok) {
        alarms.push("k2_mgmt_unreachable".into());
    }
    if let Some(h) = api_health.as_ref().filter(|h| !h.ready) {
        alarms.push(format!("sew_not_ready_{}", h.reason.as_deref().unwrap_or("unknown")));
    }
    let reconfigure = env.ops.record_load(RECONFIGURE_RECORD);
    if reconfigure.as_ref().is_some_and(|r| r["state"] == "reconfigure_blocked") {
        alarms.push(ALARM_RECONFIGURE_BLOCKED.into());
    }
    alarms.extend(k2_alarms(env, &row, sew_status.as_ref(), now));
    // sew-db started before its Postgres package was upgraded: new
    // backends can't load the new libraries (migrations fail).
    let sew_db = if db.is_active() { crate::pg_stale::check_sew_db(env.ops.pg_stale_ops()) } else { None };
    if sew_db.as_ref().is_some_and(crate::pg_stale::Finding::is_stale) {
        alarms.push(super::sew_db_postgres::ALARM_SEW_DB_OUTDATED.into());
    }
    let mut warnings = warnings;
    let public_url = public_url(env);
    if public_url.is_none() {
        warnings.push(public_url_warning(env));
    }
    let (voice, voice_alarms, voice_warnings) = if up { super::voice::status(env, with_health) } else { super::voice::status_offline(env) };
    alarms.extend(voice_alarms);
    warnings.extend(voice_warnings);
    let db_ok = sew_status.as_ref().and_then(|s| s.pointer("/db/ok")).and_then(Value::as_bool) != Some(false);
    let verdict = if health_ok && db_ok && alarms.is_empty() { "running" } else { "degraded" };
    let rec = reconcile(&row.status, &db, &sew, verdict);
    let installed = row.installed_version.clone();
    let upgrade_available = installed.as_deref().and_then(|v| version_cmp(v, pinned().version)) == Some(std::cmp::Ordering::Less);
    let in_vault = row.master_key_ref.is_some() && !alarms.iter().any(|a| a == "k2_recovery_key_not_saved");
    let mut body = json!({
        "ok": true,
        "supported": true,
        "state": rec.state,
        "consistent": rec.consistent,
        "note": rec.note,
        "pinnedVersion": pinned().version,
        "installedVersion": installed,
        "previousVersion": row.previous_version,
        "upgradeAvailable": upgrade_available,
        "installId": row.install_id,
        "provider": sew_status.as_ref().and_then(|s| s.get("provider")).cloned(),
        "identityProvider": row_provider(&row),
        "voice": voice,
        "units": {"sewDb": db.json(), "sew": sew.json()},
        // sew-db's Postgres against the installed package (pg_stale).
        "sewDbPostgres": sew_db.as_ref().map(crate::pg_stale::Finding::json),
        "apiHealth": api_health.as_ref().map(super::health::Health::json),
        // A reconfigure that did not happen: typed state + the person's fix.
        "reconfigure": reconfigure,
        "alarms": alarms,
        "warnings": warnings,
        // "saved" = the vault holds the current key
        // (`sew-launch-key`); the owner no longer copies it by hand.
        "recoveryKeySaved": in_vault,
        "recoveryKeyInVault": in_vault,
        "recoveryKeyVaultName": super::secrets::LAUNCH_NAME,
        // 0.46.8 (SW-8): what moving off K2 still needs.
        "moveOffK2": move_off_k2(&row, in_vault, super::offbox::carries(env, &row)),
        "masterKeyAgeDays": row.master_key_created_at.map(|t| (now - t) / 86_400),
        "rotationInProgress": row.master_prev_ref.is_some(),
        "backup": backup_status(env, &row, sew_status.as_ref()),
        "drill": drill_status(sew_status.as_ref()),
        "host": {"hostname": row.host, "mode": row.host_mode},
        "appUrl": row.app_url,
        "publicUrl": public_url,
        "helper": helper_json,
        "enableProgress": row.enable_progress,
        "upgradeProgress": row.upgrade_progress,
        "restoreProgress": row.restore_progress,
        "rotateProgress": row.rotate_progress,
        "lastError": row.last_error,
        "purgeConfirmHostname": purge_hostname(env, &row),
    });
    // Voice rooms S7 (§6.4): what voice makes public, and the ports it needs.
    if body["voice"].is_object() {
        body["voice"]["exposure"] = super::pro_gate::exposure(env);
    }
    // Voice rooms S6 (dark unless the preview is on).
    if let Some(a) = super::autosetup::status(env) {
        body["autoSetup"] = a;
    }
    if with_health {
        let disk = box_status(env);
        body["onDiskVersion"] = disk.as_ref().and_then(|s| on_disk(s).1).map(Value::from).unwrap_or(Value::Null);
        if let Some((_, label)) = disk.as_ref().and_then(on_disk_upgrade_only) {
            body["onDiskUpgradeOnly"] = json!(label);
        }
        body["health"] = json!({
            "state": rec.state,
            "mgmt": if health_ok { "ok" } else if up { "unreachable" } else { "down" },
            "detail": health_err,
            "sewStatus": sew_status,
        });
    }
    body
}

/// One health-loop tick: persist transitions among running / degraded /
/// stopped only (never over installing, disabled, error, upgrading,
/// removed). Returns the new state when it changed.
pub fn health_tick(env: &Env) -> Option<String> {
    if env.latch.load(Ordering::SeqCst) {
        return None; // never fight a lifecycle step
    }
    let row = store::load()?;
    if !matches!(row.status.as_str(), "running" | "degraded" | "stopped") {
        return None;
    }
    let s = status(env, false);
    let new = s["state"].as_str()?.to_string();
    if new == row.status || !matches!(new.as_str(), "running" | "degraded" | "stopped") {
        return None;
    }
    store::update(env.ops.now(), |r| r.status = new.clone()).ok()?;
    changed("state");
    Some(new)
}

// ── boot: JWKS URL drift + install id (S29 §19 steps 2–3) ──────────────

/// K2's record of a JWKS drift it could not fix (`k2_jwks_url_drift`).
pub const JWKS_RECORD: &str = "jwks";
/// The alarm while Sew verifies chat passes against an old JWKS URL.
pub const ALARM_JWKS_DRIFT: &str = "k2_jwks_url_drift";

/// The JWKS URL Sew must use on a K2-identity install (S28: the daemon's
/// own loopback port; the same string `enable` passes to `sew install`).
pub fn jwks_url_for(port: u16) -> String {
    format!("http://127.0.0.1:{port}/v1/chat/jwks")
}

/// Whether a [`jwks_drift_check`] answer is final for this daemon process
/// (the port only changes with a restart). The retry results (Sew down,
/// port unknown, a lifecycle step running, mgmt unreachable) are not.
pub fn jwks_settled(v: &Value) -> bool {
    matches!(
        v["result"].as_str(),
        Some("match" | "fixed" | "failed" | "unreported" | "not_applicable")
    )
}

fn jwks_drift_failed(env: &Env, have: &str, want: &str, why: String) -> Value {
    let rec = json!({"have": have, "want": want, "error": why, "at": env.ops.now()});
    if let Err(e) = env.ops.record_save(JWKS_RECORD, Some(&rec)) {
        k2_core::log_debug!("[sew] jwks record: {e}");
    }
    changed("jwks");
    json!({"result": "failed", "have": have, "want": want, "error": why})
}

/// S29 §19 boot task: a K2-identity install verifies chat passes against
/// `http://127.0.0.1:<daemon port>/v1/chat/jwks`. When the daemon came back
/// on another port, Sew still asks the old one and every pass fails. Read
/// Sew's `status.identity.jwks_url`; if it differs, set
/// `identity.k2.jwks_url` through the helper's `config` verb, restart
/// `sew`, wait for health and read it back. A fix that does not take is
/// the `k2_jwks_url_drift` alarm until a later check matches. Also stores
/// Sew's install id when it changed (a restore from another box's bundle),
/// so person confirms bind to the live install.
///
/// Answers `{result, …}`: `match`, `fixed`, `failed`, `unreported` (Sew
/// does not report the URL yet: skipped), `not_applicable` (no install,
/// standalone identity), or a retry (`sew_down`, `no_port`, `busy`,
/// `mgmt_unreachable`).
pub fn jwks_drift_check(env: &Env) -> Value {
    if !env.ops.linux() {
        return json!({"result": "not_applicable", "why": "not Linux"});
    }
    let Some(row) = store::load() else {
        return json!({"result": "not_applicable", "why": "no Sew install"});
    };
    if row_provider(&row) != pin::PROVIDER_K2 {
        return json!({"result": "not_applicable", "why": concat!("standalone identity has no ", product_name!(), " JWKS")});
    }
    if !matches!(row.status.as_str(), "running" | "degraded" | "stopped" | "error") {
        return json!({"result": "sew_down", "why": format!("Sew is {}", row.status)});
    }
    if !(env.ops.unit(UNIT_DB).is_active() && env.ops.unit(UNIT_SEW).is_active()) {
        return json!({"result": "sew_down", "why": "sew-db or sew is not active"});
    }
    let Some(port) = env.ops.daemon_port() else {
        return json!({"result": "no_port"});
    };
    let want = jwks_url_for(port);
    let st = match mgmt(env, "GET", "/mgmt/v1/status", None) {
        Ok(s) => s,
        Err(e) => return json!({"result": "mgmt_unreachable", "error": e.to_string()}),
    };
    let mut out = serde_json::Map::new();
    if let Some(id) = st
        .get("install_id")
        .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))
        .filter(|s| s != "none" && pin::install_id_ok(s))
    {
        if row.install_id.as_deref() != Some(id.as_str()) {
            if store::update(env.ops.now(), |r| r.install_id = Some(id.clone())).is_ok() {
                out.insert("installId".into(), json!({"from": row.install_id, "to": id}));
                changed("install-id");
            }
        }
    }
    let have = st.pointer("/identity/jwks_url").and_then(Value::as_str).map(str::to_string);
    let Some(have) = have else {
        out.insert("result".into(), json!("unreported"));
        return Value::Object(out);
    };
    if have == want {
        if env.ops.record_load(JWKS_RECORD).is_some() {
            let _ = env.ops.record_save(JWKS_RECORD, None);
            changed("jwks");
        }
        out.insert("result".into(), json!("match"));
        return Value::Object(out);
    }
    if helper_check(env).is_err() {
        return jwks_drift_failed(env, &have, &want, "the root helper can't run engine sew".into());
    }
    let Ok(latch) = begin(env) else {
        return json!({"result": "busy", "have": have, "want": want});
    };
    let body = json!({"identity.k2.jwks_url": want});
    let fixed = (|| -> Result<(), String> {
        let o = helper(env, &["config"], Some(body.to_string().as_bytes()))?;
        if let Some(n) = sew_exit(&o).filter(|n| *n != 0) {
            return Err(format!("Sew refused identity.k2.jwks_url (exit {n}): {}", sew_message(&o)));
        }
        helper(env, &["systemctl", "restart"], None)?;
        poll_active(env, &[UNIT_DB, UNIT_SEW], 60)?;
        *env.token.lock().unwrap_or_else(|p| p.into_inner()) = None;
        wait_health(env, 30)?;
        let back = mgmt(env, "GET", "/mgmt/v1/status", None).map_err(|e| e.to_string())?;
        match back.pointer("/identity/jwks_url").and_then(Value::as_str) {
            Some(u) if u == want => Ok(()),
            other => Err(format!("after the restart Sew reports {}", other.unwrap_or("no JWKS URL"))),
        }
    })();
    drop(latch);
    match fixed {
        Ok(()) => {
            let _ = env.ops.record_save(JWKS_RECORD, None);
            changed("jwks");
            out.insert("result".into(), json!("fixed"));
            out.insert("from".into(), json!(have));
            out.insert("to".into(), json!(want));
            Value::Object(out)
        }
        Err(e) => jwks_drift_failed(env, &have, &want, e),
    }
}

/// At daemon start: move a pre-0.46.8 `sew-recovery-key` to
/// `sew-launch-key` (voice rooms PRD v1.9 §2.7; the key is written under
/// the new name before the old one goes), then [`sync_recovery_copy`];
/// `true` once neither needs to run in this process. Logs the outcome,
/// never the key.
pub(crate) fn backfill_recovery_at_start(env: &Env) -> bool {
    match env.secrets.migrate_legacy() {
        Ok(true) => k2_core::log_debug!(
            "[sew] the vault's {} is now {} (Owner only)",
            super::secrets::LEGACY_NAME,
            super::secrets::LAUNCH_NAME
        ),
        Ok(false) => {}
        Err(e) => {
            k2_core::log_debug!("[sew] {} not moved to {} yet: {e}", super::secrets::LEGACY_NAME, super::secrets::LAUNCH_NAME);
            return false;
        }
    }
    match sync_recovery_copy(env) {
        Ok(true) => {
            k2_core::log_debug!("[sew] recovery key copied into the vault as {}", super::secrets::LAUNCH_NAME);
            true
        }
        Ok(false) => true,
        Err(e) => {
            k2_core::log_debug!("[sew] recovery key not copied into the vault yet: {e}");
            false
        }
    }
}

/// The 60 s health cadence (Linux only), plus the boot recovery of an
/// upgrade or restore the last daemon died in.
/// What the daemon does for Sew once at its start, before the health loop:
/// the grant hook follows the install, an upgrade the last daemon left
/// running is recovered, and (Sew 0.11.7) a speech model step left pending
/// is tried again at once.
pub fn boot_pass(env: &Env) -> Value {
    let hook = grant_hook_boot(env);
    let mut recovered = false;
    if store::load().is_some_and(|r| r.status == "upgrading") {
        if let Ok(l) = begin(env) {
            let _ = recover_interrupted_upgrade(env);
            recovered = true;
            drop(l);
        }
    }
    let model = super::recording::model_retry_tick(env, true);
    json!({"grantHook": hook, "upgradeRecovered": recovered, "modelStep": model})
}

pub fn spawn_background() {
    if !super::sew_supported() {
        return;
    }
    let _ = std::thread::Builder::new().name("sew-health".into()).spawn(|| {
        let env = live();
        let boot = boot_pass(&env);
        k2_core::log_debug!("[sew] at start: {boot}");
        // An install from before the vault kept Sew's
        // recovery key gets its `sew-launch-key` once, at start (retried
        // each tick until the vault is open and it succeeds).
        let mut recovery_done = backfill_recovery_at_start(&env);
        // S29 §19: the JWKS check runs until it settles for this process
        // (the daemon port changes only with a restart).
        let mut jwks_done = false;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            if !recovery_done {
                recovery_done = backfill_recovery_at_start(&env);
            }
            if let Some(s) = health_tick(&env) {
                k2_core::log_debug!("[sew] state → {s}");
            }
            if let Some(m) = super::recording::model_retry_tick(&env, false) {
                k2_core::log_debug!("[sew] speech model step: {m}");
            }
            if !jwks_done {
                let j = jwks_drift_check(&env);
                if j["result"] != "match" && j["result"] != "not_applicable" {
                    k2_core::log_debug!("[sew] jwks check: {j}");
                }
                jwks_done = jwks_settled(&j);
            }
            super::voice::tick(&env);
            // S32: new-bundle signal + off-box copy (K26/K27).
            if let Some(r) = super::s32::ship_tick(&env) {
                k2_core::log_debug!("[sew] ship tick: {r}");
            }
            // Voice rooms S6/S7 (0.46.8): both do nothing unless the voice
            // rooms preview is on. Set-up on every Linux box and the Pro
            // start (in their own thread), then the ports file for K2
            // Web's host firewall.
            super::autosetup::tick(env);
            if let Some(p) = super::pro_gate::sync_ports_file(&env) {
                k2_core::log_debug!("[sew] ports file: {p}");
            }
        }
    });
    // The Pro watch hears a plan-tier change at once (status refetch).
    k2_core::tunnel::subdomains::set_tier_hook(super::autosetup::on_tier_change);
}

// ── the S27 grant hook's chat target ─────────────────────────────────────

/// Actor on the outbox rows the Sew lifecycle itself writes (attribution).
const HOOK_ACTOR: &str = "system:sew";

/// Point S27's grant hook at this install (K2 identity mode only): Sew's
/// mgmt socket, and Sew's own token file, which the worker never reads (it
/// asks the root helper, [`mgmt_token`]). The first turn-on queues
/// `k2:owner` and a reconcile. Idempotent. Never fails a lifecycle step:
/// the answer is recorded.
pub fn grant_hook_on(env: &Env, row: &Row) -> Value {
    if row_provider(row) != pin::PROVIDER_K2 {
        return json!({"target": "none", "why": concat!("a standalone install takes no ", product_name!(), " grants")});
    }
    let socket = env.ops.mgmt_socket();
    let chat = chat_backend_on(&socket);
    match env.ops.hook_set(true, Some(&socket), Some(pin::SEW_MGMT_TOKEN), HOOK_ACTOR) {
        Ok(()) => json!({"target": "on", "chat": chat}),
        Err(e) => {
            k2_core::log_debug!("[sew] grant hook target not set: {e}");
            json!({"target": "error", "error": e, "chat": chat})
        }
    }
}

/// S30 K15: `k2 chat`'s real backend follows the grant hook's target (K2
/// identity installs only; a standalone install has no K2 agents in it).
/// Never in unit tests: the backend registry is process-wide, and the chat
/// route tests install their fake per thread.
fn chat_backend_on(socket: &str) -> &'static str {
    #[cfg(all(unix, not(test)))]
    {
        match crate::sew_chat::client::install_live(socket) {
            Ok(()) => "on",
            Err(e) => {
                k2_core::log_debug!("[sew] chat backend not installed: {e}");
                "off"
            }
        }
    }
    #[cfg(not(all(unix, not(test))))]
    {
        let _ = socket;
        "off"
    }
}

/// S30 K15: chat routes answer 503 `chat_unavailable` again.
fn chat_backend_off() {
    #[cfg(not(test))]
    crate::sew_chat::sew::uninstall();
}

/// Pause S27's grant hook (`drop` false: disable, an uninstall that keeps
/// grants; rows wait for the next enable) or drop it (`drop` true: an
/// uninstall that drops grants, purge): every chat grant deleted and every
/// open outbox row skipped, so nothing retries against a Sew that is gone.
/// A box whose hook was never set is left alone (no `skin.db` is created).
pub fn grant_hook_off(env: &Env, drop: bool) -> Value {
    // `k2 chat` stops with the hook, whatever the hook's own state.
    chat_backend_off();
    match env.ops.hook_targets() {
        Ok(t) if t.iter().any(|k| k == k2_core::tool_hook::CHAT_KIND) => {}
        Ok(_) => return json!({"target": "none"}),
        Err(e) => return json!({"target": "error", "error": e}),
    }
    let dropped = if drop {
        match env.ops.hook_drop() {
            Ok(r) => Some(r),
            Err(e) => return json!({"target": "error", "error": e}),
        }
    } else {
        None
    };
    match env.ops.hook_set(false, None, None, HOOK_ACTOR) {
        Ok(()) => json!({"target": "off", "dropped": dropped}),
        Err(e) => json!({"target": "error", "error": e, "dropped": dropped}),
    }
}

/// Daemon boot: the hook follows the install the last daemon left (an
/// install from before this build, or a crash between the two writes).
pub fn grant_hook_boot(env: &Env) -> Value {
    match store::load() {
        Some(r) if r.status == "removed" || r.status == "disabled" => grant_hook_off(env, false),
        Some(r) if r.installed_version.is_some() => grant_hook_on(env, &r),
        _ => json!({"target": "none"}),
    }
}

// ── disable / uninstall / purge ──────────────────────────────────────────

pub(super) fn need_row(allow_removed: bool) -> R<Row> {
    let r = store::load().ok_or_else(|| no("not_installed", 404, concat!("Chat and voice are not installed on this server (", cli_name!(), " hostchat enable)")))?;
    if !allow_removed && r.status == "removed" {
        return Err(no("not_installed", 409, concat!("Chat and voice were uninstalled (data kept): ", cli_name!(), " hostchat enable brings it back")));
    }
    Ok(r)
}

fn fail_row(env: &Env, msg: &str) {
    let m = msg.to_string();
    save_enable(env, |r| {
        r.status = "error".into();
        r.last_error = Some(m);
    });
}

/// Stop Sew, keep everything.
pub fn disable(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    need_row(false)?;
    helper_check(env)?;
    let _l = begin(env)?;
    if let Err(e) = helper(env, &["systemctl", "disable-now"], None) {
        fail_row(env, &format!("disable: {e}"));
        return Err(no("disable_failed", 500, e));
    }
    *env.token.lock().unwrap_or_else(|p| p.into_inner()) = None;
    save_enable(env, |r| {
        r.status = "disabled".into();
        r.last_error = None;
    });
    // Grant changes wait in the outbox until Sew is back (S27).
    let hook = grant_hook_off(env, false);
    changed("disabled");
    Ok(json!({
        "ok": true,
        "state": "disabled",
        "grantHook": hook,
        "warning": concat!("Chat is down for everyone on this box. Agents' ", cli_name!(), " chat calls fail. Data, keys and backups are kept: \
                    ", cli_name!(), " hostchat enable brings it back."),
    }))
}

/// Remove the server, keep data, config, secrets, backups and the vault key.
pub fn uninstall(env: &Env, drop_grants: bool) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(true)?;
    if row.status == "removed" {
        return Ok(json!({"ok": true, "state": "removed", "alreadyRemoved": true}));
    }
    helper_check(env)?;
    let _l = begin(env)?;
    let stopped = helper(env, &["systemctl", "disable-now"], None).is_ok();
    match sew_ok(env, &["uninstall"], None) {
        Ok(_) => {}
        // Keep-data uninstall of a Sew this K2 does not recognise stays
        // refused: only that Sew knows what of its layout is data to keep,
        // and the data would wait for a Sew K2 cannot run. It is stopped
        // (disable-now never runs Sew), so say so instead of `error`, and
        // point at the two ways out.
        Err(e) if e.contains("unknown sew binary") => {
            let m = concat!("uninstall refused: /usr/local/bin/sew is not a Sew release this ", product_name!(), " knows, so ", product_name!(), " will not run it to \
                     remove Sew while keeping its data. Sew is stopped. Either wipe it (", cli_name!(), " hostchat purge \
                     --confirm-hostname <host>: ", product_name!(), " removes it without running it) or put a pinned Sew binary back and \
                     uninstall again");
            let msg = m.to_string();
            save_enable(env, |r| {
                if stopped {
                    r.status = "disabled".into();
                } else {
                    r.status = "error".into();
                }
                r.last_error = Some(msg);
            });
            if stopped {
                *env.token.lock().unwrap_or_else(|p| p.into_inner()) = None;
                grant_hook_off(env, false);
            }
            return Err(no("unknown_sew_binary", 409, m));
        }
        Err(e) => {
            fail_row(env, &format!("uninstall: {e}"));
            return Err(no("uninstall_failed", 500, e));
        }
    }
    *env.token.lock().unwrap_or_else(|p| p.into_inner()) = None;
    save_enable(env, |r| {
        r.status = "removed".into();
        r.last_error = None;
        // Sew's units and config are gone: the next enable must run
        // `sew install` again (the master key and the binary stay).
        if let Some(steps) = r.enable_progress.as_mut().and_then(|p| p.get_mut("steps")).and_then(Value::as_object_mut) {
            steps.remove("install");
        }
    });
    // S27: drop the chat grants (and skip their open rows) or keep them
    // paused for the next enable.
    let hook = grant_hook_off(env, drop_grants);
    changed("uninstalled");
    Ok(json!({
        "ok": true,
        "state": "removed",
        "kept": ["data", "config", "secrets", "backups", "the vault master key", "the install id"],
        "grants": if drop_grants { "dropped" } else { "kept" },
        "grantHook": hook,
    }))
}

/// Delete every byte of Sew. The route proved a person confirmed it (vault
/// confirm) before this runs. Vault keys go LAST, only after Sew's purge
/// succeeded, so a failure leaves everything resumable.
pub fn purge(env: &Env, confirm_hostname: &str, keep_backups: bool) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(true)?;
    let want = purge_hostname(env, &row);
    if want.is_empty() || confirm_hostname.trim() != want {
        return Err(no("confirm_hostname_mismatch", 400, format!("type this box's hostname to purge: --confirm-hostname {want}")));
    }
    helper_check(env)?;
    let _l = begin(env)?;
    // Sew checks `--yes-delete-all-data=<id>` against the install id it
    // reads from its database, and the id is `none` when that database is
    // unreadable (Sew's contract). So: never stop sew-db first (`sew
    // uninstall --purge` disables every unit itself), and type back `none`
    // when sew-db is down (after an uninstall). S29 VM cycle: K2 stopped
    // the db first and passed the stored id, so every purge was refused.
    // The person proof (vault confirm) stays bound to the real install id.
    let db_up = env.ops.unit(UNIT_DB).is_active();
    let id = if db_up { row.install_id.clone().unwrap_or_else(|| "none".into()) } else { "none".into() };
    let mut tail = vec!["purge", id.as_str()];
    if keep_backups {
        tail.push("keep-backups");
    }
    // A known binary: Sew's own `uninstall --purge` (`teardown: "sew"`). A
    // missing or unrecognised one (0.46.3 helper): the helper never runs
    // it and tears Sew's layout down itself (`teardown: "k2"`).
    let out = match sew_ok(env, &tail, None) {
        Ok(v) => v,
        Err(e) => {
            fail_row(env, &format!("purge: {e}"));
            let hint = if e.contains("unknown sew binary") || e.contains("sew is not installed") {
                format!(
                    "{e}: this root helper predates {PRODUCT_NAME}'s own teardown of a Sew it does not recognise; update it \
                     ({CLI_NAME} root-helper update) and purge again (nothing in the {PRODUCT_NAME} vault was deleted)"
                )
            } else {
                format!("{e} (nothing in the {PRODUCT_NAME} vault was deleted; retry when fixed)")
            };
            return Err(no("purge_failed", 500, hint));
        }
    };
    let teardown = out.get("teardown").and_then(Value::as_str).unwrap_or("sew").to_string();
    // `--keep-backups` moves them to /var/lib/sew-backups-<stamp>: say where.
    let backups_at = out
        .pointer("/sew/kept_backups")
        .or_else(|| out.get("keptBackups"))
        .and_then(Value::as_str)
        .map(str::to_string);
    for r in [&row.master_key_ref, &row.master_next_ref, &row.master_prev_ref].into_iter().flatten() {
        if let Err(e) = env.secrets.delete(r) {
            return Err(no("vault_error", 500, format!("Sew was purged but the vault key could not be deleted: {e}")));
        }
    }
    // Its recovery key goes with it (the purge's confirm covered it).
    if let Err(e) = env.secrets.delete_recovery() {
        return Err(no("vault_error", 500, format!("Sew was purged but the vault's sew-launch-key could not be deleted: {e}")));
    }
    *env.token.lock().unwrap_or_else(|p| p.into_inner()) = None;
    store::delete().map_err(|e| no("db_error", 500, e))?;
    // Sew's config went with it: K2's records of what it set there (the
    // public URL, a JWKS drift) describe nothing now.
    for rec in [SERVER_RECORD, JWKS_RECORD] {
        if let Err(e) = env.ops.record_save(rec, None) {
            k2_core::log_debug!("[sew] purge: record {rec}: {e}");
        }
    }
    // Voice rooms S6 (§7.4): a purge opts this box out of K2 setting Sew
    // up again on its own; only a person's enable brings it back.
    super::autosetup::opt_out(env, "purge");
    // Sew's purge removed sew-media too: drop K2's voice record, TURN DNS
    // record, nested label and TURN key.
    let voice_left = super::voice::forget(env, &super::voice::load(env));
    // S27: Sew's members are gone with it; so are the chat grants and any
    // row that would still try to reach it.
    let hook = grant_hook_off(env, true);
    // Every Sew id K2 kept names nothing now (voicetest 11-04): agent Spaces
    // are set aside, hub cursors dropped, and the K5 Space is checked (and
    // made again) before anything is sent to it. The next install starts clean.
    let chat_ids = env.ops.chat_ids_forget(concat!("Sew was purged (", cli_name!(), " hostchat purge)")).unwrap_or_else(|e| json!({"error": e}));
    changed("purged");
    // What the teardown left on the box (K2's path: the kept recovery
    // file, a sysctl it could not restore, a login-like `sew` account).
    let left: Vec<Value> = out.get("left").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut body = json!({
        "ok": true,
        "state": "not-installed",
        "purged": true,
        "teardown": teardown,
        "grantHook": hook,
        "chatIds": chat_ids,
        "keptBackups": keep_backups,
        "backupsAt": backups_at,
        "voiceLeftovers": voice_left,
        "left": left,
        "warning": concat!("Off-box backups and the keyring mirror can no longer be read unless you kept a copy of the recovery key \
                    (", product_name!(), " deleted sew-launch-key from the vault). ", product_name!(), " did not delete off-box copies."),
    });
    if teardown == "k2" {
        body["note"] = json!(
            concat!("/usr/local/bin/sew was missing or not a Sew release this ", product_name!(), " knows, so ", product_name!(), " removed Sew's units, config, data, \
             credentials and binaries itself (it never ran that binary). Accounts are kept.")
        );
        for k in ["removed", "units", "sysctl", "accounts", "binary"] {
            if let Some(v) = out.get(k) {
                body[k] = v.clone();
            }
        }
    }
    Ok(body)
}

// ── config ───────────────────────────────────────────────────────────────

/// `sew config set server.public_url` (a host on this box's own k2.dev
/// label or a bound custom domain), then a `sew.service` restart (Sew reads
/// it at start). Sew builds setup links as `<public_url>/setup`, so for the
/// 0.46.0 demo `https://<hearth origin>` points them at the App. The
/// setup-link key is not on Sew's settable list and is never sent;
/// `voice.public_url` goes through `sew media install` (voice::set_url).
/// K2's record of what it set with [`server_config`] (`publicUrl`).
pub const SERVER_RECORD: &str = "server";

/// The `server.public_url` K2 set (`None` = never set through K2).
pub fn public_url(env: &Env) -> Option<String> {
    env.ops
        .record_load(SERVER_RECORD)
        .and_then(|v| v.get("publicUrl").and_then(Value::as_str).map(str::to_string))
        .filter(|u| !u.is_empty())
}

/// The warning while Sew's public URL is unset: setup links and invites
/// would carry Sew's loopback address. Names the fix.
pub fn public_url_warning(env: &Env) -> Value {
    let host = env
        .ops
        .box_label()
        .and_then(|l| k2_core::tunnel::own_names::primary(&l).map(|own| format!("<app>.{own}")))
        .unwrap_or_else(|| "<host>".into());
    json!({
        "code": "public_url_unset",
        "message": format!(
            "Sew's public URL isn't set, so password setup links and invites won't open from outside this box. \
             Set it to the https origin people use (your chat App, a host on this box's {} label or a bound custom domain): \
             {CLI_NAME} hostchat config --public-url https://{host}",
            k2_core::tunnel::names::box_zone()
        ),
        "fix": format!("{CLI_NAME} hostchat config --public-url https://{host}"),
    })
}

pub fn server_config(env: &Env, public_url: &str) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    need_row(false)?;
    let mut body = serde_json::Map::new();
    body.insert("server.public_url".into(), json!(super::voice::check_https_url(env, public_url)?));
    helper_check(env)?;
    let _l = begin(env)?;
    let v = Value::Object(body.clone());
    let out = helper(env, &["config"], Some(v.to_string().as_bytes())).map_err(|e| no("config_failed", 500, e))?;
    if let Some(n) = sew_exit(&out).filter(|n| *n != 0) {
        let detail = out
            .get("results")
            .and_then(Value::as_array)
            .and_then(|r| r.last())
            .map(|r| sew_message(&r["result"]))
            .unwrap_or_else(|| sew_message(&out));
        return Err(no("config_failed", 409, format!("Sew refused the config (exit {n}): {detail}")));
    }
    let restarted = if env.ops.unit(UNIT_SEW).is_active() {
        helper(env, &["systemctl", "restart"], None).map_err(|e| no("restart_failed", 500, e))?;
        true
    } else {
        false
    };
    // K2 remembers what it set (Sew's status doesn't report it), so
    // status can warn while it's unset.
    if let Err(e) = env.ops.record_save(SERVER_RECORD, Some(&json!({"publicUrl": public_url, "setAt": env.ops.now()}))) {
        k2_core::log_debug!("[sew] server record: {e}");
    }
    changed("config");
    Ok(json!({"ok": true, "set": body, "restarted": restarted, "setupLinks": format!("{public_url}/setup")}))
}

// ── upgrade / rollback ───────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct UpgradeRequest {
    pub tarball_path: Option<std::path::PathBuf>,
    /// The pinned sew-media tarball: required when voice is installed (the
    /// NEW core upgrades the engine right after the core, Sew 2026-10-17).
    pub media_tarball_path: Option<std::path::PathBuf>,
    pub dry_run: bool,
    /// item 12 (0.46.5): the owner accepted the installed binary by its
    /// exact sha256 (64 lowercase hex; the route asked the owner and a
    /// fresh vault confirm bound to this sha). Only for a binary K2 does
    /// not know; the target is always the pin.
    pub accept_binary: Option<String>,
}

/// Where an upgrade starts (item 12): a release K2 knows (its version), an
/// upgrade-only test build (its version; never a rollback target), or,
/// with the owner's accept, exactly that unknown binary
/// ([`accepted_label`]). Anything else refuses `unknown_sew_binary`.
fn upgrade_source(st: &Value, accept: Option<&str>) -> R<String> {
    let (present, version, known) = on_disk(st);
    let sha = st.pointer("/binary/sha256").and_then(Value::as_str).map(str::to_ascii_lowercase);
    let upgrade_only = on_disk_upgrade_only(st);
    let Some(accept) = accept else {
        if present && known {
            return Ok(version.unwrap_or_default());
        }
        if let (true, Some((v, _))) = (present, upgrade_only) {
            return Ok(v);
        }
        let hint = match (present, sha.as_deref()) {
            (true, Some(sha)) => format!(
                "/usr/local/bin/sew (sha256 {sha}) is not a Sew release this {PRODUCT_NAME} knows; nothing was changed. If you trust \
                 exactly this binary, the owner can accept it: {CLI_NAME} hostchat upgrade --accept-binary {sha}"
            ),
            _ => concat!("/usr/local/bin/sew is not a Sew release this ", product_name!(), " knows; nothing was changed").to_string(),
        };
        return Err(no("unknown_sew_binary", 409, hint));
    };
    if st.pointer("/upgrade/acceptBinary").and_then(Value::as_bool) != Some(true) {
        return Err(no(
            "helper_outdated",
            409,
            concat!("this root helper can't accept a binary (it predates 0.46.5): update it first (", cli_name!(), " root-helper update); nothing was changed"),
        ));
    }
    if !present {
        return Err(no("unknown_sew_binary", 409, "Sew is not installed (/usr/local/bin/sew is missing); nothing was changed"));
    }
    if known {
        return Err(no(
            "accept_binary_not_needed",
            409,
            format!("/usr/local/bin/sew is Sew {}, a release {PRODUCT_NAME} knows: upgrade without --accept-binary", version.unwrap_or_default()),
        ));
    }
    match sha.as_deref() {
        Some(s) if s == accept => Ok(upgrade_only.map(|(v, _)| v).unwrap_or_else(|| accepted_label(s))),
        Some(s) => Err(no(
            "accept_binary_mismatch",
            409,
            format!("/usr/local/bin/sew is sha256 {s}, not the {accept} you accepted; nothing was changed"),
        )),
        None => Err(no(
            "accept_binary_mismatch",
            409,
            "the root helper could not hash /usr/local/bin/sew (not root-owned, writable by others, or not a file); nothing was changed",
        )),
    }
}

/// Preconditions + latch. `Ok(Err(body))` = answered without a machine
/// (already current, dry run).
pub fn upgrade_begin<'a>(env: &Env<'a>, req: &UpgradeRequest) -> R<Result<(Latch<'a>, String), Value>> {
    need_released(env)?;
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(false)?;
    if !matches!(row.status.as_str(), "running" | "degraded" | "stopped") {
        return Err(no("not_running", 409, format!("Sew is '{}': upgrade needs a running or stopped server", row.status)));
    }
    helper_check(env)?;
    let st = box_status(env).ok_or_else(|| no("helper_error", 500, "engine sew status failed"))?;
    let from = upgrade_source(&st, req.accept_binary.as_deref())?;
    let to = pinned().version;
    match version_cmp(&from, to) {
        Some(std::cmp::Ordering::Equal) => {
            // The binary on disk already IS the pin (a hand-upgraded box):
            // bring the row's record of it in line, so status, enable's
            // already-enabled check and the next upgrade agree with the
            // box. previous_version is left alone: K2 did not see the move.
            let mut resynced = Value::Null;
            if row.installed_version.as_deref() != Some(to) || row.pinned_version != to {
                let _l = begin(env)?;
                let was = row.installed_version.clone();
                store::update(env.ops.now(), |r| {
                    r.installed_version = Some(to.into());
                    r.pinned_version = to.into();
                })
                .map_err(|e| no("db_error", 500, e))?;
                resynced = json!({"installedVersion": {"from": was, "to": to}});
                changed("upgraded");
            }
            // Sew 0.11.7: the core alone doesn't make the box current. A
            // speech model step still pending, or a model Sew reports that
            // isn't the pin, runs the recording step (and only that).
            if !req.dry_run && super::recording::model_behind(env) {
                let latch = begin(env)?;
                let now = env.ops.now();
                save_enable(env, |r| {
                    r.last_error = None;
                    r.upgrade_progress = Some(json!({"from": to, "to": to, "prior": row.status, "steps": {}, "current": "recording", "result": null, "startedAt": now, "recordingOnly": true}));
                });
                return Ok(Ok((latch, to.to_string())));
            }
            return Ok(Err(json!({"ok": true, "alreadyCurrent": true, "version": to, "resynced": resynced})));
        }
        Some(std::cmp::Ordering::Greater) => {
            return Err(no("downgrade_refused", 409, format!("Sew {from} is newer than this daemon's pin {to}: a downgrade is a restore")))
        }
        _ => {}
    }
    super::sew_db_postgres::need_sew_db_current(env)?;
    let voice = super::voice::load(env).installed;
    if voice {
        upgrade_media_source(env, req)?;
    }
    if req.dry_run {
        let mut steps = vec![
            if req.tarball_path.is_some() {
                "stage the pinned tarball (--tarball)"
            } else {
                concat!("download the pinned tarball from Sew's GitHub releases (or take ", product_name!(), "'s cached copy), check it against ", product_name!(), "'s pin, stage it")
            },
            "sew upgrade --binary (the installed Sew backs up, swaps, migrates, checks health, rolls back on failure)",
            concat!(product_name!(), " health check: units active, mgmt healthy, version = pin"),
            concat!("on a failed ", product_name!(), " health check: automatic rollback"),
        ];
        if voice {
            steps.insert(
                1,
                if req.media_tarball_path.is_some() {
                    "stage the pinned sew-media tarball (--media-tarball)"
                } else {
                    "stage the pinned sew-media tarball (downloaded or cached the same way, unless the helper already has it)"
                },
            );
            steps.push("voice: the NEW sew runs sew media upgrade --now (Sew rolls the engine back itself on failure)");
            if super::voice::current_tier(env).as_deref() == Some(super::voice::TIER_TUNNEL) {
                steps.push(
                    "voice through the tunnel (Sew 0.7.4 and later): sew media install --reconfigure --restart closes the \
                     engine's IPv6 bind, then sew doctor's media.tunnel_bind must be ok",
                );
            }
        }
        if !is_release(&from) {
            steps.push(concat!("rollback: never onto the binary on disk now (not a release ", product_name!(), " pinned); a failed upgrade waits for a person"));
        }
        return Ok(Err(json!({"ok": true, "dryRun": true, "from": from, "to": to, "voice": voice, "steps": steps})));
    }
    let latch = begin(env)?;
    let now = env.ops.now();
    let prior = row.status.clone();
    store::update(now, |r| {
        r.status = "upgrading".into();
        r.last_error = None;
        r.upgrade_progress = Some(json!({"from": from, "to": to, "prior": prior, "steps": {}, "current": "stage", "result": null, "startedAt": now}));
    })
    .map_err(|e| no("db_error", 500, e))?;
    Ok(Ok((latch, from)))
}

/// With voice installed, this build must pin a sew-media for the box. The
/// tarball itself (`--media-tarball`, K2's cache or a download) is staged
/// with the core, before anything moves (0.46.7).
fn upgrade_media_source(env: &Env, req: &UpgradeRequest) -> R<()> {
    if req.media_tarball_path.is_some() {
        return Ok(());
    }
    k2_root_proto::sew::pinned_media_artifact(&env.ops.arch()).map(|_| ()).map_err(|e| no("media_unpinned", 409, e))
}

/// Record a step change; with `result`, the end of the upgrade. A result
/// other than `done` ALWAYS has its reason in the row's `last_error` and
/// in `upgradeProgress.lastError`: one that reached here without one is a
/// K2 bug, recorded and logged as such, never a silent null.
fn upgrade_note(env: &Env, step: Option<&str>, result: Option<&str>) {
    let now = env.ops.now();
    save_enable(env, |r| {
        let p = r.upgrade_progress.get_or_insert_with(|| json!({"steps": {}}));
        if let Some(cur) = p.get("current").and_then(Value::as_str).map(str::to_string) {
            if step != Some(cur.as_str()) {
                // `at` is whole seconds (several steps share one) and the
                // JSON object is key-sorted: `seq` is the execution order.
                let seq = p["steps"].as_object().map_or(0, |m| m.len()) + 1;
                p["steps"][cur] = json!({"at": now, "seq": seq});
            }
        }
        p["current"] = json!(step);
        if let Some(res) = result {
            p["result"] = json!(res);
            p["finishedAt"] = json!(now);
            if res != "done" && r.last_error.as_deref().is_none_or(|e| e.trim().is_empty()) {
                let m = format!("the upgrade ended '{res}' but no reason was recorded (a {PRODUCT_NAME} bug: report it with the k2-daemon log)");
                k2_core::log_debug!("[sew] upgrade: {m}");
                r.last_error = Some(m);
            }
            p["lastError"] = json!(if res == "done" { None } else { r.last_error.clone() });
            k2_core::log_debug!("[sew] upgrade to {}: result {res}; lastError: {}", p["to"].as_str().unwrap_or("?"), r.last_error.as_deref().unwrap_or("none"));
        }
    });
}

/// Upgrade the voice engine through the NEW core (Sew 2026-10-17: the
/// sidecar pins are baked into `sew`, so only the pin core accepts the pin
/// media tarball). Runs only after K2's own health check of the core
/// passed, so a core rollback never strands a new engine. `Err(why)` = the
/// core stays upgraded and the engine did not move (Sew rolls a failed
/// engine restart back itself).
fn upgrade_media(env: &Env, to: &str) -> Result<Value, String> {
    let v = helper(env, &["media", "upgrade"], None).map_err(|e| format!("the helper refused the voice engine upgrade: {e}"))?;
    match sew_exit(&v) {
        Some(0) => Ok(v),
        Some(1) => Err(format!("sew media upgrade failed and Sew rolled the voice engine back: {}", sew_message(&v))),
        Some(2) => Err(format!(
            "sew media upgrade failed AND Sew's engine rollback failed: {}. A person must act (journalctl -u sew-media.service)",
            sew_message(&v)
        )),
        Some(n) => Err(format!("sew media upgrade refused (exit {n}): {}", sew_message(&v))),
        None => Err(format!("the helper answered the voice engine upgrade to {to} without a Sew exit: {}", short(&v))),
    }
}

/// After the engine upgrade on a TUNNEL box, Sew's steps 3 and 4 (Sew 11-05):
/// `sew media install --reconfigure --restart`, which rewrites a stored IPv6
/// bind of `"::"` (an upgrade never rewrites Sew's media settings), then
/// `sew doctor`'s `media.tunnel_bind`. Skipped on the direct tier, and on a
/// Sew older than 0.7.4 (its reconfigure keeps `"::"`). A failure keeps the
/// upgrade (core and engine are on `to`) and names `k2 hostchat media rebind`.
fn upgrade_tunnel_bind(env: &Env, to: &str) -> &'static str {
    let st = super::voice::load(env);
    if super::voice::tier(&st) != super::voice::TIER_TUNNEL {
        return "done";
    }
    let live = mgmt(env, "GET", "/mgmt/v1/status", None).ok().and_then(|s| s.get("version").and_then(Value::as_str).map(str::to_string));
    if !live.as_deref().is_some_and(super::voice_tunnel::sew_rewrites_tunnel_bind) {
        k2_core::log_debug!("[sew] upgrade to {to}: tunnel bind step skipped (Sew {} predates it)", live.as_deref().unwrap_or("?"));
        return "done";
    }
    upgrade_note(env, Some("tunnel-bind"), None);
    match super::voice_tunnel::rebind_steps(env, &st) {
        Ok(_) => "done",
        Err(f) => {
            let m = format!(
                "Sew and its voice engine are upgraded to {to}, but voice through the tunnel may still listen on this box's \
                 IPv6 addresses: {} ({}). Fix that, then run {CLI_NAME} hostchat media rebind",
                f.hint, f.code
            );
            save_enable(env, |r| r.last_error = Some(m));
            "tunnel_bind_failed"
        }
    }
}

/// The upgrade machine (Sew does backup, swap, migrate and its own
/// rollback; K2 then checks health and rolls back itself if it fails).
/// Returns the final progress record.
pub fn upgrade_machine(env: &Env, req: &UpgradeRequest, from: &str) -> Value {
    let to = pinned().version;
    if from == to {
        return recording_only_machine(env, to);
    }
    let prior = store::load()
        .and_then(|r| r.upgrade_progress)
        .and_then(|p| p.get("prior").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "running".into());
    let voice = super::voice::load(env).installed;
    let note = |d: Value| {
        save_enable(env, |r| {
            if let Some(p) = r.upgrade_progress.as_mut() {
                p["download"] = d.clone();
            }
        })
    };
    let staged = stage_tarball(env, req.tarball_path.as_deref(), concat!(cli_name!(), " hostchat upgrade --tarball"), &note).and_then(|_| {
        if voice {
            super::voice::stage_media_bytes(env, req.media_tarball_path.as_deref(), concat!(cli_name!(), " hostchat upgrade --media-tarball"), &note)
                .map_err(|f| format!("sew-media: {}", f.hint))
        } else {
            Ok(())
        }
    });
    if let Err(e) = staged {
        let m = format!("upgrade to {to} aborted before any change: {e}");
        save_enable(env, |r| {
            r.status = prior.clone();
            r.last_error = Some(m);
        });
        let _ = helper(env, &["unstage"], None);
        upgrade_note(env, None, Some("aborted"));
        return store::load().and_then(|r| r.upgrade_progress).unwrap_or_default();
    }
    upgrade_note(env, Some("upgrade"), None);
    let out = match req.accept_binary.as_deref() {
        Some(sha) => helper(env, &["upgrade", "accept-binary", sha], None),
        None => helper(env, &["upgrade"], None),
    };
    let result = match out {
        Err(e) => {
            // The helper never ran Sew (a refusal): nothing changed.
            save_enable(env, |r| {
                r.status = prior.clone();
                r.last_error = Some(format!("upgrade to {to} refused: {e}"));
            });
            "refused"
        }
        Ok(v) => match sew_exit(&v) {
            // A Sew verb always answers Sew's exit: an answer without one is
            // a broken helper, never a silent success or a reasonless refusal.
            None => {
                let m = format!("upgrade to {to}: the helper answered without Sew's exit code: {}", short(&v));
                save_enable(env, |r| {
                    r.status = prior.clone();
                    r.last_error = Some(m);
                });
                "refused"
            }
            Some(0) => {
                // The rollback point: Sew's pre-upgrade
                // bundle, for a person's emergency rollback across a schema
                // change (`rollback_plan`). Recorded before K2's own check.
                let point = json!({
                    "from": from, "to": to, "at": env.ops.now(),
                    "bundle": v.pointer("/sew/pre_bundle").and_then(Value::as_str).filter(|b| pin::bundle_id_ok(b)),
                });
                if let Err(e) = env.ops.record_save(ROLLBACK_POINT_RECORD, Some(&point)) {
                    k2_core::log_debug!("[sew] upgrade to {to}: rollback point not recorded: {e}");
                }
                upgrade_note(env, Some("health"), None);
                match health_check(env, to) {
                    Ok(_) => {
                        save_enable(env, |r| {
                            r.status = "running".into();
                            r.previous_version = Some(from.to_string());
                            r.installed_version = Some(to.into());
                            r.last_error = None;
                        });
                        // Sew 2026-10-27: an upgrade from 0.3.0 re-runs
                        // Sew's installer over the install. A failure is
                        // recorded (the binary works); never a rollback.
                        if let Some(why) = units_note(env, from, to, &v) {
                            save_enable(env, |r| r.last_error = Some(format!("upgraded to {to}, but {why}")));
                        }
                        if needs_reconfigure(from, to) {
                            upgrade_note(env, Some("reconfigure"), None);
                            if let Err(why) = reconfigure_step(env) {
                                note_reconfigure(env, &why, from, to);
                                save_enable(env, |r| r.last_error = Some(format!("upgraded to {to}, but {why}")));
                            }
                        }
                        // An install from before S27 gets its hook here.
                        if let Some(row) = store::load() {
                            grant_hook_on(env, &row);
                        }
                        if voice {
                            upgrade_note(env, Some("media"), None);
                            match upgrade_media(env, to) {
                                Ok(_) => upgrade_tunnel_bind(env, to),
                                Err(why) => {
                                    let m = format!("Sew is upgraded to {to}, but the voice engine was not: {why}");
                                    save_enable(env, |r| r.last_error = Some(m));
                                    "media_failed"
                                }
                            }
                        } else {
                            "done"
                        }
                    }
                    Err(health) => {
                        // K2's own check failed after Sew said yes: roll back.
                        upgrade_note(env, Some("rollback"), None);
                        auto_rollback(env, from, to, &health)
                    }
                }
            }
            Some(1) => {
                let m = format!("upgrade to {to} failed; Sew rolled back to {from}: {}", sew_message(&v));
                let healthy = health_of(env, from).is_ok();
                save_enable(env, |r| {
                    r.status = if healthy { "running".into() } else { "error".into() };
                    r.last_error = Some(m);
                });
                "rolled_back"
            }
            Some(2) => {
                let m = format!(
                    "upgrade to {to} failed AND Sew's rollback failed: {}. A person must act: read {SEW_UPGRADE_STATE} \
                     and the sew journal (journalctl -u sew.service); {PRODUCT_NAME} will not retry",
                    sew_message(&v)
                );
                save_enable(env, |r| {
                    r.status = "error".into();
                    r.last_error = Some(m);
                });
                "rollback_failed"
            }
            Some(n) => {
                let m = format!("upgrade to {to} refused by Sew (exit {n}): {}", sew_message(&v));
                save_enable(env, |r| {
                    r.status = prior.clone();
                    r.last_error = Some(m);
                });
                "refused"
            }
        },
    };
    // 0.46.11 K-a (Sew 2026-11-10): a box with the recorder upgrades it to
    // the new release's sidecars once the core is up. Never fails the
    // upgrade; a failure is recorded (sew doctor flags the mismatch).
    if matches!(result, "done" | "media_failed") && super::recording::load(env).installed {
        upgrade_note(env, Some("recording"), None);
        match super::recording::after_upgrade(env) {
            Ok(None) => {}
            Ok(Some(note)) => k2_core::log_debug!("[sew] upgrade to {to}: recording: {note}"),
            Err(why) => save_enable(env, |r| r.last_error = Some(format!("Sew is upgraded to {to}, but {why}"))),
        }
    }
    let _ = helper(env, &["unstage"], None);
    upgrade_note(env, None, Some(result));
    store::load().and_then(|r| r.upgrade_progress).unwrap_or_default()
}

/// K2's health check for `from`: its version when it is a release, else
/// (an upgrade-only build, an accepted binary) units up + mgmt healthy.
fn health_of(env: &Env, from: &str) -> Result<Value, String> {
    if is_release(from) {
        return health_check(env, from);
    }
    poll_active(env, &[UNIT_DB, UNIT_SEW], 60)?;
    *env.token.lock().unwrap_or_else(|p| p.into_inner()) = None;
    wait_health(env, 30)?;
    mgmt(env, "GET", "/mgmt/v1/status", None).map_err(|e| e.to_string())
}

fn auto_rollback(env: &Env, from: &str, to: &str, why: &str) -> &'static str {
    // item 12: never back onto a binary that is not a release K2 pinned
    // (Sew's own rollback inside `sew upgrade` is Sew's). A person decides.
    if !is_release(from) {
        let m = format!(
            "upgrade to {to} failed {PRODUCT_NAME}'s health check ({why}). {PRODUCT_NAME} does not roll back onto {from} (not a release {PRODUCT_NAME} \
             pinned). A person must act: read {SEW_UPGRADE_STATE} and {CLI_NAME} hostchat doctor; a restore \
             ({CLI_NAME} hostchat backups) is the way back"
        );
        save_enable(env, |r| {
            r.status = "error".into();
            r.last_error = Some(m);
        });
        return "rollback_skipped";
    }
    let rb = helper(env, &["rollback"], None).and_then(|v| match sew_exit(&v) {
        Some(0) | None => Ok(v),
        // Sew 0.7.3: the core is back and running; only its engine isn't.
        Some(1) if sew_rolled_back_engine_failed(&v) => Ok(v),
        Some(n) => Err(format!("sew rollback: exit {n}: {}", sew_message(&v))),
    });
    let engine = rb.as_ref().ok().and_then(|v| sew_rollback_media(v).and_then(|m| media_note(m, from)));
    let healthy = rb.is_ok() && health_check(env, from).is_ok();
    if healthy {
        let mut m = format!("upgrade to {to} failed {PRODUCT_NAME}'s health check ({why}); rolled back to {from}");
        if let Some((_, note)) = &engine {
            m = format!("{m}. {note}");
        }
        save_enable(env, |r| {
            r.status = "running".into();
            r.installed_version = Some(from.into());
            r.last_error = Some(m);
        });
        "rolled_back"
    } else {
        let m = format!(
            "upgrade to {to} failed {PRODUCT_NAME}'s health check ({why}) and the automatic rollback failed ({}). A person must act: \
             read {SEW_UPGRADE_STATE}; {CLI_NAME} hostchat rollback ({CLI_NAME} hostchat rollback --accept-data-loss when Sew's schema \
             changed), or a restore",
            rb.err().unwrap_or_else(|| "Sew still unhealthy after rollback".into())
        );
        save_enable(env, |r| {
            r.status = "error".into();
            r.last_error = Some(m);
        });
        "rollback_failed"
    }
}

/// The boot side of an upgrade the last daemon died in: healthy on the
/// pin → done; healthy on the old version → interrupted (nothing to undo);
/// unhealthy → roll back.
pub fn recover_interrupted_upgrade(env: &Env) -> Value {
    let Some(row) = store::load() else { return Value::Null };
    if row.status != "upgrading" {
        return Value::Null;
    }
    let p = row.upgrade_progress.clone().unwrap_or_default();
    let from = p.get("from").and_then(Value::as_str).unwrap_or("").to_string();
    let to = pinned().version;
    let result = if health_check(env, to).is_ok() {
        save_enable(env, |r| {
            r.status = "running".into();
            r.previous_version = Some(from.clone());
            r.installed_version = Some(to.into());
            r.last_error = None;
        });
        "done"
    } else if !from.is_empty() && health_of(env, &from).is_ok() {
        save_enable(env, |r| {
            r.status = "running".into();
            r.last_error = Some(format!("the upgrade to {to} was interrupted by a daemon restart; Sew {from} is serving"));
        });
        "interrupted"
    } else {
        auto_rollback(env, &from, to, "the daemon restarted mid-upgrade and Sew is unhealthy")
    };
    upgrade_note(env, None, Some(result));
    store::load().and_then(|r| r.upgrade_progress).unwrap_or_default()
}

#[derive(Debug, Clone, Default)]
pub struct RollbackRequest {
    /// The PREVIOUS release's sew-media tarball, when voice is installed and
    /// the helper does not keep it yet (it keeps the ones it installed).
    pub media_tarball_path: Option<std::path::PathBuf>,
}

/// `k2 hostchat rollback` without a media tarball.
pub fn rollback(env: &Env) -> R<Value> {
    rollback_with(env, &RollbackRequest::default())
}

/// With voice installed, the previous release's engine tarball must be in
/// hand before the core moves (Sew 2026-10-17: the OLD core reinstalls it
/// after the core rollback). Stages a given tarball (the helper keeps an
/// older release's engine). Returns the engine version the rollback puts
/// back.
fn rollback_media_source(env: &Env, prev: Option<&str>, req: &RollbackRequest) -> R<Option<String>> {
    let Some(prev) = prev else {
        return Err(no(
            "rollback_target_unknown",
            409,
            concat!("voice is installed but ", product_name!(), " has no record of the previous Sew version, so it can't put the matching voice \
             engine back; nothing was changed"),
        ));
    };
    let (mv, art) = k2_root_proto::sew::media_artifact_of(prev, &env.ops.arch()).map_err(|e| no("media_unpinned", 409, e))?;
    if let Some(p) = &req.media_tarball_path {
        let bytes = env.ops.read_file(p, MAX_TARBALL).map_err(|e| no("bad_request", 400, e))?;
        if !crate::update_routes::verify_sha256(&bytes, art.tarball_sha256) {
            return Err(no(
                "sha256_mismatch",
                400,
                format!("{} is not sew-media {mv} for {} (Sew {prev}'s engine); nothing was changed", p.display(), art.triple),
            ));
        }
        helper(env, &["stage-media"], Some(&bytes)).map_err(|e| no("helper_error", 500, e))?;
    }
    let kept_now = || {
        helper(env, &["status"], None)
            .ok()
            .and_then(|s| s.pointer("/staged/keptMedia").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .any(|k| k.as_str() == Some(mv))
    };
    if !kept_now() {
        // 0.46.7: neither kept nor named: K2's cache, else Sew's release.
        let f = ReleaseFile::media(prev, mv, art);
        let fetched = obtain_release(env, &f, concat!(cli_name!(), " hostchat rollback --media-tarball"), &|_: Value| {}).and_then(|p| {
            let bytes = env.ops.read_file(&p, MAX_TARBALL)?;
            if !crate::update_routes::verify_sha256(&bytes, art.tarball_sha256) {
                return Err(format!("{} is not sew-media {mv} for {} — NOT installing", p.display(), art.triple));
            }
            helper(env, &["stage-media"], Some(&bytes)).map(|_| ())
        });
        if let Err(e) = fetched {
            return Err(no(
                "previous_media_tarball_needed",
                409,
                format!(
                    "voice is installed: after the core goes back to {prev}, that core reinstalls its own voice engine, \
                     sew-media {mv}, and this box doesn't keep that tarball. {e}; nothing was changed"
                ),
            ));
        }
        if !kept_now() {
            return Err(no(
                "previous_media_tarball_needed",
                409,
                format!("the root helper staged sew-media {mv} but does not keep it for the rollback; nothing was changed"),
            ));
        }
    }
    Ok(Some(mv.to_string()))
}

/// `sew doctor`'s voice-engine checks after a rollback: `media.binary` ok
/// and `media.version` = `sew-media <v>` matching the core. `(ok, json)`.
fn doctor_media(env: &Env, want: &str) -> (bool, Value) {
    let v = match helper(env, &["doctor"], None) {
        Ok(v) => v,
        Err(e) => return (false, json!({"error": e})),
    };
    let check = |id: &str| {
        v.pointer("/sew/checks")
            .and_then(Value::as_array)
            .and_then(|a| a.iter().find(|c| c["id"] == id).cloned())
            .unwrap_or_else(|| json!({"id": id, "status": "missing", "detail": "sew doctor did not report it"}))
    };
    let (bin, ver) = (check("media.binary"), check("media.version"));
    let ok = bin["status"] == "ok" && ver["status"] == "ok" && ver["detail"].as_str() == Some(&format!("sew-media {want}"));
    (ok, json!({"ok": ok, "sewExit": sew_exit(&v), "mediaBinary": bin, "mediaVersion": ver}))
}

/// `k2 hostchat rollback`: back to the previous version and its data
/// (only when the schema did not change; else Sew refuses and a restore is
/// the way back). With voice: the reverse of the upgrade (Sew 2026-10-17):
/// core back → K2's check of the old core → the OLD core reinstalls the
/// previous release's engine (`engine sew media rollback`) → `sew doctor`'s
/// media checks in the answer.
pub fn rollback_with(env: &Env, req: &RollbackRequest) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(false)?;
    if !matches!(row.status.as_str(), "running" | "degraded" | "stopped" | "error") {
        return Err(no("not_running", 409, format!("Sew is '{}'", row.status)));
    }
    helper_check(env)?;
    // item 12: the previous binary is an upgrade-only test build or an
    // owner-accepted one: never a rollback target (the helper refuses too).
    if let Some(p) = row.previous_version.as_deref().filter(|p| !is_release(p)) {
        return Err(no(
            "rollback_refused",
            409,
            format!(
                "Sew's previous binary ({p}) is not a release {PRODUCT_NAME} pinned, so {PRODUCT_NAME} never rolls back onto it. A restore is the way \
                 back: list the backups with {CLI_NAME} hostchat backups, then {CLI_NAME} hostchat restore <bundle-id> --confirm"
            ),
        ));
    }
    let _l = begin(env)?;
    let voice = super::voice::load(env).installed;
    let media_to = if voice { rollback_media_source(env, row.previous_version.as_deref(), req)? } else { None };
    let v = helper(env, &["rollback"], None).map_err(|e| no("helper_error", 500, e))?;
    match sew_exit(&v).unwrap_or(0) {
        0 => {}
        // Sew 0.7.3: Sew itself is rolled back and running; its engine is
        // not (`media.state` failed). The answer says so; never a retry.
        1 if sew_rolled_back_engine_failed(&v) => {}
        3 => return Err(no("rollback_refused", 409, format!("{}. {ROLLBACK_ACROSS_SCHEMA_HINT}", sew_message(&v)))),
        n => {
            let m = format!("rollback: exit {n}: {}", sew_message(&v));
            fail_row(env, &m);
            return Err(no("rollback_failed", 500, m));
        }
    }
    Ok(after_rollback(env, row.previous_version.clone(), &v, media_to))
}

/// What a refused rollback across a schema change says next:
/// the person-only emergency rollback.
pub const ROLLBACK_ACROSS_SCHEMA_HINT: &str = concat!("Nothing changed. The upgrade changed how Sew stores chat, so a plain rollback \
     would lose everything written since the upgrade, and it refuses to go back past it. To go back anyway (that chat \
     leaves the live chat; ", product_name!(), " backs it up first), the owner runs ", cli_name!(), " hostchat rollback --accept-data-loss in a terminal \
     outside ", product_name!(), ": ", product_name!(), " then runs Sew's rollback with --accept-data-loss-since=<the backup taken just before the upgrade> \
     (an upgrade to Sew 0.9.0 or later from 0.8.x, to 0.9.2 or 0.9.3 from 0.9.0, to 0.10.0 or later from any 0.9.x, or to 0.11.9 or later from any Sew before 0.11.9, is one of \
     these). An agent asks the owner on a card: ", cli_name!(), " permission request \
     sew.rollback-data-loss --why \"<why>\"");

/// Sew's verdict on the core's rollback is in (`v`, exit 0): K2's health
/// check of the old core, the row, then (voice) the OLD core reinstalls its
/// own voice engine and `sew doctor`'s media checks go in the answer.
fn after_rollback(env: &Env, previous: Option<String>, v: &Value, media_to: Option<String>) -> Value {
    with_recorder_note(env, after_rollback_steps(env, previous, v, media_to))
}

fn after_rollback_steps(env: &Env, previous: Option<String>, v: &Value, media_to: Option<String>) -> Value {
    let to = v.pointer("/sew/to").and_then(Value::as_str).filter(|s| k2_root_proto::version::Semver::parse(s).is_some()).map(str::to_string);
    let want = to.clone().or(previous).unwrap_or_default();
    let healthy = health_check(env, &want);
    let ok = healthy.is_ok();
    let health_err = healthy.err();
    save_enable(env, |r| {
        r.status = if ok { "running".into() } else { "error".into() };
        if let Some(t) = &to {
            r.installed_version = Some(t.clone());
        }
        r.previous_version = None;
        r.last_error = health_err.clone().map(|e| format!("rolled back, but Sew is unhealthy: {e}"));
    });
    let mut body = json!({"ok": ok, "state": if ok { "running" } else { "error" }, "version": to, "sew": v["sew"], "error": health_err});
    // Sew 0.7.3 (MRB1): Sew put the engine back itself, or says what to run.
    // Its `media` passes through as is, and K2 runs no engine step of its own.
    if let Some(m) = sew_rollback_media(v) {
        return with_sew_media(env, body, v, m, &want);
    }
    let Some(mv) = media_to else { return body };
    if !ok {
        // The old core is not healthy: its engine is not touched.
        body["media"] = json!({"result": "skipped", "to": mv, "error": concat!("the old core failed ", product_name!(), "'s health check")});
        return body;
    }
    let media = match helper(env, &["media", "rollback"], None) {
        Err(e) => Err(format!("the helper refused the voice engine rollback: {e}")),
        Ok(m) => match sew_exit(&m) {
            Some(0) => Ok(m),
            Some(n) => Err(format!("sew media upgrade (back to sew-media {mv}) exit {n}: {}", sew_message(&m))),
            None => Err(format!("the helper answered the voice engine rollback without a Sew exit: {}", short(&m))),
        },
    };
    let (doc_ok, doctor) = doctor_media(env, &mv);
    body["doctor"] = doctor.clone();
    let err = match &media {
        Err(e) => Some(format!("Sew is back on {want}, but its voice engine was not put back: {e}")),
        Ok(_) if !doc_ok => Some(format!(
            "Sew and its voice engine are back on {want} / sew-media {mv}, but sew doctor disagrees: media.binary {} ({}), \
             media.version {} ({})",
            doctor["mediaBinary"]["status"].as_str().unwrap_or("?"),
            doctor["mediaBinary"]["detail"].as_str().unwrap_or(""),
            doctor["mediaVersion"]["status"].as_str().unwrap_or("?"),
            doctor["mediaVersion"]["detail"].as_str().unwrap_or(""),
        )),
        Ok(_) => None,
    };
    body["media"] = match &media {
        Ok(m) => json!({"result": "done", "to": mv, "notices": m.get("notices")}),
        Err(e) => json!({"result": "failed", "to": mv, "error": e}),
    };
    if let Some(e) = err {
        k2_core::log_debug!("[sew] rollback: {e}");
        body["ok"] = json!(false);
        body["error"] = json!(e);
        save_enable(env, |r| r.last_error = Some(e));
    }
    body
}

// ── Sew 0.7.3 (MRB1): the rollback puts the voice engine back itself ─────
//
// `sew upgrade --rollback` answers `media: {state, …}`. `rolled_back`,
// `unchanged`, `not_installed` and `left` are done. `manual` (exit 0): the
// engine the old core goes with isn't on the box; Sew names one `sew media
// upgrade --tarball …` line (`media.command`) and warns
// `media_not_rolled_back`. `failed` (exit 1): Sew itself is rolled back and
// running; putting the engine back failed (`media.error`, `media.command`).
// The rollback is done either way and can't run again, so K2 shows the line
// and never retries. An older Sew answers no `media`: K2's own engine step
// (`media rollback` through the old core) runs as before.

/// `media.state` values that mean the engine needs nothing more.
pub const SEW_MEDIA_DONE: [&str; 4] = ["rolled_back", "unchanged", "not_installed", "left"];
/// `media.state`: the previous engine isn't on the box; `media.command` puts it back.
pub const SEW_MEDIA_MANUAL: &str = "manual";
/// `media.state`: Sew is rolled back and running, its engine is not.
pub const SEW_MEDIA_FAILED: &str = "failed";
/// Sew's warning on `manual` and `failed`, and K2's code for `manual`.
pub const MEDIA_NOT_ROLLED_BACK: &str = "media_not_rolled_back";
/// K2's code for `failed`: Sew is rolled back, its voice engine is not.
pub const MEDIA_ROLLBACK_FAILED: &str = "media_rollback_failed";
/// K2's code for a `media.state` this K2 doesn't know (a later Sew).
pub const MEDIA_STATE_UNKNOWN: &str = "media_state_unknown";

/// Sew's own `media` of a rollback answer (Sew 0.7.3+), when it has a state.
fn sew_rollback_media(v: &Value) -> Option<&Value> {
    v.pointer("/sew/media").filter(|m| m.get("state").and_then(Value::as_str).is_some())
}

/// Sew 0.7.3's exit 1 that is a rollback: Sew is back and running, only its
/// voice engine isn't (`state` rolled_back, `media.state` failed).
fn sew_rolled_back_engine_failed(v: &Value) -> bool {
    sew_exit(v) == Some(1)
        && v.pointer("/sew/state").and_then(Value::as_str) == Some("rolled_back")
        && v.pointer("/sew/media/state").and_then(Value::as_str) == Some(SEW_MEDIA_FAILED)
}

/// What is left to do for Sew's `media` (`None`: the engine is done):
/// K2's code and the words, with Sew's own command line in them.
fn media_note(m: &Value, want: &str) -> Option<(&'static str, String)> {
    let state = m["state"].as_str().unwrap_or_default();
    if SEW_MEDIA_DONE.contains(&state) {
        return None;
    }
    let field = |k: &str| m[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    let run = match field("command") {
        Some(c) => format!("Run this once on the box, as root: {c}"),
        None => concat!("Sew named no command to run: check the voice engine with ", cli_name!(), " hostchat doctor").to_string(),
    };
    const ONCE: &str = concat!("The rollback itself is done: don't run ", cli_name!(), " hostchat rollback again");
    Some(match state {
        SEW_MEDIA_MANUAL => (
            MEDIA_NOT_ROLLED_BACK,
            format!(
                "Sew is rolled back to {want}, but its voice engine is not ({}). {run}. {ONCE}",
                field("reason").unwrap_or("the engine that version goes with isn't on this box")
            ),
        ),
        SEW_MEDIA_FAILED => (
            MEDIA_ROLLBACK_FAILED,
            format!(
                "Sew itself is rolled back to {want} and running, but putting its voice engine back failed: {}. {run}. {ONCE}",
                field("error").unwrap_or("Sew gave no reason")
            ),
        ),
        other => (
            MEDIA_STATE_UNKNOWN,
            format!(
                "Sew is rolled back to {want}, but it answered media.state '{other}', which this {PRODUCT_NAME} doesn't know: check the \
                 voice engine with {CLI_NAME} hostchat doctor. {ONCE}"
            ),
        ),
    })
}

/// [`after_rollback`] for a Sew that reported `media` (0.7.3+): Sew's object
/// as `media`, its warnings, and for `manual` / `failed` / an unknown state
/// the command (`mediaCommand`) and the words (`mediaNote`, lastError). Only
/// `manual` keeps `ok`; `failed` and an unknown state answer `ok: false`
/// with `code`.
fn with_sew_media(env: &Env, mut body: Value, v: &Value, m: &Value, want: &str) -> Value {
    body["media"] = m.clone();
    let w = sew_warnings(v);
    if !w.is_empty() {
        body["warnings"] = json!(w);
    }
    let Some((code, note)) = media_note(m, want) else { return body };
    body["mediaNote"] = json!(note);
    if let Some(c) = m["command"].as_str().filter(|c| !c.trim().is_empty()) {
        body["mediaCommand"] = json!(c);
    }
    let err = match body["error"].as_str() {
        Some(e) => format!("{e}. {note}"),
        None => note.clone(),
    };
    if code != MEDIA_NOT_ROLLED_BACK {
        body["ok"] = json!(false);
        body["code"] = json!(code);
    }
    if body["ok"] == false {
        body["error"] = json!(err);
    }
    k2_core::log_debug!("[sew] rollback: {err}");
    save_enable(env, |r| r.last_error = Some(err.clone()));
    body
}

// ── the person-only emergency rollback across a schema change ────────────
//
// Sew's order: after an upgrade that changed Sew's
// schema (0.3.1 → 0.5.0), `sew upgrade --rollback` refuses unless told it
// may lose what was written since. A person may say so:
// 1. `sew backup now` (the mgmt backup job): the new version's state is
//    kept, restorable onto that version later;
// 2. the pre-upgrade bundle: the one K2 recorded when it upgraded
//    ([`ROLLBACK_POINT_RECORD`]), else the newest backup of the previous
//    version taken before the upgrade;
// 3. `sew upgrade --rollback --accept-data-loss-since=<that bundle>`;
// 4. K2's health check of the old core and `sew doctor` (0 fail); with
//    voice, the old core reinstalls its own sew-media.

/// `~/.k2/sew/rollback-point.json`: `{from, to, bundle, at}`, written when
/// an upgrade lands (`bundle` = Sew's `pre_bundle`). The rollback point.
pub const ROLLBACK_POINT_RECORD: &str = "rollback-point";

/// The vault confirm this rollback takes (`secretId` = `<install
/// id>:<bundle>`; the card binds its own to the request id).
pub const CONFIRM_ROLLBACK_DATA_LOSS: &str = "sew-rollback-data-loss";

/// `20261028T230805Z` → `2026-10-28 23:08 UTC` (a bundle id is its time).
pub fn bundle_time_text(bundle: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(bundle, "%Y%m%dT%H%M%SZ")
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|_| format!("backup {bundle}"))
}

/// Where a rollback across a schema change would go: `{from, to, bundle,
/// since, sinceText, source}`. Read-only.
pub fn rollback_plan(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(false)?;
    if !matches!(row.status.as_str(), "running" | "degraded" | "stopped" | "error") {
        return Err(no("not_running", 409, format!("Sew is '{}'", row.status)));
    }
    let from = row.installed_version.clone().unwrap_or_default();
    let Some(to) = row.previous_version.clone() else {
        return Err(no(
            "no_previous_version",
            409,
            concat!(product_name!(), " has no record of a Sew version before this one, so there is nothing to roll back to (", cli_name!(), " hostchat backups lists the backups)"),
        ));
    };
    if !is_release(&to) {
        return Err(no(
            "rollback_refused",
            409,
            format!("Sew's previous binary ({to}) is not a release {PRODUCT_NAME} pinned, so {PRODUCT_NAME} never rolls back onto it ({CLI_NAME} hostchat backups)"),
        ));
    }
    let point = env.ops.record_load(ROLLBACK_POINT_RECORD);
    let recorded = point.as_ref().filter(|p| p["from"] == to.as_str() && p["to"] == from.as_str());
    if let Some(b) = recorded.and_then(|p| p["bundle"].as_str()).filter(|b| pin::bundle_id_ok(b)) {
        return Ok(json!({
            "ok": true, "from": from, "to": to, "bundle": b, "source": "recorded",
            "since": bundle_time_text(b), "upgradedAt": recorded.and_then(|p| p["at"].as_i64()),
        }));
    }
    // Fallback: the newest backup of the previous version from before the
    // upgrade (ids are their own UTC times, so they sort).
    let upgraded_at = recorded.and_then(|p| p["at"].as_i64());
    let cutoff = upgraded_at
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map(|t| t.format("%Y%m%dT%H%M%SZ").to_string());
    let list = backup_list(env)?;
    let pick = list
        .iter()
        .filter(|b| b.sew_version.split('+').next() == Some(to.as_str()) && pin::bundle_id_ok(&b.id))
        .filter(|b| cutoff.as_deref().is_none_or(|c| b.id.as_str() <= c))
        .max_by(|a, b| a.id.cmp(&b.id));
    match pick {
        Some(b) => Ok(json!({
            "ok": true, "from": from, "to": to, "bundle": b.id, "source": "backups",
            "since": bundle_time_text(&b.id), "upgradedAt": upgraded_at,
        })),
        None => Err(no(
            "no_rollback_point",
            409,
            format!(
                "{PRODUCT_NAME} has no backup of Sew {to} from before the upgrade to roll back to ({CLI_NAME} hostchat backups); a restore of \
                 another backup is the way back"
            ),
        )),
    }
}

/// The helper serves `engine sew rollback accept-data-loss`: protocol 11
/// AND `namespaces.sewrbloss`.
pub fn helper_rolls_back_with_loss(env: &Env) -> bool {
    let st = env.ops.helper_state();
    st.usable(k2_root_proto::version::SEW_RECONFIGURE_MIN_PROTOCOL)
        && st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/sewrbloss")).and_then(Value::as_bool) == Some(true)
}

/// `sew doctor`'s checks that failed (`None` = doctor didn't answer).
fn doctor_fails(env: &Env) -> (Option<Vec<String>>, Value) {
    let v = match helper(env, &["doctor"], None) {
        Ok(v) => v,
        Err(e) => return (None, json!({"error": e})),
    };
    let fails = v.pointer("/sew/checks").and_then(Value::as_array).map(|a| {
        a.iter().filter(|c| c["status"] == "fail").filter_map(|c| c["id"].as_str().map(str::to_string)).collect::<Vec<_>>()
    });
    (fails, json!({"sewExit": sew_exit(&v)}))
}

/// The emergency rollback (a person said yes, with a confirm bound to
/// `bundle`; the route checked that). See the section note for the order.
pub fn rollback_accept_data_loss(env: &Env, req: &RollbackRequest, bundle: &str) -> R<Value> {
    let plan = rollback_plan(env)?;
    if plan["bundle"] != bundle {
        return Err(no(
            "rollback_point_changed",
            409,
            format!("the rollback point is now {} (Sew {}); check it again and confirm that one", plan["bundle"], plan["to"]),
        ));
    }
    let (from, to) = (plan["from"].as_str().unwrap_or_default().to_string(), plan["to"].as_str().unwrap_or_default().to_string());
    helper_check(env)?;
    if !helper_rolls_back_with_loss(env) {
        return Err(no(
            "helper_update_needed",
            409,
            concat!("this box's root helper can't do this rollback yet: ", cli_name!(), " root-helper update, then try again (nothing was changed)"),
        ));
    }
    let _l = begin(env)?;
    let voice = super::voice::load(env).installed;
    let media_to = if voice { rollback_media_source(env, Some(&to), req)? } else { None };
    // 1. Keep the new version's state first: no backup, no rollback.
    let (_, kept) = backup_job(env).map_err(|f| {
        no(
            "backup_first_failed",
            f.status,
            format!("{PRODUCT_NAME} backs up Sew {from} before it rolls back, and that backup failed: {}. Nothing was changed", f.hint),
        )
    })?;
    let kept_id = kept.id.clone();
    k2_core::log_debug!("[sew] emergency rollback {from} -> {to}: kept {kept_id}, rolling back to {bundle}");
    // 3. The rollback, accepting the loss since the pre-upgrade bundle.
    let v = helper(env, &["rollback", "accept-data-loss", bundle], None).map_err(|e| no("helper_error", 500, e))?;
    let base = json!({"from": from, "to": to, "bundle": bundle, "keptBackup": kept_id, "upgradeState": v.get("upgradeState")});
    let merge = |mut b: Value| {
        for (k, x) in base.as_object().into_iter().flatten() {
            b[k] = x.clone();
        }
        b
    };
    match sew_exit(&v) {
        // Sew 0.7.3's exit 1 with Sew back and running (its engine isn't) is
        // a rollback too: never "put back".
        Some(n) if n == 0 || sew_rolled_back_engine_failed(&v) => {
            // 4. K2's check of the old core, the row, voice; then doctor.
            let mut body = merge(after_rollback(env, Some(to.clone()), &v, media_to));
            // Sew's chat is the bundle's now: K2's Home chat ledger, held
            // sessions and Sew's feature list follow it (not the newer
            // Sew's), once the old core answers its health check above.
            crate::home_chat::sew_data_reset(&format!("rolled back {from} -> {to} to {bundle}"));
            let (fails, doc) = doctor_fails(env);
            body["doctorFails"] = json!(fails);
            body["doctorRun"] = doc;
            let healthy = body["ok"] == true;
            // Sew's `manual`: doctor fails media.* until its line runs, and the
            // answer names that line; only the other checks count here.
            let engine_pending = body["mediaNote"].is_string();
            // The recorder stays on the newer release (`recorderNote`): doctor
            // flags its two checks until chat is upgraded again, as said.
            let recorder_pending = body["recorderNote"].is_string();
            let clean = fails.as_ref().is_some_and(|f| {
                f.iter().all(|c| {
                    (engine_pending && c.starts_with("media."))
                        || (recorder_pending && matches!(c.as_str(), "recording.recorder" | "recording.transcriber"))
                })
            });
            let engine_failed = body["code"].as_str().filter(|c| *c != MEDIA_NOT_ROLLED_BACK).map(str::to_string);
            // Spent once the old core runs (Sew's `failed` engine included).
            if healthy || (engine_failed.is_some() && body["state"] == "running") {
                let _ = env.ops.record_save(ROLLBACK_POINT_RECORD, None);
            }
            body["result"] = json!(match &engine_failed {
                Some(c) => c.as_str(),
                None if healthy && clean => "rolled_back",
                None => "rolled_back_unhealthy",
            });
            body["message"] = json!(if engine_failed.is_some() {
                format!("{} Backups {kept_id} (Sew {from}) and {bundle} are kept.", body["error"].as_str().unwrap_or_default())
            } else if healthy && clean {
                let done = format!(
                    "Sew is back on {to} with its chat from {}. The chat from Sew {from} is kept in backup {kept_id}; to bring it back \
                     later: {CLI_NAME} hostchat upgrade, then {CLI_NAME} hostchat restore {kept_id} --confirm.",
                    bundle_time_text(bundle)
                );
                let done = match body["mediaNote"].as_str() {
                    Some(n) => format!("{done} {n}."),
                    None => done,
                };
                match body["recorderNote"].as_str() {
                    Some(n) => format!("{done} {n}."),
                    None => done,
                }
            } else {
                let why = match &fails {
                    Some(f) if !f.is_empty() => format!("sew doctor reports failures: {}", f.join(", ")),
                    None => "sew doctor didn't answer".to_string(),
                    _ => body["error"].as_str().unwrap_or(concat!(product_name!(), "'s health check failed")).to_string(),
                };
                format!("Sew went back to {to}, but it isn't healthy: {why}. Backups {kept_id} and {bundle} are kept; {CLI_NAME} hostchat doctor")
            });
            if !(healthy && clean) {
                body["ok"] = json!(false);
                save_enable(env, |r| r.last_error = Some(body["message"].as_str().unwrap_or_default().to_string()));
            }
            Ok(body)
        }
        Some(1) => {
            // Sew's rollback didn't complete and it put the install back.
            let healthy = health_of(env, &from).is_ok();
            let m = format!(
                "Sew couldn't roll back to {to} and put Sew {from} back as it was (exit 1): {}. Nothing was lost; backup \
                 {kept_id} is kept. Details: {SEW_UPGRADE_STATE}",
                sew_message(&v)
            );
            save_enable(env, |r| {
                r.status = if healthy { "running".into() } else { "error".into() };
                r.last_error = Some(m.clone());
            });
            Ok(merge(json!({"ok": false, "result": "put_back", "sewExit": 1, "healthy": healthy, "message": m})))
        }
        Some(2) => {
            let m = format!(
                "ROLLBACK FAILED: Sew could neither roll back to {to} nor put Sew {from} back (exit 2): {}. A person must act \
                 now: read {SEW_UPGRADE_STATE} (upgradeState here) and {CLI_NAME} hostchat doctor. Both backups are kept: {kept_id} \
                 (Sew {from}, taken just now) and {bundle} (Sew {to}, from before the upgrade)",
                sew_message(&v)
            );
            fail_row(env, &m);
            Ok(merge(json!({"ok": false, "result": "rollback_failed", "sewExit": 2, "message": m})))
        }
        Some(n) => Err(no(
            "rollback_refused",
            409,
            format!("Sew refused the rollback (exit {n}): {}. Nothing was changed; backup {kept_id} is kept", sew_message(&v)),
        )),
        None => Err(no("helper_error", 500, format!("the helper answered the rollback without Sew's exit: {}", short(&v)))),
    }
}

// ── backups / restore ────────────────────────────────────────────────────

/// How long `backup run` waits for Sew's backup job (1 s polls).
pub const BACKUP_WAIT_SECS: u32 = 1800;

/// A mgmt failure of the backup routes as a refusal.
fn backup_mgmt_fail(e: MgmtError) -> Fail {
    match e {
        MgmtError::Status(409, b) if b.contains(wire::BACKUP_RUNNING) => {
            no("backup_busy", 409, "a Sew backup is already running; try again when it finishes")
        }
        MgmtError::Status(503, b) if b.contains(wire::BACKUPS_UNAVAILABLE) => {
            no("backups_unavailable", 503, "this Sew server has no backup engine (backups_unavailable)")
        }
        MgmtError::Status(c, b) => no("backup_failed", 500, format!("Sew mgmt answered {c}: {b}")),
        e => no("mgmt_unreachable", 503, format!("{e}: backups go through Sew's mgmt socket, so Sew must be running")),
    }
}

/// `GET /mgmt/v1/backups` (SW15): every complete bundle, newest first.
fn backup_list(env: &Env) -> R<Vec<wire::MgmtBackup>> {
    let v = mgmt(env, "GET", "/mgmt/v1/backups", None).map_err(backup_mgmt_fail)?;
    let list: wire::MgmtBackupList =
        serde_json::from_value(v).map_err(|e| no("backup_list_failed", 500, format!("Sew's backup list does not parse: {e}")))?;
    Ok(list.items)
}

/// `POST /mgmt/v1/backup` (SW15) and wait for its `backup` job. A second
/// POST while a backup job is queued or running answers that same job.
fn backup_job(env: &Env) -> R<(String, wire::BackupJobResult)> {
    let v = mgmt(env, "POST", "/mgmt/v1/backup", Some(&json!({}))).map_err(backup_mgmt_fail)?;
    let start: wire::StartJobResponse =
        serde_json::from_value(v).map_err(|e| no("backup_failed", 500, format!("Sew's backup answer does not parse: {e}")))?;
    let id = start.job_id;
    let mut last = String::from("queued");
    for i in 0..BACKUP_WAIT_SECS {
        match mgmt(env, "GET", &format!("/mgmt/v1/jobs/{id}"), None) {
            Ok(v) => {
                let j: wire::JobStatus =
                    serde_json::from_value(v).map_err(|e| no("backup_failed", 500, format!("Sew's job status does not parse: {e}")))?;
                if j.kind != wire::BACKUP_JOB_KIND {
                    return Err(no("backup_failed", 500, format!("Sew answered job {id} of kind '{}', not a backup", j.kind)));
                }
                let why = j.last_error.clone().unwrap_or_else(|| "no detail".into());
                match j.state {
                    wire::JobState::Succeeded => {
                        let r = j.result.ok_or_else(|| no("backup_failed", 500, format!("backup job {id} succeeded without a result")))?;
                        let r: wire::BackupJobResult =
                            serde_json::from_value(r).map_err(|e| no("backup_failed", 500, format!("backup job result does not parse: {e}")))?;
                        return Ok((id, r));
                    }
                    // Lost the race to another backup (the timer, a CLI run).
                    wire::JobState::Failed | wire::JobState::Dead if why.contains(wire::BACKUP_RUNNING) => {
                        return Err(no("backup_busy", 409, "a Sew backup is already running; try again when it finishes"));
                    }
                    wire::JobState::Dead => return Err(no("backup_failed", 500, format!("Sew backup job {id} failed: {why}"))),
                    s => last = format!("{s:?}").to_lowercase(),
                }
            }
            Err(e @ MgmtError::Unreachable(_)) => last = e.to_string(),
            Err(e) => return Err(backup_mgmt_fail(e)),
        }
        if i + 1 < BACKUP_WAIT_SECS {
            env.ops.sleep_ms(1000);
        }
    }
    Err(with(
        no("backup_timeout", 504, format!("Sew's backup job {id} is still {last}; follow it with /cli/sew/job")),
        json!({"jobId": id}),
    ))
}

pub fn backups(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(true)?;
    helper_check(env)?;
    let list = backup_list(env)?;
    let latest = list.first().cloned();
    Ok(json!({
        "ok": true,
        "backups": list,
        "latest": latest,
        "ship": ship_json(env, &row),
    }))
}

/// `k2 hostchat backup run`: Sew's mgmt backup job (SW15), waited for.
pub fn backup_run(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(false)?;
    if !matches!(row.status.as_str(), "running" | "degraded") {
        return Err(no("not_running", 409, format!("Sew is '{}': a backup needs a running server", row.status)));
    }
    helper_check(env)?;
    let (job, r) = backup_job(env)?;
    Ok(json!({"ok": true, "jobId": job, "backup": r}))
}

/// Replace ALL Sew data with a backup. Sew takes its own `pre-restore`
/// safety bundle first (no bundle, no restore); anything newer than the
/// restored bundle is lost from the live data.
pub fn restore(env: &Env, bundle_id: &str) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    if !pin::bundle_id_ok(bundle_id) {
        return Err(no("bad_request", 400, concat!("name a backup id from ", cli_name!(), " hostchat backups")));
    }
    let row = need_row(false)?;
    // A stopped or failed Sew is when a restore is needed most (S29 VM
    // cycle: a broken restore left schema sew empty and sew-migrate
    // failing). Sew needs only sew-db up; the helper stops sew and starts
    // it again.
    if !matches!(row.status.as_str(), "running" | "degraded" | "stopped" | "error") {
        return Err(no("not_installed", 409, format!("Sew is '{}': there is no install to restore into", row.status)));
    }
    helper_check(env)?;
    // The list is a mgmt read: with Sew down, `sew restore` checks the id
    // itself (exit 4, nothing touched); bundle_id_ok keeps it an id.
    match backups(env) {
        Ok(listed) => {
            let exists = listed["backups"].as_array().is_some_and(|a| a.iter().any(|b| b["id"] == bundle_id));
            if !exists {
                return Err(no("bundle_not_found", 404, format!("no backup '{bundle_id}' ({CLI_NAME} hostchat backups)")));
            }
        }
        Err(f) if f.code == "mgmt_unreachable" => {}
        Err(f) => return Err(f),
    }
    let _l = begin(env)?;
    let now = env.ops.now();
    let note = |env: &Env, step: &str, result: Option<&str>| {
        let now = env.ops.now();
        let (s, res) = (step.to_string(), result.map(str::to_string));
        save_enable(env, |r| {
            let p = r.restore_progress.get_or_insert_with(|| json!({}));
            p["current"] = json!(s);
            if let Some(x) = res {
                p["result"] = json!(x);
                p["finishedAt"] = json!(now);
            }
        });
    };
    save_enable(env, |r| r.restore_progress = Some(json!({"bundle": bundle_id, "startedAt": now, "current": "restore", "result": null})));
    // No K2 pre-restore backup: the only backup mgmt makes is kind
    // `manual`, and Sew's retention (newest bundle per UTC day) then
    // deletes an older same-day bundle, the very one being restored (found
    // in the S29 VM cycle). Sew's own `pre-restore` safety bundle (a
    // special kind, kept 30 days; K2 never passes --no-safety-backup) is
    // the "no backup, no restore" guarantee: when it fails, Sew restores
    // nothing.
    // Sew restores (sew stopped, sew-db up, its safety bundle first).
    note(env, "restore", None);
    let v = helper(env, &["restore", bundle_id], None).map_err(|e| no("helper_error", 500, e))?;
    let exit = sew_exit(&v).unwrap_or(0);
    let healthy = health_check(env, row.installed_version.as_deref().unwrap_or(pinned().version));
    // Only Sew's refusals leave its data alone (see `untouched` below):
    // otherwise K2's Home chat ledger and held sessions follow the bundle.
    if !matches!(exit, 2 | 3 | 4 | 69 | 75 | 77) {
        crate::home_chat::sew_data_reset(&format!("restored {bundle_id}"));
    }
    let serving = healthy.is_ok();
    let ok = exit == 0 && serving;
    let err = if exit != 0 {
        // Only Sew's refusals (usage, precondition, not found, unavailable,
        // busy, no access) leave the data alone. Exit 1 is a runtime error
        // that can come after Sew dropped the schema (S29 VM cycle: "schema
        // sew is now empty"); never claim the data is untouched then.
        let untouched = matches!(exit, 2 | 3 | 4 | 69 | 75 | 77);
        let tail = if untouched {
            "(the data was not replaced)".to_string()
        } else {
            let safety = v.pointer("/sew/safety_bundle").and_then(Value::as_str).map(|s| format!(" {s}")).unwrap_or_default();
            format!(
                "(the restore stopped partway: Sew's data may be changed or empty; restore Sew's pre-restore safety \
                 bundle{safety} with {CLI_NAME} hostchat restore <bundle-id> --confirm; {CLI_NAME} hostchat backups lists it)"
            )
        };
        Some(format!("{} {tail}", restore_failed_words(exit, &sew_message(&v), row.installed_version.as_deref())))
    } else {
        healthy.err().map(|e| format!("restored, but Sew is unhealthy: {e}"))
    };
    let e2 = err.clone();
    save_enable(env, |r| {
        r.status = if serving { "running".into() } else { "error".into() };
        r.last_error = e2;
    });
    note(env, "done", Some(if ok { "done" } else { "failed" }));
    let body = json!({
        "ok": ok,
        "restored": exit == 0,
        "bundle": bundle_id,
        "safetyBundle": v.pointer("/sew/safety_bundle"),
        "error": err,
    });
    if ok {
        Ok(body)
    } else {
        Err(with(no("restore_failed", 500, err.unwrap_or_default()), body))
    }
}

// ── keys ─────────────────────────────────────────────────────────────────

/// Rotation phase 1 (Manage Sew): a new master key into the vault and Sew;
/// the old one is kept as `prev` until a person drops it.
pub fn rotate_start(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(false)?;
    if !matches!(row.status.as_str(), "running" | "degraded") {
        return Err(no("not_running", 409, "rotation needs a running server"));
    }
    if row.master_prev_ref.is_some() {
        return Err(no("rotation_in_progress", 409, concat!("a previous master key is still loaded: a person finishes it (", cli_name!(), " hostchat rotate-master drop-prev)")));
    }
    helper_check(env)?;
    let _l = begin(env)?;
    let next_ref = match row.master_next_ref.clone().filter(|r| matches!(env.secrets.resolve(r), Ok(Some(_)))) {
        Some(r) => r, // an earlier start crashed: reuse its key
        None => {
            let k = super::secrets::generate_master_key().map_err(|e| no("random", 500, e))?;
            let r = env.secrets.store("master-next", &k).map_err(|e| no("vault_error", 500, e))?;
            save_enable(env, |row| row.master_next_ref = Some(r.clone()));
            r
        }
    };
    let key = env.secrets.resolve(&next_ref).ok().flatten().ok_or_else(|| no("vault_error", 500, "the new key vanished from the vault"))?;
    let v = sew_ok(env, &["rotate-master"], Some(format!("{key}\n").as_bytes())).map_err(|e| no("rotate_failed", 500, e))?;
    let want_kek = kek_id(&key).map_err(|e| no("rotate_failed", 500, e))?;
    if let Some(k) = v.pointer("/sew/kek_id").and_then(Value::as_str) {
        if k != want_kek {
            return Err(no("rotate_failed", 500, concat!("Sew's new KEK id does not match the key ", product_name!(), " sent")));
        }
    }
    let ver = row.installed_version.clone().unwrap_or_else(|| pinned().version.into());
    health_check(env, &ver).map_err(|e| no("rotate_failed", 500, format!("Sew took the new key but is unhealthy: {e}")))?;
    let job = mgmt(env, "POST", "/mgmt/v1/keys/rotate-master", Some(&json!({}))).map_err(|e| no("rotate_failed", 500, e.to_string()))?;
    let now = env.ops.now();
    let old = row.master_key_ref.clone();
    store::update(now, |r| {
        r.master_prev_ref = old.clone();
        r.master_key_ref = Some(next_ref.clone());
        r.master_next_ref = None;
        r.master_key_created_at = Some(now);
        r.recovery_shown_at = None;
        r.rotate_progress = Some(json!({"phase": "rewrapping", "jobId": job.get("job_id"), "startedAt": now}));
    })
    .map_err(|e| no("db_error", 500, e))?;
    // The vault's recovery key follows the new master key (its old value
    // stays an older version of `sew-launch-key`).
    let mut body = json!({
        "ok": true,
        "phase": "rewrapping",
        "jobId": job.get("job_id"),
        "kekId": want_kek,
        "next": concat!("when the rewrap job is done, a person drops the old key: ", cli_name!(), " hostchat rotate-master drop-prev. \
                 The vault's sew-launch-key now holds the new key (the old one no longer opens new data)"),
    });
    if let Err(e) = put_recovery_copy(env, &key) {
        k2_core::log_debug!("[sew] rotate: recovery key copy: {e}");
        body["warning"] = json!(format!(
            "the vault's sew-launch-key still holds the old key ({e}); {PRODUCT_NAME} copies the new one on its next start, \
             or when a person reveals it ({CLI_NAME} hostchat recovery-key)"
        ));
    }
    Ok(body)
}

/// Rotation phase 2 (person-only; the route checked the vault confirm).
pub fn rotate_drop_prev(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    let row = need_row(false)?;
    let prev = row.master_prev_ref.clone().ok_or_else(|| no("no_rotation", 409, "no previous master key is loaded"))?;
    helper_check(env)?;
    let _l = begin(env)?;
    let st = mgmt(env, "GET", "/mgmt/v1/status", None).map_err(|e| no("mgmt_unreachable", 503, e.to_string()))?;
    let pending = st.pointer("/keys/rewrap_pending").and_then(Value::as_u64).unwrap_or(0);
    if pending > 0 {
        return Err(no("rewrap_pending", 409, format!("{pending} items still use the old key; wait for the rewrap job")));
    }
    let v = helper(env, &["drop-prev"], None).map_err(|e| no("helper_error", 500, e))?;
    match sew_exit(&v).unwrap_or(0) {
        0 => {}
        3 => return Err(no("rewrap_pending", 409, sew_message(&v))),
        n => return Err(no("drop_prev_failed", 500, format!("sew keys drop-prev: exit {n}: {}", sew_message(&v)))),
    }
    env.secrets.delete(&prev).map_err(|e| no("vault_error", 500, e))?;
    store::update(env.ops.now(), |r| {
        r.master_prev_ref = None;
        r.rotate_progress = None;
    })
    .map_err(|e| no("db_error", 500, e))?;
    Ok(json!({"ok": true, "dropped": true}))
}

pub const RECOVERY_WARNING: &str = concat!("This key (Sew's launch key) plus a backup bundle plus the keyring mirror can read every \
     message. ", product_name!(), " keeps it in the vault (sew-launch-key, the owner only), so the vault's own recovery key and backups cover \
     it; keep any copy you make as safe.");

// ── the recovery key in the vault ────────────────────

/// Write `key` (the current master key) as the vault's `sew-launch-key`.
/// The same value again adds no version. Never logged.
fn put_recovery_copy(env: &Env, key: &str) -> Result<(), String> {
    env.secrets.put_recovery(key)
}

/// Does the vault's `sew-launch-key` hold the current master key?
fn recovery_in_vault(env: &Env, row: &Row) -> bool {
    let Some(r) = row.master_key_ref.as_deref() else { return false };
    match (env.secrets.resolve(r), env.secrets.recovery()) {
        (Ok(Some(master)), Ok(Some(copy))) => master == copy,
        _ => false,
    }
}

/// Copy the current master key into the vault as `sew-launch-key` when
/// the copy is missing or stale (an install from before 0.46.7, or a
/// rotation whose copy failed). `Ok(true)`: it wrote one. No install, or
/// no master key yet: nothing to do. Runs at daemon start (retried each
/// health tick until it succeeds once) and before a reveal.
pub(crate) fn sync_recovery_copy(env: &Env) -> Result<bool, String> {
    let Some(row) = store::load() else { return Ok(false) };
    let Some(r) = row.master_key_ref.as_deref() else { return Ok(false) };
    let master = env.secrets.resolve(r)?.ok_or_else(|| "the vault holds no Sew master key".to_string())?;
    if env.secrets.recovery()?.as_deref() == Some(master.as_str()) {
        return Ok(false);
    }
    put_recovery_copy(env, &master)?;
    Ok(true)
}

/// The launch key (`k2 hostchat recovery-key`, the alias of `k2 vault
/// reveal sew-launch-key --scope engine:sew`), for the owner: the route
/// checked the Sew confirm (Owner floor); the vault's own reveal checks the
/// actor and the proof again and audits it. Never logged, never in an
/// event.
pub fn recovery_key(env: &Env, actor: &k2_vault::Actor, proof: &k2_vault::HumanProof) -> R<Value> {
    let row = need_row(true)?;
    if row.master_key_ref.is_none() {
        return Err(no("no_master_key", 404, "Sew has no master key yet"));
    }
    // A boot whose vault wasn't open yet left the old name: move it first.
    env.secrets.migrate_legacy().map_err(|e| no("vault_error", 500, e))?;
    sync_recovery_copy(env).map_err(|e| no("vault_error", 500, e))?;
    let key = env
        .secrets
        .reveal_recovery(actor, proof)
        .map_err(|(code, hint)| match code.as_str() {
            "vault_closed" => no("vault_closed", 503, hint),
            "vault_owner_required" => no("owner_only", 403, "only the server's owner reveals Sew's launch key, with a confirm"),
            "vault_confirm_required" | "vault_system_namespace" => no("owner_confirm_required", 403, hint),
            _ => no("vault_error", 500, format!("{code}: {hint}")),
        })?
        .ok_or_else(|| no("no_master_key", 404, "the vault holds no sew-launch-key"))?;
    store::update(env.ops.now(), |row| row.recovery_shown_at = Some(env.ops.now())).map_err(|e| no("db_error", 500, e))?;
    Ok(json!({
        "ok": true,
        "recoveryKey": key,
        "vaultName": super::secrets::LAUNCH_NAME,
        "warning": RECOVERY_WARNING,
    }))
}

pub fn doctor(env: &Env) -> R<Value> {
    if !env.ops.linux() {
        return Err(unsupported());
    }
    need_row(true)?;
    helper_check(env)?;
    let v = helper(env, &["doctor"], None).map_err(|e| no("helper_error", 500, e))?;
    let now = env.ops.now();
    let report = v["sew"].clone();
    let exit = sew_exit(&v).unwrap_or(0);
    // Sew 0.3.1: warn (media.reachability) = degraded, unknown (non-root
    // creds, sysctl) = listed only, upgrade.state lifted.
    let verdict = super::health::doctor_verdict(&report);
    store::update(now, |r| {
        r.doctor = Some(report.clone());
        r.doctor_at = Some(now);
    })
    .map_err(|e| no("db_error", 500, e))?;
    // A person (or a Manage-Sew agent) re-runs the S29 §19 JWKS check here
    // after a `k2_jwks_url_drift` alarm.
    let jwks = jwks_drift_check(env);
    // Agent Spaces set aside because their Sew install is gone (voicetest
    // 11-04): listed until someone makes them again.
    let mut out = json!({"ok": true, "exit": exit, "report": report, "verdict": verdict, "at": now, "jwks": jwks});
    match crate::sew_chat::install::stale_spaces() {
        Ok(s) if s.is_empty() => {}
        Ok(s) => {
            out["staleSpaces"] = json!(s.iter().map(|x| format!("{} (old id {})", x.slug, x.space_id)).collect::<Vec<_>>());
            out["staleSpacesFix"] = json!(concat!("agent Spaces from an earlier Sew install: ", cli_name!(), " voice repair lists who had them and how to make them again"));
        }
        Err(e) => out["staleSpaces"] = json!({"error": e}),
    }
    Ok(out)
}

pub fn job(env: &Env, id: &str) -> R<Value> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err(no("bad_request", 400, "name a job id"));
    }
    need_row(false)?;
    mgmt(env, "GET", &format!("/mgmt/v1/jobs/{id}"), None).map_err(|e| match e {
        MgmtError::Status(404, _) => no("job_not_found", 404, format!("no Sew job '{id}'")),
        e => no("mgmt_unreachable", 503, e.to_string()),
    })
}

// Server-only feature (Linux boxes): Sew is hosted on a box through the root
// helper (stage, units, media); not shipped on personal Windows machines.
#[cfg(all(test, unix))]
#[path = "supervisor_tests.rs"]
mod tests;
