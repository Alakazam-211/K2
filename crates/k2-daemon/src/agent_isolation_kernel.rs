//! Agent Isolation kernel checks (root helper protocol 23,
//! `namespaces.agentbadge`, `k2_root_proto::agent_badge`).
//!
//! **On by default** where the server supports them (the root helper's
//! availability marker, which only our provisioning places) and the folder
//! fence is on for at least one agent with agent scopes placed: at boot and
//! when the layout or an agent's fence turns on ([`default_on_change`]),
//! the daemon sends `agents badge enable` then `load`, unless the helper's
//! record says the owner turned them off (`ownerOff`, set by the owner's
//! off and by `badge-unload` from a root shell; the owner's on clears it).
//! The first time the default turns them on, the owner gets one notice
//! ([`notice_text`]); the daemon's record ([`kc::DefaultRecord`]) keeps it
//! from repeating and lets the status row say "on by default". Any failure
//! (the load-time test, a kernel the checks can't run on) leaves them not
//! in use with the reason in the row, as for the owner's on.
//!
//! `k2 agent isolation kernel on|off|status`, over
//! `POST /cli/agent-isolation/kernel {mode: "on"|"off"|"status", confirmToken?}`
//! and `GET /cli/agent-isolation/kernel` (status):
//!
//! - **status**: the owner token, an Owner login or an Admin login.
//! - **on** / **off**: the owner only (the owner token or an Owner login),
//!   each with this computer's owner check (`presence::KERNEL_CHECKS`, its
//!   own action and binding). An Admin is refused both ways; a passport is
//!   refused; no permission card turns it on or off. Without the root
//!   helper's availability marker the answer is "not available on this
//!   server". On: the setting, then `agents badge enable` and, with agent
//!   scopes placed, `agents badge load`. Off: `agents badge disable` (when
//!   the helper serves the checks it must succeed, else nothing changes),
//!   then the setting.
//!
//! The setting lives in its own file (`k2_core::agent_kernel_checks`); the
//! generic settings route can't write it. It records the owner's choice;
//! the boot and the tick follow the root helper's own record (`on`,
//! `loaded`), never the file. Every change and refusal is audited
//! (`agent.kernel_checks`) and logged.
//!
//! The daemon also: at boot, applies the default and loads where the
//! helper's record says on (before the first fenced placement), lists
//! each session's hook socket for its agent wherever it binds or rebinds
//! one ([`allow_session_hook`]), drops
//! that listing when the session ends ([`release_hook_for`]), runs
//! `agents badge check` every 60 s ([`spawn_tick`]) and logs one line
//! (a number only) when the disagreement count grows. A disagreement never
//! turns anything off. An unload the daemon hears of is one WARN line. The
//! status row ([`row`]) is computed from the current state.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use k2_core::agent_kernel_checks as kc;
use k2_core::brand::CLI_NAME;
use k2_core::log_debug;
use k2_root_proto::agent_badge::{Reason, Status};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::Caller;
use crate::vault_routes::presence;

pub const ROUTE: &str = "/cli/agent-isolation/kernel";
pub const MAX_BODY: usize = 4 * 1024;

/// The audit event of every on/off and refusal.
const AUDIT_EVENT: &str = "agent.kernel_checks";

/// What every process pays while the checks are on (the on answer, status).
pub const COST_LINE: &str = "Every process on this server runs a short kernel check on each Unix connect, datagram send and terminal creation while this is on (about +0.07 µs per stream connect and +0.24 µs per datagram send, measured on 6.8).";

/// The row's first words.
const ROW: &str = "Kernel checks";

/// The log line when the default turns the checks on.
pub const DEFAULT_LINE: &str = "[agents] kernel checks: on by default (the folder fence is on; the server supports them)";

/// The owner notice's title (filed once per server, the first time the
/// default turns the checks on and they load).
pub const NOTICE_TITLE: &str = "Kernel checks are on for fenced agents";

/// Who the owner notice is from.
const NOTICE_FROM: &str = "agent-isolation";

/// The owner notice's words.
pub fn notice_text() -> String {
    format!(
        "Agents with the folder fence on can now open only their own terminals and Unix sockets (the kernel checks). Turn them off with {CLI_NAME} agent isolation kernel off; status: {CLI_NAME} agent isolation kernel status."
    )
}

/// Who asks, at their current role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Who {
    Owner,
    OwnerLogin(String),
    Admin(String),
    NotAPerson,
}

impl Who {
    fn audit_user(&self) -> String {
        match self {
            Who::Owner => "owner".into(),
            Who::OwnerLogin(u) => format!("owner:{u}"),
            Who::Admin(u) => format!("admin:{u}"),
            Who::NotAPerson => "passport".into(),
        }
    }
}

