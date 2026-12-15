//! `/cli/app/pairing*` in process (S3): the owner sets the phone apps
//! (values checked first; 0.47.0: the role decides, no confirm), the App's agent
//! reads and turns off, the log follows the App-user switch, the check
//! maps a fake fetcher's answers, an App's removal takes its config.

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::skin::app_pairing as store;
use rusqlite::params;
use serde_json::{json, Value as J};

use super::*;
use crate::app_pairing::guest_routes::tests::{fx, pass_for, redeem_call, start_call, Fx};
use crate::app_pairing::links::{Fetched, Fetcher};

fn agent(ws: &str) -> Who {
    Who::Agent { project_id: ws.into(), session_id: format!("sess-{ws}") }
}

fn login(role: Role) -> Who {
    Who::Login { username: "ada".into(), role }
}

fn post(path: &str, who: &Who, body: J) -> (u16, J) {
    let r = handle(path, who.clone(), body.to_string().as_bytes(), &HashMap::new());
    let st = r.status.split_whitespace().next().expect("status").parse().expect("number");
    (st, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json ({e}): {}", r.body)))
}

fn get(path: &str, who: &Who, q: &[(&str, &str)]) -> (u16, J) {
    let p: HashMap<String, String> = q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let r = handle(path, who.clone(), b"", &p);
    let st = r.status.split_whitespace().next().expect("status").parse().expect("number");
    (st, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json ({e}): {}", r.body)))
}

fn code(v: &J) -> &str {
    v["error"]["code"].as_str().unwrap_or_else(|| panic!("no error.code: {v}"))
}

fn switches(ws: &str, build: bool, full: bool) {
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.execute("UPDATE projects SET agents_can_manage_skin = ?2, agents_can_manage_apps_full = ?3 WHERE id = ?1", params![ws, build as i64, full as i64])
        .expect("switches");
}

const FPR: &str = "AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89";

fn set_body(f: &Fx) -> J {
    json!({
        "app": f.app,
        "ios": ["TEAM123456.com.jobs.app"],
        "android": [{"package": "com.jobs.app", "sha256": [FPR]}],
        "linkPaths": ["/jobs/*"],
        "store": {"ios": "https://apps.apple.com/app/id1"},
    })
}

#[test]
fn only_the_owner_sets_the_phone_apps_and_never_an_agent() {
    let f = fx("oset");
    let vault = crate::vault::ensure_test_vault();
    switches(&f.ws, true, true);
    // An agent (even holding a real confirm token), an Admin, a shell tab.
    let tok = vault.confirm.mint(super::super::CONFIRM_ACTION, Some(&f.app), "owner", "local-auth");
    for who in [agent(&f.ws), login(Role::Admin), Who::Shell { project_id: f.ws.clone(), session_id: "s".into() }] {
        let mut b = set_body(&f);
        b["confirmToken"] = json!(tok);
        let (st, v) = post(SET, &who, b);
        assert_eq!((st, code(&v)), (403, "owner_only"), "{who:?}: {v}");
    }
    // A bad value is refused, naming the field.
    let mut bad = set_body(&f);
    bad["ios"] = json!(["not-an-app-id"]);
    let (st, v) = post(SET, &Who::Owner, bad);
    assert_eq!((st, code(&v)), (400, "usage"), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").starts_with("ios"), "{v}");
    // A host that isn't the App's.
    let mut bad = set_body(&f);
    bad["hosts"] = json!(["jobs.example.com"]);
    let (st, v) = post(SET, &Who::Owner, bad);
    assert_eq!((st, code(&v)), (400, "usage"), "{v}");
    assert_eq!(v["error"]["hosts"], json!([k2_core::hosts::box_host(format!("{}.box", f.app_id))]));
    // An outstanding code dies when the phone apps change.
    let (pass, _) = pass_for("dana", &f.app);
    let (_, started) = start_call(&pass, json!({}));
    let outstanding = started["code"].as_str().expect("code").to_string();
    // The owner token, no confirm (bite: put the token check back in
    // `fresh_confirm` and this answers 403).
    let b = set_body(&f);
    let (st, v) = post(SET, &Who::Owner, b.clone());
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["state"], "on");
    assert_eq!(v["ios"], json!(["TEAM123456.com.jobs.app"]));
    assert_eq!(v["hosts"], json!([{"host": k2_core::hosts::box_host(format!("{}.box", f.app_id)), "pairs": true}]));
    let warnings = v["warnings"].as_array().expect("warnings");
    assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("apple-app-site-association"))), "{v}");
    assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("week"))), "the ids changed: {v}");
    assert_eq!(store::check(&outstanding, &f.app).err(), Some(store::Refused::Unknown));
    // Again, as an Owner login: nothing to spend.
    let (st, v) = post(SET, &login(Role::Owner), b);
    assert_eq!(st, 200, "{v}");
    // The link files now name the new apps on the App's host.
    let set = super::super::links::get(&f.app_id).expect("snapshot");
    assert_eq!(set.ios, ["TEAM123456.com.jobs.app"]);
    assert_eq!(set.link_paths, ["/jobs/*"]);
}

