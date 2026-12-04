//! `/auth/v1` over K2 App users (no Postgres needed: the auth door is the
//! user store's).

use serde_json::{json, Value};

use super::super::door::tests::{cfg_for, fx, Fx};
use super::super::door::{self, publishable_key, Ctx, Ingress, SESSION_COOKIE};
use super::super::http::{DoorAnswer, DoorRequest};
use super::*;

/// Set a pass's end in the user store (as time passing would).
fn set_pass_end(pass: &str, at: i64) {
    let id = skin::resolve_skin_token(pass).expect("live").id;
    let c = rusqlite::Connection::open(k2_core::paths::k2_home().join("skin.db")).unwrap();
    assert_eq!(c.execute("UPDATE tokens SET expires_at = ?1 WHERE id = ?2", rusqlite::params![at, id]).unwrap(), 1);
}

#[test]
fn a_pass_that_ends_mid_session_gets_a_clean_refusal_never_a_loop() {
    let f = fx("auth_life");
    skin::set_principal_password(&ann(&f), Some("correct horse 1")).unwrap();
    let pk = publishable_key(&f.svc);
    let lc = ctx(&f, Ingress::Link, |_| {});
    let login = || body(&route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "ann-auth_life@example.com", "password": "correct horse 1"})), &lc));
    // A fresh session's token ends well past supabase-js's refresh window
    // (an hour), and a refresh answers a new token on the same pass.
    let s = login();
    let (token, rt) = (s["access_token"].as_str().unwrap().to_string(), s["refresh_token"].as_str().unwrap().to_string());
    assert!(s["expires_in"].as_i64().unwrap() > REFRESH_MARGIN_SECS, "{s}");
    let r = body(&route(&req("POST", "/auth/v1/token?grant_type=refresh_token", &[("apikey", &pk)], json!({"refresh_token": rt})), &lc));
    assert_eq!(door::unwrap_pass(r["access_token"].as_str().unwrap()), door::unwrap_pass(&token), "the same pass: {r}");
    assert!(r["expires_at"].as_i64().unwrap() >= s["expires_at"].as_i64().unwrap() && r["expires_in"].as_i64().unwrap() <= door::TOKEN_TTL_SECS, "{r}");
    // A pass with no end of its own reads as 2100: never refreshed.
    assert_eq!(door::pass_claims(&f.app, "u", "e", None)["exp"], door::NO_EXPIRY);
    // Inside the refresh window: a clean "sign in again", not the same answer again.
    let pass = door::unwrap_pass(&token).to_string();
    set_pass_end(&pass, now_secs() + 60);
    let a = route(&req("POST", "/auth/v1/token?grant_type=refresh_token", &[("apikey", &pk)], json!({"refresh_token": rt})), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("session_expired")));
    // Past its end: every door says so cleanly (no 500), whatever the
    // wrapped token's own claims still say.
    set_pass_end(&pass, now_secs() - 10);
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &format!("Bearer {token}"))], Value::Null), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("bad_jwt")));
    let a = route(&req("POST", "/auth/v1/token?grant_type=refresh_token", &[("apikey", &pk)], json!({"refresh_token": rt})), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("refresh_token_not_found")));
    let data = DoorRequest { method: "GET".into(), path: "/rest/v1/x".into(), headers: vec![("apikey".into(), pk.clone()), ("authorization".into(), format!("Bearer {token}"))], ..Default::default() };
    match door::resolve(&data, &lc) {
        Err(a) => assert_eq!(a.status, 401),
        Ok(w) => panic!("an ended pass resolved: {w:?}"),
    }
}

fn ctx(f: &Fx, ingress: Ingress, edit: impl FnOnce(&mut super::super::door_config::DoorConfig)) -> Ctx {
    let mut cfg = cfg_for(&f.app, "shop");
    edit(&mut cfg);
    Ctx { cfg, service_id: f.svc.clone(), ingress }
}

fn public() -> Ingress {
    Ingress::Public { visitor: None }
}

fn req(method: &str, target: &str, headers: &[(&str, &str)], body: Value) -> DoorRequest {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    DoorRequest {
        method: method.into(),
        path: path.into(),
        query: query.into(),
        headers: headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())).chain([("host".to_string(), "shop.example".to_string())]).collect(),
        body: if body.is_null() { Vec::new() } else { body.to_string().into_bytes() },
        close: false,
    }
}

fn body(a: &DoorAnswer) -> Value {
    if a.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&a.body).unwrap()
    }
}

fn header<'a>(a: &'a DoorAnswer, n: &str) -> Option<&'a str> {
    a.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str())
}

/// The pass in a Set-Cookie.
fn cookie_pass(a: &DoorAnswer) -> String {
    let c = header(a, "Set-Cookie").unwrap_or_else(|| panic!("no cookie: {:?}", a.headers));
    assert!(c.contains("HttpOnly") && c.contains("Secure") && c.contains("SameSite=Lax"), "{c}");
    c.split(';').next().unwrap().split_once('=').unwrap().1.to_string()
}

fn ann(f: &Fx) -> String {
    skin::list_principals().unwrap().into_iter().find(|p| p.id == f.ann_id).unwrap().username
}

/// Max-Age of the cookie `name` an answer sets.
fn cookie_age(a: &DoorAnswer, name: &str) -> i64 {
    a.headers
        .iter()
        .find(|(k, v)| k.eq_ignore_ascii_case("set-cookie") && v.starts_with(&format!("{name}=")))
        .and_then(|(_, v)| v.split("Max-Age=").nth(1))
        .and_then(|s| s.split(';').next())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or_else(|| panic!("no {name} cookie: {:?}", a.headers))
}

