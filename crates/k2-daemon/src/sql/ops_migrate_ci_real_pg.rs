//! A migration from CI (`k2 db migrate --sql`, an App key's
//! `POST /v1/apps/<id>/db/migrate`, both `ops::migrate_sql`) against a real
//! Postgres: the App lane's protections hold on this path too. The
//! migration's deferred work fires right after its own statements (`SET
//! CONSTRAINTS ALL IMMEDIATE`), before the settings check, and a database
//! with a user-defined deferrable constraint trigger or a deferrable
//! exclusion constraint is refused (the lane's one predicate), so nothing
//! the migration queued runs at COMMIT, after the check. A cursor WITH
//! HOLD (its query runs at COMMIT) is refused by its text at the top level
//! and by the closing check when opened any other way, and transaction
//! control in the migration's text is refused by the lane's rule. Each
//! refusal leaves nothing applied, nothing recorded and no stored setting.
//! A plain migration (a deferrable foreign key and unique constraint
//! included, or inside an outer BEGIN; … COMMIT;) still applies.
//!
//! `#[ignore]`: runs only with REALPG_CIMIGRATE=1 and Postgres binaries
//! (`REALPG_BIN`), on a Linux compute node, never the M5.
//!
//! Run: `REALPG_CIMIGRATE=1 REALPG_BIN=… cargo test -p k2-daemon --lib ops::migrate_ci::real_pg -- --ignored --nocapture --test-threads=1`

use crate::sql::cluster::{self, Cluster};
use crate::sql::secrets::FileSecretStore;
use crate::test_pg::{check, Server};

const PORT: u16 = 5483;

