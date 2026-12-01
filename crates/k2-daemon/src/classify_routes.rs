//! GH #8 — daemon-side HITL detector + extractor.
//!
//! `GET /cli/terminal/classify?session=<id>&token=<token>`
//!
//! Given a live session's rendered screen text (the SAME text a human
//! or agent sees via `/cli/terminal/read`), decide whether the screen
//! is sitting on a **human-in-the-loop (HITL)** prompt — a select
//! menu, a yes/no permission gate, a multi-question form — and, when
//! it is, extract the question(s) + option(s).
//!
//! This is the detection primitive `k2 talk` auto-routing consumes.
//!
//! # Detection: regex fast-path
//!
//! If the screen carries an obvious, stable HITL marker (Claude's
//! `Enter to select` menu footer, a numbered `❯ 1.` option cursor, the
//! `☐ … ✔ Submit →` tab-bar, a `Do you want to proceed?` permission
//! gate) we answer `is_hitl=true` and best-effort extract the questions
//! with a cheap parse. `source="fastpath"`.
//!
//! Slice 5: the marker tables cover every Big-7 dialog captured in the
//! 2026-07 TUI signal studies
//! (`.k2/notes/tui-signal-study-grok-hermes-cursor.md`,
//! `.k2/notes/tui-signal-study-codex-gemini.md`): grok's always-approve
//! permission gate, hermes' Dangerous Command box, cursor-agent's
//! command-approval bar, and the codex/gemini/cursor trust dialogs. Two
//! dialogs are PENDING RECAPTURE (both agents were auth-broken during
//! the study): codex's exec-approval UI and gemini's shell-confirmation
//! strings. Their trust dialogs are covered, the mid-turn approval
//! wording is not yet verified.
//!
//! # Degrade-gracefully contract
//!
//! When no marker fires we return `is_hitl: null` (JSON null =
//! "unknown") with `source="unavailable"`. The caller (`talk`) keys on
//! that to fall back to its MANUAL behavior: it must NOT auto-hold or
//! auto-scout when nothing was detected.

use std::collections::HashMap;

use serde::Serialize;

use crate::cli_response::CliResponse;

/// How many lines of screen tail we classify. A Claude select menu and
/// its surrounding context comfortably fit in 60 rows (a typical
/// terminal is ~24-50 rows).
const CLASSIFY_SCREEN_LINES: usize = 60;

// ─── Response shape ──────────────────────────────────────────────────

/// What produced the verdict. The caller routes on this: `fastpath`
/// carries a real `is_hitl`; `unavailable` means "no marker matched,
/// fall back to manual behavior".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassifySource {
    /// A deterministic marker matched.
    Fastpath,
    /// No marker matched: the verdict is unknown.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClassifyQuestion {
    pub header: String,
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClassifyResult {
    /// Load-bearing field. `true` = HITL on screen (hold/scout),
    /// `false` = clear to send, `null` = unknown (no detector → caller
    /// uses today's manual behavior). Only `null` when
    /// `source == Unavailable`.
    pub is_hitl: Option<bool>,
    pub source: ClassifySource,
    /// "select" | "permission" | "none".
    pub kind: String,
    /// Scout payload: the questions and options on screen (best-effort).
    /// Empty when none.
    pub questions: Vec<ClassifyQuestion>,
    /// Human-readable note on WHY (which marker fired, or that none
    /// did). Omitted when empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ClassifyResult {
    fn into_response(self) -> CliResponse {
        CliResponse::ok_json(
            serde_json::to_string(&self).unwrap_or_else(|_| {
                // Last-ditch: never fail the request. A serialize error
                // is "uncertain", so hold rather than send into a prompt.
                r#"{"is_hitl":true,"source":"fastpath","kind":"none","questions":[],"detail":"serialize error"}"#
                    .to_string()
            }),
        )
    }
}

// ─── Handler ─────────────────────────────────────────────────────────

/// `GET /cli/terminal/classify?session=<id>&token=<token>`
///
/// Auth is enforced upstream by the `/cli/*` `token_ok` gate in
/// `routes::dispatcher`. Read-only GET — not in `post_allowed`, so no
/// 405 guard is needed here.
pub fn handle_classify(params: &HashMap<String, String>) -> CliResponse {
    // Resolve the session's rendered screen via the SAME path
    // `/cli/terminal/read` uses, so we classify exactly what a human
    // sees. A resolution failure (unknown workspace / no live session
    // / bad UUID) is a genuine caller error → surface the 400 as-is
    // (NOT a safety-bias hold: there's no message at stake yet).
    let lines = match crate::terminal_routes::resolve_screen_lines(params, CLASSIFY_SCREEN_LINES) {
        Ok(l) => l,
        Err(resp) => return resp,
    };
    let screen = lines.join("\n");

    classify_screen(&screen).into_response()
}

