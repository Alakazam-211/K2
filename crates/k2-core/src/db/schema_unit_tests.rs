//! Per-struct CRUD + invariant coverage for schema.rs. Each test
//! uses `crate::db::isolated_test_connection()` to get a fresh
//! in-memory SQLite with the full migration + seed sequence
//! applied — so tests can assert on specific row counts or state
//! transitions without worrying about pollution from sibling
//! tests.
//!
//! Coverage target: every public method on every schema struct
//! has at least a round-trip test (write → read → assert). Edge
//! cases (unique constraint violations, name validation, enabled
//! filter semantics) have dedicated tests.
use super::*;
use rusqlite::Connection;

fn fresh() -> Connection {
    crate::db::isolated_test_connection()
}

/// 0075 (K2 Mail): the migration applies — every mail table exists
/// and round-trips a row; the per-workspace override columns landed
/// on `projects`.
#[test]
fn mail_migration_applies_and_roundtrips() {
    let conn = fresh();
    conn.execute(
        "INSERT INTO mail_server (id, status, pinned_version, updated_at) \
             VALUES (1, 'installing', '0.16.0', 100)",
        [],
    )
    .expect("mail_server insert");
    conn.execute(
        "INSERT INTO mail_domains (id, domain, created_at) VALUES ('d1', 'acme.dev', 100)",
        [],
    )
    .expect("mail_domains insert");
    conn.execute(
        "INSERT INTO mail_relay_configs (id, created_at) VALUES ('r1', 100)",
        [],
    )
    .expect("mail_relay_configs insert");
    conn.execute(
        "INSERT INTO mail_addresses (id, address, domain_id, owner_project_id, created_at) \
             VALUES ('a1', 'scout@acme.dev', 'd1', 'p1', 100)",
        [],
    )
    .expect("mail_addresses insert");
    conn.execute(
        "INSERT INTO mail_outbound (id, owner_project_id, agent_name, from_address, \
             to_json, subject, created_at, updated_at) \
             VALUES ('o1', 'p1', 'scout', 'scout@acme.dev', '[\"x@example.com\"]', 's', 100, 100)",
        [],
    )
    .expect("mail_outbound insert");
    conn.execute(
        "INSERT INTO mail_doctor_runs (id, results_json, grade, ran_at) \
             VALUES ('dr1', '{}', 'warn', 100)",
        [],
    )
    .expect("mail_doctor_runs insert");

    // Defaults land per §12: receive-only, pending, smtp, active, pending.
    let (send_mode, status): (String, String) = conn
        .query_row(
            "SELECT send_mode, status FROM mail_domains WHERE id = 'd1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("domain read");
    assert_eq!(send_mode, "receive-only");
    assert_eq!(status, "pending");
    let kind: String = conn
        .query_row("SELECT kind FROM mail_relay_configs WHERE id = 'r1'", [], |r| r.get(0))
        .expect("relay read");
    assert_eq!(kind, "smtp");
    let addr_status: String = conn
        .query_row("SELECT status FROM mail_addresses WHERE id = 'a1'", [], |r| r.get(0))
        .expect("address read");
    assert_eq!(addr_status, "active");
    let out_status: String = conn
        .query_row("SELECT status FROM mail_outbound WHERE id = 'o1'", [], |r| r.get(0))
        .expect("outbound read");
    assert_eq!(out_status, "pending");

    // The per-workspace override columns exist on projects and
    // backfill to NULL (inherit-global).
    let pid = make_project_row(&conn, "/tmp/mail-mig-proj");
    let (send, cap): (Option<String>, Option<i64>) = conn
        .query_row(
            "SELECT mail_agent_send, mail_address_cap FROM projects WHERE id = ?1",
            params![pid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("projects override read");
    assert!(send.is_none() && cap.is_none(), "overrides backfill to NULL");

    // 0119: per-workspace mailbox quota defaults backfill to NULL
    // (inherit global 1 GB / 10k). 0 = unlimited is a later write.
    let (q_bytes, q_msgs): (Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT mail_quota_bytes, mail_quota_messages FROM projects WHERE id = ?1",
            params![pid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("projects quota override read");
    assert!(
        q_bytes.is_none() && q_msgs.is_none(),
        "quota overrides backfill to NULL"
    );
}

/// 0108 (workspace data sidecar): tables exist, singleton CHECK,
/// cap/passport columns NULL, cap_db DEFAULT 0.
#[test]
fn sql_sidecar_migration_0108_applies_and_roundtrips() {
    let conn = fresh();
    conn.execute(
        "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) \
             VALUES (1, 'running', 16, 'localhost', 100)",
        [],
    )
    .expect("sql_server insert");
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, created_at) \
             VALUES ('d1', 'p1', 'ws_p1', 100)",
        [],
    )
    .expect("sql_databases insert");
    let status: String = conn
        .query_row("SELECT status FROM sql_databases WHERE id = 'd1'", [], |r| r.get(0))
        .expect("db status");
    assert_eq!(status, "active");
    assert!(
        conn.execute(
            "INSERT INTO sql_server (id, status, updated_at) VALUES (2, 'running', 1)",
            [],
        )
        .is_err(),
        "sql_server id != 1 must be rejected"
    );
    assert!(
        conn.execute(
            "INSERT INTO sql_server (id, status, updated_at) VALUES (1, 'exploded', 1)",
            [],
        )
        .is_err(),
        "bad sql_server.status must be rejected"
    );
    let pid = make_project_row(&conn, "/tmp/sql-mig-proj");
    let (access, cap): (Option<String>, Option<i64>) = conn
        .query_row(
            "SELECT db_agent_access, db_active_cap FROM projects WHERE id = ?1",
            params![pid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("projects override read");
    assert!(access.is_none() && cap.is_none(), "overrides backfill to NULL");
    // Fresh api_keys row: cap_db defaults to 0 (fail-closed).
    conn.execute(
        "INSERT INTO api_keys (id, key_hash, scope, created_at) \
             VALUES ('k-sql-0108', 'abc', 'owner', 1)",
        [],
    )
    .expect("api key");
    let db_cap: i64 = conn
        .query_row("SELECT cap_db FROM api_keys WHERE id = 'k-sql-0108'", [], |r| r.get(0))
        .expect("cap_db");
    assert_eq!(db_cap, 0, "cap_db must fail closed");
}

/// 0109: sql_grants round-trip + bind_role + CHECK on level.
#[test]
fn sql_grants_migration_0109_applies_and_roundtrips() {
    let conn = fresh();
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, created_at) \
             VALUES ('d1', 'p1', 'ws_p1', 100)",
        [],
    )
    .expect("sql_databases insert");
    conn.execute(
        "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at) \
             VALUES ('d1', 'p2', 'read', 0, 100, 100)",
        [],
    )
    .expect("sql_grants insert");
    let (level, manage): (String, i64) = conn
        .query_row(
            "SELECT level, can_manage FROM sql_grants WHERE database_id = 'd1' AND project_id = 'p2'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("grant read");
    assert_eq!(level, "read");
    assert_eq!(manage, 0);
    conn.execute(
        "UPDATE sql_grants SET level = 'write', can_manage = 1, updated_at = 101 \
             WHERE database_id = 'd1' AND project_id = 'p2'",
        [],
    )
    .expect("grant upsert");
    let (level2, manage2): (String, i64) = conn
        .query_row(
            "SELECT level, can_manage FROM sql_grants WHERE database_id = 'd1' AND project_id = 'p2'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("grant reread");
    assert_eq!(level2, "write");
    assert_eq!(manage2, 1);
    assert!(
        conn.execute(
            "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at) \
                 VALUES ('d1', 'p3', 'admin', 0, 1, 1)",
            [],
        )
        .is_err(),
        "sql_grants.level must reject values other than read|write"
    );
    conn.execute(
        "UPDATE sql_databases SET bind_role = 'custom_role' WHERE id = 'd1'",
        [],
    )
    .expect("bind_role");
    let bind: Option<String> = conn
        .query_row("SELECT bind_role FROM sql_databases WHERE id = 'd1'", [], |r| r.get(0))
        .expect("bind read");
    assert_eq!(bind.as_deref(), Some("custom_role"));
    conn.execute("DELETE FROM sql_grants WHERE database_id = 'd1' AND project_id = 'p2'", [])
        .expect("revoke");
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM sql_grants WHERE database_id = 'd1'", [], |r| r.get(0))
        .expect("count");
    assert_eq!(n, 0);
}

/// 0116: status CHECK admits `test`; one test row per workspace;
/// live and test cannot share `name`; dropped still allows name reuse.
#[test]
fn sql_databases_status_test_0116_check_and_uniques() {
    let conn = fresh();
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, created_at) \
             VALUES ('d-live', 'p1', 'ws_p1', 100)",
        [],
    )
    .expect("live insert");
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, status, created_at) \
             VALUES ('d-test', 'p1', 'ws_p1_test', 'test', 101)",
        [],
    )
    .expect("test insert");
    let status: String = conn
        .query_row("SELECT status FROM sql_databases WHERE id = 'd-test'", [], |r| r.get(0))
        .expect("test status");
    assert_eq!(status, "test");
    assert!(
        conn.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, created_at) \
                 VALUES ('d-test-2', 'p1', 'ws_p1_other', 'test', 102)",
            [],
        )
        .is_err(),
        "one test row per workspace"
    );
    assert!(
        conn.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, created_at) \
                 VALUES ('d-clash', 'p1', 'ws_p1', 'test', 103)",
            [],
        )
        .is_err(),
        "live and test cannot share name"
    );
    assert!(
        conn.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, created_at) \
                 VALUES ('d-bogus', 'p1', 'ws_p1_bogus', 'scratch', 104)",
            [],
        )
        .is_err(),
        "status CHECK must reject values other than active|dropped|test"
    );
    conn.execute(
        "UPDATE sql_databases SET status = 'dropped', dropped_at = 200 WHERE id = 'd-test'",
        [],
    )
    .expect("drop test");
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, status, created_at) \
             VALUES ('d-test-re', 'p1', 'ws_p1_test', 'test', 201)",
        [],
    )
    .expect("reuse test name after drop");
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sql_databases WHERE project_id = 'p1' AND status = 'test'",
            [],
            |r| r.get(0),
        )
        .expect("count test");
    assert_eq!(n, 1, "still one live test row after recreate");
}

