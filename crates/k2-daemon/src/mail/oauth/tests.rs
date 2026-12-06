//! O1 OAuth engine unit tests — a canned mock token endpoint + an
//! in-memory vault fake. NO real network, NO real filesystem (house
//! rules). Every flow (device start/poll, loopback build/exchange,
//! refresh incl. Microsoft rotation, `access_token_for` refresh window,
//! vault round-trip) is covered, plus the invariant that a token never
//! reaches an error or `Debug` string.

use k2_core::brand::CLI_NAME;
use super::*;
use crate::mail::secrets::SecretStore;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Barrier, Mutex};
use std::time::Duration;

// ── Fakes ───────────────────────────────────────────────────────────────

/// Scripted HTTP mock: FIFO queue of canned `(status, body)` replies,
/// records every request (url + form pairs) for assertions. An empty
/// queue PANICS on the next call — so a test that must NOT hit the
/// network fails loudly if it does.
struct MockHttp {
    queue: Mutex<VecDeque<(u16, String)>>,
    seen: Mutex<Vec<(String, Vec<(String, String)>)>>,
}

impl MockHttp {
    fn new() -> Self {
        Self { queue: Mutex::new(VecDeque::new()), seen: Mutex::new(Vec::new()) }
    }
    fn push(&self, status: u16, body: &str) {
        self.queue.lock().unwrap().push_back((status, body.to_string()));
    }
    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
    /// The (url, form) of the Nth recorded request.
    fn request(&self, n: usize) -> (String, Vec<(String, String)>) {
        self.seen.lock().unwrap()[n].clone()
    }
    /// Value of a form field in the Nth request.
    fn field(&self, n: usize, key: &str) -> Option<String> {
        self.request(n)
            .1
            .into_iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
}

impl HttpClient for MockHttp {
    fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<HttpResponse, OauthError> {
        self.seen.lock().unwrap().push((
            url.to_string(),
            form.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ));
        let (status, body) = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .expect("MockHttp: an unexpected HTTP call (queue empty)");
        Ok(HttpResponse { status, body })
    }

    fn get_bearer(&self, url: &str, bearer: &str) -> Result<HttpResponse, OauthError> {
        self.seen.lock().unwrap().push((
            format!("GET {url}"),
            vec![("bearer".to_string(), bearer.to_string())],
        ));
        let (status, body) = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .expect("MockHttp: an unexpected HTTP GET (queue empty)");
        Ok(HttpResponse { status, body })
    }
}

/// In-memory vault fake — the `SecretStore` surface the engine uses, no
/// filesystem.
#[derive(Default)]
struct MemStore {
    map: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemStore {
    fn store(&self, kind: &str, secret: &str) -> Result<String, String> {
        let key = format!("mem_{kind}_{}", self.map.lock().unwrap().len());
        self.map.lock().unwrap().insert(key.clone(), secret.to_string());
        Ok(key)
    }
    fn resolve(&self, sref: &str) -> Result<Option<String>, String> {
        Ok(self.map.lock().unwrap().get(sref).cloned())
    }
    fn delete(&self, sref: &str) -> Result<(), String> {
        self.map.lock().unwrap().remove(sref);
        Ok(())
    }
    fn store_exact(&self, key: &str, secret: &str) -> Result<(), String> {
        self.map.lock().unwrap().insert(key.to_string(), secret.to_string());
        Ok(())
    }
}

// ── Config / client_id seam ──────────────────────────────────────────────

#[test]
fn provider_configs_match_prd_9() {
    let g = OauthProvider::Gmail.config();
    assert_eq!(g.auth_url, Some("https://accounts.google.com/o/oauth2/v2/auth"));
    assert_eq!(g.token_url, "https://oauth2.googleapis.com/token");
    assert_eq!(g.revoke_url, Some("https://oauth2.googleapis.com/revoke"));
    assert_eq!(g.scope, "openid email https://mail.google.com/");
    assert_eq!(g.default_flow, FlowKind::Loopback);
    assert!(g.extra_auth_params.contains(&("access_type", "offline")));

    let m = OauthProvider::Microsoft.config();
    assert!(m
        .device_auth_url
        .unwrap()
        .starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/"));
    assert!(m
        .token_url
        .starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/"));
    assert_eq!(
        m.scope,
        "openid profile email offline_access https://graph.microsoft.com/User.Read \
         https://graph.microsoft.com/Mail.ReadWrite https://graph.microsoft.com/Mail.Send"
    );
    assert_eq!(m.default_flow, FlowKind::DeviceCode);
    assert_eq!(m.revoke_url, None);
}

#[test]
fn client_secret_config_is_google_only() {
    // Google Desktop clients REQUIRE a token-endpoint secret; Microsoft
    // device-code is a true public client → no secret, ever.
    // Env-agnostic: the id/secret are build-time injected (option_env), so
    // assert the STRUCTURE (Gmail carries a secret slot + a non-empty id;
    // Microsoft carries none) rather than the exact REPLACE_ME fallback,
    // which only holds in a build without the injection env vars.
    let g = OauthProvider::Gmail.config();
    assert!(g.client_secret_placeholder.is_some(), "Gmail requires a client_secret");
    assert!(
        !g.client_secret_placeholder.unwrap().is_empty(),
        "Gmail client_secret is non-empty"
    );
    assert!(!g.client_id_placeholder.is_empty(), "Gmail client_id is non-empty");
    let m = OauthProvider::Microsoft.config();
    assert_eq!(m.client_secret_placeholder, None, "Microsoft is a public client");
}

#[test]
fn client_id_override_seam() {
    assert_eq!(client_id(OauthProvider::Gmail, Some("my-byo-id")), "my-byo-id");
    assert_eq!(
        client_id(OauthProvider::Gmail, None),
        OauthProvider::Gmail.config().client_id_placeholder
    );
    // Blank override falls back to the placeholder.
    assert_eq!(
        client_id(OauthProvider::Gmail, Some("   ")),
        OauthProvider::Gmail.config().client_id_placeholder
    );
}

#[test]
fn client_secret_override_seam() {
    // Override wins over the placeholder (BYO / enterprise seam).
    // (`.as_deref()` because the resolver now returns an owned `String`.)
    assert_eq!(
        client_secret(OauthProvider::Gmail, Some("my-byo-secret")).as_deref(),
        Some("my-byo-secret")
    );
    // No override → Google's placeholder secret.
    assert_eq!(
        client_secret(OauthProvider::Gmail, None).as_deref(),
        OauthProvider::Gmail.config().client_secret_placeholder
    );
    // Blank override falls back to the placeholder (mirrors client_id).
    assert_eq!(
        client_secret(OauthProvider::Gmail, Some("   ")).as_deref(),
        OauthProvider::Gmail.config().client_secret_placeholder
    );
    // Microsoft has no secret even with a blank/None override.
    assert_eq!(client_secret(OauthProvider::Microsoft, None), None);
    // But an explicit override still applies if a caller forces one.
    assert_eq!(
        client_secret(OauthProvider::Microsoft, Some("x")).as_deref(),
        Some("x")
    );
}

/// S1 (BYO OAuth client) — the resolution ORDER through the real
/// `client_id`/`client_secret` seams: explicit call override > stored BYO
/// override > baked default. The stored BYO is injected via the hermetic
/// thread-local fake (no real fs); `clear()` returns to the baked default.
#[test]
fn byo_resolution_order_explicit_then_stored_then_baked() {
    super::test_byo::clear();

    // 1) Nothing stored → baked default (unchanged legacy behavior).
    assert_eq!(
        client_id(OauthProvider::Gmail, None),
        OauthProvider::Gmail.config().client_id_placeholder
    );
    assert_eq!(
        client_secret(OauthProvider::Gmail, None).as_deref(),
        OauthProvider::Gmail.config().client_secret_placeholder
    );

    // 2) Stored BYO set → it wins over the baked default when the caller
    //    passes no explicit override (the production link/refresh callers).
    super::test_byo::set_client_id(OauthProvider::Gmail, "byo-gmail-id.apps.googleusercontent.com");
    super::test_byo::set_client_secret(OauthProvider::Gmail, "byo-gmail-secret");
    assert_eq!(
        client_id(OauthProvider::Gmail, None),
        "byo-gmail-id.apps.googleusercontent.com"
    );
    assert_eq!(
        client_secret(OauthProvider::Gmail, None).as_deref(),
        Some("byo-gmail-secret")
    );

    // 3) An explicit call override STILL wins over the stored BYO.
    assert_eq!(client_id(OauthProvider::Gmail, Some("explicit-id")), "explicit-id");
    assert_eq!(
        client_secret(OauthProvider::Gmail, Some("explicit-secret")).as_deref(),
        Some("explicit-secret")
    );

    // 4) Microsoft is a public client: a stored id resolves, but there is
    //    NEVER a secret (its config placeholder is None and no vault key
    //    exists), even if the caller forces nothing.
    super::test_byo::set_client_id(OauthProvider::Microsoft, "byo-ms-id");
    assert_eq!(client_id(OauthProvider::Microsoft, None), "byo-ms-id");
    assert_eq!(client_secret(OauthProvider::Microsoft, None), None);

    // 5) clear() → back to the baked default.
    super::test_byo::clear();
    assert_eq!(
        client_id(OauthProvider::Gmail, None),
        OauthProvider::Gmail.config().client_id_placeholder
    );
    assert_eq!(client_id(OauthProvider::Microsoft, None), OauthProvider::Microsoft.config().client_id_placeholder);
}

#[test]
fn provider_config_debug_redacts_client_secret() {
    // The Debug impl must never surface the secret placeholder value.
    let dbg = format!("{:?}", OauthProvider::Gmail.config());
    assert!(
        !dbg.contains("REPLACE_ME-google-client-secret"),
        "ProviderConfig Debug leaked the client_secret: {dbg}"
    );
    assert!(dbg.contains("<redacted>"), "secret should show as <redacted>: {dbg}");
    // Microsoft's None secret prints as None (no leakage, no redaction tag
    // needed since there is no secret).
    let m = format!("{:?}", OauthProvider::Microsoft.config());
    assert!(m.contains("client_secret_placeholder: None"), "{m}");
}

#[test]
fn provider_str_roundtrip() {
    assert_eq!(OauthProvider::Gmail.as_str(), "gmail");
    assert_eq!(OauthProvider::from_str("microsoft"), Some(OauthProvider::Microsoft));
    assert_eq!(OauthProvider::from_str("nope"), None);
}

#[test]
fn form_encode_percent_encodes_specials() {
    assert_eq!(form_encode("https://mail.google.com/"), "https%3A%2F%2Fmail.google.com%2F");
    assert_eq!(form_encode("a b"), "a%20b");
    assert_eq!(form_encode("safe-._~AZ09"), "safe-._~AZ09");
}

// ── Device-code flow ─────────────────────────────────────────────────────

#[test]
fn device_start_happy_and_request_shape() {
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"device_code":"DC-secret","user_code":"WXYZ-1234",
            "verification_uri":"https://microsoft.com/devicelogin",
            "expires_in":900,"interval":5}"#,
    );
    let start = device_start(OauthProvider::Microsoft, None, &http).expect("device start");
    assert_eq!(start.user_code, "WXYZ-1234");
    assert_eq!(start.verification_uri, "https://microsoft.com/devicelogin");
    assert_eq!(start.expires_in, 900);
    assert_eq!(start.interval, 5);
    // Request went to the device endpoint with client_id + scope.
    let (url, _) = http.request(0);
    assert!(url.ends_with("/devicecode"), "{url}");
    assert_eq!(
        http.field(0, "scope").as_deref(),
        Some(OauthProvider::Microsoft.config().scope)
    );
    assert!(http.field(0, "client_id").is_some());
}

#[test]
fn device_start_accepts_google_verification_url_alias() {
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"device_code":"DC","user_code":"ABCD",
            "verification_url":"https://www.google.com/device","interval":5,"expires_in":1800}"#,
    );
    let start = device_start(OauthProvider::Gmail, None, &http).expect("start");
    assert_eq!(start.verification_uri, "https://www.google.com/device");
}

