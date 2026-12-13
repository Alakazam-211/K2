//! The admin agent's own verbs (`act`): the policy table decides, the
//! hard-coded limits hold whatever it says, every loosening names its
//! source (its person's own words or an accepted policy rule, never what
//! it read), the caps and the burst, the record (`proof = agent`), the
//! owner's notice and a person's undo; answers are notes; and the
//! switch-on and setup steps add the oversight layer once.
//!
//! The admin-agent caller is made directly here (`for_tests`); `identify`
//! has its own tests (T-C8) and runs first on every route.

use k2_core::admin_agent::{self as core, codes};
use k2_core::connect_users::Role as R;
use serde_json::{json, Value};

use super::super::fixture_tests::*;
use super::super::provenance::{self, Input};
use super::super::routes;
use super::super::{fence_box, AdminAgentCaller};
use super::*;
use crate::sidecar_routes::Caller;

struct World {
    _e: Env,
    _on: k2_core::admin_agent::prereqs::forced::Guard,
    _fence: fence_box::Guard,
    me: AdminAgentCaller,
    kes_path: String,
    b: String,
}

/// An admin agent ("kes", server and own switch on) and a managed agent
/// `b` with a pinned Thread.
/// An `allow` rule scope: `switch` on agent `ws` in `dir`.
fn allow(switch: &str, ws: &str, dir: &str) -> core::Scope {
    core::Scope { effect: "allow".into(), switches: vec![switch.into()], agents: vec![ws.into()], direction: dir.into() }
}

fn world() -> World {
    let e = env();
    let on = core::prereqs::forced::set(true);
    let fence = fence_box::set(false);
    let (kes, kes_path) = seed(&e, "kes");
    let (b, _) = seed(&e, "bee");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for ws in [&kes, &b] {
            let conv = uuid::Uuid::new_v4().to_string();
            k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), ws, None, Some(&conv), "claude", "system", "running").expect("pin");
        }
    }
    server(true);
    flag(&kes, true);
    let me = AdminAgentCaller::for_tests(&kes, &uuid::Uuid::new_v4().to_string());
    World { _e: e, _on: on, _fence: fence, me, kes_path, b }
}

fn set_as(me: &AdminAgentCaller, body: Value) -> (u16, Value) {
    let r = match set(me, body.to_string().as_bytes()) {
        Ok(r) | Err(r) => r,
    };
    (r.status[..3].parse().expect("status"), serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("json: {}", r.body)))
}

fn gardens(ws: &str) -> bool {
    k2_core::workspace::settings::agents_can_manage_gardens(ws)
}

fn records(me: &AdminAgentCaller) -> Vec<core::Action> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    core::actions_of(&conn, me.workspace_id(), None, 100).expect("records")
}

fn notices_for(ws: &str) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut st = conn.prepare("SELECT title FROM feedback WHERE project_id = ?1 ORDER BY rowid").expect("notices");
    let rows = st.query_map([ws], |r| r.get::<_, String>(0)).expect("rows");
    rows.collect::<Result<_, _>>().expect("titles")
}

fn agent_rows(target: &str) -> Vec<k2_core::card_answers::Row> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let rows = k2_core::card_answers::page(&conn, &k2_core::card_answers::Filter { after_seq: 0, limit: 500, workspace: Some(target.to_string()), tier: None, approver: None }).expect("card answers");
    rows.into_iter().filter(|r| r.data.card_origin.as_deref() == Some("admin_agent")).collect()
}

