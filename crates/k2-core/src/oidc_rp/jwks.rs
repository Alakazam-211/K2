//! The provider's signing keys (JWKS), cached.
//!
//! - A key set is kept for the answer's `max-age`, clamped to
//!   [`MIN_TTL_SECS`]..[`MAX_TTL_SECS`] ([`DEFAULT_TTL_SECS`] without one).
//! - A token naming a `kid` the cached set doesn't have fetches the set
//!   again, at most once per [`REFETCH_MIN_SECS`] (a provider rotating its
//!   key is picked up at once; a stream of made-up kids can't make us hammer
//!   the provider).
//! - A fetch replaces the whole set: a key the provider dropped is not
//!   trusted after the next fetch.
//! - The right to fetch is claimed under the lock before fetching
//!   ([`JwksCache::claim_fetch`]): of callers arriving together, one
//!   fetches; the others use the cached set (or, with none yet, are refused
//!   as `KeysUnavailable` and retry).
//! - An expired set that can't be fetched again is no set: every token is
//!   refused ([`RpError::KeysUnavailable`]).
//! - A key must fit the token's algorithm: `RSA` for RS256, `EC` on P-256
//!   for ES256. A key's own `alg`, if given, must be the token's; its `use`,
//!   if given, must be `sig`. Symmetric (`oct`) keys are never used.

use std::collections::HashMap;

use jsonwebtoken::DecodingKey;
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::Value;

use super::{OidcHttp, RpError};

pub const DEFAULT_TTL_SECS: i64 = 600;
pub const MIN_TTL_SECS: i64 = 60;
pub const MAX_TTL_SECS: i64 = 86_400;
/// An unknown `kid` (or a failing provider) is fetched again at most this
/// often.
pub const REFETCH_MIN_SECS: i64 = 60;
// An expired set must always be fetchable again: no set lives shorter than
// the refetch limit.
const _: () = assert!(MIN_TTL_SECS >= REFETCH_MIN_SECS);

/// One published key, as much of RFC 7517 as the checks need.
#[derive(Debug, Clone, Deserialize)]
pub struct Jwk {
    #[serde(default)]
    pub kid: Option<String>,
    pub kty: String,
    #[serde(default)]
    pub alg: Option<String>,
    #[serde(default, rename = "use")]
    pub use_: Option<String>,
    #[serde(default)]
    pub crv: Option<String>,
    #[serde(default)]
    pub n: Option<String>,
    #[serde(default)]
    pub e: Option<String>,
    #[serde(default)]
    pub x: Option<String>,
    #[serde(default)]
    pub y: Option<String>,
}

impl Jwk {
    /// Does this key fit a token signed with `alg`?
    fn fits(&self, alg: &str) -> bool {
        let type_ok = match alg {
            "RS256" => self.kty == "RSA" && self.n.is_some() && self.e.is_some(),
            "ES256" => self.kty == "EC" && self.crv.as_deref() == Some("P-256") && self.x.is_some() && self.y.is_some(),
            _ => false,
        };
        type_ok && self.alg.as_deref().is_none_or(|a| a == alg) && self.use_.as_deref().is_none_or(|u| u == "sig")
    }

    fn decoding_key(&self, alg: &str) -> Result<DecodingKey, RpError> {
        let bad = |_| RpError::UnknownKey;
        match alg {
            "RS256" => DecodingKey::from_rsa_components(self.n.as_deref().unwrap_or(""), self.e.as_deref().unwrap_or(""))
                .map_err(bad),
            "ES256" => DecodingKey::from_ec_components(self.x.as_deref().unwrap_or(""), self.y.as_deref().unwrap_or(""))
                .map_err(bad),
            _ => Err(RpError::UnknownKey),
        }
    }
}

struct Entry {
    keys: Option<Vec<Jwk>>,
    expires_at: i64,
    /// When the last fetch was claimed (set under the lock before fetching).
    last_attempt: i64,
}

/// The cache, one entry per JWKS URL. One per server; the daemon holds it.
#[derive(Default)]
pub struct JwksCache {
    inner: Mutex<HashMap<String, Entry>>,
    /// Calls to [`JwksCache::key_for`], for tests that pin a token
    /// was refused before any key was looked at.
    #[cfg(test)]
    lookups: std::sync::atomic::AtomicUsize,
}

