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

echo "0.47.6: the macOS check, the VM smoke and the Linux fetch run beside the rest:"
L="$work/log-ok"
check 'before ok "cargo-macos     here, in the background" "Step 1.55: Signing approval" && grep -qx "mac-check-bg-start" "$L/ran.log"' \
    "the macOS check starts in the background with the gate jobs, before the approval" "$(grep -n "cargo-macos\|1.55" "$work/ok.out" | head)"
check 'before ok "Step 3.9: Pre-flight gates" "✓ cargo-macos     here, in the background" && before ok "✓ cargo-macos     here, in the background" "Step 4: Notarizing app"' \
    "Step 3.9 collects it, before Step 4" "$(grep -n "cargo-macos\|Step 3.9\|Step 4:" "$work/ok.out" | head)"
check 'grep -qx "compute-rolling-start" "$L/ran.log"' "Step 1.6c starts the rolling Linux fetch" "$(cat "$L/ran.log")"
check 'before ok "The VM pairing smoke runs in the background" "Step 7.9c:" && before ok "Step 7.9c:" "✓ VM pairing smoke passed." && before ok "✓ VM pairing smoke passed." "Step 8.6:"' \
    "the VM smoke runs in the background from Step 7.5 and is joined before Step 8.6 uploads anything" "$(grep -n "VM pairing\|Step 7.9c\|Step 8.6" "$work/ok.out")"
check 'grep -qF "  | " "$work/ok.out" && grep -qF "✓ /boot-status 200 (stub VM)" "$work/ok.out"' "its log is shown when it is joined" "$(grep -n "boot-status" "$work/ok.out")"
check 'grep -qE "^ +7\.5:vm-smoke +machine +ok" "$work/ok.out" && grep -qE "^ +3\.9:mac-check-bg +machine +ok" "$work/ok.out"' \
    "the step timings show both background runs" "$(grep -n "vm-smoke\|mac-check" "$work/ok.out")"

rc="$(rehearse vmfail T_VM_FAIL=1 T_VM_SLEEP=1)"
L="$work/log-vmfail"
check '[ "$rc" != 0 ] && grep -qF "FATAL: the clean-VM pairing smoke failed (rc=1, above)" "$work/vmfail.out" && grep -qF "stub VM failing on purpose" "$work/vmfail.out" && [ ! -e "$K2_RELEASE_LOCK" ]' \
    "a failed VM smoke stops the run with its log" "rc=$rc; $(tail_of vmfail)"
check '! grep -qF "Step 8.6:" "$work/vmfail.out" && ! grep -qF "Step 8.9: Committing" "$work/vmfail.out" && ! grep -qF "[dry] would: gh release create" "$work/vmfail.out" && grep -q "^DRY_EXIT=[1-9]" "$work/vmfail.out"' \
    "…before Step 8.6: nothing uploaded, signed or tagged" "$(tail_of vmfail)"

echo "0.47.6: a check that fails while Step 2 builds stops the build there:"
rc="$(rehearse buildstop T_GATES_RESULT=fail T_BUILD_SLEEP=20)"
L="$work/log-buildstop"
check '[ "$rc" != 0 ] && grep -qx "build-stopped" "$L/ran.log" && grep -qF "A pre-flight gate failed while Step 2 built: stopping the build now" "$work/buildstop.out"' \
    "a gate job that failed stops the build (not after it)" "rc=$rc; $(tail_of buildstop)"
check 'grep -qF "✗ vitest" "$work/buildstop.out" && grep -qF "FATAL: a pre-flight gate failed (above)." "$work/buildstop.out" && ! grep -qF "Step 3: Signing" "$work/buildstop.out"' \
    "…with the gate's ✗ line and FATAL, before Step 3 signs anything" "$(tail_of buildstop)"
check '[ "$(cat "$L/gates-state/windows-sign.hold" 2>&1)" = failed ] && grep -qx "gates-cancel" "$L/ran.log"' \
    "…the Windows signing is refused and the gate jobs cancelled" "$(cat "$L/ran.log")"
rc="$(rehearse macstop T_MAC_CHECK_FAIL=1 T_MAC_CHECK_SLEEP=1 T_BUILD_SLEEP=20)"
L="$work/log-macstop"
check '[ "$rc" != 0 ] && grep -qx "build-stopped" "$L/ran.log" && grep -qF "The macOS check failed while Step 2 built" "$work/macstop.out" && grep -qF "FATAL: the macOS cargo check failed (above)." "$work/macstop.out"' \
    "a failed macOS check stops the build" "rc=$rc; $(tail_of macstop)"
