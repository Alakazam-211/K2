#!/usr/bin/env bash
# Offline regression test for scripts/ci/mac-tests.sh CARGO_BUILD_JOBS isolation.
# Proves ambient CARGO_BUILD_JOBS (as injected by k2-node CPU hints) never
# defeats stage_core (default 2) or stage_daemon (default 1), while an explicit
# MAC_TESTS_BUILD_JOBS override applies to every cargo call in both stages and
# invalid values fail loudly before any cargo invocation.
# No real cargo or uname runs here. Run: bash tests/packaging/mac-tests-build-jobs.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
M="$ROOT/scripts/ci/mac-tests.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"; rm -f "$ROOT"/mac-tests-core.log "$ROOT"/mac-tests-daemon.log "$ROOT"/mac-tests-daemon.part.log "$ROOT"/mac-tests-start.mark' EXIT

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

mkdir -p "$T/bin" "$T/homes"

cat > "$T/bin/uname" <<'SH'
#!/bin/sh
echo "Darwin"
SH

cat > "$T/bin/cargo" <<'SH'
#!/bin/sh
sub="${1:-}"
jobs="${CARGO_BUILD_JOBS-<unset>}"
printf '%s\t%s\t%s\n' "$sub" "$jobs" "$*" >> "$FAKE_CARGO_LOG"
case "$sub" in
    metadata)
        cat "$FAKE_META"
        exit 0
        ;;
    build)
        echo "stub built: $*"
        exit 0
        ;;
    nextest)
        mkdir -p "$K2_LEFTOVER_PTYD_DIRS/home/.k2/run/ptyd"
        printf '%s' "$FAKE_DEAD_PID" > "$K2_LEFTOVER_PTYD_DIRS/home/.k2/run/ptyd/lock"
        echo "     Summary [ 0.1s] 1 test run: 1 passed, 0 skipped"
        exit 0
        ;;
    *)
        echo "unexpected cargo subcommand: $*" >&2
        exit 99
        ;;
esac
SH
chmod +x "$T/bin/uname" "$T/bin/cargo"

cat > "$T/meta.json" <<'JSON'
{"packages":[
 {"name":"k2-ptyd","targets":[]},
 {"name":"k2-deckrender","targets":[]},
 {"name":"k2-scenerender","targets":[]},
 {"name":"k2-core","targets":[{"name":"k2_core","kind":["lib"],"test":true}]},
 {"name":"k2-daemon","targets":[
   {"name":"k2_daemon","kind":["lib"],"test":true},
   {"name":"k2-daemon","kind":["bin"],"test":true},
   {"name":"it_mail","kind":["test"],"test":true}]}]}
JSON

FAKE_DEAD_PID="$(sh -c 'echo $$')"
export FAKE_META="$T/meta.json"
export FAKE_DEAD_PID
export K2_LEFTOVER_PTYD_DIRS="$T/homes"