#[test]
fn device_poll_all_states() {
    let http = MockHttp::new();
    http.push(400, r#"{"error":"authorization_pending"}"#);
    http.push(400, r#"{"error":"slow_down"}"#);
    http.push(400, r#"{"error":"access_denied"}"#);
    http.push(400, r#"{"error":"expired_token"}"#);
    http.push(
        200,
        r#"{"access_token":"AT-1","refresh_token":"RT-1","expires_in":3600,"token_type":"Bearer"}"#,
    );
    let p = OauthProvider::Microsoft;
    assert!(matches!(device_poll(p, "DC", None, &http).unwrap(), Poll::Pending));
    assert!(matches!(device_poll(p, "DC", None, &http).unwrap(), Poll::SlowDown));
    assert!(matches!(device_poll(p, "DC", None, &http).unwrap(), Poll::Denied));
    assert!(matches!(device_poll(p, "DC", None, &http).unwrap(), Poll::Expired));
    match device_poll(p, "DC", None, &http).unwrap() {
        Poll::Ok(t) => {
            assert_eq!(t.access_token, "AT-1");
            assert_eq!(t.refresh_token.as_deref(), Some("RT-1"));
            assert_eq!(t.expires_in, 3600);
        }
        other => panic!("expected Ok tokens, got {other:?}"),
    }
    // The poll request carried the device grant.
    assert_eq!(http.field(0, "grant_type").as_deref(), Some(super::DEVICE_GRANT));
    assert_eq!(http.field(0, "device_code").as_deref(), Some("DC"));
}

#[test]
fn device_forms_never_carry_client_secret() {
    // Microsoft device-code is a true public client: neither device_start
    // nor device_poll may put a client_secret on the wire.
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"device_code":"DC","user_code":"WXYZ","verification_uri":"https://x","expires_in":900,"interval":5}"#,
    );
    http.push(
        200,
        r#"{"access_token":"AT","refresh_token":"RT","expires_in":3600,"token_type":"Bearer"}"#,
    );
    device_start(OauthProvider::Microsoft, None, &http).expect("start");
    device_poll(OauthProvider::Microsoft, "DC", None, &http).expect("poll");
    assert_eq!(http.field(0, "client_secret"), None, "device_start carried a secret");
    assert_eq!(http.field(1, "client_secret"), None, "device_poll carried a secret");
}

#[test]
fn device_poll_unknown_error_is_hard_error() {
    let http = MockHttp::new();
    http.push(400, r#"{"error":"invalid_client","error_description":"bad app"}"#);
    let err = device_poll(OauthProvider::Microsoft, "DC", None, &http).unwrap_err();
    assert!(matches!(err, OauthError::Provider { .. }));
}

// ── Loopback flow ────────────────────────────────────────────────────────

#[test]
fn loopback_build_url_pure_and_encoded() {
    let url = loopback_build_url(
        OauthProvider::Gmail,
        None,
        "http://127.0.0.1:53017/cb",
        "state-nonce-abc",
        "CHALLENGE-abc123",
    )
    .expect("build url");
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"), "{url}");
    assert!(url.contains("response_type=code"));
    assert!(url.contains("state=state-nonce-abc"));
    assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A53017%2Fcb"));
    // MCS1: identity scopes first, then the mail scope.
    assert!(url.contains("scope=openid%20email%20https%3A%2F%2Fmail.google.com%2F"), "{url}");
    // PKCE (M2): the S256 challenge + method ride on the consent URL.
    assert!(url.contains("code_challenge=CHALLENGE-abc123"), "{url}");
    assert!(url.contains("code_challenge_method=S256"), "{url}");
    // Google's refresh-token-forcing params rode along.
    assert!(url.contains("access_type=offline"));
    assert!(url.contains("prompt=consent"));
}

// ── PKCE (RFC 7636, S256) — M2 ───────────────────────────────────────────

#[test]
fn pkce_challenge_is_s256_of_verifier() {
    // A generated pair must satisfy challenge == BASE64URL-NOPAD(SHA256(v)).
    let pair = generate_pkce().expect("pkce");
    assert_eq!(pair.challenge, pkce_challenge(&pair.verifier));
    // And an independently computed S256 over a KNOWN verifier matches
    // (RFC 7636 Appendix B uses this exact verifier/challenge vector).
    let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    assert_eq!(pkce_challenge(v), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    // The verifier is in the RFC 7636 unreserved set (URL-safe base64,
    // no pad) and within the 43–128 length range.
    assert!((43..=128).contains(&pair.verifier.len()), "len {}", pair.verifier.len());
    assert!(
        pair.verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')),
        "verifier has non-unreserved chars: {}",
        pair.verifier
    );
}

#[test]
fn generate_pkce_yields_distinct_verifiers() {
    // Every flow gets its own secret — two mints must differ (both verifier
    // and, since the challenge is its hash, the challenge too).
    let a = generate_pkce().expect("a");
    let b = generate_pkce().expect("b");
    assert_ne!(a.verifier, b.verifier, "two flows must get distinct verifiers");
    assert_ne!(a.challenge, b.challenge);
}

#[test]
fn pkce_pair_debug_redacts_verifier() {
    // The per-flow secret must never surface via Debug (the challenge is
    // public and may print).
    let pair = PkcePair {
        verifier: SENTINEL.into(),
        challenge: "public-challenge".into(),
    };
    let dbg = format!("{pair:?}");
    assert!(!dbg.contains(SENTINEL), "PkcePair Debug leaked the verifier: {dbg}");
    assert!(dbg.contains("<redacted>"));
    assert!(dbg.contains("public-challenge"), "challenge is public: {dbg}");
}

#[test]
fn loopback_exchange_request_and_tokens() {
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"access_token":"AT-lb","refresh_token":"RT-lb","expires_in":3599,"token_type":"Bearer","scope":"https://mail.google.com/"}"#,
    );
    let t = loopback_exchange(
        OauthProvider::Gmail,
        "auth-code-xyz",
        "http://127.0.0.1:53017/cb",
        "VERIFIER-xyz",
        None,
        None,
        &http,
    )
    .expect("exchange");
    assert_eq!(t.access_token, "AT-lb");
    assert_eq!(t.refresh_token.as_deref(), Some("RT-lb"));
    assert_eq!(http.field(0, "grant_type").as_deref(), Some("authorization_code"));
    assert_eq!(http.field(0, "code").as_deref(), Some("auth-code-xyz"));
    assert_eq!(http.field(0, "redirect_uri").as_deref(), Some("http://127.0.0.1:53017/cb"));
    // PKCE (M2): the exchange MUST post the flow's code_verifier.
    assert_eq!(http.field(0, "code_verifier").as_deref(), Some("VERIFIER-xyz"));
    // Google Desktop client → the exchange form MUST include client_secret
    // (resolved to the provider placeholder here) — PKCE and the secret
    // coexist for Desktop clients.
    assert_eq!(
        http.field(0, "client_secret").as_deref(),
        OauthProvider::Gmail.config().client_secret_placeholder,
        "Gmail loopback exchange must carry the resolved client_secret"
    );
}

#[test]
fn loopback_exchange_gmail_includes_secret_override_wins() {
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"access_token":"AT","refresh_token":"RT","expires_in":3600,"token_type":"Bearer"}"#,
    );
    loopback_exchange(
        OauthProvider::Gmail,
        "code",
        "http://127.0.0.1:1/cb",
        "VERIFIER",
        None,
        Some("byo-secret-123"),
        &http,
    )
    .expect("exchange");
    // An override secret wins over the placeholder on the wire.
    assert_eq!(http.field(0, "client_secret").as_deref(), Some("byo-secret-123"));
}