/// 0113: sql_grants.agent_secret_ref is nullable (upgrade path).
#[test]
fn sql_grants_agent_secret_ref_0113_nullable() {
    let conn = fresh();
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, created_at) \
             VALUES ('d1', 'p1', 'ws_p1', 100)",
        [],
    )
    .expect("sql_databases insert");
    conn.execute(
        "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at) \
             VALUES ('d1', 'p2', 'write', 0, 100, 100)",
        [],
    )
    .expect("grant without secret_ref");
    let sref: Option<String> = conn
        .query_row(
            "SELECT agent_secret_ref FROM sql_grants WHERE database_id = 'd1' AND project_id = 'p2'",
            [],
            |r| r.get(0),
        )
        .expect("secret_ref read");
    assert!(sref.is_none(), "0113 column must be nullable");
    conn.execute(
        "UPDATE sql_grants SET agent_secret_ref = 'dbsec_agent_test' \
             WHERE database_id = 'd1' AND project_id = 'p2'",
        [],
    )
    .expect("set secret_ref");
    let sref2: Option<String> = conn
        .query_row(
            "SELECT agent_secret_ref FROM sql_grants WHERE database_id = 'd1' AND project_id = 'p2'",
            [],
            |r| r.get(0),
        )
        .expect("secret_ref reread");
    assert_eq!(sref2.as_deref(), Some("dbsec_agent_test"));
}

/// 0122: relation rows are a child of sql_grants and cascade on delete.
#[test]
fn sql_grant_relations_0122_roundtrip_and_cascade() {
    let conn = fresh();
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, created_at) \
             VALUES ('d1', 'p1', 'ws_p1', 100)",
        [],
    )
    .expect("sql_databases insert");
    conn.execute(
        "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at) \
             VALUES ('d1', 'p2', 'read', 0, 100, 100)",
        [],
    )
    .expect("sql_grants insert");
    conn.execute(
        "INSERT INTO sql_grant_relations (database_id, project_id, schema_name, relation_name, position) \
             VALUES ('d1', 'p2', 'public', 'notes', 0), ('d1', 'p2', 'app', 'tasks', 1)",
        [],
    )
    .expect("two relation rows");
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sql_grant_relations WHERE database_id = 'd1' AND project_id = 'p2'",
            [],
            |r| r.get(0),
        )
        .expect("count relations");
    assert_eq!(n, 2);
    conn.execute(
        "DELETE FROM sql_grants WHERE database_id = 'd1' AND project_id = 'p2'",
        [],
    )
    .expect("delete parent");
    let left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sql_grant_relations WHERE database_id = 'd1'",
            [],
            |r| r.get(0),
        )
        .expect("count after cascade");
    assert_eq!(left, 0, "child rows must cascade with the grant");
}

/// 0072 (K2 Mail): the CHECK-constrained enums reject invalid
/// values loudly, and the singleton/uniqueness constraints hold.
#[test]
fn mail_migration_check_constraints_enforced() {
    let conn = fresh();
    // mail_server is a singleton: id must be 1.
    assert!(
        conn.execute(
            "INSERT INTO mail_server (id, status, pinned_version, updated_at) \
                 VALUES (2, 'running', '0.16.0', 1)",
            [],
        )
        .is_err(),
        "mail_server id != 1 must be rejected"
    );
    // Bad enum values are rejected on every CHECKed column.
    for (label, sql) in [
        (
            "mail_server.status",
            "INSERT INTO mail_server (id, status, pinned_version, updated_at) \
                 VALUES (1, 'exploded', '0.16.0', 1)",
        ),
        (
            "mail_domains.send_mode",
            "INSERT INTO mail_domains (id, domain, send_mode, created_at) \
                 VALUES ('dx', 'x.dev', 'carrier-pigeon', 1)",
        ),
        (
            "mail_domains.status",
            "INSERT INTO mail_domains (id, domain, status, created_at) \
                 VALUES ('dy', 'y.dev', 'maybe', 1)",
        ),
        (
            "mail_relay_configs.kind",
            "INSERT INTO mail_relay_configs (id, kind, created_at) \
                 VALUES ('rx', 'sendmail', 1)",
        ),
        (
            "mail_relay_configs.tls_kind",
            "INSERT INTO mail_relay_configs (id, tls_kind, created_at) \
                 VALUES ('ry', 'plaintext', 1)",
        ),
        (
            "mail_addresses.status",
            "INSERT INTO mail_addresses (id, address, domain_id, owner_project_id, status, created_at) \
                 VALUES ('ax', 'x@x.dev', 'd', 'p', 'zombie', 1)",
        ),
        (
            "mail_outbound.status",
            "INSERT INTO mail_outbound (id, owner_project_id, agent_name, from_address, to_json, subject, status, created_at, updated_at) \
                 VALUES ('ox', 'p', 'a', 'f@x.dev', '[]', 's', 'maybe', 1, 1)",
        ),
        (
            "mail_doctor_runs.grade",
            "INSERT INTO mail_doctor_runs (id, results_json, grade, ran_at) \
                 VALUES ('dx', '{}', 'A+', 1)",
        ),
    ] {
        assert!(conn.execute(sql, []).is_err(), "{label}: bad enum must be rejected");
    }
    // Duplicate domain / address / (owner, client_id) are rejected.
    conn.execute(
        "INSERT INTO mail_domains (id, domain, created_at) VALUES ('d1', 'acme.dev', 1)",
        [],
    )
    .expect("first domain");
    assert!(
        conn.execute(
            "INSERT INTO mail_domains (id, domain, created_at) VALUES ('d2', 'acme.dev', 1)",
            [],
        )
        .is_err(),
        "duplicate domain must be rejected"
    );
    conn.execute(
        "INSERT INTO mail_addresses (id, address, domain_id, owner_project_id, client_id, created_at) \
             VALUES ('a1', 'bot@acme.dev', 'd1', 'p1', 'signup-1', 1)",
        [],
    )
    .expect("first address");
    assert!(
        conn.execute(
            "INSERT INTO mail_addresses (id, address, domain_id, owner_project_id, client_id, created_at) \
                 VALUES ('a2', 'bot2@acme.dev', 'd1', 'p1', 'signup-1', 1)",
            [],
        )
        .is_err(),
        "duplicate (owner, client_id) must be rejected (idempotent minting)"
    );
    // ...but the same client_id under ANOTHER workspace is fine.
    conn.execute(
        "INSERT INTO mail_addresses (id, address, domain_id, owner_project_id, client_id, created_at) \
             VALUES ('a3', 'bot3@acme.dev', 'd1', 'p2', 'signup-1', 1)",
        [],
    )
    .expect("same client_id, different owner");
}

/// 0074 (K2 Mail S9): `mail_external_inboxes` applies — defaults
/// land (`imap` / `implicit-tls` / `connected`), the address is
/// UNIQUE, the CHECKed enums reject invalid values (there is no
/// plaintext TLS kind, by construction), and NO credential column
/// exists on the table.
#[test]
fn mail_external_inboxes_migration_defaults_and_constraints() {
    let conn = fresh();
    conn.execute(
        "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, \
             host, port, username, created_at) \
             VALUES ('x1', 'p1', 'rosita@example.com', 'imap.example.com', 993, \
             'rosita@example.com', 100)",
        [],
    )
    .expect("external inbox insert");
    let (kind, tls, status): (String, String, String) = conn
        .query_row(
            "SELECT kind, tls, status FROM mail_external_inboxes WHERE id = 'x1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("external inbox read");
    assert_eq!((kind.as_str(), tls.as_str(), status.as_str()), ("imap", "implicit-tls", "connected"));

    // One row per account — even bound to a DIFFERENT workspace.
    assert!(
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, \
                 host, port, username, created_at) \
                 VALUES ('x2', 'p2', 'rosita@example.com', 'imap.example.com', 993, 'u', 1)",
            [],
        )
        .is_err(),
        "duplicate email_address must be rejected"
    );
    for (label, sql) in [
        (
            "mail_external_inboxes.kind",
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, kind, \
                 host, port, username, created_at) \
                 VALUES ('xk', 'p', 'k@example.com', 'pop3', 'h', 993, 'u', 1)",
        ),
        (
            "mail_external_inboxes.tls",
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, tls, \
                 host, port, username, created_at) \
                 VALUES ('xt', 'p', 't@example.com', 'plaintext', 'h', 143, 'u', 1)",
        ),
        (
            "mail_external_inboxes.status",
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, status, \
                 host, port, username, created_at) \
                 VALUES ('xs', 'p', 's@example.com', 'maybe', 'h', 993, 'u', 1)",
        ),
    ] {
        assert!(conn.execute(sql, []).is_err(), "{label}: bad enum must be rejected");
    }
    // The vault, not the table, holds the secret: no password-ish
    // column may ever exist here.
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info('mail_external_inboxes')")
        .expect("table info");
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .expect("cols")
        .filter_map(Result::ok)
        .collect();
    for banned in ["password", "secret", "secret_ref", "pass"] {
        assert!(
            !cols.iter().any(|c| c.contains(banned)),
            "credential-shaped column '{banned}' must not exist: {cols:?}"
        );
    }
}