/// The Steward's condition a: a loosening comes only from its person's
/// own words (the last thing it read) or an accepted rule, never from
/// what it read. Applied, it is recorded as an agent's, told to the owner
/// with the undo, and a person's undo reverses it. Bite: let
/// `source_of` accept `person` without `person_spoke_last` and the first
/// half goes red.
#[test]
fn a_loosening_needs_its_persons_words_or_its_policy_and_is_recorded_and_undoable() {
    let w = world();
    let body = |src: Option<&str>| {
        let mut v = json!({ "workspace": w.b, "switch": "gardens_manage", "value": true, "why": "it runs the sales Garden" });
        if let Some(s) = src {
            v["source"] = json!(s);
        }
        v
    };
    // No source: refused.
    let (s, v) = set_as(&w.me, body(None));
    assert_eq!((s, code(&v)), (400, code::SOURCE_REQUIRED), "{v}");
    // The last thing it read was reader content (mail, another agent…).
    provenance::set_for_tests(w.me.session_id(), Input::Reader);
    let (s, v) = set_as(&w.me, body(Some("person")));
    assert_eq!((s, code(&v)), (409, code::SOURCE_NOT_PERSON), "{v}");
    assert!(!gardens(&w.b), "nothing changed");
    // Its person's own words.
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    let (s, v) = set_as(&w.me, body(Some("person")));
    assert_eq!(s, 200, "{v}");
    assert_eq!((v["applied"].as_bool(), v["mode"].as_str()), (Some(true), Some("direct")));
    assert!(gardens(&w.b), "applied by its own writer");
    let applied = records(&w.me).into_iter().find(|a| a.outcome == "applied").expect("an applied record");
    assert_eq!((applied.source.as_deref(), applied.writer.as_str(), applied.value), (Some("person:m1"), "access:gardens_manage", Some(true)), "the person's post id is recorded");
    assert!(records(&w.me).iter().any(|a| a.outcome == format!("refused:{}", code::SOURCE_NOT_PERSON)), "the refusal is recorded too");
    let rows = agent_rows(&w.b);
    let row = rows.iter().find(|r| r.data.event == "set_directly").expect("a card answer row");
    assert_eq!((row.data.approver_kind.as_str(), row.data.auth_method.as_str(), row.data.proof.as_str()), ("agent", "passport", "agent"), "never a person's approval");
    let told = notices_for(&w.b);
    assert!(told.iter().any(|t| t.contains("turned on")), "the owner is told: {told:?}");
    // A person undoes it (the owner token), through the same writer.
    let (s, u) = call(routes::UNDO, Caller::Owner, true, json!({ "action": applied.id }));
    assert_eq!(s, 200, "{u}");
    assert!(!gardens(&w.b), "undone");
    let (_, again) = call(routes::UNDO, Caller::Owner, true, json!({ "action": applied.id }));
    assert_eq!(again["changed"], false, "once");
    // An accepted policy rule is a source too; a proposed one isn't.
    let rule = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::propose_rule(&conn, w.me.workspace_id(), "Gardens for the sales agents", &allow("gardens_manage", &w.b, "on"), 1).expect("propose")
    };
    provenance::set_for_tests(w.me.session_id(), Input::Reader);
    let (s, v) = set_as(&w.me, body(Some(&format!("policy:{rule}"))));
    assert_eq!((s, code(&v)), (409, code::POLICY_UNKNOWN), "{v}");
    let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let h = heard.clone();
    crate::apps::alerts::set_sink(Some(Box::new(move |ws: &str, text: &str| h.lock().expect("sink").push((ws.to_string(), text.to_string())))));
    let (s, v) = call(routes::RULES_EDIT, Caller::Owner, true, json!({ "workspace": w.me.workspace_id(), "op": "accept", "id": rule }));
    crate::apps::alerts::set_sink(None);
    assert_eq!((s, v["changed"].as_bool()), (200, Some(true)), "{v}");
    let heard = heard.lock().expect("sink").clone();
    assert_eq!(heard.len(), 1, "the admin agent hears the rule was accepted: {heard:?}");
    assert_eq!(heard[0].0, w.me.workspace_id());
    assert!(heard[0].1.contains(&format!("--source policy:{rule}")), "{heard:?}");
    let (s, v) = set_as(&w.me, body(Some(&format!("policy:{rule}"))));
    assert_eq!(s, 200, "{v}");
    assert!(gardens(&w.b));
    // A tightening needs no source.
    let (s, v) = set_as(&w.me, json!({ "workspace": w.b, "switch": "gardens_manage", "value": false, "why": "done with it" }));
    assert_eq!(s, 200, "{v}");
    assert!(!gardens(&w.b));
}