fn parse(body: &str) -> Result<Vec<Jwk>, RpError> {
    let v: Value = serde_json::from_str(body).map_err(|_| RpError::Fetch("the key set isn't JSON"))?;
    let keys = v.get("keys").and_then(Value::as_array).ok_or(RpError::Fetch("the key set has no keys"))?;
    // A key we can't read is skipped, not fatal: providers publish kinds
    // we don't use (encryption keys, other curves).
    Ok(keys.iter().filter_map(|k| serde_json::from_value::<Jwk>(k.clone()).ok()).collect())
}

impl JwksCache {
    pub fn new() -> JwksCache {
        JwksCache::default()
    }

    /// May this caller fetch `url` now? Decided and recorded in one step
    /// under the lock, before any fetch, so of many callers at once (a
    /// burst of tokens naming a new kid) exactly one fetches; the rest use
    /// what is cached. One fetch per [`REFETCH_MIN_SECS`] per URL. A set
    /// lives at least [`MIN_TTL_SECS`] (= that), so an expired set can
    /// always be fetched again.
    pub(crate) fn claim_fetch(&self, url: &str, now: i64) -> bool {
        let mut m = self.inner.lock();
        match m.get_mut(url) {
            None => {
                m.insert(url.to_string(), Entry { keys: None, expires_at: 0, last_attempt: now });
                true
            }
            Some(e) if now.saturating_sub(e.last_attempt) >= REFETCH_MIN_SECS => {
                e.last_attempt = now;
                true
            }
            Some(_) => false,
        }
    }

    /// Fetch `url` (the caller holds the claim) and store what came back.
    /// A failed fetch keeps the old set until it expires.
    fn refresh(&self, http: &dyn OidcHttp, url: &str, now: i64) {
        let got = http.get(url).and_then(|f| {
            if !(200..300).contains(&f.status) {
                return Err(RpError::Fetch("the key set answered with an error status"));
            }
            let ttl = f.max_age.map(|a| i64::try_from(a).unwrap_or(MAX_TTL_SECS)).unwrap_or(DEFAULT_TTL_SECS);
            Ok((parse(&f.body)?, ttl.clamp(MIN_TTL_SECS, MAX_TTL_SECS)))
        });
        if let Ok((keys, ttl)) = got {
            let mut m = self.inner.lock();
            let e = m.entry(url.to_string()).or_insert(Entry { keys: None, expires_at: 0, last_attempt: now });
            e.keys = Some(keys);
            e.expires_at = now.saturating_add(ttl);
        }
    }

    /// The usable set now (`None`: expired or never fetched).
    fn live(&self, url: &str, now: i64) -> Option<Vec<Jwk>> {
        self.inner.lock().get(url).and_then(|e| e.keys.clone().filter(|_| now < e.expires_at))
    }

    /// The key to check a token with `kid` (if any) and `alg`.
    pub fn key_for(&self, http: &dyn OidcHttp, url: &str, kid: Option<&str>, alg: &str, now: i64) -> Result<DecodingKey, RpError> {
        #[cfg(test)]
        self.lookups.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let pick = |keys: &[Jwk]| -> Option<Jwk> {
            let fitting: Vec<&Jwk> = keys.iter().filter(|k| k.fits(alg)).collect();
            match kid {
                Some(id) => fitting.into_iter().find(|k| k.kid.as_deref() == Some(id)).cloned(),
                // No kid: only when exactly one key could have signed it.
                None if fitting.len() == 1 => fitting.first().map(|k| (*k).clone()),
                None => None,
            }
        };
        let mut live = self.live(url, now);
        let found = live.as_deref().and_then(pick);
        if found.is_none() && self.claim_fetch(url, now) {
            self.refresh(http, url, now);
            live = self.live(url, now);
        }
        let Some(keys) = live else {
            return Err(RpError::KeysUnavailable);
        };
        let key = found.or_else(|| pick(&keys)).ok_or(RpError::UnknownKey)?;
        key.decoding_key(alg)
    }

    /// How many times [`JwksCache::key_for`] was called (tests only).
    #[cfg(test)]
    pub(crate) fn lookups(&self) -> usize {
        self.lookups.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// When the set for `url` was last fetched, for a status view.
    pub fn expires_at(&self, url: &str) -> Option<i64> {
        self.inner.lock().get(url).filter(|e| e.keys.is_some()).map(|e| e.expires_at)
    }
}