fn make_project_row(conn: &Connection, path: &str) -> String {
    // Every test that touches session/heartbeat/fire tables needs
    // a projects row because of the FK. This matches make_project
    // in concurrency_tests but is duplicated here to keep the two
    // test modules independent.
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
        params![id, "test", path],
    )
    .expect("insert project");
    id
}

// ── FocusGroup ────────────────────────────────────────────────
#[test]
fn focus_group_create_list_get_update_delete() {
    let conn = fresh();
    FocusGroup::create(&conn, "fg1", "Work", Some("#ff0000"), 0).unwrap();
    FocusGroup::create(&conn, "fg2", "Personal", None, 1).unwrap();

    let list = FocusGroup::list(&conn).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "Work");
    assert_eq!(list[1].name, "Personal");

    let fg = FocusGroup::get(&conn, "fg1").unwrap();
    assert_eq!(fg.color.as_deref(), Some("#ff0000"));

    FocusGroup::update(&conn, "fg1", Some("Work Rebranded"), None, None).unwrap();
    let fg = FocusGroup::get(&conn, "fg1").unwrap();
    assert_eq!(fg.name, "Work Rebranded");

    FocusGroup::delete(&conn, "fg2").unwrap();
    assert_eq!(FocusGroup::list(&conn).unwrap().len(), 1);
}

// ── Project ───────────────────────────────────────────────────
#[test]
fn project_create_list_get_delete_roundtrip() {
    let conn = fresh();
    // Baseline accounts for the `_orphan` + `_broadcast`
    // sentinel rows seeded by `db::seed_audit_sentinels` — they
    // exist so egress audit never fails FK when a signal's
    // workspace id doesn't match a real project.
    let baseline = Project::list(&conn).unwrap().len();

    let id = make_project_row(&conn, "/tmp/proj-cr");
    let all = Project::list(&conn).unwrap();
    assert_eq!(all.len(), baseline + 1);
    assert!(
        all.iter().any(|p| p.path == "/tmp/proj-cr"),
        "inserted project should appear in list"
    );

    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.id, id);
    assert_eq!(p.name, "test");

    Project::delete(&conn, &id).unwrap();
    assert_eq!(Project::list(&conn).unwrap().len(), baseline);
}

#[test]
fn project_heartbeat_enabled_is_live_aggregate_not_legacy_mode() {
    // Regression: `projects.heartbeat_enabled` used to be derived from the
    // legacy `heartbeat_mode` string and drifted out of sync with the
    // per-heartbeat `enabled` flags (the "Sarah" bug: mode='scheduled' but
    // every heartbeat disabled → flag wrongly reported 1, which lit the
    // autonomous badge and kept the session warm forever). `Project::list`
    // / `get` now compute it live as "any enabled, non-archived heartbeat".
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-hb-agg");

    // Force the legacy drift directly: mode='scheduled' with the stale
    // stored column set to 1 (exactly what Project::update used to write).
    conn.execute(
        "UPDATE projects SET heartbeat_mode = 'scheduled', heartbeat_enabled = 1 WHERE id = ?1",
        params![id],
    )
    .unwrap();
    let stored: i64 = conn
        .query_row("SELECT heartbeat_enabled FROM projects WHERE id = ?1", params![id], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, 1, "legacy stored column should be 1 (the drift we're defending against)");

    // No heartbeats yet → live aggregate must be 0 despite mode='scheduled'.
    assert_eq!(Project::get(&conn, &id).unwrap().heartbeat_enabled, 0);

    // Two heartbeats, both disabled → still 0 (the exact Sarah state).
    AgentHeartbeat::insert(&conn, "hb-default", &id, "default", "daily", "{}", "wakeup.md", false).unwrap();
    AgentHeartbeat::insert(&conn, "hb-triage", &id, "triage", "hourly", "{}", "wakeup.md", false).unwrap();
    assert_eq!(
        Project::get(&conn, &id).unwrap().heartbeat_enabled,
        0,
        "all heartbeats disabled → aggregate 0"
    );
    // And via list() (the renderer's actual source).
    let from_list = Project::list(&conn).unwrap().into_iter().find(|p| p.id == id).unwrap();
    assert_eq!(from_list.heartbeat_enabled, 0);

    // Enable one → aggregate flips to 1.
    AgentHeartbeat::set_enabled(&conn, &id, "triage", true).unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().heartbeat_enabled, 1);

    // Archive the only enabled one → back to 0 (archived ≠ live, matches scheduler).
    AgentHeartbeat::archive(&conn, &id, "triage").unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().heartbeat_enabled, 0, "archived heartbeat must not count");
}

#[test]
fn project_default_agent_is_null_after_migration_and_bare_insert() {
    // 0063 semantics: the column is nullable with NO default, so a row
    // created without an explicit value (and, by the same ALTER TABLE
    // backfill rule, every pre-migration row) reads None = "inherit the
    // global default at resolve time". Non-retroactivity hangs off this.
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-da-null");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(
        p.default_agent, None,
        "bare insert must leave default_agent NULL (inherit global)"
    );
    let from_list = Project::list(&conn)
        .unwrap()
        .into_iter()
        .find(|p| p.id == id)
        .expect("row must appear in list");
    assert_eq!(from_list.default_agent, None, "list() must read the same NULL");
}

#[test]
fn project_default_agent_update_roundtrip_set_and_clear() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-da-rt");

    // Set to a preset id (the canonical value shape).
    let preset_id = "0f9a1c2e-1111-4222-8333-444455556666";
    Project::update(
        &conn,
        &id,
        None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None,
        Some(Some(preset_id)),
        None, None,
    )
    .unwrap();
    assert_eq!(
        Project::get(&conn, &id).unwrap().default_agent.as_deref(),
        Some(preset_id),
        "preset-id value must round-trip"
    );

    // Legacy command token must be stored verbatim — shape is NOT
    // validated on write (Slice 0 defines tolerant matching read-side).
    Project::update(
        &conn,
        &id,
        None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None,
        Some(Some("claude")),
        None, None,
    )
    .unwrap();
    assert_eq!(
        Project::get(&conn, &id).unwrap().default_agent.as_deref(),
        Some("claude"),
        "legacy command token must be stored as given"
    );

    // Some(None) clears back to NULL = inherit global.
    Project::update(
        &conn,
        &id,
        None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None,
        Some(None),
        None, None,
    )
    .unwrap();
    assert_eq!(
        Project::get(&conn, &id).unwrap().default_agent,
        None,
        "Some(None) must clear the override back to NULL"
    );

    // None leaves the value untouched.
    Project::update(
        &conn,
        &id,
        None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None,
        Some(Some(preset_id)),
        None, None,
    )
    .unwrap();
    Project::update(
        &conn,
        &id,
        Some("renamed"),
        None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None, None, None,
    )
    .unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.name, "renamed");
    assert_eq!(
        p.default_agent.as_deref(),
        Some(preset_id),
        "an unrelated update must not touch default_agent"
    );
}

#[test]
fn project_default_model_update_roundtrip_set_and_clear() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-dm-rt");

    Project::update(
        &conn,
        &id,
        None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None, None,
        Some(Some("opus")),
        Some(1),
    )
    .unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.default_model.as_deref(), Some("opus"));
    assert_eq!(p.force_model_on_resume, 1);

    Project::update(
        &conn,
        &id,
        None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None, None,
        Some(Some("  ")),
        None,
    )
    .unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().default_model, None);
    assert_eq!(Project::get(&conn, &id).unwrap().force_model_on_resume, 1);

    Project::update(
        &conn,
        &id,
        None, None, None, None, None, None, None, None, None, None, None, None, None, None,
        None, None,
        Some(None),
        Some(0),
    )
    .unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.default_model, None);
    assert_eq!(p.force_model_on_resume, 0);
}

#[test]
fn project_db_agent_access_defaults_off_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-db-agent");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.db_agent_access, "off");
    let listed = Project::list(&conn).unwrap();
    let listed_p = listed.iter().find(|x| x.id == id).expect("listed");
    assert_eq!(listed_p.db_agent_access, "off");
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["dbAgentAccess"], "off");

    conn.execute(
        "UPDATE projects SET db_agent_access = 'write' WHERE id = ?1",
        params![id],
    )
    .unwrap();
    let written = Project::get(&conn, &id).unwrap();
    assert_eq!(written.db_agent_access, "write");
    assert_eq!(
        serde_json::to_value(&written).unwrap()["dbAgentAccess"],
        "write"
    );
}

#[test]
fn project_agents_can_manage_skin_defaults_off_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-agents-manage-skin");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_manage_skin, 0);
    let listed = Project::list(&conn).unwrap();
    let listed_p = listed.iter().find(|x| x.id == id).expect("listed");
    assert_eq!(listed_p.agents_can_manage_skin, 0);
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["agentsCanManageSkin"], 0);
    assert!(
        json.get("agents_can_manage_skin").is_none(),
        "must serialize camelCase, not snake: {json}"
    );

    conn.execute(
        "UPDATE projects SET agents_can_manage_skin = 1 WHERE id = ?1",
        params![id],
    )
    .unwrap();
    let written = Project::get(&conn, &id).unwrap();
    assert_eq!(written.agents_can_manage_skin, 1);
    assert_eq!(
        serde_json::to_value(&written).unwrap()["agentsCanManageSkin"],
        1
    );
}

