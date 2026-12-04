//! Shared fixtures of the K5 Admin Agent tests: a scoped database and
//! temp home, workspaces, logins, the switches, the routes and a faked
//! owner check.

use k2_core::admin_agent as core;
use k2_core::connect_users::{self as cu, Role as R};
use serde_json::Value;

use super::routes::{self, Request};
use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};
use crate::vault_routes::presence;

// ── fixtures ────────────────────────────────────────────────────────

pub(super) struct Env {
    pub _db: k2_core::db::TestDbGuard,
    pub home: crate::test_support::TempHome,
}

pub(super) fn env() -> Env {
    let db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    Env { _db: db, home }
}

/// A workspace with a real folder; its id and path.
pub(super) fn seed(e: &Env, tag: &str) -> (String, String) {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let dir = e.home.path().join(&handle);
    std::fs::create_dir_all(&dir).expect("workspace dir");
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, dir.to_string_lossy()])
        .expect("seed project");
    (id, dir.to_string_lossy().to_string())
}

pub(super) fn hire(hirer: &str, ws: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let inst = format!("inst-{}", uuid::Uuid::new_v4().simple());
    conn.execute("INSERT INTO agent_instances (id, request_hash, actor, status) VALUES (?1, 'h', ?2, 'active')", rusqlite::params![inst, hirer])
        .expect("instance");
    conn.execute(
        "INSERT INTO agent_instance_members (instance_id, workspace_id, role, handle, path) VALUES (?1, ?2, 'agent', ?2, '/x')",
        rusqlite::params![inst, ws],
    )
    .expect("member");
}

pub(super) fn server(on: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    core::set_server(&conn, on, "test", 1).expect("server switch");
}

pub(super) fn flag(ws: &str, on: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    core::set_agent(&conn, ws, on, "test", 1, &[]).expect("agent switch");
}

pub(super) fn stored_server() -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    core::stored_server_on(&conn).expect("read")
}

pub(super) fn stored_flag(ws: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    core::agent_flag(&conn, ws).expect("read")
}

pub(super) fn login(name: &str, role: R) -> Caller {
    cu::add_user(name, "a long password 1").expect("login");
    cu::set_role(name, role).expect("role");
    Caller::Login { username: name.to_string() }
}

pub(super) fn agent(ws: &str) -> Caller {
    Caller::Agent(AgentCaller { project_id: ws.to_string(), map_key: Some(ws.to_string()), args: Vec::new(), sandboxed: false })
}

pub(super) fn call(path: &str, caller: Caller, is_post: bool, body: Value) -> (u16, Value) {
    call_phone(path, caller, is_post, body, false)
}

pub(super) fn call_phone(path: &str, caller: Caller, is_post: bool, body: Value, unchecked_phone: bool) -> (u16, Value) {
    let b = if body.is_null() { Vec::new() } else { body.to_string().into_bytes() };
    let r = routes::handle(path, Request { caller, is_post, body: &b, query: "", ingress: Ingress::Loopback, unchecked_phone });
    let code: u16 = r.status[..3].parse().expect("status");
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("json body for {path}: {}", r.body));
    (code, v)
}

pub(super) fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().expect("an error code")
}

/// This computer's own check, faked: offered and answered `approve`.
pub(super) struct Check;

impl Check {
    pub(super) fn offers(approve: bool) -> Self {
        presence::fake::set(Some(presence::fake::Fake { method: Some(presence::LOCAL_AUTH), approve }));
        Check
    }
}

impl Drop for Check {
    fn drop(&mut self) {
        presence::fake::set(None);
    }
}


pub(super) fn test_vault() -> (k2_vault::fsutil::TestDir, std::sync::Arc<k2_vault::LocalVault>) {
    let dir = k2_vault::fsutil::TestDir::new("admin-agent");
    let ks: std::sync::Arc<dyn k2_vault::KeyStore> = std::sync::Arc::new(k2_vault::keystore::fake::FakeKeyStore::new());
    let v = k2_vault::LocalVault::open(dir.path().join("vault"), ks, k2_vault::OpenOptions { kdf: k2_vault::confirm::KdfCost::Floor }).expect("open");
    (dir, std::sync::Arc::new(v))
}

pub(super) fn owner_vc() -> crate::vault::actor::VaultCaller {
    crate::vault::actor::VaultCaller { actor: k2_vault::Actor::Owner, channel: crate::vault::actor::Channel::Plain, session_id: None }
}

/// Turn workspace `ws`'s folder fence on or off in the database (the
/// admin-agent rules read `projects.isolation_mode`).
pub(super) fn set_fence(ws: &str, on: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![if on { "fence" } else { "off" }, ws]).expect("fence");
}
