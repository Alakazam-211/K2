//! 0.47.5: the proof for turning an Admin Agent on (Kessel's setup line)
//! with the owner token on a computer with no check of its own (a fresh
//! Linux server). There the first-run form makes the person's own Admin
//! login and links it as the owner (`ownerAccounts`): that account's
//! password confirms. With no such account there is no proof at all, and
//! the answer says so plainly (a 409 with no `confirm` to ask with). A Mac
//! keeps Touch ID.

use k2_core::connect_users::{self as cu, Role as R};
use serde_json::{json, Value};

use super::fixture_tests::*;
use super::{check, routes, setup};
use crate::sidecar_routes::Caller;
use crate::vault::actor::{Channel, VaultCaller};
use crate::vault_routes::presence;

const PW: &str = "a long password 1";

/// The owner token, as the desktop app on the server sends it.
fn owner() -> VaultCaller {
    VaultCaller { actor: k2_vault::Actor::Owner, channel: Channel::Plain, session_id: None }
}

/// This computer offers no check of its own (a Linux server), until dropped.
struct NoOsCheck;

impl NoOsCheck {
    fn new() -> Self {
        presence::fake::set(Some(presence::fake::Fake { method: None, approve: false }));
        NoOsCheck
    }
}

impl Drop for NoOsCheck {
    fn drop(&mut self) {
        presence::fake::set(None);
    }
}

/// What the first-run "Create your admin user" form leaves: an Admin login
/// linked as the owner's own account.
fn own_account(name: &str) {
    login(name, R::Admin);
    k2_core::app_settings::update(json!({ "ownerAccounts": [name] })).expect("link");
}

fn finish(v: &k2_vault::LocalVault, user: Option<&str>, pw: &str) -> Result<String, k2_vault::VaultError> {
    check::reset_for_tests();
    presence::finish(v, &owner(), presence::ADMIN_AGENTS, Some(setup::SETUP_BINDING), presence::OWNER_LOGIN_PASSWORD, user, Some(pw), "test")
}

/// Linux, no user check: the owner's own linked account's password is the
/// proof (and nothing else is: an Admin who isn't linked, a Member who is).
/// With no account at all, a plain 409 the sheet can show, with nothing to
/// ask. Bite: drop the `ownerAccounts` branch in `presence::methods` and
/// the first `available` assert goes red.
#[test]
fn linux_with_no_user_check_takes_the_owners_own_account_password() {
    let _e = env();
    let _on = k2_core::admin_agent::prereqs::forced::set(true);
    let _no = NoOsCheck::new();
    check::reset_for_tests();
    let (_d, v) = test_vault();

    // Nothing to confirm with yet: no proof, said plainly, never asked.
    assert!(presence::methods(&owner(), presence::ADMIN_AGENTS).is_empty());
    assert_eq!(routes::kessel_confirm_available(&Caller::Owner), Some(false));
    let (status, step) = routes::kessel_confirm(&Caller::Owner, None).expect_err("no proof");
    assert_eq!((status, step["error"]["code"].as_str()), (409, Some(presence::CODE)), "{step}");
    assert_eq!(step["confirm"], Value::Null, "nothing to ask with: {step}");
    let hint = step["error"]["hint"].as_str().expect("hint");
    assert!(hint.contains("no way to yet") && hint.contains("Admin Access") && !hint.contains("none is available"), "{hint}");

    // An Admin login that isn't the owner's, and a linked Member: still none.
    login("bob", R::Admin);
    login("carol", R::Member);
    k2_core::app_settings::update(json!({ "ownerAccounts": ["carol"] })).expect("link a member");
    assert!(presence::methods(&owner(), presence::ADMIN_AGENTS).is_empty(), "a Member is never the owner's proof");

    // The first-run form's account: its password is the proof.
    own_account("alice");
    assert_eq!(presence::methods(&owner(), presence::ADMIN_AGENTS), vec![presence::OWNER_LOGIN_PASSWORD]);
    assert_eq!(routes::kessel_confirm_available(&Caller::Owner), Some(true));
    let (status, step) = routes::kessel_confirm(&Caller::Owner, None).expect_err("asks first");
    assert_eq!(status, 403, "{step}");
    assert_eq!(step["confirm"]["action"], presence::ADMIN_AGENTS, "the sheet asks with it: {step}");
    let start = presence::start(&owner(), presence::ADMIN_AGENTS, Some(setup::SETUP_BINDING)).expect("start");
    assert_eq!(start["methods"], json!([presence::OWNER_LOGIN_PASSWORD]), "{start}");
    assert_eq!(start["login"], json!("alice"), "the sheet names the account: {start}");
    let t = finish(&v, None, PW).expect("the owner's own account's password");
    presence::admin_agent_change_on(Some(v.as_ref()), &owner(), presence::ADMIN_AGENTS, setup::SETUP_BINDING, Some(&t), "test").expect("confirmed");

    // Another Admin's password is never the owner's proof.
    let err = finish(&v, Some("bob"), PW).expect_err("bob isn't the owner");
    assert_eq!(err.code, "confirm_failed", "{err:?}");

    // Only the Admin Agent steps take the linked account: the other owner
    // steps keep their own rules.
    assert!(presence::methods(&owner(), presence::AGENTS_NOPASSWD).is_empty(), "sudo for agents is not widened");
    assert!(presence::methods(&owner(), presence::PASSWORD_SET).is_empty(), "the vault's first password is not widened");

    // An Owner login is still its own proof (its own password).
    cu::add_user("dana", PW).expect("dana");
    cu::set_role("dana", R::Owner).expect("owner");
    assert_eq!(routes::kessel_confirm_available(&Caller::Login { username: "dana".into() }), Some(true));
    // An Admin making Kessel: the line isn't theirs.
    assert_eq!(routes::kessel_confirm_available(&Caller::Login { username: "bob".into() }), None);
    check::reset_for_tests();
}

