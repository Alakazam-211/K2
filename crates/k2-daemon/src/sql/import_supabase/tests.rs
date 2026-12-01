//! The mapper's reading, without Postgres: a table of contents, grants,
//! COPY rows, the reference scan and the migration map, from text shaped as
//! `pg_restore` 17 prints it for a synthetic Supabase-style dump. The real
//! restore is `real_pg.rs`.

use std::collections::BTreeSet;

use super::copy::{decode_field, parse_copy, parse_text_array};
use super::toc::{classify, parse_line, Extract};
use super::*;

/// A table of contents as `pg_restore -l` printed it for the synthetic
/// dump the real-Postgres test makes (trimmed), plus Supabase's usual extras.
const TOC: &str = ";
; Archive created at 2026-11-22 06:08:16 MST
;     Format: CUSTOM
;
; Selected TOC Entries:
;
7; 2615 16389 SCHEMA - auth postgres
8; 2615 16390 SCHEMA - extensions postgres
12; 2615 16395 SCHEMA - app_private postgres
3358; 0 0 ACL - SCHEMA public pg_database_owner
3370; 0 0 ACL - SCHEMA auth supabase_admin
11; 2615 16393 SCHEMA - realtime postgres
9; 2615 16391 SCHEMA - storage postgres
2; 3079 16394 EXTENSION - pgcrypto
3359; 0 0 COMMENT - EXTENSION pgcrypto
3; 3079 16431 EXTENSION - uuid-ossp
3360; 0 0 COMMENT - EXTENSION \"uuid-ossp\"
4; 3079 16432 EXTENSION - pg_graphql
5; 3079 16433 EXTENSION - pg_stat_statements
6; 3079 16434 EXTENSION - postgis
273; 1255 16469 FUNCTION auth uid() postgres
274; 1255 16473 FUNCTION public f(integer, text) postgres
3361; 0 0 ACL public FUNCTION f(a integer, b text) postgres
224; 1259 16442 TABLE auth users postgres
226; 1259 16456 TABLE public profiles postgres
3362; 0 0 ACL public TABLE profiles postgres
227; 1259 16457 TABLE storage objects supabase_storage_admin
3349; 0 16442 TABLE DATA auth users postgres
3351; 0 16456 TABLE DATA public profiles postgres
3350; 0 16449 TABLE DATA supabase_migrations schema_migrations postgres
3352; 0 16457 TABLE DATA storage objects supabase_storage_admin
3353; 0 16458 TABLE DATA storage buckets supabase_storage_admin
3200; 2620 16476 TRIGGER auth users on_auth_user_created postgres
3201; 2620 16477 TRIGGER storage objects update_objects_updated_at supabase_storage_admin
3199; 2606 16464 FK CONSTRAINT public profiles profiles_id_fkey postgres
3347; 3256 16470 POLICY public profiles Own rows, with space postgres
3348; 3256 16471 POLICY storage objects Avatars are readable postgres
3346; 0 16456 ROW SECURITY public profiles postgres
3354; 6104 16474 PUBLICATION - supabase_realtime postgres
3355; 3466 16480 EVENT TRIGGER - issue_graphql_placeholder supabase_admin
2107; 826 16471 DEFAULT ACL public DEFAULT PRIVILEGES FOR TABLES postgres
";

/// The two pending triggers' definitions, as `pg_restore -s` prints them.
const TRIGGERS: &str = "--
-- Name: users on_auth_user_created; Type: TRIGGER; Schema: auth; Owner: -
--

CREATE TRIGGER on_auth_user_created AFTER INSERT ON auth.users FOR EACH ROW EXECUTE FUNCTION public.handle_new_user();

--
-- Name: objects update_objects_updated_at; Type: TRIGGER; Schema: storage; Owner: -
--

CREATE TRIGGER update_objects_updated_at BEFORE UPDATE ON storage.objects FOR EACH ROW EXECUTE FUNCTION storage.update_updated_at_column();
";

fn trusted() -> BTreeSet<String> {
    ["pgcrypto", "uuid-ossp", "pg_trgm", "citext"].iter().map(|s| s.to_string()).collect()
}

