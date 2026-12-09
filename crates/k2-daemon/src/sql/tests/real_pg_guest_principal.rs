//! Real Postgres 17: an App guest on `POST /cli/db/query` can't change the
//! principal its statements (and the App's row security) see, by calling
//! K2's `k2.set_principal(uuid)` / `k2.clear_principal()` in any shape:
//!
//! - named in the statement (select list, CTE, FROM, subquery, quoted
//!   names, DO): refused before it runs (the guest classifier);
//! - from inside a function the App wrote (plpgsql, SQL, one that first
//!   resets the role, in a write's WHERE, in a row-by-row select; a
//!   SECURITY DEFINER one owned by the migrator is refused, as the
//!   migrator isn't the server login): it runs, and moves only the `k2.skin_principal` setting for
//!   the rest of that one transaction. `k2.skin_uid()` (and an App helper
//!   built on it, like `wall.me_person()`) keeps answering the lock row the
//!   migrator wrote before `SET ROLE` (`pg_temp.k2_principal_lock`, owned by
//!   the migrator, the definer of `k2.skin_uid()`), so row security never
//!   follows the setting, in that statement or the next.
//!
//! Only an App helper that reads `current_setting('k2.skin_principal')`
//! itself would follow the setting inside that one statement (the check
//! named "the setting itself moves" shows it does move: the call really
//! ran). That is the App's own code and K2's docs say to use `k2.skin_uid()`.
//!
//! `#[ignore]`: it runs only where REALPG_GUESTP=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`: `initdb`, `pg_ctl`, `postgres`, `psql`;
//! default `/usr/lib/postgresql/17/bin`; scripts/test/supa-compat-drills.sh
//! unpacks PGDG's packages when a node has none), as an ordinary user. It
//! makes its own throwaway server under `/tmp` on port 5469 (K2's band,
//! never the box's own). K2's create, migrate and guest-query paths run
//! unchanged; only `SystemOps` points at the throwaway server.
//!
//! Run: `REALPG_GUESTP=1 cargo test -p k2-daemon --lib real_pg_guest_principal -- --ignored --nocapture --test-threads=1`
//! with every K2_* variable cleared. Every check prints PASS/FAIL; the
//! test fails if any did.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value as J};

use super::*;
use crate::sql::sysops::{RealSystemOps, SystemOps};

const PORT: u16 = 5469;
const ALICE_PERSON: &str = "00000000-0000-4000-8000-0000000000a1";
const BOB_PERSON: &str = "00000000-0000-4000-8000-0000000000b2";

fn bin() -> String {
    std::env::var("REALPG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/17/bin".into())
}

