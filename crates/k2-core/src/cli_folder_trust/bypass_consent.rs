//! Bypass-permissions consent, one workspace at a time (plan 4b v6,
//! `plan-bypass-consent-agent-home-v1`).
//!
//! Claude Code asks once, in its terminal, before it runs in
//! bypass-permissions mode (`--dangerously-skip-permissions`). A person may
//! accept that question in K2 instead (the Kessel sheet's step 2, Workspace
//! settings → Agent). While the accept stands, K2 adds exactly two
//! arguments to that workspace's Claude spawns: [`SETTINGS_FLAG`] and the
//! constant [`SKIP_PROMPT_SETTINGS`]. Nothing in them comes from the
//! workspace, the agent or any file: the JSON is a `const` K2 builds.
//!
//! **The record** (who, when, the tool) lives in the folder-trust store
//! (`folder_trust`, migration-free) under the scope
//! `bypass-consent:<workspace id>`: `decided_by` is who accepted,
//! `decided_at` when, `fingerprint` the tool (`claude`). A folder scope is
//! an absolute path, so the two never meet, and the gate's sweeps only walk
//! rows marked `upgrade`, which these never are.
//!
//! **The lock.** One per-workspace lock covers a spawn's read of the record
//! ([`with_record`], [`apply_to_spawn`]) and "Ask again" ([`remove`]), so a
//! spawn either sees the record before the removal or doesn't see it.
//!
//! Without a record nothing is added and Claude asks in its terminal as
//! before. A later Claude Code that ignores the key shows its own question
//! again: nothing is accepted for anyone (fails safe).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

/// The Claude Code launch option that carries the key.
pub const SETTINGS_FLAG: &str = "--settings";
/// The one settings value K2 ever passes: Claude Code's own key that skips
/// its bypass-permissions question. Never formatted from any input.
pub const SKIP_PROMPT_SETTINGS: &str = r#"{"skipDangerousModePermissionPrompt":true}"#;
/// The only tool this applies to.
pub const TOOL_CLAUDE: &str = "claude";
/// The audit event for every accept and removal.
pub const AUDIT_EVENT: &str = "bypass-consent";
/// The scope prefix of a record in `folder_trust`.
pub const SCOPE_PREFIX: &str = "bypass-consent:";

/// One workspace's accept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    /// Who accepted (a login name, or the owner's name).
    pub by: String,
    /// When, Unix seconds.
    pub at: i64,
    /// The tool accepted for (`claude`).
    pub tool: String,
}

/// A workspace id K2 will key a record by: letters, digits, `-` and `_`,
/// 1 to 128 of them (a `projects.id`). Anything else has no record.
pub fn valid_workspace_id(ws: &str) -> bool {
    !ws.is_empty() && ws.len() <= 128 && ws.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn scope_of(ws: &str) -> Option<String> {
    valid_workspace_id(ws).then(|| format!("{SCOPE_PREFIX}{ws}"))
}

fn locks() -> &'static Mutex<HashMap<String, Arc<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The per-workspace lock (one per workspace id, kept for the daemon's
/// life). Taken before the database lock, never inside it.
pub fn workspace_lock(ws: &str) -> Arc<Mutex<()>> {
    locks().lock().entry(ws.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
}

/// The record in `conn`, if one stands. The caller holds the lock when the
/// answer decides anything.
pub fn read_in(conn: &Connection, ws: &str) -> Result<Option<Record>, String> {
    let Some(scope) = scope_of(ws) else {
        return Ok(None);
    };
    conn.query_row(
        "SELECT decided_by, decided_at, fingerprint FROM folder_trust WHERE scope = ?1",
        params![scope],
        |r| {
            Ok(Record {
                by: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                at: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                tool: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            })
        },
    )
    .optional()
    .map(|r| r.filter(|r| r.tool == TOOL_CLAUDE))
    .map_err(|e| format!("bypass consent read: {e}"))
}

/// The record, read under the workspace's lock.
pub fn read(ws: &str) -> Result<Option<Record>, String> {
    with_record(ws, |r| r.cloned())
}

/// Run `f` on the record while holding the workspace's lock, so an "Ask
/// again" waits until `f` is done. A database error reads as no record
/// (fails safe: Claude asks in its terminal).
pub fn with_record<T>(ws: &str, f: impl FnOnce(Option<&Record>) -> T) -> Result<T, String> {
    if !valid_workspace_id(ws) {
        return Ok(f(None));
    }
    let lock = workspace_lock(ws);
    let _held = lock.lock();
    let rec = {
        let db = crate::db::shared();
        let conn = db.lock();
        read_in(&conn, ws)?
    };
    Ok(f(rec.as_ref()))
}

/// Record `by`'s accept for `ws` (Claude), now. Accepting again keeps one
/// record with the latest who and when.
pub fn accept(ws: &str, by: &str) -> Result<Record, String> {
    let Some(scope) = scope_of(ws) else {
        return Err(format!("not a workspace id: {ws:?}"));
    };
    let by = by.trim();
    if by.is_empty() {
        return Err("who accepted is required".into());
    }
    let rec = Record { by: by.chars().take(128).collect(), at: chrono::Utc::now().timestamp(), tool: TOOL_CLAUDE.into() };
    let lock = workspace_lock(ws);
    let _held = lock.lock();
    let db = crate::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO folder_trust (scope, decided_by, decided_at, fingerprint, updated_at) VALUES (?1, ?2, ?3, ?4, ?3) \
         ON CONFLICT(scope) DO UPDATE SET decided_by = excluded.decided_by, decided_at = excluded.decided_at, \
         fingerprint = excluded.fingerprint, updated_at = excluded.updated_at",
        params![scope, rec.by, rec.at, rec.tool],
    )
    .map_err(|e| format!("bypass consent write: {e}"))?;
    Ok(rec)
}

/// "Ask again": remove `ws`'s record under its lock. The record that was
/// there, if any.
pub fn remove(ws: &str) -> Result<Option<Record>, String> {
    let Some(scope) = scope_of(ws) else {
        return Ok(None);
    };
    let lock = workspace_lock(ws);
    let _held = lock.lock();
    let db = crate::db::shared();
    let conn = db.lock();
    let was = read_in(&conn, ws)?;
    conn.execute("DELETE FROM folder_trust WHERE scope = ?1", params![scope])
        .map_err(|e| format!("bypass consent remove: {e}"))?;
    Ok(was)
}

/// The program is Claude Code (`claude`, a path to it, `claude.exe`).
pub fn is_claude(program: Option<&str>) -> bool {
    let Some(p) = program.map(str::trim).filter(|p| !p.is_empty()) else {
        return false;
    };
    let base = Path::new(p).file_name().and_then(|s| s.to_str()).unwrap_or(p).to_ascii_lowercase();
    let base = base.strip_suffix(".exe").or_else(|| base.strip_suffix(".cmd")).unwrap_or(&base);
    base == TOOL_CLAUDE
}

/// Where the pair goes: right after the bypass flag (before any prompt
/// argument), or `None` when the argv doesn't run in bypass mode.
fn bypass_end(args: &[String]) -> Option<usize> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return None;
        }
        if a == "--dangerously-skip-permissions" || a == "--permission-mode=bypassPermissions" {
            return Some(i + 1);
        }
        if a == "--permission-mode" && args.get(i + 1).map(String::as_str) == Some("bypassPermissions") {
            return Some(i + 2);
        }
        i += 1;
    }
    None
}

