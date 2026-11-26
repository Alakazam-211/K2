//! Scheduling (pack §3.2): a full run daily at 03:00 server local time plus
//! 0–30 min jitter, then the prune; and a run 5 minutes after start when the
//! last full run finished more than 24 h ago (or never). The scheduler is a
//! daemon task, not a heartbeat or OS cron; what it needs to know survives a
//! restart because it is read back from `compliance_runs`.
//!
//! **Only while `compliance.enabled` is on.** The daemon calls
//! [`Scheduler::apply`] at boot and after every settings change
//! (`/cli/settings/{update,reset}`, like the other runtime mirrors): it
//! starts the task when compliance is on and stops it when it is off, with
//! no daemon restart. While off there is no task and no timer.
//!
//! It also owns the follow-up queue ([`super::follow_up`], S-1): the engine
//! hands it the one-check follow-ups collectors ask for; turning compliance
//! off cancels the waiting ones.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeZone};

use super::follow_up::FollowUps;
use super::runner::{Engine, FollowUp, FollowUpSink, RunRequest};
use super::{now_ms, ComplianceSettings, Trigger};

/// The daily run's hour, server local time.
pub const DAILY_HOUR: u32 = 3;
/// Up to this much random delay after [`DAILY_HOUR`].
pub const JITTER_MAX_SECS: u32 = 30 * 60;
/// The startup run waits this long after the scheduler starts.
pub const STARTUP_DELAY: Duration = Duration::from_secs(5 * 60);
/// A startup run happens when the last full run is older than this.
pub const FULL_RUN_MAX_AGE_MS: i64 = 24 * 3600 * 1000;

/// The next daily run after `now`: today's 03:00 + jitter if still ahead,
/// else tomorrow's. A local time skipped by a clock change moves an hour on.
pub fn next_daily<Tz: TimeZone>(now: &DateTime<Tz>, jitter_secs: u32) -> DateTime<Tz> {
    let tz = now.timezone();
    let today = now.date_naive();
    for days in 0..=2u64 {
        let Some(date) = today.checked_add_days(chrono::Days::new(days)) else { continue };
        let Some(base) = date.and_hms_opt(DAILY_HOUR, 0, 0) else { continue };
        let naive = base + chrono::Duration::seconds(i64::from(jitter_secs.min(JITTER_MAX_SECS)));
        let t = tz
            .from_local_datetime(&naive)
            .earliest()
            .or_else(|| tz.from_local_datetime(&(naive + chrono::Duration::hours(1))).earliest());
        if let Some(t) = t {
            if t > *now {
                return t;
            }
        }
    }
    now.clone() + chrono::Duration::hours(24)
}

/// Whether the startup run is due: the last full run finished more than
/// 24 h ago, or never.
pub fn startup_run_due(last_full_finished_ms: Option<i64>, now_ms: i64) -> bool {
    match last_full_finished_ms {
        None => true,
        Some(t) => now_ms - t > FULL_RUN_MAX_AGE_MS,
    }
}

/// 0..=30 min of jitter.
pub fn random_jitter_secs() -> u32 {
    let mut b = [0u8; 4];
    if getrandom::getrandom(&mut b).is_err() {
        return 0;
    }
    u32::from_le_bytes(b) % (JITTER_MAX_SECS + 1)
}

/// Starts and stops the scheduling task as `compliance.enabled` changes.
pub struct Scheduler {
    engine: Arc<Engine>,
    handle: tokio::runtime::Handle,
    startup_delay: Duration,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    follow_ups: Arc<FollowUps>,
}

impl Scheduler {
    /// Nothing starts until [`Scheduler::apply`] sees compliance on. The
    /// engine's follow-ups go to this scheduler's queue from now on.
    pub fn new(engine: Arc<Engine>, handle: tokio::runtime::Handle) -> Self {
        let follow_ups = Arc::new(FollowUps::new(Arc::downgrade(&engine), handle.clone()));
        let queue = Arc::downgrade(&follow_ups);
        let sink: FollowUpSink = Arc::new(move |f: FollowUp| {
            if let Some(q) = queue.upgrade() {
                q.queue(f);
            }
        });
        engine.set_follow_up_sink(Some(sink));
        Self { engine, handle, startup_delay: STARTUP_DELAY, task: Mutex::new(None), follow_ups }
    }