#[test]
#[ignore = "runs only with REALPG_CIMIGRATE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_ci_migrations_settle_deferred_work_before_the_check() {
    assert_eq!(std::env::var("REALPG_CIMIGRATE").as_deref(), Ok("1"), "REALPG_CIMIGRATE=1 marks the throwaway job");
    let (srv, _stop) = Server::start(PORT, "rcm");
    let major = srv.major();
    let _home = crate::test_support::TempHome::new();
    let _g = crate::sql::sql_server_test_lock();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let mut fails = Vec::new();

    let ws = format!("ws-rcm-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let dir = std::env::temp_dir().join(format!("k2-rcm-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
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
    // Made the way the other real-Postgres tests make theirs (no named
    // cluster: compute nodes have no root helper).
    let created = crate::sql::ops::create_database(srv, &secrets, &ws, 1, None, None).expect("create db");
    {
        // Then this major's main cluster on record at this server's port: a
        // CI migration connects over TCP to the port K2 has on record for
        // the database's cluster (the other paths go through `srv`).
        let h = k2_core::db::shared();
        let conn = h.lock();
        let mut cl = Cluster::layout(major, PORT, "created");
        cl.state = "online".into();
        cluster::record_in(&conn, &cl, true).unwrap();
    }
    let db = created["name"].as_str().expect("name").to_string();
    let row = crate::sql::ops::target_row(&ws, Some(&db)).expect("row");
    let port = crate::sql::ops::cluster_of(&db).expect("cluster").port;
    assert_eq!(port, PORT, "the database's cluster is on record at the test server's port");
    eprintln!("db={db} major={major} port={port}");

    let run = |version: &str, name: &str, sql: &str| crate::sql::routes::with_test_ops(srv, || crate::sql::ops::migrate_sql(srv, &secrets, &row, version, name, sql));
    let work_mem = || srv.su("postgres", &format!("SELECT count(*) FROM pg_db_role_setting s JOIN pg_database d ON d.oid = s.setdatabase WHERE d.datname = '{db}' AND array_to_string(s.setconfig, ',') LIKE '%work_mem%';"));
    let gone = |table: &str| srv.su(&db, &format!("SELECT to_regclass('public.{table}') IS NULL;")) == vec!["t"];
    let recorded = |version: &str, name: &str| srv.su(&db, &format!("SELECT count(*) FROM public._k2_migrations WHERE version = '{version}_{name}';"));
    // Refused with `want` in its answer: the table it made is gone, its row
    // isn't in _k2_migrations, and nothing stored a setting (at COMMIT or
    // before it).
    let refused = |label: &str, version: &str, name: &str, sql: &str, table: &str, want: &str, fails: &mut Vec<String>| {
        let r = run(version, name, sql);
        let (left, rec, stored) = (gone(table), recorded(version, name), work_mem());
        check(label, r.is_err() && format!("{r:?}").contains(want) && left && rec == vec!["0"] && stored == vec!["0"], format!("{r:?} gone={left} recorded={rec:?} stored={stored:?}"), fails);
    };

    // ── 0. A plain migration applies and is recorded. A deferrable foreign
    // key and a deferrable unique constraint are Postgres's own checks:
    // fine, and IMMEDIATE checks them inside the migration (the child row
    // goes in before its parent; both are there by then). ──
    let plain = "CREATE TABLE public.ci_parent (id int PRIMARY KEY);\n\
                 CREATE TABLE public.ci_child (pid int REFERENCES public.ci_parent (id) DEFERRABLE INITIALLY DEFERRED, UNIQUE (pid) DEFERRABLE INITIALLY DEFERRED);\n\
                 INSERT INTO public.ci_child VALUES (1);\n\
                 INSERT INTO public.ci_parent VALUES (1);\n";
    let r = run("20261130000000", "plain", plain);
    // Read without panicking: on a failed run the table isn't there, and
    // the answer goes into the check's detail.
    let rows = srv.script("postgres", &db, "SELECT count(*) FROM public.ci_child;");
    check(
        "a plain migration (a deferrable foreign key and unique constraint in it) applies and is recorded",
        r.as_ref().is_ok_and(|v| v["noop"] == false) && rows.as_deref().is_ok_and(|n| n == ["1"]) && recorded("20261130000000", "plain") == vec!["1"],
        format!("{r:?} {rows:?}"),
        &mut fails,
    );
    // A deferrable foreign key still checks: IMMEDIATE raises it inside the
    // migration.
    refused(
        "a deferrable foreign key with no parent row fails inside the migration, nothing applied",
        "20261130000001",
        "orphan",
        "CREATE TABLE public.ci_orphan (pid int REFERENCES public.ci_parent (id) DEFERRABLE INITIALLY DEFERRED);\nINSERT INTO public.ci_orphan VALUES (2);\n",
        "ci_orphan",
        "foreign key",
        &mut fails,
    );

    // ── 1. A deferred constraint trigger that stores a setting: it fires at
    // the IMMEDIATE line, before the settings check, which refuses it. ──
    let deferred = "CREATE TABLE public.late1 (x int);\n\
                    CREATE FUNCTION public.late1_fn() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; RETURN NULL; END $f$;\n\
                    CREATE CONSTRAINT TRIGGER late1_t AFTER INSERT ON public.late1 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.late1_fn();\n\
                    INSERT INTO public.late1 VALUES (1);\n";
    refused(
        "a deferred trigger that stores a setting fires before the check (IMMEDIATE) and is refused by it, nothing applied",
        "20261130000002",
        "late",
        deferred,
        "late1",
        "can't change database- or role-wide settings",
        &mut fails,
    );

    // ── 2. A deferred trigger that defers again: IMMEDIATE fires the outer
    // one, which queues the inner one for COMMIT, after the check. Refused
    // as a deferrable constraint trigger. ──
    let redefer = "CREATE TABLE public.rd_inner (x int);\n\
                   CREATE FUNCTION public.rd_inner_fn() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; RETURN NULL; END $f$;\n\
                   CREATE CONSTRAINT TRIGGER rd_inner_t AFTER INSERT ON public.rd_inner DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.rd_inner_fn();\n\
                   CREATE TABLE public.rd_outer (x int);\n\
                   CREATE FUNCTION public.rd_outer_fn() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN SET CONSTRAINTS ALL DEFERRED; INSERT INTO public.rd_inner VALUES (1); RETURN NULL; END $f$;\n\
                   CREATE CONSTRAINT TRIGGER rd_outer_t AFTER INSERT ON public.rd_outer DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.rd_outer_fn();\n\
                   INSERT INTO public.rd_outer VALUES (1);\n";
    refused(
        "a deferred trigger that defers again is refused (a deferrable constraint trigger), nothing run at COMMIT",
        "20261130000003",
        "redefer",
        redefer,
        "rd_outer",
        "deferrable constraint trigger or exclusion constraint (rd_inner.rd_inner_t, rd_outer.rd_outer_t)",
        &mut fails,
    );

    // ── 3. MX1: a deferrable exclusion constraint on an expression, one
    // stage. Its recheck runs the App's function; IMMEDIATE fires it before
    // the settings comparison, which refuses the setting it stored. ──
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
    refused(
        "MX1: a deferrable exclusion recheck that stores a setting fires before the check (IMMEDIATE) and is refused, nothing applied",
        "20261130000004",
        "mx1",
        mx1,
        "mx1",
        "can't change database- or role-wide settings",
        &mut fails,
    );

    // ── 4. MX2: two stages. The recheck defers again and queues a second
    // one for COMMIT, after the check; refused as an exclusion constraint. ──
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
    refused(
        "MX2: a deferrable exclusion recheck that defers again is refused (an exclusion constraint), nothing run at COMMIT",
        "20261130000005",
        "mx2",
        mx2,
        "mx2a",
        "deferrable constraint trigger or exclusion constraint (mx2a.",
        &mut fails,
    );

    // ── 5. EX: a deferrable exclusion constraint with no App function in
    // it is refused all the same (the lane's predicate lists every one). ──
    refused(
        "EX: a plain deferrable exclusion constraint is refused, naming it, nothing applied",
        "20261130000006",
        "ex",
        "CREATE TABLE public.ex_plain (x int, EXCLUDE USING btree (x WITH =) DEFERRABLE INITIALLY IMMEDIATE);\nINSERT INTO public.ex_plain VALUES (1);\n",
        "ex_plain",
        "exclusion constraint (ex_plain.ex_plain_x_excl)",
        &mut fails,
    );

    // ── 6. One already in the database (not made by this migration) keeps
    // every CI migration off until it is gone; then the same one applies. ──
    srv.su(
        &db,
        "CREATE TABLE public.pre (x int);\n\
         CREATE FUNCTION public.pre_fn() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN RETURN NULL; END $f$;\n\
         CREATE CONSTRAINT TRIGGER pre_t AFTER INSERT ON public.pre DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION public.pre_fn();",
    );
    let after = "CREATE TABLE public.after_pre (x int);\n";
    refused(
        "a deferrable constraint trigger already in the database refuses a plain CI migration, nothing applied",
        "20261130000007",
        "after_pre",
        after,
        "after_pre",
        "exclusion constraint (pre.pre_t)",
        &mut fails,
    );
    srv.su(&db, "DROP TABLE public.pre; DROP FUNCTION public.pre_fn();");
    let r = run("20261130000007", "after_pre", after);
    check(
        "and once it is gone the same migration applies",
        r.is_ok() && !gone("after_pre") && recorded("20261130000007", "after_pre") == vec!["1"],
        format!("{r:?}"),
        &mut fails,
    );
    // ── 7. A cursor WITH HOLD runs its query at COMMIT, after the check:
    // one opened through EXECUTE is refused by the closing check, a
    // top-level one by its text before anything runs. ──
    let held = "CREATE TABLE public.held (x int);\n\
                CREATE FUNCTION public.held_fn() RETURNS int LANGUAGE plpgsql AS $f$ BEGIN EXECUTE 'ALTER DATABASE ' || quote_ident(current_database()) || ' SET work' || '_mem = ''8MB'''; RETURN 1; END $f$;\n";
    for (label, version, name, open, want) in [
        (
            "a cursor WITH HOLD opened through EXECUTE is refused by the closing check, nothing run at COMMIT",
            "20261130000008",
            "held_exec",
            "DO $d$ BEGIN EXECUTE 'DECLARE held_c CURSOR WITH HOLD FOR SELECT public.held_fn()'; END $d$;\n",
            "cursor WITH HOLD open",
        ),
        (
            "a top-level DECLARE … WITH HOLD is refused by its text, nothing applied",
            "20261130000009",
            "held_top",
            "DECLARE held_c CURSOR WITH HOLD FOR SELECT public.held_fn();\n",
            "DECLARE … WITH HOLD",
        ),
    ] {
        refused(label, version, name, &format!("{held}{open}"), "held", want, &mut fails);
    }

    // ── 8. Transaction control in the migration's text would end K2's
    // transaction early (half applied, unrecorded): refused by the lane's
    // rule before anything runs. An outer BEGIN; … COMMIT; still applies. ──
    for (label, version, name, sql, table, want) in [
        (
            "a COMMIT in the middle is refused, nothing applied",
            "20261130000010",
            "tx_commit",
            "CREATE TABLE public.tx_a (x int);\nCOMMIT;\nCREATE TABLE public.tx_b (x int);\n",
            "tx_a",
            "COMMIT: ",
        ),
        (
            "a BEGIN … ROLLBACK is refused, nothing applied",
            "20261130000011",
            "tx_rollback",
            "BEGIN;\nCREATE TABLE public.tx_r (x int);\nROLLBACK;\n",
            "tx_r",
            "BEGIN: ",
        ),
        (
            "a PREPARE TRANSACTION is refused, nothing applied",
            "20261130000012",
            "tx_prepare",
            "CREATE TABLE public.tx_p (x int);\nPREPARE TRANSACTION 'k2ci';\n",
            "tx_p",
            "PREPARE TRANSACTION: ",
        ),
        (
            "'BEGIN ATOMIC' in a literal doesn't let a COMMIT through, nothing applied",
            "20261130000013",
            "tx_literal",
            "SELECT 'BEGIN ATOMIC';\nCREATE TABLE public.tx_l (x int);\nCOMMIT;\nCREATE TABLE public.tx_m (x int);\n",
            "tx_l",
            "COMMIT: ",
        ),
    ] {
        refused(label, version, name, sql, table, want, &mut fails);
    }
    let r = run("20261130000014", "tx_wrapped", "BEGIN;\nCREATE TABLE public.tx_w (x int);\nINSERT INTO public.tx_w VALUES (1);\nCOMMIT;\n");
    check(
        "a migration inside an outer BEGIN; … COMMIT; applies and is recorded",
        r.is_ok() && !gone("tx_w") && recorded("20261130000014", "tx_wrapped") == vec!["1"],
        format!("{r:?}"),
        &mut fails,
    );
    check("no refused migration stored a setting", work_mem() == vec!["0"], work_mem(), &mut fails);

    let _ = std::fs::remove_dir_all(&dir);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
