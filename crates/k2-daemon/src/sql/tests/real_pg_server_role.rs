//! Real Postgres: `k2.set_principal(uuid)` / `k2.clear_principal()` are the
//! App server's own lane. Only the database's server login (`{db}_agent`,
//! and an App's own login from `k2 app db connect` on a database its
//! workspace owns, which inherits it) may run them, and `k2.skin_uid()`
//! answers the `k2.skin_principal` setting only for a session whose login
//! holds that grant. Any other login gets the lock's principal or NULL.
//!
//! `#[ignore]`: it runs only where REALPG_SRVROLE=1 is set, with a Postgres
//! server's binaries (`REALPG_BIN`: `initdb`, `pg_ctl`, `postgres`, `psql`;
//! default `/usr/lib/postgresql/17/bin`; scripts/test/supa-compat-drills.sh
//! unpacks PGDG's packages when a node has none), as an ordinary user.
//!
//! It makes its own throwaway server under `/tmp` on port 5471 (K2's band,
//! never the box's own). K2's own create, migrate, grant, App-role,
//! guest-query and boot-seal paths run unchanged; only `SystemOps` points
//! at the throwaway server. Every other login's SQL runs over the socket
//! as that role, as it would on its own DSN.
//!
//! Checked:
//! - the catalog: the two functions' EXECUTE is the server login's only;
//! - non-server logins (another workspace's login, an App's login on a
//!   granted database, the migrator) can't choose the principal: the
//!   functions are refused and `k2.skin_uid()` doesn't follow their setting;
//! - the server login's lane and an App's own login on its workspace's
//!   database work end to end; the brokered guest lane is unchanged;
//! - a database set up by 0.47.2: the boot pass and migrate each bring it
//!   to the new rule, change nothing else, and a second run changes nothing;
//! - each half (the grants, the `k2.skin_uid()` check) holds on its own;
//! - an App migration that defines K2's helpers itself ends with K2's back,
//!   and with no other grantee;
//! - a missing server login: the setup still runs (seal included), grants
//!   to no one, and says so on the boot pass line;
//! - the restore's canned install (`k2_db::install_sql`) grants the server
//!   login and no one else.
//!
//! Run: `REALPG_SRVROLE=1 cargo test -p k2-daemon --lib real_pg_server_role -- --ignored --nocapture --test-threads=1`
//! with every K2_* variable cleared. Every check prints PASS/FAIL; the test
//! fails if any did.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::sql::sysops::{RealSystemOps, SystemOps};

const PORT: u16 = 5471;

fn bin() -> String {
    std::env::var("REALPG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/17/bin".into())
}

