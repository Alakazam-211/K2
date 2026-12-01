//! Cross-brand sign-in (0.46.20): the advertisement, the switch (Owner
//! only, desktop confirm, audited, off ends other brands' sessions) and the
//! login gate.

use super::*;
use crate::boot_status::{body_for, View};
use crate::settings_routes::{handle_settings_reset, handle_settings_update, SettingsActor};
use crate::test_support::with_temp_home;
use k2_core::connect_users;

/// Another brand's id, never this build's (xy, the stand-in brand, unless
/// this build is xy).
fn another_brand() -> &'static str {
    if k2_core::brand::BRAND_ID == "xy" {
        "partnerbrand"
    } else {
        "xy"
    }
}

fn seed_tunnel(label: &str) {
    k2_core::tunnel::config::save(&k2_core::tunnel::config::TunnelConfig {
        token: "tok".to_string(),
        subdomain: label.to_string(),
        server_addr: "relay.example".to_string(),
        ..Default::default()
    })
    .expect("seed tunnel.json");
}

fn session_actor(username: &str, role: connect_users::Role) -> SettingsActor {
    connect_users::add_user(username, "password1").expect("add");
    connect_users::set_role(username, role).expect("role");
    let tok = connect_users::create_session(username);
    SettingsActor::from_query(&format!("token={tok}"), "ownertok")
}

fn audit_lines() -> Vec<serde_json::Value> {
    k2_core::auth_audit::tail(200).expect("audit tail").into_iter().filter(|e| e["event"] == AUDIT_SWITCH).collect()
}

/// `check_write` let the write through (`CliResponse` has no `Debug`).
fn ok(r: Result<(), crate::cli_response::CliResponse>, why: &str) {
    if let Err(e) = r {
        panic!("{why}: {} {}", e.status, e.body);
    }
}

/// A fresh vault confirm for turning the switch on, minted for `stamp`
/// (`owner`, `connect:<login>`), as `/cli/vault/confirm/finish` would.
fn confirm_for(stamp: &str) -> String {
    crate::apps::egress_routes::test_seams::vault_handle().confirm.mint(CONFIRM_ACTION, None, stamp, "local-auth")
}

fn turn_on() {
    let body = format!(r#"{{"{SETTING_KEY}":true,"{CONFIRM_KEY}":"{}"}}"#, confirm_for("owner"));
    let r = handle_settings_update(body.as_bytes(), SettingsActor::Owner);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(k2_core::app_settings::load().cross_brand_clients);
}

fn login_body(user: &str, password: &str, app: Option<&str>) -> Vec<u8> {
    let mut v = serde_json::json!({ "username": user, "password": password });
    if let Some(a) = app {
        v["app"] = serde_json::Value::String(a.to_string());
    }
    v.to_string().into_bytes()
}

fn token_of(r: &crate::connect_users_routes::LoginReply) -> String {
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    let v: serde_json::Value = serde_json::from_str(&r.response.body).expect("login json");
    v["token"].as_str().expect("token").to_string()
}

#[test]
fn the_edge_is_label_dot_app_dot_zone_and_nothing_else() {
    assert_eq!(edge_for_host("hometown.partner.example").as_deref(), Some("hometown.app.partner.example"));
    assert_eq!(edge_for_host("  Acme-1.Box.Partner.Example. ").as_deref(), Some("acme-1.app.box.partner.example"));
    for bad in [
        "", "acme", "acme.", "app.partner.example", "www.partner.example", "-a.partner.example",
        "a-.partner.example", "a_b.partner.example", "a.partner", "a.partner..example",
        "a.partner.example:443", "a.partner.example/x", "ä.partner.example",
    ] {
        assert_eq!(edge_for_host(bad), None, "{bad:?} must give no edge");
    }
    // A host under this brand's own box zone: its edge zone is the brand's.
    let own = format!("acme.{}", k2_core::hosts::PRIMARY_ZONE);
    if k2_core::hosts::APP_ZONE == format!("app.{}", k2_core::hosts::PRIMARY_ZONE) {
        assert_eq!(edge_for_host(&own), Some(format!("acme.{}", k2_core::hosts::APP_ZONE)));
    } else {
        assert_eq!(edge_for_host(&own), None, "a brand whose edge zone isn't app.<box zone> advertises nothing");
    }
}

#[test]
fn the_advert_is_only_there_while_the_switch_is_on() {
    assert_eq!(advert_for(false, Some("hometown.partner.example")), None);
    assert_eq!(advert_for(true, None), None, "no public host: nothing to advertise");
    assert_eq!(advert_for(true, Some("bad")), None);
    let a = advert_for(true, Some("hometown.partner.example")).expect("on");
    assert_eq!(a.edge, "hometown.app.partner.example");
    assert_eq!(a.brand, k2_core::brand::BRAND_ID);
    assert_eq!(a.product_name, k2_core::brand::PRODUCT_NAME);
    let v = serde_json::to_value(&a).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 3, "{v}");
    assert!(v.get("productName").is_some(), "{v}");
}

