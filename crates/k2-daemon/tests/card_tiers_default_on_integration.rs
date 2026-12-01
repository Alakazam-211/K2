//! Two kinds of card on by default (0.46.20, prd-permission-card-tiers-v1
//! §3.2, S10), end to end on a real in-process daemon with a temp `$HOME`:
//!
//! 1. **A fresh server** (no settings file): the tiers are on with nothing
//!    written, and `/boot-status` lists the three tier keys.
//! 2. **An existing server** (every server before 0.46.20 has no
//!    `cardTiers` key): the boot pass turns them on once, with one Access
//!    Audit line and one notice to the Owner; a second boot does nothing.
//! 3. **The move-over per agent**: an agent whose one switch was on keeps
//!    its admin cards, one whose switch was off still has none; both may
//!    ask their person (general on for every agent). The owner turns
//!    general off for one agent, then for the server.
//! 4. **An owner's off survives**: `cardTiers` off through Settings sticks
//!    across boots (no keys listed), and an older file whose off the Access
//!    Audit shows a person chose stays off, with no notice.
//!
//! Its own binary: it moves the process-wide switches. One test function,
//! so nothing in here races.

#![recursion_limit = "256"]

#[path = "support/app_fixture.rs"]
mod app_fixture;

use app_fixture::*;
use k2_core::app_settings::CardTiersDefault;
use k2_core::connect_users::Role;
use k2_core::permission::gate;
use k2_daemon::card_tiers;
use serde_json::{json, Value};

fn settings_path(env: &Env) -> std::path::PathBuf {
    env.path().join(".k2").join("settings.json")
}

fn stored(env: &Env) -> Value {
    serde_json::from_str(&std::fs::read_to_string(settings_path(env)).expect("read settings")).expect("settings JSON")
}

fn write_settings(env: &Env, v: Value) {
    std::fs::create_dir_all(env.path().join(".k2")).unwrap();
    std::fs::write(settings_path(env), serde_json::to_string_pretty(&v).unwrap()).unwrap();
}

async fn features(port: u16) -> Vec<String> {
    let r = tokio::task::spawn_blocking(move || req_blocking(port, "GET", "/boot-status", None)).await.unwrap();
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["features"]
        .as_array()
        .unwrap_or_else(|| panic!("no features: {}", r.body))
        .iter()
        .map(|f| f.as_str().expect("feature string").to_string())
        .collect()
}

fn tier_keys(f: &[String]) -> Vec<&str> {
    let keys = [
        k2_core::permission::TIERS_FEATURE_KEY,
        k2_core::permission::GENERAL_FEATURE_KEY,
        k2_core::permission::ANSWERS_FEATURE_KEY,
    ];
    keys.into_iter().filter(|k| f.iter().any(|x| x == k)).collect()
}

fn notices() -> Vec<k2_core::feedback::FeedbackItem> {
    k2_core::feedback::list_for_project(k2_core::db::AUDIT_SENTINEL_IDS[0], &k2_core::feedback::ListFilter::All)
        .expect("tickets")
        .into_iter()
        .filter(|t| t.title == card_tiers::NOTICE_TITLE)
        .collect()
}

fn tier_lines() -> Vec<String> {
    k2_core::auth_audit::read_all()
        .expect("read the access audit")
        .into_iter()
        .filter(|l| l["event"] == card_tiers::AUDIT_SWITCH)
        .map(|l| l["outcome"].as_str().expect("outcome").to_string())
        .collect()
}