#[test]
fn project_mail_manage_enabled_defaults_off_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-mail-manage");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.mail_manage_enabled, 0);
    let listed = Project::list(&conn).unwrap();
    let listed_p = listed.iter().find(|x| x.id == id).expect("listed");
    assert_eq!(listed_p.mail_manage_enabled, 0);
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["mailManageEnabled"], 0);
    assert!(
        json.get("mail_manage_enabled").is_none(),
        "must serialize camelCase, not snake: {json}"
    );

    conn.execute(
        "UPDATE projects SET mail_manage_enabled = 1 WHERE id = ?1",
        params![id],
    )
    .unwrap();
    let written = Project::get(&conn, &id).unwrap();
    assert_eq!(written.mail_manage_enabled, 1);
    assert_eq!(
        serde_json::to_value(&written).unwrap()["mailManageEnabled"],
        1
    );
}

#[test]
fn project_agents_can_manage_projects_defaults_on_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-agents-manage-projects");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_manage_projects, 1, "0162 default is ON (today's behaviour)");
    let listed = Project::list(&conn).unwrap();
    let listed_p = listed.iter().find(|x| x.id == id).expect("listed");
    assert_eq!(listed_p.agents_can_manage_projects, 1);
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["agentsCanManageProjects"], 1, "{json}");
    conn.execute(
        "UPDATE projects SET agents_can_manage_projects = 0 WHERE id = ?1",
        params![id],
    )
    .unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().agents_can_manage_projects, 0);
}

#[test]
fn project_agents_can_manage_gardens_defaults_off_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-agents-manage-gardens");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_manage_gardens, 0, "0181 default is OFF");
    let listed = Project::list(&conn).unwrap();
    assert_eq!(listed.iter().find(|x| x.id == id).expect("listed").agents_can_manage_gardens, 0);
    conn.execute("UPDATE projects SET agents_can_manage_gardens = 1 WHERE id = ?1", params![id]).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_manage_gardens, 1);
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["agentsCanManageGardens"], 1, "{json}");
}

#[test]
fn project_agents_can_manage_compute_defaults_off_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-agents-manage-compute");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_manage_compute, 0, "0194 default is OFF");
    let listed = Project::list(&conn).unwrap();
    assert_eq!(listed.iter().find(|x| x.id == id).expect("listed").agents_can_manage_compute, 0);
    conn.execute("UPDATE projects SET agents_can_manage_compute = 1 WHERE id = ?1", params![id]).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_manage_compute, 1);
    assert_eq!(p.agents_can_manage_gardens, 0, "a neighbouring switch is untouched");
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["agentsCanManageCompute"], 1, "{json}");
}

#[test]
fn project_agents_can_upgrade_postgres_defaults_off_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-agents-upgrade-postgres");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_upgrade_postgres, 0, "0201 default is OFF");
    let listed = Project::list(&conn).unwrap();
    assert_eq!(listed.iter().find(|x| x.id == id).expect("listed").agents_can_upgrade_postgres, 0);
    conn.execute("UPDATE projects SET agents_can_upgrade_postgres = 1 WHERE id = ?1", params![id]).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_upgrade_postgres, 1);
    assert_eq!(p.agents_can_manage_compute, 0, "a neighbouring switch is untouched");
    assert_eq!(p.app_cores, "[]", "the column before it still reads");
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["agentsCanUpgradePostgres"], 1, "{json}");
}

#[test]
fn project_agents_can_manage_app_users_defaults_off_reads_on_its_own_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-agents-app-users");
    assert_eq!(Project::get(&conn, &id).unwrap().agents_can_manage_app_users, 0, "0225 default is OFF");
    conn.execute("UPDATE projects SET agents_can_manage_app_users = 1 WHERE id = ?1", params![id]).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_manage_app_users, 1);
    assert_eq!(p.agents_can_upgrade_postgres, 0, "a neighbouring switch is untouched");
    let listed = Project::list(&conn).unwrap();
    assert_eq!(listed.iter().find(|x| x.id == id).expect("listed").agents_can_manage_app_users, 1);
    assert_eq!(serde_json::to_value(&p).unwrap()["agentsCanManageAppUsers"], 1);
    // A database before 0225 (no column) reads it as off, never fails.
    conn.execute_batch("ALTER TABLE projects DROP COLUMN agents_can_manage_app_users").unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().agents_can_manage_app_users, 0);
    assert_eq!(Project::list(&conn).unwrap().iter().find(|x| x.id == id).expect("listed").agents_can_manage_app_users, 0);
}

#[test]
fn project_mobile_tab_enabled_defaults_auto_reads_on_its_own_and_serializes_null() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-mobile-tab");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.mobile_tab_enabled, None, "0250 default is auto (NULL)");
    assert!(serde_json::to_value(&p).unwrap()["mobileTabEnabled"].is_null(), "auto is JSON null on the wire");
    conn.execute("UPDATE projects SET mobile_tab_enabled = 0 WHERE id = ?1", params![id]).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.mobile_tab_enabled, Some(0));
    assert_eq!(p.design_mode_enabled, 1, "a neighbouring switch is untouched");
    let listed = Project::list(&conn).unwrap();
    assert_eq!(listed.iter().find(|x| x.id == id).expect("listed").mobile_tab_enabled, Some(0));
    assert_eq!(serde_json::to_value(&p).unwrap()["mobileTabEnabled"], 0);
    // A database before 0250 (no column) reads it as auto, never fails.
    conn.execute_batch("ALTER TABLE projects DROP COLUMN mobile_tab_enabled").unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().mobile_tab_enabled, None);
    assert_eq!(Project::list(&conn).unwrap().iter().find(|x| x.id == id).expect("listed").mobile_tab_enabled, None);
}

#[test]
fn project_agents_can_manage_agents_defaults_off_and_serializes_camel_case() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-agents-manage");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!(p.agents_can_manage_agents, 0, "0132 default is off");
    let listed = Project::list(&conn).unwrap();
    let listed_p = listed.iter().find(|x| x.id == id).expect("listed");
    assert_eq!(listed_p.agents_can_manage_agents, 0);
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(json["agentsCanManageAgents"], 0, "{json}");
    conn.execute(
        "UPDATE projects SET agents_can_manage_agents = 1 WHERE id = ?1",
        params![id],
    )
    .unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().agents_can_manage_agents, 1);
    // Sidecar tab-row columns exist (0132).
    conn.execute(
        "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, created_by, brief_path, adopt_since) \
             VALUES (?1, 'pg-0132', 'tab-pg-0132', 'owner', '.k2/sidecars/x/BRIEF.md', 5)",
        params![id],
    )
    .expect("0132 tab-row columns");
}

/// 0299: "Let this agent hire agents" is its own column, off by default,
/// read by get and list, and apart from the sidecar switch.
#[test]
fn project_agents_can_hire_agents_is_its_own_switch() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-agents-hire");
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!((p.agents_can_manage_agents, p.agents_can_hire_agents), (0, 0), "0299 default is off");
    assert_eq!(serde_json::to_value(&p).unwrap()["agentsCanHireAgents"], 0);
    conn.execute("UPDATE projects SET agents_can_hire_agents = 1 WHERE id = ?1", params![id]).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert_eq!((p.agents_can_manage_agents, p.agents_can_hire_agents), (0, 1), "hiring alone");
    let listed = Project::list(&conn).unwrap();
    let listed_p = listed.iter().find(|x| x.id == id).expect("listed");
    assert_eq!((listed_p.agents_can_manage_agents, listed_p.agents_can_hire_agents), (0, 1));
    assert_eq!(serde_json::to_value(listed_p).unwrap()["agentsCanHireAgents"], 1);
}

#[test]
fn project_path_unique_constraint_rejects_duplicate() {
    let conn = fresh();
    let path = "/tmp/proj-dup";
    make_project_row(&conn, path);
    // Second insert with same path must fail.
    let id2 = uuid::Uuid::new_v4().to_string();
    let err = conn.execute(
        "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
        params![id2, "other", path],
    );
    assert!(err.is_err(), "duplicate path should violate unique index");
}

#[test]
fn project_touch_and_clear_interaction() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-touch");
    Project::touch_interaction(&conn, &id).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert!(p.last_interaction_at.is_some(), "touch should set timestamp");

    Project::clear_interaction(&conn, &id).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert!(p.last_interaction_at.is_none(), "clear should null timestamp");
}

#[test]
fn project_update_last_opened_sets_timestamp() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-opened");
    Project::update_last_opened(&conn, &id).unwrap();
    let p = Project::get(&conn, &id).unwrap();
    assert!(p.last_opened_at.is_some());
}

// ── WorkspaceSession ─────────────────────────────────────────
//
// Post-0.37.0: one row per project_id, enforced by schema-level
// UNIQUE(project_id) (migration 0039). Tests assert the post-state
// invariant directly — no `unwrap_or` fallbacks that would mask a
// regression to the old multi-row shape.
#[test]
fn workspace_session_upsert_then_get() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/as1");
    WorkspaceSession::upsert(
        &conn, "sess-1", &pid, Some("term-7"), None, "claude", "manager", "sleeping",
    )
    .unwrap();

    let s = WorkspaceSession::get(&conn, &pid)
        .unwrap()
        .expect("session exists");
    assert_eq!(s.id, "sess-1");
    assert_eq!(s.terminal_id.as_deref(), Some("term-7"));
    assert_eq!(s.status, "sleeping");
}

#[test]
fn workspace_session_upsert_updates_existing_row() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/as2");
    WorkspaceSession::upsert(
        &conn, "s1", &pid, Some("t1"), None, "claude", "manager", "sleeping",
    )
    .unwrap();
    WorkspaceSession::upsert(
        &conn, "s2", &pid, Some("t2"), Some("scid"), "codex", "user", "running",
    )
    .unwrap();

    // Same project_id — second upsert replaces the row's payload.
    let s = WorkspaceSession::get(&conn, &pid).unwrap().unwrap();
    assert_eq!(s.terminal_id.as_deref(), Some("t2"));
    assert_eq!(s.harness, "codex");
    assert_eq!(s.status, "running");
    assert_eq!(s.session_id.as_deref(), Some("scid"));
}

