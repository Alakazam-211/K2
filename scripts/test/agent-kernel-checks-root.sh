#!/usr/bin/env bash
# agent-kernel-checks-root.sh — the Agent Isolation kernel checks (root
# helper protocol 23, k2_root_proto::agent_badge) on a real kernel as root,
# on the isolation test box. bpf() is refused in compute jobs, so the rows
# run on the box only.
#
#   scripts/test/agent-kernel-checks-root.sh <ssh-host> [--sha REV] [--test NAME] [--out DIR]
#
# 1. Builds k2-root-helper's test binary for x86_64 Linux on K2 Compute (never
#    on this Mac) at REV (default HEAD), on an ubuntu@24.04 node, kept as an
#    artifact and fetched.
# 2. Copies it to <ssh-host>:/tmp/k2-kernel-checks/ and runs, as root, every
#    `badge_root` row (or NAME), one at a time:
#      K2B_ARTIFACTS=/tmp/k2-kernel-checks/artifacts k2-root-helper-tests --ignored badge_root --test-threads=1 --nocapture
# 3. Copies the artifacts back to DIR (default ./kernel-checks-artifacts): each
#    program's translated dump and level-2 verifier log, the patch values,
#    the pins, the unload report, the recursion misses, and the run's log.
#
# The rows load the checks for the whole box while they run and unload them
# on every path; they make and remove their own cgroups under the agent
# slices (k2b-roottest-*, k2b-selftest-*), one beside them, and sockets in
# /run. Before: nothing pinned at /sys/fs/bpf/k2 (else run
# `sudo /usr/local/libexec/k2-root-helper badge-unload` first). The ssh user needs passwordless
# sudo, and the agent slices must be set up (agents setup). Exit status = the
# tests'.
#
# --expect-fail: for a bite. Build from a throwaway commit with one line
# broken (never on the branch), run the row it pins with --test, and the run
# passes only when that row FAILS. The unload rows' bite: in badge_sys.rs
# dev_copies, `if info.name == "k2b_dev" {` -> `if true {` (off would then
# detach C1's program too); row badge_root_after_an_unload_the_device_rule_still_decides.
#
# Box checks with the 0.46.20 head installed (daemon, ptyd, root helper 23)
# are run by hand in the same window and recorded in the run log; among
# them, with a live enrolled fenced session: an unload (off, or a fault)
# leaves the socket block in force (an outside connect is still refused, by
# the block, with its log line) and C1's device rule (other ptys refused).
#
# Inside the compute job this same script runs with --build-job.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_REL="kernel-checks-test"

# Box rows outside the root helper: tests of other crates whose real-kernel
# branch only runs with no job sandbox's seccomp filter in front of them
# (on compute the socket block's record row takes its outer-filter branch;
# here it must log io_uring_setup). Run as the ssh user, after the root
# rows. "<binary> <exact test name>".
BOX_ROWS=(
    "k2-core-tests agent_sockblock::run_tests::a_session_under_the_block_recorded"
)

lib_test_exe() { # lib_test_exe <package> <lib target name>
    cargo test --locked -p "$1" --lib --no-run --message-format=json \
        | python3 -c 'import json,sys
want = sys.argv[1]
for l in sys.stdin:
    try: m = json.loads(l)
    except ValueError: continue
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == want and m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"])' "$2"
}

build_job() {
    cd "$ROOT"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
    local exe core
    exe="$(lib_test_exe k2-root-helper k2_root_helper)"
    [ -n "$exe" ] && [ -x "$exe" ] || { echo "FATAL: no k2-root-helper test binary" >&2; exit 1; }
    core="$(lib_test_exe k2-core k2_core)"
    [ -n "$core" ] && [ -x "$core" ] || { echo "FATAL: no k2-core test binary" >&2; exit 1; }
    rm -rf "$OUT_REL"
    mkdir -p "$OUT_REL"
    cp "$exe" "$OUT_REL/k2-root-helper-tests"
    cp "$core" "$OUT_REL/k2-core-tests"
    if command -v strip >/dev/null; then strip --strip-debug "$OUT_REL/k2-root-helper-tests" "$OUT_REL/k2-core-tests"; fi
    (cd "$OUT_REL" && sha256sum k2-root-helper-tests k2-core-tests)
}

if [ "${1:-}" = "--build-job" ]; then
    build_job
    exit 0
fi

