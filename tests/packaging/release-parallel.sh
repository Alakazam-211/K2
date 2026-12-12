#!/usr/bin/env bash
# release.sh's overlapping stages (0.47.5), end to end in the dry-run fixture
# (tests/packaging/fixtures/release-dry-fixture.sh: every external command
# stubbed, nothing built, signed, sent or published), with the gates on the
# K2 Compute path (T_GATES=compute):
#
#  - the gate jobs (sent before the approval) are waited on in the
#    background: Steps 1-3 run while they do (the stub gates end only once
#    Step 2's build has run), and Step 3.9 collects them before Step 4's
#    first notarization;
#  - the Windows build starts at Step 1.6c, before Step 2, sees the signing
#    hold while the gates run, and is awaited at Step 9.5;
#  - a failed gate stops the run with "FATAL: a pre-flight gate failed"
#    before Step 4 (nothing notarized) and refuses the Windows signing;
#  - a failed Windows build surfaces at Step 9.5 (a warning and a failed
#    rehearsal; FATAL with K2_REQUIRE_WINDOWS_NSIS=1);
#  - a run that fails, or is stopped with TERM, kills the gate watcher and
#    the Windows build (their sleeps are gone) and cancels the gate jobs.
#
# release.sh is macOS-only (BSD sed -i '', ditto), so this test is too.
# Run with: bash tests/packaging/release-parallel.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
check() { if eval "$1"; then pass "$2"; else fail "$2" "${3:-}"; fi; }

if [ "$(uname -s)" != Darwin ]; then
    echo "FAIL: release.sh (and so this test) runs on macOS only (BSD sed -i '', ditto)." >&2
    exit 1
fi

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
REAL_GIT="$(command -v git)"
work="$(mktemp -d -t k2-release-parallel-test)"
work="$(cd "$work" && pwd -P)"
V=0.46.96
trap 'rm -rf "$work" "/tmp/K2_${V}.zip" "/tmp/k2-node-macos-aarch64_${V}.zip"' EXIT
src="$work/src"
stub="$work/stub"
T_LOG="$work/log-fixture"
mkdir -p "$src" "$stub" "$T_LOG" "$work/home"
export T_LOG REAL_GIT
export HOME="$work/home"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
export GIT_CONFIG_NOSYSTEM=1

# shellcheck source=tests/packaging/fixtures/release-dry-fixture.sh
source "$ROOT/tests/packaging/fixtures/release-dry-fixture.sh"
k2_release_dry_fixture

export PATH="$stub:$PATH"
export K2_RELEASE_LOCK="$work/k2-release.lock"
export K2_RELEASE_NODE_BIN="$work/no-k2-node"
export K2_RELEASE_DRY_ROOT="$work/dry"

# rehearse <name> [env…]: a dry run with its own log dir ($work/log-<name>);
# output in $work/<name>.out; prints the exit code.
rehearse() {
    local name="$1" rc=0
    shift
    mkdir -p "$work/log-$name"
    : > "$work/log-$name/forbidden.log"
    (cd "$src" && env T_LOG="$work/log-$name" T_GATES=compute "$@" bash scripts/release.sh --dry-run "$V") > "$work/$name.out" 2>&1 || rc=$?
    echo "$rc"
}
# at <name> <fixed string>: the first output line holding it (0: none).
at() { local n; n="$(grep -nF -- "$2" "$work/$1.out" | head -1 | cut -d: -f1)"; echo "${n:-0}"; }
# before <name> <a> <b>: both lines are there, a first.
before() { local a b; a="$(at "$1" "$2")"; b="$(at "$1" "$3")"; [ "$a" -gt 0 ] && [ "$b" -gt 0 ] && [ "$a" -lt "$b" ]; }
dead() { [ -s "$1" ] && ! kill -0 "$(cat "$1")" 2>/dev/null; }
tail_of() { tail -40 "$work/$1.out"; }

echo "Gates on K2 Compute, everything passes:"
rc="$(rehearse ok)"
L="$work/log-ok"
check '[ "$rc" = 0 ] && grep -qx "DRY_EXIT=0" "$work/ok.out"' "the rehearsal passes (DRY_EXIT=0)" "rc=$rc; $(tail_of ok)"
check 'before ok "The gate jobs run on while Steps 1–3 build" "Step 1: Bumping version"' \
    "Step 0.5 leaves the gate jobs running and goes on to the bump" "$(tail_of ok)"
