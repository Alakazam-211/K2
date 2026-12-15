//! The stall guard's end text (CE-10): which rule ended a job
//! `timeout/stalled`, and how to set the limit. The node writes the job's
//! detail with [`detail`]; the server reads the rule back with [`rule_of`]
//! and says it in its own words ([`StallRule::words`]), so its messages
//! never repeat node-made text. No wire change: `reason` stays `stalled`,
//! and an older node's detail ("no output for 1800s") has no rule.
//!
//! Every detail starts "no output for {N}s", as before.

use serde::{Deserialize, Serialize};

/// `stall_warning` (node → server, [`crate::frames::FEATURE_STALL_ALERT`]):
/// a running attempt printed nothing **and** used under 1% of one CPU for
/// `quiet_secs` / `idle_secs`, past its warning point (5 min before
/// `stall_secs`, or half of it when shorter). Sent once per quiet spell;
/// the server tells the job's session once per attempt. Never log text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StallWarning {
    pub job_id: String,
    pub generation: u32,
    /// Seconds since its last output.
    pub quiet_secs: u64,
    /// Seconds since it last used 1% of one CPU (`quiet_secs` when the node
    /// can't read its CPU).
    pub idle_secs: u64,
    /// The job's stall limit (`Plan::stall_secs`).
    pub stall_secs: u64,
    /// The node read the job's CPU (else silence alone counts).
    pub cpu_known: bool,
}

/// What fired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallRule {
    /// Silent and under 1% of one CPU for the whole window (the CPU rule).
    NoOutputNoCpu,
    /// Silent for the window on a node that couldn't read the job's CPU:
    /// silence alone ended it.
    CpuUnreadable,
    /// Silent for the window, for a server whose rule counts output only.
    NoOutput,
}

/// How to change the limit, the same words everywhere.
pub const HOW_TO_SET: &str = "set it with --stall-timeout (e.g. --stall-timeout 2h, or off for a quiet job), or stall_timeout in .k2/compute.toml";

const CPU_MARK: &str = " and under 1% of one CPU as long";
const UNREADABLE_MARK: &str = "; this node couldn't read the job's CPU";
const OUTPUT_MARK: &str = " (the stall rule here counts output only)";

/// The job's detail when the stall guard ends it. `cpu_permille`: the
/// job's CPU over the last interval, in tenths of a percent of one CPU
/// (only said for [`StallRule::NoOutputNoCpu`]).
pub fn detail(rule: StallRule, stall_secs: u64, cpu_permille: u64) -> String {
    let what = match rule {
        StallRule::NoOutputNoCpu => format!("{CPU_MARK} (last {}.{}% of one CPU): no output, no CPU", cpu_permille / 10, cpu_permille % 10),
        StallRule::CpuUnreadable => format!("{UNREADABLE_MARK}, so silence alone ended it: no output, CPU unreadable"),
        StallRule::NoOutput => format!("{OUTPUT_MARK}: no output"),
    };
    format!("no output for {stall_secs}s{what}. The stall guard ended it; {HOW_TO_SET}")
}

/// The rule a node's detail names; `None` for an older node's detail.
pub fn rule_of(detail: &str) -> Option<StallRule> {
    let rest = detail.strip_prefix("no output for ")?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit()).strip_prefix('s')?;
    if rest.starts_with(CPU_MARK) {
        Some(StallRule::NoOutputNoCpu)
    } else if rest.starts_with(UNREADABLE_MARK) {
        Some(StallRule::CpuUnreadable)
    } else if rest.starts_with(OUTPUT_MARK) {
        Some(StallRule::NoOutput)
    } else {
        None
    }
}

impl StallRule {
    /// The server's own words for the rule.
    pub fn words(self) -> &'static str {
        match self {
            StallRule::NoOutputNoCpu => "no output and no CPU for its whole --stall-timeout",
            StallRule::CpuUnreadable => "no output for its whole --stall-timeout, and the node couldn't read its CPU (silence alone ends a job there)",
            StallRule::NoOutput => "no output for its whole --stall-timeout (an output-only stall rule)",
        }
    }
}

