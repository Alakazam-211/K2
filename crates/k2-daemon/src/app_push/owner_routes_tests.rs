//! `/cli/app/push/*` in process: who may do what, never a token in an
//! answer.

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::skin::{self, app_push as store};
use rusqlite::params;
use serde_json::{json, Value as J};

use super::*;

pub(super) struct Fx {
    pub _db: k2_core::db::TestDbGuard,
    pub _home: crate::test_support::TempHome,
    pub ws: String,
    pub other_ws: String,
    pub app: String,
    pub other_app: String,
    pub dana: String,
}

pub(super) const APNS: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

pub(super) fn fx(tag: &str) -> Fx {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    let (ws, other_ws) = (format!("ws-{tag}"), format!("ot-{tag}"));
    let (app, other_app) = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for r in [&ws, &other_ws] {
            let path = home.path().join(r.as_str());
            std::fs::create_dir_all(&path).expect("project dir");
            conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", params![r, path.to_string_lossy()])
                .expect("project");
        }
        let a = k2_core::published_services::insert(&conn, &ws, "jobs", "node s.js", "/tmp", 4320, "local", "running", "cmd", "").expect("svc");
        let o = k2_core::published_services::insert(&conn, &other_ws, "crm", "node s.js", "/tmp", 4321, "local", "running", "cmd", "").expect("svc");
        (a.id, o.id)
    };
    let dana = skin::add_principal_for_app("dana", None, &app, None, "test").expect("dana").id;
    Fx { _db: db, _home: home, ws, other_ws, app, other_app, dana }
}

pub(super) fn agent(ws: &str) -> Who {
    Who::Agent { project_id: ws.into(), session_id: format!("sess-{ws}") }
}

pub(super) fn login(role: Role) -> Who {
    Who::Login { username: "ada".into(), role }
}

