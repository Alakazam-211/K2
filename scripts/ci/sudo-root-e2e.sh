#!/usr/bin/env bash
# sudo-root-e2e.sh — sudo for agents (root helper protocol 25) as real root
# on a THROWAWAY Linux box: crates/k2-root-helper/tests/root_e2e_linux.rs.
#
#   scripts/ci/sudo-root-e2e.sh <ssh-host> [--sha REV] [--job ID]
#                               [--allow-daemon-host HOSTNAME]
#
#   --job ID   use a finished build job's binary (no new build).
#   --allow-daemon-host HOSTNAME   one of OUR boxes that runs a test K2
#              daemon (daemon.toml), named exactly by its hostname: the run
#              goes on there (the test touches nothing of the daemon's).
#              Never a customer's or a hosted server.
#
# 1. Builds the test binary for x86_64 Linux on K2 Compute (never on this
#    Mac): a job at REV (default HEAD) on a node of SUDO_E2E_DISTRO
#    (default ubuntu@24.04, so glibc matches the box), kept as an artifact
#    and fetched. The binary is tried on the box before the run.
# 2. Refuses the box if it runs k2-node, is a provisioned K2 server
#    (/etc/k2-root-helper/daemon.toml), or its hostname looks like a
#    customer's (customer, client, prod) or matches SUDO_E2E_REFUSE_HOSTS
#    (your own hosts: shell patterns, space-separated).
# 3. Copies it to <ssh-host>:/tmp/k2-sudo-root-e2e/ and runs it once, as
#    root:
#      K2_SUDO_ROOT_E2E=1 root_e2e_linux --ignored --test-threads=1 --nocapture
#
# The test makes one throwaway user and a few /etc/sudoers.d files under
# names unique to the run, removes exactly those, and fails unless every
# sudoers file that was there before is byte-identical after. The ssh user
# needs passwordless sudo. Exit status = the test's.
#
# Inside the compute job this same script runs with --build-job.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_REL="sudo-root-e2e"
TEST=root_e2e_linux

build_job() {
    cd "$ROOT"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
    local exe
    exe="$(cargo test --locked -p k2-root-helper --test "$TEST" --no-run --message-format=json \
        | python3 -c 'import json,sys
for l in sys.stdin:
    try: m = json.loads(l)
    except ValueError: continue
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == "'"$TEST"'" and m.get("executable"):
        print(m["executable"])')"
    [ -n "$exe" ] && [ -x "$exe" ] || { echo "FATAL: no $TEST test binary" >&2; exit 1; }
    rm -rf "$OUT_REL"
    mkdir -p "$OUT_REL"
    cp "$exe" "$OUT_REL/$TEST"
    if command -v strip >/dev/null; then
        strip --strip-debug "$OUT_REL/$TEST"
    fi
    (cd "$OUT_REL" && sha256sum "$TEST")
}

if [ "${1:-}" = "--build-job" ]; then
    build_job
    exit 0
fi

HOST="${1:-}"
[ -n "$HOST" ] || { echo "usage: scripts/ci/sudo-root-e2e.sh <ssh-host> [--sha REV]" >&2; exit 2; }
shift
SHA="HEAD"
JOB=""
ALLOW_HOST=""
while [ $# -gt 0 ]; do
    case "$1" in
        --sha) SHA="${2:?}"; shift 2 ;;
        --job) JOB="${2:?}"; shift 2 ;;
        --allow-daemon-host) ALLOW_HOST="${2:?}"; shift 2 ;;
        *) echo "usage: unknown argument $1" >&2; exit 2 ;;
    esac
done
DISTRO="${SUDO_E2E_DISTRO-ubuntu@24.04}"

echo "== is $HOST a throwaway box?"
# shellcheck disable=SC2016 # expanded on the box
facts="$(ssh "$HOST" 'printf "host=%s\n" "$(hostname -s 2>/dev/null || hostname)"; command -v k2-node >/dev/null 2>&1 && echo k2node=yes; [ -e /etc/k2-root-helper/daemon.toml ] && echo daemontoml=yes; true')"
echo "$facts"
hn="$(printf '%s\n' "$facts" | sed -n 's/^host=//p' | tr 'A-Z' 'a-z')"
[ -n "$hn" ] || { echo "REFUSED: couldn't read the box's hostname" >&2; exit 1; }
if printf '%s\n' "$facts" | grep -q '^k2node=yes$'; then
    echo "REFUSED: $HOST runs k2-node (a compute node): not a throwaway box" >&2; exit 1
