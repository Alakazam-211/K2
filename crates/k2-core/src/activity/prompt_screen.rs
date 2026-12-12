//! Is a prompt open on this agent CLI's screen? (0.47.5)
//!
//! A CLI's permission prompt or question menu takes the place of its input
//! box: an Enter then picks the highlighted option, and a key can be an
//! answer (or stop the countdown after which the prompt denies by itself).
//! [`read`] reads the rows of the terminal's grid, bottom first, for the
//! harness that runs in it:
//!
//! - [`ScreenSays::Prompt`]: its menu is the last thing on the screen: the
//!   row with the menu's cursor, and either the menu's key hints below it
//!   or a numbered list around it.
//! - [`ScreenSays::InputBox`]: its input box is the last thing on the
//!   screen, so whatever a transcript above it quotes, nothing is open.
//! - [`ScreenSays::Unknown`]: neither is recognised (another view, a
//!   harness with no reader here). The activity row decides then.
//!
//! Pure: rows in, a word out. The words and glyphs are from each CLI's
//! current build (Claude Code 2.1.346, Codex 0.171, Gemini CLI 0.70,
//! Antigravity, Grok Build 1.0.106) and the 2026-07 terminal studies.

/// What the bottom of a screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenSays {
    /// A prompt or menu is open.
    Prompt,
    /// The input box, rows `from..to` of the screen.
    InputBox { from: usize, to: usize },
    /// Can't tell.
    Unknown,
}

/// Rows read, counted up from the last row that isn't blank.
const WINDOW_ROWS: usize = 40;

/// A menu's key hints sit in this many of the last rows that aren't blank.
const FOOTER_ROWS: usize = 4;

/// The menu's key hints, lowercased, as the CLIs print them.
const MENU_HINTS: &[&str] = &[
    // Claude Code
    "enter to select",
    "enter to confirm",
    "esc to cancel",
    "esc to exit",
    "tab to amend",
    "ready to submit your answers",
    // Codex
    "enter to continue",
    "enter to submit",
    "to submit answer",
    "esc to go back",
    // Gemini CLI, Antigravity
    "to navigate",
    // Hermes
    "to select, enter",
];

/// Read `rows` (the visible grid, top first) as `harness`'s screen:
/// `claude`, `codex`, `gemini`, `agy`, `grok`, `cursor`, `hermes`. A shell
/// (a person may have started any agent in it) is read as each; another
/// program as each but Grok, whose gate is known by its words alone.
pub fn read(harness: &str, rows: &[String]) -> ScreenSays {
    let end = rows.iter().rposition(|r| !r.trim().is_empty()).map_or(0, |i| i + 1);
    let from = end.saturating_sub(WINDOW_ROWS);
    let view = View { rows: &rows[from..end], offset: from };
    match harness {
        "claude" => claude(&view),
        "codex" => codex(&view),
        "gemini" => gemini(&view),
        "agy" => antigravity(&view),
        "grok" => grok(&view),
        "cursor" | "cursor-agent" => cursor(&view),
        "hermes" => hermes(&view),
        "pi" => ScreenSays::Unknown,
        _ => any(&view, SHELLS.contains(&harness)),
    }
}

/// Programs a person starts an agent from.
const SHELLS: &[&str] = &["shell", "sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "pwsh", "powershell", "tmux"];

/// A harness K2 can't name: a prompt any reader sees is one; else the
/// first input box seen.
fn any(v: &View<'_>, shell: bool) -> ScreenSays {
    let grok = if shell { grok(v) } else { ScreenSays::Unknown };
    let said = [claude(v), codex(v), gemini(v), antigravity(v), grok, cursor(v), hermes(v)];
    if said.contains(&ScreenSays::Prompt) {
        return ScreenSays::Prompt;
    }
    said.into_iter().find(|s| matches!(s, ScreenSays::InputBox { .. })).unwrap_or(ScreenSays::Unknown)
}

struct View<'a> {
    rows: &'a [String],
    offset: usize,
}

