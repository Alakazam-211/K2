//! `k2 agent isolation layout`: on stubs only. The root helper is a
//! [`Stub`] (no root call), this box's scope placement is never touched (the
//! stub records the start and the stop), and this computer's owner check is
//! the presence module's test seam (no prompt).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use serde_json::{json, Value};

use super::*;
use crate::vault_routes::presence::fake as seam;

const WS_F: &str = "3f1c2d4e-0000-4000-8000-00000000abcd";
const WS_O: &str = "9a8b7c6d-0000-4000-8000-0000000000ef";

/// The root helper and the placement, recorded.
struct Stub {
    helper: Result<(), String>,
    answers: HashMap<&'static str, Result<Value, String>>,
    calls: RefCell<Vec<String>>,
    placing: Cell<bool>,
    started: RefCell<Option<Value>>,
    stopped: Cell<bool>,
    sessions: Cell<usize>,
    /// The agents table's calls (`apply`, `status`), apart from `calls`.
    nft: RefCell<Vec<&'static str>>,
}

impl Stub {
    fn new(answers: &[(&'static str, Value)]) -> Self {
        Stub {
            helper: Ok(()),
            answers: answers.iter().map(|(k, v)| (*k, Ok(v.clone()))).collect(),
            calls: RefCell::new(Vec::new()),
            placing: Cell::new(false),
            started: RefCell::new(None),
            stopped: Cell::new(false),
            sessions: Cell::new(0),
            nft: RefCell::new(Vec::new()),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl Host for Stub {
    fn helper_ok(&self) -> Result<(), String> {
        self.helper.clone()
    }
    fn agents(&self, verb: &str) -> Result<Value, String> {
        self.calls.borrow_mut().push(verb.to_string());
        self.answers.get(verb).cloned().unwrap_or_else(|| panic!("the stub has no answer for agents {verb}"))
    }
    fn start_placing(&self, layout: &Value) {
        assert!(self.started.borrow().is_none(), "placement started twice");
        *self.started.borrow_mut() = Some(layout.clone());
        self.placing.set(true);
    }
    fn stop_placing(&self) {
        self.stopped.set(true);
        self.placing.set(false);
    }
    fn placing(&self) -> bool {
        self.placing.get()
    }
    fn running_sessions(&self) -> usize {
        self.sessions.get()
    }
    fn nft_apply(&self) -> Value {
        assert!(self.placing.get(), "the agents table is applied only after the placer is on");
        self.nft.borrow_mut().push("apply");
        json!({ "state": "logging", "applied": true })
    }
    fn nft_remove(&self) -> Value {
        assert!(!self.placing.get(), "the agents table is removed only after the placer is off");
        self.nft.borrow_mut().push("remove");
        json!({ "state": "off", "removed": true })
    }
    fn nft_status(&self) -> Value {
        self.nft.borrow_mut().push("status");
        json!({ "state": "stale", "why": ["k2agents.slice/k2agents-open.slice was re-made since the table loaded"] })
    }
    fn terminals(&self, layout: Option<&Value>) -> Value {
        crate::agent_isolation::terminals_status(&crate::agent_isolation::TerminalsFacts {
            device: self.placing.get(),
            unruled: crate::agent_isolation::unruled_fenced(layout),
            landlock_abi: Some(6),
            ..Default::default()
        })
    }
}

/// This computer's owner check for the test thread, cleared on drop.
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

fn ready_layout(scopes: Value, survivors: Value) -> Value {
    json!({
        "ok": true,
        "ready": true,
        "p1": "refused",
        "pidMax": 4194304,
        "slices": { "k2agents.slice": { "present": true }, "k2agents-open.slice": { "present": true }, "k2agents-fenced.slice": { "present": true } },
        "anchors": { "k2agents-anchor.service": { "active": true, "state": "active" } },
        "scopes": scopes,
        "survivors": survivors,
        "busPolicy": "active",
        "delegateDropin": "present",
        "delegation": "off",
        "unit": { "name": "k2-daemon.service", "delegate": false },
        "boxKind": "server",
        "openAgents": "open agents are not fenced; only fenced sessions are held",
    })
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

/// The owner with this computer's check: `agents setup`, then `agents
/// layout` (ready), the setting on, and placement started with that layout;
/// running sessions are listed, not adopted.
#[test]
fn the_owner_turns_scopes_on_with_this_computers_check() {
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    let layout = ready_layout(json!([]), json!([{ "ws": WS_O, "cgroup": "/u/agents/a-x", "pids": 2, "owner": 0, "adoptable": true }]));
    let host = Stub::new(&[("setup", json!({ "ok": true, "changed": true })), ("layout", layout.clone())]);
    assert_eq!(agent_scope::owner_choice(), OwnerChoice::NotSet);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(host.calls(), ["setup", "layout"], "setup first, then the report");
    assert_eq!(host.started.borrow().as_ref(), Some(&layout), "placement started with the ready layout");
    assert!(host.placing.get());
    assert_eq!(agent_scope::owner_choice(), OwnerChoice::On, "the owner's setting is kept");
    assert_eq!((v["changed"].as_bool(), v["placing"].as_bool(), v["agentsInOldLayout"].as_u64()), (Some(true), Some(true), Some(1)), "{v}");
    assert!(v["appliesTo"].as_str().expect("appliesTo").contains("Running sessions keep their place"), "{v}");
    assert_eq!(
        seam::last_prompt().as_deref(),
        Some(format!("{}: turn on a root-owned scope for every agent session on this server", k2_core::brand::PRODUCT_NAME).as_str()),
        "this computer's prompt names the step"
    );
    assert!(audit_outcomes().iter().any(|o| o.starts_with("ok on")), "{:?}", audit_outcomes());
    // Again: already on, nothing asked or run.
    seam::set(Some(seam::Fake { method: Some(presence::LOCAL_AUTH), approve: false }));
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!((s, v["changed"].as_bool()), (200, Some(false)), "{v}");
    assert_eq!(host.calls(), ["setup", "layout"]);
}

/// The owner without the check: refused with the confirm the CLI asks for,
/// and nothing ran. A declined prompt is refused too. A layout that isn't
/// ready after setup is refused with the reason, and nothing is turned on.
#[test]
fn turning_on_needs_the_check_and_a_ready_layout() {
    let _home = crate::test_support::TempHome::new();
    let layout = ready_layout(json!([]), json!([]));
    {
        // No prompt here (a Linux server): the token is required.
        let _p = Presence::offers(None, false);
        let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", layout.clone())]);
        let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
        assert_eq!((s, code_of(&v)), (403, presence::CODE), "{v}");
        assert_eq!((v["confirm"]["action"].as_str(), v["confirm"]["secretId"].as_str()), (Some(presence::ISOLATION_LAYOUT), Some(presence::ISOLATION_LAYOUT_BINDING)), "{v}");
        assert!(v.pointer("/error/hint").and_then(Value::as_str).expect("hint").contains("k2 agent isolation layout on"), "{v}");
        assert!(host.calls().is_empty(), "no setup without the owner check");
        assert!(host.started.borrow().is_none());
        // A token that no check minted: refused (by the vault's confirm
        // store, or because this test process has no vault open).
        let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on", "confirmToken": "not-a-token" }));
        assert!(matches!((s, code_of(&v)), (403, presence::CODE) | (503, "vault_not_open")), "{s} {v}");
        assert!(host.calls().is_empty());
    }
    {
        let _p = Presence::offers(Some(presence::LOCAL_AUTH), false);
        let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", layout.clone())]);
        let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
        assert_eq!((s, code_of(&v)), (403, "confirm_failed"), "{v}");
        assert!(host.calls().is_empty());
    }
    {
        let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
        let mut bad = layout.clone();
        bad["p1"] = json!("ALLOWED");
        let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", bad)]);
        let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
        assert_eq!((s, code_of(&v)), (409, "layout_not_ready"), "{v}");
        assert!(v.pointer("/error/hint").and_then(Value::as_str).expect("hint").contains("was not refused"), "{v}");
        assert_eq!(host.calls(), ["setup", "layout"]);
        assert!(host.started.borrow().is_none(), "nothing places scopes");
        assert_eq!(agent_scope::owner_choice(), OwnerChoice::NotSet, "the setting isn't kept");
    }
    {
        // An old helper: refused before any prompt.
        let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
        let mut host = Stub::new(&[]);
        host.helper = Err("the root helper is protocol 18; scopes need 19".into());
        let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
        assert_eq!((s, code_of(&v)), (409, "helper_needed"), "{v}");
        assert!(host.calls().is_empty());
    }
    assert!(audit_outcomes().iter().all(|o| o.starts_with("refused on")), "every refusal is audited: {:?}", audit_outcomes());
    assert_eq!(audit_outcomes().len(), 5, "{:?}", audit_outcomes());
}

/// An agent's passport (TCP answers a passport on this route as
/// `WrongCredential`), and a shell tab's: 403 `owner_only`, and the walls
/// map ends an `on` refusal with the `agent.isolation-layout` card's line
/// (`off` and `status` aren't requestable).
#[test]
fn a_passport_is_refused_and_taught_the_card_for_on() {
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", ready_layout(json!([]), json!([])))]);
    for caller in [Caller::WrongCredential, Caller::Shell { project_id: WS_O.into() }] {
        for mode in ["on", "off", "status"] {
            let (s, v) = post(&host, caller.clone(), json!({ "mode": mode }));
            assert_eq!((s, code_of(&v)), (403, "owner_only"), "{caller:?} {mode}: {v}");
        }
    }
    assert!(host.calls().is_empty() && host.started.borrow().is_none() && !host.stopped.get());
    assert_eq!(agent_scope::owner_choice(), OwnerChoice::NotSet);
    assert!(seam::last_prompt().is_none(), "no prompt for a passport");

    let params = HashMap::new();
    let teach = |mode: &str| -> Value {
        let body = json!({ "mode": mode });
        let (_, resp) = post(&host, Caller::WrongCredential, body.clone());
        let req = crate::permission::walls::Refused { status: 403, method: "POST", path: ROUTE, params: &params, body: Some(&body), response: &resp, workspace_id: WS_O };
        crate::permission::walls::permission_for(&req).expect("a 403 to a passport always says what to do")
    };
    let on = teach("on");
    assert_eq!(on["action"].as_str(), Some(crate::permission::actions::isolation_layout::ACTION), "{on}");
    let cmd = on["command"].as_str().expect("the Ask line");
    assert!(cmd.ends_with(&format!(" permission request {} --why \"<what you need it for>\"", crate::permission::actions::isolation_layout::ACTION)), "{cmd}");
    for mode in ["off", "status"] {
        let p = teach(mode);
        assert!(p.get("action").is_none() && p["requestable"] == json!(false), "{mode}: {p}");
    }
}

/// An admin login may read the status, never turn scopes on (it can't give
/// the owner check, so no prompt is shown) or off (that loosens).
#[test]
fn an_admin_reads_the_status_but_turns_nothing_on_or_off() {
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    let eve = login("eve", k2_core::connect_users::Role::Admin);
    let layout = ready_layout(json!([]), json!([]));
    let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", layout.clone()), ("teardown", json!({ "ok": true }))]);
    let (s, v) = post(&host, eve.clone(), json!({ "mode": "on" }));
    assert_eq!((s, code_of(&v)), (403, "owner_only"), "{v}");
    assert!(v.pointer("/error/hint").and_then(Value::as_str).expect("hint").contains("an admin login can't give"), "{v}");
    assert!(seam::last_prompt().is_none(), "no prompt for an admin");
    let (s, v) = post(&host, eve.clone(), json!({ "mode": "off" }));
    assert_eq!((s, code_of(&v)), (403, "owner_only"), "{v}");
    assert!(v.pointer("/error/hint").and_then(Value::as_str).expect("hint").contains("loosens"), "{v}");
    assert!(host.calls().is_empty() && host.started.borrow().is_none() && !host.stopped.get(), "{:?}", host.calls());
    assert_eq!(agent_scope::owner_choice(), OwnerChoice::NotSet);
    let (s, v) = post(&host, eve, json!({ "mode": "status" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["layout"], layout);
    assert_eq!(audit_outcomes(), ["refused on: admin", "refused off: admin"]);
    // A member login never gets here (the route's Admin floor); the handler
    // refuses one too.
    let mia = login("mia", k2_core::connect_users::Role::Member);
    let (s, v) = post(&host, mia, json!({ "mode": "status" }));
    assert_eq!((s, code_of(&v)), (403, "owner_only"), "{v}");
}

/// `off` while a fenced session runs in a scope: 409, listing it (agent and
/// scope); nothing changes.
#[test]
fn off_is_refused_while_a_fenced_scope_is_live() {
    let _home = crate::test_support::TempHome::new();
    agent_scope::set_owner_choice(true, "owner").expect("on");
    let scopes = json!([
        { "ws": WS_F, "id": "0123456789abcdef", "kind": "fenced", "pids": 3, "adopted": false },
        { "ws": WS_O, "id": "fedcba9876543210", "kind": "open", "pids": 1, "adopted": false },
    ]);
    let host = Stub::new(&[("layout", ready_layout(scopes, json!([]))), ("teardown", json!({ "ok": true }))]);
    host.placing.set(true);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!((s, code_of(&v)), (409, "fenced_scopes_live"), "{v}");
    let fenced = v.pointer("/error/fenced").and_then(Value::as_array).expect("the fenced list");
    assert_eq!(fenced.len(), 1, "only the fenced one: {v}");
    assert_eq!(fenced[0]["workspaceId"], WS_F);
    assert_eq!(fenced[0]["scope"], format!("k2-agent-{WS_F}:0123456789abcdef.scope"));
    assert!(!fenced[0]["agent"].as_str().expect("agent").is_empty());
    assert!(v.pointer("/error/hint").and_then(Value::as_str).expect("hint").contains(&format!("k2-agent-{WS_F}:0123456789abcdef.scope")), "{v}");
    assert_eq!(host.calls(), ["layout"], "no teardown");
    assert!(!host.stopped.get() && host.placing.get(), "placement unchanged");
    assert_eq!(agent_scope::owner_choice(), OwnerChoice::On, "the setting unchanged");
    assert_eq!(audit_outcomes(), ["refused off: 1 fenced scope(s) live"]);
}

/// `off` with no scope live: placement stops, the setting is off, and
/// `agents teardown` runs. With an unfenced scope live: no teardown; the
/// slices stay for the next start.
#[test]
fn off_stops_placing_and_tears_down_when_nothing_is_live() {
    let _home = crate::test_support::TempHome::new();
    agent_scope::set_owner_choice(true, "owner").expect("on");
    let host = Stub::new(&[("layout", ready_layout(json!([]), json!([]))), ("teardown", json!({ "ok": true, "stopped": 0, "removed": 6 }))]);
    host.placing.set(true);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(host.calls(), ["layout", "teardown"]);
    assert!(host.stopped.get() && !host.placing.get());
    assert_eq!(agent_scope::owner_choice(), OwnerChoice::Off);
    assert_eq!((v["setting"].as_str(), v["wasPlacing"].as_bool(), v["teardown"]["removed"].as_u64()), (Some("off"), Some(true), Some(6)), "{v}");

    agent_scope::set_owner_choice(true, "owner").expect("on again");
    let open = json!([{ "ws": WS_O, "id": "fedcba9876543210", "kind": "open", "pids": 1, "adopted": false }]);
    let host = Stub::new(&[("layout", ready_layout(open, json!([])))]);
    host.placing.set(true);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(host.calls(), ["layout"], "no teardown while a scope is live");
    assert!(host.stopped.get());
    assert!(v.get("teardown").is_none(), "{v}");
    assert!(v["message"].as_str().expect("message").contains("next daemon start"), "{v}");
    assert_eq!(agent_scope::owner_choice(), OwnerChoice::Off);
    assert_eq!(audit_outcomes(), ["ok off (scopes live: 0, teardown: yes)", "ok off (scopes live: 1, teardown: no)"]);
}

/// Status: the report's shape for the owner; a helper that can't report
/// gives `layoutError`; a GET is status, a GET naming on/off is 405, a bad
/// mode 400.
#[test]
fn status_reports_the_layout_and_the_setting() {
    let _home = crate::test_support::TempHome::new();
    let layout = ready_layout(json!([]), json!([]));
    let host = Stub::new(&[("layout", layout.clone())]);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "status" }));
    assert_eq!(s, 200, "{v}");
    for key in ["placing", "setting", "whyOff", "p1", "pidMax", "oldLayout", "layout", "layoutError"] {
        assert!(v.get(key).is_some(), "{key} missing: {v}");
    }
    assert_eq!((v["placing"].as_bool(), v["setting"].as_str()), (Some(false), Some("not set")), "{v}");
    assert_eq!(v["whyOff"], json!(crate::agent_isolation::why_off_not_turned_on()));
    assert!(v["whyOff"].as_str().expect("whyOff").contains("agent isolation layout on"), "{v}");
    assert_eq!((&v["layout"], &v["layoutError"]), (&layout, &Value::Null));

    agent_scope::set_owner_choice(false, "owner").expect("off");
    let mut host = Stub::new(&[]);
    host.helper = Err("no root helper on this box".into());
    let r = handle_with(&host, Caller::Owner, false, b"", &HashMap::new(), "test");
    let (s, v) = parse_answer(&r);
    assert_eq!(s, 200, "a GET is status: {v}");
    assert_eq!((v["layout"].clone(), v["layoutError"].as_str()), (Value::Null, Some("no root helper on this box")), "{v}");
    assert_eq!(v["whyOff"].as_str(), Some(crate::agent_isolation::WHY_OFF_BY_OWNER));
    assert!(host.calls().is_empty());

    for mode in ["on", "off"] {
        let q: HashMap<String, String> = [("mode".to_string(), mode.to_string())].into_iter().collect();
        let r = handle_with(&host, Caller::Owner, false, b"", &q, "test");
        assert_eq!(r.status, "405 Method Not Allowed", "{mode}: {}", r.body);
    }
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "maybe" }));
    assert_eq!((s, code_of(&v)), (400, "bad_request"), "{v}");
    let r = handle_with(&host, Caller::Owner, true, b"not json", &HashMap::new(), "test");
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    let r = handle_with(&host, Caller::Invalid, true, br#"{"mode":"status"}"#, &HashMap::new(), "test");
    assert_eq!(r.status, "401 Unauthorized", "{}", r.body);
    assert!(audit_outcomes().is_empty(), "status and bad requests change nothing: {:?}", audit_outcomes());
}

/// The pure parts of boot and of `on`: when teardown is due, and which
/// running agents are listed (not adopted) when scopes are turned on live.
#[test]
fn teardown_is_due_only_with_slices_and_no_live_scope() {
    use crate::agent_isolation::{running_in_old_layout, teardown_due};
    assert!(teardown_due(&ready_layout(json!([]), json!([]))));
    assert!(!teardown_due(&ready_layout(json!([{ "ws": WS_O, "id": "fedcba9876543210", "kind": "open" }]), json!([]))));
    let none = json!({ "slices": { "k2agents.slice": { "present": false } }, "anchors": { "k2agents-anchor.service": { "active": false } }, "scopes": [] });
    assert!(!teardown_due(&none), "nothing set up: nothing to remove");
    let anchors_only = json!({ "slices": {}, "anchors": { "k2agents-anchor.service": { "active": true } }, "scopes": [] });
    assert!(teardown_due(&anchors_only));
    let left = running_in_old_layout(&ready_layout(json!([]), json!([{ "ws": WS_O, "pids": 2, "adoptable": false }, { "pids": 1 }])));
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].0, WS_O);
    assert!(left[0].1.contains("next start"), "{left:?}");
}

/// The card: registered, the owner's, a tightening the route checks again
/// at the click; it never runs without this computer's owner check.
#[test]
fn the_card_is_the_owners_and_the_click_is_not_the_owner_check() {
    use crate::permission::actions::isolation_layout as card;
    use k2_core::permission::catalog::{Direction, Floor, Proof};
    let r = crate::permission::actions::find(card::ACTION).expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.direction, r.spec.proof), (Floor::Owner, Direction::Tighten, Proof::Click));
    assert!(r.spec.words.consequences.contains("agent isolation layout on yourself"), "{}", r.spec.words.consequences);
    let w = &r.spec.walls[0];
    assert_eq!(w.route_prefix, ROUTE);
}