/// Pure classification over already-rendered screen text. Split from
/// the HTTP handler so unit tests can exercise it without a session or
/// the network.
///
/// The regex fast-path decides. A no-marker screen returns
/// `source=Unavailable` / `is_hitl=null` so the caller (`talk`) falls
/// back to its manual behavior.
fn classify_screen(screen: &str) -> ClassifyResult {
    if let Some(result) = fast_path_detect(screen) {
        return result;
    }
    // Unknown, NOT "clear": never claims is_hitl=false.
    ClassifyResult {
        is_hitl: None,
        source: ClassifySource::Unavailable,
        kind: "none".to_string(),
        questions: Vec::new(),
        detail: Some(
            "no fast-path marker on screen; caller should use manual behavior".to_string(),
        ),
    }
}

// ─── Regex fast-path ─────────────────────────────────────────────────

/// Deterministic HITL markers we key on. Each is a stable UI string
/// from a known interactive prompt, sorted/commented by agent.
/// Matching is case-insensitive on a lowercased copy of the screen.
/// Slice-5 additions are VERBATIM captures from the 2026-07 TUI signal
/// studies. Also load-bearing: a `❯`/`>`/`›`/`→`/`●`-cursored numbered
/// option row or a grok radio row fires the fast-path without any
/// footer text ([`has_cursored_numbered_option`]).
const SELECT_MARKERS: &[&str] = &[
    // claude — select-menu footer
    // (`Enter to select · ↑/↓ to navigate · Esc to cancel`). The
    // "enter to select" entry ALSO hits gemini's auth dialog footer
    // (`(Use Enter to select)` — study-confirmed).
    "enter to select",
    "↑/↓ to navigate",
    // claude — multi-question tab-bar form's Submit affordance
    // (`☐ … ✔ Submit →`).
    "✔ submit",
    "submit →",
    // codex — dialog footer (`Press enter to continue`); its dialogs
    // miss every other marker (cursor glyph is `›`, handled below).
    "press enter to continue",
    // grok — dialog footers use colon-compact hints with NO 'to'
    // (`↑/↓ Navigate`, `Enter:submit`), so claude's entries can't match.
    "↑/↓ navigate",
    "enter:submit",
    // hermes — gate footer (`↑/↓ to select, Enter to confirm (59s)`).
    "↑/↓ to select",
    // cursor-agent — approval-bar hint.
    "press the key shown",
];

/// Permission-gate markers (yes/no confirmation), sorted/commented by
/// agent. Checked before the generic select markers so a confirmation
/// prompt is `kind=permission`.
const PERMISSION_MARKERS: &[&str] = &[
    // claude — tool-permission confirmation gates.
    "do you want to proceed",
    "do you want to make this edit",
    "do you want to create",
    "do you want to",
    // codex + gemini + cursor — first-spawn trust dialogs ("Do you
    // trust the contents of this directory?" / "Do you trust the files
    // in this folder?" / cursor's Workspace Trust gate). These matched
    // NOTHING before slice 5.
    "do you trust",
    // claude 2.x — its folder trust dialog ("Quick safety check: Is this
    // a project you created or one you trust?" / `❯ 1. Yes, I trust this
    // folder` / `2. No, exit`), which says no "do you trust" (0.46.20).
    "quick safety check",
    "yes, i trust this folder",
    // grok — permission gate (title prefix `⚠ Action Required - `;
    // footer `1/3:select │ Ctrl+o:yolo │ Ctrl+c:cancel`; option row 3
    // `3 (○) No, reject (type to add feedback)`).
    "action required",
    "ctrl+o:yolo",
    "no, reject",
    // hermes — Dangerous Command box (header `⚠️ Dangerous Command`,
    // footer `↑/↓ to select, Enter to confirm (59s)` — 60s countdown
    // AUTO-DENIES on expiry).
    "dangerous command",
    "enter to confirm",
    // cursor-agent — command-approval bar (`Run this command?` /
    // `Not in allowlist: echo`) + transcript line while blocked.
    "run this command?",
    "not in allowlist:",
    "waiting for approval",
];

/// True when `screen` sits on a menu or gate any marker here knows (the
/// fast path fires). A first hello waits while one shows
/// (`workspace_msg::wait_for_first_prompt`).
pub(crate) fn screen_shows_menu(screen: &str) -> bool {
    fast_path_detect(screen).is_some()
}

