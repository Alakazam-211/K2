//! Per-message delivery tries for the durable outbox (0.47.1).
//!
//! Delivery to a peer is in order, so the message at the head of a peer's
//! queue holds every later one. A head that the peer keeps answering with
//! a failure would hold them forever (field report 12-06: one message to an
//! agent whose name differed from another only by case, 63 behind it).
//! The drain ([`k2-daemon::federation_drain`]) keeps a small record beside
//! each queued envelope:
//!
//! - `tries`: every dial that did not deliver it (the peer down too), and
//!   the last error, for `k2 fed outbox`;
//! - `refusals`: only the peer's own answers that this one message was not
//!   delivered (it reached the peer, and the peer said no for a reason that
//!   may pass), and when the first came. These decide when the head gives
//!   way (the drain's rule); a peer that is down or busy never counts.
//!
//! The record is `<msg-uuid>.tries` next to `<msg-uuid>.json` (the queue's
//! listers read only `*.json`), written atomically, and removed with the
//! message ([`super::outbox::remove`], [`super::outbox::dead_letter`]). It
//! survives a restart, like the message.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::fs_atomic::atomic_write;

/// The longest last error kept (characters).
pub const LAST_ERROR_CAP: usize = 300;

/// One queued message's tries so far.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tries {
    /// Dials that did not deliver it, for any reason.
    pub tries: u32,
    /// The peer's own "not delivered" answers about this message.
    #[serde(default)]
    pub refusals: u32,
    /// When the first of those answers came.
    #[serde(default)]
    pub first_refused_at: Option<DateTime<Utc>>,
    /// When the last try ended.
    pub last_try_at: DateTime<Utc>,
    /// The last try's error, one line, capped.
    pub last_error: String,
}

/// The record's path for a queued envelope's path.
pub fn path_for(queued: &Path) -> PathBuf {
    queued.with_extension("tries")
}

/// The record for a queued envelope, if any try failed yet.
pub fn read(queued: &Path) -> Option<Tries> {
    let bytes = std::fs::read(path_for(queued)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// One line, at most [`LAST_ERROR_CAP`] characters.
fn one_line(error: &str) -> String {
    let flat: String = error
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.trim();
    if flat.chars().count() <= LAST_ERROR_CAP {
        return flat.to_string();
    }
    let mut cut: String = flat.chars().take(LAST_ERROR_CAP).collect();
    cut.push_str("...");
    cut
}

/// Add one failed try at `now`: `refused` when the peer itself answered
/// that this message was not delivered. Returns the record as written (a
/// write that fails is logged; the returned record still counts the try,
/// so one pass decides on it).
pub fn record_at(queued: &Path, error: &str, refused: bool, now: DateTime<Utc>) -> Tries {
    let mut t = read(queued).unwrap_or(Tries {
        tries: 0,
        refusals: 0,
        first_refused_at: None,
        last_try_at: now,
        last_error: String::new(),
    });
    t.tries = t.tries.saturating_add(1);
    if refused {
        t.refusals = t.refusals.saturating_add(1);
        t.first_refused_at.get_or_insert(now);
    }
    t.last_try_at = now;
    t.last_error = one_line(error);
    match serde_json::to_vec(&t) {
        Ok(bytes) => {
            if let Err(e) = atomic_write(&path_for(queued), &bytes) {
                log_debug!("[federation/outbox] WARN: write tries for {}: {e}", queued.display());
            }
        }
        Err(e) => log_debug!("[federation/outbox] WARN: serialize tries: {e}"),
    }
    t
}

/// [`record_at`] now.
pub fn record(queued: &Path, error: &str, refused: bool) -> Tries {
    record_at(queued, error, refused, Utc::now())
}

/// Remove a queued envelope's record (the message left the queue).
pub fn clear(queued: &Path) {
    let _ = std::fs::remove_file(path_for(queued));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::test_support::with_temp_home;

    #[test]
    fn tries_count_every_failure_and_refusals_only_the_peer_s_answers() {
        with_temp_home(|| {
        let q = super::super::outbox::outbox_dir().join("fp").join("m1.json");
        assert_eq!(read(&q), None, "no record before a try");
        let t0 = Utc::now();
        let t = record_at(&q, "POST: connection refused", false, t0);
        assert_eq!((t.tries, t.refusals, t.first_refused_at), (1, 0, None));
        let t1 = t0 + chrono::Duration::seconds(30);
        let t = record_at(&q, "2xx but undelivered: spawn_failed", true, t1);
        assert_eq!((t.tries, t.refusals, t.first_refused_at), (2, 1, Some(t1)));
        let t2 = t1 + chrono::Duration::seconds(60);
        let t = record_at(&q, "2xx but undelivered: pty_stalled", true, t2);
        assert_eq!((t.tries, t.refusals, t.first_refused_at), (3, 2, Some(t1)), "the first refusal's time stays");
        assert_eq!(t.last_error, "2xx but undelivered: pty_stalled");
        assert_eq!(read(&q), Some(t), "the record is on disk");
        assert!(path_for(&q).ends_with("m1.tries"), "beside the envelope, not a .json");
        clear(&q);
        assert_eq!(read(&q), None, "cleared with the message");
        });
    }

    #[test]
    fn the_last_error_is_one_capped_line() {
        with_temp_home(|| {
        let q = super::super::outbox::outbox_dir().join("fp").join("m2.json");
        let t = record(&q, &format!("line one\nline two\u{1b}[2J{}", "x".repeat(400)), false);
        assert!(!t.last_error.contains('\n') && !t.last_error.contains('\u{1b}'), "{:?}", t.last_error);
        assert!(t.last_error.starts_with("line one line two"), "{:?}", t.last_error);
        assert!(t.last_error.ends_with("..."), "capped");
        assert_eq!(t.last_error.chars().count(), LAST_ERROR_CAP + 3);
        });
    }
}
