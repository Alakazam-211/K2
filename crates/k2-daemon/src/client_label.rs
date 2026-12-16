//! Client labels on `/cli/sessions/v2/spawn` (0.47.5).
//!
//! The Companion names an extra chat by its own counter: `agent_name: "1"`,
//! `"2"`, ... with an agent CLI command. Before this, such a session ran
//! under the bare label: no `tab-*` key, so no sidecar handle, no pane
//! group, no Thread address, and `k2 whoami` inside it could not name
//! itself. Worse, the phone then sent to `<ws>/1`, and an all-digit handle
//! is always a sidecar NUMBER: another, older sidecar of that workspace.
//!
//! Now such a spawn is a sidecar like any other (`v2_spawn::spawn_plain_label`):
//! a fresh `tab-<pane group>` key, the next free number (sleeping sidecars'
//! numbers stay taken), its identity env, and the CLI sidecar row columns
//! (`created_by`, the codex / hermes adoption watch). The label only maps,
//! per workspace, to that key for the client's OWN later calls (attach,
//! wake, close); it is never a Thread address. The map holds live
//! sessions only: it forgets a key when its session closes or exits, and a
//! later spawn with the label reuses the session only while it is live and
//! runs the same CLI.
//!
//! The label is also in the session's k2-ptyd meta ([`META_KEY`]), so a
//! daemon restart that adopts the session maps the label again.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;

/// `/boot-status` `features` key: a v2/spawn under a plain label answers
/// with the sidecar's real `agentName` (`tab-<pane group>`), its `address`
/// (`<ws>/<n>`) and the `label` the client sent.
pub const FEATURE: &str = "sidecarSpawnAddress";

/// The k2-ptyd meta key that carries the label across an adoption.
pub const META_KEY: &str = "client_label";

/// The longest label taken.
const LABEL_MAX: usize = 64;

/// `(project_id, label)` → the live session's `v2_session_map` key.
static LABELS: LazyLock<Mutex<HashMap<(String, String), String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Striped locks over `(project_id, label)`: two spawns of one label never
/// both start a sidecar. A fixed set, so no caller's labels can grow it.
const STRIPES: usize = 64;
static LOCKS: LazyLock<[Mutex<()>; STRIPES]> = LazyLock::new(|| std::array::from_fn(|_| Mutex::new(())));

/// True when `agent_name` is a client's own label for a session in the
/// workspace `project_id`, not one of K2's own session keys: never the
/// workspace's main chat (`== project_id`), any UUID, `tab-*`, `api-*`,
/// `remote-shell-*`, a `k2 terminal spawn` key (`terminal-*`, and the
/// `k2-spawn-*` shape), a heartbeat
/// (`<pid>:hb:<name>`) or a legacy `<pid>:<agent>` key. A label is 1–64 of
/// `A-Z a-z 0-9 . _ -`.
pub fn is_client_label(agent_name: &str, project_id: &str) -> bool {
    let n = agent_name;
    if n.is_empty() || n.len() > LABEL_MAX || n == project_id {
        return false;
    }
    if !n.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        // `:` (heartbeats, legacy `<pid>:<agent>`), `/`, spaces.
        return false;
    }
    if k2_core::workspace_session_handles::is_uuid_shape(n)
        || k2_core::workspace_session_handles::is_tab_agent_name(n)
        || k2_core::workspace_session_handles::is_api_agent_name(n)
        || k2_core::workspace_session_handles::is_remote_shell_agent_name(n)
        || n.starts_with(crate::terminal_spawn_once::SPAWN_KEY_PREFIX)
        || n.starts_with("k2-spawn-")
    {
        return false;
    }
    true
}

/// Hold the label's lock (its stripe) for one spawn.
pub(crate) fn lock(project_id: &str, label: &str) -> parking_lot::MutexGuard<'static, ()> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (project_id, label).hash(&mut h);
    LOCKS[(h.finish() as usize) % STRIPES].lock()
}