fn run(prog: &str, args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Result<String, String> {
    let mut e: Vec<(&str, &str)> = vec![("PSQLRC", "/dev/null"), ("LC_ALL", "C")];
    e.extend_from_slice(env);
    let out = RealSystemOps.run_cmd(prog, args, &e, stdin)?;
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
    /// A script as `role` over the socket (trust): one session, the rows
    /// of every statement, one per line.
    fn script(&self, role: &str, db: &str, sql: &str) -> Result<Vec<String>, String> {
        let p = PORT.to_string();
        let out = run(
            &format!("{}/psql", bin()),
            &["-X", "-q", "-tA", "-h", &self.sock(), "-p", &p, "-U", role, "-d", db, "-v", "ON_ERROR_STOP=1"],
            &[],
            Some(sql.as_bytes()),
        )?;
        Ok(out.lines().map(str::to_string).collect())
    }
    fn su(&self, db: &str, sql: &str) -> Vec<String> {
        self.script("postgres", db, sql).unwrap_or_else(|e| panic!("superuser SQL failed: {e}\n{sql}"))
    }
}

struct Stop(&'static Server);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = run(&format!("{}/pg_ctl", bin()), &["-D", &self.0.data(), "-m", "immediate", "-w", "stop"], &[], None);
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
        run(&format!("{}/psql", bin()), &full, &[], stdin)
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

/// `k2.skin_uid()` as 0.46.18 to 0.47.2 installed it: the lock (owner
/// checked), else the setting, whoever set it.
const SKIN_UID_0472: &str = r#"CREATE OR REPLACE FUNCTION k2.skin_uid() RETURNS uuid
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $k2fn$
DECLARE
  rel oid;
  locked uuid;
BEGIN
  BEGIN
    rel := 'pg_temp.k2_principal_lock'::regclass;
  EXCEPTION
    WHEN undefined_table OR invalid_schema_name THEN
      rel := NULL;
  END;
  IF rel IS NOT NULL AND EXISTS (
    SELECT 1 FROM pg_catalog.pg_class c
    WHERE c.oid = rel
      AND c.relpersistence = 't'
      AND c.relowner = (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = current_user)
  ) THEN
    SELECT l.id INTO locked FROM pg_temp.k2_principal_lock l LIMIT 1;
    IF FOUND THEN
      RETURN locked;
    END IF;
  END IF;
  RETURN nullif(current_setting('k2.skin_principal', true), '')::uuid;
END;
$k2fn$;
"#;

/// The grants 0.47.2 left on the two functions: EXECUTE for PUBLIC, none
/// for the server login by name.
fn grants_0472(agent: &str) -> String {
    format!(
        "GRANT EXECUTE ON FUNCTION k2.set_principal(uuid) TO PUBLIC;\n\
         GRANT EXECUTE ON FUNCTION k2.clear_principal() TO PUBLIC;\n\
         REVOKE EXECUTE ON FUNCTION k2.set_principal(uuid) FROM \"{agent}\";\n\
         REVOKE EXECUTE ON FUNCTION k2.clear_principal() FROM \"{agent}\";\n"
    )
}

/// Everything in the database a boot pass or migrate could touch, one line
/// each (as `real_pg_lock`'s), with the named `k2` functions left out.
fn snapshot(srv: &Server, db: &str, skip_fns: &[&str]) -> Vec<String> {
    let skip = if skip_fns.is_empty() {
        "''".to_string()
    } else {
        skip_fns.iter().map(|f| format!("'{f}'")).collect::<Vec<_>>().join(", ")
    };
    srv.su(
        db,
        &format!(
            "SELECT x FROM (\n\
             SELECT 'rel ' || n.nspname || '.' || c.relname || ' ' || c.relkind::text || ' ' || pg_get_userbyid(c.relowner) || ' ' \
               || coalesce(c.relacl::text, '-') || ' rls=' || c.relrowsecurity || ' force=' || c.relforcerowsecurity AS x\n\
               FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace\n\
               WHERE n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema'\n\
             UNION ALL\n\
             SELECT 'pol ' || polrelid::regclass::text || ' ' || polname || ' ' || polcmd::text || ' ' || polpermissive::text || ' ' \
               || coalesce(pg_get_expr(polqual, polrelid), '-') || ' ' || coalesce(pg_get_expr(polwithcheck, polrelid), '-') || ' ' \
               || (SELECT string_agg(CASE WHEN r = 0 THEN 'public' ELSE pg_get_userbyid(r) END, ',' ORDER BY 1) FROM unnest(polroles) r)\n\
               FROM pg_policy\n\
             UNION ALL\n\
             SELECT 'fn ' || n.nspname || '.' || p.proname || '(' || pg_get_function_identity_arguments(p.oid) || ') ' \
               || pg_get_userbyid(p.proowner) || ' ' || coalesce(p.proacl::text, '-') || ' def=' || p.prosecdef || ' ' \
               || coalesce(array_to_string(p.proconfig, ','), '-') || ' ' || md5(p.prosrc)\n\
               FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace\n\
               WHERE n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema'\n\
                 AND NOT (n.nspname = 'k2' AND p.proname IN ({skip}))\n\
             UNION ALL\n\
             SELECT 'nsp ' || nspname || ' ' || pg_get_userbyid(nspowner) || ' ' || coalesce(nspacl::text, '-')\n\
               FROM pg_namespace WHERE nspname NOT LIKE 'pg\\_%' AND nspname <> 'information_schema'\n\
             UNION ALL\n\
             SELECT 'db ' || datname || ' ' || pg_get_userbyid(datdba) || ' ' || coalesce(datacl::text, '-')\n\
               FROM pg_database WHERE datname = current_database()\n\
             UNION ALL\n\
             SELECT 'mem ' || pg_get_userbyid(roleid) || '>' || pg_get_userbyid(member) || ' ' || admin_option FROM pg_auth_members\n\
             UNION ALL\n\
             SELECT 'rows ' || count(*) || ' ' || md5(coalesce(string_agg(t::text, ',' ORDER BY t::text), '')) FROM notes t\n\
             ) s ORDER BY x;"
        ),
    )
}

/// The EXECUTE grantees of one `k2` function, sorted (`public` for PUBLIC).
fn grantees(srv: &Server, db: &str, func: &str) -> Vec<String> {
    let rows = srv.su(
        db,
        &format!(
            "SELECT coalesce(string_agg(CASE WHEN a.grantee = 0 THEN 'public' ELSE pg_get_userbyid(a.grantee) END, ',' \
               ORDER BY CASE WHEN a.grantee = 0 THEN 'public' ELSE pg_get_userbyid(a.grantee) END), 'default') \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             LEFT JOIN LATERAL aclexplode(p.proacl) a ON a.privilege_type = 'EXECUTE' \
             WHERE n.nspname = 'k2' AND p.proname = '{func}';"
        ),
    );
    rows.join("").split(',').map(str::to_string).collect()
}

/// A setting made without set_principal: session level, SET, and SET LOCAL
/// in a transaction. Lines: the set_config echo, then skin_uid and the row
/// count after each, then hygiene (false: the setting is there).
fn other_ways(target: &str, alt: &str) -> String {
    format!(
        "SELECT set_config('k2.skin_principal', '{target}', false);\n\
         SELECT coalesce(k2.skin_uid()::text, 'none');\n\
         SELECT count(*) FROM notes;\n\
         SET k2.skin_principal = '{target}';\n\
         SELECT coalesce(k2.skin_uid()::text, 'none');\n\
         BEGIN;\n\
         SET LOCAL k2.skin_principal = '{alt}';\n\
         SELECT coalesce(k2.skin_uid()::text, 'none');\n\
         SELECT count(*) FROM notes;\n\
         COMMIT;\n\
         SELECT k2.principal_hygiene();\n"
    )
}

fn ignored(target: &str) -> Vec<String> {
    [target, "none", "0", "none", "none", "0", "f"].iter().map(|s| s.to_string()).collect()
}

/// The server lane as a BFF pool runs it: checkout clear + hygiene, then
/// one request's transaction.
fn bff_request(principal: &str) -> String {
    format!(
        "SELECT 1 FROM (SELECT k2.clear_principal()) s;\n\
         SELECT k2.principal_hygiene();\n\
         BEGIN;\n\
         SELECT 1 FROM (SELECT k2.set_principal('{principal}')) s;\n\
         SELECT k2.skin_uid();\n\
         SELECT string_agg(body, ',' ORDER BY id) FROM notes;\n\
         COMMIT;\n\
         SELECT k2.principal_hygiene();\n\
         SELECT coalesce(k2.skin_uid()::text, 'none');\n"
    )
}

fn bff_ok(principal: &str, body: &str) -> Vec<String> {
    ["1", "t", "1", principal, body, "t", "none"].iter().map(|s| s.to_string()).collect()
}

fn denied(out: &Result<Vec<String>, String>, func: &str) -> bool {
    out.as_ref().err().is_some_and(|e| e.contains(&format!("permission denied for function {func}")))
}

#[test]
#[ignore = "runs only with REALPG_SRVROLE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_principal_helpers_are_the_server_logins() {
    assert_eq!(std::env::var("REALPG_SRVROLE").as_deref(), Ok("1"), "REALPG_SRVROLE=1 marks the throwaway job");
    assert!(Path::new(&format!("{}/initdb", bin())).exists(), "{}/initdb: install Postgres (REALPG_BIN)", bin());
    let version = run(&format!("{}/postgres", bin()), &["--version"], &[], None).expect("postgres --version");
    eprintln!("server: {version}");
    if let Ok(major) = std::env::var("REALPG_MAJOR") {
        assert!(version.contains(&format!(" {major}.")), "REALPG_MAJOR={major} but the server is {version}");
    }
    let root = PathBuf::from(format!("/tmp/k2rsr-{}", &uuid::Uuid::new_v4().to_string()[..8]));
    std::fs::create_dir_all(root.join("sock")).unwrap();
    let srv: &'static Server = Box::leak(Box::new(Server { root }));
    let _stop = Stop(srv);
    run(&format!("{}/initdb", bin()), &["-D", &srv.data(), "-U", "postgres", "--auth-local=trust", "--auth-host=scram-sha-256", "-E", "UTF8"], &[], None)
        .expect("initdb");
    let opts = format!("-p {PORT} -k {} -c listen_addresses=127.0.0.1 -c password_encryption=scram-sha-256", srv.sock());
    run(&format!("{}/pg_ctl", bin()), &["-D", &srv.data(), "-o", &opts, "-l", &format!("{}.log", srv.data()), "-w", "start"], &[], None).expect("pg_ctl start");

    let _home = crate::test_support::TempHome::new();
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();

    // Workspace A's database: notes by `k2.skin_uid()` (the study page's
    // own example policy). Workspace R holds a read grant on it.
    let dir = std::env::temp_dir().join(format!("k2-rsr-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".k2/db/migrations")).unwrap();
    std::fs::write(
        dir.join(".k2/db/migrations/0001_notes.sql"),
        "CREATE TABLE notes (id serial PRIMARY KEY, owner uuid NOT NULL, body text NOT NULL);\n\
         ALTER TABLE notes ENABLE ROW LEVEL SECURITY;\n\
         CREATE POLICY notes_own ON notes FOR ALL TO PUBLIC USING (owner = k2.skin_uid()) WITH CHECK (owner = k2.skin_uid());\n",
    )
    .unwrap();
    let path = dir.to_string_lossy().into_owned();
    let handle = format!("rsr{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let pid = insert_project_handle("real-pg-server-role", &path, &handle);
    let reader_dir = std::env::temp_dir().join(format!("k2-rsr-r-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&reader_dir).unwrap();
    let reader_pid = insert_project_handle("real-pg-server-role-reader", &reader_dir.to_string_lossy(), &format!("{handle}r"));
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let created = ops::create_database(srv, &secrets, &pid, 1, None, None).expect("create db");
    let db = created["name"].as_str().expect("db name").to_string();
    ops::migrate(srv, &secrets, &pid, &path, None).expect("migrate 0001");
    ops::grant_access(srv, &secrets, None, &db, &reader_pid, "read", false, &[]).expect("grant read");
    let reader = ops::default_agent_role(&reader_pid);
    let agent = format!("{db}_agent");
    let migrator = format!("{db}_migrator");
    assert_eq!(ops::server_login_for(&db), agent);
    assert_ne!(reader, agent, "the reader is another workspace's login");

    // The App's own roles as `k2 app db connect` makes them: on its
    // workspace's database (inherits the server login), and an App of the
    // reader's workspace on the granted database (inherits the grantee).
    let app_group = format!("{db}_app_srvapp");
    let app_login = format!("{app_group}__g1");
    srv.su("postgres", &ops::app_roles_sql(&db, &app_group, &app_login, "rsr-app-pass-1", &agent));
    let other_group = format!("{db}_app_otherapp");
    let other_login = format!("{other_group}__g1");
    srv.su("postgres", &ops::app_roles_sql(&db, &other_group, &other_login, "rsr-app-pass-2", &reader));

    let mut policy = k2_core::skin::RoomPolicy::new();
    policy.insert(pid.clone(), vec![k2_core::skin::CAP_STORE_READ.into(), k2_core::skin::CAP_STORE_WRITE.into()]);
    let alice = skin_session("alice", policy.clone());
    let bob = skin_session("bob", policy);
    let a_id = alice.principal_id.clone().expect("alice");
    let b_id = bob.principal_id.clone().expect("bob");
    srv.su(&db, &format!("INSERT INTO notes (owner, body) VALUES ('{a_id}', 'alice note'), ('{b_id}', 'bob note');"));
    eprintln!("db={db} server={agent} reader={reader} app={app_login} other_app={other_login} alice={a_id} bob={b_id}");

    let mut fails = Vec::new();

    // Everything a fixed database must answer, checked after create and
    // again after each migration path.
    let fixed = |label: &str, fails: &mut Vec<String>| {
        for f in ["set_principal", "clear_principal"] {
            let g = grantees(srv, &db, f);
            check(
                &format!("{label}: {f} EXECUTE is postgres (owner) and the server login only, never PUBLIC"),
                g == vec![agent.clone(), "postgres".to_string()] || g == vec!["postgres".to_string(), agent.clone()],
                &g,
                fails,
            );
        }
        let out = srv.script(&reader, &db, &format!("SELECT k2.set_principal('{b_id}');\n"));
        check(&format!("{label}: a non-server login can't run set_principal"), denied(&out, "set_principal"), &out, fails);
        let out = srv.script(&reader, &db, "SELECT k2.clear_principal();\n");
        check(&format!("{label}: a non-server login can't run clear_principal"), denied(&out, "clear_principal"), &out, fails);
        let out = srv.script(&reader, &db, &other_ways(&b_id, &a_id));
        check(
            &format!("{label}: a non-server login can't choose the principal"),
            out.as_ref().is_ok_and(|o| o == &ignored(&b_id)),
            &out,
            fails,
        );
        let out = srv.script(&agent, &db, &bff_request(&a_id));
        check(
            &format!("{label}: the server login's lane end to end (clear, hygiene, set_principal, her row only, clean after)"),
            out.as_ref().is_ok_and(|o| o == &bff_ok(&a_id, "alice note")),
            &out,
            fails,
        );
        let out = srv.script(&app_login, &db, &bff_request(&b_id));
        check(
            &format!("{label}: an App's own login on its workspace's database runs the same lane"),
            out.as_ref().is_ok_and(|o| o == &bff_ok(&b_id, "bob note")),
            &out,
            fails,
        );
    };

    // 1. A database made now.
    fixed("create", &mut fails);
    let out = srv.script(&other_login, &db, &format!("SELECT k2.set_principal('{b_id}');\n"));
    check("an App's login on a granted database can't run set_principal", denied(&out, "set_principal"), &out, &mut fails);
    let out = srv.script(&other_login, &db, &other_ways(&b_id, &a_id));
    check(
        "an App's login on a granted database can't choose the principal",
        out.as_ref().is_ok_and(|o| o == &ignored(&b_id)),
        &out,
        &mut fails,
    );
    let out = srv.script(&migrator, &db, &format!("SELECT k2.set_principal('{b_id}');\n"));
    check("the migrator can't run set_principal", denied(&out, "set_principal"), &out, &mut fails);
    let out = srv.script(
        &migrator,
        &db,
        &format!("SELECT set_config('k2.skin_principal', '{b_id}', false);\nSELECT coalesce(k2.skin_uid()::text, 'none');\n"),
    );
    check(
        "the migrator can't choose the principal",
        out.as_ref().is_ok_and(|o| o == &vec![b_id.clone(), "none".to_string()]),
        &out,
        &mut fails,
    );
    // The server login may still set the value with set_config (it is the
    // App's server; documented as its lane).
    let out = srv.script(
        &agent,
        &db,
        &format!("BEGIN;\nSELECT set_config('k2.skin_principal', '{a_id}', true);\nSELECT k2.skin_uid();\nSELECT string_agg(body, ',') FROM notes;\nCOMMIT;\n"),
    );
    check(
        "the server login: its own set_config counts too (its lane)",
        out.as_ref().is_ok_and(|o| o == &vec![a_id.clone(), a_id.clone(), "alice note".to_string()]),
        &out,
        &mut fails,
    );
    let out = srv.script(&agent, &db, "SELECT k2.set_principal('not-a-uuid');\n");
    check(
        "the server login: a username in place of the uuid errors (never degrades)",
        out.as_ref().err().is_some_and(|e| e.contains("invalid input syntax for type uuid")),
        &out,
        &mut fails,
    );

    // 2. The brokered guest lane: unchanged.
    routes::with_test_ops(srv, || {
        let r = routes::handle_db_query(&query_json(&handle, "SELECT body FROM notes ORDER BY id", Some(serde_json::json!([]))), Some(alice.clone()));
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or(serde_json::Value::Null);
        check(
            "the guest lane: alice sees her row only",
            r.status == "200 OK" && v["rows"] == serde_json::json!([{ "body": "alice note" }]),
            (&r.status, &r.body),
            &mut fails,
        );
        let r = routes::handle_db_query(&query_json(&handle, "SELECT k2.skin_uid() AS uid", Some(serde_json::json!([]))), Some(bob.clone()));
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or(serde_json::Value::Null);
        check(
            "the guest lane: skin_uid() is the pass's user",
            r.status == "200 OK" && v["rows"][0]["uid"] == b_id,
            (&r.status, &r.body),
            &mut fails,
        );
    });

    // 3. Each half on its own.
    //    a. The grants as before (PUBLIC), the new skin_uid: the principal
    //       still doesn't follow a non-server login.
    srv.su(&db, "GRANT EXECUTE ON FUNCTION k2.set_principal(uuid) TO PUBLIC;\n");
    let out = srv.script(
        &reader,
        &db,
        &format!(
            "BEGIN;\nSELECT 1 FROM (SELECT k2.set_principal('{b_id}')) s;\nSELECT coalesce(k2.skin_uid()::text, 'none');\nSELECT count(*) FROM notes;\nCOMMIT;\n"
        ),
    );
    check(
        "half a: with the grants as before, skin_uid alone keeps a non-server login at no principal",
        out.as_ref().is_ok_and(|o| o == &vec!["1".to_string(), "none".to_string(), "0".to_string()]),
        &out,
        &mut fails,
    );
    let _ = ops::seal_existing_databases(srv);
    //    b. The new grants, the older skin_uid: the functions are refused,
    //       and the setting still counts (so the test would see it).
    srv.su(&db, SKIN_UID_0472);
    let out = srv.script(&reader, &db, &format!("SELECT k2.set_principal('{b_id}');\n"));
    check("half b: the grants alone refuse a non-server login's set_principal", denied(&out, "set_principal"), &out, &mut fails);
    let out = srv.script(&reader, &db, &format!("SELECT set_config('k2.skin_principal', '{b_id}', false);\nSELECT string_agg(body, ',') FROM notes;\n"));
    check(
        "half b: with the older skin_uid the setting counts (the test sees the difference)",
        out.as_ref().is_ok_and(|o| o == &vec![b_id.clone(), "bob note".to_string()]),
        &out,
        &mut fails,
    );
    let _ = ops::seal_existing_databases(srv);

    // 4. A database set up by 0.47.2: the boot pass brings it to the rule.
    let to_0472 = format!("{SKIN_UID_0472}{}", grants_0472(&agent));
    srv.su(&db, &to_0472);
    let g = grantees(srv, &db, "set_principal");
    check("setup: 0.47.2's grants (PUBLIC, postgres)", g.contains(&"public".to_string()) && !g.contains(&agent), &g, &mut fails);
    let out = srv.script(
        &reader,
        &db,
        &format!("BEGIN;\nSELECT 1 FROM (SELECT k2.set_principal('{b_id}')) s;\nSELECT string_agg(body, ',') FROM notes;\nCOMMIT;\n"),
    );
    check(
        "setup: under 0.47.2's setup the old behaviour is in place (the test sees the difference)",
        out.as_ref().is_ok_and(|o| o == &vec!["1".to_string(), "bob note".to_string()]),
        &out,
        &mut fails,
    );
    let out = srv.script(&agent, &db, &bff_request(&a_id));
    check("setup: the server login works under 0.47.2's setup", out.as_ref().is_ok_and(|o| o == &bff_ok(&a_id, "alice note")), &out, &mut fails);
    let skip = ["skin_uid", "set_principal", "clear_principal"];
    let before = snapshot(srv, &db, &skip);
    let lines = ops::seal_existing_databases(srv);
    check("the boot pass: one line for the database", lines == vec![format!("{db}: sealed")], &lines, &mut fails);
    fixed("boot pass", &mut fails);
    let after = snapshot(srv, &db, &skip);
    check("the boot pass: nothing else changed", before == after, (&before, &after), &mut fails);
    let full1 = snapshot(srv, &db, &[]);
    let lines2 = ops::seal_existing_databases(srv);
    let full2 = snapshot(srv, &db, &[]);
    check("the boot pass again: one line, nothing changed", lines2 == lines && full1 == full2, (&lines2, &full1, &full2), &mut fails);

    // 5. The same database through migrate (the App-DB migrate path).
    srv.su(&db, &to_0472);
    let before = snapshot(srv, &db, &skip);
    let m = ops::migrate(srv, &secrets, &pid, &path, None).expect("migrate on 0.47.2's database");
    check("migrate: no migration to run (only K2's setup)", m["noop"] == true, &m, &mut fails);
    fixed("migrate", &mut fails);
    let after = snapshot(srv, &db, &skip);
    check("migrate: nothing else changed", before == after, (&before, &after), &mut fails);
    let full1 = snapshot(srv, &db, &[]);
    ops::migrate(srv, &secrets, &pid, &path, None).expect("migrate again");
    let full2 = snapshot(srv, &db, &[]);
    check("migrate again: nothing changed", full1 == full2, (&full1, &full2), &mut fails);

    // 5b. An App migration that defines k2.skin_uid() itself (as the old
    //     row-security template did): K2's version is back when migrate
    //     ends. The migration records what it left, so the test sees it ran.
    let mig_dir = dir.join(".k2/db/migrations");
    std::fs::write(
        mig_dir.join("0002_own_skin_uid.sql"),
        "CREATE OR REPLACE FUNCTION k2.skin_uid() RETURNS uuid LANGUAGE sql STABLE AS $f$\n\
           SELECT nullif(current_setting('k2.skin_principal', true), '')::uuid\n\
         $f$;\n\
         GRANT EXECUTE ON FUNCTION k2.skin_uid() TO PUBLIC;\n\
         CREATE TABLE k2_probe AS SELECT position('pg_has_role' in p.prosrc) > 0 AS checked\n\
           FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = 'k2' AND p.proname = 'skin_uid';\n",
    )
    .unwrap();
    let m = ops::migrate(srv, &secrets, &pid, &path, None).expect("migrate 0002");
    check("App migration 0002 ran", m["applied"] == serde_json::json!(["0002_own_skin_uid"]), &m, &mut fails);
    let probe = srv.su(&db, "SELECT checked::text FROM k2_probe;");
    check("App migration 0002: inside it, its own skin_uid was in place", probe == vec!["false".to_string()], &probe, &mut fails);
    let src = srv.su(
        &db,
        "SELECT pg_get_userbyid(p.proowner) || '|' || (position('pg_has_role' in p.prosrc) > 0)::text FROM pg_proc p \
         JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = 'k2' AND p.proname = 'skin_uid';",
    );
    check(
        "after migrate: K2's skin_uid is back (owned by the migrator)",
        src == vec![format!("{migrator}|true")],
        &src,
        &mut fails,
    );
    fixed("after an App migration defined skin_uid", &mut fails);

    // 5c. An App migration that makes its own k2.set_principal and grants
    //     it to another login: after migrate, K2's function, K2's owner,
    //     and the server login as the only grantee.
    std::fs::write(
        mig_dir.join("0003_own_set_principal.sql"),
        format!(
            "DROP FUNCTION k2.set_principal(uuid);\n\
             CREATE FUNCTION k2.set_principal(p uuid) RETURNS void LANGUAGE sql AS $f$\n\
               SELECT set_config('k2.skin_principal', coalesce(p::text, ''), true)\n\
             $f$;\n\
             GRANT EXECUTE ON FUNCTION k2.set_principal(uuid) TO \"{reader}\";\n"
        ),
    )
    .unwrap();
    let m = ops::migrate(srv, &secrets, &pid, &path, None).expect("migrate 0003");
    check("App migration 0003 ran", m["applied"] == serde_json::json!(["0003_own_set_principal"]), &m, &mut fails);
    let owner = srv.su(
        &db,
        "SELECT pg_get_userbyid(p.proowner) || '|' || l.lanname FROM pg_proc p \
         JOIN pg_namespace n ON n.oid = p.pronamespace JOIN pg_language l ON l.oid = p.prolang \
         WHERE n.nspname = 'k2' AND p.proname = 'set_principal';",
    );
    check("after migrate: set_principal is K2's again (plpgsql, owned by postgres)", owner == vec!["postgres|plpgsql".to_string()], &owner, &mut fails);
    fixed("after an App migration made its own set_principal", &mut fails);

    // 5d. No server login (renamed away): the boot pass still seals, grants
    //     to no one, and says so; with the login back, all as before.
    let away = format!("{agent}_away");
    srv.su(&db, "DROP POLICY k2_internal_no_guest ON public._k2_store;");
    srv.su("postgres", &format!("ALTER ROLE \"{agent}\" RENAME TO \"{away}\";"));
    let lines = ops::seal_existing_databases(srv);
    check(
        "no server login: the boot pass still answers sealed, and says the login is missing",
        lines == vec![format!("{db}: sealed (its server login {agent} is missing, so no login may run k2.set_principal)")],
        &lines,
        &mut fails,
    );
    let pol = srv.su(&db, "SELECT count(*) FROM pg_policy WHERE polrelid = 'public._k2_store'::regclass AND polname = 'k2_internal_no_guest';");
    check("no server login: the seal on K2's own tables still ran", pol == vec!["1".to_string()], &pol, &mut fails);
    let g = grantees(srv, &db, "set_principal");
    check("no server login: set_principal has no grantee but its owner", g == vec!["postgres".to_string()], &g, &mut fails);
    let out = srv.script(&away, &db, &format!("SELECT k2.set_principal('{a_id}');\n"));
    check("no server login: the renamed login can't run set_principal", denied(&out, "set_principal"), &out, &mut fails);
    srv.su("postgres", &format!("ALTER ROLE \"{away}\" RENAME TO \"{agent}\";"));
    let lines = ops::seal_existing_databases(srv);
    check("server login back: the boot pass line is plain again", lines == vec![format!("{db}: sealed")], &lines, &mut fails);
    fixed("server login back", &mut fails);

    // 6. The restore's canned install (the root helper's, for a database
    //    restored from a dump): the server login gets the grant back, no
    //    one else does.
    let rdb = format!("{db}_r");
    srv.su("postgres", &format!("CREATE DATABASE \"{rdb}\" OWNER \"{migrator}\";\nGRANT CONNECT ON DATABASE \"{rdb}\" TO \"{agent}\", \"{reader}\";\n"));
    let sigs: Vec<String> = k2_root_proto::k2_db::K2_FUNCTIONS.iter().map(|(s, _)| s.to_string()).collect();
    let install = k2_root_proto::k2_db::install_sql(true, &sigs, &migrator).expect("install sql");
    srv.su(&rdb, &install);
    // The schema's own ACL comes from the dump (as its owner): USAGE for
    // PUBLIC, as `k2 db create` sets it.
    srv.su(&rdb, "GRANT USAGE ON SCHEMA k2 TO PUBLIC;\n");
    for f in ["set_principal", "clear_principal"] {
        let g = grantees(srv, &rdb, f);
        check(
            &format!("restore install: {f} EXECUTE is postgres and the server login only"),
            g == vec![agent.clone(), "postgres".to_string()] || g == vec!["postgres".to_string(), agent.clone()],
            &g,
            &mut fails,
        );
    }
    let out = srv.script(&agent, &rdb, &format!("BEGIN;\nSELECT 1 FROM (SELECT k2.set_principal('{a_id}')) s;\nSELECT k2.skin_uid();\nCOMMIT;\n"));
    check("restore install: the server login's set_principal counts", out.as_ref().is_ok_and(|o| o == &vec!["1".to_string(), a_id.clone()]), &out, &mut fails);
    let out = srv.script(&reader, &rdb, &format!("SELECT k2.set_principal('{b_id}');\n"));
    check("restore install: a non-server login can't run set_principal", denied(&out, "set_principal"), &out, &mut fails);
    let out = srv.script(&reader, &rdb, &format!("SELECT set_config('k2.skin_principal', '{b_id}', false);\nSELECT coalesce(k2.skin_uid()::text, 'none');\n"));
    check(
        "restore install: a non-server login can't choose the principal",
        out.as_ref().is_ok_and(|o| o == &vec![b_id.clone(), "none".to_string()]),
        &out,
        &mut fails,
    );

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&reader_dir);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}
