//! The OIDC relying-party core (plan-sso-hydra-mfa S1, 0.47.2): this server
//! signs a person in through a company's identity provider (Okta, Entra,
//! Google Workspace, any OpenID provider).
//!
//! - **Discovery** ([`discover`]): `<issuer>/.well-known/openid-configuration`;
//!   the document's `issuer` must equal the configured one exactly, every
//!   endpoint must be `https`, and a provider that lists its PKCE methods
//!   must list `S256`.
//! - **Keys** ([`jwks::JwksCache`]): the provider's JWKS, cached for its
//!   max-age (clamped), fetched again for an unknown `kid` at most once a
//!   minute; keys that a fetch drops stop being trusted at once; no usable
//!   keys means every token is refused.
//! - **The request** ([`start`]): authorization code flow with PKCE (S256),
//!   `state` and `nonce`, 32 random bytes each. The [`Attempt`] the server
//!   keeps holds the verifier; the URL carries only the challenge.
//!   [`Attempts`] keeps attempts for 10 minutes and gives each out once.
//! - **The callback** ([`check_callback`]): `state` (constant-time), the
//!   attempt's age, RFC 9207's `iss` (must be the attempt's issuer; required
//!   when the provider says it sends one), the provider's `error`.
//! - **The ID token** ([`verify_id_token`]): `alg` on the connection's
//!   allow-list (RS256 / ES256; `none` and every `HS*` refused before any
//!   key is looked at); the JWK's type and curve must fit the `alg`; then
//!   the signature; then our own claim checks, in one place: `iss` exact,
//!   `aud` holds the client id (several audiences need `azp`), `azp`,
//!   `exp`, `nbf`, `iat` (not ahead, not before the attempt), `nonce`,
//!   `sub`.
//!
//! Every network effect goes through [`OidcHttp`], so the whole module runs
//! headless against the mock provider in [`mock_op`] (S7). The daemon's
//! production client (through its egress gate) is S2's. Nothing maps the
//! verified claims to a login here (S2), and no route, CLI verb or setting
//! reaches this module yet: it is dark.
//!
//! No error, log line or `Debug` output carries a code, verifier, state,
//! nonce, token or client secret.

pub mod jwks;

#[cfg(test)]
pub(crate) mod mock_op;
#[cfg(test)]
mod test_keys;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub use jwks::JwksCache;

/// Clock skew allowed on `exp`, `nbf` and `iat`.
pub const SKEW_SECS: i64 = 60;
/// An attempt (state, nonce, verifier) lives this long and is used once.
pub const ATTEMPT_TTL_SECS: i64 = 600;
/// Attempts kept at most (the oldest go first).
pub const MAX_ATTEMPTS: usize = 1000;
/// Random bytes in `state`, `nonce` and the PKCE verifier.
const RANDOM_BYTES: usize = 32;
/// Longest `sub` accepted (OIDC Core: 255 ASCII characters).
const MAX_SUB: usize = 255;

/// The only signature algorithms this core can be set to accept.
pub const ALGS_SUPPORTED: &[&str] = &["RS256", "ES256"];

/// The browser cookie that ties a callback to the browser that started the
/// sign-in (M1+ sets it; nothing does yet). Neutral on purpose: no product
/// name, so a white-label build and a rebrand don't change it, and
/// `__Host-` makes the browser keep it Secure, host-only and on path `/`.
pub const STATE_COOKIE: &str = "__Host-sso_state";
/// The second-step (MFA) cookie, the same rules.
pub const SECOND_STEP_COOKIE: &str = "__Host-second_step";

