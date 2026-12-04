//! S7: a tiny OpenID provider for headless tests. No network: it answers
//! through [`OidcHttp`] in process. Several providers sit on one
//! [`MockNet`] (the mix-up case needs a second issuer).
//!
//! It serves discovery, a JWKS it can rotate, and a token endpoint that
//! checks the PKCE verifier against the challenge it saw at "authorize".
//! It mints ID tokens with any claims and any of its keys, and the shapes a
//! provider should never send: `alg: none`, HS256, a wrong signature.
//!
//! Test only (`#[cfg(test)]`); the keys are throwaway ([`super::test_keys`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};

use super::test_keys as tk;
use super::{pkce_challenge, Fetched, OidcHttp, RpError};

/// A signing key the mock holds: its kid, algorithm, private PEM and JWK.
#[derive(Clone)]
pub struct MockKey {
    pub kid: String,
    pub alg: &'static str,
    pem: &'static str,
    pub jwk: Value,
}

impl MockKey {
    fn rsa(kid: &str, pem: &'static str, n: &str) -> MockKey {
        MockKey {
            kid: kid.into(),
            alg: "RS256",
            pem,
            jwk: json!({"kty": "RSA", "kid": kid, "use": "sig", "alg": "RS256", "n": n, "e": tk::RSA_E}),
        }
    }
    pub fn rsa_a() -> MockKey {
        MockKey::rsa("rsa-a", tk::RSA_A_P8, tk::RSA_A_N)
    }
    pub fn rsa_b() -> MockKey {
        MockKey::rsa("rsa-b", tk::RSA_B_P8, tk::RSA_B_N)
    }
    pub fn rsa_other() -> MockKey {
        MockKey::rsa("rsa-other", tk::RSA_OTHER_P8, tk::RSA_OTHER_N)
    }
    pub fn ec_a() -> MockKey {
        MockKey {
            kid: "ec-a".into(),
            alg: "ES256",
            pem: tk::EC_A_P8,
            jwk: json!({"kty": "EC", "kid": "ec-a", "use": "sig", "crv": "P-256", "x": tk::EC_A_X, "y": tk::EC_A_Y}),
        }
    }
    /// The same key published under another kid (a header that names it).
    pub fn with_kid(mut self, kid: &str) -> MockKey {
        self.kid = kid.into();
        self.jwk["kid"] = json!(kid);
        self
    }
}

/// What the token endpoint saw on its last request.
#[derive(Debug, Clone, Default)]
pub struct TokenRequest {
    pub form: HashMap<String, String>,
    pub basic: Option<(String, String)>,
}

/// One provider.
pub struct MockOp {
    pub issuer: String,
    discovery: Mutex<Map<String, Value>>,
    published: Mutex<Vec<Value>>,
    max_age: Mutex<Option<u64>>,
    jwks_down: AtomicBool,
    /// Milliseconds the key set takes to answer (a slow provider).
    jwks_delay_ms: AtomicU64,
    pub jwks_fetches: AtomicUsize,
    /// code → (PKCE challenge it was issued for, ID token to return)
    codes: Mutex<HashMap<String, (String, String)>>,
    pub last_token_request: Mutex<Option<TokenRequest>>,
}

impl MockOp {
    /// A provider at `issuer` publishing `keys`.
    pub fn new(issuer: &str, keys: &[MockKey]) -> Arc<MockOp> {
        let d = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize"),
            "token_endpoint": format!("{issuer}/token"),
            "jwks_uri": format!("{issuer}/jwks"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256", "ES256"],
            "code_challenge_methods_supported": ["S256"],
            "authorization_response_iss_parameter_supported": true,
        });
        Arc::new(MockOp {
            issuer: issuer.into(),
            discovery: Mutex::new(d.as_object().cloned().unwrap_or_default()),
            published: Mutex::new(keys.iter().map(|k| k.jwk.clone()).collect()),
            max_age: Mutex::new(Some(300)),
            jwks_down: AtomicBool::new(false),
            jwks_delay_ms: AtomicU64::new(0),
            jwks_fetches: AtomicUsize::new(0),
            codes: Mutex::new(HashMap::new()),
            last_token_request: Mutex::new(None),
        })
    }

    /// Change one discovery field (or remove it with `Value::Null`).
    pub fn set_discovery(&self, k: &str, v: Value) {
        let mut d = self.discovery.lock();
        if v.is_null() {
            d.remove(k);
        } else {
            d.insert(k.into(), v);
        }
    }

    /// Publish exactly `keys` (a rotation: add the new, drop the old).
    pub fn publish(&self, keys: &[MockKey]) {
        *self.published.lock() = keys.iter().map(|k| k.jwk.clone()).collect();
    }

    /// Publish raw JWK JSON (a symmetric key, odd shapes).
    pub fn publish_raw(&self, keys: Vec<Value>) {
        *self.published.lock() = keys;
    }

    pub fn set_jwks_down(&self, down: bool) {
        self.jwks_down.store(down, Ordering::SeqCst);
    }

    pub fn set_jwks_delay_ms(&self, ms: u64) {
        self.jwks_delay_ms.store(ms, Ordering::SeqCst);
    }

    pub fn fetches(&self) -> usize {
        self.jwks_fetches.load(Ordering::SeqCst)
    }

    /// The standard claims of a good ID token for `client_id` and `nonce`
    /// at `now`.
    pub fn claims(&self, client_id: &str, nonce: &str, now: i64) -> Map<String, Value> {
        json!({
            "iss": self.issuer,
            "sub": "00u-alice",
            "aud": client_id,
            "iat": now,
            "exp": now + 300,
            "nonce": nonce,
            "email": "alice@example.test",
            "email_verified": true,
            "name": "Alice",
            "amr": ["pwd", "mfa"],
        })
        .as_object()
        .cloned()
        .unwrap_or_default()
    }

    /// The person signs in at "authorize": returns the code the provider
    /// would redirect back with, remembering the challenge and the token to
    /// return for it.
    pub fn authorize(&self, auth_url: &str, id_token: String) -> String {
        let u = url::Url::parse(auth_url).expect("authorize URL parses");
        let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
        assert_eq!(q.get("code_challenge_method").map(String::as_str), Some("S256"), "PKCE S256 is sent");
        assert!(!q.contains_key("code_verifier"), "the verifier never leaves the server");
        let challenge = q.get("code_challenge").expect("a challenge").clone();
        let code = format!("code-{}", self.codes.lock().len() + 1);
        self.codes.lock().insert(code.clone(), (challenge, id_token));
        code
    }
}

