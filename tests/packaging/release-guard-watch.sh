#!/usr/bin/env bash
# scripts/release-guard-watch.sh (0.47.0 checklist H10): the K2 workspace's
# own daily guard. Green clears the state; a failed check raises a Thread
# line every run and one card per distinct failure; a check that couldn't
# run alarms only on the second run in a row; no card is lost when k2 fails.
# (The checks themselves: tests/packaging/k2-feed.sh "watch".)
#
# How: the script runs from a temp copy whose k2-feed.sh is a stand-in
# (prints the lines and exits with the code the test sets), and a k2
# stand-in first on PATH logs each call. Hermetic, loud.
# Bites: K2_GUARD_SCRIPT names another copy of the script.
# Run with: bash tests/packaging/release-guard-watch.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="${K2_GUARD_SCRIPT:-$ROOT/scripts/release-guard-watch.sh}"
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
show() { printf '%s\n' "$1" | sed 's/^/      | /' >&2; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/guard-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/scripts" "$WORK/stubs" "$WORK/state"
cp "$SCRIPT" "$WORK/scripts/release-guard-watch.sh"
cat >"$WORK/scripts/k2-feed.sh" <<'EOF'
#!/usr/bin/env bash
[ "$1" = watch ] || exit 2
echo "args: $*" >>"$CALL_LOG"
cat "$FEED_OUT"
exit "$(cat "$FEED_RC")"
EOF
cat >"$WORK/stubs/k2" <<'EOF'
#!/usr/bin/env bash
printf 'k2' >>"$CALL_LOG"; for a in "$@"; do printf ' [%s]' "$a" >>"$CALL_LOG"; done; echo >>"$CALL_LOG"
[ ! -f "$K2_DOWN" ] || exit 1
EOF
chmod +x "$WORK/stubs/k2"
LOG="$WORK/calls.log"
run() { # run <rc> <output> [args]
    local r="$1" o="$2"; shift 2
    printf '%s\n' "$o" >"$WORK/feed.out"; echo "$r" >"$WORK/feed.rc"
    : >"$LOG"
    set +e
    OUT="$(env PATH="$WORK/stubs:$PATH" CALL_LOG="$LOG" FEED_OUT="$WORK/feed.out" FEED_RC="$WORK/feed.rc" K2_DOWN="$WORK/k2.down" \
        K2_RELEASE_GUARD_STATE="$WORK/state" bash "$WORK/scripts/release-guard-watch.sh" "$@" 2>&1)"
    RC=$?
    set -e
}
cards() { grep -c '^k2 \[tickets\] \[ask\]' "$LOG" || true; }
threads() { grep -c '^k2 \[thread\] \[k2\]' "$LOG" || true; }

echo "== green =="
run 0 "OK: releases/latest is v0.46.20, the last K2 release"
[ "$RC" -eq 0 ] && [ "$(cards)" = 0 ] && [ "$(threads)" = 0 ] && ok "green: exit 0, no card, no Thread line" || { bad "green: exit $RC"; show "$OUT"; }
grep -q "OK: releases/latest" "$WORK/state/watch.log" && ok "the run is logged in the state folder" || bad "no watch.log"
run 0 "OK" --repo AlakazamLabs/K5
grep -qxF "args: watch --repo AlakazamLabs/K5" "$LOG" && ok "--repo is passed to the check" || { bad "--repo"; show "$(cat "$LOG")"; }

echo "== a failed check =="
F1="FAIL: releases/latest is 'v0.47.0 False False' (tag, draft, prerelease), not v0.46.20 published"
run 1 "$F1"
[ "$RC" -eq 1 ] && [ "$(cards)" = 1 ] && [ "$(threads)" = 1 ] && ok "a failure: exit 1, one card, one Thread line" || { bad "failure: exit $RC, cards $(cards), threads $(threads)"; show "$(cat "$LOG")"; }
grep -q '\[--kind\] \[fyi\] \[--priority\] \[1\]' "$LOG" && ok "the card is a priority-1 fyi" || { bad "the card's kind/priority"; show "$(cat "$LOG")"; }
grep -q "v0.47.0" "$LOG" && ok "the reason reaches the person" || bad "the reason is missing"
run 1 "$F1"
[ "$RC" -eq 1 ] && [ "$(cards)" = 0 ] && [ "$(threads)" = 1 ] && ok "the same failure again: a Thread line, no second card" || { bad "repeat: cards $(cards), threads $(threads)"; show "$(cat "$LOG")"; }
run 1 "FAIL: k2-feed/daemon-latest.json names '0.47.0', not the last K2 release 0.46.20"
[ "$(cards)" = 1 ] && ok "a different failure: a new card" || { bad "new failure: cards $(cards)"; show "$(cat "$LOG")"; }
run 0 "OK"
[ ! -e "$WORK/state/last-fail" ] && ok "green clears the failure" || bad "last-fail stayed"
run 1 "$F1"
[ "$(cards)" = 1 ] && ok "after green, the same failure carries a card again" || bad "no card after green"

echo "== a card that didn't go out is tried again =="
run 0 "OK"
touch "$WORK/k2.down"
run 1 "$F1"
[ "$RC" -eq 1 ] && [ ! -e "$WORK/state/last-fail" ] && ok "k2 down: still exit 1, the failure not marked as carded" || { bad "k2 down: exit $RC"; show "$OUT"; }
rm -f "$WORK/k2.down"
run 1 "$F1"
[ "$(cards)" = 1 ] && ok "the next run sends the card" || bad "the card was lost"

echo "== a check that couldn't run =="
run 0 "OK"
run 3 "CHECK-ERROR: couldn't read Alakazam-211/K2's releases/latest: error connecting"
[ "$RC" -eq 0 ] && [ "$(cards)" = 0 ] && [ "$(threads)" = 0 ] && ok "once: no alarm yet" || { bad "one check error: exit $RC"; show "$OUT"; }
run 3 "CHECK-ERROR: couldn't read Alakazam-211/K2's releases/latest: error connecting"
[ "$RC" -eq 1 ] && [ "$(cards)" = 1 ] && grep -q "couldn't run for 2 runs in a row" "$LOG" && ok "twice in a row: the alarm" || { bad "two check errors: exit $RC"; show "$(cat "$LOG")"; }
run 0 "OK"
run 3 "CHECK-ERROR: x"
[ "$RC" -eq 0 ] && [ "$(cards)" = 0 ] && ok "a green run resets the count" || { bad "count not reset"; show "$OUT"; }
run 7 "something broke"
[ "$RC" -eq 1 ] && [ "$(threads)" = 1 ] && ok "the check itself crashing alarms" || { bad "crash: exit $RC"; show "$OUT"; }

echo ""
echo "release-guard-watch: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
