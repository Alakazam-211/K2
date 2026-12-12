//! What "Let this agent hire agents" covers after the hire (0.47.1): the
//! hiring agent places an agent it hired (an existing focus group, a Home
//! group of its person, a connection that `msg` can use) with no card, on
//! the hire's record; anything else is refused as before. Each test names
//! the guard it bites (`.k2/prds/bites-hire-groups-0471.md`).

use std::collections::HashMap;

use serde_json::{json, Value};

use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};

/// A registered workspace with a real folder: `(id, handle, path)`.
fn seed(home: &std::path::Path, tag: &str) -> (String, String, String) {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let id = uuid::Uuid::new_v4().to_string();
    let path = home.join(&handle);
    std::fs::create_dir_all(&path).expect("the folder");
    let path = path.to_string_lossy().into_owned();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, path],
    )
    .expect("seed project");
    (id, handle, path)
}

fn switch(ws: &str, on: bool) {
    k2_core::workspace::settings::set_agents_can_hire_agents(ws, on).expect("the hire switch");
}

/// The hire record `k2 agent hire` writes: `by` hired `ws`.
fn hired(by: &k2_core::hire::HireCaller, ws: &str, handle: &str, path: &str) -> String {
    let id = format!("inst_{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    let conn = db.lock();
    ledger::insert_applying(&conn, &id, by, None, &id, None, None, 1).expect("instance");
    ledger::add_member(&conn, &id, ws, "agent", handle, path, true).expect("member");
    ledger::finish(&conn, &id, "active", None, None);
    id
}

fn agent_hire(hirer: &str) -> k2_core::hire::HireCaller {
    k2_core::hire::HireCaller::Agent {
        workspace_id: hirer.to_string(),
    }
}

/// The placements on a hire's record: `(action, reason)`.
fn placements(instance: &str) -> Vec<(String, String)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ledger::events_for_instance(&conn, instance)
        .into_iter()
        .filter(|e| e.action.starts_with("hire-place") || e.action == EVENT_CONNECT)
        .map(|e| (e.action, e.reason.unwrap_or_default()))
        .collect()
}

fn group_of(ws: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT focus_group_id FROM projects WHERE id = ?1",
        rusqlite::params![ws],
        |r| r.get(0),
    )
    .expect("row")
}

fn as_agent(ws: &str) -> Caller {
    Caller::Agent(AgentCaller {
        project_id: ws.to_string(),
        map_key: None,
        args: Vec::new(),
        sandboxed: false,
    })
}

fn assign(caller: &Caller, ws: &str, group: Value) -> (String, Value) {
    let body = json!({ "projectId": ws, "focusGroupId": group }).to_string();
    let r = crate::focus_group_routes::handle_as(
        crate::focus_group_routes::ASSIGN,
        body.as_bytes(),
        caller,
    );
    (
        r.status.to_string(),
        serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)),
    )
}

/// Bites: the hire switch check in `own_hire`, the hire record check in
/// `own_hire`, the "into an existing group" check in `focus_assign`.
#[test]
fn a_hiring_agent_puts_an_agent_it_hired_in_an_existing_focus_group() {
    let home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (boss, _, _) = seed(home.path(), "boss");
    let (dev, dev_handle, dev_path) = seed(home.path(), "dev");
    let (owners, owners_handle, owners_path) = seed(home.path(), "own");
    let infra = k2_core::db_ops::focus_groups_create("Infra", None).expect("a group");
    let inst = hired(&agent_hire(&boss), &dev, &dev_handle, &dev_path);
    hired(
        &k2_core::hire::HireCaller::Owner,
        &owners,
        &owners_handle,
        &owners_path,
    );
    let me = as_agent(&boss);

    // Switch off: a person's step, as before, and nothing changes.
    switch(&boss, false);
    let (st, v) = assign(&me, &dev, json!(infra.id));
    assert_eq!(
        (st.as_str(), v["error"]["code"].as_str()),
        (
            "403 Forbidden",
            Some(crate::focus_group_routes::NEEDS_PERSON)
        ),
        "{v}"
    );
    assert_eq!(group_of(&dev), None, "the switch is off: nothing assigned");

    // Switch on: its own hire goes in, with no card, on the hire's record.
    switch(&boss, true);
    let (st, v) = assign(&me, &dev, json!(infra.id));
    assert_eq!(st, "200 OK", "{v}");
    assert_eq!(group_of(&dev).as_deref(), Some(infra.id.as_str()));
    assert_eq!(
        placements(&inst),
        vec![(
            EVENT_FOCUS.to_string(),
            format!("{dev_handle} in focus group 'Infra'")
        )]
    );

    // One the owner hired: refused, nothing changes.
    let (st, v) = assign(&me, &owners, json!(infra.id));
    assert_eq!(
        (st.as_str(), v["error"]["code"].as_str()),
        (
            "403 Forbidden",
            Some(crate::focus_group_routes::NEEDS_PERSON)
        ),
        "{v}"
    );
    assert_eq!(group_of(&owners), None);

    // Out of every group, or into a group that isn't there: a person's.
    let (st, _) = assign(&me, &dev, Value::Null);
    assert_eq!(st, "403 Forbidden");
    let (st, _) = assign(&me, &dev, json!("no-such-group"));
    assert_eq!(st, "403 Forbidden");
    assert_eq!(
        group_of(&dev).as_deref(),
        Some(infra.id.as_str()),
        "still in Infra"
    );

    // A person typing in the hirer's shell tab is not its agent.
    let (st, _) = assign(
        &Caller::Shell {
            project_id: boss.clone(),
        },
        &dev,
        json!(infra.id),
    );
    assert_eq!(st, "403 Forbidden");
    // A retired member is no longer its hire.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        ledger::set_member_status(&conn, &inst, &dev, "retired");
    }
    k2_core::db_ops::focus_groups_assign_project(&dev, None).expect("out again");
    let (st, _) = assign(&me, &dev, json!(infra.id));
    assert_eq!(st, "403 Forbidden");
    assert_eq!(group_of(&dev), None);
}