/// The argv already names settings of its own (a person's preset): K2
/// adds nothing, so theirs is never overridden.
fn names_settings(args: &[String]) -> bool {
    args.iter().any(|a| a == SETTINGS_FLAG || a.starts_with("--settings="))
}

/// The workspace and the place in `args` the pair would go, before the
/// record is read: a Claude argv in bypass mode, of a valid workspace id,
/// with no settings of its own.
fn pair_slot<'a>(workspace_id: Option<&'a str>, program: Option<&str>, args: &[String]) -> Option<(&'a str, usize)> {
    let ws = workspace_id.map(str::trim).filter(|w| valid_workspace_id(w))?;
    if !is_claude(program) || names_settings(args) {
        return None;
    }
    Some((ws, bypass_end(args)?))
}

/// [`apply_to_spawn`]'s answer without changing anything: a spawn of
/// `program` with `args` (the exec argv, or the durable argv it was made
/// from) in `workspace_id` carries the pair while the accept stands. Read
/// under the workspace's lock; an unreadable store is `false`.
pub fn applies_to(workspace_id: Option<&str>, program: Option<&str>, args: &[String]) -> bool {
    pair_slot(workspace_id, program, args).is_some_and(|(ws, _)| matches!(with_record(ws, |r| r.is_some()), Ok(true)))
}

/// The spawn's one decision. For a Claude spawn in bypass mode of a
/// workspace whose accept stands, insert [`SETTINGS_FLAG`] and
/// [`SKIP_PROMPT_SETTINGS`] right after the bypass flag and return `true`.
/// Anything else (another tool, no bypass flag, no record, an argv with
/// settings of its own, an unreadable store) leaves `args` as they are.
/// The record is read under the workspace's lock. Callers add the pair to
/// the exec argv only, never to the durable argv a restart replays.
pub fn apply_to_spawn(workspace_id: Option<&str>, program: Option<&str>, args: &mut Vec<String>) -> bool {
    let Some((ws, at)) = pair_slot(workspace_id, program, args) else {
        return false;
    };
    match with_record(ws, |r| r.is_some()) {
        Ok(true) => {
            args.insert(at, SKIP_PROMPT_SETTINGS.to_string());
            args.insert(at, SETTINGS_FLAG.to_string());
            crate::log_debug!("[bypass-consent] workspace {ws}: accepted, the spawn carries {SETTINGS_FLAG}");
            true
        }
        Ok(false) => false,
        Err(e) => {
            crate::log_debug!("[bypass-consent] workspace {ws}: the record can't be read ({e}); Claude asks in its terminal");
            false
        }
    }
}

#[cfg(test)]
#[path = "bypass_consent_tests.rs"]
mod tests;
