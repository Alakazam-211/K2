//! Guided tours through `/cli/first-run/tour*` (plan-guided-tours-v1,
//! 0.47.1): POST only, a person's own progress from the credential, the
//! body checked, `first_run_changed` to that person only, Start setup
//! again resetting them, and `k2 setup`'s line. A temp home and a
//! per-thread database. Fail loudly.

use k2_core::connect_users::Role;
use serde_json::{json, Value};

use super::*;

const TOUR_ROUTES: [&str; 3] = [TOUR_PATH, TOUR_STOP_PATH, TOUR_FINISH_PATH];

struct Env {
    _git: first_run::DevToolsTestGuard,
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
}

/// A temp home and database with the setup list on or off; git runs.
fn env(list: bool) -> Env {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    k2_core::app_settings::update(json!({ "setupChecklist": list, "kesselFirstRun": false })).expect("switches");
    Env { _git: first_run::dev_tools_for_test(first_run::DevTools::NoRow), _db: db, _home: home }
}

fn login(name: &str, role: Role) -> Actor {
    k2_core::connect_users::add_user(name, "password123").expect("add");
    if role != Role::Member {
        k2_core::connect_users::set_role(name, role).expect("role");
    }
    Actor::login(name)
}

fn json_of(r: &CliResponse) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{}: {e}: {}", r.status, r.body))
}

fn post(path: &str, body: Value, actor: &Actor) -> CliResponse {
    handle(true, path, body.to_string().as_bytes(), actor)
}

fn ok(r: CliResponse) -> Value {
    assert_eq!(r.status, "200 OK", "{}", r.body);
    json_of(&r)
}

fn tour_of(status: &Value, id: &str) -> Value {
    status["tours"].as_array().expect("tours").iter().find(|t| t["id"] == json!(id)).cloned().unwrap_or_else(|| panic!("no {id}: {status}"))
}

fn status_for(actor: &Actor) -> Value {
    ok(handle(false, STATUS_PATH, b"", actor))
}

fn make_workspace() {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES ('w-tour', 'Tour', '/tmp/w-tour')", []).expect("workspace");
}

/// Each tour path is a route, POST only at every door, and never an
/// agent verb (the passport denylist covers `/cli/first-run/`).
#[test]
fn first_run_tour_routes_are_post_only_and_never_an_agent_verb() {
    for p in TOUR_ROUTES {
        assert!(is_route(p) && is_post_only(p), "{p}");
        assert_eq!(refuse_outside_person_arm(p, false).expect("door").status, "405 Method Not Allowed", "{p}");
        let door = refuse_outside_person_arm(p, true).expect("door");
        assert_eq!(door.status, "403 Forbidden", "{p}: the GET chain never serves it");
        assert_eq!(handle(false, p, b"", &Actor::owner_token()).status, "405 Method Not Allowed", "{p}: a GET");
        assert!(!crate::session_token::is_agent_verb(p), "{p}: an agent passport never reaches it");
    }
    assert!(!is_route("/cli/first-run/tour/") && !is_route("/cli/first-run/tours"));
    // Agent passports and app passes are no login session, so the person
    // arm answers `first_run_person_only` (`not_a_person`).
    for token in ["sid-123.secret-abc", "k2skn_0123456789abcdef0123456789"] {
        assert!(k2_core::connect_users::validate_session(token).is_none(), "{token}");
    }
}

/// Someone who is not a person gets no tours.
#[test]
fn first_run_tours_refuse_a_login_that_is_not_a_person() {
    let _env = env(true);
    for p in TOUR_ROUTES {
        let r = post(p, json!({ "tour": "tour_app", "step": 0 }), &Actor::login("ghost"));
        assert_eq!(r.status, "403 Forbidden", "{p}: {}", r.body);
        assert!(r.body.contains("first_run_person_only"), "{}", r.body);
    }
}

