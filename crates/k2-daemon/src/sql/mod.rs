//! Thin daemon adapter over the extracted [`k2_sql`] crate.
//!
//! `k2_sql` owns the SQL grammar guard (`pg_query`), cluster/database ops,
//! PITR, Supabase import, `pgmove` engine, `pg_stale`, and `stale_sweep`.
//! This module installs [`DaemonSqlHost`] to connect `k2_sql` back to the
//! daemon's root helper, vault, caller identity, Apps, and `pgmove::k2`
//! adapter, and re-exports every `sql::*` path so daemon callers stay intact.

use std::collections::HashMap;
use std::sync::{Arc, Once};

use k2_daemon_ctx::CliResponse;
use k2_sql::host::{
    CallerWorkspace, HelperDoor, HelperStatus, HookPrincipal, ResolveCallerError, SqlHost,
};
use serde_json::Value;

pub use k2_sql::{
    actor, cluster, compat_ops, identity, named_routes, ops, paths, pitr, query, secrets,
    sql_supported, supervisor, switch, SKIN_RLS_TEMPLATE, SKIN_RLS_TEMPLATE_HINT,
};

pub fn start_health_loop() {
    init_host();
    k2_sql::supervisor::spawn_health_loop();
}

#[cfg(test)]
pub(crate) fn sql_server_test_lock() -> k2_core::test_env::SerialGuard {
    init_host();
    k2_sql::sql_server_test_lock()
}

pub mod import_supabase;

pub mod pgmove {
    pub use k2_sql::pgmove::*;

    pub mod k2;
}

pub mod sysops {
    pub use k2_sql::sysops::*;

    pub fn pgrestore_ok(st: &crate::root_helper::RootHelperState) -> bool {
        k2_sql::sysops::pgrestore_ok(&super::helper_status_from(st))
    }

    pub fn pgarchive_ok(st: &crate::root_helper::RootHelperState) -> bool {
        k2_sql::sysops::pgarchive_ok(&super::helper_status_from(st))
    }

    pub fn pgnamed_ok(st: &crate::root_helper::RootHelperState) -> bool {
        k2_sql::sysops::pgnamed_ok(&super::helper_status_from(st))
    }
}

pub mod routes {
    use std::collections::HashMap;

    use k2_core::skin::SkinPass;
    use k2_daemon_ctx::CliResponse;
    pub use k2_sql::routes::*;

