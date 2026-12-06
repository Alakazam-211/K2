//! `usage.antigravity-*`: an agent asks the owner to turn on "Read
//! Antigravity token history" or turn off "Show Antigravity limits"; the
//! owner allows it once, through the set route's own entry, and exactly
//! that key changes.

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Direction, Floor, Grant, Proof, Undo, WallCoverage};
use serde_json::{json, Value};

use super::super::held::tests::{answer_as, ask, ask_ok, below_floor, card_of, login, seed, view};
use super::*;

fn settings_json() -> Value {
    serde_json::to_value(k2_core::app_settings::load()).expect("settings serialize")
}

fn only_moved(before: &Value, after: &Value, key: &str) {
    let strip = |v: &Value| {
        let mut m = v.as_object().expect("settings object").clone();
        m.remove(key);
        m
    };
    assert_eq!(strip(before), strip(after), "the card changes {key} and nothing else");
}

#[test]
fn the_specs_are_the_owners_with_asked_only_twins() {
    for (id, dir) in [(TOKENS_ON, Direction::Loosen), (TOKENS_OFF, Direction::Tighten), (LIMITS_OFF, Direction::Tighten), (LIMITS_ON, Direction::Loosen)] {
        let r = super::super::find(id).unwrap_or_else(|| panic!("{id} is registered"));
        k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant, r.spec.direction), (Floor::Owner, Proof::Click, Grant::Standing, dir), "{id}");
        assert_eq!(r.spec.settings.page, "token-usage", "{id}");
    }
    assert_eq!(ANTIGRAVITY_TOKENS.undo, Undo::Twin { action: TOKENS_OFF });
    assert_eq!(ANTIGRAVITY_LIMITS_OFF.undo, Undo::Twin { action: LIMITS_ON });
    for twin in [&ANTIGRAVITY_TOKENS_OFF, &ANTIGRAVITY_LIMITS_ON] {
        assert_eq!((twin.coverage, twin.walls.len()), (WallCoverage::None, 0), "{} is asked only", twin.id);
    }
    // The other door: the settings route refuses Admins and Members both keys.
    let _home = crate::test_support::TempHome::new();
    for actor in [crate::settings_routes::SettingsActor::Admin, crate::settings_routes::SettingsActor::Member] {
        for body in [&br#"{"usageAntigravityTokens":true}"#[..], br#"{"usageAntigravityLimits":false}"#] {
            let r = crate::settings_routes::handle_settings_update_as(body, actor, "x");
            assert!(r.status.starts_with("403"), "{actor:?}: {} {}", r.status, r.body);
        }
    }
    let s = k2_core::app_settings::load();
    assert_eq!(
        (s.usage_antigravity_tokens, s.usage_antigravity_limits),
        (false, k2_core::app_settings::default_antigravity_limits()),
        "defaults untouched"
    );
}

#[test]
fn an_agents_set_is_refused_owner_only_and_that_refusal_is_its_card() {
    let agent = crate::compute_routes::Who::Agent { project_id: "p".into(), session_id: "s".into() };
    let r = crate::usage_routes::handle(SET_ROUTE, &agent, true, br#"{"tokens":true}"#, &Default::default());
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["code"], json!("owner_only"));
    let admin = crate::compute_routes::Who::Login { username: "a".into(), role: Role::Admin };
    let r = crate::usage_routes::handle(SET_ROUTE, &admin, true, br#"{"limits":false}"#, &Default::default());
    assert_eq!(r.status, "403 Forbidden", "an Admin login: {}", r.body);
}

#[test]
fn the_owner_allows_token_history_and_exactly_that_key_turns_on() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    assert!(!k2_core::app_settings::load().usage_antigravity_tokens, "off by default");
    let ws = seed("agyt");
    let admin = login("agyta", Role::Admin);
    let asked = ask_ok(&ws, TOKENS_ON, json!({}));
    let card = card_of(&asked);
    let vw = view(&ws, &card);
    assert_eq!(vw["setting"], "Read Antigravity token history", "{vw}");
    let before = settings_json();
    below_floor(answer_as(&admin, &ws, &card, json!({ "answer": "Allow" })), "owner");
    assert_eq!(settings_json(), before, "nothing changed below the floor");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    let after = settings_json();
    assert_eq!(after["usageAntigravityTokens"], json!(true), "{after}");
    only_moved(&before, &after, "usageAntigravityTokens");
    let (s, again) = ask(&ws, TOKENS_ON, json!({}));
    assert_eq!((s.as_str(), &again["status"]), ("200 OK", &json!("already_done")), "{again}");
}

#[test]
fn the_owner_allows_turning_limits_off_and_the_twin_turns_them_back_on() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    // On by default (off on macOS for now: the owner turns it on first).
    if !k2_core::app_settings::load().usage_antigravity_limits {
        let r = crate::settings_routes::handle_settings_update_as(br#"{"usageAntigravityLimits":true}"#, crate::settings_routes::SettingsActor::Owner, "owner-token");
        assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    }
    let ws = seed("agyl");
    let (s, v) = ask(&ws, LIMITS_ON, json!({}));
    assert_eq!((s.as_str(), &v["status"]), ("200 OK", &json!("already_done")), "already on: {v}");
    let before = settings_json();
    let card = card_of(&ask_ok(&ws, LIMITS_OFF, json!({})));
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    let after = settings_json();
    assert_eq!(after["usageAntigravityLimits"], json!(false), "{after}");
    only_moved(&before, &after, "usageAntigravityLimits");
    let card = card_of(&ask_ok(&ws, LIMITS_ON, json!({})));
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert!(k2_core::app_settings::load().usage_antigravity_limits);
}