impl View<'_> {
    fn input(&self, from: usize, to: usize) -> ScreenSays {
        ScreenSays::InputBox { from: self.offset + from, to: self.offset + to }
    }

    /// Does any of the last [`FOOTER_ROWS`] rows that aren't blank, at or
    /// after `from`, hold one of `words`?
    fn foot_says(&self, from: usize, words: &[&str]) -> bool {
        self.rows[from..]
            .iter()
            .rev()
            .filter(|r| !r.trim().is_empty())
            .take(FOOTER_ROWS)
            .any(|r| {
                let l = r.to_lowercase();
                words.iter().any(|w| l.contains(w))
            })
    }

    /// Does any row at or after `from` hold one of `words`?
    fn says(&self, from: usize, words: &[&str]) -> bool {
        self.rows[from..].iter().any(|r| {
            let l = r.to_lowercase();
            words.iter().any(|w| l.contains(w))
        })
    }

    /// The last row at or after `from` that starts with one of `glyphs`
    /// and has text after it (a menu's highlighted option).
    fn cursor_row(&self, from: usize, glyphs: &[char]) -> Option<usize> {
        (from..self.rows.len()).rev().find(|&i| after_glyph(&self.rows[i], glyphs).is_some_and(|t| !t.is_empty()))
    }

    /// A numbered list whose highlighted option is row `at`, with its last
    /// option among the last rows of the screen (nothing but key hints and
    /// an option's own explanation can follow it).
    fn numbered_list_at(&self, at: usize, from: usize, glyphs: &[char]) -> bool {
        if !after_glyph(&self.rows[at], glyphs).is_some_and(is_numbered) {
            return false;
        }
        let other = |i: usize| i != at && is_numbered(bare(&self.rows[i]));
        let lo = at.saturating_sub(16).max(from);
        let hi = (at + 24).min(self.rows.len());
        let Some(last) = (lo..hi).rev().find(|&i| other(i)) else { return false };
        self.rows[last.max(at) + 1..].iter().filter(|r| !bare(r).is_empty()).count() <= 4
    }
}

/// A row without the sides of a box drawn around it.
fn bare(row: &str) -> &str {
    row.trim().trim_matches(|c: char| matches!(c, '│' | '┃' | '|')).trim()
}

/// The text after a row's leading glyph, when it starts with one.
fn after_glyph<'a>(row: &'a str, glyphs: &[char]) -> Option<&'a str> {
    let t = bare(row);
    let first = t.chars().next()?;
    glyphs.contains(&first).then(|| t[first.len_utf8()..].trim())
}

/// `1. Yes`, `12) No`.
fn is_numbered(t: &str) -> bool {
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    (1..=2).contains(&digits) && t[digits..].starts_with(['.', ')']) && t[digits + 1..].starts_with(' ')
}

/// A line drawn across the screen: an input box's edge.
fn is_rule(row: &str) -> bool {
    let t = row.trim();
    let line = |c: char| matches!(c, '─' | '━' | '▀' | '▄' | '═');
    let edge = |c: char| matches!(c, '╭' | '╰' | '┌' | '└' | '├');
    let mut chars = t.chars();
    let first = chars.next();
    let starts = match first {
        Some(c) if line(c) => true,
        Some(c) if edge(c) => chars.next().is_some_and(line),
        _ => false,
    };
    starts && t.chars().filter(|c| line(*c)).count() >= 8
}

/// The lowest input box drawn between two lines: a line, a row that starts
/// with one of `glyphs` (its first row), then more rows, then a line.
fn ruled_input(v: &View<'_>, glyphs: &[char]) -> Option<(usize, usize)> {
    (1..v.rows.len()).rev().find_map(|i| {
        let starts = is_rule(&v.rows[i - 1]) && bare(&v.rows[i]).starts_with(|c: char| glyphs.contains(&c));
        if !starts {
            return None;
        }
        (i + 1..v.rows.len()).find(|&j| is_rule(&v.rows[j])).map(|close| (i, close))
    })
}

/// Claude Code: the cursor is `❯`; the prompt replaces the input box,
/// which is a `❯` (older: `>`) row between two lines.
fn claude(v: &View<'_>) -> ScreenSays {
    const CURSOR: &[char] = &['❯'];
    let input = ruled_input(v, &['❯', '>']);
    let from = input.map_or(0, |(_, to)| to);
    if let Some(at) = v.cursor_row(from, CURSOR) {
        if v.foot_says(at, MENU_HINTS) || v.numbered_list_at(at, from, CURSOR) {
            return ScreenSays::Prompt;
        }
    }
    input.map_or(ScreenSays::Unknown, |(a, b)| v.input(a, b))
}

/// Codex: the cursor is `›`, which also starts its input line, so a menu
/// needs its numbered options and its key hints.
fn codex(v: &View<'_>) -> ScreenSays {
    const CURSOR: &[char] = &['›'];
    let Some(at) = v.cursor_row(0, CURSOR) else { return ScreenSays::Unknown };
    if v.numbered_list_at(at, 0, CURSOR) && v.foot_says(at, MENU_HINTS) {
        return ScreenSays::Prompt;
    }
    // The input line is the last `›` row, near the bottom.
    let below = v.rows[at + 1..].iter().filter(|r| !r.trim().is_empty()).count();
    if below <= 20 && !v.foot_says(at, MENU_HINTS) {
        v.input(at, v.rows.len())
    } else {
        ScreenSays::Unknown
    }
}