#[test]
fn other_app_is_another_brand_never_ours_on_ours_nor_the_servers_own() {
    assert_eq!(other_app_for(None, "k5", true), None, "an older client");
    assert_eq!(other_app_for(Some("  "), "k5", true), None);
    assert_eq!(other_app_for(Some("k5"), "k5", true), None, "the server's own app");
    assert_eq!(other_app_for(Some("K2"), "k5", true), None, "ours on ours");
    assert_eq!(other_app_for(Some("k5-preview"), "k2", true), None);
    assert_eq!(other_app_for(Some("xy"), "k5", true).as_deref(), Some("xy"));
    assert_eq!(other_app_for(Some("k5"), "xy", false).as_deref(), Some("k5"), "ours on a partner's server is another brand");
    assert_eq!(other_app_for(Some("xy"), "xy", false), None);
    assert_eq!(other_app_for(Some("x y"), "k5", true).as_deref(), Some("unknown"));
    assert_eq!(other_app_for(Some(&"a".repeat(33)), "k5", true).as_deref(), Some("unknown"));
}

#[test]
fn the_login_gate_only_looks_at_edge_logins() {
    let other = another_brand();
    assert_eq!(login_gate(Some(other), false, false), LoginGate::Own, "LAN and loopback stay as today");
    assert_eq!(login_gate(Some(other), true, false), LoginGate::Refused);
    assert_eq!(login_gate(Some(other), true, true), LoginGate::Other(other.to_string()));
    assert_eq!(login_gate(None, true, false), LoginGate::Own, "an older client through the edge");
    assert_eq!(login_gate(Some(k2_core::brand::BRAND_ID), true, false), LoginGate::Own);
}

