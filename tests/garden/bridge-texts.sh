#!/usr/bin/env bash
# The bridge release's ruled texts (PRD bridge 20.1 and 20.3, T31), pinned
# byte for byte in tests/garden/bridge-texts/:
#   whatsnew-0.46.20.md  the "### K2 becomes K5" and "### For agents" text,
#                        one block inside WHATS_NEW.md's "## 0.46.20" section
#   k5-move-first.txt    the first two sections of `k2 study k5-move`
#                        (cli/text/bridge/k5-move.txt, its {login} slot
#                        filled with ours), right after its title line and
#                        a blank line
# and the page keeps the rest of its checklist without the workspace .k5
# parts (they go on the 0.47.x page with the workspace move) or "the next
# release". That the CLI prints the page byte for byte is
# tests/cli/k5_bridge_study.sh. Offline: reads files only.
# Run: bash tests/garden/bridge-texts.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
python3 - "$HERE" <<'PY'
import os, sys
root = sys.argv[1]
def read(*p):
    with open(os.path.join(root, *p), encoding="utf-8", newline="") as f:
        return f.read()
fails = []
def check(ok, what):
    print(("  PASS: " if ok else "  FAIL: ") + what, file=sys.stdout if ok else sys.stderr)
    if not ok:
        fails.append(what)

# WHATS_NEW.md: the ## 0.46.20 section holds the ruled block once.
wn = read("WHATS_NEW.md")
want = read("tests", "garden", "bridge-texts", "whatsnew-0.46.20.md")
heads = [i for i, l in enumerate(wn.split("\n")) if l.startswith("## 0.46.20")]
check(len(heads) == 1, "WHATS_NEW.md has one ## 0.46.20 section")
if len(heads) == 1:
    start = wn.index("\n## 0.46.20") + 1
    nxt = wn.find("\n## ", start + 1)
    section = wn[start: nxt + 1 if nxt >= 0 else len(wn)]
    check(section.count(want) == 1, "its text holds PRD 20.1's block exactly, once")
    check(section.index(want) > 0 and section[section.index(want) - 2:section.index(want)] == "\n\n",
          "the block starts its own paragraph")
    check(section.count("### K2 becomes K5\n") == 1 and section.count("### For agents\n") == 1,
          "each heading once in the section")
    check(wn.count("### K2 becomes K5\n") == 1, "no second copy elsewhere in WHATS_NEW.md")

# The page as the CLI prints it (its slots filled with ours, as
# scripts/build-cli.sh does): title, blank, PRD 20.3's sections, blank, the rest.
import subprocess
page = subprocess.run([sys.executable, os.path.join(root, "scripts", "brand", "page_slots.py")],
                      input=read("cli", "text", "bridge", "k5-move.txt"), capture_output=True, text=True,
                      check=True).stdout
first = read("tests", "garden", "bridge-texts", "k5-move-first.txt")
title = "k2 study k5-move — get ready for the move to K5\n\n"
check(page.startswith(title + first + "\n"), "k5-move starts with its title and PRD 20.3's sections exactly")
rest = page[len(title + first + "\n"):]
for head in ("WHAT HAPPENS BY ITSELF (nothing to do)\n",
             "WHAT ONLY YOU CAN FIX: things you or your person wrote\n",
             "HOW TO WRITE IT SO IT LASTS\n",
             "WHEN YOU ARE DONE\n"):
    check(rest.count(head) == 1, f"the rest keeps {head.strip()!r}")
for gone in ("the next release", "next release", ".k5/", "unlink-k2", "AFTER THE MOVE",
             "<workspace>/.k2/", "move with the folder"):
    check(gone not in page, f"the page no longer says {gone!r}")
check(page.endswith("\n") and not page.endswith("\n\n"), "one newline at the end")
if fails:
    sys.exit(f"bridge-texts: {len(fails)} failed")
print("bridge-texts: ok")
PY