#[test]
fn a_desktop_only_app_turns_pairing_on_with_no_phone_app_and_pairs_by_a_typed_code() {
    let f = fx("odesk");
    // Start from an App that never set pairing up (fx turns it on with an iOS id).
    assert_eq!(store::purge_app(&f.app).expect("purge"), 1);
    super::super::refresh_links(&f.app);
    let hint = |v: &J| v["error"]["hint"].as_str().unwrap_or_else(|| panic!("hint: {v}")).to_string();
    // Leaving the ids out is still refused, and says how to say "desktop only".
    let (st, v) = post(SET, &Who::Owner, json!({"app": f.app}));
    assert_eq!((st, code(&v)), (400, "usage"), "{v}");
    assert!(hint(&v).contains("desktopOnly: true"), "{v}");
    // Every other value is still checked.
    for (bad, field) in [
        (json!({"desktopOnly": true, "ios": ["TEAM123456.com.jobs.app"]}), "desktopOnly"),
        (json!({"desktopOnly": true, "android": [{"package": "com.jobs.app", "sha256": [FPR]}]}), "desktopOnly"),
        (json!({"desktopOnly": true, "linkPaths": ["/jobs/*"]}), "linkPaths"),
        (json!({"desktopOnly": true, "nativeOrigins": ["localhost"]}), "nativeOrigins"),
        (json!({"desktopOnly": "yes"}), "desktopOnly"),
        (json!({"desktopOnly": false}), "ios and/or android"),
    ] {
        let mut b = bad.clone();
        b["app"] = json!(f.app);
        let (st, v) = post(SET, &Who::Owner, b);
        assert_eq!((st, code(&v)), (400, "usage"), "{bad}: {v}");
        assert!(hint(&v).starts_with(field), "{bad}: {v}");
    }
    // Still the owner's (0.47.0: no confirm), never an agent's.
    let body = json!({"app": f.app, "desktopOnly": true, "nativeOrigins": ["tauri://localhost"]});
    switches(&f.ws, true, true);
    let (st, v) = post(SET, &agent(&f.ws), body.clone());
    assert_eq!((st, code(&v)), (403, "owner_only"), "{v}");
    let (st, v) = post(SET, &Who::Owner, body);
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["state"].as_str(), v["desktopOnly"].as_bool()), (Some("on"), Some(true)), "{v}");
    assert_eq!((v["ios"].clone(), v["android"].clone()), (json!([]), json!([])), "{v}");
    assert_eq!(v["nativeOrigins"], json!(["tauri://localhost"]), "{v}");
    let warnings = v["warnings"].to_string();
    assert!(warnings.contains("desktop only") && !warnings.contains("apple-app-site-association"), "{v}");
    // K2 serves no iOS or Android file for it: the App's own pass through.
    let host = k2_core::hosts::box_host(format!("{}.box", f.app_id));
    assert!(super::super::links::answer(&f.app_id, "GET", super::super::links::AASA, Some(&host)).is_none());
    assert!(super::super::links::answer(&f.app_id, "GET", super::super::links::ASSETLINKS, Some(&host)).is_none());
    // The person starts on the web; the desktop app redeems the typed code.
    let (pass, _) = pass_for("dana", &f.app);
    let (st, started) = start_call(&pass, json!({}));
    assert_eq!(st, 200, "{started}");
    let typed = started["code"].as_str().expect("code").to_string();
    let ctx = crate::app_pairing::guest_routes::Ctx { link_app: None, ip: "203.0.113.9".into() };
    let (st, r, _) = redeem_call(
        json!({"code": typed, "app": f.app, "device": {"id": "desk-1", "name": "Dana's laptop"}}),
        "\r\nUser-Agent: LedgerDesktop/1.0\r\n",
        &ctx,
    );
    assert_eq!(st, 200, "{r}");
    assert_eq!((r["via"].as_str(), r["device"]["id"].as_str()), (Some("pairing"), Some("desk-1")), "{r}");
    assert!(r["refresh"].as_str().is_some_and(|x| x.starts_with("k2skr_")), "{r}");
    // Off still turns it off.
    let (st, v) = post(OFF, &Who::Owner, json!({"app": f.app}));
    assert_eq!((st, v["state"].as_str(), v["wasOn"].as_bool()), (200, Some("off"), Some(true)), "{v}");
}