/// Kernel rows 1c, 2 and P4: `on` with the unit's delegation pending its
/// full restart says so, names the command and the sessions it ends;
/// status shows the bus policy and the delegation; a layout without the
/// bus policy is not ready, with the reason.
#[test]
fn on_names_the_full_restart_while_delegation_is_pending_and_status_shows_it() {
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    let mut layout = ready_layout(json!([]), json!([]));
    layout["delegation"] = json!("pending-full-restart");
    layout["fullRestart"] = json!("the helper's command");
    let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", layout.clone())]);
    host.sessions.set(4);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!((v["busPolicy"].as_str(), v["delegation"].as_str()), (Some("active"), Some("pending-full-restart")), "{v}");
    assert_eq!((v["fullRestart"]["needed"].as_bool(), v["fullRestart"]["endsSessions"].as_u64()), (Some(true), Some(4)), "{v}");
    assert_eq!(v["fullRestart"]["command"], "the helper's command", "{v}");
    assert!(v["fullRestart"]["message"].as_str().expect("message").contains("k2-ptyd"), "{v}");

    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "status" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!((v["busPolicy"].as_str(), v["delegation"].as_str()), (Some("active"), Some("pending-full-restart")), "{v}");
    assert_eq!(v["fullRestart"]["endsSessions"], 4, "{v}");

    // Delegation off: nothing to restart.
    let host = Stub::new(&[("layout", ready_layout(json!([]), json!([])))]);
    let (_, v) = post(&host, Caller::Owner, json!({ "mode": "status" }));
    assert_eq!((v["delegation"].as_str(), &v["fullRestart"]), (Some("off"), &Value::Null), "{v}");
    // The A2 ruling: the helper's box kind and the open-agents line.
    assert_eq!((v["boxKind"].as_str(), v["openAgents"].as_str()), (Some("server"), Some("open agents are not fenced; only fenced sessions are held")), "{v}");

    // No helper: this daemon's own box kind, and the same line.
    let mut host = Stub::new(&[]);
    host.helper = Err("no root helper on this box".into());
    let (_, v) = post(&host, Caller::Owner, json!({ "mode": "status" }));
    assert_eq!(v["boxKind"].as_str(), Some(k2_core::agent_cgroup::box_kind()), "{v}");
    assert_eq!(v["openAgents"].as_str(), Some("open agents are not fenced; only fenced sessions are held"), "{v}");

    // No bus policy: not ready, and the hint says which file.
    let mut bad = ready_layout(json!([]), json!([]));
    bad["ready"] = json!(false);
    bad["busPolicy"] = json!("missing");
    let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", bad)]);
    agent_scope::set_owner_choice(false, "owner").expect("off");
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!((s, code_of(&v)), (409, "layout_not_ready"), "{v}");
    assert!(v.pointer("/error/hint").and_then(Value::as_str).expect("hint").contains("bus policy"), "{v}");
    assert!(host.started.borrow().is_none());
}