HOST="${1:-}"
[ -n "$HOST" ] || { echo "usage: scripts/test/agent-kernel-checks-root.sh <ssh-host> [--sha REV] [--test NAME] [--out DIR]" >&2; exit 2; }
shift
SHA="HEAD"
NAME="badge_root"
OUT="./kernel-checks-artifacts"
EXPECT_FAIL=0
while [ $# -gt 0 ]; do
    case "$1" in
        --sha) SHA="${2:?}"; shift 2 ;;
        --test) NAME="${2:?}"; shift 2 ;;
        --out) OUT="${2:?}"; shift 2 ;;
        --expect-fail) EXPECT_FAIL=1; shift ;;
        *) echo "usage: unknown argument $1" >&2; exit 2 ;;
    esac
done

tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-kernel-checks.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

echo "== build on K2 Compute (ubuntu@24.04, $SHA)"
if ! k2 compute run --sha "$SHA" --distro ubuntu@24.04 --needs cmake@3 --cpus 8 --mem 28G \
    --stall-timeout off --artifact "$OUT_REL/*" \
    -- bash scripts/test/agent-kernel-checks-root.sh --build-job 2>&1 | tee "$tmp/build.log"; then
    echo "FATAL: the build job didn't run or failed" >&2
    exit 1
fi
job="$(sed -n -E 's/^\[k2 compute\] job ([0-9a-f]+) on .*/\1/p' "$tmp/build.log" | head -1)"
[ -n "$job" ] || { echo "FATAL: no job id in the build output" >&2; exit 1; }
grep -q '^\[k2 compute\] exit 0 ' "$tmp/build.log" || { echo "FATAL: the build job $job failed" >&2; exit 1; }
mkdir -p "$tmp/bin"
k2 compute fetch "$job" --out "$tmp/bin" --over-relay
bin="$(find "$tmp/bin" -name k2-root-helper-tests -type f | head -1)"
[ -f "$bin" ] || { echo "FATAL: the fetched artifacts lack k2-root-helper-tests" >&2; exit 1; }
core_bin="$(find "$tmp/bin" -name k2-core-tests -type f | head -1)"
[ -f "$core_bin" ] || { echo "FATAL: the fetched artifacts lack k2-core-tests" >&2; exit 1; }

REMOTE=/tmp/k2-kernel-checks
echo "== copy to $HOST:$REMOTE"
ssh "$HOST" "sudo rm -rf $REMOTE && mkdir -p $REMOTE/artifacts && chmod 0755 $REMOTE"
scp -q "$bin" "$core_bin" "$HOST:$REMOTE/"
ssh "$HOST" "chmod 0755 $REMOTE/k2-root-helper-tests $REMOTE/k2-core-tests && $REMOTE/k2-root-helper-tests --list >/dev/null" \
    || { echo "FATAL: the test binary doesn't run on $HOST (glibc?)" >&2; exit 1; }
ssh "$HOST" "test ! -e /sys/fs/bpf/k2" || { echo "FATAL: /sys/fs/bpf/k2 is there: run sudo /usr/local/libexec/k2-root-helper badge-unload on $HOST first" >&2; exit 1; }

echo "== run on $HOST (root)"
status=0
# shellcheck disable=SC2029 # expanded here on purpose
ssh "$HOST" "cd / && uname -r && cat /sys/kernel/security/lsm; echo; cat /sys/kernel/security/lockdown; sudo env K2B_ARTIFACTS=$REMOTE/artifacts $REMOTE/k2-root-helper-tests --ignored $NAME --test-threads=1 --nocapture" 2>&1 | tee "$tmp/run.log" || status=$?
# The box rows of other crates, with a full run only (not --test NAME).
if [ "$NAME" = badge_root ]; then
    for row in "${BOX_ROWS[@]}"; do
        read -r rbin rtest <<< "$row"
        echo "== box row: $rtest"
        # shellcheck disable=SC2029 # expanded here on purpose
        ssh "$HOST" "cd /tmp && $REMOTE/$rbin --exact $rtest --test-threads=1 --nocapture" 2>&1 | tee -a "$tmp/run.log" || status=$?
    done
fi
echo "== after: nothing of ours left"
ssh "$HOST" "test ! -e /sys/fs/bpf/k2 && ! sudo bpftool prog show 2>/dev/null | grep -q k2b_ && ! ls /sys/fs/cgroup/k2agents.slice/k2agents-fenced.slice | grep -q -E '^k2b-(selftest|roottest)-'" \
    || { echo "FATAL: something of the checks is left on $HOST" >&2; status=1; }

mkdir -p "$OUT"
ssh "$HOST" "sudo tar -C $REMOTE -cf - artifacts" | tar -C "$OUT" -xf -
cp "$tmp/run.log" "$OUT/run.log"
echo "== artifacts in $OUT"
if [ "$EXPECT_FAIL" = 1 ]; then
    if [ "$status" = 0 ]; then echo "BITE: NOT caught (the row still passes)" >&2; exit 1; fi
    echo "BITE: caught (the row fails)"; exit 0
fi
exit "$status"
