//! The K5 Admin Agent switches: the turn-on refusal of this build (T-L1a,
//! T-L1c), the switches with the rules forced present (T-C9, T-C10) and the
//! silent release notes (T-L6).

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

// ── T-L1: no path turns it on in this build ─────────────────────────

/// T-L1a: a build read as missing what the feature needs answers 409
/// `admin_agents_not_available` ("Not available on this server yet.") and
/// writes nothing. (Rosson 12-05: nothing gates it in 0.47.0; the gate
/// stays for a build that needs one.)
#[test]
fn turn_on_is_refused_while_the_build_reads_as_missing_its_rules() {
    let _e = env();
    let _off = core::prereqs::forced::set(false);
    let _c = Check::offers(true);
    let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
    assert_eq!((s, code(&v)), (409, codes::NOT_AVAILABLE), "{v}");
    assert_eq!(v["error"]["hint"], core::NOT_AVAILABLE_HINT, "{v}");
    assert!(!v.to_string().contains("0.46"), "no release is named: {v}");
    assert_eq!(presence::fake::last_prompt(), None, "the owner check never ran");
    assert!(!stored_server(), "nothing written");
    assert!(!core::server_on());
}

/// T-L1c: no setting, env var or API key turns it on.
#[test]
fn no_setting_env_var_or_api_key_turns_it_on() {
    let _e = env();
    let _off = core::prereqs::forced::set(false);
    let before = k2_core::app_settings::load();
    for on in [true, false] {
        let body = json!({ "adminAgents": on }).to_string();
        let r = crate::settings_routes::handle_settings_update(body.as_bytes(), crate::settings_routes::SettingsActor::Owner);
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert!(r.body.contains("adminAgents"), "{}", r.body);
        let e = k2_core::app_settings::update(json!({ "adminAgents": on })).expect_err("core refuses it too");
        assert!(e.contains("adminAgents"), "{e}");
    }
    assert_eq!(k2_core::app_settings::load(), before, "nothing written");
    let _env = k2_core::test_env::EnvVar::set("K2_ADMIN_AGENTS", "1");
    assert!(!core::server_on(), "the env var is never read");
    assert!(!crate::boot_status::features().contains(&crate::boot_status::ADMIN_AGENTS_FEATURE));
    for path in &routes::routes() {
        for is_post in [true, false] {
            let (s, v) = call(path, Caller::WrongCredential, is_post, json!({ "mode": "on" }));
            assert!(s == 405 || (s == 409 && code(&v) == codes::NOT_AVAILABLE), "{path} {is_post}: {s} {v}");
        }
    }
    assert!(!stored_server());
}

// ── T-C10 / T-C9: the switches, with the rules forced present ───────

/// T-C10: the switch fails closed; the boot key follows it.
#[test]
fn the_boot_key_is_listed_only_while_the_switch_reads_on() {
    let _e = env();
    let _on = core::prereqs::forced::set(true);
    let has = || crate::boot_status::features().contains(&crate::boot_status::ADMIN_AGENTS_FEATURE);
    assert!(!has(), "off by default");
    server(true);
    assert!(has(), "on");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute_batch("PRAGMA ignore_check_constraints = ON; UPDATE admin_agent_server SET enabled = 'yes'; PRAGMA ignore_check_constraints = OFF;").expect("corrupt");
    }
    assert!(!has(), "a corrupt value is off");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute_batch("DROP TABLE admin_agent_server;").expect("unreadable");
    }
    assert!(!has(), "an unreadable switch is off");
}

/// T-C9: the server switch is the owner's, both ways (D-7): an Admin login
/// and any passport get 403 `owner_only`, nothing written.
#[test]
fn only_an_owner_turns_the_server_switch_on_or_off() {
    let _e = env();
    let _on = core::prereqs::forced::set(true);
    let _c = Check::offers(true);
    let admin = login("adm", R::Admin);
    let member = login("mem", R::Member);
    for mode in ["on", "off"] {
        for c in [admin.clone(), member.clone(), agent("ws-x"), Caller::Shell { project_id: "ws-x".into() }, Caller::WrongCredential] {
            let (s, v) = call(routes::BETA, c.clone(), true, json!({ "mode": mode }));
            assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{c:?} {mode}: {v}");
        }
        let (s, _) = call(routes::BETA, Caller::Invalid, true, json!({ "mode": mode }));
        assert_eq!(s, 401);
    }
    assert!(!stored_server(), "nothing written");
}

