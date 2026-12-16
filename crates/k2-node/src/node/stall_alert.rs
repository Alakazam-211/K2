//! The node's stall warning to its server (0.47.6, `stall-alert`).
//!
//! The node sees a job's CPU, the server only its log. A server that says
//! [`FEATURE_STALL_ALERT`] in its `Welcome` gets a [`StallWarning`] frame
//! when the run loop's own warning fires (no output **and** under 1% of one
//! CPU up to the warning point), and this node offers the feature to it;
//! the server then stops its own output-only warning for this node's jobs.
//! An older server never says the feature and never gets the frame (its
//! parser would end the session on an unknown frame): whether a session
//! takes it is kept with that session's sender ([`super::tenant::Hub`]),
//! so a warning decided during one session never goes to the next.

use std::sync::atomic::Ordering;

use k2_node_proto::frames::FEATURE_STALL_ALERT;
use k2_node_proto::stall::StallWarning;

use super::tenant::{Hub, Tenant};

/// The `Welcome.features` word that turns the frame on.
pub fn welcome_takes_stall_alert(features: &[String]) -> bool {
    features.iter().any(|f| f == FEATURE_STALL_ALERT)
}

impl Tenant {
    /// This session's server takes `stall_warning` frames (its `Welcome`
    /// said so): what the offer says. Set at each session start, cleared at
    /// its end. The send itself checks its own session ([`Hub::send_stall_warning`]).
    pub fn takes_stall_alert(&self) -> bool {
        self.stall_alert.load(Ordering::SeqCst)
    }

    /// Note what this session's `Welcome.features` said.
    pub fn note_welcome_features(&self, features: &[String]) {
        self.stall_alert.store(welcome_takes_stall_alert(features), Ordering::SeqCst);
    }
}

/// The run loop's stall warning for the server: armed when the warning
/// fires, sent at once if the live session takes it, and tried again on
/// every later stall tick while the job is still silent and idle (no
/// session, a full queue, a session that doesn't take it yet). Disarmed
/// once queued, or when the job prints or works again.
#[derive(Debug, Default)]
pub struct PendingStallAlert {
    armed: bool,
}

impl PendingStallAlert {
    pub fn arm(&mut self) {
        self.armed = true;
    }

    /// The job printed or worked: nothing is owed.
    pub fn reset(&mut self) {
        self.armed = false;
    }

    pub fn armed(&self) -> bool {
        self.armed
    }

    /// Queue the warning if one is owed; true when it went now.
    pub fn flush(&mut self, hub: &Hub, warning: impl FnOnce() -> StallWarning) -> bool {
        if self.armed && hub.send_stall_warning(warning()) {
            self.armed = false;
            return true;
        }
        false
    }
}

/// The frame for one job's warning (times in ms, as the run loop keeps them).
pub fn warning(job_id: &str, generation: u32, quiet_ms: u64, idle_ms: u64, stall_ms: u64, cpu_known: bool) -> StallWarning {
    StallWarning { job_id: job_id.to_string(), generation, quiet_secs: quiet_ms / 1000, idle_secs: idle_ms / 1000, stall_secs: stall_ms / 1000, cpu_known }
}

/// The job log's own warning line. Where the node can't read the job's
/// CPU, silence alone counts, and the line says so.
pub fn log_line(quiet: &str, stall: &str, cpu_known: bool) -> String {
    if cpu_known {
        format!("[k2-node] stall warning: no output and no CPU for {quiet}; this job ends at {stall} of both (its --stall-timeout; --stall-timeout off for a quiet job)\n")
    } else {
        format!("[k2-node] stall warning: no output for {quiet} (this node can't read the job's CPU, so silence alone counts); this job ends at {stall} of silence (its --stall-timeout; --stall-timeout off for a quiet job)\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_node_proto::frames::Frame;
    use tokio::sync::mpsc;

    fn w() -> StallWarning {
        warning("j1", 1, 1_500_000, 1_500_000, 1_800_000, true)
    }

    #[test]
    fn only_a_welcome_that_says_stall_alert_turns_it_on() {
        assert!(welcome_takes_stall_alert(&["x".into(), FEATURE_STALL_ALERT.into()]));
        assert!(!welcome_takes_stall_alert(&[]), "an older server's welcome has no features");
        assert!(!welcome_takes_stall_alert(&["stall".into(), "stall-cpu".into()]));
    }

    /// 0.47.6 (review): whether a warning may go is the live session's,
    /// decided with the send: after a reconnect to a server that doesn't
    /// take the frame, nothing reaches it, whatever the last session said.
    #[test]
    fn a_warning_goes_only_to_a_session_that_takes_it() {
        let hub = Hub::new();
        let (new_tx, mut new_rx) = mpsc::channel::<Frame>(8);
        hub.attach_with(new_tx, true);
        assert!(hub.send_stall_warning(w()));
        assert!(matches!(new_rx.try_recv(), Ok(Frame::StallWarning(_))));
        // Reconnected to an older server: its session doesn't take it.
        let (old_tx, mut old_rx) = mpsc::channel::<Frame>(8);
        hub.attach_with(old_tx, false);
        assert!(!hub.send_stall_warning(w()), "the older server's session never gets it");
        assert!(old_rx.try_recv().is_err(), "nothing queued");
        assert!(hub.send(Frame::Goodbye(k2_node_proto::frames::Goodbye { reason: "x".into() })), "other frames still go");
        let (plain_tx, _plain_rx) = mpsc::channel::<Frame>(8);
        hub.attach(plain_tx);
        assert!(!hub.send_stall_warning(w()), "a plain attach doesn't take it");
    }

    /// 0.47.6 (review): a warning that couldn't be queued (no session, a
    /// full queue) is tried again until it goes, once; a job that prints or
    /// works again owes none.
    #[test]
    fn a_warning_that_could_not_go_is_tried_again() {
        let hub = Hub::new();
        let mut a = PendingStallAlert::default();
        assert!(!a.flush(&hub, w), "nothing armed");
        a.arm();
        assert!(!a.flush(&hub, w) && a.armed(), "no session: still owed");
        let (tx, mut rx) = mpsc::channel::<Frame>(1);
        hub.attach_with(tx, true);
        assert!(hub.send(Frame::Goodbye(k2_node_proto::frames::Goodbye { reason: "fill".into() })));
        assert!(!a.flush(&hub, w) && a.armed(), "a full queue: still owed");
        assert!(rx.try_recv().is_ok(), "drained");
        assert!(a.flush(&hub, w) && !a.armed(), "it goes once there is room");
        assert!(matches!(rx.try_recv(), Ok(Frame::StallWarning(_))));
        assert!(!a.flush(&hub, w), "once");
        assert!(rx.try_recv().is_err());
        a.arm();
        a.reset();
        assert!(!a.flush(&hub, w), "the job worked again: nothing owed");
    }

    #[test]
    fn the_log_line_says_when_silence_alone_counts() {
        assert!(log_line("25m", "30m", true).contains("no output and no CPU for 25m"));
        let blind = log_line("25m", "30m", false);
        assert!(blind.contains("can't read the job's CPU") && !blind.contains("no CPU for"), "{blind}");
        assert!(blind.starts_with("[k2-node] stall warning: "));
    }
}
