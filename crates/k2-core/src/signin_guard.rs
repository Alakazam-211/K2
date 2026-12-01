//! The sign-in lockout (0.46.20): how many wrong passwords a login may
//! take, from where, before the server stops checking them for a while.
//!
//! One policy for both password doors: Connect logins (the box sign-in,
//! the desktop and web clients, the CLI) and App users (the App gateway's
//! sign-in page and the App sign-in door). Three counters, each over a
//! sliding [`WINDOW_SECS`]:
//!
//! 1. **Pair** — one account from one client address: [`PAIR_LIMIT`]
//!    failures lock that pair for [`LOCK_SECS`]. One person's typos
//!    never lock the same login out on another device or network.
//! 2. **Account** — one account from every address together:
//!    [`ACCOUNT_LIMIT`] failures lock the account for everyone for
//!    [`LOCK_SECS`], so spreading guesses over many addresses does not
//!    buy unlimited tries. A device that signed in to the account within
//!    [`KNOWN_DEVICE_SECS`] (the caller proves it with a signed cookie)
//!    may still try during this lock, under its own pair limit, so a
//!    stranger can't lock the owner out on purpose.
//! 3. **Address** — one client address against every account:
//!    [`ADDRESS_LIMIT`] failures block sign-ins from that address for
//!    [`ADDRESS_LOCK_SECS`] (password spraying).
//!
//! A pair or account lock that comes back within [`REPEAT_SECS`] of the
//! last one lasts twice as long, up to [`MAX_LOCK_SECS`].
//!
//! IPv6 addresses count per /64 ([`client_key`]): one home or phone
//! network usually holds a whole /64, so a per-address key would give an
//! attacker billions of fresh pairs.
//!
//! An unknown username counts and locks exactly like a real one (same
//! counters, same answer, same Retry-After): the lock never says whether
//! an account exists. Only the audit row tells them apart, and it writes
//! `unknown` instead of the typed name.
//!
//! A success clears only its own pair. Unlock ([`clear_account`]) clears
//! the account's pairs and its all-address counter. The ledger is kept in
//! `~/.k2/signin-guard.json` (0600) so a restart doesn't reset it.
//!
//! The caller decides the client address. It must be one the daemon
//! vouches for (an edge-signed or relay address, a LAN peer, a configured
//! trusted proxy's hop), never a header the visitor wrote.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Wrong passwords from one address for one account before that pair locks.
pub const PAIR_LIMIT: usize = 5;
/// Wrong passwords for one account from every address before it locks for everyone.
pub const ACCOUNT_LIMIT: usize = 20;
/// Wrong passwords from one address, any accounts, before the address is blocked.
pub const ADDRESS_LIMIT: usize = 30;
/// The window every counter looks back over.
pub const WINDOW_SECS: i64 = 15 * 60;
/// A first pair or account lock.
pub const LOCK_SECS: i64 = 15 * 60;
/// The longest a doubled lock gets.
pub const MAX_LOCK_SECS: i64 = 4 * 60 * 60;
/// How long a lock counts as "recent" for doubling the next one.
pub const REPEAT_SECS: i64 = 24 * 60 * 60;
/// An address block (password spraying).
pub const ADDRESS_LOCK_SECS: i64 = 60 * 60;
/// How long a successful sign-in keeps a device "known" to its account.
pub const KNOWN_DEVICE_SECS: i64 = 30 * 24 * 60 * 60;
/// The key for an attempt with no client address (this machine, or a
/// path with no address the daemon can vouch for). Never address-blocked.
pub const NO_ADDRESS: &str = "-";
/// Most entries kept in each table of a door's ledger.
const TABLE_CAP: usize = 10_000;
/// Longest stored account or address key, in chars.
const KEY_CHARS: usize = 128;

/// Which password door an attempt is at. Each has its own ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Door {
    /// Connect logins (`/cli/auth/login` and its password re-checks).
    Connect,
    /// App users (the App sign-in page, the sign-in door).
    App,
}

impl Door {
    pub fn as_str(self) -> &'static str {
        match self {
            Door::Connect => "connect",
            Door::App => "app",
        }
    }
}

/// Which counter locked or refused an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counter {
    Pair,
    Account,
    Address,
}

