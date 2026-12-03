//! K5's "Finish the switch in K2" wait (the first screen's "Switch from K2",
//! K2 Design's waiting screen): what K5 watches so the person is never left
//! with quitting as the only way out. K2 0.46.20 is final and sends K5 no
//! message, so K5 reads what K2 already leaves, read-only:
//!
//! - **K2's handover socket** (`~/.k2/run/k5-handover.sock`): there only
//!   while K2 is armed (the person confirmed with Touch ID or the password;
//!   15 minutes). Armed: K5 starts its takeover (`k5_takeover_start`).
//! - **K2's serve record** (`~/.k2/app-state/k5-handover-served.json`),
//!   only what changed after the wait began (its time, or `armedAt` /
//!   `servedAt`): `localAuth` "not confirmed: …" is a cancel at the
//!   confirm; an ack `refused` or `rolled-back` is a failed switch (6d);
//!   `armedAt` with the socket gone is a confirm that ran out.
//! - **K2.app running**: a person who quit K2 without switching.
//! - **A time limit**: K2 showing no sheet at all (no "K5 is ready" signal
//!   yet), or a Download K5 cancelled in K2 (which writes nothing).
//!
//! Nothing here decides anything about keys or homes: it picks the screen.

use super::records::{ServeRecord, ACK_REFUSED, ACK_ROLLED_BACK};

/// How long K5 waits with nothing happening in K2.
pub const WAIT_LIMIT_SECS: u64 = 10 * 60;
/// How long K2 may take to open before "K2 isn't running" counts.
pub const OPEN_GRACE_SECS: u64 = 15;

/// What K5 read (all read-only, from K2's home in the user record's home).
#[derive(Debug, Clone)]
pub struct Facts {
    /// K2's serve record: `Ok(None)` none, `Err` unreadable.
    pub record: Result<Option<ServeRecord>, String>,
    /// The record file's modification time (unix seconds).
    pub record_mtime: Option<u64>,
    /// K2's handover socket is there (K2 is armed).
    pub armed_socket: bool,
    /// K2.app's main program runs for this user.
    pub k2_running: bool,
    pub now: u64,
}

/// The screen to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitState {
    /// Keep waiting (the spinner).
    Waiting,
    /// K2 is armed: start the takeover now.
    Armed,
    /// The person cancelled at K2's confirm: back to the choice screen.
    Cancelled { why: String },
    /// K2 refused or rolled back the handover: 6d, with K2's reason.
    Failed { reason: String },
    /// K2 was confirmed but the 15 minutes ran out before K5 took it.
    Expired,
    /// K2 isn't running any more: back to the choice screen.
    K2Closed,
    /// Nothing happened in K2 within the limit: back to the choice screen.
    TimedOut,
}

/// The rule over `f` for a wait that began at `since` (unix seconds).
pub fn observe(f: &Facts, since: u64) -> WaitState {
    if f.armed_socket {
        return WaitState::Armed;
    }
    let fresh = f.record_mtime.is_some_and(|t| t >= since);
    if let Ok(Some(r)) = &f.record {
        if let Some(ack) = r.ack.as_deref() {
            if (ack == ACK_REFUSED || ack == ACK_ROLLED_BACK) && (r.served_at.is_some_and(|t| t >= since) || fresh) {
                return WaitState::Failed { reason: r.ack_reason.clone().unwrap_or_else(|| ack.to_string()) };
            }
        }
        if fresh {
            if let Some(why) = r.local_auth.as_deref().and_then(|a| a.strip_prefix("not confirmed")) {
                return WaitState::Cancelled { why: why.trim_start_matches(':').trim().to_string() };
            }
        }
        if r.armed_at.is_some_and(|t| t >= since) {
            return WaitState::Expired;
        }
    }
    let waited = f.now.saturating_sub(since);
    if !f.k2_running && waited > OPEN_GRACE_SECS {
        return WaitState::K2Closed;
    }
    if waited > WAIT_LIMIT_SECS {
        return WaitState::TimedOut;
    }
    WaitState::Waiting
}