#[test]
fn toc_lines_parse_with_multi_word_kinds_and_spaces_in_tags() {
    let e = parse_line("3347; 3256 16470 POLICY public profiles Own rows, with space postgres").unwrap();
    assert_eq!((e.desc, e.ns.as_str(), e.first(), e.owner()), ("POLICY", "public", "profiles", "postgres"));
    assert_eq!(e.tag(), "profiles Own rows, with space");
    let e = parse_line("3349; 0 16442 TABLE DATA auth users postgres").unwrap();
    assert_eq!((e.desc, e.ns.as_str(), e.first()), ("TABLE DATA", "auth", "users"));
    let e = parse_line("2107; 826 16471 DEFAULT ACL public DEFAULT PRIVILEGES FOR TABLES postgres").unwrap();
    assert_eq!(e.desc, "DEFAULT ACL");
    let e = parse_line("2; 3079 16394 EXTENSION - pgcrypto ").unwrap();
    assert_eq!((e.desc, e.first(), e.owner()), ("EXTENSION", "pgcrypto", ""));
    assert!(parse_line("; Selected TOC Entries:").is_none());
    assert!(parse_line("not; a line").is_none());
}

#[test]
fn the_table_of_contents_is_sorted_into_keep_grants_extracts_and_drops() {
    let mut p = classify(TOC, &trusted());
    assert_eq!(p.pending_triggers.len(), 2, "triggers on auth.users and storage.objects wait for their definitions");
    toc::decide_triggers(&mut p, TRIGGERS);
    assert!(p.pending_triggers.is_empty());
    let kept = p.keep.join("\n");
    for k in ["SCHEMA - app_private", "EXTENSION - pgcrypto", "COMMENT - EXTENSION \"uuid-ossp\"", "FUNCTION public f", "TABLE public profiles", "TABLE DATA public profiles", "POLICY public profiles", "ROW SECURITY public profiles", "FK CONSTRAINT"] {
        assert!(kept.contains(k), "kept: {k}\n{kept}");
    }
    assert!(kept.contains("TRIGGER auth users on_auth_user_created"), "the App's sign-up trigger stays on K2's auth.users");
    assert!(p.kept_on_supabase_tables.iter().any(|k| k.contains("public.handle_new_user")), "{:?}", p.kept_on_supabase_tables);
    assert!(kept.contains("POLICY storage objects Avatars are readable"), "the App's Storage policy stays");
    for d in ["SCHEMA - auth", "SCHEMA - storage", "FUNCTION auth uid", "TABLE auth users", "update_objects_updated_at", "pg_graphql", "PUBLICATION", "EVENT TRIGGER", "TABLE storage objects"] {
        assert!(!kept.contains(d), "dropped: {d}");
    }
    assert_eq!(p.acl.len(), 4, "public schema, f(), profiles, default privileges: {:?}", p.acl);
    assert!(!p.acl.iter().any(|a| a.contains("SCHEMA auth")), "grants on a dropped schema go with it");
    assert_eq!(p.extract.keys().copied().collect::<Vec<_>>(), vec![Extract::AuthUsers, Extract::Migrations, Extract::StorageBuckets, Extract::StorageObjects]);
    assert_eq!(p.carried_extensions.iter().cloned().collect::<Vec<_>>(), vec!["pgcrypto", "uuid-ossp"]);
    assert!(p.dropped_extensions.contains("pg_graphql") && p.dropped_extensions.contains("pg_stat_statements"));
    assert!(p.dropped_schemas.contains_key("auth") && p.dropped_schemas.contains_key("realtime") && p.dropped_schemas.contains_key("extensions"));
    assert_eq!(p.unresolved.len(), 1, "postgis isn't on the box: {:?}", p.unresolved);
    assert!(p.unresolved.iter().next().unwrap().object.contains("postgis"));
    assert!(p.notes.iter().any(|n| n.contains("supabase_realtime")) && p.notes.iter().any(|n| n.contains("pg_stat_statements")));
    assert_eq!((p.tables, p.policies, p.functions), (1, 2, 1));
}

/// The grants as `pg_restore -f - --no-owner` printed them.
const ACL_SCRIPT: &str = "--
-- Name: SCHEMA public; Type: ACL; Schema: -; Owner: -
--

GRANT USAGE ON SCHEMA public TO anon;
GRANT USAGE ON SCHEMA public TO postgres;
REVOKE ALL ON FUNCTION public.f(a integer, b text) FROM PUBLIC;
GRANT ALL ON FUNCTION public.f(a integer, b text) TO authenticated;
GRANT ALL ON TABLE public.profiles TO anon;
GRANT ALL ON TABLE public.profiles TO service_role;
GRANT INSERT,REFERENCES,DELETE,TRIGGER,TRUNCATE,MAINTAIN,UPDATE ON TABLE public.profiles TO supabase_admin;
GRANT SELECT ON TABLE public.profiles TO supabase_admin WITH GRANT OPTION;
GRANT SELECT ON TABLE public.profiles TO \"App Reporter\";
SET SESSION AUTHORIZATION supabase_admin;
GRANT SELECT ON TABLE public.profiles TO anon;
RESET SESSION AUTHORIZATION;
ALTER DEFAULT PRIVILEGES FOR ROLE postgres IN SCHEMA public GRANT ALL ON TABLES TO anon;
ALTER DEFAULT PRIVILEGES FOR ROLE postgres IN SCHEMA public GRANT ALL ON TABLES TO dashboard_user;
ALTER DEFAULT PRIVILEGES FOR ROLE supabase_admin IN SCHEMA public GRANT ALL ON TABLES TO service_role;
ALTER DEFAULT PRIVILEGES FOR ROLE \"App Owner\" IN SCHEMA public GRANT ALL ON TABLES TO anon;
";