/// What the route and the loops need from the root helper and the box, so
/// tests run on stubs (never a root call).
pub(crate) trait Host {
    /// `Err(why)` unless the helper serves the checks (protocol 23 and its flag).
    fn helper_ok(&self) -> Result<(), String>;
    /// One `agents badge <verb>` (daemon class): its JSON answer.
    fn badge(&self, verb: &str) -> Result<Value, String>;
    /// `agents badge <args…>` with an optional stdin: its JSON answer.
    fn badge_args(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<Value, String>;
    /// Agent scopes are placed on this daemon now.
    fn scopes_on(&self) -> bool;
    /// `agents layout`'s answer (the live scopes), when it can be read.
    fn layout(&self) -> Option<Value>;
    /// At least one agent has its folder fence on. A store that can't be
    /// read answers no: the default never turns the checks on by doubt.
    fn fenced_agents(&self) -> bool;
    /// File the owner notice.
    fn owner_notice(&self, title: &str, body: &str);
}

/// Pure: protocol >= 23 and `namespaces.agentbadge == true`; else why not.
/// Never the number alone.
pub fn helper_why(st: &crate::root_helper::RootHelperState) -> Option<String> {
    let flag = format!("/namespaces/{}", k2_root_proto::agent_badge::NAMESPACE);
    let ns = st.version_json.as_ref().and_then(|v| v.pointer(&flag)).and_then(Value::as_bool) == Some(true);
    if st.usable(k2_root_proto::agent_badge::MIN_PROTOCOL) && ns {
        None
    } else {
        Some(format!("the root helper here is below protocol {}", k2_root_proto::agent_badge::MIN_PROTOCOL))
    }
}

struct Live;

impl Host for Live {
    fn helper_ok(&self) -> Result<(), String> {
        helper_why(&crate::root_helper::state()).map_or(Ok(()), Err)
    }

    fn badge(&self, verb: &str) -> Result<Value, String> {
        badge_call(&[verb], None)
    }

    fn badge_args(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<Value, String> {
        badge_call(args, stdin)
    }

    fn scopes_on(&self) -> bool {
        k2_core::agent_walls::enforcing_scopes()
    }

    fn layout(&self) -> Option<Value> {
        let out = crate::root_helper::call(&["agents".to_string(), "layout".to_string()], None).ok()?;
        serde_json::from_slice(&out).ok()
    }

    fn fenced_agents(&self) -> bool {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT COUNT(*) FROM projects WHERE TRIM(isolation_mode) != 'off'", [], |r| r.get::<_, i64>(0)).is_ok_and(|n| n > 0)
    }

    fn owner_notice(&self, title: &str, body: &str) {
        let (title, body) = (title.to_string(), body.to_string());
        let sent = std::thread::Builder::new().name("kernel-checks-notice".into()).spawn(move || {
            if let Err(e) = crate::feedback_routes::file_owner_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], NOTICE_FROM, &title, &body) {
                log_debug!("[agents] WARN kernel checks: the owner notice was not filed ({e})");
            }
        });
        if let Err(e) = sent {
            log_debug!("[agents] WARN kernel checks: the owner notice was not filed ({e})");
        }
    }
}

/// This computer's owner check for on and off (its own action and
/// binding): refused with the confirm the CLI asks for.
fn owner_check(who: &Who, token: Option<&str>, ingress: &str) -> Result<(), CliResponse> {
    presence::kernel_checks_change(&vault_caller(who), token, ingress).map_err(|e| {
        answer(
            e.status,
            json!({
                "error": { "code": e.code, "hint": e.hint },
                "confirm": { "action": presence::KERNEL_CHECKS, "secretId": presence::KERNEL_CHECKS_BINDING },
            }),
        )
    })
}

/// `agents badge <args…>` through the root helper.
fn badge_call(args: &[&str], stdin: Option<&[u8]>) -> Result<Value, String> {
    let mut argv = vec!["agents".to_string(), "badge".to_string()];
    argv.extend(args.iter().map(|s| s.to_string()));
    let out = crate::root_helper::call(&argv, stdin)?;
    serde_json::from_slice(&out).map_err(|e| format!("agents badge {}: not JSON: {e}", args.first().copied().unwrap_or("")))
}

// ── what the daemon last heard ──────────────────────────────────────────

/// The helper's last answer, and when.
#[derive(Debug, Clone, Default)]
struct Heard {
    status: Option<Status>,
    /// The helper's own count of enrolments whose session rows (the
    /// session's own terminal and its session-start rows) passed since the load
    /// (`sessionChecksPassed`); `None` from a helper that doesn't say.
    session_checks: Option<u64>,
    at: u64,
}

static HEARD: Mutex<Heard> = Mutex::new(Heard { status: None, session_checks: None, at: 0 });

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Keep a badge verb's answer; the daemon asks root for the `badge` flag
/// only while the helper's last answer said on and loaded. Returns the
/// disagreement count's growth since the last answer, and the unload line
/// when this answer ends a loaded state (already logged).
fn remember(v: &Value) -> (u64, Option<String>) {
    let st: Option<Status> = serde_json::from_value(v.clone()).ok();
    let mut h = HEARD.lock().unwrap_or_else(|e| e.into_inner());
    let before = h.status.as_ref().map_or(0, |s| s.disagreements);
    let was = h.status.as_ref().is_some_and(|s| s.loaded && s.on);
    let loaded = st.as_ref().is_some_and(|s| s.loaded && s.on);
    let grew = st.as_ref().map_or(0, |s| s.disagreements.saturating_sub(before));
    if !loaded {
        kc::forget_all();
    }
    kc::set_asking(loaded);
    let why = match &st {
        Some(s) => why_of(s.reason.as_deref()),
        None => "the root helper's answer could not be read".to_string(),
    };
    let unloaded = unload_line(was, loaded, &why);
    if let Some(l) = &unloaded {
        log_debug!("{l}");
    }
    h.status = st;
    h.session_checks = v["sessionChecksPassed"].as_u64();
    h.at = now();
    (grew, unloaded)
}

