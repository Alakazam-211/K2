//! One confirm for several of one agent's switches (`batch`, the Steward's
//! ruling (c)): bound to exactly that agent and that list, once; a person's
//! own desktop credential only; never the desktop-only set; each switch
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
fn one_confirm_turns_the_listed_switches_on_once() {
    let s = setup();
    let caller = Caller::Login { username: s.owner.clone() };
    let stamp = format!("connect:{}", s.owner);
    let both = ["agents_manage", "agents_hire"];
    // Without the confirm: refused, naming the batch's binding (sorted).
    let r = send(caller.clone(), None, &s.ws, &both, None);
    assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
    let want = format!("{}:batch:agents_hire,agents_manage", s.ws.id);
    assert_eq!(body(&r)["error"]["secretId"], json!(want), "{}", r.body);
    assert_eq!(body(&r)["error"]["action"], json!(presence::CONFIRM_ACTION));
    assert!(body(&r)["error"]["hint"].as_str().expect("hint").contains("\"Let this agent hire agents\""), "{}", r.body);
    assert_eq!(batch::bound(&s.ws.id, &list(&both)), want, "order and repeats don't change the binding");
    // A confirm for one switch alone, for part of the list or another agent
    // doesn't count.
    let other = seed("bother");
    for wrong in [
        confirm(presence::CONFIRM_ACTION, &presence::Loosening::new(&s.ws.id, "agents_hire", None).bound(), &stamp),
        confirm(presence::CONFIRM_ACTION, &batch::bound(&s.ws.id, &list(&["agents_hire"])), &stamp),
        confirm(presence::CONFIRM_ACTION, &batch::bound(&other.id, &list(&both)), &stamp),
        confirm(presence::CONFIRM_ACTION, &want, "owner"),
    ] {
        assert_refused(&send(caller.clone(), None, &s.ws, &both, Some(wrong)), "403 Forbidden", presence::CONFIRM_REQUIRED);
    }
    assert_eq!((hire_on(&s.ws), manage_on(&s.ws)), (0, false), "nothing went on");
    // The right one: both on, each through its own write.
    let tok = confirm(presence::CONFIRM_ACTION, &want, &stamp);
    let r = send(caller.clone(), None, &s.ws, &["agents_hire", "agents_manage", "agents_hire"], Some(tok.clone()));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = body(&r);
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["results"].as_array().map(Vec::len), Some(2), "{v}");
    assert_eq!((hire_on(&s.ws), manage_on(&s.ws)), (1, true));
    // Spent: the same confirm again is refused.
    k2_core::workspace::settings::set_agents_can_hire_agents(&s.ws.id, false).expect("off");
    assert_refused(&send(caller.clone(), None, &s.ws, &both, Some(tok)), "403 Forbidden", presence::CONFIRM_REQUIRED);
    // And the batch's pass ends with it: a single ON right after takes its
    // own confirm.
    let one = json!({ "workspace": s.ws.handle, "toggle": "agents_hire", "value": true }).to_string();
    assert_refused(&super::set_route(caller, None, one.as_bytes(), "tunnel"), "403 Forbidden", presence::CONFIRM_REQUIRED);
    assert_eq!(hire_on(&s.ws), 0);
}

#[test]
fn each_switch_keeps_its_own_rules() {
    let s = setup();
    let admin = login("badm", Role::Admin);
    let stamp = format!("connect:{admin}");
    // An Admin's batch: "Build and run Apps" is the owner's to turn on.
    let toggles = ["agents_hire", "apps_build"];
    let tok = confirm(presence::CONFIRM_ACTION, &batch::bound(&s.ws.id, &list(&toggles)), &stamp);
    let r = send(Caller::Login { username: admin }, None, &s.ws, &toggles, Some(tok));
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
fn only_a_person_at_the_desktop_and_never_the_desktop_only_set() {
    let s = setup();
    let caller = Caller::Login { username: s.owner.clone() };
    let stamp = format!("connect:{}", s.owner);
    // A paired phone: each switch is its own signed approval there.
    let tok = confirm(presence::CONFIRM_ACTION, &batch::bound(&s.ws.id, &list(&["agents_hire", "agents_manage"])), &stamp);
    let r = send(caller.clone(), Some(s.phone.clone()), &s.ws, &["agents_hire", "agents_manage"], Some(tok));
    assert_refused(&r, "403 Forbidden", super::PHONE_ON);
    // An agent's passport never loosens.
    let agent = Caller::Agent(crate::sidecar_routes::AgentCaller { project_id: s.ws.id.clone(), map_key: None, args: Vec::new(), sandboxed: false });
    assert_refused(&send(agent, None, &s.ws, &["agents_hire"], None), "403 Forbidden", presence::NOT_A_PERSON);
    // The desktop-only set is never in a batch, even with its confirm.
    for t in ["vault_manage", "compute_manage", "compute_operate"] {
        let toggles = ["agents_hire", t];
        let tok = confirm(presence::CONFIRM_ACTION, &batch::bound(&s.ws.id, &list(&toggles)), &stamp);
        let r = send(caller.clone(), None, &s.ws, &toggles, Some(tok));
        assert_refused(&r, "403 Forbidden", super::DESKTOP_ONLY);
        assert!(body(&r)["error"]["hint"].as_str().expect("hint").contains("by itself"), "{t}: {}", r.body);
    }
    assert_eq!(hire_on(&s.ws), 0, "nothing went on");
    // A paired phone of another person, refused the same.
    let (_, other_phone) = pair(&login("bph", Role::Admin), "dev-bph");
    let r = send(Caller::Login { username: other_phone.username.clone() }, Some(other_phone), &s.ws, &["agents_hire"], None);
    assert_refused(&r, "403 Forbidden", super::PHONE_ON);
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
    assert!(presence::confirm_reason(presence::CONFIRM_ACTION, Some(&batch::bound(&s.ws.id, &list(&["vault_manage"])))).expect("ours").is_err());
    assert!(presence::confirm_reason(presence::CONFIRM_ACTION, Some("no-such-ws:batch:agents_hire")).expect("ours").is_err());
    assert!(presence::confirm_reason(presence::CONFIRM_ACTION, Some(&format!("{}:batch:", s.ws.id))).expect("ours").is_err());
}