#[test]
fn grants_map_to_the_standard_roles_and_postgres_defaults_become_the_migrators() {
    let out = acl::rewrite(ACL_SCRIPT, "ws_x_migrator").unwrap();
    assert_eq!(
        out.statements,
        vec![
            "GRANT USAGE ON SCHEMA public TO anon;",
            "REVOKE ALL ON FUNCTION public.f(a integer, b text) FROM PUBLIC;",
            "GRANT ALL ON FUNCTION public.f(a integer, b text) TO authenticated;",
            "GRANT ALL ON TABLE public.profiles TO anon;",
            "GRANT ALL ON TABLE public.profiles TO service_role;",
            "GRANT SELECT ON TABLE public.profiles TO anon;",
            "ALTER DEFAULT PRIVILEGES FOR ROLE \"ws_x_migrator\" IN SCHEMA public GRANT ALL ON TABLES TO anon;",
        ]
    );
    assert_eq!(out.kept, 7);
    assert_eq!(out.dropped_internal, 5, "postgres, supabase_admin ×2, dashboard_user, supabase_admin's defaults");
    assert_eq!(out.dropped_roles.iter().cloned().collect::<Vec<_>>(), vec!["App Owner", "App Reporter"]);
    let err = acl::rewrite("GRANT SELECT ON TABLE public.x\n  TO anon;\n", "m").unwrap_err();
    assert!(err.contains("spans lines"), "{err}");
    assert!(acl::rewrite("COMMENT ON TABLE x IS 'y';\n", "m").is_err(), "never guesses at a statement it doesn't read");
}

#[test]
fn copy_blocks_and_text_arrays_decode() {
    let script = "SET row_security = off;\n\nCOPY supabase_migrations.schema_migrations (version, statements, name) FROM stdin;\n\
20240202120000\t\\N\t\\N\n\
20240101120000\t{\"create table a (x int)\",\"with \\\\\"quote\\\\\" and \\\\\\\\back, comma\"}\tinit\n\\.\n\n";
    let t = parse_copy(script, "supabase_migrations.schema_migrations").unwrap().expect("a block");
    assert_eq!(t.columns, vec!["version", "statements", "name"]);
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.get(&t.rows[0], "name"), None);
    let arr = parse_text_array(t.get(&t.rows[1], "statements").unwrap()).unwrap();
    assert_eq!(arr, vec![Some("create table a (x int)".to_string()), Some("with \"quote\" and \\back, comma".to_string())]);
    assert_eq!(parse_text_array("{a,NULL,\"b c\"}").unwrap(), vec![Some("a".into()), None, Some("b c".into())]);
    assert_eq!(parse_text_array("{}").unwrap(), Vec::<Option<String>>::new());
    assert!(parse_text_array("{{1}}").is_err());
    assert_eq!(decode_field("a\\tb\\nc\\\\d\\101\\x42").unwrap().as_deref(), Some("a\tb\nc\\dAB"));
    assert_eq!(decode_field("\\N").unwrap(), None);
    // An email with a quote decodes as written; one with a NUL (octal or
    // hex) is refused: Postgres text can't hold one, and psql would read a
    // line only up to it.
    assert_eq!(decode_field("o'neil@example.com").unwrap().as_deref(), Some("o'neil@example.com"));
    for f in ["a\\000'@example.com", "a\\x00'@example.com", "a\\0b"] {
        assert!(decode_field(f).unwrap_err().contains("NUL"), "{f}");
    }
    assert!(parse_copy("COPY auth.users (id) FROM stdin;\nx\n", "auth.users").is_err(), "a block that never ends");
    assert!(parse_copy("INSERT INTO auth.users VALUES (1);\n", "auth.users").unwrap_err().contains("--inserts"));
    assert_eq!(parse_copy("nothing here\n", "auth.users").unwrap(), None);
    let quoted = parse_copy("COPY public.t (id, \"Odd, Name\") FROM stdin;\n1\tx\n\\.\n", "public.t").unwrap().unwrap();
    assert_eq!(quoted.columns, vec!["id", "Odd, Name"]);
}