fn set_admin_column(ws: &str, on: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let n = conn
        .execute("UPDATE projects SET agents_can_request_permissions = ?1 WHERE id = ?2", rusqlite::params![on as i64, ws])
        .expect("set the 0218 column");
    assert_eq!(n, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn card_tiers_are_on_by_default_and_an_owners_off_sticks() {
    let env = setup(&[]);
    std::env::remove_var(k2_core::permission::ENV_TIERS_FORCE_ON);
    std::env::remove_var(k2_core::permission::ENV_FORCE_ON);
    gate::set_tiers_switch(false);
    let owner_login = {
        k2_core::connect_users::add_user("ctd-owner", "correct-horse-battery-staple-1").expect("add owner");
        k2_core::connect_users::set_role("ctd-owner", Role::Owner).expect("role");
        "ctd-owner".to_string()
    };
    k2_core::connect_users::add_user("ctd-admin", "correct-horse-battery-staple-1").expect("add admin");
    k2_core::connect_users::set_role("ctd-admin", Role::Admin).expect("role");

    // ── 1. a fresh server: on, nothing written, keys listed ────────────
    assert!(!settings_path(&env).exists(), "a fresh server has no settings file");
    let (_, fresh) = card_tiers::boot_sequence();
    assert_eq!(fresh.default_pass, CardTiersDefault::NoFile);
    assert!(fresh.tiers && gate::tiers_on(), "a fresh server has the tiers on");
    assert!(!settings_path(&env).exists(), "the pass writes nothing for a fresh server");
    let d = k2_daemon::test_harness::start(OWNER).await;
    let port = d.port;
    assert_eq!(
        tier_keys(&features(port).await),
        vec![
            k2_core::permission::TIERS_FEATURE_KEY,
            k2_core::permission::GENERAL_FEATURE_KEY,
            k2_core::permission::ANSWERS_FEATURE_KEY
        ]
    );
    assert!(!card_tiers::notify(CardTiersDefault::NoFile), "no notice for a fresh server");
    assert!(notices().is_empty());

    // ── 2. an existing server (no `cardTiers` key): on once, one notice ─
    write_settings(&env, json!({ "defaultAgent": "claude", "permissionCards": true, "permissionCardsDefaultApplied": true }));
    gate::set_tiers_switch(false);
    assert!(tier_keys(&features(port).await).is_empty(), "off before the update");
    let (_, b) = card_tiers::boot_sequence();
    assert_eq!(b.default_pass, CardTiersDefault::TurnedOn);
    assert!(gate::tiers_on(), "the update turned them on");
    assert_eq!(tier_keys(&features(port).await).len(), 3);
    let v = stored(&env);
    assert_eq!((v["cardTiers"].as_bool(), v["cardTiersDefaultApplied"].as_bool()), (Some(true), Some(true)), "{v}");
    assert_eq!((v["defaultAgent"].as_str(), v["permissionCards"].as_bool()), (Some("claude"), Some(true)), "other keys are kept: {v}");
    let lines = tier_lines();
    assert_eq!(lines.last().map(String::as_str), Some(card_tiers::AUDIT_DEFAULT_ON), "{lines:?}");
    assert!(card_tiers::notify(b.default_pass), "the owner is told");
    let n = notices();
    assert_eq!(n.len(), 1, "one notice: {n:?}");
    assert_eq!(n[0].kind, "fyi");
    assert_eq!(n[0].body.as_deref(), Some(card_tiers::NOTICE_BODY));
    assert_eq!(n[0].assignees, vec![owner_login.clone()], "the Owner only");
    let (_, again) = card_tiers::boot_sequence();
    assert_eq!(again.default_pass, CardTiersDefault::AlreadyApplied);
    assert!(!card_tiers::notify(again.default_pass));
    assert_eq!(notices().len(), 1, "never a second notice");
    assert_eq!(tier_lines().len(), lines.len(), "no second audit line");

    // ── 3. the move-over per agent (§3.2) ──────────────────────────────
    gate::set_server_switch(true);
    let was_on = seed_ws(&env, "ctd-was-on");
    let was_off = seed_ws(&env, "ctd-was-off");
    set_admin_column(&was_on.id, true);
    set_admin_column(&was_off.id, false);
    assert!(gate::enabled_for(&was_on.id), "its one switch was on: admin cards stay on");
    assert!(!gate::enabled_for(&was_off.id), "its one switch was off: still no admin cards");
    for ws in [&was_on, &was_off] {
        assert!(gate::general_agent_on(&ws.id), "{}: general starts on (0339 default)", ws.handle);
        assert!(gate::general_ask_allowed(&ws.id), "{}: may ask its person", ws.handle);
    }
    // One agent's general off, through the owner's route.
    let r = post(port, "/cli/agent-access/set", OWNER, json!({ "workspace": was_on.id, "toggle": "general_cards", "value": false })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!gate::general_ask_allowed(&was_on.id), "that agent's general asks refuse");
    assert!(gate::enabled_for(&was_on.id), "its admin cards are untouched");
    assert!(gate::general_ask_allowed(&was_off.id), "the other agent still asks");
    // The server's general off: every agent's general asks refuse.
    let r = post(port, "/cli/settings/update", OWNER, json!({ "generalCards": false })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!gate::general_ask_allowed(&was_off.id));
    assert!(gate::enabled_for(&was_on.id), "admin cards still untouched");
    assert_eq!(tier_keys(&features(port).await), vec![k2_core::permission::TIERS_FEATURE_KEY, k2_core::permission::ANSWERS_FEATURE_KEY]);
    let r = post(port, "/cli/settings/update", OWNER, json!({ "generalCards": true })).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // ── 4. the owner turns the tiers off: they stay off ────────────────
    let r = post(port, "/cli/settings/update", OWNER, json!({ "cardTiers": false })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!gate::tiers_on());
    for _ in 0..2 {
        let (_, b) = card_tiers::boot_sequence();
        assert_eq!(b.default_pass, CardTiersDefault::AlreadyApplied);
        assert!(!gate::tiers_on(), "an owner's off is never turned back on");
        assert!(tier_keys(&features(port).await).is_empty());
    }
    // A file without the mark whose off a person chose (the Access Audit's
    // last cardTiers line is "cardTiers off"): it stays off.
    assert_eq!(tier_lines().last().map(String::as_str), Some("cardTiers off"));
    let mut v = stored(&env);
    v.as_object_mut().unwrap().remove("cardTiersDefaultApplied");
    write_settings(&env, v);
    let (_, kept) = card_tiers::boot_sequence();
    assert_eq!(kept.default_pass, CardTiersDefault::KeptOffByOwner);
    assert!(!gate::tiers_on());
    assert!(!card_tiers::notify(kept.default_pass));
    assert_eq!(notices().len(), 1, "no notice when it stays off");
    assert_eq!(stored(&env)["cardTiersDefaultApplied"], true);
}
