#!/usr/bin/env bash
# Every flag the k2-cli skill teaches is one its command's help knows.
#
# The skill (crates/k2-core/src/skills/content.rs) is hand-written, so a
# flag can drift from the command: it taught `k2 activity --workspace`, which
# the command refuses (its flag is --agent). This reads the skill as the
# daemon writes it (the teaching golden, which
# crates/k2-daemon/tests/permission_off_golden.rs keeps byte-identical to
# the skill), takes every `k2 <verb> [<sub>] … --flag` line inside a code
# fence (a `# comment` after it is ignored), and checks that the flag is in
# `k2 <verb> <sub> --help` or `k2 <verb> --help`.
#
# No daemon: help needs none (a closed port and a fake token stand in, as
# the other CLI tests do). HOME is sandboxed. A missing python3 is a FAIL.
# Run with: bash tests/cli/skill_flags_in_help.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"

SKILL="$PROJECT_ROOT/tests/golden/permission_off/daemon/teaching/k2-cli-skill.golden"
[ -f "$SKILL" ] || { echo "FAIL: the skill golden is missing: $SKILL" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

WORK="$(mktemp -d -t k2-skill-flags-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

python3 - "$SKILL" "$K2_CLI" "$WORK" <<'PY'
import os, re, subprocess, sys

skill, cli, home = sys.argv[1], sys.argv[2], sys.argv[3]
fenced = False
taught = {}
for line in open(skill, encoding="utf-8").read().splitlines():
    if line.startswith("```"):
        fenced = not fenced
        continue
    if not fenced:
        continue
    m = re.match(r"\s*k2 ([a-z][a-z-]*)(?: ([a-z][a-z-]*))?(.*)", line)
    if not m:
        continue
    verb, sub, rest = m.group(1), m.group(2), m.group(3).split("#")[0]
    for flag in re.findall(r"(?<![\w-])(--[a-z][a-z0-9-]*)", rest):
        taught.setdefault((verb, sub or ""), set()).add(flag)

# A closed port: help never connects; a command that tries fails loudly.
env = {
    "PATH": os.environ["PATH"],
    "HOME": home,
    "K2_PORT": "1",
    "K2_HOOK_TOKEN": "fake",
    "K2_PROJECT_PATH": home,
}
missing = []
for (verb, sub), flags in sorted(taught.items()):
    helps = [[verb, sub, "--help"], [verb, "--help"]] if sub else [[verb, "--help"]]
    text = ""
    for argv in helps:
        r = subprocess.run([cli] + argv, capture_output=True, text=True, env=env, timeout=30)
        text += r.stdout + r.stderr
    for flag in sorted(flags):
        if flag not in text:
            missing.append("k2 %s%s %s" % (verb, (" " + sub) if sub else "", flag))

# The read must have found the skill's commands, or this checks nothing.
if len(taught) < 20:
    print("FAIL: read only %d commands from the skill; the parser no longer fits it" % len(taught), file=sys.stderr)
    sys.exit(1)
for m in missing:
    print("FAIL: the k2-cli skill teaches `%s`, which its help doesn't name" % m, file=sys.stderr)
print("skill_flags_in_help: %d commands, %d flags not in help" % (len(taught), len(missing)))
sys.exit(1 if missing else 0)
PY