/// The agents table (stage 1, log-only): `on` applies it once the placer is
/// on (the stub asserts the order) and answers its state; a refused `on`
/// applies nothing; status shows the table's state (here: stale, with why).
#[test]
fn on_applies_the_agents_table_after_the_placer_and_status_shows_it() {
    let _home = crate::test_support::TempHome::new();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), true);
    let layout = ready_layout(json!([]), json!([]));
    let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", layout.clone())]);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(*host.nft.borrow(), ["apply"], "applied once, after setup and the ready layout");
    assert_eq!(v["nft"]["state"], "logging", "{v}");

    let mut bad = layout.clone();
    bad["ready"] = json!(false);
    let host = Stub::new(&[("setup", json!({ "ok": true })), ("layout", bad)]);
    let (s, _) = post(&host, Caller::Owner, json!({ "mode": "on" }));
    assert_eq!(s, 409);
    assert!(host.nft.borrow().is_empty(), "no table without placement");

    let host = Stub::new(&[("layout", layout)]);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "status" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(*host.nft.borrow(), ["status"], "status reads the table, never applies it");
    assert_eq!(v["nft"]["state"], "stale", "{v}");
    assert!(v["nft"]["why"][0].as_str().expect("why").contains("re-made since the table loaded"), "{v}");
}