#[test]
fn the_scan_lists_what_k2_does_not_carry_and_never_what_it_does() {
    let script = "--\n-- Name: notify(); Type: FUNCTION; Schema: public; Owner: -\n--\n\
CREATE FUNCTION public.notify() RETURNS void LANGUAGE plpgsql AS $$ BEGIN PERFORM net.http_post('https://x'); PERFORM cron.schedule('a', '* * * * *', 'select 1'); END $$;\n\
--\n-- Name: secrets_v; Type: VIEW; Schema: public; Owner: -\n--\n\
CREATE VIEW public.secrets_v AS SELECT decrypted_secret FROM vault.decrypted_secrets;\n\
--\n-- Name: me(); Type: FUNCTION; Schema: public; Owner: -\n--\n\
CREATE FUNCTION public.me() RETURNS uuid LANGUAGE sql AS $$ SELECT \"auth\".\"uid\"() FROM auth.users u JOIN auth.identities i ON i.user_id = u.id $$;\n\
CREATE TABLE public.t (id uuid DEFAULT extensions.uuid_generate_v4(), my_net int, public_net int);\n\
SELECT x.my_net, storage.foldername(name), storage.search('a') FROM public.net_things x;\n\
--\n-- Name: t p; Type: POLICY; Schema: public; Owner: -\n--\n\
CREATE POLICY p ON public.t FOR SELECT TO authenticated, supabase_auth_admin USING ((auth.uid() = id));\n\
CREATE POLICY q ON public.t TO anon USING (true);\n";
    let found: Vec<(String, String)> = scan::scan(script).into_iter().map(|u| (u.object, u.reference)).collect();
    let refs: Vec<&str> = found.iter().map(|(_, r)| r.as_str()).collect();
    assert!(refs.contains(&"net.http_post") && refs.contains(&"cron.schedule") && refs.contains(&"vault.decrypted_secrets"), "{found:?}");
    assert!(refs.contains(&"auth.identities") && refs.contains(&"storage.search"), "{found:?}");
    assert!(refs.iter().any(|r| r.starts_with("role supabase_auth_admin")), "{found:?}");
    assert!(found.iter().any(|(o, r)| o == "FUNCTION public.notify()" && r == "net.http_post"), "named by object: {found:?}");
    assert_eq!(found.len(), 6, "auth.uid, auth.users, extensions.*, storage.foldername, net_things and anon are fine: {found:?}");
}

#[test]
fn a_function_that_signs_a_user_out_through_auth_sessions_is_carried() {
    let script = "--\n-- Name: revoke_user_sessions(uuid); Type: FUNCTION; Schema: public; Owner: -\n--\n\
CREATE FUNCTION public.revoke_user_sessions(target uuid) RETURNS void LANGUAGE sql SECURITY DEFINER AS $$ DELETE FROM auth.sessions WHERE user_id = target; DELETE FROM auth.refresh_tokens WHERE user_id = target::text $$;\n\
--\n-- Name: mfa(); Type: FUNCTION; Schema: public; Owner: -\n--\n\
CREATE FUNCTION public.mfa() RETURNS bigint LANGUAGE sql AS $$ SELECT count(*) FROM auth.mfa_factors $$;\n";
    let found: Vec<(String, String)> = scan::scan(script).into_iter().map(|u| (u.object, u.reference)).collect();
    assert_eq!(found, vec![("FUNCTION public.mfa()".to_string(), "auth.mfa_factors".to_string())], "auth.sessions and auth.refresh_tokens are K2's now; other auth tables still stop: {found:?}");
    // The import's stand-in has both views (never over lane A's own).
    let a = standin::auth_sql("ws_x_migrator", "ws_x_agent");
    assert!(a.contains(standin::SESSIONS_STANDIN), "{a}");
    for v in ["auth.sessions", "auth.refresh_tokens"] {
        assert!(a.contains(&format!("IF to_regclass('{v}') IS NULL THEN")), "{v}: {a}");
        assert!(a.contains(&format!("CREATE VIEW {v} AS SELECT")), "{v}: {a}");
    }
    // The stand-in's columns are lane A's, in order (CREATE OR REPLACE VIEW
    // replaces it at compat on).
    let cols = |sql: &str, view: &str| -> Vec<String> {
        let at = sql.find(&format!("CREATE VIEW {view} AS SELECT")).or_else(|| sql.find(&format!("CREATE OR REPLACE VIEW {view} AS"))).expect("view");
        let body = &sql[at..];
        let body = &body[..body.find(" FROM ").or_else(|| body.find(" WHERE false")).expect("end")];
        let body = &body[body.find("SELECT ").expect("select") + 7..];
        let (mut out, mut depth, mut cur) = (Vec::new(), 0, String::new());
        for ch in body.chars() {
            match ch {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    out.push(std::mem::take(&mut cur));
                    continue;
                }
                _ => {}
            }
            cur.push(ch);
        }
        out.push(cur);
        out.iter().map(|c| c.rsplit(" AS ").next().unwrap().trim().trim_start_matches("s.").to_string()).collect()
    };
    let lane_a = k2_root_proto::k2_auth::auth_schema_sql("ws_x", "ws_x_authenticator").unwrap();
    for v in ["auth.sessions", "auth.refresh_tokens"] {
        let (ours, theirs) = (cols(standin::SESSIONS_STANDIN, v), cols(&lane_a, v));
        assert_eq!(ours, theirs, "{v}: the same column names in the same order");
    }
}

