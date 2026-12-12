//! `k2 agent hire --connect` from a session (0.47.5 field report). The
//! hire sends each add with the agent's passport and `project=<the hired
//! folder>`. The stamp used to make every one the hiring agent's OWN
//! connection: the hire printed `[done]`, the hired agent had none and its
//! `k2 msg` to the peer failed `not_connected`. Now the add is the hired
//! workspace's (under the hirer's own "add connections" switch), and an
//! agent naming any other workspace is refused, never retargeted.

use super::dispatch;
use crate::caller_workspace::{keep_client_project, stamp_principal};
use crate::session_token::HookPrincipal;
use k2_core::hire::{ledger, HireCaller};
use std::collections::HashMap;

/// A registered workspace: (id, path). `can_connect`: its own "Let this
/// agent add connections".
fn ws(tag: &str, can_connect: bool) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let path = format!("/tmp/hire-connect-{tag}-{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, agents_can_create_connections) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![id, tag, path, can_connect as i64],
    )
    .expect("insert project");
    (id, path)
}

/// `hirer`'s agent hired `hired` (the ledger rows `k2 agent hire` writes).
fn hire(hirer: &str, hired: &str, hired_path: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let inst = uuid::Uuid::new_v4().to_string();
    let caller = HireCaller::Agent { workspace_id: hirer.to_string() };
    ledger::insert_applying(&conn, &inst, &caller, None, "h", None, None, 1).expect("instance");
    ledger::add_member(&conn, &inst, hired, "lead", "hired", hired_path, true).expect("member");
}

/// The params the TCP arm and the cell socket hand the route for an
/// agent's request: its own `project=` kept, then the stamp.
fn as_agent(agent_id: &str, pairs: &[(&str, &str)]) -> HashMap<String, String> {
    let mut p: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    keep_client_project(&mut p);
    stamp_principal(&mut p, &HookPrincipal { workspace_uuid: agent_id.to_string(), agent_address: "agent".into() });
    p
}

fn call(p: &HashMap<String, String>) -> (String, serde_json::Value) {
    let r = dispatch("/cli/connections", p).expect("the route answers");
    let v: serde_json::Value =
        serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body));
    (r.status.to_string(), v)
}

fn remotes(id: &str) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceRemoteConnection::list_for_source(&conn, id)
        .expect("remote rows")
        .into_iter()
        .map(|r| r.remote_addr)
        .collect()
}

/// Local connections touching `id` (one row per pair, either side).
fn locals(id: &str) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT COUNT(*) FROM workspace_relations WHERE source_project_id = ?1 OR target_project_id = ?1",
        rusqlite::params![id],
        |r| r.get(0),
    )
    .expect("count relations")
}