fn stamped(caller: &str, caller_path: &str, claim: &str, target: &str) -> HashMap<String, String> {
    let mut p = HashMap::new();
    for (k, v) in [
        ("action", "add"),
        ("target", target),
        ("project", caller_path),
        ("project_path", caller_path),
        ("project_id", caller),
        (crate::caller_workspace::PRINCIPAL_BOUND_KEY, "1"),
        (crate::caller_workspace::CLIENT_PROJECT_KEY, claim),
        ("actor_privileged", "0"),
    ] {
        p.insert(k.to_string(), v.to_string());
    }
    p
}

fn connect(params: &HashMap<String, String>) -> (String, Value) {
    let r = crate::cli::dispatch("/cli/connections", params);
    (
        r.status.to_string(),
        serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)),
    )
}

/// The field bug (12-03): `k2 agent hire --connect` from an agent's
/// session reported "edge exists" for every target and connected nothing,
/// because the passport stamped the add's `project` with the hirer's own
/// workspace. Now the add for an agent it hired is made there, and `msg`'s
/// gate (`are_local_peers`) sees it. Bites: `connections_source`'s
/// workspace override, the TCP arm's `keep_client_project`, the "to
/// itself" rule.
#[test]
fn a_hire_connect_leaves_a_connection_msg_can_use() {
    let home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (boss, boss_handle, boss_path) = seed(home.path(), "boss");
    let (dev, dev_handle, dev_path) = seed(home.path(), "dev");
    let (peer, peer_handle, peer_path) = seed(home.path(), "peer");
    let inst = hired(&agent_hire(&boss), &dev, &dev_handle, &dev_path);
    switch(&boss, true);
    assert!(!k2_core::connections::are_local_peers(&dev, &boss));

    // To itself: its hire covers it, whatever "add connections" says.
    let (st, v) = connect(&stamped(&boss, &boss_path, &dev_path, &boss_handle));
    assert_eq!(st, "200 OK", "{v}");
    assert!(
        v.get("noop").is_none(),
        "a new connection, not 'edge exists': {v}"
    );
    assert!(
        k2_core::connections::are_local_peers(&dev, &boss),
        "msg {dev_handle} works now"
    );
    assert!(
        !k2_core::connections::are_local_peers(&boss, &peer),
        "nothing made from the hirer's own workspace"
    );
    assert_eq!(placements(&inst).len(), 1, "{:?}", placements(&inst));

    // To a third agent: only while the hirer may add connections itself.
    let (st, v) = connect(&stamped(&boss, &boss_path, &dev_path, &peer_handle));
    assert_eq!(
        (st.as_str(), v["error"]["code"].as_str()),
        ("403 Forbidden", Some("agents_create_connections_disabled")),
        "{v}"
    );
    assert!(!k2_core::connections::are_local_peers(&dev, &peer));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "UPDATE projects SET agents_can_create_connections = 1 WHERE id = ?1",
            rusqlite::params![boss],
        )
        .expect("\"Let this agent add connections\" on");
    }
    let mut with_note = stamped(&boss, &boss_path, &dev_path, &peer_handle);
    with_note.insert("note".into(), "be brief".into());
    let (st, v) = connect(&with_note);
    assert_eq!(st, "200 OK", "{v}");
    assert!(
        k2_core::connections::are_local_peers(&dev, &peer),
        "msg from {dev_handle} to {peer_handle} works"
    );
    // The note names the hirer that connected them, not the hired agent.
    for (path, other) in [(&dev_path, &peer_handle), (&peer_path, &dev_handle)] {
        let at = std::path::Path::new(path);
        let items: Vec<_> = k2_core::inbox::list_root(at)
            .into_iter()
            .filter(|i| i.title == format!("Connected to @{other}"))
            .collect();
        assert_eq!(items.len(), 1, "one note at {path}");
        let body = k2_core::inbox::read_by_id(at, &items[0].id).expect("read");
        assert!(
            body.contains(&format!(
                "Connected to @{other} by agent @{boss_handle}. Note: be brief"
            )),
            "{body}"
        );
    }
    assert!(
        !k2_core::connections::are_local_peers(&boss, &peer),
        "still nothing from the hirer's own"
    );

    // Hire switch off: the placement step no longer covers it, and an add
    // naming the hired workspace follows the 0.47.5 rule
    // (`misc_routes::connections_hire_target`): the hirer's own "add
    // connections" switch (on here) decides, the edge is the hired
    // workspace's, and nothing is made from the caller's own.
    switch(&boss, false);
    let (third, third_handle, _) = seed(home.path(), "thd");
    let (st, v) = connect(&stamped(&boss, &boss_path, &dev_path, &third_handle));
    assert_eq!(st, "200 OK", "{v}");
    assert!(k2_core::connections::are_local_peers(&dev, &third), "the hired workspace's edge");
    assert!(
        !k2_core::connections::are_local_peers(&boss, &third),
        "not silently the caller's own"
    );
    assert!(
        !k2_core::connections::are_local_peers(&boss, &peer),
        "not silently the caller's own"
    );
    // Its own workspace (its own path, or no claim at all) is as before.
    let (st, v) = connect(&stamped(&boss, &boss_path, &boss_path, &peer_handle));
    assert_eq!(st, "200 OK", "{v}");
    assert!(k2_core::connections::are_local_peers(&boss, &peer));
    let (other, other_handle, _) = seed(home.path(), "oth");
    let mut bare = stamped(&boss, &boss_path, &boss_path, &other_handle);
    bare.remove(crate::caller_workspace::CLIENT_PROJECT_KEY);
    let (st, v) = connect(&bare);
    assert_eq!(st, "200 OK", "{v}");
    assert!(k2_core::connections::are_local_peers(&boss, &other));
}