/// Every pass's token says an hour at most (door::TOKEN_TTL_SECS): a device
/// sign-in's pass lives weeks, its token an hour, and the pass keeps its
/// own life. On the public host the JWT cookie lives as the token, the
/// pass cookie as the pass.
#[test]
fn every_token_says_an_hour_at_most_and_the_pass_keeps_its_life() {
    let f = fx("auth_ttl");
    let pk = publishable_key(&f.svc);
    let lc = ctx(&f, Ingress::Link, |_| {});
    let a = route(&req("POST", "/auth/v1/token?grant_type=refresh_token", &[("apikey", &pk)], json!({"refresh_token": f.device_refresh})), &lc);
    assert_eq!(a.status, 200, "{}", body(&a));
    let b = body(&a);
    let now = now_secs();
    assert!(b["expires_in"].as_i64().unwrap() <= door::TOKEN_TTL_SECS, "a device sign-in's token: {b}");
    assert!(b["expires_at"].as_i64().unwrap() <= now + door::TOKEN_TTL_SECS + 1, "{b}");
    let token = b["access_token"].as_str().unwrap();
    let c = door::wrapped_claims(token).unwrap();
    assert!(c["exp"].as_i64().unwrap() - now <= door::TOKEN_TTL_SECS, "the token's own claims say it too: {c}");
    let pass = skin::resolve_skin_token(door::unwrap_pass(token)).unwrap();
    assert!(pass.expires_at.unwrap() - now > door::TOKEN_TTL_SECS, "the pass keeps its own life: {:?}", pass.expires_at);
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &format!("Bearer {token}"))], Value::Null), &lc);
    assert_eq!(a.status, 200, "{}", body(&a));
    // The public host: the pass cookie for the pass's life, the JWT cookie an hour.
    skin::set_principal_password(&ann(&f), Some("correct horse 1")).unwrap();
    let a = route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "ann-auth_ttl@example.com", "password": "correct horse 1"})), &ctx(&f, public(), |_| {}));
    assert_eq!(a.status, 200, "{}", body(&a));
    assert!(cookie_age(&a, JWT_COOKIE) <= door::TOKEN_TTL_SECS, "{:?}", a.headers);
    assert!(cookie_age(&a, SESSION_COOKIE) > door::TOKEN_TTL_SECS, "{:?}", a.headers);
    assert!(body(&a)["expires_in"].as_i64().unwrap() <= door::TOKEN_TTL_SECS);
}

/// A refresh answers a new token with the claims as they are then (an
/// app_metadata change shows in it); a token K2 wrote keeps working until
/// its own exp; an expired one, or one that says it lasts longer, is
/// refused on every door.
#[test]
fn a_refresh_answers_the_claims_as_they_are_now() {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let f = fx("auth_fresh");
    skin::set_principal_password(&ann(&f), Some("correct horse 1")).unwrap();
    let pk = publishable_key(&f.svc);
    let lc = ctx(&f, Ingress::Link, |_| {});
    let s = body(&route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "ann-auth_fresh@example.com", "password": "correct horse 1"})), &lc));
    let (t1, rt) = (s["access_token"].as_str().unwrap().to_string(), s["refresh_token"].as_str().unwrap().to_string());
    let c1 = door::wrapped_claims(&t1).unwrap();
    assert_eq!(c1["sub"], f.ann_id.as_str());
    assert!(c1["app_metadata"].get("role").is_none(), "{c1}");
    skin::compat::set_metadata(&f.svc, &f.ann_id, Some(&json!({"role": "admin"})), None).unwrap();
    let r = body(&route(&req("POST", "/auth/v1/token?grant_type=refresh_token", &[("apikey", &pk)], json!({"refresh_token": rt})), &lc));
    let t2 = r["access_token"].as_str().unwrap().to_string();
    assert_eq!(door::wrapped_claims(&t2).unwrap()["app_metadata"]["role"], "admin", "the refreshed token carries the new app_metadata: {r}");
    let get = |t: &str| route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &format!("Bearer {t}"))], Value::Null), &lc);
    let data = |t: &str| door::resolve(&DoorRequest { method: "GET".into(), path: "/rest/v1/x".into(), headers: vec![("apikey".into(), pk.clone()), ("authorization".into(), format!("Bearer {t}"))], ..Default::default() }, &lc);
    for t in [&t1, &t2] {
        assert_eq!(get(t).status, 200, "a token K2 wrote works until its exp");
        assert!(data(t).is_ok());
    }
    let parts: Vec<&str> = t2.split('.').collect();
    let with_exp = |exp: i64| {
        let mut c = door::wrapped_claims(&t2).unwrap();
        c["exp"] = json!(exp);
        format!("{}.{}.{}", parts[0], b64.encode(c.to_string()), parts[2])
    };
    let expired = with_exp(now_secs() - 1);
    let a = get(&expired);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("bad_jwt")), "{}", body(&a));
    assert!(body(&a)["message"].as_str().unwrap().contains("expired"), "{}", body(&a));
    assert!(data(&expired).is_err());
    let longer = with_exp(now_secs() + 2 * door::TOKEN_TTL_SECS);
    assert_eq!((get(&longer).status, data(&longer).is_err()), (403, true), "a token that says it lasts longer is not one K2 wrote");
    // The same after a restart (K2 remembers no token): a later exp or a
    // future iat with the claims unchanged is still refused.
    door::forget_issued_tokens_for_tests();
    let current = |edit: &dyn Fn(&mut Value)| {
        let pass = skin::resolve_skin_token(door::unwrap_pass(&t2)).unwrap();
        let mut c = door::token_claims(&f.app, &pass);
        edit(&mut c);
        format!("{}.{}.{}", parts[0], b64.encode(c.to_string()), parts[2])
    };
    let fresh = current(&|_| {});
    assert_eq!(get(&fresh).status, 200, "the current claims, within the hour, after a restart");
    let later = current(&|c| c["exp"] = json!(now_secs() + door::TOKEN_TTL_SECS + 600));
    assert_eq!((get(&later).status, data(&later).is_err()), (403, true), "a later exp with the current claims");
    let ahead = current(&|c| c["iat"] = json!(now_secs() + 600));
    assert_eq!((get(&ahead).status, data(&ahead).is_err()), (403, true), "an iat in the future");
}

