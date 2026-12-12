//! thread-delivery-state-v1 (0.47.5): a person's Thread message says while
//! it waits for the agent.
//!
//! The doc carries `delivery: {state, since, reason?}`
//! ([`overlay::doc::DocDelivery`])
//! and every change sends the message's own frame again, with the same seq
//! and id, so an open Thread updates by itself and a client that replaces a
//! row by its id needs nothing new. No push, and never counted as unread.
//! Written only here, by [`crate::held_messages`].

use super::*;

/// `/boot-status` feature key.
pub(crate) const FEATURE_THREAD_DELIVERY_STATE: &str = "thread-delivery-state-v1";

/// Show `state` on the message `doc_id` of `addr`'s Thread; `None` takes
/// the field away (it is in the agent's terminal). `reason`: a plain
/// sentence for a final state, in the product's words, never the message's.
pub(crate) fn set_delivery_state(addr: &str, doc_id: &str, state: Option<&str>, reason: Option<&str>) -> Result<(), String> {
    let resolved = resolve_addr(addr).map_err(|e| e.body)?;
    let delivery = state.map(|s| overlay::doc::DocDelivery::now(s, reason));
    // Published while the shared DB lock is held, as every Thread write is:
    // two changes of one message reach the clients in the order they were made.
    let db = k2_core::db::shared();
    let conn = db.lock();
    let changed = overlay::set_delivery(&resolved.conversation_id, doc_id, delivery)?;
    if let Some(item) = changed {
        crate::overlay_ws::publish(OverlayFrame {
            rev: 0,
            collection: "thread".to_string(),
            seq: item.seq,
            id: item.id.clone(),
            doc: Some(item.doc),
            activity: None,
            conversation_id: Some(resolved.conversation_id.clone()),
        });
    }
    drop(conn);
    Ok(())
}