fi
if printf '%s\n' "$facts" | grep -q '^daemontoml=yes$'; then
    if [ -z "$ALLOW_HOST" ] || [ "$hn" != "$ALLOW_HOST" ]; then
        echo "REFUSED: $HOST is a provisioned K2 server (daemon.toml): not a throwaway box (--allow-daemon-host <its hostname> for one of our own test-daemon boxes)" >&2; exit 1
    fi
    echo "== $hn runs a test daemon; allowed by name (--allow-daemon-host $ALLOW_HOST)"
fi
case "$hn" in
    *customer*|*client*|*prod*)
        echo "REFUSED: hostname '$hn' is customer-like" >&2; exit 1 ;;
esac
set -f
for pat in ${SUDO_E2E_REFUSE_HOSTS-}; do
    # shellcheck disable=SC2254 # a pattern on purpose
    case "$hn" in
        $pat) echo "REFUSED: hostname '$hn' matches SUDO_E2E_REFUSE_HOSTS" >&2; exit 1 ;;
    esac
done
set +f

tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-sudo-root-e2e.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

if [ -n "$JOB" ]; then
    echo "== reuse build job $JOB"
    job="$JOB"
else
echo "== build on K2 Compute (${DISTRO:-any distro}, $SHA)"
distro_arg=()
[ -n "$DISTRO" ] && distro_arg=(--distro "$DISTRO")
if ! k2 compute run --sha "$SHA" ${distro_arg[@]+"${distro_arg[@]}"} --needs cmake@3 --cpus 4 --mem 16G \
    --stall-timeout off --artifact "$OUT_REL/*" \
    -- bash scripts/ci/sudo-root-e2e.sh --build-job 2>&1 | tee "$tmp/build.log"; then
    echo "FATAL: the build job didn't run or failed (SUDO_E2E_DISTRO='' builds on any Linux node)" >&2
    exit 1
fi
job="$(sed -n -E 's/^\[k2 compute\] job ([0-9a-f]+) on .*/\1/p' "$tmp/build.log" | head -1)"
[ -n "$job" ] || { echo "FATAL: no job id in the build output" >&2; exit 1; }
grep -q '^\[k2 compute\] exit 0 ' "$tmp/build.log" || { echo "FATAL: the build job $job failed" >&2; exit 1; }
fi
mkdir -p "$tmp/bin"
k2 compute fetch "$job" --out "$tmp/bin" --over-relay
bin="$(find "$tmp/bin" -name "$TEST" -type f | head -1)"
[ -n "$bin" ] && [ -f "$bin" ] || { echo "FATAL: the fetched artifacts lack $TEST" >&2; exit 1; }

REMOTE=/tmp/k2-sudo-root-e2e
echo "== copy to $HOST:$REMOTE"
# shellcheck disable=SC2029 # expanded here on purpose
ssh "$HOST" "rm -rf $REMOTE && mkdir -p $REMOTE"
scp -q "$bin" "$HOST:$REMOTE/$TEST"
# shellcheck disable=SC2029
ssh "$HOST" "chmod 0755 $REMOTE/$TEST && $REMOTE/$TEST --list >/dev/null" \
    || { echo "FATAL: the binary doesn't run on $HOST; set SUDO_E2E_DISTRO to a node distro as old as the box's" >&2; exit 1; }

echo "== run on $HOST (root, K2_SUDO_ROOT_E2E=1)"
set +e
# shellcheck disable=SC2029
ssh "$HOST" "cd / && sudo env K2_SUDO_ROOT_E2E=1 K2_SUDO_ROOT_E2E_ALLOW_DAEMON_HOST=$ALLOW_HOST $REMOTE/$TEST --ignored --test-threads=1 --nocapture"
rc=$?
set -e
# shellcheck disable=SC2029
ssh "$HOST" "rm -rf $REMOTE" || true
exit "$rc"