#[test]
fn a_service_k2_cant_front_and_host_are_refused() {
    let f = fx("ofront");
    let vault = crate::vault::ensure_test_vault();
    let mut b = set_body(&f);
    b["app"] = json!(f.other_app);
    b["confirmToken"] = json!(vault.confirm.mint(super::super::CONFIRM_ACTION, Some(&f.other_app), "owner", "local-auth"));
    let (st, v) = post(SET, &Who::Owner, b);
    assert_eq!((st, code(&v)), (409, "pairing_needs_k2_front"), "a --cmd service: {v}");
    let (st, v) = get(STATUS, &Who::Owner, &[("app", "host")]);
    assert_eq!((st, code(&v)), (400, "not_for_host"), "{v}");
}

#[test]
fn the_apps_agent_reads_and_turns_off_but_never_sets() {
    let f = fx("ooff");
    let (st, v) = get(STATUS, &agent(&f.ws), &[("app", &f.app)]);
    assert_eq!((st, code(&v)), (403, "forbidden"), "switches off: {v}");
    switches(&f.ws, true, false);
    let (st, v) = get(STATUS, &agent(&f.ws), &[("app", &f.app)]);
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["state"].as_str(), v["served"].as_bool()), (Some("on"), Some(true)), "{v}");
    // Another workspace's agent never sees it.
    switches("ot-ooff", true, true);
    let (st, v) = get(STATUS, &agent("ot-ooff"), &[("app", &f.app)]);
    assert_eq!(st, 404, "{v}");
    // A Member is read-only.
    let (st, _) = post(OFF, &login(Role::Member), json!({"app": f.app}));
    assert_eq!(st, 403);
    let (pass, _) = pass_for("dana", &f.app);
    let (_, started) = start_call(&pass, json!({}));
    let (st, v) = post(OFF, &agent(&f.ws), json!({"app": f.app}));
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["state"].as_str(), v["off"].as_str(), v["wasOn"].as_bool()), (Some("off"), Some("owner_off"), Some(true)), "{v}");
    assert_eq!(store::check(started["code"].as_str().expect("code"), &f.app).err(), Some(store::Refused::Unknown), "off kills codes at once");
    assert!(super::super::links::get(&f.app_id).is_none(), "the link files stop");
    let (st, v) = start_call(&pass, json!({}));
    assert_eq!((st, code(&v)), (403, "pairing_off"));
}

#[test]
fn the_log_names_people_so_the_agent_needs_its_app_user_switch() {
    let f = fx("olog");
    let (pass, _) = pass_for("dana", &f.app);
    let (_, started) = start_call(&pass, json!({}));
    let code_raw = started["code"].as_str().expect("code").to_string();
    let ctx = crate::app_pairing::guest_routes::Ctx::default();
    let r = crate::app_pairing::guest_routes::handle_redeem(
        json!({"code": code_raw, "app": f.app, "device": {"id": "ip", "name": "Dana's iPhone"}}).to_string().as_bytes(),
        "POST /cli/skin/pair HTTP/1.1",
        &ctx,
    );
    assert!(r.response.status.starts_with("200"), "{}", r.response.body);
    let (st, v) = get(LOG, &Who::Owner, &[("app", &f.app)]);
    assert_eq!(st, 200, "{v}");
    let rows = v["pairings"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0]["username"].as_str(), rows[0]["deviceName"].as_str(), rows[0]["live"].as_bool()), (Some("dana"), Some("Dana's iPhone"), Some(true)));
    assert!(!v.to_string().contains(&code_raw), "never the code");
    let (st, v) = get(LOG, &agent(&f.ws), &[("app", &f.app)]);
    assert_eq!((st, code(&v)), (403, "forbidden"), "{v}");
    // The App-user gate (`skin_routes::agent_may_manage_app_users`) is the
    // agent's own "Let this agent manage its Apps' users" switch since 0.46.4
    // (apps.manage-users, migration 0225): Build and run Apps alone is not it.
    switches(&f.ws, true, false);
    let (st, v) = get(LOG, &agent(&f.ws), &[("app", &f.app)]);
    assert_eq!((st, code(&v)), (403, "forbidden"), "Build and run Apps alone: {v}");
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("UPDATE projects SET agents_can_manage_app_users = 1 WHERE id = ?1", params![f.ws]).expect("users switch");
    }
    let (st, v) = get(LOG, &agent(&f.ws), &[("app", &f.app)]);
    assert_eq!(st, 200, "{v}");
    let (st, v) = get(STATUS, &Who::Owner, &[("app", &f.app)]);
    assert_eq!((st, v["pairedPhones"].as_i64(), v["pairingsLastDay"].as_i64()), (200, Some(1), Some(1)), "{v}");
}