#[test]
fn loopback_exchange_microsoft_omits_secret() {
    // Microsoft is a public client: even via the loopback exchange path
    // its form must carry NO client_secret. It DOES carry the PKCE verifier.
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"access_token":"AT","refresh_token":"RT","expires_in":3600,"token_type":"Bearer"}"#,
    );
    loopback_exchange(
        OauthProvider::Microsoft,
        "code",
        "http://127.0.0.1:1/cb",
        "VERIFIER",
        None,
        None,
        &http,
    )
    .expect("exchange");
    assert_eq!(http.field(0, "client_secret"), None, "MS exchange must carry no secret");
    // The form is the four public-client fields plus the PKCE verifier.
    let keys: Vec<String> = http.request(0).1.into_iter().map(|(k, _)| k).collect();
    assert_eq!(keys, vec!["client_id", "code", "redirect_uri", "grant_type", "code_verifier"]);
}

#[test]
fn validate_state_guard() {
    assert!(validate_state("nonce", "nonce").is_ok());
    assert!(matches!(validate_state("nonce", "other").unwrap_err(), OauthError::State));
    assert!(matches!(validate_state("", "").unwrap_err(), OauthError::State));
}

#[test]
fn bind_ephemeral_loopback_is_localhost() {
    let (_listener, addr) = bind_ephemeral_loopback().expect("bind");
    assert!(addr.ip().is_loopback());
    assert_ne!(addr.port(), 0);
}

// ── Refresh + rotation ───────────────────────────────────────────────────

