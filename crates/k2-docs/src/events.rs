//! Events emitted by `k2-docs` and `board_file` for the daemon's session bus.
//!
//! The wire JSON matches the corresponding `SessionEvent` variants in
//! `k2-daemon` field for field. `emit` publishes both to an internal broadcast
//! channel (used by unit tests inside `k2-docs`) and to the installed
//! [`crate::host_bridge::DocsHost`] (which forwards to `k2-daemon`'s session
//! event bus).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Serialize;
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DocsEvent {
    DocCoresChanged {
        cores: BTreeMap<String, bool>,
        core: String,
        on: bool,
        by: String,
    },
    BoardFileChanged {
        workspace: String,
        rel: String,
        hash: String,
        by: String,
    },
    DocStructureChanged {
        #[serde(rename = "projectId")]
        project_id: String,
        workspace: Option<String>,
        rel: String,
        change: String,
        version: Option<u64>,
        seq: Option<u64>,
        thread: Option<String>,
    },
    DocConflictCopy {
        #[serde(rename = "projectId")]
        project_id: String,
        workspace: String,
        rel: String,
        current: u64,
        kept: u64,
        copy: Option<String>,
        text: String,
    },
    DocVersionChanged {
        #[serde(rename = "projectId")]
        project_id: String,
        workspace: String,
        rel: String,
        version: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    OpenDoc {
        person: String,
        #[serde(rename = "projectId")]
        project_id: String,
        workspace: String,
        rel: String,
        by: String,
        #[serde(rename = "byName")]
        by_name: String,
        focus: bool,
    },
}

fn channel() -> &'static broadcast::Sender<DocsEvent> {
    static TX: OnceLock<broadcast::Sender<DocsEvent>> = OnceLock::new();
    TX.get_or_init(|| broadcast::channel(256).0)
}

/// Subscribe to `DocsEvent` emissions inside `k2-docs` (used by unit tests).
pub fn subscribe() -> broadcast::Receiver<DocsEvent> {
    channel().subscribe()
}

/// Emit a docs/board event locally and forward it to the daemon host bridge.
pub fn emit(event: DocsEvent) {
    let _ = channel().send(event.clone());
    crate::host_bridge::host().emit_event(event);
}

/// Notify the daemon's FS watcher bus that these absolute paths changed.
pub fn emit_fs_changed(paths: Vec<String>) {
    crate::host_bridge::host().emit_fs_changed(paths);
}
