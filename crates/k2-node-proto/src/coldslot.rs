//! `--cold-slot` (protocol 12): a job that asks to build on an empty
//! target, never on a big warm slot earlier jobs left behind.
//!
//! - Carried as `Src.cold_slot` (`k2 compute run --cold-slot`). False
//!   unless asked, and then absent from the plan, so every other plan and
//!   digest is byte for byte what it was before protocol 12.
//! - The node leases the job's warm slot as usual, then cleans it before
//!   the job starts (k2-node `clean_leased_slot`): the job builds cold,
//!   its receipt says `cold`, and the slot is warm again for later jobs. A
//!   lease that is already job-private, or an empty slot, is a clean
//!   target as it is.
//! - A server writes the field only to a node whose offer says protocol
//!   ≥ [`PROTOCOL_COLD_SLOT`] ([`may_send`]); placement skips older nodes
//!   and never strips the field to place the job elsewhere. An older node
//!   would drop the field, compute another digest and refuse the assign
//!   (`plan_mismatch`), so it never runs the job on a warm slot.

/// The first protocol with `Src.cold_slot` (the same bump as `Plan.vm`).
pub const PROTOCOL_COLD_SLOT: u32 = crate::vmjob::PROTOCOL_VM;

/// Refusal codes.
pub mod codes {
    /// A `--cold-slot` job for a node older than protocol 12, or no node
    /// this job may use runs protocol 12 yet.
    pub const COLD_SLOT_NEEDS_UPDATE: &str = "cold_slot_needs_update";
}

/// True when the plan asks for a clean target.
pub fn asks(plan: &crate::frames::Plan) -> bool {
    plan.src.as_ref().is_some_and(|s| s.cold_slot)
}

/// True when a node whose offer says `protocol` takes `Src.cold_slot`.
pub fn offers(protocol: u32) -> bool {
    protocol >= PROTOCOL_COLD_SLOT
}

/// The server's gate before it sends a plan to a node whose offer says
/// `protocol`: a plan without `cold_slot` goes to any node; one with it
/// only to a node at protocol ≥ [`PROTOCOL_COLD_SLOT`]. Never strip the
/// field to send the plan elsewhere.
pub fn may_send(plan: &crate::frames::Plan, protocol: u32) -> Result<(), &'static str> {
    if asks(plan) && !offers(protocol) {
        return Err(codes::COLD_SLOT_NEEDS_UPDATE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::{Plan, Src};

    fn plan(cold_slot: bool) -> Plan {
        let mut p: Plan = serde_json::from_value(serde_json::json!({
            "job_id": "j1", "node_id": "n1", "workspace_id": "w1", "workspace_label": "k2", "requested_by": "agent:k2",
            "argv": ["cargo", "test"], "env": {}, "cwd": null,
            "limits": {"max_secs": 60, "cpu_millis": null, "mem_bytes": null, "disk_bytes": 1, "log_cap_bytes": 1},
            "src": null, "exclusive": false, "created_at": 1,
        }))
        .unwrap();
        p.src = Some(Src { project_key: "pk".into(), remote_url: None, commit: "a".repeat(40), dirty: None, slots: 1, cold_slot });
        p
    }

    #[test]
    fn a_cold_slot_plan_goes_only_to_a_protocol_12_node() {
        assert_eq!(PROTOCOL_COLD_SLOT, 12);
        assert_eq!(may_send(&plan(true), PROTOCOL_COLD_SLOT), Ok(()));
        assert_eq!(may_send(&plan(true), PROTOCOL_COLD_SLOT + 1), Ok(()));
        assert_eq!(may_send(&plan(true), PROTOCOL_COLD_SLOT - 1), Err(codes::COLD_SLOT_NEEDS_UPDATE), "protocol 11 never gets it");
        assert_eq!(may_send(&plan(true), 2), Err(codes::COLD_SLOT_NEEDS_UPDATE));
        // A plan without it goes anywhere, as before.
        assert_eq!(may_send(&plan(false), 2), Ok(()));
        let mut none = plan(false);
        none.src = None;
        assert!(!asks(&none));
        assert_eq!(may_send(&none, 2), Ok(()));
        assert!(asks(&plan(true)) && !asks(&plan(false)));
        const { assert!(crate::frames::PROTOCOL >= PROTOCOL_COLD_SLOT) };
    }
}