/// An unknown tour, a bad step and a body that isn't one: 400 with a
/// plain hint, and nothing stored.
#[test]
fn first_run_tours_refuse_an_unknown_tour_or_a_bad_step_with_400() {
    let _env = env(true);
    let me = Actor::owner_token();
    let code = |r: &CliResponse| -> String {
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        json_of(r)["error"]["code"].as_str().expect("code").to_string()
    };
    for p in TOUR_ROUTES {
        assert_eq!(code(&post(p, json!({ "tour": "tour_nope", "step": 1 }), &me)), "unknown_tour", "{p}");
        let r = post(p, json!({ "tour": "first_agent", "step": 1 }), &me);
        assert!(json_of(&r)["error"]["hint"].as_str().expect("hint").contains("tour_app, tour_workspace, tour_make_agent"), "{}", r.body);
        for body in [json!({}), json!({ "tour": 3, "step": 0 }), json!({ "step": 0 })] {
            assert_eq!(code(&post(p, body.clone(), &me)), "usage", "{p} {body}");
        }
        assert_eq!(code(&handle(true, p, b"not json", &me)), "usage", "{p}");
    }
    for p in [TOUR_PATH, TOUR_STOP_PATH] {
        for step in [json!(65), json!(-1), json!(1.5), json!("2"), Value::Null] {
            let r = post(p, json!({ "tour": "tour_app", "step": step }), &me);
            assert_eq!(code(&r), "usage", "{p} step {step}");
            assert!(json_of(&r)["error"]["hint"].as_str().expect("hint").contains("0 to 64"), "{}", r.body);
        }
        ok(post(p, json!({ "tour": "tour_app", "step": 64 }), &me));
    }
    // finish takes no step: one given is ignored.
    let v = ok(post(TOUR_FINISH_PATH, json!({ "tour": "tour_app", "step": 7 }), &me));
    assert_eq!(tour_of(&v, "tour_app")["step"], json!(0));
}

/// Progress through the routes: the person from the credential (a
/// `person` in the body is ignored), Status `tours`, and the list's rows
/// and `finished` untouched.
#[test]
fn first_run_tours_through_the_routes_are_each_persons_own() {
    let _env = env(true);
    let anna = login("anna", Role::Member);
    let gina = login("gina", Role::Member);
    let before = status_for(&anna);
    assert_eq!(
        before["tours"],
        json!([
            { "id": "tour_app", "available": true, "step": 0, "finished": false },
            { "id": "tour_workspace", "available": false, "step": 0, "finished": false },
            { "id": "tour_make_agent", "available": true, "step": 0, "finished": false }
        ]),
        "a Member, no workspace yet"
    );
    let v = ok(post(TOUR_PATH, json!({ "tour": "tour_app", "step": 2, "person": "gina" }), &anna));
    let t = tour_of(&v, "tour_app");
    assert_eq!((t["step"].clone(), t["finished"].clone()), (json!(2), json!(false)));
    assert!(t["startedAt"].is_i64() && t.get("stoppedAt").is_none(), "{t}");
    assert_eq!(v["rows"], before["rows"], "the rows don't change");
    assert_eq!(v["finished"], before["finished"]);
    assert_eq!(tour_of(&status_for(&gina), "tour_app")["step"], json!(0), "anna's tour is anna's, whatever the body says");

    let v = ok(post(TOUR_STOP_PATH, json!({ "tour": "tour_app", "step": 3 }), &anna));
    assert_eq!(tour_of(&v, "tour_app")["step"], json!(3));
    assert!(tour_of(&v, "tour_app")["stoppedAt"].is_i64());
    let v = ok(post(TOUR_FINISH_PATH, json!({ "tour": "tour_app" }), &anna));
    let t = tour_of(&v, "tour_app");
    assert_eq!((t["step"].clone(), t["finished"].clone()), (json!(0), json!(true)));
    assert!(!tour_of(&status_for(&gina), "tour_app")["finished"].as_bool().expect("bool"));

    // The workspace tour opens once there is a workspace.
    let r = post(TOUR_PATH, json!({ "tour": "tour_workspace", "step": 0 }), &anna);
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert_eq!(json_of(&r)["error"]["code"], json!("tour_not_available"));
    make_workspace();
    assert_eq!(tour_of(&status_for(&anna), "tour_workspace")["available"], json!(true));
    ok(post(TOUR_PATH, json!({ "tour": "tour_workspace", "step": 0 }), &anna));
}

/// Availability by role: the owner token, an Owner, an Admin and a
/// Member each get the three tours, with the setup list on or off.
#[test]
fn first_run_tours_availability_per_role_whatever_the_switch() {
    let _env = env(true);
    make_workspace();
    let people = [Actor::owner_token(), login("olga", Role::Owner), login("adam", Role::Admin), login("mia", Role::Member)];
    for who in &people {
        let v = status_for(who);
        let open: Vec<bool> = v["tours"].as_array().expect("tours").iter().map(|t| t["available"].as_bool().expect("bool")).collect();
        assert_eq!(open, vec![true, true, true], "{}", who.login);
    }
    k2_core::app_settings::update(json!({ "setupChecklist": false })).expect("off");
    for who in &people {
        let v = status_for(who);
        assert!(v["tours"].as_array().expect("tours").iter().all(|t| t["available"] == json!(true)), "{}: {v}", who.login);
        let v = ok(post(TOUR_PATH, json!({ "tour": "tour_app", "step": 1 }), who));
        assert_eq!(tour_of(&v, "tour_app")["step"], json!(1), "{}: replay from Settings with the list off", who.login);
    }
}