impl Counter {
    pub fn as_str(self) -> &'static str {
        match self {
            Counter::Pair => "pair",
            Counter::Account => "account",
            Counter::Address => "address",
        }
    }
}

/// An attempt the ledger refuses without checking the password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub counter: Counter,
    /// Seconds until this client may try again (at least 1).
    pub retry_after_secs: i64,
}

/// A lock a failure just set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lock {
    pub counter: Counter,
    pub lock_secs: i64,
    /// Failures inside the window that set it.
    pub count: usize,
}

/// What recording one failure did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failure {
    /// Every lock this failure set (often none).
    pub locks: Vec<Lock>,
    /// Whether this client is now refused (a lock it is under), and for
    /// how long: the answer to send on this very attempt.
    pub refused_now: Option<Refusal>,
}

/// One counter's state.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Tally {
    /// Failure times (unix seconds) inside the window, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fails: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locked_until: Option<i64>,
    /// Locks set inside [`REPEAT_SECS`] of each other, in a row.
    #[serde(default, skip_serializing_if = "is_zero")]
    strikes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_lock_at: Option<i64>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Tally {
    fn live_lock(&self, now: i64) -> Option<i64> {
        self.locked_until.filter(|u| *u > now).map(|u| (u - now).max(1))
    }

    fn count(&self, now: i64) -> usize {
        self.fails.iter().filter(|t| now - **t < WINDOW_SECS).count()
    }

    /// Count one failure; `Some(lock)` when it reached `limit`.
    fn fail(&mut self, now: i64, limit: usize, counter: Counter) -> Option<Lock> {
        self.fails.retain(|t| now - *t < WINDOW_SECS);
        self.fails.push(now);
        let count = self.fails.len();
        if count < limit {
            return None;
        }
        let recent = self.last_lock_at.is_some_and(|at| now - at < REPEAT_SECS);
        self.strikes = if recent { self.strikes.saturating_add(1) } else { 1 };
        let lock_secs = match counter {
            Counter::Address => ADDRESS_LOCK_SECS,
            Counter::Pair | Counter::Account => {
                let doublings = self.strikes.saturating_sub(1).min(16);
                (LOCK_SECS << doublings).min(MAX_LOCK_SECS)
            }
        };
        self.locked_until = Some(now + lock_secs);
        self.last_lock_at = Some(now);
        self.fails.clear();
        Some(Lock { counter, lock_secs, count })
    }

    /// Nothing worth keeping: no recent failure, no live lock, no lock
    /// recent enough to double the next one.
    fn spent(&self, now: i64) -> bool {
        self.fails.iter().all(|t| now - *t >= WINDOW_SECS)
            && self.live_lock(now).is_none()
            && self.last_lock_at.is_none_or(|at| now - at >= REPEAT_SECS)
    }

    fn last_seen(&self) -> i64 {
        self.fails.last().copied().into_iter().chain(self.last_lock_at).max().unwrap_or(0)
    }
}

/// One door's counters.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DoorLedger {
    /// account → client key → tally.
    #[serde(default)]
    pairs: HashMap<String, HashMap<String, Tally>>,
    #[serde(default)]
    accounts: HashMap<String, Tally>,
    #[serde(default)]
    addresses: HashMap<String, Tally>,
    /// account → known-device epoch (0.46.20, S5). A known-device cookie
    /// carries the epoch it was made under; a password change, an unlock
    /// or the account's removal moves it on, and every older cookie stops
    /// counting. Never trimmed: only those owner and person actions add one.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    devices: HashMap<String, u64>,
}

fn bounded(s: &str) -> String {
    s.chars().take(KEY_CHARS).collect()
}

impl DoorLedger {
    /// Whether `account` from `client` may try now. `known_device`: the
    /// client proved a sign-in to this account within
    /// [`KNOWN_DEVICE_SECS`], so the all-address lock doesn't stop it.
    pub fn check(&self, account: &str, client: &str, known_device: bool, now: i64) -> Option<Refusal> {
        let (account, client) = (bounded(account), bounded(client));
        let mut refusals = Vec::new();
        if client != NO_ADDRESS {
            if let Some(s) = self.addresses.get(&client).and_then(|t| t.live_lock(now)) {
                refusals.push(Refusal { counter: Counter::Address, retry_after_secs: s });
            }
        }
        if let Some(s) = self.pairs.get(&account).and_then(|m| m.get(&client)).and_then(|t| t.live_lock(now)) {
            refusals.push(Refusal { counter: Counter::Pair, retry_after_secs: s });
        }
        if !known_device {
            if let Some(s) = self.accounts.get(&account).and_then(|t| t.live_lock(now)) {
                refusals.push(Refusal { counter: Counter::Account, retry_after_secs: s });
            }
        }
        // The longest wait is the one that's true.
        refusals.into_iter().max_by_key(|r| r.retry_after_secs)
    }