// ─── CLI folder trust dialogs (0.46.20) ──────────────────────────────

/// How many bottom screen rows [`screen_shows_cli_trust_dialog`] reads.
const TRUST_DIALOG_SCAN_ROWS: usize = 30;

/// The question lines of the CLIs' own folder trust dialogs, lowercased:
/// Claude (old and 2.x wording), Codex (old and current), Gemini,
/// cursor-agent. The current versions' strings are pinned, verbatim, in
/// `trust_dialog_wording.txt` (a test per CLI).
const TRUST_QUESTIONS: &[&str] = &[
    "do you trust the files in this folder",
    "do you trust the contents of this directory",
    "do you trust this folder",
    "trust this folder?",
    "quick safety check",
    "is this a project you created or one you trust",
    "workspace trust",
];

/// The answer rows of those dialogs (a row's text once its box edge,
/// cursor glyph, number and key hint are taken off), lowercased. A row
/// is the answer itself, or the answer and then a space, `(` or `,`
/// (Gemini's "Trust folder (kessel)").
const TRUST_ANSWERS: &[&str] = &[
    "yes, i trust this folder",
    "no, continue without these permissions",
    "yes, proceed",
    "no, exit",
    "yes, continue",
    "no, quit",
    "trust and continue",
    "open restricted",
    "trust folder",
    "trust parent folder",
    "don't trust",
    "trust this workspace",
    "trust workspace",
    "quit",
];

/// One screen row as an answer row's text: box edges, a cursor glyph, a
/// leading `1.` / `2)` / grok-style radio and a key hint (`[a]`, `(q)`)
/// taken off, lowercased.
fn trust_row_text(row: &str) -> String {
    let t = row.trim().trim_matches(|c: char| c == '│' || c == '|' || c == '┃').trim();
    let t = strip_cursor_glyph(t).unwrap_or(t);
    let t = numbered_option_label(t).unwrap_or(t);
    let t = strip_key_hint(t.trim());
    t.trim().to_lowercase()
}

/// `[a] Trust this workspace` / `(q) Quit` → the label.
fn strip_key_hint(t: &str) -> &str {
    let b = t.as_bytes();
    if b.len() >= 4 && matches!((b[0], b[2]), (b'[', b']') | (b'(', b')')) && b[1].is_ascii_alphanumeric() && b[3] == b' ' {
        return &t[4..];
    }
    t
}

/// Is `row` (from [`trust_row_text`]) the answer `a`?
fn is_trust_answer(row: &str, a: &str) -> bool {
    row.strip_prefix(a).is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '(', ',']))
}

/// Pure: does the bottom of the screen show a CLI's own folder trust
/// dialog (Claude's "Yes, I trust this folder / No, exit", Codex's, Gemini's,
/// cursor-agent's)? Both its question and one of its answer rows must
/// show, so a transcript that only quotes one never counts.
///
/// K2 never types into one: a raw digit or Enter answers it ("2" picks
/// "No, exit" and the session closes), and whether to trust a folder is a
/// person's call (`workspace_msg`'s inject chokepoint holds,
/// `/cli/terminal/write` refuses). K2 pre-trusts its workspace folders in
/// each CLI's store, so the dialog showing means that grant missed.
pub(crate) fn screen_shows_cli_trust_dialog(rows: &[String]) -> bool {
    let start = rows.len().saturating_sub(TRUST_DIALOG_SCAN_ROWS);
    let tail = &rows[start..];
    let lower: Vec<String> = tail.iter().map(|r| r.to_lowercase()).collect();
    let asked = lower.iter().any(|r| TRUST_QUESTIONS.iter().any(|q| r.contains(q)));
    asked && tail.iter().map(|r| trust_row_text(r)).any(|r| TRUST_ANSWERS.iter().any(|a| is_trust_answer(&r, a)))
}

