//! Who chose how a workspace's agent runs (Steward M1, 2026-12-04).
//!
//! An agent picks its own harness and preset (audit 2b-3, 2b-4, 2b-8:
//! `default_agent`, a chat's provider, `harness`, `freshProvider`). Presets
//! are server-wide, and a preset's env counts as the owner's choice, so its
//! `k2v://` references resolve with no grant (R8). Without this record an
//! agent could pick another workspace's preset and be handed its secrets.
//!
//! So each such choice is recorded with who made it: an agent passport
//! (the request's principal, [`crate::caller_workspace::request_principal`],
//! or a sidecar caller's passport) marks the workspace; a person's choice
//! clears the mark. While a workspace is marked, its spawns treat the
//! preset env as the agent's own (`env_owner_set = false`): every `k2v://`
//! in it needs a grant the agent already holds.
//!
//! Kept in `<K2 home>/agent-runtime-choices.json` (workspace ids), written
//! only when the mark changes, atomically (temp file then rename) and
//! owner-only (0600). An unreadable record fails closed: every workspace
//! reads as agent-chosen.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

const FILE: &str = "agent-runtime-choices.json";

fn file() -> PathBuf {
    k2_core::paths::k2_home().join(FILE)
}

/// `None` when the record exists but can't be read (fail closed).
fn read() -> Option<BTreeSet<String>> {
    let raw = match std::fs::read_to_string(file()) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(BTreeSet::new()),
        Err(e) => {
            k2_core::log_debug!("[agent-runtime-choice] unreadable record: {e}");
            return None;
        }
    };
    match serde_json::from_str::<BTreeSet<String>>(&raw) {
        Ok(set) => Some(set),
        Err(e) => {
            k2_core::log_debug!("[agent-runtime-choice] malformed record: {e}");
            None
        }
    }
}

/// Record who made `workspace_id`'s latest runtime choice. An unreadable
/// record is never overwritten (that would drop other workspaces' marks
/// and read them as the person's): it stays failing closed.
pub fn set(workspace_id: &str, by_agent: bool) -> Result<(), String> {
    if workspace_id.is_empty() {
        return Err("no workspace".into());
    }
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let Some(mut set) = read() else {
        return Err(format!("{FILE} can't be read"));
    };
    let changed = if by_agent { set.insert(workspace_id.to_string()) } else { set.remove(workspace_id) };
    if !changed {
        return Ok(());
    }
    let body = serde_json::to_string(&set).map_err(|e| e.to_string())?;
    // Temp file then rename, 0600 from the first byte (owner-only).
    k2_core::fs_atomic::atomic_write_private(&file(), body.as_bytes()).map_err(|e| format!("write {FILE}: {e}"))
}

/// Whether the current request is an agent passport's (else a person's).
pub fn by_agent_now() -> bool {
    crate::caller_workspace::request_principal().is_some()
}

/// Before a runtime choice is applied: an agent's is recorded first, and
/// refused when it can't be (applied unmarked it would read as the
/// person's and unlock the preset's secrets; Steward 2026-12-05). A
/// person's needs nothing here.
pub fn mark_before(workspace_id: &str, by_agent: bool) -> Result<(), String> {
    if by_agent {
        set(workspace_id, true)
    } else {
        Ok(())
    }
}

/// After a person's runtime choice is applied: the agent's mark goes. A
/// failure only leaves the mark (fail-safe: the preset stays the agent's).
pub fn clear_after(workspace_id: &str, by_agent: bool) {
    if by_agent {
        return;
    }
    if let Err(e) = set(workspace_id, false) {
        k2_core::log_debug!("[agent-runtime-choice] clear failed: {e}");
    }
}

/// The id of the workspace at `path`, if registered.
pub fn id_of_path(path: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace::agent_identity::resolve_project_id(&conn, path)
}

/// The refusal for a choice [`mark_before`] couldn't record.
pub fn not_recorded(e: &str) -> crate::cli_response::CliResponse {
    crate::cli_response::CliResponse {
        status: "503 Service Unavailable",
        content_type: "application/json",
        body: serde_json::json!({
            "error": {
                "code": "agent_choice_not_recorded",
                "hint": format!("{} couldn't record that an agent made this choice, so nothing changed ({e}); try again, or a person makes the change", k2_core::brand::PRODUCT_NAME),
            }
        })
        .to_string(),
    }
}

/// Whether a person (not an agent) made `workspace_id`'s runtime choice,
/// so its preset env may count as owner-set.
pub fn owner_chose(workspace_id: &str) -> bool {
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    read().is_some_and(|set| !set.contains(workspace_id))
}

/// The part of a spawn's `env` that counts as the owner's (R8): all of it
/// when the caller says it is owner-set (a preset's env) and a person made
/// the workspace's runtime choice; none otherwise.
pub fn owner_env(
    workspace_id: &str,
    env_owner_set: bool,
    env: &std::collections::HashMap<String, String>,
) -> std::collections::HashMap<String, String> {
    if env_owner_set && owner_chose(workspace_id) {
        env.clone()
    } else {
        std::collections::HashMap::new()
    }
}

#[cfg(test)]
#[path = "agent_runtime_choice_tests.rs"]
mod tests;
