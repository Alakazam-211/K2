#!/usr/bin/env bash
# scripts/permission-cards/verb-list-gate.sh: a release run (K2_VERB_LIST_REQUIRED=1
# or --require-list) FAILS when the private verb list is missing or empty,
# never passes or skips; elsewhere a missing list is a loud skip. A list that
# matches the daemon's VERB_LIST_K_N table passes; one that doesn't fails.
# And release.sh's Step 0.5 runs the gate as a release (required).
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
GATE="$ROOT/scripts/permission-cards/verb-list-gate.sh"
pass=0
fail=0
ok() { pass=$((pass + 1)); echo "  ok: $1"; }
bad() { fail=$((fail + 1)); echo "  FAIL: $1"; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

run() { # run <env...> -- <args...>: sets rc, out (stdout+stderr)
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    out="$(env "${envs[@]}" bash "$GATE" "$@" 2>&1)"
    rc=$?
}

missing="$tmp/no-such-list.md"
empty="$tmp/empty.md"
: >"$empty"

run K2_VERB_LIST="$missing" K2_VERB_LIST_REQUIRED=1 --
[ "$rc" = 1 ] && echo "$out" | grep -q "FAILED: the private verb list is required" && ok "release run, missing list: fails" || bad "release run, missing list: rc=$rc $out"

run K2_VERB_LIST="$missing" K2_VERB_LIST_REQUIRED=0 -- --require-list
[ "$rc" = 1 ] && echo "$out" | grep -q "FAILED" && ok "--require-list, missing list: fails" || bad "--require-list, missing list: rc=$rc $out"

run K2_VERB_LIST="$empty" K2_VERB_LIST_REQUIRED=1 --
[ "$rc" = 1 ] && echo "$out" | grep -q "missing or empty" && ok "release run, empty list: fails" || bad "release run, empty list: rc=$rc $out"

run K2_VERB_LIST="$missing" K2_VERB_LIST_REQUIRED=0 --
[ "$rc" = 0 ] && echo "$out" | grep -q "SKIPPED (not a release run)" && ok "builder run, missing list: a loud skip" || bad "builder run, missing list: rc=$rc $out"

run K2_VERB_LIST="$missing" K2_VERB_LIST_REQUIRED=yes --
[ "$rc" = 2 ] && ok "a bad K2_VERB_LIST_REQUIRED is a usage error" || bad "bad required value: rc=$rc $out"

# A list built from the table itself: §5's K table holds every id.
python3 -I - "$ROOT/crates/k2-daemon/src/permission/generic_verb_tests.rs" "$tmp/good.md" "$tmp/extra.md" <<'PY'
import re, sys
table = open(sys.argv[1]).read()
start = table.index("const VERB_LIST_K_N")
end = table.index("];", start)
ids = sorted(set(re.findall(r'\("([A-Z]+-[0-9A-Za-z-]+)", Probe::', table[start:end])))
assert ids, "no ids in VERB_LIST_K_N"
rows = "".join(f"| {i} | made up |\n" for i in ids)
head = "# made-up verb list\n\n## 5. Lists\n\n### K: kept\n\n| ID | What |\n|---|---|\n"
open(sys.argv[2], "w").write(head + rows)
open(sys.argv[3], "w").write(head + rows + "| C-99999 | not in the table |\n")
PY
run K2_VERB_LIST="$tmp/good.md" K2_VERB_LIST_REQUIRED=1 --
[ "$rc" = 0 ] && echo "$out" | grep -q "all in the table" && ok "release run, matching list: passes" || bad "matching list: rc=$rc $out"

run K2_VERB_LIST="$tmp/extra.md" K2_VERB_LIST_REQUIRED=1 --
[ "$rc" = 1 ] && echo "$out" | grep -q "C-99999" && ok "release run, a list row not in the table: fails" || bad "extra row: rc=$rc $out"

# release.sh Step 0.5 runs it as a release, and fails the release on it.
if grep -q 'K2_VERB_LIST_REQUIRED=1 bash scripts/permission-cards/verb-list-gate.sh || { echo "FATAL: the verb-list gate failed' "$ROOT/scripts/release.sh"; then
    ok "release.sh Step 0.5 runs the gate required, and stops on it"
else
    bad "release.sh does not run the verb-list gate as a release"
fi

echo ""
echo "verb-list-gate: $pass passed, $fail failed"
[ "$fail" = 0 ]
