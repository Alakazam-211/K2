//! S1 against the S7 mock provider: the good path (RS256 and ES256), then
//! each check refusing what it should: bad `iss`, `aud`, `azp`, nonce,
//! `alg: none`, HS256, a key of the wrong type, a bad signature, expiry and
//! the skew edges, `iat`, `nbf`, key rotation, unavailable keys, state,
//! attempt reuse and age, discovery, and the mix-up cases (RFC 9207 `iss`,
//! a second issuer's token and key, another connection's attempt).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

use super::mock_op::{self, MockKey, MockNet, MockOp};
use super::*;

const ISS: &str = "https://idp.example.test/tenant-a";
const ISS_OTHER: &str = "https://other-idp.example.test";
const CLIENT: &str = "client-a";
const NOW: i64 = 1_790_000_000;

fn cfg() -> RpConfig {
    RpConfig {
        id: "conn-a".into(),
        issuer: ISS.into(),
        client_id: CLIENT.into(),
        client_secret: None,
        redirect_uri: "https://box.example.test/cli/auth/sso/callback".into(),
        scopes: vec!["openid".into(), "email".into(), "profile".into()],
        algs: vec!["RS256".into(), "ES256".into()],
    }
}

struct World {
    op: Arc<MockOp>,
    other: Arc<MockOp>,
    net: MockNet,
    keys: JwksCache,
    meta: ProviderMeta,
}

fn world() -> World {
    let op = MockOp::new(ISS, &[MockKey::rsa_a(), MockKey::ec_a()]);
    let other = MockOp::new(ISS_OTHER, &[MockKey::rsa_other()]);
    let net = MockNet::new(&[op.clone(), other.clone()]);
    let meta = discover(&net, &cfg()).expect("discovery");
    World { op, other, net, keys: JwksCache::new(), meta }
}

/// Start a sign-in and return the attempt.
fn attempt(w: &World) -> Attempt {
    start(&cfg(), &w.meta, NOW).expect("start").attempt
}

/// The claims of a good token for `a`.
fn good(w: &World, a: &Attempt) -> Map<String, Value> {
    w.op.claims(CLIENT, &a.nonce, NOW)
}

fn verify(w: &World, a: &Attempt, token: &str) -> Result<IdClaims, RpError> {
    verify_id_token(&w.net, &cfg(), &w.meta, &w.keys, a, token, NOW)
}

fn with(mut c: Map<String, Value>, k: &str, v: Value) -> Map<String, Value> {
    if v.is_null() {
        c.remove(k);
    } else {
        c.insert(k.into(), v);
    }
    c
}

// ── the good path ────────────────────────────────────────────────────

#[test]
fn full_flow_rs256_with_pkce_state_nonce_and_iss() {
    let w = world();
    let req = start(&cfg(), &w.meta, NOW).expect("start");
    let u = url::Url::parse(&req.url).expect("url");
    let q: std::collections::HashMap<String, String> = u.query_pairs().into_owned().collect();
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], CLIENT);
    assert_eq!(q["redirect_uri"], cfg().redirect_uri);
    assert_eq!(q["state"], *req.attempt.state);
    assert_eq!(q["nonce"], *req.attempt.nonce);
    assert_eq!(q["code_challenge"], pkce_challenge(&req.attempt.verifier));
    assert_eq!(q["code_challenge"].len(), 43);
    assert!((43..=128).contains(&req.attempt.verifier.len()));
    assert!(!req.url.contains(req.attempt.verifier.as_str()), "the verifier stays on the server");
    assert_eq!(req.attempt.state.len(), 43, "32 random bytes");
    assert!(!format!("{:?}", req.attempt).contains(req.attempt.state.as_str()), "Debug hides state");

    let token = mock_op::sign(&MockKey::rsa_a(), &w.op.claims(CLIENT, &req.attempt.nonce, NOW));
    let code = w.op.authorize(&req.url, token);
    let attempts = Attempts::new();
    let state = req.attempt.state.to_string();
    attempts.put(req.attempt, NOW);
    let a = attempts.take(&state).expect("the attempt");
    assert!(attempts.take(&state).is_none(), "an attempt is given out once");
    let p = CallbackParams { code: Some(code), state: Some(state), iss: Some(ISS.into()), error: None };
    let code = check_callback(&a, &w.meta, &p, NOW + 5).expect("callback");
    let claims = redeem(&w.net, &cfg(), &w.meta, &w.keys, &a, &code, NOW + 5).expect("redeem");
    assert_eq!(claims.issuer, ISS);
    assert_eq!(claims.subject, "00u-alice");
    assert_eq!(claims.email.as_deref(), Some("alice@example.test"));
    assert!(claims.email_verified);
    assert_eq!(claims.amr, vec!["pwd".to_string(), "mfa".to_string()]);
    let tr = w.op.last_token_request.lock().clone().expect("a token request");
    assert_eq!(tr.form.get("code_verifier").map(String::as_str), Some(a.verifier.as_str()));
    assert_eq!(tr.form.get("client_id").map(String::as_str), Some(CLIENT), "a public client names itself");
    assert!(tr.basic.is_none());
    // The code is used up at the provider: a second redeem fails there.
    assert!(matches!(redeem(&w.net, &cfg(), &w.meta, &w.keys, &a, &code, NOW + 6), Err(RpError::Fetch(_))));
}

