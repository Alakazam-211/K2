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
    // Kessel's setup line is offered with the switch off (it turns it on).
    assert!(crate::boot_status::features().contains(&crate::boot_status::ADMIN_AGENT_SETUP_FEATURE), "the setup key, switch off");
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

/// Rosson 12-05: turning ON asks for the person's own password (the one
/// agent switch that does); OFF never does. Without it nothing turns on;
/// an Owner login has no inline prompt (its own password, by token).
/// Bite: drop the on check and the refusals go green.
#[test]
fn turning_on_asks_for_the_password_and_off_never_does() {
    let _e = env();
    let _on = core::prereqs::forced::set(true);
    check::reset_for_tests();
    let own = login("own", R::Owner);
    {
        let _c = Check::offers(false);
        let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
        assert_eq!((s, code(&v)), (403, "confirm_failed"), "cancelled: {v}");
        assert_eq!(v["confirm"]["action"], presence::ADMIN_AGENTS);
        assert!(!stored_server(), "nothing written");
        let (s, v) = call(routes::BETA, own.clone(), true, json!({ "mode": "on" }));
        assert_eq!((s, code(&v)), (403, presence::CODE), "an Owner login with no password: {v}");
        assert!(!stored_server());
    }
    {
        let _c = Check::offers(true);
        let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
        assert_eq!((s, &v["on"]), (200, &json!(true)), "{v}");
        let p = presence::fake::last_prompt().expect("the check was shown");
        assert!(p.contains("turn on") && p.ends_with(presence::ADMIN_PROMPT_END), "{p}");
    }
    assert!(stored_server());
    // Off: no check offered at all, and it still works.
    presence::fake::set(Some(presence::fake::Fake { method: None, approve: false }));
    let (s, v) = call(routes::BETA, own, true, json!({ "mode": "off" }));
    presence::fake::set(None);
    assert_eq!((s, &v["on"]), (200, &json!(false)), "{v}");
    assert!(!stored_server());
    check::reset_for_tests();
}

/// Rosson 12-05: the Owner's own sign-in password passes (an Owner login,
/// through the shared confirm sheet); a wrong one and the vault password
/// never do; a token is bound to its direction and target.
#[test]
fn the_owners_password_turns_it_on_and_the_vault_password_never_does() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    check::reset_for_tests();
    let (_d, v) = test_vault();
    login("own", R::Owner);
    let me = crate::vault::actor::VaultCaller {
        actor: k2_vault::Actor::Login { username: "own".into(), role: k2_vault::Role::Owner },
        channel: crate::vault::actor::Channel::Login,
        session_id: None,
    };
    let finish = |method: &str, pw: &str, binding: &str| presence::finish(&v, &me, presence::ADMIN_AGENTS, Some(binding), method, None, Some(pw), "test");
    // No token: refused (a login has no inline prompt).
    let err = presence::admin_agent_change_on(Some(v.as_ref()), &me, presence::ADMIN_AGENTS, check::BETA_ON, None, "test").expect_err("no password");
    assert_eq!(err.code, presence::CODE);
    // The vault password is never this check's method.
    let err = finish("vault-password", "a long password 1", check::BETA_ON).expect_err("the vault password");
    assert_eq!(err.code, "bad_method", "{err:?}");
    assert!(!presence::methods(&me, presence::ADMIN_AGENTS).contains(&"vault-password"));
    // A wrong sign-in password.
    let err = finish(presence::CONNECT_PASSWORD, "not my password!", check::BETA_ON).expect_err("wrong");
    assert_eq!(err.code, "confirm_failed", "{err:?}");
    // The Owner's own password: a token for exactly this step.
    let t = finish(presence::CONNECT_PASSWORD, "a long password 1", check::BETA_ON).expect("the owner's password");
    presence::admin_agent_change_on(Some(v.as_ref()), &me, presence::ADMIN_AGENTS, check::BETA_ON, Some(&t), "test").expect("on with the password");
    // Bound: an off token never turns anything on, one agent's never another's.
    let off = finish(presence::CONNECT_PASSWORD, "a long password 1", check::BETA_OFF).expect("off token");
    let err = presence::admin_agent_change_on(Some(v.as_ref()), &me, presence::ADMIN_AGENTS, check::BETA_ON, Some(&off), "test").expect_err("off token for on");
    assert_eq!(err.code, presence::CODE);
    let (a, _) = seed(&e, "aa");
    let (b, _) = seed(&e, "bb");
    let ta = presence::finish(&v, &me, presence::ADMIN_AGENT, Some(&check::agent_binding(&a, true, &[])), presence::CONNECT_PASSWORD, None, Some("a long password 1"), "test").expect("a's token");
    let err = presence::admin_agent_change_on(Some(v.as_ref()), &me, presence::ADMIN_AGENT, &check::agent_binding(&b, true, &[]), Some(&ta), "test").expect_err("another agent");
    assert_eq!(err.code, presence::CODE);
    check::reset_for_tests();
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