/// The server's words for a stalled job's end, from the node's detail
/// (an older node's detail names no rule).
pub fn words_for(detail: Option<&str>) -> &'static str {
    detail.and_then(rule_of).map_or("no output for its whole --stall-timeout", StallRule::words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_detail_names_its_rule_and_how_to_set_the_limit() {
        let cpu = detail(StallRule::NoOutputNoCpu, 1800, 3);
        assert_eq!(
            cpu,
            "no output for 1800s and under 1% of one CPU as long (last 0.3% of one CPU): no output, no CPU. The stall guard ended it; set it with --stall-timeout (e.g. --stall-timeout 2h, or off for a quiet job), or stall_timeout in .k2/compute.toml"
        );
        let blind = detail(StallRule::CpuUnreadable, 60, 0);
        assert_eq!(
            blind,
            "no output for 60s; this node couldn't read the job's CPU, so silence alone ended it: no output, CPU unreadable. The stall guard ended it; set it with --stall-timeout (e.g. --stall-timeout 2h, or off for a quiet job), or stall_timeout in .k2/compute.toml"
        );
        let out = detail(StallRule::NoOutput, 1, 0);
        assert!(out.starts_with("no output for 1s (the stall rule here counts output only): no output."), "{out}");
        for (d, r) in [(cpu, StallRule::NoOutputNoCpu), (blind, StallRule::CpuUnreadable), (out, StallRule::NoOutput)] {
            assert!(d.starts_with("no output for ") && d.contains("--stall-timeout"), "{d}");
            assert_eq!(rule_of(&d), Some(r), "{d}");
        }
    }

    #[test]
    fn an_older_nodes_detail_names_no_rule() {
        assert_eq!(rule_of("no output for 1800s"), None);
        assert_eq!(rule_of("killed"), None);
        assert_eq!(words_for(Some("no output for 1800s")), "no output for its whole --stall-timeout");
        assert_eq!(words_for(None), "no output for its whole --stall-timeout");
        assert_eq!(words_for(Some(&detail(StallRule::NoOutputNoCpu, 5, 0))), StallRule::NoOutputNoCpu.words());
    }

    /// 0.47.6: the node's stall warning is a node → server frame, and a
    /// server says it takes it in `Welcome.features`. A welcome with no
    /// features is byte-identical to 0.47.5's, and 0.47.5's parses.
    #[test]
    fn the_stall_warning_frame_and_the_welcome_feature() {
        use crate::frames::{Direction, Frame, Welcome, FEATURE_STALL_ALERT};
        let w = StallWarning { job_id: "j1".into(), generation: 2, quiet_secs: 1500, idle_secs: 1500, stall_secs: 1800, cpu_known: true };
        let f = Frame::StallWarning(w.clone());
        assert_eq!((f.kind(), f.direction()), ("stall_warning", Direction::NodeToController));
        let text = serde_json::to_string(&f).expect("encode");
        assert!(text.starts_with(r#"{"t":"stall_warning","#), "{text}");
        assert_eq!(serde_json::from_str::<Frame>(&text).expect("decode"), f);
        let old = serde_json::json!({"t": "welcome", "node_id": "n", "name": "n", "controller": "c", "resume": [], "routes": [], "narrow": null, "server_time": 1});
        let Frame::Welcome(parsed) = serde_json::from_value::<Frame>(old.clone()).expect("an older server's welcome") else { panic!("not a welcome") };
        assert!(parsed.features.is_empty());
        assert_eq!(serde_json::to_value(Frame::Welcome(parsed.clone())).expect("encode"), old, "no features: no new field");
        let new = Welcome { features: vec![FEATURE_STALL_ALERT.into()], ..parsed };
        let v = serde_json::to_value(Frame::Welcome(new)).expect("encode");
        assert_eq!(v["features"], serde_json::json!(["stall-alert"]));
    }
}