#[test]
fn es256_tokens_verify() {
    let w = world();
    let a = attempt(&w);
    let t = mock_op::sign(&MockKey::ec_a(), &good(&w, &a));
    assert_eq!(verify(&w, &a, &t).expect("ES256").subject, "00u-alice");
}

#[test]
fn a_confidential_client_uses_basic_and_hides_its_secret() {
    let w = world();
    let mut c = cfg();
    c.client_secret = Some(Zeroizing::new("s3cret-value".into()));
    assert!(!format!("{c:?}").contains("s3cret-value"), "Debug hides the secret");
    let req = start(&c, &w.meta, NOW).expect("start");
    let token = mock_op::sign(&MockKey::rsa_a(), &w.op.claims(CLIENT, &req.attempt.nonce, NOW));
    let code = w.op.authorize(&req.url, token);
    redeem(&w.net, &c, &w.meta, &w.keys, &req.attempt, &code, NOW).expect("redeem");
    let tr = w.op.last_token_request.lock().clone().expect("request");
    assert_eq!(tr.basic, Some((CLIENT.to_string(), "s3cret-value".to_string())));
    assert!(!tr.form.contains_key("client_id") && !tr.form.contains_key("client_secret"));
}

#[test]
fn a_wrong_verifier_is_refused_by_the_provider() {
    let w = world();
    let req = start(&cfg(), &w.meta, NOW).expect("start");
    let token = mock_op::sign(&MockKey::rsa_a(), &w.op.claims(CLIENT, &req.attempt.nonce, NOW));
    let code = w.op.authorize(&req.url, token);
    let mut a = req.attempt;
    a.verifier = Zeroizing::new("x".repeat(43));
    assert!(matches!(redeem(&w.net, &cfg(), &w.meta, &w.keys, &a, &code, NOW), Err(RpError::Fetch(_))));
}

// ── ID-token checks ──────────────────────────────────────────────────

#[test]
fn bad_iss_is_refused() {
    let w = world();
    let a = attempt(&w);
    for iss in [json!("https://idp.example.test/tenant-b"), json!(format!("{ISS}/")), json!(ISS_OTHER), Value::Null] {
        let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "iss", iss.clone()));
        assert_eq!(verify(&w, &a, &t), Err(RpError::WrongIssuer), "iss {iss}");
    }
}