/// The hard limits, whatever the table says: never itself, never another
/// admin agent, never an agent on another server, never a fence off;
/// extra keys refused. Nothing changes. Bite: drop the remote check in
/// `managed_target` and the remote row goes red.
#[test]
fn the_hard_limits_hold() {
    let w = world();
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    let (c, _) = seed(&w._e, "cee");
    flag(&c, true);
    let cases = [
        (json!({ "workspace": w.me.workspace_id(), "switch": "gardens_manage", "value": true, "why": "x", "source": "person" }), 403, codes::PERSON_ONLY),
        (json!({ "workspace": w.kes_path, "switch": "gardens_manage", "value": true, "why": "x", "source": "person" }), 403, codes::PERSON_ONLY),
        (json!({ "workspace": c, "switch": "gardens_manage", "value": false, "why": "x" }), 403, codes::TARGET_IS_ADMIN),
        (json!({ "workspace": "sales::other.k2.dev", "switch": "gardens_manage", "value": true, "why": "x", "source": "person" }), 403, code::REMOTE_TARGET),
        (json!({ "workspace": w.b, "switch": "fence", "value": false, "why": "x" }), 403, codes::PERSON_ONLY),
        (json!({ "workspace": w.b, "switch": "gardens_manage", "value": true, "why": "x", "source": "person", "allowCode": "1" }), 400, codes::UNKNOWN_KEY),
    ];
    for (body, status, want) in cases {
        let (s, v) = set_as(&w.me, body.clone());
        assert_eq!((s, code(&v)), (status, want), "{body} → {v}");
    }
    assert!(!gardens(&w.b) && !gardens(&c) && !gardens(w.me.workspace_id()), "nothing changed");
    // The writer itself refuses an admin agent without the ticket.
    let ws = crate::sidecar_routes::workspace_by_id(&w.b).expect("b");
    let r = crate::agent_access::write_switch(&Answerer::AdminAgent(w.me.clone()), "gardens_manage", &ws, None, true, "test");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(!gardens(&w.b));
    // A ticket for another change doesn't admit this one; never a fence off.
    let other = super::super::ticket::Ticket { admin: w.me.workspace_id().into(), toggle: "sim".into(), workspace_id: w.b.clone(), value: true, core: None };
    let r = super::super::ticket::with_ticket(other, || crate::agent_access::write_switch(&Answerer::AdminAgent(w.me.clone()), "gardens_manage", &ws, None, true, "test"));
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    let fence_off = super::super::ticket::Ticket { admin: w.me.workspace_id().into(), toggle: "fence".into(), workspace_id: w.b.clone(), value: false, core: None };
    assert!(!super::super::ticket::with_ticket(fence_off, || super::super::ticket::admits(&w.me, "fence", &w.b, false, None)));
    assert!(!super::super::ticket::held(), "the ticket ends with the call");
}

/// An owner-card row (new compute grants, the Steward's 5): a "Kessel
/// recommends" card for a person, filed at once; nothing changes until a
/// person taps it. Recorded with `card_origin = admin_agent`.
#[test]
fn an_owner_card_row_files_a_card_and_changes_nothing() {
    let w = world();
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    let (s, v) = set_as(&w.me, json!({ "workspace": w.b, "switch": "compute", "value": true, "why": "builds need the minis", "source": "person" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!((v["filed"].as_bool(), v["mode"].as_str(), v["action"].as_str()), (Some(true), Some("recommend"), Some("compute.use")), "{v}");
    let card = v["card"].as_str().expect("the card's id").to_string();
    let req = crate::permission::store::get_by_display_id(&card).expect("read").expect("the request");
    assert_eq!((req.workspace_id.as_str(), req.action.as_str(), req.state.as_str()), (w.b.as_str(), "compute.use", "pending"));
    assert!(req.why.contains("recommends"), "{}", req.why);
    assert!(records(&w.me).iter().any(|a| a.kind == "recommend" && a.outcome == "card" && a.card.as_deref() == Some(card.as_str())));
    assert!(agent_rows(&w.b).iter().any(|r| r.data.event == "asked"), "its record");
}

/// C-6.4: three times a cap in its window turns the server switch off and
/// tells the owner; only an Owner turns it back on. Bite: skip `burst`'s
/// `set_server` and the stored switch stays on.
#[test]
fn a_burst_turns_admin_agents_off_for_the_server() {
    let w = world();
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    let cap = core::Caps::default().loosen_per_target_hour as usize;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for _ in 0..(3 * cap) {
            core::log_action(&conn, &core::NewAction { admin: w.me.workspace_id(), target: &w.b, kind: core::kind::LOOSEN, writer: "access:sim", value: Some(true), outcome: "refused:x", why: "w", at: now(), ..Default::default() })
                .expect("log");
        }
    }
    let (s, v) = set_as(&w.me, json!({ "workspace": w.b, "switch": "sim", "value": true, "why": "x", "source": "person" }));
    assert_eq!((s, code(&v)), (429, code::BURST), "{v}");
    assert!(!stored_server(), "the server switch is off");
    assert!(!core::server_on());
    assert!(notices_for(w.me.workspace_id()).iter().any(|t| t.contains("turned off")), "the owner is told");
}

/// C-6.10 / C-6.13: an answer is a note on the card ("recommends Deny" or
/// "recommends Allow"); the card stays open for a person; "Always" is a
/// person's. Bite: close the card on a deny and `state` goes red.
#[test]
fn an_answer_is_a_note_and_the_card_stays_open() {
    let w = world();
    let mut body = serde_json::Map::new();
    body.insert("action".into(), json!("gardens.manage"));
    body.insert("why".into(), json!("I run the sales Garden"));
    let r = crate::permission::routes::request_for(&w.b, "", &body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert!(r.status.starts_with("200"), "{v}");
    let id = v["id"].as_str().expect("request id").to_string();
    for (decision, word) in [("deny", "recommends Deny"), ("allow", "recommends Allow")] {
        let r = match answer(&w.me, json!({ "id": id, "decision": decision, "reason": "not its job" }).to_string().as_bytes()) {
            Ok(r) | Err(r) => r,
        };
        let out: Value = serde_json::from_str(&r.body).expect("json");
        assert!(r.status.starts_with("200"), "{out}");
        assert!(out["note"].as_str().expect("note").contains(word), "{out}");
        let req = crate::permission::store::get_by_display_id(&id).expect("read").expect("req");
        assert_eq!(req.state.as_str(), "pending", "still open for a person");
    }
    let notes = crate::permission::store::notes(&crate::permission::store::get_by_display_id(&id).expect("read").expect("req").id.as_str().to_string()).expect("notes");
    assert!(!notes.is_empty(), "its notes are on the card");
    let r = match answer(&w.me, json!({ "id": id, "decision": "always" }).to_string().as_bytes()) {
        Ok(r) | Err(r) => r,
    };
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
}

fn layer_count(path: &str) -> usize {
    k2_core::workspace::context_layers::list_layers(path).expect("layers").into_iter().filter(|l| l.path == core::OVERSIGHT_LAYER_PATH).count()
}

/// Turning an agent's switch on adds the oversight layer exactly once;
/// off leaves the layer and the person's edits alone; on again adds
/// nothing. Bite: drop the onboarding mark and the third step stacks a
/// second layer.
#[test]
fn turning_the_switch_on_adds_the_oversight_layer_once() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let _fence = fence_box::set(true);
    let _check = Check::offers(true);
    server(true);
    let (a, path) = seed(&e, "ova");
    set_fence(&a, true);
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "on" }));
    assert_eq!((s, v["contextLayerAdded"].as_bool()), (200, Some(true)), "{v}");
    assert_eq!(layer_count(&path), 1);
    let file = std::path::Path::new(&path).join(core::OVERSIGHT_LAYER_PATH);
    std::fs::write(&file, "ask me before anything with mail").expect("a person edits it");
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "off" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(layer_count(&path), 1, "off leaves the layer");
    assert_eq!(std::fs::read_to_string(&file).expect("kept"), "ask me before anything with mail");
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "on" }));
    assert_eq!((s, v["contextLayerAdded"].as_bool()), (200, Some(false)), "{v}");
    assert_eq!(layer_count(&path), 1, "never twice");
}

