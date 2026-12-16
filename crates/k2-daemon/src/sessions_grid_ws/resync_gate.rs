//! Per-connection pacing for a viewer's screen refresh
//! (`Inbound::Resync` on the grid socket): coalescing, the byte bound and
//! the resize hold. A pure state machine; the socket loop in
//! `sessions_grid_ws` asks it when to look and whether to send.

/// `Inbound::Resync` pacing: at most one refresh per connection per
/// this interval. Requests inside it coalesce into the next one.
pub(super) const RESYNC_MIN_INTERVAL_MS: u64 = 250;
/// `Inbound::Resync` byte bound: refresh snapshots sent on one
/// connection total at most [`RESYNC_BYTE_BUDGET`] per window of this
/// length. Each refresh is measured BEFORE it is sent; one that would
/// cross the limit waits for the window to end (the client is told,
/// [`super::Outbound::ResyncDeferred`]).
pub(super) const RESYNC_BUDGET_WINDOW_MS: u64 = 10_000;
/// See [`RESYNC_BUDGET_WINDOW_MS`]. A full snapshot carries the
/// scrollback, so this is a handful of large refreshes, or many small
/// ones, per window. A single refresh larger than this is refused
/// ([`super::Outbound::ResyncRefused`]); the client reopens the socket.
pub(super) const RESYNC_BYTE_BUDGET: usize = 32 * 1024 * 1024;
/// A refresh met by a resize the emitter hasn't seen yet waits this
/// long for it to be seen (the child's SIGWINCH repaint wakes the
/// emitter, which then holds a settle window). A child that never
/// writes never wakes it; after this the cleared, reshaped grid IS the
/// screen, and the refresh sends it. An OPEN settle window is never
/// waited out by time: the emitter closes it within its own ceiling.
pub(super) const RESYNC_UNSEEN_RESIZE_WAIT_MAX_MS: u64 = 300;
/// How often a refresh held by a resize looks again.
pub(super) const RESYNC_SETTLE_RECHECK_MS: u64 = 15;
/// A refresh that will wait at least this long tells the client so
/// ([`super::Outbound::ResyncDeferred`]), once per request, so a healthy but
/// throttled socket isn't mistaken for a dead one.
pub(super) const RESYNC_DEFER_NOTICE_MIN_MS: u64 = 1_000;

/// When the WS loop should next look at a requested viewer refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResyncPoll {
    /// Nothing requested.
    Idle,
    /// Requested; not before this instant (pacing, byte budget, or a
    /// resize being settled).
    WaitUntil(std::time::Instant),
    /// Requested and due: check access, then capture (under the locks,
    /// where [`ResyncGate::settle_verdict`] has the last word).
    Due,
}

/// Whether a captured, encoded refresh may go out now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResyncBudget {
    /// Within the window's remaining bytes: send.
    Fits,
    /// Would cross the window's limit: not before the window ends.
    WaitUntil(std::time::Instant),
    /// Larger than a whole window allows: never sent in place.
    TooLarge,
}

/// Per-connection `Inbound::Resync` coalescing, pacing, byte bound and
/// resize hold. Pure state machine (unit-tested below); the WS loop
/// asks [`ResyncGate::poll`] when to look, [`ResyncGate::settle_verdict`]
/// under the locks whether the grid is a real picture, and
/// [`ResyncGate::budget`] whether the encoded refresh fits.
#[derive(Debug, Clone, Default)]
pub(super) struct ResyncGate {
    /// When the outstanding request was first made; `None` = nothing
    /// outstanding. Later requests fold into it.
    pending_since: Option<std::time::Instant>,
    /// When the last refresh went out.
    last_sent: Option<std::time::Instant>,
    /// Start of the current byte-budget window.
    window_start: Option<std::time::Instant>,
    /// Refresh bytes sent in the current window (never above
    /// [`RESYNC_BYTE_BUDGET`]: checked before sending).
    window_bytes: usize,
    /// The outstanding refresh didn't fit the window: not before this.
    blocked_until: Option<std::time::Instant>,
    /// A resize holds the outstanding refresh: look again at this.
    recheck_at: Option<std::time::Instant>,
    /// The unseen resize generation the outstanding refresh first met,
    /// and when.
    unseen: Option<(u64, std::time::Instant)>,
    /// The client was told this refresh waits.
    notice_sent: bool,
    /// Requests folded into the outstanding one (for the served log).
    pub(super) coalesced: u32,
}

impl ResyncGate {
    /// Record a request. Returns `false` when it folded into one
    /// already outstanding.
    pub(super) fn request(&mut self, now: std::time::Instant) -> bool {
        if self.pending_since.is_some() {
            self.coalesced = self.coalesced.saturating_add(1);
            return false;
        }
        self.pending_since = Some(now);
        true
    }

    pub(super) fn is_pending(&self) -> bool {
        self.pending_since.is_some()
    }