/// The key the label maps to while its session is live; a mapping whose
/// session is gone is dropped here.
pub fn live_key(project_id: &str, label: &str) -> Option<(String, Arc<k2_core::terminal::DaemonPtySession>)> {
    let k = (project_id.to_string(), label.to_string());
    let key = LABELS.lock().get(&k).cloned()?;
    match crate::v2_session_map::lookup_by_agent_name(&key).filter(|s| s.is_child_alive()) {
        Some(s) => Some((key, s)),
        None => {
            let mut map = LABELS.lock();
            if map.get(&k) == Some(&key) {
                map.remove(&k);
            }
            None
        }
    }
}

/// Map `label` in `project_id` to the session key `key`.
pub fn record(project_id: &str, label: &str, key: &str) {
    if project_id.is_empty() || label.is_empty() || key.is_empty() {
        return;
    }
    LABELS.lock().insert((project_id.to_string(), label.to_string()), key.to_string());
}

/// Forget every label that maps to `key` (its session closed or exited:
/// `v2_session_map::unregister`, the one chokepoint for both).
pub fn forget_key(key: &str) {
    LABELS.lock().retain(|_, v| v != key);
}

/// The key a close names: its own key, or a label's live key. With no
/// workspace (`project_id` `None`), a label counts only when exactly one
/// workspace has it live.
pub fn resolve_for_close(agent_name: &str, project_id: Option<&str>) -> Option<String> {
    if crate::v2_session_map::lookup_by_agent_name(agent_name).is_some() {
        return None;
    }
    match project_id {
        Some(pid) => live_key(pid, agent_name).map(|(k, _)| k),
        None => {
            let mapped: Vec<String> = LABELS
                .lock()
                .iter()
                .filter(|((_, l), _)| l == agent_name)
                .map(|(_, k)| k.clone())
                .collect();
            // Only live ones: a dead key never makes a label ambiguous.
            let matches: Vec<String> = mapped
                .into_iter()
                .filter(|k| crate::v2_session_map::lookup_by_agent_name(k).is_some_and(|s| s.is_child_alive()))
                .collect();
            match matches.as_slice() {
                [one] => Some(one.clone()),
                _ => None,
            }
        }
    }
}

/// `tab-*` key → the label it is being spawned for, while that spawn
/// runs (the spawn writes it into the k2-ptyd meta).
static PENDING: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Note that `key` is being spawned for `label` until the guard drops.
pub(crate) fn spawning(key: &str, label: &str) -> PendingGuard {
    PENDING.lock().insert(key.to_string(), label.to_string());
    PendingGuard(key.to_string())
}

/// Clears a [`spawning`] note.
pub(crate) struct PendingGuard(String);

impl Drop for PendingGuard {
    fn drop(&mut self) {
        PENDING.lock().remove(&self.0);
    }
}

/// The label `key` is being spawned for, if any.
pub fn pending(key: &str) -> Option<String> {
    PENDING.lock().get(key).cloned()
}

/// A v2/close body that names a client label: the label's live key in its
/// place (the body's `cwd` names the workspace; without one, a label
/// counts only when one workspace has it live). The Member floor
/// (`session_origin::body_session_gate`) then judges the real session.
pub fn resolve_close_body(v: &mut serde_json::Value) {
    let Some(name) = v.get("agent_name").and_then(serde_json::Value::as_str).map(str::to_string) else {
        return;
    };
    let project = v
        .get("cwd")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .and_then(|cwd| k2_core::db::read(|conn| k2_core::workspace::agent_identity::resolve_project_id(conn, cwd)));
    if let Some(key) = resolve_for_close(&name, project.as_deref()) {
        v["agent_name"] = serde_json::Value::String(key);
    }
}

/// Re-map an adopted session's label (k2-ptyd meta) after a daemon restart.
pub fn note_adopted(meta: &serde_json::Value, key: &str) {
    let label = meta.get(META_KEY).and_then(serde_json::Value::as_str).unwrap_or("");
    let workspace = meta.get("workspace_uuid").and_then(serde_json::Value::as_str).unwrap_or("");
    if !label.is_empty() && is_client_label(label, workspace) {
        record(workspace, label, key);
    }
}

#[cfg(all(test, unix))]
pub(crate) fn mapped(project_id: &str, label: &str) -> Option<String> {
    LABELS.lock().get(&(project_id.to_string(), label.to_string())).cloned()
}
