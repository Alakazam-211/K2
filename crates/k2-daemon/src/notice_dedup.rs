//! The one-time close of duplicate notices (0.47.2, on the Kessel Steward's
//! terms). Before 0.47.2 the badge never counted the daemon's own notices
//! (on the `_orphan` sentinel), and the App engine heal filed one per failed
//! run, so a server can hold a pile of identical open notices that the badge
//! now shows all at once.
//!
//! At one boot, once:
//! - only notices on an audit sentinel that are open (`waiting` or
//!   `needs_discussion`), and only EXACT duplicates: the same sentinel, the
//!   same sender (`agent_name`), kind, title, body and options;
//! - the newest of each set stays open; each older one is resolved with a
//!   note naming the one kept, and gets one audit row
//!   (`notice-duplicate-closed`);
//! - a notice is closed only while the one kept is still open, so no notice
//!   (a security notice above all) is closed without an open twin;
//! - a done marker (`scheduler_meta` key [`MARK_KEY`]) so it never runs
//!   again. A run where a close failed sets no marker; the next boot tries
//!   the rest (the ones already closed are no longer open).

use std::collections::HashMap;

use k2_core::db::schema::SchedulerMeta;

/// The done marker's key in `scheduler_meta`.
pub const MARK_KEY: &str = "notice_dedup:0.47.2";
/// The audit row's event.
pub const AUDIT_EVENT: &str = "notice-duplicate-closed";
/// Who writes the closing note (no brand in it).
pub const CLOSED_BY: &str = "Tickets";

/// One close: `close` is an older exact duplicate of `keep` (the newest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Close {
    pub close: String,
    pub keep: String,
    pub sender: String,
    pub title: String,
}

/// The statuses a notice is open in (the badge's).
fn is_open(status: &str) -> bool {
    status == "waiting" || status == "needs_discussion"
}

/// The closes, newest-kept, from the open sentinel notices (pure read).
pub fn plan(conn: &rusqlite::Connection) -> Result<Vec<Close>, String> {
    let sentinels = k2_core::db::AUDIT_SENTINEL_IDS
        .iter()
        .map(|id| format!("'{}'", id.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",");
    // Newest first: the first of each set is the one kept.
    let sql = format!(
        "SELECT id, project_id, agent_name, kind, title, body, options_json FROM feedback \
         WHERE project_id IN ({sentinels}) AND status IN ('waiting','needs_discussion') \
         ORDER BY created_at DESC, rowid DESC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("notice dedup: {e}"))?;
    type Key = (String, String, String, String, Option<String>, Option<String>);
    let rows = stmt
        .query_map([], |r| {
            let key: Key = (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?);
            Ok((r.get::<_, String>(0)?, key))
        })
        .map_err(|e| format!("notice dedup: {e}"))?;
    let mut kept: HashMap<Key, String> = HashMap::new();
    let mut out = Vec::new();
    for row in rows {
        let (id, key) = row.map_err(|e| format!("notice dedup: {e}"))?;
        match kept.get(&key) {
            Some(keep) => out.push(Close { close: id, keep: keep.clone(), sender: key.1.clone(), title: key.3.clone() }),
            None => {
                kept.insert(key, id);
            }
        }
    }
    Ok(out)
}

/// What one run did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub closed: Vec<String>,
    /// Not closed: the one kept was no longer open (no open twin).
    pub skipped: Vec<String>,
    pub failed: usize,
}

/// Close each planned duplicate while its kept twin is still open, with a
/// note and one audit row each.
pub fn apply(plan: &[Close]) -> Outcome {
    let mut out = Outcome::default();
    for c in plan {
        let twin_open = k2_core::feedback::get_item(&c.keep).is_some_and(|k| is_open(&k.status));
        let still_open = k2_core::feedback::get_item(&c.close).is_some_and(|k| is_open(&k.status));
        if !twin_open || !still_open {
            out.skipped.push(c.close.clone());
            continue;
        }
        let short: String = c.keep.chars().take(8).collect();
        let note = format!("Closed as a duplicate: the same notice is still open as {short}.");
        if let Err(e) = crate::feedback_routes::close_notice(&c.close, CLOSED_BY, &note) {
            k2_core::log_debug!("[notices] WARN couldn't close duplicate notice {} (kept {}): {e}", c.close, c.keep);
            out.failed += 1;
            continue;
        }
        let ev = k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, "-", "closed", "-", "-", "daemon");
        let detail = serde_json::json!({ "id": c.close, "keptId": c.keep, "sender": c.sender, "title": c.title });
        if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
            k2_core::log_debug!("[notices] WARN duplicate notice {} closed (kept {}), audit row not written: {e}", c.close, c.keep);
        }
        out.closed.push(c.close.clone());
    }
    out
}

/// Boot: run once (no marker yet), then set the marker unless a close
/// failed. Returns what it did (`None`: the marker was already there, or
/// the plan could not be read).
pub fn boot() -> Option<Outcome> {
    let plan = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if SchedulerMeta::get(&conn, MARK_KEY).is_some() {
            return None;
        }
        match plan(&conn) {
            Ok(p) => p,
            Err(e) => {
                k2_core::log_debug!("[notices] WARN duplicate close not run (next boot tries again): {e}");
                return None;
            }
        }
    };
    let out = apply(&plan);
    if out.failed == 0 {
        let mark = serde_json::json!({ "at": chrono::Utc::now().to_rfc3339(), "closed": out.closed.len(), "skipped": out.skipped.len() });
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = SchedulerMeta::set(&conn, MARK_KEY, &mark.to_string()) {
            k2_core::log_debug!("[notices] WARN duplicate close done marker not written (it runs again next boot): {e}");
        }
    }
    if !out.closed.is_empty() || out.failed > 0 {
        k2_core::log_debug!(
            "[notices] closed {} duplicate notice(s), {} kept for lack of an open twin, {} failed",
            out.closed.len(),
            out.skipped.len(),
            out.failed
        );
    }
    Some(out)
}

#[cfg(test)]
#[path = "notice_dedup_tests.rs"]
mod tests;
