//! A pool job's microVM block, protocol 12 (prd-compute-pool-v1 S2, the
//! node-side runner step).
//!
//! A job the pool home places on a pool host carries `Plan.vm`: the pool
//! home's signed job grant, as the exact JSON text the pool home signed.
//! The node hands it to its root executor unchanged; root parses it with
//! its own strict reader and checks the signature against the grant keys
//! it pinned, the host, the expiry and the image the grant names (k2-node
//! `admin::vmgrant`, `admin::vmimage`). The node trusts none of it, and this
//! crate only bounds its size and form. The image version is a signed field
//! of the grant, so the block carries no second copy that could disagree.
//!
//! Being in the plan, the block is under the fence's `plan_digest`: a grant
//! can't be moved onto another attempt, and a node too old to know `vm`
//! drops the field, computes another digest and refuses the assign, so it
//! never runs a pool job outside a microVM.
//!
//! Additive like every bump before it:
//! - a node offers [`FEATURE_MICROVM`] only to a server that said protocol
//!   ≥ [`PROTOCOL_VM`], and only while its root's Ready offers the microvm
//!   wall;
//! - a server writes `Plan.vm` only to a node whose offer says protocol
//!   ≥ [`PROTOCOL_VM`] and lists the feature ([`may_send`]); it never strips
//!   the block to place the job elsewhere (a pool job runs in a microVM or
//!   not at all);
//! - a node that didn't offer the feature refuses a plan carrying the block
//!   ([`may_run`]).
//!
//! A plan without `vm` is byte for byte what it was before protocol 12.

use serde::{Deserialize, Serialize};

/// The first protocol with `Plan.vm`.
pub const PROTOCOL_VM: u32 = 12;
/// Offer feature: this node runs pool jobs in microVMs (its root's Ready
/// offers the microvm wall).
pub const FEATURE_MICROVM: &str = "microvm";
/// The largest grant text (a grant is well under 2 KiB: a few ids, up to
/// root's cache names, times, a kid and a signature).
pub const GRANT_MAX: usize = 8 * 1024;

/// Refusal codes.
pub mod codes {
    /// A plan carries `vm` for a node that didn't offer [`super::FEATURE_MICROVM`]
    /// at protocol ≥ [`super::PROTOCOL_VM`].
    pub const VM_NOT_OFFERED: &str = "vm_not_offered";
    /// `Plan.vm` is malformed (empty, too large, or not a JSON object).
    pub const VM_BAD: &str = "vm_bad";
}

/// `Plan.vm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmBlock {
    /// The pool home's signed job grant, the JSON text exactly as signed.
    pub grant: String,
}

impl VmBlock {
    /// The form only: 1 to [`GRANT_MAX`] bytes of one JSON object. Root
    /// checks everything else.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.grant.is_empty() || self.grant.len() > GRANT_MAX {
            return Err(codes::VM_BAD);
        }
        match serde_json::from_str::<serde_json::Value>(&self.grant) {
            Ok(serde_json::Value::Object(_)) => Ok(()),
            _ => Err(codes::VM_BAD),
        }
    }
}

/// True when an offer at `protocol` with `features` takes `Plan.vm`.
pub fn offers(protocol: u32, features: &[String]) -> bool {
    protocol >= PROTOCOL_VM && features.iter().any(|f| f == FEATURE_MICROVM)
}

/// The server's gate before it sends a plan to a node (its sender comes in
/// a later step), with the node's offer's `protocol` and `features`: a plan
/// without `vm` goes to any node; a plan with it only to a node that
/// [`offers`] it, and only well formed. Never strip the block to send the
/// plan elsewhere.
pub fn may_send(plan: &crate::frames::Plan, protocol: u32, features: &[String]) -> Result<(), &'static str> {
    match &plan.vm {
        None => Ok(()),
        Some(_) if !offers(protocol, features) => Err(codes::VM_NOT_OFFERED),
        Some(v) => v.check(),
    }
}

/// The node's gate on an assign: a plan with `vm` only when this node
/// offered [`FEATURE_MICROVM`] to that server, and only well formed.
pub fn may_run(plan: &crate::frames::Plan, offered: bool) -> Result<(), &'static str> {
    match &plan.vm {
        None => Ok(()),
        Some(_) if !offered => Err(codes::VM_NOT_OFFERED),
        Some(v) => v.check(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(g: &str) -> VmBlock {
        VmBlock { grant: g.into() }
    }

    #[test]
    fn the_block_is_one_json_object_of_bounded_size() {
        assert_eq!(block(r#"{"key":"k","sig":"s"}"#).check(), Ok(()));
        for bad in ["", "[]", "\"x\"", "1", "null", "{", "{} {}", "not json"] {
            assert_eq!(block(bad).check(), Err(codes::VM_BAD), "{bad:?}");
        }
        let at_max = format!("{{\"k\":\"{}\"}}", "a".repeat(GRANT_MAX - 8));
        assert_eq!(at_max.len(), GRANT_MAX);
        assert_eq!(block(&at_max).check(), Ok(()));
        let over = format!("{{\"k\":\"{}\"}}", "a".repeat(GRANT_MAX - 7));
        assert_eq!(block(&over).check(), Err(codes::VM_BAD));
    }

    #[test]
    fn the_block_has_one_field_and_takes_no_other() {
        let b = block(r#"{"key":"k"}"#);
        let text = serde_json::to_string(&b).unwrap();
        assert_eq!(text, r#"{"grant":"{\"key\":\"k\"}"}"#);
        assert_eq!(serde_json::from_str::<VmBlock>(&text).unwrap(), b);
        assert!(serde_json::from_str::<VmBlock>(r#"{"grant":"{}","image":"2026.12.05-1"}"#).is_err());
        assert!(serde_json::from_str::<VmBlock>(r#"{}"#).is_err());
    }

    #[test]
    fn only_a_protocol_12_offer_with_the_feature_takes_it() {
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(offers(PROTOCOL_VM, &f(&["needs", FEATURE_MICROVM])));
        assert!(offers(PROTOCOL_VM + 1, &f(&[FEATURE_MICROVM])));
        assert!(!offers(PROTOCOL_VM - 1, &f(&[FEATURE_MICROVM])), "below protocol 12, even naming the feature");
        assert!(!offers(PROTOCOL_VM, &f(&["needs"])), "protocol 12 without the feature");
        assert!(!offers(PROTOCOL_VM, &f(&["microvm-x", "MICROVM"])), "the exact name only");
        const { assert!(PROTOCOL_VM == crate::frames::PROTOCOL_SIM + 1 && crate::frames::PROTOCOL >= PROTOCOL_VM) };
    }
}
