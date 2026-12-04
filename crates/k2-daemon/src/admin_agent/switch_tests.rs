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

/// T-L1a: in this build, turning the server switch on with a valid owner
/// check is 409 `admin_agents_not_available` ("Not available on this
/// server yet."), the check is never asked and nothing is written. Bite:
/// make a `prereqs` stub return true and this goes red.
#[test]
fn turn_on_is_refused_in_this_build_even_with_a_valid_owner_check() {
    let _e = env();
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
    assert_eq!(presence::fake::last_prompt(), None, "no check was asked for them");
}

/// T-C9: the owner turns it on with the check; off is never throttled
/// (an exhausted throttle and a prompt in flight block on, never off).
/// Bite: throttle the off direction and this goes red.
#[test]
fn off_is_never_throttled_and_on_is() {
    let _e = env();
    let _on = core::prereqs::forced::set(true);
    let _c = Check::offers(true);
    check::reset_for_tests();
    let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
    assert_eq!((s, &v["on"]), (200, &json!(true)), "{v}");
    let p = presence::fake::last_prompt().expect("the check was shown");
    assert!(p.contains("turn on") && p.ends_with(presence::ADMIN_PROMPT_END), "{p}");
    check::exhaust_for_tests();
    let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "off" }));
    assert_eq!((s, &v["on"]), (200, &json!(false)), "off with every slot taken: {v}");
    assert!(!stored_server());
    let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
    assert_eq!(s, 429, "on is throttled: {v}");
    assert!(!stored_server());
    check::reset_for_tests();
}

/// A declined check writes nothing.
#[test]
fn a_declined_check_writes_nothing() {
    let _e = env();
    let _on = core::prereqs::forced::set(true);
    let _c = Check::offers(false);
    check::reset_for_tests();
    let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
    assert_eq!(v["confirm"]["action"], presence::ADMIN_AGENTS);
    assert!(!stored_server());
}

/// T-C9 / C-9.3: a phone paired without its own check is refused; an
/// Owner login has no inline prompt (its own password, by token).
#[test]
fn an_unchecked_phone_is_refused_and_an_owner_login_needs_its_own_check() {
    let _e = env();
    let _on = core::prereqs::forced::set(true);
    let _c = Check::offers(true);
    let owner = login("own", R::Owner);
    let (s, v) = call_phone(routes::BETA, owner.clone(), true, json!({ "mode": "off" }), true);
    assert_eq!((s, code(&v)), (403, "device_session_needs_own_pairing"), "{v}");
    let (s, v) = call(routes::BETA, owner, true, json!({ "mode": "on" }));
    assert_eq!((s, code(&v)), (403, presence::CODE), "a login proves itself with its password: {v}");
    assert!(!stored_server());
}

/// T-C9 / C-9.1: a token is bound to the direction and the target: an
/// `off` token never turns anything on, one agent's token never another's.
/// Bite: accept an off token for on and this goes red.
#[test]
fn a_token_is_bound_to_its_direction_and_target() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let _c = Check::offers(true);
    check::reset_for_tests();
    let (_d, v) = test_vault();
    let mint = |action: &str, binding: &str| presence::finish(&v, &owner_vc(), action, Some(binding), presence::LOCAL_AUTH, None, None, "test").expect("minted");
    let off = mint(presence::ADMIN_AGENTS, check::BETA_OFF);
    let err = presence::admin_agent_change_on(Some(v.as_ref()), &owner_vc(), presence::ADMIN_AGENTS, check::BETA_ON, Some(&off), "test").expect_err("off token for on");
    assert_eq!(err.code, presence::CODE);
    let off = mint(presence::ADMIN_AGENTS, check::BETA_OFF);
    presence::admin_agent_change_on(Some(v.as_ref()), &owner_vc(), presence::ADMIN_AGENTS, check::BETA_OFF, Some(&off), "test").expect("its own direction");
    let (a, _) = seed(&e, "aa");
    let (b, _) = seed(&e, "bb");
    let off_a = mint(presence::ADMIN_AGENT, &check::agent_binding(&a, false, &[]));
    for binding in [check::agent_binding(&a, true, &[]), check::agent_binding(&b, false, &[])] {
        let err = presence::admin_agent_change_on(Some(v.as_ref()), &owner_vc(), presence::ADMIN_AGENT, &binding, Some(&off_a), "test").expect_err("bound");
        assert_eq!(err.code, presence::CODE, "{binding}");
    }
    let err = presence::binding(presence::ADMIN_AGENT, Some(&format!("{}:on", uuid::Uuid::new_v4()))).expect_err("no such workspace");
    assert_eq!(err.code, "bad_secret_id");
    check::reset_for_tests();
}

/// T-C9 / C-9.2: the `terminal` method is never offered or taken, even on
/// a server with no other check.
#[test]
fn the_terminal_method_is_never_an_admin_agent_check() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    presence::fake::set(Some(presence::fake::Fake { method: None, approve: true }));
    let tty = crate::vault::actor::VaultCaller { actor: k2_vault::Actor::Owner, channel: crate::vault::actor::Channel::Tty, session_id: None };
    let (a, _) = seed(&e, "tt");
    for (action, sid) in [(presence::ADMIN_AGENTS, check::BETA_ON.to_string()), (presence::ADMIN_AGENT, check::agent_binding(&a, true, &[]))] {
        assert!(presence::methods_for(&tty, action, Some(&sid)).is_empty(), "{action}");
        let (_d, v) = test_vault();
        let err = presence::finish(&v, &tty, action, Some(&sid), presence::TERMINAL, None, None, "test").expect_err("terminal");
        assert_eq!(err.status, 409, "{action}: {err:?}");
    }
    presence::fake::set(None);
}

/// C-9.4: the prompt names the workspace and the direction and ends so.
#[test]
fn the_prompt_names_the_agent_and_the_direction() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let (a, path) = seed(&e, "kessel");
    let handle = std::path::Path::new(&path).file_name().expect("name").to_string_lossy().to_string();
    let on = presence::prompt(presence::ADMIN_AGENT, Some(&check::agent_binding(&a, true, &[])));
    let off = presence::prompt(presence::ADMIN_AGENT, Some(&check::agent_binding(&a, false, &[])));
    assert!(on.contains(&handle) && on.contains("make") && on.ends_with(presence::ADMIN_PROMPT_END), "{on}");
    assert!(off.contains(&handle) && off.contains("turn off") && off.ends_with(presence::ADMIN_PROMPT_END), "{off}");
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
