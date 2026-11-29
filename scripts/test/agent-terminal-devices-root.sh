#!/usr/bin/env bash
# agent-terminal-devices-root.sh — fenced sessions' terminal devices in
# their cgroup (a cgroup device program, k2_root_proto::agent_devices), on a
# real kernel as root, on a THROWAWAY Linux box.
#
#   scripts/test/agent-terminal-devices-root.sh <ssh-host> [--sha REV] [--uid UID] [--test NAME]
#
# 1. Builds k2-core's test binary for x86_64 Linux on K2 Compute (never on
#    this Mac) at REV (default HEAD), on an ubuntu@24.04 node (glibc matches
#    the box; DEVICE_TEST_DISTRO='' for any), kept as an artifact and fetched.
# 2. Copies it to <ssh-host>:/tmp/k2-terminal-devices/ and runs, as root:
#      K2_DEVICE_TEST_UID=<UID> k2-core-tests --ignored --exact <NAME> --nocapture
#    NAME defaults to agent_fence::device_tests::terminal_devices_in_the_cgroup;
#    UID (default 64123) must be a uid nobody on the box uses. tmux must be
#    installed there (installed with apt if missing).
#
# The test makes and removes its own cgroups under /sys/fs/cgroup and a
# socket in /tmp. The ssh user needs passwordless sudo. Exit status = the test's.
#
# Inside the compute job this same script runs with --build-job.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_REL="terminal-devices-test"

build_job() {
    cd "$ROOT"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
    local exe
    exe="$(cargo test --locked -p k2-core --lib --no-run --message-format=json \
        | python3 -c 'import json,sys
for l in sys.stdin:
    try: m = json.loads(l)
    except ValueError: continue
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == "k2_core" and m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"])')"
    [ -n "$exe" ] && [ -x "$exe" ] || { echo "FATAL: no k2-core test binary" >&2; exit 1; }
    rm -rf "$OUT_REL"
    mkdir -p "$OUT_REL"
    cp "$exe" "$OUT_REL/k2-core-tests"
    if command -v strip >/dev/null; then strip --strip-debug "$OUT_REL/k2-core-tests"; fi
    (cd "$OUT_REL" && sha256sum k2-core-tests)
}

if [ "${1:-}" = "--build-job" ]; then
    build_job
    exit 0
fi

HOST="${1:-}"
[ -n "$HOST" ] || { echo "usage: scripts/test/agent-terminal-devices-root.sh <ssh-host> [--sha REV] [--uid UID] [--test NAME]" >&2; exit 2; }
shift
SHA="HEAD"
UID_="64123"
NAME="agent_fence::device_tests::terminal_devices_in_the_cgroup"
while [ $# -gt 0 ]; do
    case "$1" in
        --sha) SHA="${2:?}"; shift 2 ;;
        --uid) UID_="${2:?}"; shift 2 ;;
        --test) NAME="${2:?}"; shift 2 ;;
        *) echo "usage: unknown argument $1" >&2; exit 2 ;;
    esac
done
DISTRO="${DEVICE_TEST_DISTRO-ubuntu@24.04}"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-terminal-devices.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

echo "== build on K2 Compute (${DISTRO:-any distro}, $SHA)"
distro_arg=()
[ -n "$DISTRO" ] && distro_arg=(--distro "$DISTRO")
if ! k2 compute run --sha "$SHA" ${distro_arg[@]+"${distro_arg[@]}"} --needs cmake@3 --cpus 8 --mem 28G \
    --stall-timeout off --artifact "$OUT_REL/*" \
    -- bash scripts/test/agent-terminal-devices-root.sh --build-job 2>&1 | tee "$tmp/build.log"; then
    echo "FATAL: the build job didn't run or failed" >&2
    exit 1
fi
job="$(sed -n -E 's/^\[k2 compute\] job ([0-9a-f]+) on .*/\1/p' "$tmp/build.log" | head -1)"
[ -n "$job" ] || { echo "FATAL: no job id in the build output" >&2; exit 1; }
grep -q '^\[k2 compute\] exit 0 ' "$tmp/build.log" || { echo "FATAL: the build job $job failed" >&2; exit 1; }
mkdir -p "$tmp/bin"
k2 compute fetch "$job" --out "$tmp/bin" --over-relay
bin="$(find "$tmp/bin" -name k2-core-tests -type f | head -1)"
[ -f "$bin" ] || { echo "FATAL: the fetched artifacts lack k2-core-tests" >&2; exit 1; }

REMOTE=/tmp/k2-terminal-devices
echo "== copy to $HOST:$REMOTE"
ssh "$HOST" "rm -rf $REMOTE && mkdir -p $REMOTE && chmod 0755 $REMOTE"
scp -q "$bin" "$HOST:$REMOTE/"
ssh "$HOST" "chmod 0755 $REMOTE/k2-core-tests && $REMOTE/k2-core-tests --list >/dev/null" \
    || { echo "FATAL: the test binary doesn't run on $HOST (glibc?)" >&2; exit 1; }
ssh "$HOST" "command -v tmux >/dev/null || sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q tmux >/dev/null"

echo "== run on $HOST (root)"
# shellcheck disable=SC2029 # expanded here on purpose
ssh "$HOST" "cd / && sudo env TERM=xterm-256color K2_DEVICE_TEST_UID=$UID_ $REMOTE/k2-core-tests --ignored --exact $NAME --test-threads=1 --nocapture"