#[test]
fn sign_in_answers_a_cookie_on_the_public_host_and_the_pass_on_the_link() {
    let f = fx("auth_in");
    skin::set_principal_password(&ann(&f), Some("correct horse 1")).unwrap();
    let pk = publishable_key(&f.svc);
    let login = |c: &Ctx, pw: &str| route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "ann-auth_in@example.com", "password": pw})), c);
    // Public host: the session is the cookie; the JSON holds no token.
    let a = login(&ctx(&f, public(), |_| {}), "correct horse 1");
    assert_eq!(a.status, 200, "{}", body(&a));
    let b = body(&a);
    assert_eq!((b["access_token"].as_str(), b["refresh_token"].as_str(), b["token_type"].as_str()), (Some(""), Some(""), Some("bearer")));
    assert_eq!(b["user"]["id"], f.ann_id.as_str());
    assert_eq!(b["user"]["email"], "ann-auth_in@example.com");
    assert!(b["expires_at"].as_i64().unwrap() > now_secs());
    let pass = cookie_pass(&a);
    assert!(pass.starts_with("k2skn_"));
    assert!(!String::from_utf8_lossy(&a.body).contains("k2skn_"), "no pass in a browser's answer");
    // The link: the pass for server code.
    let a = login(&ctx(&f, Ingress::Link, |_| {}), "correct horse 1");
    let token = body(&a)["access_token"].as_str().unwrap().to_string();
    assert_eq!(token.split('.').count(), 3, "a JWT's shape: supabase-js decodes it in setSession");
    assert!(door::unwrap_pass(&token).starts_with("k2skn_"));
    let claims = door::wrapped_claims(&token).unwrap();
    assert_eq!((claims["sub"].as_str(), claims["role"].as_str()), (Some(f.ann_id.as_str()), Some("authenticated")));
    assert!(claims["exp"].as_i64().unwrap() > now_secs());
    assert!(!body(&a)["refresh_token"].as_str().unwrap().is_empty(), "setSession needs a refresh token");
    let lc = ctx(&f, Ingress::Link, |_| {});
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &format!("Bearer {token}"))], Value::Null), &lc);
    assert_eq!(a.status, 200, "the wrapped pass works: {}", body(&a));
    // Claims someone edited (another sub, an app_metadata K2 never wrote)
    // are refused, so getClaims never reads claims K2 didn't write.
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    for forged in [json!({"sub": "someone-else", "role": "authenticated"}), {
        let mut c = claims.clone();
        c["app_metadata"] = json!({"role": "admin"});
        c
    }] {
        let parts: Vec<&str> = token.split('.').collect();
        let bad = format!("{}.{}.{}", parts[0], b64.encode(forged.to_string()), parts[2]);
        let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &format!("Bearer {bad}"))], Value::Null), &lc);
        assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("bad_jwt")), "{forged}");
        let data = DoorRequest { method: "GET".into(), path: "/rest/v1/x".into(), headers: vec![("apikey".into(), pk.clone()), ("authorization".into(), format!("Bearer {bad}"))], ..Default::default() };
        assert!(door::resolve(&data, &lc).is_err(), "the data door refuses it too");
    }
    // The claims are only a mirror: a real, unedited token whose pass has
    // been revoked is refused by every door (the pass decides, never the claims).
    let other = body(&route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "ann-auth_in@example.com", "password": "correct horse 1"})), &lc))["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let pass_id = skin::resolve_skin_token(door::unwrap_pass(&other)).unwrap().id;
    assert!(skin::revoke_token(&pass_id).unwrap());
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &format!("Bearer {other}"))], Value::Null), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("bad_jwt")), "a revoked pass in a well-formed token");
    let data = DoorRequest { method: "GET".into(), path: "/rest/v1/x".into(), headers: vec![("apikey".into(), pk.clone()), ("authorization".into(), format!("Bearer {other}"))], ..Default::default() };
    assert!(door::resolve(&data, &lc).is_err(), "the data door refuses the revoked pass too");
    // The refresh token gives the same session back while it lives.
    let rt = body(&route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "ann-auth_in@example.com", "password": "correct horse 1"})), &lc))["refresh_token"].as_str().unwrap().to_string();
    let a = route(&req("POST", "/auth/v1/token?grant_type=refresh_token", &[("apikey", &pk)], json!({"refresh_token": rt})), &lc);
    assert_eq!((a.status, body(&a)["user"]["id"].as_str()), (200, Some(f.ann_id.as_str())));
    assert!(header(&a, "Set-Cookie").is_none());
    // A wrong password, and an unknown email: the same answer.
    for (who, pw) in [("ann-auth_in@example.com", "nope nope"), ("nobody@example.com", "x")] {
        let a = route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": who, "password": pw})), &ctx(&f, public(), |_| {}));
        assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("invalid_credentials")));
    }
    // No apikey: refused before anything.
    let a = route(&req("POST", "/auth/v1/token?grant_type=password", &[], json!({})), &ctx(&f, public(), |_| {}));
    assert_eq!(body(&a)["code"], "no_api_key");
}