struct Fake;

impl Fetcher for Fake {
    fn get(&self, url: &str) -> Fetched {
        if url.contains("app-site-association.cdn-apple.com") {
            return Fetched::Ok { status: 200, body: r#"{"applinks":{"details":[]}}"#.into() };
        }
        if url.ends_with("/apple-app-site-association") {
            let host = url.trim_start_matches("https://").split('/').next().unwrap_or("");
            let app_id = host.split('.').next().unwrap_or("");
            let set = super::super::links::get(app_id).expect("snapshot");
            return Fetched::Ok { status: 200, body: super::super::links::aasa_body(&set) };
        }
        Fetched::Tls
    }
}

#[test]
fn check_maps_what_the_internet_answers() {
    let f = fx("ochk");
    // 0.47.2 (C-200): the App's own agent is past the caller check.
    set_fetcher_for_tests(Some(Box::new(Fake)));
    let (_, v) = post(CHECK, &agent(&f.ws), json!({"app": f.app}));
    set_fetcher_for_tests(None);
    assert_ne!(v["error"]["code"].as_str(), Some("owner_only"), "{v}");
    let vault = crate::vault::ensure_test_vault();
    let mut b = set_body(&f);
    b["confirmToken"] = json!(vault.confirm.mint(super::super::CONFIRM_ACTION, Some(&f.app), "owner", "local-auth"));
    assert_eq!(post(SET, &Who::Owner, b).0, 200);
    set_fetcher_for_tests(Some(Box::new(Fake)));
    let (st, v) = post(CHECK, &Who::Owner, json!({"app": f.app}));
    set_fetcher_for_tests(None);
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        v["hosts"],
        json!([{"host": k2_core::hosts::box_host(format!("{}.box", f.app_id)), "aasa": "ok", "assetlinks": "tls_error", "appleCdn": "stale"}])
    );
    let (_, s) = get(STATUS, &Who::Owner, &[("app", &f.app)]);
    assert_eq!(s["lastCheck"]["hosts"], v["hosts"]);
}

#[test]
fn removing_the_app_takes_its_pairing_config_and_link_files() {
    let f = fx("orm");
    super::super::refresh_links(&f.app);
    assert!(super::super::links::get(&f.app_id).is_some());
    super::super::forget_app(&f.app, Some(&f.app_id));
    assert!(store::config(&f.app).expect("read").is_none());
    assert!(super::super::links::get(&f.app_id).is_none());
}

// ── a K2 shell tab is its workspace's agent (0.46.20) ────────────────

fn shell(ws: &str) -> Who {
    Who::Shell { project_id: ws.into(), session_id: format!("tab-{ws}") }
}

fn says_ask_a_person(v: &J) {
    let hint = v["error"]["hint"].as_str().unwrap_or_else(|| panic!("no hint: {v}"));
    assert!(hint.contains("shell tab counts as its workspace's agent") && hint.contains("their own login"), "{hint}");
}

/// Pairing status: a shell tab without "Build and run Apps" is refused,
/// with it it reads as the App's agent; an Admin's login reads it.
#[test]
fn shell_tab_pairing_status_is_refused() {
    let f = fx("shps");
    let (st, v) = get(STATUS, &shell(&f.ws), &[("app", &f.app)]);
    assert_eq!((st, code(&v)), (403, "forbidden"), "{v}");
    says_ask_a_person(&v);
    let (st, v) = get(STATUS, &login(Role::Admin), &[("app", &f.app)]);
    assert_eq!(st, 200, "an Admin's login: {v}");
    switches(&f.ws, true, false);
    let (st, v) = get(STATUS, &shell(&f.ws), &[("app", &f.app)]);
    assert_eq!(st, 200, "at switch 1, as the App's agent: {v}");
}