    pub fn current_ops() -> &'static dyn k2_sql::sysops::SystemOps {
        super::init_host();
        k2_sql::routes::current_ops()
    }

    pub fn ops() -> &'static dyn k2_sql::sysops::SystemOps {
        super::init_host();
        k2_sql::routes::ops()
    }

    pub fn rotate_after_vault_adoption() -> Vec<String> {
        super::init_host();
        k2_sql::routes::rotate_after_vault_adoption()
    }

    pub fn rotate_for_handover(name: &str) -> Result<(Vec<String>, String), String> {
        super::init_host();
        k2_sql::routes::rotate_for_handover(name)
    }

    pub fn handle_doctor_run(body: &[u8]) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_doctor_run(body)
    }

    pub fn handle_grant(body: &[u8]) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_grant(body)
    }

    pub fn handle_db_query(body: &[u8], skin: Option<SkinPass>) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_db_query(body, skin)
    }

    pub fn handle_store_list_gated(
        params: &HashMap<String, String>,
        skin: Option<SkinPass>,
    ) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_store_list_gated(params, skin)
    }

    pub fn handle_store_get_gated(
        params: &HashMap<String, String>,
        skin: Option<SkinPass>,
    ) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_store_get_gated(params, skin)
    }

    pub fn handle_store_query_gated(
        params: &HashMap<String, String>,
        skin: Option<SkinPass>,
    ) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_store_query_gated(params, skin)
    }

    pub fn handle_dump_tables_gated(
        params: &HashMap<String, String>,
        skin: Option<SkinPass>,
    ) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_dump_tables_gated(params, skin)
    }

    pub fn handle_dump_rows_gated(
        params: &HashMap<String, String>,
        skin: Option<SkinPass>,
    ) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_dump_rows_gated(params, skin)
    }

    pub fn handle_dump_insert_gated(body: &[u8], skin: Option<SkinPass>) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_dump_insert_gated(body, skin)
    }

    pub fn handle_dump_update_gated(body: &[u8], skin: Option<SkinPass>) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_dump_update_gated(body, skin)
    }

    pub fn handle_dump_delete_gated(body: &[u8], skin: Option<SkinPass>) -> CliResponse {
        super::init_host();
        k2_sql::routes::handle_dump_delete_gated(body, skin)
    }

    pub fn create_for_app_install(
        project_id: &str,
        path: &str,
        major: u32,
        agent: bool,
    ) -> Result<serde_json::Value, (u16, &'static str, String)> {
        super::init_host();
        k2_sql::routes::create_for_app_install(project_id, path, major, agent)
    }

    pub fn create_for_app_connect(
        project_id: &str,
        app_id: &str,
        major: u32,
        cluster: Option<&str>,
        name: Option<&str>,
    ) -> Result<String, (u16, &'static str, String)> {
        super::init_host();
        k2_sql::routes::create_for_app_connect(project_id, app_id, major, cluster, name)
    }

    pub fn provision_app_roles(
        target: &k2_sql::ops::AppDbTarget,
        group: &str,
        login: &str,
        password: &str,
    ) -> Result<(), k2_sql::ops::OpsError> {
        super::init_host();
        k2_sql::routes::provision_app_roles(target, group, login, password)
    }

    pub fn revoke_app_roles(
        db: &str,
        group: &str,
        logins: &[String],
        inherit_from: &str,
        group_too: bool,
        drop: bool,
    ) -> Result<(), k2_sql::ops::OpsError> {
        super::init_host();
        k2_sql::routes::revoke_app_roles(db, group, logins, inherit_from, group_too, drop)
    }

    pub fn migrator_url(workspace: &str, db: &str) -> Result<String, k2_sql::ops::OpsError> {
        super::init_host();
        k2_sql::routes::migrator_url(workspace, db)
    }

    pub fn dsn_ref_for_move(project_id: &str, v: &serde_json::Value, test: bool) -> CliResponse {
        super::init_host();
        k2_sql::routes::dsn_ref_for_move(project_id, v, test)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn with_fake_ops<R>(
        fake: &'static k2_sql::sysops::FakeSystemOps,
        f: impl FnOnce() -> R,
    ) -> R {
        super::init_host();
        k2_sql::routes::with_fake_ops(fake, f)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn with_test_ops<R>(
        ops: &'static dyn k2_sql::sysops::SystemOps,
        f: impl FnOnce() -> R,
    ) -> R {
        super::init_host();
        k2_sql::routes::with_test_ops(ops, f)
    }
}

pub mod versions_access {
    pub use k2_sql::versions_access::*;

    /// Convert `caller_who::Who` into `versions_access::Who`.
    /// `local` = the request reached the loopback listener.
    pub fn from_compute(who: &crate::caller_who::Who, local: bool) -> Who {
        use crate::caller_who::Who as C;
        use k2_core::connect_users::Role;
        match who {
            C::Owner => Who::Owner,
            C::Login { role: Role::Owner, .. } => Who::Owner,
            C::Login { username, role: Role::Admin } => Who::Admin { username: username.clone() },
            C::Login { username, role: Role::Member } => Who::Member { username: username.clone() },
            // prd-voice-chat-only-members-v1: never a Member here.
            C::Login { role: Role::VoiceChat, .. } => Who::Other,
            C::Agent { project_id, session_id } | C::Shell { project_id, session_id } => {
                Who::Agent {
                    project_id: project_id.clone(),
                    session_id: session_id.clone(),
                    local,
                    sandboxed: sandboxed(session_id),
                }
            }
            C::Wrong | C::Invalid => Who::Other,
        }
    }

    /// Is the passport's live session a sandboxed (microVM) agent? A session
    /// we can't find counts as sandboxed (fail closed).
    fn sandboxed(session_id: &str) -> bool {
        crate::v2_session_map::snapshot()
            .into_iter()
            .find(|(_, s)| s.session_id.to_string() == session_id)
            .is_none_or(|(_, s)| matches!(s.sandbox, k2_core::terminal::SandboxSpec::Microvm))
    }
}

// ── DaemonSqlHost implementation ─────────────────────────────────────────

pub(crate) fn helper_status_from(st: &crate::root_helper::RootHelperState) -> HelperStatus {
    let kind_label = match st.kind {
        crate::root_helper::Kind::Root => "root",
        crate::root_helper::Kind::Missing => "missing",
        crate::root_helper::Kind::NotAllowed => "not_allowed",
    };
    HelperStatus {
        usable_root: st.kind == crate::root_helper::Kind::Root,
        kind_label,
        protocol: st.protocol,
        version_json: st.version_json.clone(),
    }
}

fn root_state_from(st: &HelperStatus) -> crate::root_helper::RootHelperState {
    let kind = if st.usable_root {
        crate::root_helper::Kind::Root
    } else if st.kind_label == "not_allowed" {
        crate::root_helper::Kind::NotAllowed
    } else {
        crate::root_helper::Kind::Missing
    };
    crate::root_helper::RootHelperState {
        kind,
        protocol: st.protocol,
        version_json: st.version_json.clone(),
        ..crate::root_helper::RootHelperState::missing()
    }
}

struct DaemonRealDoor;

impl HelperDoor for DaemonRealDoor {
    fn call_argv(&self, argv: &[String], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        crate::root_helper::call_with(&crate::root_helper::RealDoor, argv, stdin)
    }
}

static DAEMON_REAL_DOOR: DaemonRealDoor = DaemonRealDoor;

pub(crate) fn daemon_real_door() -> &'static dyn HelperDoor {
    &DAEMON_REAL_DOOR
}

