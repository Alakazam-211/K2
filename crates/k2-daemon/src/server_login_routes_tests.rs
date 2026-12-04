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

fn shell() -> Who {
    Who::Shell { project_id: "ws-shell".into(), session_id: "sess-shell".into() }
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