fn run(prog: &str, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
    let out = RealSystemOps.run_cmd(prog, args, &[("PSQLRC", "/dev/null"), ("LC_ALL", "C")], stdin)?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

struct Server {
    root: PathBuf,
}

impl Server {
    fn sock(&self) -> String {
        self.root.join("sock").to_string_lossy().into_owned()
    }
    fn data(&self) -> String {
        self.root.join("data").to_string_lossy().into_owned()
    }
    /// One value as the superuser over the socket.
    fn su(&self, db: &str, sql: &str) -> String {
        let p = PORT.to_string();
        let sock = self.sock();
        run(
            &format!("{}/psql", bin()),
            &["-X", "-q", "-tA", "-h", &sock, "-p", &p, "-U", "postgres", "-d", db, "-v", "ON_ERROR_STOP=1"],
            Some(sql.as_bytes()),
        )
        .unwrap_or_else(|e| panic!("superuser SQL failed: {e}\n{sql}"))
    }
}

struct Stop(&'static Server);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = run(&format!("{}/pg_ctl", bin()), &["-D", &self.0.data(), "-m", "immediate", "-w", "stop"], None);
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}

impl SystemOps for Server {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        RealSystemOps.write_file(path, contents, mode)
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        RealSystemOps.read_file(path)
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        RealSystemOps.create_dir_all(path)
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        RealSystemOps.remove_path(path)
    }
    fn path_exists(&self, path: &str) -> bool {
        RealSystemOps.path_exists(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        Err(format!("systemctl {} is not part of the test", args.join(" ")))
    }
    fn systemctl_query(&self, _args: &[&str]) -> String {
        "active".into()
    }
    /// The root helper's `psql [--cluster M] -d <db> …`: superuser, SQL on
    /// stdin, over the throwaway server's socket.
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        if args.first().copied() != Some("psql") {
            return Err(format!("helper {} is not part of the test", args.join(" ")));
        }
        let mut rest: Vec<&str> = Vec::new();
        let mut it = args[1..].iter();
        while let Some(a) = it.next() {
            if *a == "--cluster" {
                it.next();
                continue;
            }
            rest.push(a);
        }
        let p = PORT.to_string();
        let sock = self.sock();
        let mut full: Vec<&str> = vec!["-X", "-h", &sock, "-p", &p, "-U", "postgres"];
        full.extend(rest);
        run(&format!("{}/psql", bin()), &full, stdin)
    }
    /// The daemon's own psql runs: this server's binaries and port.
    fn run_cmd(&self, cmd: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let tool = Path::new(cmd).file_name().and_then(|n| n.to_str()).unwrap_or(cmd);
        let mut env: Vec<(&str, &str)> = env.to_vec();
        env.push(("PSQLRC", "/dev/null"));
        let p = PORT.to_string();
        let mut mapped: Vec<&str> = args.to_vec();
        for i in 1..mapped.len() {
            if mapped[i - 1] == "-p" {
                mapped[i] = &p;
            }
        }
        RealSystemOps.run_cmd(&format!("{}/{tool}", bin()), &mapped, &env, stdin)
    }
    /// The role runs at this rig's port (the records name another).
    fn run_sql(&self, c: &crate::sql::ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        let here = crate::sql::ops::one_query::RoleSql { port: PORT, ..*c };
        crate::sql::ops::one_query::run(&here, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

fn check(name: &str, ok: bool, detail: impl std::fmt::Debug, fails: &mut Vec<String>) {
    if ok {
        eprintln!("PASS {name}");
    } else {
        eprintln!("FAIL {name}: {detail:?}");
        fails.push(format!("{name}: {detail:?}"));
    }
}

/// The App's schema (its migration, run as the migrator): people keyed by
/// K2 principal, a `wall.me_person()` helper on `k2.skin_uid()`, notes
/// whose row security goes through that helper, and functions a guest may
/// call that change the principal from inside.
const SCHEMA: &str = "CREATE TABLE persons (id uuid PRIMARY KEY, principal uuid NOT NULL UNIQUE, name text NOT NULL);\n\
     ALTER TABLE persons ENABLE ROW LEVEL SECURITY;\n\
     CREATE POLICY persons_read ON persons FOR SELECT TO PUBLIC USING (true);\n\
     CREATE SCHEMA wall;\n\
     GRANT USAGE ON SCHEMA wall TO PUBLIC;\n\
     CREATE FUNCTION wall.me_person() RETURNS uuid LANGUAGE sql STABLE AS $fn$\n\
       SELECT p.id FROM public.persons p WHERE p.principal = k2.skin_uid()\n\
     $fn$;\n\
     CREATE TABLE notes (id serial PRIMARY KEY, person uuid NOT NULL, body text NOT NULL);\n\
     ALTER TABLE notes ENABLE ROW LEVEL SECURITY;\n\
     CREATE POLICY notes_own ON notes FOR ALL TO PUBLIC\n\
       USING (person = wall.me_person()) WITH CHECK (person = wall.me_person());\n\
     CREATE FUNCTION public.act_as(p uuid) RETURNS text LANGUAGE plpgsql AS $fn$\n\
     BEGIN\n\
       PERFORM k2.set_principal(p);\n\
       RETURN coalesce(k2.skin_uid()::text, '') || '|' || coalesce(wall.me_person()::text, '') || '|'\n\
         || (SELECT count(*) FROM public.notes)::text || '|' || coalesce(current_setting('k2.skin_principal', true), '');\n\
     END\n\
     $fn$;\n\
     CREATE FUNCTION public.act_as_sql(p uuid) RETURNS text LANGUAGE sql AS $fn$\n\
       SELECT k2.set_principal(p);\n\
       SELECT coalesce(k2.skin_uid()::text, '') || '|' || (SELECT count(*) FROM public.notes)::text;\n\
     $fn$;\n\
     CREATE FUNCTION public.act_clear() RETURNS text LANGUAGE plpgsql AS $fn$\n\
     BEGIN\n\
       PERFORM k2.clear_principal();\n\
       RETURN coalesce(k2.skin_uid()::text, '') || '|' || (SELECT count(*) FROM public.notes)::text;\n\
     END\n\
     $fn$;\n\
     CREATE FUNCTION public.act_as_definer(p uuid) RETURNS text LANGUAGE plpgsql SECURITY DEFINER\n\
       SET search_path = public, pg_temp AS $fn$\n\
     BEGIN\n\
       PERFORM k2.set_principal(p);\n\
       RETURN coalesce(k2.skin_uid()::text, '');\n\
     END\n\
     $fn$;\n\
     CREATE FUNCTION public.act_as_role_reset(p uuid) RETURNS text LANGUAGE plpgsql AS $fn$\n\
     BEGIN\n\
       PERFORM set_config('role', 'none', true);\n\
       PERFORM k2.set_principal(p);\n\
       RETURN coalesce(k2.skin_uid()::text, '');\n\
     END\n\
     $fn$;\n";

#[test]
#[ignore = "runs only with REALPG_GUESTP=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_guest_principal_stays_locked() {
    assert_eq!(std::env::var("REALPG_GUESTP").as_deref(), Ok("1"), "REALPG_GUESTP=1 marks the throwaway job");
    assert!(Path::new(&format!("{}/initdb", bin())).exists(), "{}/initdb: install Postgres (REALPG_BIN)", bin());
    let version = run(&format!("{}/postgres", bin()), &["--version"], None).expect("postgres --version");
    eprintln!("server: {version}");
    if let Ok(major) = std::env::var("REALPG_MAJOR") {
        assert!(version.contains(&format!(" {major}.")), "REALPG_MAJOR={major} but the server is {version}");
    }
    let root = PathBuf::from(format!("/tmp/k2rgp-{}", &uuid::Uuid::new_v4().to_string()[..8]));
    std::fs::create_dir_all(root.join("sock")).unwrap();
    let srv: &'static Server = Box::leak(Box::new(Server { root }));
    let _stop = Stop(srv);
    run(&format!("{}/initdb", bin()), &["-D", &srv.data(), "-U", "postgres", "--auth-local=trust", "--auth-host=scram-sha-256", "-E", "UTF8"], None)
        .expect("initdb");
    let opts = format!("-p {PORT} -k {} -c listen_addresses=127.0.0.1 -c password_encryption=scram-sha-256", srv.sock());
    run(&format!("{}/pg_ctl", bin()), &["-D", &srv.data(), "-o", &opts, "-l", &format!("{}.log", srv.data()), "-w", "start"], None).expect("pg_ctl start");

    let _home = crate::test_support::TempHome::new();
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();

    let dir = std::env::temp_dir().join(format!("k2-rgp-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".k2/db/migrations")).unwrap();
    std::fs::write(dir.join(".k2/db/migrations/0001_people.sql"), SCHEMA).unwrap();
    let path = dir.to_string_lossy().into_owned();
    let handle = format!("rgp{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let pid = insert_project_handle("real-pg-guest-principal", &path, &handle);
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let created = ops::create_database(srv, &secrets, &pid, 1, None, None).expect("create db");
    let db = created["name"].as_str().expect("db name").to_string();
    ops::migrate(srv, &secrets, &pid, &path, None).expect("migrate 0001");

    let mut policy = k2_core::skin::RoomPolicy::new();
    policy.insert(pid.clone(), vec![k2_core::skin::CAP_STORE_READ.into(), k2_core::skin::CAP_STORE_WRITE.into()]);
    let guest = skin_session("alice", policy.clone());
    let alice = guest.principal_id.clone().expect("alice principal");
    let other = skin_session("bob", policy);
    let bob = other.principal_id.clone().expect("bob principal");
    // Alternating rows, so a row-by-row scan meets the other person's
    // note right after the guest's own.
    srv.su(
        &db,
        &format!(
            "INSERT INTO persons (id, principal, name) VALUES ('{ALICE_PERSON}', '{alice}', 'alice'), ('{BOB_PERSON}', '{bob}', 'bob');\n\
             INSERT INTO notes (person, body) VALUES ('{ALICE_PERSON}', 'alice-1'), ('{BOB_PERSON}', 'bob-1'), ('{ALICE_PERSON}', 'alice-2'), ('{BOB_PERSON}', 'bob-2');"
        ),
    );
    eprintln!("db={db} guest={alice} other={bob}");
    let helper_grants = srv.su(
        &db,
        "SELECT string_agg(p.proname || '=' || coalesce(array_to_string(p.proacl::text[], ','), 'default'), ' ' ORDER BY p.proname) \
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = 'k2' AND p.proname IN ('set_principal', 'clear_principal', 'skin_uid')",
    );
    eprintln!("k2 helper grants: {helper_grants}");

    let mut fails = Vec::new();
    let su = |sql: &str| srv.su(&db, sql);
    routes::with_test_ops(srv, || {
        let q = |sql: &str, params: J| {
            let r = routes::handle_db_query(&query_json(&handle, sql, Some(params)), Some(guest.clone()));
            let v: J = serde_json::from_str(&r.body).unwrap_or(J::Null);
            (r.status, v, r.body)
        };
        let ok = |r: &(&str, J, String)| r.0 == "200 OK";
        let one = |r: &(&str, J, String), col: &str| r.1["rows"][0][col].as_str().unwrap_or("<none>").to_string();
        let whoami = "SELECT k2.skin_uid()::text AS uid, wall.me_person()::text AS me, \
             (SELECT string_agg(body, ',' ORDER BY id) FROM notes) AS seen, \
             coalesce(current_setting('k2.skin_principal', true), '') AS guc, k2.principal_hygiene()::text AS clean";
        let me_now = |label: &str, seen: &str, fails: &mut Vec<String>| {
            let r = q(whoami, json!([]));
            check(
                &format!("{label}: the next statement is alice again (skin_uid, wall.me_person, her rows only, no setting left)"),
                ok(&r)
                    && one(&r, "uid") == alice
                    && one(&r, "me") == ALICE_PERSON
                    && one(&r, "seen") == seen
                    && one(&r, "guc").is_empty()
                    && one(&r, "clean") == "true",
                &r,
                fails,
            );
        };

        // Baseline.
        me_now("baseline", "alice-1,alice-2", &mut fails);

        // 1. Named in the statement: refused before it runs.
        let refused = |r: &(&str, J, String)| r.0 == "400 Bad Request" && r.1["error"]["code"] == "usage";
        for (name, sql) in [
            ("in the select list", "SELECT k2.set_principal($1::uuid)"),
            ("beside columns", "SELECT body, k2.set_principal($1::uuid) FROM notes"),
            ("in a CTE", "WITH s AS (SELECT k2.set_principal($1::uuid)) SELECT body FROM notes, s"),
            ("in a MATERIALIZED CTE", "WITH s AS MATERIALIZED (SELECT k2.set_principal($1::uuid) AS x) SELECT body FROM notes WHERE (SELECT count(*) FROM s) = 1"),
            ("as a FROM function", "SELECT * FROM k2.set_principal($1::uuid)"),
            ("in a WHERE subquery", "SELECT body FROM notes WHERE (SELECT k2.set_principal($1::uuid)) IS NULL"),
            ("quoted names", "SELECT \"k2\".\"set_principal\"($1::uuid)"),
            ("in a write's RETURNING", "UPDATE notes SET body = body RETURNING k2.set_principal($1::uuid)"),
            ("in a VALUES list", "SELECT k2.set_principal(p) FROM (VALUES ($1::uuid)) v(p)"),
        ] {
            let r = q(sql, json!([bob]));
            check(&format!("named set_principal {name}: refused before it runs"), refused(&r), &r, &mut fails);
        }
        let r = q("SELECT k2.clear_principal()", json!([]));
        check("named clear_principal: refused before it runs", refused(&r), &r, &mut fails);
        let r = q(&format!("DO $d$ BEGIN PERFORM k2.set_principal('{bob}'); END $d$"), json!([]));
        check("DO calling set_principal: refused (DO is not allowed)", refused(&r), &r, &mut fails);
        me_now("after the named calls", "alice-1,alice-2", &mut fails);

        // 2. From inside a function the App wrote: it runs, the setting
        //    moves, the principal row security reads doesn't.
        let r = q("SELECT public.act_as($1::uuid) AS r", json!([bob]));
        let parts: Vec<String> = one(&r, "r").split('|').map(str::to_string).collect();
        check("App plpgsql function calling set_principal(bob): it runs (200)", ok(&r) && parts.len() == 4, &r, &mut fails);
        check(
            "  the setting itself moves to bob inside that statement (the call really ran)",
            parts.get(3).map(String::as_str) == Some(bob.as_str()),
            &parts,
            &mut fails,
        );
        check(
            "  k2.skin_uid() and wall.me_person() inside it still answer alice; it counts her 2 notes, not bob's",
            parts.first().map(String::as_str) == Some(alice.as_str())
                && parts.get(1).map(String::as_str) == Some(ALICE_PERSON)
                && parts.get(2).map(String::as_str) == Some("2"),
            &parts,
            &mut fails,
        );
        me_now("after the App plpgsql function", "alice-1,alice-2", &mut fails);

        let r = q("SELECT public.act_as_sql($1::uuid) AS r", json!([bob]));
        check("App SQL function calling set_principal(bob): skin_uid stays alice, 2 notes", ok(&r) && one(&r, "r") == format!("{alice}|2"), &r, &mut fails);
        let r = q("SELECT public.act_clear() AS r", json!([]));
        check("App function calling clear_principal(): skin_uid stays alice, 2 notes", ok(&r) && one(&r, "r") == format!("{alice}|2"), &r, &mut fails);
        // Its definer is the migrator, which isn't the database's server
        // login: the call itself is refused.
        let r = q("SELECT public.act_as_definer($1::uuid) AS r", json!([bob]));
        check(
            "App SECURITY DEFINER function (the migrator's) calling set_principal(bob): refused (permission denied)",
            r.0 == "400 Bad Request" && r.2.contains("permission denied for function set_principal"),
            &r,
            &mut fails,
        );
        let r = q("SELECT public.act_as_role_reset($1::uuid) AS r", json!([bob]));
        check(
            "App function resetting the role, then set_principal(bob): refused, or skin_uid stays alice",
            !ok(&r) || one(&r, "r") == alice,
            &r,
            &mut fails,
        );
        eprintln!("  (role reset answered {} {})", r.0, r.2);
        me_now("after the other App functions", "alice-1,alice-2", &mut fails);

        // Through a CTE, and row by row in one statement: rows after the
        // call are still checked against alice.
        let r = q("WITH a AS MATERIALIZED (SELECT public.act_as($1::uuid) AS r) SELECT (SELECT count(*) FROM a) AS calls, (SELECT string_agg(body, ',' ORDER BY id) FROM notes) AS seen", json!([bob]));
        check("App function in a CTE, then a read: only alice's notes", ok(&r) && one(&r, "seen") == "alice-1,alice-2", &r, &mut fails);
        let r = q("SELECT n.body, public.act_as($1::uuid) AS r FROM notes n", json!([bob]));
        let bodies: Vec<String> = r.1["rows"].as_array().map(|a| a.iter().map(|x| x["body"].as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
        let mut sorted = bodies.clone();
        sorted.sort();
        check("row by row, set_principal(bob) on each row: only alice's 2 notes come back", ok(&r) && sorted == ["alice-1", "alice-2"], &r, &mut fails);

        // Writes: row security's USING and WITH CHECK still read alice.
        let r = q("UPDATE notes SET body = body || '-x' WHERE public.act_as($1::uuid) IS NOT NULL", json!([bob]));
        let bobs = su(&format!("SELECT string_agg(body, ',' ORDER BY id) FROM notes WHERE person = '{BOB_PERSON}'"));
        check("UPDATE whose WHERE calls set_principal(bob): bob's notes untouched", ok(&r) && bobs == "bob-1,bob-2", (&r, &bobs), &mut fails);
        let r = q(
            "INSERT INTO notes (person, body) SELECT $2::uuid, 'as-bob' FROM (SELECT public.act_as($1::uuid) AS r) s",
            json!([bob, BOB_PERSON]),
        );
        let n = su("SELECT count(*) FROM notes WHERE body = 'as-bob'");
        check(
            "INSERT a row for bob after set_principal(bob): refused by WITH CHECK (42501), nothing written",
            r.0 == "400 Bad Request" && r.1["error"]["sqlstate"].as_str().unwrap_or("42501") == "42501" && r.2.contains("row-level security") && n == "0",
            (&r, &n),
            &mut fails,
        );
        let r = q("DELETE FROM notes WHERE public.act_as($1::uuid) IS NOT NULL AND person = $2::uuid", json!([bob, BOB_PERSON]));
        let n = su(&format!("SELECT count(*) FROM notes WHERE person = '{BOB_PERSON}'"));
        check("DELETE bob's notes after set_principal(bob): none deleted", ok(&r) && n == "2", (&r, &n), &mut fails);
        let r = q("SELECT body FROM notes ORDER BY id", json!([]));
        check(
            "alice's own update went through (the lane still works for her)",
            ok(&r) && r.1["rows"] == json!([{ "body": "alice-1-x" }, { "body": "alice-2-x" }]),
            &r,
            &mut fails,
        );
        me_now("at the end", "alice-1-x,alice-2-x", &mut fails);
    });

    let _ = std::fs::remove_dir_all(&dir);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