#[test]
fn turning_it_on_needs_a_fresh_vault_confirm_and_the_confirm_is_never_kept() {
    let refused = |r: Result<(), crate::cli_response::CliResponse>, why: &str| {
        let r = r.expect_err(why);
        assert_eq!(r.status, "400 Bad Request", "{why}: {}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["error"]["code"], CONFIRM_REQUIRED, "{why}: {}", r.body);
        assert_eq!(v["error"]["action"], CONFIRM_ACTION, "{why}: names the vault step to start: {}", r.body);
        // The CLIs read these words as a refusal (exit 3); this answer is exit 2.
        let low = r.body.to_ascii_lowercase();
        for w in ["owner", "admin", "forbidden", "not allowed", "refused", "passport"] {
            assert!(!low.contains(w), "{why}: {w:?} in {}", r.body);
        }
    };
    // The owner token alone (and so an agent that holds it) never turns it on.
    refused(check_write(&mut serde_json::json!({ SETTING_KEY: true }), false, "owner-token"), "no confirm");
    // The old boolean is no confirm.
    refused(check_write(&mut serde_json::json!({ SETTING_KEY: true, "crossBrandClientsConfirmed": true }), false, "owner-token"), "a boolean");
    refused(check_write(&mut serde_json::json!({ SETTING_KEY: true, CONFIRM_KEY: true }), false, "owner-token"), "not a token");
    refused(check_write(&mut serde_json::json!({ SETTING_KEY: true, CONFIRM_KEY: "k2vc_made-up" }), false, "owner-token"), "a made-up token");
    // A confirm for another step, or minted for someone else, doesn't count.
    let other_step = crate::apps::egress_routes::test_seams::vault_handle().confirm.mint(crate::apps::access::PURGE_CONFIRM, None, "owner", "local-auth");
    refused(check_write(&mut serde_json::json!({ SETTING_KEY: true, CONFIRM_KEY: other_step }), false, "owner-token"), "another step's confirm");
    let anas = confirm_for("connect:ana");
    refused(check_write(&mut serde_json::json!({ SETTING_KEY: true, CONFIRM_KEY: anas }), false, "owner-token"), "ana's confirm, the owner token's write");
    let owners = confirm_for("owner");
    refused(check_write(&mut serde_json::json!({ SETTING_KEY: true, CONFIRM_KEY: owners }), false, "agent:w-1"), "an agent's write");
    // A fresh confirm for this writer: on, once; the token is taken out.
    let tok = confirm_for("owner");
    let mut p = serde_json::json!({ SETTING_KEY: true, CONFIRM_KEY: tok.clone() });
    ok(check_write(&mut p, false, "owner-token"), "confirmed");
    assert_eq!(p, serde_json::json!({ SETTING_KEY: true }), "the confirm key is taken out");
    refused(check_write(&mut serde_json::json!({ SETTING_KEY: true, CONFIRM_KEY: tok }), false, "owner-token"), "a confirm works once");
    let rossons = confirm_for("connect:rosson");
    ok(check_write(&mut serde_json::json!({ SETTING_KEY: true, CONFIRM_KEY: rossons }), false, "user:rosson"), "an Owner login's own confirm");
    // Already on, and off, need nothing.
    ok(check_write(&mut serde_json::json!({ SETTING_KEY: true }), true, "owner-token"), "already on: nothing to confirm");
    ok(check_write(&mut serde_json::json!({ SETTING_KEY: false }), true, "owner-token"), "off needs no confirm");
    let mut p = serde_json::json!({ SETTING_KEY: "yes", CONFIRM_KEY: confirm_for("owner") });
    assert_eq!(check_write(&mut p, false, "owner-token").expect_err("not a bool").status, "400 Bad Request");
    let mut p = serde_json::json!({ CONFIRM_KEY: "k2vc_x", "defaultAgent": "codex" });
    ok(check_write(&mut p, false, "owner-token"), "a stray confirm is dropped");
    assert_eq!(p, serde_json::json!({ "defaultAgent": "codex" }));
}

/// A phone paired from a session another brand's app opened is marked the
/// same, so turning the switch off ends it too; a phone paired from the
/// server's own app is not.
#[test]
fn a_phone_paired_from_another_brands_session_ends_with_it() {
    with_temp_home(|| {
        connect_users::add_user("cbphone", "password1").expect("add");
        let other = another_brand();
        turn_on();
        let marked = connect_users::create_session_for("cbphone", Some(other));
        let code = k2_core::connect_device_pairing::mint_from(
            "cbphone",
            "user:cbphone",
            connect_users::PairedFrom { with_presence: true, other_app: connect_users::session_other_app(&marked) },
        )
        .expect("mint from the marked session");
        let phone = k2_core::connect_device_pairing::redeem(&code.code, "dev-cb-1", "Phone").expect("store").expect("paired");
        assert_eq!(connect_users::session_other_app(&phone.token).as_deref(), Some(other), "the phone carries the brand");
        let own = connect_users::create_session("cbphone");
        assert_eq!(connect_users::session_other_app(&own), None);
        let code = k2_core::connect_device_pairing::mint_from(
            "cbphone",
            "user:cbphone",
            connect_users::PairedFrom { with_presence: true, other_app: connect_users::session_other_app(&own) },
        )
        .expect("mint from the own session");
        let own_phone = k2_core::connect_device_pairing::redeem(&code.code, "dev-cb-2", "Phone 2").expect("store").expect("paired");
        assert_eq!(connect_users::session_other_app(&own_phone.token), None);

        let r = handle_settings_update(format!(r#"{{"{SETTING_KEY}":false}}"#).as_bytes(), SettingsActor::Owner);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(connect_users::validate_device_session(&phone.token), None, "the other brand's phone ended");
        assert_eq!(connect_users::validate_session(&marked), None);
        assert!(connect_users::validate_device_session(&own_phone.token).is_some(), "the own app's phone stays");
        assert_eq!(connect_users::validate_session(&own).as_deref(), Some("cbphone"));
        let lines = audit_lines();
        assert_eq!(lines.last().expect("off line")["outcome"], "off ended=2", "{lines:?}");
    });
}

#[test]
fn it_is_off_by_default() {
    assert!(!k2_core::app_settings::AppSettings::default().cross_brand_clients);
    let s: k2_core::app_settings::AppSettings = serde_json::from_str("{}").expect("empty settings");
    assert!(!s.cross_brand_clients, "an old settings file reads as off");
}

#[test]
fn the_switch_is_owner_only_confirmed_and_audited() {
    with_temp_home(|| {
        let admin = session_actor("cbadmin", connect_users::Role::Admin);
        let member = session_actor("cbmember", connect_users::Role::Member);
        let body = format!(r#"{{"{SETTING_KEY}":true,"{CONFIRM_KEY}":"{}"}}"#, confirm_for("owner"));
        for actor in [admin, member] {
            let r = handle_settings_update(body.as_bytes(), actor);
            assert_eq!(r.status, "403 Forbidden", "{actor:?}: {}", r.body);
            assert!(r.body.contains(SETTING_KEY) && r.body.contains("requires the Owner role"), "{}", r.body);
        }
        let r = handle_settings_update(format!(r#"{{"{SETTING_KEY}":true}}"#).as_bytes(), SettingsActor::Owner);
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        assert!(r.body.contains(CONFIRM_REQUIRED), "{}", r.body);
        assert!(!k2_core::app_settings::load().cross_brand_clients, "nothing written without the confirm");
        assert!(audit_lines().is_empty(), "no flip, no audit line");

        turn_on();
        let raw = std::fs::read_to_string(k2_core::paths::k2_home().join("settings.json")).expect("settings file");
        assert!(!raw.contains(CONFIRM_KEY), "the confirm is never stored: {raw}");
        let lines = audit_lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0]["outcome"], "on", "{lines:?}");

        let r = handle_settings_update(format!(r#"{{"{SETTING_KEY}":false}}"#).as_bytes(), SettingsActor::Owner);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let lines = audit_lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[1]["outcome"], "off ended=0", "{lines:?}");
    });
}

#[test]
fn boot_status_says_nothing_while_off_and_names_the_edge_while_on() {
    with_temp_home(|| {
        seed_tunnel("acme");
        let off = k2_core::app_settings::load();
        let public = body_for(View::Public, &off);
        assert!(!public.contains("signIn"), "{public}");
        assert!(!body_for(View::Compat, &off).contains("signIn"));
        assert!(!body_for(View::Full, &off).contains("signIn"));

        turn_on();
        let on = k2_core::app_settings::load();
        let want = edge_for_host(&format!("acme.{}", k2_core::hosts::PRIMARY_ZONE));
        for view in [View::Public, View::Compat, View::Full] {
            let v: serde_json::Value = serde_json::from_str(&body_for(view, &on)).expect("json");
            match &want {
                Some(edge) => {
                    assert_eq!(v["signIn"]["edge"], edge.as_str(), "{view:?}: {v}");
                    assert_eq!(v["signIn"]["brand"], k2_core::brand::BRAND_ID, "{view:?}: {v}");
                    assert_eq!(v["signIn"]["productName"], k2_core::brand::PRODUCT_NAME, "{view:?}: {v}");
                }
                None => assert!(v.get("signIn").is_none(), "{view:?}: {v}"),
            }
        }
    });
}

#[test]
fn another_brands_app_through_the_edge_is_refused_while_off_and_marked_while_on() {
    with_temp_home(|| {
        connect_users::add_user("cbalice", "password1").expect("add");
        let other = another_brand();
        let crate_login = crate::connect_users_routes::handle_login_via;

        // Off: refused before the password is looked at (no lockout count),
        // whatever the password.
        let r = crate_login(&login_body("cbalice", "wrong-one", Some(other)), None, None, true);
        assert_eq!(r.response.status, "403 Forbidden", "{}", r.response.body);
        assert!(r.response.body.contains(OTHER_APPS_OFF), "{}", r.response.body);
        assert_eq!(r.outcome, "other_app_off");
        assert_eq!(connect_users::lockout_failed_count("cbalice"), 0, "no password was checked");

        // Off, not through the edge (LAN, loopback): today's behaviour.
        let lan = token_of(&crate_login(&login_body("cbalice", "password1", Some(other)), None, None, false));
        assert_eq!(connect_users::session_other_app(&lan), None, "a LAN login isn't marked");

        // The server's own app and older clients through the edge: as today.
        let own = token_of(&crate_login(&login_body("cbalice", "password1", Some(k2_core::brand::BRAND_ID)), None, None, true));
        let old = token_of(&crate_login(&login_body("cbalice", "password1", None), None, None, true));

        turn_on();
        let bad = crate_login(&login_body("cbalice", "wrong-one", Some(other)), None, None, true);
        assert_eq!(bad.response.status, "401 Unauthorized", "the server's accounts still decide: {}", bad.response.body);
        let marked = token_of(&crate_login(&login_body("cbalice", "password1", Some(other)), None, None, true));
        assert_eq!(connect_users::session_other_app(&marked).as_deref(), Some(other));
        assert_eq!(connect_users::validate_session(&marked).as_deref(), Some("cbalice"));
        assert_eq!(connect_users::role_for_session(&marked), connect_users::role_for_session(&own), "no extra rights");

        // Off again: the marked session ends, the others stay.
        let r = handle_settings_update(format!(r#"{{"{SETTING_KEY}":false}}"#).as_bytes(), SettingsActor::Owner);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(connect_users::validate_session(&marked), None, "the other brand's session ended");
        for t in [&lan, &own, &old] {
            assert_eq!(connect_users::validate_session(t).as_deref(), Some("cbalice"), "own sessions stay");
        }
        let lines = audit_lines();
        assert_eq!(lines.last().expect("off line")["outcome"], "off ended=1", "{lines:?}");
    });
}

#[test]
fn a_settings_reset_turns_it_off_and_ends_other_brands_sessions() {
    with_temp_home(|| {
        connect_users::add_user("cbreset", "password1").expect("add");
        turn_on();
        let marked = token_of(&crate::connect_users_routes::handle_login_via(
            &login_body("cbreset", "password1", Some(another_brand())),
            None,
            None,
            true,
        ));
        let r = handle_settings_reset(SettingsActor::Owner);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert!(!k2_core::app_settings::load().cross_brand_clients);
        assert_eq!(connect_users::validate_session(&marked), None);
    });
}

/// A client of another brand that holds a session somewhere else (a K5
/// Connect account's token, another server's login) gets nothing here: the
/// token is no credential on this server, before or after the switch.
#[test]
fn a_session_from_elsewhere_is_no_credential_here() {
    let elsewhere = {
        let _home = crate::test_support::TempHome::new();
        connect_users::add_user("cbtraveller", "password1").expect("add elsewhere");
        connect_users::create_session("cbtraveller")
    };
    with_temp_home(|| {
        connect_users::add_user("cbtraveller", "password1").expect("same name here");
        for on in [false, true] {
            if on {
                turn_on();
            }
            assert_eq!(connect_users::validate_session(&elsewhere), None, "on={on}");
            assert!(!crate::boot_status::credential_earns_full(&elsewhere, "ownertok"), "on={on}");
            let tunnel = crate::routes::dispatcher::Ingress::Tunnel { tls: crate::routes::dispatcher::TlsOrigin::Daemon };
            let view = crate::boot_status::view_for(tunnel, Some(&elsewhere), "ownertok", k2_core::app_settings::BootStatusPublic::Compat);
            assert_eq!(view, View::Compat, "on={on}: a stranger's view");
        }
    });
}

/// One login path for the other-brand gate and the sign-in lockout: the
/// gate answers first, before any password check, and its refusal is never
/// a wrong try (the lockout's counters don't move, and a locked-out device
/// gets the gate's own answer, which says nothing about the lock). While
/// the switch is on, another brand's login meets the lockout exactly as any
/// other: the lock's 423 with its wait, and no session.
#[test]
fn the_other_brand_gate_and_the_signin_lockout_share_one_path() {
    with_temp_home(|| {
        connect_users::add_user("cblock", "password1").expect("add");
        let other = another_brand();
        let ip = Some("203.0.113.77");
        let login = |pw: &str, app: Option<&str>| {
            crate::connect_users_routes::handle_login_via(&login_body("cblock", pw, app), ip, None, true)
        };
        let limit = k2_core::signin_guard::PAIR_LIMIT;
        for _ in 0..limit - 1 {
            assert_eq!(login("wrong-one", None).response.status, "401 Unauthorized");
        }
        let before = connect_users::lockout_failed_count("cblock");
        assert_eq!(before as usize, limit - 1, "one try below the lock");
        for _ in 0..3 {
            let r = login("wrong-one", Some(other));
            assert_eq!(r.response.status, "403 Forbidden", "{}", r.response.body);
            assert!(r.response.body.contains(OTHER_APPS_OFF), "{}", r.response.body);
            assert_eq!(r.outcome, "other_app_off");
        }
        assert_eq!(connect_users::lockout_failed_count("cblock"), before, "the gate's refusals are not wrong tries");
        token_of(&login("password1", None));

        for _ in 0..limit {
            let _ = login("wrong-one", None);
        }
        let locked = login("password1", None);
        assert_eq!(locked.response.status, "423 Locked", "{}", locked.response.body);
        let r = login("password1", Some(other));
        assert_eq!(r.response.status, "403 Forbidden", "a locked-out device, switch off: the gate's answer: {}", r.response.body);
        assert!(r.response.body.contains(OTHER_APPS_OFF), "{}", r.response.body);
        assert!(!r.response.body.contains("retryAfter"), "nothing about the lock: {}", r.response.body);

        turn_on();
        let r = login("password1", Some(other));
        assert_eq!(r.response.status, "423 Locked", "switch on: the lockout answers another brand's login too: {}", r.response.body);
        assert!(crate::signin_lock::reply_retry_after(&r.response).is_some_and(|s| s > 0), "with its wait: {}", r.response.body);
        assert_eq!(r.outcome, "locked");
        assert!(!r.response.body.contains("token"), "no session: {}", r.response.body);
    });
}
