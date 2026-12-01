//! `k2 agent isolation kernel` and the daemon's side of the kernel checks,
//! on stubs only: the root helper is a [`Stub`] (no root call), this
//! computer's owner check is the presence module's test seam (no prompt).

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::{json, Value};

use super::*;
use crate::vault_routes::presence::fake as seam;

/// The root helper, recorded.
struct Stub {
    helper: Result<(), String>,
    answers: HashMap<&'static str, Value>,
    /// A verb's error text, when it has no answer.
    errs: HashMap<&'static str, String>,
    calls: RefCell<Vec<String>>,
    scopes: bool,
}

fn st(available: bool, on: bool, loaded: bool) -> Value {
    json!({ "ok": true, "available": available, "on": on, "loaded": loaded, "enrolled": 0, "disagreements": 0, "inbound": 0, "pastEnd": 0, "at": 1_800_000_000u64, "testPassedAt": 1_800_000_000u64 })
}

impl Stub {
    fn new() -> Self {
        let mut answers = HashMap::new();
        answers.insert("status", st(true, false, false));
        answers.insert("enable", st(true, true, false));
        answers.insert("load", st(true, true, true));
        answers.insert("disable", st(true, false, false));
        answers.insert("check", st(true, true, true));
        let mut release = st(true, true, true);
        release["release"] = "dropped".into();
        answers.insert("release", release);
        Stub { helper: Ok(()), answers, errs: HashMap::new(), calls: RefCell::new(Vec::new()), scopes: true }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
    fn answer(&self, verb: &str) -> Result<Value, String> {
        if let Some(e) = self.errs.get(verb) {
            return Err(e.clone());
        }
        self.answers.get(verb).cloned().ok_or_else(|| format!("no answer for {verb}"))
    }
}

/// A helper error for a verb while the checks are off.
fn badge_off() -> String {
    "root helper agents: exit 1: badge_off: the kernel checks are off".to_string()
}

impl Host for Stub {
    fn helper_ok(&self) -> Result<(), String> {
        self.helper.clone()
    }
    fn badge(&self, verb: &str) -> Result<Value, String> {
        self.calls.borrow_mut().push(verb.to_string());
        self.answer(verb)
    }
    fn badge_args(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<Value, String> {
        assert!(stdin.is_none(), "no stdin for {args:?}");
        self.calls.borrow_mut().push(args.join(" "));
        self.answer(args.first().copied().unwrap_or(""))
    }
    fn scopes_on(&self) -> bool {
        self.scopes
    }
    fn layout(&self) -> Option<Value> {
        None
    }
}

/// The daemon's view of the checks is process-wide: one test at a time.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

struct Presence;

impl Presence {
    fn offers(method: Option<&'static str>, approve: bool) -> Self {
        seam::set(Some(seam::Fake { method, approve }));
        Presence
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        seam::set(None);
    }
}

fn post(host: &Stub, caller: Caller, body: Value) -> (u16, Value) {
    let r = handle_with(host, caller, true, body.to_string().as_bytes(), &HashMap::new(), "test");
    parse_answer(&r)
}

fn parse_answer(r: &CliResponse) -> (u16, Value) {
    let code: u16 = r.status.split(' ').next().and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("status line {}", r.status));
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body));
    (code, v)
}

fn code_of(v: &Value) -> &str {
    v.pointer("/error/code").and_then(Value::as_str).unwrap_or_else(|| panic!("no error code: {v}"))
}

fn audit_outcomes() -> Vec<String> {
    k2_core::auth_audit::read_all()
        .expect("the audit log")
        .into_iter()
        .filter(|l| l["event"] == AUDIT_EVENT)
        .map(|l| l["outcome"].as_str().expect("outcome").to_string())
        .collect()
}

fn login(name: &str, role: k2_core::connect_users::Role) -> Caller {
    k2_core::connect_users::add_user(name, "a password 12345").expect("add the login");
    k2_core::connect_users::set_role(name, role).expect("its role");
    Caller::Login { username: name.to_string() }
}