/// Best-effort detector. Returns `Some(ClassifyResult)` (always
/// `is_hitl=true`, `source=Fastpath`) when a marker fires, else `None`.
fn fast_path_detect(screen: &str) -> Option<ClassifyResult> {
    let lower = screen.to_lowercase();

    let permission_hit = PERMISSION_MARKERS.iter().find(|m| lower.contains(**m));
    let select_hit = SELECT_MARKERS.iter().find(|m| lower.contains(**m));
    // A cursored numbered option row (`❯ 1.` / `> 1.` / codex `› 1.` /
    // cursor-agent `→ 1.` / gemini `● 1.` / grok radio `1 (●)`) is
    // also a strong select signal even without the footer text.
    let cursor_option = has_cursored_numbered_option(screen);

    if permission_hit.is_none() && select_hit.is_none() && !cursor_option {
        return None;
    }

    let (kind, marker): (&str, String) = if let Some(m) = permission_hit {
        ("permission", (*m).to_string())
    } else if let Some(m) = select_hit {
        ("select", (*m).to_string())
    } else {
        ("select", "❯ numbered-option cursor".to_string())
    };

    let questions = extract_questions_cheap(screen);

    Some(ClassifyResult {
        is_hitl: Some(true),
        source: ClassifySource::Fastpath,
        kind: kind.to_string(),
        questions,
        detail: Some(format!("fast-path marker: {marker}")),
    })
}

/// Cursor glyphs that mark the ACTIVE row of a menu, per agent
/// (2026-07 TUI signal studies):
///   `❯` claude/hermes · `>` generic/legacy · `›` (U+203A) codex ·
///   `→` cursor-agent · `●` gemini radio (`● 1. Trust folder`).
/// Strips the glyph + following whitespace; `None` when the line does
/// not start with a cursor glyph.
fn strip_cursor_glyph(t: &str) -> Option<&str> {
    for g in ['❯', '>', '›', '→', '●'] {
        if let Some(rest) = t.strip_prefix(g) {
            return Some(rest.trim_start());
        }
    }
    None
}

/// True if any line looks like a cursored numbered menu option —
/// `❯ 1. Yes`, `> 2. No`, `› 1. Update now` (codex), `→ 1. Run`
/// (cursor-agent), `● 1. Trust folder` (gemini radio) — or a grok
/// radio row (`1 (●) Yes, proceed` / `3 (○) No, reject`, numbered with
/// NO arrow glyph). The leading cursor glyph / radio distinguishes an
/// active menu from ordinary numbered prose ("1. First, do X") — the
/// existing false-positive discipline: numbered rows only, cursor at
/// line start.
fn has_cursored_numbered_option(screen: &str) -> bool {
    screen.lines().any(|line| {
        let t = line.trim_start();
        match strip_cursor_glyph(t) {
            Some(r) => starts_with_numbered_option(r),
            // grok radio rows carry no cursor glyph; the `N (●)` /
            // `N (○)` radio IS the cursor.
            None => is_grok_radio_option(t),
        }
    })
}

/// `"1. Yes"` / `"12) foo"` / grok `"2 (○) Yes, proceed"` → true.
fn starts_with_numbered_option(s: &str) -> bool {
    numbered_option_label(s).is_some()
}

/// grok radio option row: leading ASCII digits, then ` (●)` (selected)
/// or ` (○)` (unselected) — `1 (●) Yes, and don't ask again …`.
fn is_grok_radio_option(s: &str) -> bool {
    grok_radio_label(s).is_some()
}

/// Split a numbered option row into its label:
/// `1. Yes` / `12) foo` → the text after the `.`/`)`;
/// grok radio `3 (○) No, reject` → the text after the radio.
/// `None` when the line is not a numbered option row.
fn numbered_option_label(s: &str) -> Option<&str> {
    let digits_len = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let after = &s[digits_len..];
    if let Some(rest) = after.strip_prefix('.').or_else(|| after.strip_prefix(')')) {
        return Some(rest.trim_start());
    }
    grok_radio_label(s)
}

/// Label of a grok radio row (`2 (○) Yes, proceed` → `Yes, proceed`),
/// `None` when it isn't one.
fn grok_radio_label(s: &str) -> Option<&str> {
    let digits_len = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let after = &s[digits_len..];
    for radio in [" (●)", " (○)"] {
        if let Some(rest) = after.strip_prefix(radio) {
            return Some(rest.trim_start());
        }
    }
    None
}

