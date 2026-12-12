//! `k2 compute node remove <node>` (`POST /cli/compute/nodes/remove`): take
//! a node off this server's compute list now. Its queued and running jobs
//! are cancelled and the node is told it was removed. The owner only: no
//! switch admits an agent, an Admin login or a compute manager.
//!
//! An agent asks the owner on a permission card instead
//! (`compute.node.remove`, 0.46.20): with cards on, the refusal
//! ends with its Ask with: line, and the owner's Allow runs
//! [`node_remove_card`], the same removal with the same checks as the
//! route, recorded with who asked. The route is listed and dispatched in
//! `compute_routes`; this is its handler.

use crate::caller_who::{Who, R};
use crate::compute_routes::{json_body, need_owner, node_or_404, remove_now, s};

/// The card's Access Audit event.
pub(crate) const REMOVE_AUDIT: &str = "compute-node-remove";

/// The route: the owner's hard delete, switch or not.
pub(crate) fn node_remove(who: &Who, body: &[u8]) -> R<serde_json::Value> {
    remove_as(who, body, None)
}

/// The `compute.node.remove` card's Allow (0.46.20): the route's own
/// removal, as the person who tapped (the owner), with the agent that
/// asked recorded beside it: the compute event carries `askedBy` and
/// `via: permission-card`, and an Access Audit line ([`REMOVE_AUDIT`])
/// says the same.
pub(crate) fn node_remove_card(who: &Who, body: &[u8], asked_by: &str) -> R<serde_json::Value> {
    remove_as(who, body, Some(asked_by))
}

fn remove_as(who: &Who, body: &[u8], asked_by: Option<&str>) -> R<serde_json::Value> {
    need_owner(who)?;
    let v = json_body(body)?;
    let n = node_or_404(s(&v, "node"))?;
    let ended = remove_now(&who.label(), &n)?;
    if let Some(a) = asked_by {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::compute::store::record_event(
                &conn,
                &who.label(),
                "remove_card",
                Some(&n.id),
                None,
                None,
                serde_json::json!({"name": n.name, "jobsCancelled": ended, "askedBy": a, "via": "permission-card"}),
            );
        }
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            REMOVE_AUDIT,
            &who.label(),
            format!("node={} jobsCancelled={ended} askedBy={a} via=permission-card", n.name),
            "-",
            "-",
            "cli",
        ));
    }
    Ok(serde_json::json!({"ok": true, "node": n.name, "state": "revoked", "jobsCancelled": ended}))
}
