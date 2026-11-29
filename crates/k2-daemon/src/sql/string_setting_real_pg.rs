//! Standard strings stay on for K2, against a real Postgres: a migration
//! can't turn `standard_conforming_strings` off, and where a database has it
//! off anyway, every K2 session (the role runs, the superuser's runs, the
//! App-session lane's startup option, which `RESET ALL` keeps) still reads
//! it on, so a value with `\'` stays a value. Each check runs the same text
//! in a plain session first, to show what it would see without the change.
//!
//! `#[ignore]`: runs only with REALPG_STRINGS=1 and Postgres binaries
//! (`REALPG_BIN`), on a Linux compute node, never the M5.
//!
//! Run: `REALPG_STRINGS=1 REALPG_BIN=… cargo test -p k2-daemon --lib test_pg::string_setting_real_pg -- --ignored --nocapture --test-threads=1`

use crate::sql::secrets::FileSecretStore;
use crate::sql::sysops::{RealSystemOps, SystemOps};
use crate::test_pg::{bin, check, Server};

const PORT: u16 = 5479;

#[test]
#[ignore = "runs only with REALPG_STRINGS=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_standard_strings_stay_on_for_k2() {
    assert_eq!(std::env::var("REALPG_STRINGS").as_deref(), Ok("1"), "REALPG_STRINGS=1 marks the throwaway job");
    let (srv, _stop) = Server::start(PORT, "rss");
    let major = srv.major();
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();

    let ws = format!("ws-rss-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let dir = std::env::temp_dir().join(format!("k2-rss-{}", uuid::Uuid::new_v4()));
    let migs = k2_core::workspace_dot_dir(&dir).join("db/migrations");
    std::fs::create_dir_all(&migs).unwrap();
    let path = dir.to_string_lossy().into_owned();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)", [major as i64]).unwrap();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", rusqlite::params![ws, path]).unwrap();
    }
    let secrets = FileSecretStore::default();
    let created = crate::sql::ops::create_database(srv, &secrets, &ws, 1, None, None).expect("create db");
    let db = created["name"].as_str().expect("name").to_string();
    let row = crate::sql::ops::target_row(&ws, Some(&db)).expect("row");
    let (mig, mig_pw) = crate::sql::ops::migrator_creds(&secrets, &row).expect("migrator");
    let p = srv.port.to_string();
    // A plain session as the migrator: psql over TCP with no options (what
    // any session without K2's setting sees).
    let plain = |sql: &str, opts: Option<&str>| {
        let mut env = vec![("PGPASSWORD", mig_pw.as_str()), ("PSQLRC", "/dev/null")];
        if let Some(o) = opts {
            env.push(("PGOPTIONS", o));
        }
        RealSystemOps
            .run_cmd(&format!("{}/psql", bin()), &["-X", "-q", "-tA", "-h", "127.0.0.1", "-p", &p, "-U", &mig, "-d", &db, "-v", "ON_ERROR_STOP=1"], &env, Some(sql.as_bytes()))
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
    };
    let off_sql = format!("ALTER DATABASE \"{db}\" SET standard_conforming_strings = off;\n");

    // ── 1. A migration can't turn it off (nor backslash_quote) ──
    std::fs::write(migs.join("0001_strings.sql"), &off_sql).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("a migration setting standard_conforming_strings is refused", format!("{r:?}").contains("standard_conforming_strings"), format!("{r:?}"), &mut fails);
    std::fs::write(migs.join("0001_strings.sql"), "ALTER ROLE CURRENT_USER SET backslash_quote = on;\n").unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("and one setting backslash_quote", format!("{r:?}").contains("backslash_quote"), format!("{r:?}"), &mut fails);
    std::fs::remove_file(migs.join("0001_strings.sql")).unwrap();
    let kept = plain("SHOW standard_conforming_strings;", None);
    check("so the database keeps it on", kept.as_deref() == Ok("on"), format!("{kept:?}"), &mut fails);
    // Without the refusal: the same statement, run by the migrator (the
    // database's owner), does turn it off for every later session.
    let r = plain(&off_sql, None);
    let later = plain("SHOW standard_conforming_strings;", None);
    check("without the change: the migrator's statement turned it off for later sessions", r.is_ok() && later.as_deref() == Ok("off"), format!("{r:?} {later:?}"), &mut fails);

    // ── 2. K2's sessions read it on anyway ──
    let role_run = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, "SHOW standard_conforming_strings;");
    check("a role run (db migrate, the doors, the import's steps) reads on", role_run.as_deref().is_ok_and(|s| s.trim() == "on"), format!("{role_run:?}"), &mut fails);
    let cl = crate::sql::ops::cluster_of(&db).expect("cluster");
    let su = crate::sql::ops::su_psql(srv, &cl, &db, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(b"SHOW standard_conforming_strings;\n"));
    check(
        "the superuser's run reads on (its first lines set it)",
        su.as_ref().is_ok_and(|o| o.lines().last().map(str::trim) == Some("on")),
        format!("{su:?}"),
        &mut fails,
    );
    let lane = plain("RESET ALL;\nSHOW standard_conforming_strings;", Some(crate::sql::ops::STANDARD_STRINGS));
    check("the App-session lane's startup option holds through RESET ALL", lane.as_deref() == Ok("on"), format!("{lane:?}"), &mut fails);
    let bare = plain("RESET ALL;\nSHOW standard_conforming_strings;", None);
    check("without the change: a session without it reads off", bare.as_deref() == Ok("off"), format!("{bare:?}"), &mut fails);
    let helper_opts = k2_root_proto::pg_major::SAFE_PGOPTIONS.trim_start_matches("PGOPTIONS=");
    let helper = plain("SHOW standard_conforming_strings;", Some(helper_opts));
    check("the root helper's PGOPTIONS reads on", helper.as_deref() == Ok("on"), format!("{helper:?}"), &mut fails);

    // ── 3. A value with \' stays a value ──
    srv.su(&db, "CREATE TABLE public.landing (v text); GRANT ALL ON public.landing TO PUBLIC;");
    let tricky = "a'b\\'); CREATE TABLE public.extra_table (x int); -- $q$";
    // The quoting before E'…' (doubled quotes only), the form the setting
    // alone has to keep safe.
    let insert = format!("INSERT INTO public.landing (v) VALUES ('{}');\n", tricky.replace('\'', "''"));
    let r = plain(&insert, None);
    let made = srv.su(&db, "SELECT to_regclass('public.extra_table') IS NOT NULL;");
    check("without the change: on that database the quoted value ran a statement", made == vec!["t"], format!("{r:?} {made:?}"), &mut fails);
    srv.su(&db, "DROP TABLE IF EXISTS public.extra_table; DELETE FROM public.landing;");
    let r = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, &insert);
    let landed = srv.su(&db, "SELECT v FROM public.landing; SELECT to_regclass('public.extra_table') IS NULL;");
    check("a role run writes it as written, nothing else runs", r.is_ok() && landed == vec![tricky.to_string(), "t".to_string()], format!("{r:?} {landed:?}"), &mut fails);
    srv.su(&db, "DELETE FROM public.landing;");
    let r = crate::sql::ops::su_psql(srv, &cl, &db, &["-v", "ON_ERROR_STOP=1"], Some(insert.as_bytes()));
    let landed = srv.su(&db, "SELECT v FROM public.landing; SELECT to_regclass('public.extra_table') IS NULL;");
    check("the superuser's run too", r.is_ok() && landed == vec![tricky.to_string(), "t".to_string()], format!("{r:?} {landed:?}"), &mut fails);

    let _ = std::fs::remove_dir_all(&dir);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