pub(super) fn post(path: &str, who: &Who, body: J) -> (u16, J, String) {
    let r = handle(path, who.clone(), body.to_string().as_bytes(), &HashMap::new());
    let st = r.status.split_whitespace().next().expect("status").parse().expect("number");
    (st, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json ({e}): {}", r.body)), r.body)
}

pub(super) fn get(path: &str, who: &Who, q: &[(&str, &str)]) -> (u16, J, String) {
    let p: HashMap<String, String> = q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let r = handle(path, who.clone(), b"", &p);
    let st = r.status.split_whitespace().next().expect("status").parse().expect("number");
    (st, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json ({e}): {}", r.body)), r.body)
}

pub(super) fn code(v: &J) -> &str {
    v["error"]["code"].as_str().unwrap_or_else(|| panic!("no error.code: {v}"))
}

pub(super) fn register_dana(f: &Fx, device: &str) -> store::PushDevice {
    let s = skin::create_app_session_token("dana", &f.app).expect("session");
    let reg = store::parse_registration(&json!({"deviceId": device, "platform": "apns", "pushToken": APNS})).expect("reg");
    store::register(&f.app, &f.dana, &s.meta.id, &reg).expect("register")
}

#[test]
fn devices_are_admins_and_never_carry_a_token() {
    let f = fx("dev");
    let d = register_dana(&f, "iphone-1");
    for who in [Who::Owner, login(Role::Owner), login(Role::Admin)] {
        let (st, v, raw) = get(DEVICES, &who, &[("app", &f.app)]);
        assert_eq!(st, 200, "{who:?}: {v}");
        assert_eq!(v["count"], 1);
        assert_eq!(v["devices"][0]["id"], d.id.as_str());
        assert_eq!(v["devices"][0]["username"], "dana");
        assert!(!raw.contains(APNS), "never a token: {raw}");
    }
    let (st, v, _) = get(DEVICES, &Who::Owner, &[("app", &f.app), ("guest", "dana")]);
    assert_eq!((st, v["count"].clone()), (200, json!(1)), "{v}");
    let (st, v, _) = get(DEVICES, &Who::Owner, &[("app", &f.app), ("guest", "nobody")]);
    assert_eq!((st, v["count"].clone()), (200, json!(0)), "{v}");
    let (st, v, _) = get(DEVICES, &agent(&f.ws), &[("app", &f.app)]);
    assert_eq!((st, code(&v)), (403, "admin_only"), "the App's agent reads counts, not devices: {v}");
    let (st, v, _) = get(DEVICES, &agent(&f.other_ws), &[("app", &f.app)]);
    assert_eq!(st, 404, "another workspace's agent can't see the App: {v}");
    for who in [Who::Wrong, Who::Invalid] {
        let (st, v, _) = get(DEVICES, &who, &[("app", &f.app)]);
        assert_eq!(st, 403, "{who:?}: {v}");
    }
    let (st, v, _) = get(DEVICES, &Who::Owner, &[("app", "host")]);
    assert_eq!((st, code(&v)), (400, "not_for_host"), "{v}");
}

#[test]
fn removing_a_device_is_admins_and_per_app() {
    let f = fx("rm");
    let d = register_dana(&f, "iphone-1");
    for who in [agent(&f.ws), login(Role::Member)] {
        let (st, v, _) = post(DEVICES_REMOVE, &who, json!({"app": f.app, "id": d.id}));
        assert_eq!(st, 403, "{who:?}: {v}");
    }
    let (st, v, _) = post(DEVICES_REMOVE, &Who::Owner, json!({"app": f.other_app, "id": d.id}));
    assert_eq!((st, code(&v)), (404, "not_found"), "another App's id: {v}");
    let (st, v, _) = post(DEVICES_REMOVE, &login(Role::Admin), json!({"app": f.app, "id": d.id}));
    assert_eq!((st, v.clone()), (200, json!({"ok": true, "removed": true})), "{v}");
    assert!(store::devices_for_app(&f.app, None).expect("list").is_empty());
}

pub(super) fn switches(ws: &str, build: bool, full: bool) {
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.execute(
        "UPDATE projects SET agents_can_manage_skin = ?2, agents_can_manage_apps_full = ?3 WHERE id = ?1",
        params![ws, build as i64, full as i64],
    )
    .expect("switches");
}

fn apns_body(app: &str) -> J {
    json!({"app": app, "apns": {"p8": super::super::test_keys::EC_P256_P8, "keyId": "ABC123DEFG", "teamId": "TEAM123456", "bundleId": "com.example.app"}})
}

#[test]
fn only_the_owner_in_person_with_a_fresh_confirm_sets_keys() {
    let f = fx("keys");
    let vault = crate::vault::ensure_test_vault();
    switches(&f.ws, true, true);
    // An agent (even at switch 2), an Admin and a shell tab: owner_only.
    for who in [agent(&f.ws), login(Role::Admin), Who::Shell { project_id: f.ws.clone(), session_id: "s".into() }] {
        let (st, v, _) = post(CREDENTIALS, &who, apns_body(&f.app));
        assert_eq!((st, code(&v)), (403, "owner_only"), "{who:?}: {v}");
    }
    // The owner token without a confirm: asked for one, bound to this App.
    let (st, v, raw) = post(CREDENTIALS, &Who::Owner, apns_body(&f.app));
    assert_eq!((st, code(&v)), (403, "vault_confirm_required"), "{v}");
    assert_eq!(v["error"]["serviceId"], f.app.as_str());
    assert!(!raw.contains("PRIVATE KEY"), "{raw}");
    // A bad key is refused before the confirm is spent.
    let tok = vault.confirm.mint(super::super::creds::CONFIRM_ACTION, Some(&f.app), "owner", "local-auth");
    let mut bad = apns_body(&f.app);
    bad["apns"]["keyId"] = json!("short");
    bad["confirmToken"] = json!(tok);
    let (st, v, _) = post(CREDENTIALS, &Who::Owner, bad);
    assert_eq!((st, code(&v)), (400, "usage"), "{v}");
    // A confirm minted for another App doesn't open this one.
    let other = vault.confirm.mint(super::super::creds::CONFIRM_ACTION, Some(&f.other_app), "owner", "local-auth");
    let mut b = apns_body(&f.app);
    b["confirmToken"] = json!(other);
    let (st, v, _) = post(CREDENTIALS, &Who::Owner, b);
    assert_eq!((st, code(&v)), (403, "vault_confirm_required"), "{v}");
    // The unspent confirm from above works once.
    let mut b = apns_body(&f.app);
    b["confirmToken"] = json!(tok);
    let (st, v, raw) = post(CREDENTIALS, &Who::Owner, b.clone());
    assert_eq!(st, 200, "{v}");
    assert!(!raw.contains("PRIVATE KEY") && !raw.contains("MIG"), "never the key: {raw}");
    assert_eq!(v["apns"]["keyId"], "ABC123DEFG");
    assert_eq!(v["apns"]["bundleId"], "com.example.app");
    assert_eq!(v["fcm"], J::Null);
    let (st, v, _) = post(CREDENTIALS, &Who::Owner, b);
    assert_eq!((st, code(&v)), (403, "vault_confirm_required"), "a confirm works once: {v}");
    assert!(super::super::creds::load_apns(&f.app).is_ok());
    // Nothing to set is usage.
    let (st, v, _) = post(CREDENTIALS, &Who::Owner, json!({"app": f.app}));
    assert_eq!((st, code(&v)), (400, "usage"), "{v}");
}

#[test]
fn removing_keys_needs_the_same_confirm_and_status_shows_metadata_only() {
    let f = fx("rmkeys");
    let vault = crate::vault::ensure_test_vault();
    let mut b = apns_body(&f.app);
    b["confirmToken"] = json!(vault.confirm.mint(super::super::creds::CONFIRM_ACTION, Some(&f.app), "owner", "local-auth"));
    let (st, v, _) = post(CREDENTIALS, &Who::Owner, b);
    assert_eq!(st, 200, "{v}");
    // Status: the owner, an Admin, and the App's own agent at switch 1.
    switches(&f.ws, false, false);
    let (st, v, _) = get(STATUS, &agent(&f.ws), &[("app", &f.app)]);
    assert_eq!(st, 403, "switch 1 off: {v}");
    switches(&f.ws, true, false);
    for who in [Who::Owner, login(Role::Admin), agent(&f.ws)] {
        let (st, v, raw) = get(STATUS, &who, &[("app", &f.app)]);
        assert_eq!(st, 200, "{who:?}: {v}");
        assert_eq!(v["state"], "off");
        assert_eq!(v["off"], "not_approved");
        assert_eq!(v["apns"]["teamId"], "TEAM123456");
        assert!(!raw.contains("PRIVATE KEY"), "{raw}");
    }
    let (st, v, _) = get(STATUS, &agent(&f.other_ws), &[("app", &f.app)]);
    assert_eq!(st, 404, "{v}");
    // Remove: agent refused, owner needs a confirm.
    switches(&f.ws, true, true);
    let (st, v, _) = post(CREDENTIALS_REMOVE, &agent(&f.ws), json!({"app": f.app, "platform": "apns"}));
    assert_eq!((st, code(&v)), (403, "owner_only"), "{v}");
    let (st, v, _) = post(CREDENTIALS_REMOVE, &Who::Owner, json!({"app": f.app, "platform": "apns"}));
    assert_eq!((st, code(&v)), (403, "vault_confirm_required"), "{v}");
    let (st, v, _) = post(CREDENTIALS_REMOVE, &Who::Owner, json!({"app": f.app, "platform": "web"}));
    assert_eq!((st, code(&v)), (400, "usage"), "{v}");
    let tok = vault.confirm.mint(super::super::creds::CONFIRM_ACTION, Some(&f.app), "owner", "local-auth");
    let (st, v, _) = post(CREDENTIALS_REMOVE, &Who::Owner, json!({"app": f.app, "platform": "all", "confirmToken": tok}));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["removed"], json!(["apns"]));
    assert_eq!(v["apns"], J::Null);
    assert_eq!(super::super::creds::load_apns(&f.app), Err(super::super::creds::KeyError::NotConfigured));
}

/// HC-25: `chatPushes` is off by default; the owner, an Admin and the App's
/// own agent with "…and manage them end to end" (switch 2) set it; a Member,
/// a Voice & Chat only login, an agent at switch 1 and another workspace's
/// agent can't. Per App.
#[test]
fn chat_pushes_are_off_by_default_and_admins_or_the_apps_agent_set_them() {
    let f = fx("chat");
    let (st, v, _) = get(STATUS, &Who::Owner, &[("app", &f.app)]);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["chatPushes"], json!(false), "off by default: {v}");
    assert_eq!(v["chatPushesBox"], json!(false), "K2_APP_CHAT_PUSH is off by default: {v}");
    switches(&f.ws, true, false);
    for who in [login(Role::Member), login(Role::VoiceChat), agent(&f.ws)] {
        let (st, v, _) = post(SET, &who, json!({"app": f.app, "chatPushes": true}));
        assert_eq!(st, 403, "{who:?}: {v}");
        assert!(matches!(code(&v), "forbidden" | "member_read_only"), "{who:?}: {v}");
    }
    let (st, _, _) = post(SET, &agent(&f.other_ws), json!({"app": f.app, "chatPushes": true}));
    assert_eq!(st, 404, "another workspace's agent can't see the App");
    assert!(!store::config(&f.app).expect("cfg").chat_pushes, "nothing changed");
    let (st, v, _) = post(SET, &login(Role::Admin), json!({"app": f.app, "chatPushes": true}));
    assert_eq!((st, v["chatPushes"].clone()), (200, json!(true)), "{v}");
    let (st, v, _) = post(SET, &Who::Owner, json!({"app": f.app, "chatPushes": "yes"}));
    assert_eq!((st, code(&v)), (400, "usage"), "a bool only: {v}");
    switches(&f.ws, true, true);
    let (st, v, _) = post(SET, &agent(&f.ws), json!({"app": f.app, "chatPushes": false}));
    assert_eq!((st, v["chatPushes"].clone()), (200, json!(false)), "the App's agent at switch 2: {v}");
    let (st, v, _) = post(SET, &agent(&f.ws), json!({"app": f.app, "chatPushes": true}));
    assert_eq!(st, 200, "{v}");
    assert!(!store::config(&f.other_app).expect("cfg").chat_pushes, "per App");
    assert!(!store::config(&f.app).expect("cfg").agent_replies, "chatPushes leaves agentReplies alone");
}

