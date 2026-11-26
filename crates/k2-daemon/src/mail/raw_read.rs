//! `k2 mail read --raw`: one download per message.
//!
//! A raw read used to fetch the whole message twice (the full fetch, then
//! the blob), and a CLI call that timed out and retried started another
//! full download while the first was still running (the daemon keeps
//! working after the caller goes). Here:
//!
//! - reads of the same message (same mailbox handle + backend id) that
//!   overlap share ONE fetch, and every caller gets its answer, error
//!   included;
//! - a finished download stays in memory for a short time, bounded by
//!   entry count and bytes per mailbox and in total, so a retry right
//!   after it finished does not fetch again.
//!
//! Access is NOT checked here. The route runs its own read gate (the
//! masked ownership check and the backend's scope gate) before calling
//! [`RawReads::read`], so a cached message is only ever handed to a
//! caller who could read it from the server. The key is the backend's
//! mailbox handle plus the backend id; a linked IMAP id is
//! `uid:<UIDVALIDITY>:<uid>`, so the folder generation is in the key.
//!
//! Nothing here logs or persists message content.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What one raw fetch found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawMessage {
    /// The backend does not know the id (the route answers a masked
    /// not_found).
    NotFound,
    /// The message is there, but the server exposed no raw blob for it.
    NoBlob,
    /// The whole RFC 822 message.
    Bytes(Vec<u8>),
}

/// One message in one mailbox: the backend's mailbox handle (hosted:
/// the Stalwart account; linked: the inbox row id) and its message id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RawKey {
    account_id: String,
    email_id: String,
}

impl RawKey {
    pub fn new(account_id: &str, email_id: &str) -> Self {
        Self { account_id: account_id.to_string(), email_id: email_id.to_string() }
    }
}

/// Cache bounds.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub ttl: Duration,
    pub max_entries_per_mailbox: usize,
    pub max_bytes_per_mailbox: usize,
    pub max_entries_total: usize,
    pub max_bytes_total: usize,
}

/// Production bounds: a minute, 16 messages / 32 MB per mailbox, 256
/// messages / 128 MB in all.
pub const DEFAULT_LIMITS: Limits = Limits {
    ttl: Duration::from_secs(60),
    max_entries_per_mailbox: 16,
    max_bytes_per_mailbox: 32 * 1024 * 1024,
    max_entries_total: 256,
    max_bytes_total: 128 * 1024 * 1024,
};

/// A raw read's answer.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub message: Arc<RawMessage>,
    /// The fetch that produced these bytes also marked the message read.
    pub marked: bool,
}

type FlightResult = Result<Fetched, String>;

#[derive(Default)]
struct Flight {
    result: Mutex<Option<FlightResult>>,
    done: Condvar,
    joiners: Mutex<usize>,
}

struct Entry {
    key: RawKey,
    fetched: Fetched,
    size: usize,
    at: Instant,
}

#[derive(Default)]
struct State {
    /// Oldest first.
    entries: Vec<Entry>,
    flights: HashMap<RawKey, Arc<Flight>>,
}

impl State {
    fn purge_expired(&mut self, now: Instant, ttl: Duration) {
        self.entries.retain(|e| now.duration_since(e.at) < ttl);
    }

    fn insert(&mut self, key: RawKey, fetched: Fetched, size: usize, now: Instant, l: &Limits) {
        if size > l.max_bytes_per_mailbox || size > l.max_bytes_total {
            return;
        }
        self.entries.retain(|e| e.key != key);
        let mailbox = key.account_id.clone();
        self.entries.push(Entry { key, fetched, size, at: now });
        loop {
            let (n, bytes) = self
                .entries
                .iter()
                .filter(|e| e.key.account_id == mailbox)
                .fold((0usize, 0usize), |(n, b), e| (n + 1, b + e.size));
            if n <= l.max_entries_per_mailbox && bytes <= l.max_bytes_per_mailbox {
                break;
            }
            let oldest = self
                .entries
                .iter()
                .position(|e| e.key.account_id == mailbox)
                .expect("the mailbox has entries over its bound");
            self.entries.remove(oldest);
        }
        while self.entries.len() > l.max_entries_total
            || self.entries.iter().map(|e| e.size).sum::<usize>() > l.max_bytes_total
        {
            self.entries.remove(0);
        }
    }
}

/// The shared-fetch table and the short-lived cache.
pub struct RawReads {
    limits: Limits,
    state: Mutex<State>,
}

