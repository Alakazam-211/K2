//! Agent Isolation: a fenced session's terminal is freed only once its
//! scope is empty.
//!
//! In the device mode (`crate::agent_terminals`), the device program on a
//! fenced session's scope lets it open its own pty and no other. When the
//! session's first process exits, processes it left in the scope may still
//! run; if its pty were freed then, the same number could go to another
//! session's new terminal while they still run. So the pty's master stays
//! open past the exit (ptyd's `spawn{hold_pty}`, or a second descriptor of
//! the master for an in-process session), and is closed only after the root
//! helper's `agents empty <ws> <id>` answers `empty: true`.
//!
//! [`hold`] hands a held pty to the sweeper, a background thread that asks
//! `agents empty` at once and then on a bounded schedule ([`RETRY_FOR`]).
//! Empty: the pty is released. Not empty, or the call failed: it stays
//! held, one log line, and is asked again at the next sweep. Past
//! [`RETRY_FOR`] the sweeper stops asking and keeps holding (said loudly,
//! and counted in [`status`]): nothing frees a pty without a confirmed
//! empty.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The session's scope: the root helper's `agents empty <ws> <id>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HoldKey {
    pub ws: String,
    pub id: String,
}

/// The ptyd session meta key a held session's scope is kept under, so a
/// restarted daemon finds the hold again (identity only: two ids).
pub const META_KEY: &str = "ptyHold";

/// How long the sweeper keeps asking `agents empty` for one pty.
pub const RETRY_FOR: Duration = Duration::from_secs(300);

/// The waits between asks: at once, then these, then the last one again.
const BACKOFF: [Duration; 5] =
    [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(20), Duration::from_secs(30)];

/// The scope whose emptiness frees this session's pty: a fenced session in
/// a scope whose exec spec (`spec_json`, what `agent_cgroup::wrap` gave the
/// exec helper) is in the device mode. Read from the spec itself, so the
/// hold always matches the mode the session really runs in. `None`
/// everywhere else (nothing is held).
pub fn hold_key(iso: &crate::agent_cgroup::SessionIsolation, spec_json: &str) -> Option<HoldKey> {
    let plan = iso.scope.as_ref().filter(|p| p.fenced)?;
    let spec: serde_json::Value = serde_json::from_str(spec_json).ok()?;
    let mode = serde_json::to_value(crate::agent_terminals::Mode::Device).ok()?;
    (iso.fence && spec["terminals"]["mode"] == mode).then(|| HoldKey { ws: iso.ws.clone(), id: plan.id.clone() })
}

pub fn to_meta(k: &HoldKey) -> serde_json::Value {
    serde_json::json!({ "ws": k.ws, "id": k.id })
}

/// The hold a session's ptyd meta names, if any.
pub fn from_meta(meta: &serde_json::Value) -> Option<HoldKey> {
    meta.get(META_KEY).and_then(|v| serde_json::from_value(v.clone()).ok())
}

/// Frees one held pty (closes the master, or asks ptyd to).
pub type Release = Box<dyn FnOnce() -> Result<(), String> + Send>;

/// `agents empty <ws> <id>`: `Ok(true)` only for a confirmed empty scope.
pub type EmptyFn = fn(&HoldKey) -> Result<bool, String>;

pub struct Held {
    pub key: HoldKey,
    /// Which session (for the log).
    pub what: String,
    release: Option<Release>,
    since: Instant,
    next_at: Instant,
    asks: usize,
    gave_up: bool,
}

impl Held {
    pub fn new(key: HoldKey, what: String, release: Release, now: Instant) -> Self {
        Held { key, what, release: Some(release), since: now, next_at: now, asks: 0, gave_up: false }
    }
}

/// What one sweep did with one held pty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Empty: released (or the release itself failed: the hold is gone
    /// either way, with why).
    Released(Result<(), String>),
    /// Not empty yet, or the ask failed: kept, asked again later.
    Kept(String),
    /// Past [`RETRY_FOR`]: kept, and no longer asked.
    GaveUp(String),
}

/// One sweep over `held` at `now`: every hold due is asked once. Released
/// ones leave the list; everything else stays held.
pub fn sweep(held: &mut Vec<Held>, empty: &dyn Fn(&HoldKey) -> Result<bool, String>, now: Instant) -> Vec<(HoldKey, Outcome)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < held.len() {
        let h = &mut held[i];
        if h.gave_up || now < h.next_at {
            i += 1;
            continue;
        }
        let why = match empty(&h.key) {
            Ok(true) => {
                let r = h.release.take().map_or(Ok(()), |f| f());
                out.push((h.key.clone(), Outcome::Released(r)));
                held.remove(i);
                continue;
            }
            Ok(false) => "its scope still has processes".to_string(),
            Err(e) => e,
        };
        h.asks += 1;
        if now.duration_since(h.since) >= RETRY_FOR {
            h.gave_up = true;
            out.push((h.key.clone(), Outcome::GaveUp(why)));
        } else {
            h.next_at = now + BACKOFF[(h.asks - 1).min(BACKOFF.len() - 1)];
            out.push((h.key.clone(), Outcome::Kept(why)));
        }
        i += 1;
    }
    out
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());
/// The keys of the holds a sweep has taken out of [`HELD`] while it asks
/// (set and cleared under `HELD`'s lock), so a ptyd lost during a sweep
/// still finds them ([`ptyd_gone`]).
static SWEEPING: Mutex<Vec<HoldKey>> = Mutex::new(Vec::new());
static EMPTY: Mutex<Option<EmptyFn>> = Mutex::new(None);
static SWEEPER: OnceLock<std::sync::mpsc::Sender<()>> = OnceLock::new();

/// The daemon's `agents empty` (boot). Until it is set, nothing is released.
pub fn set_empty(f: EmptyFn) {
    *lock(&EMPTY) = Some(f);
    kick();
}

/// Hold `key`'s pty until its scope is confirmed empty, then `release`.
pub fn hold(key: HoldKey, what: String, release: Release) {
    crate::log_debug!("[agents] {what}: its terminal is held until its scope ({}:{}) is empty", key.ws, key.id);
    lock(&HELD).push(Held::new(key, what, release, Instant::now()));
    kick();
}

fn kick() {
    let tx = SWEEPER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let spawned = std::thread::Builder::new().name("k2-pty-hold".into()).spawn(move || loop {
            let wait = sweep_now();
            match rx.recv_timeout(wait) {
                Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
        });
        if let Err(e) = spawned {
            crate::log_debug!("[agents] ERROR the held-terminal sweeper didn't start ({e}): held terminals stay held");
        }
        tx
    });
    let _ = tx.send(());
}

/// Tests: held for a whole sweep, so a test can wait until no sweep has
/// the holds out of [`HELD`] (a reset, or a count of the list).
#[cfg(test)]
static SWEEP_ONE: Mutex<()> = Mutex::new(());