#[test]
fn migrations_are_numbered_in_version_order_with_their_statements() {
    let t = parse_copy(
        "COPY supabase_migrations.schema_migrations (version, statements, name) FROM stdin;\n\
20240202120000\t{\"alter table a add y int;\"}\tAdd Y!\n\
20240101120000\t{\"create table a (x int)\",\"create index on a (x)\"}\tinit\n\
20240303120000\t\\N\t\\N\n\\.\n",
        "supabase_migrations.schema_migrations",
    )
    .unwrap()
    .unwrap();
    let m = migrations::plan(&t).unwrap();
    let names: Vec<&str> = m.iter().map(|x| x.k2_version.as_str()).collect();
    assert_eq!(names, vec!["0001_init", "0002_add_y", "0003_migration"]);
    assert!(m[0].sql.contains("\ncreate table a (x int);\n\ncreate index on a (x);\n"), "{}", m[0].sql);
    assert!(m[1].sql.contains("alter table a add y int;\n") && !m[1].sql.contains(";;"));
    assert!(m[2].sql.contains("kept no statements"));
    let map = migrations::map_json(&m);
    assert_eq!(map["migrations"][1]["supabase"], "20240202120000");
    assert_eq!(map["migrations"][1]["renamed"], "0002_add_y");
}

#[test]
fn rows_are_written_with_quoted_values_and_force_is_found() {
    let t = parse_copy("COPY auth.users (id, email, encrypted_password, is_anonymous) FROM stdin;\nu1\to'neil@example.com\t$2a$x\t\\N\n\\.\n", "auth.users").unwrap().unwrap();
    let sql = insert_sql("auth.users", &t, &t.rows, standin::AUTH_USER_COLUMNS, &["is_anonymous"]);
    assert_eq!(sql, "INSERT INTO auth.users (\"id\", \"email\", \"is_anonymous\") VALUES\n('u1', 'o''neil@example.com', false);\n");
    assert!(!sql.contains("$2a$"), "never the password");
    assert_eq!(forced_in("ALTER TABLE ONLY public.a FORCE ROW LEVEL SECURITY;\nALTER TABLE public.b ENABLE ROW LEVEL SECURITY;\n"), vec!["public.a"]);
    assert!(standin::roles_ok("anon|false|false|false\nauthenticated|false|false|false\nservice_role|false|false|true\n").is_ok());
    assert!(standin::roles_ok("anon|true|false|false\nauthenticated|false|false|false\nservice_role|false|false|true\n").unwrap_err().starts_with("roles_conflict"));
    assert!(standin::roles_sql().contains("CREATE ROLE service_role NOLOGIN NOINHERIT BYPASSRLS;"));
}

#[test]
fn the_route_needs_a_file_and_a_database() {
    let r = handle(b"{\"project\":\"x\",\"file\":\"d.dump\"}");
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert!(r.body.contains("--db"), "{}", r.body);
    let r = handle(b"not json");
    assert_eq!(r.status, "400 Bad Request");
}

/// T4: Supabase's ledger is written back as it was, every column the dump
/// had, owned by the migrator and closed to every App role.
#[test]
fn supabase_s_ledger_is_kept_row_for_row() {
    let t = parse_copy(
        "COPY supabase_migrations.schema_migrations (version, statements, name, created_by, idempotency_key) FROM stdin;\n\
20240101120000\t{\"create table a (x int)\"}\tinit\tci@example.com\t\\N\n\\.\n",
        migrations::LEDGER,
    )
    .unwrap()
    .unwrap();
    let sql = insert_sql(migrations::LEDGER, &t, &t.rows, migrations::LEDGER_COLUMNS, &[]);
    assert_eq!(
        sql,
        "INSERT INTO supabase_migrations.schema_migrations (\"version\", \"statements\", \"name\", \"created_by\", \"idempotency_key\") VALUES\n\
         ('20240101120000', '{\"create table a (x int)\"}', 'init', 'ci@example.com', NULL);\n"
    );
    let s = migrations::LEDGER_SCHEMA_SQL;
    assert!(s.contains("CREATE TABLE IF NOT EXISTS supabase_migrations.schema_migrations") && s.contains("version text NOT NULL PRIMARY KEY"), "{s}");
    assert!(s.contains("REVOKE ALL ON TABLE supabase_migrations.schema_migrations FROM PUBLIC"), "{s}");
    assert!(!s.contains("GRANT"), "no App role reads or writes the ledger: {s}");
}