/// Why a step was refused. `code()` is a stable word for audit rows and
/// tests; `Display` is fixed words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpError {
    /// The connection's own settings are wrong.
    Config(&'static str),
    /// The provider couldn't be reached or answered badly (fixed words).
    Fetch(&'static str),
    /// Discovery answered for another issuer.
    DiscoveryIssuer,
    /// An endpoint isn't `https`.
    InsecureEndpoint,
    /// The provider says it doesn't do PKCE S256.
    NoPkce,
    /// The callback's `state` doesn't match, or no attempt has it.
    StateMismatch,
    /// The attempt is older than [`ATTEMPT_TTL_SECS`].
    AttemptExpired,
    /// The callback's `iss` is missing (when required) or another
    /// provider's (RFC 9207 mix-up).
    MixUp,
    /// The attempt was made for another connection.
    WrongConnection,
    /// The provider answered with an error instead of a code.
    ProviderError,
    /// Not the shape it should be (callback, token answer, token).
    Malformed(&'static str),
    /// The token's `alg` isn't on the allow-list.
    AlgNotAllowed,
    /// No published key fits the token (unknown `kid`, wrong type).
    UnknownKey,
    /// The provider's keys have expired and can't be fetched.
    KeysUnavailable,
    /// The signature doesn't verify.
    BadSignature,
    /// `iss` isn't the connection's issuer.
    WrongIssuer,
    /// `aud` doesn't hold the client id.
    WrongAudience,
    /// `azp` is missing (several audiences) or isn't the client id.
    WrongAzp,
    /// `exp` has passed.
    Expired,
    /// `nbf` is still ahead.
    NotYetValid,
    /// `iat` is ahead of now, or before the attempt began.
    BadIssuedAt,
    /// `nonce` isn't the attempt's.
    NonceMismatch,
}

impl RpError {
    pub fn code(&self) -> &'static str {
        match self {
            RpError::Config(_) => "sso_config",
            RpError::Fetch(_) => "sso_fetch",
            RpError::DiscoveryIssuer => "sso_discovery_issuer",
            RpError::InsecureEndpoint => "sso_insecure_endpoint",
            RpError::NoPkce => "sso_no_pkce",
            RpError::StateMismatch => "sso_state",
            RpError::AttemptExpired => "sso_attempt_expired",
            RpError::MixUp => "sso_mix_up",
            RpError::WrongConnection => "sso_wrong_connection",
            RpError::ProviderError => "sso_provider_error",
            RpError::Malformed(_) => "sso_malformed",
            RpError::AlgNotAllowed => "sso_alg",
            RpError::UnknownKey => "sso_unknown_key",
            RpError::KeysUnavailable => "sso_keys_unavailable",
            RpError::BadSignature => "sso_signature",
            RpError::WrongIssuer => "sso_issuer",
            RpError::WrongAudience => "sso_audience",
            RpError::WrongAzp => "sso_azp",
            RpError::Expired => "sso_expired",
            RpError::NotYetValid => "sso_not_yet_valid",
            RpError::BadIssuedAt => "sso_iat",
            RpError::NonceMismatch => "sso_nonce",
        }
    }
}

impl std::fmt::Display for RpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RpError::Config(w) | RpError::Fetch(w) | RpError::Malformed(w) => write!(f, "{}: {w}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for RpError {}

/// What a GET of a JSON document gave: the body and its `max-age`, if any.
pub struct Fetched {
    pub status: u16,
    pub body: String,
    pub max_age: Option<u64>,
}

/// Every network effect of the relying party, behind one seam (the mail
/// OAuth engine's pattern, `k2_daemon::mail::oauth::HttpClient`). The
/// production client is the daemon's egress-gated one (S2); tests use
/// [`mock_op`].
///
/// **The contract an implementation keeps** (the checks above it assume it;
/// S2 writes it with a test per line):
/// - **https only**, with certificate and host-name checks on; an `http:`
///   URL is refused before any connection (discovery already refuses one,
///   this is the second wall).
/// - **No redirects followed**, or only to the same origin (scheme, host
///   and port) over https; a redirect elsewhere is an error, never a
///   second request. A token request (it carries the code, the PKCE
///   verifier and maybe the client secret) follows none.
/// - **Through the daemon's egress gate**: the box's outbound rules apply,
///   and a name that resolves to a loopback, link-local or private address
///   is refused unless the owner allowed that provider by name.
/// - **A body cap**: at most 256 KiB read (discovery and a key set are a
///   few KiB); over it is an error, not a truncated body.
/// - **Timeouts**: 5 s to connect, 10 s for the whole request; a slow
///   provider fails the step, it never holds a sign-in (or the key-set
///   fetch claim, [`JwksCache`]) open.
/// - **`max_age`** only from `Cache-Control: max-age` of a 2xx answer;
///   the cache clamps it.
/// - **Errors carry no secrets**: [`RpError::Fetch`] takes a fixed phrase,
///   never the URL's query, the form, a header or the body.
pub trait OidcHttp: Send + Sync {
    /// GET a JSON document (discovery, JWKS).
    fn get(&self, url: &str) -> Result<Fetched, RpError>;
    /// POST a form (the token request). With `basic`, client
    /// authentication by `Authorization: Basic`.
    fn post_form(&self, url: &str, form: &[(&str, &str)], basic: Option<(&str, &str)>) -> Result<Fetched, RpError>;
}

/// One IdP connection, as the owner set it up (S2 stores it; the client
/// secret comes from the vault).
pub struct RpConfig {
    /// The connection's id (one server may have several).
    pub id: String,
    /// The issuer, exactly as the provider spells it.
    pub issuer: String,
    pub client_id: String,
    /// `None` for a public client (PKCE only).
    pub client_secret: Option<Zeroizing<String>>,
    /// The one callback URL registered at the provider, built from this
    /// server's names (never from a request).
    pub redirect_uri: String,
    pub scopes: Vec<String>,
    /// A subset of [`ALGS_SUPPORTED`].
    pub algs: Vec<String>,
}

impl std::fmt::Debug for RpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RpConfig")
            .field("id", &self.id)
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("client_secret", &self.client_secret.as_ref().map(|_| "***"))
            .field("redirect_uri", &self.redirect_uri)
            .field("algs", &self.algs)
            .finish()
    }
}