/// C-16 (Kessel on from the start): the Owner's setup step
/// turns the server switch and Kessel's on with one check and adds the
/// layer once; a server with no Kessel turns nothing on; an Admin login
/// can't take the step; nothing without the step turns it on.
#[test]
fn the_owner_setup_step_turns_kessel_on_once() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    crate::admin_agent::check::reset_for_tests();
    let _fence = fence_box::set(true);
    let _check = Check::offers(true);
    // No Kessel: nothing turns on.
    let (s, v) = call(routes::SETUP, Caller::Owner, true, json!({}));
    assert_eq!((s, code(&v)), (409, "admin_agent_setup_failed"), "{v}");
    assert!(!stored_server());
    let (k, path) = seed(&e, "kessel");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::orchestrator::record_kessel(&conn, &k, "Kessel", "owner", 1).expect("seat");
        k2_core::org_chart::store::set_agents_can_manage(&conn, &k, true).expect("org chart on");
    }
    assert!(!stored_server() && !stored_flag(&k), "nothing on before the Owner's step");
    let admin = login("adm", R::Admin);
    let (s, v) = call(routes::SETUP, admin.clone(), true, json!({}));
    assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{v}");
    // Refused by the setup step itself, before any owner check is asked
    // (the check's own owner rule is a second wall behind it).
    let step = super::super::routes::kessel_step(&admin);
    assert_eq!(step["error"]["code"], codes::OWNER_ONLY, "{step}");
    assert!(step["error"]["hint"].as_str().expect("hint").starts_with("only the server's owner turns"), "refused by the step, not the check: {step}");
    assert!(!stored_server() && !stored_flag(&k));
    let (s, v) = call(routes::SETUP, Caller::Owner, true, json!({}));
    assert_eq!(s, 200, "{v}");
    assert_eq!((v["adminAgent"]["on"].as_bool(), v["adminAgent"]["orgChartTurnedOff"].as_bool()), (Some(true), Some(true)), "{v}");
    assert!(stored_server() && stored_flag(&k), "both switches on");
    // The Steward (12-04): Kessel's fence is turned on in the same step.
    assert_eq!(v["adminAgent"]["fenced"], true, "{v}");
    assert!(crate::agent_isolation::is_fenced(&k), "Kessel is fenced");
    assert_eq!(layer_count(&path), 1, "the layer, once");
    let (s, _) = call(routes::SETUP, Caller::Owner, true, json!({}));
    assert_eq!(s, 200);
    assert_eq!(layer_count(&path), 1, "still once");
    assert!(presence::fake::last_prompt().is_some(), "Turning on asks for the Owner's password");
}