#[test]
fn workspace_session_unique_constraint_on_project_id() {
    // The product invariant ("a workspace IS its agent") is the
    // schema constraint. Two raw inserts with the same project_id
    // must be rejected by SQLite — no application code can violate
    // the one-row-per-workspace rule.
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/as3");
    WorkspaceSession::upsert(
        &conn, "s1", &pid, None, None, "claude", "manager", "sleeping",
    )
    .unwrap();
    let err = conn.execute(
        "INSERT INTO workspace_sessions (id, project_id, harness, owner, status) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
        params!["sX", &pid, "claude", "manager", "sleeping"],
    );
    assert!(err.is_err(), "UNIQUE(project_id) must reject");
}

#[test]
fn workspace_session_get_by_terminal_id() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/as-term");
    WorkspaceSession::upsert(
        &conn, "sa", &pid, Some("terminal-99"), None, "claude", "manager", "running",
    )
    .unwrap();
    let s = WorkspaceSession::get_by_terminal_id(&conn, "terminal-99")
        .unwrap()
        .unwrap();
    assert_eq!(s.project_id, pid);
    let none = WorkspaceSession::get_by_terminal_id(&conn, "no-such").unwrap();
    assert!(none.is_none());
}

#[test]
fn workspace_session_update_status_and_message() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/as-sm");
    WorkspaceSession::upsert(
        &conn, "s", &pid, None, None, "claude", "manager", "sleeping",
    )
    .unwrap();

    let n = WorkspaceSession::update_status(&conn, &pid, "running").unwrap();
    assert_eq!(n, 1);
    WorkspaceSession::update_status_message(&conn, &pid, "spawning PTY").unwrap();
    let s = WorkspaceSession::get(&conn, &pid).unwrap().unwrap();
    assert_eq!(s.status, "running");
    assert_eq!(s.status_message.as_deref(), Some("spawning PTY"));
}

#[test]
fn workspace_session_session_id_set_and_clear() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/as-sid");
    WorkspaceSession::upsert(
        &conn, "s", &pid, None, None, "claude", "manager", "sleeping",
    )
    .unwrap();
    WorkspaceSession::update_session_id(&conn, &pid, "claude-abcd").unwrap();
    assert_eq!(
        WorkspaceSession::get(&conn, &pid).unwrap().unwrap().session_id.as_deref(),
        Some("claude-abcd")
    );
    WorkspaceSession::clear_session_id(&conn, &pid).unwrap();
    assert!(WorkspaceSession::get(&conn, &pid).unwrap().unwrap().session_id.is_none());
}

#[test]
fn workspace_session_wake_counter_increments_and_resets() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/as-wc");
    WorkspaceSession::upsert(
        &conn, "s", &pid, None, None, "claude", "manager", "sleeping",
    )
    .unwrap();
    assert_eq!(WorkspaceSession::bump_wake_counter(&conn, &pid).unwrap(), 1);
    assert_eq!(WorkspaceSession::bump_wake_counter(&conn, &pid).unwrap(), 2);
    assert_eq!(WorkspaceSession::bump_wake_counter(&conn, &pid).unwrap(), 3);
    WorkspaceSession::reset_wake_counter(&conn, &pid).unwrap();
    assert_eq!(WorkspaceSession::bump_wake_counter(&conn, &pid).unwrap(), 1);
}

#[test]
fn workspace_session_delete_removes_row() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/as-del");
    WorkspaceSession::upsert(
        &conn, "s", &pid, None, None, "claude", "manager", "sleeping",
    )
    .unwrap();
    assert!(WorkspaceSession::get(&conn, &pid).unwrap().is_some());
    let n = WorkspaceSession::delete(&conn, &pid).unwrap();
    assert_eq!(n, 1);
    assert!(WorkspaceSession::get(&conn, &pid).unwrap().is_none());
}

// ── AgentHeartbeat ────────────────────────────────────────────
#[test]
fn heartbeat_validate_name_rejects_empty() {
    assert!(AgentHeartbeat::validate_name("").is_err());
}

#[test]
fn heartbeat_validate_name_rejects_reserved() {
    assert!(AgentHeartbeat::validate_name("default").is_err());
    assert!(AgentHeartbeat::validate_name("legacy").is_err());
}

#[test]
fn heartbeat_validate_name_rejects_uppercase() {
    assert!(AgentHeartbeat::validate_name("MyHeartbeat").is_err());
}

#[test]
fn heartbeat_validate_name_rejects_leading_trailing_hyphen() {
    assert!(AgentHeartbeat::validate_name("-foo").is_err());
    assert!(AgentHeartbeat::validate_name("foo-").is_err());
}

#[test]
fn heartbeat_validate_name_accepts_valid() {
    assert!(AgentHeartbeat::validate_name("nightly").is_ok());
    assert!(AgentHeartbeat::validate_name("morning-1").is_ok());
    assert!(AgentHeartbeat::validate_name("h1").is_ok());
}

#[test]
fn heartbeat_insert_list_get_delete() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-c");
    AgentHeartbeat::insert(
        &conn, "hb1", &pid, "nightly", "60m", "{}", "agents/foo/heartbeats/nightly/WAKEUP.md", true,
    )
    .unwrap();
    AgentHeartbeat::insert(
        &conn, "hb2", &pid, "morning", "30m", "{}", "agents/foo/heartbeats/morning/WAKEUP.md", false,
    )
    .unwrap();

    let list = AgentHeartbeat::list_by_project(&conn, &pid).unwrap();
    assert_eq!(list.len(), 2);
    // list is ORDER BY name — morning < nightly
    assert_eq!(list[0].name, "morning");
    assert_eq!(list[1].name, "nightly");

    let enabled_only = AgentHeartbeat::list_enabled(&conn, &pid).unwrap();
    assert_eq!(enabled_only.len(), 1);
    assert_eq!(enabled_only[0].name, "nightly");

    let h = AgentHeartbeat::get_by_name(&conn, &pid, "nightly").unwrap().unwrap();
    assert_eq!(h.frequency, "60m");

    let n = AgentHeartbeat::delete(&conn, &pid, "morning").unwrap();
    assert_eq!(n, 1);
    assert_eq!(AgentHeartbeat::list_by_project(&conn, &pid).unwrap().len(), 1);
}

#[test]
fn heartbeat_set_enabled_toggles() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-en");
    AgentHeartbeat::insert(
        &conn, "hb1", &pid, "weekly", "7d", "{}", "agents/foo/heartbeats/weekly/WAKEUP.md", false,
    )
    .unwrap();
    AgentHeartbeat::set_enabled(&conn, &pid, "weekly", true).unwrap();
    let h = AgentHeartbeat::get_by_name(&conn, &pid, "weekly").unwrap().unwrap();
    assert!(h.enabled);
    AgentHeartbeat::set_enabled(&conn, &pid, "weekly", false).unwrap();
    assert!(!AgentHeartbeat::get_by_name(&conn, &pid, "weekly").unwrap().unwrap().enabled);
}

#[test]
fn heartbeat_update_schedule_and_wakeup_path() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-upd");
    AgentHeartbeat::insert(
        &conn, "hb1", &pid, "pulse", "60m", "{\"x\":1}", "path1", true,
    )
    .unwrap();
    AgentHeartbeat::update_schedule(&conn, &pid, "pulse", "30m", "{\"x\":2}").unwrap();
    let h = AgentHeartbeat::get_by_name(&conn, &pid, "pulse").unwrap().unwrap();
    assert_eq!(h.frequency, "30m");
    assert_eq!(h.spec_json, "{\"x\":2}");

    AgentHeartbeat::update_wakeup_path(&conn, &pid, "pulse", "new/path").unwrap();
    let h = AgentHeartbeat::get_by_name(&conn, &pid, "pulse").unwrap().unwrap();
    assert_eq!(h.wakeup_path, "new/path");
}

#[test]
fn heartbeat_stamp_last_fired_sets_rfc3339() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-fire");
    AgentHeartbeat::insert(
        &conn, "hb1", &pid, "hb", "60m", "{}", "p", true,
    )
    .unwrap();
    AgentHeartbeat::stamp_last_fired(&conn, &pid, "hb").unwrap();
    let h = AgentHeartbeat::get_by_name(&conn, &pid, "hb").unwrap().unwrap();
    let ts = h.last_fired.expect("last_fired set");
    // RFC3339 sanity — "YYYY-MM-DDTHH:MM:SS..."
    assert!(ts.contains('T'), "expected RFC3339 timestamp, got: {}", ts);
    assert!(chrono::DateTime::parse_from_rfc3339(&ts).is_ok(), "parseable RFC3339: {}", ts);
}

// ── 0.36.0 fields: last_session_id + archived_at ──────────────

#[test]
fn heartbeat_save_session_id_writes_value() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-sid");
    AgentHeartbeat::insert(
        &conn, "hb1", &pid, "triage", "60m", "{}", "p", true,
    )
    .unwrap();
    let pre = AgentHeartbeat::get_by_name(&conn, &pid, "triage").unwrap().unwrap();
    assert!(pre.last_session_id.is_none(), "fresh row has no session id");

    let n = AgentHeartbeat::save_session_id(&conn, &pid, "triage", "claude-xyz").unwrap();
    assert_eq!(n, 1);

    let h = AgentHeartbeat::get_by_name(&conn, &pid, "triage").unwrap().unwrap();
    assert_eq!(h.last_session_id.as_deref(), Some("claude-xyz"));
    // An automatic fire stamps the conversation id only. session_provider
    // stays null so the next fire still probes the default-agent adapter.
    assert!(
        h.session_provider.is_none(),
        "save_session_id must not stamp session_provider"
    );
}