/// T-S5: on with this computer's check: enable, then load (scopes placed);
/// the setting kept; the cost said; audited.
#[test]
fn the_owner_turns_the_checks_on_with_this_computers_check() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    let host = Stub::new();
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(host.calls(), ["status", "enable", "load"]);
    assert!(kc::owner_on());
    assert_eq!(v["cost"], COST_LINE);
    assert_eq!(v["changed"], true);
    assert!(kc::asking(), "loaded and on: new fenced sessions are asked for");
    assert_eq!(
        seam::last_prompt().as_deref(),
        Some(format!("{}: turn the experimental kernel checks for agent sessions on or off on this server", k2_core::brand::PRODUCT_NAME).as_str())
    );
    assert!(audit_outcomes().iter().any(|o| o == "off->on"), "{:?}", audit_outcomes());
    forget();
}

/// T-S5: off needs the same check (its own action and binding); a token
/// minted for the layout is never taken; without the check nothing runs.
#[test]
fn on_and_off_both_need_the_check_and_a_layout_token_is_refused() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    kc::set_owner_on(true, "test").unwrap();
    for mode in ["on", "off"] {
        let _p = Presence::offers(None, false);
        let host = Stub::new();
        let (s, v) = post(&host, Caller::Owner, json!({ "mode": mode }));
        assert_eq!((s, code_of(&v)), (403, presence::CODE), "{mode}: {v}");
        assert_eq!((v["confirm"]["action"].as_str(), v["confirm"]["secretId"].as_str()), (Some(presence::KERNEL_CHECKS), Some(presence::KERNEL_CHECKS_BINDING)), "{v}");
        assert!(host.calls().is_empty(), "{mode}: nothing ran without the check");
        // A token that no kernel-checks check minted (a layout one, or junk).
        let (s, v) = post(&host, Caller::Owner, json!({ "mode": mode, "confirmToken": "layout-token" }));
        assert!(matches!((s, code_of(&v)), (403, presence::CODE) | (503, "vault_not_open")), "{s} {v}");
        assert!(host.calls().is_empty());
        // A declined prompt.
        let _q = Presence::offers(Some(presence::LOCAL_AUTH), false);
        let (s, v) = post(&host, Caller::Owner, json!({ "mode": mode }));
        assert_eq!((s, code_of(&v)), (403, "confirm_failed"), "{v}");
        assert!(host.calls().is_empty());
    }
    assert!(kc::owner_on(), "the setting is unchanged");
    assert_ne!(presence::KERNEL_CHECKS, presence::ISOLATION_LAYOUT);
    assert_ne!(presence::KERNEL_CHECKS_BINDING, presence::ISOLATION_LAYOUT_BINDING);
    assert!(audit_outcomes().iter().all(|o| o.starts_with("refused")), "{:?}", audit_outcomes());
}

/// T-S5: off with the check: disable first, then the setting off; audited.
#[test]
fn the_owner_turns_the_checks_off_with_the_check() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    kc::set_owner_on(true, "test").unwrap();
    let host = Stub::new();
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(host.calls(), ["disable"]);
    assert!(!kc::owner_on());
    assert!(!kc::asking());
    assert!(audit_outcomes().iter().any(|o| o == "on->off"));
}

/// T-S5: an Admin is refused both ways; a passport or a shell tab is
/// refused every mode; GET with on/off is 405.
#[test]
fn admins_and_passports_are_refused_and_get_is_status_only() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    let host = Stub::new();
    let admin = login("ana", k2_core::connect_users::Role::Admin);
    for mode in ["on", "off"] {
        let (s, v) = post(&host, admin.clone(), json!({ "mode": mode }));
        assert_eq!((s, code_of(&v)), (403, "owner_only"), "{mode}: {v}");
    }
    let (s, _) = post(&host, admin, json!({ "mode": "status" }));
    assert_eq!(s, 200, "an admin may read status");
    for caller in [Caller::WrongCredential, Caller::Shell { project_id: "3f1c2d4e-0000-4000-8000-00000000abcd".into() }] {
        for mode in ["on", "off", "status"] {
            let (s, v) = post(&host, caller.clone(), json!({ "mode": mode }));
            assert_eq!((s, code_of(&v)), (403, "owner_only"), "{caller:?} {mode}: {v}");
        }
    }
    assert!(!host.calls().iter().any(|c| c == "enable" || c == "disable" || c == "load"), "{:?}", host.calls());
    for mode in ["on", "off"] {
        let mut q = HashMap::new();
        q.insert("mode".to_string(), mode.to_string());
        let r = handle_with(&host, Caller::Owner, false, b"", &q, "test");
        assert_eq!(r.status, "405 Method Not Allowed", "{}", r.body);
    }
    let r = handle_with(&host, Caller::Owner, false, b"", &HashMap::new(), "test");
    assert_eq!(r.status, "200 OK");
    let outcomes = audit_outcomes();
    assert_eq!(outcomes.iter().filter(|o| o.ends_with(": admin")).count(), 2, "{outcomes:?}");
    assert!(outcomes.iter().any(|o| o.ends_with(": not a person")));
    assert!(!kc::owner_on());
}