/// Forget the helper's answer (off, or a helper below 23).
fn forget() {
    kc::set_asking(false);
    kc::forget_all();
    *HEARD.lock().unwrap_or_else(|e| e.into_inner()) = Heard::default();
}

fn heard() -> (Option<Status>, Option<u64>) {
    let h = HEARD.lock().unwrap_or_else(|e| e.into_inner());
    (h.status.clone(), h.session_checks)
}

/// The last answer said off.
fn heard_off() -> bool {
    HEARD.lock().unwrap_or_else(|e| e.into_inner()).status.as_ref().is_some_and(|s| !s.on)
}

/// The helper answered badge_off: remember it as off.
fn remember_off() {
    HEARD.lock().unwrap_or_else(|e| e.into_inner()).status = Some(Status { on: false, ..Status::default() });
}

/// The last answer said on and loaded.
fn heard_loaded() -> bool {
    HEARD.lock().unwrap_or_else(|e| e.into_inner()).status.as_ref().is_some_and(|s| s.loaded && s.on)
}

/// Pure: a disagreement count that grew → the one log line (a number only).
pub fn disagreement_line(grew: u64, total: u64) -> Option<String> {
    (grew > 0).then(|| format!("[agents] kernel checks: {grew} new disagreement(s) since the last check ({total} counted since the load)"))
}

/// Pure: a reason key → the words for a log line (no paths: a text with
/// one gives its key instead).
pub fn why_of(reason: Option<&str>) -> String {
    let Some(k) = reason else { return "no reason given".to_string() };
    let t = reason_text(k);
    if !t.contains('/') {
        t
    } else if !k.contains('/') {
        k.to_string()
    } else {
        "an unnamed reason".to_string()
    }
}

/// Pure: loaded before, not now → the one WARN line (reasons only).
pub fn unload_line(was: bool, now: bool, why: &str) -> Option<String> {
    (was && !now).then(|| format!("[agents] WARN kernel checks: unloaded: {why}; new sessions start without them ({CLI_NAME} agent isolation kernel status)"))
}

/// Pure: the boot's line when the setting file says on and the root
/// helper's record is off (nothing is turned on for the file).
pub fn boot_off_line(file_on: bool) -> Option<String> {
    file_on.then(|| {
        format!("[agents] WARN kernel checks: the setting file says on but the root helper's record is off; nothing was turned on (the owner turns them on with {CLI_NAME} agent isolation kernel on)")
    })
}

// ── boot, the tick, the hook sockets ────────────────────────────────────

/// Boot, after adoption and before `ready`: the daemon follows the root
/// helper's record (S7), never the setting file. First the default
/// ([`default_enable`]): where it applies, `enable`. Its record on: `load`
/// where agent scopes are placed and it isn't loaded, before the first
/// fenced placement; then every running session's hook socket is listed
/// again (M8). Its record off: nothing is enabled or disabled; a setting
/// file that says on is one WARN line.
pub fn boot() {
    let sids: Vec<String> = running_sids();
    boot_with(&Live, kc::owner_on(), &sids, &|ws, sid| allow_call(ws, sid));
}

#[cfg(unix)]
fn running_sids() -> Vec<String> {
    k2_core::terminal::ptyd::adopt::running().into_iter().map(|s| s.sid).collect()
}

#[cfg(not(unix))]
fn running_sids() -> Vec<String> {
    Vec::new()
}

/// `file_on`: the setting file, read only for the WARN line.
pub(crate) fn boot_with(host: &dyn Host, file_on: bool, sids: &[String], allow: &dyn Fn(&str, &str) -> Result<(), String>) {
    if let Err(why) = host.helper_ok() {
        forget();
        if file_on {
            log_debug!("[agents] kernel checks: on, not in use: {why}");
        }
        return;
    }
    let st = match host.badge("status") {
        Ok(v) => v,
        Err(e) => {
            forget();
            log_debug!("[agents] WARN kernel checks: the helper's status: {e}");
            return;
        }
    };
    let st = default_enable(host, &st).unwrap_or(st);
    if st["on"].as_bool() != Some(true) {
        remember(&st);
        if let Some(l) = boot_off_line(file_on) {
            log_debug!("{l}");
        }
        return;
    }
    let mut last = st;
    if last["available"].as_bool() == Some(true) && host.scopes_on() && last["loaded"].as_bool() != Some(true) {
        match host.badge("load") {
            Ok(v) => last = v,
            Err(e) => log_debug!("[agents] WARN kernel checks: load at boot: {e}"),
        }
    }
    remember(&last);
    notice_if_due(host, &last);
    if last["loaded"].as_bool() == Some(true) {
        let mut n = 0;
        for sid in sids {
            if let Some((ws, _, _)) = crate::session_token::agent_binding_of_session(sid) {
                if allow(&ws, sid).is_ok() {
                    n += 1;
                }
            }
        }
        log_debug!("[agents] kernel checks: loaded; {n} running session hook socket(s) listed again");
    }
}

// ── the default (on where the server supports them and the fence is on) ─

/// Pure: the helper's answer lets the default enable: the server supports
/// the checks (its availability marker), they are off, and the answer says
/// the owner hasn't turned them off (`ownerOff: false`; an answer without
/// it, from a helper that doesn't record the owner's off: no default).
pub fn default_allowed(st: &Value) -> bool {
    let available = st["available"].as_bool() == Some(true);
    let off = st["on"].as_bool() != Some(true);
    let not_owner_off = st["ownerOff"].as_bool() == Some(false);
    available && off && not_owner_off
}

