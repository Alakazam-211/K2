//! `POST /cli/users/add` is all or nothing (0.46.20). A live drill: an
//! owner add refused at this computer's user check still left the login
//! behind, as a Member with its password set (the add ran, then the role
//! change was refused). The Steward's ruling: every refusal, the user check
//! included, comes before any write, and the login is made at its role in
//! one write.

use super::*;
use crate::test_support::with_temp_home;
use crate::vault_routes::presence;
use connect_users::Role;

/// This computer's own user check, faked for this test thread.
struct Check;

impl Check {
    fn offers(method: Option<&'static str>, approve: bool) -> Self {
        presence::fake::set(Some(presence::fake::Fake { method, approve }));
        Check
    }
}

impl Drop for Check {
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

/// The drill's add: `users add drillowner --role owner --keep-password`.
const DRILL: &[u8] = br#"{"username":"drillowner","password":"drill pw 12345","mustChangePassword":false,"role":"owner"}"#;

#[test]
fn a_refused_owner_add_leaves_no_login_and_no_password() {
    with_temp_home(|| {
        connect_users::add_user("seed", "seed pw 12345").expect("seed");
        let before = usernames();
        {
            // A server with no check of its own for this caller (the drill:
            // the check is a terminal outside K2).
            let _c = Check::offers(None, false);
            let r = handle_add_as(Role::Owner, true, DRILL);
            let v = body(&r);
            assert_eq!((status(&r), v["error"]["code"].as_str()), (403, Some(presence::CODE)), "{v}");
            assert_eq!(v["confirm"]["action"], presence::OWNER_LOGIN, "{v}");
            assert_eq!(v["confirm"]["secretId"], "role:drillowner", "{v}");
        }
        {
            // This computer's prompt, declined.
            let _c = Check::offers(Some(presence::LOCAL_AUTH), false);
            let r = handle_add_as(Role::Owner, true, DRILL);
            assert_eq!((status(&r), body(&r)["error"]["code"].as_str()), (403, Some("confirm_failed")), "{}", r.body);
        }
        assert_eq!(usernames(), before, "a refused owner add made a login");
        assert_eq!(connect_users::role_for_user("drillowner"), None);
        assert!(!store().contains("drillowner"), "a refused owner add left a row (and its password hash) in the store");
        {
            // The same add with the check passed: an Owner from its one write.
            let _c = Check::offers(Some(presence::LOCAL_AUTH), true);
            let r = handle_add_as(Role::Owner, true, DRILL);
            assert_eq!(status(&r), 200, "{}", r.body);
            assert_eq!(body(&r)["role"], "owner");
        }
        assert_eq!(connect_users::role_for_user("drillowner"), Some(Role::Owner));
        assert!(matches!(connect_users::check_and_record("drillowner", "drill pw 12345"), connect_users::LoginOutcome::Ok));
    });
}

#[test]
fn every_other_refusal_comes_before_the_user_check() {
    with_temp_home(|| {
        connect_users::add_user("taken", "taken pw 12345").expect("taken");
        let before = usernames();
        // A declined prompt would answer 403: each of these is a 400 and
        // nobody is asked.
        let _c = Check::offers(Some(presence::LOCAL_AUTH), false);
        for b in [
            r#"{"username":"taken","password":"other pw 12345","role":"owner"}"#,
            r#"{"username":"Bad Name!","password":"other pw 12345","role":"owner"}"#,
            r#"{"username":"shorty","password":"x","role":"owner"}"#,
            r#"{"username":"named","password":"other pw 12345","role":"owner","lastName":"<b>x</b>"}"#,
            r#"{"username":"sharer","password":"other pw 12345","role":"owner","shareAgents":["demo"]}"#,
        ] {
            let r = handle_add_as(Role::Owner, true, b.as_bytes());
            assert_eq!(status(&r), 400, "{b}: {}", r.body);
            assert_eq!(presence::fake::last_prompt(), None, "{b}: the person was asked for an add that is refused");
        }
        assert_eq!(usernames(), before);
    });
}

#[test]
fn an_admin_adds_members_and_voice_chat_only() {
    with_temp_home(|| {
        connect_users::add_user("seed", "seed pw 12345").expect("seed");
        let before = usernames();
        for role in ["admin", "owner"] {
            let b = format!(r#"{{"username":"by_admin_{role}","password":"admin pw 12345","role":"{role}"}}"#);
            let r = handle_add_as(Role::Admin, false, b.as_bytes());
            assert_eq!((status(&r), body(&r)["error"].as_str()), (403, Some("role_change_not_allowed")), "{role}: {}", r.body);
        }
        assert_eq!(usernames(), before, "an Admin's refused add made a login");
        let r = handle_add_as(Role::Admin, false, br#"{"username":"by_admin_m","password":"admin pw 12345"}"#);
        assert_eq!(status(&r), 200, "{}", r.body);
        assert_eq!(connect_users::role_for_user("by_admin_m"), Some(Role::Member));
    });
}

#[test]
fn an_owner_login_s_own_add_needs_no_computer_check() {
    with_temp_home(|| {
        let _c = Check::offers(None, false);
        // An Owner login's own session is a person already (as set-role).
        for (u, role, want) in [("olga", "owner", Role::Owner), ("alma", "admin", Role::Admin)] {
            let b = format!(r#"{{"username":"{u}","password":"login pw 12345","role":"{role}"}}"#);
            let r = handle_add_as(Role::Owner, false, b.as_bytes());
            assert_eq!(status(&r), 200, "{u}: {}", r.body);
            assert_eq!(connect_users::role_for_user(u), Some(want));
        }
        assert_eq!(presence::fake::last_prompt(), None);
    });
}

/// The owner token adding an Admin takes the same check set-role takes to
/// raise a Member to Admin (`admin:<login>`, 0.46.20): without it, refused
/// and nothing written; with it, an Admin from the add's one write.
#[test]
fn an_owner_token_admin_add_takes_set_role_s_check_before_any_write() {
    with_temp_home(|| {
        connect_users::add_user("seed", "seed pw 12345").expect("seed");
        let before = usernames();
        const ADAM: &[u8] = br#"{"username":"adam","password":"adam pw 12345","role":"admin"}"#;
        assert_eq!(owner_check_to_raise(Role::Member, Role::Admin), Some("admin"));
        assert_eq!(owner_check_to_raise(Role::Member, Role::Owner), Some("role"));
        assert_eq!(owner_check_to_raise(Role::Member, Role::VoiceChat), None);
        {
            let _c = Check::offers(None, false);
            let r = handle_add_as(Role::Owner, true, ADAM);
            let v = body(&r);
            assert_eq!((status(&r), v["error"]["code"].as_str()), (403, Some(presence::CODE)), "{v}");
            assert_eq!(v["confirm"]["action"], presence::OWNER_LOGIN, "{v}");
            assert_eq!(v["confirm"]["secretId"], "admin:adam", "{v}");
        }
        {
            let _c = Check::offers(Some(presence::LOCAL_AUTH), false);
            let r = handle_add_as(Role::Owner, true, ADAM);
            assert_eq!((status(&r), body(&r)["error"]["code"].as_str()), (403, Some("confirm_failed")), "{}", r.body);
        }
        assert_eq!(usernames(), before, "a refused admin add made a login");
        assert!(!store().contains("adam"), "a refused admin add left a row (and its password hash) in the store");
        {
            let _c = Check::offers(Some(presence::LOCAL_AUTH), true);
            let r = handle_add_as(Role::Owner, true, ADAM);
            assert_eq!(status(&r), 200, "{}", r.body);
            assert_eq!(body(&r)["role"], "admin");
        }
        assert_eq!(connect_users::role_for_user("adam"), Some(Role::Admin));
    });
}

/// The fact that sets the drill's severity: the owner token makes a Member
/// login with no user check and no person, by design (a Member is no
/// check; agents and K2 terminals never reach the route).
#[test]
fn the_owner_token_adds_a_member_with_no_user_check() {
    with_temp_home(|| {
        let _c = Check::offers(None, false);
        let r = handle_add(br#"{"username":"plainm","password":"plain pw 12345","mustChangePassword":false}"#);
        assert_eq!(status(&r), 200, "{}", r.body);
        assert_eq!(connect_users::role_for_user("plainm"), Some(Role::Member));
        assert_eq!(presence::fake::last_prompt(), None);
    });
}