    /// Tests: a shorter startup delay.
    pub fn with_startup_delay(mut self, d: Duration) -> Self {
        self.startup_delay = d;
        self
    }

    /// Start the task when `settings.enabled`, stop it when not. Idempotent.
    /// Stopping keeps every stored item (the prune doesn't run while off).
    pub fn apply(&self, settings: &ComplianceSettings) {
        let Ok(mut task) = self.task.lock() else { return };
        let alive = task.as_ref().is_some_and(|t| !t.is_finished());
        match (settings.enabled, alive) {
            (true, false) => {
                let engine = Arc::clone(&self.engine);
                let delay = self.startup_delay;
                *task = Some(self.handle.spawn(scheduler_loop(engine, delay)));
            }
            (false, _) => {
                if let Some(t) = task.take() {
                    t.abort();
                }
                self.follow_ups.cancel_all();
            }
            (true, true) => {}
        }
    }

    /// Whether the scheduling task is running.
    pub fn is_running(&self) -> bool {
        self.task.lock().map(|t| t.as_ref().is_some_and(|t| !t.is_finished())).unwrap_or(false)
    }

    /// Follow-up runs waiting (S-1).
    pub fn pending_follow_ups(&self) -> usize {
        self.follow_ups.pending()
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        if let Ok(mut t) = self.task.lock() {
            if let Some(t) = t.take() {
                t.abort();
            }
        }
        self.follow_ups.cancel_all();
    }
}

async fn run_blocking(engine: &Arc<Engine>, trigger: Trigger) {
    let e = Arc::clone(engine);
    match tokio::task::spawn_blocking(move || e.run_now(RunRequest::scheduled(trigger))).await {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => crate::log_debug!("[compliance] {trigger} run not done: {err}"),
        Err(_) => crate::log_debug!("[compliance] {trigger} run task ended early"),
    }
}

async fn scheduler_loop(engine: Arc<Engine>, startup_delay: Duration) {
    tokio::time::sleep(startup_delay).await;
    if engine.enabled() {
        let last = engine.last_full_run_finished().ok().flatten();
        if startup_run_due(last, now_ms()) {
            run_blocking(&engine, Trigger::Startup).await;
        }
    }
    loop {
        let now = chrono::Local::now();
        let next = next_daily(&now, random_jitter_secs());
        let wait = (next - now).to_std().unwrap_or(Duration::from_secs(60));
        tokio::time::sleep(wait).await;
        if !engine.enabled() {
            return;
        }
        run_blocking(&engine, Trigger::Schedule).await;
        let e = Arc::clone(&engine);
        if let Ok(Err(err)) = tokio::task::spawn_blocking(move || e.prune_now()).await {
            crate::log_debug!("[compliance] prune not done: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, TimeZone};

    #[test]
    fn daily_run_is_at_three_local_plus_jitter() {
        let tz = FixedOffset::west_opt(5 * 3600).expect("tz");
        let before = tz.with_ymd_and_hms(2026, 11, 25, 1, 0, 0).single().expect("t");
        assert_eq!(next_daily(&before, 0), tz.with_ymd_and_hms(2026, 11, 25, 3, 0, 0).single().expect("t"));
        assert_eq!(next_daily(&before, 600), tz.with_ymd_and_hms(2026, 11, 25, 3, 10, 0).single().expect("t"));
        let after = tz.with_ymd_and_hms(2026, 11, 25, 3, 40, 0).single().expect("t");
        assert_eq!(next_daily(&after, 0), tz.with_ymd_and_hms(2026, 11, 26, 3, 0, 0).single().expect("t"));
        // Jitter is capped at 30 min.
        assert_eq!(next_daily(&before, 99_999), tz.with_ymd_and_hms(2026, 11, 25, 3, 30, 0).single().expect("t"));
        for _ in 0..50 {
            assert!(random_jitter_secs() <= JITTER_MAX_SECS);
        }
    }

    #[test]
    fn startup_run_only_when_the_last_full_run_is_old() {
        let now = 1_800_000_000_000;
        assert!(startup_run_due(None, now));
        assert!(startup_run_due(Some(now - FULL_RUN_MAX_AGE_MS - 1), now));
        assert!(!startup_run_due(Some(now - FULL_RUN_MAX_AGE_MS + 60_000), now));
    }
}