/// Mark (or clear) "on by default" in the daemon's record; an error only logs.
fn mark_default(on: bool) {
    if let Err(e) = kc::set_on_by_default(on) {
        log_debug!("[agents] WARN kernel checks: the default's record: {e}");
    }
}

/// The default: where the helper allows it ([`default_allowed`]), agent
/// scopes are placed and at least one agent has its folder fence on,
/// `agents badge enable` (the caller loads). The enable's answer, or `None`
/// when nothing was enabled. Never reads the setting file.
fn default_enable(host: &dyn Host, st: &Value) -> Option<Value> {
    if !(default_allowed(st) && host.scopes_on() && host.fenced_agents()) {
        return None;
    }
    match host.badge("enable") {
        Ok(v) => {
            log_debug!("{DEFAULT_LINE}");
            mark_default(true);
            Some(v)
        }
        Err(e) => {
            log_debug!("[agents] WARN kernel checks: on by default: enable: {e}");
            None
        }
    }
}

/// The one owner notice, once per server: the first answer that says on
/// and loaded after the default turned the checks on. The record is
/// written first; when it can't be, no notice goes (it would repeat).
fn notice_if_due(host: &dyn Host, last: &Value) -> bool {
    if last["loaded"].as_bool() != Some(true) || last["on"].as_bool() != Some(true) {
        return false;
    }
    let mut r = kc::default_record();
    if !r.on_by_default || r.notice_sent_at.is_some() {
        return false;
    }
    r.notice_sent_at = Some(now());
    if let Err(e) = kc::set_default_record(&r) {
        log_debug!("[agents] WARN kernel checks: the notice's record: {e}; no notice filed");
        return false;
    }
    host.owner_notice(NOTICE_TITLE, &notice_text());
    true
}

/// The layout or an agent's folder fence was turned on: apply the default
/// now, on its own thread (the route's answer never waits for root).
pub fn default_on_change() {
    // Tests drive `default_with` on stubs; a route test never asks root.
    if cfg!(test) {
        return;
    }
    if let Err(e) = std::thread::Builder::new().name("kernel-checks-default".into()).spawn(|| {
        default_with(&Live);
    }) {
        log_debug!("[agents] WARN kernel checks: the default was not applied ({e})");
    }
}

/// One look at the default outside boot: the helper's status, then
/// `enable` and `load` where the default applies. Sessions already running
/// keep what they started with. `true`: the default enabled the checks.
pub(crate) fn default_with(host: &dyn Host) -> bool {
    if host.helper_ok().is_err() {
        return false;
    }
    let st = match host.badge("status") {
        Ok(v) => v,
        Err(e) => {
            log_debug!("[agents] WARN kernel checks: the helper's status: {e}");
            return false;
        }
    };
    let Some(mut last) = default_enable(host, &st) else {
        remember(&st);
        return false;
    };
    let loaded = host.badge("load");
    match loaded {
        Ok(v) => last = v,
        Err(e) => log_debug!("[agents] WARN kernel checks: load: {e}"),
    }
    remember(&last);
    notice_if_due(host, &last);
    true
}

/// The 60 s tick (headless: the daemon's own thread, no client needed):
/// `agents badge check` whenever the helper serves the checks; the daemon
/// follows its answer (a `badge_off` refusal: off). A grown disagreement
/// count is one log line; nothing is turned off for it.
pub fn spawn_tick() {
    // 0.47.1 walls: the record's own minute tick starts with this one
    // (daemon_main is at its ratchet ceiling).
    crate::agent_walls_record::spawn_tick();
    let _ = std::thread::Builder::new().name("kernel-checks-tick".into()).spawn(|| loop {
        std::thread::sleep(k2_root_proto::agent_badge::TICK);
        tick_with(&Live);
    });
}