/// 0.46.20 (S1): the sign-in lockout counts per person and visitor address
/// on the App's public host. One visitor's five wrong passwords lock that
/// visitor (429 with Retry-After), never the person on another address.
#[test]
fn a_visitors_wrong_passwords_lock_that_visitor_only() {
    let f = fx("auth_lockv");
    skin::set_principal_password(&ann(&f), Some("correct horse 1")).unwrap();
    let pk = publishable_key(&f.svc);
    let at = |ip: &str| ctx(&f, Ingress::Public { visitor: Some(ip.parse().unwrap()) }, |_| {});
    let login = |c: &Ctx, pw: &str| route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "ann-auth_lockv@example.com", "password": pw})), c);
    for i in 0..k2_core::signin_guard::PAIR_LIMIT - 1 {
        let a = login(&at("198.51.100.7"), "nope nope");
        assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("invalid_credentials")), "wrong try {i}");
    }
    let a = login(&at("198.51.100.7"), "nope nope");
    assert_eq!((a.status, body(&a)["code"].as_str()), (429, Some("over_request_rate_limit")), "the fifth locks that visitor");
    assert!(header(&a, "Retry-After").is_some_and(|s| s.parse::<i64>().is_ok_and(|n| n > 0)), "{:?}", a.headers);
    let a = login(&at("198.51.100.7"), "correct horse 1");
    assert_eq!(a.status, 429, "the right password from the locked visitor: {}", body(&a));
    let a = login(&at("203.0.113.9"), "correct horse 1");
    assert_eq!(a.status, 200, "another visitor signs in: {}", body(&a));
}

#[test]
fn get_update_and_sign_out_follow_the_session() {
    let f = fx("auth_user");
    let pk = publishable_key(&f.svc);
    let pc = ctx(&f, public(), |_| {});
    let lc = ctx(&f, Ingress::Link, |_| {});
    // Ann has a password of her own (setting it ends her other sessions, so
    // the web session is made after it).
    skin::set_principal_password(&ann(&f), Some("correct horse 1")).unwrap();
    let web = skin::create_app_session_token(&ann(&f), &f.svc).unwrap().raw;
    let cookie = format!("{SESSION_COOKIE}={web}");
    // getUser: the cookie on the public host; a web pass as bearer only on the link.
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Cookie", &cookie)], Value::Null), &pc);
    assert_eq!((a.status, body(&a)["id"].as_str()), (200, Some(f.ann_id.as_str())));
    let web_bearer = format!("Bearer {web}");
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &web_bearer)], Value::Null), &pc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("web_pass_as_bearer")));
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &web_bearer)], Value::Null), &lc);
    assert_eq!(a.status, 200);
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk)], Value::Null), &pc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (401, Some("no_authorization")));
    // updateUser: the person's own password, and their own user_metadata.
    // A new password needs the current one (holding the session is not
    // enough); nothing is written until it is right.
    let put = |b: Value| route(&req("PUT", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &web_bearer)], b), &lc);
    let a = put(json!({"password": "brand new pw", "data": {"tried": true}}));
    assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("reauthentication_needed")), "{}", body(&a));
    let a = put(json!({"password": "brand new pw", "current_password": "not it at all", "data": {"tried": true}}));
    assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("reauthentication_not_valid")), "{}", body(&a));
    assert!(skin::verify_principal_password(&ann(&f), "correct horse 1"), "the password stays");
    assert_eq!(skin::compat::metadata_of(&f.svc, &f.ann_id).unwrap().unwrap().1, json!({}), "and nothing else was written");
    let a = put(json!({"password": "brand new pw", "current_password": "correct horse 1"}));
    assert_eq!(a.status, 200, "{}", body(&a));
    assert!(skin::verify_principal_password(&ann(&f), "brand new pw"));
    assert!(skin::resolve_skin_token(&web).is_some(), "the session that changed it stays");
    // Wrong answers are counted per person (one so far): past the limit,
    // even the right one waits.
    for _ in 1..skin::guard::CURRENT_PASSWORD_LIMIT {
        let a = put(json!({"password": "another pw 1", "current_password": "nope nope"}));
        assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("reauthentication_not_valid")), "{}", body(&a));
    }
    let a = put(json!({"password": "another pw 1", "current_password": "brand new pw"}));
    assert_eq!((a.status, body(&a)["code"].as_str()), (429, Some("over_request_rate_limit")), "{}", body(&a));
    assert!(header(&a, "Retry-After").is_some());
    assert!(skin::verify_principal_password(&ann(&f), "brand new pw"));
    skin::guard::expire_current_password_window(&f.ann_id);
    let a = route(&req("PUT", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &web_bearer)], json!({"data": {"x": 1, "theme": "dark"}})), &lc);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert_eq!(body(&a)["user_metadata"], json!({"x": 1, "theme": "dark"}));
    let a = route(&req("PUT", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &web_bearer)], json!({"data": {"x": null}})), &lc);
    assert_eq!(body(&a)["user_metadata"], json!({"theme": "dark"}), "a null removes the key, as GoTrue does");
    assert_eq!(skin::compat::metadata_of(&f.svc, &f.ann_id).unwrap().unwrap().1, json!({"theme": "dark"}), "the store holds it");
    let a = route(&req("PUT", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &web_bearer)], json!({"data": [1]})), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("validation_failed")));
    // app_metadata is the server key's: a person's own updateUser never
    // writes it, whatever the body says (GoTrue ignores it there too).
    let a = route(
        &req("PUT", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &web_bearer)], json!({"data": {"lang": "fr"}, "app_metadata": {"plan": "pro", "k2_role": "admin"}})),
        &lc,
    );
    assert_eq!(a.status, 200, "{}", body(&a));
    assert!(body(&a)["app_metadata"].get("plan").is_none(), "{}", body(&a));
    assert_ne!(body(&a)["app_metadata"]["k2_role"], "admin", "{}", body(&a));
    assert_eq!(skin::compat::metadata_of(&f.svc, &f.ann_id).unwrap().unwrap(), (json!({}), json!({"theme": "dark", "lang": "fr"})), "only user_metadata moved");
    // A cookie write with no Origin is refused (0.47.0, E5): updateUser
    // answers 403 origin_required and writes nothing; signOut ends nothing
    // (it only clears that caller's cookies, as for any unknown holder).
    let a = route(&req("PUT", "/auth/v1/user", &[("apikey", &pk), ("Cookie", &cookie)], json!({"data": {"no_origin": true}})), &pc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("origin_required")), "{}", body(&a));
    let meta = skin::compat::metadata_of(&f.svc, &f.ann_id).unwrap().unwrap().1;
    assert!(meta.get("no_origin").is_none(), "nothing written: {meta}");
    let a = route(&req("POST", "/auth/v1/logout?scope=local", &[("apikey", &pk), ("Cookie", &cookie)], Value::Null), &pc);
    assert_eq!(a.status, 204);
    assert!(skin::resolve_skin_token(&web).is_some(), "a sign-out with no Origin ends nothing");
    // The pre-0.47.0 name is still read (the legacy window), Origin and all.
    let old = format!("{PLAIN_SESSION_COOKIE}={web}");
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Cookie", &old)], Value::Null), &pc);
    assert_eq!(a.status, 200, "{}", body(&a));
    // signOut (local) from the App's own page: the pass ends; the public
    // host clears both cookies under both names.
    let a = route(&req("POST", "/auth/v1/logout?scope=local", &[("apikey", &pk), ("Cookie", &cookie), ("Origin", "https://shop.example")], Value::Null), &pc);
    assert_eq!(a.status, 204);
    assert!(header(&a, "Set-Cookie").unwrap().contains("Max-Age=0"));
    let cleared: Vec<&str> = a.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")).map(|(_, v)| v.split('=').next().unwrap_or("")).collect();
    assert_eq!(cleared, vec![SESSION_COOKIE, JWT_COOKIE, PLAIN_SESSION_COOKIE, PLAIN_JWT_COOKIE], "{:?}", a.headers);
    assert!(skin::resolve_skin_token(&web).is_none(), "signed out");
}