#[test]
fn refresh_microsoft_rotates_refresh_token() {
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"access_token":"AT-new","refresh_token":"RT-new","expires_in":3600,"token_type":"Bearer"}"#,
    );
    let t = refresh(OauthProvider::Microsoft, "RT-old", None, None, &http).expect("refresh");
    assert_eq!(t.access_token, "AT-new");
    assert_eq!(t.refresh_token.as_deref(), Some("RT-new"), "MS rotates → new RT present");
    assert_eq!(http.field(0, "grant_type").as_deref(), Some("refresh_token"));
    assert_eq!(http.field(0, "refresh_token").as_deref(), Some("RT-old"));
    // Microsoft is a public client → NO client_secret on its refresh form.
    assert_eq!(http.field(0, "client_secret"), None, "MS refresh must carry no secret");
}

#[test]
fn refresh_google_omits_refresh_token() {
    let http = MockHttp::new();
    http.push(200, r#"{"access_token":"AT-g","expires_in":3600,"token_type":"Bearer"}"#);
    let t = refresh(OauthProvider::Gmail, "RT-keep", None, None, &http).expect("refresh");
    assert_eq!(t.access_token, "AT-g");
    assert_eq!(t.refresh_token, None, "Google omits RT on refresh (keep the old one)");
    // Google Desktop clients MUST send client_secret on refresh too.
    assert_eq!(
        http.field(0, "client_secret").as_deref(),
        OauthProvider::Gmail.config().client_secret_placeholder,
        "Gmail refresh must carry the resolved client_secret"
    );
}

// ── Vault round-trip ─────────────────────────────────────────────────────

#[test]
fn vault_store_load_roundtrip() {
    let store = MemStore::default();
    let tokens = Tokens {
        access_token: "AT-vault".into(),
        refresh_token: Some("RT-vault".into()),
        scope: Some("https://mail.google.com/".into()),
        token_type: "Bearer".into(),
        expires_in: 3600,
        id_token: None,
    };
    let expiry = store_tokens(&store, "row1", &tokens, 1_000).expect("store");
    assert_eq!(expiry, 1_000 + 3600);
    // The bundle lives under the -oauth suffixed key.
    assert!(store.resolve(&oauth_vault_key("row1")).unwrap().is_some());

    let loaded = load_tokens(&store, "row1").expect("load");
    assert_eq!(loaded.access_token, "AT-vault");
    assert_eq!(loaded.refresh_token.as_deref(), Some("RT-vault"));
    assert_eq!(loaded.scope.as_deref(), Some("https://mail.google.com/"));
    assert_eq!(loaded.token_type, "Bearer");
}

#[test]
fn load_tokens_missing_fails_loud() {
    let store = MemStore::default();
    assert!(matches!(load_tokens(&store, "nope").unwrap_err(), OauthError::Vault(_)));
}

// ── access_token_for refresh window ──────────────────────────────────────

fn seed(store: &MemStore, row: &str, access: &str, refresh: Option<&str>) {
    let t = Tokens {
        access_token: access.into(),
        refresh_token: refresh.map(str::to_string),
        scope: Some("https://mail.google.com/".into()),
        token_type: "Bearer".into(),
        expires_in: 3600,
        id_token: None,
    };
    store_tokens(store, row, &t, 0).expect("seed");
}

#[test]
fn access_token_for_reuses_when_fresh() {
    let store = MemStore::default();
    seed(&store, "row1", "AT-current", Some("RT-1"));
    let http = MockHttp::new(); // empty → any HTTP call panics
    // Expires far in the future (now=1000, exp=5000) → no refresh.
    let fresh = access_token_for(
        &store,
        "row1",
        OauthProvider::Gmail,
        Some(5_000),
        1_000,
        None,
        None,
        &http,
    )
    .expect("access");
    assert_eq!(fresh.access_token, "AT-current");
    assert_eq!(fresh.token_expires_at, 5_000);
    assert!(!fresh.refreshed);
    assert_eq!(http.calls(), 0, "must not touch the network when fresh");
}

#[test]
fn access_token_for_refreshes_within_60s_window() {
    let store = MemStore::default();
    seed(&store, "row1", "AT-old", Some("RT-old"));
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"access_token":"AT-fresh","refresh_token":"RT-rotated","expires_in":3600,"token_type":"Bearer"}"#,
    );
    // now=1000, exp=1030 → within the 60s skew → refresh.
    let fresh = access_token_for(
        &store,
        "row1",
        OauthProvider::Microsoft,
        Some(1_030),
        1_000,
        None,
        None,
        &http,
    )
    .expect("access");
    assert_eq!(fresh.access_token, "AT-fresh");
    assert!(fresh.refreshed);
    assert_eq!(fresh.token_expires_at, 1_000 + 3600);
    // Microsoft rotation persisted to the vault.
    let reloaded = load_tokens(&store, "row1").expect("reload");
    assert_eq!(reloaded.refresh_token.as_deref(), Some("RT-rotated"));
    assert_eq!(reloaded.access_token, "AT-fresh");
}