fn map_principal(p: crate::session_token::HookPrincipal) -> HookPrincipal {
    HookPrincipal {
        workspace_uuid: p.workspace_uuid,
        agent_address: p.agent_address,
    }
}

fn map_ws_result(
    r: Result<crate::caller_workspace::CallerWorkspace, crate::caller_workspace::ResolveCallerError>,
) -> Result<CallerWorkspace, ResolveCallerError> {
    r.map(|ws| CallerWorkspace {
        path: ws.path,
        workspace_uuid: ws.workspace_uuid,
    })
    .map_err(|e| match e {
        crate::caller_workspace::ResolveCallerError::MissingClaim => {
            ResolveCallerError::MissingClaim
        }
        crate::caller_workspace::ResolveCallerError::NotFound(q) => ResolveCallerError::NotFound(q),
        crate::caller_workspace::ResolveCallerError::Unregistered(p) => {
            ResolveCallerError::Unregistered(p)
        }
        crate::caller_workspace::ResolveCallerError::UnresolvablePrincipal => {
            ResolveCallerError::UnresolvablePrincipal
        }
    })
}

struct DaemonSqlHost;

impl SqlHost for DaemonSqlHost {
    fn root_helper_state(&self) -> HelperStatus {
        helper_status_from(&crate::root_helper::state())
    }

    fn root_helper_pg_call(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let argv = crate::root_helper::pg_argv(args)?;
        crate::root_helper::call_text(&argv, stdin)
    }

    fn root_helper_needed(&self, feature: &str, min_protocol: u32, st: &HelperStatus) -> String {
        crate::root_helper::helper_needed(feature, min_protocol, &root_state_from(st))
    }

