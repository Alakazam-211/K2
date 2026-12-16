//! `workspace.set-handle`, `context.remove`, `context.off` and `wiki.serve`
//! end to end: the agent's own route refuses it with the code the wall
//! teaches; the agent asks; the agent can't answer its own card and a
//! Member can't either; the owner's (or an Admin's) Allow makes exactly the
//! change the card names, as them; the agent's own request is still refused
//! after an approval.

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Floor, Grant, Proof, Undo, WallMatch};
use serde_json::{json, Value};
use std::collections::HashMap;

use super::super::held::tests::{answer_as, ask_ok, below_floor, card_of, login, seed, view, Ws};
use super::*;

/// The seeded workspace's folder, made on disk (`seed` names one under /tmp).
fn folder_of(ws: &Ws) -> String {
    let path = crate::workspace_msg::resolve_workspace(&ws.id).expect("seeded workspace");
    std::fs::create_dir_all(&path).expect("mkdir");
    path
}

/// The agent's own route, as its passport reaches it.
fn as_agent(ws: &Ws, path: &str, body: Value) -> (String, Value) {
    let principal = crate::session_token::HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: ws.handle.clone() };
    let r = crate::own_workspace_routes::serve(path, true, &HashMap::new(), body.to_string().as_bytes(), &principal);
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

/// The agent answering its own card.
fn agent_answers(ws: &Ws, card: &str) -> (String, Value) {
    let params: HashMap<String, String> = [
        (crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string()),
        ("project_id".to_string(), ws.id.clone()),
        ("from".to_string(), ws.handle.clone()),
    ]
    .into();
    let b = json!({ "addr": ws.handle, "id": card, "answer": "Allow" });
    let r = crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &params, b.to_string().as_bytes(), "owner");
    (r.status.to_string(), serde_json::from_str(&r.body).expect("json"))
}

fn allow(author: &str, ws: &Ws, card: &str) {
    let (s, a) = answer_as(author, ws, card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    // Admin tier (prd-permission-card-tiers-v1 §2.3): the answer's
    // card_answers row says so, asked by this agent, approved.
    let rows: Vec<k2_core::card_answers::NewRow> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::card_answers::page(&conn, &k2_core::card_answers::Filter { limit: 500, workspace: Some(ws.id.clone()), ..Default::default() })
            .expect("page")
            .into_iter()
            .map(|r| r.data)
            .filter(|d| d.card_id.as_deref() == Some(card))
            .collect()
    };
    assert_eq!(rows.len(), 1, "one audit row for the answer: {rows:?}");
    let d = &rows[0];
    assert_eq!(
        (d.tier.as_str(), d.kind.as_str(), d.asked_by_kind.as_str(), d.asked_by_workspace_id.as_deref(), d.decision.as_str()),
        ("admin", "permission", "agent", Some(ws.id.as_str()), "approved"),
        "{d:?}"
    );
}

/// Every card this work adds is admin tier (§2.3: a catalog action, Owner
/// or Admin floor, never a general kind), so the agent's "Admin permission
/// cards" switch gates it (tests/permission_own_workspace.rs).
const NEW_CARDS: [&str; 11] = [
    SET_HANDLE_ACTION,
    CONTEXT_REMOVE_ACTION,
    CONTEXT_OFF_ACTION,
    WIKI_SERVE_ACTION,
    RETIRE_ACTION,
    REMOVE_ACTION,
    WIKI_LOCATION_ACTION,
    TEAM_LINK_ACTION,
    TEAM_UNLINK_ACTION,
    "remote.instruct",
    "remote.instruct-off",
];

#[test]
fn every_new_card_is_admin_tier() {
    for id in NEW_CARDS {
        let r = super::super::find(id).unwrap_or_else(|| panic!("{id} is not registered"));
        assert!(matches!(r.spec.floor, Floor::Admin | Floor::Owner), "{id}: an admin-tier card is answered by an Owner or Admin");
        // The role decides; no person-present confirm.
        // The one-time cards are clicks; remote.instruct is a switch card
        // and takes exactly every switch card's proof (made a click for all
        // of them by the vault-password lane, k5-0470-vault-password-setup).
        let want = if id.starts_with("remote.instruct") {
            super::super::switches::SWITCHES.iter().find(|s| s.on.id == "compute.use").map(|s| if id.ends_with("-off") { s.off.proof } else { s.on.proof }).expect("compute.use")
        } else {
            Proof::Click
        };
        assert_eq!(r.spec.proof, want, "{id}");
    }
    assert_eq!(super::super::find(WIKI_LOCATION_ACTION).expect("registered").spec.floor, Floor::Owner);
}