/// Rosson 12-05: the role, not a presence check. The owner token turns the
/// server switch on and off with no owner check asked; off works always.
#[test]
fn the_owner_role_turns_the_server_switch_on_and_off() {
    let _e = env();
    let _on = core::prereqs::forced::set(true);
    let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
    assert_eq!((s, &v["on"]), (200, &json!(true)), "{v}");
    assert!(stored_server());
    let owner = login("own", R::Owner);
    let (s, v) = call(routes::BETA, owner, true, json!({ "mode": "off" }));
    assert_eq!((s, &v["on"]), (200, &json!(false)), "{v}");
    assert!(!stored_server());
    assert_eq!(presence::fake::last_prompt(), None, "no owner check is asked");
}

/// T-C9 / C-9.6, C-5.4, C-7.5: one agent's switch: the owner's, only on an
/// agent that exists, only while the server switch is on, never on an
/// agent that holds "Manage the org chart", never with an uncleared tick
/// or an unknown key. Off works with the server switch off.
#[test]
fn one_agents_switch_is_the_owners_with_its_rules() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let _c = Check::offers(true);
    let _f = fence_box::set(true);
    check::reset_for_tests();
    let (a, _) = seed(&e, "kes");
    set_fence(&a, true);
    let on = json!({ "workspace": a, "mode": "on" });
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, on.clone());
    assert_eq!((s, code(&v)), (409, codes::OFF), "the server switch first: {v}");
    server(true);
    let (s, v) = call(routes::SWITCH, login("adm2", R::Admin), true, on.clone());
    assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{v}");
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "on", "allowCode": "x" }));
    assert_eq!((s, code(&v)), (400, codes::UNKNOWN_KEY), "{v}");
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "on", "direct": ["access:compute"] }));
    assert_eq!((s, code(&v)), (400, codes::TICK_NOT_CLEARED), "{v}");
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": "no-such-agent", "mode": "on" }));
    assert_eq!(s, 404, "{v}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::org_chart::store::set_agents_can_manage(&conn, &a, true).expect("org");
    }
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, on.clone());
    assert_eq!((s, code(&v)), (409, codes::HOLDS_ORG_MANAGE), "{v}");
    assert!(!stored_flag(&a));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::org_chart::store::set_agents_can_manage(&conn, &a, false).expect("org");
    }
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, on.clone());
    assert_eq!((s, &v["on"]), (200, &json!(true)), "{v}");
    assert!(stored_flag(&a));
    assert!(core::actor_is_admin(&a));
    server(false);
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "off" }));
    assert_eq!((s, &v["on"]), (200, &json!(false)), "off works with the server off: {v}");
    assert!(!stored_flag(&a));
    let (s, _) = call(routes::SWITCH, Caller::Owner, false, Value::Null);
    assert_eq!(s, 405, "a POST only");
    check::reset_for_tests();
}

// ── T-L6: silent release notes ──────────────────────────────────────

/// T-L6: the 0.46.19 What's New names neither the feature nor its agent.
#[test]
fn whats_new_for_0_46_19_says_nothing_about_it() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../WHATS_NEW.md")).expect("WHATS_NEW.md");
    let start = text.find("\n## 0.46.19").expect("a 0.46.19 section");
    let rest = &text[start + 1..];
    let end = rest[3..].find("\n## ").map(|i| i + 3).unwrap_or(rest.len());
    let section = rest[..end].to_lowercase();
    for word in ["admin agent", "admin-agent", "adminagents", "kessel manage", "manage your other agents"] {
        assert!(!section.contains(word), "WHATS_NEW 0.46.19 mentions {word:?}");
    }
}
