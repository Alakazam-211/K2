//! The server login on the real route code with a fake root helper: owner
//! only, the switch's confirm per caller, the outside drop-in named, the
//! password kept only in the owner's vault and never in an answer, a log
//! or the audit.

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_root_proto::login::{self, LoginVerb, OnOff};
use k2_vault::{Actor, Kind, SecretStore};
use serde_json::{json, Value};

use super::*;
use crate::agent_sudo::tests::{agent, env, rows, use_host, FakeHost};
use crate::compute_routes::Who;
use crate::permission::actions::held::tests::seed;

fn call(who: &Who, path: &str, body: Value) -> (u16, Value) {
    let r = handle(path, who, true, body.to_string().as_bytes(), &HashMap::new(), "tcp");
    (r.status[..3].parse().expect("status"), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn login_who(role: Role) -> Who {
    Who::Login { username: format!("sl{}", &uuid::Uuid::new_v4().simple().to_string()[..6]), role }
}

/// A K2 shell tab whose own v2 spawn recorded `opener` (`owner`,
/// `login:<username>`); `None`: no opener recorded (a tab open before a
/// daemon restart).
fn shell_opened_by(opener: Option<&str>) -> Who {
    let id = k2_core::session::SessionId::new();
    if let Some(o) = opener {
        crate::session_origin::record_opener(id, o, crate::session_origin::Door::V2Spawn);
    }
    Who::Shell { project_id: "ws-shell".into(), session_id: id.to_string() }
}

/// A shell tab the owner token opened (the owner's own K2 client).
fn shell() -> Who {
    shell_opened_by(Some("owner"))
}

/// A live Connect login at `role`, in the store (a shell tab's opener is
/// looked up there).
fn stored_login(role: Role) -> String {
    let name = format!("sl{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    k2_core::connect_users::add_user(&name, "password123").unwrap_or_else(|e| panic!("add {name}: {e}"));
    k2_core::connect_users::set_role(&name, role).unwrap_or_else(|e| panic!("role {name}: {e}"));
    name
}

fn audit_text() -> String {
    let path = k2_core::paths::k2_home().join("auth-audit.log");
    let mut s = std::fs::read_to_string(&path).unwrap_or_default();
    s.push_str(&serde_json::to_string(&rows(AUDIT_EVENT)).unwrap());
    s
}

#[test]
fn post_only_and_the_changes_are_the_owners_alone() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    for p in POST_ROUTES {
        let r = handle(p, &Who::Owner, false, b"{}", &HashMap::new(), "tcp");
        assert_eq!(r.status, "405 Method Not Allowed", "{p}");
    }
    let ws = seed("sl");
    for who in [agent(&ws), login_who(Role::Member), login_who(Role::Admin)] {
        for (p, body) in [(SETUP, json!({})), (ROTATE, json!({})), (AGENTS_NOPASSWD, json!({ "on": true, "confirm": "yes" })), (AGENTS_NOPASSWD, json!({ "on": false }))] {
            let (s, v) = call(&who, p, body);
            assert_eq!((s, &v["code"]), (403, &json!("owner_only")), "{} {p}: {v}", who.label());
        }
    }
    assert!(h.changes().is_empty(), "nothing changed: {:?}", h.changes());
    // Anyone with a credential reads the status.
    let (s, v) = call(&agent(&ws), STATUS, json!({}));
    assert_eq!((s, &v["nopasswd"], &v["helper"]), (200, &json!("off"), &json!(true)), "{v}");
}

#[test]
fn turning_the_switch_on_needs_the_owners_yes_per_caller() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let vault = crate::vault::ensure_test_vault();
    let (h, _g) = use_host(FakeHost::new());
    // The owner token and a K2 shell tab: the body's yes (the CLI's --yes).
    for who in [Who::Owner, shell()] {
        let n = h.changes().len();
        let (s, v) = call(&who, AGENTS_NOPASSWD, json!({ "on": true }));
        assert_eq!((s, &v["code"]), (403, &json!("confirm_required")), "{v}");
        assert!(v["warning"].as_str().unwrap().contains("full control of this server"), "{v}");
        assert_eq!(h.changes().len(), n, "no yes, no change");
        let (s, v) = call(&who, AGENTS_NOPASSWD, json!({ "on": true, "confirm": "yes" }));
        assert_eq!((s, &v["nopasswd"]), (200, &json!("on")), "{v}");
        assert_eq!(v["warning"], json!(NOPASSWD_WARNING));
        assert_eq!(h.changes().last().map(|c| c.0), Some(LoginVerb::Nopasswd(OnOff::On)));
        let (s, v) = call(&who, AGENTS_NOPASSWD, json!({ "on": false }));
        assert_eq!((s, &v["nopasswd"]), (200, &json!("off")), "{v}");
    }
    let before = h.changes().len();
    // An Owner login: the body's yes is not enough; it takes the fresh owner
    // confirm (its own sign-in password), bound to this switch.
    let owner = login_who(Role::Owner);
    let (s, v) = call(&owner, AGENTS_NOPASSWD, json!({ "on": true, "confirm": "yes", "confirmToken": "not-a-token" }));
    assert_eq!(s, 403, "{v}");
    assert_eq!(v["confirm"]["action"], json!(crate::vault_routes::presence::AGENTS_NOPASSWD), "{v}");
    assert_eq!(h.changes().len(), before, "nothing changed");
    let Who::Login { username, .. } = &owner else { unreachable!() };
    let stamp = Actor::Login { username: username.clone(), role: k2_vault::Role::Owner }.stamp();
    let tok = vault.confirm.mint(crate::vault_routes::presence::AGENTS_NOPASSWD, Some(crate::vault_routes::presence::AGENTS_NOPASSWD_BINDING), &stamp, crate::vault_routes::presence::CONNECT_PASSWORD);
    let (s, v) = call(&owner, AGENTS_NOPASSWD, json!({ "on": true, "confirmToken": tok }));
    assert_eq!((s, &v["nopasswd"]), (200, &json!("on")), "{v}");
    // Every change is a row.
    let changes: Vec<Value> = rows(AUDIT_EVENT).into_iter().filter(|r| r["detail"]["change"] == json!("agents-nopasswd")).collect();
    assert!(changes.len() >= 6, "{changes:?}");
}

#[test]
fn off_names_the_drop_in_k5_never_touches() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    const OUTSIDE: &str = "/etc/sudoers.d/50-k2-customer-sudo";
    h.status.lock().unwrap().nopasswd_outside = vec![OUTSIDE.into()];
    *h.still.lock().unwrap() = vec!["/etc/sudoers".into(), OUTSIDE.into()];
    let (_, v) = call(&Who::Owner, STATUS, json!({}));
    assert_eq!(v["nopasswd"], json!("on-outside"), "{v}");
    let (s, v) = call(&Who::Owner, AGENTS_NOPASSWD, json!({ "on": false }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["stillGrantedBy"], json!(["/etc/sudoers", OUTSIDE]), "the helper's list, each file once: {v}");
    assert!(v["message"].as_str().unwrap().contains(OUTSIDE), "{v}");
    assert_eq!(v["nopasswd"], json!("on-outside"));
    assert_eq!(h.changes(), vec![(LoginVerb::Nopasswd(OnOff::Off), None)], "only K5's own file is asked off");
}

#[test]
fn setup_keeps_the_password_in_the_owners_vault_alone_and_never_shows_it() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let vault = crate::vault::ensure_test_vault();
    let (h, _g) = use_host(FakeHost::new());
    let (s, v) = call(&Who::Owner, SETUP, json!({ "sudoRule": true }));
    assert_eq!((s, &v["newPassword"], &v["inVault"], &v["sudoRule"]), (200, &json!(true), &json!(true), &json!(true)), "{v}");
    let ch = h.changes();
    assert_eq!(ch.len(), 2, "{ch:?}");
    assert_eq!(ch[0].0, LoginVerb::SetPassword);
    let pw = ch[0].1.clone().expect("the password on stdin");
    assert_eq!(pw.len(), PASSWORD_LEN);
    assert!(login::password_ok(&pw) && !pw.contains(':') && !pw.contains(' '), "{pw}");
    assert_eq!(ch[1].0, LoginVerb::SudoRule(OnOff::On));
    let meta = vault.meta(&selector(), &Actor::Owner).expect("kept");
    assert_eq!(meta.kind, Kind::ServerLogin);
    // Idempotent: set and kept, no new password.
    let (s, v) = call(&Who::Owner, SETUP, json!({}));
    assert_eq!((s, &v["newPassword"]), (200, &json!(false)), "{v}");
    assert_eq!(h.changes().len(), 2);
    // Rotate: a new one.
    let (s, v) = call(&shell(), ROTATE, json!({}));
    assert_eq!((s, &v["newPassword"]), (200, &json!(true)), "{v}");
    let ch = h.changes();
    let pw2 = ch[2].1.clone().expect("stdin");
    assert_ne!(pw, pw2);
    // Never in an answer, the audit or the daemon log.
    let mut seen = audit_text();
    seen.push_str(&v.to_string());
    seen.push_str(&std::fs::read_to_string(k2_core::paths::k2_home().join("daemon.log")).unwrap_or_default());
    for p in [&pw, &pw2] {
        assert!(!seen.contains(p.as_str()), "the password leaked");
    }
    let r = rows(AUDIT_EVENT);
    assert!(r.iter().any(|x| x["detail"]["change"] == json!("rotate")), "{r:?}");
}