// ── 0036: active_terminal_id + surfaced flag (heartbeat-active-session PRD) ──

#[test]
fn heartbeat_active_terminal_round_trip() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-active");
    AgentHeartbeat::insert(&conn, "hb1", &pid, "daily", "60m", "{}", "p", true).unwrap();

    // Fresh row has no live PTY.
    let pre = AgentHeartbeat::get_by_name(&conn, &pid, "daily").unwrap().unwrap();
    assert!(pre.active_terminal_id.is_none());

    // Stamp a terminal id.
    let n = AgentHeartbeat::save_active_terminal_id(&conn, &pid, "daily", "wake-corvina-abc").unwrap();
    assert_eq!(n, 1);
    let mid = AgentHeartbeat::get_by_name(&conn, &pid, "daily").unwrap().unwrap();
    assert_eq!(mid.active_terminal_id.as_deref(), Some("wake-corvina-abc"));

    // Clear it (e.g., child-exit observer).
    let n = AgentHeartbeat::clear_active_terminal_id(&conn, &pid, "daily").unwrap();
    assert_eq!(n, 1);
    let cleared = AgentHeartbeat::get_by_name(&conn, &pid, "daily").unwrap().unwrap();
    assert!(cleared.active_terminal_id.is_none());
}

#[test]
fn heartbeat_clear_active_by_terminal_id_targets_matching_rows() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-clear-by-tid");
    // Two heartbeats, two distinct terminal ids.
    AgentHeartbeat::insert(&conn, "hb1", &pid, "morning", "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::insert(&conn, "hb2", &pid, "evening", "60m", "{}", "p2", true).unwrap();
    AgentHeartbeat::save_active_terminal_id(&conn, &pid, "morning", "term-1").unwrap();
    AgentHeartbeat::save_active_terminal_id(&conn, &pid, "evening", "term-2").unwrap();

    // Simulate term-1 exiting — should null morning's column only.
    let n = AgentHeartbeat::clear_active_terminal_id_by_terminal(&conn, "term-1").unwrap();
    assert_eq!(n, 1);
    assert!(AgentHeartbeat::get_by_name(&conn, &pid, "morning").unwrap().unwrap().active_terminal_id.is_none());
    assert_eq!(
        AgentHeartbeat::get_by_name(&conn, &pid, "evening").unwrap().unwrap().active_terminal_id.as_deref(),
        Some("term-2"),
    );
}

#[test]
fn heartbeat_list_with_active_terminal_returns_only_non_null() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-list-active");
    AgentHeartbeat::insert(&conn, "hb1", &pid, "with-term", "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::insert(&conn, "hb2", &pid, "no-term", "60m", "{}", "p2", true).unwrap();
    AgentHeartbeat::save_active_terminal_id(&conn, &pid, "with-term", "term-x").unwrap();

    let rows = AgentHeartbeat::list_with_active_terminal(&conn).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "with-term");
    assert_eq!(rows[0].2, "term-x");
}

#[test]
fn agent_session_surfaced_round_trip() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/sess-surfaced");

    // Fresh upsert — surfaced defaults to 0.
    WorkspaceSession::upsert(
        &conn, "s1", &pid,
        Some("term-1"), None, "claude", "system", "running",
    )
    .unwrap();
    assert!(!WorkspaceSession::is_surfaced(&conn, &pid).unwrap());

    // Flip on.
    let n = WorkspaceSession::set_surfaced(&conn, &pid, true).unwrap();
    assert_eq!(n, 1);
    assert!(WorkspaceSession::is_surfaced(&conn, &pid).unwrap());

    // Flip off.
    WorkspaceSession::set_surfaced(&conn, &pid, false).unwrap();
    assert!(!WorkspaceSession::is_surfaced(&conn, &pid).unwrap());
}

#[test]
fn workspace_session_surfaced_default_false_for_missing_row() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/sess-missing");
    // No row inserted — query should return false, not error.
    assert!(!WorkspaceSession::is_surfaced(&conn, &pid).unwrap());
}

#[test]
fn heartbeat_archive_sets_timestamp_and_is_idempotent() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-arch");
    AgentHeartbeat::insert(
        &conn, "hb1", &pid, "weekly", "7d", "{}", "p", true,
    )
    .unwrap();

    // First archive — sets the timestamp.
    let n1 = AgentHeartbeat::archive(&conn, &pid, "weekly").unwrap();
    assert_eq!(n1, 1, "first archive updates one row");
    let archived_first = AgentHeartbeat::get_by_name(&conn, &pid, "weekly")
        .unwrap()
        .unwrap()
        .archived_at
        .expect("archived_at set after archive");

    // Second archive — no-op (the WHERE clause excludes already-archived rows).
    let n2 = AgentHeartbeat::archive(&conn, &pid, "weekly").unwrap();
    assert_eq!(n2, 0, "re-archive of an archived row is a no-op");

    let archived_second = AgentHeartbeat::get_by_name(&conn, &pid, "weekly")
        .unwrap()
        .unwrap()
        .archived_at
        .expect("archived_at preserved after no-op re-archive");
    assert_eq!(
        archived_first, archived_second,
        "archived_at timestamp must NOT change on re-archive"
    );
}

#[test]
fn heartbeat_clear_session_id_nulls_only_target_row() {
    // Self-heal (smart_launch) calls clear_session_id when the
    // saved session_id points at a JSONL that no longer exists
    // on disk — daemon-restart-during-spawn race. The clear must
    // be scoped to (project_id, name) and leave other heartbeats
    // and other workspaces untouched.
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-clear-sid");
    AgentHeartbeat::insert(
        &conn, "hb-target", &pid, "fast-test", "hourly", "{}", "p1", true,
    )
    .unwrap();
    AgentHeartbeat::insert(
        &conn, "hb-other", &pid, "other-hb", "hourly", "{}", "p2", true,
    )
    .unwrap();
    // Seed both heartbeats with a session_id; clearing the target
    // must leave the sibling intact.
    AgentHeartbeat::save_session_id(&conn, &pid, "fast-test", "ghost-uuid")
        .unwrap();
    AgentHeartbeat::save_session_id(&conn, &pid, "other-hb", "alive-uuid")
        .unwrap();

    let n = AgentHeartbeat::clear_session_id(&conn, &pid, "fast-test").unwrap();
    assert_eq!(n, 1, "exactly one row should be cleared");

    let cleared = AgentHeartbeat::get_by_name(&conn, &pid, "fast-test")
        .unwrap()
        .unwrap();
    assert!(
        cleared.last_session_id.is_none(),
        "fast-test last_session_id must be NULL after clear"
    );

    let untouched = AgentHeartbeat::get_by_name(&conn, &pid, "other-hb")
        .unwrap()
        .unwrap();
    assert_eq!(
        untouched.last_session_id.as_deref(),
        Some("alive-uuid"),
        "sibling heartbeat's session_id must be preserved"
    );
}

#[test]
fn heartbeat_unarchive_clears_timestamp() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-un");
    AgentHeartbeat::insert(
        &conn, "hb1", &pid, "monthly", "30d", "{}", "p", true,
    )
    .unwrap();
    AgentHeartbeat::archive(&conn, &pid, "monthly").unwrap();
    assert!(AgentHeartbeat::get_by_name(&conn, &pid, "monthly").unwrap().unwrap().archived_at.is_some());

    let n = AgentHeartbeat::unarchive(&conn, &pid, "monthly").unwrap();
    assert_eq!(n, 1);
    assert!(AgentHeartbeat::get_by_name(&conn, &pid, "monthly").unwrap().unwrap().archived_at.is_none());
}

#[test]
fn heartbeat_list_active_excludes_archived() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-lact");
    AgentHeartbeat::insert(&conn, "hb1", &pid, "alpha", "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::insert(&conn, "hb2", &pid, "beta",  "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::insert(&conn, "hb3", &pid, "gamma", "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::archive(&conn, &pid, "beta").unwrap();

    let active = AgentHeartbeat::list_active(&conn, &pid).unwrap();
    let names: Vec<&str> = active.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, vec!["alpha", "gamma"], "archived row must not appear in list_active");
}

#[test]
fn heartbeat_list_archived_returns_only_archived_rows() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-larc");
    AgentHeartbeat::insert(&conn, "hb1", &pid, "alpha", "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::insert(&conn, "hb2", &pid, "beta",  "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::archive(&conn, &pid, "beta").unwrap();

    let archived = AgentHeartbeat::list_archived(&conn, &pid).unwrap();
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].name, "beta");
    assert!(archived[0].archived_at.is_some());
}

#[test]
fn heartbeat_list_enabled_excludes_archived_even_when_enabled() {
    // The scheduler-tick path uses list_enabled; archiving must
    // stop a heartbeat from firing even if enabled was never
    // toggled off before archive.
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hb-len");
    AgentHeartbeat::insert(&conn, "hb1", &pid, "live",     "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::insert(&conn, "hb2", &pid, "retired",  "60m", "{}", "p", true).unwrap();
    AgentHeartbeat::archive(&conn, &pid, "retired").unwrap();

    let enabled = AgentHeartbeat::list_enabled(&conn, &pid).unwrap();
    let names: Vec<&str> = enabled.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["live"],
        "archived heartbeat must be skipped by the tick evaluator"
    );
}