/// One sweep of the global list; how long until the next one is due.
fn sweep_now() -> Duration {
    #[cfg(test)]
    let _one = lock(&SWEEP_ONE);
    let Some(empty) = *lock(&EMPTY) else {
        retry_burns();
        return Duration::from_secs(5);
    };
    // The asks run outside the list's lock (each is a root helper call);
    // their keys stay visible in SWEEPING meanwhile.
    let mut mine = {
        let mut g = lock(&HELD);
        *lock(&SWEEPING) = g.iter().map(|h| h.key.clone()).collect();
        std::mem::take(&mut *g)
    };
    let out = sweep(&mut mine, &|k| empty(k), Instant::now());
    for (k, o) in out {
        if matches!(o, Outcome::Released(_)) {
            forget(&k);
        }
        match o {
            Outcome::Released(Ok(())) => crate::log_debug!("[agents] scope {}:{} is empty: its terminal is released", k.ws, k.id),
            Outcome::Released(Err(e)) => crate::log_debug!("[agents] scope {}:{} is empty; releasing its terminal: {e}", k.ws, k.id),
            Outcome::Kept(why) => crate::log_debug!("[agents] scope {}:{}: terminal still held ({why}); asked again shortly", k.ws, k.id),
            Outcome::GaveUp(why) => crate::log_debug!(
                "[agents] WARN scope {}:{}: terminal still held after {}s ({why}); it stays held until the daemon restarts or the scope is emptied",
                k.ws,
                k.id,
                RETRY_FOR.as_secs()
            ),
        }
    }
    let next = {
        let mut g = lock(&HELD);
        g.extend(mine);
        lock(&SWEEPING).clear();
        let now = Instant::now();
        g.iter().filter(|h| !h.gave_up).map(|h| h.next_at.saturating_duration_since(now)).min().unwrap_or(Duration::from_secs(60))
    };
    // NEW-3: an unsettled scope whose number couldn't be kept out of use
    // (not free yet) is tried again, soon.
    let retry = retry_burns();
    (if retry { next.min(BURN_RETRY) } else { next }).max(Duration::from_millis(50))
}

/// How soon the sweeper tries again to keep an unsettled scope's number
/// out of use.
const BURN_RETRY: Duration = Duration::from_secs(5);

/// Every unsettled scope with a known number not yet kept out of use: try
/// to take it now. `true` while one is still left.
fn retry_burns() -> bool {
    #[cfg(target_os = "linux")]
    {
        let keys = lock(&UNSETTLED).clone();
        let mut left = false;
        for k in keys {
            match try_burn(&k) {
                Ok(Some(n)) => crate::log_debug!("[agents] scope {}:{} isn't confirmed empty: /dev/pts/{n} is now kept out of use until it is", k.ws, k.id),
                Ok(None) => {}
                Err(_) => left = true,
            }
        }
        left
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Before a k2-ptyd shutdown, which closes every terminal it holds: every
/// scope whose terminal ptyd holds or may hold (`ptyd_keys`: the holds in
/// its sessions' metas) and every hold the sweeper has, emptied now with
/// `agents empty`. `Ok(n)`: all `n` confirmed empty, their holds dropped
/// (the shutdown frees them). `Err(why)`: at least one isn't; nothing is
/// dropped, and the caller must not shut ptyd down.
pub fn empty_before_shutdown(ptyd_keys: Vec<HoldKey>) -> Result<usize, String> {
    let Some(empty) = *lock(&EMPTY) else {
        let n = ptyd_keys.len() + lock(&HELD).len();
        return if n == 0 { Ok(0) } else { Err(format!("{n} held terminal(s), and no agents empty here")) };
    };
    empty_before_shutdown_with(ptyd_keys, &|k| empty(k))
}

fn empty_before_shutdown_with(ptyd_keys: Vec<HoldKey>, empty: &dyn Fn(&HoldKey) -> Result<bool, String>) -> Result<usize, String> {
    let mut keys = ptyd_keys;
    keys.extend(lock(&HELD).iter().map(|h| h.key.clone()));
    keys.extend(lock(&PTYD).as_ref().into_iter().flat_map(|m| m.values().cloned()));
    keys.sort_by(|a, b| (&a.ws, &a.id).cmp(&(&b.ws, &b.id)));
    keys.dedup();
    let mut not = Vec::new();
    for k in &keys {
        match empty(k) {
            Ok(true) => {}
            Ok(false) => not.push(format!("{}:{} still has processes", k.ws, k.id)),
            Err(e) => not.push(format!("{}:{}: {e}", k.ws, k.id)),
        }
    }
    if !not.is_empty() {
        return Err(not.join("; "));
    }
    lock(&HELD).retain(|h| !keys.contains(&h.key));
    for k in &keys {
        forget(k);
    }
    Ok(keys.len())
}

// ── scopes whose terminal may already be free (MUST 3) ─────────────────

/// Every device-mode session's scope, kept on disk from its spawn until its
/// terminal is released after a confirmed empty. After a crash (the daemon
/// or k2-ptyd killed) the terminals are free but the scopes, and the number
/// each may open, live on: the boot sweep empties every recorded scope no
/// running session claims, before the first new spawn.
pub const RECORD_FILE: &str = "agent-terminal-scopes.json";

static RECORD_LOCK: Mutex<()> = Mutex::new(());

fn record_path() -> std::path::PathBuf {
    crate::paths::k2_home().join("run").join(RECORD_FILE)
}

/// One recorded scope, with its session's own pty number when root said it
/// (`agents scope`'s `ownPty`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    ws: String,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pty: Option<u32>,
}

impl Entry {
    fn key(&self) -> HoldKey {
        HoldKey { ws: self.ws.clone(), id: self.id.clone() }
    }
    fn is(&self, k: &HoldKey) -> bool {
        self.ws == k.ws && self.id == k.id
    }
}

fn read_entries() -> Vec<Entry> {
    std::fs::read(record_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn read_record() -> Vec<HoldKey> {
    read_entries().iter().map(Entry::key).collect()
}

fn write_record(entries: &[Entry]) {
    let p = record_path();
    let r = p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(entries).unwrap_or_default())?;
        std::fs::rename(&tmp, &p)
    });
    if let Err(e) = r {
        crate::log_debug!("[agents] WARN the record of fenced terminals' scopes ({}) wasn't written: {e}", p.display());
    }
}

/// A device-mode session is about to start in `key`'s scope.
pub fn record(key: &HoldKey) {
    let _g = lock(&RECORD_LOCK);
    let mut v = read_entries();
    if !v.iter().any(|e| e.is(key)) {
        v.push(Entry { ws: key.ws.clone(), id: key.id.clone(), pty: None });
        write_record(&v);
    }
}

/// The major Linux numbers every `/dev/pts/<n>` under, with `n` whole as
/// its minor.
pub const PTS_MAJOR: u32 = 136;

