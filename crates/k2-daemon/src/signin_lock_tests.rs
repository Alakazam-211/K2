use super::*;
use k2_core::signin_guard::{KNOWN_DEVICE_SECS, LOCK_SECS};

const NOW: i64 = 1_800_000_000;

fn home() -> crate::test_support::TempHome {
    crate::test_support::TempHome::new()
}

#[test]
fn a_known_device_token_names_its_login_and_only_at_its_door() {
    let _h = home();
    let t = mint(Door::Connect, "ada", NOW).expect("a token");
    assert_eq!(verify(Door::Connect, &t, NOW + 10).as_deref(), Some("ada"));
    assert_eq!(verify(Door::App, &t, NOW + 10), None, "another door's token is no proof here");
    // The key is made once, owner-only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(key_path()).expect("key file").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert_eq!(std::fs::read(key_path()).expect("key").len(), 32);
}

#[test]
fn an_old_forged_or_foreign_token_proves_nothing() {
    let _h = home();
    let t = mint(Door::App, "ada", NOW).expect("a token");
    assert_eq!(verify(Door::App, &t, NOW + KNOWN_DEVICE_SECS - 1).as_deref(), Some("ada"), "29 days on: still known");
    assert_eq!(verify(Door::App, &t, NOW + KNOWN_DEVICE_SECS), None, "30 days on: forgotten");
    assert_eq!(verify(Door::App, &t, NOW - 3600), None, "issued in the future");
    // Swap the login name: the signature no longer matches.
    let parts: Vec<&str> = t.split('.').collect();
    assert_eq!(parts.len(), 5, "{t}");
    let forged = format!("{}.{}.{}.{}.{}", parts[0], parts[1], parts[2], URL_SAFE_NO_PAD.encode("owner"), parts[4]);
    assert_eq!(verify(Door::App, &forged, NOW + 10), None, "a renamed token");
    let later = format!("{}.{}.{}.{}.{}", parts[0], NOW + 5, parts[2], parts[3], parts[4]);
    assert_eq!(verify(Door::App, &later, NOW + 10), None, "a re-dated token");
    let bumped = format!("{}.{}.{}.{}.{}", parts[0], parts[1], 7, parts[3], parts[4]);
    assert_eq!(verify(Door::App, &bumped, NOW + 10), None, "a token claiming another epoch");
    assert_eq!(verify(Door::App, "v1.x.y.z", NOW), None);
    assert_eq!(verify(Door::App, "", NOW), None);
    // Another server's key: no proof here.
    std::fs::write(key_path(), [7u8; 32]).expect("another key");
    assert_eq!(verify(Door::App, &t, NOW + 10), None, "signed with another key");
}

/// S5: a password change, an unlock or the login's removal ends every
/// known-device token the login had (its epoch moves on); another login's
/// tokens are untouched.
#[test]
fn a_password_change_unlock_or_removal_ends_the_logins_known_devices() {
    let _h = home();
    let _db = k2_core::db::scoped_for_test();
    let now = guard::now_secs();
    let ada = mint(Door::Connect, "ada", now).expect("a token");
    let bob = mint(Door::Connect, "bob", now).expect("a token");
    assert_eq!(verify(Door::Connect, &ada, now).as_deref(), Some("ada"));
    // An unlock.
    k2_core::connect_users::clear_lockout("ada").expect("unlock");
    assert_eq!(verify(Door::Connect, &ada, now), None, "unlocked: the old token is done");
    assert_eq!(verify(Door::Connect, &bob, now).as_deref(), Some("bob"), "another login keeps its own");
    // A new token works until the password changes.
    k2_core::connect_users::add_user("ada", "password-one-1").expect("add");
    let ada2 = mint(Door::Connect, "ada", now).expect("a token");
    assert_eq!(verify(Door::Connect, &ada2, now).as_deref(), Some("ada"));
    k2_core::connect_users::set_password("ada", "password-two-2").expect("set");
    assert_eq!(verify(Door::Connect, &ada2, now), None, "a new password ends it");
    // And until the login is removed.
    let ada3 = mint(Door::Connect, "ada", now).expect("a token");
    assert_eq!(verify(Door::Connect, &ada3, now).as_deref(), Some("ada"));
    k2_core::connect_users::remove_user("ada").expect("remove");
    assert_eq!(verify(Door::Connect, &ada3, now), None, "a removed login's token is done");
    // App users: an owner's password set and the person's removal.
    k2_core::skin::add_principal("eve").expect("principal");
    k2_core::skin::set_principal_password("eve", Some("right-password-1")).expect("pw");
    let eve = mint(Door::App, "eve", now).expect("a token");
    assert_eq!(verify(Door::App, &eve, now).as_deref(), Some("eve"));
    k2_core::skin::set_principal_password("eve", Some("other-password-2")).expect("pw");
    assert_eq!(verify(Door::App, &eve, now), None, "an App user's new password ends it");
    let eve2 = mint(Door::App, "eve", now).expect("a token");
    assert!(k2_core::skin::remove_principal("eve").expect("remove"));
    assert_eq!(verify(Door::App, &eve2, now), None, "a removed App user's token is done");
    // An unreadable ledger proves nothing.
    std::fs::write(guard::store_path(), b"{junk").expect("break the ledger");
    assert_eq!(verify(Door::Connect, &bob, now), None);
}

