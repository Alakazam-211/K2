//! The node's stall warning to its server (0.47.6, `stall-alert`).
//!
//! The node sees a job's CPU, the server only its log. A server that says
//! [`FEATURE_STALL_ALERT`] in its `Welcome` gets a [`StallWarning`] frame
//! when the run loop's own warning fires (no output **and** under 1% of one
//! CPU up to the warning point), and this node offers the feature to it;
//! the server then stops its own output-only warning for this node's jobs.
//! An older server never says the feature and never gets the frame (its
//! parser would end the session on an unknown frame).

use std::sync::atomic::Ordering;

use k2_node_proto::frames::{Frame, FEATURE_STALL_ALERT};
use k2_node_proto::stall::StallWarning;

use super::tenant::Tenant;

/// The `Welcome.features` word that turns the frame on.
pub fn welcome_takes_stall_alert(features: &[String]) -> bool {
    features.iter().any(|f| f == FEATURE_STALL_ALERT)
}

impl Tenant {
    /// This session's server takes `stall_warning` frames (its `Welcome`
    /// said so). Set at each session start.
    pub fn takes_stall_alert(&self) -> bool {
        self.stall_alert.load(Ordering::SeqCst)
    }

    /// Note what this session's `Welcome.features` said.
    pub fn note_welcome_features(&self, features: &[String]) {
        self.stall_alert.store(welcome_takes_stall_alert(features), Ordering::SeqCst);
    }

    /// Tell the server a job of its is quiet and idle (times in ms, as the
    /// run loop keeps them). False when not sent: the server doesn't take
    /// it, or there is no session now (the warning is a courtesy; the stall
    /// guard still ends the job, and its end says why).
    pub fn send_stall_warning(&self, job_id: &str, generation: u32, quiet_ms: u64, idle_ms: u64, stall_ms: u64, cpu_known: bool) -> bool {
        if !self.takes_stall_alert() {
            return false;
        }
        self.hub.send(Frame::StallWarning(StallWarning {
            job_id: job_id.to_string(),
            generation,
            quiet_secs: quiet_ms / 1000,
            idle_secs: idle_ms / 1000,
            stall_secs: stall_ms / 1000,
            cpu_known,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_welcome_that_says_stall_alert_turns_it_on() {
        assert!(welcome_takes_stall_alert(&["x".into(), FEATURE_STALL_ALERT.into()]));
        assert!(!welcome_takes_stall_alert(&[]), "an older server's welcome has no features");
        assert!(!welcome_takes_stall_alert(&["stall".into(), "stall-cpu".into()]));
    }
}