fn handle_of(id: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT handle FROM projects WHERE id = ?1", rusqlite::params![id], |r| r.get(0)).expect("handle")
}

fn layers(path: &str) -> Vec<(String, bool)> {
    k2_core::workspace::context_layers::list_layers(path).expect("layers").into_iter().map(|l| (l.id, l.enabled)).collect()
}

fn add_layer(path: &str, file: &str) -> String {
    std::fs::write(std::path::Path::new(path).join(file), "# notes\n").expect("write");
    let r = crate::context_routes::dispatch_post("/cli/context/add", json!({ "project": path, "path": file }).to_string().as_bytes());
    assert!(r.status.starts_with('2'), "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    v["layer"]["id"].as_str().expect("layer id").to_string()
}

#[test]
fn the_four_cards_are_one_time_clicks_at_the_admin_floor_with_their_walls() {
    let _db = k2_core::db::scoped_for_test();
    for (id, keys, walls) in [
        (
            SET_HANDLE_ACTION,
            vec!["handle"],
            vec![
                (SET_HANDLE_ROUTE, WallMatch::Code { status: 403, code: HANDLE_NEEDS_PERSON }),
                (IDENTITY_ROUTE, WallMatch::Code { status: 403, code: "agent_cannot_rename" }),
            ],
        ),
        (CONTEXT_REMOVE_ACTION, vec!["layer"], vec![(CONTEXT_REMOVE_ROUTE, WallMatch::Code { status: 403, code: CONTEXT_NEEDS_PERSON })]),
        (CONTEXT_OFF_ACTION, vec!["layer"], vec![(CONTEXT_SET_ENABLED_ROUTE, WallMatch::Code { status: 403, code: CONTEXT_NEEDS_PERSON })]),
        (WIKI_SERVE_ACTION, vec![], vec![(WIKI_SERVE_ROUTE, WallMatch::Code { status: 403, code: WIKI_SERVE_NEEDS_PERSON })]),
    ] {
        let r = super::super::find(id).expect("registered");
        k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant), (Floor::Admin, Proof::Click, Grant::OneTime), "{id}");
        assert!(matches!(r.spec.undo, Undo::None), "{id}");
        assert_eq!(r.spec.params.iter().map(|p| p.key).collect::<Vec<_>>(), keys, "{id}");
        let got: Vec<(&str, WallMatch)> = r.spec.walls.iter().map(|w| (w.route_prefix, w.matches)).collect();
        assert_eq!(got, walls, "{id}");
        assert!(crate::permission::walls::V1_ACTIONS.contains(&id), "{id} is a v1 action");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_handle_the_agent_asks_and_the_owner_allow_changes_its_handle_only() {
    // Its logins live in ~/.k2/connect-users.json (and the server id in
    // ~/.k2): hold a temp HOME for the whole test, so another test's HOME
    // never moves under it (nightly soak, shuffled k2-daemon seeds 1–3).
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let me = seed("owh");
    let other = seed("owho");
    folder_of(&me);
    let new = format!("renamed{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);

    let (s, v) = as_agent(&me, SET_HANDLE_ROUTE, json!({ "handle": new }));
    assert_eq!((s.as_str(), v["error"]["code"].as_str(), v["error"]["handle"].as_str()), ("403 Forbidden", Some(HANDLE_NEEDS_PERSON), Some(new.as_str())), "{v}");
    assert!(!v.to_string().contains("Settings"), "{v}");
    assert_eq!(handle_of(&me.id), me.handle, "refused: nothing changed");

    let v = ask_ok(&me, SET_HANDLE_ACTION, json!({ "handle": new }));
    let card = card_of(&v);
    let vw = view(&me, &card);
    assert_eq!(vw["whatChanges"], format!("Change {}'s handle to {new}.", me.handle), "the card names the agent, the setting and the value: {vw}");

    // The agent can't answer its own card; a Member can't either.
    let (s, a) = agent_answers(&me, &card);
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("action_card_person_only")), "{a}");
    let member = login("owhm", Role::Member);
    below_floor(answer_as(&member, &me, &card, json!({ "answer": "Allow" })), "admin");
    assert_eq!(handle_of(&me.id), me.handle, "no answer changed it");

    allow("owner", &me, &card);
    assert_eq!(handle_of(&me.id), new, "the owner's Allow changed it");
    assert_eq!(handle_of(&other.id), other.handle, "another workspace never moves");

    let (s, _) = as_agent(&me, SET_HANDLE_ROUTE, json!({ "handle": "again" }));
    assert_eq!(s, "403 Forbidden", "an approval is not a standing grant");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn context_remove_and_off_an_admin_allow_changes_the_named_layer_only() {
    // Its logins live in ~/.k2/connect-users.json (and the server id in
    // ~/.k2): hold a temp HOME for the whole test, so another test's HOME
    // never moves under it (nightly soak, shuffled k2-daemon seeds 1–3).
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let me = seed("owc");
    let path = folder_of(&me);
    let a = add_layer(&path, "a.md");
    let b = add_layer(&path, "b.md");

    let (s, v) = as_agent(&me, CONTEXT_REMOVE_ROUTE, json!({ "id": a }));
    assert_eq!((s.as_str(), v["error"]["code"].as_str(), v["error"]["layer"].as_str()), ("403 Forbidden", Some(CONTEXT_NEEDS_PERSON), Some(a.as_str())), "{v}");
    let (s, v) = as_agent(&me, CONTEXT_SET_ENABLED_ROUTE, json!({ "id": b, "enabled": false }));
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some(CONTEXT_NEEDS_PERSON)), "{v}");
    assert_eq!(layers(&path).len(), 2, "refused: nothing changed");

    let admin = login("owca", Role::Admin);
    let v = ask_ok(&me, CONTEXT_OFF_ACTION, json!({ "layer": b }));
    let card = card_of(&v);
    let (s, _) = agent_answers(&me, &card);
    assert_eq!(s, "403 Forbidden", "never its own approval");
    allow(&admin, &me, &card);
    assert_eq!(layers(&path), vec![(a.clone(), true), (b.clone(), false)], "b is off, a untouched");

    let v = ask_ok(&me, CONTEXT_REMOVE_ACTION, json!({ "layer": a }));
    allow("owner", &me, &card_of(&v));
    assert_eq!(layers(&path), vec![(b.clone(), false)], "a is gone");

    // Turning a layer on again is the agent's own.
    let (s, v) = as_agent(&me, CONTEXT_SET_ENABLED_ROUTE, json!({ "id": b, "enabled": true }));
    assert_eq!(s, "200 OK", "{v}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wiki_serve_the_agent_asks_and_stops_its_site_itself() {
    // Its logins live in ~/.k2/connect-users.json (and the server id in
    // ~/.k2): hold a temp HOME for the whole test, so another test's HOME
    // never moves under it (nightly soak, shuffled k2-daemon seeds 1–3).
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let me = seed("oww");
    folder_of(&me);

    let (s, v) = as_agent(&me, WIKI_SERVE_ON_ROUTE, Value::Null);
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some(WIKI_SERVE_NEEDS_PERSON)), "{v}");
    let v = ask_ok(&me, WIKI_SERVE_ACTION, json!({}));
    let card = card_of(&v);
    let (s, _) = agent_answers(&me, &card);
    assert_eq!(s, "403 Forbidden", "never its own approval");
    let member = login("owwm", Role::Member);
    below_floor(answer_as(&member, &me, &card, json!({ "answer": "Allow" })), "admin");
}