    /// Record one wrong password for `account` from `client`. A counter
    /// already locked takes no more failures (its lock doesn't grow).
    pub fn record_failure(&mut self, account: &str, client: &str, known_device: bool, now: i64) -> Failure {
        let (account, client) = (bounded(account), bounded(client));
        let mut locks = Vec::new();
        let pair = self.pairs.entry(account.clone()).or_default().entry(client.clone()).or_default();
        if pair.live_lock(now).is_none() {
            locks.extend(pair.fail(now, PAIR_LIMIT, Counter::Pair));
        }
        let all = self.accounts.entry(account.clone()).or_default();
        if all.live_lock(now).is_none() {
            locks.extend(all.fail(now, ACCOUNT_LIMIT, Counter::Account));
        }
        if client != NO_ADDRESS {
            let addr = self.addresses.entry(client.clone()).or_default();
            if addr.live_lock(now).is_none() {
                locks.extend(addr.fail(now, ADDRESS_LIMIT, Counter::Address));
            }
        }
        self.trim(now);
        let refused_now = self.check(&account, &client, known_device, now);
        Failure { locks, refused_now }
    }

    /// A right password: clear this pair only. The account's all-address
    /// count and the address's count stand (an attacker's spread guesses
    /// are not wiped by the owner signing in).
    pub fn record_success(&mut self, account: &str, client: &str) {
        let (account, client) = (bounded(account), bounded(client));
        if let Some(m) = self.pairs.get_mut(&account) {
            m.remove(&client);
            if m.is_empty() {
                self.pairs.remove(&account);
            }
        }
    }

    /// Unlock: forget every pair of `account` and its all-address count.
    /// `true` when anything was stored.
    pub fn clear_account(&mut self, account: &str) -> bool {
        let account = bounded(account);
        let a = self.pairs.remove(&account).is_some();
        let b = self.accounts.remove(&account).is_some();
        // An unlock also ends every known-device pass for the login (S5).
        self.revoke_devices(&account);
        a || b
    }

    /// The account's known-device epoch (0 until first moved on).
    pub fn device_epoch(&self, account: &str) -> u64 {
        self.devices.get(&bounded(account)).copied().unwrap_or(0)
    }

    /// Move the account's known-device epoch on: every known-device cookie
    /// made before stops counting.
    pub fn revoke_devices(&mut self, account: &str) {
        let e = self.devices.entry(bounded(account)).or_insert(0);
        *e = e.saturating_add(1);
    }

    /// Failures inside the window from one address, any accounts.
    pub fn address_count(&self, client: &str, now: i64) -> usize {
        self.addresses.get(&bounded(client)).map_or(0, |t| t.count(now))
    }

    /// Forget an address block and count.
    pub fn clear_address(&mut self, client: &str) -> bool {
        self.addresses.remove(&bounded(client)).is_some()
    }

    /// The longest live lock on `account` (its all-address lock or any of
    /// its pairs), in seconds. For lists and `is_locked`.
    pub fn account_lock_secs(&self, account: &str, now: i64) -> Option<i64> {
        let account = bounded(account);
        let pairs = self.pairs.get(&account).into_iter().flat_map(|m| m.values()).filter_map(|t| t.live_lock(now));
        pairs.chain(self.accounts.get(&account).and_then(|t| t.live_lock(now))).max()
    }

    /// The account's all-address lock alone, in seconds.
    pub fn account_wide_lock_secs(&self, account: &str, now: i64) -> Option<i64> {
        self.accounts.get(&bounded(account)).and_then(|t| t.live_lock(now))
    }