#[test]
fn admin_needs_the_server_key_and_links_need_their_scope() {
    let f = fx("auth_admin");
    let pk = publishable_key(&f.svc);
    let lc = ctx(&f, Ingress::Link, |_| {});
    let sk = f.service_key.clone();
    let a = route(&req("GET", "/auth/v1/admin/users", &[("apikey", &pk)], Value::Null), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("not_admin")));
    let a = route(&req("GET", "/auth/v1/admin/users", &[("apikey", &sk), ("Authorization", &format!("Bearer {sk}"))], Value::Null), &lc);
    assert_eq!(a.status, 200);
    let users = body(&a)["users"].as_array().unwrap().clone();
    assert!(users.iter().any(|u| u["id"] == f.ann_id.as_str()), "{users:?}");
    assert!(!users.iter().any(|u| u["email"].as_str().is_some_and(|e| e.starts_with("bo-"))), "another App's user never shows");
    assert_eq!(header(&a, "x-total-count"), Some(users.len().to_string().as_str()));
    // Create, read, update (ban), delete.
    let a = route(&req("POST", "/auth/v1/admin/users", &[("apikey", &sk)], json!({"email": "New.Person+x@example.com", "password": "temp pass 123", "email_confirm": true})), &lc);
    assert_eq!(a.status, 200, "{}", body(&a));
    let id = body(&a)["id"].as_str().unwrap().to_string();
    assert_eq!(body(&a)["email"], "new.person+x@example.com");
    let a = route(&req("POST", "/auth/v1/admin/users", &[("apikey", &sk)], json!({"email": "new.person+x@example.com"})), &lc);
    assert_eq!(body(&a)["code"], "email_exists");
    let a = route(&req("GET", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], Value::Null), &lc);
    assert_eq!(body(&a)["id"], id.as_str());
    let a = route(&req("PUT", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], json!({"ban_duration": "876000h"})), &lc);
    assert!(body(&a)["banned_until"].is_string(), "{}", body(&a));
    // The key set that password: the person must change it first.
    let a = route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "new.person+x@example.com", "password": "temp pass 123"})), &lc);
    assert_ne!(a.status, 200, "{}", body(&a));
    // generate_link without the links scope.
    let a = route(&req("POST", "/auth/v1/admin/generate_link", &[("apikey", &sk)], json!({"type": "recovery", "email": "ann-auth_admin@example.com"})), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("links_scope_required")));
    let a = route(&req("DELETE", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], Value::Null), &lc);
    assert_eq!(a.status, 200);
    let a = route(&req("GET", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], Value::Null), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (404, Some("user_not_found")));
}

#[test]
fn a_recovery_link_gives_a_pending_pass_that_only_sets_the_password() {
    let f = fx("auth_link");
    let pk = publishable_key(&f.svc);
    let (_, links_key) = k2_core::api_keys::create_app_key("links", &f.svc, r#"{"scopes":["service","links"]}"#).unwrap();
    // The server key on the public host (allowed here) so the link's host is known.
    let pc = ctx(&f, public(), |c| c.service_key_public = true);
    let lc = ctx(&f, Ingress::Link, |_| {});
    let a = route(
        &req("POST", "/auth/v1/admin/generate_link", &[("apikey", &links_key)], json!({"type": "recovery", "email": "ann-auth_link@example.com", "redirect_to": "https://shop.example/reset"})),
        &pc,
    );
    assert_eq!(a.status, 200, "{}", body(&a));
    let b = body(&a);
    let token = b["hashed_token"].as_str().unwrap().to_string();
    assert!(token.starts_with("k2inv_"));
    assert_eq!(b["verification_type"], "recovery");
    let action = b["action_link"].as_str().unwrap();
    assert!(action.starts_with("https://shop.example/auth/v1/verify?token=k2inv_") && action.contains("type=recovery") && action.contains("redirect_to=https%3A%2F%2Fshop.example%2Freset"), "{action}");
    // verifyOtp on the link: a pending pass, never a session.
    let a = route(&req("POST", "/auth/v1/verify", &[("apikey", &pk)], json!({"type": "recovery", "token_hash": token})), &lc);
    assert_eq!(a.status, 200, "{}", body(&a));
    let pending_pass = body(&a)["access_token"].as_str().unwrap().to_string();
    assert!(door::unwrap_pass(&pending_pass).starts_with(PENDING_PREFIX));
    let bearer = format!("Bearer {pending_pass}");
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &bearer)], Value::Null), &lc);
    assert_eq!(body(&a)["id"], f.ann_id.as_str());
    // The data door refuses it until the password is set.
    let data_req = DoorRequest { method: "GET".into(), path: "/rest/v1/notes".into(), headers: vec![("apikey".into(), pk.clone()), ("authorization".into(), bearer.clone())], ..Default::default() };
    assert!(door::resolve(&data_req, &lc).is_err());
    // Setting the password uses the link and makes the pass a session.
    let a = route(&req("PUT", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &bearer)], json!({"password": "my own pass 9"})), &lc);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert!(skin::verify_principal_password(&ann(&f), "my own pass 9"));
    let w = door::resolve(&data_req, &lc).expect("the upgraded pass works for server code");
    assert_eq!(w.caller.claims["sub"], f.ann_id.as_str());
    assert!(door::resolve(&data_req, &ctx(&f, public(), |_| {})).is_err(), "never as a bearer on the public host");
    // The link is used: verifying it again fails.
    let a = route(&req("POST", "/auth/v1/verify", &[("apikey", &pk)], json!({"type": "recovery", "token_hash": token})), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("otp_expired")));
}