/// T4: a file `k2 db migrate` applies to an imported database goes in the
/// ledger too, under a version later than every recorded one.
#[test]
fn later_migrations_are_recorded_in_supabase_s_ledger() {
    use chrono::TimeZone as _;
    let now = chrono::Utc.with_ymd_and_hms(2026, 11, 24, 10, 0, 0).unwrap();
    assert_eq!(crate::sql::ops::next_version_after("", now), "20261124100000");
    assert_eq!(crate::sql::ops::next_version_after("20240101120000", now), "20261124100000", "now is later");
    assert_eq!(crate::sql::ops::next_version_after("20261124100000", now), "20261124100001", "never the same or an older version");
    assert_eq!(crate::sql::ops::next_version_after("20991231235959", now), "21000101000000", "the next second, a real timestamp");
    assert_eq!(crate::sql::ops::next_version_after("99999999999999", now), "100000000000000", "not a timestamp: the next number");
    let s = crate::sql::ops::supabase_ledger_sql("20261124100000", "add_x", "ALTER TABLE a ADD x int; -- it's", true);
    assert_eq!(
        s,
        "INSERT INTO supabase_migrations.schema_migrations (version, name, statements) VALUES ('20261124100000', 'add_x', ARRAY['ALTER TABLE a ADD x int; -- it''s']) ON CONFLICT (version) DO NOTHING;"
    );
    assert!(!crate::sql::ops::supabase_ledger_sql("1", "n", "s", false).contains("ON CONFLICT"), "strict: a reused version fails the transaction");
}

/// The import's `auth` is marked K2's, so `k2 app compat on` takes it over
/// (lane A's `auth`) rather than refusing it as someone else's schema.
#[test]
fn the_imported_auth_schema_is_marked_k2_s() {
    let s = standin::auth_sql("db_migrator", "db_agent");
    let mark = k2_root_proto::k2_auth::AUTH_SCHEMA_MARK;
    assert!(s.contains(&format!("COMMENT ON SCHEMA auth IS '{mark}';")), "{s}");
    assert!(k2_root_proto::k2_auth::auth_schema_owner_query().contains(mark), "the compat check reads the same words");
}

// ── T5: one migration from CI, as SQL text ───────────────────────────

#[test]
fn a_ci_migration_names_a_version_and_a_name() {
    use crate::sql::ops::check_ci_migration as check;
    assert!(check("20240101120000", "create_profiles").is_ok());
    assert!(check("7", "a-b_C9").is_ok());
    for (v, n) in [("", "x"), ("2024-01-01", "x"), ("123456789012345678901", "x"), ("1", ""), ("1", "has space"), ("1", "semi;colon"), ("1", "../up")] {
        let e = check(v, n).unwrap_err();
        assert_eq!(e.code(), "usage", "{v:?} {n:?}");
    }
    assert!(check("1", &"n".repeat(101)).is_err());
}