#[test]
fn access_token_for_google_keeps_refresh_token_on_refresh() {
    let store = MemStore::default();
    seed(&store, "row1", "AT-old", Some("RT-keep"));
    let http = MockHttp::new();
    // Google omits refresh_token in the refresh reply.
    http.push(200, r#"{"access_token":"AT-fresh","expires_in":3600,"token_type":"Bearer"}"#);
    let fresh = access_token_for(
        &store,
        "row1",
        OauthProvider::Gmail,
        None, // unknown expiry → force refresh
        1_000,
        None,
        None,
        &http,
    )
    .expect("access");
    assert!(fresh.refreshed);
    let reloaded = load_tokens(&store, "row1").expect("reload");
    assert_eq!(
        reloaded.refresh_token.as_deref(),
        Some("RT-keep"),
        "Google keeps the original refresh_token"
    );
    assert_eq!(reloaded.access_token, "AT-fresh");
}

#[test]
fn access_token_for_without_refresh_token_fails_loud() {
    let store = MemStore::default();
    seed(&store, "row1", "AT-old", None); // no refresh token
    let http = MockHttp::new();
    let err = access_token_for(
        &store,
        "row1",
        OauthProvider::Gmail,
        None,
        1_000,
        None,
        None,
        &http,
    )
    .unwrap_err();
    assert!(matches!(err, OauthError::Vault(_)));
    assert_eq!(http.calls(), 0);
}

// ── M1: per-inbox single-flight around the refresh cycle ─────────────────

/// A counting, rotating HTTP mock for the M1 concurrency tests. Every
/// `post_form` here is a refresh POST: it records the presented
/// `refresh_token`, bumps the POST counter, then either rendezvous on a
/// shared [`Barrier`] (to PROVE two refreshes run in parallel) or sleeps
/// `delay` (to widen the single-flight race window), and finally returns a
/// UNIQUELY rotated bundle — modeling Microsoft rotation (a brand-new
/// `refresh_token` on every refresh), which is what makes a racing second
/// refresh able to persist an already-revoked token.
struct RaceHttp {
    posts: Mutex<usize>,
    seen_refresh: Mutex<Vec<String>>,
    seq: Mutex<usize>,
    barrier: Option<Arc<Barrier>>,
    delay: Duration,
}

impl RaceHttp {
    fn new(barrier: Option<Arc<Barrier>>, delay: Duration) -> Self {
        Self {
            posts: Mutex::new(0),
            seen_refresh: Mutex::new(Vec::new()),
            seq: Mutex::new(0),
            barrier,
            delay,
        }
    }
    fn posts(&self) -> usize {
        *self.posts.lock().unwrap()
    }
    fn seen_refresh(&self) -> Vec<String> {
        self.seen_refresh.lock().unwrap().clone()
    }
}

impl HttpClient for RaceHttp {
    fn post_form(&self, _url: &str, form: &[(&str, &str)]) -> Result<HttpResponse, OauthError> {
        if let Some((_, v)) = form.iter().find(|(k, _)| *k == "refresh_token") {
            self.seen_refresh.lock().unwrap().push(v.to_string());
        }
        *self.posts.lock().unwrap() += 1;
        if let Some(b) = &self.barrier {
            b.wait();
        }
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        let n = {
            let mut s = self.seq.lock().unwrap();
            *s += 1;
            *s
        };
        // Microsoft-style rotation: a fresh access token AND a NEW refresh
        // token on every refresh.
        let body = format!(
            r#"{{"access_token":"AT{n}","refresh_token":"RT-rot-{n}","expires_in":3600,"token_type":"Bearer"}}"#
        );
        Ok(HttpResponse { status: 200, body })
    }
}

#[test]
fn access_token_for_single_flight_one_refresh_per_inbox() {
    // Two concurrent callers on the SAME expired inbox. Without the
    // single-flight lock both would load RT1 and both would POST
    // grant_type=refresh_token; Microsoft rotates RT1→RT2 (revoking RT1),
    // so the racing second writer could persist an already-revoked token
    // and brick the inbox. Prove exactly ONE refresh happens.
    let store = MemStore::default();
    seed(&store, "m1-single", "AT-old", Some("RT1"));
    // 50ms in the (single) refresh guarantees the second caller is blocked
    // on the per-inbox lock while the first refreshes.
    let http = RaceHttp::new(None, Duration::from_millis(50));
    let start = Barrier::new(2);
    let now = 1_000_000; // far past the seeded expiry → both take the slow path

    let (a, b) = std::thread::scope(|s| {
        let h1 = s.spawn(|| {
            start.wait();
            access_token_for(
                &store,
                "m1-single",
                OauthProvider::Microsoft,
                None, // unknown expiry → force the refresh path
                now,
                None,
                None,
                &http,
            )
            .expect("caller 1")
        });
        let h2 = s.spawn(|| {
            start.wait();
            access_token_for(
                &store,
                "m1-single",
                OauthProvider::Microsoft,
                None,
                now,
                None,
                None,
                &http,
            )
            .expect("caller 2")
        });
        (h1.join().unwrap(), h2.join().unwrap())
    });

    // Exactly ONE network refresh despite two concurrent callers.
    assert_eq!(http.posts(), 1, "single-flight: exactly one refresh POST per inbox");
    // That one refresh presented RT1 — the second caller never POSTed at
    // all, so a now-revoked RT1 can never be re-presented (or re-persisted).
    assert_eq!(http.seen_refresh(), vec!["RT1".to_string()]);
    // Both callers got the SAME freshly-minted, valid access token.
    assert_eq!(a.access_token, "AT1");
    assert_eq!(b.access_token, "AT1");
    assert!(a.refreshed && b.refreshed);
    // The PERSISTED refresh token is the ROTATED one (RT-rot-1), never the
    // stale/revoked RT1 — the last-writer-wins corruption is impossible.
    let reloaded = load_tokens(&store, "m1-single").expect("reload");
    assert_eq!(reloaded.refresh_token.as_deref(), Some("RT-rot-1"));
    assert_eq!(reloaded.access_token, "AT1");
}

#[test]
fn access_token_for_fast_path_no_network_under_concurrency() {
    // A still-valid token returns via the fast path with NO refresh POST,
    // even under concurrent callers (the fast path takes no lock at all).
    let store = MemStore::default();
    seed(&store, "m1-fast", "AT-valid", Some("RT1"));
    let http = RaceHttp::new(None, Duration::ZERO);
    let now = 1_000; // exp is far ahead → always fresh
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                let f = access_token_for(
                    &store,
                    "m1-fast",
                    OauthProvider::Microsoft,
                    Some(1_000_000),
                    now,
                    None,
                    None,
                    &http,
                )
                .expect("fast path");
                assert_eq!(f.access_token, "AT-valid");
                assert!(!f.refreshed);
            });
        }
    });
    assert_eq!(http.posts(), 0, "fast path must never hit the network");
}

#[test]
fn access_token_for_different_inboxes_refresh_concurrently() {
    // Distinct row_ids must NOT serialize against each other — they get
    // distinct locks.
    assert!(
        !Arc::ptr_eq(&refresh_lock_for("m1-a"), &refresh_lock_for("m1-b")),
        "distinct inboxes must not share a refresh lock"
    );

    let store = MemStore::default();
    seed(&store, "m1-a", "AT-a-old", Some("RTa"));
    seed(&store, "m1-b", "AT-b-old", Some("RTb"));
    // A 2-party barrier INSIDE the refresh proves both refreshes are in
    // flight simultaneously: if the two inboxes serialized on one lock the
    // second would never reach the barrier and the test would hang.
    let barrier = Arc::new(Barrier::new(2));
    let http = RaceHttp::new(Some(barrier), Duration::ZERO);
    let now = 1_000_000;

    let (a, b) = std::thread::scope(|s| {
        let h1 = s.spawn(|| {
            access_token_for(&store, "m1-a", OauthProvider::Microsoft, None, now, None, None, &http)
                .expect("inbox a")
        });
        let h2 = s.spawn(|| {
            access_token_for(&store, "m1-b", OauthProvider::Microsoft, None, now, None, None, &http)
                .expect("inbox b")
        });
        (h1.join().unwrap(), h2.join().unwrap())
    });

    // Both inboxes refreshed independently → two POSTs.
    assert_eq!(http.posts(), 2, "distinct inboxes each perform their own refresh");
    let mut seen = http.seen_refresh();
    seen.sort();
    assert_eq!(seen, vec!["RTa".to_string(), "RTb".to_string()]);
    assert!(a.refreshed && b.refreshed);
    // Each inbox persisted its OWN distinct rotated token.
    let ra = load_tokens(&store, "m1-a").expect("reload a");
    let rb = load_tokens(&store, "m1-b").expect("reload b");
    assert!(ra.refresh_token.as_deref().unwrap().starts_with("RT-rot-"));
    assert!(rb.refresh_token.as_deref().unwrap().starts_with("RT-rot-"));
    assert_ne!(ra.refresh_token, rb.refresh_token, "each inbox got a distinct rotated token");
}

// ── Revoke ───────────────────────────────────────────────────────────────

#[test]
fn revoke_gmail_hits_endpoint() {
    let http = MockHttp::new();
    http.push(200, "");
    revoke(OauthProvider::Gmail, "AT-to-revoke", &http).expect("revoke");
    let (url, _) = http.request(0);
    assert_eq!(url, "https://oauth2.googleapis.com/revoke");
    assert_eq!(http.field(0, "token").as_deref(), Some("AT-to-revoke"));
}