    fn real_helper_door(&self) -> &'static dyn HelperDoor {
        &DAEMON_REAL_DOOR
    }

    fn vault_get(&self) -> Result<Arc<k2_vault::LocalVault>, (String, String)> {
        crate::vault::get().map_err(|e| (e.code.to_string(), e.hint))
    }

    fn vault_for_file_store(&self) -> Option<Arc<k2_vault::LocalVault>> {
        #[cfg(test)]
        {
            Some(crate::vault::ensure_test_vault())
        }
        #[cfg(not(test))]
        {
            crate::vault::get().ok()
        }
    }

    fn request_principal(&self) -> Option<HookPrincipal> {
        crate::caller_workspace::request_principal().map(map_principal)
    }

    fn principal_from_params(&self, params: &HashMap<String, String>) -> Option<HookPrincipal> {
        crate::caller_workspace::principal_from_params(params).map(map_principal)
    }

    fn person_may_manage(&self) -> bool {
        crate::caller_workspace::person_may_manage()
    }

    fn resolve_caller_workspace_claim(
        &self,
        claim: Option<&str>,
    ) -> Result<CallerWorkspace, ResolveCallerError> {
        map_ws_result(crate::caller_workspace::resolve_caller_workspace_claim(claim))
    }

    fn resolve_caller_workspace_from_params(
        &self,
        params: &HashMap<String, String>,
    ) -> Result<CallerWorkspace, ResolveCallerError> {
        map_ws_result(crate::caller_workspace::resolve_caller_workspace_from_params(params))
    }

    fn workspace_not_found_response(&self, q: &str) -> CliResponse {
        crate::workspace_routes::workspace_not_found_response(q)
    }

    fn brokered_claims(&self, db: &str, principal: &str, pass_id: &str) -> Option<Value> {
        crate::apps::compat::claims::for_brokered(db, principal, pass_id)
    }

    fn on_pg_boot_ready(&self) {
        crate::apps::compat::users_sync::spawn_watcher();
        crate::apps::compat::door::set_third_party_verifier(
            crate::apps::compat::issuers::door_verifier,
        );
    }

    fn spawn_pgmove_boot_recovery(&self) {
        pgmove::k2::spawn_boot_recovery();
    }

    fn after_db_change(&self, v: &mut Value) {
        crate::apps::reach::after_db_change(v);
    }

    fn connections_on_db(&self, db: &str) -> Vec<(String, String)> {
        crate::apps::db_connect::connections_on_db(db)
    }

    fn reconnect_for_switch(
        &self,
        by: &str,
        app: &str,
        as_name: &str,
    ) -> Result<Value, (String, String)> {
        crate::apps::db_connect::reconnect_for_switch(by, app, as_name)
            .map_err(|e| (e.code.to_string(), e.hint))
    }

    fn sew_enabled(&self) -> bool {
        crate::sew::store::load().is_some_and(|r| r.status != "removed")
    }

    fn file_owner_notice(&self, title: &str, body: &str) {
        #[cfg(not(test))]
        if let Err(e) = crate::feedback_routes::file_owner_notice(
            k2_core::db::AUDIT_SENTINEL_IDS[0],
            "Postgres",
            title,
            body,
        ) {
            k2_core::log_debug!("[pg-stale] owner notice '{title}': {e}");
        }
        #[cfg(test)]
        let _ = (title, body);
    }
}

static DAEMON_SQL_HOST: DaemonSqlHost = DaemonSqlHost;
static HOST_INIT: Once = Once::new();

