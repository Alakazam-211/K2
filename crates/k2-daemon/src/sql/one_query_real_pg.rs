//! Database changes run as one query, against a real Postgres: a migration
//! file with a psql meta-command is refused with its file and line and
//! nothing in it runs; no psqlrc is read; the database's own roles (the
//! migrator `k2 db migrate` uses, the login an agent's DSN carries) can't
//! reach files or programs on the server; K2's superuser runs refuse a
//! meta-command before sending. Each check runs the same text the way
//! psql ran it first, to show what the check would see without the change.
//!
//! `#[ignore]`: runs only with REALPG_ONEQUERY=1 and Postgres binaries
//! (`REALPG_BIN`), on a Linux compute node, never the M5.
//!
//! Run: `REALPG_ONEQUERY=1 REALPG_BIN=… cargo test -p k2-daemon --lib one_query::real_pg -- --ignored --nocapture --test-threads=1`

use std::path::Path;

use crate::sql::secrets::FileSecretStore;
use crate::sql::sysops::{RealSystemOps, SystemOps};
use crate::test_pg::{bin, check, Server};

const PORT: u16 = 5477;

/// psql as it ran before: the role over TCP, the script on stdin, the
/// psqlrc `rc` names (no `-X`).
fn old_way(srv: &Server, user: &str, pw: &str, db: &str, sql: &str, rc: &str) -> Result<String, String> {
    let p = srv.port.to_string();
    let out = RealSystemOps.run_cmd(
        &format!("{}/psql", bin()),
        &["-h", "127.0.0.1", "-p", &p, "-U", user, "-d", db, "-v", "ON_ERROR_STOP=1", "-q", "-tA", "-F", "\t"],
        &[("PGPASSWORD", pw), ("PSQLRC", rc)],
        Some(sql.as_bytes()),
    )?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

#[test]
#[ignore = "runs only with REALPG_ONEQUERY=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_database_changes_run_as_one_query() {
    assert_eq!(std::env::var("REALPG_ONEQUERY").as_deref(), Ok("1"), "REALPG_ONEQUERY=1 marks the throwaway job");
    let (srv, _stop) = Server::start(PORT, "r1q");
    let major = srv.major();
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();

    let ws = format!("ws-r1q-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let dir = std::env::temp_dir().join(format!("k2-r1q-{}", uuid::Uuid::new_v4()));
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
    let dsn = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::dsn_for_project(srv, &secrets, &ws, 1)).expect("dsn");
    let u = url::Url::parse(dsn["dsn"].as_str().expect("dsn")).expect("a DSN");
    let (agent, agent_pw) = (u.username().to_string(), urlencoding_decode(u.password().expect("a password")));
    eprintln!("db={db} major={major} migrator={mig} agent={agent}");
    let scratch = format!("{db}_old");
    srv.su("postgres", &format!("CREATE DATABASE \"{scratch}\" OWNER \"{mig}\";"));
    let tmp = std::env::temp_dir().join(format!("k2-r1q-out-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp).unwrap();
    let marker = |n: &str| tmp.join(n);
    let exists = |n: &str| marker(n).exists();

    // ── 1. A migration file with psql meta-commands ──
    let file = format!(
        "CREATE TABLE refused_t (x int);\n\\! touch {}\n\\o {}\nSELECT 1;\n",
        marker("m1").display(),
        marker("m2").display()
    );
    let old = old_way(srv, &mig, &mig_pw, &scratch, &file, "/dev/null");
    check("without the change: psql ran the file's \\! and \\o on this machine", old.is_ok() && exists("m1") && exists("m2"), format!("{old:?}"), &mut fails);
    std::fs::write(migs.join("0001_init.sql"), &file).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    let msg = format!("{r:?}");
    check(
        "db migrate refuses the file, naming the file and line 2 and the command",
        r.is_err() && msg.contains(".k2/db/migrations/0001_init.sql:2") && msg.contains("\\\\!") && msg.contains("psql meta-command"),
        &msg,
        &mut fails,
    );
    std::fs::remove_file(marker("m1")).unwrap();
    let _ = std::fs::remove_file(marker("m2"));
    let r2 = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("and nothing in it ran (no file appeared)", r2.is_err() && !exists("m1") && !exists("m2"), format!("{r2:?}"), &mut fails);
    let t = srv.su(&db, "SELECT to_regclass('public.refused_t') IS NULL;");
    check("and nothing was created or recorded", t == vec!["t"], &t, &mut fails);
    // Mid-line is a meta-command too.
    std::fs::write(migs.join("0001_init.sql"), format!("SELECT 1; \\! touch {}\n", marker("m3").display())).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("a meta-command mid-line is refused too (line 1)", format!("{r:?}").contains("0001_init.sql:1") && !exists("m3"), format!("{r:?}"), &mut fails);

    // ── 2. A clean migration runs, as one query, and its rows read back ──
    std::fs::write(
        migs.join("0001_init.sql"),
        "-- a comment with \\! in it\nCREATE TABLE notes (id int PRIMARY KEY, body text);\nINSERT INTO notes VALUES (1, E'tab\\there'), (2, 'C:\\temp'), (3, NULL);\n\
         CREATE FUNCTION f() RETURNS text LANGUAGE sql AS $$ SELECT '\\o' $$;\n",
    )
    .unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("a migration with backslashes only in literals and comments applies", r.is_ok(), format!("{r:?}"), &mut fails);
    let rows = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, "SELECT id, body FROM notes ORDER BY id; SELECT f();");
    check(
        "the rows come back as psql printed them (tab between columns, NULL as nothing, every statement's rows)",
        matches!(rows.as_deref(), Ok("1\ttab\there\n2\tC:\\temp\n3\t\n\\o")),
        format!("{rows:?}"),
        &mut fails,
    );
    let err = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, "SELECT 1;\nSELECT * FROM no_such_table;");
    check("an error is Postgres's own, ERROR: first", format!("{err:?}").contains("ERROR:  relation \\\"no_such_table\\\" does not exist"), format!("{err:?}"), &mut fails);
    let atomic = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, "CREATE TABLE half (x int);\nSELECT no_such_function();");
    let left = srv.su(&db, "SELECT to_regclass('public.half') IS NULL;");
    check("one query is one transaction: a failure leaves nothing behind", atomic.is_err() && left == vec!["t"], format!("{atomic:?} {left:?}"), &mut fails);

    // ── 3. No psqlrc is read ──
    let rc = tmp.join("psqlrc");
    std::fs::write(&rc, format!("\\! touch {}\n", marker("rc1").display())).unwrap();
    let old = old_way(srv, &mig, &mig_pw, &db, "SELECT 1;", &rc.to_string_lossy());
    check("without the change: psql read the psqlrc and ran it", old.is_ok() && exists("rc1"), format!("{old:?}"), &mut fails);
    std::fs::remove_file(marker("rc1")).unwrap();
    let psqlrc = k2_core::test_env::EnvVar::set("PSQLRC", &rc);
    let home_rc = Path::new(&std::env::var("HOME").unwrap_or_default()).join(".psqlrc");
    let planted_home = !home_rc.exists() && std::fs::write(&home_rc, format!("\\! touch {}\n", marker("rc2").display())).is_ok();
    let ran = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, "SELECT 1;");
    let stored = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::store_put(srv, &secrets, &ws, "notes", "n1", &serde_json::json!({"t": "a\\b"})));
    drop(psqlrc);
    if planted_home {
        let _ = std::fs::remove_file(&home_rc);
    }
    check(
        "the role runs and the store door read neither PSQLRC nor ~/.psqlrc (no psql at all)",
        matches!(ran.as_deref(), Ok("1")) && stored.is_ok() && !exists("rc1") && !exists("rc2"),
        format!("{ran:?} {stored:?} home planted: {planted_home}"),
        &mut fails,
    );

    // ── 4. The roles reach no files or programs on the server ──
    for (who, user, pw) in [("the migrator", mig.as_str(), mig_pw.as_str()), ("the agent's login", agent.as_str(), agent_pw.as_str())] {
        let attrs = srv.su(
            "postgres",
            &format!(
                "SELECT rolsuper::text || rolcreaterole::text || rolcreatedb::text || rolbypassrls::text || \
                 pg_has_role('{user}', 'pg_execute_server_program', 'USAGE')::text || pg_has_role('{user}', 'pg_write_server_files', 'USAGE')::text || \
                 pg_has_role('{user}', 'pg_read_server_files', 'USAGE')::text FROM pg_roles WHERE rolname = '{user}';"
            ),
        );
        check(
            &format!("{who}: no superuser or other elevated role attribute, nor the server-program and server-file roles"),
            attrs == vec!["falsefalsefalsefalsefalsefalsefalse".to_string()],
            &attrs,
            &mut fails,
        );
        let prog = crate::sql::ops::exec_as(srv, &db, user, pw, &format!("COPY (SELECT 1) TO PROGRAM 'touch {}';", marker("p1").display()));
        check(&format!("{who}: COPY … TO PROGRAM is refused and runs nothing"), format!("{prog:?}").contains("ERROR:") && !exists("p1"), format!("{prog:?}"), &mut fails);
        let to_file = crate::sql::ops::exec_as(srv, &db, user, pw, &format!("COPY (SELECT 1) TO '{}';", marker("f1").display()));
        check(&format!("{who}: COPY … TO a file is refused"), format!("{to_file:?}").contains("ERROR:") && !exists("f1"), format!("{to_file:?}"), &mut fails);
        let read = crate::sql::ops::exec_as(srv, &db, user, pw, "SELECT pg_read_file('/etc/hostname');");
        check(&format!("{who}: reading a server file is refused"), format!("{read:?}").contains("permission denied"), format!("{read:?}"), &mut fails);
        let lang = crate::sql::ops::exec_as(srv, &db, user, pw, "CREATE EXTENSION plpython3u;");
        check(&format!("{who}: an untrusted language can't be added (permission denied)"), format!("{lang:?}").contains("permission denied"), format!("{lang:?}"), &mut fails);
    }
    // The language is installed on this server: the superuser can add it
    // (so the refusals above are the roles', not a missing package).
    let su_lang = srv.script("postgres", &db, "CREATE EXTENSION plpython3u; DROP EXTENSION plpython3u;");
    check("a superuser can add the untrusted language here (why the roles matter)", su_lang.is_ok(), format!("{su_lang:?}"), &mut fails);
    // Without the change in roles: the superuser's COPY … TO PROGRAM does run.
    srv.su(&db, &format!("COPY (SELECT 1) TO PROGRAM 'touch {}';", marker("p2").display()));
    check("a superuser's COPY … TO PROGRAM runs on the server (why the roles matter)", exists("p2"), marker("p2"), &mut fails);

    // ── 5. K2's superuser runs refuse a meta-command before sending ──
    let cl = crate::sql::ops::cluster_of(&db).expect("cluster");
    let su_sql = format!("SELECT 1;\n\\! touch {}\n", marker("s1").display());
    let old = srv.run_helper(&["psql", "-d", &db, "-v", "ON_ERROR_STOP=1"], Some(su_sql.as_bytes()));
    check("without the change: the helper's psql ran the \\!", old.is_ok() && exists("s1"), format!("{old:?}"), &mut fails);
    std::fs::remove_file(marker("s1")).unwrap();
    let r = crate::sql::ops::su_psql(srv, &cl, &db, &["-v", "ON_ERROR_STOP=1"], Some(su_sql.as_bytes()));
    check("su_psql refuses a meta-command, naming its line, and runs nothing", format!("{r:?}").contains("line 2") && !exists("s1"), format!("{r:?}"), &mut fails);

    // ── 6. The line finder reads as psql does, both string settings ──
    // Each text runs through psql the old way with the setting on and off;
    // the meta-command ran exactly when the finder's reading says one is
    // there.
    let cases = [
        "SELECT E'\\'' \\! touch {M}\n';",
        "SELECT '\\'' \\! touch {M}\n';",
        "SELECT $a$ x $b$ \\! touch {M}\n$a$;",
        "SELECT $a$ x $a$ \\! touch {M}\n",
        "SELECT $1 \\! touch {M}\n",
        "SELECT a$b$ \\! touch {M}\n",
        "/* a /* b */ \\! touch {M}\n*/ SELECT 1;",
        "/* a /* b */ */ \\! touch {M}\n",
        "SELECT \"a\"\"b\" \\! touch {M}\n",
        "-- \\! touch {M}\nSELECT 1;",
    ];
    for (n, case) in cases.iter().enumerate() {
        for standard in [true, false] {
            let m = marker(&format!("lex{n}{standard}"));
            let text = case.replace("{M}", &m.display().to_string());
            let scs = if standard { "-c standard_conforming_strings=on" } else { "-c standard_conforming_strings=off" };
            let p = srv.port.to_string();
            let _ = RealSystemOps.run_cmd(
                &format!("{}/psql", bin()),
                &["-X", "-h", "127.0.0.1", "-p", &p, "-U", &mig, "-d", &db, "-q"],
                &[("PGPASSWORD", mig_pw.as_str()), ("PGOPTIONS", scs)],
                Some(text.as_bytes()),
            );
            let ran = m.exists();
            let found = crate::sql::ops::one_query::scan(&text, standard).is_some();
            check(&format!("lexer case {n} ({}): psql ran a meta-command = {ran}, the finder found one = {found}", if standard { "on" } else { "off" }), ran == found, &text, &mut fails);
        }
    }

    // ── 7. The App-session lane: the migrator's session can't come back ──
    srv.su("postgres", &format!("CREATE ROLE lane_login NOLOGIN; GRANT lane_login TO \"{mig}\";"));
    let regain = "SELECT query_to_xml('SELECT set_config(''role'', ''none'', false) AS r', true, true, '')::text AS a, \
                  query_to_xml('SELECT current_user AS u', true, true, '')::text AS b";
    let p = srv.port.to_string();
    // The lane's own sequence: the migrator's login, SET ROLE in its own
    // `-c`, then one parsed SELECT.
    let lane = |dbname: &str| {
        RealSystemOps
            .run_cmd(
                &format!("{}/psql", bin()),
                &["-X", "-h", "127.0.0.1", "-p", &p, "-U", &mig, "-d", dbname, "-v", "ON_ERROR_STOP=1", "-tA", "-c", "SET ROLE lane_login", "-c", regain],
                &[("PGPASSWORD", mig_pw.as_str())],
                None,
            )
            .map(|o| String::from_utf8_lossy(&o).into_owned())
    };
    let old = lane(&scratch);
    check(
        "without the change (a database not set up by the daemon): a SELECT through query_to_xml took the lane's session back to the migrator",
        old.as_ref().is_ok_and(|o| o.contains(&format!("<u>{mig}</u>"))),
        format!("{old:?}"),
        &mut fails,
    );
    let now = lane(&db);
    check(
        "on the managed database: the string-running built-ins are refused (permission denied), so the role stays",
        now.as_ref().is_err_and(|e| e.contains("permission denied for function query_to_xml")),
        format!("{now:?}"),
        &mut fails,
    );
    let listed = srv.su(
        &db,
        "SELECT p.oid::regprocedure::text || '|' || p.prosrc || '|' || has_function_privilege('lane_login', p.oid, 'EXECUTE') \
         || '|' || has_function_privilege(current_database() || '_migrator', p.oid, 'EXECUTE') \
         FROM pg_catalog.pg_proc p WHERE p.pronamespace = 'pg_catalog'::regnamespace AND ( \
           p.proname ~ '_to_xml' OR p.prosrc IN ('ts_stat1', 'ts_stat2', 'tsquery_rewrite_query') \
           OR EXISTS (SELECT 1 FROM unnest(p.proargnames, coalesce(p.proallargtypes, string_to_array(p.proargtypes::text, ' ')::oid[]), \
                      coalesce(p.proargmodes, array_fill('i'::\"char\", ARRAY[coalesce(cardinality(p.proargnames), 0)]))) AS a(n, t, m) \
                      WHERE a.m IN ('i', 'b', 'v') AND a.n IN ('query', 'sqlquery', 'sql') AND a.t = 'text'::regtype)) ORDER BY 1;",
    );
    for l in &listed {
        eprintln!("catalog candidate: {l}");
    }
    check(
        "every string-running built-in in PG17's catalog is refused to the lane's role and the migrator",
        listed.len() >= 16 && listed.iter().all(|l| l.ends_with("|false|false")),
        &listed,
        &mut fails,
    );
    for (what, sql) in [
        ("query_to_xml", regain.to_string()),
        ("table_to_xml", "SELECT table_to_xml('public.notes', true, true, '')".to_string()),
        ("ts_stat", "SELECT * FROM ts_stat('SELECT to_tsvector(set_config(''role'', ''none'', false))')".to_string()),
        ("set_config", "SELECT set_config('role', 'none', false)".to_string()),
        ("RESET ROLE", "RESET ROLE".to_string()),
        ("a second statement", "SELECT 1; RESET ROLE".to_string()),
        ("SET SESSION AUTHORIZATION", "SET SESSION AUTHORIZATION DEFAULT".to_string()),
    ] {
        let r = crate::sql::query::classify_guest_sql(&sql);
        check(&format!("the session lane's filter refuses {what}"), r.is_err(), format!("{r:?}"), &mut fails);
    }
    check("and still takes a plain SELECT", crate::sql::query::classify_guest_sql("SELECT current_user").is_ok(), "", &mut fails);

    // ── 8. Standard strings: a migration can't turn them off, and K2's
    // quoted values stay values on a database where they are off ──
    std::fs::write(migs.join("0002_strings.sql"), format!("ALTER DATABASE \"{db}\" SET standard_conforming_strings = off;\n")).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("a migration that sets standard_conforming_strings is refused", format!("{r:?}").contains("standard_conforming_strings"), format!("{r:?}"), &mut fails);
    std::fs::write(migs.join("0002_strings.sql"), "ALTER ROLE CURRENT_USER SET backslash_quote = on;\n").unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("and one that sets backslash_quote", format!("{r:?}").contains("backslash_quote"), format!("{r:?}"), &mut fails);
    std::fs::write(migs.join("0002_strings.sql"), format!("ALTER DATABASE \"{db}\" SET client_encoding = 'SJIS';\n")).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("and one that sets client_encoding", format!("{r:?}").contains("client_encoding"), format!("{r:?}"), &mut fails);
    // A setting the text check can't see (the name split inside EXECUTE):
    // the check after the migration, in the same transaction, refuses it
    // and nothing stays.
    let split = "DO $$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET standard_' || 'conforming_strings = off'; END $$;\n\
                 CREATE TABLE public.after_split (x int);\n";
    let bare = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, &format!("BEGIN;\n{split}SELECT count(*) FROM pg_catalog.pg_db_role_setting s JOIN pg_catalog.pg_database d ON d.oid = s.setdatabase WHERE d.datname = current_database();\nROLLBACK;"));
    check("without the change: the split name gets past a text check and does store a setting", bare.as_deref().is_ok_and(|o| o.trim() == "1"), format!("{bare:?}"), &mut fails);
    std::fs::write(migs.join("0002_strings.sql"), split).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("the settings check after the migration refuses it", format!("{r:?}").contains("changed a database or role setting"), format!("{r:?}"), &mut fails);
    let left = srv.su(&db, "SELECT to_regclass('public.after_split') IS NULL;");
    check("and rolls all of it back", left == vec!["t"], &left, &mut fails);
    // The check reads with its own search_path and pg_catalog's operators: a
    // migration that points the path at its own schema, with its own
    // string_agg and =, still gets caught.
    let own_path = "CREATE SCHEMA mine;\n\
                  CREATE FUNCTION mine.array_to_string(text[], text) RETURNS text LANGUAGE sql AS $$ SELECT 'same' $$;\n\
                  SET search_path = mine, pg_catalog;\n\
                  DO $$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; END $$;\n";
    std::fs::write(migs.join("0002_strings.sql"), own_path).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("a migration that moves the search_path still meets the settings check", format!("{r:?}").contains("changed a database or role setting"), format!("{r:?}"), &mut fails);
    // The text check reads SQL, not text: '--' inside a literal hides nothing.
    std::fs::write(migs.join("0002_strings.sql"), format!("SELECT '--';\nALTER DATABASE \"{db}\" SET standard_conforming_strings = off;\n")).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    check("a '--' inside a literal doesn't hide the setting from the text check", format!("{r:?}").contains("standard_conforming_strings"), format!("{r:?}"), &mut fails);
    // A top-level COMMIT would end the file's transaction before the check.
    std::fs::write(migs.join("0002_strings.sql"), "CREATE TABLE public.committed (x int);\nCOMMIT;\nCREATE TABLE public.after_commit (x int);\n").unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    let left = srv.su(&db, "SELECT to_regclass('public.committed') IS NULL;");
    check("a top-level COMMIT in a migration is refused, nothing applied", format!("{r:?}").contains("COMMIT") && left == vec!["t"], format!("{r:?} {left:?}"), &mut fails);
    // A deferred constraint trigger fires at COMMIT, after anything else in
    // the transaction: the check sets constraints immediate first.
    let deferred = |n: &str| format!(
        "CREATE TABLE public.late{n} (x int);\n\
         CREATE FUNCTION public.late{n}_fn() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; RETURN NULL; END $f$;\n\
         CREATE CONSTRAINT TRIGGER late{n}_t AFTER INSERT ON public.late{n} DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.late{n}_fn();\n\
         INSERT INTO public.late{n} VALUES (1);\n"
    );
    let work_mem = |db: &str| srv.su("postgres", &format!("SELECT count(*) FROM pg_db_role_setting s JOIN pg_database d ON d.oid = s.setdatabase WHERE d.datname = '{db}' AND array_to_string(s.setconfig, ',') LIKE '%work_mem%';"));
    let bare = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, &format!("BEGIN;\n{}SELECT count(*) FROM pg_catalog.pg_db_role_setting s JOIN pg_catalog.pg_database d ON d.oid = s.setdatabase WHERE d.datname = current_database();\nCOMMIT;", deferred("0")));
    let landed = work_mem(&db);
    check("without the change: a deferred trigger's setting isn't there yet when a check in the transaction reads, and lands at COMMIT", bare.as_deref().is_ok_and(|o| o.trim() == "0") && landed == vec!["1"], format!("{bare:?} {landed:?}"), &mut fails);
    srv.su(&db, &format!("ALTER DATABASE \"{db}\" RESET work_mem; DROP TABLE public.late0; DROP FUNCTION public.late0_fn();"));
    std::fs::write(migs.join("0002_strings.sql"), deferred("1")).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    let left = srv.su(&db, "SELECT to_regclass('public.late1') IS NULL;");
    let stored = work_mem(&db);
    check("a deferred constraint trigger that changes a setting is caught by the settings check, nothing applied", format!("{r:?}").contains("changed a database or role setting") && left == vec!["t"] && stored == vec!["0"], format!("{r:?} {left:?} {stored:?}"), &mut fails);
    // A deferred trigger that defers again: the check's SET CONSTRAINTS ALL
    // IMMEDIATE fires the outer one, which queues the inner one for COMMIT,
    // after the check. A deferrable constraint trigger is refused outright.
    let redefer = "CREATE TABLE public.rd_inner (x int);\n\
                   CREATE FUNCTION public.rd_inner_fn() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; RETURN NULL; END $f$;\n\
                   CREATE CONSTRAINT TRIGGER rd_inner_t AFTER INSERT ON public.rd_inner DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.rd_inner_fn();\n\
                   CREATE TABLE public.rd_outer (x int);\n\
                   CREATE FUNCTION public.rd_outer_fn() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN SET CONSTRAINTS ALL DEFERRED; INSERT INTO public.rd_inner VALUES (1); RETURN NULL; END $f$;\n\
                   CREATE CONSTRAINT TRIGGER rd_outer_t AFTER INSERT ON public.rd_outer DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.rd_outer_fn();\n\
                   INSERT INTO public.rd_outer VALUES (1);\n";
    std::fs::write(migs.join("0002_strings.sql"), redefer).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    let left = srv.su(&db, "SELECT to_regclass('public.rd_outer') IS NULL;");
    let stored = work_mem(&db);
    check("a deferred trigger that defers again is refused (a deferrable constraint trigger), nothing applied", format!("{r:?}").contains("deferrable constraint trigger") && left == vec!["t"] && stored == vec!["0"], format!("{r:?} {left:?} {stored:?}"), &mut fails);
    // A deferrable exclusion constraint on an expression: its recheck runs
    // the App's function. MX1, one stage: the check's SET CONSTRAINTS ALL
    // IMMEDIATE fires it before the settings comparison, which refuses the
    // setting it stored. MX2, two stages: the recheck defers again and
    // queues a second one for COMMIT; refused as an exclusion constraint.
    let mx1 = r#"CREATE FUNCTION public.mx1_go() RETURNS void LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; END $f$;
