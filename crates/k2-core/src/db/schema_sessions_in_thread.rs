//! "Sessions in the Thread" (0356, prd-sessions-in-the-thread S1): the
//! per-workspace switch, never in the main `projects` SELECT, so a database
//! before 0356 (no column) reads as off.

use rusqlite::{params, Connection};
use std::collections::HashMap;

/// Every workspace's "Show the Mobile tab" (0250, `None` = auto) and this
/// switch, by id. One statement for both: the projects list runs on every
/// refetch and its statement count is held
/// (`projects_list_statement_count_does_not_grow_with_projects`). A database
/// before 0356 still reads its Mobile tab switches, with this one off.
pub(super) fn with_mobile_tabs(conn: &Connection) -> HashMap<String, (Option<i64>, i64)> {
    let Ok(mut stmt) = conn.prepare("SELECT id, mobile_tab_enabled, sessions_in_thread FROM projects") else {
        return super::mobile_tab_switches(conn).into_iter().map(|(id, mobile)| (id, (mobile, 0))).collect();
    };
    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?))))
        .map(|rows| rows.filter_map(std::result::Result::ok).collect())
        .unwrap_or_default()
}

/// One workspace's switch; off when the column or the row is missing.
pub(super) fn one(conn: &Connection, id: &str) -> i64 {
    conn.query_row("SELECT sessions_in_thread FROM projects WHERE id = ?1", params![id], |r| r.get(0))
        .unwrap_or(0)
}