    /// Failures inside the window for one pair.
    pub fn pair_count(&self, account: &str, client: &str, now: i64) -> usize {
        self.pairs.get(&bounded(account)).and_then(|m| m.get(&bounded(client))).map_or(0, |t| t.count(now))
    }

    /// Failures inside the window still counting toward a pair lock, over
    /// all of the account's clients (a success clears its own client's).
    pub fn pairs_count(&self, account: &str, now: i64) -> usize {
        self.pairs.get(&bounded(account)).map_or(0, |m| m.values().map(|t| t.count(now)).sum())
    }

    /// Failures inside the window for the account, every address.
    pub fn account_count(&self, account: &str, now: i64) -> usize {
        self.accounts.get(&bounded(account)).map_or(0, |t| t.count(now))
    }

    /// Accounts with any live lock, with the longest wait in seconds.
    pub fn locked_accounts(&self, now: i64) -> HashMap<String, i64> {
        let names = self.pairs.keys().chain(self.accounts.keys());
        names.filter_map(|a| self.account_lock_secs(a, now).map(|s| (a.clone(), s))).collect()
    }

    /// Drop spent tallies, then keep each table under its cap by dropping
    /// the oldest unlocked entries (a live lock is never dropped).
    fn trim(&mut self, now: i64) {
        for m in self.pairs.values_mut() {
            m.retain(|_, t| !t.spent(now));
        }
        self.pairs.retain(|_, m| !m.is_empty());
        self.accounts.retain(|_, t| !t.spent(now));
        self.addresses.retain(|_, t| !t.spent(now));
        cap_table(&mut self.accounts, now);
        cap_table(&mut self.addresses, now);
        if self.pairs.len() > TABLE_CAP {
            let mut keys: Vec<(i64, String)> = self
                .pairs
                .iter()
                .filter(|(_, m)| m.values().all(|t| t.live_lock(now).is_none()))
                .map(|(k, m)| (m.values().map(Tally::last_seen).max().unwrap_or(0), k.clone()))
                .collect();
            keys.sort();
            for (_, k) in keys.into_iter().take(self.pairs.len() - TABLE_CAP) {
                self.pairs.remove(&k);
            }
        }
    }
}

fn cap_table(t: &mut HashMap<String, Tally>, now: i64) {
    if t.len() <= TABLE_CAP {
        return;
    }
    let mut keys: Vec<(i64, String)> =
        t.iter().filter(|(_, v)| v.live_lock(now).is_none()).map(|(k, v)| (v.last_seen(), k.clone())).collect();
    keys.sort();
    let over = t.len() - TABLE_CAP;
    for (_, k) in keys.into_iter().take(over) {
        t.remove(&k);
    }
}

/// The client key for an address: IPv4 as written, an IPv4-mapped IPv6
/// address as its IPv4, any other IPv6 as its /64
/// (`2001:db8:1:2::/64`). No address (`None`, empty, `-`) is
/// [`NO_ADDRESS`]. Anything else that isn't an address (a door's own
/// scoped key) is kept as given, bounded.
pub fn client_key(ip: Option<&str>) -> String {
    let Some(raw) = ip.map(str::trim).filter(|s| !s.is_empty() && *s != NO_ADDRESS) else {
        return NO_ADDRESS.to_string();
    };
    match raw.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.to_string(),
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
        Err(_) => bounded(raw),
    }
}

/// "Too many tries. Try again in N minutes." (at least 1 minute, rounded up).
pub fn wait_message(retry_after_secs: i64) -> String {
    let mins = ((retry_after_secs.max(1) + 59) / 60).max(1);
    if mins == 1 {
        "Too many tries. Try again in 1 minute.".to_string()
    } else {
        format!("Too many tries. Try again in {mins} minutes.")
    }
}

/// The policy in one line, for help and refusal hints.
pub fn policy_line() -> String {
    format!(
        "{PAIR_LIMIT} wrong passwords in {w} minutes from one device or network lock that login there for {l} minutes; {ACCOUNT_LIMIT} from anywhere lock it everywhere (a device that signed in to it in the last {k} days can still try); {ADDRESS_LIMIT} from one address against any logins block that address for {a} minutes. A lock that comes back within a day lasts twice as long, up to {m} hours.",
        w = WINDOW_SECS / 60,
        l = LOCK_SECS / 60,
        k = KNOWN_DEVICE_SECS / 86_400,
        a = ADDRESS_LOCK_SECS / 60,
        m = MAX_LOCK_SECS / 3600,
    )
}