/// One tick; the lines it logged (a disagreement, an unload), if any.
pub(crate) fn tick_with(host: &dyn Host) -> Option<String> {
    if host.helper_ok().is_err() {
        forget();
        return None;
    }
    // The helper's last answer said off: nothing is loaded, so there is
    // nothing to check (no root call a minute on a box with the checks
    // off). The next answer that says on (boot, the owner's on) resumes it.
    if heard_off() {
        return None;
    }
    let lines: Vec<String> = match host.badge("check") {
        Ok(v) => {
            let (grew, unloaded) = remember(&v);
            let line = disagreement_line(grew, v["disagreements"].as_u64().unwrap_or(0));
            if let Some(l) = &line {
                log_debug!("{l}");
            }
            line.into_iter().chain(unloaded).collect()
        }
        Err(e) if e.contains("badge_off") => {
            let was = heard_loaded();
            forget();
            remember_off();
            let line = unload_line(was, false, "the root helper's record is off");
            if let Some(l) = &line {
                log_debug!("{l}");
            }
            line.into_iter().collect()
        }
        Err(e) => {
            log_debug!("[agents] WARN kernel checks: check: {e}");
            Vec::new()
        }
    };
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn allow_call(ws: &str, sid: &str) -> Result<(), String> {
    let v = badge_call(&["allow", ws, sid], None)?;
    remember(&v);
    match v["allow"].as_str() {
        Some("listed") => Ok(()),
        other => Err(format!("{other:?}")),
    }
}

/// A session's hook socket was bound or rebound (`cell_uds`, a job's
/// socket): list it for the session's agent by (device, inode) before the
/// session uses it. Only while the checks are in use; a failure only logs
/// (the helper unloads the checks itself).
pub fn allow_session_hook(sid: &str) {
    if !kc::asking() {
        return;
    }
    let Some((ws, _, _)) = crate::session_token::agent_binding_of_session(sid) else { return };
    allow_hook_for(&ws, sid);
}

/// [`allow_session_hook`] where the workspace is known (a job run).
pub fn allow_hook_for(ws: &str, sid: &str) {
    if !kc::asking() {
        return;
    }
    if let Err(e) = allow_call(ws, sid) {
        log_debug!("[agents] WARN kernel checks: a hook socket was not listed ({e})");
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: where a session end's `release` goes (never root).
    pub(crate) static RELEASE_HOST: std::cell::RefCell<Option<std::rc::Rc<dyn Host>>> = const { std::cell::RefCell::new(None) };
}

/// A session or job run of agent `ws` ended (`session_token`'s revokes):
/// `agents badge release <ws> <sid>` drops what `allow` listed for it.
/// Only while the checks are in use; best effort, on its own thread, so
/// the session's end never waits for it; an error only logs.
pub fn release_hook_for(ws: &str, sid: &str) {
    if !kc::asking() {
        return;
    }
    #[cfg(test)]
    {
        if let Some(h) = RELEASE_HOST.with(|t| t.borrow().clone()) {
            release_with(&*h, ws, sid);
        }
    }
    #[cfg(not(test))]
    {
        let (ws, sid) = (ws.to_string(), sid.to_string());
        if let Err(e) = std::thread::Builder::new().name("kernel-checks-release".into()).spawn(move || release_with(&Live, &ws, &sid)) {
            log_debug!("[agents] WARN kernel checks: a release was not sent ({e})");
        }
    }
}

/// One `release`; its answer is remembered like any verb's.
pub(crate) fn release_with(host: &dyn Host, ws: &str, sid: &str) {
    match host.badge_args(&["release", ws, sid], None) {
        Ok(v) => {
            remember(&v);
        }
        Err(e) => log_debug!("[agents] WARN kernel checks: a session's listed sockets were not released ({e})"),
    }
}

// ── the status row ──────────────────────────────────────────────────────

/// What the row is built from.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// On: the helper's last answer when there is one, else the setting file.
    pub setting_on: bool,
    /// Why the helper doesn't serve the checks, if it doesn't.
    pub helper_why: Option<String>,
    /// The helper's last answer.
    pub status: Option<Status>,
    /// The terminal rule now: `device` or `shared`.
    pub terminals: &'static str,
    /// The Unix-socket rule now: `enforce`, `record`, `off` or `unsupported`.
    pub socket: &'static str,
    /// Live fenced sessions with the checks, and without them by reason.
    pub with: usize,
    pub without: BTreeMap<String, usize>,
    /// The helper's count of enrolments whose own-terminal and session-start rows
    /// passed since the load (`None`: the helper doesn't say).
    pub session_checks: Option<u64>,
    /// The default turned the checks on (the daemon's record).
    pub by_default: bool,
}

fn at(t: Option<u64>) -> String {
    t.map_or_else(|| "an unknown time".to_string(), |t| k2_core::app_updates::rfc3339(t as i64))
}

fn reason_text(key: &str) -> String {
    Reason::from_key(key).map_or_else(|| key.to_string(), |r| r.text().to_string())
}

/// Pure: the row, computed from the state (never a fixed sentence).
pub fn row(f: &Facts) -> Value {
    if !f.setting_on {
        let message = match &f.status {
            Some(st) if !st.available => format!("{ROW}: off; not available on this server."),
            Some(st) if st.owner_off => format!("{ROW}: off (the owner turned them off)."),
            _ => format!("{ROW}: off."),
        };
        return json!({ "state": "off", "message": message, "lines": [] });
    }
    let on = if f.by_default { "on by default" } else { "on" };
    let enforce_now = format!("now: the terminal rule {}; the Unix-socket rule {}", f.terminals, f.socket);
    if let Some(why) = &f.helper_why {
        return json!({ "state": "not_in_use", "message": format!("{ROW}: {on}, not in use: {why}."), "lines": [enforce_now] });
    }
    let Some(st) = &f.status else {
        return json!({ "state": "not_in_use", "message": format!("{ROW}: {on}, not in use: the root helper hasn't answered yet."), "lines": [enforce_now] });
    };
    if !st.available {
        return json!({ "state": "not_available", "message": format!("{ROW}: not available on this server."), "lines": [] });
    }
    if !st.loaded {
        let why = st.reason.as_deref().map_or_else(|| "not loaded".to_string(), reason_text);
        return json!({ "state": "not_in_use", "message": format!("{ROW}: {on}, not in use: {why} at {}.", at(st.at)), "lines": [enforce_now] });
    }
    let mut lines = vec![
        format!("{} fenced session(s) have them; the terminal device rule and the Unix-socket block also enforce for each", f.with),
    ];
    let without: usize = f.without.values().sum();
    if without > 0 {
        let why: Vec<String> = f.without.iter().map(|(r, n)| format!("{n}: {r}")).collect();
        lines.push(format!("{without} fenced session(s) run without them ({})", why.join("; ")));
    } else {
        lines.push("0 fenced sessions run without them".to_string());
    }
    lines.push(match f.session_checks {
        Some(k) => format!("load-time test passed at {}; own terminal and session-start checks: {k} passed", at(st.test_passed_at)),
        None => format!("load-time test passed at {}", at(st.test_passed_at)),
    });
    lines.push(format!("disagreements: {}", st.disagreements));
    lines.push(format!("connects into fenced sessions from outside their agent: {} counted", st.inbound));
    lines.push(COST_LINE.to_string());
    json!({ "state": "in_use", "message": format!("{ROW}: {on}; adds checks."), "lines": lines })
}

/// The socket rule now, as the block's own status says.
fn socket_now() -> &'static str {
    match (k2_core::agent_sockblock::mode(), k2_core::agent_sockblock::support()) {
        (None, _) => "off",
        (Some(_), Err(_)) => "unsupported",
        (Some(k2_core::agent_sockblock::Mode::Enforce), Ok(())) => "enforce",
        (Some(k2_core::agent_sockblock::Mode::Record), Ok(())) => "record",
    }
}

