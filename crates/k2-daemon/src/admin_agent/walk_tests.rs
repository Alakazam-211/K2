//! T-L3: with the feature off (this build: the rules the switch needs
//! aren't present), every new route refuses before doing anything, for
//! both methods and every caller kind: no row in a new table, no audit
//! line, no card answer or ledger row, no owner check asked, and no
//! admin-agent caller made. The confirm routes answer the admin-agent steps
//! exactly as an unknown action, as before. Bite: let any route past
//! `admin_agent::gate` while off (for example skip it on `/list`) and this
//! goes red.

use k2_core::admin_agent::{self as core, codes};
use k2_core::connect_users::{self as cu, Role as R};
use serde_json::{json, Value};

use super::routes::{self, Request};
use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};
use crate::vault_routes::presence;

fn count(table: &str) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap_or_else(|e| panic!("count {table}: {e}"))
}

/// Everything the walk must leave as it found it.
fn snapshot() -> (Vec<(&'static str, i64)>, Vec<u8>) {
    let tables = ["admin_agent_server", "admin_agents", "admin_agent_reserved_names", "admin_agent_actions", "admin_agent_policy", "admin_agent_onboarding", "card_answers", "agent_instances", "hire_events"];
    let rows = tables.iter().map(|t| (*t, count(t))).collect();
    let audit = std::fs::read(k2_core::auth_audit::path()).unwrap_or_default();
    (rows, audit)
}

#[test]
fn every_new_route_refuses_before_anything_with_the_feature_off() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _off = core::prereqs::forced::set(false);
    presence::fake::set(Some(presence::fake::Fake { method: Some(presence::LOCAL_AUTH), approve: true }));
    let ws = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, 'kes', ?2, 'kes')", rusqlite::params![ws, home.path().join("kes").to_string_lossy()])
            .expect("seed");
    }
    for (u, r) in [("own", R::Owner), ("adm", R::Admin), ("mem", R::Member)] {
        cu::add_user(u, "a long password 1").expect("login");
        cu::set_role(u, r).expect("role");
    }
    let callers = vec![
        Caller::Owner,
        Caller::Login { username: "own".into() },
        Caller::Login { username: "adm".into() },
        Caller::Login { username: "mem".into() },
        Caller::Shell { project_id: ws.clone() },
        Caller::Agent(AgentCaller { project_id: ws.clone(), map_key: Some(ws.clone()), args: Vec::new(), sandboxed: false }),
        Caller::Agent(AgentCaller { project_id: ws.clone(), map_key: None, args: Vec::new(), sandboxed: false }),
        Caller::WrongCredential,
        Caller::Invalid,
    ];
    let bodies: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"not json".to_vec(),
        json!({ "mode": "on" }).to_string().into_bytes(),
        json!({ "mode": "off" }).to_string().into_bytes(),
        json!({ "mode": "status" }).to_string().into_bytes(),
        json!({ "mode": "on", "confirmToken": "tok" }).to_string().into_bytes(),
        json!({ "workspace": ws, "mode": "on" }).to_string().into_bytes(),
        json!({ "workspace": ws, "mode": "off" }).to_string().into_bytes(),
        json!({ "workspace": ws, "mode": "on", "direct": ["access:compute"], "allowCode": "x" }).to_string().into_bytes(),
    ];
    let before = snapshot();
    let made = constructed();
    let mut walked = 0;
    for path in &routes::routes() {
        for is_post in [true, false] {
            for caller in &callers {
                for body in &bodies {
                    for unchecked_phone in [false, true] {
                        for ingress in [Ingress::Loopback, Ingress::Lan, Ingress::TUNNEL_UPSTREAM] {
                            let r = routes::handle(path, Request { caller: caller.clone(), is_post, body, query: "", ingress, unchecked_phone });
                            let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("{path}: {}", r.body));
                            let method_wrong = !routes::method_ok(path, is_post);
                            if method_wrong {
                                assert_eq!(r.status, "405 Method Not Allowed", "{path} {is_post} {caller:?}: {v}");
                            } else {
                                assert_eq!((r.status, v["error"]["code"].as_str()), ("409 Conflict", Some(codes::NOT_AVAILABLE)), "{path} {is_post} {caller:?}: {v}");
                                assert_eq!(v["error"]["hint"], core::NOT_AVAILABLE_HINT);
                            }
                            walked += 1;
                        }
                    }
                }
            }
        }
    }
    // The admin agent's own identity check: refused first, for every caller.
    for caller in &callers {
        for ingress in [Ingress::Loopback, Ingress::TUNNEL_DAEMON_TLS] {
            assert_eq!(identify(caller, ingress).expect_err("off").code, Some(codes::NOT_AVAILABLE), "{caller:?}");
        }
    }
    for action in [presence::ADMIN_AGENT, presence::ADMIN_AGENTS] {
        let owner = crate::vault::actor::VaultCaller { actor: k2_vault::Actor::Owner, channel: crate::vault::actor::Channel::Plain, session_id: None };
        assert_eq!(presence::start(&owner, action, Some("beta-on")).expect_err("off").code, codes::NOT_AVAILABLE);
        assert_eq!(presence::admin_agent_change(&owner, action, "beta-on", None, "test").expect_err("off").code, codes::NOT_AVAILABLE);
    }
    assert!(walked > 1000, "walked {walked}");
    assert_eq!(constructed(), made, "no admin-agent caller made");
    assert_eq!(made, 0, "none on this thread at all");
    assert_eq!(presence::fake::last_prompt(), None, "no owner check was asked");
    let after = snapshot();
    assert_eq!(after.0, before.0, "no row written");
    assert_eq!(after.1, before.1, "auth-audit.jsonl unchanged");
    let feats = crate::boot_status::features();
    assert!(!feats.contains(&crate::boot_status::ADMIN_AGENTS_FEATURE) && !feats.contains(&crate::boot_status::ADMIN_AGENT_CARDS_FEATURE), "no boot key");
    assert!(!feats.contains(&crate::boot_status::ADMIN_AGENT_SETUP_FEATURE), "no setup line either");
    // The confirm routes: the admin-agent steps are today's unknown action.
    let dir = k2_vault::fsutil::TestDir::new("aa-walk");
    let ks: std::sync::Arc<dyn k2_vault::KeyStore> = std::sync::Arc::new(k2_vault::keystore::fake::FakeKeyStore::new());
    let v = std::sync::Arc::new(k2_vault::LocalVault::open(dir.path().join("vault"), ks, k2_vault::OpenOptions { kdf: k2_vault::confirm::KdfCost::Floor }).expect("open"));
    use crate::vault::actor::{Channel, VaultCaller};
    let vcs = [
        VaultCaller { actor: k2_vault::Actor::Owner, channel: Channel::Plain, session_id: None },
        VaultCaller { actor: k2_vault::Actor::Owner, channel: Channel::Tty, session_id: None },
        VaultCaller { actor: k2_vault::Actor::Login { username: "own".into(), role: k2_vault::Role::Owner }, channel: Channel::Login, session_id: None },
    ];
    for path in [crate::vault_routes::CONFIRM_START, crate::vault_routes::CONFIRM_FINISH] {
        for (action, sid) in [(presence::ADMIN_AGENTS, "beta-on".to_string()), (presence::ADMIN_AGENTS, "beta-off".to_string()), (presence::ADMIN_AGENT, format!("{ws}:on"))] {
            for c in &vcs {
                let body = json!({ "action": action, "secretId": sid, "method": presence::LOCAL_AUTH }).to_string();
                let r = crate::vault_routes::handle_on(&v, path, Ok(c.clone()), body.as_bytes(), &std::collections::HashMap::new(), "test", None);
                let out: Value = serde_json::from_str(&r.body).expect("json");
                assert_eq!((r.status, out["error"]["code"].as_str()), ("400 Bad Request", Some("bad_action")), "{path} {action}: {out}");
            }
        }
    }
    for action in [presence::ADMIN_AGENT, presence::ADMIN_AGENTS] {
        let owner = &vcs[0];
        assert_eq!(presence::finish(&v, owner, action, Some("beta-on"), presence::LOCAL_AUTH, None, None, "test").expect_err("off").code, codes::NOT_AVAILABLE);
        assert_eq!(presence::take(&v, owner, action, Some("beta-on"), Some("tok")).expect_err("off").code, codes::NOT_AVAILABLE);
    }
    assert_eq!(snapshot().0, before.0, "still no row written");
    assert_eq!(presence::fake::last_prompt(), None, "still no owner check asked");
    presence::fake::set(None);
}

