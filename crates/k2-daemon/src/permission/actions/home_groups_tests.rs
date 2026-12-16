//! `home-groups.add` end to end: the agent is refused at the route with the
//! values its card asks with; an Admin who is another person can't answer;
//! the owner's Allow puts the workspace in the owner's own Home group; and an
//! Allow for a card naming someone else's Home is refused, writing to no
//! Home (bite B12, `.k2/prds/bites-hire-groups-0471.md`).

use k2_core::connect_users::Role;
use k2_core::homes_sync;
use k2_core::notify_prefs::OWNER;
use k2_core::permission::catalog::{Floor, Grant, ParamKind, Proof, Undo, WallMatch};
use serde_json::{json, Value};

use super::super::held::tests::{
    answer_as, apply_as, ask_ok, below_floor, card_of, id_of, last_turn, login, refused_code, seed,
    view, Ws,
};
use super::*;
use crate::caller_who::Who;

/// `person`'s Home groups, as a device pushes them: `(id, name)`.
fn push_groups(person: &str, groups: &[(&str, &str)]) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let now = chrono::Utc::now().timestamp_millis();
    let items: Vec<Value> = groups
        .iter()
        .enumerate()
        .map(|(i, (id, name))| json!({"kind": "home", "id": id, "name": name, "order": format!("V{}", i + 1), "updatedAt": now}))
        .collect();
    let pushed = homes_sync::push(&conn, person, "laptop", &items, now).expect("the groups");
    assert_eq!(
        (pushed.applied, pushed.rejected.len()),
        (groups.len(), 0),
        "{:?}",
        pushed.rejected
    );
}

/// The agent row addresses in `person`'s group `group`.
fn rows_in(person: &str, group: &str) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    homes_sync::pull(
        &conn,
        person,
        None,
        None,
        chrono::Utc::now().timestamp_millis(),
    )
    .expect("pull")
    .changes
    .iter()
    .map(homes_sync::Item::to_json)
    .filter(|v| v["kind"] == "row" && v["homeId"] == group)
    .map(|v| v["address"].as_str().expect("address").to_string())
    .collect()
}

fn as_agent(ws: &Ws, body: Value) -> (String, Value) {
    let me = Who::Agent {
        project_id: ws.id.clone(),
        session_id: format!("s-{}", ws.id),
    };
    let r = crate::hire_placement::handle(HOME_GROUPS_ADD, &me, true, body.to_string().as_bytes());
    (
        r.status.to_string(),
        serde_json::from_str(&r.body).expect("json"),
    )
}

