use super::*;

fn rows(s: &str) -> Vec<String> {
    s.lines().map(str::to_string).collect()
}

/// A screen of 30 rows with `s` at its top, as a grid has it.
fn screen(s: &str) -> Vec<String> {
    let mut r = rows(s);
    while r.len() < 30 {
        r.push(String::new());
    }
    r
}

const CLAUDE_RM: &str = "\
⏺ I'll clear the cache first.

────────────────────────────────────────────────────────────
 Bash command

   rm -rf build/cache
   Remove the build cache

 Do you want to proceed?
 ❯ 1. Yes
   2. Yes, and don't ask again for rm commands in /tmp/demo
   3. No

 Esc to cancel · Tab to amend";

/// Boxed, with no key hints under it (an older build).
const CLAUDE_EDIT_BOXED: &str = "\
╭──────────────────────────────────────────────────────────╮
│ Edit file                                                │
│ Do you want to make this edit to main.rs?                │
│ ❯ 1. Yes                                                 │
│   2. Yes, allow all edits during this session            │
│   3. No                                                  │
╰──────────────────────────────────────────────────────────╯";

const CLAUDE_QUESTION: &str = "\
────────────────────────────────────────────────────────────
 ☐ Colour

Which colour should the button be?

❯ 1. Red
     The brand's own
  2. Blue
     As it is today
  3. Type something.
────────────────────────────────────────────────────────────
  4. Chat about this

Enter to select · ↑/↓ to navigate · Esc to cancel";

/// The cursor on the row under the second line: that line and this row
/// aren't an input box.
const CLAUDE_QUESTION_LAST: &str = "\
Which colour should the button be?

  1. Red
  2. Blue
────────────────────────────────────────────────────────────
❯ 4. Chat about this

Enter to select · ↑/↓ to navigate · Esc to cancel";

/// Options without numbers, as Claude's own confirm dialogs draw them.
const CLAUDE_NO_NUMBERS: &str = "\
 Delete the worktree?

 ❯ No, keep it
   Yes, delete it

 Enter to confirm · Esc to cancel";

const CLAUDE_IDLE: &str = "\
⏺ Done.

────────────────────────────────────────────────────────────
❯ 
────────────────────────────────────────────────────────────
  ⏵⏵ bypass permissions on (shift+tab to cycle)";

const CLAUDE_IDLE_BOXED: &str = "\
╭───────────────────────────────────────────╮
│ >                                         │
╰───────────────────────────────────────────╯
  ? for shortcuts";

const CODEX_RM: &str = "\
  Would you like to run the following command?

  $ rm -rf build/cache

› 1. Yes, proceed (y)
  2. Yes, and don't ask again for commands that start with `rm` (p)
  3. No, and tell Codex what to do differently (esc)

  Press enter to confirm or esc to cancel";

const CODEX_IDLE: &str = "\
• Done.

› Ask Codex to do anything

  gpt-5 · 97% context left";

const GEMINI_SHELL: &str = "\
╭────────────────────────────────────────────╮
│ Action Required                            │
│ ?  Shell rm -rf build/cache                │
│ Allow execution of: 'rm'?                  │
│                                            │
│ ● 1. Allow once                            │
│   2. Allow for this session                │
│   3. No, suggest changes (esc)             │
╰────────────────────────────────────────────╯
⠏ Waiting for user confirmation...";

const GEMINI_IDLE: &str = "\
✦ Done.
▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀
 >   Type your message or @path/to/file
▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄
 ~/demo   no sandbox   gemini-3-pro";

const AGY_RUN: &str = "\
  Requesting permission for: rm -rf build/cache
  Do you want to proceed?
  > 1. Yes, proceed
    2. No
  ↑/↓ to navigate";

const GROK_GATE: &str = "\
Run rm -rf build?

1 (●) Yes, and don't ask again for anything (always-approve mode)
2 (○) Yes, proceed
3 (○) No, reject (type to add feedback)

1/3:select │ Ctrl+o:yolo │ Ctrl+c:cancel";

const HERMES: &str = "\
⚠️ Dangerous Command
  rm -rf /tmp/scratch
❯ 1. Allow once
  2. Deny
↑/↓ to select, Enter to confirm (59s)";

const CURSOR: &str = "\
Run this command?
Not in allowlist: echo
→ Run (once) (y)   Run Everything (shift+tab)   Skip (esc or n)
Waiting for approval...";