/// T-S13 (the route's part): without the marker the helper answers
/// available=false: "not available on this server", the setting unchanged;
/// a helper below 23 the same, before any badge verb.
#[test]
fn without_the_marker_or_a_23_helper_it_is_not_available() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    let mut host = Stub::new();
    host.answers.insert("status", st(false, false, false));
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!((s, code_of(&v)), (409, "not_available"), "{v}");
    assert!(v.pointer("/error/hint").and_then(Value::as_str).unwrap().contains("not available on this server"));
    assert_eq!(host.calls(), ["status"]);
    assert!(!kc::owner_on());
    let mut host = Stub::new();
    host.helper = Err("the root helper here is below protocol 23".into());
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!((s, code_of(&v)), (409, "not_available"), "{v}");
    assert!(host.calls().is_empty());
}

/// The generic settings route can't write the setting.
#[test]
fn the_settings_route_cannot_write_the_kernel_checks_setting() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    for body in [json!({ "kernelChecks": "on" }), json!({ "agentKernelChecks": true }), json!({ "kernel_checks": "on" })] {
        let _ = crate::settings_routes::handle_settings_update(body.to_string().as_bytes(), crate::settings_routes::SettingsActor::Owner);
        assert!(!kc::owner_on(), "{body}");
        assert!(!k2_core::paths::k2_home().join(kc::CHOICE_FILE).exists(), "{body}");
    }
}

// ── helper gating, boot, the tick ──────────────────────────────────────

fn helper_at(protocol: u32, flag: Option<bool>) -> crate::root_helper::RootHelperState {
    let mut s = crate::root_helper::RootHelperState::missing();
    s.kind = crate::root_helper::Kind::Root;
    s.protocol = protocol;
    let mut ns = json!({ "agentscope": true, "agentttys": true });
    if let Some(b) = flag {
        ns["agentbadge"] = b.into();
    }
    s.version_json = Some(json!({ "protocol": protocol, "namespaces": ns }));
    s
}

/// The checks need protocol 23 AND its flag, never the number alone.
#[test]
fn the_helper_must_be_23_with_its_flag() {
    let _serial = serial();
    assert_eq!(helper_why(&helper_at(23, Some(true))), None);
    assert!(helper_why(&helper_at(23, None)).is_some(), "the number alone");
    assert!(helper_why(&helper_at(23, Some(false))).is_some());
    assert!(helper_why(&helper_at(22, Some(true))).is_some(), "a 22 helper");
}

/// T-S14 (F4): boot follows the root helper's record, never the setting
/// file. The helper on and not loaded: load before the first placement,
/// whatever the file says (then every running session's hook socket is
/// listed again, T-K11's boot half). The helper off: nothing is enabled or
/// disabled, whatever the file says; a file that says on is one WARN line.
#[test]
fn boot_follows_the_root_helper_not_the_setting_file() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    forget();
    let mut host = Stub::new();
    host.answers.insert("status", st(true, true, false));
    boot_with(&host, false, &[], &|_, _| Ok(()));
    assert_eq!(host.calls(), ["status", "load"], "the helper's record is on");
    assert!(kc::asking());

    let mut host = Stub::new();
    host.answers.insert("status", st(true, true, true));
    boot_with(&host, false, &[], &|_, _| Ok(()));
    assert_eq!(host.calls(), ["status"], "loaded already: nothing to do");
    assert!(kc::asking());

    for file_on in [true, false] {
        let host = Stub::new();
        boot_with(&host, file_on, &[], &|_, _| Ok(()));
        assert_eq!(host.calls(), ["status"], "file_on={file_on}: the helper's record is off");
        assert!(!kc::asking());
    }
    assert_eq!(
        boot_off_line(true).as_deref(),
        Some(format!("[agents] WARN kernel checks: the setting file says on but the root helper's record is off; nothing was turned on (the owner turns them on with {CLI_NAME} agent isolation kernel on)").as_str())
    );
    assert_eq!(boot_off_line(false), None);
    forget();
}

