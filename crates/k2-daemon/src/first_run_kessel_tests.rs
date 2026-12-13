//! Kessel at first run, and the Chief of Staff (prd-setup-checklist-v1 §10,
//! `kessel-first-run-contract.md`): the four routes on a temp home and a
//! per-thread database. Agent sessions are built as the dispatcher's
//! classifier builds them (`sidecar_routes::Caller`). Fail loudly.

use std::collections::HashMap;

use k2_core::hire::starter_permissions::{standing_switch, CHIEF_OF_STAFF_STARTER_PERMISSIONS, KESSEL_STARTER_PERMISSIONS};
use serde_json::{json, Value};

use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};

/// The agent folder `path` is `<…>/<cli>-agents/<name>`, compared by parts: the
/// path is native (backslashes on Windows).
fn under_agents(path: &str, name: &str) -> bool {
    std::path::Path::new(path).ends_with(std::path::Path::new(k2_core::hire::root::DEFAULT_ROOT_DIR).join(name))
}

struct Env {
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
}

/// A temp home and database with `kesselFirstRun` as given, and these tools
/// signed in.
fn env(flag: bool, tools: &[&str]) -> Env {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    k2_core::app_settings::update(json!({ "kesselFirstRun": flag })).expect("flag");
    for t in tools {
        sign_in(t);
    }
    TEST_LAUNCHES.lock().clear();
    Env { _db: db, _home: home }
}

fn sign_in(tool: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO llm_accounts (id, tool, label, kind, created_at, state) VALUES (?1, ?2, 'work', 'subscription', 1, 'signed_in')",
        rusqlite::params![format!("acct-{tool}"), tool],
    )
    .expect("sign in");
}

fn login(name: &str, role: k2_core::connect_users::Role) -> Actor {
    k2_core::connect_users::add_user(name, "password123").expect("add");
    if role != k2_core::connect_users::Role::Member {
        k2_core::connect_users::set_role(name, role).expect("role");
    }
    Actor::login(name)
}

/// The launch took the agent's hello from its template lock: nothing is
/// pending there, and the start hook every new chat session passes
/// (`template_hello::launch_hello`) sends nothing more.
fn assert_hello_taken(path: &str, workspace_id: &str) {
    let lock = k2_core::hire::template::lock::read(path).expect("read the lock").expect("a template lock");
    assert!(lock.hello_pending.is_none() && lock.hello_sent_at.is_some(), "{lock:?}");
    assert!(!crate::template_hello::launch_hello(workspace_id), "the chat's start sends no second hello");
}

/// A launch that fails (the chat doesn't start, or the hello isn't typed
/// in) leaves the hello pending, so the next start sends it, once.
#[test]
fn a_failed_launch_leaves_the_hello_for_the_next_start() {
    for fail in [TestFail::Start, TestFail::Delivery] {
        let _e = env(true, &["codex"]);
        TEST_FAIL.with(|f| f.set(Some(fail)));
        let r = post(KESSEL_PATH, json!({ "tool": "codex" }), &Actor::owner_token());
        TEST_FAIL.with(|f| f.set(None));
        assert_eq!(r.status, "200 OK", "{fail:?}: {}", r.body);
        let out = json_of(&r);
        let (id, path) = (out["workspaceId"].as_str().expect("id").to_string(), out["path"].as_str().expect("path").to_string());
        let lock = k2_core::hire::template::lock::read(&path).expect("read the lock").expect("a template lock");
        assert!(lock.hello_pending.as_deref().is_some_and(|h| h.contains("first start")) && lock.hello_sent_at.is_none(), "{fail:?}: {lock:?}");
        let before = crate::template_hello::TEST_HELLOS.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|(h, _, _)| *h == out["handle"]).count();
        assert!(crate::template_hello::launch_hello(&id), "{fail:?}: the next start sends it");
        assert!(!crate::template_hello::launch_hello(&id), "{fail:?}: once");
        let after = crate::template_hello::TEST_HELLOS.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|(h, _, _)| *h == out["handle"]).count();
        assert_eq!(after - before, 1, "{fail:?}");
        assert_hello_taken(&path, &id);
    }
}

fn json_of(r: &CliResponse) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{}: {e}: {}", r.status, r.body))
}

fn code(r: &CliResponse) -> String {
    json_of(r)["error"]["code"].as_str().unwrap_or_else(|| panic!("a code: {} {}", r.status, r.body)).to_string()
}

fn post(path: &str, body: Value, actor: &Actor) -> CliResponse {
    handle(true, path, body.to_string().as_bytes(), actor)
}

fn status_for(actor: &Actor) -> Value {
    let r = handle(false, STATUS_PATH, b"", actor);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    json_of(&r)
}

fn default_agent(id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT default_agent FROM projects WHERE id = ?1", [id], |r| r.get(0)).expect("project")
}

fn agent_mode(id: &str) -> (String, i64) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT agent_mode, agent_enabled FROM projects WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).expect("project")
}

