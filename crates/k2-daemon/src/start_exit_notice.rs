//! A Claude session that stops at start is told on its Thread (plan 4b v6,
//! "a managed policy wins").
//!
//! Claude Code can exit right after it starts: an organisation's managed
//! settings that don't allow bypass-permissions mode, a settings error, a
//! missing login. Its own words are on its screen; nobody may be looking
//! at the terminal. When a Claude session exits with a failing code within
//! [`START_WINDOW`] of its start, K2 posts one system row on that agent's
//! Thread: "Claude stopped at start.", with "Open its terminal".
//!
//! **The row never quotes the terminal.** A Voice & Chat only login reads
//! Threads but no terminal, so what was on the screen stays there: nothing
//! here is given the session, only its id.
//!
//! Only the bypass case is watched: a session K2 started with `--settings
//! <const>` (plan v6: "A managed policy that disallows bypass mode wins").
//! The spawn itself says so: it hands the exit observer the workspace whose
//! accept put the pair on ([`Watch::for_spawn`]), so a session is watched
//! exactly when it carries the pair. Any other Claude session, and a clean
//! exit (code 0), a session K2 ended (a signal, no code), a heartbeat lane
//! (it has its own failure notice), an API session and a one-shot `--print`
//! run post nothing. Hooked from [`crate::v2_spawn::spawn_child_exit_observer`],
//! the one child-exit observer every terminal session has.

use std::time::{Duration, Instant};

use k2_core::llm_accounts::Tool;
use k2_core::overlay::SystemNotice;
use k2_core::session::SessionId;

/// An exit this soon after the start is a stop at start.
pub const START_WINDOW: Duration = Duration::from_secs(30);
/// The notice's code (thread-system-notice-v1).
pub const NOTICE_CODE: &str = "agent.stopped_at_start";

/// A session watched for a stop at start: when it started, its tool and the
/// workspace whose accept it started under.
#[derive(Debug, Clone)]
pub struct Watch {
    started: Instant,
    tool: Tool,
    workspace: String,
}

impl Watch {
    /// Watch a session that starts now. `bypass_workspace` is the spawn's own
    /// answer: the workspace whose accept put the pair on this Claude, or
    /// `None` when the spawn carries none. Not a heartbeat lane
    /// (`<ws>:hb:<name>`, which has its own failure notice), not an API
    /// session (`api-…`), not a one-shot `--print` run.
    pub fn for_spawn(agent_name: &str, bypass_workspace: Option<&str>, args: &[String]) -> Option<Watch> {
        let workspace = bypass_workspace?;
        if agent_name.contains(":hb:") || agent_name.starts_with("api-") || args.iter().any(|a| a == "--print" || a == "-p") {
            return None;
        }
        // The pair goes on Claude only (`bypass_consent::apply_to_spawn`).
        Some(Watch { started: Instant::now(), tool: Tool::Claude, workspace: workspace.to_string() })
    }

    /// This exit is a stop at start: a failing code within the window.
    pub fn stopped_at_start(&self, code: Option<i32>, now: Instant) -> bool {
        matches!(code, Some(c) if c != 0) && now.saturating_duration_since(self.started) <= START_WINDOW
    }
}

/// The row's words, the same for every reader.
pub fn notice_text(tool: Tool) -> String {
    format!("{} stopped at start.", tool.display())
}

/// The Thread the session's agent reads: a sidecar's own, else the
/// workspace's. Asked while the session is still in the live map.
fn thread_of(workspace: &str, session_id: SessionId) -> String {
    crate::cell_identity::sidecar_thread_addr(workspace, &session_id.to_string()).unwrap_or_else(|| crate::compute_routes::ws_handle(workspace))
}

/// The observer's hook at a child exit (before the session leaves the live
/// map). A stop at start posts the row off the observer's task.
pub fn on_child_exit(agent_name: &str, session_id: SessionId, code: Option<i32>, watch: &Watch) {
    if !watch.stopped_at_start(code, Instant::now()) {
        return;
    }
    let addr = thread_of(&watch.workspace, session_id);
    let tool = watch.tool;
    let name = agent_name.to_string();
    let spawned = std::thread::Builder::new().name("start-exit-notice".into()).spawn(move || {
        let notice = SystemNotice::info(NOTICE_CODE).with_open_terminal(&addr);
        match crate::overlay_routes::post_k2_note(&addr, &notice_text(tool), "thread", notice) {
            Ok(_) => k2_core::log_debug!("[start-exit] {name} stopped at start (code {code:?}); told {addr}'s Thread"),
            Err(e) => k2_core::log_debug!("[start-exit] {name} stopped at start (code {code:?}); couldn't tell {addr}'s Thread: {e}"),
        }
    });
    if let Err(e) = spawned {
        k2_core::log_debug!("[start-exit] notice thread not started: {e}");
    }
}

#[cfg(test)]
#[path = "start_exit_notice_tests.rs"]
mod tests;
