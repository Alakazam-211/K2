//! `resources.add-other` / `-remove-other` / `-list-other` end to end: the
//! agent is refused at the route for another workspace and asks; the card
//! is admin tier; the agent can't answer its own card and a Member is below
//! the floor; an Admin's Allow pins exactly that file, once, as the Admin,
//! with a `card_answers` row; asking again is `already_done`; list and
//! remove are their own cards.

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Floor, Grant, Proof, Undo, WallMatch};
use serde_json::{json, Value};

use super::super::held::tests::{answer_as, ask, ask_ok, ask_refused, below_floor, card_of, last_turn, login, seed, view, Ws};
use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};

/// Another workspace on disk, with one file inside it.
fn other_with_file(home: &crate::test_support::TempHome, tag: &str) -> (String, String, String) {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let dir = home.path().join(&handle);
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    let file = dunce::canonicalize(dir.join("notes")).unwrap().join("plan.md");
    std::fs::write(&file, "the plan\n").unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, dunce::canonicalize(&dir).unwrap().to_string_lossy().to_string()],
    )
    .expect("insert project");
    (id, handle, file.to_string_lossy().to_string())
}

fn pinned(id: &str) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace_resources::list(&conn, id).expect("list").into_iter().map(|r| r.file_path).collect()
}

fn passport(ws: &Ws) -> HashMap<String, String> {
    [
        (crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string()),
        ("project_id".to_string(), ws.id.clone()),
        ("from".to_string(), ws.handle.clone()),
    ]
    .into()
}

#[test]
fn the_three_actions_are_admin_floor_one_time_clicks_with_their_walls() {
    let _db = k2_core::db::scoped_for_test();
    for (id, route, keys) in [
        (ADD_ACTION, crate::workspace_resources_routes::ADD, vec!["target", "path"]),
        (REMOVE_ACTION, crate::workspace_resources_routes::REMOVE, vec!["target", "path"]),
        (LIST_ACTION, crate::workspace_resources_routes::LIST, vec!["target"]),
    ] {
        let r = super::super::find(id).expect("registered");
        k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant), (Floor::Admin, Proof::Click, Grant::OneTime), "{id}");
        assert!(matches!(r.spec.undo, Undo::None), "{id}");
        assert_eq!(r.spec.params.iter().map(|p| p.key).collect::<Vec<_>>(), keys, "{id}");
        let walls: Vec<(&str, &str)> = r
            .spec
            .walls
            .iter()
            .map(|w| match w.matches {
                WallMatch::Code { code, .. } => (w.route_prefix, code),
                other => panic!("{id}: {other:?}"),
            })
            .collect();
        assert_eq!(walls, [(route, OWN_WORKSPACE_ONLY)], "{id}");
    }
}