CREATE FUNCTION public.mx1_f(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $f$ BEGIN
  IF x = 2 THEN
    IF coalesce(current_setting('k2m.a', true), '') = '' THEN PERFORM set_config('k2m.a', 'arm', false); RETURN 0; END IF;
    IF current_setting('k2m.a', true) = 'arm' THEN PERFORM set_config('k2m.a', 'done', false); PERFORM public.mx1_go(); END IF;
    RETURN 2;
  END IF;
  RETURN 0; END $f$;
CREATE TABLE public.mx1 (x int, EXCLUDE USING btree ((public.mx1_f(x)) WITH =) DEFERRABLE INITIALLY DEFERRED);
INSERT INTO public.mx1 VALUES (1), (2);
"#;
    std::fs::write(migs.join("0002_strings.sql"), mx1).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    let left = srv.su(&db, "SELECT to_regclass('public.mx1') IS NULL;");
    let stored = work_mem(&db);
    check("a deferrable exclusion recheck that stores a setting fires before the check (IMMEDIATE) and is refused, nothing applied", format!("{r:?}").contains("changed a database or role setting") && left == vec!["t"] && stored == vec!["0"], format!("{r:?} {left:?} {stored:?}"), &mut fails);
    let mx2 = r#"CREATE FUNCTION public.mx2_set() RETURNS void LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; END $f$;
CREATE FUNCTION public.mx2_go() RETURNS void LANGUAGE plpgsql AS $f$ BEGIN SET CONSTRAINTS ALL DEFERRED; PERFORM set_config('k2m.b', 'arm', false); INSERT INTO public.mx2b VALUES (1), (2); END $f$;
CREATE FUNCTION public.mx2_fa(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $f$ BEGIN
  IF x = 2 THEN
    IF coalesce(current_setting('k2m.c', true), '') = '' THEN PERFORM set_config('k2m.c', 'arm', false); RETURN 0; END IF;
    IF current_setting('k2m.c', true) = 'arm' THEN PERFORM set_config('k2m.c', 'done', false); PERFORM public.mx2_go(); END IF;
    RETURN 2;
  END IF;
  RETURN 0; END $f$;
CREATE FUNCTION public.mx2_fb(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $f$ BEGIN
  IF x = 2 THEN
    IF current_setting('k2m.b', true) = 'arm' THEN PERFORM set_config('k2m.b', 'fire', false); RETURN 0; END IF;
    IF current_setting('k2m.b', true) = 'fire' THEN PERFORM set_config('k2m.b', 'done', false); PERFORM public.mx2_set(); END IF;
    RETURN 2;
  END IF;
  RETURN 0; END $f$;
CREATE TABLE public.mx2b (x int, EXCLUDE USING btree ((public.mx2_fb(x)) WITH =) DEFERRABLE INITIALLY DEFERRED);
CREATE TABLE public.mx2a (x int, EXCLUDE USING btree ((public.mx2_fa(x)) WITH =) DEFERRABLE INITIALLY DEFERRED);
INSERT INTO public.mx2a VALUES (1), (2);
"#;
    std::fs::write(migs.join("0002_strings.sql"), mx2).unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    let left = srv.su(&db, "SELECT to_regclass('public.mx2a') IS NULL;");
    let stored = work_mem(&db);
    check("a deferrable exclusion recheck that defers again is refused (an exclusion constraint), nothing applied", format!("{r:?}").contains("exclusion constraint") && left == vec!["t"] && stored == vec!["0"], format!("{r:?} {left:?} {stored:?}"), &mut fails);
    // A cursor WITH HOLD runs its query at COMMIT, after the check: one
    // opened through EXECUTE is refused by the check, a top-level one before
    // anything runs.
    let held = "CREATE TABLE public.held (x int);\n\
                CREATE FUNCTION public.held_fn() RETURNS int LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; RETURN 1; END $f$;\n";
    for (label, open) in [
        ("a cursor WITH HOLD opened through EXECUTE is refused by the check, nothing applied", "DO $d$ BEGIN EXECUTE 'DECLARE held_c CURSOR WITH HOLD FOR SELECT public.held_fn()'; END $d$;\n"),
        ("a top-level DECLARE … WITH HOLD is refused, nothing applied", "DECLARE held_c CURSOR WITH HOLD FOR SELECT public.held_fn();\n"),
    ] {
        std::fs::write(migs.join("0002_strings.sql"), format!("{held}{open}")).unwrap();
        let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
        let left = srv.su(&db, "SELECT to_regclass('public.held') IS NULL;");
        let stored = work_mem(&db);
        check(label, format!("{r:?}").contains("WITH HOLD") && left == vec!["t"] && stored == vec!["0"], format!("{r:?} {left:?} {stored:?}"), &mut fails);
    }
    // 'BEGIN ATOMIC' inside a literal is no function body: the COMMIT after
    // it is still refused and nothing is applied.
    std::fs::write(migs.join("0002_strings.sql"), "SELECT 'BEGIN ATOMIC';\nCREATE TABLE public.desync_a (x int);\nCOMMIT;\nCREATE TABLE public.desync_b (x int);\n").unwrap();
    let r = crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate(srv, &secrets, &ws, &path, None));
    let left = srv.su(&db, "SELECT to_regclass('public.desync_a') IS NULL;");
    check("'BEGIN ATOMIC' in a literal doesn't let a COMMIT through, nothing applied", format!("{r:?}").contains("COMMIT") && left == vec!["t"], format!("{r:?} {left:?}"), &mut fails);
    std::fs::remove_file(migs.join("0002_strings.sql")).unwrap();
    let setting = srv.su("postgres", &format!("SELECT count(*) FROM pg_db_role_setting s JOIN pg_database d ON d.oid = s.setdatabase WHERE d.datname = '{db}' AND array_to_string(s.setconfig, ',') LIKE '%standard_conforming%';"));
    check("and the database keeps no such setting", setting == vec!["0"], &setting, &mut fails);
    // As before this change a migration could: the setting turned off (here
    // by the superuser, standing in for a database set up that way).
    let off = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, &format!("ALTER DATABASE \"{db}\" SET standard_conforming_strings = off;"));
    eprintln!("the database's owner (the migrator) setting it directly, as a migration could before: {off:?}");
    if off.is_err() {
        srv.su("postgres", &format!("ALTER DATABASE \"{db}\" SET standard_conforming_strings = off;"));
    }
    srv.su(&db, "CREATE TABLE public.landing (v text); GRANT ALL ON public.landing TO PUBLIC;");
    let tricky = "a'b\\'); CREATE TABLE public.extra_table (x int); -- $q$ \"r\";";
    let old_quoting = format!("INSERT INTO public.landing (v) VALUES ('{}');\n", tricky.replace('\'', "''"));
    let unpinned = srv.run_helper(&["psql", "-d", &db, "-v", "ON_ERROR_STOP=1"], Some(old_quoting.as_bytes()));
    let marker_made = srv.su(&db, "SELECT to_regclass('public.extra_table') IS NOT NULL;");
    check(
        "without the change: the old quoting on that database ran a statement hidden in a value, as the superuser",
        marker_made == vec!["t"],
        format!("{unpinned:?} {marker_made:?}"),
        &mut fails,
    );
    srv.su(&db, "DROP TABLE IF EXISTS public.extra_table; DELETE FROM public.landing;");
    let cl = crate::sql::ops::cluster_of(&db).expect("cluster");
    let new_sql = format!("INSERT INTO public.landing (v) VALUES ({});\n", crate::sql::ops::pg_quote_literal(tricky));
    let inert = srv.run_helper(&["psql", "-d", &db, "-v", "ON_ERROR_STOP=1"], Some(new_sql.as_bytes()));
    let landed = srv.su(&db, "SELECT v FROM public.landing; SELECT to_regclass('public.extra_table') IS NULL;");
    check(
        "the new quoting alone (E'…') is inert on that database, even without the session setting",
        inert.is_ok() && landed == vec![tricky.to_string(), "t".to_string()],
        format!("{inert:?} {landed:?}"),
        &mut fails,
    );
    srv.su(&db, "DELETE FROM public.landing;");
    let r = crate::sql::ops::su_psql(srv, &cl, &db, &["-v", "ON_ERROR_STOP=1"], Some(old_quoting.as_bytes()));
    let landed = srv.su(&db, "SELECT v FROM public.landing; SELECT to_regclass('public.extra_table') IS NULL;");
    check(
        "the session setting alone (su_psql's first line) keeps even the old quoting inert",
        r.is_ok() && landed == vec![tricky.to_string(), "t".to_string()],
        format!("{r:?} {landed:?}"),
        &mut fails,
    );
    srv.su(&db, "DELETE FROM public.landing;");
    let r = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, &old_quoting);
    let landed = srv.su(&db, "SELECT v FROM public.landing; SELECT to_regclass('public.extra_table') IS NULL;");
    check("one query's connection setting does the same", r.is_ok() && landed == vec![tricky.to_string(), "t".to_string()], format!("{r:?} {landed:?}"), &mut fails);
    let nul = crate::sql::ops::su_psql(srv, &cl, &db, &["-v", "ON_ERROR_STOP=1"], Some(b"INSERT INTO public.landing (v) VALUES ('a\0'');\n"));
    check("su_psql refuses a NUL byte", format!("{nul:?}").contains("NUL"), format!("{nul:?}"), &mut fails);
    // A role name with quotes and a semicolon, quoted as a name.
    let role = "r\"; CREATE TABLE public.extra_table (x int); --";
    let r = crate::sql::ops::su_psql(srv, &cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(format!("CREATE ROLE {} NOLOGIN;\n", crate::sql::ops::pg_quote_ident(role)).as_bytes()));
    let made = srv.su("postgres", &format!("SELECT count(*) FROM pg_roles WHERE rolname = {};", crate::sql::ops::pg_quote_literal(role)));
    let none = srv.su("postgres", "SELECT to_regclass('public.extra_table') IS NULL;");
    check("a role name with quotes and a semicolon is one name, nothing else runs", r.is_ok() && made == vec!["1"] && none == vec!["t"], format!("{r:?} {made:?} {none:?}"), &mut fails);
    srv.su("postgres", &format!("ALTER DATABASE \"{db}\" RESET standard_conforming_strings;"));

    // ── 9. A database whose client_encoding is SJIS: a byte that ends a
    // character there is a backslash in UTF-8, so the same text could read
    // two ways. K2's sessions read UTF-8 whatever the database says. ──
    srv.su("postgres", &format!("ALTER DATABASE \"{db}\" SET client_encoding = 'SJIS';"));
    srv.su(&db, "DELETE FROM public.landing; DROP TABLE IF EXISTS public.extra_table;");
    let sjis = "\u{101}\\'); CREATE TABLE public.extra_table (x int); --";
    let quoted = format!("INSERT INTO public.landing (v) VALUES ({});\n", crate::sql::ops::pg_quote_literal(sjis));
    let p = srv.port.to_string();
    let as_sjis = RealSystemOps.run_cmd(
        &format!("{}/psql", bin()),
        &["-X", "-q", "-h", "127.0.0.1", "-p", &p, "-U", &mig, "-d", &db],
        &[("PGPASSWORD", mig_pw.as_str()), ("PGCLIENTENCODING", "SJIS"), ("PSQLRC", "/dev/null")],
        Some(quoted.as_bytes()),
    );
    // Read back through a UTF-8 session (one query), whatever the database says.
    let read = || crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, "SELECT v FROM public.landing; SELECT to_regclass('public.extra_table') IS NULL;");
    let made = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, "SELECT to_regclass('public.extra_table') IS NOT NULL;");
    check("without the change: a session reading SJIS ran a statement out of the quoted value", made.as_deref().is_ok_and(|m| m.trim() == "t"), format!("{as_sjis:?} {made:?}"), &mut fails);
    srv.su(&db, "DELETE FROM public.landing; DROP TABLE IF EXISTS public.extra_table;");
    let r = crate::sql::ops::exec_as(srv, &db, &mig, &mig_pw, &quoted);
    let landed = read();
    check("SJIS database: a role run writes the value as written", r.is_ok() && landed.as_deref().is_ok_and(|l| l == format!("{sjis}\nt")), format!("{r:?} {landed:?}"), &mut fails);
    srv.su(&db, "DELETE FROM public.landing;");
    {
        // The superuser's psql reading SJIS (as a helper session on such a
        // database could): its first lines switch it to UTF-8.
        let _enc = k2_core::test_env::EnvVar::set("PGCLIENTENCODING", "SJIS");
        let r = crate::sql::ops::su_psql(srv, &cl, &db, &["-v", "ON_ERROR_STOP=1"], Some(quoted.as_bytes()));
        let landed = read();
        check("SJIS database: the superuser's run writes it as written", r.is_ok() && landed.as_deref().is_ok_and(|l| l == format!("{sjis}\nt")), format!("{r:?} {landed:?}"), &mut fails);
    }
    srv.su(&db, "DELETE FROM public.landing;");
    let lane = RealSystemOps.run_cmd(
        &format!("{}/psql", bin()),
        &["-X", "-q", "-h", "127.0.0.1", "-p", &p, "-U", &mig, "-d", &db, "-c", quoted.trim()],
        &[("PGPASSWORD", mig_pw.as_str()), ("PGOPTIONS", crate::sql::ops::STANDARD_STRINGS), ("PGCLIENTENCODING", "UTF8"), ("PSQLRC", "/dev/null")],
        None,
    );
    let landed = read();
    check("SJIS database: the App-session lane's settings write it as written", lane.is_ok() && landed.as_deref().is_ok_and(|l| l == format!("{sjis}\nt")), format!("{lane:?} {landed:?}"), &mut fails);
    srv.su("postgres", &format!("ALTER DATABASE \"{db}\" RESET client_encoding;"));

    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

fn urlencoding_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
