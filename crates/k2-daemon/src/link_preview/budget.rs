//! A per-sender byte budget for stored preview pictures: at most
//! [`DAILY_BYTES`] in any 24 hours per sender (person or agent). Past it,
//! a post still goes, with its preview's text and no picture
//! (`linkPreviewImageDropped: {"code": "budget"}`). In memory: a restart
//! starts every sender's window again, which only ever allows less than
//! the disk could hold anyway (each picture is at most 64 KiB).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// 8 MiB a day: about 130 full-size pictures.
pub const DAILY_BYTES: usize = 8 * 1024 * 1024;
const WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
pub struct Budget {
    spent: parking_lot::Mutex<HashMap<String, VecDeque<(Instant, usize)>>>,
}

impl Budget {
    /// Count `bytes` against `sender` if they fit; `false` (nothing
    /// counted) when they don't.
    pub fn charge(&self, sender: &str, bytes: usize) -> bool {
        self.charge_at(sender, bytes, Instant::now(), DAILY_BYTES)
    }

    pub fn charge_at(&self, sender: &str, bytes: usize, now: Instant, cap: usize) -> bool {
        let mut m = self.spent.lock();
        if m.len() > 4096 {
            m.retain(|_, q| q.back().is_some_and(|(t, _)| now.saturating_duration_since(*t) < WINDOW));
        }
        let q = m.entry(sender.to_string()).or_default();
        while q.front().is_some_and(|(t, _)| now.saturating_duration_since(*t) >= WINDOW) {
            q.pop_front();
        }
        let used: usize = q.iter().map(|(_, b)| *b).sum();
        if used.saturating_add(bytes) > cap {
            return false;
        }
        q.push_back((now, bytes));
        true
    }
}

pub fn global() -> &'static Budget {
    static B: std::sync::OnceLock<Budget> = std::sync::OnceLock::new();
    B.get_or_init(Budget::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sender_gets_its_own_daily_window() {
        let b = Budget::default();
        let t0 = Instant::now();
        assert!(b.charge_at("agent:p1", 60_000, t0, 100_000));
        assert!(!b.charge_at("agent:p1", 60_000, t0, 100_000), "over the cap");
        assert!(b.charge_at("agent:p2", 60_000, t0, 100_000), "another sender has its own");
        assert!(b.charge_at("agent:p1", 40_000, t0, 100_000), "what fits still fits");
        assert!(b.charge_at("agent:p1", 60_000, t0 + WINDOW, 100_000), "the window moves on");
    }
}