    pub(super) fn window_end(&self) -> Option<std::time::Instant> {
        self.window_start
            .map(|start| start + std::time::Duration::from_millis(RESYNC_BUDGET_WINDOW_MS))
    }

    /// When to look at the outstanding refresh.
    pub(super) fn poll(&self, now: std::time::Instant) -> ResyncPoll {
        let Some(since) = self.pending_since else {
            return ResyncPoll::Idle;
        };
        let mut due = since;
        if let Some(last) = self.last_sent {
            due = due.max(last + std::time::Duration::from_millis(RESYNC_MIN_INTERVAL_MS));
        }
        if let Some(end) = self.window_end() {
            if self.window_bytes >= RESYNC_BYTE_BUDGET && now < end {
                due = due.max(end);
            }
        }
        for t in [self.blocked_until, self.recheck_at].into_iter().flatten() {
            due = due.max(t);
        }
        if now < due {
            ResyncPoll::WaitUntil(due)
        } else {
            ResyncPoll::Due
        }
    }

    /// Under the (emit_state, term) locks: may the grid be captured
    /// now? `Settled` yes. `Open` no: look again shortly, however long
    /// the window lasts (successive resizes keep it open; nothing blank
    /// is ever sent). `Unseen` no, until the same unseen generation has
    /// held for [`RESYNC_UNSEEN_RESIZE_WAIT_MAX_MS`] (a silent child);
    /// a newer generation restarts that wait.
    pub(super) fn settle_verdict(
        &mut self,
        state: crate::grid_emitter::SettleState,
        now: std::time::Instant,
    ) -> bool {
        use crate::grid_emitter::SettleState;
        let recheck = now + std::time::Duration::from_millis(RESYNC_SETTLE_RECHECK_MS);
        match state {
            SettleState::Settled => {
                self.unseen = None;
                true
            }
            SettleState::Open => {
                self.unseen = None;
                self.recheck_at = Some(recheck);
                false
            }
            SettleState::Unseen { live_gen } => {
                let since = match self.unseen {
                    Some((gen, since)) if gen == live_gen => since,
                    _ => {
                        self.unseen = Some((live_gen, now));
                        now
                    }
                };
                let bound =
                    since + std::time::Duration::from_millis(RESYNC_UNSEEN_RESIZE_WAIT_MAX_MS);
                if now >= bound {
                    return true;
                }
                self.recheck_at = Some(recheck.min(bound));
                false
            }
        }
    }

    /// May an encoded refresh of `bytes` go out at `now`?
    pub(super) fn budget(&self, now: std::time::Instant, bytes: usize) -> ResyncBudget {
        if bytes > RESYNC_BYTE_BUDGET {
            return ResyncBudget::TooLarge;
        }
        let used = match self.window_end() {
            Some(end) if now < end => self.window_bytes,
            _ => 0,
        };
        if used.saturating_add(bytes) <= RESYNC_BYTE_BUDGET {
            return ResyncBudget::Fits;
        }
        match self.window_end() {
            Some(end) => ResyncBudget::WaitUntil(end),
            // Unreachable (used > 0 needs a window); fail safe.
            None => ResyncBudget::TooLarge,
        }
    }

    /// The outstanding refresh didn't fit: not before `t`.
    pub(super) fn block_until(&mut self, t: std::time::Instant) {
        self.blocked_until = Some(t);
    }

    /// `Some(ms)` once per request when the outstanding refresh will
    /// wait at least [`RESYNC_DEFER_NOTICE_MIN_MS`]: tell the client.
    pub(super) fn take_defer_notice(&mut self, now: std::time::Instant) -> Option<u64> {
        if self.notice_sent {
            return None;
        }
        let ResyncPoll::WaitUntil(t) = self.poll(now) else {
            return None;
        };
        let wait = t.saturating_duration_since(now);
        if wait < std::time::Duration::from_millis(RESYNC_DEFER_NOTICE_MIN_MS) {
            return None;
        }
        self.notice_sent = true;
        Some(wait.as_millis() as u64)
    }

    pub(super) fn clear_request(&mut self) {
        self.pending_since = None;
        self.blocked_until = None;
        self.recheck_at = None;
        self.unseen = None;
        self.notice_sent = false;
        self.coalesced = 0;
    }

    /// A refresh of `bytes` went out at `now` (it passed
    /// [`ResyncGate::budget`]).
    pub(super) fn note_sent(&mut self, now: std::time::Instant, bytes: usize) {
        self.clear_request();
        self.last_sent = Some(now);
        let window_open = self.window_end().is_some_and(|end| now < end);
        if !window_open {
            self.window_start = Some(now);
            self.window_bytes = 0;
        }
        self.window_bytes = self.window_bytes.saturating_add(bytes);
    }