#[test]
fn bad_aud_and_azp_are_refused() {
    let w = world();
    let a = attempt(&w);
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "aud", json!("client-b")));
    assert_eq!(verify(&w, &a, &t), Err(RpError::WrongAudience));
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "aud", Value::Null));
    assert_eq!(verify(&w, &a, &t), Err(RpError::WrongAudience));
    // Several audiences: azp must name us.
    let multi = with(good(&w, &a), "aud", json!([CLIENT, "client-b"]));
    let t = mock_op::sign(&MockKey::rsa_a(), &multi);
    assert_eq!(verify(&w, &a, &t), Err(RpError::WrongAzp));
    let t = mock_op::sign(&MockKey::rsa_a(), &with(multi.clone(), "azp", json!("client-b")));
    assert_eq!(verify(&w, &a, &t), Err(RpError::WrongAzp));
    let t = mock_op::sign(&MockKey::rsa_a(), &with(multi, "azp", json!(CLIENT)));
    assert!(verify(&w, &a, &t).is_ok());
    // One audience, a stray azp.
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "azp", json!("client-b")));
    assert_eq!(verify(&w, &a, &t), Err(RpError::WrongAzp));
}

#[test]
fn bad_nonce_is_refused() {
    let w = world();
    let a = attempt(&w);
    let other = attempt(&w);
    let t = mock_op::sign(&MockKey::rsa_a(), &good(&w, &other));
    assert_eq!(verify(&w, &a, &t), Err(RpError::NonceMismatch), "another attempt's nonce");
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "nonce", Value::Null));
    assert_eq!(verify(&w, &a, &t), Err(RpError::NonceMismatch), "no nonce");
}

#[test]
fn alg_none_and_hs256_are_refused_before_any_key_fetch() {
    let w = world();
    let a = attempt(&w);
    let t = mock_op::unsigned(&good(&w, &a), "rsa-a");
    assert_eq!(verify(&w, &a, &t), Err(RpError::AlgNotAllowed), "alg none");
    // HS256 keyed with the RSA public key's bytes (the key-confusion shape).
    let t = mock_op::hs256(&good(&w, &a), "rsa-a", super::test_keys::RSA_A_N.as_bytes());
    assert_eq!(verify(&w, &a, &t), Err(RpError::AlgNotAllowed), "HS256");
    assert_eq!(w.op.fetches(), 0, "neither reached a key lookup");
    // An allowed-elsewhere algorithm this connection turned off.
    let mut rs_only = cfg();
    rs_only.algs = vec!["RS256".into()];
    let t = mock_op::sign(&MockKey::ec_a(), &good(&w, &a));
    assert_eq!(verify_id_token(&w.net, &rs_only, &w.meta, &w.keys, &a, &t, NOW), Err(RpError::AlgNotAllowed));
    // Config can't widen the list.
    for algs in [vec!["HS256".to_string()], vec!["none".to_string()], vec![]] {
        let mut c = cfg();
        c.algs = algs;
        assert!(matches!(c.validate(), Err(RpError::Config(_))));
    }
}

/// The alg-confusion shape (HS256 keyed with the provider's public key)
/// against a config that skipped `validate` and lists HS256, none and
/// RS384: the core's own list still refuses each, before any key lookup.
#[test]
fn an_unvalidated_config_still_gets_only_rs256_and_es256() {
    let w = world();
    let a = attempt(&w);
    let mut loose = cfg();
    loose.algs = ["RS256", "ES256", "HS256", "none", "RS384"].iter().map(|s| s.to_string()).collect();
    let confused = mock_op::hs256(&good(&w, &a), "rsa-a", super::test_keys::RSA_A_N.as_bytes());
    let unsigned = mock_op::unsigned(&good(&w, &a), "rsa-a");
    let mut h = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS384);
    h.kid = Some("rsa-a".into());
    let rs384 = jsonwebtoken::encode(
        &h,
        &good(&w, &a),
        &jsonwebtoken::EncodingKey::from_rsa_pem(super::test_keys::RSA_A_P8.as_bytes()).expect("key"),
    )
    .expect("sign");
    for (what, t) in [("HS256", confused), ("none", unsigned), ("RS384", rs384)] {
        assert_eq!(
            verify_id_token(&w.net, &loose, &w.meta, &w.keys, &a, &t, NOW),
            Err(RpError::AlgNotAllowed),
            "{what} under a loose config"
        );
    }
    assert_eq!(w.op.fetches(), 0, "none of them reached a key lookup");
    // The loose config still verifies a good token.
    let t = mock_op::sign(&MockKey::rsa_a(), &good(&w, &a));
    assert!(verify_id_token(&w.net, &loose, &w.meta, &w.keys, &a, &t, NOW).is_ok());
}