fn is_https(u: &str) -> bool {
    url::Url::parse(u).is_ok_and(|p| p.scheme() == "https" && p.host_str().is_some_and(|h| !h.is_empty()))
}

impl RpConfig {
    /// Check the settings: an `https` issuer and callback, a client id, the
    /// `openid` scope, and algorithms only from [`ALGS_SUPPORTED`].
    pub fn validate(&self) -> Result<(), RpError> {
        if self.id.trim().is_empty() || self.client_id.trim().is_empty() {
            return Err(RpError::Config("a connection needs an id and a client id"));
        }
        if !is_https(&self.issuer) || !is_https(&self.redirect_uri) {
            return Err(RpError::Config("the issuer and the callback must be https"));
        }
        if !self.scopes.iter().any(|s| s == "openid") {
            return Err(RpError::Config("the scopes must include openid"));
        }
        if self.algs.is_empty() || self.algs.iter().any(|a| !ALGS_SUPPORTED.contains(&a.as_str())) {
            return Err(RpError::Config("algorithms must be RS256 and/or ES256"));
        }
        Ok(())
    }
}

/// What discovery found (only what the relying party uses).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderMeta {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
    /// RFC 9207 `authorization_response_iss_parameter_supported`.
    pub iss_param_supported: bool,
}

fn json_body(f: &Fetched) -> Result<Map<String, Value>, RpError> {
    if !(200..300).contains(&f.status) {
        return Err(RpError::Fetch("the provider answered with an error status"));
    }
    match serde_json::from_str::<Value>(&f.body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(RpError::Fetch("the provider's answer isn't a JSON object")),
    }
}

/// Fetch and check the provider's discovery document.
pub fn discover(http: &dyn OidcHttp, cfg: &RpConfig) -> Result<ProviderMeta, RpError> {
    cfg.validate()?;
    let url = format!("{}/.well-known/openid-configuration", cfg.issuer.trim_end_matches('/'));
    let doc = json_body(&http.get(&url)?)?;
    let s = |k: &'static str| doc.get(k).and_then(Value::as_str).map(str::to_string).ok_or(RpError::Malformed(k));
    let issuer = s("issuer")?;
    if issuer != cfg.issuer {
        return Err(RpError::DiscoveryIssuer);
    }
    let meta = ProviderMeta {
        issuer,
        authorization_endpoint: s("authorization_endpoint")?,
        token_endpoint: s("token_endpoint")?,
        jwks_uri: s("jwks_uri")?,
        iss_param_supported: doc.get("authorization_response_iss_parameter_supported").and_then(Value::as_bool) == Some(true),
    };
    for e in [&meta.authorization_endpoint, &meta.token_endpoint, &meta.jwks_uri] {
        if !is_https(e) {
            return Err(RpError::InsecureEndpoint);
        }
    }
    if let Some(methods) = doc.get("code_challenge_methods_supported").and_then(Value::as_array) {
        if !methods.iter().any(|m| m.as_str() == Some("S256")) {
            return Err(RpError::NoPkce);
        }
    }
    Ok(meta)
}