#[test]
fn revoke_microsoft_is_noop_no_request() {
    let http = MockHttp::new(); // empty → a call would panic
    revoke(OauthProvider::Microsoft, "AT", &http).expect("noop revoke");
    assert_eq!(http.calls(), 0, "MS has no revoke endpoint → no request");
}

#[test]
fn revoke_swallows_transport_errors() {
    // A revoke whose transport fails must still succeed (best-effort).
    struct FailHttp;
    impl HttpClient for FailHttp {
        fn post_form(&self, _url: &str, _form: &[(&str, &str)]) -> Result<HttpResponse, OauthError> {
            Err(OauthError::Http("boom".into()))
        }
    }
    assert!(revoke(OauthProvider::Gmail, "AT", &FailHttp).is_ok());
}

// ── Redaction: a token NEVER reaches an error or Debug string ─────────────

const SENTINEL: &str = "SENTINEL_TOKEN_VALUE_zzz";

#[test]
fn tokens_debug_redacts_secrets() {
    let t = Tokens {
        access_token: SENTINEL.into(),
        refresh_token: Some(SENTINEL.into()),
        scope: Some("s".into()),
        token_type: "Bearer".into(),
        expires_in: 60,
        id_token: Some(SENTINEL.into()),
    };
    let dbg = format!("{t:?}");
    assert!(!dbg_contains(&dbg), "Tokens Debug leaked a token: {dbg}");
    assert!(dbg.contains("<redacted>"));
}

#[test]
fn device_start_debug_redacts_device_code() {
    let d = DeviceStart {
        device_code: SENTINEL.into(),
        user_code: "ABCD".into(),
        verification_uri: "https://x".into(),
        expires_in: 900,
        interval: 5,
    };
    let dbg = format!("{d:?}");
    assert!(!dbg.contains(SENTINEL), "DeviceStart Debug leaked device_code: {dbg}");
}

#[test]
fn parse_error_on_token_body_drops_the_body() {
    // A token endpoint returns a non-JSON body that CONTAINS a token
    // sentinel. The resulting error must NOT echo it.
    let http = MockHttp::new();
    http.push(200, &format!("garbage {SENTINEL} not-json"));
    let err = refresh(OauthProvider::Gmail, "RT", None, None, &http).unwrap_err();
    let shown = format!("{err} / {err:?}");
    assert!(!shown.contains(SENTINEL), "error leaked the response body: {shown}");
    assert!(matches!(err, OauthError::Parse(_)));
}

#[test]
fn vaulted_token_parse_error_drops_the_body() {
    let store = MemStore::default();
    store
        .store_exact(&oauth_vault_key("row1"), &format!("not json {SENTINEL}"))
        .unwrap();
    let err = load_tokens(&store, "row1").unwrap_err();
    let shown = format!("{err} / {err:?}");
    assert!(!shown.contains(SENTINEL), "vault parse error leaked the body: {shown}");
}

fn dbg_contains(s: &str) -> bool {
    s.contains(SENTINEL)
}

// ── MCS1: scopes per feature, tenant, client choice, account check ───────

/// A fake unsigned id_token carrying `claims` (header.payload.sig).
fn fake_id_token(claims: serde_json::Value) -> String {
    use base64::Engine as _;
    let b64 = |v: &serde_json::Value| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
    };
    format!("{}.{}.sig", b64(&serde_json::json!({"alg": "none"})), b64(&claims))
}

fn tokens_with(id_token: Option<String>) -> Tokens {
    Tokens {
        access_token: "AT-check".into(),
        refresh_token: Some("RT-check".into()),
        scope: None,
        token_type: "Bearer".into(),
        expires_in: 3600,
        id_token,
    }
}

#[test]
fn scope_sets_follow_the_prd_table() {
    let ms = |f| scope_for(OauthProvider::Microsoft, f);
    let g = |f| scope_for(OauthProvider::Gmail, f);
    // The static configs ARE the mail feature set.
    assert_eq!(ms(Features::MAIL), OauthProvider::Microsoft.config().scope);
    assert_eq!(g(Features::MAIL), OauthProvider::Gmail.config().scope);
    let both = Features { mail: true, calendar: crate::mail::oauth::CalAccess::Write };
    let ms_both = ms(both);
    for want in [
        "openid",
        "profile",
        "email",
        "offline_access",
        "User.Read",
        "Mail.ReadWrite",
        "Mail.Send",
        "Calendars.ReadWrite",
    ] {
        assert!(scope_granted(&ms_both, want), "{want} missing from {ms_both}");
    }
    let cal_only = g(Features { mail: false, calendar: crate::mail::oauth::CalAccess::Write });
    assert!(!cal_only.contains("mail.google.com"), "calendar-only skips the restricted scope");
    assert!(cal_only.contains("calendar.events") && cal_only.starts_with("openid email"));
    assert!(!scope_granted(&ms(Features::MAIL), "Calendars.ReadWrite"));
}

#[test]
fn features_parse_store_and_union() {
    assert_eq!(Features::parse("").unwrap(), None);
    assert_eq!(Features::parse("mail").unwrap(), Some(Features::MAIL));
    let both = Features::parse("Calendar, mail").unwrap().unwrap();
    assert_eq!(both, Features { mail: true, calendar: crate::mail::oauth::CalAccess::Write });
    assert_eq!(both.as_db(), "mail,calendar");
    assert_eq!(Features { mail: false, calendar: crate::mail::oauth::CalAccess::Write }.as_db(), "calendar");
    assert!(Features::parse("mail,contacts").unwrap_err().contains("contacts"));
    assert_eq!(Features::MAIL.union(Features { mail: false, calendar: crate::mail::oauth::CalAccess::Write }), both);
}

#[test]
fn granted_scopes_match_bare_or_qualified_spellings() {
    let granted = "https://graph.microsoft.com/Mail.ReadWrite mail.send User.Read openid";
    assert!(scope_granted(granted, "Mail.Send"));
    assert!(scope_granted(granted, "https://graph.microsoft.com/Mail.ReadWrite"));
    assert!(!scope_granted(granted, "Calendars.ReadWrite"));
    let f = features_granted(OauthProvider::Microsoft, granted);
    assert!(f.mail && !f.calendar.any());
    let legacy = "https://graph.microsoft.com/Mail.ReadWrite offline_access";
    assert!(!scope_granted(legacy, "Mail.Send"), "pre-MCS1 rows never had Mail.Send");
    let g = features_granted(OauthProvider::Gmail, "https://mail.google.com/ openid");
    assert!(g.mail && !g.calendar.any());
}