/// Install [`DaemonSqlHost`] into `k2_sql` once. Safe to call repeatedly.
pub fn init_host() {
    HOST_INIT.call_once(|| k2_sql::host::install(&DAEMON_SQL_HOST));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_create_is_405() {
        let r = crate::sql_routes::dispatch("/cli/db/create", &Default::default())
            .expect("claimed");
        assert_eq!(r.status, "405 Method Not Allowed");
    }

    #[test]
    fn get_grant_is_405() {
        let r = crate::sql_routes::dispatch("/cli/db/grant", &Default::default())
            .expect("claimed");
        assert_eq!(r.status, "405 Method Not Allowed");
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

    #[test]
    fn default_major_is_owner_only() {
        use crate::routes::route_policy::{lookup, Floor};
        let row = lookup("/cli/db/server/default-major").expect("policy row");
        assert_eq!(row.post, Some(Floor::Owner));
        assert_eq!(row.get, None);
        assert!(!crate::session_token::is_agent_verb("/cli/db/server/default-major"));
        let get = crate::sql_routes::dispatch("/cli/db/server/default-major", &Default::default())
            .expect("claimed");
        assert_eq!(get.status, "405 Method Not Allowed");
        assert!(
            versions_access::decide(
                &versions_access::Who::Agent {
                    project_id: "p".into(),
                    session_id: "s".into(),
                    local: true,
                    sandboxed: false
                },
                versions_access::VersionsAct::DefaultMajor,
                Some("p"),
                false,
                true,
            )
            .is_err(),
            "the switch does not grant default-major"
        );
    }

    #[test]
    fn from_compute_maps_roles_and_passports() {
        use crate::caller_who::Who as C;
        use k2_core::connect_users::Role;
        use versions_access::{from_compute, Who};
        assert_eq!(from_compute(&C::Owner, true), Who::Owner);
        assert_eq!(
            from_compute(&C::Login { username: "o".into(), role: Role::Owner }, false),
            Who::Owner
        );
        assert_eq!(
            from_compute(&C::Login { username: "a".into(), role: Role::Admin }, true),
            Who::Admin { username: "a".into() }
        );
        assert_eq!(
            from_compute(&C::Login { username: "m".into(), role: Role::Member }, true),
            Who::Member { username: "m".into() }
        );
        let got = from_compute(
            &C::Shell { project_id: "w".into(), session_id: "gone".into() },
            true,
        );
        assert_eq!(
            got,
            Who::Agent {
                project_id: "w".into(),
                session_id: "gone".into(),
                local: true,
                sandboxed: true
            }
        );
        assert_eq!(from_compute(&C::Wrong, true), Who::Other);
        assert_eq!(from_compute(&C::Invalid, true), Who::Other);
    }

    #[test]
    fn named_cluster_door_ports_reads_app_cluster() {
        let _g = sql_server_test_lock();
        k2_core::db::init_for_tests();
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute("DELETE FROM sql_clusters", []);
        let _ = conn.execute("DELETE FROM apps", []);
        let pid = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, 'fb-dp', '/tmp/fb-dp', 'fb-dp')",
            [&pid],
        )
        .unwrap();
        let mut c = cluster::Cluster::layout(17, 5434, "created");
        c.name = "feedback".into();
        c.owner_project = Some(pid.clone());
        cluster::record_in(&conn, &c, false).unwrap();
        let _ = conn.execute("DELETE FROM sql_databases", []);
        conn.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, cluster_major, cluster_name, created_at) \
             VALUES ('db-fb-dp', ?1, 'ws_fb_dp', 'active', 17, 'feedback', 1)",
            [&pid],
        )
        .unwrap();
        k2_core::deploy::store::insert_app(
            &conn,
            &k2_core::deploy::store::NewApp {
                app_id: "feedback",
                service_id: "svc-feedback-named-dp",
                seed_id: None,
                owner_workspace: &pid,
                isolation: "process",
                memory_limit_bytes: None,
                front_port: 0,
                created_by: "owner",
            },
        )
        .unwrap();
        drop(conn);
        assert_eq!(crate::apps::pg_choice::door_ports("feedback"), vec![5434]);
        assert!(crate::apps::pg_choice::door_ports("no-such-app").is_empty());
    }
}