/// The reason for live fenced sessions this daemon has no placement answer for.
const NOT_ASKED: &str = "started before the checks loaded, or not in the device mode with the block enforcing";

/// Live fenced sessions without the checks, by reason. `live`: the fenced
/// scopes in `agents layout` (`<ws>:<id>`).
fn counts(live: &[String]) -> (usize, BTreeMap<String, usize>) {
    let (with, mut why) = kc::placement_counts(live);
    let asked: usize = why.values().sum();
    let never = live.len().saturating_sub(with + asked);
    if never > 0 {
        why.insert(NOT_ASKED.into(), never);
    }
    (with, why)
}

/// Pure: the helper's own count of enrolled scopes (its record outlives a
/// daemon restart, this daemon's placement answers don't) moves sessions
/// this daemon has no answer for into "have them", up to the live count.
pub fn with_helper_count(with: usize, mut without: BTreeMap<String, usize>, live: usize, helper_enrolled: u64) -> (usize, BTreeMap<String, usize>) {
    let helper = (helper_enrolled as usize).min(live);
    let mut with = with;
    if helper > with {
        if let Some(n) = without.get_mut(NOT_ASKED) {
            let take = (helper - with).min(*n);
            *n -= take;
            with += take;
            if *n == 0 {
                without.remove(NOT_ASKED);
            }
        }
    }
    (with, without)
}

/// The row now (`layout`: `agents layout`'s answer, when read).
pub fn row_now(layout: Option<&Value>) -> Value {
    let live: Vec<String> = layout
        .and_then(|l| l["scopes"].as_array())
        .map(|a| {
            a.iter()
                .filter(|s| s["kind"] == "fenced")
                .filter_map(|s| Some(format!("{}:{}", s["ws"].as_str()?, s["id"].as_str()?)))
                .collect()
        })
        .unwrap_or_default();
    let (with, without) = counts(&live);
    let (status, session_checks) = heard();
    let (with, without) = match status.as_ref().filter(|s| s.loaded) {
        Some(s) => with_helper_count(with, without, live.len(), s.enrolled),
        None => (with, without),
    };
    // On/off: the helper's last answer; the file only when there is none.
    let setting_on = status.as_ref().map_or_else(kc::owner_on, |s| s.on);
    row(&Facts {
        setting_on,
        helper_why: helper_why(&crate::root_helper::state()),
        status,
        session_checks,
        terminals: if k2_core::agent_terminals::device_rule_available() { "device" } else { "shared" },
        socket: socket_now(),
        with,
        without,
        by_default: kc::default_record().on_by_default,
    })
}

// ── the route ───────────────────────────────────────────────────────────

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn answer(code: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(code), content_type: "application/json", body: v.to_string() }
}

fn refuse(code: u16, err: &str, hint: impl Into<String>) -> CliResponse {
    answer(code, json!({ "error": { "code": err, "hint": hint.into() } }))
}