/// Turning pairing off: refused for a shell tab without its switch; an
/// Admin's login turns it off.
#[test]
fn shell_tab_pairing_off_is_refused() {
    let f = fx("shpo");
    let (st, v) = post(OFF, &shell(&f.ws), json!({"app": f.app}));
    assert_eq!((st, code(&v)), (403, "forbidden"), "{v}");
    says_ask_a_person(&v);
    let (st, v) = get(STATUS, &Who::Owner, &[("app", &f.app)]);
    assert_eq!((st, v["state"].as_str()), (200, Some("on")), "still on: {v}");
    let (st, v) = post(OFF, &login(Role::Admin), json!({"app": f.app}));
    assert_eq!((st, v["state"].as_str()), (200, Some("off")), "an Admin's login: {v}");
}

/// The pairing log names people and their phones: a shell tab needs the
/// App-user switch, as the App's agent does; an Admin's login reads it.
#[test]
fn shell_tab_pairing_log_is_refused() {
    let f = fx("shpl");
    switches(&f.ws, true, true);
    let (st, v) = get(LOG, &shell(&f.ws), &[("app", &f.app)]);
    assert_eq!((st, code(&v)), (403, "forbidden"), "{v}");
    says_ask_a_person(&v);
    let (st, v) = get(LOG, &login(Role::Admin), &[("app", &f.app)]);
    assert_eq!(st, 200, "an Admin's login: {v}");
}

/// The link check is a read-only diagnostic (0.47.2, C-200): the App's own
/// shell tab (its agent) runs it; another workspace never finds the App.
#[test]
fn shell_tab_pairing_check_is_the_apps_own() {
    let f = fx("shpc");
    switches(&f.ws, true, true);
    set_fetcher_for_tests(Some(Box::new(Fake)));
    let (_, v) = post(CHECK, &shell(&f.ws), json!({"app": f.app}));
    let (st, other) = post(CHECK, &Who::Agent { project_id: "ws-someone-else".into(), session_id: "s".into() }, json!({"app": f.app}));
    set_fetcher_for_tests(None);
    assert_ne!(v["error"]["code"].as_str(), Some("owner_only"), "{v}");
    assert_eq!(st, 404, "another workspace's agent: {other}");
}

/// A K5 server that kept `<label>.k2.dev` (blocker 3): the App's pairing
/// hosts and the QR's default host are under the zone the box is served
/// in, both when served in both; never a built name it isn't served under.
#[test]
fn brand_rule_pairing_hosts_follow_the_zone_the_box_is_served_in() {
    let f = fx("pzone");
    k2_core::tunnel::names::reset_for_test();
    let built = format!("{}.box.{}", f.app_id, k2_core::hosts::ZONE);
    let hosts = crate::app_pairing::pairing_hosts(&f.app);
    assert_eq!(hosts, vec![built.clone()], "no list: the build's zone");
    assert_eq!(crate::app_pairing::default_host(&f.app, &hosts), Some(built.clone()));
    let Some(kept) = crate::held_names_tests::other_zone() else {
        return; // a partner: no list in our zones is its
    };
    let cfg = k2_core::tunnel::config::TunnelConfig { subdomain: "box".into(), token: "k2c_pairing_zone".into(), ..Default::default() };
    k2_core::tunnel::config::save(&cfg).expect("tunnel config");
    crate::held_names_tests::hold_here("box", &[kept], 1);
    let kept_host = format!("{}.box.{kept}", f.app_id);
    let hosts = crate::app_pairing::pairing_hosts(&f.app);
    assert_eq!(hosts, vec![kept_host.clone()], "held on {kept}");
    assert_eq!(crate::app_pairing::default_host(&f.app, &hosts), Some(kept_host.clone()));
    crate::held_names_tests::hold_here("box", &[kept, k2_core::hosts::ZONE], 2);
    let hosts = crate::app_pairing::pairing_hosts(&f.app);
    assert_eq!(hosts, vec![kept_host.clone(), built], "served in both, the kept zone first");
    assert_eq!(crate::app_pairing::default_host(&f.app, &hosts), Some(kept_host));
    k2_core::tunnel::names::reset_for_test();
}