#[test]
fn a_migration_runs_in_k2_s_transaction_never_its_own() {
    use crate::sql::ops::migration_body as body;
    // An outer BEGIN … COMMIT comes off (the App lane's rule); the rest
    // stays as it was written.
    let b = body("BEGIN;\ncreate table a (x int);\nalter table a enable row level security;\nCOMMIT;\n").unwrap();
    assert_eq!(b, "\ncreate table a (x int);\nalter table a enable row level security;");
    let b = body("START TRANSACTION;\ncreate table a (x int) -- a comment before the ;\n;\nEND;").unwrap();
    assert!(b.trim_start().starts_with("create table a (x int)") && b.ends_with("\n;"), "the end stays past the comment: {b:?}");
    assert_eq!(crate::sql::ops::parse_migration(&b).unwrap().protobuf.stmts.len(), 1, "{b:?}");
    // The script ends it on its own line, whatever it ends with.
    let s = crate::sql::ops::migrate_sql_script(&b, "1_x", "c", None);
    assert_eq!(crate::sql::ops::parse_migration(&s).unwrap().protobuf.stmts.iter().filter(|r| r.stmt.is_some()).count(), 4, "the migration, SET CONSTRAINTS, the pin and the row: {s:?}");
    let plain = "create table a (x int);";
    assert_eq!(body(plain).unwrap(), plain, "no wrapper: untouched");
    // Transaction control inside it would end K2's transaction early.
    for bad in [
        "create table a (x int); commit; create table b (y int);",
        "begin; create table a (x int); rollback;",
        "create table a (x int); COMMIT AND CHAIN;",
        "PREPARE TRANSACTION 'x';",
        "BEGIN; create table a (x int); COMMIT; BEGIN; create table b (y int); COMMIT;",
        // A quote or an escape can't hide one: Postgres's own parse finds it.
        "create table half_a (x int); SELECT E'\\''; COMMIT; create table half_b (x int);",
        "create table a (x text default E'it\\'s'); commit;",
        "select $q$ ; $q$; rollback;",
        "select 'a''b'; /* ; */ end;",
    ] {
        let e = body(bad).unwrap_err();
        assert_eq!(e.code(), "usage", "{bad}");
        assert!(e.hint().contains("runs as one transaction"), "{bad}: {}", e.hint());
    }
    // PREPARE TRANSACTION is refused by the text rule itself, naming it,
    // before anything runs: never left to the server's
    // max_prepared_transactions being 0.
    for bad in ["PREPARE TRANSACTION 'x';", "CREATE TABLE public.tx_p (x int);\nPREPARE TRANSACTION 'k2ci';\n", "BEGIN;\nCREATE TABLE t (x int);\nPREPARE TRANSACTION 'k2ci';\nCOMMIT;"] {
        let e = body(bad).unwrap_err();
        assert!(e.code() == "usage" && e.hint().starts_with("PREPARE TRANSACTION: "), "{bad}: {}", e.hint());
    }
    // A top-level held cursor's query would run at COMMIT, after the check.
    for bad in ["DECLARE c CURSOR WITH HOLD FOR SELECT 1;", "BEGIN;\nDECLARE c CURSOR WITH HOLD FOR SELECT 1;\nCOMMIT;"] {
        let e = body(bad).unwrap_err();
        assert!(e.code() == "usage" && e.hint().contains("WITH HOLD"), "{bad}: {}", e.hint());
    }
    assert!(body("DECLARE c CURSOR FOR SELECT 1;").is_ok(), "a cursor without HOLD ends with the transaction");
    // plpgsql's BEGIN/END, a BEGIN ATOMIC body and savepoints are not
    // transaction control.
    assert!(body("do $$ begin perform 1; end $$;").is_ok());
    assert!(body("create function g() returns int language sql begin atomic select 1; select 2; end; create table z (i int);").is_ok());
    assert!(body("savepoint s; create table a (x int); rollback to savepoint s; release s;").is_ok());
    assert!(body("-- nothing\n").is_err(), "no statement at all");
    assert!(body("BEGIN; COMMIT;").is_err(), "nothing inside the wrapper");
}

#[test]
fn the_ci_script_records_both_ledgers_strictly_after_the_migration() {
    let s = crate::sql::ops::migrate_sql_script("create table a (x int)", "20240101120000_init", "abc", Some(("20240101120000", "init")));
    let (m, k, l) = (s.find("create table a").unwrap(), s.find("INSERT INTO public._k2_migrations").unwrap(), s.find("INSERT INTO supabase_migrations.schema_migrations").unwrap());
    assert!(m < k && k < l, "{s}");
    let pin = s.find("SET LOCAL search_path = pg_catalog, pg_temp;").expect("K2's rows run under pg_catalog's search_path");
    assert!(m < pin && pin < k, "after the migration, before K2's ledger rows: {s}");
    assert!(s.contains("VALUES ('20240101120000_init', 'abc');"), "{s}");
    assert!(!s.contains("ON CONFLICT"), "a reused version fails the transaction: {s}");
    assert!(s.contains("create table a (x int)\n;\n"), "a migration without its last ; still ends before the ledger: {s}");
    // Right after the migration's own statements, as the App lane's
    // migrations: its deferred work fires before K2's rows and the check.
    let imm = s.find("create table a (x int)\n;\nSET CONSTRAINTS ALL IMMEDIATE;\n").expect("constraints immediate right after the migration");
    assert!(imm < pin && s.matches("SET CONSTRAINTS").count() == 1, "{s}");
    let s = crate::sql::ops::migrate_sql_script("select 1;", "1_x", "c", None);
    assert!(!s.contains("supabase_migrations"), "no ledger, no row: {s}");
}