/// Tours never hold the list open: every row done or skipped finishes it
/// with every tour still to take.
#[test]
fn first_run_tours_never_affect_finished() {
    let _env = env(true);
    make_workspace();
    let mia = login("mia", Role::Member);
    // A Member's rows: first_agent (done) and phone.
    let v = ok(post(SKIP_PATH, json!({ "row": "phone" }), &mia));
    assert_eq!(v["finished"], json!(true), "{v}");
    assert!(v["tours"].as_array().expect("tours").iter().all(|t| t["finished"] == json!(false)));
    let v = ok(post(TOUR_PATH, json!({ "tour": "tour_app", "step": 1 }), &mia));
    assert_eq!(v["finished"], json!(true), "a tour started reopens nothing");
}

/// Start setup again resets that person's tours, and only theirs.
#[test]
fn first_run_restart_resets_the_persons_tours() {
    let _env = env(true);
    let anna = login("anna", Role::Member);
    let gina = login("gina", Role::Member);
    ok(post(TOUR_FINISH_PATH, json!({ "tour": "tour_app" }), &anna));
    ok(post(TOUR_STOP_PATH, json!({ "tour": "tour_make_agent", "step": 2 }), &anna));
    ok(post(TOUR_FINISH_PATH, json!({ "tour": "tour_app" }), &gina));
    let v = ok(post(RESTART_PATH, json!({}), &anna));
    for t in v["tours"].as_array().expect("tours") {
        assert_eq!((t["step"].clone(), t["finished"].clone()), (json!(0), json!(false)), "{t}");
        assert!(t.get("startedAt").is_none() && t.get("stoppedAt").is_none(), "{t}");
    }
    assert_eq!(tour_of(&status_for(&gina), "tour_app")["finished"], json!(true), "gina's stays");
}

/// Each tour write tells that person's sockets, and nobody else's.
#[test]
fn first_run_tours_send_first_run_changed_to_that_person_only() {
    let _env = env(true);
    let tina = login("tina", Role::Member);
    let _tom = login("tom", Role::Member);
    for (p, body) in [
        (TOUR_PATH, json!({ "tour": "tour_app", "step": 1 })),
        (TOUR_STOP_PATH, json!({ "tour": "tour_app", "step": 1 })),
        (TOUR_FINISH_PATH, json!({ "tour": "tour_app" })),
    ] {
        let mut rx = crate::session_events::sender().subscribe();
        ok(post(p, body, &tina));
        let mut people: Vec<Option<String>> = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let SessionEvent::FirstRunChanged { person } = ev {
                people.push(person);
            }
        }
        assert!(people.contains(&Some("tina".to_string())), "{p}: {people:?}");
        assert!(!people.contains(&Some("tom".to_string())), "{p}: {people:?}");
    }
    // A refused write tells nobody.
    let mut rx = crate::session_events::sender().subscribe();
    let r = post(TOUR_PATH, json!({ "tour": "tour_nope", "step": 1 }), &tina);
    assert_eq!(r.status, "400 Bad Request");
    let mut saw = false;
    while let Ok(ev) = rx.try_recv() {
        saw |= matches!(ev, SessionEvent::FirstRunChanged { person: Some(ref p) } if p == "tina");
    }
    assert!(!saw, "nothing changed");
}

/// `k2 setup`'s line: the open tours not taken, last; none when every
/// one is taken.
#[test]
fn first_run_setup_text_counts_the_tours_not_taken() {
    let _env = env(true);
    let mia = login("mia", Role::Member);
    let text = |actor: &Actor| {
        let r = handle_as(false, STATUS_PATH, b"", actor, true);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        r.body
    };
    assert!(text(&mia).ends_with("\nTours in the app: 2 not taken\n"), "{}", text(&mia));
    make_workspace();
    assert!(text(&mia).ends_with("\nTours in the app: 3 not taken\n"), "{}", text(&mia));
    for t in ["tour_app", "tour_workspace", "tour_make_agent"] {
        ok(post(TOUR_FINISH_PATH, json!({ "tour": t }), &mia));
    }
    assert!(!text(&mia).contains("Tours in the app"), "{}", text(&mia));
    let r = handle_as(true, TOUR_PATH, br#"{"tour": "tour_app", "step": 1}"#, &mia, true);
    assert_eq!(r.content_type, "text/plain; charset=utf-8");
    k2_core::app_settings::update(json!({ "setupChecklist": false })).expect("off");
    let owner = text(&Actor::owner_token());
    assert!(!owner.contains("Tours in the app"), "the list off: no line: {owner}");
    assert!(status_for(&Actor::owner_token())["tours"].as_array().expect("tours").iter().any(|t| t["available"] == json!(true)), "though tours are open");
}
