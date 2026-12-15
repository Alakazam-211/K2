//! Rate hooks for a host (spec §6.3): how often it may answer, and how it
//! holds back and coalesces notices. No clock and no I/O: the caller passes
//! the time, in milliseconds from any monotonic clock.

use crate::host::HostSession;
use crate::message::{Loss, Message};

/// At most `N` events in any window of `window_ms` milliseconds, counted
/// exactly (a sliding window over the last `N` allowed times, not a token
/// bucket, so no burst of `2N` straddles a window boundary).
///
/// Times must not go back: a time before the last allowed event's (a clock
/// that went back) is refused until the clock catches up, so the window
/// always holds the last `N` events in order. Pass a monotonic clock.
#[derive(Clone, Debug)]
pub struct RateLimit<const N: usize> {
    window_ms: u64,
    /// The times of the last `N` allowed events, in order; the oldest at
    /// `next` once full.
    times: [u64; N],
    count: usize,
    next: usize,
    /// The time of the last allowed event.
    last: u64,
}

impl<const N: usize> RateLimit<N> {
    /// At most `N` events in any `window_ms` milliseconds.
    pub const fn new(window_ms: u64) -> Self {
        RateLimit {
            window_ms,
            times: [0; N],
            count: 0,
            next: 0,
            last: 0,
        }
    }

    /// The earliest time an event is allowed, given the events allowed so
    /// far: never before the last allowed event, and once the window is
    /// full, not before the oldest of them is `window_ms` old. `u64::MAX`
    /// when that is past the end of the clock (or `N` is 0).
    pub fn ready_at(&self) -> u64 {
        if N == 0 {
            return u64::MAX;
        }
        if self.count < N {
            return self.last;
        }
        match self.times.get(self.next) {
            Some(oldest) => oldest.saturating_add(self.window_ms).max(self.last),
            None => u64::MAX,
        }
    }

    /// True when an event at `now_ms` is allowed.
    pub fn check(&self, now_ms: u64) -> bool {
        if N == 0 || (self.count > 0 && now_ms < self.last) {
            return false;
        }
        if self.count < N {
            return true;
        }
        // Elapsed time, never a sum that could saturate at the end of the
        // clock and let everything through.
        self.times
            .get(self.next)
            .and_then(|&oldest| now_ms.checked_sub(oldest))
            .is_some_and(|elapsed| elapsed >= self.window_ms)
    }

    /// Records an event at `now_ms` and returns true, or returns false (and
    /// records nothing) when it is not allowed.
    pub fn try_acquire(&mut self, now_ms: u64) -> bool {
        if !self.check(now_ms) {
            return false;
        }
        // `check` is false for N = 0, so the slot exists.
        if let Some(slot) = self.times.get_mut(self.next) {
            *slot = now_ms;
        }
        self.next = if self.next + 1 >= N { 0 } else { self.next + 1 };
        self.count = (self.count + 1).min(N);
        self.last = now_ms;
        true
    }
}

/// Replies (`capabilities`, `subscribed`) per second, at most.
pub const REPLIES_PER_SECOND: usize = 4;
/// The least time between two `presence` frames, in milliseconds.
pub const PRESENCE_INTERVAL_MS: u64 = 150;
/// The least time between two `repaint` frames, in milliseconds (at most one
/// a second).
pub const REPAINT_INTERVAL_MS: u64 = 1000;

impl RateLimit<REPLIES_PER_SECOND> {
    /// The host's reply limit: at most 4 replies in any second.
    pub const fn replies() -> Self {
        RateLimit::new(1000)
    }
}

impl RateLimit<1> {
    /// `presence` frames at least 150 ms apart.
    pub const fn presence() -> Self {
        RateLimit::new(PRESENCE_INTERVAL_MS)
    }

    /// `repaint` frames at least a second apart.
    pub const fn repaint() -> Self {
        RateLimit::new(REPAINT_INTERVAL_MS)
    }
}