#[test]
fn verify_never_makes_a_key() {
    let _h = home();
    assert!(!key_path().exists());
    assert_eq!(verify(Door::Connect, "v1.1800000000.0.YWRh.AAAA", NOW), None);
    assert!(!key_path().exists(), "checking a cookie made no key");
}

#[test]
fn known_for_reads_the_doors_cookie_among_others() {
    let _h = home();
    let now = guard::now_secs();
    let t = mint(Door::Connect, "ada", now).expect("token");
    let headers = format!("Host: x\r\nCookie: a=1; {CONNECT_COOKIE}=junk; {CONNECT_COOKIE}={t}; b=2\r\n");
    assert_eq!(known_for(Door::Connect, &headers).as_deref(), Some("ada"), "the valid one of two");
    assert_eq!(known_for(Door::App, &headers), None, "the App door reads its own cookie only");
    assert_eq!(known_for(Door::Connect, "Host: x\r\n"), None);
    // A header the visitor writes that isn't the cookie never counts.
    let spoof = format!("X-K2-Known-Device: {t}\r\nX-Forwarded-For: 1.2.3.4\r\n");
    assert_eq!(known_for(Door::Connect, &spoof), None);
}

/// E5 (0.47.0): over https every sign-in cookie is `__Host-` named and
/// `Secure` with no `Domain`; the known-device cookie is read under either
/// name (it is signed for one login, so its name proves nothing).
#[test]
fn over_https_the_sign_in_cookies_are_host_only() {
    let _h = home();
    let ok = CliResponse::ok_json(serde_json::json!({ "token": "abc123", "username": "ada" }).to_string());
    let web = connect_login_headers(&ok, true, true);
    assert!(web.contains("Set-Cookie: __Host-k2_session=abc123;"), "{web}");
    assert!(web.contains(&format!("Set-Cookie: {CONNECT_COOKIE}=v1.")), "{web}");
    assert!(CONNECT_COOKIE.starts_with("__Host-") && APP_COOKIE.starts_with("__Host-"));
    for line in web.lines() {
        assert!(line.contains("; Secure") && line.contains("Path=/;"), "{line}");
        assert!(!line.to_ascii_lowercase().contains("domain"), "{line}");
    }
    assert!(!web.contains("Set-Cookie: k2_session=") && !web.contains(&format!("Set-Cookie: {PLAIN_CONNECT_COOKIE}=")), "{web}");
    let now = guard::now_secs();
    let t = mint(Door::Connect, "ada", now).expect("token");
    for name in [CONNECT_COOKIE, PLAIN_CONNECT_COOKIE] {
        assert_eq!(known_for(Door::Connect, &format!("Host: x\r\nCookie: {name}={t}\r\n")).as_deref(), Some("ada"), "{name}");
    }
    let app = app_login_headers(
        &crate::skin_routes::SkinLoginReply { response: CliResponse::ok_json("{}".to_string()), token: Some("k2skn_abc".into()), location: None, retry_after: None },
        Some("ada"),
        true,
    );
    assert!(app.contains("Set-Cookie: __Host-k2_skin_session=k2skn_abc;") && app.contains("; Secure"), "{app}");
}