/// The facts for `real_home` now. `k2_running` comes from the caller (the
/// app knows how to find K2.app's processes).
pub fn facts_in(real_home: &std::path::Path, k2_running: bool, now: u64) -> Facts {
    let k2 = crate::paths::k2_home_in(real_home);
    let record_path = super::records::serve_record_path(&k2);
    let record_mtime = std::fs::metadata(&record_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    let sock = k2.join(super::RUN_DIR).join(super::SOCKET_NAME);
    Facts {
        record: super::records::read_serve_record(&k2),
        record_mtime,
        armed_socket: std::fs::symlink_metadata(sock).is_ok(),
        k2_running,
        now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINCE: u64 = 1_800_000_000;

    fn facts() -> Facts {
        Facts { record: Ok(None), record_mtime: None, armed_socket: false, k2_running: true, now: SINCE + 5 }
    }

    fn rec(f: impl FnOnce(&mut ServeRecord)) -> Result<Option<ServeRecord>, String> {
        let mut r = ServeRecord { v: 1, ..Default::default() };
        f(&mut r);
        Ok(Some(r))
    }

    #[test]
    fn armed_starts_the_takeover() {
        assert_eq!(observe(&Facts { armed_socket: true, ..facts() }, SINCE), WaitState::Armed);
    }

    #[test]
    fn a_cancel_at_k2s_confirm_goes_back_to_the_choice() {
        let f = Facts { record: rec(|r| r.local_auth = Some("not confirmed: user cancelled".into())), record_mtime: Some(SINCE + 3), ..facts() };
        assert_eq!(observe(&f, SINCE), WaitState::Cancelled { why: "user cancelled".into() });
        // An old cancel from before this wait means nothing.
        let old = Facts { record_mtime: Some(SINCE - 100), ..f };
        assert_eq!(observe(&old, SINCE), WaitState::Waiting);
    }

    #[test]
    fn a_refused_or_rolled_back_switch_is_6d() {
        for ack in [ACK_REFUSED, ACK_ROLLED_BACK] {
            let f = Facts {
                record: rec(|r| {
                    r.ack = Some(ack.into());
                    r.ack_reason = Some("peer-check:flags".into());
                    r.served_at = Some(SINCE + 2);
                }),
                record_mtime: Some(SINCE + 2),
                ..facts()
            };
            assert_eq!(observe(&f, SINCE), WaitState::Failed { reason: "peer-check:flags".into() });
        }
    }

    #[test]
    fn a_confirm_that_ran_out_k2_quit_or_nothing_happening() {
        let f = Facts { record: rec(|r| r.armed_at = Some(SINCE + 1)), record_mtime: Some(SINCE + 1), ..facts() };
        assert_eq!(observe(&f, SINCE), WaitState::Expired);
        assert_eq!(observe(&Facts { k2_running: false, now: SINCE + 5, ..facts() }, SINCE), WaitState::Waiting, "K2 still opening");
        assert_eq!(observe(&Facts { k2_running: false, now: SINCE + 60, ..facts() }, SINCE), WaitState::K2Closed);
        assert_eq!(observe(&Facts { now: SINCE + WAIT_LIMIT_SECS + 1, ..facts() }, SINCE), WaitState::TimedOut);
        assert_eq!(observe(&Facts { now: SINCE + 60, ..facts() }, SINCE), WaitState::Waiting);
    }

    #[test]
    fn the_facts_come_from_k2s_home_read_only() {
        let h = std::env::temp_dir().join(format!("k5-wait-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(h.join(".k2/run")).unwrap();
        let before: Vec<_> = walk(&h);
        let f = facts_in(&h, true, SINCE);
        assert!(!f.armed_socket && matches!(f.record, Ok(None)));
        std::fs::write(h.join(".k2/run/k5-handover.sock"), b"").unwrap();
        assert!(facts_in(&h, true, SINCE).armed_socket);
        std::fs::remove_file(h.join(".k2/run/k5-handover.sock")).unwrap();
        assert_eq!(walk(&h), before, "nothing written");
        std::fs::remove_dir_all(&h).unwrap();
    }

    fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut v = Vec::new();
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                v.extend(walk(&p));
            }
            v.push(p);
        }
        v.sort();
        v
    }
}
