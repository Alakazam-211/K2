#!/usr/bin/env bash
# release.sh's cleanup on a failed or stopped run (0.47.6 reviews of the
# rc.5 release-timing work), with stand-ins only (no build, VM, compute or
# GitHub):
#  - the EXIT trap ignores a second Ctrl-C / TERM: it still cancels the gate
#    jobs and removes the release lock, and the run ends with its own code;
#    this Mac's processes are stopped before the slow network calls;
#  - k2_mac_build_kill (Step 2's builds) gives a process that ignores TERM a
#    bounded grace, then KILL: the EXIT trap never hangs on it;
#  - k2_vm_smoke_bg_kill lets the VM smoke's own cleanup (stop and delete
#    its VM) finish: TERM goes to the smoke script, which ignores TERM while
#    cleaning up; and the real smoke script is written that way.
#
# Run with: bash tests/packaging/release-cleanup.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# A function from release.sh, as written.
fn() { awk -v n="$1" '$0 ~ "^"n"\\(\\) \\{" {on=1} on {print} on && /^}$/ {exit}' "$REL"; }

echo "the EXIT trap (k2_arch_gate_on_exit) under a second Ctrl-C / TERM:"
fn k2_arch_gate_on_exit > "$tmp/exit.sh"
grep -q "^k2_arch_gate_on_exit() {" "$tmp/exit.sh" && pass "found the EXIT trap" || fail "no EXIT trap" ""
cat > "$tmp/exit-run.sh" <<'RUN'
set -euo pipefail
log() { echo "$1" >> "$T_EV"; }
for f in k2_standalone_macos_daemon_kill k2_step105_kill k2_web_prebuild_kill k2_mac_build_kill k2_vm_smoke_bg_kill \
    k2cr_rolling_kill k2rg_mac_check_bg_kill k2_gates_bg_kill k2_intel_compute_cancel k2cr_cancel_open k2ccr_cancel_open \
    k2_upload_kill k2rg_local_clean_done k2_release_restore_leftovers; do
    eval "$f() { log $f; }"
done
k2rg_cancel_open() { log k2rg_cancel_open; }
# The slow network call: the test signals the run while it waits here.
k2_windows_bg_kill() { log windows-start; sleep 2; log windows-end; }
k2_compute_on() { return 0; }
_rt_finish() { log "timer $1"; }
k2_release_lock_release() { log lock-released; rm -f "$T_LOCK"; }
source "$1"
trap k2_arch_gate_on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
: > "$T_LOCK"
log started
exit 7
RUN
export T_EV="$tmp/ev" T_LOCK="$tmp/lock"
: > "$T_EV"
bash "$tmp/exit-run.sh" "$tmp/exit.sh" &
pid=$!
i=0; until grep -q windows-start "$T_EV"; do i=$((i + 1)); [ "$i" -lt 100 ] || break; sleep 0.05; done
kill -INT "$pid" 2>/dev/null || true
sleep 0.2
kill -TERM "$pid" 2>/dev/null || true
rc=0; wait "$pid" || rc=$?
ev="$(tr '\n' ' ' < "$T_EV")"
[ "$rc" = 7 ] && grep -qx windows-end "$T_EV" && grep -qx lock-released "$T_EV" && [ ! -e "$T_LOCK" ] && grep -qx "timer 7" "$T_EV" \
    && pass "Ctrl-C and TERM during its slow step: it finishes, removes the lock, ends with the run's own code (7)" || fail "masked rc=$rc" "$ev"
python3 -I - "$T_EV" <<'PY' && pass "this Mac's processes are stopped before the network calls; the gate jobs are cancelled" || fail "order" "$ev"
import sys
e = [l.strip() for l in open(sys.argv[1])]
i = e.index
local = ["k2_standalone_macos_daemon_kill", "k2_mac_build_kill", "k2_vm_smoke_bg_kill", "k2cr_rolling_kill", "k2rg_mac_check_bg_kill", "k2_gates_bg_kill"]
assert all(i(x) < i("windows-start") for x in local), e
assert i("k2rg_cancel_open") < i("lock-released") and i("k2_upload_kill") < i("lock-released"), e
assert i("k2_release_restore_leftovers") < i("lock-released"), e
PY

echo "k2_mac_build_kill: bounded (TERM, a grace, then KILL):"
cat > "$tmp/stubborn.sh" <<'S'
trap '' TERM
echo $$ > "$1"
while :; do sleep 0.1; done
S
out="$(bash -c 'set -euo pipefail
    source "$1/scripts/lib/build-binaries.sh"
    bash "$2" "$3" &
    K2_MAC_BUILD_PIDS="$!"
    i=0; until [ -s "$3" ]; do i=$((i + 1)); [ "$i" -lt 100 ] || break; sleep 0.05; done
    t0=$(date +%s)
    K2_MAC_BUILD_KILL_GRACE=1 k2_mac_build_kill
    echo "SECS=$(( $(date +%s) - t0 ))"
    kill -0 "$(cat "$3")" 2>/dev/null && echo ALIVE || echo GONE' _ "$ROOT" "$tmp/stubborn.sh" "$tmp/stubborn.pid" 2>&1)" || true