/// T-S6: a 22 helper with the setting on: no badge verb at boot or on the
/// tick, and the row says why.
#[test]
fn a_22_helper_gets_no_badge_verb_and_the_row_says_why() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    let mut host = Stub::new();
    host.helper = Err("the root helper here is below protocol 23".into());
    boot_with(&host, true, &[], &|_, _| Ok(()));
    assert_eq!(tick_with(&host), None);
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    let r = row(&Facts { setting_on: true, helper_why: host.helper.clone().err(), terminals: "device", socket: "enforce", ..Facts::default() });
    assert_eq!(r["state"], "not_in_use");
    assert_eq!(r["message"], "Kernel checks (experimental): on, not in use: the root helper here is below protocol 23.");
}

/// T-K13 (the daemon's half): a grown disagreement count is one line with
/// numbers only; the checks stay on (no verb but check).
#[test]
fn a_disagreement_is_one_log_line_and_never_turns_anything_off() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    forget();
    let mut host = Stub::new();
    assert_eq!(tick_with(&host), None);
    let mut grown = st(true, true, true);
    grown["disagreements"] = 3.into();
    host.answers.insert("check", grown);
    let line = tick_with(&host).expect("a line");
    assert_eq!(line, "[agents] kernel checks: 3 new disagreement(s) since the last check (3 counted since the load)");
    assert!(!line.contains('/'), "no paths");
    assert_eq!(tick_with(&host), None, "no growth, no line");
    assert!(host.calls().iter().all(|c| c == "check"), "{:?}", host.calls());
    assert!(kc::asking(), "still asking");
    // The helper's record off (its badge_off answer): the daemon follows
    // it, loudly once; nothing but check is sent.
    let mut host = Stub::new();
    host.errs.insert("check", badge_off());
    assert_eq!(
        tick_with(&host).as_deref(),
        Some(format!("[agents] WARN kernel checks: unloaded: the root helper's record is off; new sessions start without them ({CLI_NAME} agent isolation kernel status)").as_str())
    );
    assert!(!kc::asking());
    assert_eq!(tick_with(&host), None, "already off: no line");
    assert_eq!(host.calls(), ["check"], "already off: no root call on the next tick");
    forget();
}

/// F4: the tick follows the root helper's answer, never the setting file:
/// a file that says on doesn't keep the checks in use when the helper says
/// off, and a file that says off doesn't stop them when it says loaded.
#[test]
fn the_tick_follows_the_helper_not_the_setting_file() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    forget();
    kc::set_owner_on(true, "test").unwrap();
    let mut host = Stub::new();
    host.errs.insert("check", badge_off());
    tick_with(&host);
    assert!(!kc::asking(), "the file on, the helper off: off");
    host.errs.clear();
    host.answers.insert("check", st(true, true, false));
    tick_with(&host);
    assert!(!kc::asking(), "the file on, the helper on and not loaded: not asking");

    // The helper said off: the tick asks nothing until an answer says on.
    host.answers.insert("check", st(true, true, true));
    host.errs.insert("check", badge_off());
    forget();
    tick_with(&host);
    let n = host.calls().len();
    tick_with(&host);
    assert_eq!(host.calls().len(), n, "off: no root call on the next tick");
    host.errs.clear();

    kc::set_owner_on(false, "test").unwrap();
    forget();
    let host = Stub::new();
    tick_with(&host);
    assert!(kc::asking(), "the file off, the helper loaded: in use");
    assert_eq!(host.calls(), ["check"], "the tick never enables or disables");
    forget();
}

/// F2: an unload the daemon hears of (any verb's answer) is one WARN line
/// with the reason's words, no paths; staying unloaded is no line.
#[test]
fn an_unload_is_one_warn_line() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    forget();
    let mut host = Stub::new();
    assert_eq!(tick_with(&host), None);
    let mut full = st(true, true, false);
    full["reason"] = "map_full".into();
    host.answers.insert("check", full);
    assert_eq!(
        tick_with(&host).as_deref(),
        Some(format!("[agents] WARN kernel checks: unloaded: a map is full; new sessions start without them ({CLI_NAME} agent isolation kernel status)").as_str())
    );
    assert!(!kc::asking());
    assert_eq!(tick_with(&host), None, "still unloaded: no second line");
    assert_eq!(unload_line(false, false, "x"), None);
    assert_eq!(unload_line(true, true, "x"), None);
    // A reason whose text names a path is given by its key.
    assert_eq!(why_of(Some("marker_dir_not_root_only")), "marker_dir_not_root_only");
    assert_eq!(why_of(None), "no reason given");
    forget();
}

