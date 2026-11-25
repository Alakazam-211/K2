//! The SQLite stores' columns that hold paths (survey
//! `2026-11-16-k5-db-path-columns`, items 1-12, 16, 17), and the one
//! rewrite and rollback all of them share.

use std::path::Path;

use rusqlite::types::{Value, ValueRef};
use rusqlite::{params_from_iter, Connection, OpenFlags};

use super::journal::{Change, Journal, Line};
use super::json_edit::{rewrite_strings, Seg};
use super::{now_ms, Checkpoint, RewriteError, Rule, Step};

/// What a column holds.
#[derive(Clone, Copy)]
pub(super) enum Form {
    /// An absolute path.
    Abs,
    /// An absolute path, or one relative to the row's workspace.
    AbsOrRel,
    /// JSON: the function picks the values (by their place) and rewrites them.
    Json(fn(&Rule, Option<&str>, &[Seg], &str) -> Option<String>),
    /// `turns.turn_key`'s Codex fallback, `codex:{file}@{offset}`.
    CodexTurnKey,
}

/// One column to rewrite.
#[derive(Clone, Copy)]
pub(super) struct Item {
    pub table: &'static str,
    pub column: &'static str,
    pub form: Form,
    /// SQL for the row's workspace (project id), over the table as `t`.
    pub project: Option<&'static str>,
}

const fn item(table: &'static str, column: &'static str, form: Form, project: Option<&'static str>) -> Item {
    Item { table, column, form, project }
}

fn last_key<'a>(path: &'a [Seg]) -> Option<&'a str> {
    match path.last() {
        Some(Seg::Key(k)) => Some(k.as_str()),
        _ => None,
    }
}

/// Layout JSON: file viewers' `filePath`, and the roots beside it.
fn json_layout(rule: &Rule, _p: Option<&str>, path: &[Seg], v: &str) -> Option<String> {
    matches!(last_key(path), Some("filePath" | "cwd" | "projectPath" | "workspacePath")).then(|| rule.abs(v)).flatten()
}

/// A dashboard's `htmlDoc` pane: `filePath`.
fn json_file_path(rule: &Rule, _p: Option<&str>, path: &[Seg], v: &str) -> Option<String> {
    (last_key(path) == Some("filePath")).then(|| rule.abs(v)).flatten()
}

/// `app_handovers.journal_json`: `folderPath`.
fn json_folder_path(rule: &Rule, _p: Option<&str>, path: &[Seg], v: &str) -> Option<String> {
    (last_key(path) == Some("folderPath")).then(|| rule.abs(v)).flatten()
}

/// `scanned_files.carry`: `cwd`.
fn json_cwd(rule: &Rule, _p: Option<&str>, path: &[Seg], v: &str) -> Option<String> {
    (last_key(path) == Some("cwd")).then(|| rule.abs(v)).flatten()
}

/// Thread attachments in a ticket comment: `[i].path`, workspace-relative.
fn json_attachments(rule: &Rule, project: Option<&str>, path: &[Seg], v: &str) -> Option<String> {
    match path {
        [Seg::Index(_), Seg::Key(k)] if k == "path" => rule.abs_or_rel(project, v),
        _ => None,
    }
}

/// `roles.room_paths`: `{room: {read: [..], write: [..], upload: [..],
/// download: [..], hide: [..], uploadDir: ".."}}`, each relative to the
/// room's workspace (the room id is the project id).
fn json_room_paths(rule: &Rule, _p: Option<&str>, path: &[Seg], v: &str) -> Option<String> {
    match path {
        [Seg::Key(room), Seg::Key(f)] if f == "uploadDir" => rule.rel(Some(room.as_str()), v),
        [Seg::Key(room), Seg::Key(f), Seg::Index(_)] if matches!(f.as_str(), "read" | "write" | "upload" | "download" | "hide") => {
            rule.rel(Some(room.as_str()), v)
        }
        _ => None,
    }
}

const BY_PROJECT: Option<&str> = Some("t.project_id");