/// L-1 / L-3: even with rows put straight into the new tables (no route
/// can write them in this build), nothing reads them as on: no ordinary
/// verb changes, no boot key, no admin agent.
#[test]
fn stored_rows_change_nothing_while_the_rules_are_missing() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _off = core::prereqs::forced::set(false);
    let (a, b) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for id in [&a, &b] {
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![id, format!("/tmp/aa-{id}")]).expect("seed");
        }
        core::set_server(&conn, true, "test", 1).expect("server");
        core::set_agent(&conn, &a, true, "test", 1, &[]).expect("a");
        core::set_agent(&conn, &b, true, "test", 1, &[]).expect("b");
    }
    assert!(!core::server_on());
    assert!(!core::actor_is_admin(&a));
    assert!(!core::any_admin_agent());
    use super::ordinary as o;
    assert!(o::connection_refusal(&a, &b, "add").is_none());
    assert!(o::member_refusal(&a, &b).is_none());
    assert!(!o::withholds(&a, &b));
    assert!(o::terminal_read_refusal(&a, std::slice::from_ref(&b)).is_none());
    assert!(o::inbox_read_refusal(&a, &b).is_none());
    assert!(o::org_manage_refusal().is_none());
    assert!(o::bulletin_refusal(&a, "org-x").is_none());
    assert!(!crate::boot_status::features().contains(&crate::boot_status::ADMIN_AGENTS_FEATURE));
}