/// Kessel made by the owner token: `(workspace id, path, handle)`.
fn make_kessel() -> (String, String, String) {
    let r = post(KESSEL_PATH, json!({ "tool": "codex" }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_of(&r);
    // Made with its switches off; the owner turns them on with one confirm.
    turn_on(&v, Caller::Owner, "owner");
    (
        v["workspaceId"].as_str().expect("id").to_string(),
        v["path"].as_str().expect("path").to_string(),
        v["handle"].as_str().expect("handle").to_string(),
    )
}

/// 0.47.0: the setup turns the switches on itself, so there is no
/// `turnOnRequest` to send; one from an older answer is sent as before.
fn turn_on(made: &Value, caller: Caller, stamp: &str) {
    if made.get("turnOnRequest").is_none() {
        return;
    }
    let r = crate::agent_access::batch::turn_on_from_answer(made, caller, stamp);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(json_of(&r)["ok"], json!(true), "{}", r.body);
}

/// Kessel's pinned chat, as the dispatcher classifies its passport.
fn kessel_session(kessel: &str) -> Caller {
    Caller::Agent(AgentCaller { project_id: kessel.to_string(), map_key: Some(kessel.to_string()), args: Vec::new(), sandboxed: false })
}

fn cos_body() -> Vec<u8> {
    json!({ "name": "Max", "about": "Runs a small bakery", "tool": "codex" }).to_string().into_bytes()
}

fn on(id: &str, action: &str) -> bool {
    crate::first_run_grants::switch_on(id, standing_switch(action).expect("standing"))
}

#[test]
fn every_kessel_route_is_404_with_the_flag_off_and_the_status_carries_nothing_of_kessel() {
    let _e = env(false, &["codex"]);
    for p in [KESSEL_PATH, COS_START_PATH, OFFER_DISMISS_PATH] {
        let r = post(p, json!({}), &Actor::owner_token());
        assert_eq!((r.status, code(&r).as_str()), ("404 Not Found", "kessel_first_run_off"), "{p}");
    }
    let r = handle_chief_of_staff(&cos_body(), &kessel_session("w-any"));
    assert_eq!((r.status, code(&r).as_str()), ("404 Not Found", "kessel_first_run_off"));
    let v = status_for(&Actor::owner_token());
    for k in ["offer", "kessel", "kesselDefaults"] {
        assert!(v.get(k).is_none(), "{k}: {v}");
    }
    let ids: Vec<&str> = v["rows"].as_array().expect("rows").iter().map(|r| r["id"].as_str().expect("id")).collect();
    assert!(ids.contains(&"first_agent") && !ids.contains(&"chief_of_staff"), "{ids:?}");
}

#[test]
fn the_kessel_route_makes_the_seat_workspace_harness_pinned_chat_cards_and_grants() {
    let _e = env(true, &["codex"]);
    let mut rx = crate::session_events::sender().subscribe();
    let v = status_for(&Actor::owner_token());
    assert_eq!(v["offer"], json!("meet_kessel"), "{v}");
    assert_eq!(v["kessel"], Value::Null);
    assert!(under_agents(v["kesselDefaults"]["path"].as_str().expect("path"), "kessel"), "{v}");

    let r = post(KESSEL_PATH, json!({ "tool": "codex" }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let id = out["workspaceId"].as_str().expect("id").to_string();
    let path = out["path"].as_str().expect("path").to_string();
    // 0.47.0 (as in 0.46.19): made with its switches on, nothing left off.
    assert!(out.get("turnOnRequest").is_none(), "{out}");
    assert_eq!(out["name"], json!("Kessel"));
    assert!(under_agents(&path, "kessel"), "{path}");

    // The seat, the harness and pinned chat.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let seat = k2_core::orchestrator::live_kessel(&conn).expect("seat").expect("live");
        assert_eq!((seat.workspace_id.as_str(), seat.name.as_str()), (id.as_str(), "Kessel"));
        assert_eq!(k2_core::orchestrator::load(&conn).expect("row").expect("row").created_by.as_deref(), Some("owner"));
    }
    assert_eq!(default_agent(&id).as_deref(), Some("codex"), "the harness");
    assert_eq!(agent_mode(&id), ("custom".to_string(), 1), "pinned chat on");
    // Its own cards switch, and every Kessel starter switch (the owner holds all).
    assert!(k2_core::workspace::settings::agents_can_request_permissions(&id), "Let this agent ask for permission");
    let mut want = KESSEL_STARTER_PERMISSIONS.to_vec();
    want.push("chat.refresh");
    for a in &want {
        assert!(on(&id, a), "{a} on for Kessel");
    }
    // The launch with its first-start hello.
    let launches = TEST_LAUNCHES.lock().clone();
    assert_eq!(launches.len(), 1, "{launches:?}");
    assert!(launches[0].1.as_deref().is_some_and(|h| h.contains("first start")), "{launches:?}");
    // Sent once: the launch took it from the lock, so the chat's start (the
    // template hello's start hook) finds nothing left to send.
    assert_hello_taken(&path, &id);
    // Events: first_run_changed to everyone, and projects_changed.
    let (mut changed, mut projects) = (false, false);
    while let Ok(ev) = rx.try_recv() {
        match ev {
            crate::session_events::SessionEvent::FirstRunChanged { person: None } => changed = true,
            crate::session_events::SessionEvent::ProjectsChanged {} => projects = true,
            _ => {}
        }
    }
    assert!(changed && projects, "first_run_changed {changed}, projects_changed {projects}");

    // The status now names Kessel; the offer is gone; a second call is 409.
    let v = status_for(&Actor::owner_token());
    assert_eq!(v["offer"], Value::Null);
    assert_eq!(v["kessel"]["workspaceId"], json!(id));
    let r = post(KESSEL_PATH, json!({ "tool": "codex" }), &Actor::owner_token());
    assert_eq!((r.status, code(&r).as_str()), ("409 Conflict", "kessel_exists"));
}

#[test]
fn an_admin_creator_leaves_out_organization_manage_and_kessel_asks_an_owner_for_it() {
    let _e = env(true, &["claude"]);
    let julie = login("julie", k2_core::connect_users::Role::Admin);
    // No tool given: the server default (claude), which is signed in.
    let r = post(KESSEL_PATH, json!({}), &julie);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let id = out["workspaceId"].as_str().expect("id").to_string();
    assert_eq!(default_agent(&id).as_deref(), Some("claude"));
    let left = out["permissions"]["left"].as_array().expect("left");
    assert!(left.contains(&json!({ "action": "organization.manage", "reason": "owner_floor" })), "{out}");
    turn_on(&out, Caller::Login { username: "julie".into() }, "connect:julie");
    assert!(!on(&id, "organization.manage"), "an Admin can't give an Owner-floor switch");
    for a in KESSEL_STARTER_PERMISSIONS.iter().filter(|a| **a != "organization.manage") {
        assert!(on(&id, a), "{a} granted by an Admin");
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert_eq!(k2_core::orchestrator::load(&conn).expect("row").expect("row").created_by.as_deref(), Some("login:julie"));
}

#[test]
fn kessel_needs_a_signed_in_tool_and_an_admin_or_better() {
    let _e = env(true, &["codex"]);
    for (body, want) in [
        (json!({ "tool": "grok" }), "tool_not_signed_in"),
        (json!({ "tool": "gemini" }), "usage"),
        (json!({ "tool": 3 }), "usage"),
        (json!({ "name": "x".repeat(MAX_NAME + 1) }), "usage"),
    ] {
        let r = post(KESSEL_PATH, body.clone(), &Actor::owner_token());
        assert_eq!((r.status, code(&r).as_str()), ("400 Bad Request", want), "{body}");
    }
    let anna = login("anna", k2_core::connect_users::Role::Member);
    let r = post(KESSEL_PATH, json!({ "tool": "codex" }), &anna);
    assert_eq!((r.status, code(&r).as_str()), ("403 Forbidden", "role_required"), "a Member");
    let r = post(COS_START_PATH, json!({}), &anna);
    assert_eq!(r.status, "403 Forbidden", "a Member on start");
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert_eq!(k2_core::orchestrator::load(&conn).expect("seat"), None, "nothing was seated");
}

#[test]
fn the_offer_is_dismissed_per_person() {
    let _e = env(true, &["codex"]);
    let julie = login("julie", k2_core::connect_users::Role::Admin);
    let r = post(OFFER_DISMISS_PATH, json!({}), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(json_of(&r)["offer"], Value::Null, "the owner said not now");
    assert_eq!(status_for(&julie)["offer"], json!("meet_kessel"), "julie didn't");
    let anna = login("anna", k2_core::connect_users::Role::Member);
    assert_eq!(status_for(&anna)["offer"], Value::Null, "a Member never gets it");
}

#[test]
fn start_posts_into_kessels_thread_as_the_caller() {
    let _e = env(true, &["codex"]);
    let julie = login("julie", k2_core::connect_users::Role::Admin);
    let r = post(COS_START_PATH, json!({}), &julie);
    assert_eq!((r.status, code(&r).as_str()), ("409 Conflict", "needs_kessel"));
    let (kessel, _, handle) = make_kessel();
    // Kessel's pinned chat (its launch would pin it).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let conv = uuid::Uuid::new_v4().to_string();
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &kessel, None, Some(&conv), "codex", "system", "running")
            .expect("pin");
    }
    let r = post(COS_START_PATH, json!({}), &julie);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(json_of(&r)["workspaceId"], json!(kessel));
    let q: HashMap<String, String> = [("addr".to_string(), handle.clone())].into();
    let t: Value = serde_json::from_str(&crate::overlay_routes::dispatch("/cli/thread", &q).expect("thread").body).expect("json");
    let items = t["items"].as_array().unwrap_or_else(|| panic!("items: {t}"));
    let item = items
        .iter()
        .find(|i| i["doc"]["body"].as_str().is_some_and(|b| b.starts_with(COS_START_TEXT)))
        .unwrap_or_else(|| panic!("the start message: {t}"));
    assert_eq!(item["doc"]["author"]["login"], json!("julie"), "posted as the caller: {item}");
}

/// The seat-only route: only Kessel's own pinned chat. Every other caller
/// gets `kessel_session_only`, and nothing is made.
#[test]
fn the_chief_of_staff_route_refuses_everyone_but_kessels_pinned_chat() {
    let _e = env(true, &["codex"]);
    let (kessel, _, _) = make_kessel();
    let other = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('w-other', 'other', '/tmp/kessel-other')", []).expect("other");
        "w-other".to_string()
    };
    let refused = [
        ("another agent", Caller::Agent(AgentCaller { project_id: other.clone(), map_key: Some(other.clone()), args: vec![], sandboxed: false })),
        ("Kessel's own sidecar", Caller::Agent(AgentCaller { project_id: kessel.clone(), map_key: Some("tab-pg1".into()), args: vec![], sandboxed: false })),
        ("a gone session", Caller::Agent(AgentCaller { project_id: kessel.clone(), map_key: None, args: vec![], sandboxed: false })),
        ("a sandboxed Kessel", Caller::Agent(AgentCaller { project_id: kessel.clone(), map_key: Some(kessel.clone()), args: vec![], sandboxed: true })),
        ("a shell tab", Caller::Shell { project_id: kessel.clone() }),
        ("a login", Caller::Login { username: "julie".into() }),
        ("the owner token", Caller::Owner),
        ("an API key", Caller::WrongCredential),
        ("no credential", Caller::Invalid),
    ];
    for (who, caller) in refused {
        let r = handle_chief_of_staff(&cos_body(), &caller);
        assert_eq!((r.status, code(&r).as_str()), ("403 Forbidden", "kessel_session_only"), "{who}");
    }
    // A person through the person arm, too.
    let r = post(COS_PATH, json!({ "name": "Max", "about": "x", "tool": "codex" }), &Actor::owner_token());
    assert_eq!((r.status, code(&r).as_str()), ("403 Forbidden", "kessel_session_only"), "the owner token's arm");
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert_eq!(k2_core::orchestrator::live_chief_of_staff(&conn).expect("seat"), None, "nothing was made");
}

/// The classifier the dispatcher uses: an API key and an app pass are the
/// wrong credential, the owner token is the owner, a login is a login.
#[test]
fn the_dispatcher_classifies_keys_logins_and_the_owner_token() {
    let _e = env(true, &[]);
    let classify = |q: &str| crate::sidecar_routes::caller_from_tcp(COS_PATH, q, None, "owner-tok");
    assert_eq!(classify("token=owner-tok"), Caller::Owner);
    assert_eq!(classify("token=k2sk_abc123"), Caller::WrongCredential, "an API key");
    assert_eq!(classify("token=k2skn_abc123"), Caller::WrongCredential, "an app pass");
    k2_core::connect_users::add_user("julie", "password123").expect("add");
    let s = k2_core::connect_users::create_session("julie");
    assert_eq!(classify(&format!("token={s}")), Caller::Login { username: "julie".into() });
    assert!(crate::session_token::is_agent_verb(COS_PATH), "a passport reaches the handler");
}

#[test]
fn kessels_pinned_chat_hires_the_chief_of_staff_with_only_what_kessel_holds() {
    let _e = env(true, &["codex"]);
    let (kessel, kessel_path, kessel_handle) = make_kessel();
    // Kessel lost one of its switches since: it can't pass that one on.
    k2_core::workspace::settings::set_agents_can_refresh_chat(&kessel, false).expect("off");
    TEST_LAUNCHES.lock().clear();
    let mut rx = crate::session_events::sender().subscribe();

    let r = handle_chief_of_staff(br#"{"name": "Max", "about": "Runs a small bakery", "tool": "grok"}"#, &kessel_session(&kessel));
    assert_eq!((r.status, code(&r).as_str()), ("400 Bad Request", "tool_not_signed_in"));
    let r = handle_chief_of_staff(br#"{"name": "Max", "tool": "codex"}"#, &kessel_session(&kessel));
    assert_eq!((r.status, code(&r).as_str()), ("400 Bad Request", "usage"), "all three asked first");

    let r = handle_chief_of_staff(&cos_body(), &kessel_session(&kessel));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let cos = out["workspaceId"].as_str().expect("id").to_string();
    let cos_path = out["path"].as_str().expect("path").to_string();
    assert_eq!(out["name"], json!("Max"));
    assert!(under_agents(&cos_path, "max"), "{cos_path}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert_eq!(k2_core::orchestrator::live_chief_of_staff(&conn).expect("seat").expect("live").workspace_id, cos, "recorded");
        // Connected to Kessel.
        let rel = k2_core::db::schema::WorkspaceRelation::list_for_source(&conn, &kessel).expect("relations");
        assert!(rel.iter().any(|r| r.target_project_id == cos), "Kessel → Max: {rel:?}");
    }
    assert_eq!(default_agent(&cos).as_deref(), Some("codex"));
    assert_eq!(agent_mode(&cos), ("custom".to_string(), 1), "pinned chat on");
    assert!(k2_core::workspace::settings::agents_can_request_permissions(&cos), "its cards switch");
    assert!(k2_core::workspace::settings::get_agents_can_create_connections(&cos_path), "per-workspace connections on");
    // Only what Kessel holds: chat.refresh stays a card ask. Compute is
    // never passed on by an agent (T3): the Chief of Staff asks for it.
    assert!(!on(&cos, "chat.refresh"));
    assert!(!on(&cos, "compute.use"), "compute isn't passed on, though Kessel holds it");
    assert!(on(&kessel, "compute.use"));
    assert_eq!(
        out["permissions"]["left"],
        json!([{ "action": "compute.use", "reason": "not_passable" }, { "action": "chat.refresh", "reason": "hirer_lacks" }])
    );
    for a in CHIEF_OF_STAFF_STARTER_PERMISSIONS.iter().filter(|a| **a != "compute.use") {
        assert!(on(&cos, a), "{a} passed on");
    }
    assert!(!on(&cos, "organization.manage") && !on(&cos, "gardens.manage"), "nothing beyond its set");
    // The charter: what they do and Kessel's handle, filled in.
    let role = std::fs::read_to_string(k2_core::workspace::agent_identity::persona_md_in(
        k2_core::workspace::agent_identity::workspace_agent_path(&cos_path),
    ))
    .expect("ROLE.md");
    assert!(role.contains("Runs a small bakery") && role.contains(&format!("k2 msg {kessel_handle}")), "{role}");
    // Launched with its hello; events sent.
    let launches = TEST_LAUNCHES.lock().clone();
    assert_eq!(launches.iter().map(|(h, _)| h.as_str()).collect::<Vec<_>>(), vec!["max"], "{launches:?}");
    assert!(launches[0].1.is_some());
    assert_hello_taken(&cos_path, &cos);
    let mut events = (false, false);
    while let Ok(ev) = rx.try_recv() {
        match ev {
            crate::session_events::SessionEvent::FirstRunChanged { person: None } => events.0 = true,
            crate::session_events::SessionEvent::ProjectsChanged {} => events.1 = true,
            _ => {}
        }
    }
    assert!(events.0 && events.1, "{events:?}");
    // The row is done; a second hire is 409; Kessel's own folder is never reused.
    let v = status_for(&Actor::owner_token());
    let row = v["rows"].as_array().expect("rows").iter().find(|r| r["id"] == json!("chief_of_staff")).cloned().expect("row");
    assert_eq!(row, json!({ "id": "chief_of_staff", "state": "done", "opens": "kessel_thread_cos" }));
    let r = handle_chief_of_staff(&cos_body(), &kessel_session(&kessel));
    assert_eq!((r.status, code(&r).as_str()), ("409 Conflict", "chief_of_staff_exists"));
    assert!(std::path::Path::new(&kessel_path).is_dir());
}

/// prd-agent-templates-v1 T3: Kessel hiring the Chief of Staff follows the
/// reach rule like any hire. The owner made Kessel with its cards switch
/// (the owner may give anything); with Kessel's own switch off, the Chief
/// of Staff doesn't get it, and a starter switch Kessel lost stays off too.
#[test]
fn kessel_passes_on_cards_and_switches_only_while_it_holds_them() {
    let _e = env(true, &["codex"]);
    let (kessel, _, _) = make_kessel();
    assert!(k2_core::workspace::settings::agents_can_request_permissions(&kessel), "the owner gave Kessel its cards switch");
    k2_core::workspace::settings::set_agents_can_request_permissions(&kessel, false).expect("off");
    k2_core::workspace::settings::set_agents_can_hire_agents(&kessel, false).expect("off");
    TEST_LAUNCHES.lock().clear();
    let r = handle_chief_of_staff(&cos_body(), &kessel_session(&kessel));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let cos = out["workspaceId"].as_str().expect("id").to_string();
    assert!(!k2_core::workspace::settings::agents_can_request_permissions(&cos), "no cards switch Kessel doesn't hold");
    assert_eq!(out["permissions"]["cards"], json!(false), "{out}");
    assert!(!on(&cos, "agents.hire"), "a switch Kessel lost stays off");
    let left = out["permissions"]["left"].as_array().expect("left");
    assert!(left.contains(&json!({ "action": "agents.hire", "reason": "hirer_lacks" })), "{out}");
    for a in CHIEF_OF_STAFF_STARTER_PERMISSIONS.iter().filter(|a| !matches!(**a, "agents.hire" | "compute.use")) {
        assert!(on(&cos, a), "{a}: Kessel still holds it, so it passes on");
    }
}

#[test]
fn a_kessel_folder_already_there_is_409_folder_exists_not_a_crash() {
    let _e = env(true, &["codex"]);
    let root = k2_core::hire::root::hire_root().expect("root");
    // Someone's folder (an empty one that isn't a workspace is adopted).
    std::fs::create_dir_all(root.join("kessel")).expect("someone's folder");
    std::fs::write(root.join("kessel").join("notes.txt"), "mine").expect("someone's file");
    let r = post(KESSEL_PATH, json!({ "tool": "codex" }), &Actor::owner_token());
    assert_eq!((r.status, code(&r).as_str()), ("409 Conflict", "folder_exists"), "{}", r.body);
    assert!(json_of(&r)["error"]["hint"].as_str().expect("hint").contains("another handle"));
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "handle": "kesselb" }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "another handle works: {}", r.body);
}

/// Another agent (not Kessel) registered with `handle`, in a folder of its own.
fn other_agent_holding(id: &str, handle: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?3)",
        rusqlite::params![id, format!("/tmp/{id}-elsewhere"), handle],
    )
    .expect("other agent");
}

