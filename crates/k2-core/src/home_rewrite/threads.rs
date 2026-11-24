//! `k2-threads.redb` (survey item 15): Thread attachments' `path`, relative
//! to the conversation's workspace. Workspace moves only (`.k2/` to `.k5/`).

use std::collections::HashMap;
use std::path::Path;

use super::journal::{Change, Journal, Line};
use super::json_edit::{rewrite_strings, Seg};
use super::sqlite::{StoreCount, Undone};
use super::{now_ms, Checkpoint, RewriteError, Rule, Step};

pub(super) const STORE: &str = "k2-threads.redb";

/// Each conversation's workspace, from the main database.
pub(super) fn conversation_projects(main_db: &Path) -> Result<HashMap<String, String>, String> {
    let conn = super::sqlite::open(main_db).map_err(|e| e.to_string())?;
    let exists: i64 = conn
        .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'overlay_conversations'", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if exists == 0 {
        return Ok(HashMap::new());
    }
    let mut st = conn.prepare("SELECT conversation_id, project_id FROM overlay_conversations").map_err(|e| e.to_string())?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<HashMap<_, _>>>().map_err(|e| e.to_string())
}

fn attachment_paths(rule: &Rule, project: &str, body: &str) -> Result<Option<String>, String> {
    rewrite_strings(body, &mut |path, v| match path {
        [Seg::Key(a), Seg::Index(_), Seg::Key(p)] if a == "attachments" && p == "path" => rule.rel(Some(project), v),
        _ => None,
    })
}

pub(super) fn rewrite(
    path: &Path,
    projects: &HashMap<String, String>,
    rule: &Rule,
    journal: &mut Journal,
    run: &str,
    cp: &dyn Checkpoint,
) -> Result<StoreCount, RewriteError> {
    let fail = |e: String| RewriteError::Store { store: STORE.to_string(), err: e };
    if rule.workspaces.is_empty() {
        return Ok(StoreCount::default());
    }
    let db = crate::overlay::store::open_raw_for_rewrite(path).map_err(fail)?;
    let mut changes = Vec::new();
    for (conv, id, body) in crate::overlay::store::raw_docs_with_conversation(&db).map_err(fail)? {
        let Some(project) = projects.get(&conv) else { continue };
        if !body.contains("\"attachments\"") {
            continue;
        }
        if let Some(new) = attachment_paths(rule, project, &body).map_err(fail)? {
            changes.push(Change {
                store: STORE.to_string(),
                table: "docs".to_string(),
                column: "body".to_string(),
                key: serde_json::json!({ "id": id }),
                old: body,
                new,
            });
        }
    }
    if changes.is_empty() {
        return Ok(StoreCount::default());
    }
    let mut lines = vec![Line::Begin { store: STORE.to_string(), run: run.to_string(), at_ms: now_ms() }];
    lines.extend(changes.iter().cloned().map(Line::Change));
    journal.append(&lines).map_err(|e| fail(format!("journal: {e}")))?;
    cp.at(&Step::Journaled(STORE.to_string()))?;
    let bodies: Vec<(String, String, String)> =
        changes.iter().map(|c| (c.key["id"].as_str().unwrap_or_default().to_string(), c.old.clone(), c.new.clone())).collect();
    let crashed = std::cell::RefCell::new(None);
    let applied = crate::overlay::store::replace_raw_docs(&db, &bodies, &|| {
        cp.at(&Step::Applied(STORE.to_string())).map_err(|e| {
            let msg = e.to_string();
            *crashed.borrow_mut() = Some(e);
            msg
        })
    });
    if let Some(e) = crashed.into_inner() {
        return Err(e);
    }
    let changed = applied.map_err(fail)?;
    cp.at(&Step::Committed(STORE.to_string()))?;
    journal.append(&[Line::Commit { store: STORE.to_string(), run: run.to_string() }]).map_err(|e| fail(format!("journal: {e}")))?;
    Ok(StoreCount { changed, left: bodies.len() - changed })
}

pub(super) fn rollback(path: &Path, changes: &[&Change]) -> Result<Undone, String> {
    let db = crate::overlay::store::open_raw_for_rewrite(path)?;
    // Newest first, in one write; each body back only where it is still
    // the rewrite's.
    let bodies: Vec<(String, String, String)> = changes
        .iter()
        .rev()
        .map(|c| (c.key["id"].as_str().unwrap_or_default().to_string(), c.new.clone(), c.old.clone()))
        .collect();
    let restored = crate::overlay::store::replace_raw_docs(&db, &bodies, &|| Ok(()))?;
    Ok(Undone { restored, skipped: bodies.len() - restored })
}