// ─────────────────────────────────────────────────────────────────────
// The stored ledger (`~/.k2/signin-guard.json`)
// ─────────────────────────────────────────────────────────────────────

const LEDGER_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Ledger {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    connect: DoorLedger,
    #[serde(default)]
    app: DoorLedger,
}

impl Ledger {
    fn door_ref(&self, door: Door) -> &DoorLedger {
        match door {
            Door::Connect => &self.connect,
            Door::App => &self.app,
        }
    }

    fn door(&mut self, door: Door) -> &mut DoorLedger {
        match door {
            Door::Connect => &mut self.connect,
            Door::App => &mut self.app,
        }
    }
}

/// `~/.k2/signin-guard.json`.
pub fn store_path() -> PathBuf {
    crate::paths::k2_home().join("signin-guard.json")
}

fn store_lock() -> &'static Mutex<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    &LOCK
}

/// A missing file is an empty ledger. An unreadable or unknown-version
/// file is an error: the callers then fail open to the password check
/// (the slow verify and the per-address throttle still bound guessing),
/// never closed for everyone.
fn load() -> Result<Ledger, String> {
    let path = store_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Ledger { version: LEDGER_VERSION, ..Ledger::default() }),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let ledger: Ledger = serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))?;
    if ledger.version != LEDGER_VERSION {
        return Err(format!("{} has version {}, this build knows {LEDGER_VERSION}", path.display(), ledger.version));
    }
    Ok(ledger)
}

fn save(ledger: &Ledger) -> Result<(), String> {
    let path = store_path();
    let text = serde_json::to_vec(ledger).map_err(|e| format!("encode sign-in ledger: {e}"))?;
    crate::fs_atomic::atomic_write_private(&path, &text).map_err(|e| format!("write {}: {e}", path.display()))
}

fn read<R>(door: Door, f: impl FnOnce(&DoorLedger) -> R) -> Result<R, String> {
    let _g = store_lock().lock().unwrap_or_else(|p| p.into_inner());
    let mut ledger = load()?;
    Ok(f(ledger.door(door)))
}

fn update<R>(door: Door, f: impl FnOnce(&mut DoorLedger) -> R) -> Result<R, String> {
    let _g = store_lock().lock().unwrap_or_else(|p| p.into_inner());
    let mut ledger = load()?;
    ledger.version = LEDGER_VERSION;
    let r = f(ledger.door(door));
    save(&ledger)?;
    Ok(r)
}

pub fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Who an attempt is, for the ledger and the audit row.
#[derive(Debug, Clone)]
pub struct Attempt<'a> {
    pub door: Door,
    /// The account key the door counts on (a normalized login name; for a
    /// name that matches no account, the typed name as the door keys it).
    pub account: &'a str,
    /// Whether `account` names a real account (audit only: the ledger
    /// treats both the same).
    pub known_account: bool,
    /// [`client_key`] of the vouched client address.
    pub client: &'a str,
    /// The client proved a recent sign-in to this account.
    pub known_device: bool,
}

impl Attempt<'_> {
    fn audit_user(&self) -> &str {
        if self.known_account {
            self.account
        } else {
            crate::auth_audit::UNKNOWN_USERNAME
        }
    }
}

/// How long an attempt refused because others for the same counter are
/// still being checked is asked to wait, in seconds.
pub const BUSY_RETRY_SECS: i64 = 5;

fn inflight() -> &'static Mutex<HashMap<String, usize>> {
    static M: std::sync::OnceLock<Mutex<HashMap<String, usize>>> = std::sync::OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// An attempt [`gate`] let through: its password is being checked. Until
/// it is finished (or dropped) it holds one place in each counter it
/// would count on, so attempts checked at the same time can never take
/// more tries than a counter's limit between two locks (S3).
#[derive(Debug)]
#[must_use = "finish the attempt with its result"]
pub struct Pending {
    keys: Vec<String>,
}

impl Pending {
    /// Record the result ([`record`]) and give the places back.
    pub fn finish(self, a: &Attempt<'_>, ok: bool) -> Option<Failure> {
        let r = record(a, ok);
        drop(self);
        r
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let mut m = inflight().lock().unwrap_or_else(|p| p.into_inner());
        for k in &self.keys {
            if let Some(n) = m.get_mut(k) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    m.remove(k);
                }
            }
        }
    }
}