#[test]
fn kessel_taken_by_another_agent_makes_kessel_as_kessel5() {
    let _e = env(true, &["codex"]);
    other_agent_holding("w-fan", "kessel");
    let v = status_for(&Actor::owner_token());
    assert_eq!(v["kesselDefaults"]["handle"], json!("kessel5"), "{v}");
    assert!(under_agents(v["kesselDefaults"]["path"].as_str().expect("path"), "kessel5"), "{v}");
    assert_eq!(v["kesselDefaults"]["name"], json!("Kessel"));
    // The sheet sends its prefilled handle back: still the default.
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "handle": "kessel5" }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    assert_eq!(out["name"], json!("Kessel"));
    assert_eq!(out["handle"], json!("kessel5"), "{out}");
    assert!(under_agents(out["path"].as_str().expect("path"), "kessel5"), "{out}");
}

#[test]
fn kessel_left_out_with_kessel_taken_is_kessel5_too() {
    let _e = env(true, &["codex"]);
    other_agent_holding("w-fan", "kessel");
    let (_, path, handle) = make_kessel();
    assert_eq!(handle, "kessel5");
    assert!(under_agents(&path, "kessel5"), "{path}");
}

#[test]
fn handle_kessel_with_kessel_taken_is_the_default_so_kessel5() {
    let _e = env(true, &["codex"]);
    other_agent_holding("w-fan", "kessel");
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "handle": "kessel" }), &Actor::owner_token());
    assert_eq!((r.status, json_of(&r)["handle"].clone()), ("200 OK", json!("kessel5")), "{}", r.body);
}