/// A wrong password is refused, and enough of them lock the check as a
/// sign-in locks (then even the right one waits). Bite: accept any
/// password in `owner_login_check` and the first refusal goes red.
#[test]
fn a_wrong_password_is_refused_and_locks_out_as_a_sign_in_does() {
    let _e = env();
    let _on = k2_core::admin_agent::prereqs::forced::set(true);
    let _no = NoOsCheck::new();
    let (_d, v) = test_vault();
    own_account("alice");
    let err = finish(&v, None, "not my password!").expect_err("wrong");
    assert_eq!(err.code, "confirm_failed", "{err:?}");
    let mut locked = false;
    for _ in 0..(cu::LOCKOUT_THRESHOLD as usize + 10) {
        let e = finish(&v, None, "not my password!").expect_err("wrong");
        if e.code == "confirm_locked" {
            assert_eq!(e.status, 429, "{e:?}");
            locked = true;
            break;
        }
        assert_eq!(e.code, "confirm_failed", "{e:?}");
    }
    assert!(locked, "misses lock the check");
    let err = finish(&v, None, PW).expect_err("locked, even the right password");
    assert_eq!(err.code, "confirm_locked", "{err:?}");
    check::reset_for_tests();
}

/// A Mac keeps its own check: with an owner account linked, the owner token
/// is still asked Touch ID / the Mac's password right away, and never a
/// login's password.
#[test]
fn a_mac_keeps_touch_id_and_takes_no_account_password() {
    let _e = env();
    let _on = k2_core::admin_agent::prereqs::forced::set(true);
    let _c = Check::offers(true);
    check::reset_for_tests();
    let (_d, v) = test_vault();
    own_account("alice");
    assert_eq!(presence::methods(&owner(), presence::ADMIN_AGENTS), vec![presence::LOCAL_AUTH]);
    assert_eq!(routes::kessel_confirm_available(&Caller::Owner), Some(true));
    presence::admin_agent_change_on(Some(v.as_ref()), &owner(), presence::ADMIN_AGENTS, setup::SETUP_BINDING, None, "test").expect("Touch ID");
    let p = presence::fake::last_prompt().expect("this computer's own prompt");
    assert!(p.contains("manage your other agents' permissions"), "{p}");
    let err = finish(&v, None, PW).expect_err("no password method on a Mac");
    assert_eq!(err.code, "bad_method", "{err:?}");
    check::reset_for_tests();
}
