//! Is a prompt open on this session's screen? (0.47.5)
//!
//! Text typed into a CLI's permission prompt or question menu is dropped,
//! and the Enter after it picks the highlighted option: a message could
//! approve a command nobody looked at. Even one key changes something
//! (Claude's prompt denies by itself after two minutes, and any key stops
//! that countdown). So nothing K2 types goes into a session while
//! [`open_prompt`] names one; `workspace_msg`'s one inject chokepoint asks
//! before the text and again before the Enter. A person's own keystrokes
//! (the grid socket) never come through here.
//!
//! Either signal is enough:
//! - **the screen**: the harness's own menu is the last thing on it
//!   ([`k2_core::activity::prompt_screen`]), or one of the start-up menus
//!   K2 already knew (grok's gate, Claude's Bypass Permissions accept, a
//!   folder trust dialog);
//! - **the activity row**: the agent, or one of its subagents, is waiting
//!   on a person (a PermissionRequest or a question hook). The screen wins
//!   when it plainly shows the input box, after [`ROW_GRACE_MS`] (the hook
//!   can arrive before the prompt is drawn), so a row that missed its end
//!   never holds for ever.
//!
//! It takes a session id, so an agent's pane, which has its own way to
//! hold a message, can skip it and use it once the raw CLI has the screen.

use k2_core::activity::prompt_screen::{self, ScreenSays};
use k2_core::session::SessionId;

use crate::session_lookup::{self, LiveSession};

/// How long a row that says "waiting" holds on its own while the screen
/// still shows an input box.
pub(crate) const ROW_GRACE_MS: i64 = 3_000;

/// What says a prompt is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenPrompt {
    /// Its menu is on the screen.
    Screen,
    /// The activity row: the agent waits on a person.
    Row,
    /// Grok's permission gate.
    GrokGate,
    /// Claude's Bypass Permissions accept menu.
    BypassMenu,
    /// A CLI's folder trust dialog.
    TrustDialog,
}

/// The prompt open in session `id`, or `None` (also when it isn't live).
pub fn open_prompt(id: &SessionId) -> Option<OpenPrompt> {
    session_lookup::lookup_by_session_id(id).and_then(|live| open_prompt_in(&live))
}

/// [`open_prompt`] for a live session.
pub(crate) fn open_prompt_in(live: &LiveSession) -> Option<OpenPrompt> {
    look(live).open
}

/// One look at a session's screen.
pub(crate) struct Look {
    pub open: Option<OpenPrompt>,
    pub rows: Vec<String>,
    pub says: ScreenSays,
}

pub(crate) fn look(live: &LiveSession) -> Look {
    // Blank right after a resize (the child hasn't repainted): the picture
    // from before it, as the first hello reads it. A prompt open then is
    // still open.
    let rows = crate::workspace_msg::screen_as_last_drawn(live);
    let harness = harness_of(live);
    let says = prompt_screen::read(&harness, &rows);
    // Claude's input box at the bottom: a start-up menu its transcript
    // quotes is not open.
    let quoted = harness == "claude" && matches!(says, ScreenSays::InputBox { .. });
    let open = if crate::workspace_msg::grok_gate_open(live) {
        Some(OpenPrompt::GrokGate)
    } else if quoted {
        decide(says, waiting_ms(&live.session_id().to_string()))
    } else if crate::workspace_msg::screen_shows_claude_bypass_menu(&rows) {
        Some(OpenPrompt::BypassMenu)
    } else if crate::classify_routes::screen_shows_cli_trust_dialog(&rows) {
        Some(OpenPrompt::TrustDialog)
    } else {
        decide(says, waiting_ms(&live.session_id().to_string()))
    };
    Look { open, rows, says }
}

/// The two signals together. `waiting_ms`: how long the activity row has
/// said the agent waits on a person (`None`: it doesn't).
fn decide(says: ScreenSays, waiting_ms: Option<i64>) -> Option<OpenPrompt> {
    match says {
        ScreenSays::Prompt => Some(OpenPrompt::Screen),
        ScreenSays::InputBox { .. } => waiting_ms.filter(|ms| *ms < ROW_GRACE_MS).map(|_| OpenPrompt::Row),
        ScreenSays::Unknown => waiting_ms.map(|_| OpenPrompt::Row),
    }
}

/// The agent CLI in `live`, as [`crate::activity_store::harness_for`]
/// names it.
fn harness_of(live: &LiveSession) -> String {
    crate::activity_store::harness_for(live.command().as_deref())
}

/// Since when (ms) the session's agent, or a subagent of it, waits on a
/// person, by its activity row.
fn waiting_ms(session: &str) -> Option<i64> {
    let now = chrono::Utc::now().timestamp_millis();
    crate::activity_store::with_row(session, |row| row.waiting_since()).flatten().map(|at| (now - at).max(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_signal_holds_and_the_input_box_wins_after_the_grace() {
        let idle = ScreenSays::InputBox { from: 1, to: 2 };
        assert_eq!(decide(ScreenSays::Prompt, None), Some(OpenPrompt::Screen), "the screen alone");
        assert_eq!(decide(ScreenSays::Unknown, Some(60_000)), Some(OpenPrompt::Row), "the row alone");
        assert_eq!(decide(idle, Some(ROW_GRACE_MS - 1)), Some(OpenPrompt::Row), "the hook came before the prompt was drawn");
        assert_eq!(decide(idle, Some(ROW_GRACE_MS)), None, "the screen plainly shows the input box");
        assert_eq!(decide(idle, None), None);
        assert_eq!(decide(ScreenSays::Unknown, None), None, "another view, nobody waited on: as before");
    }
}