#[test]
fn kessel_and_kessel5_both_taken_is_409_kessel_handle_taken_and_nothing_is_made() {
    let _e = env(true, &["codex"]);
    other_agent_holding("w-fan", "kessel");
    other_agent_holding("w-fan5", "kessel5");
    let before = workspaces();
    for body in [json!({ "tool": "codex" }), json!({ "tool": "codex", "handle": "kessel" })] {
        let r = post(KESSEL_PATH, body, &Actor::owner_token());
        assert_eq!((r.status, code(&r).as_str()), ("409 Conflict", "kessel_handle_taken"), "{}", r.body);
        let hint = json_of(&r)["error"]["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("kessel and kessel5") && hint.contains("--handle"), "{hint}");
    }
    assert_eq!(workspaces(), before, "nothing made");
    assert!(matches!(seat_kessel(), Ok(None)), "no Kessel seated");
    // A handle the person chose still works.
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "handle": "kay" }), &Actor::owner_token());
    assert_eq!((r.status, json_of(&r)["handle"].clone()), ("200 OK", json!("kay")), "{}", r.body);
}

#[test]
fn an_explicit_taken_handle_is_refused_as_before_with_no_fallback() {
    let _e = env(true, &["codex"]);
    let root = k2_core::hire::root::hire_root().expect("root");
    let ops = root.join("ops").to_string_lossy().into_owned();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('w-ops', 'Ops', ?1, 'ops')", [&ops]).expect("ops");
    }
    let before = workspaces();
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "handle": "ops" }), &Actor::owner_token());
    assert_eq!((r.status, code(&r).as_str()), ("409 Conflict", "folder_in_use"), "{}", r.body);
    assert_eq!(workspaces(), before, "no fallback was made");
}