secs="$(printf '%s\n' "$out" | sed -n 's/^SECS=//p')"
printf '%s\n' "$out" | grep -qx GONE && [ -n "$secs" ] && [ "$secs" -le 3 ] \
    && pass "a build process that ignores TERM is KILLed after the grace (${secs}s), never waited on forever" || fail "hard kill" "$out"

echo "k2_vm_smoke_bg_kill: the smoke's own cleanup finishes (its VM stopped and deleted):"
{ fn k2_vm_smoke_bg_start; fn k2_vm_smoke_bg_kill; } > "$tmp/vm.sh"
# A smoke script with the real one's traps: cleanup on EXIT ignoring TERM,
# TERM and INT exit through it; it waits on a long command, as at a boot.
cat > "$tmp/smoke.sh" <<'S'
#!/bin/bash
set -euo pipefail
cleanup() {
  local rc=$?
  trap '' TERM INT
  echo "cleanup-start rc=$rc" >> "$T_VM_LOG"
  sleep 1
  echo "vm-deleted" >> "$T_VM_LOG"
}
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
echo "booting" >> "$T_VM_LOG"
sleep 31.7
S
chmod +x "$tmp/smoke.sh"
export T_VM_LOG="$tmp/vm.log"
: > "$T_VM_LOG"
out="$(bash -c 'set -euo pipefail
    source "$1/scripts/macos-daemon-helper-app.sh"
    _rt_start() { :; }; _rt_end() { :; }; _rt_span() { :; }
    PROJECT_DIR="$2"
    source "$3"
    k2_vm_smoke_bg_start "$4" dmg 9.9.9 >/dev/null
    i=0; until grep -q booting "$T_VM_LOG"; do i=$((i + 1)); [ "$i" -lt 100 ] || break; sleep 0.05; done
    t0=$(date +%s)
    k2_vm_smoke_bg_kill
    echo "SECS=$(( $(date +%s) - t0 ))"' _ "$ROOT" "$tmp/proj" "$tmp/vm.sh" "$tmp/smoke.sh" 2>&1)" || true
secs="$(printf '%s\n' "$out" | sed -n 's/^SECS=//p')"
grep -q "cleanup-start rc=143" "$T_VM_LOG" && grep -qx vm-deleted "$T_VM_LOG" && [ -n "$secs" ] && [ "$secs" -lt 10 ] \
    && pass "TERM to the smoke script: its cleanup ran to the end (the VM deleted), in ${secs}s" || fail "vm kill" "$out $(cat "$T_VM_LOG")"
! pgrep -fx "sleep 31.7" >/dev/null && pass "…and nothing of it is left running" || fail "vm leftovers" "$(pgrep -flx "sleep 31.7")"
python3 -I - "$ROOT/scripts/vm-newuser-pair-smoke.sh" <<'PY' && pass "the real smoke script: cleanup ignores TERM/INT first; TERM and INT exit through it" || fail "real smoke traps" ""
import re, sys
s = open(sys.argv[1]).read()
body = s[s.index("cleanup() {"):]
first = [l.strip() for l in body.splitlines()[1:6] if l.strip() and not l.strip().startswith("#")]
assert first[0] == "local rc=$?" and first[1] == "trap '' TERM INT", first
i = s.index("trap cleanup EXIT")
assert s.index("trap 'exit 143' TERM") > i and s.index("trap 'exit 130' INT") > i
PY
/bin/bash -n "$ROOT/scripts/vm-newuser-pair-smoke.sh" && pass "bash -n (bash 3.2) the smoke script" || fail "bash -n smoke" ""

echo "Step 2's stop check, the real build loop (stand-in builds):"
mkdir -p "$tmp/b/scripts"
printf '#!/bin/bash\nexit 0\n' > "$tmp/b/scripts/fetch-dfn3.sh"; chmod +x "$tmp/b/scripts/fetch-dfn3.sh"
cat > "$tmp/build-run.sh" <<'RUN'
set -euo pipefail
source "$1/scripts/lib/build-binaries.sh"
for f in k2_mac_target_check k2_mac_build_env k2_clear_failed_cmake_dirs k2_release_path_maps k2_mac_frontend_skip_args k2_mac_k5_cli_targets_check k2_mac_target_args; do eval "$f() { :; }"; done
k2_mac_k5_cli_target() { echo aarch64-apple-darwin; }
k2_mac_build_jobs() { K2_MAC_TAURI_JOBS=1 K2_MAC_SIDECAR_JOBS=1; }
# Sidecars end first (T_SIDECAR: 0 ok, else fail); tauri runs on (31.3 s).
_k2_mac_sidecar_cargo() { sleep 0.3; echo "sidecars-done" >> "$T_B"; return "${T_SIDECAR:-0}"; }
_k2_k5_cli_build_bg() { sleep 0.2; }
_k2_tauri_build_bg() { sleep 31.3; }
stop() { [ "${1:-}" = report ] && { echo "REPORT"; return 0; }; [ -e "$T_STOP" ]; }
cd "$2"
t0=$(date +%s)
rc=0
K2_MAC_BUILD_STOP_CHECK=stop K2_MAC_BUILD_STOP_POLL_SECS=0.2 K2_MAC_BUILD_KILL_GRACE=1 _k2_build_mac_binaries "$2/target/release/bundle/macos/K2.app" || rc=$?
echo "RC=$rc SECS=$(( $(date +%s) - t0 ))"
RUN
export T_B="$tmp/b.ev" T_STOP="$tmp/b.stop"
: > "$T_B"; rm -f "$T_STOP"
( i=0; until grep -q sidecars-done "$T_B" 2>/dev/null; do i=$((i + 1)); [ "$i" -lt 100 ] || break; sleep 0.05; done; sleep 0.5; : > "$T_STOP" ) &
out="$(bash "$tmp/build-run.sh" "$ROOT" "$tmp/b" 2>&1)" || true
wait
secs="$(printf '%s\n' "$out" | sed -n 's/^RC=1 SECS=//p')"
[ -n "$secs" ] && [ "$secs" -lt 10 ] && printf '%s\n' "$out" | grep -qx REPORT && printf '%s\n' "$out" | grep -q "FATAL: the Mac build was stopped" \
    && ! pgrep -fx "sleep 31.3" >/dev/null \
    && pass "a check that fails after the sidecars, while tauri still builds: stopped there (${secs}s), tauri killed, reported" || fail "stop after sidecars" "$out"