#[test]
fn migration_0034_default_show_heartbeat_sessions_is_zero() {
    // Bare projects row — no explicit show_heartbeat_sessions value.
    // Migration 0034 sets DEFAULT 0, so freshly-inserted rows must
    // have it as 0 (silent autonomous mode is the v2-headless default).
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/proj-0034");
    let v: i64 = conn
        .query_row(
            "SELECT show_heartbeat_sessions FROM projects WHERE id = ?1",
            params![pid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(v, 0, "show_heartbeat_sessions must default to 0 (off)");
}

// ── ActivityFeedEntry ─────────────────────────────────────────
#[test]
fn activity_feed_insert_and_list_by_project() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/af");
    let id1 = ActivityFeedEntry::insert(
        &conn, &pid, Some("alice"), "wake.start", None, None, None, Some("kick"), None,
    )
    .unwrap();
    let id2 = ActivityFeedEntry::insert(
        &conn, &pid, Some("alice"), "wake.end", None, None, None, Some("done"), None,
    )
    .unwrap();
    assert!(id2 > id1);

    let rows = ActivityFeedEntry::list_by_project(&conn, &pid, 10, 0).unwrap();
    assert_eq!(rows.len(), 2);
    // ORDER BY created_at DESC — newest first. Matching timestamps
    // (unixepoch() resolves to seconds) can tie; we only assert
    // both rows came back.
    assert!(rows.iter().any(|r| r.event_type == "wake.start"));
    assert!(rows.iter().any(|r| r.event_type == "wake.end"));
}

#[test]
fn activity_feed_list_by_actor_matches_actor_from_or_to() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/af-b");
    ActivityFeedEntry::insert(&conn, &pid, Some("alice"), "x", None, None, None, None, None).unwrap();
    ActivityFeedEntry::insert(&conn, &pid, None, "y", Some("alice"), Some("bob"), None, None, None).unwrap();
    ActivityFeedEntry::insert(&conn, &pid, None, "z", Some("carol"), Some("alice"), None, None, None).unwrap();
    ActivityFeedEntry::insert(&conn, &pid, None, "w", Some("bob"), Some("carol"), None, None, None).unwrap();

    let alice_rows = ActivityFeedEntry::list_by_actor(&conn, &pid, "alice", 10).unwrap();
    // 3 rows: actor=alice, from_workspace=alice, to_workspace=alice.
    assert_eq!(alice_rows.len(), 3);
}

#[test]
fn activity_feed_unread_messages_filtered_and_marked() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/af-unread");
    ActivityFeedEntry::insert(
        &conn, &pid, None, "message.sent", Some("alice"), Some("bob"), None, Some("hello"), None,
    )
    .unwrap();
    ActivityFeedEntry::insert(
        &conn, &pid, None, "wake.start", Some("alice"), Some("bob"), None, None, None,
    )
    .unwrap();
    // wake.start should NOT show up in unread messages (filter
    // limits to message.sent/message.delivered).
    let unread = super::get_unread_messages(&conn, &pid, "bob").unwrap();
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].event_type, "message.sent");

    let n = super::mark_messages_read(&conn, &pid, "bob").unwrap();
    assert_eq!(n, 1);
    let unread_after = super::get_unread_messages(&conn, &pid, "bob").unwrap();
    assert!(unread_after.is_empty(), "after mark_read, no unread should remain");
}

// ── HeartbeatFire ─────────────────────────────────────────────
#[test]
fn heartbeat_fire_insert_and_list_by_project() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hf");
    HeartbeatFire::insert(
        &conn, &pid, Some("alice"), "agent", "fired", Some("inbox has work"), Some("normal"), Some(2), Some(150),
    )
    .unwrap();
    HeartbeatFire::insert(
        &conn, &pid, Some("bob"), "agent", "skipped", Some("already running"), None, None, None,
    )
    .unwrap();

    let rows = HeartbeatFire::list_by_project(&conn, &pid, 10).unwrap();
    assert_eq!(rows.len(), 2);
    // DESC by fired_at — may or may not tie. Just assert presence.
    let decisions: Vec<&str> = rows.iter().map(|r| r.decision.as_str()).collect();
    assert!(decisions.contains(&"fired"));
    assert!(decisions.contains(&"skipped"));
}

#[test]
fn heartbeat_fire_insert_with_schedule_persists_schedule_name() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hf-sched");
    HeartbeatFire::insert_with_schedule(
        &conn, &pid, Some("alice"), Some("nightly"),
        "agent", "fired", Some("nightly tick"), None, None, Some(42),
    )
    .unwrap();
    let rows = HeartbeatFire::list_by_schedule_name(&conn, &pid, "nightly", 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].schedule_name.as_deref(), Some("nightly"));
    assert_eq!(rows[0].duration_ms, Some(42));
}

#[test]
fn heartbeat_fire_prune_before_removes_old_rows() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hf-prune");
    // Insert one row with a known-old timestamp and one fresh.
    conn.execute(
        "INSERT INTO heartbeat_fires (project_id, mode, decision, fired_at) VALUES (?1, 'agent', 'fired', '2020-01-01T00:00:00Z')",
        params![pid],
    )
    .unwrap();
    HeartbeatFire::insert(&conn, &pid, None, "agent", "fired", None, None, None, None).unwrap();

    let removed = HeartbeatFire::prune_before(&conn, "2021-01-01T00:00:00Z").unwrap();
    assert_eq!(removed, 1, "prune should remove 1 old row");
    let remaining = HeartbeatFire::list_by_project(&conn, &pid, 10).unwrap();
    assert_eq!(remaining.len(), 1, "fresh row remains");
}

/// Across a daylight-saving fall-back (America/Denver, 2026-11-01) the
/// local strings sort the wrong way: 01:10-07:00 (08:10 UTC) came after
/// 01:30-06:00 (07:30 UTC). Every list orders by the instant.
#[test]
fn heartbeat_fire_lists_order_by_instant_across_a_fall_back() {
    let conn = fresh();
    let pid = make_project_row(&conn, "/tmp/hf-fallback");
    for (at, decision) in [
        ("2026-11-01T01:30:00.000000000-06:00", "first"),
        ("2026-11-01T01:10:00.000000000-07:00", "second"),
    ] {
        conn.execute(
            "INSERT INTO heartbeat_fires (project_id, schedule_name, mode, decision, fired_at) VALUES (?1, 'nightly', 'agent', ?2, ?3)",
            params![pid, decision, at],
        )
        .unwrap();
    }
    let newest_first = vec!["second".to_string(), "first".to_string()];
    let by_project: Vec<String> =
        HeartbeatFire::list_by_project(&conn, &pid, 10).unwrap().into_iter().map(|r| r.decision).collect();
    assert_eq!(by_project, newest_first, "list_by_project");
    let by_schedule: Vec<String> = HeartbeatFire::list_by_schedule_name(&conn, &pid, "nightly", 10)
        .unwrap()
        .into_iter()
        .map(|r| r.decision)
        .collect();
    assert_eq!(by_schedule, newest_first, "list_by_schedule_name");
    let all: Vec<String> = HeartbeatFire::list_all_recent_with_project(&conn, 100)
        .unwrap()
        .into_iter()
        .filter(|(r, _)| r.project_id == pid)
        .map(|(r, _)| r.decision)
        .collect();
    assert_eq!(all, newest_first, "list_all_recent_with_project");
}

// ── WorkspaceRelation ─────────────────────────────────────────
#[test]
fn workspace_relation_create_list_for_source_and_target_delete() {
    let conn = fresh();
    let src = make_project_row(&conn, "/tmp/ws-src");
    let tgt = make_project_row(&conn, "/tmp/ws-tgt");

    WorkspaceRelation::create(&conn, "rel-1", &src, &tgt, "manages").unwrap();

    let from_src = WorkspaceRelation::list_for_source(&conn, &src).unwrap();
    assert_eq!(from_src.len(), 1);
    assert_eq!(from_src[0].target_project_id, tgt);

    let from_tgt = WorkspaceRelation::list_for_target(&conn, &tgt).unwrap();
    assert_eq!(from_tgt.len(), 1);
    assert_eq!(from_tgt[0].source_project_id, src);

    let n = WorkspaceRelation::delete(&conn, "rel-1").unwrap();
    assert_eq!(n, 1);
    assert!(WorkspaceRelation::list_for_source(&conn, &src).unwrap().is_empty());
}

// ── WorkspaceRemoteConnection (GAP #3) ─────────────────────────
#[test]
fn workspace_remote_connection_create_list_exists_delete() {
    let conn = fresh();
    let src = make_project_row(&conn, "/tmp/remote-src");

    WorkspaceRemoteConnection::create(
        &conn,
        "rc-1",
        &src,
        "ai@partner.k2.dev",
        "partner.k2.dev",
        "ai",
        Some("fp-abc"),
    )
    .unwrap();

    // Round-trip read.
    let rows = WorkspaceRemoteConnection::list_for_source(&conn, &src).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].remote_addr, "ai@partner.k2.dev");
    assert_eq!(rows[0].host, "partner.k2.dev");
    assert_eq!(rows[0].agent, "ai");
    assert_eq!(rows[0].peer_fingerprint.as_deref(), Some("fp-abc"));

    // exists() — the gate query.
    assert!(WorkspaceRemoteConnection::exists(&conn, &src, "ai@partner.k2.dev").unwrap());
    assert!(!WorkspaceRemoteConnection::exists(&conn, &src, "ai@other.k2.dev").unwrap());

    // delete() by (source, addr).
    let n = WorkspaceRemoteConnection::delete(&conn, &src, "ai@partner.k2.dev").unwrap();
    assert_eq!(n, 1);
    assert!(WorkspaceRemoteConnection::list_for_source(&conn, &src).unwrap().is_empty());
    assert!(!WorkspaceRemoteConnection::exists(&conn, &src, "ai@partner.k2.dev").unwrap());
}