/// The daemon's one table.
pub fn raw_reads() -> &'static RawReads {
    static READS: OnceLock<RawReads> = OnceLock::new();
    READS.get_or_init(|| RawReads::new(DEFAULT_LIMITS))
}

enum Role {
    Hit(Fetched),
    Join(Arc<Flight>),
    Lead(Arc<Flight>),
}

/// Ends a lead's flight even if the fetch panics, so joiners never wait
/// forever.
struct Lead<'a> {
    reads: &'a RawReads,
    key: &'a RawKey,
    flight: Arc<Flight>,
    finished: bool,
}

impl Lead<'_> {
    fn finish(&mut self, result: FlightResult) {
        self.finished = true;
        {
            let mut st = self.reads.lock();
            if let Ok(f) = &result {
                if let RawMessage::Bytes(b) = f.message.as_ref() {
                    let size = b.len();
                    st.insert(self.key.clone(), f.clone(), size, Instant::now(), &self.reads.limits);
                }
            }
            st.flights.remove(self.key);
        }
        *self.flight.result.lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
        self.flight.done.notify_all();
    }
}

impl Drop for Lead<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(Err("the read of this message stopped before it finished; retry".to_string()));
        }
    }
}

impl RawReads {
    pub fn new(limits: Limits) -> Self {
        Self { limits, state: Mutex::new(State::default()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The message for `key`: from the cache, from a fetch already
    /// running for it, or from `fetch` (run here, once). `mark` says
    /// whether `fetch` marks the message read; it rides the answer as
    /// [`Fetched::marked`] so a caller that wanted it marked can tell
    /// whether that still needs doing. The caller has already passed the
    /// route's read gate.
    pub fn read(
        &self,
        key: &RawKey,
        mark: bool,
        fetch: impl FnOnce() -> Result<RawMessage, String>,
    ) -> Result<Fetched, String> {
        let role = {
            let mut st = self.lock();
            st.purge_expired(Instant::now(), self.limits.ttl);
            if let Some(e) = st.entries.iter().find(|e| e.key == *key) {
                Role::Hit(e.fetched.clone())
            } else if let Some(f) = st.flights.get(key) {
                *f.joiners.lock().unwrap_or_else(|p| p.into_inner()) += 1;
                Role::Join(f.clone())
            } else {
                let f = Arc::new(Flight::default());
                st.flights.insert(key.clone(), f.clone());
                Role::Lead(f)
            }
        };
        match role {
            Role::Hit(f) => Ok(f),
            Role::Join(flight) => {
                let mut slot = flight.result.lock().unwrap_or_else(|p| p.into_inner());
                while slot.is_none() {
                    slot = flight.done.wait(slot).unwrap_or_else(|p| p.into_inner());
                }
                slot.clone().expect("a finished flight has a result")
            }
            Role::Lead(flight) => {
                let mut lead = Lead { reads: self, key, flight, finished: false };
                let result = fetch().map(|m| {
                    let marked = mark && matches!(m, RawMessage::Bytes(_));
                    Fetched { message: Arc::new(m), marked }
                });
                lead.finish(result.clone());
                result
            }
        }
    }

    /// The message was marked read after it was cached (a reader that
    /// wanted it marked got bytes a non-marking read had fetched).
    pub fn note_marked(&self, key: &RawKey) {
        let mut st = self.lock();
        if let Some(e) = st.entries.iter_mut().find(|e| e.key == *key) {
            e.fetched.marked = true;
        }
    }

    /// Drop a cached message: it was moved, archived, deleted or had its
    /// flags changed, so a later read goes to the server.
    pub fn forget(&self, key: &RawKey) {
        self.lock().entries.retain(|e| e.key != *key);
    }

    /// Callers waiting on the running fetch for `key` (tests).
    #[cfg(test)]
    pub(crate) fn joiners(&self, key: &RawKey) -> Option<usize> {
        let st = self.lock();
        st.flights.get(key).map(|f| *f.joiners.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Cached keys, oldest first (tests).
    #[cfg(test)]
    pub(crate) fn cached(&self) -> Vec<RawKey> {
        self.lock().entries.iter().map(|e| e.key.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn bytes(n: usize) -> RawMessage {
        RawMessage::Bytes(vec![b'x'; n])
    }

    fn limits() -> Limits {
        Limits {
            ttl: Duration::from_secs(60),
            max_entries_per_mailbox: 2,
            max_bytes_per_mailbox: 100,
            max_entries_total: 3,
            max_bytes_total: 150,
        }
    }

    #[test]
    fn a_cache_hit_within_the_ttl_does_no_fetch_and_expiry_fetches_again() {
        let reads = RawReads::new(Limits { ttl: Duration::from_millis(200), ..limits() });
        let key = RawKey::new("acct-a", "uid:7:1");
        let fetches = AtomicUsize::new(0);
        let fetch = || {
            fetches.fetch_add(1, Ordering::SeqCst);
            Ok(bytes(10))
        };
        let first = reads.read(&key, false, fetch).expect("first");
        let second = reads.read(&key, false, || {
            fetches.fetch_add(1, Ordering::SeqCst);
            Ok(bytes(10))
        })
        .expect("second");
        assert_eq!(fetches.load(Ordering::SeqCst), 1, "a hit within the TTL must not fetch");
        assert_eq!(first.message, second.message);
        std::thread::sleep(Duration::from_millis(300));
        reads
            .read(&key, false, || {
                fetches.fetch_add(1, Ordering::SeqCst);
                Ok(bytes(10))
            })
            .expect("third");
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "an expired entry fetches again");
    }

    #[test]
    fn the_bounds_evict_the_oldest_entries() {
        let reads = RawReads::new(limits());
        let k = |a: &str, n: u32| RawKey::new(a, &format!("uid:7:{n}"));
        // Per-mailbox entry bound (2): the third evicts the first.
        for n in 1..=3 {
            reads.read(&k("m1", n), false, || Ok(bytes(10))).expect("read");
        }
        assert_eq!(reads.cached(), vec![k("m1", 2), k("m1", 3)]);
        // Per-mailbox byte bound (100): 60 + 60 evicts the older.
        reads.read(&k("m2", 1), false, || Ok(bytes(60))).expect("read");
        reads.read(&k("m2", 2), false, || Ok(bytes(60))).expect("read");
        assert_eq!(reads.cached(), vec![k("m1", 2), k("m1", 3), k("m2", 2)]);
        // Total entry bound (3): a fourth entry evicts the oldest overall.
        reads.read(&k("m3", 1), false, || Ok(bytes(5))).expect("read");
        assert_eq!(reads.cached(), vec![k("m1", 3), k("m2", 2), k("m3", 1)]);
        // Adding 90 bytes: the entry bound drops m1/3, then the byte bound
        // (60 + 5 + 90 = 155 > 150) drops m2/2.
        reads.read(&k("m4", 1), false, || Ok(bytes(90))).expect("read");
        assert_eq!(reads.cached(), vec![k("m3", 1), k("m4", 1)]);
        // Bigger than a mailbox's bound: answered, never cached.
        let big = reads.read(&k("m5", 1), false, || Ok(bytes(101))).expect("read");
        assert_eq!(big.message.as_ref(), &bytes(101));
        assert!(!reads.cached().contains(&k("m5", 1)));
    }

    #[test]
    fn errors_and_misses_are_shared_but_not_cached() {
        let reads = RawReads::new(limits());
        let key = RawKey::new("acct-e", "uid:7:1");
        let err = reads.read(&key, false, || Err("imap down".to_string())).expect_err("error");
        assert_eq!(err, "imap down");
        assert!(reads.cached().is_empty());
        let miss = reads.read(&key, true, || Ok(RawMessage::NotFound)).expect("miss");
        assert_eq!(miss.message.as_ref(), &RawMessage::NotFound);
        assert!(!miss.marked, "nothing was found, so nothing was marked");
        assert!(reads.cached().is_empty());
    }

    #[test]
    fn a_panicking_fetch_releases_its_joiners_with_an_error() {
        let reads = Arc::new(RawReads::new(limits()));
        let key = RawKey::new("acct-p", "uid:7:1");
        let r = reads.clone();
        let k = key.clone();
        let lead = std::thread::spawn(move || {
            let _ = r.read(&k, false, || panic!("fetch blew up"));
        });
        assert!(lead.join().is_err(), "the lead panicked");
        // The flight is gone; a new read leads its own fetch.
        let ok = reads.read(&key, false, || Ok(bytes(3))).expect("fresh read");
        assert_eq!(ok.message.as_ref(), &bytes(3));
    }

    #[test]
    fn forget_and_note_marked_change_the_cached_entry() {
        let reads = RawReads::new(limits());
        let key = RawKey::new("acct-f", "uid:7:1");
        let f = reads.read(&key, false, || Ok(bytes(3))).expect("read");
        assert!(!f.marked);
        reads.note_marked(&key);
        let f = reads.read(&key, true, || panic!("cached")).expect("hit");
        assert!(f.marked);
        reads.forget(&key);
        assert!(reads.cached().is_empty());
    }
}