// ── a K2 shell tab is its workspace's agent (0.46.20) ────────────────

pub(super) fn shell(ws: &str) -> Who {
    Who::Shell { project_id: ws.into(), session_id: format!("tab-{ws}") }
}

/// The refusal a shell tab gets says what to do instead.
pub(super) fn says_ask_a_person(v: &J) {
    let hint = v["error"]["hint"].as_str().unwrap_or_else(|| panic!("no hint: {v}"));
    assert!(hint.contains("shell tab counts as its workspace's agent") && hint.contains("their own login"), "{hint}");
}

/// Push devices are the owner's and Admins': a shell tab is refused (even
/// at switch 2, as the App's agent is), a person's login still sees and
/// removes them.
#[test]
fn shell_tab_push_devices_are_refused() {
    let f = fx("shdev");
    let d = register_dana(&f, "iphone-1");
    switches(&f.ws, true, true);
    let (st, v, _) = get(DEVICES, &shell(&f.ws), &[("app", &f.app)]);
    assert_eq!((st, code(&v)), (403, "admin_only"), "{v}");
    says_ask_a_person(&v);
    let (st, v, _) = post(DEVICES_REMOVE, &shell(&f.ws), json!({"app": f.app, "id": d.id}));
    assert_eq!((st, code(&v)), (403, "admin_only"), "{v}");
    says_ask_a_person(&v);
    assert_eq!(store::devices_for_app(&f.app, None).expect("list").len(), 1, "nothing removed");
    let (st, v, _) = get(DEVICES, &login(Role::Admin), &[("app", &f.app)]);
    assert_eq!((st, v["count"].clone()), (200, json!(1)), "{v}");
    let (st, v, _) = post(DEVICES_REMOVE, &login(Role::Admin), json!({"app": f.app, "id": d.id}));
    assert_eq!((st, v.clone()), (200, json!({"ok": true, "removed": true})), "{v}");
}