/// `k2.db` (and an older `k2so.db`), items 1-12.
pub(super) const MAIN: &[Item] = &[
    item("job_runs", "log_path", Form::Abs, None),
    item("llm_session_logins", "home", Form::Abs, None),
    item("mail_outbound", "body_ref", Form::Abs, None),
    item("published_services", "cwd", Form::AbsOrRel, BY_PROJECT),
    item("workspace_heartbeats", "wakeup_path", Form::AbsOrRel, BY_PROJECT),
    item("project_context_layers", "path", Form::AbsOrRel, BY_PROJECT),
    item("workspace_tab_sessions", "brief_path", Form::AbsOrRel, BY_PROJECT),
    item("workspace_tab_sessions", "cwd", Form::Abs, None),
    item("workspace_tab_sessions", "worktree_dir", Form::Abs, None),
    item(
        "feedback_comments",
        "attachments_json",
        Form::Json(json_attachments),
        Some("(SELECT f.project_id FROM feedback f WHERE f.id = t.feedback_id)"),
    ),
    item("workspace_layouts", "layout_json", Form::Json(json_layout), None),
    item("project_group_dashboards", "layout_json", Form::Json(json_file_path), None),
    item("workspace_resources", "file_path", Form::Abs, None),
    // Item 12: workspace roots and user folders. Normally no row matches
    // (K2 never makes a root under its home, or inside a `.k2/`).
    item("projects", "path", Form::Abs, None),
    item("workspaces", "worktree_path", Form::Abs, None),
    item("folder_trust", "scope", Form::Abs, None),
    item("git_review_notes", "workspace_path", Form::Abs, None),
    item("host_session_spawn_queue", "workspace_path", Form::Abs, None),
    item("agent_instance_members", "path", Form::Abs, None),
    item("hire_settings", "root", Form::Abs, None),
    item("apps", "folder_path", Form::Abs, None),
    item("app_handovers", "journal_json", Form::Json(json_folder_path), None),
    item("chat_session_names", "archive_project_path", Form::Abs, None),
    item("sandbox_sessions", "workspace_path", Form::Abs, None),
    item("sandbox_sessions", "sandbox_home_path", Form::Abs, None),
    item("sandbox_sessions", "jsonl_path", Form::Abs, None),
    item("sandbox_sessions", "layer_path", Form::Abs, None),
    item("jobs", "cwd", Form::AbsOrRel, Some("t.workspace_id")),
    item("sew_server", "mirror_path", Form::Abs, None),
    item("sew_server", "ship_path", Form::Abs, None),
];

/// `usage/tokens.sqlite`, item 16. A table's key column comes after its
/// other columns: every change finds its row by the key as planned, so a
/// key must change last (and a rollback, newest first, puts it back first).
pub(super) const TOKENS: &[Item] = &[
    item("turns", "workspace_path", Form::Abs, None),
    item("turns", "turn_key", Form::CodexTurnKey, None),
    item("scanned_files", "carry", Form::Json(json_cwd), None),
    item("scanned_files", "path", Form::Abs, None),
];

/// `skin.db`, item 17.
pub(super) const SKIN: &[Item] = &[item("roles", "room_paths", Form::Json(json_room_paths), None)];

/// Tables a rewrite must never touch: `deploy_audit` is hash-chained.
pub(super) const NEVER: &[&str] = &["deploy_audit"];

fn rewrite_value(rule: &Rule, form: Form, project: Option<&str>, v: &str) -> Result<Option<String>, String> {
    Ok(match form {
        Form::Abs => rule.abs(v),
        Form::AbsOrRel => rule.abs_or_rel(project, v),
        Form::Json(f) => rewrite_strings(v, &mut |path, s| f(rule, project, path, s))?,
        Form::CodexTurnKey => v.strip_prefix("codex:").and_then(|rest| {
            let at = rest.rfind('@')?;
            rule.abs(&rest[..at]).map(|file| format!("codex:{file}{}", &rest[at..]))
        }),
    })
}

fn quote(id: &str) -> String {
    format!("\"{}\"", id.replace('"', "\"\""))
}

fn has_column(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    conn.query_row("SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2", [table, column], |r| r.get::<_, i64>(0)).map(|n| n > 0)
}