/// A host's pending notices for one terminal, coalesced so they can never
/// pile up ahead of the user's keystrokes: at most one `attached` (the
/// newest `gen`), one `presence` (the newest `pseq`) and one `repaint` (the
/// newest `rseq`) wait at a time, so the queue never holds more than
/// 3 × [`MAX_ENCODED_LEN`](crate::MAX_ENCODED_LEN) bytes. `presence` leaves
/// at most once per 150 ms and `repaint` once a second; `attached` is not
/// held back.
///
/// ```
/// use osc_5377::{Message, NoticeQueue};
///
/// let mut queue = NoticeQueue::new();
/// queue.push(Message::Presence { viewers: 1, active: true, pseq: 1, reason: None });
/// assert!(queue.pop(0).is_some());
/// // Two changes inside 150 ms: only the newer is sent, once the time has passed.
/// queue.push(Message::Presence { viewers: 2, active: true, pseq: 2, reason: None });
/// queue.push(Message::Presence { viewers: 0, active: false, pseq: 3, reason: None });
/// assert_eq!(queue.pop(100), None);
/// assert_eq!(queue.next_ready(100), Some(150));
/// assert!(matches!(queue.pop(150), Some(Message::Presence { pseq: 3, .. })));
/// ```
#[derive(Clone, Debug)]
pub struct NoticeQueue {
    attached: Option<Message>,
    presence: Option<Message>,
    repaint: Option<Message>,
    presence_limit: RateLimit<1>,
    repaint_limit: RateLimit<1>,
}

impl Default for NoticeQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl NoticeQueue {
    /// An empty queue.
    pub const fn new() -> Self {
        NoticeQueue {
            attached: None,
            presence: None,
            repaint: None,
            presence_limit: RateLimit::presence(),
            repaint_limit: RateLimit::repaint(),
        }
    }

    /// Queues a notice, replacing an older one of the same verb (an
    /// `attached` with `loss=gap` passes its gap on to the one replacing
    /// it). Returns
    /// false, and queues nothing, for a message that is not a notice
    /// (`attached`, `presence`, `repaint`), is older than the one waiting,
    /// or is not valid ([`Message::validate`]).
    pub fn push(&mut self, msg: Message) -> bool {
        if msg.validate().is_err() {
            return false;
        }
        let mut msg = msg;
        let slot = match msg {
            Message::Attached { .. } => &mut self.attached,
            Message::Presence { .. } => &mut self.presence,
            Message::Repaint { .. } => &mut self.repaint,
            _ => return false,
        };
        if let Some(waiting) = *slot {
            if counter(&waiting) >= counter(&msg) {
                return false;
            }
            // A gap the program has not been told about yet stays: the
            // newer notice keeps the newest event, gen and size, and the gap.
            if let (
                Message::Attached {
                    loss: Loss::Gap, ..
                },
                Message::Attached { loss, .. },
            ) = (&waiting, &mut msg)
            {
                *loss = Loss::Gap;
            }
        }
        *slot = Some(msg);
        true
    }

    /// Like [`pop`](NoticeQueue::pop), but first drops every waiting notice
    /// `session` may not send now (consent ended, or the program no longer
    /// subscribes to it). A host writes notices through this, so a notice
    /// queued under an earlier subscription or reader never reaches the
    /// program.
    pub fn pop_permitted(&mut self, now_ms: u64, session: &HostSession) -> Option<Message> {
        for slot in [&mut self.attached, &mut self.presence, &mut self.repaint] {
            let permitted = slot
                .as_ref()
                .and_then(Message::feature)
                .is_some_and(|f| session.may_send(f));
            if !permitted {
                *slot = None;
            }
        }
        self.pop(now_ms)
    }

    /// The next notice to write at `now_ms`, if one may leave now:
    /// `attached` first, then `presence`, then `repaint`.
    pub fn pop(&mut self, now_ms: u64) -> Option<Message> {
        if let Some(msg) = self.attached.take() {
            return Some(msg);
        }
        if self.presence.is_some() && self.presence_limit.try_acquire(now_ms) {
            return self.presence.take();
        }
        if self.repaint.is_some() && self.repaint_limit.try_acquire(now_ms) {
            return self.repaint.take();
        }
        None
    }

    /// When [`pop`](NoticeQueue::pop) next has something: `now_ms` if a
    /// notice may leave already, a later time if every waiting notice is
    /// held back, or `None` when the queue is empty.
    pub fn next_ready(&self, now_ms: u64) -> Option<u64> {
        let mut at: Option<u64> = None;
        let mut consider = |t: u64| at = Some(at.map_or(t, |a| a.min(t)));
        if self.attached.is_some() {
            consider(now_ms);
        }
        if self.presence.is_some() {
            consider(self.presence_limit.ready_at().max(now_ms));
        }
        if self.repaint.is_some() {
            consider(self.repaint_limit.ready_at().max(now_ms));
        }
        at
    }