// ── audit 2c: a person's steps ──────────────────────────────────────

fn registered(id: &str) -> bool {
    crate::workspace_msg::resolve_workspace(id).is_some()
}

#[test]
fn the_2c_cards_name_their_floor_and_walls_and_retire_never_batches() {
    let _db = k2_core::db::scoped_for_test();
    for (id, floor, route) in [
        (RETIRE_ACTION, Floor::Admin, RETIRE_ROUTE),
        (REMOVE_ACTION, Floor::Admin, REMOVE_ROUTE),
        (WIKI_LOCATION_ACTION, Floor::Owner, WIKI_LOCATION_ROUTE),
        (TEAM_LINK_ACTION, Floor::Admin, TEAM_LINK_ROUTE),
        (TEAM_UNLINK_ACTION, Floor::Admin, TEAM_UNLINK_ROUTE),
    ] {
        let r = super::super::find(id).expect("registered");
        k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant), (floor, Proof::Click, Grant::OneTime), "{id}");
        let got: Vec<(&str, WallMatch)> = r.spec.walls.iter().map(|w| (w.route_prefix, w.matches)).collect();
        assert_eq!(got, [(route, WallMatch::Code { status: 403, code: "owner_only" })], "{id}");
        assert!(crate::permission::walls::V1_ACTIONS.contains(&id), "{id} is a v1 action");
        assert!(!crate::session_token::is_agent_verb(route), "{route}: a person's, never an agent verb");
        assert!(!crate::own_workspace_routes::is_route(route), "{route}: never on the agent's own list");
    }
    for id in [RETIRE_ACTION, REMOVE_ACTION, SET_HANDLE_ACTION] {
        assert!(!crate::permission::present::batchable(&super::super::find(id).unwrap()), "{id}: never under Allow all");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_person_routes_refuse_a_passport_its_own_with_a_card_another_with_own_workspace_only() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let me = seed("owp");
    let other = seed("owpo");
    let mine = folder_of(&me);
    let theirs = folder_of(&other);
    for (route, own_body, other_body) in [
        (RETIRE_ROUTE, json!({ "q": me.handle }), json!({ "q": other.handle })),
        (REMOVE_ROUTE, json!({ "path": mine }), json!({ "path": theirs })),
        (WIKI_LOCATION_ROUTE, json!({ "project": mine }), json!({ "project": theirs })),
        ("/cli/remote-instruct", json!({ "project": mine, "enable": "1" }), json!({ "project": theirs, "enable": "1" })),
        ("/cli/agents-manage-skin", json!({ "project": mine, "enable": true }), json!({ "project": theirs, "enable": true })),
    ] {
        let (s, v) = as_agent(&me, route, own_body);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("owner_only")), "{route}: {v}");
        assert!(!v.to_string().contains("Settings"), "{route}: {v}");
        let (s, v) = as_agent(&me, route, other_body);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("own_workspace_only")), "{route}: {v}");
        let principal = crate::session_token::HookPrincipal { workspace_uuid: me.id.clone(), agent_address: me.handle.clone() };
        let r = crate::own_workspace_routes::serve(route, false, &HashMap::new(), b"", &principal);
        assert_eq!(r.status, "405 Method Not Allowed", "{route}");
        assert!(crate::own_workspace_routes::takes_passport(route), "{route}");
    }
    assert!(registered(&me.id) && registered(&other.id), "no refusal removed anything");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retire_and_remove_a_person_allows_and_the_agent_never_answers_its_own() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();

    let me = seed("owr");
    let path = folder_of(&me);
    let v = ask_ok(&me, REMOVE_ACTION, json!({}));
    let card = card_of(&v);
    assert_eq!(view(&me, &card)["whatChanges"], format!("Remove {} from this server's workspaces.", me.handle));
    let (s, _) = agent_answers(&me, &card);
    assert_eq!(s, "403 Forbidden", "never its own approval");
    let member = login("owrm", Role::Member);
    below_floor(answer_as(&member, &me, &card, json!({ "answer": "Allow" })), "admin");
    assert!(registered(&me.id), "nobody below an admin removed it");
    allow("owner", &me, &card);
    assert!(!registered(&me.id), "the owner's Allow took it off the list");
    assert!(std::path::Path::new(&path).is_dir(), "its files stay");

    let you = seed("owrt");
    // Retire moves the folder into ~/.k2/archive: keep it on the same disk.
    let path = home.path().join(&you.handle).to_string_lossy().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET path = ?1 WHERE id = ?2", rusqlite::params![path, you.id]).expect("re-home");
    }
    std::fs::create_dir_all(&path).expect("mkdir");
    let v = ask_ok(&you, RETIRE_ACTION, json!({}));
    let card = card_of(&v);
    assert_eq!(view(&you, &card)["whatChanges"], format!("Retire {}.", you.handle));
    let (s, _) = agent_answers(&you, &card);
    assert_eq!(s, "403 Forbidden", "never its own approval");
    let admin = login("owra", Role::Admin);
    allow(&admin, &you, &card);
    assert!(!registered(&you.id), "an admin's Allow retired it");
    assert!(!std::path::Path::new(&path).exists(), "its folder moved to the archive");
}