/// Kessel's setup line asks for the Owner's own password up
/// front (before Kessel is made): refused without it (a cancel), refused
/// for an Admin before any check, and passed with it. Bite: skip the check
/// in `kessel_confirm` and the cancel goes green.
#[test]
fn kessel_setup_asks_for_the_owners_password_before_anything_is_made() {
    let _e = env();
    let _on = core::prereqs::forced::set(true);
    crate::admin_agent::check::reset_for_tests();
    {
        let _c = Check::offers(false);
        let (_, err) = super::super::routes::kessel_confirm(&Caller::Owner, None).expect_err("cancelled");
        assert_eq!(err["error"]["code"], "confirm_failed", "{err}");
        assert_eq!(err["confirm"]["action"], presence::ADMIN_AGENTS, "the sheet asks with it: {err}");
    }
    let _c = Check::offers(true);
    let admin = login("adm", R::Admin);
    let (status, err) = super::super::routes::kessel_confirm(&admin, None).expect_err("an Admin");
    assert_eq!(status, 403, "{err}");
    assert_eq!(err["error"]["code"], codes::OWNER_ONLY, "{err}");
    let owner = login("own", R::Owner);
    let (status, err) = super::super::routes::kessel_confirm(&owner, None).expect_err("an Owner login with no password");
    assert_eq!(status, 403, "the sheet asks for the password: {err}");
    assert_eq!(err["error"]["code"], presence::CODE, "a login proves itself with its own password: {err}");
    super::super::routes::kessel_confirm(&Caller::Owner, None).expect("the owner's check passed");
    let p = presence::fake::last_prompt().expect("the check was shown");
    assert!(p.contains(&format!("let {} manage your other agents' permissions", k2_core::brand::SERVER_AGENT_NAME)), "the approved words: {p}");
    assert!(!stored_server(), "the confirm writes nothing");
    crate::admin_agent::check::reset_for_tests();
}

use crate::vault_routes::presence;

fn act_as(f: fn(&AdminAgentCaller, &[u8]) -> Result<CliResponse, CliResponse>, me: &AdminAgentCaller, body: Value) -> (u16, Value) {
    let r = match f(me, body.to_string().as_bytes()) {
        Ok(r) | Err(r) => r,
    };
    (r.status[..3].parse().expect("status"), serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("json: {}", r.body)))
}

fn enabled_heartbeats(path: &str) -> Vec<String> {
    k2_core::heartbeats::k2_heartbeat_list(path.to_string()).expect("list").into_iter().filter(|h| h.enabled).map(|h| h.name).collect()
}

