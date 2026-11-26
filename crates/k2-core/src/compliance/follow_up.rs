//! The follow-up queue (S-1): one later run of one check that a collector
//! asked for ([`Collector::follow_up_after`](super::Collector::follow_up_after)),
//! e.g. the vault chain waiting for the vault's own minute check, so its
//! "checking" line doesn't sit until the next daily run.
//!
//! - At most one follow-up waits per check: an ask while one is waiting is
//!   dropped (the waiting one confirms the newest walk anyway). The run a
//!   follow-up starts may ask for the next attempt; the runner stops at
//!   [`MAX_FOLLOW_UPS`], and so does this queue.
//! - Only while compliance is on: an ask while it is off is dropped, a
//!   follow-up whose time comes while it is off does nothing, and turning
//!   it off ([`FollowUps::cancel_all`], from `Scheduler::apply`) cancels
//!   every waiting one.
//! - A run already going when a follow-up's time comes: it waits once more
//!   and tries again, at most [`BUSY_RETRIES`] times, then gives up (the
//!   line stays unknown with its reason, never a pass).
//! - Timers are tokio's, so tests drive them with paused time.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use super::framework::MAX_FOLLOW_UPS;
use super::runner::{Engine, EngineError, FollowUp, RunRequest};

/// How long after a run its follow-up runs (S-1): past the vault's next
/// once-a-minute full check.
pub const FOLLOW_UP_DELAY: Duration = Duration::from_secs(75);

/// Tries again this many times when another run is going.
pub const BUSY_RETRIES: u32 = 4;

struct Waiting {
    id: u64,
    task: tokio::task::JoinHandle<()>,
    /// Its run has started: the ask that run makes (the next attempt)
    /// replaces this entry instead of being dropped.
    firing: Arc<AtomicBool>,
}

/// The waiting follow-ups, by check id.
pub struct FollowUps {
    engine: Weak<Engine>,
    handle: tokio::runtime::Handle,
    waiting: Mutex<HashMap<String, Waiting>>,
    next_id: AtomicU64,
}

impl FollowUps {
    pub fn new(engine: Weak<Engine>, handle: tokio::runtime::Handle) -> Self {
        Self { engine, handle, waiting: Mutex::new(HashMap::new()), next_id: AtomicU64::new(1) }
    }

    /// Queue `f` (see the module docs for what is dropped).
    pub fn queue(self: &Arc<Self>, f: FollowUp) {
        let Some(engine) = self.engine.upgrade() else { return };
        if !engine.enabled() || f.attempt == 0 || f.attempt > MAX_FOLLOW_UPS {
            return;
        }
        let Ok(mut waiting) = self.waiting.lock() else { return };
        if let Some(w) = waiting.get(&f.check_id) {
            if !w.task.is_finished() && !w.firing.load(Ordering::SeqCst) {
                return;
            }
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let firing = Arc::new(AtomicBool::new(false));
        let me = Arc::downgrade(self);
        let task = self.handle.spawn(fire(Weak::clone(&self.engine), me, id, f.clone(), Arc::clone(&firing)));
        waiting.insert(f.check_id, Waiting { id, task, firing });
    }

    /// Cancel every waiting follow-up (compliance turned off).
    pub fn cancel_all(&self) {
        if let Ok(mut waiting) = self.waiting.lock() {
            for (_, w) in waiting.drain() {
                w.task.abort();
            }
        }
    }

    /// Follow-ups waiting (or running) now.
    pub fn pending(&self) -> usize {
        self.waiting.lock().map(|w| w.values().filter(|w| !w.task.is_finished()).count()).unwrap_or(0)
    }

    fn done(&self, check_id: &str, id: u64) {
        if let Ok(mut waiting) = self.waiting.lock() {
            if waiting.get(check_id).is_some_and(|w| w.id == id) {
                waiting.remove(check_id);
            }
        }
    }
}

async fn fire(engine: Weak<Engine>, queue: Weak<FollowUps>, id: u64, f: FollowUp, firing: Arc<AtomicBool>) {
    for _ in 0..=BUSY_RETRIES {
        tokio::time::sleep(f.after).await;
        let Some(e) = engine.upgrade() else { break };
        if !e.enabled() {
            break;
        }
        firing.store(true, Ordering::SeqCst);
        let req = RunRequest::follow_up(f.check_id.clone(), f.attempt);
        match tokio::task::spawn_blocking(move || e.run_now(req)).await {
            Ok(Err(EngineError::AlreadyRunning(_))) => firing.store(false, Ordering::SeqCst),
            Ok(Err(err)) => {
                crate::log_debug!("[compliance] follow-up {} not done: {err}", f.attempt);
                break;
            }
            _ => break,
        }
    }
    if let Some(q) = queue.upgrade() {
        q.done(&f.check_id, id);
    }
}