/// Status and the send log: a shell tab reads them only with its
/// workspace's "Build and run Apps", as the App's agent does.
#[test]
fn shell_tab_push_status_and_log_need_its_switch() {
    let f = fx("shst");
    for path in [STATUS, LOG] {
        let (st, v, _) = get(path, &shell(&f.ws), &[("app", &f.app)]);
        assert_eq!((st, code(&v)), (403, "forbidden"), "{path}: {v}");
        says_ask_a_person(&v);
        let (st, v, _) = get(path, &login(Role::Admin), &[("app", &f.app)]);
        assert_eq!(st, 200, "{path} as an Admin: {v}");
    }
    switches(&f.ws, true, false);
    for path in [STATUS, LOG] {
        let (st, v, _) = get(path, &shell(&f.ws), &[("app", &f.app)]);
        assert_eq!(st, 200, "{path} at switch 1, as the App's agent: {v}");
    }
    let (st, v, _) = get(STATUS, &shell(&f.other_ws), &[("app", &f.app)]);
    assert_eq!(st, 404, "another workspace's shell tab can't see the App: {v}");
}

/// Settings: off, the ceiling and the push switches. A shell tab with its
/// switches off is refused each; a person's login sets them.
#[test]
fn shell_tab_push_set_is_refused() {
    let f = fx("shset");
    let before = store::config(&f.app).expect("cfg");
    for body in [
        json!({"app": f.app, "maxDevices": 1}),
        json!({"app": f.app, "enabled": false}),
        json!({"app": f.app, "previews": true}),
        json!({"app": f.app, "serverOnly": true}),
        json!({"app": f.app, "agentReplies": true}),
    ] {
        let (st, v, _) = post(SET, &shell(&f.ws), body.clone());
        assert_eq!((st, code(&v)), (403, "forbidden"), "{body}: {v}");
        says_ask_a_person(&v);
    }
    let after = store::config(&f.app).expect("cfg");
    assert_eq!(
        (after.previews, after.server_only, after.agent_replies, after.max_devices),
        (before.previews, before.server_only, before.agent_replies, before.max_devices),
        "nothing changed"
    );
    let (st, v, _) = post(SET, &login(Role::Admin), json!({"app": f.app, "previews": true, "serverOnly": true}));
    assert_eq!((st, v["previews"].clone()), (200, json!(true)), "an Admin's login: {v}");
    let (st, v, _) = post(SET, &login(Role::Admin), json!({"app": f.app, "maxDevices": 1}));
    assert_eq!((st, v["maxDevices"].clone()), (200, json!(1)), "an Admin lowers the ceiling: {v}");
}