/// Tests: a session end's release goes to this stub while it lives.
struct ReleaseTo;

impl ReleaseTo {
    fn stub(host: std::rc::Rc<Stub>) -> Self {
        let host: std::rc::Rc<dyn Host> = host;
        RELEASE_HOST.with(|t| *t.borrow_mut() = Some(host));
        ReleaseTo
    }
}

impl Drop for ReleaseTo {
    fn drop(&mut self) {
        RELEASE_HOST.with(|t| *t.borrow_mut() = None);
    }
}

/// F2: a session's end (its passport revoked) and a job run's end send
/// `release` with the session's agent and id while the checks are in use;
/// nothing while they aren't.
#[test]
fn a_session_end_releases_its_listed_sockets() {
    use crate::session_token::{self as tok, CredMode, HookPrincipal, Provider};
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    forget();
    let host = std::rc::Rc::new(Stub::new());
    let _to = ReleaseTo::stub(host.clone());
    let principal = || HookPrincipal { workspace_uuid: "ws-a".into(), agent_address: "a".into() };
    kc::set_asking(true);

    let id = k2_core::session::SessionId::new();
    tok::mint_session_token(&id, "p", principal(), CredMode::ApiKey, Provider::Anthropic);
    assert!(tok::bind_agent_cgroup(&id, "ws-a", true, true));
    tok::revoke_session(&id);
    assert_eq!(host.calls(), [format!("release ws-a {id}")]);
    tok::revoke_session(&id);
    assert_eq!(host.calls().len(), 1, "a second teardown path sends nothing");

    let run = format!("job-{}", k2_core::session::SessionId::new());
    tok::mint_job_passport(&run, "ws-j", "nightly");
    assert!(tok::bind_agent_cgroup_sid(&run, "ws-j", true, true));
    tok::revoke_job_passport(&run);
    assert_eq!(host.calls().last(), Some(&format!("release ws-j {run}")));
    assert!(kc::asking(), "the release answer said loaded");

    // Not in use: a session's end sends nothing.
    kc::set_asking(false);
    let quiet = k2_core::session::SessionId::new();
    tok::mint_session_token(&quiet, "p", principal(), CredMode::ApiKey, Provider::Anthropic);
    assert!(tok::bind_agent_cgroup(&quiet, "ws-a", true, true));
    tok::revoke_session(&quiet);
    assert_eq!(host.calls().len(), 2, "{:?}", host.calls());
    forget();
}

/// F4: with a helper that serves the checks, off needs its disable: a
/// failed one changes nothing (409, the file still on, audited as failed),
/// and the tick keeps following the helper. With no protocol-23 helper
/// (nothing can be loaded) off is the file alone.
#[test]
fn a_failed_disable_changes_nothing_and_the_tick_follows_the_helper() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    forget();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    kc::set_owner_on(true, "test").unwrap();
    let mut host = Stub::new();
    host.answers.remove("disable");
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!((s, code_of(&v)), (409, "confirm_required"), "{v}");
    assert!(v.pointer("/error/hint").and_then(Value::as_str).is_some_and(|h| h.contains("nothing changed") && h.contains("sudo k2-root-helper badge-unload")), "{v}");
    assert!(kc::owner_on(), "the file is unchanged");
    assert!(audit_outcomes().iter().any(|o| o.starts_with("failed on->off")), "{:?}", audit_outcomes());
    assert_eq!(tick_with(&host), None);
    assert!(kc::asking(), "the helper still says loaded");
    assert_eq!(host.calls(), ["disable", "check"]);

    let mut host = Stub::new();
    host.helper = Err("the root helper here is below protocol 23".into());
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!(s, 200, "{v}");
    assert!(!kc::owner_on());
    assert!(host.calls().is_empty());
    forget();
}

