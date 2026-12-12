//! "Sessions in the Thread" (0356, prd-sessions-in-the-thread S1): the
//! per-workspace switch, never in the main `projects` SELECT, so a database
//! before 0356 (no column) reads as off.

use rusqlite::{params, Connection};
use std::collections::HashMap;

/// Every workspace's "Show the Mobile tab" (0250, `None` = auto), this
/// switch and the message hold's (0357), by id. One statement for all: the
/// projects list runs on every refetch and its statement count is held
/// (`projects_list_statement_count_does_not_grow_with_projects`). A database
/// before 0357 reads the hold on; one before 0356 still reads its Mobile tab
/// switches, with this one off.
pub(super) fn with_mobile_tabs(conn: &Connection) -> HashMap<String, (Option<i64>, i64, i64)> {
    let read = |sql: &str| -> Option<HashMap<String, (Option<i64>, i64, i64)>> {
        let mut stmt = conn.prepare(sql).ok()?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))))
            .ok()?;
        Some(rows.filter_map(std::result::Result::ok).collect())
    };
    read("SELECT id, mobile_tab_enabled, sessions_in_thread, hold_messages_at_prompt FROM projects")
        .or_else(|| read("SELECT id, mobile_tab_enabled, sessions_in_thread, 1 FROM projects"))
        .unwrap_or_else(|| super::mobile_tab_switches(conn).into_iter().map(|(id, mobile)| (id, (mobile, 0, 1))).collect())
}

/// One workspace's switch; off when the column or the row is missing.
pub(super) fn one(conn: &Connection, id: &str) -> i64 {
    conn.query_row("SELECT sessions_in_thread FROM projects WHERE id = ?1", params![id], |r| r.get(0))
        .unwrap_or(0)
}

/// One workspace's message hold (0357); on when the column or the row is
/// missing.
pub(super) fn hold_one(conn: &Connection, id: &str) -> i64 {
    conn.query_row("SELECT hold_messages_at_prompt FROM projects WHERE id = ?1", params![id], |r| r.get(0))
        .unwrap_or(1)
}
