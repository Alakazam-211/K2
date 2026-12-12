//! "Sessions in the Thread" (0356, prd-sessions-in-the-thread S1): the
//! per-workspace switch, read by its own query and never in the main
//! `projects` SELECT, so a database before 0356 (no column) reads as off.

use rusqlite::{params, Connection};

/// Every workspace's switch, by id. A database before 0356 or a read
/// error: empty, so every workspace reads as off (today's tabs).
pub(super) fn all(conn: &Connection) -> std::collections::HashMap<String, i64> {
    let Ok(mut stmt) = conn.prepare("SELECT id, sessions_in_thread FROM projects") else {
        return std::collections::HashMap::new();
    };
    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map(|rows| rows.filter_map(std::result::Result::ok).collect())
        .unwrap_or_default()
}

/// One workspace's switch; off when the column or the row is missing.
pub(super) fn one(conn: &Connection, id: &str) -> i64 {
    conn.query_row("SELECT sessions_in_thread FROM projects WHERE id = ?1", params![id], |r| r.get(0))
        .unwrap_or(0)
}
