//! Several of one agent's switches in one request (`batch`), 0.47.0: a
//! person by role, from any client, no confirm; never an agent; each switch
//! still runs its own write and rules.

use serde_json::json;

use super::tests::{assert_refused, body, confirm, hire_on, login, pair, seed, setup, Ws};
use super::{batch, presence};
use crate::sidecar_routes::Caller;
use k2_core::connect_users::Role;

fn manage_on(ws: &Ws) -> bool {
    k2_core::workspace::settings::agents_can_manage_agents(&ws.id)
}

fn send(caller: Caller, phone: Option<super::Phone>, ws: &Ws, toggles: &[&str], token: Option<String>) -> crate::cli_response::CliResponse {
    let mut b = json!({ "workspace": ws.handle, "toggles": toggles, "value": true });
    if let Some(t) = token {
        b["confirmToken"] = json!(t);
    }
    super::set_route(caller, phone, b.to_string().as_bytes(), "tunnel")
}

fn list(toggles: &[&str]) -> Vec<String> {
    toggles.iter().map(|t| t.to_string()).collect()
}

#[test]
fn one_request_turns_the_listed_switches_on_with_no_confirm() {
    let s = setup();
    let caller = Caller::Login { username: s.owner.clone() };
    let both = ["agents_manage", "agents_hire"];
    assert_eq!(batch::bound(&s.ws.id, &list(&both)), format!("{}:batch:agents_hire,agents_manage", s.ws.id), "order and repeats don't change the binding");
    let r = send(caller, None, &s.ws, &["agents_hire", "agents_manage", "agents_hire"], None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = body(&r);
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["results"].as_array().map(Vec::len), Some(2), "{v}");
    assert_eq!((hire_on(&s.ws), manage_on(&s.ws)), (1, true));
}

#[test]
fn each_switch_keeps_its_own_rules() {
    let s = setup();
    let admin = login("badm", Role::Admin);
    // An Admin's batch: "Build and run Apps" is the owner's to turn on.
    let r = send(Caller::Login { username: admin }, None, &s.ws, &["agents_hire", "apps_build"], None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = body(&r);
    assert_eq!(v["ok"], json!(false), "{v}");
    let rows = v["results"].as_array().expect("results");
    let row = |t: &str| rows.iter().find(|r| r["toggle"] == t).unwrap_or_else(|| panic!("{t}: {v}")).clone();
    assert_eq!(row("agents_hire")["ok"], json!(true), "{v}");
    assert_eq!((row("apps_build")["ok"].as_bool(), row("apps_build")["code"].as_str()), (Some(false), Some("owner_only")), "{v}");
    assert_eq!(hire_on(&s.ws), 1);
}

#[test]
fn a_person_from_any_client_and_never_an_agent() {
    let s = setup();
    let caller = Caller::Login { username: s.owner.clone() };
    // A paired phone: by role, like the desktop (0.47.0).
    let r = send(caller.clone(), Some(s.phone.clone()), &s.ws, &["agents_hire", "agents_manage"], None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!((hire_on(&s.ws), manage_on(&s.ws)), (1, true));
    // An agent's passport never loosens.
    let other = seed("bagent");
    let agent = Caller::Agent(crate::sidecar_routes::AgentCaller { project_id: other.id.clone(), map_key: None, args: Vec::new(), sandboxed: false });
    assert_refused(&send(agent, None, &other, &["agents_hire"], None), "403 Forbidden", presence::NOT_A_PERSON);
    assert_eq!(hire_on(&other), 0);
    // The former desktop-only set goes in a batch like any switch.
    let third = seed("bdesk");
    let r = send(caller, None, &third, &["agents_hire", "vault_manage"], None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hire_on(&third), 1);
    let _ = (pair, confirm);
}

#[test]
fn the_request_is_read_strictly() {
    let s = setup();
    let caller = Caller::Owner;
    let set = |b: serde_json::Value| super::set_route(caller.clone(), None, b.to_string().as_bytes(), "tunnel");
    let ws = s.ws.handle.clone();
    for (b, code) in [
        (json!({ "workspace": ws, "toggles": ["agents_hire"], "value": false }), "bad_request"),
        (json!({ "workspace": ws, "toggles": ["agents_hire"], "value": "on" }), "bad_request"),
        (json!({ "workspace": ws, "toggles": ["agents_hire"], "toggle": "agents_hire", "value": true }), "bad_request"),
        (json!({ "workspace": ws, "toggles": [], "value": true }), "bad_request"),
        (json!({ "workspace": ws, "toggles": "agents_hire", "value": true }), "bad_request"),
        (json!({ "workspace": ws, "toggles": [""], "value": true }), "bad_request"),
        (json!({ "workspace": ws, "toggles": ["fence"], "value": true }), "bad_request"),
        (json!({ "workspace": ws, "toggles": ["app_core"], "value": true }), "bad_request"),
        (json!({ "workspace": ws, "toggles": ["agents_hire:db"], "value": true }), "bad_request"),
        (json!({ "workspace": ws, "toggles": ["no_such_switch"], "value": true }), "not_a_switch"),
        (json!({ "workspace": "nope-nope", "toggles": ["agents_hire"], "value": true }), "workspace_not_found"),
    ] {
        let r = set(b.clone());
        assert!(r.status.starts_with('4'), "{b}: {}", r.body);
        assert_eq!(super::tests::code(&r), code, "{b}: {}", r.body);
    }
    let many: Vec<String> = (0..=batch::MAX).map(|i| format!("t{i}")).collect();
    let r = set(json!({ "workspace": ws, "toggles": many, "value": true }));
    assert_refused(&r, "400 Bad Request", "bad_request");
    assert_eq!(hire_on(&s.ws), 0);
}

#[test]
fn the_confirm_sheet_names_the_switches_and_the_agent() {
    let s = setup();
    let b = batch::bound(&s.ws.id, &list(&["agents_hire", "app_core:db"]));
    let words = presence::confirm_reason(presence::CONFIRM_ACTION, Some(&b)).expect("ours").expect("words");
    assert_eq!(words, format!("turn on \"Let this agent hire agents\", \"What its Apps may use: Database\" for {}", s.ws.handle));
    assert!(presence::confirm_reason(presence::CONFIRM_ACTION, Some(&batch::bound(&s.ws.id, &list(&["vault_manage"])))).expect("ours").is_ok());
    assert!(presence::confirm_reason(presence::CONFIRM_ACTION, Some("no-such-ws:batch:agents_hire")).expect("ours").is_err());
    assert!(presence::confirm_reason(presence::CONFIRM_ACTION, Some(&format!("{}:batch:", s.ws.id))).expect("ours").is_err());
}
