//! Which `launch:` block a workspace's main session starts with.
//!
//! The block lives in the role file. A sidecar or a heartbeat that wakes the
//! main session starts it with the block the main session last started with
//! when a person, or it itself, started it; an edit made since applies when
//! one of them next starts it. Everyone else starts it with the block as it is
//! now. Nothing waits and nothing is refused.
//!
//! [`started`] keeps that block, also "no block", in `<K2 home>/agent-launch-blocks.json` (owner-only, written only
//! when it changes), when a person or the main session itself starts it.
//! Nothing recorded yet: the block as it is now starts, and anyone else's
//! start records nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use k2_core::log_debug;
use k2_core::workspace::launch_profile::{load_launch_profile, resolve_cwd_inside, LaunchProfile};
use serde::{Deserialize, Serialize};

static LOCK: Mutex<()> = Mutex::new(());
const FILE: &str = "agent-launch-blocks.json";

/// What the main session last started with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Last {
    /// `None`: the role file had no `launch:` block.
    block: Option<LaunchProfile>,
}

fn file() -> PathBuf {
    k2_core::paths::k2_home().join(FILE)
}

fn read() -> BTreeMap<String, Last> {
    match std::fs::read_to_string(file()) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|e| {
            log_debug!("[role-launch] malformed record: {e}");
            BTreeMap::new()
        }),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                log_debug!("[role-launch] unreadable record: {e}");
            }
            BTreeMap::new()
        }
    }
}

fn recorded(workspace_id: &str) -> Option<Last> {
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    read().remove(workspace_id)
}

/// Which session of an agent asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    /// A person: the owner, or a signed-in login.
    Person,
    /// K2's own work, or a request that names nobody.
    Server,
    /// This workspace's main session.
    Main,
    /// Another session of this workspace: a sidecar, a heartbeat, or one
    /// that can't be told.
    OtherSession,
    /// Another workspace's agent.
    OtherWorkspace,
}

/// Who the current request is, for `workspace_id`.
pub fn asker(workspace_id: &str) -> Asker {
    let Some(p) = crate::caller_workspace::request_principal() else {
        return if crate::session_origin::request_opener().is_some() { Asker::Person } else { Asker::Server };
    };
    if p.workspace_uuid.trim() != workspace_id {
        return Asker::OtherWorkspace;
    }
    let key = crate::workspace_roster::map_key_for_session(crate::caller_workspace::request_session().as_deref());
    if key.as_deref() == Some(workspace_id) {
        Asker::Main
    } else {
        Asker::OtherSession
    }
}

/// What one start of the main session uses.
#[derive(Debug, Clone)]
pub struct Start {
    pub profile: LaunchProfile,
    /// The role file has another block now, which isn't used yet.
    pub held_back: bool,
    /// The block's `cwd:` isn't used ([`inside_project`]).
    pub cwd_left_out: bool,
}

/// A fenced agent starts inside its project: a block's `cwd:` counts when it
/// resolves to a folder there, links followed. Anything else isn't used, and
/// the agent starts in its project folder.
fn inside_project(workspace_id: &str, project_path: &str, mut profile: LaunchProfile, held_back: bool) -> Start {
    let mut cwd_left_out = false;
    if profile.cwd.is_some() && crate::agent_isolation::is_fenced(workspace_id) {
        let inside = resolve_cwd_inside(Path::new(project_path), profile.cwd.as_deref());
        cwd_left_out = inside.is_err();
        profile.cwd = inside.ok().map(|d| d.to_string_lossy().into_owned());
    }
    Start { profile, held_back, cwd_left_out }
}

/// The launch profile to start `workspace_id`'s main session with: the role
/// file's block, else the workspace's preset. The one door for a role file's
/// `launch:` block in this crate.
pub fn for_start(workspace_id: &str, project_path: &str, agent_name: &str) -> Result<Start, String> {
    let now = load_launch_profile(project_path, agent_name);
    if asker(workspace_id) == Asker::OtherSession {
        if let Some(last) = recorded(workspace_id) {
            if now.as_ref().ok() != Some(&last.block) {
                let profile = last.block.unwrap_or_else(|| preset(project_path));
                return Ok(inside_project(workspace_id, project_path, profile, true));
            }
        }
    }
    let profile = now.map_err(|e| format!("launch profile parse failed: {e}"))?.unwrap_or_else(|| preset(project_path));
    Ok(inside_project(workspace_id, project_path, profile, false))
}

fn preset(project_path: &str) -> LaunchProfile {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace::agent_resolve::resolve_agent_command(&conn, project_path).to_launch_profile()
}

/// After a fresh start of `workspace_id`'s main session, by any door: record
/// the role file's block as it is now, when a person or the main session
/// asked; anyone else's start records nothing. `true`: the block isn't the
/// one of the last record.
pub fn started(workspace_id: &str, project_path: &str) -> bool {
    let Some(agent) = k2_core::workspace::agent_identity::resolve_agent_name(project_path) else { return false };
    let Ok(now) = load_launch_profile(project_path, &agent) else { return false };
    let now = Last { block: now };
    let may_record = matches!(asker(workspace_id), Asker::Person | Asker::Main);
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = read();
    let before = all.get(workspace_id);
    if before == Some(&now) {
        return false;
    }
    let changed = before.is_some();
    if !may_record {
        return changed;
    }
    all.insert(workspace_id.to_string(), now);
    let body = serde_json::to_string(&all).unwrap_or_default();
    if let Err(e) = k2_core::fs_atomic::atomic_write_private(&file(), body.as_bytes()) {
        log_debug!("[role-launch] {FILE} not written: {e}");
    }
    changed
}

/// What the Thread and the log say when the block's folder isn't used.
pub const CWD_WORDS: &str = "The role file's launch block names a folder outside this agent's project. Its folder fence is on, so it started in its project folder instead. Name a folder inside the project, or take the line out.";

/// What the Thread and the log say when a changed block wasn't used.
pub const HELD_BACK_WORDS: &str = "The launch block in this agent's role file changed since its main session last started. A sidecar or heartbeat woke it, so it started with the one from before. The new one applies when the main session or a person next starts it.";

#[cfg(test)]
#[path = "role_launch_tests.rs"]
mod tests;