#[test]
fn a_clicked_link_sets_a_cookie_and_redirects_only_inside_the_app() {
    let f = fx("auth_click");
    let pk = publishable_key(&f.svc);
    let (_, links_key) = k2_core::api_keys::create_app_key("links", &f.svc, r#"{"scopes":["service","links"]}"#).unwrap();
    let pc = ctx(&f, public(), |c| c.service_key_public = true);
    let a = route(&req("POST", "/auth/v1/admin/generate_link", &[("apikey", &links_key)], json!({"type": "invite", "email": "ann-auth_click@example.com"})), &pc);
    let token = body(&a)["hashed_token"].as_str().unwrap().to_string();
    let click = |redirect: &str| route(&req("GET", &format!("/auth/v1/verify?token={token}&type=invite&redirect_to={redirect}"), &[("apikey", &pk)], Value::Null), &pc);
    let a = click("https://evil.example/x");
    assert_eq!(a.status, 400);
    let a = click("https://shop.example/welcome");
    assert_eq!((a.status, header(&a, "Location")), (303, Some("https://shop.example/welcome")));
    assert!(cookie_pass(&a).starts_with(PENDING_PREFIX));
    // An unknown token goes back to the page with GoTrue's error fragment.
    let a = route(&req("GET", "/auth/v1/verify?token=k2inv_nope&type=invite&redirect_to=https://shop.example/welcome", &[("apikey", &pk)], Value::Null), &pc);
    assert!(header(&a, "Location").unwrap().contains("#error=access_denied&error_code=otp_expired"));
}

/// `session-bearer-public` is not available in this release: a config
/// built with it on (a row an earlier build stored) still answers as off.
/// The public host's JSON holds no token (sign-in and refresh), and a web
/// session's pass in a JWT's shape is refused as a bearer there, on the
/// auth door and the data door alike.
#[test]
fn session_bearer_public_stored_on_still_answers_as_off() {
    let f = fx("auth_sbp");
    skin::set_principal_password(&ann(&f), Some("correct horse 1")).unwrap();
    let pk = publishable_key(&f.svc);
    let on = ctx(&f, public(), |c| c.session_bearer_public = true);
    let login = |c: &Ctx| route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": "ann-auth_sbp@example.com", "password": "correct horse 1"})), c);
    let a = login(&on);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert_eq!((body(&a)["access_token"].as_str(), body(&a)["refresh_token"].as_str()), (Some(""), Some("")), "{}", body(&a));
    let pass = cookie_pass(&a);
    assert!(pass.starts_with("k2skn_"), "the cookie carries the session");
    let a = route(&req("POST", "/auth/v1/token?grant_type=refresh_token", &[("apikey", &pk)], json!({"refresh_token": pass})), &on);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert_eq!(body(&a)["access_token"].as_str(), Some(""), "a refresh hands nothing out either: {}", body(&a));
    // The link hands server code the pass in a JWT's shape; on the public
    // host it is no bearer.
    let token = body(&login(&ctx(&f, Ingress::Link, |_| {})))["access_token"].as_str().unwrap().to_string();
    assert_eq!(token.split('.').count(), 3, "a JWT's shape: {token}");
    let bearer = format!("Bearer {token}");
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &pk), ("Authorization", &bearer)], Value::Null), &on);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("web_pass_as_bearer")), "{}", body(&a));
    let data = DoorRequest { method: "GET".into(), path: "/rest/v1/x".into(), headers: vec![("apikey".into(), pk.clone()), ("authorization".into(), bearer.clone())], ..Default::default() };
    match door::resolve(&data, &on) {
        Err(a) => assert_eq!((a.status, body(&a)["code"].as_str()), (401, Some("web_pass_as_bearer"))),
        Ok(w) => panic!("a web pass resolved as a bearer on the public host with the switch stored on: {w:?}"),
    }
}

/// GoTrue's admin answer for a user (supabase/auth `models.User`'s JSON, as
/// `auth.admin.createUser` returns it), recorded: the keys supabase-js
/// reads and how metadata merges. There is no live GoTrue in the oracle rig
/// yet; this is the shape to match until there is.
const GOTRUE_ADMIN_USER: &str = r#"{
  "id": "6c3c5c1e-0000-4000-8000-000000000001", "aud": "authenticated", "role": "authenticated",
  "email": "new.person@example.com", "email_confirmed_at": "2026-11-24T10:00:00Z", "phone": "",
  "confirmed_at": "2026-11-24T10:00:00Z", "last_sign_in_at": null,
  "app_metadata": {"provider": "email", "providers": ["email"], "plan": "pro"},
  "user_metadata": {"full_name": "New Person", "theme": "dark"},
  "identities": [], "created_at": "2026-11-24T10:00:00Z", "updated_at": "2026-11-24T10:00:00Z", "is_anonymous": false
}"#;

