//! A Claude session that stops at start says why on its Thread (plan 4b
//! v6, "a managed policy wins").
//!
//! Claude Code can exit right after it starts: an organisation's managed
//! settings that don't allow bypass-permissions mode, a settings error, a
//! missing login. Its own words are on its screen; nobody may be looking
//! at the terminal. When a Claude session exits with a failing code within
//! [`START_WINDOW`] of its start, K2 posts one system row on that agent's
//! Thread: "Claude stopped at start: <its last screen lines>", bounded
//! ([`MAX_LINES`], [`MAX_CHARS`]) and plain, with "Open its terminal".
//!
//! Only the bypass case is watched: a session of a workspace whose accept
//! stands, which K2 starts with `--settings <const>` (plan v6: "A managed
//! policy that disallows bypass mode wins … When Claude exits at start,
//! its exit message reaches the Thread"). Any other Claude session, and a
//! clean exit (code 0), a session K2 ended (a signal, no code), a
//! heartbeat lane (it has its own failure notice), an API session and a
//! one-shot `--print` run post nothing. Hooked from [`crate::v2_spawn::spawn_child_exit_observer`],
//! the one child-exit observer every terminal session has.

use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::llm_accounts::Tool;
use k2_core::overlay::SystemNotice;
use k2_core::terminal::DaemonPtySession;

/// An exit this soon after the start is a stop at start.
pub const START_WINDOW: Duration = Duration::from_secs(30);
/// The most screen lines quoted.
pub const MAX_LINES: usize = 6;
/// The most characters quoted.
pub const MAX_CHARS: usize = 400;
/// The notice's code (thread-system-notice-v1).
pub const NOTICE_CODE: &str = "agent.stopped_at_start";
/// How long after the exit the screen is read (the last output lands).
const SETTLE: Duration = Duration::from_millis(300);

/// A session watched for a stop at start: when it started and its tool.
#[derive(Debug, Clone)]
pub struct Watch {
    started: Instant,
    tool: Tool,
}

impl Watch {
    /// Watch a session of `program` that starts now: Claude only.
    pub fn for_program(program: Option<&str>) -> Option<Watch> {
        k2_core::cli_folder_trust::bypass_consent::is_claude(program).then(|| Watch { started: Instant::now(), tool: Tool::Claude })
    }

    /// [`Self::for_program`] for an interactive agent session of
    /// `workspace` that K2 starts with the bypass pair: the workspace's
    /// accept stands and the argv runs in bypass mode
    /// ([`k2_core::cli_folder_trust::bypass_consent::applies_to`]). Not a
    /// heartbeat lane (`<ws>:hb:<name>`, which has its own failure notice),
    /// not an API session (`api-…`), not a one-shot `--print` run.
    pub fn for_session(agent_name: &str, workspace: Option<&str>, program: Option<&str>, args: &[String]) -> Option<Watch> {
        if agent_name.contains(":hb:") || agent_name.starts_with("api-") || args.iter().any(|a| a == "--print" || a == "-p") {
            return None;
        }
        if !k2_core::cli_folder_trust::bypass_consent::applies_to(workspace, program, args) {
            return None;
        }
        Self::for_program(program)
    }

    /// [`Self::for_session`] for a session that just started (its args are
    /// the durable argv the exec argv was made from; its workspace as
    /// [`workspace_of`] finds it).
    pub fn for_started(agent_name: &str, session: &DaemonPtySession) -> Option<Watch> {
        if !k2_core::cli_folder_trust::bypass_consent::is_claude(session.program.as_deref()) {
            return None;
        }
        let ws = workspace_of(agent_name, session);
        Self::for_session(agent_name, ws.as_deref(), session.program.as_deref(), &session.args)
    }

    /// This exit is a stop at start: a failing code within the window.
    pub fn stopped_at_start(&self, code: Option<i32>, now: Instant) -> bool {
        matches!(code, Some(c) if c != 0) && now.saturating_duration_since(self.started) <= START_WINDOW
    }
}

/// The session's own words: its last non-blank screen lines, frame
/// characters and control characters dropped, joined with spaces and cut
/// at [`MAX_CHARS`]. `None` when the screen says nothing.
pub fn last_words(rows: &[String]) -> Option<String> {
    let frame = |c: char| c.is_whitespace() || ('\u{2500}'..='\u{259F}').contains(&c) || matches!(c, '>' | '*' | '•' | '⎿');
    let lines: Vec<String> = rows
        .iter()
        .map(|r| {
            let plain: String = r.chars().filter(|c| !c.is_control()).collect();
            plain.trim_matches(frame).split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .filter(|l| !l.is_empty())
        .collect();
    let tail = &lines[lines.len().saturating_sub(MAX_LINES)..];
    let joined = tail.join(" ");
    if joined.is_empty() {
        return None;
    }
    if joined.chars().count() <= MAX_CHARS {
        return Some(joined);
    }
    let mut cut: String = joined.chars().take(MAX_CHARS - 1).collect();
    cut.push('…');
    Some(cut)
}

/// The row's words.
pub fn notice_text(tool: Tool, words: Option<&str>) -> String {
    match words {
        Some(w) => format!("{} stopped at start: {w}", tool.display()),
        None => format!("{} stopped at start and said nothing on its screen.", tool.display()),
    }
}

/// The session's workspace: the agent name when it is a workspace id (the
/// pinned chat), else the workspace its folder is in.
pub fn workspace_of(agent_name: &str, session: &DaemonPtySession) -> Option<String> {
    if uuid::Uuid::parse_str(agent_name).is_ok() {
        return Some(agent_name.to_string());
    }
    let cwd = session.cwd.as_ref()?.to_string_lossy().into_owned();
    Some(crate::folder_trust::project_for_path(&cwd)?.0)
}

/// The Thread the session's agent reads: a sidecar's own, else the
/// workspace's. Asked while the session is still in the live map.
fn thread_of(agent_name: &str, session: &DaemonPtySession) -> Option<String> {
    let project = workspace_of(agent_name, session)?;
    Some(
        crate::cell_identity::sidecar_thread_addr(&project, &session.session_id.to_string())
            .unwrap_or_else(|| crate::compute_routes::ws_handle(&project)),
    )
}

/// The observer's hook at a child exit (before the session leaves the live
/// map). A stop at start posts the row off the observer's task.
pub fn on_child_exit(agent_name: &str, session: Arc<DaemonPtySession>, code: Option<i32>, watch: &Watch) {
    if !watch.stopped_at_start(code, Instant::now()) {
        return;
    }
    let Some(addr) = thread_of(agent_name, &session) else {
        k2_core::log_debug!("[start-exit] {agent_name} stopped at start (code {code:?}); no Thread to tell");
        return;
    };
    let tool = watch.tool;
    let name = agent_name.to_string();
    let spawned = std::thread::Builder::new().name("start-exit-notice".into()).spawn(move || {
        std::thread::sleep(SETTLE);
        let words = last_words(&session.visible_text_rows());
        drop(session);
        let text = notice_text(tool, words.as_deref());
        let notice = SystemNotice::info(NOTICE_CODE).with_open_terminal(&addr);
        match crate::overlay_routes::post_k2_note(&addr, &text, "thread", notice) {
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