fn who_of(caller: &Caller) -> Result<Who, CliResponse> {
    match caller {
        Caller::Owner => Ok(Who::Owner),
        Caller::Login { username } => match k2_core::connect_users::role_for_user(username) {
            Some(k2_core::connect_users::Role::Owner) => Ok(Who::OwnerLogin(username.clone())),
            Some(k2_core::connect_users::Role::Admin) => Ok(Who::Admin(username.clone())),
            _ => Err(refuse(403, "owner_only", "the kernel checks are the server owner's (an admin may read their status)")),
        },
        Caller::Shell { .. } | Caller::Agent(_) | Caller::AdminAgent(_) | Caller::WrongCredential => Ok(Who::NotAPerson),
        Caller::Invalid => Err(refuse(401, "unauthorized", "the owner token or an owner or admin Connect login")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    On,
    Off,
    Status,
}

impl Mode {
    fn word(self) -> &'static str {
        match self {
            Mode::On => "on",
            Mode::Off => "off",
            Mode::Status => "status",
        }
    }
}

fn parse(is_post: bool, body: &[u8], params: &HashMap<String, String>) -> Result<(Mode, Option<String>), CliResponse> {
    let mode_of = |m: &str| match m {
        "on" => Some(Mode::On),
        "off" => Some(Mode::Off),
        "status" => Some(Mode::Status),
        _ => None,
    };
    if !is_post {
        return match params.get("mode").map(String::as_str) {
            None | Some("status") => Ok((Mode::Status, None)),
            Some("on" | "off") => Err(answer(405, json!({ "error": { "code": "method_not_allowed", "hint": "turning the kernel checks on or off is a POST" } }))),
            Some(other) => Err(refuse(400, "bad_request", format!("mode is on, off or status (got {other:?})"))),
        };
    }
    let v: Value = serde_json::from_slice(body).map_err(|_| refuse(400, "bad_request", "the body is JSON: {\"mode\": \"on\" | \"off\" | \"status\"}"))?;
    let m = v.get("mode").and_then(Value::as_str).unwrap_or("");
    let mode = mode_of(m).ok_or_else(|| refuse(400, "bad_request", format!("mode is on, off or status (got {m:?})")))?;
    let token = v.get("confirmToken").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    Ok((mode, token))
}

/// The route (TCP; [`serve_tcp`]), on this daemon.
pub fn handle(caller: Caller, is_post: bool, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    handle_with(&Live, caller, is_post, body, params, ingress)
}

pub(crate) fn handle_with(host: &dyn Host, caller: Caller, is_post: bool, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    let who = match who_of(&caller) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let (mode, token) = match parse(is_post, body, params) {
        Ok(x) => x,
        Err(r) => return r,
    };
    match mode {
        Mode::Status => status(host, &who),
        Mode::On | Mode::Off => change(host, &who, mode, token.as_deref(), ingress),
    }
}

/// The `agent.isolation-kernel` card's Allow (0.47.1, N6; the Steward's
/// 12-07 ruling Q2): **on** only, through [`change`] as the person who
/// clicked, at their current role, so the route's own owner check runs
/// again. An Admin and a K5 Admin Agent are refused, as on the route. No
/// card ever turns the checks off.
pub(crate) fn card_entry(who: &crate::permission::actions::Answerer, confirm: Option<&str>) -> CliResponse {
    use crate::permission::actions::Answerer;
    let w = match who {
        Answerer::OwnerToken => Who::Owner,
        Answerer::AdminAgent(_) => return refuse(403, "owner_only", "only the server's owner turns the kernel checks on"),
        Answerer::Login { user, .. } => match k2_core::connect_users::role_for_user(user) {
            Some(k2_core::connect_users::Role::Owner) => Who::OwnerLogin(user.clone()),
            Some(k2_core::connect_users::Role::Admin) => Who::Admin(user.clone()),
            _ => return refuse(403, "owner_only", "only the server's owner turns the kernel checks on"),
        },
    };
    with_card_host(|h| change(h, &w, Mode::On, confirm, "permission-card"))
}

// Tests: the host the card's Allow and its availability check use on this
// thread (a stub; never a root call). `None`: this daemon's root helper.
#[cfg(test)]
thread_local! {
    pub(crate) static CARD_HOST: std::cell::RefCell<Option<Box<dyn Host>>> = std::cell::RefCell::new(None);
}

fn with_card_host<R>(f: impl FnOnce(&dyn Host) -> R) -> R {
    #[cfg(test)]
    {
        let mut f = Some(f);
        if let Some(r) = CARD_HOST.with(|h| h.borrow().as_ref().map(|h| (f.take().expect("once"))(h.as_ref()))) {
            return r;
        }
        (f.take().expect("once"))(&Live)
    }
    #[cfg(not(test))]
    {
        f(&Live)
    }
}

/// Is the server's setting on now (the owner's, or the default's)?
pub(crate) fn setting_on() -> bool {
    kc::owner_on() || kc::default_record().on_by_default
}

/// `Err(why)` unless this server's root helper serves the checks.
pub(crate) fn available() -> Result<(), String> {
    with_card_host(|h| h.helper_ok())
}

fn audit(who: &Who, outcome: impl Into<String>, ingress: &str) {
    let outcome = outcome.into();
    log_debug!("[agents] kernel checks: {} by {} ({ingress})", outcome, who.audit_user());
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, &who.audit_user(), outcome, ingress, "-", "cli"));
}

fn vault_caller(who: &Who) -> crate::vault::actor::VaultCaller {
    use crate::vault::actor::{Channel, VaultCaller};
    match who {
        Who::OwnerLogin(u) => VaultCaller { actor: k2_vault::Actor::Login { username: u.clone(), role: k2_vault::Role::Owner }, channel: Channel::Login, session_id: None },
        _ => VaultCaller { actor: k2_vault::Actor::Owner, channel: Channel::Plain, session_id: None },
    }
}

fn not_a_person() -> CliResponse {
    refuse(
        403,
        "owner_only",
        format!("the kernel checks are the server owner's to turn on or off, with this computer's owner check, from a terminal of their own ({CLI_NAME} agent isolation kernel on|off). Agents: ask your owner"),
    )
}

