//! The lead agent's empty conversation (0.47.5): the two fields the first
//! page of its Thread carries (moved out of overlay_routes.rs, which is at
//! its size ceiling).

/// The lead agent's empty conversation (0.47.5): on the first page of the
/// Thread of the workspace in the Kessel seat, `lead: true` and
/// `helloPending` (its template lock still holds its first hello). Not
/// there for any other Thread, nor on later pages or deltas; a client that
/// doesn't find them shows nothing about it.
pub(super) fn add_lead_fields(body: &mut serde_json::Value, project_id: &str) {
    let kessel = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::orchestrator::live_kessel(&conn).ok().flatten()
    };
    let Some(kessel) = kessel.filter(|k| k.workspace_id == project_id) else { return };
    let pending = k2_core::hire::template::lock::has_pending_hello(&kessel.path);
    if let Some(obj) = body.as_object_mut() {
        obj.insert("lead".into(), serde_json::Value::Bool(true));
        obj.insert("helloPending".into(), serde_json::Value::Bool(pending));
    }
}