#[test]
fn tenant_setting_validates_and_routes_microsoft_endpoints() {
    test_byo::clear();
    assert_eq!(validate_tenant("").unwrap(), "common");
    assert_eq!(validate_tenant("Organizations").unwrap(), "organizations");
    assert_eq!(
        validate_tenant("72F988BF-86F1-41AF-91AB-2D7CD011DB47").unwrap(),
        "72f988bf-86f1-41af-91ab-2d7cd011db47"
    );
    assert_eq!(validate_tenant("contoso.onmicrosoft.com").unwrap(), "contoso.onmicrosoft.com");
    for bad in ["contoso", "a/b.com", "..x.com", "https://login.microsoftonline.com"] {
        assert!(validate_tenant(bad).is_err(), "{bad} must be refused");
    }
    assert!(token_url(OauthProvider::Microsoft)
        .starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/token"));
    test_byo::set_tenant("contoso.onmicrosoft.com");
    assert_eq!(
        device_auth_url(OauthProvider::Microsoft).unwrap(),
        "https://login.microsoftonline.com/contoso.onmicrosoft.com/oauth2/v2.0/devicecode"
    );
    // The device start actually dials the tenant authority.
    let http = MockHttp::new();
    http.push(200, r#"{"device_code":"d","user_code":"u","verification_uri":"https://v"}"#);
    device_start_scoped(OauthProvider::Microsoft, Some("cid"), "openid", &http).unwrap();
    assert!(http.request(0).0.contains("/contoso.onmicrosoft.com/"), "{}", http.request(0).0);
    assert_eq!(http.field(0, "scope").as_deref(), Some("openid"));
    // Admin consent uses a specific tenant as-is, else `organizations`.
    assert!(admin_consent_url("abc")
        .contains("/contoso.onmicrosoft.com/adminconsent?client_id=abc"));
    test_byo::set_tenant("common");
    assert!(admin_consent_url("abc").contains("/organizations/adminconsent"));
    // Google endpoints never take a tenant.
    assert_eq!(token_url(OauthProvider::Gmail), "https://oauth2.googleapis.com/token");
    test_byo::clear();
}

#[test]
fn loopback_url_carries_scope_and_extra_params() {
    let url = loopback_build_url_scoped(
        OauthProvider::Gmail,
        Some("cid"),
        "http://127.0.0.1:1/cb",
        "st",
        "ch",
        "openid email https://mail.google.com/",
        &[("include_granted_scopes", "true"), ("login_hint", "you@gmail.com")],
    )
    .unwrap();
    assert!(url.contains("include_granted_scopes=true"), "{url}");
    assert!(url.contains("login_hint=you%40gmail.com"), "{url}");
    assert!(url.contains("scope=openid%20email%20https%3A%2F%2Fmail.google.com%2F"), "{url}");
    assert!(url.contains("prompt=consent"), "the static consent prompt stays: {url}");
}

#[test]
fn client_choice_stamps_and_issuing_client_refuses_a_swapped_byo_app() {
    test_byo::clear();
    let baked = resolve_client(OauthProvider::Microsoft);
    assert_eq!(baked.source, ClientSource::Baked);
    assert_eq!(baked.id, OauthProvider::Microsoft.config().client_id_placeholder);
    test_byo::set_client_id(OauthProvider::Microsoft, "byo-app-1");
    let byo = resolve_client(OauthProvider::Microsoft);
    assert_eq!((byo.source, byo.id.as_str()), (ClientSource::Byo, "byo-app-1"));
    // A row minted by the baked app keeps refreshing with it even though a
    // BYO app is configured now.
    let r = issuing_client(OauthProvider::Microsoft, Some("baked"), None).unwrap();
    assert_eq!(r.id, OauthProvider::Microsoft.config().client_id_placeholder);
    // A BYO row refreshes with the matching stored app...
    let h = client_hash("byo-app-1");
    assert_eq!(
        issuing_client(OauthProvider::Microsoft, Some("byo"), Some(&h)).unwrap().id,
        "byo-app-1"
    );
    // ...and refuses loudly once the app was swapped or removed.
    test_byo::set_client_id(OauthProvider::Microsoft, "byo-app-2");
    let err = issuing_client(OauthProvider::Microsoft, Some("byo"), Some(&h)).unwrap_err();
    assert!(err.contains(&format!("{CLI_NAME} mail link upgrade")), "{err}");
    test_byo::clear();
    let err = issuing_client(OauthProvider::Microsoft, Some("byo"), Some(&h)).unwrap_err();
    assert!(err.contains("oauth-config set"), "{err}");
    // Legacy rows (NULL stamp) keep today's resolution.
    assert_eq!(
        issuing_client(OauthProvider::Microsoft, None, None).unwrap().source,
        ClientSource::Baked
    );
    // Debug never shows a Google secret.
    let g = baked_client(OauthProvider::Gmail);
    assert!(format!("{g:?}").contains("<redacted>"));
    assert_eq!(client_hash("x").len(), 16);
    assert!(is_placeholder_client_id("REPLACE_ME-microsoft-client-id"));
    assert!(!is_placeholder_client_id("6731de76-14a6-49ae-97bc-6eba6914391e"));
}

#[test]
fn account_check_reads_microsoft_id_token_claims_and_kind() {
    let work = tokens_with(Some(fake_id_token(serde_json::json!({
        "preferred_username": "Rosson@Contoso.com",
        "tid": "72f988bf-86f1-41af-91ab-2d7cd011db47",
    }))));
    let http = MockHttp::new(); // a match on claims dials nothing
    let info =
        check_account(OauthProvider::Microsoft, &work, "rosson@contoso.com", &http).unwrap();
    assert_eq!(info.kind.as_deref(), Some("work"));
    assert_eq!(info.tenant.as_deref(), Some("72f988bf-86f1-41af-91ab-2d7cd011db47"));
    assert_eq!(http.calls(), 0);
    let personal = tokens_with(Some(fake_id_token(serde_json::json!({
        "email": "me@outlook.com", "tid": MS_CONSUMER_TENANT,
    }))));
    let info =
        check_account(OauthProvider::Microsoft, &personal, "ME@outlook.com", &MockHttp::new())
            .unwrap();
    assert_eq!(info.kind.as_deref(), Some("personal"));
}

#[test]
fn account_check_asks_graph_me_when_the_upn_is_not_the_mailbox() {
    let t = tokens_with(Some(fake_id_token(serde_json::json!({
        "preferred_username": "rosson@contoso.onmicrosoft.com",
        "tid": "11111111-2222-3333-4444-555555555555",
    }))));
    let http = MockHttp::new();
    http.push(
        200,
        r#"{"mail":null,"userPrincipalName":"rosson@contoso.onmicrosoft.com",
            "proxyAddresses":["SMTP:rosson@contoso.com","smtp:r@contoso.com"]}"#,
    );
    let info = check_account(OauthProvider::Microsoft, &t, "r@contoso.com", &http).unwrap();
    assert!(info.identities.contains(&"r@contoso.com".to_string()));
    let (url, form) = http.request(0);
    assert!(url.starts_with("GET https://graph.microsoft.com/v1.0/me?"), "{url}");
    assert_eq!(form[0].1, "AT-check", "the new access token is the bearer");
}

#[test]
fn account_mismatch_names_who_signed_in_and_never_the_token() {
    let t = tokens_with(Some(fake_id_token(serde_json::json!({
        "preferred_username": "b@contoso.com", "tid": "x",
    }))));
    let http = MockHttp::new();
    http.push(200, r#"{"mail":"b@contoso.com","userPrincipalName":"b@contoso.com"}"#);
    let err = check_account(OauthProvider::Microsoft, &t, "a@contoso.com", &http).unwrap_err();
    assert_eq!(err.signed_in.as_deref(), Some("b@contoso.com"));
    assert!(!format!("{err:?}").contains("AT-check"));
}

#[test]
fn account_check_google_uses_verified_email_then_the_gmail_profile() {
    let t = tokens_with(Some(fake_id_token(serde_json::json!({
        "email": "you@corp.example", "email_verified": true, "hd": "corp.example",
    }))));
    let info =
        check_account(OauthProvider::Gmail, &t, "you@corp.example", &MockHttp::new()).unwrap();
    assert_eq!(
        (info.kind.as_deref(), info.tenant.as_deref()),
        (Some("workspace"), Some("corp.example"))
    );
    // An unverified email claim is ignored; the Gmail profile decides.
    let t = tokens_with(Some(fake_id_token(serde_json::json!({
        "email": "you@gmail.com", "email_verified": false,
    }))));
    let http = MockHttp::new();
    http.push(200, r#"{"emailAddress":"you@gmail.com"}"#);
    let info = check_account(OauthProvider::Gmail, &t, "you@gmail.com", &http).unwrap();
    assert_eq!(info.kind.as_deref(), Some("consumer"));
    assert!(http.request(0).0.contains("/gmail/v1/users/me/profile"));
    // No id_token and a failing profile → mismatch, nothing known.
    let http = MockHttp::new();
    http.push(401, r#"{"error":{"code":401}}"#);
    let err =
        check_account(OauthProvider::Gmail, &tokens_with(None), "x@gmail.com", &http).unwrap_err();
    assert_eq!(err.signed_in, None);
}

#[test]
fn id_token_parses_from_the_token_response() {
    let http = MockHttp::new();
    let idt = fake_id_token(serde_json::json!({"email": "a@b.example"}));
    http.push(
        200,
        &format!(
            r#"{{"access_token":"AT","expires_in":10,"id_token":"{idt}","token_type":"Bearer"}}"#
        ),
    );
    let t = refresh(OauthProvider::Gmail, "RT", None, None, &http).unwrap();
    assert_eq!(t.id_token.as_deref(), Some(idt.as_str()));
    assert_eq!(id_token_claims(&idt).unwrap()["email"], "a@b.example");
    assert!(id_token_claims("not-a-jwt").is_none());
}

#[test]
fn revoke_report_tells_revoked_unsupported_and_failed_apart() {
    let http = MockHttp::new();
    http.push(200, "");
    assert_eq!(revoke_report(OauthProvider::Gmail, "RT", &http), RevokeOutcome::Revoked);
    assert_eq!(http.field(0, "token").as_deref(), Some("RT"));
    http.push(400, r#"{"error":"invalid_token"}"#);
    assert_eq!(revoke_report(OauthProvider::Gmail, "RT", &http), RevokeOutcome::Revoked);
    http.push(503, r#"{"error":"unavailable"}"#);
    match revoke_report(OauthProvider::Gmail, "RT-secret", &http) {
        RevokeOutcome::Failed(why) => {
            assert!(why.contains("503") && !why.contains("RT-secret"), "{why}")
        }
        other => panic!("expected Failed, got {other:?}"),
    }
    let none = MockHttp::new();
    assert_eq!(revoke_report(OauthProvider::Microsoft, "RT", &none), RevokeOutcome::Unsupported);
    assert_eq!(none.calls(), 0);
}

#[test]
fn link_errors_teach_admin_consent_ca_blocks_and_app_setup() {
    test_byo::clear();
    let e = |d: &str| OauthError::Provider {
        error: "invalid_grant".into(),
        description: Some(d.into()),
    };
    let f = classify_link_error(
        OauthProvider::Microsoft,
        &e("AADSTS65001: The user or administrator has not consented"),
        "cid-1",
    );
    assert_eq!(f.code, "admin_consent_required");
    assert_eq!(
        f.admin_consent_url.as_deref(),
        Some("https://login.microsoftonline.com/organizations/adminconsent?client_id=cid-1")
    );
    assert_eq!(
        classify_link_error(OauthProvider::Microsoft, &e("AADSTS53003: Access blocked by CA"), "c")
            .code,
        "device_code_blocked"
    );
    let pc =
        classify_link_error(OauthProvider::Microsoft, &e("AADSTS7000218: client_assertion"), "c");
    assert!(pc.code == "client_misconfigured" && pc.hint.contains("Allow public client flows"));
    assert_eq!(
        classify_link_error(OauthProvider::Microsoft, &OauthError::Http("down".into()), "c").code,
        "oauth_error"
    );
}

#[test]
fn personal_account_refusals_teach_the_owner_how_to_allow_them() {
    test_byo::clear();
    let e = |error: &str, d: &str| OauthError::Provider {
        error: error.into(),
        description: Some(d.into()),
    };
    let personal = [
        e("invalid_request", "AADSTS50059: No tenant-identifying information found in either the request or implied by any provided credentials."),
        e("invalid_grant", "AADSTS500200: User account 'x@outlook.com' is a personal Microsoft account. Personal Microsoft accounts are not supported for this application"),
        e("invalid_grant", "AADSTS50020: User account 'x@outlook.com' from identity provider 'live.com' does not exist in tenant 'Contoso'"),
        e("invalid_grant", "AADSTS90072: User account 'x@hotmail.com' from identity provider 'live.com' does not exist in tenant"),
        e("unauthorized_client", "The client does not exist or is not enabled for consumers."),
    ];
    for err in &personal {
        let f = classify_link_error(OauthProvider::Microsoft, err, "cid");
        assert_eq!(f.code, "personal_account_not_allowed", "{err}");
        assert!(
            f.hint.starts_with("This server's Microsoft app only accepts work or school accounts.")
                && f.hint.contains("allow personal accounts on the app registration")
                && f.hint.contains(
                    &format!("{CLI_NAME} mail oauth-config set --provider microsoft --client-id <id> --tenant consumers")
                ),
            "{}",
            f.hint
        );
        assert_eq!(f.admin_consent_url, None);
    }
    // A guest from ANOTHER ORG (no live.com) is a tenant problem, not personal.
    let guest = classify_link_error(
        OauthProvider::Microsoft,
        &e("invalid_grant", "AADSTS50020: User account 'a@fabrikam.com' from identity provider 'https://sts.windows.net/x/' does not exist in tenant"),
        "cid",
    );
    assert_eq!(guest.code, "client_misconfigured");
    assert!(guest.hint.contains("--tenant <its tenant id>"), "{}", guest.hint);
    // A single-tenant app used from `common` stays the tenant hint.
    let st = classify_link_error(
        OauthProvider::Microsoft,
        &e("invalid_request", "AADSTS50194: Application 'cid' is not configured as a multi-tenant application."),
        "cid",
    );
    assert_eq!(st.code, "client_misconfigured");
    // Gmail never gets the Microsoft copy.
    let g = classify_link_error(OauthProvider::Gmail, &personal[0], "cid");
    assert_eq!(g.code, "oauth_error");
}
