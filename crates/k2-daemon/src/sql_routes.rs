//! `/cli/db/*` and `/cli/store/*` route shim.

use std::collections::HashMap;

use crate::cli_response::CliResponse;
use crate::sql::routes;
use k2_core::cli_name;

pub fn dispatch(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    if !(path.starts_with("/cli/db/") || path.starts_with("/cli/store/")) {
        return None;
    }
    crate::sql::init_host();
    let resp = match path {
        "/cli/db/status" => routes::handle_status(params),
        "/cli/db/doctor" => routes::handle_doctor(params),
        "/cli/db/list" => routes::handle_list(params),
        crate::db_read_routes::BROWSE => crate::db_read_routes::handle_browse(params),
        "/cli/db/dsn" => routes::handle_dsn(params),
        "/cli/store/list" => routes::handle_store_list(params),
        "/cli/store/get" => routes::handle_store_get(params),
        "/cli/store/query" => routes::handle_store_query(params),
        "/cli/db/tables" => routes::handle_dump_tables(params),
        "/cli/db/rows" => routes::handle_dump_rows(params),
        "/cli/db/server/enable"
        | "/cli/db/server/disable"
        | "/cli/db/server/uninstall"
        | "/cli/db/server/default-major"
        | "/cli/db/create"
        | "/cli/db/migrate"
        | "/cli/db/dump"
        | "/cli/db/restore"
        | crate::sql::import_supabase::ROUTE
        | "/cli/db/drop"
        | "/cli/db/grant"
        | crate::db_read_routes::REQUEST_READ
        | "/cli/db/revoke"
        | "/cli/db/bind"
        | "/cli/db/rows/update"
        | "/cli/db/rows/delete"
        | "/cli/db/query"
        | "/cli/store/create"
        | "/cli/store/put"
        | "/cli/store/rm"
        | "/cli/store/drop" => CliResponse::method_not_allowed(),
        _ => CliResponse::not_found(),
    };
    Some(resp)
}

pub fn dispatch_post(path: &str, body: &[u8]) -> CliResponse {
    crate::sql::init_host();
    match path {
        "/cli/db/server/enable" => routes::handle_server_enable(body),
        "/cli/db/server/disable" => routes::handle_server_disable(body),
        "/cli/db/server/uninstall" => routes::handle_server_uninstall(body),
        "/cli/db/server/default-major" => routes::handle_server_default_major(body),
        "/cli/db/doctor" => routes::handle_doctor_run(body),
        "/cli/db/create" => routes::handle_create(body),
        "/cli/db/migrate" => routes::handle_migrate(body),
        "/cli/db/dump" => routes::handle_dump(body),
        "/cli/db/restore" => routes::handle_restore(body),
        // prd-app-supabase-compat-v1 S2: a Supabase dump, mapped.
        crate::sql::import_supabase::ROUTE => crate::sql::import_supabase::handle(body),
        "/cli/db/drop" => routes::handle_drop(body),
        "/cli/db/grant" => routes::handle_grant(body),
        crate::db_read_routes::REQUEST_READ => crate::db_read_routes::handle_request_read_tcp(body),
        "/cli/db/revoke" => routes::handle_revoke(body),
        "/cli/db/bind" => routes::handle_bind(body),
        "/cli/store/create" => routes::handle_store_create(body),
        "/cli/store/put" => routes::handle_store_put(body),
        "/cli/store/rm" => routes::handle_store_rm(body),
        "/cli/store/drop" => routes::handle_store_drop(body),
        "/cli/db/rows" => routes::handle_dump_insert(body),
        "/cli/db/rows/update" => routes::handle_dump_update(body),
        "/cli/db/rows/delete" => routes::handle_dump_delete(body),
        _ => CliResponse::not_found(),
    }
}

/// The TCP door's call: [`dispatch_post`] as the request's caller, its agent
/// passport (`principal`) and whether its person is an Owner or Admin
/// (`may_manage`: the owner token, or an Owner or Admin login).
pub fn dispatch_post_as(
    path: &str,
    body: &[u8],
    principal: Option<crate::session_token::HookPrincipal>,
    may_manage: bool,
) -> CliResponse {
    crate::caller_workspace::with_request_principal(principal, || {
        crate::caller_workspace::with_request_person(may_manage, || dispatch_post(path, body))
    })
}