#[test]
fn the_passwords_are_32_characters_without_colon_or_space() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..200 {
        let p = new_password();
        assert_eq!(p.chars().count(), PASSWORD_LEN);
        assert!(login::password_ok(&p), "{p}");
        assert!(!p.contains(':') && !p.contains(' '), "{p}");
        assert!(seen.insert(p), "a repeat");
    }
}

/// Steward MUST 1: a K2 shell tab is the person who opened it, with that
/// person's role now. A tab an Admin or a Member opened, a tab whose opener
/// was demoted or disabled since, and a tab whose opener isn't known (open
/// before a daemon restart) change nothing, verb by verb. The owner token's
/// tab and a live Owner login's tab are the owner; the Owner login's tab
/// turns the switch on only with that login's fresh owner confirm.
#[test]
fn a_shell_tab_carries_its_openers_role_on_every_change() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let _vault = crate::vault::ensure_test_vault();
    let (h, _g) = use_host(FakeHost::new());
    let admin = stored_login(Role::Admin);
    let member = stored_login(Role::Member);
    let demoted = stored_login(Role::Owner);
    let disabled = stored_login(Role::Owner);
    let owner = stored_login(Role::Owner);
    // Their tabs were opened while they were owners.
    let demoted_tab = shell_opened_by(Some(&format!("login:{demoted}")));
    let disabled_tab = shell_opened_by(Some(&format!("login:{disabled}")));
    k2_core::connect_users::set_role(&demoted, Role::Admin).expect("demote");
    k2_core::connect_users::set_disabled(&disabled, true).expect("disable");
    let verbs = [
        ("setup", SETUP, json!({ "sudoRule": true })),
        ("rotate", ROTATE, json!({})),
        ("agents-nopasswd on", AGENTS_NOPASSWD, json!({ "on": true, "confirm": "yes" })),
        ("agents-nopasswd off", AGENTS_NOPASSWD, json!({ "on": false })),
    ];
    let refused = [
        ("an Admin's tab", shell_opened_by(Some(&format!("login:{admin}")))),
        ("a Member's tab", shell_opened_by(Some(&format!("login:{member}")))),
        ("a demoted owner's tab", demoted_tab),
        ("a disabled owner's tab", disabled_tab),
        ("a removed login's tab", shell_opened_by(Some("login:no-such-login"))),
        ("an unknown opener's tab", shell_opened_by(None)),
        ("a tab with no session id", Who::Shell { project_id: "ws-shell".into(), session_id: String::new() }),
    ];
    for (tab, who) in &refused {
        for (verb, path, body) in &verbs {
            let (s, v) = call(who, path, body.clone());
            assert_eq!((s, &v["code"]), (403, &json!("owner_only")), "{tab} {verb}: {v}");
        }
    }
    let (_, v) = call(&refused[5].1, SETUP, json!({}));
    assert!(v["message"].as_str().unwrap().contains("open a new tab"), "the unknown opener is told how: {v}");
    assert!(h.changes().is_empty(), "nothing changed: {:?}", h.changes());
    let r = rows(AUDIT_EVENT);
    let named = format!("opened-by:login:{admin}");
    assert!(r.iter().any(|x| x.to_string().contains("refused") && x.to_string().contains(&named)), "the refusal names the opener: {r:?}");
    // status is a read: any of them reads it.
    let (s, v) = call(&refused[0].1, STATUS, json!({}));
    assert_eq!((s, &v["helper"]), (200, &json!(true)), "{v}");

    // The owner token's tab: every verb (the switch with its yes).
    let tab = shell();
    for (verb, path, body) in &verbs {
        let (s, v) = call(&tab, path, body.clone());
        assert_eq!(s, 200, "the owner token's tab {verb}: {v}");
    }
    // A live Owner login's tab: setup and rotate; the switch's on needs that
    // login's fresh owner confirm (the body's yes is not enough), off doesn't.
    let tab = shell_opened_by(Some(&format!("login:{owner}")));
    for (verb, path, body) in &verbs[..2] {
        let (s, v) = call(&tab, path, body.clone());
        assert_eq!(s, 200, "an Owner login's tab {verb}: {v}");
    }
    let n = h.changes().len();
    // (A token that isn't one: never this computer's own prompt in a test.)
    let (s, v) = call(&tab, AGENTS_NOPASSWD, json!({ "on": true, "confirm": "yes", "confirmToken": "not-a-token" }));
    assert_eq!(s, 403, "{v}");
    assert_eq!(v["confirm"]["action"], json!(crate::vault_routes::presence::AGENTS_NOPASSWD), "{v}");
    assert_eq!(h.changes().len(), n, "no confirm, no change");
    let (s, v) = call(&tab, AGENTS_NOPASSWD, json!({ "on": false }));
    assert_eq!(s, 200, "{v}");
}

/// The opener rule on its own: only `owner` and a live Owner login.
#[test]
fn shell_owner_is_the_owner_token_or_a_live_owner_login() {
    let owners = |u: &str| u == "olga";
    assert_eq!(shell_owner(Some("owner"), &owners), Ok(Owner::Token));
    assert_eq!(shell_owner(Some("login:olga"), &owners), Ok(Owner::Login("olga".into())));
    for o in ["login:ada", "login:", "olga", "Owner", "owner ", "agent:olga", ""] {
        assert_eq!(shell_owner(Some(o), &owners), Err(""), "{o:?}");
    }
    assert_eq!(shell_owner(None, &owners), Err(SHELL_OPENER_UNKNOWN));
}