/// Sign `claims` with `key` (header `alg` and `kid` from the key).
pub fn sign(key: &MockKey, claims: &Map<String, Value>) -> String {
    let alg = match key.alg {
        "RS256" => jsonwebtoken::Algorithm::RS256,
        _ => jsonwebtoken::Algorithm::ES256,
    };
    let mut h = jsonwebtoken::Header::new(alg);
    h.kid = Some(key.kid.clone());
    let ek = match key.alg {
        "RS256" => jsonwebtoken::EncodingKey::from_rsa_pem(key.pem.as_bytes()),
        _ => jsonwebtoken::EncodingKey::from_ec_pem(key.pem.as_bytes()),
    }
    .expect("test key loads");
    jsonwebtoken::encode(&h, claims, &ek).expect("sign")
}

fn b64(v: &Value) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(v).expect("json"))
}

/// A token with `alg: none` and no signature.
pub fn unsigned(claims: &Map<String, Value>, kid: &str) -> String {
    format!("{}.{}.", b64(&json!({"alg": "none", "typ": "JWT", "kid": kid})), b64(&Value::Object(claims.clone())))
}

/// An HS256 token whose HMAC key is `secret` (e.g. a public key's bytes:
/// the key-confusion shape).
pub fn hs256(claims: &Map<String, Value>, kid: &str, secret: &[u8]) -> String {
    let mut h = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    h.kid = Some(kid.into());
    jsonwebtoken::encode(&h, claims, &jsonwebtoken::EncodingKey::from_secret(secret)).expect("sign")
}

/// Several providers answering by URL prefix.
#[derive(Default)]
pub struct MockNet {
    pub ops: Vec<Arc<MockOp>>,
}

impl MockNet {
    pub fn new(ops: &[Arc<MockOp>]) -> MockNet {
        MockNet { ops: ops.to_vec() }
    }

    fn op_for(&self, url: &str) -> Option<&Arc<MockOp>> {
        self.ops.iter().find(|o| url.starts_with(&format!("{}/", o.issuer)))
    }
}

fn ok(body: Value, max_age: Option<u64>) -> Fetched {
    Fetched { status: 200, body: body.to_string(), max_age }
}

impl OidcHttp for MockNet {
    fn get(&self, url: &str) -> Result<Fetched, RpError> {
        let op = self.op_for(url).ok_or(RpError::Fetch("no such host"))?;
        let path = &url[op.issuer.len()..];
        match path {
            "/.well-known/openid-configuration" => Ok(ok(Value::Object(op.discovery.lock().clone()), None)),
            "/jwks" => {
                op.jwks_fetches.fetch_add(1, Ordering::SeqCst);
                let delay = op.jwks_delay_ms.load(Ordering::SeqCst);
                if delay > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                }
                if op.jwks_down.load(Ordering::SeqCst) {
                    return Err(RpError::Fetch("the key set can't be reached"));
                }
                Ok(ok(json!({"keys": op.published.lock().clone()}), *op.max_age.lock()))
            }
            _ => Ok(Fetched { status: 404, body: "{}".into(), max_age: None }),
        }
    }

    fn post_form(&self, url: &str, form: &[(&str, &str)], basic: Option<(&str, &str)>) -> Result<Fetched, RpError> {
        let op = self.op_for(url).ok_or(RpError::Fetch("no such host"))?;
        if &url[op.issuer.len()..] != "/token" {
            return Ok(Fetched { status: 404, body: "{}".into(), max_age: None });
        }
        let f: HashMap<String, String> = form.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        *op.last_token_request.lock() =
            Some(TokenRequest { form: f.clone(), basic: basic.map(|(a, b)| (a.to_string(), b.to_string())) });
        let code = f.get("code").cloned().unwrap_or_default();
        let Some((challenge, token)) = op.codes.lock().remove(&code) else {
            return Ok(Fetched { status: 400, body: json!({"error": "invalid_grant"}).to_string(), max_age: None });
        };
        let verifier = f.get("code_verifier").cloned().unwrap_or_default();
        if pkce_challenge(&verifier) != challenge {
            return Ok(Fetched { status: 400, body: json!({"error": "invalid_grant"}).to_string(), max_age: None });
        }
        Ok(ok(json!({"access_token": "at", "token_type": "Bearer", "id_token": token}), None))
    }
}
