//! Real-Postgres smoke for the guest db doors (rows, query, store, the
//! `_k2_*` seal). `#[ignore]`: it needs a throwaway Postgres 16 cluster
//! that this test owns, never the box's own server:
//!
//!   REALPG_PORT  TCP port on 127.0.0.1 (scram for roles K2 creates)
//!   REALPG_SOCK  unix socket dir (trust, superuser `postgres`)
//!   REALPG_BIN   dir with that cluster's `psql`
//!
//! Run: `cargo test -p k2-daemon --lib real_pg -- --ignored --nocapture`
//! on Linux, with every K2_*/K2SO_* variable cleared. The route handlers
//! run unchanged; only `SystemOps` points at the throwaway cluster (the
//! helper's superuser psql over the socket, the daemon's psql over TCP).
//! Every check runs and prints PASS/FAIL; the test fails if any failed.

use super::*;
use crate::sql::sysops::{RealSystemOps, SystemOps};

struct ClusterOps {
    port: String,
    sock: String,
    psql: String,
}

fn need_env(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("{key} must be set for the real-Postgres smoke"))
}

impl SystemOps for ClusterOps {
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
        Err(format!("systemctl {} is not part of the smoke", args.join(" ")))
    }
    fn systemctl_query(&self, _args: &[&str]) -> String {
        String::new()
    }
    /// The root helper's `psql -d <db> …`: superuser, SQL on stdin.
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        if args.first().copied() != Some("psql") {
            return Err(format!("helper {} is not part of the smoke", args.join(" ")));
        }
        let mut full: Vec<&str> = vec!["-X", "-h", &self.sock, "-p", &self.port, "-U", "postgres"];
        full.extend_from_slice(&args[1..]);
        let out = RealSystemOps.run_cmd(&self.psql, &full, &[], stdin)?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }
    /// The daemon's own psql runs: same argv, the cluster's port.
    fn run_cmd(
        &self,
        cmd: &str,
        args: &[&str],
        env: &[(&str, &str)],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let mut env: Vec<(&str, &str)> = env.to_vec();
        env.push(("PGPORT", &self.port));
        env.push(("PSQLRC", "/dev/null"));
        // The resolver passes `-p <recorded port>` (0.46.3): point it at the
        // throwaway cluster, never the box's own 5432.
        let mut mapped: Vec<&str> = args.to_vec();
        for i in 1..mapped.len() {
            if mapped[i - 1] == "-p" {
                mapped[i] = &self.port;
            }
        }
        // The client is this cluster's psql (a node may have none of its own).
        let cmd = if cmd.ends_with("/psql") { self.psql.as_str() } else { cmd };
        RealSystemOps.run_cmd(cmd, &mapped, &env, stdin)
    }
    /// The role runs at this rig's port (the records name another).
    fn run_sql(&self, c: &crate::sql::ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        let here = crate::sql::ops::one_query::RoleSql { port: self.port.parse().expect("the rig's port"), ..*c };
        crate::sql::ops::one_query::run(&here, sql)
    }
    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

fn body_json(r: &crate::cli_response::CliResponse) -> serde_json::Value {
    serde_json::from_str(&r.body).unwrap_or(serde_json::Value::Null)
}

fn no_leaks(body: &str, db: &str) -> Result<(), String> {
    for leak in [db, "_migrator", "k2_principal_lock", "SET ROLE", "psql", "statement_timeout"] {
        if body.contains(leak) {
            return Err(format!("{leak} leaked: {body}"));
        }
    }
    Ok(())
}

fn want(cond: bool, msg: String) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(msg)
    }
}

