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

/// Record who made `workspace_id`'s latest runtime choice.
pub fn set(workspace_id: &str, by_agent: bool) {
    if workspace_id.is_empty() {
        return;
    }
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    // A malformed record is replaced by what is known now: this mark.
    let mut set = read().unwrap_or_default();
    let changed = if by_agent { set.insert(workspace_id.to_string()) } else { set.remove(workspace_id) };
    if !changed {
        return;
    }
    let body = serde_json::to_string(&set).unwrap_or_else(|_| "[]".into());
    // Temp file then rename, 0600 from the first byte (owner-only).
    if let Err(e) = k2_core::fs_atomic::atomic_write_private(&file(), body.as_bytes()) {
        k2_core::log_debug!("[agent-runtime-choice] write failed: {e}");
    }
}

/// The current request's choice for `workspace_id`: an agent passport's
/// when the request carries one, else a person's.
pub fn note(workspace_id: &str) {
    set(workspace_id, crate::caller_workspace::request_principal().is_some());
}

/// [`note`] for a workspace named by folder.
pub fn note_path(path: &str) {
    let id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, path)
    };
    if let Some(id) = id {
        note(&id);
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