: > "$T_B"; rm -f "$T_STOP"
out="$(T_SIDECAR=101 bash "$tmp/build-run.sh" "$ROOT" "$tmp/b" 2>&1)" || true
secs="$(printf '%s\n' "$out" | sed -n 's/^RC=1 SECS=//p')"
[ -n "$secs" ] && [ "$secs" -lt 10 ] && printf '%s\n' "$out" | grep -q "FATAL: sidecar build" && ! pgrep -fx "sleep 31.3" >/dev/null \
    && pass "a sidecar build that fails: seen at once (${secs}s), not after tauri" || fail "sidecar fail" "$out"

echo "disk: the macOS check's own target dir is counted (release-preflight.sh):"
pf() { # <name> <dir> [env…]: k2_release_check_extra_space <tmp> <dir> 20; echoes rc
    local name="$1" dir="$2" rc=0; shift 2
    env "$@" bash -c 'set -euo pipefail; source "$1/scripts/lib/release-preflight.sh"; k2_release_check_extra_space "$2" "$3" 20 "the macOS check'"'"'s first build"' \
        _ "$ROOT" "$tmp" "$dir" > "$tmp/pf-$name.out" 2>&1 || rc=$?
    echo "$rc"
}
gb() { echo $(( $1 * 1024 * 1024 )); }
rc="$(pf low "$tmp/target/release-mac-check" K2_RELEASE_FREE_KB_OVERRIDE="$(gb 60)")"
[ "$rc" = 1 ] && grep -q "need 65.0 GB" "$tmp/pf-low.out" && grep -q "Nothing was deleted" "$tmp/pf-low.out" \
    && pass "on the release's own disk it needs the minimum (45) plus its 20 GB: 60 GB free stops the run" || fail "pf low rc=$rc" "$(cat "$tmp/pf-low.out")"
rc="$(pf ok "$tmp/target/release-mac-check" K2_RELEASE_FREE_KB_OVERRIDE="$(gb 70)")"
[ "$rc" = 0 ] && pass "70 GB free: on" || fail "pf ok rc=$rc" "$(cat "$tmp/pf-ok.out")"
rc="$(pf other /dev/k2-check K2_RELEASE_FREE_KB_OVERRIDE="$(gb 70)" K2_RELEASE_EXTRA_FREE_KB_OVERRIDE="$(gb 10)")"
[ "$rc" = 1 ] && grep -q "need 20.0 GB" "$tmp/pf-other.out" \
    && pass "on another mount (K2_RELEASE_MAC_CHECK_DIR elsewhere), that mount is checked: 10 GB there stops the run" || fail "pf other rc=$rc" "$(cat "$tmp/pf-other.out")"
python3 -I - "$REL" "$ROOT/scripts/lib/release-dry.sh" <<'PY' && pass "release.sh checks it before the approval when the dir is cold; a dry run uses the source checkout's dir (no second copy)" || fail "disk wiring" ""
import sys
rel, dry = (open(p).read() for p in sys.argv[1:3])
i = rel.index('k2_release_check_free_space "$PROJECT_DIR" || exit 1')
j = rel.index('k2_release_check_extra_space "$PROJECT_DIR" "$(k2rg_mac_check_dir "$PROJECT_DIR")"')
assert i < j < rel.index('k2sa_open_session "$VERSION" "$K2_SIGN_BASE"')
assert "k2rg_mac_check_cold \"$PROJECT_DIR\"" in rel[i:j + 200]
assert 'export K2_RELEASE_MAC_CHECK_DIR="${K2_RELEASE_MAC_CHECK_DIR:-$src/target/release-mac-check}"' in dry
PY

echo ""
echo "release-cleanup: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