#[test]
fn a_chief_of_staff_named_like_kessels_folder_is_refused() {
    let _e = env(true, &["codex"]);
    let (kessel, _, _) = make_kessel();
    let r = handle_chief_of_staff(br#"{"name": "Kessel", "about": "x", "tool": "codex"}"#, &kessel_session(&kessel));
    assert_eq!((r.status, code(&r).as_str()), ("409 Conflict", "folder_in_use"));
}

#[test]
fn deleting_kessels_workspace_clears_the_seat_and_the_offer_comes_back_and_kessel_is_made_again_in_place() {
    let _e = env(true, &["codex"]);
    let (kessel, kessel_path, _) = make_kessel();
    let v = status_for(&Actor::owner_token());
    let row = v["rows"].as_array().expect("rows").iter().find(|r| r["id"] == json!("chief_of_staff")).cloned().expect("row");
    assert_eq!(row["opens"], json!("kessel_thread_cos"));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("DELETE FROM projects WHERE id = ?1", [&kessel]).expect("delete");
    }
    let v = status_for(&Actor::owner_token());
    assert_eq!(v["kessel"], Value::Null, "{v}");
    assert_eq!(v["offer"], json!("meet_kessel"));
    let row = v["rows"].as_array().expect("rows").iter().find(|r| r["id"] == json!("chief_of_staff")).cloned().expect("row");
    assert_eq!(row, json!({ "id": "chief_of_staff", "state": "todo", "opens": "kessel_sheet", "note": "needs_kessel" }));
    // Kessel's old session can't hire any more.
    let r = handle_chief_of_staff(&cos_body(), &kessel_session(&kessel));
    assert_eq!((r.status, code(&r).as_str()), ("403 Forbidden", "kessel_session_only"));
    // Meet Kessel again: its old folder is the `kessel` template's (its lock says
    // so), so Kessel is made again in place, with its hello.
    TEST_LAUNCHES.lock().clear();
    let r = post(KESSEL_PATH, json!({ "tool": "codex" }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let again = json_of(&r);
    // The same folder, however each answer spells it: under a temp dir
    // that sits behind a link (macOS /var), the second answer is the
    // resolved path and the first is not.
    let folder = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|e| panic!("{p}: {e}"));
    assert_eq!(folder(again["path"].as_str().expect("path")), folder(&kessel_path), "the same folder");
    let id = again["workspaceId"].as_str().expect("id").to_string();
    assert_ne!(id, kessel, "a new workspace");
    assert_eq!(status_for(&Actor::owner_token())["kessel"]["workspaceId"], json!(id), "the seat names it");
    let launches = TEST_LAUNCHES.lock().clone();
    assert!(launches.len() == 1 && launches[0].1.is_some(), "{launches:?}");
    // Once: the new Kessel's start finds nothing more to send.
    assert_hello_taken(&kessel_path, &id);
}

// ── The first chat (0.46.11's picker) ────────────────────────────────

/// An `exec cat` shim for `bin` only: every other agent CLI is missing.
fn installed(home: &crate::test_support::TempHome, bin: &str) -> k2_core::test_env::EnvVar {
    let dir = home.path().join("agent-shims");
    std::fs::create_dir_all(&dir).expect("shim dir");
    k2_core::test_env::write_executable(&dir.join(bin), "#!/bin/sh\nexec cat\n");
    k2_core::test_env::EnvVar::set(k2_core::terminal::agent_spawn_guard::SHIM_DIR_ENV, &dir)
}

/// What the Chat tab sends when it opens an agent's chat: no `harness`.
fn chat_tab_ensure(path: &str) -> (String, Value) {
    let r = crate::pinned_chat::handle_ensure_pinned_chat(json!({ "project": path }).to_string().as_bytes());
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn chat_is_live(id: &str) -> bool {
    crate::v2_session_map::lookup_by_agent_name(&crate::canonical_session::canonical_key_for(id)).is_some()
}

fn stop_chat(id: &str) {
    crate::v2_session_map::unregister(&crate::canonical_session::canonical_key_for(id));
}

/// A server that has never had a pinned chat asks before a never-chatted
/// agent's first chat starts on Claude (`409 harness_choice_needed`). Kessel
/// and the Chief of Staff come with a tool already picked, so their routes
/// start the chat on it the way the picker does, and the Chat tab finds it
/// running: nobody is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kessel_made_with_claude_on_a_fresh_server_starts_its_chat_with_no_409_and_so_does_the_chief_of_staff() {
    let e = env(true, &["claude"]);
    let _claude = installed(&e._home, "claude");
    let ever: bool = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT EXISTS(SELECT 1 FROM workspace_sessions)", [], |r| r.get(0)).expect("sessions")
    };
    assert!(!ever, "a fresh server: no pinned chat ever");

    let r = post(KESSEL_PATH, json!({ "tool": "claude" }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let (kessel, kessel_path) = (out["workspaceId"].as_str().expect("id").to_string(), out["path"].as_str().expect("path").to_string());
    assert!(chat_is_live(&kessel), "Kessel's chat started on the tool picked in the sheet");
    assert_eq!(crate::pinned_chat_choice::needs_choice(&kessel_path), None, "nothing left to ask");
    let (status, v) = chat_tab_ensure(&kessel_path);
    assert_eq!(status, "200 OK", "the Chat tab finds Kessel's chat, no 409: {v}");
    assert_eq!((v["provider"].as_str(), v["reused"].as_bool()), (Some("claude"), Some(true)), "{v}");

    let r = handle_chief_of_staff(
        &json!({ "name": "Max", "about": "Runs a small bakery", "tool": "claude" }).to_string().into_bytes(),
        &kessel_session(&kessel),
    );
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let (cos, cos_path) = (out["workspaceId"].as_str().expect("id").to_string(), out["path"].as_str().expect("path").to_string());
    assert!(chat_is_live(&cos), "the Chief of Staff's chat started on the tool Kessel asked for");
    let (status, v) = chat_tab_ensure(&cos_path);
    assert_eq!(status, "200 OK", "no 409 for the Chief of Staff either: {v}");
    assert_eq!((v["provider"].as_str(), v["reused"].as_bool()), (Some("claude"), Some(true)), "{v}");

    stop_chat(&cos);
    stop_chat(&kessel);
}

/// A focus group named `name`: its id.
fn focus_group(name: &str) -> String {
    k2_core::db_ops::focus_groups_create(name, None).expect("group").id
}

fn focus_group_id(id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT focus_group_id FROM projects WHERE id = ?1", [id], |r| r.get(0)).expect("project")
}

fn workspaces() -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0)).expect("count")
}

