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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// One sweep of the global list; how long until the next one is due.
fn sweep_now() -> Duration {
    let Some(empty) = *lock(&EMPTY) else { return Duration::from_secs(5) };
    // The asks run outside the list's lock (each is a root helper call).
    let mut mine = std::mem::take(&mut *lock(&HELD));
    let out = sweep(&mut mine, &|k| empty(k), Instant::now());
    for (k, o) in out {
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
    let mut g = lock(&HELD);
    g.extend(mine);
    let now = Instant::now();
    g.iter().filter(|h| !h.gave_up).map(|h| h.next_at.saturating_duration_since(now)).min().unwrap_or(Duration::from_secs(60)).max(Duration::from_millis(50))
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

/// The ptyd a fenced session in the device mode would run on can't hold
/// its pty (older than `k2_ptyd::proto::HOLD_PTY_SINCE`): such sessions run
/// in the daemon instead. Its version, for the status row.
static NO_PTYD_HOLD: Mutex<Option<String>> = Mutex::new(None);

pub fn note_ptyd_cannot_hold(version: &str) {
    let mut g = lock(&NO_PTYD_HOLD);
    if g.as_deref() != Some(version) {
        crate::log_debug!(
            "[agents] WARN k2-ptyd v{version} can't hold a terminal past its session's exit (needs v{}): fenced sessions run inside the daemon, and end with it, until k2-ptyd is updated",
            k2_ptyd::proto::HOLD_PTY_SINCE
        );
        *g = Some(version.to_string());
    }
}

pub fn ptyd_cannot_hold() -> Option<String> {
    lock(&NO_PTYD_HOLD).clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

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
        let mut meta = serde_json::json!({ "session_id": "x" });
        assert_eq!(from_meta(&meta), None);
        meta[META_KEY] = to_meta(&key());
        assert_eq!(from_meta(&meta), Some(key()));
        meta[META_KEY] = serde_json::json!("nonsense");
        assert_eq!(from_meta(&meta), None);
    }

    #[test]
    fn a_ptyd_session_without_a_hold_is_acked_at_once() {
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
        assert_eq!(status(), (1, 0));
        ANSWER.store(1, Ordering::SeqCst);
        assert!(until(Duration::from_secs(15), || order.lock().unwrap().len() == 2), "released once empty");
        assert_eq!(*order.lock().unwrap(), ["release_pty", "ack_exit"]);
        assert_eq!(status(), (0, 0));
        assert_eq!(ptyd_hold_of("sid-held"), None);
    }

    /// In-process: the second master descriptor stays open after the
    /// session's end until its scope is empty (a pipe stands in for the
    /// master: its reader sees EOF only once the held end closes).
    #[cfg(unix)]
    #[test]
    fn an_in_process_master_is_closed_only_after_a_confirmed_empty() {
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

    #[test]
    fn hold_key_needs_the_device_mode_and_a_fenced_scope() {
        let plan = crate::agent_scope::ScopePlan { id: "0123456789abcdef".into(), fenced: true, mem_mb: None, cpu_pct: None };
        let iso = crate::agent_cgroup::SessionIsolation {
            ws: "ws-1".into(),
            identity: true,
            root_placed: true,
            fence: true,
            workspace: None,
            scope: Some(plan.clone()),
            secrets_dir: None,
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
