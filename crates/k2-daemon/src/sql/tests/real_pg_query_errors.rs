//! Real Postgres 17: `POST /cli/db/query` answers a statement Postgres
//! refuses with that refusal (400, its SQLSTATE, severity and the object
//! names Postgres gives), and the row cap counts the rows a statement
//! returns: a data-modifying CTE that changes one row returns it, a
//! refused `INSERT/UPDATE … RETURNING` is its refusal (never `row_cap`),
//! and a write that would return more than 5000 rows is still refused with
//! nothing written. The cases are a partner's field reports (1a–1d,
//! 2a–2c, 0.46.19) on a database shaped like theirs: synthetic rows, the
//! guest lane as the database's agent role with row security on.
//!
//! `#[ignore]`: it runs only where REALPG_QERR=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`: `initdb`, `pg_ctl`, `postgres`,
//! `psql`; default `/usr/lib/postgresql/17/bin`; a compute job may unpack
//! PGDG's packages and point there, as scripts/test/supa-compat-drills.sh
//! does), as an ordinary user. It makes its own throwaway server under
//! `/tmp` on port 5467 (K2's band, never the box's own). K2's create,
//! migrate and guest-query paths run unchanged; only `SystemOps` points at
//! the throwaway server.
//!
//! Run: `REALPG_QERR=1 cargo test -p k2-daemon --lib real_pg_query_errors -- --ignored --nocapture --test-threads=1`
//! with every K2_* variable cleared. Every check prints PASS/FAIL; the
//! test fails if any did.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value as J};

use super::*;
use crate::sql::sysops::{RealSystemOps, SystemOps};

const PORT: u16 = 5467;
const OBLIGATION: &str = "00000000-0000-4000-8000-000000000092";
const MATTER: &str = "00000000-0000-4000-8000-000000000051";
const SANDBOX_REFUSAL: &str = "matters.sandbox: only a person with an admin grant may change it";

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

/// The App's schema: row security on every table, a trigger that refuses
/// a column change with SQLSTATE 42501, an INSERT policy with WITH CHECK,
/// a CHECK constraint and a NOT NULL column.
const SCHEMA: &str = "CREATE TABLE obligations (\n\
       id uuid PRIMARY KEY DEFAULT gen_random_uuid(),\n\
       owner uuid NOT NULL,\n\
       title_override text\n\
     );\n\
     ALTER TABLE obligations ENABLE ROW LEVEL SECURITY;\n\
     CREATE POLICY obligations_own ON obligations FOR ALL TO PUBLIC\n\
       USING (owner = k2.skin_uid()) WITH CHECK (owner = k2.skin_uid());\n\
     CREATE TABLE matters (\n\
       job_id uuid PRIMARY KEY,\n\
       owner uuid NOT NULL,\n\
       sandbox boolean NOT NULL DEFAULT true\n\
     );\n\
     ALTER TABLE matters ENABLE ROW LEVEL SECURITY;\n\
     CREATE POLICY matters_own ON matters FOR ALL TO PUBLIC\n\
       USING (owner = k2.skin_uid()) WITH CHECK (owner = k2.skin_uid());\n\
     CREATE FUNCTION matters_guard() RETURNS trigger LANGUAGE plpgsql AS $fn$\n\
     BEGIN\n\
       IF NEW.sandbox IS DISTINCT FROM OLD.sandbox THEN\n\
         RAISE EXCEPTION 'matters.sandbox: only a person with an admin grant may change it' USING ERRCODE = '42501';\n\
       END IF;\n\
       RETURN NEW;\n\
     END\n\
     $fn$;\n\
     CREATE TRIGGER matters_guard BEFORE UPDATE ON matters FOR EACH ROW EXECUTE FUNCTION matters_guard();\n\
     CREATE TABLE wall_grants (\n\
       id uuid PRIMARY KEY DEFAULT gen_random_uuid(),\n\
       wall text NOT NULL,\n\
       is_home boolean NOT NULL,\n\
       person_id uuid NOT NULL,\n\
       level text NOT NULL CHECK (level IN ('view', 'edit')),\n\
       reason text NOT NULL,\n\
       granted_by uuid NOT NULL,\n\
       granted_at timestamptz NOT NULL\n\
     );\n\
     ALTER TABLE wall_grants ENABLE ROW LEVEL SECURITY;\n\
     CREATE POLICY wall_grants_read ON wall_grants FOR SELECT TO PUBLIC USING (person_id = k2.skin_uid());\n\
     CREATE POLICY wall_grants_add ON wall_grants FOR INSERT TO PUBLIC\n\
       WITH CHECK (person_id = k2.skin_uid() AND wall <> 'admin');\n\
     CREATE TABLE vault (id int PRIMARY KEY, v text NOT NULL);\n\
     ALTER TABLE vault ENABLE ROW LEVEL SECURITY;\n\
     INSERT INTO vault (id, v) VALUES (1, 'S3CRET-TOKEN-4471');\n\
     CREATE TABLE notes (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), body text NOT NULL);\n\
     ALTER TABLE notes ENABLE ROW LEVEL SECURITY;\n\
     CREATE POLICY notes_all ON notes FOR ALL TO PUBLIC USING (true) WITH CHECK (true);\n\
     CREATE TABLE audit (note text NOT NULL, secret text NOT NULL, CHECK (length(note) < 10));\n\
     CREATE FUNCTION notes_audit() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = public AS $fn$\n\
     BEGIN\n\
       INSERT INTO audit (note, secret) SELECT NEW.body, v FROM vault WHERE id = 1;\n\
       RETURN NEW;\n\
     END\n\
     $fn$;\n\
     CREATE TRIGGER notes_audit AFTER INSERT ON notes FOR EACH ROW EXECUTE FUNCTION notes_audit();\n\
     CREATE FUNCTION raise_with_hint(t text) RETURNS int LANGUAGE plpgsql SECURITY DEFINER SET search_path = public AS $fn$\n\
     DECLARE s text;\n\
     BEGIN\n\
       SELECT v INTO s FROM vault WHERE id = 1;\n\
       RAISE EXCEPTION 'refused' USING HINT = 'for ' || t || ' ask ' || s;\n\
     END\n\
     $fn$;\n";