reset_log() {
    : > "$T/cargo.log"
    rm -rf "$T/homes"/*
}

run_mac_tests() {
    local rc=0
    set +e
    OUT="$(env PATH="$T/bin:$PATH" FAKE_CARGO_LOG="$T/cargo.log" "$@" 2>&1)"
    rc=$?
    set -e
    RC="$rc"
}

assert_all_lines_have_jobs() {
    local desc="$1" want="$2" filter_re="$3"
    local matched wrong
    matched="$(grep -E "$filter_re" "$T/cargo.log" || true)"
    if [ -z "$matched" ]; then
        bad "$desc (no matching cargo calls in log: $(cat "$T/cargo.log"))"
        return
    fi
    wrong="$(printf '%s\n' "$matched" | awk -F '\t' -v w="$want" '$2 != w { print }')"
    if [ -n "$wrong" ]; then
        bad "$desc (expected CARGO_BUILD_JOBS=$want, got: $wrong)"
    else
        ok "$desc"
    fi
}

echo "1. Ambient CARGO_BUILD_JOBS=7 (both stages):"
reset_log
run_mac_tests env -u MAC_TESTS_BUILD_JOBS K2_JOB_CPUS=7 CARGO_BUILD_JOBS=7 bash "$M"
[ "$RC" = 0 ] && ok "both stages exit 0 with ambient CARGO_BUILD_JOBS=7" || bad "exit $RC: $OUT"
assert_all_lines_have_jobs "stage_core invokes cargo nextest with CARGO_BUILD_JOBS=2 (not 7)" "2" '^nextest	.*-p k2-core '
assert_all_lines_have_jobs "stage_daemon invokes cargo metadata with CARGO_BUILD_JOBS=1 (not 7)" "1" '^metadata	'
assert_all_lines_have_jobs "stage_daemon builds helpers with CARGO_BUILD_JOBS=1 (not 7)" "1" '^build	'
assert_all_lines_have_jobs "stage_daemon runs k2-daemon nextest binaries with CARGO_BUILD_JOBS=1 (not 7)" "1" '^nextest	.*-p k2-daemon '

echo "2. Ambient CARGO_BUILD_JOBS=7 (single-stage core and single-stage daemon):"
reset_log
run_mac_tests env -u MAC_TESTS_BUILD_JOBS K2_JOB_CPUS=7 CARGO_BUILD_JOBS=7 bash "$M" core
[ "$RC" = 0 ] && ok "core stage exits 0 with ambient CARGO_BUILD_JOBS=7" || bad "core exit $RC: $OUT"
assert_all_lines_have_jobs "single-stage core uses CARGO_BUILD_JOBS=2" "2" '^nextest	.*-p k2-core '

reset_log
run_mac_tests env -u MAC_TESTS_BUILD_JOBS K2_JOB_CPUS=7 CARGO_BUILD_JOBS=7 bash "$M" daemon
[ "$RC" = 0 ] && ok "daemon stage exits 0 with ambient CARGO_BUILD_JOBS=7" || bad "daemon exit $RC: $OUT"
assert_all_lines_have_jobs "single-stage daemon uses CARGO_BUILD_JOBS=1 for every cargo call" "1" '^(metadata|build|nextest)	'

echo "3. Explicit MAC_TESTS_BUILD_JOBS=3 overrides both stages despite ambient CARGO_BUILD_JOBS=7:"
reset_log
run_mac_tests env K2_JOB_CPUS=7 CARGO_BUILD_JOBS=7 MAC_TESTS_BUILD_JOBS=3 bash "$M"
[ "$RC" = 0 ] && ok "MAC_TESTS_BUILD_JOBS=3 exits 0" || bad "override exit $RC: $OUT"
assert_all_lines_have_jobs "stage_core honors MAC_TESTS_BUILD_JOBS=3" "3" '^nextest	.*-p k2-core '
assert_all_lines_have_jobs "stage_daemon honors MAC_TESTS_BUILD_JOBS=3 across metadata, builds, and nextest" "3" '^(metadata|build|nextest)	.*(metadata|build|-p k2-daemon )'

echo "4. Empty MAC_TESTS_BUILD_JOBS falls back to stage defaults (ignores ambient CARGO_BUILD_JOBS=7):"
reset_log
run_mac_tests env K2_JOB_CPUS=7 CARGO_BUILD_JOBS=7 MAC_TESTS_BUILD_JOBS="" bash "$M"
[ "$RC" = 0 ] && ok "empty MAC_TESTS_BUILD_JOBS exits 0" || bad "empty override exit $RC: $OUT"
assert_all_lines_have_jobs "empty MAC_TESTS_BUILD_JOBS keeps stage_core at 2" "2" '^nextest	.*-p k2-core '
assert_all_lines_have_jobs "empty MAC_TESTS_BUILD_JOBS keeps stage_daemon at 1" "1" '^(metadata|build|nextest)	.*(metadata|build|-p k2-daemon )'

echo "5. Invalid MAC_TESTS_BUILD_JOBS fails loudly before invoking cargo:"
for bad_val in 0 00 01 -1 abc 2.5 "1 2" " "; do
    reset_log
    run_mac_tests env K2_JOB_CPUS=7 CARGO_BUILD_JOBS=7 MAC_TESTS_BUILD_JOBS="$bad_val" bash "$M" core
    if [ "$RC" = 2 ] && [[ "$OUT" == *"MAC_TESTS_BUILD_JOBS must be a positive integer"* ]] && [ ! -s "$T/cargo.log" ]; then
        ok "rejects invalid MAC_TESTS_BUILD_JOBS='$bad_val' (exit 2, 0 cargo calls)"
    else
        bad "invalid MAC_TESTS_BUILD_JOBS='$bad_val': rc=$RC calls=$(wc -l < "$T/cargo.log") out=$OUT"
    fi
done

echo "mac-tests-build-jobs: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
