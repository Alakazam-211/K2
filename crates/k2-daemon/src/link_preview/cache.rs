//! The fetch cache (`prd-link-previews-v1` §4.3, D6): in memory, keyed by
//! the caller AND the URL, so cache timing can't tell one person what
//! another previewed. Successes (the preview and K2's JPEG) last 30
//! minutes, failures 2. At most [`CAPACITY`] entries, oldest dropped first.
//! Air-gap turning on clears it.
//!
//! A posted preview's `image.ref` is honoured only when this caller's own
//! entry for the same URL holds that picture (D5).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::{FetchError, Fetched, Picture};

pub const CAPACITY: usize = 256;
pub const OK_TTL: Duration = Duration::from_secs(30 * 60);
pub const FAIL_TTL: Duration = Duration::from_secs(2 * 60);

type Key = [u8; 32];

struct Entry {
    at: Instant,
    outcome: Result<Fetched, FetchError>,
}

#[derive(Default)]
struct Inner {
    map: HashMap<Key, Entry>,
    order: VecDeque<Key>,
    airgap_seen: bool,
}

/// One cache (the daemon's is [`global`]).
#[derive(Default)]
pub struct Cache {
    inner: parking_lot::Mutex<Inner>,
}

/// The URL as the cache keys it: parsed, fragment dropped.
pub fn normalize(url: &str) -> String {
    match url::Url::parse(url.trim()) {
        Ok(mut u) => {
            u.set_fragment(None);
            u.to_string()
        }
        Err(_) => url.trim().to_string(),
    }
}

/// `sha256("lp1" ␀ len(caller) ␀ caller ␀ url)`: delimited and
/// length-prefixed, so no caller/URL pair can collide with another.
fn key(caller: &str, url: &str) -> Key {
    let mut h = Sha256::new();
    h.update(b"lp1\0");
    h.update(caller.len().to_string().as_bytes());
    h.update(b"\0");
    h.update(caller.as_bytes());
    h.update(b"\0");
    h.update(normalize(url).as_bytes());
    h.finalize().into()
}