/// Before the password check, in one step under the ledger's lock: is
/// this attempt refused (a live lock, or as many attempts already being
/// checked as its counters have tries left)? If not, it takes a place in
/// each counter ([`Pending`]). A refusal is audited (`signin-refused`). A
/// ledger that can't be read lets the attempt through (logged).
pub fn gate(a: &Attempt<'_>) -> Result<Pending, Refusal> {
    let now = now_secs();
    let _g = store_lock().lock().unwrap_or_else(|p| p.into_inner());
    let ledger = match load() {
        Ok(l) => l,
        Err(e) => {
            crate::log_debug!("[signin_guard] WARN ledger unreadable, letting the attempt through: {e}");
            return Ok(Pending { keys: Vec::new() });
        }
    };
    let l = ledger.door_ref(a.door);
    if let Some(r) = l.check(a.account, a.client, a.known_device, now) {
        audit_refusal(a, &r);
        return Err(r);
    }
    let (account, client) = (bounded(a.account), bounded(a.client));
    // Keys are per ledger file, so two homes (tests) never share a place.
    let home = store_path().display().to_string();
    let door = a.door.as_str();
    let counters = [
        (format!("{home}\n{door}\npair\n{account}\n{client}"), l.pair_count(&account, &client, now), PAIR_LIMIT, Counter::Pair, true),
        (format!("{home}\n{door}\naccount\n{account}"), l.account_count(&account, now), ACCOUNT_LIMIT, Counter::Account, !a.known_device),
        (format!("{home}\n{door}\naddress\n{client}"), l.address_count(&client, now), ADDRESS_LIMIT, Counter::Address, client != NO_ADDRESS),
    ];
    let mut m = inflight().lock().unwrap_or_else(|p| p.into_inner());
    for (key, count, limit, counter, applies) in &counters {
        if *applies && count + m.get(key).copied().unwrap_or(0) >= *limit {
            let r = Refusal { counter: *counter, retry_after_secs: BUSY_RETRY_SECS };
            audit_refusal(a, &r);
            return Err(r);
        }
    }
    let keys: Vec<String> = counters.into_iter().filter(|c| c.4).map(|c| c.0).collect();
    for k in &keys {
        *m.entry(k.clone()).or_insert(0) += 1;
    }
    Ok(Pending { keys })
}

/// After the password check: count a failure (auditing each lock it
/// sets, `signin-lock`) or clear this pair on a success. Returns the
/// failure's effect (`None` on success or when the ledger can't be
/// written).
pub fn record(a: &Attempt<'_>, ok: bool) -> Option<Failure> {
    let now = now_secs();
    if ok {
        if let Err(e) = update(a.door, |l| l.record_success(a.account, a.client)) {
            crate::log_debug!("[signin_guard] WARN could not clear a pair after a sign-in: {e}");
        }
        return None;
    }
    match update(a.door, |l| l.record_failure(a.account, a.client, a.known_device, now)) {
        Ok(f) => {
            for lock in &f.locks {
                audit_lock(a, lock);
            }
            Some(f)
        }
        Err(e) => {
            crate::log_debug!("[signin_guard] WARN could not count a failed sign-in: {e}");
            None
        }
    }
}

/// The account's known-device epoch at `door`; `None` when the ledger
/// can't be read (a known-device cookie then counts for nothing).
pub fn device_epoch(door: Door, account: &str) -> Option<u64> {
    read(door, |l| l.device_epoch(account)).ok()
}

/// End every known-device pass for `account` at `door` (a password
/// change or the account's removal; an unlock does it too).
pub fn revoke_devices(door: Door, account: &str) -> Result<(), String> {
    update(door, |l| l.revoke_devices(account))
}

/// Unlock `account` at `door` (every pair and the all-address count; its
/// known-device passes end too).
pub fn clear_account(door: Door, account: &str) -> Result<bool, String> {
    update(door, |l| l.clear_account(account))
}

/// The longest live lock on `account` at `door`, in seconds.
pub fn account_lock_secs(door: Door, account: &str) -> Option<i64> {
    let now = now_secs();
    read(door, |l| l.account_lock_secs(account, now)).ok().flatten()
}

