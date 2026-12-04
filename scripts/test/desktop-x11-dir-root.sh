#!/usr/bin/env bash
# desktop-x11-dir-root.sh — the root helper's `desktop x11-dir` (protocol 25)
# as real root against the real path /tmp/.X11-unix, then an unprivileged
# Xvfb started with the daemon's own arguments in the folder it made. For a
# box with NO tenant slots (k2-linux), after the coordinator's go.
#
#   scripts/test/desktop-x11-dir-root.sh <ssh-host> [--sha REV] [--test NAME] [--expect-fail]
#
# 1. Builds k2-root-helper's test binary at REV (default HEAD) on K2 Compute
#    (ubuntu@24.04, never on this Mac), kept as an artifact and fetched.
# 2. Copies it to <ssh-host>:/var/tmp/k2-x11-dir-root-e2e (that exact folder;
#    refused if it is already there).
# 3. As root, in a PRIVATE mount namespace (unshare --mount, propagation
#    private) with a fresh tmpfs on /tmp: runs the `x11_dir_root` rows
#    (crates/k2-root-helper/src/x11_dir_root_tests.rs), then
#    `x11_dir_root_make_for_xvfb` and Xvfb as `nobody`
#    (`:150 -screen 0 640x480x24 -nolisten tcp -nolisten local -extension GLX
#    -auth <cookie>`), which must put its socket in the folder. The box's own
#    /tmp, its /tmp/.X11-unix and any running X server are never seen: the
#    tmpfs exists only in that namespace and goes with it.
# 4. Checks the box's own /tmp/.X11-unix is as it was (lstat before = after),
#    then removes exactly what step 2 made (each file by name, then the
#    folder with rmdir). Nothing else on the box is touched or installed.
#
# Needs: passwordless sudo for the ssh user; unshare, setpriv (util-linux)
# and Xvfb on the box (if Xvfb is missing the script stops and prints the
# install line; it never installs anything). Exit status = the rows'.
#
# --test NAME runs one row (no Xvfb step). --expect-fail is for a bite: build
# from a throwaway commit with one guard broken (never on the branch), run
# the row that pins it with --test, and the run passes only when that row
# FAILS. Root-only bites:
#   desktop.rs finish(): drop `d.fchown(uid, gid)`  -> row x11_dir_root_a_setgid_tmp_of_another_group_still_gives_root_root
#   desktop.rs finish(): drop `d.fchmod(...)`       -> row x11_dir_root_a_077_umask_still_gives_1777
#
# Inside the compute job this same script runs with --build-job.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_REL="x11-dir-root-test"
REMOTE=/var/tmp/k2-x11-dir-root-e2e
BIN=k2-root-helper-tests
OWNER_FILE=.k2-x11-dir-root-e2e-owner
MARKER=/tmp/.k2-x11-dir-root-e2e
DISPLAY_N=150

build_job() {
    cd "$ROOT"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
    local exe
    exe="$(cargo test --locked -p k2-root-helper --lib --no-run --message-format=json \
        | python3 -c 'import json,sys
for l in sys.stdin:
    try: m = json.loads(l)
    except ValueError: continue
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == "k2_root_helper" and m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"])')"
    [ -n "$exe" ] && [ -x "$exe" ] || { echo "FATAL: no k2-root-helper test binary" >&2; exit 1; }
    rm -rf "$OUT_REL"
    mkdir -p "$OUT_REL"
    cp "$exe" "$OUT_REL/$BIN"
    if command -v strip >/dev/null; then strip --strip-debug "$OUT_REL/$BIN"; fi
    (cd "$OUT_REL" && sha256sum "$BIN")
}

if [ "${1:-}" = "--build-job" ]; then
    build_job
    exit 0
fi

usage() { echo "usage: scripts/test/desktop-x11-dir-root.sh <ssh-host> [--sha REV] [--test NAME] [--expect-fail]" >&2; exit 2; }
HOST="${1:-}"
[ -n "$HOST" ] || usage
shift
SHA="HEAD"
NAME=""
EXPECT_FAIL=0
while [ $# -gt 0 ]; do
    case "$1" in
        --sha) SHA="${2:?}"; shift 2 ;;
        --test) NAME="${2:?}"; shift 2 ;;
        --expect-fail) EXPECT_FAIL=1; shift ;;
        *) echo "usage: unknown argument $1" >&2; usage ;;
    esac
