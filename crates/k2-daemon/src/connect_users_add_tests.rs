//! `POST /cli/users/add` and `/cli/users/set-role` (0.47.0, Rosson 12-05):
//! no confirm; the role decides. An Admin adds or makes Members, Voice &
//! Chat only logins and Admins, never an Owner, and never changes an Admin
//! or an Owner. An Owner (the owner token or an Owner login) makes Owners
//! and Admins. Every refusal still comes before the one store write that
//! makes the login at its role (all or nothing, 0.46.20).
//!
//! Bite: put the owner token's computer check back (`owner_login_gate`
//! refusing with no token) → the owner-token adds here answer 403.

use super::*;
use crate::test_support::with_temp_home;
use crate::vault_routes::presence;
use connect_users::Role;

/// This computer's own user check, faked to refuse: nothing here may ask.
struct NoCheck;

impl NoCheck {
    fn new() -> Self {
        presence::fake::set(Some(presence::fake::Fake { method: Some(presence::LOCAL_AUTH), approve: false }));
        NoCheck
    }
}

impl Drop for NoCheck {
    fn drop(&mut self) {
        presence::fake::set(None);
    }
}

fn status(r: &CliResponse) -> u16 {
    r.status[..3].parse().expect("a status code")
}

fn body(r: &CliResponse) -> serde_json::Value {
    serde_json::from_str(&r.body).expect("a JSON answer")
}

fn usernames() -> Vec<String> {
    connect_users::list_users().expect("the login list").into_iter().map(|u| u.username).collect()
}

/// The login store's bytes (a login's row holds its password hash).
fn store() -> String {
    std::fs::read_to_string(connect_users::store_path()).expect("the login store exists")
}

fn add(actor: Role, by_owner_token: bool, user: &str, role: &str) -> CliResponse {
    let b = format!(r#"{{"username":"{user}","password":"login pw 12345","mustChangePassword":false,"role":"{role}"}}"#);
    handle_add_as(actor, by_owner_token, b.as_bytes())
}

#[test]
fn the_owner_token_adds_owners_and_admins_with_no_check() {
    with_temp_home(|| {
        let _c = NoCheck::new();
        for (u, role, want) in [("drillowner", "owner", Role::Owner), ("adam", "admin", Role::Admin), ("plainm", "member", Role::Member)] {
            let r = add(Role::Owner, true, u, role);
            assert_eq!(status(&r), 200, "{u}: {}", r.body);
            assert_eq!(connect_users::role_for_user(u), Some(want), "{u}");
        }
        assert_eq!(presence::fake::last_prompt(), None, "nobody was asked");
        assert!(matches!(connect_users::check_and_record("drillowner", "login pw 12345"), connect_users::LoginOutcome::Ok));
    });
}

#[test]
fn an_owner_login_adds_owners_and_admins() {
    with_temp_home(|| {
        let _c = NoCheck::new();
        for (u, role, want) in [("olga", "owner", Role::Owner), ("alma", "admin", Role::Admin)] {
            let r = add(Role::Owner, false, u, role);
            assert_eq!(status(&r), 200, "{u}: {}", r.body);
            assert_eq!(connect_users::role_for_user(u), Some(want));
        }
        assert_eq!(presence::fake::last_prompt(), None);
    });
}

#[test]
fn an_admin_adds_admins_but_never_an_owner() {
    with_temp_home(|| {
        let _c = NoCheck::new();
        connect_users::add_user("seed", "seed pw 12345").expect("seed");
        // An Admin makes an Admin (0.47.0).
        let r = add(Role::Admin, false, "by_admin_a", "admin");
        assert_eq!(status(&r), 200, "{}", r.body);
        assert_eq!(connect_users::role_for_user("by_admin_a"), Some(Role::Admin));
        // Never an Owner, and nothing is written.
        let before = usernames();
        let r = add(Role::Admin, false, "by_admin_o", "owner");
        assert_eq!((status(&r), body(&r)["error"].as_str()), (403, Some("role_change_not_allowed")), "{}", r.body);
        assert_eq!(usernames(), before, "an Admin's refused owner add made a login");
        assert!(!store().contains("by_admin_o"), "a refused add left a row in the store");
        // Members as before.
        let r = add(Role::Admin, false, "by_admin_m", "member");
        assert_eq!(status(&r), 200, "{}", r.body);
    });
}

#[test]
fn every_refusal_comes_before_any_write() {
    with_temp_home(|| {
        let _c = NoCheck::new();
        connect_users::add_user("taken", "taken pw 12345").expect("taken");
        let before = usernames();
        for b in [
            r#"{"username":"taken","password":"other pw 12345","role":"owner"}"#,
            r#"{"username":"Bad Name!","password":"other pw 12345","role":"owner"}"#,
            r#"{"username":"shorty","password":"x","role":"owner"}"#,
            r#"{"username":"named","password":"other pw 12345","role":"owner","lastName":"<b>x</b>"}"#,
            r#"{"username":"sharer","password":"other pw 12345","role":"owner","shareAgents":["demo"]}"#,
        ] {
            let r = handle_add_as(Role::Owner, true, b.as_bytes());
            assert_eq!(status(&r), 400, "{b}: {}", r.body);
        }
        assert_eq!(usernames(), before);
    });
}

fn set_role(actor: Role, by_owner_token: bool, user: &str, role: &str) -> CliResponse {
    handle_set_role(actor, by_owner_token, format!(r#"{{"username":"{user}","role":"{role}"}}"#).as_bytes())
}

#[test]
fn set_role_follows_the_role_rule_with_no_check() {
    with_temp_home(|| {
        let _c = NoCheck::new();
        for u in ["m1", "m2", "m3", "m4"] {
            connect_users::add_user(u, "user pw 12345").expect("add");
        }
        // Admin makes Admin: OK.
        let r = set_role(Role::Admin, false, "m1", "admin");
        assert_eq!(status(&r), 200, "{}", r.body);
        assert_eq!(connect_users::role_for_user("m1"), Some(Role::Admin));
        // Admin makes Owner: refused.
        let r = set_role(Role::Admin, false, "m2", "owner");
        assert_eq!(status(&r), 403, "{}", r.body);
        assert_eq!(connect_users::role_for_user("m2"), Some(Role::Member));
        // Admin changes an Admin: refused.
        let r = set_role(Role::Admin, false, "m1", "member");
        assert_eq!(status(&r), 403, "{}", r.body);
        // Owner makes Owner and Admin: OK, the owner token and an Owner login alike.
        let r = set_role(Role::Owner, true, "m3", "owner");
        assert_eq!(status(&r), 200, "{}", r.body);
        assert_eq!(connect_users::role_for_user("m3"), Some(Role::Owner));
        let r = set_role(Role::Owner, false, "m4", "admin");
        assert_eq!(status(&r), 200, "{}", r.body);
        assert_eq!(connect_users::role_for_user("m4"), Some(Role::Admin));
        assert_eq!(presence::fake::last_prompt(), None, "nobody was asked");
    });
}
