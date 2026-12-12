//! A compute job's `--cold-slot` ask (protocol 12, `k2 compute run
//! --cold-slot`) on the controller side: build on an empty target, never
//! on a big warm slot earlier jobs left (the rules are
//! [`k2_core::compute::proto::coldslot`]; the node cleans the slot).
//!
//! - [`from_body`]: the ask from a run request (`coldSlot: true`); with
//!   `noSource` it is `bad_request` (no code, no slot; exit 2).
//! - [`skips`]: placement leaves out a node whose offer says protocol < 12
//!   ([`SKIP`], "2 older than protocol 12 (--cold-slot)"), never strips the
//!   field to place the job there.
//! - [`named_refusal`] and [`auto_refusal`]: the run route's refusals for a
//!   named node too old and for auto-placement with no node left
//!   (`cold_slot_needs_update`, exit 3).
//! - [`with_words`]: the placement line says it builds on a clean slot
//!   ([`CLEAN_SLOT`]) where it would say "warm slot …"; `--plan` shows it.
//! - [`assign_wait`]: every assign checks again (a node rolled back since
//!   submit): the job waits on this server, never sent.

use k2_core::compute::proto::coldslot::{self as cs, codes};
use k2_core::compute::proto::frames::{self, Offer};
use k2_core::compute::store::{self, NodeRow};

use crate::compute_place::{CandReport, Want};
use crate::compute_routes::{no, Refusal, R};
use k2_core::brand::CLI_NAME;

/// The placement skip code: a node whose offer says protocol < 12.
pub const SKIP: &str = "cold_slot_protocol";

/// The placement line's words for a `--cold-slot` job, in the place of
/// "warm slot …".
pub const CLEAN_SLOT: &str = "clean slot (asked: --cold-slot)";

/// `--plan`'s `warmSlot` for a `--cold-slot` job (the CLI prints its
/// first word).
pub const PLAN_WARM_SLOT: &str = "clean (asked: --cold-slot: the node cleans the warm slot first)";

/// The ask from a run request. Absent, null or false: no ask. `true` with
/// `noSource` is refused: no code ships, so there is no slot to clean.
pub(crate) fn from_body(v: &serde_json::Value) -> R<bool> {
    let ask = match v.get("coldSlot") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(_) => return Err(no(k2_core::compute::codes::BAD_REQUEST, 400, "coldSlot is true or false (--cold-slot)")),
    };
    if ask && v.get("noSource").and_then(|x| x.as_bool()) == Some(true) {
        return Err(no(
            k2_core::compute::codes::BAD_REQUEST,
            400,
            "--cold-slot cleans the warm slot of the code the job ships; --no-source ships none (drop one)",
        ));
    }
    Ok(ask)
}

/// Placement: a `--cold-slot` job leaves out a node whose offer says
/// protocol < 12 (it would refuse the plan's digest).
pub fn skips(w: &Want, offer: &Offer) -> bool {
    w.cold_slot && !cs::offers(offer.protocol)
}

/// [`SKIP`]'s words after the count: "older than protocol 12 (--cold-slot)".
pub fn skip_words() -> String {
    format!("older than protocol {} (--cold-slot)", cs::PROTOCOL_COLD_SLOT)
}

/// The placement line with [`CLEAN_SLOT`] (once).
pub fn with_words(why: &str) -> String {
    if why.contains(CLEAN_SLOT) {
        why.to_string()
    } else if why.is_empty() {
        CLEAN_SLOT.to_string()
    } else {
        format!("{why} · {CLEAN_SLOT}")
    }
}

/// `cold_slot_needs_update`'s words (a named node, or every node this
/// workspace may use).
pub fn needs_update_hint(node: Option<&str>) -> String {
    let which = node.map(|n| format!("'{n}' runs a k2-node")).unwrap_or_else(|| "every node this workspace may use runs a k2-node".into());
    format!(
        "--cold-slot: {which} older than protocol {}, which can't clean a warm slot before a job; update it ({CLI_NAME} compute node update <node>), pick another node, or run without --cold-slot",
        cs::PROTOCOL_COLD_SLOT
    )
}