check '! grep -qF "Step 3: Signing" "$work/macstop.out" && ! grep -q "notarytool submit" "$L/xcrun.log" 2>/dev/null' \
    "…before Step 3 signs anything, nothing sent to Apple" "$(tail_of macstop)"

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
check '[ ! -e "$K2_RELEASE_LOCK" ]' "the release lock is gone after the failed run"

echo "TERM during the build kills what runs in the background:"
mkdir -p "$work/log-term"
: > "$work/log-term/forbidden.log"
L="$work/log-term"
(cd "$src" && exec env T_LOG="$L" T_GATES=compute T_GATES_RESULT=hang T_WIN_HANG=1 T_BUILD_SLEEP=3 T_MAC_CHECK_SLEEP=60 bash scripts/release.sh --dry-run "$V") > "$work/term.out" 2>&1 &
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
check 'dead "$L/mac-check-sleep.pid"' "the background macOS check is killed" "$(cat "$L/mac-check-sleep.pid" 2>&1)"
check '[ ! -e "$K2_RELEASE_LOCK" ]' "the release lock is gone"

echo "TERM while the VM smoke runs in the background: its cleanup finishes:"
mkdir -p "$work/log-vmterm"
: > "$work/log-vmterm/forbidden.log"
L="$work/log-vmterm"
(cd "$src" && exec env T_LOG="$L" T_GATES=compute T_VM_SLEEP=30 T_VM_CLEANUP_SLEEP=1 bash scripts/release.sh --dry-run "$V") > "$work/vmterm.out" 2>&1 &
pid=$!
i=0
until grep -q '^vm-smoke ' "$L/ran.log" 2>/dev/null; do
    i=$((i + 1))
    if [ "$i" -gt 900 ]; then kill "$pid" 2>/dev/null || true; break; fi
    sleep 0.1
done
kill -TERM "$pid"
rc=0
wait "$pid" || rc=$?
check '[ "$rc" = 143 ] && grep -q "^vm-cleanup rc=143$" "$L/ran.log"' "TERM ends the run (143) and the smoke's cleanup ran to its end (its VM deleted)" "rc=$rc; $(grep vm "$L/ran.log"; tail -15 "$work/vmterm.out")"
check '[ ! -e "$K2_RELEASE_LOCK" ] && grep -qx "gates-cancel" "$L/ran.log"' "the lock is gone and the gate jobs are cancelled" "$(cat "$L/ran.log")"

echo "release.sh wiring:"
REL="$ROOT/scripts/release.sh"
check 'sed -n "/^k2_arch_gate_on_exit() {/,/^}/p" "$REL" | grep -B1 "k2rg_cancel_open" | grep -q "k2_gates_bg_kill"' \
    "the EXIT trap kills the gate watcher right before cancelling the jobs"
for k in k2_mac_build_kill k2_vm_smoke_bg_kill k2_upload_kill k2cr_rolling_kill k2rg_mac_check_bg_kill; do
    check 'sed -n "/^k2_arch_gate_on_exit() {/,/^}/p" "$REL" | grep -q "^    $k || true$"' "the EXIT trap runs $k"
done
python3 -I - "$REL" <<'PY' && pass "release.sh order: VM smoke started at 7.5, 7.9c, joined before 8.6's upload, Step 8 signing and 8.9's tag" || fail "VM smoke order" ""
import sys
s = open(sys.argv[1]).read()
i = s.index
assert i('    k2_vm_smoke_bg_start "${K2_VM_SMOKE_CMD[@]}"') < i("\nk2_shadow_collect\n") < i("\nk2_vm_smoke_bg_join\n") \
    < i('echo "Step 8.6: Publishing web SPA') < i('k2dry_step 8 "Final U1/U2') < i('k2dry_step 8.9 ')
PY
check 'python3 -I -c "import sys; s=open(sys.argv[1]).read(); i=s.index; assert i(\"k2_gates_bg_start || exit 1\") < i(\"echo \\\"Step 1: Bumping version\") < i(\"k2_windows_bg_start\nk2_intel_compute_start\") < i(\"k2_build_mac_binaries \\\"target\") < i(\"k2_gates_bg_poll 2\") < i(\"k2_gates_bg_poll 3\") < i(\"    k2_gates_bg_collect\nelse\") < i(\"echo \\\"Step 4: Notarizing app\") < i(\"    k2_windows_bg_wait\n\")" "$REL"' \
    "release.sh order: gates watcher, bump, Windows, build, polls, Step 3.9 collect, Step 4, Step 9.5 wait"
check 'grep -q "^unset K2_WIN_SIGN_HOLD$" "$REL"' "a caller's K2_WIN_SIGN_HOLD is never used"
check 'bash -n "$REL"' "bash -n"

echo ""
echo "release-parallel: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
