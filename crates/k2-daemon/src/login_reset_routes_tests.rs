//! Reset links (`login_reset_routes`): a bite per rule.

use std::cell::RefCell;

use chrono::{Duration, Utc};
use k2_core::connect_users::{self as cu, Role};
use k2_core::login_reset_links as links;

use super::*;
use crate::test_support::TempHome;
use crate::vault_routes::presence::{fake, LOCAL_AUTH};

const ORIGIN: &str = "https://acme.app.example";

fn add(user: &str, role: Role) {
    cu::add_user(user, "old-password-1").expect("add");
    cu::set_role(user, role).expect("role");
}

fn login(user: &str) -> Maker {
    let role = cu::role_for_user(user).expect("role");
    ok(maker_of(&Who::Login { username: user.into(), role }))
}

fn owner_token() -> Maker {
    ok(maker_of(&Who::Owner))
}

fn ok(r: Result<Maker, CliResponse>) -> Maker {
    match r {
        Ok(m) => m,
        Err(r) => panic!("refused: {} {}", r.status, r.body),
    }
}

fn body_json(r: &CliResponse) -> serde_json::Value {
    serde_json::from_str(&r.body).expect("json")
}

fn code(r: &CliResponse) -> String {
    body_json(r)["error"]["code"].as_str().unwrap_or("").to_string()
}

/// Make a link and return its token (the part after `#`).
fn make_ok(m: &Maker, target: &str, extra: serde_json::Value) -> String {
    let mut b = serde_json::json!({ "username": target });
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            b[k] = v.clone();
        }
    }
    let r = handle_make(m, b.to_string().as_bytes(), Some(ORIGIN), "loopback");
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    let v = body_json(&r);
    let link = v["link"].as_str().expect("link");
    let (base, token) = link.split_once('#').expect("a fragment");
    assert_eq!(base, format!("{ORIGIN}{PAGE}"), "the server's own sign-in address only");
    assert!(links::looks_like_token(token), "{token}");
    token.to_string()
}

fn approve_presence(approve: bool) {
    fake::set(Some(fake::Fake { method: Some(LOCAL_AUTH), approve }));
}

type Notes = RefCell<Vec<(String, Vec<String>)>>;

fn use_link(token: &str, password: &str, notes: &Notes) -> CliResponse {
    let note = |t: &str, _b: &str, l: &[String]| notes.borrow_mut().push((t.to_string(), l.to_vec()));
    handle_use(serde_json::json!({ "token": token, "password": password }).to_string().as_bytes(), "tunnel", &note)
}

/// Only a person: agents' passports and K2 shells, App passes, API keys and
/// no credential are refused; a Member login can't; Owner and Admin can.
#[test]
fn only_a_person_who_is_an_owner_or_admin_makes_one() {
    for who in [Who::Agent { project_id: "p".into(), session_id: "s".into() }, Who::Shell { project_id: "p".into(), session_id: "s".into() }] {
        let r = maker_of(&who).expect_err("refused");
        assert_eq!(code(&r), "person_only");
    }
    for who in [Who::Wrong, Who::Invalid] {
        assert!(maker_of(&who).expect_err("refused").status.starts_with("403"));
    }
    for role in [Role::Member, Role::VoiceChat] {
        assert_eq!(code(&maker_of(&Who::Login { username: "m".into(), role }).expect_err("refused")), "role_required");
    }
    assert_eq!(ok(maker_of(&Who::Login { username: "ada".into(), role: Role::Admin })).role, Role::Admin);
    assert_eq!(owner_token().role, Role::Owner);
}

/// Who may make one for whom: never for an Owner; an Admin never for an
/// Admin. Refused before any presence check.
#[test]
fn no_link_for_an_owner_and_no_admin_for_an_admin() {
    let _home = TempHome::new();
    add("rosa", Role::Owner);
    add("ada", Role::Admin);
    add("abe", Role::Admin);
    add("mia", Role::Member);
    approve_presence(true);
    for (m, target) in [(owner_token(), "rosa"), (login("rosa"), "rosa"), (login("ada"), "rosa"), (login("ada"), "abe")] {
        let r = handle_make(&m, serde_json::json!({ "username": target, "confirmPassword": "old-password-1" }).to_string().as_bytes(), Some(ORIGIN), "loopback");
        assert_eq!(code(&r), "not_allowed", "{} -> {target}: {}", m.label, r.body);
    }
    assert!(links::live(Utc::now()).expect("live").is_empty(), "nothing was made");
    // The allowed ones.
    make_ok(&owner_token(), "ada", serde_json::json!({}));
    make_ok(&login("rosa"), "mia", serde_json::json!({ "confirmPassword": "old-password-1" }));
    make_ok(&login("ada"), "mia", serde_json::json!({ "confirmPassword": "old-password-1" }));
}