#[test]
fn each_clis_open_prompt_is_seen() {
    for (harness, s) in [
        ("claude", CLAUDE_RM),
        ("claude", CLAUDE_EDIT_BOXED),
        ("claude", CLAUDE_QUESTION),
        ("claude", CLAUDE_QUESTION_LAST),
        ("claude", CLAUDE_NO_NUMBERS),
        ("codex", CODEX_RM),
        ("gemini", GEMINI_SHELL),
        ("agy", AGY_RUN),
        ("grok", GROK_GATE),
        ("hermes", HERMES),
        ("cursor", CURSOR),
    ] {
        assert_eq!(read(harness, &screen(s)), ScreenSays::Prompt, "{harness}:\n{s}");
        // An agent a person started by hand in a shell tab.
        assert_eq!(read("shell", &screen(s)), ScreenSays::Prompt, "shell, {harness}:\n{s}");
    }
}

#[test]
fn an_input_box_is_an_input_box() {
    for (harness, s) in [("claude", CLAUDE_IDLE), ("claude", CLAUDE_IDLE_BOXED), ("codex", CODEX_IDLE), ("gemini", GEMINI_IDLE)] {
        assert!(matches!(read(harness, &screen(s)), ScreenSays::InputBox { .. }), "{harness}: {:?}\n{s}", read(harness, &screen(s)));
    }
}

/// A transcript that quotes a prompt above an input box holds nothing,
/// whoever's prompt it quotes.
#[test]
fn a_quoted_prompt_above_the_input_box_is_not_open() {
    for quoted in [CLAUDE_RM, CLAUDE_QUESTION, CLAUDE_NO_NUMBERS, CODEX_RM, GEMINI_SHELL, AGY_RUN, HERMES] {
        for (harness, idle) in [("claude", CLAUDE_IDLE), ("claude", CLAUDE_IDLE_BOXED), ("codex", CODEX_IDLE), ("gemini", GEMINI_IDLE)] {
            let s = format!("{quoted}\n\n{idle}");
            assert!(
                matches!(read(harness, &screen(&s)), ScreenSays::InputBox { .. }),
                "{harness}: {:?}\n{s}",
                read(harness, &screen(&s))
            );
        }
    }
}

/// A numbered list a person typed into the input box isn't a menu.
#[test]
fn a_numbered_draft_in_the_input_box_is_not_a_menu() {
    let rule = "─".repeat(60);
    let claude = format!("{rule}\n❯ 1. fix the build\n  2. run the tests\n{rule}\n  ? for shortcuts");
    assert!(matches!(read("claude", &screen(&claude)), ScreenSays::InputBox { from: 1, to: 3 }), "{:?}", read("claude", &screen(&claude)));
    let codex = "› 1. fix the build\n  2. run the tests\n\n  gpt-5 · 97% context left";
    assert!(matches!(read("codex", &screen(codex)), ScreenSays::InputBox { .. }), "{:?}", read("codex", &screen(codex)));
}

/// Grok's gate is known by its words alone, so only Grok and a shell are
/// read for them.
#[test]
fn another_program_that_prints_groks_gate_is_not_held() {
    assert_eq!(read("cat", &screen(GROK_GATE)), ScreenSays::Unknown);
    assert_eq!(read("cat", &screen(CLAUDE_RM)), ScreenSays::Prompt);
}

/// Prose, a working agent and a plain shell are not prompts.
#[test]
fn other_screens_are_not_prompts() {
    for s in [
        "Here's what changed:\n1. Renamed it\n2. Added a guard",
        "$ ls\nCargo.toml  src\n$ ",
        "",
        "✻ Working… (12s · esc to interrupt)",
        "  Showing detailed transcript · ctrl+o to toggle\n  ❯ Do you want to proceed?\n",
    ] {
        for harness in ["claude", "codex", "gemini", "agy", "grok", "cursor", "hermes", "shell", "pi"] {
            assert_ne!(read(harness, &screen(s)), ScreenSays::Prompt, "{harness}:\n{s}");
        }
    }
}

/// A menu that has scrolled up, with output under it, is gone.
#[test]
fn a_menu_above_later_output_is_gone() {
    let mut s = CLAUDE_RM.to_string();
    for i in 0..12 {
        s.push_str(&format!("\noutput line {i}"));
    }
    assert_eq!(read("claude", &rows(&s)), ScreenSays::Unknown);
}
