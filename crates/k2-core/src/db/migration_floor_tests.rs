//! Row I6: an older build on a database a newer one migrated. Unknown
//! migrations are reported, never refused, except a floor migration, which
//! every build that does not know it refuses before writing anything.

use super::*;

fn total_changes(conn: &Connection) -> i64 {
    conn.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap()
}

fn migrated() -> Connection {
    fresh_test_connection()
}

#[test]
fn a_fresh_or_current_database_has_no_unknown_migrations() {
    let fresh = Connection::open_in_memory().unwrap();
    assert_eq!(check_known_migrations(&fresh).unwrap(), Vec::<String>::new());
    assert_eq!(check_known_migrations(&migrated()).unwrap(), Vec::<String>::new());
}

#[test]
fn a_newer_builds_migrations_are_reported_and_the_database_still_opens() {
    let conn = migrated();
    conn.execute_batch("INSERT INTO _migrations (name) VALUES ('0999_future_thing'), ('1000_later_thing');").unwrap();
    let before = total_changes(&conn);
    let got = check_known_migrations(&conn).unwrap();
    assert_eq!(got, vec!["0999_future_thing".to_string(), "1000_later_thing".to_string()]);
    assert_eq!(total_changes(&conn), before, "the check only reads");
    assert_eq!(
        unknown_migrations_line(&got),
        "this database was migrated by a newer build: 2 migrations this build does not know (0999_future_thing, 1000_later_thing); running on it"
    );
    // The runner still runs on it (a rollback to the previous release works).
    run_migrations(&conn).unwrap();
}

/// K2 (brand k2): a floor row is reported, never a stop for good (Steward
/// L3 S3: a row is plantable, and an undone switch could leave one).
#[cfg(k2_bridge_serve)]
#[test]
fn k2_reports_a_floor_migration_and_opens() {
    let conn = migrated();
    conn.execute_batch("INSERT INTO _migrations (name) VALUES ('1000_floor_k5_home');").unwrap();
    assert_eq!(check_known_migrations(&conn).unwrap(), vec!["1000_floor_k5_home".to_string()]);
}

#[cfg(not(k2_bridge_serve))]
#[test]
fn a_floor_migration_this_build_does_not_know_is_refused_before_any_write() {
    let conn = migrated();
    conn.execute_batch("INSERT INTO _migrations (name) VALUES ('0999_future_thing'), ('1000_floor_k5_home');").unwrap();
    let before = total_changes(&conn);
    let err = check_known_migrations(&conn).expect_err("a floor migration is refused");
    let msg = err.to_string();
    assert!(msg.contains(FLOOR_REFUSED), "{msg}");
    assert!(msg.contains("1000_floor_k5_home"), "{msg}");
    assert_eq!(total_changes(&conn), before, "nothing written");
}

#[test]
fn which_names_are_floor_migrations() {
    for yes in ["1000_floor_k5_home", "0400_floor_x", "1_floor_"] {
        assert!(is_floor_migration(yes), "{yes}");
    }
    for no in ["floor_x", "_floor_x", "1000_k5_floor", "1000_floorish", "10a0_floor_x", "1000-floor_x", ""] {
        assert!(!is_floor_migration(no), "{no}");
    }
}

/// This build never refuses its own database: none of its migrations is a
/// floor migration it would not know (it knows all of its own).
#[test]
fn this_builds_own_migrations_are_all_known() {
    let conn = migrated();
    let names: Vec<String> = conn
        .prepare("SELECT name FROM _migrations")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    assert!(!names.is_empty());
    assert!(check_known_migrations(&conn).unwrap().is_empty());
}