/// Root placed `key`'s scope with the session's own pty (`major`, `minor`):
/// a Unix98 pty slave `/dev/pts/<minor>` when `major` is [`PTS_MAJOR`].
/// Any other major isn't a number this file can keep out of use: nothing
/// is recorded (an unsettled scope without a number refuses new terminals).
pub fn note_own_pty(key: &HoldKey, major: u32, n: u32) {
    if major != PTS_MAJOR {
        crate::log_debug!("[agents] WARN scope {}:{}: its own pty ({major}:{n}) isn't a /dev/pts number; not recorded", key.ws, key.id);
        return;
    }
    let _g = lock(&RECORD_LOCK);
    let mut v = read_entries();
    if let Some(e) = v.iter_mut().find(|e| e.is(key)) {
        e.pty = Some(n);
        write_record(&v);
    }
}

#[cfg(any(target_os = "linux", test))] // try_burn's (Linux) and the tests'
pub(crate) fn recorded_pty(key: &HoldKey) -> Option<u32> {
    read_entries().iter().find(|e| e.is(key)).and_then(|e| e.pty)
}

/// `key`'s scope was confirmed empty: its record goes, it is settled, and
/// a number burned for it comes back.
pub fn forget(key: &HoldKey) {
    let _g = lock(&RECORD_LOCK);
    let mut v = read_entries();
    let n = v.len();
    v.retain(|e| !e.is(key));
    if v.len() != n {
        write_record(&v);
    }
    lock(&UNSETTLED).retain(|k| k != key);
    #[cfg(target_os = "linux")]
    if lock(&BURNED).remove(key).is_some() {
        crate::log_debug!("[agents] scope {}:{} is empty: its terminal's number is back in use", key.ws, key.id);
    }
}

/// Scopes whose terminal may already be free and that aren't confirmed
/// empty yet (left from before this start, or k2-ptyd lost).
static UNSETTLED: Mutex<Vec<HoldKey>> = Mutex::new(Vec::new());

/// Numbers kept out of use for unsettled scopes: a pty with that number,
/// held open and unused, so no new terminal on this box (K2's or anyone's)
/// gets it while a process of that scope may still open it.
#[cfg(target_os = "linux")]
static BURNED: Mutex<std::collections::BTreeMap<HoldKey, std::os::fd::OwnedFd>> = Mutex::new(std::collections::BTreeMap::new());

/// Take pty number `n` and keep it: ptys are opened (lowest free number
/// first) until one is `n`; the others close again. `Err` when `n` is in
/// use already (another terminal has it) or can't be reached.
#[cfg(target_os = "linux")]
pub fn burn(n: u32) -> Result<std::os::fd::OwnedFd, String> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let mut others: Vec<OwnedFd> = Vec::new();
    for _ in 0..=(n.min(4096) + 64) {
        // SAFETY: open/ioctl on a descriptor owned here.
        let (fd, got) = unsafe {
            let m = libc::open(c"/dev/ptmx".as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
            if m < 0 {
                return Err(format!("/dev/ptmx: {}", std::io::Error::last_os_error()));
            }
            let fd = OwnedFd::from_raw_fd(m);
            let mut got: libc::c_uint = 0;
            if libc::ioctl(fd.as_raw_fd(), libc::TIOCGPTN, &mut got) != 0 {
                return Err(format!("a pty's number: {}", std::io::Error::last_os_error()));
            }
            (fd, got)
        };
        if got == n {
            return Ok(fd);
        }
        if got > n {
            return Err(format!("/dev/pts/{n} is already another terminal's"));
        }
        others.push(fd);
    }
    Err(format!("/dev/pts/{n} wasn't reached"))
}

