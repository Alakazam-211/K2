#!/usr/bin/env bash
# The bridge release's page, `k2 study k5-move`: a topic while the bridge's
# page is on (cli/src/k5-bridge.sh's default, on in the bridge release, or
# K2_K5_BRIDGE_NOTICES=1 in a build that has it off).
#
#   bash tests/cli/k5_bridge_study.sh
#
# On (the default): the page is cli/text/bridge/k5-move.txt byte for byte
# (text and --json), and the list, the usage and the JSON name it once:
# the list after the last topic (before the blank line above Usage:), the
# usage and the JSON last. Off (a copy of cli/k2 with the default turned
# off): k5-move is an unknown topic (exit 2, the usual error) and the
# list, the usage and the JSON are cli/text/study's files exactly; the
# rigs' K2_K5_BRIDGE_NOTICES=1 turns it on there. The page's pinned text
# is tests/garden/bridge-texts.sh.
#
# Offline: each run gets an empty HOME and no K2_/K5_ settings (env -i),
# in a scratch folder. Never touches ~/.k2. The default runs the CLI under
# test (the k5 binary of brand k2 prints the list, the usage and the JSON
# itself, and hands the page to bash); the off copy is the bash.
set -euo pipefail
export LC_ALL=C

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"
PAGE="$ROOT/cli/text/bridge/k5-move.txt"
TEXT="$ROOT/cli/text/study"
# The catalog as the CLI prints it: its {company} slot filled with ours.
CATALOG="$(mktemp -t k2-k5-bridge-catalog-XXXXXX)"
python3 "$ROOT/scripts/brand/page_slots.py" < "$TEXT/_catalog.txt" > "$CATALOG"
# The page as the CLI prints it: its {login} slot filled with ours.
PAGE_FILE="$PAGE"
PAGE="$(mktemp -t k2-k5-bridge-page-XXXXXX)"
python3 "$ROOT/scripts/brand/page_slots.py" < "$PAGE_FILE" > "$PAGE"
LINE="  k5-move             Get ready for the move to K5: what moves, what to check, what keeps working"

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

SANDBOX="$(mktemp -d -t k2-k5-bridge-XXXXXX)"
trap 'rm -rf "$SANDBOX" "$CATALOG" "$PAGE"' EXIT
mkdir -p "$SANDBOX/home" "$SANDBOX/cwd"

# The off copy: the same script with the default turned off, once.
OFF="$SANDBOX/k2-off"
grep -c '^_K5_BRIDGE_NOTICES_DEFAULT=1$' "$CLI_BASH_SOURCE" | grep -qx 1 \
    && ok "cli/k2's default is on (one line)" || bad "cli/k2 has no single _K5_BRIDGE_NOTICES_DEFAULT=1 line"
sed 's/^_K5_BRIDGE_NOTICES_DEFAULT=1$/_K5_BRIDGE_NOTICES_DEFAULT=0/' "$CLI_BASH_SOURCE" > "$OFF"
chmod +x "$OFF"
grep -qx '_K5_BRIDGE_NOTICES_DEFAULT=1' "$ROOT/cli/src/k5-bridge.sh" \
    && ok "cli/src/k5-bridge.sh's default is on" || bad "cli/src/k5-bridge.sh's default is not 1"

# run <program> <out> [VAR=value ...] -- <args...>: stdout+stderr to <out>,
# the exit code to <out>.code.
run() {
    local script="$1" out="$2"
    shift 2
    local extra=()
    while [ "$1" != -- ]; do extra+=("$1"); shift; done
    shift
    set +e
    (cd "$SANDBOX/cwd" && env -i HOME="$SANDBOX/home" PATH="$PATH" ${extra[@]+"${extra[@]}"} "$script" "$@") >"$out" 2>&1
    echo $? >"$out.code"
    set -e
}