/// Cheap, best-effort question/option extraction for the fast-path. We
/// collect numbered option rows (`1. foo`, `❯ 2. bar`, codex `› 1. …`,
/// gemini `● 1. …`, grok radio `2 (○) …`) into one question whose
/// `header` is the nearest preceding non-empty, non-option line
/// (typically the question text). This is intentionally simple: the
/// fast-path just needs a usable scout payload.
fn extract_questions_cheap(screen: &str) -> Vec<ClassifyQuestion> {
    let lines: Vec<&str> = screen.lines().collect();
    let mut options: Vec<String> = Vec::new();
    let mut first_option_idx: Option<usize> = None;

    for (i, raw) in lines.iter().enumerate() {
        let t = raw.trim();
        // strip an optional leading cursor glyph
        let body = strip_cursor_glyph(t).unwrap_or(t);
        if let Some(label) = numbered_option_label(body) {
            let label = label.trim().to_string();
            if !label.is_empty() {
                if first_option_idx.is_none() {
                    first_option_idx = Some(i);
                }
                options.push(label);
            }
        }
    }

    if options.is_empty() {
        return Vec::new();
    }

    // header = nearest preceding non-empty, non-option line.
    let header = first_option_idx
        .and_then(|idx| {
            lines[..idx]
                .iter()
                .rev()
                .map(|l| l.trim())
                .find(|l| !l.is_empty() && !looks_like_option(l))
                .map(|l| l.to_string())
        })
        .unwrap_or_default();

    vec![ClassifyQuestion { header, options }]
}

fn looks_like_option(line: &str) -> bool {
    let body = strip_cursor_glyph(line).unwrap_or(line);
    starts_with_numbered_option(body)
}