fn random_b64() -> Result<Zeroizing<String>, RpError> {
    let mut b = Zeroizing::new([0u8; RANDOM_BYTES]);
    getrandom::getrandom(&mut b[..]).map_err(|_| RpError::Config("no randomness"))?;
    Ok(Zeroizing::new(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&b[..])))
}

/// The PKCE S256 challenge for `verifier` (RFC 7636 §4.2).
pub fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// One sign-in in flight: what the server keeps between sending the person
/// to the provider and the callback. `Debug` hides the secrets.
pub struct Attempt {
    pub connection_id: String,
    pub issuer: String,
    pub state: Zeroizing<String>,
    pub nonce: Zeroizing<String>,
    pub verifier: Zeroizing<String>,
    pub created_at: i64,
}

impl std::fmt::Debug for Attempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attempt")
            .field("connection_id", &self.connection_id)
            .field("issuer", &self.issuer)
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}

/// [`start`]'s answer: where to send the person, and the attempt to keep.
#[derive(Debug)]
pub struct AuthRequest {
    pub url: String,
    pub attempt: Attempt,
}

/// Begin a sign-in: a fresh `state`, `nonce` and PKCE verifier, and the
/// authorization URL.
pub fn start(cfg: &RpConfig, meta: &ProviderMeta, now: i64) -> Result<AuthRequest, RpError> {
    cfg.validate()?;
    if meta.issuer != cfg.issuer {
        return Err(RpError::DiscoveryIssuer);
    }
    let attempt = Attempt {
        connection_id: cfg.id.clone(),
        issuer: cfg.issuer.clone(),
        state: random_b64()?,
        nonce: random_b64()?,
        verifier: random_b64()?,
        created_at: now,
    };
    let mut u = url::Url::parse(&meta.authorization_endpoint).map_err(|_| RpError::Malformed("authorization_endpoint"))?;
    u.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &cfg.client_id)
        .append_pair("redirect_uri", &cfg.redirect_uri)
        .append_pair("scope", &cfg.scopes.join(" "))
        .append_pair("state", &attempt.state)
        .append_pair("nonce", &attempt.nonce)
        .append_pair("code_challenge", &pkce_challenge(&attempt.verifier))
        .append_pair("code_challenge_method", "S256");
    Ok(AuthRequest { url: u.into(), attempt })
}

/// Attempts in flight, each given out once. Keyed by a SHA-256 of `state`,
/// so a lookup's timing says nothing about a state.
#[derive(Default)]
pub struct Attempts {
    inner: Mutex<HashMap<String, Attempt>>,
}

