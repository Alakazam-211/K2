//! Workspace data sidecar — supervised Postgres (prd-workspace-data-sidecar-v1).
//!
//! The daemon does not *be* Postgres; it supervises a distro unit. Linux-only
//! at runtime (`sql_supported`); compiles + unit-tests everywhere via
//! [`sysops::SystemOps`] fakes. Never vendors, patches, or links libpq server.

pub mod actor;
pub mod cluster;
pub mod identity; pub mod import_supabase;
pub mod named_routes;
pub mod ops;
/// The Supabase-compatible layer's Postgres work (lane A).
pub mod compat_ops;
pub mod paths;
pub mod pgmove;
pub mod pitr;
pub mod switch;
pub mod query;
pub mod routes;
pub mod secrets;
pub mod supervisor;
pub mod sysops;
pub mod versions_access;

/// Optional row-security template (not auto-applied by create_database):
/// POLICY examples on `k2.skin_uid()` only; no per-person role; no FORCE RLS.
#[allow(dead_code)]
pub const SKIN_RLS_TEMPLATE: &str = include_str!("skin_rls_template.sql");

/// Help/doctor pointer — copy into `.k2/db/migrations` only if wanted.
pub const SKIN_RLS_TEMPLATE_HINT: &str = "crates/k2-daemon/src/sql/skin_rls_template.sql — POLICY examples on k2.skin_uid(); no CREATE ROLE skin_*; no FORCE RLS; not auto-applied; no SET ROLE.";

pub use sysops::sql_supported; // the capability gate (moved as it was)

