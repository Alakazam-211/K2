//! The ordinary verbs for a K5 Admin Agent (T-C5, the read part of T-C7)
//! and its fence-off rule (C-3.1).

#![allow(unused_imports)]

use std::collections::HashMap;

use k2_core::admin_agent::{self as core, codes};
use k2_core::connect_users::{self as cu, Role as R};
use serde_json::{json, Value};

use super::fixture_tests::*;
use super::routes::{self, Request};
use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};
use crate::vault_routes::presence;

/// T-C3 (Linux): on a box that can fence, the switch refuses an unfenced
/// agent; turning a person-owned fence off turns the admin switch off.
/// Mac (no fence): allowed, with no warning in the answer.
#[test]
fn the_fence_rule_where_the_box_can_fence() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let _c = Check::offers(true);
    check::reset_for_tests();
    server(true);
    let (a, _) = seed(&e, "fen");
    {
        let _f = fence_box::set(true);
        let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "on" }));
        assert_eq!((s, code(&v)), (409, codes::NEEDS_FENCE), "{v}");
    }
    let _f = fence_box::set(false);
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "on" }));
    assert_eq!(s, 200, "{v}");
    let text = v.to_string().to_lowercase();
    assert!(!text.contains("warn") && !text.contains("fence"), "no warning on a box that can't fence: {v}");
    // C-3.1: the owner turns its fence off (it was never on here; set it).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET isolation_mode = 'fence' WHERE id = ?1", [&a]).expect("fence");
    }
    let body = json!({ "toggle": "fence", "workspace": a, "value": false }).to_string();
    let r = crate::sidecar_routes::handle("/cli/agent-access/set", Caller::Owner, body.as_bytes(), &HashMap::new(), "test");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(!stored_flag(&a), "its fence off turned its admin switch off");
    check::reset_for_tests();
}

// ── T-C5 / T-C7 (reads): the ordinary verbs ─────────────────────────

fn path_of(ws: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT path FROM projects WHERE id = ?1", [ws], |r| r.get::<_, String>(0)).expect("path")
}

/// Two admin agents (A, B), a managed agent (C) and a Member's hire (M).
fn cast(e: &Env) -> [String; 4] {
    let (a, _) = seed(e, "adm");
    let (b, _) = seed(e, "bdm");
    let (c, _) = seed(e, "man");
    let (m, _) = seed(e, "mem");
    login("memb", R::Member);
    hire("user:memb", &m);
    hire(&format!("agent:{a}"), &c);
    server(true);
    flag(&a, true);
    flag(&b, true);
    [a, b, c, m]
}

fn refusal_code(r: Option<CliResponse>) -> Option<String> {
    r.map(|r| serde_json::from_str::<Value>(&r.body).expect("json")["error"]["code"].as_str().expect("code").to_string())
}