// ─── Tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── Fast-path: positive cases ────────────────────────────────────

    #[test]
    fn fastpath_fires_on_claude_select_menu() {
        let screen = "\
What would you like to do?

❯ 1. Refactor the module
  2. Add tests
  3. Skip

Enter to select · ↑/↓ to navigate · Esc to cancel";
        let r = fast_path_detect(screen).expect("select menu must fire fast-path");
        assert_eq!(r.source, ClassifySource::Fastpath);
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "select");
        // best-effort extraction picked up the 3 options + header
        assert_eq!(r.questions.len(), 1);
        let q = &r.questions[0];
        assert_eq!(q.header, "What would you like to do?");
        assert_eq!(
            q.options,
            vec!["Refactor the module", "Add tests", "Skip"]
        );
    }

    #[test]
    fn fastpath_fires_on_submit_tab_bar() {
        let screen = "\
☐ Sidekick   ☐ Superpower   ☐ Friday

  judgmental cat
  roomba Greg

✔ Submit →";
        let r = fast_path_detect(screen).expect("submit tab-bar must fire fast-path");
        assert_eq!(r.source, ClassifySource::Fastpath);
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "select");
    }

    #[test]
    fn fastpath_fires_on_permission_gate() {
        let screen = "\
Edit file src/main.rs?

Do you want to proceed?
❯ 1. Yes
  2. Yes, and don't ask again
  3. No";
        let r = fast_path_detect(screen).expect("permission gate must fire fast-path");
        assert_eq!(r.source, ClassifySource::Fastpath);
        assert_eq!(r.is_hitl, Some(true));
        // permission marker is checked before the select markers
        assert_eq!(r.kind, "permission");
        assert_eq!(r.questions[0].options, vec!["Yes", "Yes, and don't ask again", "No"]);
    }

    #[test]
    fn fastpath_fires_on_bare_cursored_option() {
        // No footer text, just an arrow-cursored numbered option.
        let screen = "Pick one:\n❯ 1. Alpha\n  2. Beta";
        let r = fast_path_detect(screen).expect("cursored option must fire fast-path");
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "select");
    }

    // ── Fast-path: negative cases (must fall through) ────────────────

    #[test]
    fn fastpath_ignores_plain_shell_prompt() {
        let screen = "rosson@host ~/proj % ls\nCargo.toml  src  target\nrosson@host ~/proj % ";
        assert!(
            fast_path_detect(screen).is_none(),
            "a plain shell prompt must NOT fire the fast-path"
        );
    }

    #[test]
    fn fastpath_ignores_normal_claude_prose() {
        // Numbered prose without a cursor glyph or any HITL marker.
        let screen = "\
Here's what I changed:
1. Renamed the function
2. Added a guard clause

The build passes now.";
        assert!(
            fast_path_detect(screen).is_none(),
            "ordinary numbered prose must NOT fire the fast-path"
        );
    }

    #[test]
    fn numbered_prose_without_cursor_is_not_an_option_row() {
        assert!(!has_cursored_numbered_option("1. first\n2. second"));
        assert!(has_cursored_numbered_option("❯ 1. first"));
        assert!(has_cursored_numbered_option("> 2. second"));
    }

    #[test]
    fn slice5_cursor_glyphs_fire_the_option_row_detector() {
        // codex `›` (U+203A), cursor-agent `→`, gemini `●` radio.
        assert!(has_cursored_numbered_option("› 1. Update now (npm install -g)"));
        assert!(has_cursored_numbered_option("→ 1. Run (once)"));
        assert!(has_cursored_numbered_option("● 1. Trust folder"));
        // grok radio rows: numbered + `(●)`/`(○)`, NO arrow glyph.
        assert!(has_cursored_numbered_option(
            "  2 (○) Yes, proceed"
        ));
        assert!(has_cursored_numbered_option(
            "1 (●) Yes, and don't ask again for anything (always-approve mode)"
        ));
        // Radio-less parenthetical prose stays inert.
        assert!(!has_cursored_numbered_option("1 (of 3) items processed"));
        // A bare glyph without a numbered row stays inert.
        assert!(!has_cursored_numbered_option("→ see the docs"));
        assert!(!has_cursored_numbered_option("● streaming enabled"));
    }

    // ── Slice 5 — verbatim Big-7 dialog fixtures (2026-07 studies) ────

    #[test]
    fn grok_permission_gate_fires_permission_with_radio_options() {
        // Verbatim from tui-signal-study-grok-hermes-cursor.md — the
        // always-approve default makes this THE dialog K2 must never
        // blind-Enter (see workspace_msg's gate-hold).
        let screen = "\
Run rm -rf build?

1 (●) Yes, and don't ask again for anything (always-approve mode)
2 (○) Yes, proceed
3 (○) No, reject (type to add feedback)

1/3:select │ Ctrl+o:yolo │ Ctrl+c:cancel";
        let r = fast_path_detect(screen).expect("grok gate must fire fast-path");
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "permission");
        assert_eq!(r.questions.len(), 1);
        assert_eq!(
            r.questions[0].options,
            vec![
                "Yes, and don't ask again for anything (always-approve mode)",
                "Yes, proceed",
                "No, reject (type to add feedback)",
            ]
        );
    }

    #[test]
    fn hermes_dangerous_command_box_fires_permission() {
        // Verbatim hermes gate (60s countdown auto-denies on expiry).
        let screen = "\
⚠️ Dangerous Command

  rm -rf /tmp/scratch

❯ 1. Allow once
  2. Allow for session
  3. Add to allowlist
  4. Deny

↑/↓ to select, Enter to confirm (59s)";
        let r = fast_path_detect(screen).expect("hermes gate must fire fast-path");
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "permission");
        assert_eq!(
            r.questions[0].options,
            vec!["Allow once", "Allow for session", "Add to allowlist", "Deny"]
        );
    }

    #[test]
    fn cursor_agent_command_approval_fires_permission() {
        // Verbatim cursor-agent approval bar + transcript line.
        let screen = "\
$ echo test in .

Run this command?

Not in allowlist: echo

→ Run (once) (y)   Add Shell(echo) to allowlist? (tab)   Run Everything (shift+tab)   Skip (esc or n)

Waiting for approval...";
        let r = fast_path_detect(screen).expect("cursor approval must fire fast-path");
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "permission");
    }

    /// Claude Code 2.x's folder trust dialog (no "do you trust"), boxed.
    const CLAUDE_TRUST_2X: &str = "\
╭──────────────────────────────────────────────────────────────╮
│ Accessing workspace:                                         │
│                                                              │
│ /home/k2/ai/Kessel                                           │
│                                                              │
│ Quick safety check: Is this a project you created or one you │
│ trust? (Like your own code, a well-known open source project, │
│ or work from your team). If not, take a moment to review     │
│ what's in this folder first.                                 │
│                                                              │
│ ❯ 1. Yes, I trust this folder                                │
│   2. No, exit                                                │
╰──────────────────────────────────────────────────────────────╯
   Enter to confirm · Esc to cancel";

    /// The older wording.
    const CLAUDE_TRUST_1X: &str = "\
Do you trust the files in this folder?

/home/k2/ai/Kessel

Claude Code may read files in this folder.

❯ 1. Yes, proceed
  2. No, exit