/// The sheet's focus-group picker: Kessel lands in the group it names, and a
/// group that isn't there is refused before anything is made.
#[test]
fn kessel_lands_in_the_chosen_focus_group_and_an_unknown_group_makes_nothing() {
    let _e = env(true, &["codex"]);
    let ops = focus_group("Ops");
    let _home = focus_group("Home");
    let before = workspaces();

    let r = post(KESSEL_PATH, json!({ "tool": "codex", "focusGroup": "no-such-group" }), &Actor::owner_token());
    assert_eq!((r.status, code(&r).as_str()), ("400 Bad Request", "unknown_focus_group"), "{}", r.body);
    assert!(matches!(seat_kessel(), Ok(None)), "no Kessel seated");
    assert_eq!(workspaces(), before, "no workspace made");
    assert!(TEST_LAUNCHES.lock().is_empty(), "nothing launched");
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "focusGroup": 7 }), &Actor::owner_token());
    assert_eq!((r.status, code(&r).as_str()), ("400 Bad Request", "usage"));

    let r = post(KESSEL_PATH, json!({ "tool": "codex", "focusGroup": &ops }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let kessel = out["workspaceId"].as_str().expect("id").to_string();
    assert_eq!(out["focusGroupId"], json!(&ops), "{out}");
    assert_eq!(focus_group_id(&kessel).as_deref(), Some(ops.as_str()), "Kessel is in Ops");
}

/// No `focusGroup`: Kessel joins no group (focus groups off, or none picked).
#[test]
fn kessel_without_a_focus_group_joins_none() {
    let _e = env(true, &["codex"]);
    let _ops = focus_group("Ops");
    let (kessel, _, _) = make_kessel();
    assert_eq!(focus_group_id(&kessel), None);
}

/// Kessel hires the Chief of Staff in chat, with no sheet: it joins Kessel's own
/// focus group unless Kessel names another.
#[test]
fn the_chief_of_staff_joins_kessels_focus_group_by_default() {
    let _e = env(true, &["codex"]);
    let ops = focus_group("Ops");
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "focusGroup": &ops }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let kessel = json_of(&r)["workspaceId"].as_str().expect("id").to_string();
    let before = workspaces();

    let mut body = json!({ "name": "Max", "about": "Runs a small bakery", "tool": "codex", "focusGroup": "nope" });
    let r = handle_chief_of_staff(body.to_string().as_bytes(), &kessel_session(&kessel));
    assert_eq!((r.status, code(&r).as_str()), ("400 Bad Request", "unknown_focus_group"), "{}", r.body);
    assert_eq!(workspaces(), before, "no workspace made");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert_eq!(k2_core::orchestrator::live_chief_of_staff(&conn).expect("seat"), None, "nothing seated");
    }

    body.as_object_mut().expect("object").remove("focusGroup");
    let r = handle_chief_of_staff(body.to_string().as_bytes(), &kessel_session(&kessel));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let cos = out["workspaceId"].as_str().expect("id").to_string();
    assert_eq!(out["focusGroupId"], json!(&ops));
    assert_eq!(focus_group_id(&cos).as_deref(), Some(ops.as_str()), "with Kessel, in Ops");
}