#[test]
fn workspace_remote_connection_exists_slug_matches_not_d20() {
    let conn = fresh();
    let src = make_project_row(&conn, "/tmp/remote-slug");
    WorkspaceRemoteConnection::create(
        &conn,
        "rc-slug",
        &src,
        "sales team::peer.k2.dev",
        "peer.k2.dev",
        "sales team",
        None,
    )
    .unwrap();
    assert!(
        WorkspaceRemoteConnection::exists(&conn, &src, "sales-team::peer.k2.dev").unwrap(),
        "stored spaced form must slug-match sales-team"
    );
    WorkspaceRemoteConnection::create(
        &conn,
        "rc-corvina",
        &src,
        "corvina::peer.k2.dev",
        "peer.k2.dev",
        "corvina",
        None,
    )
    .unwrap();
    assert!(
        WorkspaceRemoteConnection::exists(&conn, &src, "corvina::peer.k2.dev").unwrap(),
        "folder-basename reverse row matches want corvina"
    );
    WorkspaceRemoteConnection::create(
        &conn,
        "rc-d20",
        &src,
        "sales::other.k2.dev",
        "other.k2.dev",
        "sales",
        None,
    )
    .unwrap();
    assert!(
        !WorkspaceRemoteConnection::exists(&conn, &src, "sales-team::other.k2.dev").unwrap(),
        "D20: leftover sales must not match sales-team"
    );
}

// ── AgentPreset seed ──────────────────────────────────────────
#[test]
fn agent_preset_seed_populates_built_ins() {
    // isolated_test_connection runs seed_agent_presets — so the
    // built-in presets should be present. Spot-check that Claude
    // and at least one local LLM are there.
    let conn = fresh();
    let presets = AgentPreset::list(&conn).unwrap();
    let labels: Vec<&str> = presets.iter().map(|p| p.label.as_str()).collect();
    assert!(labels.contains(&"Claude"), "Claude preset missing: {:?}", labels);
    assert!(labels.contains(&"Ollama"), "Ollama preset missing: {:?}", labels);
    assert!(presets.len() >= 11, "expected >=11 built-in presets, got {}", presets.len());
}

#[test]
fn agent_preset_seed_is_idempotent_on_reapply() {
    let conn = fresh();
    let before = AgentPreset::list(&conn).unwrap().len();
    // The isolated_test_connection already seeded. A second seed
    // must be a no-op (INSERT OR IGNORE).
    crate::db::seed_agent_presets(&conn).unwrap();
    let after = AgentPreset::list(&conn).unwrap().len();
    assert_eq!(before, after, "re-seed must not duplicate rows");
}

// ── SubdomainWorkspace (0074) ─────────────────────────────────
#[test]
fn subdomain_workspace_claim_refuses_foreign_then_unclaim_roundtrip() {
    let conn = fresh();
    assert!(SubdomainWorkspace::map(&conn).unwrap().is_empty());

    // Claim normalizes the label lowercase (matching SubdomainMap).
    assert_eq!(
        SubdomainWorkspace::claim(&conn, " Staging ", "proj-1").unwrap(),
        SelfStamp::Written
    );
    let map = SubdomainWorkspace::map(&conn).unwrap();
    assert_eq!(map.get("staging").map(String::as_str), Some("proj-1"));

    // Re-claim by the SAME workspace is fine.
    assert_eq!(
        SubdomainWorkspace::claim(&conn, "staging", "proj-1").unwrap(),
        SelfStamp::Written
    );

    // Re-claim by another workspace is REFUSED, no rewrite.
    assert_eq!(
        SubdomainWorkspace::claim(&conn, "staging", "proj-2").unwrap(),
        SelfStamp::Foreign {
            owner: "proj-1".to_string()
        }
    );
    let map = SubdomainWorkspace::map(&conn).unwrap();
    assert_eq!(map.len(), 1, "re-claim must not duplicate the label row");
    assert_eq!(map.get("staging").map(String::as_str), Some("proj-1"));
    assert_eq!(
        SubdomainWorkspace::owner_of(&conn, "STAGING").unwrap().as_deref(),
        Some("proj-1")
    );

    // Only an explicit transfer moves it, and only from the current owner.
    assert!(!SubdomainWorkspace::transfer(&conn, "staging", "proj-9", "proj-2", None).unwrap());
    assert_eq!(
        SubdomainWorkspace::owner_of(&conn, "staging").unwrap().as_deref(),
        Some("proj-1"),
        "a transfer from a stale owner must not land"
    );
    assert!(SubdomainWorkspace::transfer(&conn, "staging", "proj-1", "proj-2", None).unwrap());
    let map = SubdomainWorkspace::map(&conn).unwrap();
    assert_eq!(map.get("staging").map(String::as_str), Some("proj-2"));

    // Unclaim reports whether a row actually existed.
    assert!(SubdomainWorkspace::unclaim(&conn, "STAGING").unwrap());
    assert!(!SubdomainWorkspace::unclaim(&conn, "staging").unwrap());
    assert!(SubdomainWorkspace::map(&conn).unwrap().is_empty());
}

#[test]
fn subdomain_workspace_claim_rejects_blank_inputs() {
    let conn = fresh();
    assert!(SubdomainWorkspace::claim(&conn, "  ", "proj-1").is_err());
    assert!(SubdomainWorkspace::claim(&conn, "staging", "  ").is_err());
    assert!(SubdomainWorkspace::map(&conn).unwrap().is_empty());
}

#[test]
fn subdomain_workspace_self_stamp_is_self_only_and_keeps_last_target() {
    let conn = fresh();
    assert_eq!(
        SubdomainWorkspace::self_stamp(&conn, " Portal ", "docs", Some("localhost:3000"))
            .unwrap(),
        SelfStamp::Written
    );
    let docs = SubdomainWorkspace::list_for_project(&conn, "docs").unwrap();
    assert_eq!(
        docs,
        vec![("portal".to_string(), "localhost:3000".to_string())]
    );
    assert_eq!(
        SubdomainWorkspace::self_stamp(&conn, "portal", "docs", None).unwrap(),
        SelfStamp::Written
    );
    assert_eq!(
        SubdomainWorkspace::list_for_project(&conn, "docs").unwrap()[0].1,
        "localhost:3000"
    );
    assert_eq!(
        SubdomainWorkspace::self_stamp(&conn, "portal", "sales", Some("localhost:9")).unwrap(),
        SelfStamp::Foreign {
            owner: "docs".to_string()
        }
    );
    assert_eq!(
        SubdomainWorkspace::list_for_project(&conn, "docs").unwrap()[0].1,
        "localhost:3000"
    );
    assert!(SubdomainWorkspace::list_for_project(&conn, "sales")
        .unwrap()
        .is_empty());
    assert_eq!(
        SubdomainWorkspace::claim(&conn, "portal", "sales").unwrap(),
        SelfStamp::Foreign {
            owner: "docs".to_string()
        },
        "claim must never steal a foreign label"
    );
    assert_eq!(
        SubdomainWorkspace::map(&conn)
            .unwrap()
            .get("portal")
            .map(String::as_str),
        Some("docs")
    );
    // Transfer with a target rewrites both owner and last-target.
    assert!(
        SubdomainWorkspace::transfer(&conn, "portal", "docs", "sales", Some("localhost:9"))
            .unwrap()
    );
    assert_eq!(
        SubdomainWorkspace::list_for_project(&conn, "sales").unwrap(),
        vec![("portal".to_string(), "localhost:9".to_string())]
    );
    assert!(SubdomainWorkspace::transfer(&conn, "portal", "", "sales", None).is_err());
}

#[test]
fn subdomain_workspace_self_unclaim_drops_own_row_not_foreign() {
    let conn = fresh();
    SubdomainWorkspace::self_stamp(&conn, "portal", "docs", Some("localhost:3000")).unwrap();
    assert_eq!(
        SubdomainWorkspace::self_unclaim(&conn, "portal", "sales").unwrap(),
        SelfUnclaim::Foreign {
            owner: "docs".to_string()
        }
    );
    assert_eq!(
        SubdomainWorkspace::list_for_project(&conn, "docs").unwrap().len(),
        1
    );
    assert_eq!(
        SubdomainWorkspace::self_unclaim(&conn, "portal", "docs").unwrap(),
        SelfUnclaim::Removed
    );
    assert!(SubdomainWorkspace::list_for_project(&conn, "docs")
        .unwrap()
        .is_empty());
    assert_eq!(
        SubdomainWorkspace::self_unclaim(&conn, "portal", "docs").unwrap(),
        SelfUnclaim::Absent
    );
}

/// 0356 "Sessions in the Thread": off by default, read on its own query,
/// and a database before 0356 (no column) reads it as off, never fails.
#[test]
fn guard_project_sessions_in_thread_defaults_off_and_reads_before_0356() {
    let conn = fresh();
    let id = make_project_row(&conn, "/tmp/proj-website-sessions-in-thread");
    assert_eq!(Project::get(&conn, &id).unwrap().sessions_in_thread, 0, "0356 default is off");
    conn.execute("UPDATE projects SET sessions_in_thread = 1 WHERE id = ?1", params![id]).unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().sessions_in_thread, 1);
    assert_eq!(Project::list(&conn).unwrap().iter().find(|x| x.id == id).expect("listed").sessions_in_thread, 1);
    // The list reads it with the Mobile tab's switch: before 0356 that one still reads.
    conn.execute("UPDATE projects SET mobile_tab_enabled = 0 WHERE id = ?1", params![id]).unwrap();
    conn.execute_batch("ALTER TABLE projects DROP COLUMN sessions_in_thread").unwrap();
    assert_eq!(Project::get(&conn, &id).unwrap().sessions_in_thread, 0);
    assert_eq!(Project::list(&conn).unwrap().iter().find(|x| x.id == id).expect("listed").sessions_in_thread, 0);
    assert_eq!(Project::list(&conn).unwrap().iter().find(|x| x.id == id).expect("listed").mobile_tab_enabled, Some(0));
}