    /// Another full snapshot just went to this connection (a shared full
    /// frame, Lagged, ack catch-up or settle-fence coalesce): it answers
    /// an outstanding request, so nothing more is sent for it.
    pub(super) fn answered_by_snapshot(&mut self) {
        self.clear_request();
    }

    /// The outstanding refresh was refused (too large): drop it.
    pub(super) fn refused(&mut self) {
        self.clear_request();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid_emitter::SettleState;

    fn ms(n: u64) -> std::time::Duration {
        std::time::Duration::from_millis(n)
    }

    #[test]
    fn resync_gate_is_idle_until_asked_and_due_at_once() {
        let t0 = std::time::Instant::now();
        let mut gate = ResyncGate::default();
        assert_eq!(gate.poll(t0), ResyncPoll::Idle);
        assert!(gate.request(t0), "first request starts an outstanding refresh");
        assert_eq!(gate.poll(t0), ResyncPoll::Due);
        assert!(gate.settle_verdict(SettleState::Settled, t0));
        assert_eq!(gate.budget(t0, 10_000), ResyncBudget::Fits);
        gate.note_sent(t0, 10_000);
        assert_eq!(gate.poll(t0), ResyncPoll::Idle, "served: nothing outstanding");
    }

    #[test]
    fn resync_gate_coalesces_a_flood_into_one_paced_refresh() {
        let t0 = std::time::Instant::now();
        let mut gate = ResyncGate::default();
        assert!(gate.request(t0));
        gate.note_sent(t0, 10_000);
        assert!(gate.request(t0 + ms(1)));
        for i in 2..100 {
            assert!(!gate.request(t0 + ms(i)), "request {i} must fold into the outstanding one");
        }
        assert_eq!(gate.coalesced, 98);
        assert_eq!(
            gate.poll(t0 + ms(100)),
            ResyncPoll::WaitUntil(t0 + ms(RESYNC_MIN_INTERVAL_MS))
        );
        assert_eq!(
            gate.take_defer_notice(t0 + ms(100)),
            None,
            "a pacing wait is short: no notice"
        );
        assert_eq!(gate.poll(t0 + ms(RESYNC_MIN_INTERVAL_MS)), ResyncPoll::Due);
        gate.note_sent(t0 + ms(RESYNC_MIN_INTERVAL_MS), 10_000);
        assert_eq!(
            gate.poll(t0 + ms(RESYNC_MIN_INTERVAL_MS + 1)),
            ResyncPoll::Idle,
            "the whole flood cost two refreshes"
        );
    }

    #[test]
    fn resync_gate_never_lets_a_refresh_cross_the_byte_limit() {
        let t0 = std::time::Instant::now();
        let mib = 1024 * 1024;
        let mut gate = ResyncGate::default();
        // 31 MiB used in this window.
        assert!(gate.request(t0));
        assert_eq!(gate.budget(t0, 31 * mib), ResyncBudget::Fits);
        gate.note_sent(t0, 31 * mib);
        // A 4 MiB refresh would take it to 35 MiB: it waits for the
        // window to end, and the client is told once.
        let t1 = t0 + ms(1_000);
        assert!(gate.request(t1));
        assert_eq!(gate.poll(t1), ResyncPoll::Due);
        let window_end = t0 + ms(RESYNC_BUDGET_WINDOW_MS);
        assert_eq!(gate.budget(t1, 4 * mib), ResyncBudget::WaitUntil(window_end));
        gate.block_until(window_end);
        assert_eq!(gate.poll(t1), ResyncPoll::WaitUntil(window_end));
        assert_eq!(
            gate.take_defer_notice(t1),
            Some((window_end - t1).as_millis() as u64),
            "a healthy throttled socket is told how long"
        );
        assert_eq!(gate.take_defer_notice(t1 + ms(10)), None, "once per request");
        // Exactly up to the limit still fits.
        assert_eq!(gate.budget(t1, mib), ResyncBudget::Fits);
        // At the window's end it fits again, and a new window starts.
        assert_eq!(gate.poll(window_end), ResyncPoll::Due);
        assert_eq!(gate.budget(window_end, 4 * mib), ResyncBudget::Fits);
        gate.note_sent(window_end, 4 * mib);
        assert!(gate.request(window_end + ms(RESYNC_MIN_INTERVAL_MS)));
        assert_eq!(
            gate.budget(window_end + ms(RESYNC_MIN_INTERVAL_MS), 28 * mib),
            ResyncBudget::Fits,
            "4 + 28 MiB is exactly the limit"
        );
        assert_eq!(
            gate.budget(window_end + ms(RESYNC_MIN_INTERVAL_MS), 28 * mib + 1),
            ResyncBudget::WaitUntil(window_end + ms(RESYNC_BUDGET_WINDOW_MS))
        );
    }

    #[test]
    fn resync_gate_refuses_a_refresh_larger_than_a_whole_window() {
        let t0 = std::time::Instant::now();
        let mut gate = ResyncGate::default();
        assert!(gate.request(t0));
        assert_eq!(gate.budget(t0, RESYNC_BYTE_BUDGET + 1), ResyncBudget::TooLarge);
        gate.refused();
        assert_eq!(gate.poll(t0), ResyncPoll::Idle, "refused: nothing outstanding");
        // Nothing was charged: an ordinary refresh fits at once.
        assert!(gate.request(t0 + ms(1)));
        assert_eq!(gate.poll(t0 + ms(1)), ResyncPoll::Due);
        assert_eq!(gate.budget(t0 + ms(1), RESYNC_BYTE_BUDGET), ResyncBudget::Fits);
    }

    #[test]
    fn resync_gate_tells_a_request_that_arrives_with_the_budget_spent() {
        let t0 = std::time::Instant::now();
        let mut gate = ResyncGate::default();
        assert!(gate.request(t0));
        gate.note_sent(t0, RESYNC_BYTE_BUDGET);
        let t1 = t0 + ms(500);
        assert!(gate.request(t1));
        let end = t0 + ms(RESYNC_BUDGET_WINDOW_MS);
        assert_eq!(gate.poll(t1), ResyncPoll::WaitUntil(end));
        assert_eq!(gate.take_defer_notice(t1), Some((end - t1).as_millis() as u64));
    }

    #[test]
    fn resync_gate_never_serves_while_a_settle_window_is_open() {
        let t0 = std::time::Instant::now();
        let mut gate = ResyncGate::default();
        assert!(gate.request(t0));
        // A window that stays open (a late first wake, successive
        // resizes) holds the refresh however long it lasts.
        for step in 0..200 {
            let now = t0 + ms(step * RESYNC_SETTLE_RECHECK_MS);
            assert_eq!(gate.poll(now), ResyncPoll::Due, "step {step}");
            assert!(!gate.settle_verdict(SettleState::Open, now), "served while open at step {step}");
            assert_eq!(gate.poll(now), ResyncPoll::WaitUntil(now + ms(RESYNC_SETTLE_RECHECK_MS)));
        }
        let later = t0 + ms(200 * RESYNC_SETTLE_RECHECK_MS);
        assert!(gate.settle_verdict(SettleState::Settled, later), "settled: serve");
    }

    #[test]
    fn resync_gate_bounds_an_unseen_resize_per_generation() {
        let t0 = std::time::Instant::now();
        let mut gate = ResyncGate::default();
        assert!(gate.request(t0));
        assert!(!gate.settle_verdict(SettleState::Unseen { live_gen: 1 }, t0));
        assert_eq!(gate.poll(t0), ResyncPoll::WaitUntil(t0 + ms(RESYNC_SETTLE_RECHECK_MS)));
        // A newer resize restarts the wait.
        let t1 = t0 + ms(200);
        assert!(!gate.settle_verdict(SettleState::Unseen { live_gen: 2 }, t1));
        let bound = t1 + ms(RESYNC_UNSEEN_RESIZE_WAIT_MAX_MS);
        assert!(!gate.settle_verdict(SettleState::Unseen { live_gen: 2 }, bound - ms(5)));
        assert_eq!(gate.poll(bound - ms(5)), ResyncPoll::WaitUntil(bound), "recheck never passes the bound");
        // The same unseen generation past its bound: a silent child; the
        // reshaped grid is the screen.
        assert!(gate.settle_verdict(SettleState::Unseen { live_gen: 2 }, bound));
        // Seen and opened, then settled: no bound applies to the window.
        let mut gate = ResyncGate::default();
        assert!(gate.request(t0));
        assert!(!gate.settle_verdict(SettleState::Unseen { live_gen: 5 }, t0));
        assert!(!gate.settle_verdict(SettleState::Open, t0 + ms(RESYNC_UNSEEN_RESIZE_WAIT_MAX_MS * 3)));
        assert!(gate.settle_verdict(SettleState::Settled, t0 + ms(RESYNC_UNSEEN_RESIZE_WAIT_MAX_MS * 4)));
    }

    #[test]
    fn resync_gate_request_is_answered_by_another_full_snapshot() {
        let t0 = std::time::Instant::now();
        let mut gate = ResyncGate::default();
        assert!(gate.request(t0));
        assert!(!gate.request(t0));
        assert!(!gate.settle_verdict(SettleState::Open, t0));
        gate.answered_by_snapshot();
        assert_eq!(gate.poll(t0), ResyncPoll::Idle);
        assert_eq!(gate.coalesced, 0, "the answered request's count goes with it");
        // Doesn't count as a refresh, and leaves no settle hold behind.
        assert!(gate.request(t0 + ms(1)));
        assert_eq!(gate.poll(t0 + ms(1)), ResyncPoll::Due);
    }
}