#[test]
fn the_chief_of_staff_honours_a_focus_group_kessel_names() {
    let _e = env(true, &["codex"]);
    let ops = focus_group("Ops");
    let home = focus_group("Home");
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "focusGroup": &ops }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let kessel = json_of(&r)["workspaceId"].as_str().expect("id").to_string();

    // By name, in any case (the CLI's --focus-group <id|name>).
    let body = json!({ "name": "Max", "about": "Runs a small bakery", "tool": "codex", "focusGroup": "home" });
    let r = handle_chief_of_staff(body.to_string().as_bytes(), &kessel_session(&kessel));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let cos = json_of(&r)["workspaceId"].as_str().expect("id").to_string();
    assert_eq!(focus_group_id(&cos).as_deref(), Some(home.as_str()), "in Home, as Kessel asked");
    assert_eq!(focus_group_id(&kessel).as_deref(), Some(ops.as_str()), "Kessel stays in Ops");
}

/// 0.47.0, as in 0.46.19: the person's setup makes Kessel
/// with its switches on (the owner holds them all) and says nothing is left
/// off. Bite: put back the 0.46.20 all-off step → they are off here.
#[test]
fn kessel_is_made_with_its_switches_on() {
    let _e = env(true, &["codex"]);
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "confirmToken": "from-an-older-client" }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let id = out["workspaceId"].as_str().expect("id").to_string();
    assert!(k2_core::workspace::settings::agents_can_request_permissions(&id), "the cards switch is on");
    for a in KESSEL_STARTER_PERMISSIONS {
        assert!(on(&id, a), "{a} on");
    }
    assert!(out.get("notice").is_none() && out.get("turnOn").is_none() && out.get("turnOnRequest").is_none(), "{out}");
}

/// From a paired phone, by role: an Admin's setup turns on what an Admin
/// may give.
#[test]
fn kessel_from_a_phone_is_made_with_its_switches_on_by_role() {
    let _e = env(true, &["codex"]);
    let julie = login("julie", k2_core::connect_users::Role::Admin);
    let phone = crate::agent_access::Phone { username: "julie".into(), session_id: "s1".into(), device_id: "d1".into() };
    let r = crate::agent_access::presence::with_answer_phone(Some(phone), || post(KESSEL_PATH, json!({}), &julie));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let out = json_of(&r);
    let id = out["workspaceId"].as_str().expect("id").to_string();
    assert!(on(&id, "agents.hire"), "{out}");
    assert!(!on(&id, "organization.manage"), "an Owner-floor switch isn't an Admin's to give");
}

/// Plan 4b v6: the sheet's "Accept for Kessel" rides the create call and is
/// recorded for Kessel's workspace before the launch (one call makes and
/// starts Kessel), by the person making it, with its audit line. Claude
/// only; anything but a bool is refused.
#[test]
fn the_sheets_accept_is_recorded_before_a_claude_kessel_starts() {
    use k2_core::cli_folder_trust::bypass_consent;
    let _e = env(true, &["claude", "codex"]);
    let r = post(KESSEL_PATH, json!({ "tool": "claude", "bypassConsent": "yes" }), &Actor::owner_token());
    assert_eq!((r.status, code(&r).as_str()), ("400 Bad Request", "usage"));
    let r = post(KESSEL_PATH, json!({ "tool": "claude", "bypassConsent": true }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["bypassConsent"], "accepted", "{v}");
    let id = v["workspaceId"].as_str().expect("id");
    let handle = v["handle"].as_str().expect("handle");
    let rec = bypass_consent::read(id).expect("read").expect("the record stands");
    assert_eq!(rec.tool, "claude");
    assert!(!rec.by.is_empty());
    assert_eq!(TEST_LAUNCHES.lock().len(), 1, "launched once, after the record");
    let audit: Vec<Value> = k2_core::auth_audit::tail(1000).expect("audit").into_iter().filter(|e| e["event"] == bypass_consent::AUDIT_EVENT).collect();
    assert_eq!(audit.len(), 1, "{audit:?}");
    assert_eq!((audit[0]["user"].as_str(), audit[0]["outcome"].as_str()), (Some("owner"), Some(format!("accepted {handle}").as_str())));
    assert_eq!(audit[0]["ingress"], "first-run");
}

/// The first real start of a Kessel made with "Accept for Kessel": the
/// Claude it runs is started with the pair, not only the record saved.
/// Made without the accept, it isn't.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kessel_made_with_the_sheets_accept_really_starts_with_the_pair() {
    use k2_core::cli_folder_trust::bypass_consent::{SETTINGS_FLAG, SKIP_PROMPT_SETTINGS};
    for accept in [true, false] {
        let e = env(true, &["claude"]);
        let out = e._home.path().join("argv");
        std::fs::create_dir_all(&out).expect("argv dir");
        let dir = e._home.path().join("agent-shims");
        std::fs::create_dir_all(&dir).expect("shim dir");
        // The argv is whole once its file has its final name.
        k2_core::test_env::write_executable(
            &dir.join("claude"),
            &format!("#!/bin/sh\n[ \"$1\" = \"--help\" ] && exit 0\nprintf '%s\\0' \"$@\" > \"{0}/part\"\nmv \"{0}/part\" \"{0}/argv\"\nexec cat\n", out.display()),
        );
        let _claude = k2_core::test_env::EnvVar::set(k2_core::terminal::agent_spawn_guard::SHIM_DIR_ENV, &dir);

        let r = post(KESSEL_PATH, json!({ "tool": "claude", "bypassConsent": accept }), &Actor::owner_token());
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let id = json_of(&r)["workspaceId"].as_str().expect("id").to_string();
        assert!(chat_is_live(&id), "Kessel's chat started");
        let written = out.join("argv");
        for _ in 0..100 {
            if written.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let raw = std::fs::read(&written).expect("Kessel's claude ran");
        let argv: Vec<String> = raw.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        stop_chat(&id);
        assert!(argv.iter().any(|a| a == "--dangerously-skip-permissions"), "in bypass mode: {argv:?}");
        match argv.iter().position(|a| a == SETTINGS_FLAG) {
            Some(i) => {
                assert!(accept, "no accept, no pair: {argv:?}");
                assert_eq!(argv[i + 1], SKIP_PROMPT_SETTINGS, "{argv:?}");
            }
            None => assert!(!accept, "its first start carries the pair: {argv:?}"),
        }
    }
}

#[test]
fn the_sheets_accept_is_claude_only() {
    use k2_core::cli_folder_trust::bypass_consent;
    let _e = env(true, &["codex"]);
    let r = post(KESSEL_PATH, json!({ "tool": "codex", "bypassConsent": true }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["bypassConsent"], "not_claude", "{v}");
    assert!(bypass_consent::read(v["workspaceId"].as_str().expect("id")).expect("read").is_none(), "no record for codex");
}

#[test]
fn without_the_sheets_accept_there_is_no_record() {
    use k2_core::cli_folder_trust::bypass_consent;
    let _e = env(true, &["claude"]);
    let r = post(KESSEL_PATH, json!({ "tool": "claude" }), &Actor::owner_token());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_of(&r);
    assert!(v.get("bypassConsent").is_none(), "not asked, not said: {v}");
    assert!(bypass_consent::read(v["workspaceId"].as_str().expect("id")).expect("read").is_none(), "no accept, no record");
}

/// The workspace's Primary chat with a conversation id, as a started chat
/// has (no AI tool runs in these tests, so none starts by itself).
fn pin_primary(workspace_id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let conv = uuid::Uuid::new_v4().to_string();
    k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), workspace_id, None, Some(&conv), "claude", "system", "running").expect("pin");
}

