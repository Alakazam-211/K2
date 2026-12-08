//! `k2 terminal spawn` runs its command exactly once (0.47.1).
//!
//! `/cli/terminal/spawn` mints a fresh map key for every spawn,
//! `terminal-<agent>-<8 hex>` (`terminal_routes::terminal_slot_key`): that
//! key is the spawn's id. Only the spawn route ever starts a process under
//! it. Every other door that names it later (a restored or reopened tab, a
//! second window, a client reconnecting, `v2/refresh`) can only attach to
//! the live process. Once that process has ended, the key refuses with 409
//! `spawn_already_ran` and nothing runs: no respawn from the saved
//! `workspace_tab_sessions` row, no fresh shell, no re-run of the command
//! the client still holds. The rule is the key's shape, so it holds across
//! daemon restarts and for every client, with nothing stored per client.
//!
//! The spawn also puts one tab for it in the target workspace's saved
//! layout (attach-only: the tab carries the key, never the command), so
//! every window and a headless daemon agree on one tab in the right
//! workspace. Before 0.47.1 each open window's renderer made its own tab
//! from the `cli:terminal-spawn` event, holding the command, in whichever
//! workspace that window showed; each such tab started the command again.

use std::collections::HashSet;
use std::sync::LazyLock;

use parking_lot::Mutex;

use crate::awareness_ws::HandlerResult;

/// The key prefix only `/cli/terminal/spawn` and `spawn-background` mint.
pub const SPAWN_KEY_PREFIX: &str = "terminal-";

/// The error code a finished spawn's key answers with.
pub const ALREADY_RAN: &str = "spawn_already_ran";

/// Whether `agent_name` is a `k2 terminal spawn` key.
pub fn is_spawn_key(agent_name: &str) -> bool {
    agent_name.starts_with(SPAWN_KEY_PREFIX) && agent_name.len() > SPAWN_KEY_PREFIX.len()
}

/// Keys the spawn route is starting right now. A key here may run once,
/// through the find-or-spawn door (the `--sandbox` path goes through
/// `v2_spawn::spawn_session`); taking the permit spends it.
static FIRST_RUN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// The spawn route's one permit for its new key. Dropping it withdraws an
/// unspent permit, so a failed spawn leaves nothing that could run later.
pub struct FirstRunPermit {
    key: String,
}

impl FirstRunPermit {
    pub fn grant(key: &str) -> Self {
        FIRST_RUN.lock().insert(key.to_string());
        Self { key: key.to_string() }
    }
}

impl Drop for FirstRunPermit {
    fn drop(&mut self) {
        FIRST_RUN.lock().remove(&self.key);
    }
}

fn take_first_run(key: &str) -> bool {
    FIRST_RUN.lock().remove(key)
}

/// What a find-or-spawn request for `agent_name` may do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// Not a spawn key: the ordinary find-or-spawn rules apply.
    NotSpawnKey,
    /// The spawn route's own first run of this key.
    FirstRun,
    /// The key's process is running: attach to it, as its program (never
    /// evict it, never start another under the key).
    AttachLive(Option<String>),
    /// The key's process already ran and ended: refuse.
    AlreadyRan,
}

/// The rule, pure. `live_program`: `Some(program)` when a live child holds
/// the key. `first_run`: the spawn route's permit was there to take.
pub fn decide(agent_name: &str, live_program: Option<Option<String>>, first_run: bool) -> Gate {
    if !is_spawn_key(agent_name) {
        return Gate::NotSpawnKey;
    }
    match live_program {
        Some(program) => Gate::AttachLive(program),
        None if first_run => Gate::FirstRun,
        None => Gate::AlreadyRan,
    }
}

/// [`decide`] against the live map and the permits. Takes the permit only
/// when nothing live holds the key.
pub fn gate(agent_name: &str) -> Gate {
    if !is_spawn_key(agent_name) {
        return Gate::NotSpawnKey;
    }
    let live = crate::v2_session_map::lookup_by_agent_name(agent_name)
        .filter(|s| s.is_child_alive())
        .map(|s| s.program.clone());
    let first_run = live.is_none() && take_first_run(agent_name);
    decide(agent_name, live, first_run)
}

/// The 409 for a finished spawn's key. The pane shows `message`.
pub fn already_ran(agent_name: &str) -> HandlerResult {
    k2_core::log_debug!(
        "[terminal-spawn] refusing to run agent={agent_name} again: its command already ran (run once)"
    );
    HandlerResult {
        status: "409 Conflict",
        body: serde_json::json!({
            "error": ALREADY_RAN,
            "agent_name": agent_name,
            "message": "This command already ran, and it won't run again. Close this tab, or start it again with a new spawn.",
        })
        .to_string(),
    }
}