/// An HS256 token checked against the provider's RSA key is refused by our
/// own algorithm check, before any key is used: the key lookup is never
/// called (the RSA key is already cached, so a fetch count alone wouldn't
/// show it), and the answer is `AlgNotAllowed`, never the `BadSignature`
/// the signature library's own refusal (`InvalidKeyFormat`) maps to. Both
/// with this connection's list and with a config that skipped `validate`
/// and lists HS256 (where only the core's own list stands).
#[test]
fn hs256_against_an_rsa_key_is_refused_by_our_check_before_any_key_is_used() {
    let w = world();
    let a = attempt(&w);
    // Warm the cache: the RSA key is there to be handed out.
    let t = mock_op::sign(&MockKey::rsa_a(), &good(&w, &a));
    assert!(verify(&w, &a, &t).is_ok(), "a good RS256 token");
    let (lookups, fetches) = (w.keys.lookups(), w.op.fetches());
    assert_eq!((lookups, fetches), (1, 1), "one lookup and one fetch for the good token");
    let confused = mock_op::hs256(&good(&w, &a), "rsa-a", super::test_keys::RSA_A_N.as_bytes());
    let mut loose = cfg();
    loose.algs = ["RS256", "ES256", "HS256"].iter().map(|s| s.to_string()).collect();
    for (what, c) in [("this connection's list", cfg()), ("a config listing HS256", loose)] {
        let got = verify_id_token(&w.net, &c, &w.meta, &w.keys, &a, &confused, NOW);
        assert_eq!(got, Err(RpError::AlgNotAllowed), "{what}");
        assert_eq!(w.keys.lookups(), lookups, "{what}: no key was looked at");
        assert_eq!(w.op.fetches(), fetches, "{what}: no fetch");
    }
}

/// The layers under the algorithm list, pinned on their own: the key
/// lookup serves no key for any other algorithm (a symmetric key under the
/// token's kid included), and the signature library refuses an HS256 token
/// checked against an RSA public key. This core never builds an HMAC key
/// from published key material.
#[test]
fn the_layers_under_the_algorithm_list_refuse_the_confusion_shape() {
    let w = world();
    let mut bare = MockKey::rsa_a().jwk;
    bare.as_object_mut().expect("jwk").remove("alg");
    w.op.publish_raw(vec![json!({"kty": "oct", "kid": "rsa-a", "k": "c2VjcmV0"}), bare]);
    let uri = w.meta.jwks_uri.clone();
    for alg in ["HS256", "HS384", "none", "RS384", ""] {
        assert!(
            matches!(w.keys.key_for(&w.net, &uri, Some("rsa-a"), alg, NOW), Err(RpError::UnknownKey)),
            "no key for {alg:?}"
        );
    }
    assert!(w.keys.key_for(&w.net, &uri, Some("rsa-a"), "RS256", NOW).is_ok(), "the RSA key for RS256");
    let a = attempt(&w);
    let confused = mock_op::hs256(&good(&w, &a), "rsa-a", super::test_keys::RSA_A_N.as_bytes());
    let rsa = jsonwebtoken::DecodingKey::from_rsa_components(super::test_keys::RSA_A_N, super::test_keys::RSA_E).expect("key");
    let mut v = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::HS256);
    v.validate_exp = false;
    v.validate_aud = false;
    v.required_spec_claims.clear();
    let e = jsonwebtoken::decode::<Map<String, Value>>(&confused, &rsa, &v).expect_err("the library refuses it");
    // jsonwebtoken 10: an RSA key's family isn't HMAC, so the HS256
    // verifier refuses to take it as a secret (9.x said InvalidAlgorithm).
    assert!(matches!(e.kind(), jsonwebtoken::errors::ErrorKind::InvalidKeyFormat), "{e:?}");
}