/// §3.1 pause: a managed agent's heartbeats go off (a tightening, no
/// source needed), told to the owner; never another admin agent. Bite:
/// skip the heartbeat loop and `heartbeatsPaused` stays empty.
#[test]
fn pause_turns_a_managed_agents_heartbeats_off() {
    let w = world();
    let b_path = crate::sidecar_routes::workspace_by_id(&w.b).expect("b").path;
    k2_core::heartbeats::k2_heartbeat_add(b_path.clone(), "triage".into(), "daily".into(), r#"{"time":"07:00"}"#.into()).expect("a heartbeat");
    assert_eq!(enabled_heartbeats(&b_path), vec!["triage".to_string()]);
    let (s, v) = act_as(pause, &w.me, json!({ "workspace": w.b, "why": "it keeps failing its builds" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["heartbeatsPaused"], json!(["triage"]));
    assert!(enabled_heartbeats(&b_path).is_empty(), "off");
    assert!(notices_for(&w.b).iter().any(|t| t.contains("paused")), "told");
    let (c, _) = seed(&w._e, "cee");
    flag(&c, true);
    let (s, v) = act_as(pause, &w.me, json!({ "workspace": c, "why": "x" }));
    assert_eq!((s, code(&v)), (403, codes::TARGET_IS_ADMIN), "{v}");
    let (s, v) = act_as(pause, &w.me, json!({ "workspace": w.b }));
    assert_eq!((s, code(&v)), (400, "usage"), "a reason is required: {v}");
}

/// §3.1 hire: needs a source (its person or a rule), never inside or
/// around another agent's folder, never at a name a retire holds. Made,
/// it has no switches and is in the admin agent's lineage. Bite: drop the
/// nested check and the first refusal goes red.
#[test]
fn hire_makes_an_agent_with_no_switches_inside_the_guards() {
    let w = world();
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    let _hire = core::prereqs::forced_hire::set(true);
    let _f = fence_box::set(true);
    let inside = std::path::Path::new(&w.kes_path).join("helper").to_string_lossy().to_string();
    let (s, v) = act_as(super::hire, &w.me, json!({ "dir": inside, "why": "a helper", "source": "person" }));
    assert_eq!((s, code(&v)), (409, "admin_hire_nested"), "{v}");
    let dir = w._e.home.path().join(k2_core::hire::root::DEFAULT_ROOT_DIR).join("hired-one").to_string_lossy().to_string();
    let (s, v) = act_as(super::hire, &w.me, json!({ "dir": dir, "why": "a helper" }));
    assert_eq!((s, code(&v)), (400, code::SOURCE_REQUIRED), "{v}");
    let (s, v) = act_as(super::hire, &w.me, json!({ "dir": "relative/path", "why": "x", "source": "person" }));
    assert_eq!(s, 400, "{v}");
    let (s, v) = act_as(super::hire, &w.me, json!({ "dir": dir, "why": "a helper for the sales Garden", "source": "person" }));
    assert_eq!(s, 200, "{v}");
    let new_id = v["workspace"].as_str().expect("its id").to_string();
    assert!(!gardens(&new_id) && !k2_core::workspace::settings::agents_can_hire_agents(&new_id), "no switches");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(core::in_lineage_with(&conn, w.me.workspace_id(), &new_id), "its lineage");
        assert!(!core::agent_flag(&conn, &new_id).expect("read"), "never an admin agent");
    }
}

/// §3.1 retire: never forced; the folder and handle stay held (a hire at
/// that folder is refused) until the Owner releases them; an Admin login
/// can't. Bite: skip `reserve_name` and the held-name hire goes through.
#[test]
fn retire_holds_the_name_until_the_owner_releases_it() {
    let w = world();
    let ws = crate::sidecar_routes::workspace_by_id(&w.b).expect("b");
    let (s, v) = act_as(retire, &w.me, json!({ "workspace": w.b, "why": "its job is done" }));
    assert_eq!(s, 200, "{v}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(core::name_reserved(&conn, &ws.path, &ws.handle), "held");
    }
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    let _hire = core::prereqs::forced_hire::set(true);
    let _f = fence_box::set(true);
    let (s, v) = act_as(super::hire, &w.me, json!({ "dir": ws.path, "why": "again", "source": "person" }));
    assert_eq!((s, code(&v)), (409, "admin_hire_name_held"), "{v}");
    let admin = login("adm", R::Admin);
    let (s, v) = call(routes::RELEASE, admin, true, json!({ "name": ws.handle }));
    assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{v}");
    let (s, v) = call(routes::RELEASE, Caller::Owner, true, json!({ "name": ws.handle }));
    assert_eq!((s, v["released"].as_bool()), (200, Some(true)), "{v}");
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert!(!core::name_reserved(&conn, &ws.path, &ws.handle), "released");
}

/// §3.1 refresh: a loosening for the notice, so it needs a source; the
/// note is at most 200 characters; never another admin agent.
#[test]
fn refresh_needs_a_source_and_a_short_note() {
    let w = world();
    let (s, v) = act_as(refresh, &w.me, json!({ "workspace": w.b, "why": "it is stuck" }));
    assert_eq!((s, code(&v)), (400, code::SOURCE_REQUIRED), "{v}");
    let (s, v) = act_as(refresh, &w.me, json!({ "workspace": w.b, "why": "x", "source": "person", "note": "n".repeat(201) }));
    assert_eq!((s, code(&v)), (400, "note_too_long"), "{v}");
    let (c, _) = seed(&w._e, "cee");
    flag(&c, true);
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    let (s, v) = act_as(refresh, &w.me, json!({ "workspace": c, "why": "x", "source": "person" }));
    assert_eq!((s, code(&v)), (403, codes::TARGET_IS_ADMIN), "{v}");
}

/// The Steward (12-04): the org chart's people (membership, roles,
/// invites) are the hard-coded "never people" rule, outside the table:
/// refused with "that stays with your person", never a card, whatever the
/// table says; the chart's switch itself stays the table's. Bite: route one
/// of them to the table (drop it from `NEVER_PEOPLE_AND_SERVER` and add a
/// direct row) and this goes red.
#[test]
fn the_org_charts_people_stay_with_a_person() {
    for w in ["organization.membership", "organization.roles", "organization.invites"] {
        for dir in [Dir::On, Dir::Off] {
            assert_eq!(core::never(w, dir), Some(core::Never::PeopleAndServer), "{w} {dir:?}");
            assert_eq!(core::may(w, dir, core::Target::Managed, &[w.to_string()]), Decision::PersonOnly, "{w} {dir:?}");
            assert!(core::row_of(w).is_none(), "{w} is never a table row");
        }
        let r = person_only(w, Dir::On);
        assert_eq!(r.status, "403 Forbidden");
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["error"]["code"], codes::PERSON_ONLY);
        assert!(v["error"]["hint"].as_str().expect("hint").starts_with("that stays with your person"), "{v}");
        assert!(v.get("card").is_none() && v.get("filed").is_none(), "no card: {v}");
    }
    assert_eq!(core::may("access:org_chart_manage", Dir::On, core::Target::Managed, &[]), Decision::Apply, "the chart's switch is the table's");
}

/// The Steward (12-04): on a computer that can't fence, Kessel's setup
/// step is refused with the reason, before anything changes. Bite: let
/// `turn_on` go on without the fence check and this goes red.
#[test]
fn kessel_setup_is_refused_where_the_computer_cant_fence() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let _fence = fence_box::set(false);
    let _check = Check::offers(true);
    let (k, path) = seed(&e, "kessel");
    {
        let db = k2_core::db::shared();
        k2_core::orchestrator::record_kessel(&db.lock(), &k, "Kessel", "owner", 1).expect("seat");
    }
    let (s, v) = call(routes::SETUP, Caller::Owner, true, json!({}));
    assert_eq!((s, code(&v)), (409, codes::CANT_FENCE), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("can't fence"), "it says why: {v}");
    assert!(!stored_server() && !stored_flag(&k), "nothing on");
    assert_eq!(layer_count(&path), 0, "no layer");
}