pub fn is_owner_level_mutation(path: &str) -> bool {
    path.starts_with("/cli/db/server/") || path == "/cli/db/doctor" || path == "/cli/db/bind"
}

pub fn is_sql_owner_surface(path: &str) -> bool {
    is_owner_level_mutation(path)
}

pub fn test_db_forbidden_response() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": {
                "code": "forbidden",
                "hint": concat!(cli_name!(), " db --test is owner or owning-workspace cell only — Connect members and grants cannot mint or fetch a migrator DSN"),
            },
        })
        .to_string(),
    }
}

pub fn body_requests_test(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("test").cloned())
        .map(|t| match t {
            serde_json::Value::Bool(b) => b,
            serde_json::Value::Number(n) => n.as_u64() == Some(1),
            serde_json::Value::String(s) => s == "1" || s.eq_ignore_ascii_case("true"),
            _ => false,
        })
        .unwrap_or(false)
}

pub fn query_requests_test_or_migrator(params: &std::collections::HashMap<String, String>) -> bool {
    let test = params.get("test").is_some_and(|s| {
        let t = s.trim();
        t == "1" || t.eq_ignore_ascii_case("true")
    });
    let actor = params.get("actor").is_some_and(|s| !s.trim().is_empty());
    test || actor
}

/// The dispatcher's checks on a signed-in `/cli/db/*` POST body: a `--test`
/// create or drop (the owner token or the workspace's own agent), then
/// [`db_access_refusal`]. `None`: go on.
pub fn post_refusal(
    path: &str,
    body: &[u8],
    query: &str,
    owner_token: &str,
    agent: bool,
) -> Option<CliResponse> {
    if (path == "/cli/db/create" || path == "/cli/db/drop")
        && body_requests_test(body)
        && !crate::routes::http::token_is_owner(query, owner_token)
        && !agent
    {
        return Some(test_db_forbidden_response());
    }
    db_access_refusal(path, body, query, owner_token, agent)
}

/// `/cli/db/create` with `access` read or write sets a workspace agent's
/// database access: an Owner or Admin only (the owner token, or an Owner or
/// Admin login). An agent passport is held by `db_agent_access` in the
/// handler instead. `None`: go on.
pub fn db_access_refusal(
    path: &str,
    body: &[u8],
    query: &str,
    owner_token: &str,
    agent: bool,
) -> Option<CliResponse> {
    if path != "/cli/db/create" || agent || !crate::sql::routes::create_raises_access(body) {
        return None;
    }
    if crate::routes::http::token_is_owner_or_admin(query, owner_token) {
        return None;
    }
    Some(db_access_role_response())
}

pub fn db_access_role_response() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": {
                "code": "role_required",
                "hint": k2_core::workspace::settings::DB_ACCESS_ROLE_HINT,
            },
        })
        .to_string(),
    }
}

pub fn owner_only_response() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": {
                "code": "owner_only",
                "hint": concat!("requires owner/admin — ask your human (", cli_name!(), " db enable/disable/uninstall/doctor/bind are owner surfaces)"),
            },
        })
        .to_string(),
    }
}