#[test]
fn the_cookie_line_is_http_only_and_lasts_thirty_days() {
    let _h = home();
    let line = set_cookie_line(Door::App, "ada", true);
    assert!(line.starts_with(&format!("Set-Cookie: {APP_COOKIE}=v1.")), "{line}");
    for want in ["HttpOnly", "SameSite=Strict", "Path=/", &format!("Max-Age={KNOWN_DEVICE_SECS}"), "Secure"] {
        assert!(line.contains(want), "{want} missing: {line}");
    }
    assert!(line.ends_with("\r\n"), "{line:?}");
    assert!(!set_cookie_line(Door::Connect, "ada", false).contains("Secure"));
}

#[test]
fn the_locked_answer_is_structured_and_carries_retry_after() {
    let r = connect_locked(LOCK_SECS);
    assert_eq!(r.status, "423 Locked");
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["error"], "Too many tries. Try again in 15 minutes.");
    assert_eq!(v["code"], LOCKED_CODE);
    assert_eq!(v["retryAfterSecs"], LOCK_SECS);
    assert_eq!(v.as_object().map(|o| o.len()), Some(3), "{v}");
    assert_eq!(reply_retry_after(&r), Some(LOCK_SECS));
    let extra = connect_login_headers(&r, true, true);
    assert_eq!(extra, format!("Retry-After: {LOCK_SECS}\r\n"), "a lock sets no cookie");
    let v: serde_json::Value = serde_json::from_str(&connect_locked(61).body).expect("json");
    assert_eq!(v["error"], "Too many tries. Try again in 2 minutes.");
}

#[test]
fn a_successful_connect_login_sets_the_session_and_known_device_cookies() {
    let _h = home();
    let ok = CliResponse::ok_json(serde_json::json!({ "token": "abc123", "username": "ada" }).to_string());
    let web = connect_login_headers(&ok, true, false);
    assert!(web.contains("Set-Cookie: k2_session=abc123;"), "{web}");
    assert!(web.contains(&format!("Set-Cookie: {PLAIN_CONNECT_COOKIE}=v1.")), "{web}");
    assert!(!web.contains("Retry-After"), "{web}");
    let api = connect_login_headers(&ok, false, false);
    assert_eq!(api, "", "an API client gets no cookie at all");
    // The cookie it set proves exactly that login.
    let token = web.split(&format!("{PLAIN_CONNECT_COOKIE}=")).nth(1).and_then(|r| r.split(';').next()).expect("token");
    assert_eq!(verify(Door::Connect, token, guard::now_secs()).as_deref(), Some("ada"));
    // A 401 sets nothing.
    let bad = CliResponse { status: "401 Unauthorized", content_type: "application/json", body: r#"{"error":"invalid username or password"}"#.into() };
    assert_eq!(connect_login_headers(&bad, true, false), "");
}

#[test]
fn an_app_login_counts_on_the_vouched_address_or_the_apps_own_visitor() {
    let v: std::net::IpAddr = "198.51.100.7".parse().expect("ip");
    assert_eq!(app_client_key(Some("203.0.113.9"), None, None).as_deref(), Some("203.0.113.9"));
    assert_eq!(app_client_key(Some("203.0.113.9"), None, Some(v)).as_deref(), Some("203.0.113.9"), "off a link a visitor header is never the key");
    assert_eq!(app_client_key(None, None, None), None);
    assert_eq!(app_client_key(Some("-"), None, None), None);
    assert_eq!(app_client_key(None, Some("svc-a"), Some(v)).as_deref(), Some("app:svc-a/198.51.100.7"), "scoped to the App");
    assert_eq!(app_client_key(None, Some("svc-a"), None), None);
    let v6: std::net::IpAddr = "2001:db8:1:2::9".parse().expect("ip");
    assert_eq!(app_client_key(None, Some("svc-a"), Some(v6)).as_deref(), Some("app:svc-a/2001:db8:1:2::/64"));
}