/// The Steward (12-04): until a fenced hirer's hires are fenced (C-0.3),
/// the admin agent's hire is refused with a plain reason, before anything
/// is read or made. Bite: drop the C-0.3 check in `hire` and this goes red.
#[test]
fn hire_is_refused_until_a_fenced_hirers_hires_are_fenced() {
    let w = world();
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    let _hire = core::prereqs::forced_hire::set(false);
    let dir = w._e.home.path().join(k2_core::hire::root::DEFAULT_ROOT_DIR).join("not-yet").to_string_lossy().to_string();
    let before = records(&w.me).len();
    let (s, v) = act_as(super::hire, &w.me, json!({ "dir": dir, "why": "a helper", "source": "person" }));
    assert_eq!((s, code(&v)), (409, codes::HIRE_NOT_YET), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("ask your person to hire it"), "{v}");
    assert!(!std::path::Path::new(&dir).exists(), "nothing made");
    assert_eq!(records(&w.me).len(), before, "refused before anything");
}

/// The Steward's M1 (12-04): a rule allows only the change its scope
/// covers (switch, agent, direction); an "ask first" rule never allows a
/// loosening, whatever it names. Bite: let `rule_allows` ignore the scope
/// (any accepted rule) and the refusals go red.
#[test]
fn a_rule_allows_only_the_change_its_scope_covers() {
    let w = world();
    let (c, _) = seed(&w._e, "cee");
    let accepted = |text: &str, scope: core::Scope| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let id = core::propose_rule(&conn, w.me.workspace_id(), text, &scope, 1).expect("propose");
        assert!(core::decide_rule(&conn, w.me.workspace_id(), id, true, "owner", 2).expect("accept"));
        id
    };
    let ask = accepted("ask me first about gardens", core::Scope { effect: "ask".into(), switches: vec!["*".into()], agents: vec!["*".into()], direction: "both".into() });
    let sims = accepted("sims for c", allow("sim", &c, "on"));
    let gardens_b = accepted("gardens for b", allow("gardens_manage", &w.b, "on"));
    let gardens_off = accepted("gardens off only", allow("gardens_manage", &w.b, "off"));
    let set_g = |src: String, ws: &str| set_as(&w.me, json!({ "workspace": ws, "switch": "gardens_manage", "value": true, "why": "x", "source": src }));
    for (id, ws, why) in [(ask, &w.b, "an ask-first rule"), (sims, &w.b, "another switch"), (gardens_b, &c, "another agent"), (gardens_off, &w.b, "the other direction")] {
        let (s, v) = set_g(format!("policy:{id}"), ws);
        assert_eq!((s, code(&v)), (409, code::POLICY_UNKNOWN), "{why}: {v}");
    }
    assert!(!gardens(&w.b) && !gardens(&c), "nothing changed");
    let (s, v) = set_g(format!("policy:{gardens_b}"), &w.b);
    assert_eq!(s, 200, "the rule's own change: {v}");
    assert!(gardens(&w.b));
    // A scope that names no switch, or an effect that isn't allow/ask, is
    // never stored.
    let bad = core::Scope { effect: "maybe".into(), switches: vec!["sim".into()], agents: vec!["*".into()], direction: "on".into() };
    assert!(bad.check(|_| true).is_err());
    assert!(core::Scope { effect: "allow".into(), switches: vec![], agents: vec!["*".into()], direction: "on".into() }.check(|_| true).is_err());
}