/// Serializes tests that touch the SINGLETON `sql_server` row.
/// Takes the shared env lock FIRST (`k2_core::test_env::serial`), so a
/// test may combine it with `TempHome` / `EnvVar` in either order.
#[cfg(test)]
pub(crate) fn sql_server_test_lock() -> k2_core::test_env::SerialGuard {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    k2_core::test_env::serial(&LOCK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caller_workspace::with_request_principal;
    use crate::session_token::HookPrincipal;
    use crate::sql::secrets::{MemSecretStore, SecretStore};
    use crate::sql::sysops::{FakeSystemOps, SystemOps};
    use crate::sql_routes;

    fn insert_project(name: &str, path: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, name, path],
        )
        .expect("insert project");
        id
    }

    #[test]
    fn sql_supported_matches_target_os() {
        assert_eq!(sql_supported(), cfg!(target_os = "linux"));
    }

    #[test]
    fn skin_rls_template_is_policy_only_without_skin_role_or_force() {
        let t = SKIN_RLS_TEMPLATE;
        let up = t.to_ascii_uppercase();
        // Policies only: K2's helpers are K2's (an App never defines them),
        // and nothing in it runs: every SQL line is a comment.
        for line in t.lines().map(str::trim).filter(|l| !l.is_empty()) {
            assert!(line.starts_with("--"), "only comments (copy what you want): {line}");
        }
        assert!(!up.contains("CREATE OR REPLACE FUNCTION"), "{t}");
        assert!(!up.contains("CREATE FUNCTION"), "{t}");
        assert!(!t.contains("set_config("), "{t}");
        assert!(!t.contains("current_setting("), "{t}");
        assert!(t.contains("an App never defines or replaces it"), "{t}");
        assert!(t.contains("USING (principal_id = (SELECT k2.skin_uid()))"), "{t}");
        assert!(up.contains("CREATE POLICY"), "{t}");
        assert!(t.contains("principal_id"), "{t}");
        assert!(
            !t.contains("CREATE ROLE skin_"),
            "template must not mint skin_* roles: {t}"
        );
        assert!(
            !up.contains("CREATE ROLE SKIN_"),
            "template must not mint skin_* roles: {t}"
        );
        assert!(
            !up.contains("FORCE ROW LEVEL"),
            "template must not contain FORCE ROW LEVEL (migrate refuses that substring even in comments): {t}"
        );
        assert!(t.contains("Do not FORCE RLS"), "{t}");
        assert!(
            SKIN_RLS_TEMPLATE_HINT.contains("skin_rls_template.sql"),
            "{SKIN_RLS_TEMPLATE_HINT}"
        );
        assert!(
            SKIN_RLS_TEMPLATE_HINT.contains("no FORCE RLS"),
            "{SKIN_RLS_TEMPLATE_HINT}"
        );
        assert!(
            SKIN_RLS_TEMPLATE_HINT.contains("no CREATE ROLE skin_"),
            "{SKIN_RLS_TEMPLATE_HINT}"
        );
    }

    #[test]
    fn get_create_is_405() {
        let r = sql_routes::dispatch("/cli/db/create", &Default::default()).expect("claimed");
        assert_eq!(r.status, "405 Method Not Allowed");
    }

    /// `k2 db create --name` keeps working through the root helper's psql
    /// allowlist (the fake refuses any argv the real helper would), and a
    /// name Postgres / the helper can't take is refused up front.
    #[test]
    fn named_create_stays_inside_the_helper_psql_allowlist() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM sql_server", []); let _ = conn.execute("DELETE FROM sql_clusters", []);
            let _ = conn.execute("DELETE FROM sql_databases", []);
            conn.execute(
                "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) \
                 VALUES (1, 'running', 16, 'localhost', 1)",
                [],
            )
            .unwrap();
        }
        let dir = std::env::temp_dir().join(format!("k2-sql-named-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-named", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, Some("Reports-2024 Q1"))
            .expect("named create must pass the helper allowlist");
        let calls = ops.recorded().join("\n");
        assert!(
            calls.contains("helper psql -d reports_2024_q1 -v ON_ERROR_STOP=1"),
            "named db reached the helper by its sanitized name: {calls}"
        );

        let long = "a".repeat(64);
        match ops::create_database(&ops, &secrets, &pid, 5, None, Some(&long)) {
            Err(ops::OpsError::Usage(m)) => assert!(m.contains("63"), "{m}"),
            other => panic!("64-char name must be a usage error, got {other:?}"),
        }

        assert!(crate::sql::sysops::helper_psql_argv_ok(&["-d", "postgres", "-tA"]));
        for bad in [
            &["-d", "x; id"][..],
            &["-d", "postgres", "-c", "SELECT 1"][..],
            &["-d", "template1"][..],
            &["-tA"][..],
            &["-d", "postgres", "-v", "ON_ERROR_STOP=0"][..],
            &["-d", "a", "-d", "b"][..],
        ] {
            assert!(!crate::sql::sysops::helper_psql_argv_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn create_catalog_row_json_has_no_superuser() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM sql_server", []); let _ = conn.execute("DELETE FROM sql_clusters", []);
            let _ = conn.execute("DELETE FROM sql_databases", []);
            conn.execute(
                "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) \
                 VALUES (1, 'running', 16, 'localhost', 1)",
                [],
            )
            .unwrap();
        }
        let dir = std::env::temp_dir().join(format!("k2-sql-create-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-create", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let v =
            ops::create_database(&ops, &secrets, &pid, 1, Some("idem-1"), None).expect("create");
        let s = v.to_string().to_ascii_lowercase();
        assert!(!s.contains("superuser"), "{s}");
        assert!(!s.contains("postgres://postgres"), "{s}");
        assert_eq!(v["role"], "agent");
        assert!(v.get("migratorDsn").is_none(), "{v}");
        assert!(
            !s.contains("_migrator:"),
            "unflagged create JSON must not leak migrator: {s}"
        );
        assert!(
            v["dsn"].as_str().expect("dsn").contains("_agent"),
            "{}",
            v["dsn"]
        );
        let helper = ops
            .pg
            .lock()
            .unwrap()
            .helper_sql
            .join("\n")
            .to_ascii_uppercase();
        assert!(helper.contains("NOSUPERUSER"));
        assert!(helper.contains("NOCREATEDB"));
        assert!(helper.contains("NOBYPASSRLS"));
        assert!(!helper.contains("FORCE ROW LEVEL"));
        assert!(
            helper.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE")
                && helper.contains("_K2_STORE"),
            "create_database must GRANT DML on _k2_store to agent; helper_sql={helper}"
        );
        // Idempotent --id
        let v2 = ops::create_database(&ops, &secrets, &pid, 1, Some("idem-1"), None)
            .expect("idempotent");
        assert_eq!(v2["existing"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 0.46.10 (cap 25): a new --id makes a second database with its own
    /// name instead of handing back the default one; the same --id answers
    /// the one it made; the cap still refuses, naming the way out; --db
    /// reaches the second database for dsn and drop; an unknown --db is 404.
    #[test]
    fn second_database_by_new_id_dsn_and_drop_by_db() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-second-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = insert_project("sql-second", &dir.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let cap = k2_core::workspace::settings::DEFAULT_DB_ACTIVE_CAP;
        assert_eq!(cap, 25);

        let first = ops::create_database(&ops, &secrets, &pid, cap, None, None).expect("first");
        let base = first["name"].as_str().expect("name").to_string();
        assert_eq!(base, ops::pg_ident_for_project(&pid));
        assert_eq!(first["existing"], false);
        // No --id, no --name: still the default one (hire, App install, restore rely on it).
        let again = ops::create_database(&ops, &secrets, &pid, cap, None, None).expect("again");
        assert_eq!(again["existing"], true, "{again}");
        assert_eq!(again["name"], base.as_str());

        let second = ops::create_database(&ops, &secrets, &pid, cap, Some("sb-findatime"), None)
            .expect("second");
        assert_eq!(second["existing"], false, "a new --id is a new database: {second}");
        assert_eq!(second["name"], format!("{base}_sb_findatime").as_str(), "{second}");
        assert_eq!(second["cap"]["used"], 2, "{second}");
        assert_eq!(second["cap"]["cap"], 25, "{second}");
        let same = ops::create_database(&ops, &secrets, &pid, cap, Some("sb-findatime"), None)
            .expect("same id");
        assert_eq!(same["existing"], true, "{same}");
        assert_eq!(same["name"], second["name"]);

        // The cap still refuses, with what to do.
        let err = ops::create_database(&ops, &secrets, &pid, 2, Some("third"), None)
            .expect_err("cap 2 is full");
        assert_eq!(err.code(), "cap_reached", "{}", err.hint());
        assert!(err.hint().contains("2 active databases"), "{}", err.hint());
        assert!(err.hint().contains(&format!("{} db drop --db", k2_core::brand::CLI_NAME)), "{}", err.hint());
        assert!(err.hint().contains(&format!("{} db cap", k2_core::brand::CLI_NAME)), "{}", err.hint());

        // --db by Postgres name and by create --id; unknown is 404.
        let second_name = second["name"].as_str().unwrap().to_string();
        let by_name = ops::dsn_for_db(&ops, &secrets, &pid, cap, &second_name).expect("dsn --db name");
        assert!(by_name["dsn"].as_str().unwrap().contains(&format!("/{second_name}")), "{by_name}");
        let by_id = ops::dsn_for_db(&ops, &secrets, &pid, cap, "sb-findatime").expect("dsn --db id");
        assert_eq!(by_id["name"], second_name.as_str());
        let missing = ops::dsn_for_db(&ops, &secrets, &pid, cap, "nope").expect_err("unknown");
        assert_eq!(missing.code(), "not_found", "{}", missing.hint());

        // drop --db takes the named one; the default stays.
        let dropped = ops::drop_database_db(&ops, &pid, Some("sb-findatime")).expect("drop --db");
        assert_eq!(dropped["dropped"], second_name.as_str(), "{dropped}");
        let left = ops::dsn_for_project(&ops, &secrets, &pid, cap).expect("default left");
        assert_eq!(left["name"], base.as_str(), "{left}");
        let gone = ops::drop_database_db(&ops, &pid, Some(&second_name)).expect_err("already dropped");
        assert_eq!(gone.code(), "not_found", "{}", gone.hint());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn create_database_grants_agent_on_k2_store() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-grant-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-grant-store", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let v = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let helper = ops.pg.lock().unwrap().helper_sql.join("\n");
        assert!(
            helper.contains(
                "GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE public._k2_store TO"
            ),
            "explicit GRANT on _k2_store missing from helper_sql: {helper}"
        );
        assert!(helper.contains("_k2_store"), "{helper}");
        assert!(
            helper.contains("_agent"),
            "create_database GRANT path must still target ws_*_agent: {helper}"
        );
        assert!(
            !helper.to_ascii_uppercase().contains("CREATE ROLE SKIN_"),
            "create_database must not mint skin_* roles: {helper}"
        );
        assert!(
            !helper.to_ascii_uppercase().contains("FORCE ROW LEVEL"),
            "{helper}"
        );
        let cat = ops::catalog_json(None);
        let dbs = cat["databases"].as_array().expect("databases");
        let row = dbs.iter().find(|d| d["name"] == v["name"]).expect("listed");
        assert_eq!(row["documents"], true, "{row}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_applies_once_second_run_noop() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM sql_server", []); let _ = conn.execute("DELETE FROM sql_clusters", []);
            let _ = conn.execute("DELETE FROM sql_databases", []);
            conn.execute(
                "INSERT INTO sql_server (id, status, updated_at) VALUES (1, 'running', 1)",
                [],
            )
            .unwrap();
        }
        let dir = std::env::temp_dir().join(format!("k2-sql-mig-{}", std::process::id()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::write(mig.join("0001_init.sql"), b"CREATE TABLE t (id int);\n").unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-mig", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().unwrap().to_string();
        let n_helper_before = ops.pg.lock().unwrap().helper_sql.len();
        let first = ops::migrate(&ops, &secrets, &pid, &path, None).expect("migrate");
        let helper = ops.pg.lock().unwrap().helper_sql[n_helper_before..].join("\n");
        assert!(
            helper.contains("GRANT USAGE ON SCHEMA public TO")
                && helper.contains(
                    "GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE public._k2_store TO"
                ),
            "ensure GRANT via helper missing: {helper}"
        );
        assert!(
            helper.contains(&format!("{db_name}_agent")),
            "GRANT must target DSN user {{db}}_agent; helper={helper}"
        );
        assert_eq!(first["noop"], false);
        assert_eq!(first["discovered"], 1, "{first}");
        assert!(first["applied"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("0001_init")));
        let second = ops::migrate(&ops, &secrets, &pid, &path, None).expect("second");
        assert_eq!(second["noop"], true);
        assert_eq!(second["discovered"], 1, "{second}");
        assert!(second["applied"].as_array().unwrap().is_empty(), "{second}");
        let status = ops::database_status(&ops, &secrets, &pid).expect("status");
        let migrations = status["migrations"].as_array().expect("migrations");
        assert!(
            migrations
                .iter()
                .any(|m| m["version"].as_str() == Some("0001_init")),
            "{migrations:?}"
        );
        let checksum = migrations[0]["checksum"].as_str().expect("checksum");
        assert_eq!(
            checksum,
            ops::migration_checksum(b"CREATE TABLE t (id int);\n")
        );
        let size = status["sizeBytes"].as_i64().expect("sizeBytes");
        assert!(size > 0, "sizeBytes={size}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_checksum_mismatch_refuses_same_checksum_is_ok() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM sql_server", []); let _ = conn.execute("DELETE FROM sql_clusters", []);
            let _ = conn.execute("DELETE FROM sql_databases", []);
            conn.execute(
                "INSERT INTO sql_server (id, status, updated_at) VALUES (1, 'running', 1)",
                [],
            )
            .unwrap();
        }
        let dir = std::env::temp_dir().join(format!("k2-sql-cksum-{}", std::process::id()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::write(mig.join("0001_init.sql"), b"CREATE TABLE t (id int);\n").unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-cksum", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        ops::migrate(&ops, &secrets, &pid, &path, None).expect("first");
        let again = ops::migrate(&ops, &secrets, &pid, &path, None).expect("same checksum");
        assert_eq!(again["noop"], true, "{again}");
        assert_eq!(again["discovered"], 1, "{again}");
        std::fs::write(
            mig.join("0001_init.sql"),
            b"CREATE TABLE t (id int, n int);\n",
        )
        .unwrap();
        let err = ops::migrate(&ops, &secrets, &pid, &path, None).expect_err("mismatch");
        assert_eq!(err.code(), "checksum_mismatch");
        assert!(
            err.hint().contains("0001_init"),
            "hint names the file: {}",
            err.hint()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_pipe_ledger_second_run_noop_tamper_is_checksum_mismatch() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-pipe-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        let body = b"CREATE TABLE t (id int);\n";
        std::fs::write(mig.join("0001_init.sql"), body).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-pipe", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().unwrap().to_string();
        let checksum = ops::migration_checksum(body);
        {
            let mut pg = ops.pg.lock().unwrap();
            pg.migrations.insert(
                db_name.clone(),
                vec![("0001_init".into(), checksum.clone())],
            );
            let out = pg
                .exec_sql(
                    Some(&db_name),
                    "SELECT version, checksum FROM _k2_migrations;",
                )
                .expect("select");
            assert_eq!(out, format!("0001_init|{checksum}"));
            assert!(
                !out.contains('\t'),
                "fake -tA default must be pipe: {out:?}"
            );
        }
        let second = ops::migrate(&ops, &secrets, &pid, &path, None).expect("pipe ledger skip");
        assert_eq!(second["noop"], true, "{second}");
        assert!(second["applied"].as_array().unwrap().is_empty(), "{second}");
        std::fs::write(
            mig.join("0001_init.sql"),
            b"CREATE TABLE t (id int, n int);\n",
        )
        .unwrap();
        let err = ops::migrate(&ops, &secrets, &pid, &path, None).expect_err("mismatch");
        assert_eq!(err.code(), "checksum_mismatch", "{}", err.hint());
        let ledger = ops
            .pg
            .lock()
            .unwrap()
            .migrations
            .get(&db_name)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            ledger,
            vec![("0001_init".into(), checksum)],
            "tamper must not INSERT a duplicate ledger row"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_tab_ledger_still_skips_and_refuses_tamper() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-tab-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        let body = b"CREATE TABLE t (id int);\n";
        std::fs::write(mig.join("0001_init.sql"), body).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-tab", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().unwrap().to_string();
        let checksum = ops::migration_checksum(body);
        {
            let mut pg = ops.pg.lock().unwrap();
            pg.select_field_sep = "\t";
            pg.migrations.insert(
                db_name.clone(),
                vec![("0001_init".into(), checksum.clone())],
            );
            let out = pg
                .exec_sql(
                    Some(&db_name),
                    "SELECT version, checksum FROM _k2_migrations;",
                )
                .expect("select");
            assert_eq!(out, format!("0001_init\t{checksum}"));
        }
        let second = ops::migrate(&ops, &secrets, &pid, &path, None).expect("tab ledger skip");
        assert_eq!(second["noop"], true, "{second}");
        std::fs::write(
            mig.join("0001_init.sql"),
            b"CREATE TABLE t (id int, n int);\n",
        )
        .unwrap();
        let err = ops::migrate(&ops, &secrets, &pid, &path, None).expect_err("mismatch");
        assert_eq!(err.code(), "checksum_mismatch");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_ws_path_with_space_applies_0001_init() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir()
            .join("AI Projects")
            .join(format!("k2-sql-space-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::write(mig.join("0001_init.sql"), b"CREATE TABLE t (id int);\n").unwrap();
        let path = dir.to_string_lossy().into_owned();
        assert!(path.contains("AI Projects"), "{path}");
        let pid = insert_project("sql-space", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let first = ops::migrate(&ops, &secrets, &pid, &path, None).expect("migrate");
        assert_eq!(first["noop"], false, "{first}");
        assert_eq!(first["discovered"], 1, "{first}");
        assert!(
            first["applied"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("0001_init")),
            "{first}"
        );
        let abs = mig.to_string_lossy().into_owned();
        assert!(std::path::Path::new(&abs).is_absolute(), "{abs}");
        let via_abs = ops::migrate(&ops, &secrets, &pid, "/tmp/not the workspace", Some(&abs))
            .expect("absolute dir replaces ws_path");
        assert_eq!(via_abs["noop"], true, "{via_abs}");
        assert_eq!(via_abs["discovered"], 1, "{via_abs}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_init_sql_without_nnnn_is_usage_not_noop() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-init-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::write(mig.join("init.sql"), b"CREATE TABLE t (id int);\n").unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-init-only", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let err = ops::migrate(&ops, &secrets, &pid, &path, None).expect_err("init.sql");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        assert!(err.hint().contains("0001_init.sql"), "{}", err.hint());
        assert!(err.hint().contains("init.sql"), "{}", err.hint());
        assert!(
            err.hint().contains(&mig.to_string_lossy().into_owned()),
            "hint names the dir: {}",
            err.hint()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_empty_matching_set_is_usage_not_noop() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-empty-mig-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-empty-mig", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let err = ops::migrate(&ops, &secrets, &pid, &path, None).expect_err("empty");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        assert!(err.hint().contains("0001_init.sql"), "{}", err.hint());
        assert!(
            err.hint().contains(&mig.to_string_lossy().into_owned()),
            "hint names the dir: {}",
            err.hint()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_refuses_force_rls() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-force-rls-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::write(
            mig.join("0001_init.sql"),
            b"ALTER TABLE t FORCE ROW LEVEL SECURITY;\n",
        )
        .unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-force-rls", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let err = ops::migrate(&ops, &secrets, &pid, &path, None).expect_err("force rls");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        assert!(
            err.hint().contains("FORCE RLS"),
            "must refuse FORCE RLS: {}",
            err.hint()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_jail_rejects_dotdot_and_abs_happy_path_ok() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM sql_server", []); let _ = conn.execute("DELETE FROM sql_clusters", []);
            let _ = conn.execute("DELETE FROM sql_databases", []);
            conn.execute(
                "INSERT INTO sql_server (id, status, updated_at) VALUES (1, 'running', 1)",
                [],
            )
            .unwrap();
        }
        let dir = std::env::temp_dir().join(format!("k2-sql-restore-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".k2/db/dumps")).unwrap();
        std::fs::write(dir.join(".k2/db/dumps/ok.dump"), b"FAKE-PG-DUMP").unwrap();
        std::fs::write(
            dir.join(".k2/db/dumps/ok.dump.grants.json"),
            br#"{"databaseId":"","databaseName":"","grants":[]}"#,
        )
        .unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-restore", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let err = ops::restore(&ops, &secrets, &pid, &path, "../outside.dump").expect_err("..");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        assert!(err.hint().contains(".."), "{}", err.hint());
        let err = ops::restore(&ops, &secrets, &pid, &path, "/tmp/outside.dump").expect_err("abs");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        assert!(err.hint().contains("absolute"), "{}", err.hint());
        let ok = ops::restore(&ops, &secrets, &pid, &path, ".k2/db/dumps/ok.dump")
            .expect("fresh workspace restore");
        assert_eq!(ok["ok"], true, "{ok}");
        assert_eq!(ok["restored"], ".k2/db/dumps/ok.dump", "{ok}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn persist_db_access_write() {
        k2_core::db::init_for_tests();
        let dir = std::env::temp_dir().join(format!("k2-sql-acc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let id = uuid::Uuid::new_v4().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, "sql-acc", path],
            )
            .expect("insert project default access");
        }
        assert_eq!(
            k2_core::workspace::settings::db_agent_access_for_path(&path),
            "off"
        );
        ops::persist_db_access(&path, Some("write")).expect("write");
        assert_eq!(
            k2_core::workspace::settings::db_agent_access_for_path(&path),
            "write"
        );
        let err = ops::persist_db_access(&path, Some("admin")).expect_err("bad");
        assert_eq!(err.code(), "usage");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn store_put_get_query() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM sql_server", []); let _ = conn.execute("DELETE FROM sql_clusters", []);
            let _ = conn.execute("DELETE FROM sql_databases", []);
            conn.execute(
                "INSERT INTO sql_server (id, status, updated_at) VALUES (1, 'running', 1)",
                [],
            )
            .unwrap();
        }
        let dir = std::env::temp_dir().join(format!("k2-sql-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-store", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().unwrap().to_string();
        ops::store_create(&ops, &secrets, &pid, "items").expect("coll");
        let n_rec = ops.recorded().len();
        let doc = serde_json::json!({"n": 1});
        ops::store_put(&ops, &secrets, &pid, "items", "a", &doc).expect("put");
        let rec = ops.recorded()[n_rec..].join("\n");
        assert!(
            rec.contains(&format!("-U {db_name}_agent")),
            "store_put must connect as owner agent, got {rec}"
        );
        assert!(
            !rec.contains("_migrator"),
            "store_put DML must not use migrator, got {rec}"
        );
        let got = ops::store_get(&ops, &secrets, &pid, "items", "a", false).expect("get");
        assert_eq!(got["doc"]["n"], 1);
        let q = ops::store_query(&ops, &secrets, &pid, "items", 10, false).expect("query");
        assert!(q["docs"].as_array().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn principal_a_with_project_b_uses_a_db() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM sql_server", []); let _ = conn.execute("DELETE FROM sql_clusters", []);
            let _ = conn.execute("DELETE FROM sql_databases", []);
            conn.execute(
                "INSERT INTO sql_server (id, status, updated_at) VALUES (1, 'running', 1)",
                [],
            )
            .unwrap();
        }
        let dir_a = std::env::temp_dir().join(format!("k2-sql-a-{}", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-b-{}", std::process::id()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let path_b = dir_b.to_string_lossy().into_owned();
        let id_a = insert_project("ws-a", &path_a);
        let _id_b = insert_project("ws-b", &path_b);
        let principal = HookPrincipal {
            workspace_uuid: id_a.clone(),
            agent_address: "a".into(),
        };
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        with_request_principal(Some(principal), || {
            let (path, pid) = identity::resolve_caller(&path_b)
                .unwrap_or_else(|r| panic!("resolve failed: {} {}", r.status, r.body));
            assert_eq!(pid, id_a, "HookPrincipal A must win over project=B");
            assert_eq!(path, path_a);
            let v = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
            let name = v["name"].as_str().unwrap();
            assert!(
                name.contains(&id_a.replace('-', "_")),
                "DB name must be A's: {name}"
            );
            assert!(
                !name.contains(&_id_b.replace('-', "_")),
                "must not mint B's DB"
            );
        });
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    fn seed_running_sidecar() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute("DELETE FROM sql_grants", []);
        let _ = conn.execute("DELETE FROM sql_server", []); let _ = conn.execute("DELETE FROM sql_clusters", []);
        let _ = conn.execute("DELETE FROM sql_databases", []);
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) \
             VALUES (1, 'running', 16, 'localhost', 1)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn sql_grants_round_trip_via_their_role() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-ga-{}", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-gb-{}", std::process::id()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-ga", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-gb", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().unwrap().to_string();
        let granted =
            ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "read", false, &[]).expect("grant");
        assert_eq!(granted["level"], "read");
        assert_eq!(granted["canManage"], false);
        let role = granted["role"].as_str().unwrap();
        assert!(role.contains("_agent"), "{role}");
        assert!(!role.contains("postgres"), "{role}");
        let granted_s = granted.to_string().to_ascii_lowercase();
        assert!(!granted_s.contains("password"), "{granted}");
        assert!(!granted_s.contains("dbsec_"), "{granted}");
        let sref: Option<String> = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT agent_secret_ref FROM sql_grants WHERE project_id = ?1",
                rusqlite::params![id_b],
                |r| r.get(0),
            )
            .expect("grant secret_ref")
        };
        assert!(
            sref.as_deref().is_some_and(|s| s.starts_with("dbsec_")),
            "grant must vault agent_secret_ref, got {sref:?}"
        );
        let helper = ops
            .pg
            .lock()
            .unwrap()
            .helper_sql
            .join("\n")
            .to_ascii_uppercase();
        assert!(helper.contains("GRANT CONNECT"), "{helper}");
        assert!(helper.contains("NOSUPERUSER"), "{helper}");
        assert!(!helper.contains("FORCE ROW LEVEL"), "{helper}");
        let cat = ops::catalog_json(None);
        let dbs = cat["databases"].as_array().unwrap();
        let row = dbs.iter().find(|d| d["name"] == db_name).expect("listed");
        assert_eq!(row["grants"].as_array().unwrap().len(), 1);
        assert_eq!(row["grants"][0]["projectId"], id_b);
        assert_eq!(row["grants"][0]["level"], "read");
        assert_eq!(row["dbAgentAccess"], "off", "{row}");
        ops::revoke_access(&ops, None, &db_name, &id_b).expect("revoke");
        let cat2 = ops::catalog_json(None);
        let row2 = cat2["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == db_name)
            .expect("listed");
        assert!(row2["grants"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn agent_cannot_grant_without_can_manage() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-ag-{}", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-bg-{}", std::process::id()));
        let dir_c = std::env::temp_dir().join(format!("k2-sql-cg-{}", std::process::id()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&dir_c).unwrap();
        let id_a = insert_project("sql-ag", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-bg", &dir_b.to_string_lossy());
        let id_c = insert_project("sql-cg", &dir_c.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().unwrap().to_string();
        let err = ops::grant_access(&ops, &secrets, Some(&id_b), &db_name, &id_c, "read", false, &[])
            .expect_err("foreign agent must not grant");
        assert_eq!(err.code(), "forbidden");
        let principal = HookPrincipal {
            workspace_uuid: id_b.clone(),
            agent_address: "b".into(),
        };
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        with_request_principal(Some(principal), || {
            routes::with_fake_ops(fake, || {
                let body = serde_json::json!({
                    "project": id_c,
                    "db": db_name,
                    "level": "read",
                });
                let r = routes::handle_grant(body.to_string().as_bytes());
                assert_eq!(r.status, "403 Forbidden", "{}", r.body);
                let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
                assert_eq!(v["error"]["code"], "forbidden");
            });
        });
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
        let _ = std::fs::remove_dir_all(dir_c);
    }

    #[test]
    fn bind_does_not_print_secrets() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-bind-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-bind", &path);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = MemSecretStore::default();
        let created = ops::create_database(fake, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().unwrap().to_string();
        let v = ops::bind_role(fake, Some(&db_name), Some(&pid), "app_reader").expect("bind");
        let s = v.to_string().to_ascii_lowercase();
        assert!(!s.contains("password"), "{s}");
        assert!(!s.contains("dsn"), "{s}");
        assert!(!s.contains("dbsec_"), "{s}");
        assert!(!s.contains("superuser"), "{s}");
        assert_eq!(v["bindRole"], "app_reader");
        let cat = ops::catalog_json(None);
        let row = cat["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == db_name)
            .expect("listed");
        assert_eq!(row["bindRole"], "app_reader");
        let body = serde_json::json!({ "project": pid, "db": db_name, "role": "app_reader" });
        routes::with_fake_ops(fake, || {
            let r = routes::handle_bind(body.to_string().as_bytes());
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let out: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            let s = out.to_string().to_ascii_lowercase();
            assert!(!s.contains("password"), "{s}");
            assert!(!s.contains("dsn"), "{s}");
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn get_grant_is_405() {
        let r = sql_routes::dispatch("/cli/db/grant", &Default::default()).expect("claimed");
        assert_eq!(r.status, "405 Method Not Allowed");
    }

    #[test]
    fn grant_then_create_does_not_fail_on_duplicate_role() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-gtc-a-{}", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-gtc-b-{}", std::process::id()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-gtc-a", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-gtc-b", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created_a =
            ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create A");
        let db_a = created_a["name"].as_str().unwrap().to_string();
        ops::grant_access(&ops, &secrets, None, &db_a, &id_b, "write", false, &[]).expect("grant B");
        let n_helper_before = ops.pg.lock().unwrap().helper_sql.len();
        let created_b = ops::create_database(&ops, &secrets, &id_b, 1, None, None)
            .expect("create B after grant must not fail on duplicate ROLE");
        assert_eq!(created_b["ok"], true);
        let s = created_b.to_string().to_ascii_lowercase();
        assert!(!s.contains("superuser"), "{s}");
        let helper = ops.pg.lock().unwrap().helper_sql[n_helper_before..]
            .join("\n")
            .to_ascii_uppercase();
        assert!(
            helper.contains("EXCEPTION WHEN DUPLICATE_OBJECT"),
            "create must use idempotent CREATE ROLE, got {helper}"
        );
        assert!(
            helper.contains("ALTER ROLE"),
            "create must ALTER ROLE to reset password after grant, got {helper}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn write_grant_uses_usage_select_update_on_sequences() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-seq-a-{}", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-seq-b-{}", std::process::id()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-seq-a", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-seq-b", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"]
            .as_str()
            .expect("create_database must return name")
            .to_string();
        let granted = ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[])
            .expect("grant write");
        assert_eq!(granted["level"], "write", "{granted}");
        let pg = ops.pg.lock().expect("pg lock");
        let helper = format!("{}\n{}", pg.helper_sql.join("\n"), pg.psql_sql.join("\n"))
            .to_ascii_uppercase();
        drop(pg);
        assert!(
            helper.contains("GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES"),
            "write grant must use sequence privileges USAGE/SELECT/UPDATE (not INSERT/DELETE), got {helper}"
        );
        assert!(
            !helper.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL SEQUENCES"),
            "Postgres sequences reject INSERT/DELETE; helper_sql must not GRANT them, got {helper}"
        );
        assert!(
            helper.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES"),
            "write grant must still DML tables, got {helper}"
        );
        assert!(
            helper.contains("ALTER DEFAULT PRIVILEGES FOR ROLE")
                && helper.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO"),
            "write grant must ALTER DEFAULT PRIVILEGES to the grantee, got {helper}"
        );
        for stmt in helper.split(';') {
            let grant_on_sequences = stmt.contains("GRANT") && stmt.contains("ON ALL SEQUENCES");
            assert!(
                !grant_on_sequences || (!stmt.contains("INSERT") && !stmt.contains("DELETE")),
                "sequence GRANT must not include INSERT/DELETE: {stmt}"
            );
        }
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    fn json_body(r: &crate::cli_response::CliResponse) -> serde_json::Value {
        serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json {}: {}", e, r.body))
    }

    fn assert_grant_403(
        resp: &crate::cli_response::CliResponse,
        db_id: &str,
        db_name: &str,
        need: &str,
    ) {
        assert_eq!(resp.status, "403 Forbidden", "{}", resp.body);
        let err = json_body(resp);
        assert_eq!(err["error"]["code"], "forbidden", "{err}");
        assert_eq!(err["error"]["dbId"], db_id, "{err}");
        assert_eq!(err["error"]["dbName"], db_name, "{err}");
        assert_eq!(err["error"]["resolvedVia"], "grant", "{err}");
        let hint = err["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("sql_grants"), "{hint}");
        assert!(hint.contains(db_name), "{hint}");
        assert!(hint.contains(db_id), "{hint}");
        assert!(hint.contains("resolvedVia=grant"), "{hint}");
        assert!(
            hint.contains(&format!("need {need}")),
            "hint must name need={need}: {hint}"
        );
        assert!(!hint.contains("db_agent_access"), "{hint}");
        assert!(!resp.body.contains("db_agent_access"), "{}", resp.body);
    }

    #[test]
    fn agent_off_who_owns_db_lists_and_stores_create_still_403() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-off-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-off-own", &path);
        assert_eq!(
            k2_core::workspace::settings::db_agent_access_for_path(&path),
            "off"
        );
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        ops::create_database(fake, &secrets, &pid, 1, None, None).expect("create");
        ops::store_create(fake, &secrets, &pid, "items").expect("coll");
        ops::store_put(
            fake,
            &secrets,
            &pid,
            "items",
            "a",
            &serde_json::json!({"n": 1}),
        )
        .expect("seed put");
        let principal = HookPrincipal {
            workspace_uuid: pid.clone(),
            agent_address: "julie".into(),
        };
        with_request_principal(Some(principal), || {
            routes::with_fake_ops(fake, || {
                let mut params = std::collections::HashMap::new();
                params.insert("project".into(), path.clone());
                let list = routes::handle_list(&params);
                assert_eq!(list.status, "200 OK", "{}", list.body);
                let listed = json_body(&list);
                let dbs = listed["databases"].as_array().expect("databases");
                assert_eq!(dbs.len(), 1, "{listed}");
                assert_eq!(dbs[0]["ownerProjectId"], pid, "{listed}");
                assert_eq!(dbs[0]["dbAgentAccess"], "off", "{listed}");

                params.insert("name".into(), "items".into());
                params.insert("id".into(), "a".into());
                let got = routes::handle_store_get(&params);
                assert_eq!(got.status, "200 OK", "{}", got.body);
                let doc = json_body(&got);
                assert_eq!(doc["doc"]["n"], 1, "{doc}");

                let put_body = serde_json::json!({
                    "project": path,
                    "name": "items",
                    "id": "b",
                    "json": {"n": 2},
                });
                let put = routes::handle_store_put(put_body.to_string().as_bytes());
                assert_eq!(put.status, "200 OK", "{}", put.body);

                let create = routes::handle_create(
                    serde_json::json!({ "project": path })
                        .to_string()
                        .as_bytes(),
                );
                assert_eq!(create.status, "403 Forbidden", "{}", create.body);
                let err = json_body(&create);
                let hint = err["error"]["hint"].as_str().expect("hint");
                assert!(hint.contains("db_agent_access"), "{hint}");
                assert!(hint.contains("need write"), "{hint}");
                assert!(hint.contains("create new databases"), "{hint}");
            });
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn grant_read_lists_and_gets_put_migrate_are_grant_403() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-gr-a-{}", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-gr-b-{}", std::process::id()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let path_b = dir_b.to_string_lossy().into_owned();
        let id_a = insert_project("sql-gr-a", &path_a);
        let id_b = insert_project("sql-gr-b", &path_b);
        assert_eq!(
            k2_core::workspace::settings::db_agent_access_for_path(&path_b),
            "off"
        );
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let created = ops::create_database(fake, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::store_create(fake, &secrets, &id_a, "items").expect("coll");
        ops::store_put(
            fake,
            &secrets,
            &id_a,
            "items",
            "a",
            &serde_json::json!({"n": 1}),
        )
        .expect("seed put");
        let granted =
            ops::grant_access(fake, &secrets, None, &db_name, &id_b, "read", false, &[]).expect("grant");
        let db_id = granted["databaseId"]
            .as_str()
            .expect("databaseId")
            .to_string();
        let principal = HookPrincipal {
            workspace_uuid: id_b.clone(),
            agent_address: "grantee".into(),
        };
        with_request_principal(Some(principal), || {
            routes::with_fake_ops(fake, || {
                let mut params = std::collections::HashMap::new();
                params.insert("project".into(), path_b.clone());
                let list = routes::handle_list(&params);
                assert_eq!(list.status, "200 OK", "{}", list.body);
                let listed = json_body(&list);
                let dbs = listed["databases"].as_array().expect("databases");
                assert_eq!(dbs.len(), 1, "{listed}");
                assert_eq!(dbs[0]["name"], db_name, "{listed}");
                assert_eq!(dbs[0]["yourLevel"], "read", "{listed}");

                params.insert("name".into(), "items".into());
                params.insert("id".into(), "a".into());
                let got = routes::handle_store_get(&params);
                assert_eq!(got.status, "200 OK", "{}", got.body);
                let doc = json_body(&got);
                assert_eq!(doc["doc"]["n"], 1, "{doc}");

                let put_body = serde_json::json!({
                    "project": path_b,
                    "name": "items",
                    "id": "b",
                    "json": {"n": 2},
                });
                let put = routes::handle_store_put(put_body.to_string().as_bytes());
                assert_grant_403(&put, &db_id, &db_name, "write");

                let mig = routes::handle_migrate(
                    serde_json::json!({ "project": path_b })
                        .to_string()
                        .as_bytes(),
                );
                assert_grant_403(&mig, &db_id, &db_name, "write");
            });
        });
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn older_read_then_newer_write_grant_unscoped_put_is_403() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-old-a-{}", std::process::id()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-old-b-{}", std::process::id()));
        let dir_c = std::env::temp_dir().join(format!("k2-sql-old-c-{}", std::process::id()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&dir_c).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let path_b = dir_b.to_string_lossy().into_owned();
        let path_c = dir_c.to_string_lossy().into_owned();
        let id_a = insert_project("sql-old-a", &path_a);
        let id_b = insert_project("sql-old-b", &path_b);
        let id_c = insert_project("sql-old-c", &path_c);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let created_a =
            ops::create_database(fake, &secrets, &id_a, 1, None, None).expect("create A");
        let created_c =
            ops::create_database(fake, &secrets, &id_c, 1, None, None).expect("create C");
        let name_a = created_a["name"].as_str().expect("name A").to_string();
        let name_c = created_c["name"].as_str().expect("name C").to_string();
        let grant_read = ops::grant_access(fake, &secrets, None, &name_a, &id_b, "read", false, &[])
            .expect("read grant");
        let grant_write = ops::grant_access(fake, &secrets, None, &name_c, &id_b, "write", false, &[])
            .expect("write grant");
        let id_read = grant_read["databaseId"]
            .as_str()
            .expect("read databaseId")
            .to_string();
        let id_write = grant_write["databaseId"]
            .as_str()
            .expect("write databaseId")
            .to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "UPDATE sql_grants SET created_at = 1 WHERE database_id = ?1 AND project_id = ?2",
                rusqlite::params![id_read, id_b],
            )
            .expect("stamp older read grant");
            conn.execute(
                "UPDATE sql_grants SET created_at = 2 WHERE database_id = ?1 AND project_id = ?2",
                rusqlite::params![id_write, id_b],
            )
            .expect("stamp newer write grant");
        }
        let principal = HookPrincipal {
            workspace_uuid: id_b.clone(),
            agent_address: "grantee".into(),
        };
        with_request_principal(Some(principal), || {
            routes::with_fake_ops(fake, || {
                let put = routes::handle_store_put(
                    serde_json::json!({
                        "project": path_b,
                        "name": "items",
                        "id": "b",
                        "json": {"n": 2},
                    })
                    .to_string()
                    .as_bytes(),
                );
                assert_grant_403(&put, &id_read, &name_a, "write");
                let put_err = json_body(&put);
                assert_ne!(
                    put_err["error"]["dbId"].as_str().unwrap_or(""),
                    id_write,
                    "unscoped put must not ride the newer write grant: {put_err}"
                );
                assert_ne!(
                    put_err["error"]["dbName"].as_str().unwrap_or(""),
                    name_c,
                    "unscoped put must not name the write-granted DB: {put_err}"
                );

                let mig = routes::handle_migrate(
                    serde_json::json!({ "project": path_b })
                        .to_string()
                        .as_bytes(),
                );
                assert_grant_403(&mig, &id_read, &name_a, "write");
            });
        });
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
        let _ = std::fs::remove_dir_all(dir_c);
    }

    #[test]
    fn owner_interact_put_write_without_grant_row() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-own-put-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-own-put", &path);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        ops::create_database(fake, &secrets, &pid, 1, None, None).expect("create");
        ops::store_create(fake, &secrets, &pid, "items").expect("coll");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let n: i64 = conn
                .query_row("SELECT COUNT(*) FROM sql_grants", [], |r| r.get(0))
                .expect("grant count");
            assert_eq!(n, 0, "owner write must not require a grant row");
        }
        let principal = HookPrincipal {
            workspace_uuid: pid.clone(),
            agent_address: "owner".into(),
        };
        with_request_principal(Some(principal), || {
            routes::with_fake_ops(fake, || {
                let put = routes::handle_store_put(
                    serde_json::json!({
                        "project": path,
                        "name": "items",
                        "id": "a",
                        "json": {"n": 1},
                    })
                    .to_string()
                    .as_bytes(),
                );
                assert_eq!(put.status, "200 OK", "{}", put.body);
                assert!(!put.body.contains("db_agent_access"), "{}", put.body);

                let mut params = std::collections::HashMap::new();
                params.insert("project".into(), path.clone());
                params.insert("name".into(), "items".into());
                params.insert("id".into(), "a".into());
                let got = routes::handle_store_get(&params);
                assert_eq!(got.status, "200 OK", "{}", got.body);
                let doc = json_body(&got);
                assert_eq!(doc["doc"]["n"], 1, "{doc}");
            });
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn agent_off_with_no_db_lists_empty_not_passport_403() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-off-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-off-empty", &path);
        let principal = HookPrincipal {
            workspace_uuid: pid,
            agent_address: "empty".into(),
        };
        with_request_principal(Some(principal), || {
            let mut params = std::collections::HashMap::new();
            params.insert("project".into(), path.clone());
            let list = routes::handle_list(&params);
            assert_eq!(list.status, "200 OK", "{}", list.body);
            let listed = json_body(&list);
            let dbs = listed["databases"].as_array().expect("databases");
            assert!(dbs.is_empty(), "{listed}");
            assert!(!list.body.contains("db_agent_access"), "{}", list.body);

            params.insert("name".into(), "items".into());
            params.insert("id".into(), "a".into());
            let got = routes::handle_store_get(&params);
            assert_eq!(got.status, "404 Not Found", "{}", got.body);
            let err = json_body(&got);
            let hint = err["error"]["hint"].as_str().expect("hint");
            assert!(hint.contains("ask your human to create one"), "{hint}");
            assert!(!hint.contains("db_agent_access"), "{hint}");
            assert!(
                err["error"].get("dbId").is_none(),
                "true empty 404 must omit dbId: {err}"
            );
            assert!(
                err["error"].get("dbName").is_none(),
                "true empty 404 must omit dbName: {err}"
            );
            assert!(
                err["error"].get("resolvedVia").is_none(),
                "true empty 404 must omit resolvedVia: {err}"
            );
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    fn dsn_url_user(v: &serde_json::Value) -> &str {
        let dsn = v["dsn"].as_str().expect("dsn");
        let rest = dsn.strip_prefix("postgres://").expect("postgres scheme");
        rest.split(':').next().expect("dsn user")
    }

    fn grant_secret_ref(grantee: &str) -> Option<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT agent_secret_ref FROM sql_grants WHERE project_id = ?1",
            rusqlite::params![grantee],
            |r| r.get(0),
        )
        .ok()
        .flatten()
    }

    #[test]
    fn grant_vaults_secret_and_default_privileges_to_grantee() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-ga-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-gb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-128-ga", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-128-gb", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let granted = ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[])
            .expect("grant");
        let role_b = ops::default_agent_role(&id_b);
        assert_eq!(granted["role"].as_str().expect("role"), role_b);
        let body = granted.to_string().to_ascii_lowercase();
        assert!(!body.contains("password"), "{granted}");
        assert!(!body.contains("dbsec_"), "{granted}");
        let sref = grant_secret_ref(&id_b);
        assert!(
            sref.as_deref().is_some_and(|s| s.starts_with("dbsec_")),
            "agent_secret_ref must be set, got {sref:?}"
        );
        let pg = ops.pg.lock().expect("pg");
        let helper = pg.helper_sql.join("\n");
        let synced = format!("{helper}\n{}", pg.psql_sql.join("\n"));
        drop(pg);
        assert!(
            helper.contains(&format!("CREATE ROLE \"{role_b}\"")),
            "grant must CREATE ROLE {role_b}: {helper}"
        );
        assert!(
            helper.contains(&format!(
                "GRANT CONNECT ON DATABASE \"{db_name}\" TO \"{role_b}\""
            )),
            "grant must GRANT CONNECT to B: {helper}"
        );
        assert!(
            synced.contains("ALTER DEFAULT PRIVILEGES")
                && synced.contains(&role_b)
                && synced.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO"),
            "grant must DEFAULT PRIVILEGES to B, not only owner agent: {synced}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    fn relation_rows(project_id: &str) -> Vec<(String, String)> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT schema_name, relation_name FROM sql_grant_relations \
                 WHERE project_id = ?1 ORDER BY position",
            )
            .expect("prepare relations");
        stmt.query_map(rusqlite::params![project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .expect("query relations")
        .map(|row| row.expect("relation row"))
        .collect()
    }

    fn pg_lens(ops: &FakeSystemOps) -> (usize, usize) {
        let pg = ops.pg.lock().expect("pg");
        (pg.helper_sql.len(), pg.psql_sql.len())
    }

    fn last_priv_sql(ops: &FakeSystemOps) -> String {
        let pg = ops.pg.lock().expect("pg");
        pg.psql_sql
            .iter()
            .rev()
            .find(|sql| sql.contains("$k2priv$"))
            .cloned()
            .unwrap_or_default()
    }

    /// A GRANT statement that names this role literal must not use the
    /// broad form. The same DO block still grants `{db}_agent` ALL TABLES.
    fn assert_no_broad_grant(sql: &str, role: &str, broad: &str) {
        let needle = format!("'{role}'");
        for stmt in sql.split(';') {
            let up = stmt.to_ascii_uppercase();
            if stmt.contains(&needle) && up.contains("GRANT") && up.contains(broad) {
                panic!("{role} must not receive {broad}: {stmt}");
            }
        }
    }

    #[test]
    fn sql_grant_relations_fence() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-rel-a-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-rel-b-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir_a.join(".k2/db/migrations")).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-rel-a", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-rel-b", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let agent = format!("{db_name}_agent");
        let role_b = ops::default_agent_role(&id_b);
        let lens = pg_lens(&ops);

        for bad in ["pg_secret", "information_schema.t", "_k2_migrations", "a.b.c"] {
            let err = ops::grant_access(
                &ops,
                &secrets,
                None,
                &db_name,
                &id_b,
                "read",
                false,
                &[bad.to_string()],
            )
            .expect_err("bad relation");
            assert_eq!(err.code(), "usage", "{}: {}", bad, err.hint());
        }
        assert_eq!(pg_lens(&ops), lens, "a bad name must not touch Postgres");
        assert!(relation_rows(&id_b).is_empty(), "a bad name inserts nothing");

        let owner = ops::grant_access(
            &ops,
            &secrets,
            None,
            &db_name,
            &id_a,
            "read",
            false,
            &["notes".to_string()],
        )
        .expect_err("owner grant");
        assert_eq!(owner.code(), "usage", "{}", owner.hint());
        assert!(owner.hint().contains("owns this database"), "{}", owner.hint());
        assert_eq!(pg_lens(&ops), lens, "owner grant must not touch Postgres");
        assert!(relation_rows(&id_a).is_empty());

        let listed = vec!["notes".to_string(), "app.Tasks".to_string()];
        let granted =
            ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "read", false, &listed)
                .expect("listed grant");
        assert_eq!(
            granted["relations"],
            serde_json::json!(["public.notes", "app.tasks"])
        );
        assert_eq!(
            relation_rows(&id_b),
            vec![
                ("public".to_string(), "notes".to_string()),
                ("app".to_string(), "tasks".to_string()),
            ]
        );
        let priv_sql = last_priv_sql(&ops);
        assert!(priv_sql.contains("GRANT SELECT ON TABLE"), "{priv_sql}");
        assert!(priv_sql.contains("'notes'"), "{priv_sql}");
        assert!(priv_sql.contains("'tasks'"), "{priv_sql}");
        assert!(priv_sql.contains("REVOKE ALL ON ALL TABLES"), "{priv_sql}");
        assert_no_broad_grant(&priv_sql, &role_b, "ON ALL TABLES");
        assert!(
            priv_sql.contains(&agent)
                && priv_sql.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES"),
            "{db_name}_agent stays on broad DML: {priv_sql}"
        );
        let helper = ops.pg.lock().expect("pg").helper_sql.join("\n");
        let membership = format!("GRANT \"{role_b}\" TO \"{db_name}_migrator\"");
        assert!(
            helper.contains(&membership),
            "grantee membership for the query route: {helper}"
        );
        assert!(
            !helper.contains(&format!("GRANT \"{db_name}_migrator\" TO")),
            "never grant the migrator to a login: {helper}"
        );

        let psql_at_grant = ops.pg.lock().expect("pg").psql_sql.len();
        std::fs::write(
            dir_a.join(".k2/db/migrations/0001_brand.sql"),
            b"CREATE TABLE brand_new (id int);\n",
        )
        .unwrap();
        ops::migrate(&ops, &secrets, &id_a, &dir_a.to_string_lossy(), None).expect("migrate");
        let resynced: Vec<String> = {
            let pg = ops.pg.lock().expect("pg");
            pg.psql_sql[psql_at_grant..]
                .iter()
                .filter(|sql| sql.contains("$k2priv$"))
                .cloned()
                .collect()
        };
        assert!(!resynced.is_empty(), "migrate must privilege-sync");
        for sql in &resynced {
            assert!(
                !sql.contains("brand_new"),
                "next sync must not grant the new table: {sql}"
            );
            assert_no_broad_grant(sql, &role_b, "ON ALL TABLES");
            assert!(sql.contains("'notes'") && sql.contains("'tasks'"), "{sql}");
        }
        assert_eq!(relation_rows(&id_b).len(), 2);

        let write_listed = vec!["invoices".to_string()];
        let wrote = ops::grant_access(
            &ops,
            &secrets,
            None,
            &db_name,
            &id_b,
            "write",
            false,
            &write_listed,
        )
        .expect("write list");
        assert_eq!(wrote["relations"], serde_json::json!(["public.invoices"]));
        assert_eq!(
            relation_rows(&id_b),
            vec![("public".to_string(), "invoices".to_string())]
        );
        let write_sql = last_priv_sql(&ops);
        assert!(
            write_sql.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE"),
            "{write_sql}"
        );
        assert!(write_sql.contains("'invoices'"), "{write_sql}");
        assert!(write_sql.contains("deptype IN ('a', 'i')"), "{write_sql}");
        assert!(
            write_sql.contains("GRANT USAGE, SELECT, UPDATE ON SEQUENCE"),
            "{write_sql}"
        );
        assert_no_broad_grant(&write_sql, &role_b, "ON ALL TABLES");
        assert_no_broad_grant(&write_sql, &role_b, "ON ALL SEQUENCES");
        assert!(
            write_sql.contains(&agent)
                && write_sql.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES"),
            "{db_name}_agent stays broad beside a write list: {write_sql}"
        );

        let cleared =
            ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[])
                .expect("clear fence");
        assert_eq!(cleared["relations"], serde_json::json!([]));
        assert!(
            relation_rows(&id_b).is_empty(),
            "an empty list deletes the fence"
        );
        let broad = last_priv_sql(&ops);
        assert!(
            broad.contains(&role_b)
                && broad.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES"),
            "clearing the list restores the broad grant: {broad}"
        );
        assert!(
            broad.contains("ALTER DEFAULT PRIVILEGES")
                && broad.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO"),
            "clearing the list restores default privileges: {broad}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn dsn_as_grantee_uses_workspace_agent_not_dbname_agent() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-da-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-db-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-128-da", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-128-db", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("grant");
        let dsn_b = ops::dsn_for_project(&ops, &secrets, &id_b, 1).expect("dsn B");
        assert_eq!(dsn_b["role"], "agent", "{dsn_b}");
        let user_b = dsn_url_user(&dsn_b);
        assert_eq!(user_b, ops::default_agent_role(&id_b), "{dsn_b}");
        assert_ne!(user_b, format!("{db_name}_agent"), "{dsn_b}");
        assert!(
            dsn_b["dsn"]
                .as_str()
                .expect("dsn")
                .contains(&format!("/{db_name}")),
            "grantee dsn must target A's db: {dsn_b}"
        );
        let dsn_a = ops::dsn_for_project(&ops, &secrets, &id_a, 1).expect("dsn A");
        assert_eq!(dsn_a["role"], "agent", "{dsn_a}");
        assert_eq!(dsn_url_user(&dsn_a), format!("{db_name}_agent"), "{dsn_a}");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn two_grantees_get_different_dsn_users() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-2a-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-2b-{}", uuid::Uuid::new_v4()));
        let dir_c = std::env::temp_dir().join(format!("k2-sql-128-2c-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&dir_c).unwrap();
        let id_a = insert_project("sql-128-2a", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-128-2b", &dir_b.to_string_lossy());
        let id_c = insert_project("sql-128-2c", &dir_c.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("grant B");
        ops::grant_access(&ops, &secrets, None, &db_name, &id_c, "read", false, &[]).expect("grant C");
        let dsn_b = ops::dsn_for_project(&ops, &secrets, &id_b, 1).expect("dsn B");
        let dsn_c = ops::dsn_for_project(&ops, &secrets, &id_c, 1).expect("dsn C");
        let user_b = dsn_url_user(&dsn_b);
        let user_c = dsn_url_user(&dsn_c);
        assert_eq!(user_b, ops::default_agent_role(&id_b), "{dsn_b}");
        assert_eq!(user_c, ops::default_agent_role(&id_c), "{dsn_c}");
        assert_ne!(user_b, user_c, "two grantees must not share a LOGIN");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
        let _ = std::fs::remove_dir_all(dir_c);
    }

    #[test]
    fn store_put_as_grantee_uses_workspace_agent_not_migrator() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-sa-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-sb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let id_a = insert_project("sql-128-sa", &path_a);
        let id_b = insert_project("sql-128-sb", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("grant");
        let n = ops.recorded().len();
        ops::store_put(
            &ops,
            &secrets,
            &id_b,
            "items",
            "b1",
            &serde_json::json!({"n": 1}),
        )
        .expect("put as B");
        let rec = ops.recorded()[n..].join("\n");
        let role_b = ops::default_agent_role(&id_b);
        assert!(
            rec.contains(&format!("-U {role_b}")),
            "store_put as B must use -U {role_b}, got {rec}"
        );
        assert!(
            !rec.contains("_migrator"),
            "store_put as B must not use migrator, got {rec}"
        );
        assert!(
            !rec.contains(&format!("-U {db_name}_agent")),
            "store_put as B must not use owner agent, got {rec}"
        );
        let n = ops.recorded().len();
        let mig_dir = dir_a.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig_dir).unwrap();
        std::fs::write(mig_dir.join("0001_init.sql"), b"CREATE TABLE t (id int);\n").unwrap();
        ops::migrate(&ops, &secrets, &id_a, &path_a, None).expect("migrate");
        let rec = ops.recorded()[n..].join("\n");
        assert!(
            rec.contains(&format!("-U {db_name}_migrator")),
            "migrate must use migrator, got {rec}"
        );
        let n = ops.recorded().len();
        ops::dump(&ops, &secrets, &id_a, &path_a, Some(".k2/db/dumps/x.dump")).expect("dump");
        let rec = ops.recorded()[n..].join("\n");
        assert!(
            rec.contains(&format!("-U {db_name}_migrator")),
            "dump must use migrator, got {rec}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn store_put_grantee_missing_table_is_409() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-409a-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-409b-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-128-409a", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-128-409b", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("grant");
        {
            let mut pg = ops.pg.lock().expect("pg");
            pg.tables.remove(&(db_name.clone(), "_k2_store".into()));
        }
        let n = ops.recorded().len();
        let err = ops::store_put(
            &ops,
            &secrets,
            &id_b,
            "items",
            "x",
            &serde_json::json!({"n": 1}),
        )
        .expect_err("grantee missing table");
        assert_eq!(err.code(), "not_ready", "{}", err.hint());
        assert_eq!(err.status(), "409 Conflict");
        assert!(
            err.hint().contains("_k2_store") || err.hint().contains("migrate"),
            "{}",
            err.hint()
        );
        let rec = ops.recorded()[n..].join("\n");
        assert!(
            !rec.contains("_migrator"),
            "grantee must not CREATE as migrator, got {rec}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn owner_first_put_missing_table_migrator_ensure_then_agent_insert() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-128-own-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = insert_project("sql-128-own", &dir.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        {
            let mut pg = ops.pg.lock().expect("pg");
            pg.tables.remove(&(db_name.clone(), "_k2_store".into()));
        }
        let n = ops.recorded().len();
        ops::store_put(
            &ops,
            &secrets,
            &pid,
            "items",
            "a",
            &serde_json::json!({"n": 1}),
        )
        .expect("owner put");
        let rec = ops.recorded()[n..].join("\n");
        assert!(
            rec.contains(&format!("-U {db_name}_migrator")),
            "missing table must CREATE as migrator, got {rec}"
        );
        assert!(
            rec.contains(&format!("-U {db_name}_agent")),
            "INSERT must be owner agent, got {rec}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn foreign_project_on_scoped_token_dsn_uses_stamped_caller() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-fa-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-fb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let path_b = dir_b.to_string_lossy().into_owned();
        let id_a = insert_project("sql-128-fa", &path_a);
        let id_b = insert_project("sql-128-fb", &path_b);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let principal = HookPrincipal {
            workspace_uuid: id_a.clone(),
            agent_address: "a".into(),
        };
        with_request_principal(Some(principal), || {
            let (_path, pid) = identity::resolve_caller(&path_b)
                .unwrap_or_else(|r| panic!("resolve failed: {} {}", r.status, r.body));
            assert_eq!(pid, id_a, "HookPrincipal A must win over project=B");
            let v = ops::dsn_for_project(&ops, &secrets, &pid, 1).expect("dsn");
            assert_eq!(dsn_url_user(&v), format!("{db_name}_agent"), "{v}");
            assert_ne!(
                dsn_url_user(&v),
                ops::default_agent_role(&id_b),
                "must not dsn as B"
            );
        });
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn unscoped_dsn_flips_to_owned_after_grantee_creates() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-fla-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-flb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-128-fla", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-128-flb", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created_a =
            ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create A");
        let db_a = created_a["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_a, &id_b, "write", false, &[]).expect("grant");
        let dsn_grant = ops::dsn_for_project(&ops, &secrets, &id_b, 1).expect("dsn grant");
        assert_eq!(
            dsn_url_user(&dsn_grant),
            ops::default_agent_role(&id_b),
            "{dsn_grant}"
        );
        assert_eq!(dsn_grant["name"].as_str().expect("name"), db_a);
        let created_b =
            ops::create_database(&ops, &secrets, &id_b, 1, None, None).expect("create B");
        let db_b = created_b["name"].as_str().expect("name B").to_string();
        let dsn_owned = ops::dsn_for_project(&ops, &secrets, &id_b, 1).expect("dsn owned");
        assert_eq!(
            dsn_url_user(&dsn_owned),
            format!("{db_b}_agent"),
            "unscoped dsn must flip to B's owned DB: {dsn_owned}"
        );
        assert_eq!(dsn_owned["name"].as_str().expect("name"), db_b);
        assert_ne!(
            dsn_owned["name"].as_str().expect("name"),
            dsn_grant["name"].as_str().expect("name"),
            "unscoped dsn must leave A's DB after B creates: grant={dsn_grant} owned={dsn_owned}"
        );
        assert!(
            dsn_owned["dsn"]
                .as_str()
                .expect("dsn")
                .contains(&format!("/{db_b}")),
            "owned dsn URL must target B's database: {dsn_owned}"
        );
        assert!(
            !dsn_owned["dsn"]
                .as_str()
                .expect("dsn")
                .contains(&format!("/{db_a}")),
            "owned dsn must not still point at A's database: {dsn_owned}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn grant_then_create_does_not_rotate_the_other_vaulted_secret() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-rot-a-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-rot-b-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-128-rot-a", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-128-rot-b", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created_a =
            ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create A");
        let db_a = created_a["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_a, &id_b, "write", false, &[]).expect("grant");
        let grant_ref = grant_secret_ref(&id_b).expect("grant secret_ref");
        let pw_before = secrets
            .resolve(&grant_ref)
            .expect("resolve")
            .expect("vaulted");
        let dsn_before = ops::dsn_for_project(&ops, &secrets, &id_b, 1).expect("dsn before");
        let created_b = ops::create_database(&ops, &secrets, &id_b, 1, None, None)
            .expect("create B after grant");
        let grant_ref_after = grant_secret_ref(&id_b).expect("grant secret_ref after");
        let pw_after = secrets
            .resolve(&grant_ref_after)
            .expect("resolve after")
            .expect("vaulted after");
        assert_eq!(
            pw_before, pw_after,
            "create must not rotate the grant vaulted password"
        );
        let db_ref: String = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT agent_secret_ref FROM sql_databases WHERE project_id = ?1 AND status = 'active'",
                rusqlite::params![id_b],
                |r| r.get(0),
            )
            .expect("owned secret_ref")
        };
        assert_eq!(
            db_ref, grant_ref_after,
            "owned row must share the grant vault key"
        );
        let dsn_owned = ops::dsn_for_project(&ops, &secrets, &id_b, 1).expect("dsn owned");
        assert_eq!(
            dsn_url_user(&dsn_owned),
            format!("{}_agent", created_b["name"].as_str().expect("name"))
        );
        let dsn_grant = ops::dsn_for_project(&ops, &secrets, &id_a, 1).expect("dsn A still owner");
        assert_eq!(dsn_url_user(&dsn_grant), format!("{db_a}_agent"));
        assert_eq!(dsn_url_user(&dsn_before), ops::default_agent_role(&id_b));
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn bind_set_grants_membership_and_set_role_postgres_still_400() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-128-bind-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = insert_project("sql-128-bind", &dir.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let err = ops::bind_role(&ops, Some(&db_name), Some(&pid), "postgres")
            .expect_err("postgres bind");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        assert_eq!(err.status(), "400 Bad Request");
        let err = ops::bind_role(&ops, Some(&db_name), Some(&pid), "k2_admin")
            .expect_err("k2_admin bind");
        assert_eq!(err.code(), "usage");
        let err = ops::bind_role(&ops, Some(&db_name), Some(&pid), "my_superuser")
            .expect_err("superuser substring");
        assert_eq!(err.code(), "usage");
        ops::bind_role(&ops, Some(&db_name), Some(&pid), "app_reader").expect("bind");
        let helper = ops.pg.lock().expect("pg").helper_sql.join("\n");
        assert!(
            helper.contains("GRANT \"app_reader\" TO")
                && helper.contains(&format!("\"{db_name}_agent\"")),
            "bind must GRANT membership to owner agent: {helper}"
        );
        assert!(
            helper.to_ascii_uppercase().contains("CREATE ROLE")
                && helper.contains("\"app_reader\""),
            "bind must CREATE ROLE bind if missing: {helper}"
        );
        let n = ops.recorded().len();
        ops::store_put(
            &ops,
            &secrets,
            &pid,
            "items",
            "a",
            &serde_json::json!({"n": 1}),
        )
        .expect("put with bind");
        let rec = ops.recorded()[n..].join("\n");
        // `_k2_store` is K2's own table (granted to the agent login); the
        // bind role is for the app's tables. Rows doors keep the SET ROLE.
        assert!(
            !rec.contains("SET ROLE"),
            "store door must not SET ROLE to the bind role, got {rec}"
        );
        assert!(
            rec.contains(&format!("-U {db_name}_agent")),
            "store door logs in as owner agent, got {rec}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn upgrade_old_grant_alters_and_vaults_once() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-up-a-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-up-b-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-128-up-a", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-128-up-b", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("grant");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "UPDATE sql_grants SET agent_secret_ref = NULL WHERE project_id = ?1",
                rusqlite::params![id_b],
            )
            .expect("simulate pre-128 grant");
        }
        let n_helper = ops.pg.lock().expect("pg").helper_sql.len();
        let dsn_b = ops::dsn_for_project(&ops, &secrets, &id_b, 1).expect("upgrade dsn");
        assert_eq!(
            dsn_url_user(&dsn_b),
            ops::default_agent_role(&id_b),
            "{dsn_b}"
        );
        let helper = ops.pg.lock().expect("pg").helper_sql[n_helper..].join("\n");
        assert!(
            helper.to_ascii_uppercase().contains("ALTER ROLE"),
            "upgrade must ALTER ROLE + vault, got {helper}"
        );
        let sref = grant_secret_ref(&id_b);
        assert!(
            sref.as_deref().is_some_and(|s| s.starts_with("dbsec_")),
            "upgrade must vault, got {sref:?}"
        );
        let n_helper2 = ops.pg.lock().expect("pg").helper_sql.len();
        let dsn_b2 = ops::dsn_for_project(&ops, &secrets, &id_b, 1).expect("second dsn");
        assert_eq!(dsn_url_user(&dsn_b2), dsn_url_user(&dsn_b));
        let helper2 = ops.pg.lock().expect("pg").helper_sql[n_helper2..].join("\n");
        assert!(
            !helper2.to_ascii_uppercase().contains("ALTER ROLE"),
            "second dsn must not rotate, got {helper2}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn dump_writes_grants_sidecar_without_passwords() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-dsa-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-dsb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let id_a = insert_project("sql-128-dsa", &path_a);
        let id_b = insert_project("sql-128-dsb", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let db_id: String = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT id FROM sql_databases WHERE name = ?1 AND status = 'active'",
                rusqlite::params![db_name],
                |r| r.get(0),
            )
            .expect("db id")
        };
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("grant");
        let dumped = ops::dump(&ops, &secrets, &id_a, &path_a, Some(".k2/db/dumps/x.dump"))
            .expect("dump")
            .0;
        assert_eq!(dumped["ok"], true, "{dumped}");
        assert_eq!(dumped["path"], ".k2/db/dumps/x.dump", "{dumped}");
        assert_eq!(
            dumped["grantsPath"], ".k2/db/dumps/x.dump.grants.json",
            "{dumped}"
        );
        let sidecar_path = dir_a.join(".k2/db/dumps/x.dump.grants.json");
        let raw = std::fs::read_to_string(&sidecar_path).expect("sidecar on disk");
        let lower = raw.to_ascii_lowercase();
        assert!(!lower.contains("password"), "{raw}");
        assert!(!lower.contains("dbsec_"), "{raw}");
        let v: serde_json::Value = serde_json::from_str(&raw).expect("sidecar json");
        assert_eq!(v["databaseId"], db_id, "{v}");
        assert_eq!(v["databaseName"], db_name, "{v}");
        let grants = v["grants"].as_array().expect("grants array");
        assert_eq!(grants.len(), 1, "{v}");
        assert_eq!(grants[0]["projectId"], id_b, "{v}");
        assert_eq!(grants[0]["level"], "write", "{v}");
        assert_eq!(grants[0]["canManage"], false, "{v}");
        assert_eq!(
            grants[0]["role"].as_str().expect("role"),
            ops::default_agent_role(&id_b),
            "{v}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn restore_replays_grant_logins_failing_then_passing() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-128-rsa-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-128-rsb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir_a.join(".k2/db/dumps")).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let id_a = insert_project("sql-128-rsa", &path_a);
        let id_b = insert_project("sql-128-rsb", &dir_b.to_string_lossy());
        let unhired = "00000000-0000-4000-8000-000000000099";
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("grant");
        let role_b = ops::default_agent_role(&id_b);
        let role_unhired = ops::default_agent_role(unhired);
        let policy_sql = format!("CREATE POLICY interview ON t TO \"{role_b}\";");
        let dump_rel = ".k2/db/dumps/x.dump";
        std::fs::write(dir_a.join(dump_rel), policy_sql.as_bytes()).expect("dump file");

        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("DELETE FROM sql_grants", [])
                .expect("clear grants");
        }
        {
            let mut pg = ops.pg.lock().expect("pg");
            pg.roles.retain(|r| r != &role_b && r != &role_unhired);
            let err = pg
                .exec_sql(Some(&db_name), &policy_sql)
                .expect_err("CREATE POLICY without role");
            assert!(
                err.contains(&role_b) || err.contains("does not exist"),
                "missing role must fail CREATE POLICY, got {err}"
            );
        }

        let err = ops::restore(&ops, &secrets, &id_a, &path_a, dump_rel)
            .expect_err("restore without sidecar/replay");
        assert_eq!(err.code(), "not_ready", "{}", err.hint());
        assert_eq!(err.status(), "409 Conflict");
        assert!(
            err.hint().contains("grants.json"),
            "must name the sidecar: {}",
            err.hint()
        );

        let sidecar = serde_json::json!({
            "databaseId": db_name,
            "databaseName": db_name,
            "grants": [
                {
                    "projectId": id_b,
                    "level": "write",
                    "canManage": false,
                    "role": role_b,
                },
                {
                    "projectId": unhired,
                    "level": "read",
                    "canManage": false,
                    "role": role_unhired,
                }
            ],
        });
        std::fs::write(
            dir_a.join(".k2/db/dumps/x.dump.grants.json"),
            serde_json::to_vec_pretty(&sidecar).expect("sidecar bytes"),
        )
        .expect("write sidecar");

        let n_helper = ops.pg.lock().expect("pg").helper_sql.len();
        let ok =
            ops::restore(&ops, &secrets, &id_a, &path_a, dump_rel).expect("restore with sidecar");
        assert_eq!(ok["ok"], true, "{ok}");
        let helper = ops.pg.lock().expect("pg").helper_sql[n_helper..].join("\n");
        assert!(
            helper.to_ascii_uppercase().contains("CREATE ROLE") && helper.contains(&role_b),
            "replay must CREATE ROLE {role_b}: {helper}"
        );
        assert!(
            helper.contains(&role_unhired),
            "un-hired workspace still gets CREATE ROLE: {helper}"
        );
        {
            let pg = ops.pg.lock().expect("pg");
            assert!(
                pg.roles.iter().any(|r| r == &role_b),
                "role B must exist after replay: {:?}",
                pg.roles
            );
            assert!(
                pg.roles.iter().any(|r| r == &role_unhired),
                "un-hired role must exist after replay: {:?}",
                pg.roles
            );
        }
        let n_grants: i64 = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row("SELECT COUNT(*) FROM sql_grants", [], |r| r.get(0))
                .expect("grant count")
        };
        assert_eq!(
            n_grants, 1,
            "sql_grants only when projects.id exists (B hired, unhired skipped)"
        );

        std::fs::remove_file(dir_a.join(".k2/db/dumps/x.dump.grants.json")).expect("drop sidecar");
        let ok2 = ops::restore(&ops, &secrets, &id_a, &path_a, dump_rel)
            .expect("same-box restore from catalog grants");
        assert_eq!(ok2["ok"], true, "{ok2}");

        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    fn insert_project_handle(name: &str, path: &str, handle: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, name, path, handle],
        )
        .expect("insert project handle");
        id
    }

    fn skin_session(username: &str, policy: k2_core::skin::RoomPolicy) -> k2_core::skin::SkinPass {
        let rooms: Vec<String> = policy.keys().cloned().collect();
        let mut caps = Vec::new();
        for c in [
            k2_core::skin::CAP_THREAD_READ,
            k2_core::skin::CAP_THREAD_POST,
            k2_core::skin::CAP_STORE_READ,
            k2_core::skin::CAP_STORE_WRITE,
        ] {
            if policy.values().any(|room| room.iter().any(|x| x == c))
                && !caps.iter().any(|x| x == c)
            {
                caps.push(c.to_string());
            }
        }
        k2_core::skin::SkinPass {
            id: uuid::Uuid::new_v4().to_string(),
            principal_id: Some(uuid::Uuid::new_v4().to_string()),
            username: username.to_string(),
            caps,
            rooms,
            session: true,
            room_policy: policy,
            app: "host".to_string(),
            room_paths: Default::default(),
            expires_at: None,
            chat: false,
        }
    }

    fn store_ws_params(
        workspace: &str,
        extra: &[(&str, &str)],
    ) -> std::collections::HashMap<String, String> {
        let mut p =
            std::collections::HashMap::from([("workspace".to_string(), workspace.to_string())]);
        for (k, v) in extra {
            p.insert(k.to_string(), v.to_string());
        }
        p
    }

    #[test]
    fn store_door_runs_as_database_login_not_bind_and_never_locks_a_principal() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-skin-store-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let handle = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let pid = insert_project_handle("sql-skin-store", &path, &handle);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::store_create(&ops, &secrets, &pid, "items").expect("coll");
        ops::bind_role(&ops, Some(&db_name), Some(&pid), "app_reader").expect("bind");
        // With a bind role, the old door sent `-c SET ROLE` plus the
        // statement on stdin; real psql never reads stdin then, so the put
        // silently wrote nothing. The fake now behaves like psql.
        ops::store_put(
            &ops,
            &secrets,
            &pid,
            "items",
            "a",
            &serde_json::json!({"n": 1}),
        )
        .expect("put with a bind role");

        for guest in [true, false] {
            let n = ops.recorded().len();
            let got = ops::store_get(&ops, &secrets, &pid, "items", "a", guest)
                .expect("store get");
            assert_eq!(got["doc"]["n"], 1, "guest={guest} {got}");
            let rec = ops.recorded()[n..].join("\n");
            assert!(
                rec.contains(&format!("-U {db_name}_agent")),
                "store door logs in as the database login: {rec}"
            );
            assert!(
                !rec.contains("SET ROLE"),
                "_k2_store is K2's table: no SET ROLE to the bind role: {rec}"
            );
            assert!(
                !rec.contains("k2_principal_lock") && !rec.contains("set_config("),
                "store door never locks or stamps a guest principal: {rec}"
            );
        }
        let q = ops::store_query(&ops, &secrets, &pid, "items", 10, true).expect("query");
        assert_eq!(q["docs"].as_array().map(|a| a.len()), Some(1), "{q}");

        let _ = std::fs::remove_dir_all(dir);
        let _ = path;
    }

    #[test]
    fn skin_store_get_gated_has_cap_in_room_and_platform_403() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let docs_dir =
            std::env::temp_dir().join(format!("k2-sql-skin-docs-{}", uuid::Uuid::new_v4()));
        let anna_dir =
            std::env::temp_dir().join(format!("k2-sql-skin-anna-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::create_dir_all(&anna_dir).unwrap();
        let docs_path = docs_dir.to_string_lossy().into_owned();
        let anna_path = anna_dir.to_string_lossy().into_owned();
        let docs_h = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let anna_h = format!("anna{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let docs_id = insert_project_handle("sql-skin-docs", &docs_path, &docs_h);
        let anna_id = insert_project_handle("sql-skin-anna", &anna_path, &anna_h);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        ops::create_database(fake, &secrets, &docs_id, 1, None, None).expect("create");
        ops::store_create(fake, &secrets, &docs_id, "items").expect("coll");
        ops::store_put(
            fake,
            &secrets,
            &docs_id,
            "items",
            "a",
            &serde_json::json!({"n": 1}),
        )
        .expect("seed");

        let mut policy = k2_core::skin::RoomPolicy::new();
        policy.insert(
            anna_id.clone(),
            vec![
                k2_core::skin::CAP_THREAD_READ.into(),
                k2_core::skin::CAP_THREAD_POST.into(),
            ],
        );
        policy.insert(
            docs_id.clone(),
            vec![
                k2_core::skin::CAP_THREAD_READ.into(),
                k2_core::skin::CAP_THREAD_POST.into(),
                k2_core::skin::CAP_STORE_READ.into(),
            ],
        );
        let pass = skin_session("bob", policy);

        routes::with_fake_ops(fake, || {
            let n = fake.recorded().len();
            let docs = routes::handle_store_get_gated(
                &store_ws_params(&docs_h, &[("name", "items"), ("id", "a")]),
                Some(pass.clone()),
            );
            assert_eq!(docs.status, "200 OK", "{}", docs.body);
            let rec = fake.recorded()[n..].join("\n");
            let pid = pass.principal_id.as_deref().expect("principal");
            assert!(
                !rec.contains("set_config(") && !rec.contains("k2_principal_lock"),
                "store door is K2's: no guest principal on the connection: {rec}"
            );
            assert!(!rec.contains(pid), "{rec}");

            let anna = routes::handle_store_get_gated(
                &store_ws_params(&anna_h, &[("name", "items"), ("id", "a")]),
                Some(pass.clone()),
            );
            assert_eq!(anna.status, "403 Forbidden", "{}", anna.body);
            assert!(
                anna.body.contains("missing capability store:read"),
                "thread-only store must be missing cap, not skin_room: {}",
                anna.body
            );
            assert!(!anna.body.contains("skin_room"), "{}", anna.body);

            let abs = routes::handle_store_get_gated(
                &store_ws_params(&docs_path, &[("name", "items"), ("id", "a")]),
                Some(pass.clone()),
            );
            assert_eq!(abs.status, "403 Forbidden", "{}", abs.body);
            assert!(abs.body.contains("skin_room"), "{}", abs.body);

            let missing = routes::handle_store_get_gated(
                &std::collections::HashMap::new(),
                Some(pass.clone()),
            );
            assert_eq!(missing.status, "400 Bad Request", "{}", missing.body);
            assert!(missing.body.contains("workspace"), "{}", missing.body);

            let platform = k2_core::skin::SkinPass {
                id: uuid::Uuid::new_v4().to_string(),
                principal_id: None,
                username: "vercel".into(),
                caps: vec![k2_core::skin::CAP_STORE_READ.into()],
                rooms: vec![docs_id.clone()],
                session: false,
                room_policy: k2_core::skin::RoomPolicy::new(),
                app: String::new(),
                room_paths: Default::default(),
                expires_at: None,
                chat: false,
            };
            let n = fake.recorded().len();
            let plat = routes::handle_store_get_gated(
                &store_ws_params(&docs_h, &[("name", "items"), ("id", "a")]),
                Some(platform),
            );
            assert_eq!(plat.status, "403 Forbidden", "{}", plat.body);
            assert!(
                plat.body.contains("platform tokens cannot use store"),
                "{}",
                plat.body
            );
            let rec_plat = fake.recorded()[n..].join("\n");
            assert!(
                !rec_plat.contains("set_config('k2.skin_principal'"),
                "platform store GET must not stamp GUC: {rec_plat}"
            );

            let owner = routes::handle_store_get_gated(
                &{
                    let mut p = std::collections::HashMap::new();
                    p.insert("project".into(), docs_path.clone());
                    p.insert("name".into(), "items".into());
                    p.insert("id".into(), "a".into());
                    p
                },
                None,
            );
            assert_eq!(
                owner.status, "200 OK",
                "owner path still works: {}",
                owner.body
            );
        });

        let _ = std::fs::remove_dir_all(docs_dir);
        let _ = std::fs::remove_dir_all(anna_dir);
        let _ = (docs_id, anna_id);
    }

    fn seed_dump_table(
        ops: &FakeSystemOps,
        db: &str,
        table: &str,
        id: &str,
        row: serde_json::Value,
    ) {
        let mut pg = ops.pg.lock().unwrap();
        pg.tables.insert((db.to_string(), table.to_string()));
        pg.dump_rows
            .entry((db.to_string(), table.to_string()))
            .or_default()
            .insert(id.to_string(), row);
    }

    #[test]
    fn dump_handlers_unsupported_off_linux() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-dump-unsup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-dump-unsup", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let mut params = std::collections::HashMap::new();
        params.insert("project".into(), path.clone());
        let r = routes::handle_dump_tables(&params);
        if !sql_supported() {
            assert_eq!(r.status, "409 Conflict", "{}", r.body);
            assert!(r.body.contains("unsupported"), "{}", r.body);
            assert!(
                r.body.contains(
                    "the SQL sidecar only works on Linux deployments; this daemon is not Linux"
                ),
                "{}",
                r.body
            );
        } else {
            assert!(!r.body.contains("this daemon is not Linux"), "{}", r.body);
        }
        let body = serde_json::json!({
            "project": path,
            "table": "example",
            "row": {"n": 1}
        });
        let r = routes::handle_dump_insert(body.to_string().as_bytes());
        if !sql_supported() {
            assert_eq!(r.status, "409 Conflict", "{}", r.body);
            assert!(r.body.contains("unsupported"), "{}", r.body);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dump_invalid_table_names_fail_loud() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-dump-ident-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-dump-ident", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        for bad in [
            "_k2_store",
            "pg_class",
            "information_schema",
            "1bad",
            "has-dash",
        ] {
            let err = ops::dump_get_row(&ops, &secrets, &pid, bad, "a", None).expect_err(bad);
            assert_eq!(err.status(), "400 Bad Request", "{bad} {}", err.hint());
            assert_eq!(err.hint(), "invalid table name", "{bad}");
        }
        let err = ops::dump_get_row(&ops, &secrets, &pid, "", "a", None).expect_err("empty");
        assert_eq!(err.hint(), "missing table");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn guest_rows_door_runs_like_db_query_and_reads_rows_not_the_lock() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-dump-guest-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let handle = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let pid = insert_project_handle("sql-dump-guest", &path, &handle);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        seed_dump_table(
            &ops,
            &db_name,
            "example",
            "a",
            serde_json::json!({"id": "a", "n": 1}),
        );
        ops::bind_role(&ops, Some(&db_name), Some(&pid), "app_reader").expect("bind");

        // Principal starts with digits: the old door printed it as the only
        // "row" (GET) and failed to parse it as JSON (POST).
        let dentist_a = format!("12345678{}", &uuid::Uuid::new_v4().to_string()[8..]);
        let dentist_b = uuid::Uuid::new_v4().to_string();
        let actor_a = crate::sql::actor::GuestActor::session(&dentist_a, "pass-a");
        let actor_b = crate::sql::actor::GuestActor::session(&dentist_b, "pass-b");

        let n = ops.recorded().len();
        let list = ops::dump_list_rows(&ops, &secrets, &pid, "example", 50, Some(&actor_a))
            .expect("guest list");
        assert_eq!(
            list["rows"],
            serde_json::json!([{"id": "a", "n": 1}]),
            "rows are the table rows, never the lock output: {list}"
        );
        let rec = ops.recorded()[n..].join("\n");
        let line = ops
            .recorded()[n..]
            .iter()
            .rev()
            .find(|l| l.contains("row_to_json"))
            .cloned()
            .expect("rows psql line");
        assert!(
            line.contains(&format!("-U {db_name}_migrator")),
            "guest rows connect as the migrator, like /cli/db/query: {line}"
        );
        assert!(line.contains(" -q "), "rows door drops command tags: {line}");
        let lock = line
            .find("INSERT INTO pg_temp.k2_principal_lock")
            .expect("lock row");
        let role = line.find("SET ROLE \"app_reader\"").expect("SET ROLE bind");
        let timeout = line.find("SET statement_timeout = '10s'").expect("timeout");
        let prep = line.find("PREPARE k2_guest_query AS").expect("PREPARE (parse only)");
        let stmt = line.find("row_to_json").expect("statement");
        let call = line.find("SELECT * FROM pg_temp.k2_guest()").expect("definer wrapper call");
        assert!(lock < prep && prep < stmt && stmt < role && role < timeout && timeout < call, "{line}");
        assert!(line[prep..role].contains("OWNER TO %I"), "the wrapper is given to the lane role before SET ROLE: {line}");
        assert!(line[lock..role].contains(&dentist_a), "{line}");
        let actor_lock = line
            .find("INSERT INTO pg_temp.k2_actor_lock")
            .expect("actor lock row on the rows door");
        assert!(lock < actor_lock && actor_lock < role, "actor locked before SET ROLE: {line}");
        assert!(
            line[actor_lock..role].contains(&format!("'guest', 'guest:{dentist_a}'")),
            "{line}"
        );
        assert!(line[actor_lock..role].contains("'pass-a'"), "{line}");
        assert!(!rec.contains(&dentist_b), "{rec}");
        assert!(!rec.replace("pg_catalog.set_config('search_path', 'pg_catalog, pg_temp', true)", "").contains("set_config("), "no GUC stamp (the wrapper only pins its own search_path): {rec}");

        let got = ops::dump_get_row(&ops, &secrets, &pid, "example", "a", Some(&actor_b))
            .expect("guest get");
        assert_eq!(got["row"]["n"], 1, "{got}");

        let n = ops.recorded().len();
        let ins = ops::dump_insert(
            &ops,
            &secrets,
            &pid,
            "example",
            &serde_json::json!({"id": "b", "n": 2}),
            Some(&actor_a),
        )
        .expect("guest insert parses the RETURNING row, not the lock");
        assert_eq!(ins["row"]["id"], "b", "{ins}");
        let rec_w = ops.recorded()[n..].join("\n");
        assert!(rec_w.contains("INSERT INTO pg_temp.k2_principal_lock"), "{rec_w}");
        assert!(rec_w.contains(&dentist_a), "{rec_w}");
        let upd = ops::dump_update(
            &ops,
            &secrets,
            &pid,
            "example",
            "b",
            &serde_json::json!({"n": 3}),
            Some(&actor_a),
        )
        .expect("guest update");
        assert_eq!(upd["row"]["id"], "b", "{upd}");

        let bad = ops::dump_list_rows(&ops, &secrets, &pid, "example", 5, Some(&crate::sql::actor::GuestActor::session("not-a-uuid", "p")))
            .expect_err("principal must be a uuid");
        assert_eq!(bad.code(), "usage", "{}", bad.hint());

        // Owner/agent: database login + bind SET ROLE, never a lock.
        let n = ops.recorded().len();
        let own = ops::dump_get_row(&ops, &secrets, &pid, "example", "a", None).expect("agent get");
        assert_eq!(own["row"]["n"], 1, "{own}");
        let rec_agent = ops.recorded()[n..].join("\n");
        assert!(rec_agent.contains(&format!("-U {db_name}_agent")), "{rec_agent}");
        assert!(rec_agent.contains("SET ROLE \"app_reader\""), "{rec_agent}");
        assert!(!rec_agent.contains("k2_principal_lock"), "{rec_agent}");
        assert!(!rec_agent.contains("k2_actor_lock"), "owner/agent lane has no actor: {rec_agent}");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rows_parser_takes_json_rows_and_fails_loud_on_anything_else() {
        let uuid = "12345678-1234-4234-8234-123456789abc";
        // What real psql prints for the guest run without -q.
        let shape = format!(
            "CREATE TABLE\nINSERT 0 1\nGRANT\nSET\nSET\n{}\nINSERT 0 1\n",
            r#"{"id":"b","n":2}"#
        );
        let rows = ops::dump_json_rows(&shape).expect("tags skipped");
        assert_eq!(rows, vec![serde_json::json!({"id": "b", "n": 2})]);
        assert!(ops::dump_json_rows("").expect("empty").is_empty());
        // The old bug: stdout was the lock/GUC result, not the statement.
        let err = ops::dump_json_rows(uuid).expect_err("a bare uuid is not a row");
        assert_eq!(err.code(), "engine");
        assert!(!err.hint().contains(uuid), "{}", err.hint());
        let err = ops::dump_json_rows(&format!("SET\n{uuid}")).expect_err("uuid after SET");
        assert_eq!(err.code(), "engine");
        for tag in ["SET", "CREATE TABLE", "INSERT 0 1", "UPDATE 3", "DELETE 0", "GRANT", "PREPARE"] {
            assert!(ops::is_psql_command_tag(tag), "{tag}");
        }
        for data in [uuid, "set", "jobs", "INSERT", "CREATE jobs"] {
            assert!(!ops::is_psql_command_tag(data), "{data}");
        }
    }

    #[test]
    fn skin_dump_gated_has_cap_in_room_and_platform_403() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let docs_dir =
            std::env::temp_dir().join(format!("k2-sql-dump-docs-{}", uuid::Uuid::new_v4()));
        let sales_dir =
            std::env::temp_dir().join(format!("k2-sql-dump-sales-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::create_dir_all(&sales_dir).unwrap();
        let docs_path = docs_dir.to_string_lossy().into_owned();
        let sales_path = sales_dir.to_string_lossy().into_owned();
        let docs_h = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let sales_h = format!("sales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let docs_id = insert_project_handle("sql-dump-docs", &docs_path, &docs_h);
        let sales_id = insert_project_handle("sql-dump-sales", &sales_path, &sales_h);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let created =
            ops::create_database(fake, &secrets, &docs_id, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        seed_dump_table(
            fake,
            &db_name,
            "example",
            "a",
            serde_json::json!({"id": "a", "n": 1}),
        );

        let mut policy = k2_core::skin::RoomPolicy::new();
        policy.insert(
            sales_id.clone(),
            vec![
                k2_core::skin::CAP_THREAD_READ.into(),
                k2_core::skin::CAP_THREAD_POST.into(),
            ],
        );
        policy.insert(
            docs_id.clone(),
            vec![
                k2_core::skin::CAP_THREAD_READ.into(),
                k2_core::skin::CAP_THREAD_POST.into(),
                k2_core::skin::CAP_STORE_READ.into(),
                k2_core::skin::CAP_STORE_WRITE.into(),
            ],
        );
        let pass = skin_session("bob", policy);

        routes::with_fake_ops(fake, || {
            let n = fake.recorded().len();
            let docs = routes::handle_dump_rows_gated(
                &store_ws_params(&docs_h, &[("table", "example"), ("id", "a")]),
                Some(pass.clone()),
            );
            assert_eq!(docs.status, "200 OK", "{}", docs.body);
            assert!(docs.body.contains("\"n\":1"), "{}", docs.body);
            let rec = fake.recorded()[n..].join("\n");
            let pid = pass.principal_id.as_deref().expect("principal");
            assert!(
                rec.contains("INSERT INTO pg_temp.k2_principal_lock") && rec.contains(pid),
                "session gated dump GET locks this principal: {rec}"
            );
            assert!(!rec.replace("pg_catalog.set_config('search_path', 'pg_catalog, pg_temp', true)", "").contains("set_config("), "{rec}");

            let sales = routes::handle_dump_rows_gated(
                &store_ws_params(&sales_h, &[("table", "example"), ("id", "a")]),
                Some(pass.clone()),
            );
            assert_eq!(sales.status, "403 Forbidden", "{}", sales.body);
            assert!(
                sales.body.contains("missing capability store:read"),
                "thread-only dump must be missing cap, not skin_room: {}",
                sales.body
            );
            assert!(!sales.body.contains("skin_room"), "{}", sales.body);

            let missing_table =
                routes::handle_dump_rows_gated(&store_ws_params(&docs_h, &[]), Some(pass.clone()));
            assert_eq!(
                missing_table.status, "400 Bad Request",
                "{}",
                missing_table.body
            );
            assert!(
                missing_table.body.contains("missing table"),
                "{}",
                missing_table.body
            );

            let empty_id = routes::handle_dump_rows_gated(
                &store_ws_params(&docs_h, &[("table", "example"), ("id", "")]),
                Some(pass.clone()),
            );
            assert_eq!(empty_id.status, "400 Bad Request", "{}", empty_id.body);
            assert!(empty_id.body.contains("missing id"), "{}", empty_id.body);

            let no_ws = routes::handle_dump_tables_gated(
                &std::collections::HashMap::new(),
                Some(pass.clone()),
            );
            assert_eq!(no_ws.status, "400 Bad Request", "{}", no_ws.body);
            assert!(no_ws.body.contains("workspace"), "{}", no_ws.body);

            let ins = routes::handle_dump_insert_gated(
                serde_json::json!({
                    "workspace": docs_h,
                    "table": "example",
                    "row": {"id": "b", "n": true}
                })
                .to_string()
                .as_bytes(),
                Some(pass.clone()),
            );
            assert_eq!(ins.status, "200 OK", "{}", ins.body);

            let no_ws_post = routes::handle_dump_insert_gated(
                serde_json::json!({"table": "example", "row": {"n": 1}})
                    .to_string()
                    .as_bytes(),
                Some(pass.clone()),
            );
            assert_eq!(no_ws_post.status, "400 Bad Request", "{}", no_ws_post.body);
            assert!(
                no_ws_post.body.contains("missing workspace"),
                "{}",
                no_ws_post.body
            );

            let platform = k2_core::skin::SkinPass {
                id: uuid::Uuid::new_v4().to_string(),
                principal_id: None,
                username: "vercel".into(),
                caps: vec![
                    k2_core::skin::CAP_STORE_READ.into(),
                    k2_core::skin::CAP_STORE_WRITE.into(),
                ],
                rooms: vec![docs_id.clone()],
                session: false,
                room_policy: k2_core::skin::RoomPolicy::new(),
                app: String::new(),
                room_paths: Default::default(),
                expires_at: None,
                chat: false,
            };
            let n = fake.recorded().len();
            let plat =
                routes::handle_dump_tables_gated(&store_ws_params(&docs_h, &[]), Some(platform));
            assert_eq!(plat.status, "403 Forbidden", "{}", plat.body);
            assert!(
                plat.body.contains("platform tokens cannot use store"),
                "{}",
                plat.body
            );
            let rec_plat = fake.recorded()[n..].join("\n");
            assert!(
                !rec_plat.contains("set_config('k2.skin_principal'"),
                "platform dump GET must not stamp GUC: {rec_plat}"
            );
        });

        let _ = std::fs::remove_dir_all(docs_dir);
        let _ = std::fs::remove_dir_all(sales_dir);
        let _ = (docs_id, sales_id);
    }

    #[test]
    fn dump_missing_id_column_is_400() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-dump-noid-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-dump-noid", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        {
            let mut pg = ops.pg.lock().unwrap();
            pg.tables.insert((db_name.clone(), "notes".into()));
            pg.missing_id.insert((db_name.clone(), "notes".into()));
        }
        let err = ops::dump_get_row(&ops, &secrets, &pid, "notes", "a", None)
            .expect_err("missing id column");
        assert_eq!(err.status(), "400 Bad Request", "{}", err.hint());
        assert_eq!(err.hint(), "missing id column");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_app_schema_grants_agent_insert_no_ws_agent_in_file() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-p7-app-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        let file = "CREATE SCHEMA app; CREATE TABLE app.t (id serial primary key);\n";
        assert!(
            !file.contains("ws_") && !file.contains("_agent"),
            "migration file must not hard-code ws_*_agent: {file}"
        );
        std::fs::write(mig.join("0001_app.sql"), file.as_bytes()).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-p7-app", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::migrate(&ops, &secrets, &pid, &path, None).expect("migrate");
        let psql = ops.pg.lock().expect("pg").psql_sql.join("\n");
        assert!(
            psql.contains("CREATE SCHEMA app") && psql.contains("CREATE TABLE app.t"),
            "file must be executed as-is: {psql}"
        );
        assert!(
            !file.contains(&format!("{db_name}_agent")),
            "file must not name the agent"
        );
        let sync = ops::privilege_sync_sql(&db_name, &[]);
        assert!(sync.contains("pg_namespace"), "{sync}");
        assert!(
            psql.contains("$k2priv$") || psql.contains("GRANT USAGE ON SCHEMA"),
            "P7 privilege sync must run after the file: {psql}"
        );
        let insert = ops
            .run_cmd(
                crate::sql::sysops::PSQL_PATH,
                &[
                    "-h",
                    "127.0.0.1",
                    "-U",
                    &format!("{db_name}_agent"),
                    "-d",
                    &db_name,
                ],
                &[("PGPASSWORD", "x")],
                Some(b"INSERT INTO app.t DEFAULT VALUES;"),
            )
            .expect("agent INSERT");
        let _ = insert;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_reapplies_write_and_read_sql_grants() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-p7-a-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-p7-b-{}", uuid::Uuid::new_v4()));
        let dir_c = std::env::temp_dir().join(format!("k2-sql-p7-c-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir_a.join(".k2/db/migrations")).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&dir_c).unwrap();
        std::fs::write(
            dir_a.join(".k2/db/migrations/0001_app.sql"),
            b"CREATE SCHEMA app; CREATE TABLE app.t (id serial primary key);\n",
        )
        .unwrap();
        let id_a = insert_project("sql-p7-ga", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-p7-gb", &dir_b.to_string_lossy());
        let id_c = insert_project("sql-p7-gc", &dir_c.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("write");
        ops::grant_access(&ops, &secrets, None, &db_name, &id_c, "read", false, &[]).expect("read");
        ops::migrate(&ops, &secrets, &id_a, &dir_a.to_string_lossy(), None).expect("migrate");
        let write_role = ops::default_agent_role(&id_b);
        let read_role = ops::default_agent_role(&id_c);
        let sync = ops::privilege_sync_sql(
            &db_name,
            &[
                ops::SyncGrant {
                    role: write_role.clone(),
                    level: "write".into(),
                    relations: vec![],
                },
                ops::SyncGrant {
                    role: read_role.clone(),
                    level: "read".into(),
                    relations: vec![],
                },
            ],
        );
        assert!(sync.contains(&write_role), "{sync}");
        assert!(sync.contains(&read_role), "{sync}");
        assert!(
            sync.contains("GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES"),
            "{sync}"
        );
        assert!(sync.contains("GRANT SELECT ON ALL TABLES"), "{sync}");
        let psql = ops.pg.lock().expect("pg").psql_sql.join("\n");
        assert!(psql.contains(&write_role), "write grant reapplied: {psql}");
        assert!(psql.contains(&read_role), "read grant reapplied: {psql}");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
        let _ = std::fs::remove_dir_all(dir_c);
    }

    #[test]
    fn migrate_comments_only_force_applies_executable_usage() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-force-cmt-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::write(
            mig.join("0001_init.sql"),
            b"-- Do not ALTER TABLE t FORCE ROW LEVEL SECURITY;\nCREATE TABLE t (id int);\n",
        )
        .unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-force-cmt", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let ok = ops::migrate(&ops, &secrets, &pid, &path, None).expect("comments-only FORCE");
        assert_eq!(ok["noop"], false, "{ok}");
        std::fs::write(
            mig.join("0002_force.sql"),
            b"ALTER TABLE t FORCE ROW LEVEL SECURITY;\n",
        )
        .unwrap();
        let err = ops::migrate(&ops, &secrets, &pid, &path, None).expect_err("executable FORCE");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        assert!(err.hint().contains("FORCE RLS"), "{}", err.hint());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrate_refuses_create_role_comment_mention_applies() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-cr-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::write(
            mig.join("0001_init.sql"),
            b"-- do not CREATE ROLE app_x in migrations\nCREATE TABLE t (id int);\n",
        )
        .unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-cr", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        ops::migrate(&ops, &secrets, &pid, &path, None).expect("comment CREATE ROLE");
        std::fs::write(mig.join("0002_role.sql"), b"CREATE ROLE app_x;\n").unwrap();
        let err = ops::migrate(&ops, &secrets, &pid, &path, None).expect_err("CREATE ROLE");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        assert!(err.hint().contains("cluster-wide"), "{}", err.hint());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drop_then_create_list_one_active_no_dropped_tombstone() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-list-drop-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-list-drop", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let name = created["name"].as_str().expect("name").to_string();
        ops::drop_database(&ops, &pid).expect("drop");
        let cat_mid = ops::catalog_json(None);
        let dbs_mid = cat_mid["databases"].as_array().expect("databases");
        assert!(
            dbs_mid.iter().all(|d| d["status"] != "dropped"),
            "list must omit dropped: {cat_mid}"
        );
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("recreate");
        let cat = ops::catalog_json(Some(&pid));
        let dbs = cat["databases"].as_array().expect("databases");
        let named: Vec<_> = dbs.iter().filter(|d| d["name"] == name).collect();
        assert_eq!(named.len(), 1, "{cat}");
        assert_eq!(named[0]["status"], "active", "{cat}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn create_helper_sql_includes_sequence_default_privileges() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-p8-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = insert_project("sql-p8", &dir.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let v = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let s = v.to_string();
        assert!(!s.contains("migratorDsn"), "{s}");
        assert!(!s.contains("_migrator:"), "{s}");
        assert_eq!(v["role"], "agent", "{v}");
        let helper = ops
            .pg
            .lock()
            .expect("pg")
            .helper_sql
            .join("\n")
            .to_ascii_uppercase();
        assert!(
            helper.contains("GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA PUBLIC"),
            "{helper}"
        );
        assert!(
            helper.contains("ALTER DEFAULT PRIVILEGES FOR ROLE")
                && helper.contains("GRANT USAGE, SELECT, UPDATE ON SEQUENCES"),
            "{helper}"
        );
        for stmt in helper.split(';') {
            let grant_on_sequences = stmt.contains("GRANT") && stmt.contains("ON ALL SEQUENCES");
            assert!(
                !grant_on_sequences || (!stmt.contains("INSERT") && !stmt.contains("DELETE")),
                "sequence GRANT must not include INSERT/DELETE: {stmt}"
            );
        }
        assert!(helper.contains("K2.SET_PRINCIPAL"), "{helper}");
        assert!(helper.contains("K2.PRINCIPAL_HYGIENE"), "{helper}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn create_test_skips_cap_returns_both_dsns() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-testcap-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-testcap", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let live = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("live");
        assert_eq!(live["cap"]["used"], 1, "{live}");
        assert_eq!(live["role"], "agent", "{live}");
        assert!(live.get("migratorDsn").is_none(), "{live}");
        let test = ops::create_test_database(&ops, &secrets, &pid, 1, None).expect("test");
        assert_eq!(test["cap"]["used"], 1, "cap.used stays live-only: {test}");
        assert_eq!(test["test"], true, "{test}");
        assert!(test.get("role").is_none(), "test create omits role: {test}");
        let agent = test["dsn"].as_str().expect("dsn");
        let mig = test["migratorDsn"].as_str().expect("migratorDsn");
        assert!(agent.contains("_agent"), "{agent}");
        assert!(mig.contains("_migrator"), "{mig}");
        assert_ne!(agent, mig, "{test}");
        let live_name = live["name"].as_str().expect("live name");
        let test_name = test["name"].as_str().expect("test name");
        assert_ne!(live_name, test_name, "live and test names must differ");
        assert!(test_name.ends_with("_test"), "{test_name}");
        let live_dsn = ops::dsn_for_project(&ops, &secrets, &pid, 1).expect("unflagged dsn");
        assert!(
            live_dsn["dsn"].as_str().expect("dsn").contains(live_name),
            "unflagged dsn is live: {live_dsn}"
        );
        assert_eq!(live_dsn["role"], "agent", "{live_dsn}");
        assert!(live_dsn.get("migratorDsn").is_none(), "{live_dsn}");
        let err =
            ops::create_test_database(&ops, &secrets, &pid, 1, None).expect_err("second test");
        assert_eq!(err.status(), "409 Conflict", "{}", err.hint());
        let cat = ops::catalog_json(Some(&pid));
        let dbs = cat["databases"].as_array().expect("databases");
        assert_eq!(dbs.len(), 2, "{cat}");
        let test_row = dbs.iter().find(|d| d["test"] == true).expect("test listed");
        assert_eq!(test_row["status"], "test", "{test_row}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drop_test_missing_404_then_recreate_ok_does_not_touch_live() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-testdrop-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = insert_project("sql-testdrop", &dir.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let live = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("live");
        let live_name = live["name"].as_str().expect("name").to_string();
        let err = ops::drop_test_database(&ops, &pid).expect_err("no test");
        assert_eq!(err.status(), "404 Not Found", "{}", err.hint());
        let still = ops::dsn_for_project(&ops, &secrets, &pid, 1).expect("live still");
        assert!(
            still["dsn"].as_str().expect("dsn").contains(&live_name),
            "missing test drop must not touch live: {still}"
        );
        let test = ops::create_test_database(&ops, &secrets, &pid, 1, None).expect("test");
        let test_name = test["name"].as_str().expect("test name").to_string();
        ops::drop_test_database(&ops, &pid).expect("drop test");
        let again = ops::create_test_database(&ops, &secrets, &pid, 1, None).expect("recreate");
        assert_eq!(again["name"], test_name, "{again}");
        let live2 = ops::dsn_for_project(&ops, &secrets, &pid, 1).expect("live after");
        assert!(
            live2["dsn"].as_str().expect("dsn").contains(&live_name),
            "drop --test must not drop live: {live2}"
        );
        let helper = ops.pg.lock().expect("pg").helper_sql.join("\n");
        assert!(
            !helper.to_ascii_uppercase().contains("DROP ROLE"),
            "no DROP ROLE this cut: {helper}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dsn_test_actor_migrator_and_name_with_test_is_400() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-dsnact-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let pid = insert_project("sql-dsnact", &path);
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("live");
        ops::create_test_database(&ops, &secrets, &pid, 1, None).expect("test");
        let agent =
            ops::dsn_for_project_opts(&ops, &secrets, &pid, 1, true, false).expect("test agent");
        assert_eq!(agent["role"], "agent", "{agent}");
        assert!(
            agent["dsn"].as_str().expect("dsn").contains("_agent"),
            "{agent}"
        );
        let mig = ops::dsn_for_project_opts(&ops, &secrets, &pid, 1, true, true).expect("migrator");
        assert_eq!(mig["role"], "migrator", "{mig}");
        assert!(
            mig["dsn"].as_str().expect("dsn").contains("_migrator"),
            "{mig}"
        );
        let err = ops::dsn_for_project_opts(&ops, &secrets, &pid, 1, false, true)
            .expect_err("live migrator");
        assert_eq!(err.code(), "usage", "{}", err.hint());
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        routes::with_fake_ops(fake, || {
            let create = routes::handle_create(
                serde_json::json!({ "project": path, "test": true, "name": "custom" })
                    .to_string()
                    .as_bytes(),
            );
            assert_eq!(create.status, "400 Bad Request", "{}", create.body);
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn grant_path_test_dsn_is_403_guest_create_stays_404_shape() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-gt-a-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-gt-b-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let path_b = dir_b.to_string_lossy().into_owned();
        let id_a = insert_project("sql-gt-a", &path_a);
        let id_b = insert_project("sql-gt-b", &path_b);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let created = ops::create_database(fake, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::grant_access(fake, &secrets, None, &db_name, &id_b, "write", false, &[]).expect("grant");
        let principal = HookPrincipal {
            workspace_uuid: id_b.clone(),
            agent_address: "b".into(),
        };
        with_request_principal(Some(principal), || {
            routes::with_fake_ops(fake, || {
                let mut params = std::collections::HashMap::new();
                params.insert("project".into(), path_b.clone());
                params.insert("test".into(), "1".into());
                let dsn = routes::handle_dsn(&params);
                assert_eq!(dsn.status, "403 Forbidden", "{}", dsn.body);
                let create = routes::handle_create(
                    serde_json::json!({ "project": path_b, "test": true })
                        .to_string()
                        .as_bytes(),
                );
                assert_eq!(create.status, "403 Forbidden", "{}", create.body);
                assert!(
                    !create.body.contains("migratorDsn"),
                    "grant-path must not receive migratorDsn: {}",
                    create.body
                );
            });
        });
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
        let _ = path_a;
        let _ = id_a;
    }

    #[test]
    fn helpers_exist_after_create_set_principal_uuid_and_hygiene() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-hygiene-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = insert_project("sql-hygiene", &dir.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let helper = ops.pg.lock().expect("pg").helper_sql.join("\n");
        assert!(helper.contains("k2.set_principal"), "{helper}");
        assert!(helper.contains("k2.clear_principal"), "{helper}");
        assert!(helper.contains("k2.principal_hygiene"), "{helper}");
        assert!(helper.contains("k2.skin_uid"), "{helper}");
        assert!(
            helper.contains("ALTER SCHEMA k2 OWNER TO"),
            "create must hand schema k2 to migrator: {helper}"
        );
        assert!(
            helper.contains("set_config('k2.skin_principal', COALESCE(p::text, ''), true)"),
            "{helper}"
        );
        let uid = uuid::Uuid::new_v4().to_string();
        let bad = ops
            .run_cmd(
                crate::sql::sysops::PSQL_PATH,
                &["-d", &db_name],
                &[],
                Some(format!("SELECT k2.set_principal('not-a-uuid');").as_bytes()),
            )
            .expect_err("non-uuid");
        assert!(bad.contains("uuid"), "{bad}");
        ops.run_cmd(
            crate::sql::sysops::PSQL_PATH,
            &["-d", &db_name],
            &[],
            Some(format!("BEGIN; SELECT k2.set_principal('{uid}'); COMMIT;").as_bytes()),
        )
        .expect("T1 LOCAL");
        let after = ops
            .run_cmd(
                crate::sql::sysops::PSQL_PATH,
                &["-d", &db_name],
                &[],
                Some(b"SELECT k2.skin_uid(); SELECT k2.principal_hygiene();"),
            )
            .expect("T2");
        let after_s = String::from_utf8_lossy(&after);
        assert!(
            after_s.contains('t') || after_s.trim().is_empty() || after_s.contains("t"),
            "after COMMIT hygiene true / skin_uid empty: {after_s:?}"
        );
        ops.run_cmd(
            crate::sql::sysops::PSQL_PATH,
            &["-d", &db_name],
            &[],
            Some(format!("SELECT set_config('k2.skin_principal', '{uid}', false);").as_bytes()),
        )
        .expect("session set");
        let dirty = ops
            .run_cmd(
                crate::sql::sysops::PSQL_PATH,
                &["-d", &db_name],
                &[],
                Some(b"SELECT k2.principal_hygiene();"),
            )
            .expect("hygiene dirty");
        assert_eq!(String::from_utf8_lossy(&dirty).trim(), "f", "{dirty:?}");
        let cleared = ops
            .run_cmd(
                crate::sql::sysops::PSQL_PATH,
                &["-d", &db_name],
                &[],
                Some(b"SELECT k2.clear_principal(); SELECT k2.principal_hygiene();"),
            )
            .expect("clear");
        assert_eq!(String::from_utf8_lossy(&cleared).trim(), "t", "{cleared:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn connect_member_shaped_token_ok_must_not_see_migrator_dsn_helper() {
        assert!(crate::sql_routes::body_requests_test(
            br#"{"project":"x","test":true}"#
        ));
        assert!(!crate::sql_routes::body_requests_test(
            br#"{"project":"x"}"#
        ));
        let mut p = std::collections::HashMap::new();
        p.insert("test".into(), "1".into());
        assert!(crate::sql_routes::query_requests_test_or_migrator(&p));
        p.clear();
        p.insert("actor".into(), "migrator".into());
        assert!(crate::sql_routes::query_requests_test_or_migrator(&p));
        p.clear();
        assert!(!crate::sql_routes::query_requests_test_or_migrator(&p));
        let r = crate::sql_routes::test_db_forbidden_response();
        assert_eq!(r.status, "403 Forbidden");
        assert!(r.body.contains("migrator DSN"), "{}", r.body);
        assert!(!r.body.contains("migratorDsn"), "{}", r.body);
    }

    mod real_pg;
    mod real_pg_lock;
    mod real_pg_majors;
    mod real_pg_named;
    mod real_pg_query_errors;
    mod real_pg_guest_principal;
    mod real_pg_server_role;

    fn query_json(workspace: &str, sql: &str, params: Option<serde_json::Value>) -> Vec<u8> {
        let mut v = serde_json::json!({ "workspace": workspace, "sql": sql });
        if let Some(p) = params { v["params"] = p; }
        v.to_string().into_bytes()
    }

    fn guest_cmd_line(recorded: &[String]) -> String {
        recorded
            .iter()
            .find(|l| l.contains("k2_principal_lock"))
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn create_database_grants_agent_to_migrator_and_owns_skin_uid() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-q-own-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid = insert_project("sql-q-own", &dir.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let agent = format!("{db_name}_agent");
        let migrator = format!("{db_name}_migrator");
        let helper = ops.pg.lock().expect("pg").helper_sql.join("\n");
        assert!(
            helper.contains(&format!("GRANT \"{agent}\" TO \"{migrator}\";")),
            "create must GRANT agent TO migrator: {helper}"
        );
        assert!(
            !helper.contains(&format!("GRANT \"{migrator}\" TO \"{agent}\"")),
            "must not grant the migrator to the agent: {helper}"
        );
        assert!(
            helper.contains(&format!(
                "ALTER FUNCTION k2.skin_uid() OWNER TO \"{migrator}\";"
            )),
            "skin_uid owner must be the migrator: {helper}"
        );
        let actor_fn = helper
            .find("CREATE OR REPLACE FUNCTION k2.actor_info()")
            .expect("actor helpers installed at create");
        let actor_owner = helper
            .find(&format!("ALTER FUNCTION k2.actor_info() OWNER TO \"{migrator}\";"))
            .expect("actor_info owner must be the migrator");
        assert!(actor_fn < actor_owner, "owner fixed after the CREATE: {helper}");
        assert!(helper.contains("CREATE OR REPLACE FUNCTION k2.actor_kind()"), "{helper}");
        assert!(helper.contains("CREATE OR REPLACE FUNCTION k2.actor()"), "{helper}");
        assert!(helper.contains("pg_temp.k2_principal_lock"), "{helper}");
        assert!(helper.contains("SECURITY DEFINER"), "{helper}");
        assert!(helper.contains("undefined_table"), "{helper}");
        assert!(
            helper.contains("setting := nullif(current_setting('k2.skin_principal', true), '');"),
            "{helper}"
        );
        assert!(!helper.contains("k2.lock_principal"), "{helper}");
        // set_principal / clear_principal: the database's own login only,
        // granted after PUBLIC's EXECUTE is taken away.
        let revoke = helper
            .find("REVOKE EXECUTE ON FUNCTION k2.set_principal(uuid) FROM PUBLIC;")
            .expect("PUBLIC loses set_principal at create");
        let grant = helper
            .find(&k2_root_proto::k2_db::server_role_grant_sql(&agent))
            .expect("the server login gets set_principal and clear_principal at create");
        assert!(revoke < grant, "{helper}");
        assert!(!helper.contains("k2.set_principal(uuid) TO PUBLIC"), "{helper}");
        assert!(!helper.contains(&format!("rolname = '{migrator}') THEN")), "{helper}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn grant_access_records_migrator_membership_and_revoke_removes_it() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-q-ga-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-q-gb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let id_a = insert_project("sql-q-ga", &dir_a.to_string_lossy());
        let id_b = insert_project("sql-q-gb", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let migrator = format!("{db_name}_migrator");
        let role = ops::default_agent_role(&id_b);
        let n = ops.pg.lock().expect("pg").helper_sql.len();
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "read", false, &[]).expect("grant");
        let granted = ops.pg.lock().expect("pg").helper_sql[n..].join("\n");
        assert!(
            granted.contains(&format!("GRANT \"{role}\" TO \"{migrator}\";")),
            "cross-workspace grant must membership-GRANT the grantee role: {granted}"
        );
        let n2 = ops.pg.lock().expect("pg").helper_sql.len();
        ops::revoke_access(&ops, None, &db_name, &id_b).expect("revoke");
        let revoked = ops.pg.lock().expect("pg").helper_sql[n2..].join("\n");
        assert!(
            revoked.contains(&format!("REVOKE \"{role}\" FROM \"{migrator}\";")),
            "revoke must drop migrator membership: {revoked}"
        );
        assert!(
            !revoked.contains(&format!("GRANT \"{migrator}\" TO \"{role}\"")),
            "revoke must not grant the migrator to the role: {revoked}"
        );
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    /// Every superuser psql K2 sends into a workspace database (create,
    /// migrate + seal, status, store, the boot seal pass, grant, revoke)
    /// starts with the session pin. Only `-d postgres` runs may skip it.
    /// (Ported from the search_path hotfix 215f8419f as a positive
    /// control for the central `su_psql` pin.)
    #[test]
    fn superuser_psql_into_a_workspace_database_always_starts_pinned() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-pin-a-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-pin-b-{}", uuid::Uuid::new_v4()));
        let mig = dir_a.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::write(mig.join("0001_init.sql"), b"CREATE TABLE t (id int);\n").unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let id_a = insert_project("sql-pin-a", &path_a);
        let id_b = insert_project("sql-pin-b", &dir_b.to_string_lossy());
        let ops = FakeSystemOps::baked();
        let secrets = MemSecretStore::default();
        let created = ops::create_database(&ops, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::migrate(&ops, &secrets, &id_a, &path_a, None).expect("migrate");
        ops::database_status(&ops, &secrets, &id_a).expect("status");
        ops::store_create(&ops, &secrets, &id_a, "items").expect("store create");
        ops::store_put(&ops, &secrets, &id_a, "items", "a", &serde_json::json!({"v": 1}))
            .expect("store put");
        let sealed = ops::seal_existing_databases(&ops);
        assert!(
            sealed.iter().any(|l| l == &format!("{db_name}: sealed")),
            "boot seal pass: {sealed:?}"
        );
        ops::grant_access(&ops, &secrets, None, &db_name, &id_b, "read", false, &[]).expect("grant");
        ops::revoke_access(&ops, None, &db_name, &id_b).expect("revoke");

        let calls = ops.pg.lock().expect("pg").helper_psql.clone();
        let tenant: Vec<&(String, String)> = calls.iter().filter(|(db, _)| db != "postgres").collect();
        assert!(!tenant.is_empty(), "no superuser psql into {db_name} at all: {calls:?}");
        for (db, sql) in &tenant {
            assert_eq!(db, &db_name, "superuser psql into an unexpected database: {sql}");
            assert!(
                sql.starts_with(ops::PIN_SEARCH_PATH),
                "superuser psql into {db} is not pinned first:\n{sql}"
            );
        }
        for (what, needle) in [
            ("guest seal", "$k2seal$"),
            ("revoke", "$k2revoke$"),
            ("k2 helpers", "CREATE OR REPLACE FUNCTION k2.skin_uid()"),
            ("helper owner", "ALTER FUNCTION k2.skin_uid() OWNER TO"),
            ("agent table grant", "ON TABLE public._k2_store TO"),
        ] {
            assert!(
                tenant.iter().any(|(_, sql)| sql.contains(needle)),
                "{what} never ran into {db_name}; calls={tenant:?}"
            );
        }
        // The pin itself, exactly: role back to the session user, a path
        // with no tenant schema on it, standard strings whatever the database says.
        assert_eq!(ops::PIN_SEARCH_PATH, "SET ROLE NONE;\nSET search_path = pg_catalog, pg_temp;\nSET standard_conforming_strings = on;\nSET client_encoding = 'UTF8';\n");
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn guest_query_records_lock_before_set_role_and_binds_params() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-q-run-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let handle = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let pid = insert_project_handle("sql-q-run", &path, &handle);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let created = ops::create_database(fake, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        let mut policy = k2_core::skin::RoomPolicy::new();
        policy.insert(
            pid.clone(),
            vec![
                k2_core::skin::CAP_STORE_READ.into(),
                k2_core::skin::CAP_STORE_WRITE.into(),
            ],
        );
        let pass = skin_session("bob", policy);
        let principal = pass.principal_id.clone().expect("principal");

        routes::with_fake_ops(fake, || {
            let n = fake.recorded().len();
            let got = routes::handle_db_query(
                &query_json(&handle, "SELECT $1::text", Some(serde_json::json!(["alice"]))),
                Some(pass.clone()),
            );
            assert_eq!(got.status, "200 OK", "{}", got.body);
            assert!(!got.body.contains("postgres://"), "{}", got.body);
            assert!(!got.body.contains("\"dsn\""), "{}", got.body);
            let v: serde_json::Value = serde_json::from_str(&got.body).expect("json");
            assert!(v.get("columns").is_some(), "{v}");
            assert_eq!(v["rows"].as_array().map(|a| a.len()), Some(0));
            assert_eq!(v["rowCount"], 0);
            let recs = fake.recorded();
            let rec = recs[n..].join("\n");
            let line = guest_cmd_line(&recs[n..]);
            assert!(
                line.contains("-h 127.0.0.1"),
                "guest psql is loopback: {line}"
            );
            assert!(
                line.contains(&format!("-U {db_name}_migrator")),
                "connect as migrator: {line}"
            );
            assert!(
                !line.contains(&format!("-U {db_name}_agent")),
                "must not connect as the agent: {line}"
            );
            let lock = line
                .find("INSERT INTO pg_temp.k2_principal_lock")
                .expect("lock insert");
            let role = line.find("SET ROLE").expect("SET ROLE");
            let timeout = line
                .find("SET statement_timeout = '10s'")
                .expect("statement_timeout");
            let user = line.find("SELECT $1::text").expect("user sql");
            let exec = line.find("SELECT * FROM pg_temp.k2_guest()").expect("definer wrapper call");
            let values = line.find("ARRAY['''alice''']::pg_catalog.text[]").expect("values in the wrapper's USING list");
            assert!(
                lock < user && user < values && values < role && role < timeout && timeout < exec,
                "lock, user sql (PREPARE, parse only), the wrapper with its values, SET ROLE, timeout, then the wrapper call: {line}"
            );
            assert!(
                line[lock..role].contains(&principal),
                "lock row is the session principal: {line}"
            );
            assert!(
                line.contains("GRANT SELECT ON TABLE pg_temp.k2_principal_lock"),
                "{line}"
            );
            assert!(!line.contains("GRANT UPDATE"), "{line}");
            assert!(!line.contains("GRANT INSERT"), "{line}");
            assert!(
                !rec.contains("set_config('k2.skin_principal'"),
                "guest query must not stamp the GUC: {rec}"
            );
            assert!(line.contains("PREPARE k2_guest_query AS"), "{line}");
            assert!(
                !line.contains("SELECT $1::text LIMIT"),
                "LIMIT stays outside the user text: {line}"
            );
            assert!(line.contains("LIMIT 5001"), "{line}");
            assert_eq!(line.matches("alice").count(), 1, "value is only in the wrapper's USING list: {line}");
            assert!(!line[..values].contains("alice"), "user SQL must keep $1: {line}");

            fake.pg
                .lock()
                .expect("pg")
                .tables
                .insert((db_name.clone(), "notes".into()));
            let n = fake.recorded().len();
            let write = routes::handle_db_query(
                &query_json(
                    &handle,
                    "INSERT INTO notes (id) VALUES (1)",
                    Some(serde_json::json!([])),
                ),
                Some(pass.clone()),
            );
            assert_eq!(write.status, "200 OK", "{}", write.body);
            let wv: serde_json::Value = serde_json::from_str(&write.body).expect("json");
            assert_eq!(wv["rows"].as_array().map(|a| a.len()), Some(0));
            // Last tag is the user statement's, not the lock's INSERT 0 1.
            assert_eq!(wv["rowCount"], 1, "{wv}");
            let wrecs = fake.recorded();
            let wrec = wrecs[n..].join("\n");
            let wline = guest_cmd_line(&wrecs[n..]);
            let wtimeout = wline
                .find("SET statement_timeout = '10s'")
                .expect("timeout");
            assert!(wline.contains("INSERT INTO notes (id) VALUES (1)"), "{wline}");
            let wcall = wline.find("SELECT * FROM pg_temp.k2_guest()").expect("definer wrapper call");
            assert!(wtimeout < wcall, "timeout before the write: {wline}");
            assert!(
                !wline.contains("to_json(k2_guest_src)"),
                "non-RETURNING write is not wrapped: {wline}"
            );
            assert!(
                !wrec.contains("set_config('k2.skin_principal'"),
                "{wrec}"
            );
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn guest_query_actor_comes_from_the_pass_and_ignores_the_body() {
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-q-actor-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let handle = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let pid = insert_project_handle("sql-q-actor", &path, &handle);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        ops::create_database(fake, &secrets, &pid, 1, None, None).expect("create");
        let mut policy = k2_core::skin::RoomPolicy::new();
        policy.insert(
            pid.clone(),
            vec![
                k2_core::skin::CAP_STORE_READ.into(),
                k2_core::skin::CAP_STORE_WRITE.into(),
            ],
        );
        let pass = skin_session("carol", policy.clone());
        let principal = pass.principal_id.clone().expect("principal");
        let forged_uid = uuid::Uuid::new_v4().to_string();

        routes::with_fake_ops(fake, || {
            let n = fake.recorded().len();
            let body = serde_json::json!({
                "workspace": handle,
                "sql": "SELECT k2.actor_kind() AS kind",
                "params": [],
                "actor": "agent:sales",
                "actorKind": "agent",
                "actor_kind": "agent",
                "kind": "app",
                "principal": forged_uid,
                "principalId": forged_uid,
                "pass": "forged-pass",
                "onBehalfOf": "user:root",
            })
            .to_string();
            let got = routes::handle_db_query(body.as_bytes(), Some(pass.clone()));
            assert_eq!(got.status, "200 OK", "{}", got.body);
            let recs = fake.recorded();
            let line = guest_cmd_line(&recs[n..]);
            let rec = recs[n..].join("\n");
            let actor_lock = line
                .find("INSERT INTO pg_temp.k2_actor_lock")
                .expect("actor lock");
            let role = line.find("SET ROLE").expect("SET ROLE");
            assert!(actor_lock < role, "actor locked before SET ROLE: {line}");
            let want = format!(
                "VALUES ('guest', 'guest:{principal}', '{principal}'::uuid, '{}', NULL, NULL)",
                pass.id
            );
            assert!(line[actor_lock..role].contains(&want), "{line}");
            for forged in [&forged_uid, "agent:sales", "forged-pass", "user:root"] {
                assert!(!rec.contains(forged), "body value {forged} reached psql: {rec}");
            }
            assert!(!rec.contains("GRANT SELECT ON TABLE pg_temp.k2_actor_lock"), "{rec}");

            // The rows doors lock the same actor.
            let n = fake.recorded().len();
            let r = routes::handle_dump_tables_gated(
                &store_ws_params(&handle, &[]),
                Some(pass.clone()),
            );
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let rows_line = guest_cmd_line(&fake.recorded()[n..]);
            assert!(rows_line.contains(&want), "{rows_line}");

            // A platform pass never reaches the lane, so it never gets an actor.
            let mut platform = pass.clone();
            platform.session = false;
            platform.principal_id = None;
            let n = fake.recorded().len();
            let r = routes::handle_db_query(body.as_bytes(), Some(platform));
            assert_eq!(r.status, "403 Forbidden", "{}", r.body);
            assert!(
                !fake.recorded()[n..].iter().any(|l| l.contains("k2_actor_lock")),
                "platform pass ran psql"
            );

            // An owner-marked agent principal locks kind agent; skin_uid
            // stays the principal, and a body claiming 'guest' changes nothing.
            let bot = k2_core::skin::add_principal("salesbot").expect("principal");
            k2_core::skin::set_principal_agent("salesbot", Some(&handle)).expect("owner mark");
            let mut bot_pass = skin_session("salesbot", policy.clone());
            bot_pass.principal_id = Some(bot.id.clone());
            let claim = serde_json::json!({
                "workspace": handle,
                "sql": "SELECT k2.actor_kind() AS kind",
                "params": [],
                "actor": format!("guest:{}", bot.id),
                "actorKind": "guest",
                "kind": "guest",
                "agent": null,
                "agentWorkspace": null,
                "on_behalf_of": "guest:someone",
            })
            .to_string();
            let n = fake.recorded().len();
            let r = routes::handle_db_query(claim.as_bytes(), Some(bot_pass.clone()));
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let line = guest_cmd_line(&fake.recorded()[n..]);
            let agent_want = format!(
                "VALUES ('agent', 'agent:{handle}', '{}'::uuid, '{}', '{pid}', NULL)",
                bot.id, bot_pass.id
            );
            assert!(line.contains(&agent_want), "{line}");
            let lock_at = line.find("INSERT INTO pg_temp.k2_principal_lock").expect("lock");
            let role_at = line.find("SET ROLE").expect("role");
            assert!(line[lock_at..role_at].contains(&bot.id), "skin_uid stays the principal: {line}");
            assert!(!line.contains("guest:someone"), "{line}");

            // Owner clears the mark: the next call is a person again.
            k2_core::skin::set_principal_agent("salesbot", None).expect("owner unmark");
            let n = fake.recorded().len();
            let r = routes::handle_db_query(claim.as_bytes(), Some(bot_pass.clone()));
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let line = guest_cmd_line(&fake.recorded()[n..]);
            assert!(line.contains(&format!("VALUES ('guest', 'guest:{}'", bot.id)), "{line}");
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn guest_query_error_hint_is_the_postgres_message_not_the_command_line() {
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-q-err-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let handle = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let pid = insert_project_handle("sql-q-err", &path, &handle);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let created = ops::create_database(fake, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::bind_role(fake, Some(&db_name), Some(&pid), "app_reader").expect("bind");
        let mut policy = k2_core::skin::RoomPolicy::new();
        policy.insert(
            pid.clone(),
            vec![
                k2_core::skin::CAP_STORE_READ.into(),
                k2_core::skin::CAP_STORE_WRITE.into(),
            ],
        );
        let pass = skin_session("bob", policy);
        let principal = pass.principal_id.clone().expect("principal");

        routes::with_fake_ops(fake, || {
            let r = routes::handle_db_query(
                &query_json(&handle, "INSERT INTO nope (id) VALUES (1)", None),
                Some(pass.clone()),
            );
            assert_eq!(r.status, "400 Bad Request", "a refused statement, not a gateway failure: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert!(v["error"]["code"] == "engine" && v["error"]["sqlstate"] == "42P01" && v["error"]["severity"] == "ERROR", "{v}");
            assert_eq!(
                v["error"]["hint"], "relation \"nope\" does not exist",
                "the app keeps the Postgres message: {v}"
            );
            for leak in [
                db_name.as_str(),
                "_migrator",
                "app_reader",
                "k2_principal_lock",
                "SET ROLE",
                "statement_timeout",
                "psql",
                principal.as_str(),
            ] {
                assert!(!r.body.contains(leak), "{leak} leaked to the guest: {}", r.body);
            }

            // Rows doors (POST /cli/db/rows) give the same plain hints.
            let rows = routes::handle_dump_rows_gated(
                &store_ws_params(&handle, &[("table", "nope")]),
                Some(pass.clone()),
            );
            assert_eq!(rows.status, "404 Not Found", "{}", rows.body);
            assert!(!rows.body.contains(&db_name), "{}", rows.body);
        });

        // Owner/agent callers keep the detailed hint.
        let owner = ops::dump_insert(
            fake,
            &secrets,
            &pid,
            "example",
            &serde_json::json!({"n": 1}),
            None,
        )
        .expect_err("no such table");
        assert_eq!(owner.code(), "not_found", "{}", owner.hint());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn k2_tables_are_sealed_at_create_after_migrate_and_on_boot_and_guests_are_refused() {
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-seal-{}", uuid::Uuid::new_v4()));
        let mig = dir.join(".k2/db/migrations");
        std::fs::create_dir_all(&mig).unwrap();
        std::fs::write(
            mig.join("0001_jobs.sql"),
            b"CREATE TABLE jobs (id uuid primary key);\n",
        )
        .unwrap();
        let path = dir.to_string_lossy().into_owned();
        let handle = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let pid = insert_project_handle("sql-seal", &path, &handle);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let created = ops::create_database(fake, &secrets, &pid, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        assert!(
            fake.pg.lock().expect("pg").sealed.contains(&db_name),
            "create seals K2's tables"
        );

        // A database from an older daemon: no seal yet. Migrate seals it,
        // and the seal is the last helper step (after every re-grant).
        fake.pg.lock().expect("pg").sealed.clear();
        let n = fake.recorded().len();
        let h_mig = fake.pg.lock().expect("pg").helper_sql.len();
        let out = ops::migrate(fake, &secrets, &pid, &path, None).expect("migrate");
        assert_eq!(out["applied"], serde_json::json!(["0001_jobs"]), "{out}");
        {
            let pg = fake.pg.lock().expect("pg");
            assert!(pg.sealed.contains(&db_name), "migrate seals K2's tables");
            let last_helper = pg.helper_sql.last().expect("helper sql");
            assert!(
                last_helper.contains("k2_internal_no_guest"),
                "the seal runs after the last re-grant: {last_helper}"
            );
        }
        let recs = fake.recorded()[n..].to_vec();
        let last_sync = recs
            .iter()
            .rposition(|l| l.contains(&format!("-U {db_name}_migrator")))
            .expect("migrator runs");
        let last_helper = recs
            .iter()
            .rposition(|l| l.starts_with(&format!("helper psql -d {db_name} ")))
            .expect("helper runs");
        assert!(last_helper > last_sync, "{recs:#?}");

        let actor_owner = format!("ALTER FUNCTION k2.actor_info() OWNER TO \"{db_name}_migrator\";");
        let actor_installed = |from: usize| {
            let pg = fake.pg.lock().expect("pg");
            let h = pg.helper_sql[from..].join("\n");
            h.contains("CREATE OR REPLACE FUNCTION k2.actor_info()") && h.contains(&actor_owner)
        };
        assert!(actor_installed(h_mig), "migrate installs the actor helpers + owner");

        // Next daemon boot: existing databases are sealed once.
        fake.pg.lock().expect("pg").sealed.clear();
        let h0 = fake.pg.lock().expect("pg").helper_sql.len();
        let lines = ops::seal_existing_databases(fake);
        assert!(
            lines.iter().any(|l| l == &format!("{db_name}: sealed")),
            "{lines:?}"
        );
        assert!(fake.pg.lock().expect("pg").sealed.contains(&db_name));
        assert!(actor_installed(h0), "boot pass installs the actor helpers on old databases");

        // A guest with store:read cannot reach them through the query door.
        let mut policy = k2_core::skin::RoomPolicy::new();
        policy.insert(pid.clone(), vec![k2_core::skin::CAP_STORE_READ.into()]);
        let pass = skin_session("bob", policy);
        routes::with_fake_ops(fake, || {
            for sql in ["SELECT * FROM _k2_store", "SELECT * FROM _k2_migrations"] {
                let n = fake.recorded().len();
                let r = routes::handle_db_query(&query_json(&handle, sql, None), Some(pass.clone()));
                assert_eq!(r.status, "400 Bad Request", "{sql} {}", r.body);
                assert!(r.body.contains("not available to apps"), "{sql} {}", r.body);
                let rec = fake.recorded()[n..].join("\n");
                assert!(!rec.contains("psql"), "refused before any psql: {rec}");
            }
            // Rows doors refuse the names too.
            let r = routes::handle_dump_rows_gated(
                &store_ws_params(&handle, &[("table", "_k2_store")]),
                Some(pass.clone()),
            );
            assert_eq!(r.status, "400 Bad Request", "{}", r.body);
            // Volatile SECURITY INVOKER functions still run, under the lock.
            let n = fake.recorded().len();
            let r = routes::handle_db_query(
                &query_json(
                    &handle,
                    "select job_update($1,$2::jsonb)",
                    Some(serde_json::json!(["j1", "{\"state\":\"done\"}"])),
                ),
                Some(pass.clone()),
            );
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let line = guest_cmd_line(&fake.recorded()[n..]);
            let role = line.find("SET ROLE").expect("SET ROLE");
            assert!(line.contains("job_update($1,$2::jsonb)"), "{line}");
            let call = line.find("SELECT * FROM pg_temp.k2_guest()").expect("definer wrapper call");
            assert!(role < call, "{line}");
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn guest_query_refuses_platform_missing_cap_and_unparsed_sql() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir = std::env::temp_dir().join(format!("k2-sql-q-deny-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let handle = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let pid = insert_project_handle("sql-q-deny", &path, &handle);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));

        let mut read_only = k2_core::skin::RoomPolicy::new();
        read_only.insert(pid.clone(), vec![k2_core::skin::CAP_STORE_READ.into()]);
        let reader = skin_session("bob", read_only);

        let mut thread_only = k2_core::skin::RoomPolicy::new();
        thread_only.insert(
            pid.clone(),
            vec![
                k2_core::skin::CAP_THREAD_READ.into(),
                k2_core::skin::CAP_THREAD_POST.into(),
            ],
        );
        let thread = skin_session("bob", thread_only);

        routes::with_fake_ops(fake, || {
            let n = fake.recorded().len();
            let platform = k2_core::skin::SkinPass {
                id: uuid::Uuid::new_v4().to_string(),
                principal_id: None,
                username: "vercel".into(),
                caps: vec![k2_core::skin::CAP_STORE_READ.into()],
                rooms: vec![pid.clone()],
                session: false,
                room_policy: k2_core::skin::RoomPolicy::new(),
                app: String::new(),
                room_paths: Default::default(),
                expires_at: None,
                chat: false,
            };
            let plat = routes::handle_db_query(
                &query_json(&handle, "SELECT 1", None),
                Some(platform),
            );
            assert_eq!(plat.status, "403 Forbidden", "{}", plat.body);
            assert!(
                plat.body.contains("platform tokens cannot use store"),
                "{}",
                plat.body
            );

            let missing = routes::handle_db_query(
                &query_json(&handle, "SELECT 1", None),
                Some(thread.clone()),
            );
            assert_eq!(missing.status, "403 Forbidden", "{}", missing.body);
            assert!(
                missing.body.contains("missing capability store:read"),
                "{}",
                missing.body
            );

            let write = routes::handle_db_query(
                &query_json(&handle, "INSERT INTO notes (id) VALUES (1)", None),
                Some(reader),
            );
            assert_eq!(write.status, "403 Forbidden", "{}", write.body);
            assert!(
                write.body.contains("missing capability store:write"),
                "{}",
                write.body
            );

            let mut no_id = thread.clone();
            no_id.principal_id = None;
            let bare = routes::handle_db_query(
                &query_json(&handle, "SELECT 1", None),
                Some(no_id),
            );
            assert_eq!(bare.status, "400 Bad Request", "{}", bare.body);
            assert!(
                bare.body.contains("session has no principal id"),
                "{}",
                bare.body
            );

            for sql in [
                "SELECT 1; SELECT 2",
                "SET statement_timeout = '1s'",
                "COPY t TO STDOUT",
                "CREATE TABLE t (id int)",
                "GRANT SELECT ON t TO u",
                "LISTEN chan",
                "SELECT set_config('k2.skin_principal', 'x', true)",
                "SELECT k2.set_principal('00000000-0000-0000-0000-000000000001')",
            ] {
                let r = routes::handle_db_query(
                    &query_json(&handle, sql, None),
                    Some(thread.clone()),
                );
                assert_eq!(r.status, "400 Bad Request", "{sql} {}", r.body);
                assert!(r.body.contains("\"code\":\"usage\""), "{sql} {}", r.body);
            }

            let rec = fake.recorded()[n..].join("\n");
            assert!(
                !rec.contains("k2_principal_lock"),
                "refused SQL must not open a guest psql: {rec}"
            );
            assert!(
                !rec.contains("set_config('k2.skin_principal'"),
                "refusals must not stamp the GUC: {rec}"
            );
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn guest_query_set_role_is_bind_or_grantee_login() {
        // The route handlers (and this test) use `FileSecretStore::default()`,
        // which resolves `~/.k2/db-secrets.json` from `$HOME`: hold a temp
        // HOME (the ONE shared env lock, taken before the sql/DB locks).
        let _home = crate::test_support::TempHome::new();
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let dir_a = std::env::temp_dir().join(format!("k2-sql-q-ba-{}", uuid::Uuid::new_v4()));
        let dir_b = std::env::temp_dir().join(format!("k2-sql-q-bb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let path_a = dir_a.to_string_lossy().into_owned();
        let path_b = dir_b.to_string_lossy().into_owned();
        let handle_a = format!("own{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let handle_b = format!("gst{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let id_a = insert_project_handle("sql-q-ba", &path_a, &handle_a);
        let id_b = insert_project_handle("sql-q-bb", &path_b, &handle_b);
        let fake = Box::leak(Box::new(FakeSystemOps::baked()));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let created = ops::create_database(fake, &secrets, &id_a, 1, None, None).expect("create");
        let db_name = created["name"].as_str().expect("name").to_string();
        ops::bind_role(fake, Some(&db_name), Some(&id_a), "app_reader").expect("bind");
        ops::grant_access(fake, &secrets, None, &db_name, &id_b, "read", false, &[]).expect("grant");
        let grantee = ops::default_agent_role(&id_b);

        let mut owner_policy = k2_core::skin::RoomPolicy::new();
        owner_policy.insert(id_a.clone(), vec![k2_core::skin::CAP_STORE_READ.into()]);
        let owner = skin_session("own", owner_policy);
        let mut guest_policy = k2_core::skin::RoomPolicy::new();
        guest_policy.insert(id_b.clone(), vec![k2_core::skin::CAP_STORE_READ.into()]);
        let guest = skin_session("gst", guest_policy);

        routes::with_fake_ops(fake, || {
            let n = fake.recorded().len();
            let bound = routes::handle_db_query(
                &query_json(&handle_a, "SELECT 1", None),
                Some(owner),
            );
            assert_eq!(bound.status, "200 OK", "{}", bound.body);
            let recs = fake.recorded();
            let line = guest_cmd_line(&recs[n..]);
            assert!(
                line.contains(&format!("-U {db_name}_migrator")),
                "bind path still connects as migrator: {line}"
            );
            assert!(
                line.contains("SET ROLE \"app_reader\""),
                "owned bind is the rows login: {line}"
            );

            let n = fake.recorded().len();
            let crossed = routes::handle_db_query(
                &query_json(&handle_b, "SELECT 1", None),
                Some(guest),
            );
            assert_eq!(crossed.status, "200 OK", "{}", crossed.body);
            let crecs = fake.recorded();
            let cline = guest_cmd_line(&crecs[n..]);
            assert!(
                cline.contains(&format!("-U {db_name}_migrator")),
                "grant path connects as the database migrator: {cline}"
            );
            assert!(
                cline.contains(&format!("SET ROLE \"{grantee}\"")),
                "grant path SET ROLE is the grantee agent: {cline}"
            );
            assert!(
                !cline.contains(&format!("SET ROLE \"{db_name}_agent\"")),
                "grant path must not SET ROLE to the owner agent: {cline}"
            );
            assert!(
                !cline.contains("set_config('k2.skin_principal'"),
                "{cline}"
            );
        });
        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }
}