/// The lead agent's empty conversation (0.47.5): Kessel's Thread read says
/// `lead` and whether its hello is still pending, from its template lock;
/// another agent's Thread and later pages say neither.
#[test]
fn kessels_thread_read_says_lead_and_whether_its_hello_is_pending() {
    let _e = env(true, &["codex"]);
    let (id, path, handle) = make_kessel();
    pin_primary(&id);
    let read = |extra: &[(&str, &str)]| {
        let mut p: HashMap<String, String> = HashMap::new();
        p.insert("addr".into(), handle.clone());
        for (k, v) in extra {
            p.insert(k.to_string(), v.to_string());
        }
        let r = crate::overlay_routes::dispatch("/cli/thread", &p).expect("GET /cli/thread");
        assert_eq!(r.status, "200 OK", "{}", r.body);
        json_of(&r)
    };
    let set_pending = |hello: Option<&str>| {
        let mut l = k2_core::hire::template::lock::read(&path).expect("read").expect("a template lock");
        l.hello_pending = hello.map(str::to_string);
        k2_core::hire::template::lock::write(&path, &l).expect("write");
    };
    set_pending(Some("Hello, I'm Kessel."));
    let v = read(&[]);
    assert_eq!((v["lead"].clone(), v["helloPending"].clone()), (json!(true), json!(true)), "{v}");
    set_pending(None);
    let v = read(&[]);
    assert_eq!((v["lead"].clone(), v["helloPending"].clone()), (json!(true), json!(false)), "{v}");
    // A later page or a delta: neither.
    let v = read(&[("before_seq", "5")]);
    assert!(v.get("lead").is_none() && v.get("helloPending").is_none(), "{v}");
    let v = read(&[("after_seq", "0")]);
    assert!(v.get("lead").is_none() && v.get("helloPending").is_none(), "{v}");
    let _ = id;
}

/// Not the lead: the Chief of Staff's Thread says neither.
#[test]
fn another_agents_thread_read_says_nothing_about_a_lead() {
    let _e = env(true, &["codex"]);
    let (kessel, _, _) = make_kessel();
    let r = handle_chief_of_staff(&cos_body(), &kessel_session(&kessel));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let cos_handle = json_of(&r)["handle"].as_str().expect("handle").to_string();
    pin_primary(json_of(&r)["workspaceId"].as_str().expect("id"));
    let mut p: HashMap<String, String> = HashMap::new();
    p.insert("addr".into(), cos_handle);
    let r = crate::overlay_routes::dispatch("/cli/thread", &p).expect("GET /cli/thread");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_of(&r);
    assert!(v.get("lead").is_none() && v.get("helloPending").is_none(), "{v}");
}

/// 0.47.5: the status tells the Kessel sheet whether its "manage your
/// other agents' permissions" line can be confirmed by this person here
/// (`kesselAdminConfirm`), so it never asks for a check nobody can give.
/// A test build offers no check of this computer's own (a Linux server):
/// the owner token has none until the owner's own account is linked; then
/// that account's password confirms. Not sent to an Admin (the line is the
/// Owner's), nor with the Kessel part off. Bite: send "available" always
/// and the first assert goes red.
#[test]
fn the_status_says_whether_the_kessel_admin_line_can_be_confirmed() {
    let _e = env(true, &["codex"]);
    let v = status_for(&Actor::owner_token());
    assert_eq!(v["kesselAdminConfirm"], json!("none"), "no check, no account: {v}");
    login("alice", k2_core::connect_users::Role::Admin);
    k2_core::app_settings::update(json!({ "ownerAccounts": ["alice"] })).expect("link");
    let v = status_for(&Actor::owner_token());
    assert_eq!(v["kesselAdminConfirm"], json!("available"), "the owner's own account: {v}");
    let v = status_for(&Actor::login("alice"));
    assert!(v.get("kesselAdminConfirm").is_none(), "an Admin's sheet has no line: {v}");
    let own = login("dana", k2_core::connect_users::Role::Owner);
    assert_eq!(status_for(&own)["kesselAdminConfirm"], json!("available"), "an Owner login's own password");
    k2_core::app_settings::update(json!({ "kesselFirstRun": false })).expect("off");
    let v = status_for(&Actor::owner_token());
    assert!(v.get("kesselAdminConfirm").is_none() && v.get("kesselDefaults").is_none(), "{v}");
}
