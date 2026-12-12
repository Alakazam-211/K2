//! "Sessions in the Thread" (0356, prd-sessions-in-the-thread S1): the
//! per-workspace switch defaults off, round-trips '0' / '1' through the
//! workspace setter, rides on the projects list for every client, and
//! refuses any other value without a write.

use super::*;
use uuid::Uuid;

fn website() -> String {
    let path = format!("/tmp/k2-settings-test-website-{}-{}", std::process::id(), Uuid::new_v4());
    let db = crate::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path) VALUES (?1, 'website', ?2)",
        rusqlite::params![Uuid::new_v4().to_string(), path],
    )
    .expect("insert project row");
    path
}

fn stored(path: &str) -> i64 {
    let db = crate::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT sessions_in_thread FROM projects WHERE path = ?1", rusqlite::params![path], |r| r.get(0))
        .expect("project row")
}

fn listed(path: &str) -> crate::db::schema::Project {
    let db = crate::db::shared();
    let conn = db.lock();
    crate::db::schema::Project::list(&conn).expect("list").into_iter().find(|p| p.path == path).expect("row")
}

#[test]
fn guard_sessions_in_thread_defaults_0_and_round_trips_0_1() {
    let path = website();
    assert_eq!(stored(&path), 0, "0356 default is off");
    assert!(allowed_project_setting_fields().contains(&"sessions_in_thread"), "on the workspace/set allowlist");

    update_project_setting(&path, "sessions_in_thread", "1").expect("on");
    assert_eq!(stored(&path), 1);
    update_project_setting(&path, "sessions_in_thread", "0").expect("off");
    assert_eq!(stored(&path), 0);
}

#[test]
fn guard_workspace_set_refuses_values_other_than_0_1() {
    let path = website();
    for bad in ["on", "true", "", "2", "auto", "-1"] {
        let err = update_project_setting(&path, "sessions_in_thread", bad).expect_err("only '0' or '1'");
        assert!(err.contains("sessions_in_thread"), "error must name the field, got {err}");
    }
    assert_eq!(stored(&path), 0, "a refused write changes nothing");
}

#[test]
fn guard_projects_list_carries_sessions_in_thread() {
    let path = website();
    let row = listed(&path);
    assert_eq!(row.sessions_in_thread, 0, "off on the list by default");
    assert_eq!(serde_json::to_value(&row).expect("json")["sessionsInThread"], 0, "camelCase on the wire");

    update_project_setting(&path, "sessions_in_thread", "1").expect("on");
    let row = listed(&path);
    assert_eq!(row.sessions_in_thread, 1, "the projects list carries it for every client");
    assert_eq!(serde_json::to_value(&row).expect("json")["sessionsInThread"], 1);
    let one = {
        let db = crate::db::shared();
        let conn = db.lock();
        crate::db::schema::Project::get(&conn, &row.id).expect("get")
    };
    assert_eq!(one.sessions_in_thread, 1, "Project::get carries it too");
    assert_eq!(one.design_mode_enabled, 1, "a neighbouring switch is untouched");
}