#[test]
fn a_key_of_the_wrong_type_or_use_is_not_used() {
    let w = world();
    let a = attempt(&w);
    // An RS256 header naming the EC key's kid: no RSA key with that kid.
    let t = mock_op::sign(&MockKey::rsa_a().with_kid("ec-a"), &good(&w, &a));
    assert_eq!(verify(&w, &a, &t), Err(RpError::UnknownKey));
    // A symmetric key and an encryption-use RSA key under the token's kid.
    let mut enc = MockKey::rsa_a().jwk;
    enc["use"] = json!("enc");
    w.op.publish_raw(vec![json!({"kty": "oct", "kid": "rsa-a", "k": "c2VjcmV0"}), enc]);
    let fresh = World { keys: JwksCache::new(), ..world_sharing(&w) };
    let t = mock_op::sign(&MockKey::rsa_a(), &good(&fresh, &a));
    assert_eq!(verify(&fresh, &a, &t), Err(RpError::UnknownKey));
}

/// A second view of the same providers with its own cache.
fn world_sharing(w: &World) -> World {
    World {
        op: w.op.clone(),
        other: w.other.clone(),
        net: MockNet::new(&[w.op.clone(), w.other.clone()]),
        keys: JwksCache::new(),
        meta: w.meta.clone(),
    }
}

#[test]
fn a_bad_signature_is_refused() {
    let w = world();
    let a = attempt(&w);
    // Signed by another key under our key's kid.
    let t = mock_op::sign(&MockKey::rsa_other().with_kid("rsa-a"), &good(&w, &a));
    assert_eq!(verify(&w, &a, &t), Err(RpError::BadSignature));
    // A good token with its claims swapped after signing.
    let t = mock_op::sign(&MockKey::rsa_a(), &good(&w, &a));
    let parts: Vec<&str> = t.split('.').collect();
    let forged = with(good(&w, &a), "sub", json!("00u-mallory"));
    let body = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&forged).expect("json"));
    assert_eq!(verify(&w, &a, &format!("{}.{body}.{}", parts[0], parts[2])), Err(RpError::BadSignature));
}

#[test]
fn expiry_and_the_skew_edges() {
    let w = world();
    let a = attempt(&w);
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "exp", json!(NOW - SKEW_SECS - 1)));
    assert_eq!(verify(&w, &a, &t), Err(RpError::Expired), "past exp + skew");
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "exp", json!(NOW - SKEW_SECS)));
    assert!(verify(&w, &a, &t).is_ok(), "exp within the skew");
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "exp", Value::Null));
    assert_eq!(verify(&w, &a, &t), Err(RpError::Malformed("exp")));
    // Edge values never overflow the arithmetic (a panic would be a 500 a
    // provider's token could cause): far-future is not expired, far-past is.
    for far in [json!(i64::MAX), json!(1e300)] {
        let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "exp", far.clone()));
        assert!(verify(&w, &a, &t).is_ok(), "exp {far}");
    }
    for past in [json!(i64::MIN), json!(-1e300)] {
        let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "exp", past.clone()));
        assert_eq!(verify(&w, &a, &t), Err(RpError::Expired), "exp {past}");
    }
    for (k, v) in [("iat", json!(i64::MIN)), ("iat", json!(i64::MAX)), ("nbf", json!(i64::MAX))] {
        let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), k, v.clone()));
        assert!(verify(&w, &a, &t).is_err(), "{k} {v}");
    }
}

#[test]
fn iat_and_nbf_are_checked() {
    let w = world();
    let a = attempt(&w);
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "iat", json!(NOW + SKEW_SECS + 1)));
    assert_eq!(verify(&w, &a, &t), Err(RpError::BadIssuedAt), "issued in the future");
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "iat", json!(NOW + SKEW_SECS)));
    assert!(verify(&w, &a, &t).is_ok(), "iat within the skew");
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "iat", json!(a.created_at - SKEW_SECS - 1)));
    assert_eq!(verify(&w, &a, &t), Err(RpError::BadIssuedAt), "issued before the attempt began");
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "nbf", json!(NOW + SKEW_SECS + 1)));
    assert_eq!(verify(&w, &a, &t), Err(RpError::NotYetValid));
    let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "nbf", json!(NOW + SKEW_SECS)));
    assert!(verify(&w, &a, &t).is_ok(), "nbf within the skew");
}