check 'grep -qF "cargo-linux is one of the gate jobs: checked with them at Step 3.9." "$work/ok.out" && ! grep -qx "linux-gate" "$L/ran.log"' \
    "Step 0.6 leaves the Linux gate to the jobs (no separate gate job)" "$(cat "$L/ran.log")"
check 'grep -qx "notarize-before-gates=0" "$L/gates-end.txt"' \
    "the gates ended after Step 2's build ran (they waited for it) and before any notarization" "$(cat "$L/gates-end.txt" 2>&1)"
check 'before ok "Step 2: Building release" "Step 3.9: Pre-flight gates" && before ok "Step 3.9: Pre-flight gates" "✓ cargo-linux" && before ok "✓ cargo-linux" "Pre-flight gates passed." && before ok "Pre-flight gates passed." "Step 4: Notarizing app"' \
    "Step 3.9 prints the gate lines and passes, after the build and before Step 4" "$(tail_of ok)"
check 'grep -qF "Linux build gate (Step 0.6): passed with the gates (cargo-linux, job stub0002)." "$work/ok.out"' \
    "Step 3.9 reports Step 0.6's gate from the cargo-linux job"
check 'before ok "Windows NSIS (AX41) started in background" "Step 2: Building release"' \
    "Windows starts at Step 1.6c, before the Mac build" "$(grep -n "Windows\|Step 2" "$work/ok.out" | head)"
check 'grep -qx "windows-sign-hold $L/gates-state/windows-sign.hold pending" "$L/ran.log"' \
    "the Windows build ran while the gates did, and its signing was held" "$(grep windows "$L/ran.log")"
check '[ ! -e "$L/gates-state/windows-sign.hold" ]' "the hold is gone once the gates passed"
check 'before ok "Step 9.5: Windows NSIS installer" "Waiting for background Windows NSIS build"' \
    "the Windows build is awaited at Step 9.5" "$(grep -n "9.5\|Windows NSIS" "$work/ok.out" | head)"
check '[ "$(grep -c "^windows " "$L/ran.log")" = 1 ]' "exactly one Windows build" "$(grep "^windows" "$L/ran.log")"
check '[ "$(grep -c "notarytool submit" "$L/xcrun.log")" = 3 ]' "the three notarizations still ran" "$(cat "$L/xcrun.log")"
check '[ ! -s "$L/forbidden.log" ]' "no publishing stand-in was called" "$(cat "$L/forbidden.log")"

echo "A gate fails:"
rc="$(rehearse gatefail T_GATES_RESULT=fail)"
L="$work/log-gatefail"
check '[ "$rc" != 0 ] && grep -qF "FATAL: a pre-flight gate failed (above)." "$work/gatefail.out" && grep -qF "✗ vitest" "$work/gatefail.out"' \
    "the run stops with the gate's ✗ line and FATAL" "rc=$rc; $(tail_of gatefail)"
check '! grep -qF "Step 4: Notarizing app" "$work/gatefail.out" && ! grep -q "notarytool submit" "$L/xcrun.log" 2>/dev/null' \
    "it stops before Step 4: nothing was sent to Apple" "$(cat "$L/xcrun.log" 2>&1)"
check 'grep -q "^DRY_EXIT=[1-9]" "$work/gatefail.out"' "the rehearsal fails (DRY_EXIT != 0)" "$(tail_of gatefail)"
check '[ "$(cat "$L/gates-state/windows-sign.hold" 2>&1)" = failed ]' "the Windows signing hold says failed (its broker signs nothing)" \
    "$(cat "$L/gates-state/windows-sign.hold" 2>&1)"
check 'grep -qx "gates-cancel" "$L/ran.log"' "the EXIT trap cancels the gate jobs" "$(cat "$L/ran.log")"

echo "The Windows build fails:"
rc="$(rehearse winfail T_WIN_FAIL=1)"
check 'grep -qF "WARNING: Windows NSIS failed or skipped upload (rc=1)" "$work/winfail.out" && grep -qF "windows: stub build failing on purpose" "$work/winfail.out"' \
    "Step 9.5 shows the background build's log and warns" "$(tail_of winfail)"