/// A named (or `--same-node-as`) node whose offer says protocol < 12. A
/// node never seen online can't say: the job queues, and [`assign_wait`]
/// holds it there until the node runs protocol 12. Exit 3.
pub(crate) fn named_refusal(w: &Want, node: &NodeRow, offer: Option<&Offer>) -> Option<Refusal> {
    if !w.cold_slot {
        return None;
    }
    let protocol = offer.map(|o| o.protocol).or_else(|| node.protocol.map(|p| p.max(0) as u32))?;
    if cs::offers(protocol) {
        return None;
    }
    Some(no(codes::COLD_SLOT_NEEDS_UPDATE, 409, needs_update_hint(Some(&node.name))).with("node", node.name.clone()))
}

/// At submit, after placement: a named node must know the field (auto
/// placement already left older ones out), and the placement line says
/// "clean slot". No ask: nothing.
pub(crate) fn check_placed(w: &Want, node: &NodeRow, why: &mut String) -> R<()> {
    if !w.cold_slot {
        return Ok(());
    }
    let offer = crate::compute_ws::live_view(&node.id).2.or_else(|| node.last_offer.clone());
    if let Some(r) = named_refusal(w, node, offer.as_ref()) {
        return Err(r);
    }
    *why = with_words(why);
    Ok(())
}

/// `--plan`'s view: `coldSlot: true` with the ask, nothing without it.
pub(crate) fn plan_view(out: &mut serde_json::Value, w: &Want) {
    if w.cold_slot {
        out["coldSlot"] = true.into();
    }
}

/// Auto-placement with no node left, some only for being older than
/// protocol 12. `None`: no ask, nodes are left, or none was left out for it.
pub(crate) fn auto_refusal(w: &Want, report: &CandReport) -> Option<Refusal> {
    if !w.cold_slot || !report.cands.is_empty() || report.skipped.get(SKIP).copied().unwrap_or(0) == 0 {
        return None;
    }
    Some(no(codes::COLD_SLOT_NEEDS_UPDATE, 409, needs_update_hint(None)))
}

/// [`auto_refusal`] as a result, for `?` in placement.
pub(crate) fn check_auto(w: &Want, report: &CandReport) -> R<()> {
    match auto_refusal(w, report) {
        Some(r) => Err(r),
        None => Ok(()),
    }
}

/// At assign: a `--cold-slot` plan goes only to a node whose offer says
/// protocol ≥ 12 right now ([`cs::may_send`]); otherwise it waits on this
/// server with the reason. `None`: no ask, or it may go.
pub(crate) fn assign_wait(conn: &rusqlite::Connection, plan: &frames::Plan, offer: Option<&Offer>, node_id: &str) -> Option<frames::Refusal> {
    if !cs::asks(plan) {
        return None;
    }
    match offer.map(|o| cs::may_send(plan, o.protocol)) {
        Some(Ok(())) => None,
        _ => {
            let name = store::node_by_id(conn, node_id).map(|n| n.name).unwrap_or_else(|| node_id.to_string());
            Some(frames::Refusal::new(codes::COLD_SLOT_NEEDS_UPDATE, needs_update_hint(Some(&name))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ask_is_a_bool_and_needs_source() {
        assert_eq!(from_body(&serde_json::json!({})).ok(), Some(false));
        assert_eq!(from_body(&serde_json::json!({"coldSlot": null})).ok(), Some(false));
        assert_eq!(from_body(&serde_json::json!({"coldSlot": false, "noSource": true})).ok(), Some(false));
        assert_eq!(from_body(&serde_json::json!({"coldSlot": true})).ok(), Some(true));
        assert_eq!(from_body(&serde_json::json!({"coldSlot": true, "noSource": false})).ok(), Some(true));
        assert!(from_body(&serde_json::json!({"coldSlot": "yes"})).is_err());
        assert!(from_body(&serde_json::json!({"coldSlot": true, "noSource": true})).is_err(), "no code, no slot to clean");
    }

    #[test]
    fn the_words() {
        assert_eq!(skip_words(), "older than protocol 12 (--cold-slot)");
        assert_eq!(with_words("you named this node"), "you named this node · clean slot (asked: --cold-slot)");
        assert_eq!(with_words(&with_words("starts now · idle")), "starts now · idle · clean slot (asked: --cold-slot)", "once");
        assert!(needs_update_hint(Some("n1")).starts_with("--cold-slot: 'n1' runs a k2-node older than protocol 12"));
        assert!(PLAN_WARM_SLOT.starts_with("clean "), "the CLI prints the first word");
    }
}