#[cfg(test)]
#[path = "sql_routes_door_tests.rs"]
mod door_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_only_response_has_stable_code_and_403() {
        let r = owner_only_response();
        assert_eq!(r.status, "403 Forbidden");
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["error"]["code"], "owner_only");
    }

    const OWNER: &str = "owner-token-db-access";

    fn login(name: &str, role: k2_core::connect_users::Role) -> String {
        k2_core::connect_users::add_user(name, "password123").unwrap_or_else(|e| panic!("add {name}: {e}"));
        k2_core::connect_users::set_role(name, role).unwrap_or_else(|e| panic!("role {name}: {e}"));
        format!("token={}", k2_core::connect_users::create_session(name))
    }

    fn workspace(name: &str) -> (String, String) {
        let dir = std::env::temp_dir().join(format!("k2-db-access-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("workspace dir");
        let path = dir.to_string_lossy().into_owned();
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, name, path])
            .expect("insert project");
        (id, path)
    }

    fn seed_running_sidecar() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap_or_else(|e| panic!("clear {t}: {e}"));
        }
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)",
            [],
        )
        .expect("seed sidecar");
    }

    fn databases_of(project_id: &str) -> i64 {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT COUNT(*) FROM sql_databases WHERE project_id = ?1",
            rusqlite::params![project_id],
            |r| r.get(0),
        )
        .expect("count databases")
    }

    type Fake = crate::sql::sysops::FakeSystemOps;
    type Principal = crate::session_token::HookPrincipal;

    fn fake() -> &'static Fake {
        Box::leak(Box::new(Fake::baked()))
    }

    /// The dispatcher's `/cli/db/*` POST steps after sign-in: the body
    /// checks, then the handler as this caller (`query`'s login, or an
    /// agent passport).
    fn post_as(path: &str, query: &str, agent: Option<Principal>, fake: &'static Fake, body: serde_json::Value) -> CliResponse {
        let body = body.to_string();
        let manages = crate::routes::http::token_is_owner_or_admin(query, OWNER);
        post_refusal(path, body.as_bytes(), query, OWNER, agent.is_some()).unwrap_or_else(|| {
            crate::sql::routes::with_fake_ops(fake, || dispatch_post_as(path, body.as_bytes(), agent, manages))
        })
    }

    fn create_as(query: &str, body: serde_json::Value) -> CliResponse {
        post_as("/cli/db/create", query, None, fake(), body)
    }

    /// A database workspace A owns (made by K2 itself) and a workspace B.
    fn db_and_grantee(fake: &'static Fake, tag: &str) -> (String, String, String) {
        let (id_a, _) = workspace(&format!("{tag}-a"));
        let (id_b, _) = workspace(&format!("{tag}-b"));
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let made = crate::sql::ops::create_database(fake, &secrets, &id_a, 1, None, None).expect("create");
        (id_a, made["name"].as_str().expect("name").to_string(), id_b)
    }

    /// `level` and `can_manage` of each grant workspace `project_id` holds.
    fn grants_of(project_id: &str) -> Vec<(String, i64)> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare("SELECT level, can_manage FROM sql_grants WHERE project_id = ?1").expect("prepare");
        let rows = st.query_map(rusqlite::params![project_id], |r| Ok((r.get(0)?, r.get(1)?))).expect("query");
        rows.map(|r| r.expect("row")).collect()
    }

    fn assert_role_required(r: &CliResponse, what: &str) {
        let v = json_of(r);
        assert_eq!((r.status, &v["error"]["code"]), ("403 Forbidden", &serde_json::json!("role_required")), "{what}: {v}");
        assert_eq!(v["error"]["hint"], "Only an Owner or Admin can change database access", "{what}: {v}");
    }

    #[test]
    fn a_member_cannot_grant_database_access() {
        let _home = crate::test_support::TempHome::new();
        let _g = crate::sql::sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let fake = fake();
        let member = login("gwen", k2_core::connect_users::Role::Member);
        let (_, db, id_b) = db_and_grantee(fake, "grant-m");
        for (level, manage) in [("read", false), ("write", false), ("read", true), ("write", true)] {
            let body = serde_json::json!({ "project": id_b, "db": db, "level": level, "manage": manage });
            let r = post_as("/cli/db/grant", &member, None, fake, body);
            assert_role_required(&r, &format!("{level} manage={manage}"));
            assert!(grants_of(&id_b).is_empty(), "{level} manage={manage}: nothing is granted");
        }
        // The check is in the grant itself, for every caller of it.
        let secrets = crate::sql::secrets::FileSecretStore::default();
        let e = crate::caller_workspace::with_request_person(false, || {
            crate::sql::ops::grant_access(fake, &secrets, None, &db, &id_b, "write", true, &[]).expect_err("a Member's grant")
        });
        assert_eq!((e.status(), e.code()), ("403 Forbidden", "role_required"), "{}", e.hint());
        assert!(grants_of(&id_b).is_empty(), "nothing is granted");
    }

    #[test]
    fn a_member_cannot_revoke_database_access() {
        let _home = crate::test_support::TempHome::new();
        let _g = crate::sql::sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let fake = fake();
        let member = login("rhea", k2_core::connect_users::Role::Member);
        let (_, db, id_b) = db_and_grantee(fake, "revoke-m");
        let secrets = crate::sql::secrets::FileSecretStore::default();
        crate::sql::ops::grant_access(fake, &secrets, None, &db, &id_b, "read", false, &[]).expect("K2's own grant");
        let r = post_as("/cli/db/revoke", &member, None, fake, serde_json::json!({ "project": id_b, "db": db }));
        assert_role_required(&r, "revoke");
        assert_eq!(grants_of(&id_b), vec![("read".to_string(), 0)], "the grant stays");
        let e = crate::caller_workspace::with_request_person(false, || {
            crate::sql::ops::revoke_access(fake, None, &db, &id_b).expect_err("a Member's revoke")
        });
        assert_eq!((e.status(), e.code()), ("403 Forbidden", "role_required"), "{}", e.hint());
        assert_eq!(grants_of(&id_b), vec![("read".to_string(), 0)], "the grant stays");
    }

    #[test]
    fn an_owner_or_admin_grants_and_revokes_database_access() {
        let _home = crate::test_support::TempHome::new();
        let _g = crate::sql::sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let fake = fake();
        let callers = [
            ("owner-token", format!("token={OWNER}")),
            ("owner-login", login("orla", k2_core::connect_users::Role::Owner)),
            ("admin-login", login("abe", k2_core::connect_users::Role::Admin)),
        ];
        for (who, query) in callers {
            let (_, db, id_b) = db_and_grantee(fake, &format!("gr-{who}"));
            let body = serde_json::json!({ "project": id_b, "db": db, "level": "write", "manage": true });
            let r = post_as("/cli/db/grant", &query, None, fake, body);
            assert_eq!(r.status, "200 OK", "{who} grant: {}", r.body);
            assert_eq!(grants_of(&id_b), vec![("write".to_string(), 1)], "{who}");
            let r = post_as("/cli/db/revoke", &query, None, fake, serde_json::json!({ "project": id_b, "db": db }));
            assert_eq!(r.status, "200 OK", "{who} revoke: {}", r.body);
            assert!(grants_of(&id_b).is_empty(), "{who}: revoked");
        }
    }

    /// An agent passport is held by ownership or a `can_manage` grant, as
    /// before; the person standing on the request plays no part.
    #[test]
    fn an_agent_grants_by_ownership_or_manage_as_before() {
        let _home = crate::test_support::TempHome::new();
        let _g = crate::sql::sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let fake = fake();
        let (id_a, db, id_b) = db_and_grantee(fake, "agent");
        let (id_c, _) = workspace("agent-c");
        let agent = |ws: &str| Some(Principal { workspace_uuid: ws.to_string(), agent_address: "a".into() });
        let grant = |to: &str| serde_json::json!({ "project": to, "db": db, "level": "read" });
        let r = post_as("/cli/db/grant", "token=passport", agent(&id_c), fake, grant(&id_b));
        assert_eq!((r.status, json_of(&r)["error"]["code"].as_str()), ("403 Forbidden", Some("forbidden")), "{}", r.body);
        assert!(grants_of(&id_b).is_empty(), "another workspace's agent grants nothing");
        let r = post_as("/cli/db/grant", "token=passport", agent(&id_a), fake, grant(&id_b));
        assert_eq!(r.status, "200 OK", "the owning workspace's agent: {}", r.body);
        assert_eq!(grants_of(&id_b), vec![("read".to_string(), 0)]);
        let r = post_as("/cli/db/revoke", "token=passport", agent(&id_a), fake, serde_json::json!({ "project": id_b, "db": db }));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert!(grants_of(&id_b).is_empty());
    }

    fn json_of(r: &CliResponse) -> serde_json::Value {
        serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json {e}: {}", r.body))
    }

    #[test]
    fn a_member_cannot_set_database_access_on_create() {
        let _home = crate::test_support::TempHome::new();
        let _g = crate::sql::sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let member = login("mia", k2_core::connect_users::Role::Member);
        for access in ["read", "write"] {
            let (id, path) = workspace(&format!("member-{access}"));
            let r = create_as(&member, serde_json::json!({ "project": path, "access": access }));
            assert_eq!(r.status, "403 Forbidden", "{access}: {}", r.body);
            let v = json_of(&r);
            assert_eq!(v["error"]["code"], "role_required", "{v}");
            assert_eq!(v["error"]["hint"], "Only an Owner or Admin can change database access", "{v}");
            assert_eq!(k2_core::workspace::settings::db_agent_access_for_path(&path), "off", "{access}");
            assert_eq!(databases_of(&id), 0, "{access}: nothing is created");
            // The other spelling the handler reads.
            let r = create_as(&member, serde_json::json!({ "project": path, "dbAccess": access }));
            assert_eq!(json_of(&r)["error"]["code"], "role_required", "{}", r.body);
            assert_eq!(databases_of(&id), 0, "{access}: nothing is created");
        }
        // A request with no credential the access check knows is refused too.
        let r = create_as("token=not-a-login", serde_json::json!({ "access": "write" }));
        assert_eq!(json_of(&r)["error"]["code"], "role_required", "{}", r.body);
    }

    #[test]
    fn an_owner_or_admin_sets_database_access_on_create() {
        let _home = crate::test_support::TempHome::new();
        let _g = crate::sql::sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let callers = [
            ("owner-token", format!("token={OWNER}")),
            ("owner-login", login("olive", k2_core::connect_users::Role::Owner)),
            ("admin-login", login("ada", k2_core::connect_users::Role::Admin)),
        ];
        for (who, query) in callers {
            let (id, path) = workspace(who);
            let r = create_as(&query, serde_json::json!({ "project": path, "access": "write" }));
            assert_eq!(r.status, "200 OK", "{who}: {}", r.body);
            assert_eq!(k2_core::workspace::settings::db_agent_access_for_path(&path), "write", "{who}");
            assert_eq!(databases_of(&id), 1, "{who}");
        }
    }

    #[test]
    fn a_member_creates_a_database_without_changing_access() {
        let _home = crate::test_support::TempHome::new();
        let _g = crate::sql::sql_server_test_lock();
        k2_core::db::init_for_tests();
        seed_running_sidecar();
        let member = login("max", k2_core::connect_users::Role::Member);
        for (label, body) in [
            ("none", serde_json::json!({})),
            ("off", serde_json::json!({ "access": "off" })),
            ("empty", serde_json::json!({ "access": "" })),
        ] {
            let (id, path) = workspace(&format!("plain-{label}"));
            let mut body = body;
            body["project"] = serde_json::json!(path);
            let r = create_as(&member, body);
            assert_eq!(r.status, "200 OK", "{label}: {}", r.body);
            assert_eq!(k2_core::workspace::settings::db_agent_access_for_path(&path), "off", "{label}");
            assert_eq!(databases_of(&id), 1, "{label}");
        }
    }

    #[test]
    fn the_access_check_is_for_db_create_from_people_only() {
        let body = serde_json::json!({ "access": "write" }).to_string();
        // An agent passport is held by db_agent_access in the handler.
        assert!(db_access_refusal("/cli/db/create", body.as_bytes(), "token=x", OWNER, true).is_none());
        // Other routes are not this check's.
        assert!(db_access_refusal("/cli/db/drop", body.as_bytes(), "token=x", OWNER, false).is_none());
        // A body the handler can't read is refused there (400), not here.
        assert!(db_access_refusal("/cli/db/create", b"{not json", "token=x", OWNER, false).is_none());
    }

    #[test]
    fn get_create_405() {
        let r = dispatch("/cli/db/create", &HashMap::new()).unwrap();
        assert_eq!(r.status, "405 Method Not Allowed");
    }

    #[test]
    fn get_grant_405() {
        let r = dispatch("/cli/db/grant", &HashMap::new()).unwrap();
        assert_eq!(r.status, "405 Method Not Allowed");
    }

    #[test]
    fn get_bind_405() {
        let r = dispatch("/cli/db/bind", &HashMap::new()).unwrap();
        assert_eq!(r.status, "405 Method Not Allowed");
    }

    #[test]
    fn get_import_supabase_405() {
        let r = dispatch(crate::sql::import_supabase::ROUTE, &HashMap::new()).unwrap();
        assert_eq!(r.status, "405 Method Not Allowed");
    }

    #[test]
    fn get_restore_405() {
        let r = dispatch("/cli/db/restore", &HashMap::new()).unwrap();
        assert_eq!(r.status, "405 Method Not Allowed");
    }

    #[test]
    fn get_dump_update_delete_405() {
        let r = dispatch("/cli/db/rows/update", &HashMap::new()).unwrap();
        assert_eq!(r.status, "405 Method Not Allowed");
        let r = dispatch("/cli/db/rows/delete", &HashMap::new()).unwrap();
        assert_eq!(r.status, "405 Method Not Allowed");
        let r = dispatch("/cli/db/query", &HashMap::new()).unwrap();
        assert_eq!(r.status, "405 Method Not Allowed");
        assert!(r.body.contains("POST required"), "{}", r.body);
    }
}