/// A CI migration never changes database- or role-wide settings: found by
/// statement type (pg_query), any setting, SET or RESET, ROLE or USER;
/// text that only mentions one, a session SET and other ALTERs pass.
#[test]
fn a_ci_migration_never_changes_database_or_role_settings() {
    use crate::sql::ops::{parse_migration as parse, refuse_setting_changes as refuse};
    for bad in [
        "ALTER DATABASE ws_x SET standard_conforming_strings = off;",
        "create table a (x int);\nalter database \"ws_x\" set backslash_quote to on;",
        "ALTER DATABASE ws_x SET search_path FROM CURRENT;",
        "ALTER DATABASE ws_x RESET ALL;",
        "ALTER ROLE ws_x_migrator SET standard_conforming_strings TO off;",
        "ALTER ROLE CURRENT_USER IN DATABASE ws_x SET search_path = elsewhere;",
        "ALTER USER ws_x_migrator SET role = anon;",
        "alter role all set statement_timeout = 0;",
        "/* x */ ALTER\n\tDATABASE\nws_x SET standard_conforming_strings = off",
    ] {
        let e = refuse(&parse(bad).unwrap()).unwrap_err();
        assert_eq!(e.code(), "usage", "{bad}");
        assert!(e.hint().contains("can't change database- or role-wide settings"), "{bad}: {}", e.hint());
    }
    let e = refuse(&parse("ALTER DATABASE d SET standard_conforming_strings = off").unwrap()).unwrap_err();
    assert!(e.hint().contains("standard_conforming_strings"), "the setting is named: {}", e.hint());
    for ok in [
        "SELECT 'ALTER DATABASE d SET standard_conforming_strings = off';",
        "-- ALTER ROLE x SET y = z\nCREATE TABLE t (i int);",
        "SET search_path = public; CREATE TABLE t (i int);",
        "ALTER TABLE t ALTER COLUMN i SET DEFAULT 1;",
        "ALTER DATABASE d RENAME TO e;",
    ] {
        assert!(refuse(&parse(ok).unwrap()).is_ok(), "{ok}");
    }
    assert_eq!(parse("CREATE TABLE (").unwrap_err().code(), "usage", "a migration that doesn't parse is refused");
    let check = crate::sql::ops::settings_unchanged_sql("0123456789abcdef0123456789abcdef");
    assert!(check.contains("pg_db_role_setting") && check.contains("OPERATOR(pg_catalog.=) '0123456789abcdef0123456789abcdef'::pg_catalog.text"), "{check}");
    assert!(check.starts_with("SET LOCAL search_path = pg_catalog, pg_temp;\nDO "), "search_path first, then the check: {check}");
    assert!(!check.contains("SET CONSTRAINTS"), "constraints are set immediate right after the migration, not here: {check}");
    // As the App lane's migrations check, in the same order: the settings,
    // a held cursor, then the lane's one predicate (deferrable constraint
    // triggers and deferrable exclusion constraints), not a copy.
    let pred = crate::sql::ops::one_query::DEFERRABLE_TRIGGERS_SQL;
    let settings = check.find("can''t change database- or role-wide settings").unwrap();
    let held = check.find("FROM pg_catalog.pg_cursors c WHERE c.is_holdable").expect("the held-cursor check");
    let deferrable = check.find(pred).expect("the shared predicate");
    assert!(settings < held && held < deferrable && check.matches(pred).count() == 1, "{check}");
    assert!(check.contains("IF d IS NOT NULL THEN RAISE EXCEPTION 'the database has a deferrable constraint trigger or exclusion constraint (%)"), "{check}");
    // Every name in the check is pg_catalog's: no bare md5(, ||, = or ::text.
    let bare = check.split_once('\n').expect("the pin, then the check").1.replace("pg_catalog.", "");
    for name in ["md5(", "string_agg(", "array_to_string(", "chr(", "current_database("] {
        assert_eq!(check.matches(name).count(), check.matches(&format!("pg_catalog.{name}")).count(), "{name} unqualified: {check}");
    }
    assert!(!bare.contains(" || ") && !bare.contains(" = ") && !check.contains("::text"), "{check}");
    assert_eq!(parse(&check).unwrap().protobuf.stmts.len(), 2, "the pin and the check: {check}");
}

/// A CI migration's connection reads text one way and is capped: the
/// whole migration (and each statement) at 30 minutes, a lock wait at 2.
#[test]
fn a_ci_migration_connection_pins_reading_and_caps_time_and_locks() {
    use crate::sql::ops::{migrate_options, MIGRATE_LOCK_WAIT, MIGRATE_TIME_CAP};
    assert_eq!((MIGRATE_TIME_CAP.as_secs(), MIGRATE_LOCK_WAIT.as_secs()), (1800, 120));
    let o = migrate_options(MIGRATE_TIME_CAP, MIGRATE_LOCK_WAIT);
    for want in ["-c standard_conforming_strings=on", "-c backslash_quote=safe_encoding", "-c statement_timeout=1800000ms", "-c lock_timeout=120000ms"] {
        assert!(o.contains(want), "{want} in {o}");
    }
}