# on <label> <script> [VAR=value ...]: every form names the page, once, in its place.
on() {
    local label="$1" script="$2"
    shift 2
    run "$script" "$SANDBOX/page" "$@" -- study k5-move
    [ "$(cat "$SANDBOX/page.code")" = 0 ] && ok "$label: study k5-move exits 0" || bad "$label: study k5-move exit $(cat "$SANDBOX/page.code")"
    cmp -s "$SANDBOX/page" "$PAGE" && ok "$label: the page is cli/text/bridge/k5-move.txt byte for byte" || bad "$label: the page differs from cli/text/bridge/k5-move.txt"
    run "$script" "$SANDBOX/json" "$@" -- study k5-move --json
    python3 - "$SANDBOX/json" "$PAGE" <<'PY' && ok "$label: --json carries the page" || bad "$label: --json"
import json, sys
d = json.load(open(sys.argv[1]))
body = open(sys.argv[2]).read()
assert d == {"id": "k5-move", "body": body[:-1] if body.endswith("\n") else body}, d
PY
    run "$script" "$SANDBOX/list" "$@" -- study
    python3 - "$SANDBOX/list" "$CATALOG" "$LINE" <<'PY' && ok "$label: the list is the catalog with the line after the last topic" || bad "$label: the list"
import sys
got, base, line = open(sys.argv[1]).read(), open(sys.argv[2]).read(), sys.argv[3]
at = base.index("\nUsage: ")
assert base[at - 1] == "\n"
assert got == base[:at] + line + "\n" + base[at:], got[-400:]
PY
    run "$script" "$SANDBOX/usage" "$@" -- study --help
    { cat "$TEXT/_usage.txt"; echo "  k5-move"; } | cmp -s - "$SANDBOX/usage" \
        && ok "$label: the usage ends with it" || bad "$label: the usage"
    run "$script" "$SANDBOX/ids" "$@" -- study --json
    python3 - "$SANDBOX/ids" <<'PY' && ok "$label: the JSON list ends with it" || bad "$label: the JSON list"
import json, sys
t = json.load(open(sys.argv[1]))["topics"]
assert t[-1] == {"id": "k5-move", "title": "Getting ready for the move to K5"}, t[-1]
assert sum(1 for x in t if x["id"] == "k5-move") == 1
PY
}

# On: the default, and the rigs' switch on the off copy.
on "default" "$CLI_UNDER_TEST"
on "off copy + K2_K5_BRIDGE_NOTICES=1" "$OFF" K2_K5_BRIDGE_NOTICES=1

# Off.
run "$OFF" "$SANDBOX/off-page" -- study k5-move
[ "$(cat "$SANDBOX/off-page.code")" = 2 ] && ok "off: study k5-move exits 2" || bad "off: study k5-move exit $(cat "$SANDBOX/off-page.code")"
head -1 "$SANDBOX/off-page" | grep -qx "Error: unknown study topic 'k5-move'" \
    && ok "off: the unknown-topic error" || bad "off: $(head -1 "$SANDBOX/off-page")"
run "$OFF" "$SANDBOX/off-list" -- study
cmp -s "$SANDBOX/off-list" "$CATALOG" && ok "off: the list is cli/text/study/_catalog.txt" || bad "off: the list"
run "$OFF" "$SANDBOX/off-usage" -- study --help
cmp -s "$SANDBOX/off-usage" "$TEXT/_usage.txt" && ok "off: the usage is cli/text/study/_usage.txt" || bad "off: the usage"
run "$OFF" "$SANDBOX/off-ids" -- study --json
if grep -q 'k5-move' "$SANDBOX/off-ids"; then bad "off: the JSON names k5-move"; else ok "off: the JSON doesn't name k5-move"; fi
run "$OFF" "$SANDBOX/off-rig0" K2_K5_BRIDGE_NOTICES=0 -- study k5-move
[ "$(cat "$SANDBOX/off-rig0.code")" = 2 ] && ok "off: only 1 turns it on" || bad "off: K2_K5_BRIDGE_NOTICES=0 turned it on"

echo
echo "k5_bridge_study: $pass passed, $fail failed"
[ "$fail" = 0 ]