#[test]
fn a_hirers_add_is_the_hired_workspaces_connection() {
    crate::test_support::with_temp_home(|| {
        let (a, a_path) = ws("hirer", true);
        let (b, b_path) = ws("hired", false);
        let (peer, peer_path) = ws("peer", false);
        hire(&a, &b, &b_path);

        // A federated peer, as in the report.
        let p = as_agent(&a, &[("project", &b_path), ("action", "add"), ("target", "x::remote.example")]);
        let (status, v) = call(&p);
        assert_eq!(status, "200 OK", "{v}");
        assert_eq!(v["success"], serde_json::json!(true), "{v}");
        assert_eq!(v["workspace"]["path"], serde_json::json!(b_path), "the answer names the hired workspace: {v}");
        assert_eq!(remotes(&b), vec!["x::remote.example".to_string()], "the hired agent has the connection");
        assert!(remotes(&a).is_empty(), "the hirer got no connection of its own: {:?}", remotes(&a));

        // A local peer: the same.
        let p = as_agent(&a, &[("project", &b_path), ("action", "add"), ("target", &peer_path)]);
        let (status, v) = call(&p);
        assert_eq!(status, "200 OK", "{v}");
        assert_eq!(v["workspace"]["path"], serde_json::json!(b_path), "{v}");
        assert_eq!(locals(&b), 1, "the hired agent is connected to the peer");
        assert_eq!(locals(&peer), 1, "the peer has the one connection");
        assert_eq!(locals(&a), 0, "the hirer is not connected to the peer");

        // Its own add still names its own workspace.
        let p = as_agent(&a, &[("project", &a_path), ("action", "add"), ("target", "y::remote.example")]);
        let (status, v) = call(&p);
        assert_eq!(status, "200 OK", "{v}");
        assert_eq!(v["workspace"]["path"], serde_json::json!(a_path), "{v}");
        assert_eq!(remotes(&a), vec!["y::remote.example".to_string()]);

        // And the hirer may remove what it added for its hire.
        let p = as_agent(&a, &[("project", &b_path), ("action", "remove"), ("target", "x::remote.example")]);
        let (status, v) = call(&p);
        assert_eq!(status, "200 OK", "{v}");
        assert!(remotes(&b).is_empty(), "removed from the hired workspace: {:?}", remotes(&b));
        assert_eq!(remotes(&a), vec!["y::remote.example".to_string()], "the hirer's own one stays");
    });
}

#[test]
fn another_workspace_is_refused_never_made_the_agents_own() {
    crate::test_support::with_temp_home(|| {
        let (a, _) = ws("hirer", true);
        let (other, other_path) = ws("not-hired", true);
        // Hired by a person (the owner): not this agent's hire.
        let (owned, owned_path) = ws("owners-hire", true);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            ledger::insert_applying(&conn, "inst-owner", &HireCaller::Owner, None, "h", None, None, 1)
                .expect("instance");
            ledger::add_member(&conn, "inst-owner", &owned, "lead", "o", &owned_path, true).expect("member");
        }
        for path in [&other_path, &owned_path] {
            let p = as_agent(&a, &[("project", path), ("action", "add"), ("target", "x::remote.example")]);
            let (status, v) = call(&p);
            assert_eq!(status, "403 Forbidden", "{path}: {v}");
            assert_eq!(v["error"]["code"], serde_json::json!("own_workspace_only"), "{path}: {v}");
        }
        assert!(remotes(&a).is_empty(), "nothing made for the agent itself: {:?}", remotes(&a));
        assert!(remotes(&other).is_empty(), "nothing made for the other workspace");
        assert!(remotes(&owned).is_empty(), "nothing made for the owner's hire");
    });
}

#[test]
fn the_hirers_own_switch_decides() {
    crate::test_support::with_temp_home(|| {
        let (a, _) = ws("hirer-off", false);
        // The hired agent's own switch on lends the hirer nothing.
        let (b, b_path) = ws("hired-on", true);
        hire(&a, &b, &b_path);
        let p = as_agent(&a, &[("project", &b_path), ("action", "add"), ("target", "x::remote.example")]);
        let (status, v) = call(&p);
        assert_eq!(status, "403 Forbidden", "{v}");
        assert_eq!(v["error"]["code"], serde_json::json!("agents_create_connections_disabled"), "{v}");
        assert!(remotes(&b).is_empty(), "nothing made for the hire");
        assert!(remotes(&a).is_empty(), "nothing made for the hirer");
    });
}

#[test]
fn a_folder_that_is_no_workspace_is_the_agents_own_as_before() {
    crate::test_support::with_temp_home(|| {
        let (a, a_path) = ws("hirer", true);
        let sub = format!("{a_path}/notes");
        let p = as_agent(&a, &[("project", &sub), ("action", "add"), ("target", "x::remote.example")]);
        let (status, v) = call(&p);
        assert_eq!(status, "200 OK", "{v}");
        assert_eq!(v["workspace"]["path"], serde_json::json!(a_path), "{v}");
        assert_eq!(remotes(&a), vec!["x::remote.example".to_string()]);
    });
}