#[test]
fn sub_must_be_there() {
    let w = world();
    let a = attempt(&w);
    for sub in [Value::Null, json!(""), json!("x".repeat(256))] {
        let t = mock_op::sign(&MockKey::rsa_a(), &with(good(&w, &a), "sub", sub));
        assert_eq!(verify(&w, &a, &t), Err(RpError::Malformed("sub")));
    }
}

// ── keys: rotation, refetch limits, unavailability ───────────────────

#[test]
fn key_rotation_refetches_on_an_unknown_kid_and_drops_old_keys() {
    let w = world();
    let a = attempt(&w);
    let ta = mock_op::sign(&MockKey::rsa_a(), &good(&w, &a));
    assert!(verify(&w, &a, &ta).is_ok());
    assert_eq!(w.op.fetches(), 1);
    // The provider rotates: B published, A dropped.
    w.op.publish(&[MockKey::rsa_b(), MockKey::ec_a()]);
    let tb = mock_op::sign(&MockKey::rsa_b(), &good(&w, &a));
    // Within the refetch limit the new kid isn't fetched yet.
    assert_eq!(verify_id_token(&w.net, &cfg(), &w.meta, &w.keys, &a, &tb, NOW + 10), Err(RpError::UnknownKey));
    assert_eq!(w.op.fetches(), 1, "no fetch inside the limit");
    let later = NOW + jwks::REFETCH_MIN_SECS;
    let mut a_later = attempt(&w);
    a_later.created_at = later;
    let tb = mock_op::sign(&MockKey::rsa_b(), &w.op.claims(CLIENT, &a_later.nonce, later));
    assert!(verify_id_token(&w.net, &cfg(), &w.meta, &w.keys, &a_later, &tb, later).is_ok(), "the new key after a refetch");
    assert_eq!(w.op.fetches(), 2);
    // The dropped key is no longer trusted (the set was replaced).
    let ta = mock_op::sign(&MockKey::rsa_a(), &w.op.claims(CLIENT, &a_later.nonce, later));
    assert_eq!(verify_id_token(&w.net, &cfg(), &w.meta, &w.keys, &a_later, &ta, later + 1), Err(RpError::UnknownKey));
    assert_eq!(w.op.fetches(), 2, "and asking again soon doesn't refetch");
}

/// A burst of callers at once (many tokens naming a kid not yet cached)
/// makes one fetch: the right to fetch is claimed under the lock before
/// fetching, not recorded after.
#[test]
fn callers_at_once_make_one_fetch() {
    let w = world();
    w.op.set_jwks_delay_ms(300);
    let uri = w.meta.jwks_uri.clone();
    let burst = |kid: &'static str, now: i64| -> Vec<Result<(), RpError>> {
        std::thread::scope(|s| {
            let hs: Vec<_> = (0..16)
                .map(|_| s.spawn(|| w.keys.key_for(&w.net, &uri, Some(kid), "RS256", now).map(|_| ())))
                .collect();
            hs.into_iter().map(|h| h.join().expect("thread")).collect()
        })
    };
    // Cold: one fetch; whoever came while it ran had no set yet.
    let r = burst("rsa-a", NOW);
    assert_eq!(w.op.fetches(), 1, "one fetch for the burst");
    assert!(r.iter().any(Result::is_ok), "the fetcher got the key");
    assert!(r.iter().all(|x| x.is_ok() || *x == Err(RpError::KeysUnavailable)), "{r:?}");
    assert!(w.keys.key_for(&w.net, &uri, Some("rsa-a"), "RS256", NOW + 1).is_ok(), "cached for everyone after");
    // Warm, then the provider rotates: a burst naming the new kid, one fetch.
    w.op.publish(&[MockKey::rsa_b(), MockKey::ec_a()]);
    let later = NOW + jwks::REFETCH_MIN_SECS;
    let r = burst("rsa-b", later);
    assert_eq!(w.op.fetches(), 2, "one more fetch for the second burst");
    assert!(r.iter().any(Result::is_ok), "the fetcher got the new key");
    assert!(r.iter().all(|x| x.is_ok() || *x == Err(RpError::UnknownKey)), "{r:?}");
    // A failed fetch also holds the claim: no retry inside the limit.
    w.op.set_jwks_delay_ms(0);
    w.op.set_jwks_down(true);
    let r = burst("rsa-new", later + jwks::REFETCH_MIN_SECS);
    assert_eq!(w.op.fetches(), 3, "one attempt while the provider is down");
    assert!(r.iter().all(|x| *x == Err(RpError::UnknownKey)), "{r:?}");
}