done
case "$NAME" in ''|x11_dir_root_*) ;; *) echo "FATAL: --test takes an x11_dir_root_* row" >&2; exit 2 ;; esac
MOD=x11_dir_root_tests

tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-x11-dir-root.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

echo "== build on K2 Compute (ubuntu@24.04, $SHA)"
if ! k2 compute run --sha "$SHA" --distro ubuntu@24.04 --needs cmake@3 --cpus 4 --mem 16G \
    --stall-timeout off --artifact "$OUT_REL/*" \
    -- bash scripts/test/desktop-x11-dir-root.sh --build-job 2>&1 | tee "$tmp/build.log"; then
    echo "FATAL: the build job didn't run or failed" >&2
    exit 1
fi
job="$(sed -n -E 's/^\[k2 compute\] job ([0-9a-f]+) on .*/\1/p' "$tmp/build.log" | head -1)"
[ -n "$job" ] || { echo "FATAL: no job id in the build output" >&2; exit 1; }
grep -q '^\[k2 compute\] exit 0 ' "$tmp/build.log" || { echo "FATAL: the build job $job failed" >&2; exit 1; }
mkdir -p "$tmp/bin"
k2 compute fetch "$job" --out "$tmp/bin" --over-relay
bin="$(find "$tmp/bin" -name "$BIN" -type f | head -1)"
[ -f "$bin" ] || { echo "FATAL: the fetched artifacts lack $BIN" >&2; exit 1; }

echo "== preflight on $HOST"
# shellcheck disable=SC2029 # expanded here on purpose
ssh "$HOST" "sudo -n true" || { echo "FATAL: $HOST: the ssh user needs passwordless sudo" >&2; exit 1; }
ssh "$HOST" "command -v unshare >/dev/null && command -v setpriv >/dev/null" \
    || { echo "FATAL: $HOST lacks unshare/setpriv (util-linux)" >&2; exit 1; }
if ! ssh "$HOST" "command -v Xvfb >/dev/null"; then
    echo "FATAL: $HOST has no Xvfb. Not installing it here; with the box owner's OK: sudo apt-get install -y xvfb (or pacman -S xorg-server-xvfb)" >&2
    exit 1
fi
# shellcheck disable=SC2029
ssh "$HOST" "test ! -e $REMOTE" || { echo "FATAL: $HOST:$REMOTE is already there (an earlier run?). Look at it, and remove it by hand if it is ours" >&2; exit 1; }
before="$(ssh "$HOST" "stat -c '%F %u:%g %a %i' /tmp/.X11-unix 2>&1 || true")"
echo "   the box's own /tmp/.X11-unix before: $before"

# What step 2 makes, exactly; the cleanup removes these and nothing else.
made=("$REMOTE/$BIN" "$REMOTE/$OWNER_FILE")
cleanup_remote() {
    # shellcheck disable=SC2029
    ssh "$HOST" "test -f $REMOTE/$OWNER_FILE && grep -qx '$job' $REMOTE/$OWNER_FILE" || {
        echo "WARNING: $HOST:$REMOTE isn't this run's (no owner file naming job $job); left alone" >&2; return 1; }
    for f in "${made[@]}"; do
        # shellcheck disable=SC2029
        ssh "$HOST" "rm -f -- '$f'"
    done
    # shellcheck disable=SC2029
    ssh "$HOST" "rmdir -- '$REMOTE'" || { echo "WARNING: $HOST:$REMOTE isn't empty after removing what this run made; left alone" >&2; return 1; }
}

echo "== copy to $HOST:$REMOTE"
# shellcheck disable=SC2029
ssh "$HOST" "mkdir -m 0755 $REMOTE && printf '%s\n' '$job' > $REMOTE/$OWNER_FILE"
scp -q "$bin" "$HOST:$REMOTE/$BIN"
# shellcheck disable=SC2029
ssh "$HOST" "chmod 0755 $REMOTE/$BIN && $REMOTE/$BIN --list >/dev/null" \
    || { echo "FATAL: the test binary doesn't run on $HOST (glibc?)" >&2; cleanup_remote || true; exit 1; }