/// The Steward's S2 (12-04): only the agent's own person counts as its
/// person: the owner when it has no principal, else exactly its principal
/// login; never a guest or another login (card answers and widget posts
/// never reach this check: only the compose arm asks). Bite: let any login
/// count and this goes red.
#[test]
fn only_the_agents_own_person_counts_as_its_person() {
    use k2_core::overlay::doc::PostAuthor;
    let e = env();
    let (a, _) = seed(&e, "per");
    login("own", R::Owner);
    login("adm", R::Admin);
    login("mem", R::Member);
    let author = |kind: &str, login: &str| PostAuthor { kind: kind.into(), login: login.into(), name: None };
    let is = |p: &PostAuthor| provenance::is_agents_person(&a, Some(p));
    assert!(is(&author("owner", "owner")), "the owner token, no principal");
    assert!(is(&author("user", "own")), "an Owner login, no principal");
    assert!(!is(&author("user", "adm")), "an Admin isn't its person");
    assert!(!is(&author("user", "mem")), "a Member isn't its person");
    assert!(!is(&author("guest", "own")), "a guest never is");
    assert!(!provenance::is_agents_person(&a, None), "no author: never");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET principal_login = 'mem' WHERE id = ?1", [&a]).expect("principal");
    }
    assert!(is(&author("user", "mem")), "its principal is its person");
    assert!(!is(&author("user", "own")), "with a principal, only the principal");
    assert!(!is(&author("owner", "owner")), "with a principal, not the owner token");
}

/// The Steward (12-05): a `kind: system` row (K2's own line, such as the
/// bypass stop notice posted as login `k2`) is never the agent's person,
/// even with a principal named `k2`; and one typed in after the person's
/// words means the person no longer spoke last, so it never authorises a
/// loosening. Bite: count system rows as the person and this goes red.
#[test]
fn a_system_row_never_authorises_a_loosening() {
    use k2_core::overlay::doc::{PostAuthor, AUTHOR_SYSTEM};
    let w = world();
    let system = PostAuthor { kind: AUTHOR_SYSTEM.into(), login: "k2".into(), name: None };
    assert!(!provenance::is_agents_person(&w.b, Some(&system)), "K2's own line");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET principal_login = 'k2' WHERE id = ?1", [&w.b]).expect("principal");
    }
    assert!(!provenance::is_agents_person(&w.b, Some(&system)), "not even with a principal named k2");
    // The person's words, then K2's notice typed in after them.
    provenance::set_for_tests(w.me.session_id(), Input::Person { msg: "m1".into() });
    provenance::note(w.me.session_id(), false);
    let (s, v) = set_as(&w.me, json!({ "workspace": w.b, "switch": "gardens_manage", "value": true, "why": "x", "source": "person" }));
    assert_eq!((s, code(&v)), (409, code::SOURCE_NOT_PERSON), "{v}");
    assert!(!gardens(&w.b), "nothing changed");
}

/// The Steward (12-05): Kessel's setup, like the one-agent switch, puts a
/// rule accepted in an earlier turn back to proposed, so running setup
/// again never brings an old broad rule back live unseen. Bite: drop the
/// reshow in `setup::turn_on` and this goes red.
#[test]
fn kessel_setup_puts_earlier_accepted_rules_back_to_proposed() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let _fence = fence_box::set(true);
    crate::admin_agent::check::reset_for_tests();
    let (k, _path) = seed(&e, "kessel");
    let id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::orchestrator::record_kessel(&conn, &k, "Kessel", "owner", 1).expect("seat");
        let broad = core::Scope { effect: "allow".into(), switches: vec!["*".into()], agents: vec!["*".into()], direction: "on".into() };
        let id = core::add_rule(&conn, &k, "Anything for anyone", &broad, "owner", 2).expect("an accepted rule");
        assert!(core::rule_accepted(&conn, &k, id), "accepted before setup");
        id
    };
    let done = super::super::setup::turn_on("owner", &crate::permission::actions::Answerer::OwnerToken).expect("setup");
    assert_eq!(done.workspace_id, k);
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert!(!core::rule_accepted(&conn, &k, id), "back to proposed: a person sees it again");
    assert!(!core::rule_allows(&conn, &k, id, "sim", "w-any", true), "it allows nothing until accepted again");
    let rule = core::rules_of(&conn, &k, true).expect("rules").into_iter().find(|r| r.id == id).expect("the rule");
    assert_eq!(rule.state, "proposed");
}