#[test]
fn expired_keys_that_cant_be_fetched_refuse_every_token() {
    let w = world();
    let a = attempt(&w);
    let t = mock_op::sign(&MockKey::rsa_a(), &good(&w, &a));
    assert!(verify(&w, &a, &t).is_ok());
    w.op.set_jwks_down(true);
    let after = NOW + jwks::MAX_TTL_SECS + 1;
    let mut a2 = attempt(&w);
    a2.created_at = after;
    let t = mock_op::sign(&MockKey::rsa_a(), &w.op.claims(CLIENT, &a2.nonce, after));
    assert_eq!(verify_id_token(&w.net, &cfg(), &w.meta, &w.keys, &a2, &t, after), Err(RpError::KeysUnavailable));
    // Never fetched and down: the same.
    let cold = world_sharing(&w);
    assert_eq!(verify(&cold, &a, &t), Err(RpError::KeysUnavailable));
    assert!(cold.keys.expires_at(&cold.meta.jwks_uri).is_none());
}

// ── the callback, the attempt, mix-up ────────────────────────────────

fn params(a: &Attempt) -> CallbackParams {
    CallbackParams { code: Some("code-1".into()), state: Some(a.state.to_string()), iss: Some(ISS.into()), error: None }
}

#[test]
fn state_and_attempt_age_are_checked() {
    let w = world();
    let a = attempt(&w);
    assert_eq!(check_callback(&a, &w.meta, &params(&a), NOW), Ok("code-1".to_string()));
    let mut p = params(&a);
    p.state = Some(attempt(&w).state.to_string());
    assert_eq!(check_callback(&a, &w.meta, &p, NOW), Err(RpError::StateMismatch), "another attempt's state");
    p.state = None;
    assert_eq!(check_callback(&a, &w.meta, &p, NOW), Err(RpError::StateMismatch), "no state");
    assert_eq!(check_callback(&a, &w.meta, &params(&a), NOW + ATTEMPT_TTL_SECS + 1), Err(RpError::AttemptExpired));
    let mut p = params(&a);
    p.error = Some("access_denied".into());
    assert_eq!(check_callback(&a, &w.meta, &p, NOW), Err(RpError::ProviderError));
    let mut p = params(&a);
    p.code = None;
    assert_eq!(check_callback(&a, &w.meta, &p, NOW), Err(RpError::Malformed("code")));
}

#[test]
fn attempts_are_kept_ten_minutes_and_given_once() {
    let w = world();
    let store = Attempts::new();
    let a = attempt(&w);
    let s = a.state.to_string();
    store.put(a, NOW);
    assert_eq!(store.len(), 1);
    // A later put sweeps expired attempts.
    let b = attempt(&w);
    store.put(b, NOW + ATTEMPT_TTL_SECS + 1);
    assert!(store.take(&s).is_none(), "the expired attempt is gone");
    assert_eq!(store.len(), 1);
    assert!(!store.is_empty());
}