#[test]
fn an_admin_allow_pins_exactly_that_file_once_and_the_agent_cant_answer_its_own_card() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let mgr: Ws = seed("wrcmgr");
    let (other_id, other, file) = other_with_file(&home, "wrcother");

    // The agent itself is refused at the route: nothing is pinned, and the
    // refusal names the workspace, the op and the file.
    let me = Caller::Agent(AgentCaller { project_id: mgr.id.clone(), map_key: None, args: Vec::new(), sandboxed: false });
    let q: HashMap<String, String> = [("workspace".to_string(), other.clone()), ("path".to_string(), file.clone())].into();
    let r = crate::workspace_resources_routes::handle_passport(crate::workspace_resources_routes::ADD, true, &q, &me);
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!((&v["error"]["code"], &v["error"]["workspace"], &v["error"]["op"], &v["error"]["path"]), (&json!(OWN_WORKSPACE_ONLY), &json!(other), &json!("add"), &json!(file)), "{v}");
    assert!(pinned(&other_id).is_empty());

    // It asks; the card names the workspace and the file, and is admin tier.
    let asked = ask_ok(&mgr, ADD_ACTION, json!({ "target": other, "path": file }));
    let card = card_of(&asked);
    let vw = view(&mgr, &card);
    assert_eq!(vw["whatChanges"], format!("Pin {file} in {other}'s resources."), "{vw}");
    let doc = k2_core::overlay::get_thread_doc(&mgr.conv, &card).expect("doc read").expect("card doc");
    let mut out = serde_json::to_value(&doc).expect("json");
    crate::card_view::decorate(&mut out, &doc, crate::card_view::Looker::Person(&k2_core::permission::card::Viewer::OwnerToken));
    assert_eq!((out["cardTier"].as_str(), out["cardKind"].as_str()), (Some("admin"), Some("permission")), "{out}");

    // The asking agent can't answer its own card, Allow or Deny.
    for answer in ["Allow", "Deny"] {
        let b = json!({ "addr": mgr.handle, "id": card, "answer": answer });
        let r = crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &passport(&mgr), b.to_string().as_bytes(), "owner");
        let e: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!((r.status, &e["error"]["code"]), ("403 Forbidden", &json!("action_card_person_only")), "{answer}: {e}");
    }
    // A Member is below the floor.
    let member = login("wrcm", Role::Member);
    below_floor(answer_as(&member, &mgr, &card, json!({ "answer": "Allow" })), "admin");
    assert!(pinned(&other_id).is_empty(), "nothing pinned yet");

    // An Admin taps Allow: exactly that file is pinned in the other workspace.
    let admin = login("wrca", Role::Admin);
    let (s, a) = answer_as(&admin, &mgr, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    assert_eq!(pinned(&other_id), vec![file.clone()]);
    assert!(pinned(&mgr.id).is_empty(), "the asker's own list is untouched");
    let turn = last_turn(&mgr);
    assert!(turn.contains(&format!("{file} is pinned in {other}'s resources")), "{turn}");

    // The answer is on the audit record: admin tier, this action.
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::card_answers::page(&conn, &k2_core::card_answers::Filter { limit: 500, workspace: Some(mgr.id.clone()), ..Default::default() }).expect("page")
    };
    let admin_id = k2_core::connect_users::user_uuid(&admin).expect("user id").expect("the Admin has an id");
    assert!(
        rows.iter().any(|r| r.data.event == "answered"
            && r.data.action.as_deref() == Some(ADD_ACTION)
            && r.data.tier == "admin"
            && r.data.approver_id == admin_id
            && r.data.approver_name.as_deref() == Some(admin.as_str())),
        "no card_answers row for the Allow: {:?}",
        rows.iter().map(|r| (&r.data.event, &r.data.action, &r.data.tier, &r.data.approver_id)).collect::<Vec<_>>()
    );

    // Asking again: already done, no new card.
    let (s, v) = ask(&mgr, ADD_ACTION, json!({ "target": other, "path": file }));
    assert_eq!((s.as_str(), &v["status"]), ("200 OK", &json!("already_done")), "{v}");

    // List is its own card: the owner allows, the agent hears the list once.
    let asked = ask_ok(&mgr, LIST_ACTION, json!({ "target": other }));
    let (s, a) = answer_as("owner", &mgr, &card_of(&asked), json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    let turn = last_turn(&mgr);
    assert!(turn.contains(&format!("{other}'s resources (1): {file}")), "{turn}");

    // Remove is its own card too: the file is unpinned, not touched.
    let asked = ask_ok(&mgr, REMOVE_ACTION, json!({ "target": other, "path": file }));
    let (s, a) = answer_as(&admin, &mgr, &card_of(&asked), json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    assert!(pinned(&other_id).is_empty(), "unpinned");
    assert!(std::path::Path::new(&file).is_file(), "the file itself stays");
    let (s, v) = ask(&mgr, REMOVE_ACTION, json!({ "target": other, "path": file }));
    assert_eq!((s.as_str(), &v["status"]), ("200 OK", &json!("already_done")), "{v}");
}

#[test]
fn values_that_dont_hold_are_refused_at_the_ask() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let mgr: Ws = seed("wrvmgr");
    let (_id, other, file) = other_with_file(&home, "wrvother");

    let hint = ask_refused(&mgr, ADD_ACTION, json!({ "target": mgr.handle, "path": file }));
    assert!(hint.contains("your own workspace"), "{hint}");
    let hint = ask_refused(&mgr, LIST_ACTION, json!({ "target": "no-such-ws-xyz" }));
    assert!(hint.contains("workspace not found"), "{hint}");
    // The file is required for add and remove.
    let (s, v) = ask(&mgr, REMOVE_ACTION, json!({ "target": other }));
    assert!(s.starts_with("400") && v["error"]["hint"].as_str().unwrap_or("").contains("path="), "{s}: {v}");
}