#[test]
fn admin_users_carry_metadata_as_gotrue_does() {
    let f = fx("auth_meta");
    let pk = publishable_key(&f.svc);
    let lc = ctx(&f, Ingress::Link, |_| {});
    let sk = f.service_key.clone();
    let created = route(
        &req(
            "POST",
            "/auth/v1/admin/users",
            &[("apikey", &sk)],
            json!({"email": "new.person@example.com", "email_confirm": true, "user_metadata": {"full_name": "New Person", "theme": "dark"}, "app_metadata": {"plan": "pro"}}),
        ),
        &lc,
    );
    assert_eq!(created.status, 200, "{}", body(&created));
    let u = body(&created);
    // The oracle: every key GoTrue answers is there, and the metadata is
    // GoTrue's plus K2's own two keys in app_metadata.
    let want: Value = serde_json::from_str(GOTRUE_ADMIN_USER).unwrap();
    for k in want.as_object().unwrap().keys() {
        assert!(u.get(k).is_some(), "GoTrue answers {k}; K2 doesn't: {u}");
    }
    assert_eq!(u["user_metadata"], want["user_metadata"], "{u}");
    let mut am = u["app_metadata"].as_object().unwrap().clone();
    assert_eq!(am.remove("k2_app"), Some(json!(f.app)), "{u}");
    assert!(am.remove("k2_role").is_some(), "{u}");
    assert_eq!(Value::Object(am), want["app_metadata"], "{u}");
    let id = u["id"].as_str().unwrap().to_string();

    // updateUserById merges: a key set, a key sent as null removed, the rest kept.
    let a = route(&req("PUT", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], json!({"user_metadata": {"theme": null, "lang": "fr"}, "app_metadata": {"plan": "team"}})), &lc);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert_eq!(body(&a)["user_metadata"], json!({"full_name": "New Person", "lang": "fr"}));
    assert_eq!(body(&a)["app_metadata"]["plan"], "team");
    let a = route(&req("GET", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], Value::Null), &lc);
    assert_eq!(body(&a)["user_metadata"], json!({"full_name": "New Person", "lang": "fr"}), "getUserById reads the store");
    let a = route(&req("GET", "/auth/v1/admin/users", &[("apikey", &sk)], Value::Null), &lc);
    let listed = body(&a)["users"].as_array().unwrap().iter().find(|x| x["id"] == id.as_str()).cloned().expect("listed");
    assert_eq!(listed["app_metadata"]["plan"], "team", "listUsers too");

    // K2's own keys and non-objects are refused, and a refused create makes nobody.
    let a = route(&req("PUT", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], json!({"app_metadata": {"k2_role": "admin"}})), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (422, Some("validation_failed")));
    let a = route(&req("POST", "/auth/v1/admin/users", &[("apikey", &sk)], json!({"email": "x2@example.com", "user_metadata": "dark"})), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (400, Some("validation_failed")));
    let big = json!({"email": "x3@example.com", "user_metadata": {"blob": "y".repeat(skin::compat::METADATA_MAX_BYTES)}});
    let a = route(&req("POST", "/auth/v1/admin/users", &[("apikey", &sk)], big), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (422, Some("validation_failed")));
    assert!(skin::login_principal_username("x3@example.com").unwrap().is_none(), "a refused create makes nobody");

    // Someone who also belongs elsewhere: their metadata is theirs everywhere.
    skin::insert_chat_grant_for_tests(&f.ann_id).unwrap();
    let a = route(&req("PUT", &format!("/auth/v1/admin/users/{}", f.ann_id), &[("apikey", &sk)], json!({"user_metadata": {"x": 1}})), &lc);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("not_only_this_app")), "{}", body(&a));
    assert_eq!(skin::compat::metadata_of(&f.svc, &f.ann_id).unwrap().unwrap().1, json!({}), "nothing written");

    // The admin routes stay the server key's: a user's session, the
    // publishable key and a key without the service scope are refused.
    let web_bearer = format!("Bearer {}", f.web);
    for (headers, want) in [
        (vec![("apikey", pk.as_str()), ("Authorization", web_bearer.as_str())], (403, "not_admin")),
        (vec![("apikey", pk.as_str())], (403, "not_admin")),
        (vec![("apikey", f.users_key.as_str())], (401, "bad_server_key")),
        (vec![("apikey", f.other_service_key.as_str())], (401, "bad_server_key")),
    ] {
        for (m, path) in [("POST", "/auth/v1/admin/users".to_string()), ("PUT", format!("/auth/v1/admin/users/{id}"))] {
            let a = route(&req(m, &path, &headers, json!({"email": "z@example.com", "user_metadata": {"x": 1}})), &lc);
            assert_eq!((a.status, body(&a)["code"].as_str()), (want.0, Some(want.1)), "{m} {path} {headers:?}");
        }
    }
    assert_eq!(skin::compat::metadata_of(&f.svc, &id).unwrap().unwrap().1, json!({"full_name": "New Person", "lang": "fr"}), "nothing above changed it");
}

