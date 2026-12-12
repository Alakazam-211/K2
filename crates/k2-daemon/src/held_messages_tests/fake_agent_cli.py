#!/usr/bin/env python3
"""A stand-in for an agent's CLI, for held_prompt_tests.

It draws the screens of Claude Code and Codex (an input box, a permission
prompt, a question menu), takes typed input the way they do, and writes what
it received to a log, one JSON object a line:

  {"ev": "key", "hex": "..."}       bytes typed while a prompt was open
  {"ev": "answered", "by": "enter"} an Enter that picked the open prompt's option
  {"ev": "submit", "text": "..."}   the text in its input box, sent with Enter

argv: <claude|codex> <scene file> <log file>. A test changes the scene by
writing "<number> <scene>" to the scene file.
"""
import json
import os
import select
import sys
import termios
import tty

KIND, SCENE_FILE, LOG_FILE = sys.argv[1:4]
COLS = 100
RULE = "─" * COLS

CLAUDE_RM = [
    RULE,
    " Bash command",
    "",
    "   rm -rf build/cache",
    "   Remove the build cache",
    "",
    " Do you want to proceed?",
    " ❯ 1. Yes",
    "   2. Yes, and don't ask again for rm commands in /tmp/demo",
    "   3. No",
    "",
    " Esc to cancel · Tab to amend",
]
CLAUDE_QUESTION = [
    RULE,
    " ☐ Colour",
    "",
    "Which colour should the button be?",
    "",
    "❯ 1. Red",
    "     The brand's own",
    "  2. Blue",
    "     As it is today",
    "  3. Type something.",
    RULE,
    "  4. Chat about this",
    "",
    "Enter to select · ↑/↓ to navigate · Esc to cancel",
]
CODEX_RM = [
    "  Would you like to run the following command?",
    "",
    "  $ rm -rf build/cache",
    "",
    "› 1. Yes, proceed (y)",
    "  2. Yes, and don't ask again for commands that start with `rm` (p)",
    "  3. No, and tell Codex what to do differently (esc)",
    "",
    "  Press enter to confirm or esc to cancel",
]
QUOTED = [
    "⏺ It stopped at this prompt:",
    "",
    "  Do you want to proceed?",
    "  ❯ 1. Yes",
    "    2. Yes, and don't ask again",
    "    3. No",
    "",
    "  Esc to cancel · Tab to amend",
    "",
]

scene, seen, box, history, pending = "idle", "", "", [], b""


def note(**event):
    with open(LOG_FILE, "a") as f:
        f.write(json.dumps(event) + "\n")


def prompt():
    if scene in ("idle", "quoted", "trap", "other"):
        return None
    if KIND == "codex":
        return CODEX_RM
    return CLAUDE_QUESTION if scene == "question" else CLAUDE_RM


def input_box():
    lines = box.split("\n")
    if KIND == "codex":
        first = lines[0] if box else "Ask Codex to do anything"
        return ["› " + first] + ["  " + l for l in lines[1:]] + ["", "  gpt-5 · 97% context left"]
    return [RULE, "❯ " + lines[0]] + ["  " + l for l in lines[1:]] + [RULE, "  ? for shortcuts"]


def draw():
    rows = ["fake-agent-cli " + (seen or "0"), ""]
    if scene == "quoted":
        rows += QUOTED
    rows += history[-4:]
    rows += ["  Background tasks", "", "  (none)"] if scene == "other" else prompt() or input_box()
    sys.stdout.write("\x1b[2J\x1b[H" + "\r\n".join(rows))
    sys.stdout.flush()


def look_at_scene():
    global scene, seen
    try:
        words = open(SCENE_FILE).read().split()
    except OSError:
        return
    if len(words) == 2 and words[0] != seen:
        seen, scene = words
        draw()


def take(data):
    """One read from the terminal."""
    global scene, box, pending
    if prompt() is not None:
        note(ev="key", hex=data.hex())
        if b"\r" in data:
            note(ev="answered", by="enter")
            scene = "idle"
            draw()
        return
    data = pending + data
    pending = b""
    for mark in (b"\x1b[200~", b"\x1b[201~"):
        data = data.replace(mark, b"")
    cut = data.rfind(b"\x1b")
    if cut >= 0:
        data, pending = data[:cut], data[cut:]
    text = data.decode("utf-8", "replace")
    for part in text.replace("\r", "\x00\r\x00").split("\x00"):
        if part == "\r":
            if box:
                note(ev="submit", text=box)
                history.append("> " + box.split("\n")[0])
                box = ""
        else:
            box += part
    if scene == "trap" and box:
        # A prompt opens after the text went into the box, before its Enter.
        scene = "rm"
    draw()


old = termios.tcgetattr(0)
tty.setraw(0)
try:
    sys.stdout.write("\x1b[?2004h")
    draw()
    while True:
        ready, _, _ = select.select([0], [], [], 0.02)
        if ready:
            chunk = os.read(0, 65536)
            if not chunk:
                break
            take(chunk)
        look_at_scene()
finally:
    termios.tcsetattr(0, termios.TCSANOW, old)