#[test]
fn the_card_is_a_one_time_click_for_the_owner_person_with_its_wall() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find(ADD_ACTION).expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        (r.spec.floor, r.spec.proof, r.spec.grant),
        (Floor::GardenOwner, Proof::Click, Grant::OneTime)
    );
    assert!(matches!(r.spec.undo, Undo::None));
    assert_eq!(
        r.spec.params.iter().map(|p| p.key).collect::<Vec<_>>(),
        ["target", "group", "person"]
    );
    assert_eq!(
        r.spec.params[0].kind,
        ParamKind::Workspace,
        "the workspace is checked to exist"
    );
    let walls: Vec<(&str, WallMatch)> = r
        .spec
        .walls
        .iter()
        .map(|w| (w.route_prefix, w.matches))
        .collect();
    assert_eq!(
        walls,
        [(
            HOME_GROUPS_ADD,
            WallMatch::Code {
                status: 403,
                code: NEEDS_PERSON
            }
        )]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_allows_it_into_their_own_home_and_another_person_cant_answer() {
    // Its logins live in ~/.k2/connect-users.json (and the server id in
    // ~/.k2): hold a temp HOME for the whole test, so another test's HOME
    // never moves under it (nightly soak, shuffled k2-daemon seeds 1–3).
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let mgr = seed("hgmgr");
    let a = seed("hga");
    push_groups(OWNER, &[("g-own-team", "Team Alpha")]);
    // The agent's display name, apart from its handle.
    let shown = format!("Scout {}", &a.handle[3..]);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "UPDATE projects SET name = ?1 WHERE id = ?2",
            rusqlite::params![shown, a.id],
        )
        .expect("the display name");
    }

    // Refused at the route (it didn't hire `a`), naming what to ask with:
    // the group as the agent typed it (a prefix, any case).
    let (s, v) = as_agent(&mgr, json!({ "workspace": a.handle, "group": "team" }));
    assert_eq!(
        (
            s.as_str(),
            v["error"]["code"].as_str(),
            v["error"]["target"].as_str(),
            v["error"]["group"].as_str(),
            v["error"]["person"].as_str()
        ),
        (
            "403 Forbidden",
            Some(NEEDS_PERSON),
            Some(a.handle.as_str()),
            Some("team"),
            Some(OWNER)
        ),
        "{v}"
    );
    assert!(rows_in(OWNER, "g-own-team").is_empty());

    let v = ask_ok(
        &mgr,
        ADD_ACTION,
        json!({ "target": a.handle, "group": "team", "person": OWNER }),
    );
    let card = card_of(&v);
    let vw = view(&mgr, &card);
    // The person reads which agent goes where, plainly: the agent's display
    // name and the group's name, in the card's title and its body.
    let what = vw["whatChanges"].as_str().expect("whatChanges");
    let setting = vw["setting"].as_str().expect("setting");
    assert_eq!(
        what,
        format!("Put {shown} in your Home group Team Alpha."),
        "{vw}"
    );
    assert_eq!(
        setting,
        format!("{shown} in your Home group Team Alpha"),
        "{vw}"
    );
    for text in [what, setting] {
        assert!(
            !text.contains("g-own-team") && !text.contains(&a.handle),
            "no ids: {text}"
        );
    }

    // An Admin who is another person never answers someone's Home.
    let admin = login("hgadm", Role::Admin);
    below_floor(
        answer_as(&admin, &mgr, &card, json!({ "answer": "Allow" })),
        "owner",
    );
    assert!(
        rows_in(OWNER, "g-own-team").is_empty(),
        "an Admin's answer placed nothing"
    );

    let (s, a2) = answer_as("owner", &mgr, &card, json!({ "answer": "Allow" }));
    assert_eq!(
        (s.as_str(), &a2["action"]["result"]["outcome"]),
        ("200 OK", &json!("approved")),
        "{a2}"
    );
    let server = crate::boot_status::server_id().expect("serverId");
    assert_eq!(
        rows_in(OWNER, "g-own-team"),
        vec![format!("{}::{server}", a.handle)],
        "in the owner's own Home"
    );
    assert!(
        last_turn(&mgr).contains("approved by owner"),
        "the agent hears it"
    );

    // An approval is not a standing grant.
    let (s, _) = as_agent(
        &mgr,
        json!({ "workspace": seed("hgb").handle, "group": "Team" }),
    );
    assert_eq!(s, "403 Forbidden");
}

/// Bite B12: `apply`'s own-Home check. A card naming another person's Home
/// is refused at the Allow, and nothing is written to either Home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_allow_for_a_home_that_isnt_the_answerers_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let mgr = seed("hgxmgr");
    let a = seed("hgxa");
    let other = format!("ana{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    push_groups(OWNER, &[("g-own-x", "Team")]);
    push_groups(&other, &[("g-ana-x", "Team")]);

    let v = ask_ok(
        &mgr,
        ADD_ACTION,
        json!({ "target": a.handle, "group": "Team", "person": other }),
    );
    let id = id_of(&v);
    assert_eq!(
        refused_code(apply_as(&id, &Answerer::OwnerToken, None)),
        NOT_YOUR_HOME
    );
    assert!(
        rows_in(OWNER, "g-own-x").is_empty(),
        "not into the answerer's Home instead"
    );
    assert!(
        rows_in(&other, "g-ana-x").is_empty(),
        "never into someone else's Home"
    );
}