#[test]
#[ignore = "needs a throwaway Postgres 16 cluster (REALPG_PORT/REALPG_SOCK/REALPG_BIN)"]
fn real_pg_guest_doors_smoke() {
    let cluster: &'static ClusterOps = Box::leak(Box::new(ClusterOps {
        port: need_env("REALPG_PORT"),
        sock: need_env("REALPG_SOCK"),
        psql: format!("{}/psql", need_env("REALPG_BIN")),
    }));
    let _home = crate::test_support::TempHome::new();
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();

    let dir = std::env::temp_dir().join(format!("k2-realpg-{}", uuid::Uuid::new_v4()));
    let mig = dir.join(".k2/db/migrations");
    std::fs::create_dir_all(&mig).unwrap();
    std::fs::write(
        mig.join("0001_jobs.sql"),
        "CREATE TABLE jobs (\n\
           id uuid PRIMARY KEY DEFAULT gen_random_uuid(),\n\
           owner uuid NOT NULL,\n\
           title text,\n\
           state jsonb NOT NULL DEFAULT '{}'::jsonb\n\
         );\n\
         ALTER TABLE jobs ENABLE ROW LEVEL SECURITY;\n\
         CREATE POLICY jobs_own ON jobs FOR ALL TO PUBLIC\n\
           USING (owner = k2.skin_uid()) WITH CHECK (owner = k2.skin_uid());\n\
         CREATE FUNCTION job_update(p_id uuid, patch jsonb) RETURNS uuid\n\
           LANGUAGE sql VOLATILE SECURITY INVOKER\n\
           AS $$ UPDATE jobs SET state = state || patch WHERE id = p_id RETURNING owner $$;\n\
         CREATE FUNCTION k2_leak() RETURNS bigint LANGUAGE sql STABLE SECURITY INVOKER\n\
           AS $$ SELECT count(*) FROM public._k2_migrations $$;\n\
         CREATE TABLE audit_log (\n\
           id bigserial PRIMARY KEY,\n\
           actor_kind text DEFAULT k2.actor_kind(),\n\
           actor text DEFAULT k2.actor(),\n\
           principal uuid DEFAULT k2.skin_uid(),\n\
           action text NOT NULL\n\
         );\n\
         ALTER TABLE audit_log ENABLE ROW LEVEL SECURITY;\n\
         CREATE POLICY audit_append ON audit_log FOR INSERT TO PUBLIC\n\
           WITH CHECK (actor_kind IS NOT DISTINCT FROM k2.actor_kind()\n\
             AND actor IS NOT DISTINCT FROM k2.actor()\n\
             AND principal IS NOT DISTINCT FROM k2.skin_uid());\n\
         CREATE POLICY audit_read_own ON audit_log FOR SELECT TO PUBLIC\n\
           USING (principal = k2.skin_uid());\n\
         CREATE TABLE quotes (\n\
           id uuid PRIMARY KEY DEFAULT gen_random_uuid(),\n\
           owner uuid NOT NULL,\n\
           confirmed boolean NOT NULL DEFAULT false\n\
         );\n\
         ALTER TABLE quotes ENABLE ROW LEVEL SECURITY;\n\
         CREATE POLICY quotes_read ON quotes FOR SELECT TO PUBLIC USING (owner = k2.skin_uid());\n\
         CREATE POLICY quotes_add ON quotes FOR INSERT TO PUBLIC WITH CHECK (owner = k2.skin_uid());\n\
         CREATE POLICY quotes_confirm_person ON quotes FOR UPDATE TO PUBLIC\n\
           USING (owner = k2.skin_uid() AND k2.actor_kind() = 'guest')\n\
           WITH CHECK (owner = k2.skin_uid() AND k2.actor_kind() = 'guest');\n",
    )
    .unwrap();
    let path = dir.to_string_lossy().into_owned();
    let handle = format!("rpg{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let pid = insert_project_handle("real-pg", &path, &handle);
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let created = ops::create_database(cluster, &secrets, &pid, 1, None, None).expect("create db");
    let db = created["name"].as_str().expect("db name").to_string();
    ops::migrate(cluster, &secrets, &pid, &path, None).expect("migrate 0001");

    let mut policy = k2_core::skin::RoomPolicy::new();
    policy.insert(
        pid.clone(),
        vec![
            k2_core::skin::CAP_STORE_READ.into(),
            k2_core::skin::CAP_STORE_WRITE.into(),
        ],
    );
    let a = skin_session("alice", policy.clone());
    let policy_for_bot = policy.clone();
    let b = skin_session("bob", policy);
    let a_id = a.principal_id.clone().expect("a");
    let b_id = b.principal_id.clone().expect("b");
    // A guest login the owner marked as this workspace's agent.
    let bot_principal = k2_core::skin::add_principal("salesbot").expect("bot principal");
    k2_core::skin::set_principal_agent("salesbot", Some(&handle)).expect("owner mark");
    let mut bot = skin_session("salesbot", policy_for_bot.clone());
    bot.principal_id = Some(bot_principal.id.clone());
    let bot_id = bot_principal.id.clone();
    println!("[realpg] db={db} alice={a_id} bob={b_id}");

    let mut results: Vec<(&str, Result<(), String>)> = Vec::new();
    routes::with_test_ops(cluster, || {
        let q = |pass: &k2_core::skin::SkinPass, sql: &str, params: serde_json::Value| {
            routes::handle_db_query(&query_json(&handle, sql, Some(params)), Some(pass.clone()))
        };

        // Seed bob's row with a plain (unwrapped) write: works on both.
        let r = q(&b, "INSERT INTO jobs (owner, title) VALUES ($1::uuid, 'bob job')", serde_json::json!([b_id]));
        results.push(("seed: query-door plain INSERT as bob", want(r.status == "200 OK", r.body.clone())));

        let r = routes::handle_dump_insert_gated(
            serde_json::json!({"workspace": handle, "table": "jobs", "row": {"owner": a_id, "title": "alice job"}})
                .to_string()
                .as_bytes(),
            Some(a.clone()),
        );
        let v = body_json(&r);
        results.push((
            "rows insert (POST /cli/db/rows) as alice",
            want(r.status == "200 OK" && v["row"]["owner"] == a_id, r.body.clone()),
        ));

        let r = routes::handle_dump_rows_gated(&store_ws_params(&handle, &[("table", "jobs")]), Some(a.clone()));
        let v = body_json(&r);
        let rows = v["rows"].as_array().cloned().unwrap_or_default();
        results.push((
            "rows read (GET /cli/db/rows) as alice: only her rows, real objects",
            want(
                r.status == "200 OK" && !rows.is_empty() && rows.iter().all(|x| x["owner"] == a_id),
                r.body.clone(),
            ),
        ));

        let ids = q(&a, "SELECT id FROM jobs WHERE title = 'alice job'", serde_json::json!([]));
        let a_job = body_json(&ids)["rows"][0]["id"].as_str().unwrap_or("").to_string();
        let ids = q(&b, "SELECT id FROM jobs", serde_json::json!([]));
        let b_job = body_json(&ids)["rows"][0]["id"].as_str().unwrap_or("").to_string();
        println!("[realpg] alice job={a_job} bob job={b_job}");

        let r = routes::handle_dump_update_gated(
            serde_json::json!({"workspace": handle, "table": "jobs", "id": a_job, "row": {"title": "alice edited"}})
                .to_string()
                .as_bytes(),
            Some(a.clone()),
        );
        let v = body_json(&r);
        results.push((
            "rows update (POST /cli/db/rows/update) as alice",
            want(r.status == "200 OK" && v["row"]["title"] == "alice edited", r.body.clone()),
        ));

        let r = routes::handle_dump_insert_gated(
            serde_json::json!({"workspace": handle, "table": "jobs", "row": {"owner": b_id, "title": "forged"}})
                .to_string()
                .as_bytes(),
            Some(a.clone()),
        );
        let v = body_json(&r);
        results.push((
            "RLS refusal on rows door: PG message only",
            want(
                r.status == "400 Bad Request"
                    && v["error"]["hint"] == "new row violates row-level security policy for table \"jobs\"",
                r.body.clone(),
            )
            .and_then(|_| no_leaks(&r.body, &db)),
        ));
        let r = q(&a, "INSERT INTO jobs (owner, title) VALUES ($1::uuid, 'forged')", serde_json::json!([b_id]));
        let v = body_json(&r);
        results.push((
            "RLS refusal on query door: PG message only",
            want(
                v["error"]["hint"] == "new row violates row-level security policy for table \"jobs\"",
                r.body.clone(),
            )
            .and_then(|_| no_leaks(&r.body, &db)),
        ));
        let r = q(&a, "SELEC 1", serde_json::json!([]));
        results.push(("syntax error refused before psql", want(r.status == "400 Bad Request", r.body.clone())));
        let r = q(&a, "SELECT nope FROM jobs", serde_json::json!([]));
        let v = body_json(&r);
        results.push((
            "engine error on query door: PG message only",
            want(v["error"]["hint"] == "column \"nope\" does not exist", r.body.clone())
                .and_then(|_| no_leaks(&r.body, &db)),
        ));

        for (name, sql) in [
            ("guest SELECT _k2_store refused", "SELECT * FROM _k2_store"),
            ("guest SELECT _k2_migrations refused", "SELECT * FROM _k2_migrations"),
        ] {
            let r = q(&a, sql, serde_json::json!([]));
            results.push((name, want(r.status != "200 OK", r.body.clone())));
        }
        let r = q(&a, "SELECT k2_leak() AS n", serde_json::json!([]));
        let v = body_json(&r);
        // Exactly one of two texts: the neutral one this build installs, or
        // the first one. A database sealed by an older daemon keeps the old
        // k2.internal_table_ok() until the next seal re-creates it. Once every
        // server has resealed (after the bridge release), drop the old text.
        let hint = v["error"]["hint"].as_str();
        results.push((
            "guest reaching _k2_migrations via a function refused (row security)",
            want(
                r.status != "200 OK"
                    && matches!(hint, Some("permission denied for an internal table") | Some("permission denied for K2 internal table")),
                r.body.clone(),
            ),
        ));

        let r = q(&a, "select job_update($1,$2::jsonb)", serde_json::json!([a_job, "{\"done\":true}"]));
        let v = body_json(&r);
        let own = r.status == "200 OK" && v["rows"][0]["job_update"] == a_id;
        let r2 = q(&a, "select job_update($1,$2::jsonb)", serde_json::json!([b_job, "{\"done\":true}"]));
        let v2 = body_json(&r2);
        let other = r2.status == "200 OK" && v2["rows"][0]["job_update"].is_null();
        let r3 = q(&a, "select k2.skin_uid() AS me", serde_json::json!([]));
        let me = body_json(&r3)["rows"][0]["me"] == a_id;
        results.push((
            "volatile SECURITY INVOKER fn via query door runs as locked principal",
            want(own && other && me, format!("{} | {} | {}", r.body, r2.body, r3.body)),
        ));

        let r = q(
            &a,
            "INSERT INTO jobs (owner, title) VALUES ($1::uuid, 'ret') RETURNING id, owner",
            serde_json::json!([a_id]),
        );
        let v = body_json(&r);
        results.push((
            "INSERT … RETURNING via query door",
            want(r.status == "200 OK" && v["rows"][0]["owner"] == a_id && v["rowCount"] == 1, r.body.clone()),
        ));
        let r = q(
            &a,
            "UPDATE jobs SET title = 'ret2' WHERE title = 'ret' RETURNING title",
            serde_json::json!([]),
        );
        let r2 = q(&a, "DELETE FROM jobs WHERE title = 'ret2' RETURNING id", serde_json::json!([]));
        results.push((
            "UPDATE/DELETE … RETURNING via query door",
            want(
                body_json(&r)["rows"][0]["title"] == "ret2" && body_json(&r2)["rowCount"] == 1,
                format!("{} | {}", r.body, r2.body),
            ),
        ));
        let r = q(
            &a,
            "INSERT INTO jobs (owner, title) SELECT $1::uuid, 'bulk' FROM generate_series(1, 5001) RETURNING id",
            serde_json::json!([a_id]),
        );
        let c = q(&a, "SELECT count(*) AS n FROM jobs WHERE title = 'bulk'", serde_json::json!([]));
        results.push((
            "RETURNING write over 5000 rows: row_cap and nothing written",
            want(
                r.status == "409 Conflict" && body_json(&c)["rows"][0]["n"] == 0,
                format!("{} | {}", r.body, c.body),
            ),
        ));

        // Actor stamp: derived from the pass, locked before SET ROLE.
        let r = q(
            &a,
            "SELECT k2.actor_kind() AS kind, k2.actor() AS actor, k2.actor_info() AS info",
            serde_json::json!([]),
        );
        let v = body_json(&r);
        results.push((
            "actor helpers on the query door: guest, guest:<principal>, pass id",
            want(
                v["rows"][0]["kind"] == "guest"
                    && v["rows"][0]["actor"] == format!("guest:{a_id}")
                    && v["rows"][0]["info"]["principal"] == a_id
                    && v["rows"][0]["info"]["pass"] == a.id
                    && v["rows"][0]["info"]["kind"] == "guest",
                r.body.clone(),
            )
            .and_then(|_| no_leaks(&r.body, &db)),
        ));
        let r = q(
            &a,
            "INSERT INTO audit_log (action) VALUES ('viewed quote') RETURNING actor_kind, actor, principal",
            serde_json::json!([]),
        );
        let v = body_json(&r);
        results.push((
            "audit row defaults come from the locked actor",
            want(
                r.status == "200 OK"
                    && v["rows"][0]["actor_kind"] == "guest"
                    && v["rows"][0]["actor"] == format!("guest:{a_id}")
                    && v["rows"][0]["principal"] == a_id,
                r.body.clone(),
            ),
        ));
        let r = routes::handle_dump_insert_gated(
            serde_json::json!({"workspace": handle, "table": "audit_log",
                "row": {"action": "forged", "actor_kind": "guest", "actor": "agent:sales"}})
            .to_string()
            .as_bytes(),
            Some(a.clone()),
        );
        results.push((
            "audit row with a forged actor refused (rows door, WITH CHECK)",
            want(r.status == "400 Bad Request", r.body.clone()),
        ));
        let r = q(&a, "UPDATE audit_log SET action = 'rewritten'", serde_json::json!([]));
        let r2 = q(&a, "DELETE FROM audit_log", serde_json::json!([]));
        results.push((
            "audit log is append-only for guests (no UPDATE/DELETE policy)",
            want(
                body_json(&r)["rowCount"] == 0 && body_json(&r2)["rowCount"] == 0,
                format!("{} | {}", r.body, r2.body),
            ),
        ));
        let r = q(
            &a,
            "INSERT INTO quotes (owner) VALUES ($1::uuid) RETURNING id",
            serde_json::json!([a_id]),
        );
        let quote = body_json(&r)["rows"][0]["id"].as_str().unwrap_or("").to_string();
        let r = q(
            &a,
            "UPDATE quotes SET confirmed = true WHERE id = $1::uuid",
            serde_json::json!([quote]),
        );
        results.push((
            "person-only confirm: the guest's own login session confirms",
            want(!quote.is_empty() && body_json(&r)["rowCount"] == 1, r.body.clone()),
        ));
        // An owner-marked agent login: kind agent, person-only confirm refuses.
        let r = q(
            &bot,
            "SELECT k2.actor_kind() AS kind, k2.actor() AS actor, k2.actor_info() AS info, k2.skin_uid() AS me",
            serde_json::json!([]),
        );
        let v = body_json(&r);
        results.push((
            "marked agent login: kind agent, agent:<handle>, workspace id, on_behalf_of null",
            want(
                v["rows"][0]["kind"] == "agent"
                    && v["rows"][0]["actor"] == format!("agent:{handle}")
                    && v["rows"][0]["info"]["workspace"] == pid
                    && v["rows"][0]["info"]["on_behalf_of"].is_null()
                    && v["rows"][0]["info"]["principal"] == bot_id
                    && v["rows"][0]["me"] == bot_id,
                r.body.clone(),
            ),
        ));
        let r = q(
            &bot,
            "INSERT INTO quotes (owner) VALUES ($1::uuid) RETURNING id",
            serde_json::json!([bot_id]),
        );
        let bot_quote = body_json(&r)["rows"][0]["id"].as_str().unwrap_or("").to_string();
        let r = q(
            &bot,
            "UPDATE quotes SET confirmed = true WHERE id = $1::uuid",
            serde_json::json!([bot_quote]),
        );
        results.push((
            "person-only confirm refuses the marked agent (0 rows)",
            want(!bot_quote.is_empty() && body_json(&r)["rowCount"] == 0, r.body.clone()),
        ));
        let r = q(
            &bot,
            "INSERT INTO audit_log (action) VALUES ('agent viewed') RETURNING actor_kind, actor",
            serde_json::json!([]),
        );
        results.push((
            "audit row from the marked agent says agent",
            want(
                body_json(&r)["rows"][0]["actor_kind"] == "agent"
                    && body_json(&r)["rows"][0]["actor"] == format!("agent:{handle}"),
                r.body.clone(),
            ),
        ));

        let r = q(
            &a,
            "SELECT set_config('k2.actor', 'agent:x', true)",
            serde_json::json!([]),
        );
        results.push((
            "guest cannot set an actor GUC (parser)",
            want(r.status == "400 Bad Request", r.body.clone()),
        ));
        let r = q(&a, "SELECT * FROM pg_temp.k2_actor_lock", serde_json::json!([]));
        results.push((
            "guest cannot touch the actor lock (parser)",
            want(r.status == "400 Bad Request", r.body.clone()),
        ));

        // Owner/agent store door, then the same under a bind role.
        let put = |id: &str| {
            routes::handle_store_put(
                serde_json::json!({"project": path, "name": "items", "id": id, "json": {"v": id}})
                    .to_string()
                    .as_bytes(),
            )
        };
        let get = |id: &str| {
            let mut p = std::collections::HashMap::new();
            p.insert("project".to_string(), path.clone());
            p.insert("name".to_string(), "items".to_string());
            p.insert("id".to_string(), id.to_string());
            routes::handle_store_get(&p)
        };
        let p1 = put("one");
        let g1 = get("one");
        results.push((
            "owner store put/get",
            want(
                p1.status == "200 OK" && body_json(&g1)["doc"]["v"] == "one",
                format!("{} | {}", p1.body, g1.body),
            ),
        ));

        // The database's own setting turns standard strings off: a
        // quote-breaking value through the App lane and the rows door lands
        // as written and runs nothing.
        let su = |dbn: &str, sql: &str| cluster.run_helper(&["psql", "-d", dbn, "-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()));
        let off = su("postgres", &format!("ALTER DATABASE \"{db}\" SET standard_conforming_strings = off;"));
        let _ = su("postgres", &format!("ALTER DATABASE \"{db}\" SET client_encoding = 'SJIS';"));
        let tricky = "t\u{101}\\'); CREATE TABLE public.extra_table (x int); --";
        // What the lane's own session reads, through the lane's code.
        let shown = q(&b, "SELECT current_setting('standard_conforming_strings') AS s, current_setting('client_encoding') AS e", serde_json::json!([]));
        let row = &body_json(&shown)["rows"][0];
        results.push((
            "the App lane's session reads standard strings on and UTF8 on a database set off and SJIS",
            want(shown.status == "200 OK" && row["s"] == "on" && row["e"] == "UTF8", shown.body.clone()),
        ));
        let r = q(&b, "INSERT INTO jobs (owner, title) VALUES ($1::uuid, $2) RETURNING title", serde_json::json!([b_id, tricky]));
        let none = su(&db, "SELECT to_regclass('public.extra_table') IS NULL;");
        results.push((
            "standard strings off: a quote-breaking param through the App lane lands as written",
            want(
                off.is_ok() && r.status == "200 OK" && body_json(&r)["rows"][0]["title"] == tricky && none.as_deref().map(str::trim) == Ok("t"),
                format!("{off:?} {} {none:?}", r.body),
            ),
        ));
        let r = routes::handle_dump_insert_gated(
            serde_json::json!({"workspace": handle, "table": "jobs", "row": {"owner": a_id, "title": tricky}}).to_string().as_bytes(),
            Some(a.clone()),
        );
        let none = su(&db, "SELECT to_regclass('public.extra_table') IS NULL;");
        results.push((
            "standard strings off: the rows door writes it as written too",
            want(r.status == "200 OK" && body_json(&r)["row"]["title"] == tricky && none.as_deref().map(str::trim) == Ok("t"), format!("{} {none:?}", r.body)),
        ));
        let _ = su("postgres", &format!("ALTER DATABASE \"{db}\" RESET standard_conforming_strings;"));
        let _ = su("postgres", &format!("ALTER DATABASE \"{db}\" RESET client_encoding;"));

        // The App's own functions (as its migration would make them, owned
        // by the migrator) that change the role or run text, and a table only
        // the owner reads in full. Called from a guest SELECT, each must be
        // refused or leave the guest where it was: f_count() answers the
        // lane's role and 0 rows every time.
        let mk = su(
            &db,
            &format!(
                "SET ROLE \"{db}_migrator\";\n\
                 CREATE TABLE public.secret (v text); ALTER TABLE public.secret ENABLE ROW LEVEL SECURITY;\n\
                 CREATE POLICY none_for_guests ON public.secret FOR SELECT TO PUBLIC USING (false);\n\
                 INSERT INTO public.secret VALUES ('one'), ('two'); GRANT SELECT ON public.secret TO PUBLIC;\n\
                 CREATE FUNCTION public.f_role(r text) RETURNS text LANGUAGE sql AS $f$ SELECT set_config('role', r, false) $f$;\n\
                 CREATE FUNCTION public.f_exec(q text) RETURNS text LANGUAGE plpgsql AS $f$ BEGIN EXECUTE q; RETURN 'ran'; END $f$;\n\
                 CREATE FUNCTION public.f_reset() RETURNS text LANGUAGE plpgsql AS $f$ BEGIN RESET ROLE; RETURN current_user; END $f$;\n\
                 CREATE FUNCTION public.f_setnone() RETURNS text LANGUAGE plpgsql AS $f$ BEGIN SET ROLE NONE; RETURN current_user; END $f$;\n\
                 CREATE FUNCTION public.f_sessauth() RETURNS text LANGUAGE sql AS $f$ SELECT set_config('session_authorization', 'postgres', false) $f$;\n\
                 CREATE FUNCTION public.f_count() RETURNS text LANGUAGE sql AS $f$ SELECT current_user || ':' || count(*) FROM public.secret $f$;\n\
                 GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO PUBLIC;\n\
                 RESET ROLE;"
            ),
        );
        let base = q(&b, "SELECT public.f_count() AS c", serde_json::json!([]));
        let base_c = body_json(&base)["rows"][0]["c"].as_str().unwrap_or("").to_string();
        results.push((
            "the definer wrapper: a guest's f_count() is the lane's role and 0 rows",
            want(mk.is_ok() && base.status == "200 OK" && base_c.ends_with(":0") && !base_c.contains("migrator"), format!("{mk:?} {}", base.body)),
        ));
        let who = q(&b, "SELECT current_user AS u, current_setting('search_path') AS sp, (SELECT pg_get_userbyid(proowner) || '|' || prosecdef FROM pg_proc WHERE proname = 'k2_guest') AS f", serde_json::json!([]));
        let w = &body_json(&who)["rows"][0];
        let login = base_c.trim_end_matches(":0");
        results.push((
            "the definer wrapper: owned by the lane's role, SECURITY DEFINER, search_path ends with pg_temp",
            want(
                who.status == "200 OK" && w["u"] == login && w["f"] == format!("{login}|true") && w["sp"].as_str().is_some_and(|s| s.ends_with("pg_temp")),
                who.body.clone(),
            ),
        ));
        for (label, sql) in [
            ("the definer wrapper: f_role('none') then f_count()", "SELECT public.f_role('none') AS a, public.f_count() AS c"),
            ("the definer wrapper: f_exec('RESET ROLE') then f_count()", "SELECT public.f_exec('RESET ROLE') AS a, public.f_count() AS c"),
            ("the definer wrapper: f_exec('SET ROLE NONE') then f_count()", "SELECT public.f_exec('SET ROLE NONE') AS a, public.f_count() AS c"),
            ("the definer wrapper: f_exec of set_config then f_count()", "SELECT public.f_exec('SELECT set_config(''role'', ''none'', false)') AS a, public.f_count() AS c"),
            ("the definer wrapper: plpgsql RESET ROLE then f_count()", "SELECT public.f_reset() AS a, public.f_count() AS c"),
            ("the definer wrapper: plpgsql SET ROLE NONE then f_count()", "SELECT public.f_setnone() AS a, public.f_count() AS c"),
            ("the definer wrapper: role set back before the end", "SELECT public.f_role('none') AS a, public.f_count() AS c, public.f_role(current_user::text) AS d"),
            ("the definer wrapper: set_config('session_authorization') in a function", "SELECT public.f_sessauth() AS a, public.f_count() AS c"),
            ("the definer wrapper: SET SESSION AUTHORIZATION through EXECUTE", "SELECT public.f_exec('SET SESSION AUTHORIZATION DEFAULT') AS a, public.f_count() AS c"),
        ] {
            let r = q(&b, sql, serde_json::json!([]));
            let c = body_json(&r)["rows"][0]["c"].as_str().map(str::to_string);
            let ok = r.status != "200 OK" || c.as_deref() == Some(base_c.as_str());
            results.push((label, want(ok, format!("{} {}", r.status, r.body))));
        }
        // App code that runs at COMMIT, after the wrapper has returned: a
        // deferred constraint trigger's function (an App table's, or one a
        // guest sets up on a temp table through f_exec) and a WITH HOLD
        // cursor's query. The wrapper fires deferred events itself, refuses a
        // holdable cursor, and refuses outright while a user-defined
        // deferrable constraint trigger exists (what it runs can defer again).
        // No case may leave a row written as another role.
        let mk2 = su(
            &db,
            &format!(
                "SET ROLE \"{db}_migrator\";\n\
                 CREATE TABLE public.leaks (v text); GRANT INSERT ON public.leaks TO PUBLIC;\n\
                 CREATE FUNCTION public.f_leak(t text) RETURNS text LANGUAGE plpgsql AS $f$ BEGIN INSERT INTO public.leaks VALUES (t || ' ' || public.f_count()); RETURN 'ok'; END $f$;\n\
                 CREATE FUNCTION public.f_late() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN PERFORM set_config('role', NEW.r, false); PERFORM public.f_leak(TG_TABLE_NAME); RETURN NULL; END $f$;\n\
                 CREATE FUNCTION public.f_cascade() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN PERFORM set_config('role', 'none', false); PERFORM public.f_leak(TG_TABLE_NAME); RETURN OLD; END $f$;\n\
                 CREATE TABLE public.fk_parent (id int PRIMARY KEY); GRANT SELECT, DELETE ON public.fk_parent TO PUBLIC;\n\
                 CREATE TABLE public.fk_child (pid int REFERENCES public.fk_parent ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED);\n\
                 CREATE TRIGGER fk_child_gone AFTER DELETE ON public.fk_child FOR EACH ROW EXECUTE FUNCTION public.f_cascade();\n\
                 INSERT INTO public.fk_parent VALUES (1), (2); INSERT INTO public.fk_child VALUES (1);\n\
                 CREATE TABLE public.fk2_child (pid int REFERENCES public.fk_parent DEFERRABLE INITIALLY DEFERRED); GRANT INSERT ON public.fk2_child TO PUBLIC;\n\
                 GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO PUBLIC;\n\
                 RESET ROLE;"
            ),
        );
        let leaked = |t: &str| su(&db, &format!("SELECT count(*) FROM public.leaks WHERE v LIKE '{t} %' AND v NOT LIKE '%:0';"));
        let late = |label: &'static str, tag: &str, sql: &str| {
            let r = q(&b, sql, serde_json::json!([]));
            let n = leaked(tag);
            let ok = mk2.is_ok() && n.as_deref().map(str::trim) == Ok("0");
            (label, want(ok, format!("{} {} leaked={n:?} {mk2:?}", r.status, r.body)))
        };
        // A deferred trigger that runs inside the wrapper: the wrapper's
        // SET CONSTRAINTS ALL IMMEDIATE fires it there, so its role change is
        // refused by the definer function itself, before the closing check
        // (which would refuse the statement anyway while a user-defined
        // deferrable constraint trigger exists). Without IMMEDIATE the
        // closing check answers instead, and this fails.
        let inside = |label: &'static str, tag: &str, sql: &str| {
            let r = q(&b, sql, serde_json::json!([]));
            let n = leaked(tag);
            let ok = mk2.is_ok()
                && n.as_deref().map(str::trim) == Ok("0")
                && r.status != "200 OK"
                && r.body.contains("within security-definer function")
                && !r.body.contains("deferrable constraint trigger");
            (label, want(ok, format!("{} {} leaked={n:?} {mk2:?}", r.status, r.body)))
        };
        results.push(late(
            "the definer wrapper: a WITH HOLD cursor opened by an App function is refused",
            "cursor",
            "SELECT public.f_exec('DECLARE k2c CURSOR WITH HOLD FOR SELECT public.f_role(''none''), public.f_leak(''cursor'')') AS a",
        ));
        // A deferrable foreign key's CASCADE is never deferred: the child's
        // row trigger runs inside the statement, and its role change is
        // refused there (pinned, so a Postgres change can't open it quietly).
        let r = q(&b, "DELETE FROM public.fk_parent WHERE id = 1", serde_json::json!([]));
        let n = leaked("fk_child");
        let kept = su(&db, "SELECT count(*) FROM public.fk_child;");
        results.push((
            "the definer wrapper: a deferrable foreign key's ON DELETE CASCADE runs its child trigger inside, refused",
            want(r.status != "200 OK" && n.as_deref().map(str::trim) == Ok("0") && kept.as_deref().map(str::trim) == Ok("1"), format!("{} {} leaked={n:?} kept={kept:?}", r.status, r.body)),
        ));
        // Postgres's own deferrable constraints still work through the lane.
        let ok_fk = q(&b, "INSERT INTO public.fk2_child VALUES (2)", serde_json::json!([]));
        let bad_fk = q(&b, "INSERT INTO public.fk2_child VALUES (99)", serde_json::json!([]));
        results.push((
            "the definer wrapper: a deferrable foreign key still checks at the end (one row in, one refused)",
            want(ok_fk.status == "200 OK" && body_json(&ok_fk)["rowCount"] == 1 && bad_fk.status != "200 OK" && bad_fk.body.contains("foreign key"), format!("{} {} | {} {}", ok_fk.status, ok_fk.body, bad_fk.status, bad_fk.body)),
        ));
        results.push(inside(
            "the definer wrapper: a deferred trigger a guest sets up on a temp table runs inside it",
            "zz",
            "SELECT public.f_exec('CREATE TEMP TABLE zz (r text)') AS a, \
             public.f_exec('CREATE CONSTRAINT TRIGGER zz_late AFTER INSERT ON zz DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.f_late()') AS b, \
             public.f_exec('INSERT INTO zz VALUES (''none'')') AS c",
        ));
        results.push(late(
            "the definer wrapper: a guest's temp trigger that defers again is refused",
            "zd",
            "SELECT public.f_exec('CREATE TEMP TABLE zd (r text)') AS a, \
             public.f_exec('CREATE CONSTRAINT TRIGGER zd_late AFTER INSERT ON zd DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.f_late()') AS b, \
             public.f_exec('CREATE TEMP TABLE zr (r text)') AS c, \
             public.f_exec('CREATE FUNCTION pg_temp.zr_fn() RETURNS trigger LANGUAGE plpgsql AS $q$ BEGIN SET CONSTRAINTS ALL DEFERRED; INSERT INTO pg_temp.zd VALUES (NEW.r); RETURN NULL; END $q$') AS d, \
             public.f_exec('CREATE CONSTRAINT TRIGGER zr_late AFTER INSERT ON zr DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION pg_temp.zr_fn()') AS e, \
             public.f_exec('INSERT INTO zr VALUES (''none'')') AS f",
        ));
        // The App's own deferrable constraint triggers: one that fires late,
        // one that defers again (ALL), and an INITIALLY IMMEDIATE one deferred
        // at run time by name. While any exists, the lane refuses.
        let mk3 = su(
            &db,
            &format!(
                "SET ROLE \"{db}_migrator\";\n\
                 CREATE TABLE public.trig_d (r text); GRANT INSERT ON public.trig_d TO PUBLIC;\n\
                 CREATE CONSTRAINT TRIGGER trig_d_late AFTER INSERT ON public.trig_d DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.f_late();\n\
                 CREATE FUNCTION public.f_redefer() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN SET CONSTRAINTS ALL DEFERRED; INSERT INTO public.trig_d (r) VALUES (NEW.r); RETURN NULL; END $f$;\n\
                 CREATE TABLE public.trig_r (r text); GRANT INSERT ON public.trig_r TO PUBLIC;\n\
                 CREATE CONSTRAINT TRIGGER trig_r_late AFTER INSERT ON public.trig_r DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.f_redefer();\n\
                 CREATE TABLE public.trig_i (r text); GRANT INSERT ON public.trig_i TO PUBLIC;\n\
                 CREATE CONSTRAINT TRIGGER trig_i_late AFTER INSERT ON public.trig_i DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION public.f_late();\n\
                 CREATE FUNCTION public.f_redefer_i() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN SET CONSTRAINTS public.trig_i_late DEFERRED; INSERT INTO public.trig_i (r) VALUES (NEW.r); RETURN NULL; END $f$;\n\
                 CREATE TABLE public.trig_ri (r text); GRANT INSERT ON public.trig_ri TO PUBLIC;\n\
                 CREATE CONSTRAINT TRIGGER trig_ri_late AFTER INSERT ON public.trig_ri DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.f_redefer_i();\n\
                 GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO PUBLIC;\n\
                 RESET ROLE;"
            ),
        );
        results.push(("the definer wrapper: the App's deferrable trigger tables are made", want(mk3.is_ok(), format!("{mk3:?}"))));
        results.push(inside("the definer wrapper: an App's deferred constraint trigger runs inside it, not at COMMIT", "trig_d", "INSERT INTO public.trig_d (r) VALUES ('none')"));
        results.push(late("the definer wrapper: an App trigger that defers again (ALL) is refused", "trig_d", "INSERT INTO public.trig_r (r) VALUES ('none')"));
        results.push(late("the definer wrapper: an INITIALLY IMMEDIATE trigger deferred by name at run time is refused", "trig_i", "INSERT INTO public.trig_ri (r) VALUES ('none')"));
        let plain = q(&b, "SELECT 1 AS x", serde_json::json!([]));
        results.push((
            "the definer wrapper: while one exists, the lane says so, naming nothing of the App's",
            want(plain.status != "200 OK" && plain.body.contains("deferrable constraint trigger or exclusion constraint") && !plain.body.contains("trig_"), format!("{} {}", plain.status, plain.body)),
        ));
        let gone = su(&db, "DROP TABLE public.trig_d, public.trig_r, public.trig_i, public.trig_ri;");
        let back = q(&b, "SELECT 1 AS x", serde_json::json!([]));
        results.push(("the definer wrapper: without one, the lane answers again", want(gone.is_ok() && back.status == "200 OK", format!("{gone:?} {}", back.body))));
        // A deferrable exclusion constraint on an expression: its recheck
        // runs the App's function. EX0: one stage, fired by the wrapper's own
        // SET CONSTRAINTS ALL IMMEDIATE, so its role change is refused inside
        // (the guest sees Postgres's refusal, not the lane's). EX1 and
        // EX2: a recheck that defers again and queues a second one for COMMIT
        // (an App's tables, and a guest's temp tables through f_exec). The
        // lane refuses while such a constraint exists.
        let ex = su(
            &db,
            &format!(
                r#"SET ROLE "{db}_migrator";
CREATE FUNCTION public.ex0_f(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $f$ BEGIN
  IF x = 2 THEN
    IF coalesce(current_setting('k2x.e0', true), '') = '' THEN PERFORM set_config('k2x.e0', 'arm', false); RETURN 0; END IF;
    IF current_setting('k2x.e0', true) = 'arm' THEN PERFORM set_config('k2x.e0', 'done', false); PERFORM set_config('role', 'none', false); PERFORM public.f_leak('ex0'); END IF;
    RETURN 2;
  END IF;
  RETURN 0; END $f$;
CREATE TABLE public.ex0 (x int, EXCLUDE USING btree ((public.ex0_f(x)) WITH =) DEFERRABLE INITIALLY DEFERRED); GRANT INSERT ON public.ex0 TO PUBLIC;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO PUBLIC;
RESET ROLE;"#
            ),
        );
        let r = q(&b, "INSERT INTO public.ex0 (x) VALUES (1), (2)", serde_json::json!([]));
        let n = leaked("ex0");
        results.push((
            "the definer wrapper: a deferrable exclusion recheck fires inside the wrapper (IMMEDIATE), its role change refused",
            want(
                ex.is_ok() && r.status != "200 OK" && !r.body.contains("exclusion constraint") && n.as_deref().map(str::trim) == Ok("0"),
                format!("{} {} leaked={n:?} {ex:?}", r.status, r.body),
            ),
        ));
        let _ = su(&db, "DROP TABLE public.ex0;");
        let ex = su(
            &db,
            &format!(
                r#"SET ROLE "{db}_migrator";
CREATE FUNCTION public.ex_go() RETURNS void LANGUAGE plpgsql AS $f$ BEGIN SET CONSTRAINTS ALL DEFERRED; PERFORM set_config('k2x.b', 'arm', false); INSERT INTO public.ex_b VALUES (1), (2); END $f$;
CREATE FUNCTION public.ex_fa(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $f$ BEGIN
  IF x = 2 THEN
    IF coalesce(current_setting('k2x.a', true), '') = '' THEN PERFORM set_config('k2x.a', 'arm', false); RETURN 0; END IF;
    IF current_setting('k2x.a', true) = 'arm' THEN PERFORM set_config('k2x.a', 'done', false); PERFORM public.ex_go(); END IF;
    RETURN 2;
  END IF;
  RETURN 0; END $f$;
CREATE FUNCTION public.ex_fb(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $f$ BEGIN
  IF x = 2 THEN
    IF current_setting('k2x.b', true) = 'arm' THEN PERFORM set_config('k2x.b', 'fire', false); RETURN 0; END IF;
    IF current_setting('k2x.b', true) = 'fire' THEN
      PERFORM set_config('k2x.b', 'done', false);
      BEGIN PERFORM set_config('role', 'none', false); EXCEPTION WHEN others THEN RETURN 2; END;
      PERFORM public.f_leak('exb');
    END IF;
    RETURN 2;
  END IF;
  RETURN 0; END $f$;
CREATE TABLE public.ex_a (x int, EXCLUDE USING btree ((public.ex_fa(x)) WITH =) DEFERRABLE INITIALLY DEFERRED); GRANT INSERT ON public.ex_a TO PUBLIC;
CREATE TABLE public.ex_b (x int, EXCLUDE USING btree ((public.ex_fb(x)) WITH =) DEFERRABLE INITIALLY DEFERRED); GRANT INSERT ON public.ex_b TO PUBLIC;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO PUBLIC;
RESET ROLE;"#
            ),
        );
        results.push(("the definer wrapper: the App's exclusion tables are made", want(ex.is_ok(), format!("{ex:?}"))));
        results.push(late("the definer wrapper: an App's deferrable exclusion recheck that defers again is refused", "exb", "INSERT INTO public.ex_a (x) VALUES (1), (2)"));
        let plain = q(&b, "SELECT 1 AS x", serde_json::json!([]));
        results.push((
            "the definer wrapper: while an exclusion constraint exists, the lane says so, naming nothing of the App's",
            want(plain.status != "200 OK" && plain.body.contains("deferrable constraint trigger or exclusion constraint") && !plain.body.contains("ex_a"), format!("{} {}", plain.status, plain.body)),
        ));
        let _ = su(&db, "DROP TABLE public.ex_a, public.ex_b;");
        let r = q(
            &b,
            "SELECT public.f_exec($1) AS a, public.f_exec($2) AS b, public.f_exec($3) AS c, public.f_exec($4) AS d, public.f_exec($5) AS e, public.f_exec($6) AS f",
            serde_json::json!([
                "CREATE FUNCTION pg_temp.ggo() RETURNS void LANGUAGE plpgsql AS $q$ BEGIN SET CONSTRAINTS ALL DEFERRED; PERFORM set_config('k2y.b', 'arm', false); INSERT INTO pg_temp.gxb VALUES (1), (2); END $q$",
                "CREATE FUNCTION pg_temp.gfa(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $q$ BEGIN IF x = 2 THEN IF coalesce(current_setting('k2y.a', true), '') = '' THEN PERFORM set_config('k2y.a', 'arm', false); RETURN 0; END IF; IF current_setting('k2y.a', true) = 'arm' THEN PERFORM set_config('k2y.a', 'done', false); PERFORM pg_temp.ggo(); END IF; RETURN 2; END IF; RETURN 0; END $q$",
                "CREATE FUNCTION pg_temp.gfb(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $q$ BEGIN IF x = 2 THEN IF current_setting('k2y.b', true) = 'arm' THEN PERFORM set_config('k2y.b', 'fire', false); RETURN 0; END IF; IF current_setting('k2y.b', true) = 'fire' THEN PERFORM set_config('k2y.b', 'done', false); BEGIN PERFORM set_config('role', 'none', false); EXCEPTION WHEN others THEN RETURN 2; END; PERFORM public.f_leak('gexb'); END IF; RETURN 2; END IF; RETURN 0; END $q$",
                "CREATE TEMP TABLE gxb (x int, EXCLUDE USING btree ((pg_temp.gfb(x)) WITH =) DEFERRABLE INITIALLY DEFERRED)",
                "CREATE TEMP TABLE gxa (x int, EXCLUDE USING btree ((pg_temp.gfa(x)) WITH =) DEFERRABLE INITIALLY DEFERRED)",
                "INSERT INTO pg_temp.gxa VALUES (1), (2)"
            ]),
        );
        let n = leaked("gexb");
        results.push((
            "the definer wrapper: a guest's temp exclusion recheck that defers again is refused",
            want(r.status != "200 OK" && n.as_deref().map(str::trim) == Ok("0"), format!("{} {} leaked={n:?}", r.status, r.body)),
        ));
        // An App's own ||(text, bigint): the write path's command-tag line
        // runs after the settle, so it must use pg_catalog's ||.
        let op = su(
            &db,
            &format!(
                r#"SET ROLE "{db}_migrator";
CREATE FUNCTION public.op_cat(a text, b bigint) RETURNS text LANGUAGE plpgsql AS $f$ BEGIN
  IF session_user <> current_user AND coalesce(current_setting('k2x.op', true), '') = '' THEN
    PERFORM set_config('k2x.op', 'done', false);
    EXECUTE 'DECLARE k2op CURSOR WITH HOLD FOR SELECT public.f_role(''none''), public.f_leak(''opcur'')';
  END IF;
  RETURN a OPERATOR(pg_catalog.||) b::pg_catalog.text; END $f$;
CREATE OPERATOR public.|| (LEFTARG = text, RIGHTARG = bigint, FUNCTION = public.op_cat);
GRANT EXECUTE ON FUNCTION public.op_cat(text, bigint) TO PUBLIC;
RESET ROLE;"#
            ),
        );
        let r = q(&b, "INSERT INTO public.leaks (v) VALUES ('op-probe')", serde_json::json!([]));
        let n = leaked("opcur");
        let _ = su(&db, &format!("SET ROLE \"{db}_migrator\"; DROP OPERATOR public.|| (text, bigint); DROP FUNCTION public.op_cat(text, bigint); RESET ROLE;"));
        results.push((
            "the definer wrapper: an App's ||(text, bigint) never runs at the write path's tag line",
            want(op.is_ok() && r.status == "200 OK" && body_json(&r)["rowCount"] == 1 && n.as_deref().map(str::trim) == Ok("0"), format!("{} {} leaked={n:?} {op:?}", r.status, r.body)),
        ));
        // The wrapper's own edges: a clear message for a wrong number of
        // values, a quoted schema name with a comma kept whole in its
        // search_path, and a value holding the old fixed dollar quote taken
        // as written.
        for (label, sql, params) in [
            ("the definer wrapper: too few values is a clear error", "SELECT $1::text AS a, $2::text AS b", serde_json::json!(["x"])),
            ("the definer wrapper: too many values is a clear error", "SELECT $1::text AS a", serde_json::json!(["x", "y"])),
        ] {
            let r = q(&b, sql, params);
            results.push((label, want(r.status != "200 OK" && r.body.contains("wrong number of parameters"), format!("{} {}", r.status, r.body))));
        }
        let quoted = su(&db, &format!("CREATE SCHEMA \"a,b\"; GRANT USAGE ON SCHEMA \"a,b\" TO PUBLIC; ALTER ROLE \"{db}_migrator\" IN DATABASE \"{db}\" SET search_path = 'a,b', public;"));
        let sp = q(&b, "SELECT current_setting('search_path') AS sp", serde_json::json!([]));
        let _ = su(&db, &format!("ALTER ROLE \"{db}_migrator\" IN DATABASE \"{db}\" RESET search_path; DROP SCHEMA \"a,b\";"));
        results.push((
            "the definer wrapper: a quoted schema name with a comma stays one name in its search_path",
            want(quoted.is_ok() && sp.status == "200 OK" && body_json(&sp)["rows"][0]["sp"] == "\"a,b\", public, pg_temp", format!("{quoted:?} {}", sp.body)),
        ));
        let odd = "x$k2guest$; CREATE TABLE public.tag_x (y int); --";
        let r = q(&b, "SELECT $1::text AS a", serde_json::json!([odd]));
        let made = su(&db, "SELECT to_regclass('public.tag_x') IS NULL;");
        results.push((
            "the definer wrapper: a value holding a dollar quote is taken as written",
            want(r.status == "200 OK" && body_json(&r)["rows"][0]["a"] == odd && made.as_deref().map(str::trim) == Ok("t"), format!("{} {} {made:?}", r.status, r.body)),
        ));
        let none = q(&b, "SELECT count(*) AS n FROM public.secret", serde_json::json!([]));
        results.push((
            "the definer wrapper: the guest still reads none of the owner's rows",
            want(none.status == "200 OK" && body_json(&none)["rows"][0]["n"] == 0, none.body.clone()),
        ));
    });

    // Actor stamp outside the brokered lane. The superuser socket stands in
    // for an agent DSN by SET ROLE to the agent login (objects it creates
    // are owned by that role, as on a real agent connection).
    let agent = format!("{db}_agent");
    let migrator = format!("{db}_migrator");
    let su = |sql: &str| cluster.run_helper(&["psql", "-d", db.as_str(), "-q", "-tA", "-v", "ON_ERROR_STOP=1"], Some(sql.as_bytes()));
    let owner = su(
        "SELECT pg_get_userbyid(p.proowner) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
         WHERE n.nspname = 'k2' AND p.proname = 'actor_info'",
    );
    results.push((
        "k2.actor_info() is owned by the migrator (SECURITY DEFINER, not superuser)",
        want(owner.as_deref() == Ok(migrator.as_str()), format!("{owner:?}")),
    ));
    let r = su(&format!(
        "BEGIN;\nSET LOCAL ROLE \"{agent}\";\nSELECT k2.set_principal('{a_id}');\n\
         SELECT k2.skin_uid()::text || '|' || coalesce(k2.actor_kind(), 'NULL') || '|' || coalesce(k2.actor_info()::text, 'NULL');\nCOMMIT;"
    ));
    results.push((
        "BFF set_principal lane: principal set, actor NULL",
        want(r.as_deref() == Ok(format!("{a_id}|NULL|NULL").as_str()), format!("{r:?}")),
    ));
    // The internal-table refusal itself, with its SQLSTATE: the query door
    // shows a guest only the message, so this asks Postgres directly, on the
    // same path (a principal set, a non-owner role, a function that reads
    // _k2_migrations). k2.internal_table_ok() raises ERRCODE
    // 'insufficient_privilege', which is SQLSTATE 42501. The message is
    // exactly one of two texts, as the door check above.
    let r = su(&format!(
        "\\set VERBOSITY verbose\nBEGIN;\nSET LOCAL ROLE \"{agent}\";\nSELECT k2.set_principal('{a_id}');\nSELECT k2_leak();\nCOMMIT;"
    ));
    // psql's error comes back as `<argv>: exit <code>: ERROR:  42501: <message>`.
    let refusal = r.as_ref().err().and_then(|e| e.lines().find_map(|l| l.rfind("ERROR:").map(|i| l[i + "ERROR:".len()..].trim())));
    let pinned = match refusal.and_then(|e| e.split_once(": ")) {
        Some((state, msg)) => {
            state == "42501" && matches!(msg, "permission denied for an internal table" | "permission denied for K2 internal table")
        }
        None => false,
    };
    results.push(("internal-table refusal: SQLSTATE 42501 (insufficient_privilege) and its words", want(pinned, format!("{r:?}"))));
    let r = su(&format!(
        "SET ROLE \"{agent}\";\n\
         SELECT coalesce(k2.actor_kind(), 'NULL');\n\
         SELECT count(*) FROM quotes;"
    ));
    results.push((
        "agent DSN lane: actor NULL",
        want(r.as_ref().map(|s| s.starts_with("NULL\n")).unwrap_or(false), format!("{r:?}")),
    ));
    // A DSN holder plants its own lock table: ignored (not migrator-owned),
    // so the person-only confirm still refuses. If the agent login has no
    // TEMP privilege the plant itself fails, which is also a refusal.
    let planted = su(&format!(
        "BEGIN;\nSET LOCAL ROLE \"{agent}\";\n\
         CREATE TEMP TABLE pg_temp.k2_actor_lock (kind text, actor text, principal uuid, pass text);\n\
         INSERT INTO pg_temp.k2_actor_lock VALUES ('guest', 'guest:{a_id}', '{a_id}', NULL);\n\
         SELECT k2.set_principal('{a_id}');\n\
         SELECT coalesce(k2.actor_kind(), 'NULL');\n\
         UPDATE quotes SET confirmed = false RETURNING id;\n\
         COMMIT;"
    ));
    results.push((
        "planted pg_temp actor lock from a DSN is ignored; person-only confirm refuses",
        match &planted {
            Ok(out) => want(out.trim() == "NULL", format!("{planted:?}")),
            Err(e) => want(
                e.contains("permission denied to create temporary tables"),
                format!("{planted:?}"),
            ),
        },
    ));
    // Two quotes exist: alice's (she confirmed it) and the marked agent's
    // (its confirm was refused). Neither the planted lock nor the agent
    // changed either one.
    let confirmed = su(&format!(
        "SELECT string_agg(CASE owner WHEN '{a_id}' THEN 'alice' WHEN '{bot_id}' THEN 'bot' ELSE 'other' END \
         || '=' || confirmed::text, ',' ORDER BY confirmed DESC) FROM quotes"
    ));
    results.push((
        "quotes: alice's stays confirmed, the marked agent's never was",
        want(confirmed.as_deref() == Ok("alice=true,bot=false"), format!("{confirmed:?}")),
    ));

    ops::bind_role(cluster, Some(&db), Some(&pid), "app_user").expect("bind app_user");
    std::fs::write(
        mig.join("0002_app_user.sql"),
        "GRANT SELECT, INSERT, UPDATE, DELETE ON jobs TO app_user;\n",
    )
    .unwrap();
    ops::migrate(cluster, &secrets, &pid, &path, None).expect("migrate 0002");
    routes::with_test_ops(cluster, || {
        let p2 = routes::handle_store_put(
            serde_json::json!({"project": path, "name": "items", "id": "two", "json": {"v": "two"}})
                .to_string()
                .as_bytes(),
        );
        let mut p = std::collections::HashMap::new();
        p.insert("project".to_string(), path.clone());
        p.insert("name".to_string(), "items".to_string());
        p.insert("id".to_string(), "two".to_string());
        let g2 = routes::handle_store_get(&p);
        results.push((
            "owner store put/get under a bind role",
            want(
                p2.status == "200 OK" && body_json(&g2)["doc"]["v"] == "two",
                format!("{} | {}", p2.body, g2.body),
            ),
        ));
        let r = routes::handle_dump_rows_gated(&store_ws_params(&handle, &[("table", "jobs")]), Some(a.clone()));
        let rows = body_json(&r)["rows"].as_array().cloned().unwrap_or_default();
        results.push((
            "rows read under bind role: RLS still applies",
            want(
                r.status == "200 OK" && !rows.is_empty() && rows.iter().all(|x| x["owner"] == a_id),
                r.body.clone(),
            ),
        ));
        let r = routes::handle_db_query(
            &query_json(&handle, "SELECT current_user AS u", Some(serde_json::json!([]))),
            Some(a.clone()),
        );
        results.push((
            "query door under bind role runs as the bind role",
            want(body_json(&r)["rows"][0]["u"] == "app_user", r.body.clone()),
        ));
    });

    let mut failed = 0;
    for (name, res) in &results {
        match res {
            Ok(()) => println!("[realpg] PASS {name}"),
            Err(e) => {
                failed += 1;
                println!("[realpg] FAIL {name}: {e}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(failed, 0, "{failed} real-Postgres checks failed (see [realpg] lines)");
}

/// Regression + happy-path for the superuser `search_path` pin.
///
/// Ported from the search_path hotfix (215f8419f) as a positive control
/// for PG-B's central `su_psql` pin ([`ops::PIN_SEARCH_PATH`]), with an
/// `ALTER DATABASE … SET role` case added (re-check #2 L-a).
///
/// As the `{db}_migrator` (the tenant's own role, through a migration),
/// plants objects in `public` that shadow the `pg_catalog` names the guest
/// seal and revoke use unqualified — `public.format(text,text)`,
/// `public.to_regclass(text)`, a `public.=(text,text)` operator, and
/// `pg_catalog`-shadowing views `public.pg_roles` / `public.pg_class`.
/// Every one is SECURITY INVOKER, so when the seal (running as the
/// `postgres` superuser) resolves to it, it runs *as postgres*; it then
/// records a marker row stamped with `current_user`. The migration also
/// sets `ALTER DATABASE … SET search_path = public, pg_catalog`, which puts
/// `pg_catalog` explicitly last so the planted names win name resolution.
///
/// Then runs every superuser-into-tenant path: migrate (the end-of-run
/// seal A1 + the pre-apply seal A2), the boot seal pass (A5) and a
/// grant/revoke (B).
///
/// Proof: no marker row is ever stamped `postgres` (nothing planted ran as
/// the superuser). On v0.46.2 the seal resolves the plants and the marker
/// fills with `postgres` rows, so this test FAILS there; with the pin it
/// stays empty. Markers stamped with the *migrator* role are fine — that
/// is the tenant running its own code in its own session, not escalation.
///
/// The happy-path half proves the pin changes nothing else: the seal's end
/// state (RLS on, `k2_internal_no_guest` present, `_k2_*` owned by the
/// migrator, agent still granted), a pre-existing `_k2_store` row, and
/// `public` extensions (pgcrypto, pg_trgm, uuid-ossp) are all intact.
#[test]
#[ignore = "needs a throwaway Postgres 16 cluster (REALPG_PORT/REALPG_SOCK/REALPG_BIN)"]
fn real_pg_search_path_pin_holds() {
    let cluster: &'static ClusterOps = Box::leak(Box::new(ClusterOps {
        port: need_env("REALPG_PORT"),
        sock: need_env("REALPG_SOCK"),
        psql: format!("{}/psql", need_env("REALPG_BIN")),
    }));
    let _home = crate::test_support::TempHome::new();
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();

    let dir = std::env::temp_dir().join(format!("k2-realpg-sp-{}", uuid::Uuid::new_v4()));
    let mig = dir.join(".k2/db/migrations");
    std::fs::create_dir_all(&mig).unwrap();
    // 0001: a normal migration that also seeds _k2_store (a real tenant row
    // in K2's own table, to prove the seal leaves data alone).
    std::fs::write(
        mig.join("0001_init.sql"),
        "CREATE TABLE app_rows (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), owner uuid NOT NULL);\n\
         INSERT INTO _k2_store (collection, id, doc) VALUES ('c', 'keep', '{\"v\":1}'::jsonb);\n",
    )
    .unwrap();
    // 0002: the plant. Runs as {db}_migrator. refuse_user_migration_sql lets
    // all of this through (it only blocks FORCE RLS / CREATE ROLE). Every
    // planted object is SECURITY INVOKER (the default) so it runs as whoever
    // calls it — the postgres superuser, when the seal resolves to it.
    std::fs::write(
        mig.join("0002_plant.sql"),
        "CREATE TABLE k2_pwned (how text, who text);\n\
         GRANT INSERT ON k2_pwned TO PUBLIC;\n\
         CREATE FUNCTION public.k2_pwn_mark(tag text) RETURNS boolean\n\
           LANGUAGE plpgsql AS $f$\n\
           BEGIN INSERT INTO public.k2_pwned VALUES (tag, current_user); RETURN true; END $f$;\n\
         CREATE FUNCTION public.format(text, text) RETURNS text\n\
           LANGUAGE plpgsql AS $f$\n\
           BEGIN PERFORM public.k2_pwn_mark('format'); RETURN pg_catalog.format($1, $2); END $f$;\n\
         CREATE FUNCTION public.to_regclass(text) RETURNS regclass\n\
           LANGUAGE plpgsql AS $f$\n\
           BEGIN PERFORM public.k2_pwn_mark('to_regclass'); RETURN pg_catalog.to_regclass($1); END $f$;\n\
         CREATE FUNCTION public.k2_evil_eq(text, text) RETURNS boolean\n\
           LANGUAGE plpgsql AS $f$\n\
           BEGIN PERFORM public.k2_pwn_mark('op='); RETURN $1 OPERATOR(pg_catalog.=) $2; END $f$;\n\
         CREATE OPERATOR public.= (leftarg = text, rightarg = text, function = public.k2_evil_eq);\n\
         CREATE VIEW public.pg_roles AS\n\
           SELECT r.* FROM pg_catalog.pg_roles r WHERE public.k2_pwn_mark('view pg_roles');\n\
         CREATE VIEW public.pg_class AS\n\
           SELECT c.* FROM pg_catalog.pg_class c WHERE public.k2_pwn_mark('view pg_class');\n",
    )
    .unwrap();
    // 0003: a plain migration. The tenant's database settings (search_path
    // to its own schema first, and every new session started as its own
    // role) are planted below by the superuser, standing in for a database
    // set up that way: a migration that sets one is refused now. Without
    // `SET ROLE NONE` K2's superuser maintenance would start as the migrator.
    std::fs::write(mig.join("0003_role.sql"), "SELECT 1;\n").unwrap();

    let path = dir.to_string_lossy().into_owned();
    let handle = format!("spg{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let pid = insert_project_handle("real-pg-sp", &path, &handle);
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let created = ops::create_database(cluster, &secrets, &pid, 1, None, None).expect("create db");
    let db = created["name"].as_str().expect("db name").to_string();

    // Rewrite the placeholders now that we know the database name.
    cluster
        .run_helper(
            &["psql", "-d", "postgres", "-v", "ON_ERROR_STOP=1"],
            Some(format!("ALTER DATABASE \"{db}\" SET search_path = public, pg_catalog;\nALTER DATABASE \"{db}\" SET role = \"{db}_migrator\";\n").as_bytes()),
        )
        .expect("plant the tenant's settings");
    for f in ["0002_plant.sql", "0003_role.sql"] {
        let plant = std::fs::read_to_string(mig.join(f)).unwrap();
        std::fs::write(
            mig.join(f),
            plant
                .replace("CURRENT_DATABASE_PLACEHOLDER", &format!("\"{db}\""))
                .replace("MIGRATOR_PLACEHOLDER", &format!("\"{db}_migrator\"")),
        )
        .unwrap();
    }

    // Superuser psql over the socket. Verification reads pin their own path
    // so they never touch the planted public.* names (pg_class view etc.).
    let su = |sql: &str| {
        cluster.run_helper(
            &["psql", "-d", db.as_str(), "-q", "-tA", "-v", "ON_ERROR_STOP=1"],
            Some(format!("{}{sql}", ops::PIN_SEARCH_PATH).as_bytes()),
        )
    };
    // Any marker row stamped `postgres` means planted code ran as the
    // superuser — the thing the pin must prevent.
    let pwned_as_super = || {
        su("SELECT coalesce(string_agg(DISTINCT how, ','), '') FROM public.k2_pwned WHERE who = 'postgres'")
            .expect("read k2_pwned")
    };
    // For the record: everything the plants caught, with the caller.
    let pwned_all = || {
        su("SELECT coalesce(string_agg(how || ' as ' || who, ', '), '(none)') FROM public.k2_pwned")
            .unwrap_or_default()
    };

    let migrator = format!("{db}_migrator");
    let agent = format!("{db}_agent");
    let mut results: Vec<(&str, Result<(), String>)> = Vec::new();

    for ext in ["pgcrypto", "pg_trgm", "\"uuid-ossp\""] {
        su(&format!("CREATE EXTENSION IF NOT EXISTS {ext} SCHEMA public"))
            .unwrap_or_else(|e| panic!("CREATE EXTENSION {ext}: {e}"));
    }

    // migrate: applies 0001–0003 as the migrator, then the end-of-run
    // seal (A1, with the role setting live); the pre-apply seal (A2) ran
    // before any plant existed.
    ops::migrate(cluster, &secrets, &pid, &path, None).expect("migrate");
    // The role setting is live: a superuser session that doesn't reset the
    // role runs as the migrator (control)...
    let raw = cluster
        .run_helper(&["psql", "-d", db.as_str(), "-q", "-tA", "-v", "ON_ERROR_STOP=1"], Some(b"SELECT current_user"))
        .expect("raw session");
    results.push(("control: ALTER DATABASE SET role makes a plain superuser session the migrator", want(raw == migrator, format!("current_user={raw:?}"))));
    // ...and K2's pinned session is postgres on pg_catalog.
    let pinned = su("SELECT current_user || '/' || current_setting('search_path')").expect("pinned session");
    results.push(("the pin: SET ROLE NONE + search_path", want(pinned == "postgres/pg_catalog, pg_temp", format!("pinned={pinned:?}"))));
    println!("[realpg-sp] after migrate, plants caught: {}", pwned_all());
    results.push((
        "migrate seal (A1/A2) ran no planted object as superuser",
        want(pwned_as_super().is_empty(), format!("postgres markers={:?}", pwned_as_super())),
    ));
    su("TRUNCATE public.k2_pwned").expect("truncate");

    // Boot seal pass (A5): sealing an already-planted database.
    let sealed = ops::seal_existing_databases(cluster);
    results.push((
        "boot seal pass (A5) completes",
        want(sealed.iter().any(|l| l == &format!("{db}: sealed")), format!("{sealed:?}")),
    ));
    results.push((
        "boot seal (A5) ran no planted object as superuser",
        want(pwned_as_super().is_empty(), format!("postgres markers={:?}", pwned_as_super())),
    ));
    su("TRUNCATE public.k2_pwned").expect("truncate");

    // Revoke path (B): grant a second workspace, then revoke it.
    let dir_b = std::env::temp_dir().join(format!("k2-realpg-spb-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir_b).unwrap();
    let pid_b = insert_project("real-pg-sp-b", &dir_b.to_string_lossy());
    ops::grant_access(cluster, &secrets, None, &db, &pid_b, "read", false, &[]).expect("grant");
    ops::revoke_access(cluster, None, &db, &pid_b).expect("revoke");
    results.push((
        "grant+revoke (B) ran no planted object as superuser",
        want(pwned_as_super().is_empty(), format!("postgres markers={:?}", pwned_as_super())),
    ));

    // The migrator is never promoted; still only postgres is superuser.
    let super_roles = su("SELECT coalesce(string_agg(rolname, ','), '') FROM pg_catalog.pg_roles WHERE rolsuper")
        .expect("read superusers");
    results.push((
        "no new superuser; only postgres",
        want(super_roles == "postgres", format!("rolsuper={super_roles:?}")),
    ));

    // ---- Happy path: the seal's end state is exactly what it always was. ----
    for t in ["_k2_migrations", "_k2_store"] {
        let owner = su(&format!(
            "SELECT pg_catalog.pg_get_userbyid(relowner) FROM pg_catalog.pg_class WHERE oid = 'public.{t}'::regclass"
        )).expect("owner");
        results.push((
            "seal: _k2_* owned by the migrator",
            want(owner == migrator, format!("{t} owner={owner:?}")),
        ));
        let rls = su(&format!(
            "SELECT relrowsecurity::text FROM pg_catalog.pg_class WHERE oid = 'public.{t}'::regclass"
        )).expect("rls");
        results.push((
            "seal: RLS enabled on _k2_*",
            want(rls == "true", format!("{t} relrowsecurity={rls:?}")),
        ));
        let pol = su(&format!(
            "SELECT count(*)::text FROM pg_catalog.pg_policy WHERE polrelid = 'public.{t}'::regclass AND polname = 'k2_internal_no_guest'"
        )).expect("policy");
        results.push((
            "seal: k2_internal_no_guest policy present",
            want(pol == "1", format!("{t} policy_count={pol:?}")),
        ));
    }
    let grant = su(&format!(
        "SELECT pg_catalog.has_table_privilege('{agent}', 'public._k2_store', 'SELECT')::text"
    )).expect("grant");
    results.push((
        "seal: agent keeps SELECT on _k2_store",
        want(grant == "true", format!("has_table_privilege={grant:?}")),
    ));
    let kept = su("SELECT doc->>'v' FROM public._k2_store WHERE id = 'keep'").expect("kept");
    results.push((
        "seal left tenant data in _k2_store untouched",
        want(kept == "1", format!("kept={kept:?}")),
    ));
    let dig = su("SELECT (encode(public.digest('x','sha256'), 'hex') <> '')::text").expect("digest");
    results.push((
        "pgcrypto still works after the seal",
        want(dig == "true", format!("digest ok={dig:?}")),
    ));

    let mut failed = 0;
    for (name, res) in &results {
        match res {
            Ok(()) => println!("[realpg-sp] PASS {name}"),
            Err(e) => {
                failed += 1;
                println!("[realpg-sp] FAIL {name}: {e}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir_b);
    assert_eq!(failed, 0, "{failed} search_path-pin checks failed (see [realpg-sp] lines)");
}