impl Cache {
    fn guard(&self) -> parking_lot::MutexGuard<'_, Inner> {
        let mut g = self.inner.lock();
        let airgap = k2_core::airgap::enabled();
        if airgap && !g.airgap_seen {
            g.map.clear();
            g.order.clear();
        }
        g.airgap_seen = airgap;
        g
    }

    /// This caller's live entry for `url`.
    pub fn get(&self, caller: &str, url: &str) -> Option<Result<Fetched, FetchError>> {
        self.get_at(caller, url, Instant::now())
    }

    pub fn get_at(&self, caller: &str, url: &str, now: Instant) -> Option<Result<Fetched, FetchError>> {
        let g = self.guard();
        let e = g.map.get(&key(caller, url))?;
        let ttl = if e.outcome.is_ok() { OK_TTL } else { FAIL_TTL };
        (now.saturating_duration_since(e.at) < ttl).then(|| e.outcome.clone())
    }

    pub fn put(&self, caller: &str, url: &str, outcome: Result<Fetched, FetchError>) {
        self.put_at(caller, url, outcome, Instant::now());
    }

    pub fn put_at(&self, caller: &str, url: &str, outcome: Result<Fetched, FetchError>, now: Instant) {
        let mut g = self.guard();
        let k = key(caller, url);
        if g.map.insert(k, Entry { at: now, outcome }).is_none() {
            g.order.push_back(k);
        } else {
            g.order.retain(|x| *x != k);
            g.order.push_back(k);
        }
        while g.order.len() > CAPACITY {
            if let Some(old) = g.order.pop_front() {
                g.map.remove(&old);
            }
        }
    }

    /// The picture this caller's own fetch of `url` made, if its ref is
    /// `reference` and the entry is still live.
    pub fn picture(&self, caller: &str, url: &str, reference: &str) -> Option<Picture> {
        match self.get(caller, url)? {
            Ok(f) => f.picture.filter(|p| p.reference == reference),
            Err(_) => None,
        }
    }

    pub fn len(&self) -> usize {
        self.guard().map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The daemon's cache.
pub fn global() -> &'static Cache {
    static C: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    C.get_or_init(Cache::default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::egress::test_util::AirgapEnv;
    use k2_core::overlay::link_preview::LinkPreview;

    fn ok(url: &str, reference: &str) -> Result<Fetched, FetchError> {
        let picture = Picture { jpeg: vec![0xFF, 0xD8, 0xFF], width: 10, height: 10, reference: reference.into() };
        let mut preview = LinkPreview::build(url, None, Some("t"), None, None).expect("preview");
        preview.image = Some(picture.image_field());
        Ok(Fetched { preview, picture: Some(picture) })
    }

    #[test]
    fn per_caller_and_url_with_ttls() {
        let _a = AirgapEnv::set(false);
        let c = Cache::default();
        let t0 = Instant::now();
        c.put_at("owner", "https://a.test/x#frag", ok("https://a.test/x", "lp:sha256-aa"), t0);
        assert!(c.get_at("owner", "https://a.test/x", t0).is_some(), "the fragment is not part of the key");
        assert!(c.get_at("login:bob", "https://a.test/x", t0).is_none(), "caller B misses where A hit");
        assert!(c.get_at("owner", "https://a.test/y", t0).is_none());
        assert!(c.get_at("owner", "https://a.test/x", t0 + OK_TTL - Duration::from_secs(1)).is_some());
        assert!(c.get_at("owner", "https://a.test/x", t0 + OK_TTL).is_none(), "successes last 30 minutes");
        c.put_at("owner", "https://b.test/", Err(FetchError::busy()), t0);
        assert!(c.get_at("owner", "https://b.test/", t0 + FAIL_TTL - Duration::from_secs(1)).is_some());
        assert!(c.get_at("owner", "https://b.test/", t0 + FAIL_TTL).is_none(), "failures last 2 minutes");
    }

    #[test]
    fn keys_are_delimited() {
        assert_ne!(key("ab", "c"), key("a", "bc"));
        assert_ne!(key("login:a\0", "https://x/"), key("login:a", "\0https://x/"));
    }

    #[test]
    fn picture_binds_to_the_callers_own_fetch_of_the_same_url() {
        let _a = AirgapEnv::set(false);
        let c = Cache::default();
        c.put("owner", "https://a.test/x", ok("https://a.test/x", "lp:sha256-aa"));
        assert!(c.picture("owner", "https://a.test/x", "lp:sha256-aa").is_some());
        assert!(c.picture("owner", "https://a.test/x", "lp:sha256-bb").is_none(), "another ref");
        assert!(c.picture("owner", "https://a.test/other", "lp:sha256-aa").is_none(), "another URL");
        assert!(c.picture("login:bob", "https://a.test/x", "lp:sha256-aa").is_none(), "another caller");
    }

    #[test]
    fn oldest_dropped_past_capacity() {
        let _a = AirgapEnv::set(false);
        let c = Cache::default();
        for i in 0..CAPACITY + 10 {
            c.put("owner", &format!("https://a.test/{i}"), Err(FetchError::busy()));
        }
        assert_eq!(c.len(), CAPACITY);
        assert!(c.get("owner", "https://a.test/0").is_none());
        assert!(c.get("owner", &format!("https://a.test/{}", CAPACITY + 9)).is_some());
    }

    #[test]
    fn airgap_turning_on_clears_it() {
        let c = Cache::default();
        {
            let _a = AirgapEnv::set(false);
            c.put("owner", "https://a.test/x", ok("https://a.test/x", "lp:sha256-aa"));
            assert_eq!(c.len(), 1);
        }
        let _a = AirgapEnv::set(true);
        assert!(c.is_empty());
        assert!(c.get("owner", "https://a.test/x").is_none());
    }
}