fn state_key(state: &str) -> String {
    Sha256::digest(state.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

impl Attempts {
    pub fn new() -> Attempts {
        Attempts::default()
    }

    /// Keep `a`; drops expired attempts, and the oldest past [`MAX_ATTEMPTS`].
    pub fn put(&self, a: Attempt, now: i64) {
        let mut m = self.inner.lock();
        m.retain(|_, v| now <= v.created_at.saturating_add(ATTEMPT_TTL_SECS));
        while m.len() >= MAX_ATTEMPTS {
            let oldest = m.iter().min_by_key(|(_, v)| v.created_at).map(|(k, _)| k.clone());
            match oldest {
                Some(k) => m.remove(&k),
                None => break,
            };
        }
        m.insert(state_key(&a.state), a);
    }

    /// The attempt for `state`, removed: a second callback with the same
    /// state finds nothing.
    pub fn take(&self, state: &str) -> Option<Attempt> {
        self.inner.lock().remove(&state_key(state))
    }

    pub fn len(&self) -> usize {
        self.inner.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The query of the callback request.
#[derive(Debug, Default, Clone)]
pub struct CallbackParams {
    pub code: Option<String>,
    pub state: Option<String>,
    pub iss: Option<String>,
    pub error: Option<String>,
}

/// Check the callback against its attempt; the authorization code on
/// success.
pub fn check_callback(attempt: &Attempt, meta: &ProviderMeta, p: &CallbackParams, now: i64) -> Result<String, RpError> {
    let state = p.state.as_deref().ok_or(RpError::StateMismatch)?;
    if !bool::from(state.as_bytes().ct_eq(attempt.state.as_bytes())) {
        return Err(RpError::StateMismatch);
    }
    if now > attempt.created_at.saturating_add(ATTEMPT_TTL_SECS) {
        return Err(RpError::AttemptExpired);
    }
    match p.iss.as_deref() {
        Some(iss) if iss != attempt.issuer => return Err(RpError::MixUp),
        None if meta.iss_param_supported => return Err(RpError::MixUp),
        _ => {}
    }
    if meta.issuer != attempt.issuer {
        return Err(RpError::MixUp);
    }
    if p.error.is_some() {
        return Err(RpError::ProviderError);
    }
    match p.code.as_deref() {
        Some(c) if !c.is_empty() && c.len() <= 2048 => Ok(c.to_string()),
        _ => Err(RpError::Malformed("code")),
    }
}

/// What a checked ID token says about the person. S2 maps it to a login.
#[derive(Debug, Clone, PartialEq)]
pub struct IdClaims {
    pub issuer: String,
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
    /// `amr` (authentication methods), for S4's "the IdP did MFA" option.
    pub amr: Vec<String>,
    pub acr: Option<String>,
    pub expires_at: i64,
}

/// Redeem the callback's code at the token endpoint and check the ID token
/// it returns.
pub fn redeem(
    http: &dyn OidcHttp,
    cfg: &RpConfig,
    meta: &ProviderMeta,
    keys: &JwksCache,
    attempt: &Attempt,
    code: &str,
    now: i64,
) -> Result<IdClaims, RpError> {
    cfg.validate()?;
    if attempt.connection_id != cfg.id || attempt.issuer != cfg.issuer {
        return Err(RpError::WrongConnection);
    }
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", cfg.redirect_uri.as_str()),
        ("code_verifier", attempt.verifier.as_str()),
    ];
    let basic = cfg.client_secret.as_ref().map(|s| (cfg.client_id.as_str(), s.as_str()));
    if basic.is_none() {
        form.push(("client_id", cfg.client_id.as_str()));
    }
    let answer = json_body(&http.post_form(&meta.token_endpoint, &form, basic)?)?;
    let token = answer.get("id_token").and_then(Value::as_str).ok_or(RpError::Malformed("id_token"))?;
    verify_id_token(http, cfg, meta, keys, attempt, token, now)
}

fn b64_json(seg: &str) -> Result<Map<String, Value>, RpError> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(seg.trim_end_matches('='))
        .map_err(|_| RpError::Malformed("token"))?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(RpError::Malformed("token")),
    }
}

fn num(c: &Map<String, Value>, k: &'static str) -> Result<Option<i64>, RpError> {
    match c.get(k) {
        None => Ok(None),
        Some(v) => v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).map(Some).ok_or(RpError::Malformed(k)),
    }
}

