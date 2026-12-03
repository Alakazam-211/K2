//! What `k2 setup` prints (`/cli/first-run/*?format=text`): plain lines,
//! so the CLI needs no python3. On a Mac without Apple's Command Line
//! Tools `/usr/bin/python3` is one of Apple's shims that opens the
//! installer instead of running, and that is the Mac the `dev_tools` row
//! is for. The wording is the CLI's (byte for byte); both renderers are
//! pure. The server's own agent is named as the brand names it
//! (`agent.server_name`, the name `kesselDefaults` gives): Kessel in ours.
//! `setup kessel` is the verb's name, the same in every brand.

use crate::cli_name;
use crate::first_run::{State, Status, AGENT_REPORTS, NOTE_INSTALLING, NOTE_NEEDS_KESSEL, NOTE_NEEDS_TUNNEL, OFFER_MEET_KESSEL};
use crate::brand::{CLI_NAME, PRODUCT_NAME};
use crate::orchestrator::DEFAULT_NAME as AGENT;

/// The agent-reports row's words while nobody has answered
/// (plan-agent-reports-opt-in-app-v1), after its label.
pub const AGENT_REPORTS_TODO: &str =
    concat!(": not answered, so agents send none. Answer: ", cli_name!(), " setup agent-reports --agents off|cli|all");

/// The guided tours' line, around the count of tours not taken.
pub const TOURS_LEFT: &str = "Tours in the app: ";
pub const TOURS_LEFT_TAIL: &str = " not taken";

/// A row's label; an id with none is printed as it is.
pub fn label(id: &str) -> &str {
    match id {
        "dev_tools" => "Install developer tools",
        "llm_sign_in" => "Sign in to an AI tool",
        "agent_reports" => "Agent reports",
        "first_agent" => "Make your first agent",
        "chief_of_staff" => "Hire your Chief of Staff",
        "tunnel" => "Link your subdomain",
        "phone" => "Connect your phone",
        "own_sign_in" => "Make your own sign-in",
        other => other,
    }
}

fn note_text(note: &str) -> Option<String> {
    match note {
        NOTE_NEEDS_TUNNEL => Some("Away from home, your phone needs your subdomain first.".into()),
        NOTE_NEEDS_KESSEL => Some(format!("You will meet {AGENT} first.")),
        NOTE_INSTALLING => Some("The Apple installer is open. Follow it, and this step finishes by itself.".into()),
        _ => None,
    }
}

fn mark(state: State) -> &'static str {
    match state {
        State::Done => "[x]",
        State::Todo => "[ ]",
        State::Skipped => "[-]",
    }
}

/// The list as `k2 setup` (and `hide`, `show`, `skip`, `dismiss-offer`)
/// prints it.
pub fn render_text(s: &Status) -> String {
    let mut out: Vec<String> = Vec::new();
    let done = s.rows.iter().filter(|r| r.state == State::Done).count();
    out.push(format!("Setup: {done} of {} done", s.rows.len()));
    for r in &s.rows {
        let mut line = format!("  {} {}", mark(r.state), label(r.id));
        if r.id == AGENT_REPORTS && r.state != State::Done {
            line.push_str(AGENT_REPORTS_TODO);
        }
        let mut note: Option<String> = r.note.and_then(note_text);
        if r.id == "dev_tools" && r.opens.is_none() && r.note.is_some_and(|n| !n.is_empty()) {
            // Linux: the note is the install line to run.
            note = r.note.map(|n| format!("run: {n}"));
        } else if r.id == "dev_tools" && r.opens == Some("dev_tools") && note.is_none() {
            note = Some(concat!("The Apple tools include git, which workspaces need: ", cli_name!(), " git-tools install").to_string());
        }
        if let Some(n) = note {
            if r.state != State::Done {
                line.push_str(&format!(" ({n})"));
            }
        }
        out.push(line);
    }
    if s.finished {
        out.push(concat!("Finished: the app no longer shows this list (", cli_name!(), " setup show brings it back).").into());
    } else if s.hidden {
        out.push(concat!("Hidden in the app (", cli_name!(), " setup show brings it back).").into());
    }
    if !s.enabled {
        out.push("The app does not show setup lists on this server yet.".into());
    }
    if let Some(kessel) = &s.kessel {
        if let Some(live) = &kessel.kessel {
            out.push(format!("{AGENT}: {} at {} ({CLI_NAME} thread <its handle> to talk to it)", live.name, live.path));
        }
        if kessel.offer == Some(OFFER_MEET_KESSEL) {
            out.push(format!("Next: meet {AGENT}, the agent that runs {PRODUCT_NAME}: {CLI_NAME} setup kessel"));
        }
    }
    // The guided tours run in the app only: how many this person may take
    // and hasn't, while the setup list is on (none, or the list off: no
    // line, so a server that never turned it on prints what it did).
    let left = s.tours.iter().filter(|t| t.available && !t.finished).count();
    if left > 0 && s.enabled {
        out.push(format!("{TOURS_LEFT}{left}{TOURS_LEFT_TAIL}"));
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// Which agent `k2 setup kessel` (or `kessel`) or `k2 setup chief-of-staff` made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    Kessel,
    ChiefOfStaff,
}

/// The agent just made, as the two making verbs print it. `left` is each
/// permission left for a card, with why: `(action, reason)`.
pub fn render_made_text(made: Made, name: &str, handle: &str, path: &str, granted: &[String], left: &[(String, String)]) -> String {
    let what = match made {
        Made::Kessel => AGENT,
        Made::ChiefOfStaff => "your Chief of Staff",
    };
    let mut out = vec![format!("Made {what}: {name} ({handle}) at {path}")];
    if !granted.is_empty() {
        out.push(format!("Allowed from the start: {}", granted.join(", ")));
    }
    if !left.is_empty() {
        let asks: Vec<String> = left.iter().map(|(a, r)| format!("{a} ({r})")).collect();
        out.push(format!("It asks on a permission card for: {}", asks.join(", ")));
    }
    out.push(match made {
        Made::Kessel => format!("{AGENT} is starting and will say hello on its Thread: {CLI_NAME} thread {handle}"),
        Made::ChiefOfStaff => format!("Tell your person on your Thread, and point them to {name} ({CLI_NAME} msg {handle})."),
    });
    let mut text = out.join("\n");
    text.push('\n');
    text
}

#[cfg(test)]
#[path = "first_run_text_tests.rs"]
mod tests;