/// The table's primary key columns, or `rowid` when it has none.
fn pk_cols(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut st = conn.prepare("SELECT name FROM pragma_table_info(?1) WHERE pk > 0 ORDER BY pk")?;
    let cols: Vec<String> = st.query_map([table], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(if cols.is_empty() { vec!["rowid".to_string()] } else { cols })
}

fn to_json(v: ValueRef<'_>) -> serde_json::Value {
    match v {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(i) => serde_json::Value::from(i),
        ValueRef::Real(f) => serde_json::Value::from(f),
        ValueRef::Text(t) => serde_json::Value::from(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => serde_json::Value::from(b.to_vec()),
    }
}

fn to_sql(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Real(n.as_f64().unwrap_or(0.0)),
        },
        serde_json::Value::String(s) => Value::Text(s.clone()),
        serde_json::Value::Array(a) => Value::Blob(a.iter().filter_map(|x| x.as_u64().map(|b| b as u8)).collect()),
        other => Value::Text(other.to_string()),
    }
}

/// The key's columns and their SQL values; the changed column (when it is
/// part of the key) takes `changed_to`.
fn key_binds(key: &serde_json::Value, column: &str, changed_to: Option<&str>) -> Result<(Vec<String>, Vec<Value>), String> {
    let obj = key.as_object().ok_or("journal key is not an object")?;
    let mut cols = Vec::new();
    let mut vals = Vec::new();
    for (k, v) in obj {
        cols.push(k.clone());
        match changed_to {
            Some(n) if k == column => vals.push(Value::Text(n.to_string())),
            _ => vals.push(to_sql(v)),
        }
    }
    Ok((cols, vals))
}

/// Open an existing store for writing (never creates one).
pub(super) fn open(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(conn)
}

/// The changes `rule` makes to `items` in `conn` (reads only).
pub(super) fn plan(conn: &Connection, store: &str, items: &[Item], rule: &Rule) -> Result<Vec<Change>, String> {
    let needles = rule.needles();
    if needles.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for it in items {
        debug_assert!(!NEVER.contains(&it.table));
        if !has_column(conn, it.table, it.column).map_err(|e| format!("{store} {}: {e}", it.table))? {
            continue;
        }
        let pks = pk_cols(conn, it.table).map_err(|e| format!("{store} {}: {e}", it.table))?;
        let col = format!("t.{}", quote(it.column));
        let filter = needles.iter().enumerate().map(|(i, _)| format!("instr({col}, ?{}) > 0", i + 1)).collect::<Vec<_>>().join(" OR ");
        let sql = format!(
            "SELECT {}, {col}, {} FROM {} t WHERE {col} IS NOT NULL AND ({filter})",
            pks.iter().map(|k| format!("t.{}", quote(k))).collect::<Vec<_>>().join(", "),
            it.project.unwrap_or("NULL"),
            quote(it.table),
        );
        let mut st = conn.prepare(&sql).map_err(|e| format!("{store} {}.{}: {e}", it.table, it.column))?;
        let mut rows = st.query(params_from_iter(needles.iter())).map_err(|e| format!("{store} {}: {e}", it.table))?;
        while let Some(r) = rows.next().map_err(|e| format!("{store} {}: {e}", it.table))? {
            let mut key = serde_json::Map::new();
            for (i, k) in pks.iter().enumerate() {
                key.insert(k.clone(), to_json(r.get_ref(i).map_err(|e| e.to_string())?));
            }
            let ValueRef::Text(t) = r.get_ref(pks.len()).map_err(|e| e.to_string())? else { continue };
            let Ok(v) = std::str::from_utf8(t) else { continue };
            let project: Option<String> = r.get(pks.len() + 1).ok().flatten();
            let new = match rewrite_value(rule, it.form, project.as_deref(), v) {
                Ok(n) => n,
                // A JSON column that doesn't parse: its readers treat it as
                // empty; the rewrite leaves it as it is.
                Err(e) => {
                    crate::log_debug!("[home-rewrite] {store} {}.{}: left as is: {e}", it.table, it.column);
                    None
                }
            };
            if let Some(n) = new.filter(|n| n != v) {
                out.push(Change {
                    store: store.to_string(),
                    table: it.table.to_string(),
                    column: it.column.to_string(),
                    key: serde_json::Value::Object(key),
                    old: v.to_string(),
                    new: n,
                });
            }
        }
    }
    Ok(out)
}