/// Numbers kept out of use now.
pub fn burned() -> usize {
    #[cfg(target_os = "linux")]
    {
        lock(&BURNED).len()
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

/// Pure: of the recorded scopes, the ones no running session claims are
/// asked `agents empty`: (confirmed empty, still unsettled).
pub fn boot_sweep_with(recorded: &[HoldKey], claimed: &[HoldKey], empty: &dyn Fn(&HoldKey) -> Result<bool, String>) -> (Vec<HoldKey>, Vec<(HoldKey, String)>) {
    let mut done = Vec::new();
    let mut left = Vec::new();
    for k in recorded.iter().filter(|k| !claimed.contains(k)) {
        match empty(k) {
            Ok(true) => done.push(k.clone()),
            Ok(false) => left.push((k.clone(), "its scope still has processes".to_string())),
            Err(e) => left.push((k.clone(), e)),
        }
    }
    (done, left)
}

/// Boot, after k2-ptyd's sessions are adopted and before the server is
/// ready: every recorded scope that no running session claims (`claimed`:
/// the scopes of ptyd's running sessions) is emptied now. One that isn't
/// confirmed stays unsettled, its number kept out of use (asked again by
/// the sweeper, and before each new spawn). Returns how many were emptied.
pub fn boot_sweep(claimed: &[HoldKey]) -> usize {
    let recorded = read_record();
    let empty: EmptyFn = match *lock(&EMPTY) {
        Some(f) => f,
        None => |_| Err("no agents empty here".into()),
    };
    let (done, left) = boot_sweep_with(&recorded, claimed, &|k| empty(k));
    for k in &done {
        crate::log_debug!("[agents] boot: scope {}:{} (left from before this start) is empty", k.ws, k.id);
        forget(k);
    }
    for (k, why) in left {
        crate::log_debug!("[agents] WARN boot: scope {}:{} (left from before this start) isn't confirmed empty: {why}", k.ws, k.id);
        mark_unsettled(k.clone());
        hold(k, "a scope left from before this start".into(), Box::new(|| Ok(())));
    }
    done.len()
}

/// `k`'s terminal may already be free while its scope isn't confirmed
/// empty: it is unsettled, and its number (when recorded) is kept out of
/// use until the scope is confirmed empty.
fn mark_unsettled(k: HoldKey) {
    {
        let mut g = lock(&UNSETTLED);
        if g.contains(&k) {
            return;
        }
        g.push(k.clone());
    }
    #[cfg(target_os = "linux")]
    match try_burn(&k) {
        Ok(Some(n)) => crate::log_debug!("[agents] WARN scope {}:{} isn't confirmed empty: /dev/pts/{n} is kept out of use until it is", k.ws, k.id),
        Ok(None) => crate::log_debug!("[agents] WARN scope {}:{} isn't confirmed empty, and its terminal's number isn't known", k.ws, k.id),
        Err(e) => crate::log_debug!(
            "[agents] WARN scope {}:{} isn't confirmed empty, and its number can't be kept out of use yet ({e}): tried again shortly and before each new terminal",
            k.ws,
            k.id
        ),
    }
}

/// Keep unsettled `k`'s recorded number out of use, unless it already is.
/// `Ok(Some(n))`: taken now; `Ok(None)`: already kept, no number known, or
/// `k` is settled; `Err`: the number can't be taken (yet: another
/// terminal, or a process still holding the scope's own, has it).
#[cfg(target_os = "linux")]
fn try_burn(k: &HoldKey) -> Result<Option<u32>, String> {
    if lock(&BURNED).contains_key(k) {
        return Ok(None);
    }
    let Some(n) = recorded_pty(k) else { return Ok(None) };
    let fd = burn(n)?;
    // Settled meanwhile (`forget`): the number goes back (the fd closes).
    let unsettled = lock(&UNSETTLED);
    if unsettled.contains(k) {
        lock(&BURNED).insert(k.clone(), fd);
        return Ok(Some(n));
    }
    Ok(None)
}

/// Unsettled scopes whose number isn't kept out of use: while there is one,
/// the spawn gate refuses new terminals.
pub fn unsettled_unburned() -> usize {
    let keys = lock(&UNSETTLED).clone();
    #[cfg(target_os = "linux")]
    {
        let b = lock(&BURNED);
        keys.iter().filter(|k| !b.contains_key(*k)).count()
    }
    #[cfg(not(target_os = "linux"))]
    {
        keys.len()
    }
}

/// k2-ptyd was lost: the terminal of ptyd session `sid` is already free.
pub fn ptyd_lost(sid: &str) {
    if let Some(k) = ptyd_hold_of(sid) {
        crate::log_debug!("[agents] WARN k2-ptyd lost: scope {}:{}'s terminal is free before its scope is empty", k.ws, k.id);
        mark_unsettled(k);
    }
}

/// The connection to k2-ptyd closed (it exited or was killed): every hold
/// it had is free now, the sessions still running and the ones waiting
/// for their scope to empty (with the sweeper) alike.
pub fn ptyd_gone() {
    let mut keys: Vec<HoldKey> = lock(&PTYD).as_ref().into_iter().flat_map(|m| m.values().cloned()).collect();
    {
        // With the sweeper's list, the holds a sweep has out right now.
        let g = lock(&HELD);
        keys.extend(g.iter().map(|h| h.key.clone()));
        keys.extend(lock(&SWEEPING).iter().cloned());
    }
    for k in keys {
        mark_unsettled(k);
    }
}

/// Before a new terminal starts: every unsettled scope is emptied first.
/// One that still isn't confirmed is fine when its number is kept out of
/// use (the new terminal can't get it); otherwise the spawn is refused,
/// with why.
pub fn settle_before_spawn() -> Result<(), String> {
    settle_with(lock(&EMPTY).unwrap_or(|_| Err("no agents empty here".into())))
}

fn settle_with(empty: EmptyFn) -> Result<(), String> {
    let keys = lock(&UNSETTLED).clone();
    for k in keys {
        if empty(&k) == Ok(true) {
            forget(&k);
            continue;
        }
        // NEW-3: a number not kept out of use yet (it wasn't free when the
        // scope was unsettled) is tried again before each new terminal.
        #[cfg(target_os = "linux")]
        {
            let kept = lock(&BURNED).contains_key(&k);
            if kept || matches!(try_burn(&k), Ok(Some(_))) {
                continue;
            }
        }
        return Err(format!(
            "a fenced session's scope ({}:{}) isn't confirmed empty and its terminal's number may be free: no new terminal starts until it is ({} agent isolation layout status)",
            k.ws,
            k.id,
            crate::brand::CLI_NAME
        ));
    }
    Ok(())
}

/// Scopes not confirmed empty whose terminal may already be free.
pub fn unsettled() -> usize {
    lock(&UNSETTLED).len()
}

/// For the status row: (held and still asked, held and no longer asked).
pub fn status() -> (usize, usize) {
    let g = lock(&HELD);
    let stuck = g.iter().filter(|h| h.gave_up).count();
    (g.len() - stuck, stuck)
}

// ── in-process sessions ────────────────────────────────────────────────

/// A second descriptor of an in-process session's pty master, by session
/// id: alacritty closes its own at the exit, this one keeps the pty.
#[cfg(unix)]
static IN_PROCESS: Mutex<Option<HashMap<String, (HoldKey, std::os::fd::OwnedFd)>>> = Mutex::new(None);

/// Keep `master` (a dup of the session's pty master) until the session
/// ends ([`in_process_ended`]) and then its scope is empty.
#[cfg(unix)]
pub fn in_process_spawned(session: &str, key: HoldKey, master: std::os::fd::OwnedFd) {
    lock(&IN_PROCESS).get_or_insert_with(HashMap::new).insert(session.to_string(), (key, master));
}

/// The in-process session ended (its child's exit, or its kill): its held
/// master goes to the sweeper. Idempotent; nothing for an unheld session.
#[cfg(unix)]
pub fn in_process_ended(session: &str) {
    let taken = lock(&IN_PROCESS).as_mut().and_then(|m| m.remove(session));
    if let Some((key, fd)) = taken {
        hold(
            key,
            format!("session {session}"),
            Box::new(move || {
                drop(fd);
                Ok(())
            }),
        );
    }
}

/// Whether an in-process session's master is kept (tests).
#[cfg(unix)]
pub fn in_process_holds(session: &str) -> bool {
    lock(&IN_PROCESS).as_ref().is_some_and(|m| m.contains_key(session))
}

// ── ptyd-hosted sessions ───────────────────────────────────────────────

/// ptyd sessions spawned (or adopted) with a hold, by ptyd sid.
static PTYD: Mutex<Option<HashMap<String, HoldKey>>> = Mutex::new(None);

/// A ptyd session holds its pty past its exit (`spawn{hold_pty}`).
pub fn ptyd_spawned(sid: &str, key: HoldKey) {
    lock(&PTYD).get_or_insert_with(HashMap::new).insert(sid.to_string(), key);
}

/// The hold of a ptyd session, if it has one.
pub fn ptyd_hold_of(sid: &str) -> Option<HoldKey> {
    lock(&PTYD).as_ref().and_then(|m| m.get(sid).cloned())
}

/// A ptyd session is done: `release` is what the daemon did at its end
/// before (`ack_exit`). With a hold, that waits: the sweeper asks
/// `agents empty`, and on a confirmed empty sends `release_pty`, then
/// runs `release`. Without one, `release` runs now.
pub fn ptyd_finished(sid: &str, key: Option<HoldKey>, release_pty: Release, ack: Release) {
    let key = key.or_else(|| lock(&PTYD).as_mut().and_then(|m| m.remove(sid)));
    if let Some(m) = lock(&PTYD).as_mut() {
        m.remove(sid);
    }
    match key {
        // Already with the sweeper (its exit came first, then a kill):
        // the release acknowledges it; an ack now would drop the record a
        // restarted daemon finds the hold by.
        None if lock(&PTYD_PENDING).contains(sid) => {}
        None => {
            let _ = ack();
        }
        Some(k) => {
            lock(&PTYD_PENDING).insert(sid.to_string());
            let done = sid.to_string();
            hold(
                k,
                format!("ptyd session {sid}"),
                Box::new(move || {
                    let r = release_pty();
                    let _ = ack();
                    lock(&PTYD_PENDING).remove(&done);
                    r
                }),
            )
        }
    }
}

/// ptyd sids handed to the sweeper and not released yet.
static PTYD_PENDING: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

/// Whether a fenced terminal session may get the device mode: only when it
/// runs on a k2-ptyd (`ptyd_version`: the running one's version; `None`:
/// the session runs in the daemon) that holds a terminal past its exit
/// (`k2_ptyd::proto::HOLD_PTY_SINCE`). In the daemon, or on an older ptyd,
/// the daemon's own exit (an update, a restart, a crash) would free the
/// terminal while the session's scope, and the number it may open, live
/// on; such a session gets the shared mode, whose rule names the terminal
/// itself, not its number.
pub fn terminal_device_mode(ptyd_version: Option<&str>) -> bool {
    ptyd_version.is_some_and(k2_ptyd::proto::holds_pty)
}

/// The running k2-ptyd can't hold a terminal (older than
/// `k2_ptyd::proto::HOLD_PTY_SINCE`): fenced sessions on it get the shared
/// mode. Its version, for the status row.
static NO_PTYD_HOLD: Mutex<Option<String>> = Mutex::new(None);

pub fn note_ptyd_cannot_hold(version: &str) {
    let mut g = lock(&NO_PTYD_HOLD);
    if g.as_deref() != Some(version) {
        crate::log_debug!(
            "[agents] WARN k2-ptyd v{version} can't hold a terminal past its session's exit (needs v{}): fenced sessions get the shared mode until k2-ptyd is updated",
            k2_ptyd::proto::HOLD_PTY_SINCE
        );
        *g = Some(version.to_string());
    }
}

/// A fenced session ran in the daemon (k2-ptyd off or unavailable) and so
/// got the shared mode, for the status row.
static IN_PROCESS_SHARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn note_in_process_shared() {
    if !IN_PROCESS_SHARED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        crate::log_debug!("[agents] WARN a fenced session runs inside the daemon (k2-ptyd off or unavailable): it gets the shared mode, since its terminal can't be held past the daemon's exit");
    }
}

pub fn in_process_shared() -> bool {
    IN_PROCESS_SHARED.load(std::sync::atomic::Ordering::SeqCst)
}

pub fn ptyd_cannot_hold() -> Option<String> {
    lock(&NO_PTYD_HOLD).clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// The holds, the unsettled scopes, the burned numbers, the ptyd
    /// tables and `agents empty` are this process's own: one test at a
    /// time, each starting and ending (passed or not) with them empty and
    /// no `agents empty` set, so the real sweeper an earlier test started
    /// has nothing to ask and a count one test reads (`status()`) never
    /// includes another test's hold. Under plain `cargo test` the tests
    /// share one process (nextest runs each alone): both must agree.
    struct Fresh {
        _serial: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Fresh {
        fn drop(&mut self) {
            // The serial lock is still held here (the field drops after).
            reset();
        }
    }

    fn fresh() -> Fresh {
        static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        Fresh { _serial: serial }
    }

    /// Every table empty, with no sweep in flight (one could put the holds
    /// it has out back after the clear).
    fn reset() {
        let _no_sweep = lock(&SWEEP_ONE);
        *lock(&EMPTY) = None;
        lock(&HELD).clear();
        lock(&SWEEPING).clear();
        lock(&UNSETTLED).clear();
        #[cfg(target_os = "linux")]
        lock(&BURNED).clear();
        *lock(&PTYD) = None;
        lock(&PTYD_PENDING).clear();
        #[cfg(unix)]
        {
            *lock(&IN_PROCESS) = None;
        }
        ANSWER.store(0, Ordering::SeqCst);
        ASKED.store(0, Ordering::SeqCst);
    }

    /// `f` with no sweep in flight: the sweeper takes the holds out of
    /// [`HELD`] while it asks, so a count read mid-sweep would miss them.
    fn between_sweeps<T>(f: impl FnOnce() -> T) -> T {
        let _no_sweep = lock(&SWEEP_ONE);
        f()
    }

    fn key() -> HoldKey {
        HoldKey { ws: "ws-1".into(), id: "0123456789abcdef".into() }
    }

    fn counted(n: &Arc<AtomicUsize>) -> Release {
        let n = Arc::clone(n);
        Box::new(move || {
            n.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }

    #[test]
    fn a_held_pty_is_released_only_on_a_confirmed_empty() {
        let _fresh = fresh();
        let released = Arc::new(AtomicUsize::new(0));
        let t0 = Instant::now();
        let mut held = vec![Held::new(key(), "s".into(), counted(&released), t0)];
        // Not empty: kept, not released, asked again later (not at once).
        let out = sweep(&mut held, &|_| Ok(false), t0);
        assert_eq!(out, vec![(key(), Outcome::Kept("its scope still has processes".into()))]);
        assert_eq!((held.len(), released.load(Ordering::SeqCst)), (1, 0));
        assert!(sweep(&mut held, &|_| panic!("asked before its time"), t0 + Duration::from_millis(500)).is_empty());
        // The ask failed: kept too.
        let out = sweep(&mut held, &|_| Err("the root helper is gone".into()), t0 + Duration::from_secs(3));
        assert_eq!(out, vec![(key(), Outcome::Kept("the root helper is gone".into()))]);
        assert_eq!(released.load(Ordering::SeqCst), 0, "never released without a confirmed empty");
        // Empty: released once, and gone from the list.
        let out = sweep(&mut held, &|k| Ok(k == &key()), t0 + Duration::from_secs(60));
        assert_eq!(out, vec![(key(), Outcome::Released(Ok(())))]);
        assert!(held.is_empty());
        assert_eq!(released.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn past_the_retry_window_it_stays_held_and_is_no_longer_asked() {
        let _fresh = fresh();
        let released = Arc::new(AtomicUsize::new(0));
        let t0 = Instant::now();
        let mut held = vec![Held::new(key(), "s".into(), counted(&released), t0)];
        let out = sweep(&mut held, &|_| Ok(false), t0 + RETRY_FOR);
        assert!(matches!(&out[..], [(_, Outcome::GaveUp(_))]), "{out:?}");
        assert_eq!(held.len(), 1, "still held");
        assert!(sweep(&mut held, &|_| panic!("no more asks"), t0 + RETRY_FOR * 4).is_empty());
        assert_eq!(released.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_hold_rides_the_ptyd_meta() {
        let _fresh = fresh();
        let mut meta = serde_json::json!({ "session_id": "x" });
        assert_eq!(from_meta(&meta), None);
        meta[META_KEY] = to_meta(&key());
        assert_eq!(from_meta(&meta), Some(key()));
        meta[META_KEY] = serde_json::json!("nonsense");
        assert_eq!(from_meta(&meta), None);
    }

    #[test]
    fn a_ptyd_session_without_a_hold_is_acked_at_once() {
        let _fresh = fresh();
        let acked = Arc::new(AtomicUsize::new(0));
        let released = Arc::new(AtomicUsize::new(0));
        ptyd_finished("no-hold-sid", None, counted(&released), counted(&acked));
        assert_eq!((acked.load(Ordering::SeqCst), released.load(Ordering::SeqCst)), (1, 0));
    }

    /// The scope's answer the test's `agents empty` gives (0 not empty, 1
    /// empty, 2 the call fails), and how often it was asked.
    static ANSWER: AtomicUsize = AtomicUsize::new(0);
    static ASKED: AtomicUsize = AtomicUsize::new(0);

    fn test_empty(k: &HoldKey) -> Result<bool, String> {
        assert_eq!(k, &key());
        ASKED.fetch_add(1, Ordering::SeqCst);
        match ANSWER.load(Ordering::SeqCst) {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err("the root helper is gone".into()),
        }
    }

    /// [`status`] for this module's test key only: (held, given up). The
    /// hold table is the process's, so another test of the crate (outside
    /// this module's lock) may hold a terminal of its own meanwhile.
    fn held_of_key() -> (usize, usize) {
        let _no_sweep = lock(&SWEEP_ONE);
        let g = lock(&HELD);
        let mine: Vec<&Held> = g.iter().filter(|h| h.key == key()).collect();
        let stuck = mine.iter().filter(|h| h.gave_up).count();
        (mine.len() - stuck, stuck)
    }

    fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
        let t = Instant::now();
        while !f() {
            if t.elapsed() > within {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// The daemon's end of a held ptyd session, on the real sweeper: the
    /// exit hands it over, `agents empty` is asked; not empty (or a failed
    /// ask) keeps it held and unacknowledged; empty sends `release_pty`,
    /// then `ack_exit`, in that order, once.
    #[test]
    fn exited_then_empty_then_release_and_not_empty_keeps_it_held() {
        let _fresh = fresh();
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let (o1, o2) = (Arc::clone(&order), Arc::clone(&order));
        set_empty(test_empty);
        ptyd_spawned("sid-held", key());
        assert_eq!(ptyd_hold_of("sid-held"), Some(key()));
        ptyd_finished(
            "sid-held",
            None,
            Box::new(move || {
                o1.lock().unwrap().push("release_pty");
                Ok(())
            }),
            Box::new(move || {
                o2.lock().unwrap().push("ack_exit");
                Ok(())
            }),
        );
        assert!(until(Duration::from_secs(5), || ASKED.load(Ordering::SeqCst) >= 1), "agents empty asked at the exit");
        // The session's kill after its exit: the hold is with the sweeper,
        // so nothing is acknowledged now (the release does that).
        let (o3, o4) = (Arc::clone(&order), Arc::clone(&order));
        ptyd_finished(
            "sid-held",
            None,
            Box::new(move || {
                o3.lock().unwrap().push("kill: release_pty");
                Ok(())
            }),
            Box::new(move || {
                o4.lock().unwrap().push("kill: ack_exit");
                Ok(())
            }),
        );
        ANSWER.store(2, Ordering::SeqCst);
        assert!(until(Duration::from_secs(10), || ASKED.load(Ordering::SeqCst) >= 2), "asked again after a not-empty");
        std::thread::sleep(Duration::from_millis(200));
        assert!(order.lock().unwrap().is_empty(), "not empty, then a failed ask: still held, not acknowledged");
        assert_eq!(held_of_key(), (1, 0), "this test's hold: held, not given up (all holds now: {:?})", status());
        ANSWER.store(1, Ordering::SeqCst);
        assert!(until(Duration::from_secs(15), || order.lock().unwrap().len() == 2), "released once empty");
        assert_eq!(*order.lock().unwrap(), ["release_pty", "ack_exit"]);
        assert_eq!(held_of_key(), (0, 0), "this test's hold is gone (all holds now: {:?})", status());
        assert_eq!(ptyd_hold_of("sid-held"), None);
    }

    /// In-process: the second master descriptor stays open after the
    /// session's end until its scope is empty (a pipe stands in for the
    /// master: its reader sees EOF only once the held end closes).
    #[cfg(unix)]
    #[test]
    fn an_in_process_master_is_closed_only_after_a_confirmed_empty() {
        let _fresh = fresh();
        use std::io::Read;
        use std::os::fd::OwnedFd;
        let (mut r, w) = std::io::pipe().expect("pipe");
        set_nonblocking(&r);
        in_process_spawned("session-a", key(), OwnedFd::from(w));
        assert!(in_process_holds("session-a"));
        ANSWER.store(0, Ordering::SeqCst);
        set_empty(test_empty);
        in_process_ended("session-a");
        assert!(!in_process_holds("session-a"), "handed to the sweeper");
        assert!(until(Duration::from_secs(5), || ASKED.load(Ordering::SeqCst) >= 1));
        let mut b = [0u8; 1];
        assert_eq!(r.read(&mut b).map_err(|e| e.kind()), Err(std::io::ErrorKind::WouldBlock), "still open while the scope isn't empty");
        ANSWER.store(1, Ordering::SeqCst);
        assert!(until(Duration::from_secs(10), || matches!(r.read(&mut b), Ok(0))), "closed once the scope is empty");
        in_process_ended("session-a");
        in_process_ended("never-held");
    }

    #[cfg(unix)]
    fn set_nonblocking(r: &std::io::PipeReader) {
        use std::os::fd::AsRawFd;
        // SAFETY: fcntl flags on a descriptor we own.
        unsafe {
            let fl = libc::fcntl(r.as_raw_fd(), libc::F_GETFL);
            assert!(fl >= 0 && libc::fcntl(r.as_raw_fd(), libc::F_SETFL, fl | libc::O_NONBLOCK) == 0);
        }
    }

    /// MUST 2: a k2-ptyd shutdown waits for every held terminal's scope to
    /// be confirmed empty, the ones in ptyd's metas and the sweeper's; one
    /// that isn't refuses the shutdown and drops nothing.
    #[test]
    fn a_ptyd_shutdown_needs_every_held_scope_empty_first() {
        let _fresh = fresh();
        let other = HoldKey { ws: "ws-2".into(), id: "fedcba9876543210".into() };
        let released = Arc::new(AtomicUsize::new(0));
        lock(&HELD).push(Held::new(key(), "s".into(), counted(&released), Instant::now()));
        let asked = Mutex::new(Vec::new());
        let r = empty_before_shutdown_with(vec![other.clone(), key()], &|k| {
            asked.lock().unwrap().push(k.clone());
            Ok(k != &other)
        });
        let e = r.expect_err("a scope still has processes");
        assert!(e.contains("ws-2:fedcba9876543210 still has processes"), "{e}");
        assert_eq!(asked.lock().unwrap().len(), 2, "each scope asked once (deduplicated)");
        assert_eq!(lock(&HELD).len(), 1, "nothing dropped");
        assert_eq!(empty_before_shutdown_with(vec![other.clone()], &|_| Err("gone helper".into())).map_err(|e| e.contains("gone helper")), Err(true));
        assert_eq!(empty_before_shutdown_with(vec![other], &|_| Ok(true)), Ok(2));
        assert!(lock(&HELD).is_empty(), "confirmed empty: the shutdown frees them");
        assert_eq!(released.load(Ordering::SeqCst), 0, "never released by ptyd here; its exit closes them");
    }

    /// MUST 3: at boot, every recorded scope no running session claims is
    /// emptied; one not confirmed stays unsettled; a claimed one is never
    /// asked (its session runs, its terminal still held by ptyd).
    #[test]
    fn the_boot_sweep_empties_every_unclaimed_recorded_scope() {
        let _fresh = fresh();
        let a = key();
        let b = HoldKey { ws: "ws-2".into(), id: "fedcba9876543210".into() };
        let c = HoldKey { ws: "ws-3".into(), id: "00112233445566778899".into() };
        let asked = Mutex::new(Vec::new());
        let (done, left) = boot_sweep_with(&[a.clone(), b.clone(), c.clone()], std::slice::from_ref(&c), &|k| {
            asked.lock().unwrap().push(k.clone());
            if k == &a {
                Ok(true)
            } else {
                Ok(false)
            }
        });
        assert_eq!(done, vec![a.clone()]);
        assert_eq!(left, vec![(b.clone(), "its scope still has processes".to_string())]);
        assert_eq!(*asked.lock().unwrap(), vec![a, b], "the claimed scope is never asked");
    }

    /// k2-ptyd lost: a held session's scope is unsettled until emptied;
    /// the spawn gate empties it before a new terminal starts.
    #[test]
    fn a_lost_ptyd_unsettles_the_scope_until_the_spawn_gate_empties_it() {
        let _fresh = fresh();
        let _home = crate::test_env::TempHome::new();
        ANSWER.store(1, Ordering::SeqCst);
        set_empty(test_empty);
        ptyd_spawned("sid-lost", key());
        ptyd_lost("sid-lost");
        assert_eq!(unsettled(), 1);
        assert_eq!(settle_before_spawn(), Ok(()));
        assert_eq!(unsettled(), 0, "emptied before the next terminal");
        ptyd_lost("never-held");
        assert_eq!(unsettled(), 0);
    }

    /// NEW-2: k2-ptyd lost while a sweep has the holds out of the list (it
    /// is asking `agents empty`): those scopes are unsettled all the same.
    #[test]
    fn a_ptyd_lost_during_a_sweep_unsettles_the_scopes_the_sweep_has_out() {
        let _fresh = fresh();
        let _home = crate::test_env::TempHome::new();
        fn lost_while_asked(k: &HoldKey) -> Result<bool, String> {
            assert_eq!(k, &key());
            ptyd_gone();
            Ok(false)
        }
        // This test runs a sweep itself. Under plain `cargo test` the real
        // sweeper an earlier test started may run one too: either way the
        // one ask goes the same, and the hold's next ask is seconds away.
        assert_eq!(unsettled(), 0);
        *lock(&EMPTY) = Some(lost_while_asked);
        lock(&HELD).push(Held::new(key(), "s".into(), Box::new(|| Ok(())), Instant::now()));
        sweep_now();
        assert_eq!(unsettled(), 1, "the scope the sweep had out is unsettled");
        assert_eq!(between_sweeps(status), (1, 0), "and its hold is back with the sweeper");
        assert!(between_sweeps(|| lock(&SWEEPING).is_empty()), "cleared after the sweep");
    }

    /// N2: when `agents empty` can't confirm an unsettled scope and its
    /// terminal's number isn't known, a new terminal is refused (the gate
    /// fails closed), pointing at layout status.
    #[test]
    fn the_spawn_gate_refuses_while_a_scope_with_no_known_number_is_unsettled() {
        let _fresh = fresh();
        let _home = crate::test_env::TempHome::new();
        ANSWER.store(2, Ordering::SeqCst);
        set_empty(test_empty);
        ptyd_spawned("sid-x", key());
        ptyd_lost("sid-x");
        let e = settle_before_spawn().expect_err("refused while unsettled with no number to keep out of use");
        assert!(e.contains("no new terminal starts until it is") && e.contains("agent isolation layout status"), "{e}");
        ANSWER.store(1, Ordering::SeqCst);
        assert_eq!(settle_before_spawn(), Ok(()), "confirmed empty: terminals start again");
        assert_eq!(unsettled(), 0);
    }

    #[cfg(target_os = "linux")]
    fn pty_master() -> (std::os::fd::OwnedFd, u32) {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        // SAFETY: a fresh descriptor owned by the OwnedFd; TIOCGPTN on it.
        unsafe {
            let m = libc::open(c"/dev/ptmx".as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
            assert!(m >= 0, "/dev/ptmx: {}", std::io::Error::last_os_error());
            let fd = OwnedFd::from_raw_fd(m);
            let mut n: libc::c_uint = 0;
            assert_eq!(libc::ioctl(fd.as_raw_fd(), libc::TIOCGPTN, &mut n), 0);
            (fd, n)
        }
    }

    /// N2 (b): an unsettled scope whose number is recorded has that number
    /// kept out of use (no new pty gets it), the spawn gate lets terminals
    /// start, it is counted, and the number comes back only once the scope
    /// is confirmed empty.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_unsettled_scopes_number_is_kept_out_of_use_until_its_scope_is_empty() {
        let _fresh = fresh();
        let _home = crate::test_env::TempHome::new();
        let n = pty_master().1;
        record(&key());
        note_own_pty(&key(), PTS_MAJOR, n);
        ANSWER.store(2, Ordering::SeqCst);
        set_empty(test_empty);
        ptyd_spawned("sid-b", key());
        ptyd_lost("sid-b");
        assert_eq!(burned(), 1, "the number is kept out of use");
        let next: Vec<_> = (0..3).map(|_| pty_master()).collect();
        assert!(next.iter().all(|(_, got)| *got != n), "a new terminal got the unsettled number {n}");
        drop(next);
        assert_eq!(settle_before_spawn(), Ok(()), "the number is out of use: terminals start");
        assert_eq!(burned(), 1, "still kept: the scope isn't confirmed empty");
        ANSWER.store(1, Ordering::SeqCst);
        assert_eq!(settle_before_spawn(), Ok(()));
        assert_eq!((burned(), unsettled()), (0, 0), "confirmed empty: the number is back");
        let again = burn(n).expect("the number is free again");
        drop(again);
    }

    /// NEW-3 setup: an unsettled scope whose recorded number another
    /// terminal still has (a leftover process keeping the scope's own open,
    /// or a number not freed yet): it can't be kept out of use, so the gate
    /// refuses. Returns that terminal and the number. No sweeper thread.
    #[cfg(target_os = "linux")]
    fn unsettled_with_its_number_taken(sid: &str) -> (std::os::fd::OwnedFd, u32) {
        let (other, n) = pty_master();
        record(&key());
        note_own_pty(&key(), PTS_MAJOR, n);
        ANSWER.store(2, Ordering::SeqCst);
        *lock(&EMPTY) = Some(test_empty);
        ptyd_spawned(sid, key());
        ptyd_lost(sid);
        assert_eq!((unsettled(), burned(), unsettled_unburned()), (1, 0, 1), "its number is still another terminal's");
        let e = settle_before_spawn().expect_err("refused while the number can't be kept out of use");
        assert!(e.contains("no new terminal starts until it is"), "{e}");
        (other, n)
    }

    /// NEW-3: once the number is free, the spawn gate takes it (kept out of
    /// use) and terminals start again, the scope still unsettled.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_spawn_gate_keeps_a_number_out_of_use_once_it_is_free() {
        let _fresh = fresh();
        let _home = crate::test_env::TempHome::new();
        let (other, n) = unsettled_with_its_number_taken("sid-g");
        drop(other);
        assert!(until(Duration::from_secs(5), || settle_before_spawn().is_ok()), "the gate took the freed number");
        assert_eq!((burned(), unsettled(), unsettled_unburned()), (1, 1, 0));
        let next: Vec<_> = (0..3).map(|_| pty_master()).collect();
        assert!(next.iter().all(|(_, got)| *got != n), "a new terminal got the unsettled number {n}");
        drop(next);
        ANSWER.store(1, Ordering::SeqCst);
        assert_eq!(settle_before_spawn(), Ok(()));
        assert_eq!((burned(), unsettled()), (0, 0), "confirmed empty: the number is back");
    }

    /// NEW-3: the sweeper takes the number too, once it is free, with no
    /// spawn asking.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_sweeper_keeps_a_number_out_of_use_once_it_is_free() {
        let _fresh = fresh();
        let _home = crate::test_env::TempHome::new();
        let (other, n) = unsettled_with_its_number_taken("sid-s");
        assert!(sweep_now() <= BURN_RETRY, "asked again soon while the number isn't kept");
        assert_eq!(burned(), 0);
        drop(other);
        assert!(
            until(Duration::from_secs(5), || {
                sweep_now();
                burned() == 1
            }),
            "the sweeper took the freed number"
        );
        assert_eq!(unsettled_unburned(), 0);
        assert!(burn(n).is_err(), "kept out of use");
    }

    /// NEW-3: a number taken for a scope that settled meanwhile (confirmed
    /// empty between the read of its number and the take) goes back at
    /// once, never kept for a scope no longer unsettled.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_number_taken_as_its_scope_settles_goes_back() {
        let _fresh = fresh();
        let _home = crate::test_env::TempHome::new();
        let n = pty_master().1;
        record(&key());
        note_own_pty(&key(), PTS_MAJOR, n);
        assert_eq!(unsettled(), 0);
        assert_eq!(try_burn(&key()), Ok(None));
        assert_eq!(burned(), 0);
        drop(burn(n).expect("the number went back"));
    }

    /// The wiring, by source: every terminal spawn goes through the gate
    /// before any pty opens; a device-mode session is recorded and asks root
    /// for the program; the backend's device decision reaches the wrap; a
    /// lost ptyd (per session and as a whole) unsettles its scopes.
    #[test]
    fn the_spawn_path_and_ptyd_loss_are_wired() {
        let _fresh = fresh();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let read = |f: &str| std::fs::read_to_string(src.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
        let pty = read("terminal/daemon_pty.rs");
        let at = |n: &str| pty.find(n).unwrap_or_else(|| panic!("daemon_pty.rs has no {n}"));
        let gate = at("crate::agent_pty_hold::settle_before_spawn().map_err(io::Error::other)?;");
        assert!(gate < at("return Self::spawn_ptyd(cfg, req, store_args, pty_hold);") && gate < at("let SpawnedChild { pty, child_pid } = match backend.spawn(req)"), "the gate runs before either backend opens a pty");
        assert!(at("crate::agent_cgroup::wrap_with(iso, program, args, &program_env, device_ok)") > at("let (choice, device_ok) = Self::choose_backend(&cfg);"), "the backend's decision reaches the wrap");
        assert!(pty.contains("crate::agent_pty_hold::record(k);"), "a device-mode session is recorded");
        assert!(pty.contains("p.devices = true;"), "a device-mode session asks root for the program");
        assert!(read("terminal/ptyd/io.rs").contains("crate::agent_pty_hold::ptyd_lost(&self.sid);"), "a session's lost ptyd unsettles its scope");
        assert!(read("terminal/ptyd/client.rs").contains("crate::agent_pty_hold::ptyd_gone();"), "a lost ptyd unsettles every hold it had");
    }

    /// A number another terminal has can't be burned.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_number_in_use_is_never_burned() {
        let _fresh = fresh();
        let (fd, n) = pty_master();
        let e = burn(n).expect_err("in use");
        assert!(e.contains("already another terminal's"), "{e}");
        drop(fd);
    }

    /// MUST 1: the device mode only on a k2-ptyd that holds a terminal;
    /// never in the daemon, never on an older ptyd.
    #[test]
    fn the_device_mode_needs_a_ptyd_that_holds_the_terminal() {
        let _fresh = fresh();
        assert!(terminal_device_mode(Some(k2_ptyd::proto::HOLD_PTY_SINCE)));
        assert!(terminal_device_mode(Some(k2_ptyd::proto::PTYD_VERSION)));
        for v in [None, Some("0.2.0"), Some("0.1.0"), Some(""), Some("x")] {
            assert!(!terminal_device_mode(v), "{v:?}");
        }
    }

    #[test]
    fn hold_key_needs_the_device_mode_and_a_fenced_scope() {
        let _fresh = fresh();
        let plan = crate::agent_scope::ScopePlan { id: "0123456789abcdef".into(), fenced: true, mem_mb: None, cpu_pct: None, devices: false, badge: crate::agent_scope::BadgeMode::Off, sid: None };
        let iso = crate::agent_cgroup::SessionIsolation {
            ws: "ws-1".into(),
            identity: true,
            root_placed: true,
            fence: true,
            workspace: None,
            scope: Some(plan.clone()),
            secrets_dir: None,
            given: Default::default(),
            record: false,
        };
        let spec = |mode: Option<crate::agent_terminals::Mode>| {
            serde_json::json!({ "v": 1, "terminals": mode.map(crate::agent_terminals::TerminalsSpec::new) }).to_string()
        };
        use crate::agent_terminals::Mode;
        assert_eq!(hold_key(&iso, &spec(Some(Mode::Device))), Some(HoldKey { ws: "ws-1".into(), id: plan.id.clone() }));
        assert_eq!(hold_key(&iso, &spec(Some(Mode::Shared))), None, "the shared mode opens only the own pty by name: nothing to hold");
        assert_eq!(hold_key(&iso, &spec(None)), None);
        assert_eq!(hold_key(&iso, "not json"), None);
        let unfenced = crate::agent_cgroup::SessionIsolation { fence: false, ..iso.clone() };
        assert_eq!(hold_key(&unfenced, &spec(Some(Mode::Device))), None);
        let open = crate::agent_cgroup::SessionIsolation { scope: Some(crate::agent_scope::ScopePlan { fenced: false, ..plan }), ..iso };
        assert_eq!(hold_key(&open, &spec(Some(Mode::Device))), None, "an open scope holds nothing");
    }
}