Enter to confirm · Esc to exit";

    fn rows(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    #[test]
    fn claude_trust_dialogs_fire_permission_and_are_trust_dialogs() {
        for screen in [CLAUDE_TRUST_2X, CLAUDE_TRUST_1X] {
            let r = fast_path_detect(screen).expect("claude's trust dialog must fire fast-path");
            assert_eq!((r.is_hitl, r.kind.as_str()), (Some(true), "permission"), "{screen}");
            assert!(screen_shows_cli_trust_dialog(&rows(screen)), "{screen}");
        }
    }

    /// Claude Code 2.1.332's dialog as it draws it: "No, exit" first with
    /// the cursor on it, no numbers (an Enter answers "No, exit").
    const CLAUDE_TRUST_2_1_332: &str = "\
╭──────────────────────────────────────────────────────────────╮
│ Accessing workspace:                                         │
│                                                              │
│ /home/k2/ai/Kessel                                           │
│                                                              │
│ Quick safety check: Is this a project you created or one you │
│ trust? (Like your own code, a well-known open source project, │
│ or work from your team). If not, take a moment to review     │
│ what's in this folder first.                                 │
│                                                              │
│ Claude Code'll be able to read, edit, and execute files here. │
│                                                              │
│ ❯ No, exit                                                   │
│   Yes, I trust this folder                                   │
╰──────────────────────────────────────────────────────────────╯
   Enter to confirm · Esc to cancel";

    /// The pinned wording, one block per CLI: (cli, version, questions,
    /// answers), verbatim from each CLI's current build.
    fn pinned_wording() -> Vec<(String, String, Vec<String>, Vec<String>)> {
        let mut out: Vec<(String, String, Vec<String>, Vec<String>)> = Vec::new();
        for line in include_str!("trust_dialog_wording.txt").lines() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            assert_eq!(f.len(), 4, "a wording line has 4 tab-separated fields: {line:?}");
            let i = match out.iter().position(|(c, v, _, _)| c == f[0] && v == f[1]) {
                Some(i) => i,
                None => {
                    out.push((f[0].to_string(), f[1].to_string(), Vec::new(), Vec::new()));
                    out.len() - 1
                }
            };
            match f[2] {
                "question" => out[i].2.push(f[3].to_string()),
                "answer" => out[i].3.push(f[3].to_string()),
                other => panic!("a wording line's kind is question or answer, not {other:?}: {line:?}"),
            }
        }
        out
    }

    /// One row per CLI, from its current build's own strings: each CLI's
    /// question with each of its answers, drawn as the CLIs draw them
    /// (Claude boxed with a cursor and no numbers, Gemini numbered with a
    /// radio, cursor-agent with key hints, Codex plain), is a trust
    /// dialog. A CLI that rewords its dialog fails here once its new
    /// strings are copied in, and in scripts/ci/trust-dialog-wording.sh on
    /// a machine with that CLI before.
    #[test]
    fn each_clis_current_trust_dialog_is_recognised() {
        let pinned = pinned_wording();
        let clis: Vec<&str> = pinned.iter().map(|(c, ..)| c.as_str()).collect();
        assert_eq!(clis, ["claude", "codex", "gemini", "cursor-agent"], "one block per CLI, in order");
        for (tool, version, questions, answers) in &pinned {
            assert!(!questions.is_empty() && !answers.is_empty(), "{tool} {version}: a question and its answers");
            for (n, answer) in answers.iter().enumerate() {
                let label = answer.strip_suffix(" (").map(|a| format!("{a} (kessel)")).unwrap_or_else(|| answer.clone());
                let row = match tool.as_str() {
                    "claude" => format!("│ {} {label}", if n == 0 { "❯" } else { " " }),
                    "gemini" => format!("{} {}. {label}", if n == 0 { "●" } else { " " }, n + 1),
                    "cursor-agent" => format!("  [{}] {label}", label.chars().next().unwrap_or('x').to_ascii_lowercase()),
                    _ => format!("  {label}"),
                };
                let mut screen: Vec<String> = questions.iter().map(|q| format!("│ {q}")).collect();
                screen.push(String::new());
                screen.push(row.clone());
                assert!(screen_shows_cli_trust_dialog(&screen), "{tool} {version}: {answer:?} is not seen as a trust dialog: {screen:#?}");
                // The question alone, or the answer alone, isn't one.
                assert!(!screen_shows_cli_trust_dialog(std::slice::from_ref(&row)), "{tool} {version}: the answer alone counted: {row}");
            }
            let question_only: Vec<String> = questions.iter().map(|q| format!("│ {q}")).collect();
            assert!(!screen_shows_cli_trust_dialog(&question_only), "{tool} {version}: the question alone counted");
        }
        let drawn = rows(CLAUDE_TRUST_2_1_332);
        assert!(screen_shows_cli_trust_dialog(&drawn), "Claude 2.1.332 as drawn");
        assert!(fast_path_detect(CLAUDE_TRUST_2_1_332).is_some_and(|r| r.kind == "permission"), "a first hello waits on it");
    }

    #[test]
    fn codex_gemini_trust_dialogs_are_trust_dialogs() {
        let codex = "Do you trust the contents of this directory?\n\n  /x\n\n  Yes, continue\n  No, quit\n\nPress enter to continue";
        let gemini = "Do you trust the files in this folder?\n\n● 1. Trust folder\n  2. Trust parent folder\n  3. Don't trust";
        assert!(screen_shows_cli_trust_dialog(&rows(codex)));
        assert!(screen_shows_cli_trust_dialog(&rows(gemini)));
    }

    #[test]
    fn a_transcript_that_quotes_one_half_is_not_a_trust_dialog() {
        // The question alone (an agent's reply about the dialog), an answer
        // alone, a plain prompt, a select menu that isn't about trust.
        for screen in [
            "> why did Claude ask \"Do you trust the files in this folder?\"\n\nIt asks once per folder.",
            "> The card's options were Trust it, Always trust this folder and\n  2. No, exit is Claude's.",
            "> \n? for shortcuts",
            "What would you like to do?\n\n❯ 1. Refactor the module\n  2. Add tests\n\nEnter to select",
        ] {
            assert!(!screen_shows_cli_trust_dialog(&rows(screen)), "{screen}");
        }
        // Scrolled far above the bottom: not on screen any more.
        let mut long = rows(CLAUDE_TRUST_2X);
        long.extend((0..40).map(|i| format!("line {i}")));
        assert!(!screen_shows_cli_trust_dialog(&long));
    }

    #[test]
    fn codex_trust_dialog_fires_permission() {
        // "Do you trust" matched NOTHING before slice 5 (codex study;
        // cyan-highlight selection, no cursor glyph).
        let screen = "\
Do you trust the contents of this directory?

  /Users/rosson/scratch

  Yes, continue
  No, quit

Press enter to continue";
        let r = fast_path_detect(screen).expect("codex trust dialog must fire fast-path");
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "permission");
    }

    #[test]
    fn gemini_trust_dialog_fires_permission_with_radio_cursor_options() {
        // Verbatim gemini trust dialog — `●` radio, NO footer.
        let screen = "\
Do you trust the files in this folder?

● 1. Trust folder
  2. Trust parent folder
  3. Don't trust";
        let r = fast_path_detect(screen).expect("gemini trust dialog must fire fast-path");
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "permission");
        assert_eq!(
            r.questions[0].options,
            vec!["Trust folder", "Trust parent folder", "Don't trust"]
        );
    }

    #[test]
    fn codex_dialog_with_press_enter_to_continue_fires_select() {
        // codex update dialog: `›` cursor + "Press enter to continue"
        // footer — missed every pre-slice-5 SELECT marker.
        let screen = "\
A new version of codex is available.

› 1. Update now (npm install -g)
  2. Skip

Press enter to continue";
        let r = fast_path_detect(screen).expect("codex dialog must fire fast-path");
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "select");
        assert_eq!(
            r.questions[0].options,
            vec!["Update now (npm install -g)", "Skip"]
        );
    }

    #[test]
    fn grok_colon_compact_footer_fires_select() {
        // grok dialog footers use colon-compact hints with no 'to'
        // ("↑/↓ Navigate", "Enter:submit") — claude's entries can't
        // match them.
        let screen = "\
Run Grok Build in a project directory?

1 (●) Use current directory
2 (○) Choose another directory

↑/↓ Navigate │ Enter:submit";
        let r = fast_path_detect(screen).expect("grok picker must fire fast-path");
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "select");
    }

    // ── End-to-end classify_screen ───────────────────────────────────

    #[test]
    fn classify_screen_select_marker_is_fastpath() {
        let screen = "Choose:\n❯ 1. Yes\n  2. No\nEnter to select";
        let r = classify_screen(screen);
        assert_eq!(r.source, ClassifySource::Fastpath);
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "select");
    }

    #[test]
    fn classify_screen_permission_marker_is_fastpath() {
        let screen = "Edit src/main.rs?\nDo you want to proceed?\n❯ 1. Yes\n  2. No";
        let r = classify_screen(screen);
        assert_eq!(r.source, ClassifySource::Fastpath);
        assert_eq!(r.is_hitl, Some(true));
        assert_eq!(r.kind, "permission");
    }

    #[test]
    fn classify_screen_no_marker_is_unavailable_not_clear() {
        // No marker: the verdict is unknown (is_hitl=null), which `talk`
        // treats as "use manual behavior". It must never claim "clear".
        let screen = "rosson@host ~/proj % ls\nCargo.toml  src  target\nrosson@host ~/proj % ";
        let r = classify_screen(screen);
        assert_eq!(r.source, ClassifySource::Unavailable);
        assert_eq!(r.is_hitl, None);
        assert_eq!(r.kind, "none");
        assert!(r.questions.is_empty());
    }
}