/// Sending (and the test send): a shell tab below switch 2 is refused; a
/// person's login gets past the caller check (to the body's own checks).
#[test]
fn shell_tab_push_send_is_refused() {
    let f = fx("shsend");
    switches(&f.ws, true, false);
    let body = json!({"app": f.app, "to": {"guest": "dana"}, "title": "Hi", "body": "Hello"});
    for path in [SEND, TEST] {
        let (st, v, _) = post(path, &shell(&f.ws), body.clone());
        assert_eq!((st, code(&v)), (403, "forbidden"), "{path}: {v}");
        says_ask_a_person(&v);
        let (st, v, _) = post(path, &login(Role::Admin), json!({"app": f.app}));
        assert_eq!(st, 400, "{path} as an Admin is past the caller check: {v}");
    }
}

/// The key check calls Apple and Google: the owner in person only.
#[test]
fn shell_tab_push_check_is_refused() {
    let f = fx("shchk");
    switches(&f.ws, true, true);
    let (st, v, _) = post(CHECK, &shell(&f.ws), json!({"app": f.app}));
    assert_eq!((st, code(&v)), (403, "owner_only"), "{v}");
    says_ask_a_person(&v);
    let (st, v, _) = post(CHECK, &Who::Owner, json!({"app": f.app}));
    assert_ne!(st, 403, "the owner is past the caller check: {v}");
}