/// On or off: the owner only, with the person check, both ways.
fn change(host: &dyn Host, who: &Who, mode: Mode, token: Option<&str>, ingress: &str) -> CliResponse {
    // On before: the owner's setting, or the default turned them on.
    let from = if kc::owner_on() || kc::default_record().on_by_default { "on" } else { "off" };
    let to = mode.word();
    match who {
        Who::Owner | Who::OwnerLogin(_) => {}
        Who::Admin(_) => {
            audit(who, format!("refused {from}->{to}: admin"), ingress);
            return refuse(403, "owner_only", format!("only the server's owner turns the kernel checks on or off (an admin may read {CLI_NAME} agent isolation kernel status)"));
        }
        Who::NotAPerson => {
            audit(who, format!("refused {from}->{to}: not a person"), ingress);
            return not_a_person();
        }
    }
    if let Err(r) = owner_check(who, token, ingress) {
        audit(who, format!("refused {from}->{to}: owner check"), ingress);
        return r;
    }
    if mode == Mode::Off {
        // A helper that serves the checks must confirm the off; without
        // one (below protocol 23) nothing can be loaded, so the file alone.
        let disabled = match host.helper_ok() {
            Ok(()) => host.badge("disable").map(drop),
            Err(_) => Ok(()),
        };
        if let Err(e) = disabled {
            audit(who, format!("failed {from}->off: {e}"), ingress);
            return refuse(
                409,
                "confirm_required",
                format!("the root helper didn't confirm the unload ({e}); nothing changed. A root shell can always turn the checks off with: sudo /usr/local/libexec/k2-root-helper badge-unload"),
            );
        }
        if let Err(e) = kc::set_owner_on(false, &who.audit_user()) {
            audit(who, format!("failed {from}->off: {e}"), ingress);
            return refuse(500, "write_failed", e);
        }
        // The owner's off (the helper recorded it as `ownerOff`): no longer
        // the default's.
        mark_default(false);
        forget();
        audit(who, format!("{from}->off"), ingress);
        return answer(200, json!({ "ok": true, "on": false, "changed": from == "on", "row": row_now(None) }));
    }
    if let Err(why) = host.helper_ok() {
        audit(who, format!("refused {from}->on: {why}"), ingress);
        return refuse(409, "not_available", format!("not available on this server ({why})"));
    }
    let st = match host.badge("status") {
        Ok(v) => v,
        Err(e) => return refuse(503, "helper_failed", e),
    };
    if st["available"].as_bool() != Some(true) {
        audit(who, format!("refused {from}->on: not available"), ingress);
        return refuse(409, "not_available", "not available on this server");
    }
    if let Err(e) = kc::set_owner_on(true, &who.audit_user()) {
        audit(who, format!("failed {from}->on: {e}"), ingress);
        return refuse(500, "write_failed", e);
    }
    // The owner's on: the checks are the owner's now, not the default's.
    mark_default(false);
    let mut last = match host.badge("enable") {
        Ok(v) => v,
        Err(e) => {
            audit(who, format!("{from}->on (enable failed: {e})"), ingress);
            return answer(200, json!({ "ok": true, "on": true, "changed": from == "off", "helperError": e, "cost": COST_LINE, "row": row_now(None) }));
        }
    };
    if host.scopes_on() {
        match host.badge("load") {
            Ok(v) => last = v,
            Err(e) => log_debug!("[agents] WARN kernel checks: load: {e}"),
        }
    }
    remember(&last);
    audit(who, format!("{from}->on"), ingress);
    answer(200, json!({ "ok": true, "on": true, "changed": from == "off", "status": last, "cost": COST_LINE, "row": row_now(None) }))
}

fn status(host: &dyn Host, who: &Who) -> CliResponse {
    if *who == Who::NotAPerson {
        return refuse(403, "owner_only", "the kernel checks' status is for the server's owner or an admin");
    }
    let helper = host.helper_ok();
    let st = match &helper {
        Ok(()) => host.badge("status").ok(),
        Err(_) => None,
    };
    if let Some(v) = &st {
        remember(v);
    } else if helper.is_err() {
        forget();
    }
    // The helper's record when it answered; the file only when it can't
    // be asked.
    let (setting_on, setting_from) = match &st {
        Some(v) => (v["on"].as_bool() == Some(true), "helper"),
        None => (kc::owner_on(), "file"),
    };
    answer(
        200,
        json!({
            "ok": true,
            "setting": if setting_on { "on" } else { "off" },
            "settingFrom": setting_from,
            "onByDefault": setting_on && kc::default_record().on_by_default,
            "helper": helper.err(),
            "status": st,
            "cost": COST_LINE,
            // The live scopes, so the row counts the sessions that have them
            // (as the layout status row does).
            "row": row_now(host.layout().as_ref()),
        }),
    )
}

/// The TCP door's arm for [`ROUTE`] (`routes/dispatcher.rs`). `true`: the
/// dispatcher ends the connection (an over-cap body).
pub(crate) async fn serve_tcp(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    use tokio::io::AsyncReadExt;
    let body = if is_post {
        match crate::routes::http::read_post_body_capped(&mut *stream, buf, MAX_BODY).await {
            Ok(b) => b,
            Err(refused) => {
                let r = refuse(413, "body_too_large", "request bodies here are at most 4 KiB");
                crate::routes::http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
                return true;
            }
        }
    } else {
        let _ = stream.read(buf).await;
        Vec::new()
    };
    let caller = crate::sidecar_routes::caller_from_tcp(ROUTE, query, bearer, owner_token);
    let params = crate::routes::http::parse_params(path, query);
    let r = tokio::task::spawn_blocking(move || handle(caller, is_post, &body, &params, "cli"))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
    false
}

#[cfg(test)]
#[path = "agent_isolation_kernel_tests.rs"]
mod tests;