/// Status names fenced sessions' terminal devices: the device rule where
/// scopes are placed with a protocol-22 helper, else the shared mode (a
/// warning, with how to turn the rule on). The words say "open".
#[test]
fn status_has_a_terminals_row() {
    let _home = crate::test_support::TempHome::new();
    let layout = ready_layout(json!([]), json!([]));
    let host = Stub::new(&[("layout", layout.clone())]);
    host.placing.set(true);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "status" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!((v["terminals"]["state"].as_str(), v["terminals"]["level"].as_str()), (Some("device"), Some("ok")), "{v}");
    assert_eq!(v["terminals"]["message"], "a fenced agent can't open another session's terminal while K2's server and k2-ptyd are running; terminals it makes itself work");
    let host = Stub::new(&[("layout", layout)]);
    let (_, v) = post(&host, Caller::Owner, json!({ "mode": "status" }));
    assert_eq!((v["terminals"]["state"].as_str(), v["terminals"]["level"].as_str()), (Some("shared"), Some("warn")), "{v}");
    let m = v["terminals"]["message"].as_str().expect("message");
    assert!(m.starts_with("fenced sessions open only their own terminal, and terminals made inside them (tmux, script) don't open here"), "{m}");
    assert!(m.contains("agent isolation layout on") && m.contains("protocol 22"), "{m}");
    for w in [m, v["terminals"]["message"].as_str().unwrap_or("")] {
        assert!(!w.contains("reach"), "the word is open: {w}");
    }
}