/// The refusal `account` from `client` would get now (no audit row).
pub fn peek(door: Door, account: &str, client: &str, known_device: bool) -> Option<Refusal> {
    let now = now_secs();
    read(door, |l| l.check(account, client, known_device, now)).ok().flatten()
}

/// Failures inside the window for one pair (0 when unreadable).
pub fn pair_count(door: Door, account: &str, client: &str) -> usize {
    let now = now_secs();
    read(door, |l| l.pair_count(account, client, now)).unwrap_or(0)
}

/// Failures inside the window still counting toward a pair lock, summed
/// over the account's clients (0 when unreadable).
pub fn pairs_count(door: Door, account: &str) -> usize {
    let now = now_secs();
    read(door, |l| l.pairs_count(account, now)).unwrap_or(0)
}

/// Failures inside the window for an account from every client (0 when
/// unreadable).
pub fn account_count(door: Door, account: &str) -> usize {
    let now = now_secs();
    read(door, |l| l.account_count(account, now)).unwrap_or(0)
}

/// Every locked account at `door`, with the seconds left.
pub fn locked_accounts(door: Door) -> Result<HashMap<String, i64>, String> {
    let now = now_secs();
    read(door, |l| l.locked_accounts(now))
}

impl Tally {
    #[cfg(any(test, feature = "test-util"))]
    fn shift(&mut self, secs: i64) {
        for t in &mut self.fails {
            *t -= secs;
        }
        self.locked_until = self.locked_until.map(|t| t - secs);
        self.last_lock_at = self.last_lock_at.map(|t| t - secs);
    }
}

/// Tests: move every time in `door`'s ledger `secs` into the past (a lock
/// ends, failures leave the window) without sleeping.
#[cfg(any(test, feature = "test-util"))]
pub fn rewind_for_tests(door: Door, secs: i64) {
    update(door, |l| {
        l.pairs.values_mut().flat_map(|m| m.values_mut()).for_each(|t| t.shift(secs));
        l.accounts.values_mut().for_each(|t| t.shift(secs));
        l.addresses.values_mut().for_each(|t| t.shift(secs));
    })
    .expect("rewind the sign-in ledger");
}

/// What kind of client key this is, for the audit row: `none` (no
/// vouched address), `ipv4`, `ipv6-64` (an IPv6 /64), `app-visitor` (the
/// visitor an App's server named on its link, scoped to that App).
pub fn ip_class(client: &str) -> &'static str {
    if client == NO_ADDRESS {
        "none"
    } else if client.starts_with("app:") {
        "app-visitor"
    } else if client.ends_with("::/64") {
        "ipv6-64"
    } else if client.parse::<std::net::Ipv4Addr>().is_ok() {
        "ipv4"
    } else {
        "other"
    }
}

fn audit_lock(a: &Attempt<'_>, lock: &Lock) {
    let ev = crate::auth_audit::AuditEvent::new("signin-lock", a.audit_user(), "locked", a.door.as_str(), a.client, "-");
    let detail = serde_json::json!({
        "counter": lock.counter.as_str(),
        "lockSecs": lock.lock_secs,
        "count": lock.count,
        "ipClass": ip_class(a.client),
        "knownAccount": a.known_account,
    });
    if let Err(e) = crate::auth_audit::try_record_detail(&ev, detail) {
        crate::log_debug!("[signin_guard] WARN could not audit a lock: {e}");
    }
}

fn audit_refusal(a: &Attempt<'_>, r: &Refusal) {
    let ev = crate::auth_audit::AuditEvent::new("signin-refused", a.audit_user(), "locked", a.door.as_str(), a.client, "-");
    let detail = serde_json::json!({
        "counter": r.counter.as_str(),
        "retryAfterSecs": r.retry_after_secs,
        "ipClass": ip_class(a.client),
        "knownAccount": a.known_account,
        "knownDevice": a.known_device,
    });
    if let Err(e) = crate::auth_audit::try_record_detail(&ev, detail) {
        crate::log_debug!("[signin_guard] WARN could not audit a refusal: {e}");
    }
}

#[cfg(test)]
#[path = "signin_guard_tests.rs"]
mod tests;