/// The row a guest can't read (row security on `vault`, no policy), which
/// the App's definer code puts into DETAIL and HINT.
const HIDDEN: &str = "S3CRET-TOKEN-4471";

#[test]
#[ignore = "runs only with REALPG_QERR=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_query_errors_and_row_cap() {
    assert_eq!(std::env::var("REALPG_QERR").as_deref(), Ok("1"), "REALPG_QERR=1 marks the throwaway job");
    assert!(Path::new(&format!("{}/initdb", bin())).exists(), "{}/initdb: install Postgres (REALPG_BIN)", bin());
    let version = run(&format!("{}/postgres", bin()), &["--version"], None).expect("postgres --version");
    eprintln!("server: {version}");
    if let Ok(major) = std::env::var("REALPG_MAJOR") {
        assert!(version.contains(&format!(" {major}.")), "REALPG_MAJOR={major} but the server is {version}");
    }
    let root = PathBuf::from(format!("/tmp/k2rqe-{}", &uuid::Uuid::new_v4().to_string()[..8]));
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

    let dir = std::env::temp_dir().join(format!("k2-rqe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".k2/db/migrations")).unwrap();
    std::fs::write(dir.join(".k2/db/migrations/0001_title.sql"), SCHEMA).unwrap();
    let path = dir.to_string_lossy().into_owned();
    let handle = format!("rqe{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let pid = insert_project_handle("real-pg-query-errors", &path, &handle);
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let created = ops::create_database(srv, &secrets, &pid, 1, None, None).expect("create db");
    let db = created["name"].as_str().expect("db name").to_string();
    ops::migrate(srv, &secrets, &pid, &path, None).expect("migrate 0001");

    let mut policy = k2_core::skin::RoomPolicy::new();
    policy.insert(pid.clone(), vec![k2_core::skin::CAP_STORE_READ.into(), k2_core::skin::CAP_STORE_WRITE.into()]);
    let guest = skin_session("rachel", policy);
    let me = guest.principal_id.clone().expect("principal");
    srv.su(
        &db,
        &format!(
            "INSERT INTO obligations (id, owner, title_override) VALUES ('{OBLIGATION}', '{me}', 'kept');\n\
             INSERT INTO matters (job_id, owner) VALUES ('{MATTER}', '{me}');"
        ),
    );
    eprintln!("db={db} guest={me}");

    let mut fails = Vec::new();
    let count = |sql: &str| srv.su(&db, sql);
    let leaks = |body: &str| -> Vec<String> {
        [db.as_str(), "_migrator", "_agent", "k2_principal_lock", "k2_guest_", "SET ROLE", "psql", "statement_timeout", "row cap"]
            .into_iter()
            .filter(|l| body.contains(*l))
            .map(str::to_string)
            .collect()
    };
    routes::with_test_ops(srv, || {
        let q = |sql: &str, params: J| {
            let r = routes::handle_db_query(&query_json(&handle, sql, Some(params)), Some(guest.clone()));
            let v: J = serde_json::from_str(&r.body).unwrap_or(J::Null);
            (r.status, v, r.body)
        };
        // A refusal: 400, code engine (kept for clients that read it), the
        // SQLSTATE and severity beside it, no row values (no DETAIL).
        let refused = |(status, v, body): &(&str, J, String), state: &str, hint: &str| {
            *status == "400 Bad Request"
                && v["ok"] == false
                && v["error"]["code"] == "engine"
                && v["error"]["sqlstate"] == state
                && v["error"]["severity"] == "ERROR"
                && v["error"]["hint"] == hint
                && v["error"].get("detail").is_none()
                && leaks(body).is_empty()
        };

        // 1a. A data-modifying CTE that changes one row returns it.
        let sql_1a = format!(
            "WITH u AS (UPDATE obligations SET title_override = title_override WHERE id = '{OBLIGATION}' RETURNING 1) SELECT count(*) FROM u"
        );
        let r = q(&sql_1a, json!([]));
        check("1a: a data-modifying CTE changing one row: 200, count 1", r.0 == "200 OK" && r.1["rows"] == json!([{ "count": 1 }]) && r.1["rowCount"] == 1, &r, &mut fails);
        let r = q(
            "WITH u AS (UPDATE obligations SET title_override = 'via cte' WHERE id = $1::uuid RETURNING id) SELECT id FROM u",
            json!([OBLIGATION]),
        );
        let now = count(&format!("SELECT title_override FROM obligations WHERE id = '{OBLIGATION}'"));
        check(
            "1a: the CTE's write is applied and its row returned (with a param)",
            r.0 == "200 OK" && r.1["rows"] == json!([{ "id": OBLIGATION }]) && now == "via cte",
            (&r, &now),
            &mut fails,
        );
        // 1b. The control: a plain UPDATE … RETURNING.
        let r = q(&format!("UPDATE obligations SET title_override = title_override WHERE id = '{OBLIGATION}' RETURNING id"), json!([]));
        check("1b: plain UPDATE … RETURNING: 200, one row", r.0 == "200 OK" && r.1["rows"] == json!([{ "id": OBLIGATION }]) && r.1["rowCount"] == 1, &r, &mut fails);

        // 1c. UPDATE … RETURNING a trigger refuses: the refusal, not row_cap.
        let r = q(&format!("UPDATE matters SET sandbox = false WHERE job_id = '{MATTER}' RETURNING job_id"), json!([]));
        let sandbox = count(&format!("SELECT sandbox FROM matters WHERE job_id = '{MATTER}'"));
        check("1c: UPDATE … RETURNING refused by a trigger: 400, 42501, its message, nothing written", refused(&r, "42501", SANDBOX_REFUSAL) && sandbox == "t", (&r, &sandbox), &mut fails);
        let r = q("WITH u AS (UPDATE matters SET sandbox = false WHERE job_id = $1::uuid RETURNING job_id) SELECT * FROM u", json!([MATTER]));
        check("1c: the same refusal through a data-modifying CTE", refused(&r, "42501", SANDBOX_REFUSAL), &r, &mut fails);

        // 1d. INSERT … RETURNING row security refuses (WITH CHECK).
        let insert_admin = format!(
            "INSERT INTO wall_grants (wall, is_home, person_id, level, reason, granted_by, granted_at) VALUES ('admin', false, '{me}', 'edit', 'x', '{me}', now())"
        );
        let rls = "new row violates row-level security policy for table \"wall_grants\"";
        let r = q(&format!("{insert_admin} RETURNING 1"), json!([]));
        let n = count("SELECT count(*) FROM wall_grants");
        check("1d: INSERT … RETURNING refused by WITH CHECK: 400, 42501, its message, nothing written", refused(&r, "42501", rls) && n == "0", (&r, &n), &mut fails);

        // 2a–2c. The same refusals without RETURNING, and a schema mistake.
        let r = q(&format!("UPDATE matters SET sandbox = false WHERE job_id = '{MATTER}'"), json!([]));
        check("2a: trigger RAISE … ERRCODE 42501: 400 with sqlstate 42501", refused(&r, "42501", SANDBOX_REFUSAL), &r, &mut fails);
        let r = q(&insert_admin, json!([]));
        check("2b: row security WITH CHECK: 400 with sqlstate 42501", refused(&r, "42501", rls), &r, &mut fails);
        let r = q("SELECT no_such_column FROM matters", json!([]));
        check("2c: undefined column: 400 with sqlstate 42703", refused(&r, "42703", "column \"no_such_column\" does not exist"), &r, &mut fails);

        // The object names Postgres gives ride along; DETAIL (row values) never.
        let r = q(
            &format!("INSERT INTO wall_grants (wall, is_home, person_id, level, reason, granted_by, granted_at) VALUES ('home', true, '{me}', 'bad', 'reason-text-7731', '{me}', now()) RETURNING id"),
            json!([]),
        );
        check(
            "a CHECK constraint: 23514 with table and constraint, no schema, no row values",
            refused(&r, "23514", "new row for relation \"wall_grants\" violates check constraint \"wall_grants_level_check\"")
                && r.1["error"].get("schema").is_none()
                && r.1["error"]["table"] == "wall_grants"
                && r.1["error"]["constraint"] == "wall_grants_level_check"
                && !r.2.contains("reason-text-7731"),
            &r,
            &mut fails,
        );
        let r = q(
            &format!("INSERT INTO wall_grants (wall, is_home, person_id, level, reason, granted_by, granted_at) VALUES ('home', true, '{me}', 'view', NULL, '{me}', now())"),
            json!([]),
        );
        check(
            "NOT NULL: 23502 with the column",
            refused(&r, "23502", "null value in column \"reason\" of relation \"wall_grants\" violates not-null constraint")
                && r.1["error"]["table"] == "wall_grants"
                && r.1["error"]["column"] == "reason",
            &r,
            &mut fails,
        );
        let r = q("INSERT INTO obligations (id, owner) VALUES ($1::uuid, $2::uuid) RETURNING id", json!([OBLIGATION, me]));
        check(
            "unique: 23505 with the constraint, no key values",
            refused(&r, "23505", "duplicate key value violates unique constraint \"obligations_pkey\"")
                && r.1["error"]["constraint"] == "obligations_pkey"
                && !r.2.contains("Key ("),
            &r,
            &mut fails,
        );

        // DETAIL and HINT never reach the fields (Steward's L1–L5). The
        // App's definer trigger copies the guest's note and a row the guest
        // can't read into a CHECKed table: DETAIL holds both, and a note
        // ending in a line that looks like psql's own name line must not
        // turn the hidden value into a field.
        let r = q("SELECT count(*) AS n FROM vault", json!([]));
        check("setup: the guest reads no vault rows", r.0 == "200 OK" && r.1["rows"] == json!([{ "n": 0 }]), &r, &mut fails);
        let check_msg = "new row for relation \"audit\" violates check constraint \"audit_note_check\"";
        let no_hidden = |r: &(&str, J, String)| !r.2.contains(HIDDEN);
        for (name, sql) in [
            ("L1: a plain write", "INSERT INTO notes (body) VALUES ($1)"),
            ("L2: with RETURNING", "INSERT INTO notes (body) VALUES ($1) RETURNING id"),
            ("L3: through a data-modifying CTE", "WITH n AS (INSERT INTO notes (body) VALUES ($1) RETURNING id) SELECT count(*) FROM n"),
        ] {
            let r = q(sql, json!(["aaaaaaaaaaaa\nTABLE NAME:  "]));
            check(
                &format!("{name}: a DETAIL line shaped like TABLE NAME: the real table, never the hidden row"),
                refused(&r, "23514", check_msg) && r.1["error"]["table"] == "audit" && r.1["error"]["constraint"] == "audit_note_check" && no_hidden(&r),
                &r,
                &mut fails,
            );
        }
        let r = q("INSERT INTO notes (body) VALUES ($1)", json!(["aaaaaaaaaaaa\nCOLUMN NAME:  "]));
        check(
            "L4: a DETAIL line shaped like COLUMN NAME (a CHECK sets no column): no column, never the hidden row",
            refused(&r, "23514", check_msg) && r.1["error"].get("column").is_none() && no_hidden(&r),
            &r,
            &mut fails,
        );
        let r = q("SELECT raise_with_hint($1)", json!(["x\nCONSTRAINT NAME:  "]));
        check(
            "L5: an App's RAISE … USING HINT with a CONSTRAINT NAME line: no constraint, never the hidden row",
            refused(&r, "P0001", "refused") && r.1["error"].get("constraint").is_none() && no_hidden(&r),
            &r,
            &mut fails,
        );
        let n = count("SELECT count(*) FROM notes");
        check("L1–L4 wrote nothing", n == "0", &n, &mut fails);

        // The cap still refuses a write that would return over 5000 rows,
        // and writes nothing; at 5000 it answers.
        let r = q(
            "INSERT INTO obligations (owner, title_override) SELECT $1::uuid, 'bulk' FROM generate_series(1, 5001) RETURNING id",
            json!([me]),
        );
        let n = count("SELECT count(*) FROM obligations WHERE title_override = 'bulk'");
        check("cap: INSERT … RETURNING 5001 rows: 409 row_cap, nothing written", r.0 == "409 Conflict" && r.1["error"]["code"] == "row_cap" && n == "0", (&r.0, &r.1["error"], &n), &mut fails);
        let r = q(
            "WITH i AS (INSERT INTO obligations (owner, title_override) SELECT $1::uuid, 'bulk-cte' FROM generate_series(1, 5001) RETURNING id) SELECT id FROM i",
            json!([me]),
        );
        let n = count("SELECT count(*) FROM obligations WHERE title_override = 'bulk-cte'");
        check("cap: a CTE returning 5001 rows: 409 row_cap, nothing written", r.0 == "409 Conflict" && r.1["error"]["code"] == "row_cap" && n == "0", (&r.0, &r.1["error"], &n), &mut fails);
        let r = q(
            "INSERT INTO obligations (owner, title_override) SELECT $1::uuid, 'bulk-5000' FROM generate_series(1, 5000) RETURNING id",
            json!([me]),
        );
        let n = count("SELECT count(*) FROM obligations WHERE title_override = 'bulk-5000'");
        check("cap: exactly 5000 rows answers", r.0 == "200 OK" && r.1["rowCount"] == 5000 && n == "5000", (&r.0, &r.1["rowCount"], &n), &mut fails);
        let r = q(
            "WITH i AS (INSERT INTO obligations (owner, title_override) SELECT $1::uuid, 'bulk-count' FROM generate_series(1, 5001) RETURNING id) SELECT count(*) AS n FROM i",
            json!([me]),
        );
        let n = count("SELECT count(*) FROM obligations WHERE title_override = 'bulk-count'");
        check(
            "cap counts returned rows: a CTE writing 5001 rows that returns one row answers",
            r.0 == "200 OK" && r.1["rows"] == json!([{ "n": 5001 }]) && n == "5001",
            (&r.0, &r.1, &n),
            &mut fails,
        );

        // The rows doors keep their answers (they now read the same report).
        let r = routes::handle_dump_insert_gated(
            json!({"workspace": handle, "table": "wall_grants",
                "row": {"wall": "admin", "is_home": false, "person_id": me, "level": "edit", "reason": "x", "granted_by": me, "granted_at": "2026-12-01T00:00:00Z"}})
            .to_string()
            .as_bytes(),
            Some(guest.clone()),
        );
        let v: J = serde_json::from_str(&r.body).unwrap_or(J::Null);
        check("rows door: the same refusal stays 400 usage with the message", r.status == "400 Bad Request" && v["error"]["code"] == "usage" && v["error"]["hint"] == rls, (&r.status, &r.body), &mut fails);
    });

    let _ = std::fs::remove_dir_all(&dir);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