# Runs as root inside the private namespace. $1 = row filter or '' (all rows + Xvfb).
INNER='set -eu
mount --make-rprivate /
mount -t tmpfs -o mode=1777,uid=0,gid=0,size=16m k2x11e2e /tmp
: > '"$MARKER"'
cd /
# One row, by its full path (--exact); a run that matches no row fails.
row() {
    env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin K2_X11_ROOT_E2E=1 '"$REMOTE/$BIN"' --ignored --exact '"$MOD"'::"$1" --test-threads=1 --nocapture > /tmp/k2x-row.log 2>&1 || { cat /tmp/k2x-row.log; return 1; }
    cat /tmp/k2x-row.log
    grep -q "^test result: ok. 1 passed" /tmp/k2x-row.log || { echo "FAIL: no row named $1 ran"; return 1; }
}
if [ -n "$1" ]; then
    row "$1"
    exit
fi
env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin K2_X11_ROOT_E2E=1 '"$REMOTE/$BIN"' --ignored x11_dir_root_ --skip x11_dir_root_make_for_xvfb --test-threads=1 --nocapture
row x11_dir_root_make_for_xvfb
[ "$(stat -c "%F %u:%g %a" /tmp/.X11-unix)" = "directory 0:0 1777" ] \
    || { echo "FAIL: /tmp/.X11-unix is not the root:root 1777 folder the helper makes before Xvfb: $(stat -c "%F %u:%g %a" /tmp/.X11-unix 2>&1)"; exit 1; }
echo "ok: the helper made /tmp/.X11-unix root:root 1777"
echo "== Xvfb as nobody, the daemon'"'"'s arguments, in the folder the helper made"
cookie=/tmp/k2x-cookie
head -c 16 /dev/urandom > /tmp/k2x-rand
{ printf "\377\377\0\0\0\0\0\022MIT-MAGIC-COOKIE-1\0\020"; cat /tmp/k2x-rand; } > "$cookie"
rm -f /tmp/k2x-rand
chown 65534:65534 "$cookie"; chmod 0600 "$cookie"
setpriv --reuid=65534 --regid=65534 --clear-groups --inh-caps=-all \
    env -i PATH=/usr/bin:/bin HOME=/tmp Xvfb :'"$DISPLAY_N"' -screen 0 640x480x24 -nolisten tcp -nolisten local -extension GLX -auth "$cookie" >/tmp/k2x-xvfb.log 2>&1 &
xpid=$!
ok=0
for _ in $(seq 1 50); do
    if [ -S /tmp/.X11-unix/X'"$DISPLAY_N"' ]; then ok=1; break; fi
    kill -0 "$xpid" 2>/dev/null || break
    sleep 0.1
done
sock_owner="$(stat -c %u /tmp/.X11-unix/X'"$DISPLAY_N"' 2>/dev/null || echo none)"
dir_now="$(stat -c "%u:%g %a" /tmp/.X11-unix)"
kill "$xpid" 2>/dev/null || true
wait "$xpid" 2>/dev/null || true
if [ "$ok" = 1 ] && [ "$sock_owner" = 65534 ] && [ "$dir_now" = "0:0 1777" ]; then
    echo "ok: Xvfb :'"$DISPLAY_N"' (nobody) made its socket in the root:root 1777 folder"
else
    echo "FAIL: Xvfb as nobody did not come up in the folder (socket=$ok owner=$sock_owner folder=$dir_now)"
    cat /tmp/k2x-xvfb.log
    exit 1
fi'

echo "== run on $HOST (root, private mount namespace, /tmp = its own tmpfs)"
status=0
# shellcheck disable=SC2029 # expanded here on purpose
ssh "$HOST" "sudo unshare --mount --propagation private -- sh -s -- '$NAME'" <<<"$INNER" 2>&1 | tee "$tmp/run.log" || status=$?

echo "== after: the box's own /tmp/.X11-unix as it was, and only ours removed"
after="$(ssh "$HOST" "stat -c '%F %u:%g %a %i' /tmp/.X11-unix 2>&1 || true")"
echo "   the box's own /tmp/.X11-unix after:  $after"
[ "$before" = "$after" ] || { echo "FATAL: the box's own /tmp/.X11-unix changed during the run" >&2; status=1; }
ssh "$HOST" "test ! -e $MARKER" || { echo "FATAL: the namespace's marker is on the box's own /tmp" >&2; status=1; }
cleanup_remote || status=1

if [ "$EXPECT_FAIL" = 1 ]; then
    [ -n "$NAME" ] || { echo "FATAL: --expect-fail needs --test NAME" >&2; exit 2; }
    if [ "$status" = 0 ]; then echo "BITE: NOT caught (the row still passes)" >&2; exit 1; fi
    echo "BITE: caught (the row fails)"; exit 0
fi
exit "$status"