/// The saved-layout tab for a spawn: attach-only (`attachAgentName` is the
/// spawn key; no command), titled, in the `serializeTab` shape.
pub fn layout_tab(pane_group_id: &str, spawn_key: &str, title: &str, title_locked: bool, program: Option<&str>) -> serde_json::Value {
    let mut item = serde_json::json!({
        "id": format!("item-{pane_group_id}"),
        "type": "terminal",
        "paneGroupId": pane_group_id,
        "attachAgentName": spawn_key,
    });
    if let Some(p) = program.map(str::trim).filter(|p| !p.is_empty()) {
        item["commandHint"] = serde_json::Value::String(p.rsplit('/').next().unwrap_or(p).to_string());
    }
    let mut pgs = serde_json::Map::new();
    pgs.insert(
        pane_group_id.to_string(),
        serde_json::json!({ "id": pane_group_id, "items": [item], "activeItemIndex": 0 }),
    );
    serde_json::json!({
        "id": k2_core::sidecar::adopted_tab_id(pane_group_id),
        "title": title,
        "mosaicTree": pane_group_id,
        "paneGroups": serde_json::Value::Object(pgs),
        "locked": title_locked,
    })
}

/// The tab's title: the caller's `--title`, else the command (shortened).
pub fn tab_title(title: Option<&str>, command: Option<&str>) -> (String, bool) {
    if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
        return (t.to_string(), true);
    }
    let c = command.map(str::trim).filter(|c| !c.is_empty()).unwrap_or("Terminal");
    let short: String = c.chars().take(60).collect();
    let short = if c.chars().count() > 60 { format!("{short}…") } else { short };
    (short, false)
}

/// Where the spawn's tab went, for the route's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabPlaced {
    /// Added to this workspace's saved layout (every window shows it).
    Added { project_id: String },
    /// Already in the layout.
    AlreadyThere { project_id: String },
    /// The session belongs to no registered workspace, or the workspace
    /// has no layout row: no tab (the session still runs).
    NotPlaced(String),
}

/// Put the spawn's one tab in workspace `project_id`'s saved layout and
/// tell every client (TabOrderChanged → windows refetch; the title is the
/// daemon's, locked when the caller named it).
pub fn place_tab(
    project_id: Option<&str>,
    pane_group_id: &str,
    spawn_key: &str,
    title: Option<&str>,
    command: Option<&str>,
    program: Option<&str>,
) -> TabPlaced {
    let Some(project_id) = project_id.filter(|p| !p.is_empty()) else {
        return TabPlaced::NotPlaced("the session's folder is no registered workspace".into());
    };
    let (title, locked) = tab_title(title, command);
    let tab = layout_tab(pane_group_id, spawn_key, &title, locked, program);
    let workspace_path = k2_core::workspace_compose_history::project_path_for_id(project_id).unwrap_or_default();
    let placed = match k2_core::sidecar::ensure_layout_tab_json(project_id, pane_group_id, tab) {
        Ok(k2_core::sidecar::LayoutWrite::Wrote { workspace_id, revision }) => {
            let _ = crate::session_events::emit(crate::session_events::SessionEvent::TabOrderChanged {
                workspace_path: workspace_path.clone(),
                project: project_id.to_string(),
                workspace: workspace_id,
                revision,
            });
            TabPlaced::Added { project_id: project_id.to_string() }
        }
        Ok(k2_core::sidecar::LayoutWrite::Unchanged { .. }) => TabPlaced::AlreadyThere { project_id: project_id.to_string() },
        Ok(k2_core::sidecar::LayoutWrite::NoWorkspace) => {
            return TabPlaced::NotPlaced("the workspace has no layout row".into());
        }
        Err(e) => {
            k2_core::log_debug!("[terminal-spawn] layout write failed pg={pane_group_id}: {e}");
            return TabPlaced::NotPlaced(format!("layout write failed: {e}"));
        }
    };
    let tab_id = k2_core::sidecar::adopted_tab_id(pane_group_id);
    match k2_core::db_ops::tab_title_set(project_id, &tab_id, &title, locked) {
        Ok(()) => {
            let _ = crate::session_events::emit(crate::session_events::SessionEvent::TabTitleChanged {
                workspace_path,
                project: project_id.to_string(),
                tab_id,
                title,
                locked,
            });
        }
        Err(e) => k2_core::log_debug!("[terminal-spawn] tab title write failed pg={pane_group_id}: {e}"),
    }
    placed
}

#[cfg(test)]
#[path = "terminal_spawn_once_tests.rs"]
mod tests;