/// The row's other cases: an older ptyd (fenced sessions get the shared
/// mode), held terminals no longer asked.
#[test]
fn the_terminals_row_names_an_older_ptyd_and_stuck_holds() {
    use crate::agent_isolation::{terminals_status, TerminalsFacts};
    let ok6 = TerminalsFacts { device: true, landlock_abi: Some(6), ..Default::default() };
    let notes = |v: &Value| v["notes"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    let v = terminals_status(&ok6);
    assert_eq!((v["level"].as_str(), v["signalScoped"].as_bool()), (Some("ok"), Some(true)), "{v}");
    let v = terminals_status(&TerminalsFacts { ptyd_cannot_hold: Some("0.2.0".into()), held: (1, 0), ..ok6.clone() });
    assert_eq!((v["state"].as_str(), v["level"].as_str(), v["ptydCannotHold"].as_str()), (Some("device"), Some("warn"), Some("0.2.0")), "{v}");
    let n = notes(&v).join(" | ");
    assert!(n.contains("v0.2.0") && n.contains("get the shared mode") && n.contains("v0.3.0"), "{n}");
    assert_eq!(v["held"], 1);
    let v = terminals_status(&TerminalsFacts { held: (0, 2), ..ok6.clone() });
    assert_eq!((v["level"].as_str(), v["heldStuck"].as_u64()), (Some("warn"), Some(2)), "{v}");
    let v = terminals_status(&TerminalsFacts { device: false, ptyd_cannot_hold: Some("0.2.0".into()), ..Default::default() });
    assert!(!notes(&v).iter().any(|n| n.contains("k2-ptyd")), "the shared mode holds nothing, so an older ptyd doesn't matter: {v}");
    for v in [terminals_status(&TerminalsFacts { ptyd_cannot_hold: Some("0.2.0".into()), held: (0, 3), unruled: 2, landlock_abi: Some(4), ..ok6.clone() }), terminals_status(&TerminalsFacts::default())] {
        assert!(!v.to_string().contains("reach"), "{v}");
    }
}

/// MUST 4: fenced sessions started before the rule (live fenced scopes
/// with no device program) are counted, and the row isn't "ok".
#[test]
fn the_terminals_row_counts_fenced_sessions_without_the_rule() {
    use crate::agent_isolation::{terminals_status, unruled_fenced, TerminalsFacts};
    let layout = json!({ "scopes": [
        { "ws": WS_F, "id": "0123456789abcdef", "kind": "fenced", "devices": 1 },
        { "ws": WS_F, "id": "1123456789abcdef", "kind": "fenced", "devices": 0 },
        { "ws": WS_O, "id": "2123456789abcdef", "kind": "open", "devices": 0 },
        { "ws": WS_F, "id": "3123456789abcdef", "kind": "fenced" },
    ] });
    assert_eq!(unruled_fenced(Some(&layout)), 1, "only a fenced scope that reports no program; an older helper reports none");
    assert_eq!(unruled_fenced(None), 0);
    let v = terminals_status(&TerminalsFacts { device: true, unruled: 1, landlock_abi: Some(6), ..Default::default() });
    assert_eq!((v["level"].as_str(), v["unruled"].as_u64()), (Some("warn"), Some(1)), "{v}");
    assert!(v["notes"][0].as_str().expect("note").contains("1 fenced session(s) started before this rule run without it: restart them"), "{v}");
}

/// N2: numbers kept out of use (a stuck root helper) are counted, so they
/// show rather than slowly use up terminal numbers.
#[test]
fn the_terminals_row_counts_numbers_kept_out_of_use() {
    use crate::agent_isolation::{terminals_status, TerminalsFacts};
    let v = terminals_status(&TerminalsFacts { device: true, burned: 2, unsettled: 2, landlock_abi: Some(6), ..Default::default() });
    assert_eq!((v["level"].as_str(), v["burned"].as_u64(), v["unsettled"].as_u64()), (Some("warn"), Some(2), Some(2)), "{v}");
    assert!(v.to_string().contains("2 terminal number(s) kept out of use"), "{v}");
    assert!(v.get("refusing").is_none() && !v.to_string().contains("are refused"), "every number kept out of use: nothing refused: {v}");
}

/// An unsettled scope whose number isn't kept out of use makes the spawn
/// gate refuse new terminals: the row says so, with the count.
#[test]
fn the_terminals_row_says_new_terminals_are_refused_while_a_number_is_not_kept() {
    use crate::agent_isolation::{terminals_status, TerminalsFacts};
    let v = terminals_status(&TerminalsFacts { device: true, burned: 1, unsettled: 3, refusing: 2, landlock_abi: Some(6), ..Default::default() });
    assert_eq!((v["level"].as_str(), v["refusing"].as_u64()), (Some("warn"), Some(2)), "{v}");
    assert!(v.to_string().contains("2 of those scope(s) have no terminal number kept out of use: new terminals are refused until they are confirmed empty"), "{v}");
}

/// MUST 5: below Landlock ABI 6 (no scoped signals) the row says a fenced
/// session can itself send signals to the server and k2-ptyd.
#[test]
fn below_landlock_abi_6_the_row_says_the_rule_needs_the_daemon_and_ptyd_running() {
    use crate::agent_isolation::{terminals_status, TerminalsFacts};
    for abi in [None, Some(1), Some(5)] {
        let v = terminals_status(&TerminalsFacts { device: true, landlock_abi: abi, ..Default::default() });
        assert_eq!((v["level"].as_str(), v["signalScoped"].as_bool()), (Some("warn"), Some(false)), "{abi:?}: {v}");
        let n = v["notes"][0].as_str().expect("note");
        assert!(n.contains("On kernels before Linux 6.12 (Landlock ABI below 6), a fenced session can itself send signals to the server and k2-ptyd; on newer kernels it can't"), "{n}");
    }
}

/// SHOULD 8: where the program doesn't load, the shared mode with why.
#[test]
fn where_the_program_does_not_load_the_row_says_so() {
    use crate::agent_isolation::{probe_error, terminals_status, TerminalsFacts};
    assert_eq!(probe_error(&json!({ "devicesProbe": "ok" })), None);
    assert_eq!(probe_error(&json!({})), None, "a helper below 22 says nothing");
    let e = probe_error(&json!({ "devicesProbe": "loading the device program: Operation not permitted" })).expect("why");
    let v = terminals_status(&TerminalsFacts { probe_error: Some(e), ..Default::default() });
    assert_eq!((v["state"].as_str(), v["level"].as_str()), (Some("shared"), Some("warn")), "{v}");
    assert!(v["message"].as_str().expect("message").contains("doesn't load on this server (loading the device program: Operation not permitted)"), "{v}");
}

/// `off` removes the agents table once the placer is off (the stub asserts
/// the order), with or without a teardown; a refused `off` removes nothing.
#[test]
fn off_removes_the_agents_table_after_the_placer() {
    let _home = crate::test_support::TempHome::new();
    agent_scope::set_owner_choice(true, "owner").expect("on");
    let host = Stub::new(&[("layout", ready_layout(json!([]), json!([]))), ("teardown", json!({ "ok": true }))]);
    host.placing.set(true);
    let (s, v) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(*host.nft.borrow(), ["remove"]);
    assert_eq!(v["nft"]["removed"], true, "{v}");

    let open = json!([{ "ws": WS_O, "id": "fedcba9876543210", "kind": "open", "pids": 1, "adopted": false }]);
    agent_scope::set_owner_choice(true, "owner").expect("on");
    let host = Stub::new(&[("layout", ready_layout(open, json!([])))]);
    host.placing.set(true);
    let (s, _) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!(s, 200);
    assert_eq!(*host.nft.borrow(), ["remove"], "removed while an unfenced scope keeps running");

    let fenced = json!([{ "ws": WS_F, "id": "0123456789abcdef", "kind": "fenced", "pids": 1, "adopted": false }]);
    let host = Stub::new(&[("layout", ready_layout(fenced, json!([])))]);
    host.placing.set(true);
    let (s, _) = post(&host, Caller::Owner, json!({ "mode": "off" }));
    assert_eq!(s, 409);
    assert!(host.nft.borrow().is_empty(), "a refused off leaves the table");
}

/// Any mount that shows a folder holding the home folder (or K2's home)
/// elsewhere is named; a separate tmpfs, a bind of a folder beside the
/// home, and the home's own mount and the ones above it aren't.
#[test]
fn the_status_names_a_mount_from_a_folder_holding_home() {
    let info = "\
22 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw
30 22 0:25 / /run rw,nosuid,nodev shared:5 - tmpfs tmpfs rw
31 22 259:2 /data/srv /tmp rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw
32 22 259:3 / /home rw,relatime shared:9 - ext4 /dev/nvme0n1p3 rw
33 22 259:3 /alice /var rw,relatime shared:9 - ext4 /dev/nvme0n1p3 rw
34 22 259:3 /bob /var/tmp rw,relatime shared:9 - ext4 /dev/nvme0n1p3 rw
35 22 259:3 / /srv\\040data rw,relatime shared:9 - ext4 /dev/nvme0n1p3 rw
36 22 259:3 /alice/proj /opt/proj rw,relatime shared:9 - ext4 /dev/nvme0n1p3 rw
";
    // /home/alice is /alice on 259:3: /var shows it, /srv data shows the
    // whole device; /var/tmp shows /bob beside it; /opt/proj shows a folder
    // inside it (not one holding it); /tmp is another device; /run a tmpfs.
    assert_eq!(mounts_holding(info, &["/home/alice"]), vec!["/var".to_string(), "/srv data".to_string()]);
    assert_eq!(mounts_holding(info, &["/home/alice/sub"]), vec!["/var".to_string(), "/srv data".to_string()], "a folder holding it");
    assert_eq!(mounts_holding(info, &["/home/carol"]), vec!["/srv data".to_string()], "an escaped mount point");
    // Home on the root file system, /tmp a bind of /data/srv: no overlap;
    // a bind of / itself onto /tmp: overlap. The home's own "/" isn't.
    assert!(mounts_holding(info, &["/root"]).is_empty());
    let bind_root = format!("{info}40 22 259:2 / /tmp rw - ext4 /dev/nvme0n1p2 rw\n");
    assert_eq!(mounts_holding(&bind_root, &["/root"]), vec!["/tmp".to_string()]);
    // K2's home elsewhere is checked too, once each.
    assert_eq!(mounts_holding(&bind_root, &["/root", "/root/.k2"]), vec!["/tmp".to_string()]);
}

/// The status's warnings: a missing bus policy is red, with the one command
/// that installs it, once the fence or agent identity is on; fenced agents
/// where the Unix-socket block isn't refusing are red; the daemon with
/// no-new-privileges is red without identity; an allowed ssh-agent warns.
#[test]
fn the_status_warns_red_for_a_missing_bus_policy_and_names_the_block() {
    let enforce = k2_core::agent_sockblock::status_for(None, Ok(()), Some(1));
    let rec = k2_core::agent_sockblock::status_for(Some("record"), Ok(()), Some(1));
    let un = k2_core::agent_sockblock::status_for(None, Err("kernel 5.15: the Unix-socket block needs 5.19 or later".into()), None);
    let facts = |bus: Option<&'static str>, fenced: bool, identity: bool, sb: &Value| -> Vec<Value> {
        layout_warnings(&Facts { linux: true, bus_policy: bus, fenced, identity, sockblock: sb, daemon_nnp: None, ssh_agents: vec![] })
    };
    let text = |w: &Value| w["text"].as_str().unwrap().to_string();
    let w = facts(Some("missing"), true, true, &enforce);
    assert_eq!((w[0]["level"].as_str(), w[0]["tag"].as_str()), (Some("red"), Some("RED")), "{w:?}");
    assert!(text(&w[0]).contains("/etc/dbus-1/system.d/k2-agents.conf"), "{w:?}");
    assert_eq!(w[0]["fix"], format!("{CLI_NAME} agent isolation layout on"));
    let note = w.iter().find(|x| text(x).contains("user systemd manager")).expect("the user manager line");
    assert_eq!(note["level"], "note", "held by enforce: a note");
    // Neither the fence nor identity on: nothing.
    assert!(facts(Some("missing"), false, false, &enforce).is_empty());
    assert!(facts(Some("active"), true, true, &enforce).iter().all(|x| x["level"] != "red"));
    // Fenced and the block only records, or can't run: red, naming the vault.
    for sb in [&rec, &un] {
        let w = facts(Some("active"), true, true, sb);
        assert_eq!(w[0]["level"], "red", "{w:?}");
        assert!(text(&w[0]).contains("vault socket"), "{w:?}");
    }
    // Not fenced (identity only): the block's own warning, yellow.
    let w = facts(Some("active"), false, true, &rec);
    assert!(w.iter().any(|x| x["level"] == "yellow" && text(x).contains("only records")), "{w:?}");
    assert!(w.iter().all(|x| x["level"] != "red"), "{w:?}");
    let w = facts(None, false, true, &un);
    assert!(w.iter().any(|x| text(x).starts_with(k2_core::agent_sockblock::NOT_BLOCKED)), "{w:?}");
    // The daemon with no-new-privileges: red without identity, yellow with.
    let nnp = |identity: bool| layout_warnings(&Facts { linux: true, bus_policy: Some("active"), fenced: false, identity, sockblock: &enforce, daemon_nnp: Some(crate::vault::human::nnp_warning(identity)), ssh_agents: vec![] });
    let red = nnp(false);
    assert!(red.iter().any(|x| x["level"] == "red" && text(x).contains("agent identity is off")), "{red:?}");
    let yellow = nnp(true);
    assert!(yellow.iter().any(|x| x["level"] == "yellow" && text(x).contains("no-new-privileges")), "{yellow:?}");
    // An allowed ssh-agent.
    let allow = json!([{ "workspace": "w1", "allowed": ["/tmp/ssh-abc/agent.1", "/srv/api.sock"] }]);
    let agents = allowed_ssh_agents(&allow);
    assert_eq!(agents, vec![("w1".to_string(), "/tmp/ssh-abc/agent.1".to_string())]);
    let w = layout_warnings(&Facts { linux: true, bus_policy: Some("active"), fenced: true, identity: true, sockblock: &enforce, daemon_nnp: None, ssh_agents: agents });
    assert!(w.iter().any(|x| x["level"] == "yellow" && text(x).contains("an allowed ssh-agent can sign in as you")), "{w:?}");
}