// ── the row ─────────────────────────────────────────────────────────────

fn status_of(v: Value) -> Option<Status> {
    serde_json::from_value(v).ok()
}

/// T-S7: each state's text names exactly the state.
#[test]
fn the_row_names_exactly_the_state() {
    let _serial = serial();
    let off = row(&Facts::default());
    assert_eq!((off["state"].as_str(), off["message"].as_str()), (Some("off"), Some("Kernel checks (experimental): off.")));

    let na = row(&Facts { setting_on: true, status: status_of(st(false, true, false)), ..Facts::default() });
    assert_eq!(na["message"], "Kernel checks (experimental): not available on this server.");

    let mut failed = st(true, true, false);
    failed["reason"] = "recursion_miss".into();
    for (terminals, socket) in [("device", "enforce"), ("shared", "record"), ("device", "off"), ("shared", "unsupported")] {
        let r = row(&Facts { setting_on: true, status: status_of(failed.clone()), terminals, socket, ..Facts::default() });
        assert_eq!(r["state"], "not_in_use");
        assert_eq!(r["message"], "Kernel checks (experimental): on, not in use: a program was skipped by the kernel's recursion guard at 2027-01-15T08:00:00Z.");
        assert_eq!(r["lines"][0], format!("now: the terminal rule {terminals}; the Unix-socket rule {socket}"));
    }

    // Kernel lockdown (confidentiality) is a named state: why, and what
    // enforces now.
    let mut locked = st(true, true, false);
    locked["reason"] = "lockdown".into();
    let r = row(&Facts { setting_on: true, status: status_of(locked), terminals: "device", socket: "enforce", ..Facts::default() });
    assert_eq!(r["state"], "not_in_use");
    assert_eq!(r["message"], "Kernel checks (experimental): on, not in use: kernel lockdown refuses tracing programs at 2027-01-15T08:00:00Z.");
    assert_eq!(r["lines"][0], "now: the terminal rule device; the Unix-socket rule enforce");

    let mut busy = st(true, true, true);
    busy["disagreements"] = 2.into();
    busy["inbound"] = 5.into();
    let mut without = BTreeMap::new();
    without.insert("no terminal".to_string(), 1);
    let r = row(&Facts { setting_on: true, status: status_of(busy), terminals: "device", socket: "enforce", with: 4, without, ..Facts::default() });
    assert_eq!(r["state"], "in_use");
    assert_eq!(r["message"], "Kernel checks (experimental): on; adds checks.");
    let lines: Vec<&str> = r["lines"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    assert_eq!(
        lines,
        [
            "4 fenced session(s) have them; the terminal device rule and the Unix-socket block also enforce for each",
            "1 fenced session(s) run without them (1: no terminal)",
            "load-time test passed at 2027-01-15T08:00:00Z",
            "disagreements: 2",
            "connects into fenced sessions from outside their agent: 5 counted",
            COST_LINE,
        ]
    );
    // The helper's own count of enrolments whose session rows passed
    // (`sessionChecksPassed`), when it says.
    let r = row(&Facts { setting_on: true, status: status_of(st(true, true, true)), terminals: "device", socket: "enforce", session_checks: Some(7), ..Facts::default() });
    assert_eq!(r["lines"][2], "load-time test passed at 2027-01-15T08:00:00Z; own terminal and session-start checks: 7 passed");
}

/// The per-session count comes from the helper's own answer, never from
/// the session.
#[test]
fn the_session_check_count_is_the_helpers() {
    let _serial = serial();
    let _home = crate::test_support::TempHome::new();
    let mut host = Stub::new();
    let mut v = st(true, true, true);
    v["sessionChecksPassed"] = 4.into();
    host.answers.insert("check", v);
    tick_with(&host);
    assert_eq!(heard().1, Some(4));
    host.answers.insert("check", st(true, true, true));
    tick_with(&host);
    assert_eq!(heard().1, None, "a helper that doesn't say: no number shown");
    forget();
}

/// The counts: live fenced scopes with the checks, with an answer that
/// said off, and never asked.
#[test]
fn sessions_without_the_checks_are_counted_with_why() {
    let _serial = serial();
    kc::forget_all();
    kc::note_placement("ws-a", "1111111111111111", &json!({ "badge": "added" }));
    kc::note_placement("ws-a", "2222222222222222", &json!({ "badge": "off: no terminal" }));
    let live = vec!["ws-a:1111111111111111".to_string(), "ws-a:2222222222222222".to_string(), "ws-b:3333333333333333".to_string()];
    let (with, why) = counts(&live);
    assert_eq!(with, 1);
    assert_eq!(why.get("no terminal"), Some(&1));
    assert_eq!(why.values().sum::<usize>(), 2, "{why:?}");
    kc::forget_all();
}

/// T-S9: the checks are added beside the device rule and the block; no
/// code turns either of them off for the checks.
#[test]
fn nothing_skips_the_device_rule_or_the_block_for_the_checks() {
    let _serial = serial();
    for (name, text) in [
        ("agent_cgroup.rs", include_str!("../../k2-core/src/agent_cgroup.rs")),
        ("agent_sockblock.rs", include_str!("../../k2-core/src/agent_sockblock.rs")),
        ("agent_terminals.rs", include_str!("../../k2-core/src/agent_terminals.rs")),
        ("agent_isolation.rs", include_str!("agent_isolation.rs")),
    ] {
        assert!(!text.contains("agent_kernel_checks"), "{name} reads the kernel checks");
    }
    let pty = include_str!("../../k2-core/src/terminal/daemon_pty.rs");
    let at = pty.find("agent_kernel_checks::wants_badge_now").expect("the flag is set in the spawn");
    let devices = pty[at..].find("p.devices = true;").expect("the device rule is still asked for");
    assert!(devices < 400, "the device rule is asked for right beside the flag, whatever the checks say");
}

/// M8 / T-K11 (the daemon's wiring): every place the daemon binds or
/// rebinds a session's hook socket lists it for the checks, and the daemon's
/// own bind lists it before `listen()`.
#[test]
fn every_hook_socket_bind_lists_it_for_the_checks() {
    let _serial = serial();
    let cell = include_str!("cell_uds.rs");
    let own = cell.find("let fd = bound_socket(&path)?;").expect("the daemon binds without listening");
    let allow = cell[own..].find("allow_session_hook(").expect("then lists it");
    let listen = cell[own..].find("listen_on(fd)").expect("then listens");
    assert!(allow < listen, "listed before listen()");
    let held = cell.find("owner.hold_unix_listener(").expect("the ptyd hold");
    let held_tail = &cell[held..];
    let ok_arm = held_tail.find("Ok(listener) =>").expect("the hold's answer");
    assert!(held_tail[ok_arm..].find("allow_session_hook(&sid)").is_some_and(|n| n < 300), "the held listener is listed");
    let job = include_str!("agent_isolation.rs");
    let bind = job.find("UnixListener::bind(&sock)").expect("the job's socket");
    assert!(job[bind..].find("allow_hook_for(ws, run_sid)").is_some_and(|n| n < 600), "a job's socket is listed");
}

/// The cost line carries the measured per-call figures (round 4, 6.8).
#[test]
fn the_cost_line_says_the_measured_cost() {
    let _serial = serial();
    assert_eq!(
        COST_LINE,
        "Every process on this server runs a short kernel check on each Unix connect, datagram send and terminal creation while this is on (about +0.07 µs per stream connect and +0.24 µs per datagram send, measured on 6.8)."
    );
}

/// A daemon restart forgets its placement answers; the helper's record
/// still counts the enrolled scopes, so they read as "have them".
#[test]
fn after_a_restart_the_helpers_count_says_who_has_them() {
    use std::collections::BTreeMap;
    let not_asked = "started before the checks loaded, or not in the device mode with the block enforcing";
    let mut without = BTreeMap::new();
    without.insert(not_asked.to_string(), 3);
    let (with, without) = crate::agent_isolation_kernel::with_helper_count(0, without, 3, 1);
    assert_eq!(with, 1);
    assert_eq!(without.get(not_asked), Some(&2));
    // Never more than the live sessions, and other reasons stay as they are.
    let mut w2 = BTreeMap::new();
    w2.insert("no terminal".to_string(), 1);
    w2.insert(not_asked.to_string(), 1);
    let (with, w2) = crate::agent_isolation_kernel::with_helper_count(1, w2, 3, 9);
    assert_eq!(with, 2);
    assert_eq!(w2.get("no terminal"), Some(&1));
    assert!(w2.get(not_asked).is_none());
}