/// The maker's presence: the owner token takes this computer's own check
/// (declined: refused); a login types its own password again.
#[test]
fn making_one_needs_the_makers_presence() {
    let _home = TempHome::new();
    add("ada", Role::Admin);
    add("mia", Role::Member);
    approve_presence(false);
    let r = handle_make(&owner_token(), br#"{"username":"mia"}"#, Some(ORIGIN), "loopback");
    assert!(r.status.starts_with("403"), "{} {}", r.status, r.body);
    assert!(links::live(Utc::now()).expect("live").is_empty());
    fake::set(Some(fake::Fake { method: None, approve: false }));
    let r = handle_make(&owner_token(), br#"{"username":"mia"}"#, Some(ORIGIN), "loopback");
    assert!(r.body.contains("vault_presence_required"), "{}", r.body);
    let r = handle_make(&login("ada"), br#"{"username":"mia"}"#, Some(ORIGIN), "loopback");
    assert_eq!(code(&r), "confirm_required");
    let r = handle_make(&login("ada"), br#"{"username":"mia","confirmPassword":"wrong-one-1"}"#, Some(ORIGIN), "loopback");
    assert_eq!(code(&r), "confirm_failed");
    assert!(links::live(Utc::now()).expect("live").is_empty());
    // No sign-in address: no link.
    let r = handle_make(&login("ada"), br#"{"username":"mia","confirmPassword":"old-password-1"}"#, None, "loopback");
    assert_eq!(code(&r), "no_sign_in_address");
}

/// A link: sets the password, signs the login out, audits both sides,
/// notices the login; then it is used up.
#[test]
fn a_link_works_once_and_signs_the_login_out() {
    let _home = TempHome::new();
    add("ada", Role::Admin);
    add("mia", Role::Member);
    let session = cu::create_session("mia");
    let token = make_ok(&login("ada"), "mia", serde_json::json!({ "confirmPassword": "old-password-1" }));
    let notes = Notes::default();
    let r = use_link(&token, "mias-new-password-1", &notes);
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    assert!(cu::verify("mia", "mias-new-password-1"));
    assert!(!cu::must_change_password("mia"), "she chose it: kept");
    assert!(cu::validate_session(&session).is_none(), "signed out");
    assert_eq!(notes.borrow().as_slice(), &[(USED_NOTICE_TITLE.to_string(), vec!["mia".to_string()])]);
    let audit = serde_json::to_string(&k2_core::auth_audit::tail(20).expect("audit")).expect("json");
    assert!(audit.contains("reset-link-made") && audit.contains("reset-link-used") && audit.contains("user:ada"), "{audit}");
    assert!(!audit.contains("mias-new-password-1") && !audit.contains(&token), "{audit}");
    // Reuse.
    let r = use_link(&token, "another-password-2", &notes);
    assert!(r.status.starts_with("401"), "{}", r.body);
    assert!(cu::verify("mia", "mias-new-password-1"));
}

/// Expired, cancelled by a newer link, or never made: the same 401.
#[test]
fn expired_and_cancelled_links_are_refused() {
    let _home = TempHome::new();
    add("mia", Role::Member);
    let notes = Notes::default();
    let old = links::make("mia", "owner-token", Role::Owner, Utc::now() - Duration::minutes(31)).expect("old link");
    let r = use_link(&old.token, "mias-new-password-1", &notes);
    assert!(r.status.starts_with("401"), "expired: {}", r.body);
    let first = links::make("mia", "owner-token", Role::Owner, Utc::now()).expect("first");
    let second = links::make("mia", "owner-token", Role::Owner, Utc::now()).expect("second");
    assert_eq!(second.cancelled, 1);
    assert!(use_link(&first.token, "mias-new-password-1", &notes).status.starts_with("401"), "cancelled");
    assert!(use_link("k2pr_nothing", "mias-new-password-1", &notes).status.starts_with("401"));
    assert!(cu::verify("mia", "old-password-1"), "unchanged");
    assert!(notes.borrow().is_empty());
    // A password the rules refuse doesn't use the link up.
    let r = use_link(&second.token, "short", &notes);
    assert!(r.status.starts_with("400"), "{}", r.body);
    assert!(use_link(&second.token, "mias-new-password-1", &notes).status.starts_with("200"));
}

/// The rules hold when the link is used, not only when it was made: the
/// login became an Owner (or an Admin, for an Admin's link), or the maker
/// was disabled.
#[test]
fn the_rules_are_checked_again_when_the_link_is_used() {
    let _home = TempHome::new();
    add("ada", Role::Admin);
    add("mia", Role::Member);
    add("bo", Role::Member);
    let notes = Notes::default();
    let t = make_ok(&login("ada"), "mia", serde_json::json!({ "confirmPassword": "old-password-1" }));
    cu::set_role("mia", Role::Admin).expect("promote");
    assert!(use_link(&t, "mias-new-password-1", &notes).status.starts_with("401"));
    assert!(cu::verify("mia", "old-password-1"));
    let t = make_ok(&owner_token_approved(), "mia", serde_json::json!({}));
    cu::set_role("mia", Role::Owner).expect("owner");
    assert!(use_link(&t, "mias-new-password-1", &notes).status.starts_with("401"));
    assert!(cu::verify("mia", "old-password-1"));
    let t = make_ok(&login("ada"), "bo", serde_json::json!({ "confirmPassword": "old-password-1" }));
    cu::set_disabled("ada", true).expect("disable");
    assert!(use_link(&t, "bos-new-password-1", &notes).status.starts_with("401"));
    assert!(cu::verify("bo", "old-password-1"));
    assert!(notes.borrow().is_empty());
}

fn owner_token_approved() -> Maker {
    approve_presence(true);
    owner_token()
}

#[test]
fn the_link_points_at_the_sign_in_origin() {
    assert_eq!(origin_of("https://acme.app.k2.dev/").as_deref(), Some("https://acme.app.k2.dev"));
    assert_eq!(origin_of("https://box.example.com/account").as_deref(), Some("https://box.example.com"));
    assert_eq!(origin_of("http://acme.app.k2.dev/"), None);
    assert_eq!(origin_of("https://user@evil/"), None);
    assert_eq!(link_for("https://a.b", "k2pr_x"), "https://a.b/cli/auth/password/link#k2pr_x");
    assert!(is_route(MAKE) && is_route(PAGE) && is_route(USE) && !is_route("/cli/users/set-password"));
    assert!(PAGE_HTML.contains(USE), "the page posts to the use route");
}