check 'grep -q "^DRY_EXIT=[1-9]" "$work/winfail.out" && before winfail "Step 9.5: Windows NSIS installer" "WARNING: Windows NSIS failed"' \
    "the rehearsal fails at Step 9.5 (DRY_EXIT != 0)" "rc=$rc; $(tail_of winfail)"
rc="$(rehearse winreq T_WIN_FAIL=1 K2_REQUIRE_WINDOWS_NSIS=1)"
check '[ "$rc" != 0 ] && grep -qF "FATAL: Windows NSIS failed (rc=1) and K2_REQUIRE_WINDOWS_NSIS=1." "$work/winreq.out"' \
    "K2_REQUIRE_WINDOWS_NSIS=1: FATAL" "rc=$rc; $(tail_of winreq)"

echo "A run that fails mid-build kills what runs in the background:"
rc="$(rehearse abort T_GATES_RESULT=hang T_WIN_HANG=1 T_BUILD_SLEEP=2 T_BUILD_FAIL=1)"
L="$work/log-abort"
check '[ "$rc" != 0 ] && grep -qF "stub build failing on purpose" "$work/abort.out"' "the run fails at Step 2" "rc=$rc; $(tail_of abort)"
check 'dead "$L/gates-sleep.pid"' "the gate watcher's wait is killed" "$(cat "$L/gates-sleep.pid" 2>&1)"
check 'dead "$L/win-sleep.pid"' "the Windows build is killed" "$(cat "$L/win-sleep.pid" 2>&1)"
check 'grep -qx "gates-cancel" "$L/ran.log"' "the gate jobs are cancelled" "$(cat "$L/ran.log")"

echo "TERM during the build kills what runs in the background:"
mkdir -p "$work/log-term"
: > "$work/log-term/forbidden.log"
L="$work/log-term"
(cd "$src" && exec env T_LOG="$L" T_GATES=compute T_GATES_RESULT=hang T_WIN_HANG=1 T_BUILD_SLEEP=3 bash scripts/release.sh --dry-run "$V") > "$work/term.out" 2>&1 &
pid=$!
i=0
until grep -q '^build ' "$L/ran.log" 2>/dev/null && [ -s "$L/win-sleep.pid" ] && [ -s "$L/gates-sleep.pid" ]; do
    i=$((i + 1))
    if [ "$i" -gt 600 ]; then kill "$pid" 2>/dev/null || true; break; fi
    sleep 0.1
done
kill -TERM "$pid"
rc=0
wait "$pid" || rc=$?
check '[ "$rc" = 143 ]' "TERM ends the run with 143" "rc=$rc; $(tail -20 "$work/term.out")"
check 'dead "$L/gates-sleep.pid"' "the gate watcher's wait is killed" "$(cat "$L/gates-sleep.pid" 2>&1)"
check 'dead "$L/win-sleep.pid"' "the Windows build is killed" "$(cat "$L/win-sleep.pid" 2>&1)"
check 'grep -qx "gates-cancel" "$L/ran.log"' "the gate jobs are cancelled" "$(cat "$L/ran.log")"

echo "release.sh wiring:"
REL="$ROOT/scripts/release.sh"
check 'sed -n "/^k2_arch_gate_on_exit() {/,/^}/p" "$REL" | grep -B1 "k2rg_cancel_open" | grep -q "k2_gates_bg_kill"' \
    "the EXIT trap kills the gate watcher right before cancelling the jobs"
check 'python3 -I -c "import sys; s=open(sys.argv[1]).read(); i=s.index; assert i(\"k2_gates_bg_start || exit 1\") < i(\"echo \\\"Step 1: Bumping version\") < i(\"k2_windows_bg_start\nk2_intel_compute_start\") < i(\"k2_build_mac_binaries \\\"target\") < i(\"k2_gates_bg_poll 2\") < i(\"k2_gates_bg_poll 3\") < i(\"    k2_gates_bg_collect\nelse\") < i(\"echo \\\"Step 4: Notarizing app\") < i(\"    k2_windows_bg_wait\n\")" "$REL"' \
    "release.sh order: gates watcher, bump, Windows, build, polls, Step 3.9 collect, Step 4, Step 9.5 wait"
check 'grep -q "^unset K2_WIN_SIGN_HOLD$" "$REL"' "a caller's K2_WIN_SIGN_HOLD is never used"
check 'bash -n "$REL"' "bash -n"

echo ""
echo "release-parallel: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