fn who_agent(ws: &str) -> Who {
    Who::Agent {
        project_id: ws.to_string(),
        session_id: format!("s-{ws}"),
    }
}

fn home_add(who: &Who, body: Value) -> (String, Value) {
    let r = handle(HOME_GROUPS_ADD, who, true, body.to_string().as_bytes());
    (
        r.status.to_string(),
        serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)),
    )
}

fn owner_rows_in(group: &str) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    homes_sync::pull(
        &conn,
        k2_core::notify_prefs::OWNER,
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

/// Bites: the hire record check for the Home group add, the hire switch
/// check for the agent's read.
#[test]
fn a_hiring_agent_puts_an_agent_it_hired_in_its_persons_home_group() {
    let home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (boss, _, _) = seed(home.path(), "boss");
    let (dev, dev_handle, dev_path) = seed(home.path(), "dev");
    let (owners, owners_handle, owners_path) = seed(home.path(), "own");
    let inst = hired(&agent_hire(&boss), &dev, &dev_handle, &dev_path);
    hired(
        &k2_core::hire::HireCaller::Owner,
        &owners,
        &owners_handle,
        &owners_path,
    );
    let me = who_agent(&boss);

    // No Home groups yet: said so, nothing made.
    switch(&boss, true);
    let (st, v) = home_add(&me, json!({ "workspace": dev_handle, "group": "Labs" }));
    assert_eq!(
        (st.as_str(), v["error"]["code"].as_str()),
        ("409 Conflict", Some(NO_GROUPS)),
        "{v}"
    );

    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let now = chrono::Utc::now().timestamp_millis();
        let groups = [
            json!({"kind": "home", "id": "g-labs", "name": "Alakazam Labs", "order": "V", "updatedAt": now}),
            json!({"kind": "home", "id": "g-home", "name": "Home", "order": "l", "updatedAt": now}),
        ];
        homes_sync::push(&conn, k2_core::notify_prefs::OWNER, "laptop", &groups, now)
            .expect("the owner's groups");
    }

    // The list: the owner's groups, and whether focus groups are on.
    let r = handle(HOME_GROUPS, &me, false, b"");
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(r.status, "200 OK", "{v}");
    assert_eq!(
        v["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .map(|g| g["name"].clone())
            .collect::<Vec<_>>(),
        vec![json!("Alakazam Labs"), json!("Home")]
    );
    assert!(v["focusGroupsOn"].is_boolean(), "{v}");

    // A dry run checks the group and writes nothing.
    let (st, v) = home_add(&me, json!({ "group": "alakazam", "dryRun": true }));
    assert_eq!(
        (
            st.as_str(),
            v["group"]["id"].as_str(),
            v["changed"].as_bool()
        ),
        ("200 OK", Some("g-labs"), Some(false)),
        "{v}"
    );
    assert!(owner_rows_in("g-labs").is_empty());

    // Its own hire: placed, on the hire's record; again: no change.
    let (st, v) = home_add(
        &me,
        json!({ "workspace": dev_handle, "group": "Alakazam Labs" }),
    );
    assert_eq!(
        (st.as_str(), v["changed"].as_bool()),
        ("200 OK", Some(true)),
        "{v}"
    );
    let server = crate::boot_status::server_id().expect("serverId");
    assert_eq!(
        owner_rows_in("g-labs"),
        vec![format!("{dev_handle}::{server}")]
    );
    assert_eq!(
        placements(&inst),
        vec![(
            EVENT_HOME.to_string(),
            format!("{dev_handle} in Home group 'Alakazam Labs'")
        )]
    );
    let (st, v) = home_add(&me, json!({ "workspace": dev_handle, "group": "g-labs" }));
    assert_eq!(
        (st.as_str(), v["changed"].as_bool()),
        ("200 OK", Some(false)),
        "{v}"
    );
    assert_eq!(placements(&inst).len(), 1, "nothing recorded twice");

    // A group that isn't there: not found, never made.
    let (st, v) = home_add(&me, json!({ "workspace": dev_handle, "group": "Kids" }));
    assert_eq!(
        (st.as_str(), v["error"]["code"].as_str()),
        ("404 Not Found", Some("not_found")),
        "{v}"
    );

    // One the owner hired: a person's step, naming what its card asks
    // with (`home-groups.add target= group= person=`).
    let (st, v) = home_add(&me, json!({ "workspace": owners_handle, "group": "Home" }));
    assert_eq!(
        (
            st.as_str(),
            v["error"]["code"].as_str(),
            v["error"]["target"].as_str(),
            v["error"]["group"].as_str(),
            v["error"]["person"].as_str()
        ),
        (
            "403 Forbidden",
            Some(NEEDS_PERSON),
            Some(owners_handle.as_str()),
            Some("Home"),
            Some(k2_core::notify_prefs::OWNER)
        ),
        "{v}"
    );
    assert!(owner_rows_in("g-home").is_empty());

    // The switch off: no placing, no reading.
    switch(&boss, false);
    let (st, v) = home_add(&me, json!({ "workspace": dev_handle, "group": "Home" }));
    assert_eq!(
        (st.as_str(), v["error"]["code"].as_str()),
        ("403 Forbidden", Some(NEEDS_PERSON)),
        "{v}"
    );
    let r = handle(HOME_GROUPS, &me, false, b"");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(owner_rows_in("g-home").is_empty());

    // The owner places any agent in their own groups; a shell tab can't.
    let (st, v) = home_add(
        &Who::Owner,
        json!({ "workspace": owners_handle, "group": "Home" }),
    );
    assert_eq!(
        (st.as_str(), v["changed"].as_bool()),
        ("200 OK", Some(true)),
        "{v}"
    );
    let (st, _) = home_add(
        &Who::Shell {
            project_id: boss.clone(),
            session_id: "tab".into(),
        },
        json!({ "workspace": dev_handle, "group": "Home" }),
    );
    assert_eq!(st, "403 Forbidden");

    // POST-only and GET-only.
    assert_eq!(
        handle(HOME_GROUPS_ADD, &Who::Owner, false, b"").status,
        "405 Method Not Allowed"
    );
    assert_eq!(
        handle(HOME_GROUPS, &Who::Owner, true, b"{}").status,
        "405 Method Not Allowed"
    );
}

#[test]
fn the_home_group_routes_are_hire_routes_and_agent_verbs() {
    for p in PATHS {
        assert!(crate::hire_routes::is_route(p), "{p}");
        assert!(
            crate::session_token::is_agent_verb(p),
            "{p}: an agent's passport reaches the handler"
        );
    }
    assert!(crate::hire_routes::is_post_route(HOME_GROUPS_ADD));
    assert!(!crate::hire_routes::is_post_route(HOME_GROUPS));
}