/// `app_metadata` is each App's own: a role App A's server key wrote (one
/// A's row rules may trust) never reaches App B once the person joins B:
/// not B's data-door claims, not B's GoTrue user. A keeps it, and B's own
/// write stays B's.
#[test]
fn app_metadata_one_app_wrote_never_reaches_another_app() {
    let f = fx("auth_meta_b");
    let lc = ctx(&f, Ingress::Link, |_| {});
    let a = route(&req("PUT", &format!("/auth/v1/admin/users/{}", f.ann_id), &[("apikey", &f.service_key)], json!({"app_metadata": {"role": "admin"}})), &lc);
    assert_eq!((a.status, body(&a)["app_metadata"]["role"].as_str()), (200, Some("admin")), "{}", body(&a));
    // Ann joins App B, and signs in there.
    skin::create_grant(&skin::SkinGrantWrite {
        subject_kind: "principal".into(),
        subject_id: f.ann_id.clone(),
        kind: "app".into(),
        target_id: f.other_svc.clone(),
        role: None,
        scope: Some("[]".into()),
        created_by: Some("owner".into()),
    })
    .unwrap();
    let b_ctx = Ctx { cfg: cfg_for("cmpo-auth_meta_b", "shop"), service_id: f.other_svc.clone(), ingress: Ingress::Link };
    let b_pass = skin::create_app_session_token(&ann(&f), &f.other_svc).unwrap().raw;
    let data = DoorRequest {
        method: "GET".into(),
        path: "/rest/v1/x".into(),
        headers: vec![("apikey".into(), publishable_key(&f.other_svc)), ("authorization".into(), format!("Bearer {b_pass}"))],
        ..Default::default()
    };
    let w = door::resolve(&data, &b_ctx).unwrap_or_else(|a| panic!("B's door refused Ann: {} {}", a.status, body(&a)));
    assert_eq!(w.caller.claims["sub"], f.ann_id.as_str(), "{:?}", w.caller.claims);
    assert!(w.caller.claims["app_metadata"].get("role").is_none(), "A's role reached B's claims: {:?}", w.caller.claims);
    let a = route(&req("GET", "/auth/v1/user", &[("apikey", &publishable_key(&f.other_svc)), ("Authorization", &format!("Bearer {b_pass}"))], Value::Null), &b_ctx);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert!(body(&a)["app_metadata"].get("role").is_none(), "A's role reached B's getUser: {}", body(&a));
    // A keeps it; B's own write stays B's.
    let a_pass = skin::resolve_skin_token(&f.web).expect("A's pass");
    assert_eq!(door::user_claims(&f.app, &a_pass).expect("A's claims")["app_metadata"]["role"], "admin");
    skin::compat::set_metadata(&f.other_svc, &f.ann_id, Some(&json!({"role": "viewer"})), None).unwrap();
    assert_eq!(door::user_claims(&f.app, &a_pass).expect("A's claims")["app_metadata"]["role"], "admin");
    let w = door::resolve(&data, &b_ctx).unwrap_or_else(|a| panic!("{}", a.status));
    assert_eq!(w.caller.claims["app_metadata"]["role"], "viewer");
}

#[test]
fn a_key_set_password_works_as_given_only_when_the_owner_says_so() {
    let f = fx("auth_asgiven");
    let pk = publishable_key(&f.svc);
    let sk = f.service_key.clone();
    let must = ctx(&f, Ingress::Link, |_| {});
    let given = ctx(&f, Ingress::Link, |c| c.limits.admin_password_as_given = true);
    let sign_in = |email: &str, c: &Ctx| route(&req("POST", "/auth/v1/token?grant_type=password", &[("apikey", &pk)], json!({"email": email, "password": "temp pass 123"})), c);
    // Default: must change first.
    let a = route(&req("POST", "/auth/v1/admin/users", &[("apikey", &sk)], json!({"email": "m@example.com", "password": "temp pass 123"})), &must);
    assert_eq!(a.status, 200, "{}", body(&a));
    let a = sign_in("m@example.com", &must);
    assert_eq!((a.status, body(&a)["code"].as_str()), (403, Some("password_change_required")));
    // as-given: the person signs in with it, as on Supabase.
    let a = route(&req("POST", "/auth/v1/admin/users", &[("apikey", &sk)], json!({"email": "g@example.com", "password": "temp pass 123", "email_confirm": true})), &given);
    assert_eq!(a.status, 200, "{}", body(&a));
    let a = sign_in("g@example.com", &given);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert!(body(&a)["access_token"].as_str().is_some_and(|t| !t.is_empty()));
    // updateUserById's password follows the same switch.
    let id = skin::list_principals().unwrap().into_iter().find(|p| p.email.as_deref() == Some("m@example.com")).unwrap().id;
    let a = route(&req("PUT", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], json!({"password": "temp pass 123"})), &given);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert_eq!(sign_in("m@example.com", &given).status, 200, "updateUserById as-given");
    let a = route(&req("PUT", &format!("/auth/v1/admin/users/{id}"), &[("apikey", &sk)], json!({"password": "temp pass 123"})), &must);
    assert_eq!(a.status, 200, "{}", body(&a));
    assert_eq!(body(&sign_in("m@example.com", &must))["code"], "password_change_required", "and back to must-change");
}

/// Ruling 1: while the window is open a sign-in sets the pre-0.47.0 names
/// too (an App on an older SDK reads only those), host-only like the
/// `__Host-` ones; once it closes, only the `__Host-` names.
#[test]
fn sign_in_sets_the_plain_names_too_only_while_the_window_is_open() {
    let names = |a: &DoorAnswer| -> Vec<String> {
        a.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, v)| {
                let l = v.to_ascii_lowercase();
                assert!(v.contains("; Path=/;") && v.contains("HttpOnly") && v.contains("Secure") && v.contains("SameSite=Lax"), "{v}");
                assert!(!l.contains("domain="), "host-only: {v}");
                v.split('=').next().unwrap_or("").to_string()
            })
            .collect()
    };
    let open = with_cookies_in(DoorAnswer::new(200), Some(("k2skn_p", "a.b.c", 600, 60)), true);
    assert_eq!(names(&open), [SESSION_COOKIE, JWT_COOKIE, PLAIN_SESSION_COOKIE, PLAIN_JWT_COOKIE]);
    assert!(open.headers.iter().any(|(_, v)| v.starts_with("k2_skin_session=k2skn_p;")), "{:?}", open.headers);
    assert!(open.headers.iter().any(|(_, v)| v.starts_with("k2_skin_jwt=a.b.c;")), "{:?}", open.headers);
    let closed = with_cookies_in(DoorAnswer::new(200), Some(("k2skn_p", "a.b.c", 600, 60)), false);
    assert_eq!(names(&closed), [SESSION_COOKIE, JWT_COOKIE]);
}