#[test]
fn mix_up_a_second_issuer_is_refused() {
    let w = world();
    let a = attempt(&w);
    // RFC 9207: the callback's iss names another provider.
    let mut p = params(&a);
    p.iss = Some(ISS_OTHER.into());
    assert_eq!(check_callback(&a, &w.meta, &p, NOW), Err(RpError::MixUp));
    // The provider says it sends iss, and it's missing.
    p.iss = None;
    assert_eq!(check_callback(&a, &w.meta, &p, NOW), Err(RpError::MixUp));
    // A provider that doesn't send iss: a missing one is allowed.
    let mut quiet = w.meta.clone();
    quiet.iss_param_supported = false;
    assert_eq!(check_callback(&a, &quiet, &p, NOW), Ok("code-1".to_string()));
    // The other provider's own token (its iss, its key): no key of ours fits.
    let t = mock_op::sign(&MockKey::rsa_other(), &w.other.claims(CLIENT, &a.nonce, NOW));
    assert_eq!(verify(&w, &a, &t), Err(RpError::UnknownKey));
    // Our iss, but signed by the other provider's key: the same.
    let t = mock_op::sign(&MockKey::rsa_other(), &good(&w, &a));
    assert_eq!(verify(&w, &a, &t), Err(RpError::UnknownKey));
    // The other provider's iss under a key we do trust: the issuer check.
    let t = mock_op::sign(&MockKey::rsa_a(), &w.other.claims(CLIENT, &a.nonce, NOW));
    assert_eq!(verify(&w, &a, &t), Err(RpError::WrongIssuer));
    // An attempt for connection A can't be redeemed with connection B.
    let mut b = cfg();
    b.id = "conn-b".into();
    b.issuer = ISS_OTHER.into();
    let meta_b = discover(&w.net, &b).expect("discover b");
    assert_eq!(redeem(&w.net, &b, &meta_b, &w.keys, &a, "code-1", NOW), Err(RpError::WrongConnection));
    // And the other provider's metadata can't finish A's callback.
    assert_eq!(check_callback(&a, &meta_b, &params(&a), NOW), Err(RpError::MixUp));
}

// ── discovery and config ─────────────────────────────────────────────

#[test]
fn discovery_is_checked() {
    let w = world();
    assert_eq!(w.meta.issuer, ISS);
    assert!(w.meta.iss_param_supported);
    w.op.set_discovery("issuer", json!("https://idp.example.test/tenant-b"));
    assert_eq!(discover(&w.net, &cfg()), Err(RpError::DiscoveryIssuer));
    w.op.set_discovery("issuer", json!(ISS));
    w.op.set_discovery("token_endpoint", json!("http://idp.example.test/tenant-a/token"));
    assert_eq!(discover(&w.net, &cfg()), Err(RpError::InsecureEndpoint));
    w.op.set_discovery("token_endpoint", json!(format!("{ISS}/token")));
    w.op.set_discovery("code_challenge_methods_supported", json!(["plain"]));
    assert_eq!(discover(&w.net, &cfg()), Err(RpError::NoPkce));
    w.op.set_discovery("code_challenge_methods_supported", Value::Null);
    w.op.set_discovery("authorization_response_iss_parameter_supported", Value::Null);
    let m = discover(&w.net, &cfg()).expect("a provider that lists neither");
    assert!(!m.iss_param_supported);
    let mut c = cfg();
    c.issuer = "http://idp.example.test/tenant-a".into();
    assert!(matches!(discover(&w.net, &c), Err(RpError::Config(_))));
    let mut c = cfg();
    c.scopes = vec!["email".into()];
    assert!(matches!(c.validate(), Err(RpError::Config(_))));
}

#[test]
fn cookie_names_are_neutral_and_host_bound() {
    for c in [STATE_COOKIE, SECOND_STEP_COOKIE] {
        assert!(c.starts_with("__Host-"), "{c}");
        let lower = c.to_ascii_lowercase();
        for name in ["k2", "k5", crate::brand::PRODUCT_NAME.to_ascii_lowercase().as_str()] {
            assert!(!lower.contains(name), "{c} names the product");
        }
    }
}

#[test]
fn error_words_carry_no_secrets() {
    for e in [RpError::NonceMismatch, RpError::StateMismatch, RpError::Malformed("code"), RpError::MixUp] {
        let s = e.to_string();
        assert!(s.starts_with("sso_"), "{s}");
    }
}