// A wiki kept elsewhere is a symlinked .k2/wiki: made here with a Unix symlink (on
// Windows a symlink needs Developer Mode or admin), so this test is Unix's.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wiki_location_only_the_owner_approves() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let me = seed("owl");
    let path = folder_of(&me);
    let target = home.path().join("notes-elsewhere");
    std::fs::create_dir_all(&target).expect("target");
    std::fs::create_dir_all(std::path::Path::new(&path).join(".k2")).expect(".k2");
    std::os::unix::fs::symlink(&target, std::path::Path::new(&path).join(".k2/wiki")).expect("link");
    let status = || k2_core::wiki::location::state(std::path::Path::new(&path)).expect("state").status;
    assert_eq!(status(), "not_approved");

    let v = ask_ok(&me, WIKI_LOCATION_ACTION, json!({}));
    let card = card_of(&v);
    let admin = login("owla", Role::Admin);
    below_floor(answer_as(&admin, &me, &card, json!({ "answer": "Allow" })), "owner");
    let (s, _) = agent_answers(&me, &card);
    assert_eq!(s, "403 Forbidden", "never its own approval");
    assert_eq!(status(), "not_approved");
    allow("owner", &me, &card);
    assert_eq!(status(), "approved");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn team_unlink_only_its_own_links_and_team_link_teaches_only_for_its_own_workspace() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let me = seed("owt");
    let lead = seed("owtl");
    let other = seed("owto");
    let link_for = |consumer: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let nl = k2_core::hire::links::NewLink {
            instance_id: None,
            team_group_id: None,
            team_lead: &lead.id,
            team_members: Vec::new(),
            consumer,
            kind: "serves",
            topology: "lead",
            scope: None,
            on_behalf_of: None,
        };
        k2_core::hire::links::create(&conn, &k2_core::hire::HireCaller::Owner, &nl).expect("link").0.id
    };
    let mine = link_for(&me.id);
    let theirs = link_for(&other.id);
    let active = |id: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::hire::links::get(&conn, id).is_some_and(|l| l.status == "active")
    };

    let hint = super::super::held::tests::ask_refused(&me, TEAM_UNLINK_ACTION, json!({ "link": theirs }));
    assert!(hint.contains("isn't one of"), "{hint}");
    let v = ask_ok(&me, TEAM_UNLINK_ACTION, json!({ "link": mine }));
    let card = card_of(&v);
    let (s, _) = agent_answers(&me, &card);
    assert_eq!(s, "403 Forbidden", "never its own approval");
    allow("owner", &me, &card);
    assert!(!active(&mine), "its link is gone");
    assert!(active(&theirs), "another workspace's link stays");

    // The link wall teaches only for the agent's own workspace.
    let refused = json!({"error":{"code":"owner_only","hint":"x"}});
    let params = HashMap::new();
    let teach = |ws: &str| {
        let body = json!({ "team": lead.handle, "workspace": ws });
        crate::permission::walls::permission_for(&crate::permission::walls::Refused {
            status: 403,
            method: "POST",
            path: TEAM_LINK_ROUTE,
            params: &params,
            body: Some(&body),
            response: &refused,
            workspace_id: &me.id,
        })
        .expect("a passport's refusal carries a permission object")
    };
    assert_eq!(teach(&me.handle)["action"], "team.link", "its own workspace");
    assert_ne!(teach(&other.handle)["action"], "team.link", "never for another workspace");
}