/// Check an ID token for `attempt` (see the module doc for the order).
pub fn verify_id_token(
    http: &dyn OidcHttp,
    cfg: &RpConfig,
    meta: &ProviderMeta,
    keys: &JwksCache,
    attempt: &Attempt,
    token: &str,
    now: i64,
) -> Result<IdClaims, RpError> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 || parts[0].is_empty() || parts[1].is_empty() {
        return Err(RpError::Malformed("token"));
    }
    // 1. The algorithm, from the raw header, before any key: `none` and
    //    `HS*` never reach a key lookup.
    let header = b64_json(parts[0])?;
    let alg_name = header.get("alg").and_then(Value::as_str).ok_or(RpError::Malformed("alg"))?;
    // This connection's list (a connection may turn ES256 off).
    if !cfg.algs.iter().any(|a| a == alg_name) {
        return Err(RpError::AlgNotAllowed);
    }
    // The only algorithms this core verifies, whatever a config says (a
    // config that skipped `validate` and lists HS256 or none still gets
    // nothing else). Keep this list in step with ALGS_SUPPORTED.
    let alg = match alg_name {
        "RS256" => jsonwebtoken::Algorithm::RS256,
        "ES256" => jsonwebtoken::Algorithm::ES256,
        _ => return Err(RpError::AlgNotAllowed),
    };
    // 2. The key: published, and of the type the algorithm needs.
    let kid = header.get("kid").and_then(Value::as_str);
    let key = keys.key_for(http, &meta.jwks_uri, kid, alg_name, now)?;
    // 3. The signature, with exactly that one algorithm. Claims are ours.
    let mut v = jsonwebtoken::Validation::new(alg);
    v.algorithms = vec![alg];
    v.validate_exp = false;
    v.validate_nbf = false;
    v.validate_aud = false;
    v.required_spec_claims.clear();
    v.leeway = 0;
    let claims = match jsonwebtoken::decode::<Map<String, Value>>(token, &key, &v) {
        Ok(d) => d.claims,
        Err(e) => {
            use jsonwebtoken::errors::ErrorKind as K;
            return Err(match e.kind() {
                K::InvalidSignature | K::InvalidEcdsaKey | K::InvalidRsaKey(_) | K::InvalidAlgorithm | K::InvalidKeyFormat => {
                    RpError::BadSignature
                }
                _ => RpError::Malformed("token"),
            });
        }
    };
    check_claims(cfg, attempt, &claims, now)
}

/// The claim checks, all here (OIDC Core §3.1.3.7).
fn check_claims(cfg: &RpConfig, attempt: &Attempt, c: &Map<String, Value>, now: i64) -> Result<IdClaims, RpError> {
    let iss = c.get("iss").and_then(Value::as_str).ok_or(RpError::WrongIssuer)?;
    if iss != cfg.issuer || iss != attempt.issuer {
        return Err(RpError::WrongIssuer);
    }
    let auds: Vec<&str> = match c.get("aud") {
        Some(Value::String(s)) => vec![s.as_str()],
        Some(Value::Array(a)) => a.iter().map(|v| v.as_str().ok_or(RpError::Malformed("aud"))).collect::<Result<_, _>>()?,
        _ => return Err(RpError::WrongAudience),
    };
    if !auds.contains(&cfg.client_id.as_str()) {
        return Err(RpError::WrongAudience);
    }
    match c.get("azp").map(|v| v.as_str()) {
        Some(Some(azp)) if azp == cfg.client_id => {}
        Some(_) => return Err(RpError::WrongAzp),
        None if auds.len() > 1 => return Err(RpError::WrongAzp),
        None => {}
    }
    let exp = num(c, "exp")?.ok_or(RpError::Malformed("exp"))?;
    if now > exp.saturating_add(SKEW_SECS) {
        return Err(RpError::Expired);
    }
    if let Some(nbf) = num(c, "nbf")? {
        if nbf > now.saturating_add(SKEW_SECS) {
            return Err(RpError::NotYetValid);
        }
    }
    let iat = num(c, "iat")?.ok_or(RpError::Malformed("iat"))?;
    if iat > now.saturating_add(SKEW_SECS) || iat < attempt.created_at.saturating_sub(SKEW_SECS) {
        return Err(RpError::BadIssuedAt);
    }
    let nonce = c.get("nonce").and_then(Value::as_str).ok_or(RpError::NonceMismatch)?;
    if !bool::from(nonce.as_bytes().ct_eq(attempt.nonce.as_bytes())) {
        return Err(RpError::NonceMismatch);
    }
    let sub = c.get("sub").and_then(Value::as_str).ok_or(RpError::Malformed("sub"))?;
    if sub.is_empty() || sub.len() > MAX_SUB {
        return Err(RpError::Malformed("sub"));
    }
    let str_of = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_string);
    Ok(IdClaims {
        issuer: iss.to_string(),
        subject: sub.to_string(),
        email: str_of("email"),
        email_verified: matches!(c.get("email_verified"), Some(Value::Bool(true)))
            || c.get("email_verified").and_then(Value::as_str) == Some("true"),
        name: str_of("name"),
        amr: c
            .get("amr")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default(),
        acr: str_of("acr"),
        expires_at: exp,
    })
}