    /// Drops every waiting notice (for example when the reader's consent
    /// ends). The rate limits keep their history.
    pub fn clear(&mut self) {
        self.attached = None;
        self.presence = None;
        self.repaint = None;
    }

    /// The bytes the waiting notices would take on the wire.
    pub fn pending_bytes(&self) -> usize {
        [self.attached, self.presence, self.repaint]
            .iter()
            .flatten()
            .map(Message::encoded_len)
            .sum()
    }
}

/// The counter a notice is ordered by.
fn counter(msg: &Message) -> u64 {
    match msg {
        Message::Attached { gen, .. } => *gen,
        Message::Presence { pseq, .. } => *pseq,
        Message::Repaint { rseq, .. } => *rseq,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_replies_in_any_second() {
        let mut limit = RateLimit::replies();
        for t in [0, 10, 20, 30] {
            assert!(limit.try_acquire(t), "at {t}");
        }
        assert!(!limit.try_acquire(40));
        assert!(!limit.try_acquire(999));
        assert!(limit.try_acquire(1000));
        // The window slid by one event: the next frees at 1010.
        assert!(!limit.try_acquire(1001));
        assert!(limit.try_acquire(1010));
    }

    #[test]
    fn a_clock_that_goes_back_waits() {
        let mut limit = RateLimit::repaint();
        assert!(limit.try_acquire(5000));
        assert!(!limit.try_acquire(100));
        assert!(limit.try_acquire(6000));
    }

    fn attached(gen: u64, loss: crate::Loss, cols: u16) -> Message {
        Message::Attached {
            event: crate::AttachEvent::Upgrade,
            gen,
            loss,
            cols,
            rows: 24,
        }
    }

    #[test]
    fn a_pending_gap_survives_a_newer_clean_attached() {
        use crate::Loss;
        let mut queue = NoticeQueue::new();
        assert!(queue.push(attached(1, Loss::Gap, 80)));
        assert!(queue.push(attached(2, Loss::None, 100)));
        assert!(!queue.push(attached(1, Loss::Gap, 1)), "stale");
        assert_eq!(queue.pop(0), Some(attached(2, Loss::Gap, 100)));
        assert!(queue.push(attached(3, Loss::None, 100)));
        assert_eq!(queue.pop(0), Some(attached(3, Loss::None, 100)));
    }

    #[test]
    fn a_notice_the_parser_would_reject_is_refused() {
        let mut queue = NoticeQueue::new();
        let focused_nobody = Message::Presence {
            viewers: 0,
            active: true,
            pseq: 1,
            reason: None,
        };
        assert!(!queue.push(focused_nobody));
        assert!(!queue.push(Message::Repaint {
            rseq: 0,
            reason: None
        }));
        assert!(!queue.push(attached(0, crate::Loss::None, 80)));
        assert_eq!(queue.pop(0), None);
    }

    #[test]
    fn pop_permitted_drops_what_the_session_may_not_send() {
        use crate::Features;
        let presence = |pseq| Message::Presence {
            viewers: 1,
            active: true,
            pseq,
            reason: None,
        };
        let mut host = HostSession::new(Features::ALL);
        host.grant_consent();
        let subscribe = Message::Subscribe {
            features: Features::PRESENCE,
            nonce: None,
        };
        assert!(host.receive(&subscribe, 0).is_some());
        let mut queue = NoticeQueue::new();
        assert!(queue.push(presence(1)));
        assert!(queue.push(Message::Repaint {
            rseq: 1,
            reason: None
        }));
        // repaint is not subscribed: dropped, never written.
        assert_eq!(queue.pop_permitted(0, &host), Some(presence(1)));
        assert_eq!(queue.pop_permitted(2000, &host), None);
        assert_eq!(queue.next_ready(2000), None);
        // Queued, then unsubscribed before the write.
        assert!(queue.push(presence(2)));
        assert!(host
            .receive(&Message::Unsubscribe { nonce: None }, 1)
            .is_some());
        assert_eq!(queue.pop_permitted(2000, &host), None);
        // Queued, then consent ended.
        assert!(host.receive(&subscribe, 2).is_some());
        assert!(queue.push(presence(3)));
        host.revoke_consent();
        assert_eq!(queue.pop_permitted(2000, &host), None);
        assert_eq!(queue.pending_bytes(), 0);
    }

    #[test]
    fn zero_never_allows() {
        let mut limit = RateLimit::<0>::new(10);
        assert!(!limit.try_acquire(0));
        assert!(!limit.try_acquire(u64::MAX));
    }
}