/// Gemini CLI: a radio list (`● 1. Allow once`) under "Action Required",
/// in a box; its input box is gone or above it meanwhile.
fn gemini(v: &View<'_>) -> ScreenSays {
    const CURSOR: &[char] = &['●'];
    let typed = (0..v.rows.len()).rev().find(|&i| {
        let t = bare(&v.rows[i]).to_lowercase();
        t.contains("type your message") || t.contains("type your shell command") || (i > 0 && is_rule(&v.rows[i - 1]) && t.starts_with('>'))
    });
    let from = typed.map_or(0, |i| i + 1);
    let waits = v.says(from, &["waiting for user confirmation", "action required", "answer questions", "ready to start implementation?"]);
    if let Some(at) = v.cursor_row(from, CURSOR) {
        let list = (from..v.rows.len()).any(|i| i != at && is_numbered(bare(&v.rows[i])));
        if after_glyph(&v.rows[at], CURSOR).is_some_and(is_numbered) && (list || waits) {
            return ScreenSays::Prompt;
        }
    }
    if waits && v.foot_says(from, MENU_HINTS) {
        return ScreenSays::Prompt;
    }
    typed.map_or(ScreenSays::Unknown, |i| v.input(i, v.rows.len()))
}

/// Antigravity: one of its questions, with a highlighted option under it.
fn antigravity(v: &View<'_>) -> ScreenSays {
    const CURSOR: &[char] = &['❯', '›', '>', '●', '▸', '→'];
    const ASKS: &[&str] = &["do you want to proceed?", "requesting permission for", "allow access to this file?"];
    let input = ruled_input(v, &['>', '❯', '›']);
    let from = input.map_or(0, |(_, to)| to);
    let asked = (from..v.rows.len()).rev().find(|&i| {
        let l = v.rows[i].to_lowercase();
        ASKS.iter().any(|a| l.contains(a))
    });
    if let Some(q) = asked {
        if let Some(at) = v.cursor_row(q + 1, CURSOR) {
            if v.numbered_list_at(at, q + 1, CURSOR) || v.foot_says(at, MENU_HINTS) || yes_row(&v.rows[at], CURSOR) {
                return ScreenSays::Prompt;
            }
        }
    }
    input.map_or(ScreenSays::Unknown, |(a, b)| v.input(a, b))
}

/// `> Yes, proceed`.
fn yes_row(row: &str, glyphs: &[char]) -> bool {
    after_glyph(row, glyphs).is_some_and(|t| {
        let l = t.to_lowercase();
        l.starts_with("yes") || l.starts_with("no,") || l == "no"
    })
}

/// Grok: a radio row (`1 (●) Yes, proceed`) with its others at the bottom,
/// or its gate's footer.
fn grok(v: &View<'_>) -> ScreenSays {
    if v.foot_says(0, &["ctrl+o:yolo"]) {
        return ScreenSays::Prompt;
    }
    let radio = |r: &String| {
        let t = bare(r);
        let d = t.bytes().take_while(u8::is_ascii_digit).count();
        d > 0 && (t[d..].starts_with(" (●)") || t[d..].starts_with(" (○)"))
    };
    let Some(last) = v.rows.iter().rposition(radio) else { return ScreenSays::Unknown };
    let picked = v.rows[..=last].iter().rev().take(12).any(|r| radio(r) && r.contains("(●)"));
    if picked && v.rows[last + 1..].iter().filter(|r| !bare(r).is_empty()).count() <= FOOTER_ROWS {
        return ScreenSays::Prompt;
    }
    ScreenSays::Unknown
}

/// cursor-agent: its approval bar.
fn cursor(v: &View<'_>) -> ScreenSays {
    let asks = v.says(0, &["run this command?", "not in allowlist:"]);
    if asks && v.foot_says(0, &["waiting for approval", "skip (esc or n)", "press the key shown"]) {
        return ScreenSays::Prompt;
    }
    ScreenSays::Unknown
}

/// Hermes: its Dangerous Command box.
fn hermes(v: &View<'_>) -> ScreenSays {
    if v.foot_says(0, &["enter to confirm"]) && v.cursor_row(0, &['❯', '>']).is_some() {
        return ScreenSays::Prompt;
    }
    ScreenSays::Unknown
}

#[cfg(test)]
#[path = "prompt_screen_tests.rs"]
mod tests;