/// T-C5: the ordinary verbs refuse an admin target while the actor is an
/// admin agent; a managed target and a non-admin actor are unchanged.
/// Bite: drop `touches_admin_agent` from the connection check and this goes red.
#[test]
fn the_ordinary_verbs_never_reach_an_admin_agent() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let [a, b, c, m] = cast(&e);
    use super::ordinary as o;
    let target = Some(codes::TARGET_IS_ADMIN.to_string());
    assert_eq!(refusal_code(o::connection_refusal(&a, &b, "add")), target);
    assert_eq!(refusal_code(o::connection_refusal(&a, &b, "remove")), target);
    assert_eq!(refusal_code(o::connection_refusal(&a, &a, "add")), target, "itself");
    assert_eq!(refusal_code(o::connection_refusal(&a, &c, "add")), None, "a managed agent");
    assert_eq!(refusal_code(o::connection_refusal(&c, &b, "add")), None, "not an admin actor");
    assert_eq!(refusal_code(o::member_refusal(&a, &b)), target);
    assert_eq!(refusal_code(o::member_refusal(&a, &c)), None);
    assert!(o::withholds(&a, &b));
    assert!(!o::withholds(&a, &c));
    assert!(!o::withholds(&a, &m), "a Member's agent is managed");
    assert_eq!(crate::chat_refresh::manages(&a, &b), None, "no hirer right over an admin agent");
    hire(&format!("agent:{a}"), &b);
    assert_eq!(crate::chat_refresh::manages(&a, &b), None, "even when it hired it");
    assert!(crate::chat_refresh::manages(&a, &c).is_some(), "its own hire");
    assert_eq!(refusal_code(o::terminal_read_refusal(&a, std::slice::from_ref(&c))), Some(codes::NO_TERMINAL_READ.to_string()));
    assert_eq!(refusal_code(o::terminal_read_refusal(&a, std::slice::from_ref(&a))), None, "its own screen");
    assert_eq!(refusal_code(o::terminal_read_refusal(&c, std::slice::from_ref(&a))), None, "not an admin actor");
    assert_eq!(refusal_code(o::org_manage_refusal()), Some(codes::ORG_MANAGE_PERSON_ONLY.to_string()));
    let (with_b, with_c) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let one = k2_core::org_chart::store::create_org(&conn, "Ops", "ops", "test", 1).expect("org");
        k2_core::org_chart::store::add_member(&conn, &one.id, &b, "test", 1).expect("member b");
        let two = k2_core::org_chart::store::create_org(&conn, "Desk", "desk", "test", 1).expect("org");
        k2_core::org_chart::store::add_member(&conn, &two.id, &c, "test", 1).expect("member c");
        (one.id, two.id)
    };
    assert_eq!(refusal_code(o::bulletin_refusal(&a, &with_b)), target, "an org with another admin agent");
    assert_eq!(refusal_code(o::bulletin_refusal(&a, &with_c)), None, "an org of managed agents");
    // Through the real routes.
    let mut p = HashMap::new();
    p.insert(crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string());
    p.insert("project_id".to_string(), a.clone());
    p.insert("project".to_string(), path_of(&a));
    p.insert("action".to_string(), "add".to_string());
    p.insert("target".to_string(), b.clone());
    let r = crate::misc_routes::dispatch("/cli/connections", &p).expect("answered");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(r.body.contains(codes::TARGET_IS_ADMIN), "{}", r.body);
    let mut q = HashMap::new();
    q.insert(crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string());
    q.insert("project_id".to_string(), a.clone());
    q.insert("workspace".to_string(), c.clone());
    let r = crate::terminal_routes::handle_read(&q);
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(r.body.contains(codes::NO_TERMINAL_READ), "{}", r.body);
    // The server switch off: every check is gone.
    server(false);
    assert_eq!(refusal_code(o::connection_refusal(&a, &b, "add")), None);
    assert_eq!(refusal_code(o::terminal_read_refusal(&a, std::slice::from_ref(&c))), None);
    assert_eq!(refusal_code(o::org_manage_refusal()), None);
}

/// T-C7 (reads, C-7.8): managing a Member's agent never reads its work:
/// connecting to it and reading its inbox are refused, a managed agent's
/// are not. Bite: drop the Member check and this goes red.
#[test]
fn a_members_agent_is_never_read() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let [a, _b, c, m] = cast(&e);
    use super::ordinary as o;
    let no_read = Some(codes::NO_READ.to_string());
    assert_eq!(refusal_code(o::connection_refusal(&a, &m, "add")), no_read);
    assert_eq!(refusal_code(o::connection_refusal(&a, &m, "remove")), None, "removing is a tightening");
    assert_eq!(refusal_code(o::inbox_read_refusal(&a, &m)), no_read);
    assert_eq!(refusal_code(o::inbox_read_refusal(&a, &c)), None);
    assert_eq!(refusal_code(o::terminal_read_refusal(&a, std::slice::from_ref(&m))), Some(codes::NO_TERMINAL_READ.to_string()));
    // Promoted to Admin: no longer a Member's agent.
    cu::set_role("memb", R::Admin).expect("role");
    assert_eq!(refusal_code(o::connection_refusal(&a, &m, "add")), None);
}