/// One value set from `from` to `to` where it still is `from`. `Ok(false)`
/// when the row no longer holds `from`, or the new value would collide
/// with another row's key (left as it is).
fn set_value(conn: &Connection, c: &Change, from: &str, to: &str, key_now: Option<&str>) -> Result<bool, String> {
    let (cols, mut vals) = key_binds(&c.key, &c.column, key_now)?;
    let mut sql = format!("UPDATE {} SET {} = ?1 WHERE {} = ?2", quote(&c.table), quote(&c.column), quote(&c.column));
    for (i, k) in cols.iter().enumerate() {
        // `IS`, not `=`: a `TEXT PRIMARY KEY` without `NOT NULL` may hold
        // NULL in SQLite, and `= NULL` matches no row.
        sql.push_str(&format!(" AND {} IS ?{}", quote(k), i + 3));
    }
    let mut binds = vec![Value::Text(to.to_string()), Value::Text(from.to_string())];
    binds.append(&mut vals);
    match conn.execute(&sql, params_from_iter(binds.iter())) {
        Ok(n) => Ok(n == 1),
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => Ok(false),
        Err(e) => Err(format!("{} {}.{}: {e}", c.store, c.table, c.column)),
    }
}

/// What one store's rewrite did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StoreCount {
    pub changed: usize,
    /// Planned but not applied: the row changed meanwhile, or the new
    /// value collides with another row's key.
    pub left: usize,
}

/// Rewrite one SQLite store: plan, journal, one transaction, commit line.
pub(super) fn rewrite_store(
    path: &Path,
    store: &str,
    items: &[Item],
    rule: &Rule,
    journal: &mut Journal,
    run: &str,
    cp: &dyn Checkpoint,
) -> Result<StoreCount, RewriteError> {
    let fail = |e: String| RewriteError::Store { store: store.to_string(), err: e };
    let mut conn = open(path).map_err(|e| fail(e.to_string()))?;
    let changes = plan(&conn, store, items, rule).map_err(fail)?;
    if changes.is_empty() {
        return Ok(StoreCount::default());
    }
    let mut lines = vec![Line::Begin { store: store.to_string(), run: run.to_string(), at_ms: now_ms() }];
    lines.extend(changes.iter().cloned().map(Line::Change));
    journal.append(&lines).map_err(|e| fail(format!("journal: {e}")))?;
    cp.at(&Step::Journaled(store.to_string()))?;
    let tx = conn.transaction().map_err(|e| fail(e.to_string()))?;
    let mut count = StoreCount::default();
    for c in &changes {
        if set_value(&tx, c, &c.old, &c.new, None).map_err(fail)? {
            count.changed += 1;
        } else {
            count.left += 1;
        }
    }
    // A crash here: the transaction never commits (dropping it rolls back).
    cp.at(&Step::Applied(store.to_string()))?;
    tx.commit().map_err(|e| fail(e.to_string()))?;
    cp.at(&Step::Committed(store.to_string()))?;
    journal.append(&[Line::Commit { store: store.to_string(), run: run.to_string() }]).map_err(|e| fail(format!("journal: {e}")))?;
    Ok(count)
}

/// What a rollback did for one store.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Undone {
    pub restored: usize,
    /// The value is no longer what the rewrite wrote (changed since, or
    /// never applied): left as it is.
    pub skipped: usize,
}

/// Put back, newest first, every change the journal holds for this store,
/// where the value is still the rewrite's. One transaction.
pub(super) fn rollback_store(path: &Path, changes: &[&Change]) -> Result<Undone, String> {
    let mut conn = open(path).map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut out = Undone::default();
    for c in changes.iter().rev() {
        if set_value(&tx, c, &c.new, &c.old, Some(&c.new))? {
            out.restored += 1;
        } else {
            out.skipped += 1;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(out)
}
