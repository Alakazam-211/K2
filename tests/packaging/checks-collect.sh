#!/usr/bin/env bash
# scripts/ci/checks.sh runs every step after one fails and lists every
# failure at the end; --fail-fast stops at the first; a clean part passes.
# A made-up part (exported as part_selftest) stands in for web or rust-test:
# no bun, no cargo, no network.
set -euo pipefail
unset K2_CHECKS_WEB_JOBS K2_CI_PARALLEL_JOBS K2_JOB_CPUS K2_CHECKS_SKIP_VITEST || true
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0 fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

run() { # <out> [checks.sh args...]; prints the exit code
    local out="$1" rc=0; shift
    bash "$ROOT/scripts/ci/checks.sh" "$@" >"$out" 2>&1 || rc=$?
    echo "$rc"
}

# Two red steps with a green one between them and one after; the second red
# step has two commands, and the one after its failing command still runs.
part_selftest() {
    step "first red";  false
    step "green";      touch "$MARK/green"
    step "second red"; bash -c 'exit 3'; touch "$MARK/after-second"
    step "last green"; touch "$MARK/last"
}
export -f part_selftest
export MARK="$T/m"

mkdir -p "$MARK"
rc="$(run "$T/two" selftest)"
[ "$rc" = 1 ] && ok "two red steps: exit 1" || bad "two red steps: exit $rc: $(cat "$T/two")"
grep -q '^checks: selftest FAILED, 2 step(s):$' "$T/two" && ok "the summary counts both" || bad "summary: $(tail -5 "$T/two")"
grep -q '^  FAIL first red: false (exit 1)$' "$T/two" && ok "the summary names the first" || bad "first: $(tail -5 "$T/two")"
grep -qF "  FAIL second red: bash -c 'exit 3' (exit 3)" "$T/two" && ok "the summary names the second, with its exit code" || bad "second: $(tail -5 "$T/two")"
[ -f "$MARK/green" ] && [ -f "$MARK/after-second" ] && [ -f "$MARK/last" ] \
    && ok "every step after a red one ran" || bad "a step after a red one didn't run: $(ls "$MARK")"
! grep -q 'selftest passed' "$T/two" && ok "it never says passed" || bad "said passed"

rm -rf "$MARK"; mkdir -p "$MARK"
rc="$(run "$T/ff" --fail-fast selftest)"
[ "$rc" = 1 ] && ok "--fail-fast: exit 1" || bad "--fail-fast: exit $rc"
[ ! -f "$MARK/green" ] && ok "--fail-fast stops at the first red" || bad "--fail-fast ran on"

part_selftest() { step "one"; true; step "two"; touch "$MARK/two"; }
export -f part_selftest
rm -rf "$MARK"; mkdir -p "$MARK"
rc="$(run "$T/clean" selftest)"
[ "$rc" = 0 ] && grep -q '^checks: selftest passed$' "$T/clean" && [ -f "$MARK/two" ] \
    && ok "a clean part: exit 0, passed" || bad "clean: exit $rc: $(tail -3 "$T/clean")"

part_selftest() {
    step "parallel web batch"
    run_web_parallel_cmds \
        "touch '$MARK/p1'" \
        "echo 'boom-p2' >&2; exit 17" \
        "touch '$MARK/p3'"
}
export -f part_selftest
rm -rf "$MARK"; mkdir -p "$MARK"
rc=0; K2_CHECKS_WEB_JOBS=2 bash "$ROOT/scripts/ci/checks.sh" selftest >"$T/par" 2>&1 || rc=$?
[ "$rc" = 1 ] && [ -f "$MARK/p1" ] && [ -f "$MARK/p3" ] \
    && grep -q "boom-p2" "$T/par" \
    && grep -q "^checks: selftest FAILED, 1 step(s):$" "$T/par" \
    && grep -q "(exit 17)" "$T/par" \
    && ok "run_web_parallel_cmds runs siblings, keeps logs, reports exact exit code" \
    || bad "run_web_parallel_cmds fail: rc=$rc $(cat "$T/par")"

for bad_j in 0 00 08 09 abc; do
    rc=0; K2_CHECKS_WEB_JOBS="$bad_j" bash "$ROOT/scripts/ci/checks.sh" selftest >"$T/par-bad-$bad_j" 2>&1 || rc=$?
    [ "$rc" = 2 ] && grep -q "K2_CHECKS_WEB_JOBS must be a positive integer" "$T/par-bad-$bad_j" \
        && ok "K2_CHECKS_WEB_JOBS=$bad_j refused loudly (exit 2)" || bad "bad web jobs $bad_j: rc=$rc $(cat "$T/par-bad-$bad_j")"
done
for bad_j in 0 00 08; do
    rc=0; K2_CI_PARALLEL_JOBS="$bad_j" bash "$ROOT/scripts/ci/checks.sh" selftest >"$T/ci-bad-$bad_j" 2>&1 || rc=$?
    [ "$rc" = 2 ] && grep -q "K2_CI_PARALLEL_JOBS must be a positive integer" "$T/ci-bad-$bad_j" \
        && ok "K2_CI_PARALLEL_JOBS=$bad_j refused loudly (exit 2)" || bad "bad ci jobs $bad_j: rc=$rc $(cat "$T/ci-bad-$bad_j")"
done

part_selftest() {
    step "parallel non-numeric K2_JOB_CPUS fallback"
    run_web_parallel_cmds "touch '$MARK/ok-cpus'"
}
export -f part_selftest
rm -rf "$MARK"; mkdir -p "$MARK"
rc=0; K2_JOB_CPUS=abc bash "$ROOT/scripts/ci/checks.sh" selftest >"$T/par-cpus" 2>&1 || rc=$?
[ "$rc" = 0 ] && [ -f "$MARK/ok-cpus" ] \
    && ok "non-numeric K2_JOB_CPUS=abc falls back cleanly without crashing" || bad "K2_JOB_CPUS=abc: rc=$rc $(cat "$T/par-cpus")"

part_selftest() {
    step "parallel sigterm cleanup"
    run_parallel_cmds "echo \$\$ > '$MARK/child.pid'; sleep 30"
}
export -f part_selftest
rm -rf "$MARK"; mkdir -p "$MARK"
mkdir -p "$T/par-tmp"
TMPDIR="$T/par-tmp" bash "$ROOT/scripts/ci/checks.sh" selftest >"$T/par-term" 2>&1 &
CPID=$!
for _ in $(seq 50); do [ -s "$MARK/child.pid" ] && break; sleep 0.1; done
CHILDPID="$(cat "$MARK/child.pid" 2>/dev/null || true)"
kill -TERM "$CPID" 2>/dev/null || true
rc=0; wait "$CPID" || rc=$?
sleep 0.1
leftover="$(ls "$T/par-tmp" 2>/dev/null || true)"
if [ "$rc" != 0 ] && [ -z "$leftover" ] && { [ -z "$CHILDPID" ] || ! kill -0 "$CHILDPID" 2>/dev/null; }; then
    ok "SIGTERM during run_parallel_cmds kills worker child and cleans up temp dir"
else
    bad "SIGTERM parallel cleanup: rc=$rc child=$CHILDPID leftover=$leftover"
fi

export -nf part_selftest
rc="$(run "$T/none" selftest)"
[ "$rc" = 2 ] && ok "no part_selftest: usage, exit 2" || bad "no part_selftest: exit $rc"

echo "checks-collect: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
