#!/usr/bin/env bash
# node-userns-root-e2e.sh — the job syscall wall's root tests (0.46.18:
# user namespaces, the per-job namespace limit, the denylist for owner,
# own-trust and team jobs, --userns and --no-addr-filter) on a Linux box,
# leaving the box as it found it.
#
#   scripts/ci/node-userns-root-e2e.sh <ssh-host> [--sha REV]
#
# 1. Builds k2-node and the three test binaries (job_wall_linux,
#    tenant_wall_linux, job_userns_linux) for x86_64 Linux on K2 Compute
#    (never on this Mac): one job at REV (default HEAD) on a node of
#    NODE_E2E_DISTRO (default ubuntu@24.04, so glibc matches the box), kept
#    as artifacts and fetched.
# 2. On <ssh-host>, as root (the ssh user needs passwordless sudo):
#    records what the tests may change (users and groups with their ids,
#    the machine's max_user_namespaces, job units, network namespaces,
#    /var/lib and /run test leftovers, installed packages), installs what
#    the tests need (acl, podman, crun, a Chrome headless shell and its
#    libraries), runs the tests one at a time (incl. rootless Podman and
#    Chromium's namespace sandbox in a --userns job), then removes what the
#    run added, and only that: each user or group by the exact name AND id
#    it was recorded with after the tests, each path and package by its
#    exact name, never by a pattern. Units and network namespaces it finds
#    new are reported, never stopped or deleted (a real job's would look
#    the same). It checks the recorded state again; the machine's
#    max_user_namespaces must be the same after the tests, or the run
#    fails.
#
# WHERE IT MAY RUN (0.46.19, after the k2n7 run of 11-28 lost a real
# node's tenant users): only on a node with NO tenants (no other server's
# slot: no k2job-<1..7> user, no k2t-<1..7> group, no tenant line in
# /etc/k2-node/jobs.toml or servers.toml), paused, with no job units
# running. It checks all of that on the box first and refuses otherwise.
# --skip-tenant-tests runs on a node with tenants only if you name it, and
# then never runs the tenant wall test (the one test that makes and wipes
# slot users); prefer a node with none.
#
# Exit status: the tests' (a restore that can't put the box back fails too).
# Inside the compute job this same script runs with --build-job.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_REL="node-userns-root-e2e"
TESTS=(job_wall_linux tenant_wall_linux job_userns_linux)

build_job() {
    cd "$ROOT"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
    cargo build --locked -p k2-node --bin k2-node
    rm -rf "$OUT_REL"
    mkdir -p "$OUT_REL"
    local t exe
    for t in "${TESTS[@]}"; do
        exe="$(cargo test --locked -p k2-node --test "$t" --no-run --message-format=json \
            | python3 -c 'import json,sys
want = sys.argv[1]
for l in sys.stdin:
    try: m = json.loads(l)
    except ValueError: continue
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == want and m.get("executable"):
        print(m["executable"])' "$t")"
        [ -n "$exe" ] && [ -x "$exe" ] || { echo "FATAL: no $t test binary" >&2; exit 1; }
        cp "$exe" "$OUT_REL/$t"
    done
    cp "${CARGO_TARGET_DIR:-target}/debug/k2-node" "$OUT_REL/k2-node"
    if command -v strip >/dev/null; then
        strip --strip-debug "$OUT_REL"/*
    fi
    (cd "$OUT_REL" && sha256sum ./*)
}

if [ "${1:-}" = "--build-job" ]; then
    build_job
    exit 0
fi

HOST="${1:-}"
[ -n "$HOST" ] || { echo "usage: scripts/ci/node-userns-root-e2e.sh <ssh-host> [--sha REV] [--skip-tenant-tests]" >&2; exit 2; }
shift
SHA="HEAD"
SKIP_TENANT=0
while [ $# -gt 0 ]; do
    case "$1" in
        --sha) SHA="${2:?}"; shift 2 ;;
        --skip-tenant-tests) SKIP_TENANT=1; shift ;;
        *) echo "usage: unknown argument $1" >&2; exit 2 ;;
    esac
done
DISTRO="${NODE_E2E_DISTRO-ubuntu@24.04}"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-node-userns-e2e.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

# The box check (run first, before any build, and again as the run's first
# step): no tenant slot unless --skip-tenant-tests, no job unit running.
# Prints nothing and exits 0 when the box is fit; else says why, exits 3.
cat > "$tmp/preflight.sh" <<'PREFLIGHT_SH'
set -uo pipefail
skip_tenant="${1:-0}"
fit=0
tenants=""
for s in 1 2 3 4 5 6 7; do
    getent passwd "k2job-$s" >/dev/null && tenants="$tenants user:k2job-$s"
    getent group "k2t-$s" >/dev/null && tenants="$tenants group:k2t-$s"
done
# jobs.toml's tenant lines: `[tenants.N]` tables or `[tenants]` with `N = {…}`.
if [ -f /etc/k2-node/jobs.toml ] && grep -Eq '^\[tenants(\.[0-9]+)?\]' /etc/k2-node/jobs.toml; then
    tenants="$tenants jobs.toml:$(grep -Eo '^\[tenants(\.[0-9]+)?\]|^[1-7] = \{' /etc/k2-node/jobs.toml | tr -d '[]{ ' | tr '\n' ' ')"
fi
if [ -f /etc/k2-node/servers.toml ] && grep -Eq '^\s*slot\s*=\s*[1-7]\b' /etc/k2-node/servers.toml; then
    tenants="$tenants servers.toml:$(grep -Eo '^\s*slot\s*=\s*[1-7]' /etc/k2-node/servers.toml | tr -d ' ' | tr '\n' ' ')"
fi
if [ -n "$tenants" ]; then
    if [ "$skip_tenant" = 1 ]; then
        echo "NOTE: this node has tenants ($tenants); --skip-tenant-tests: the tenant wall test won't run, and nothing of theirs is touched"
    else
        echo "REFUSED: this node has tenants ($tenants). Root e2e runs only on a node with no tenants; pick another node (or, knowingly, pass --skip-tenant-tests)." >&2
        fit=3
    fi
fi
running="$(systemctl list-units --plain --no-legend --state=active,activating,deactivating 'k2job-*' | awk '{print $1}' | tr '\n' ' ')"
if [ -n "${running// /}" ]; then
    echo "REFUSED: job units are running ($running): pause the node and let its jobs end first." >&2
    fit=3
fi
exit $fit
PREFLIGHT_SH
echo "== check $HOST (no tenants, no running jobs)"
ssh "$HOST" "sudo bash -s -- $SKIP_TENANT" < "$tmp/preflight.sh" || { echo "FATAL: $HOST isn't fit for the root e2e (see above); nothing was built or changed" >&2; exit 3; }

echo "== build on K2 Compute (${DISTRO:-any distro}, $SHA)"
distro_arg=()
[ -n "$DISTRO" ] && distro_arg=(--distro "$DISTRO")
if ! k2 compute run --sha "$SHA" ${distro_arg[@]+"${distro_arg[@]}"} --needs cmake@3 --cpus 4 --mem 16G \
    --stall-timeout off --artifact "$OUT_REL/*" \
    -- bash scripts/ci/node-userns-root-e2e.sh --build-job 2>&1 | tee "$tmp/build.log"; then
    echo "FATAL: the build job didn't run or failed" >&2
    exit 1
fi
job="$(sed -n -E 's/^\[k2 compute\] job ([0-9a-f]+) on .*/\1/p' "$tmp/build.log" | head -1)"
[ -n "$job" ] || { echo "FATAL: no job id in the build output" >&2; exit 1; }
grep -q '^\[k2 compute\] exit 0 ' "$tmp/build.log" || { echo "FATAL: the build job $job failed" >&2; exit 1; }
mkdir -p "$tmp/bin"
k2 compute fetch "$job" --out "$tmp/bin" --over-relay
bin_dir="$(dirname "$(find "$tmp/bin" -name k2-node -type f | head -1)")"
for f in k2-node "${TESTS[@]}"; do
    [ -f "$bin_dir/$f" ] || { echo "FATAL: fetched artifacts lack $f" >&2; exit 1; }
done

REMOTE=/tmp/k2-node-userns-e2e
echo "== copy to $HOST:$REMOTE"
ssh "$HOST" "rm -rf $REMOTE && mkdir -p $REMOTE"
scp -q "$bin_dir/k2-node" "${TESTS[@]/#/$bin_dir/}" "$HOST:$REMOTE/"
ssh "$HOST" "chmod 0755 $REMOTE/*"

# Everything below runs on the box as root, in one script, so the restore
# runs whatever the tests did.
cat > "$tmp/remote.sh" <<'REMOTE_SH'
set -uo pipefail
R=/tmp/k2-node-userns-e2e
S="$R/state"
SKIP_TENANT="${1:-0}"
# The box check again, as the run's first step (the box may have changed
# since): nothing below runs on an unfit box.
bash "$R/preflight.sh" "$SKIP_TENANT" || { echo "FATAL: this box isn't fit for the root e2e; nothing was changed" >&2; exit 3; }
# Chrome lives outside /tmp and /home: a job unit sees neither.
CHROME_DIR=/var/lib/k2-userns-e2e-chrome
mkdir -p "$S"
snapshot() {
    # name:id, so the restore removes only an exact name with its exact id.
    getent passwd | cut -d: -f1,3 | sort > "$S/users.$1"
    getent group | cut -d: -f1,3 | sort > "$S/groups.$1"
    cat /proc/sys/user/max_user_namespaces > "$S/maxns.$1"
    systemctl list-units --all --plain --no-legend 'k2job-*' | awk '{print $1}' | sort > "$S/units.$1"
    ip netns list 2>/dev/null | awk '{print $1}' | sort > "$S/netns.$1"
    ls -d /var/lib/k2-nodesec-test-* /var/lib/k2-tenant-test-* /run/k2na-test-*.sock /run/k2na-tw-*.sock "$CHROME_DIR" /etc/apparmor.d/k2-job-userns 2>/dev/null | sort > "$S/paths.$1"
    { grep -o '^k2-job-userns ' /sys/kernel/security/apparmor/profiles 2>/dev/null || true; } > "$S/aaprofile.$1"
    dpkg-query -W -f '${Package}\n' 2>/dev/null | sort > "$S/packages.$1"
}
snapshot before
rc=0
apt_install() {
    DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends "$@" >/dev/null
}
echo "== set up (what isn't here is installed now and removed at the end)"
apt-get update -q >/dev/null
apt_install acl podman crun uidmap unzip ca-certificates curl python3 || { echo "FATAL: can't install the test packages" >&2; rc=1; }
# Chrome headless shell's libraries (the sound one is named per release).
apt_install libnss3 libatk-bridge2.0-0 libatk1.0-0 libcups2 libdrm2 libgbm1 libxkbcommon0 libxcomposite1 libxdamage1 libxrandr2 libxfixes3 libpango-1.0-0 libcairo2 \
    || { echo "FATAL: can't install Chrome's libraries" >&2; rc=1; }
apt_install libasound2t64 2>/dev/null || apt_install libasound2 || { echo "FATAL: no libasound" >&2; rc=1; }
mkdir -p "$CHROME_DIR"
url="$(curl -fsSL https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json \
    | python3 -c 'import json,sys
d = json.load(sys.stdin)["channels"]["Stable"]
print(next(x["url"] for x in d["downloads"]["chrome-headless-shell"] if x["platform"] == "linux64"))')"
[ -n "$url" ] || { echo "FATAL: no Chrome headless shell download" >&2; rc=1; }
echo "chrome: $url"
curl -fsSL "$url" -o "$CHROME_DIR/chs.zip" && unzip -q "$CHROME_DIR/chs.zip" -d "$CHROME_DIR" || { echo "FATAL: Chrome download" >&2; rc=1; }
CHROME="$(find "$CHROME_DIR" -name chrome-headless-shell -type f | head -1)"
chmod -R a+rX "$CHROME_DIR"
if ldd "$CHROME" | grep -q 'not found'; then
    echo "FATAL: Chrome's libraries are missing:" >&2
    ldd "$CHROME" | grep 'not found' >&2
    rc=1
fi
cd /
run() {
    echo "== $*"
    env K2_NODE_ROOT_E2E=1 K2_NODE_E2E_BIN="$R/k2-node" K2_E2E_CHROME="$CHROME" "$@" --test-threads=1 --nocapture || rc=1
}
if [ "$rc" = 0 ]; then
    # The shim tests (default and the ones that need a plain box).
    run "$R/job_userns_linux" --include-ignored
    run "$R/job_wall_linux" --ignored --exact a_job_makes_no_user_namespace_unless_userns_and_its_limit_is_its_own
    # 0.46.19: the payload waits for its limit; root waits for the job's
    # own namespace (systemd publishes MainPID before it exists).
    run "$R/job_wall_linux" --ignored --exact a_jobs_payload_waits_for_its_limit_and_root_waits_for_its_namespace
    if [ "$SKIP_TENANT" = 1 ]; then
        echo "== SKIPPED tenant_wall_linux userns_and_the_denylist_are_walled_for_team_own_and_owner_jobs (--skip-tenant-tests: this node has tenants)"
    else
        run "$R/tenant_wall_linux" --ignored --exact userns_and_the_denylist_are_walled_for_team_own_and_owner_jobs
    fi
    # --userns end to end: rootless Podman (as it comes, and keyring = false)
    # and Chromium's namespace sandbox, in a real unit. Not where both
    # AppArmor switches are on: there --userns is refused (0.46.19), which
    # the first job_wall test above proves.
    if [ "$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null)" = 1 ] && [ "$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_unconfined 2>/dev/null)" = 1 ]; then
        echo "== NOT RUN a_userns_job_runs_rootless_podman_and_chromiums_sandbox: both AppArmor switches are on here, so --userns jobs are refused"
    else
        run "$R/job_wall_linux" --ignored --exact a_userns_job_runs_rootless_podman_and_chromiums_sandbox
    fi
fi

echo "== restore"
snapshot after
# Users and groups: only an entry the run added (its name wasn't there
# before), removed only while its name still has the id recorded after the
# tests. Never by a pattern; an entry that was there before is never touched.
was_there() { cut -d: -f1 "$1" | grep -qxF -- "$2"; }
for e in $(comm -13 "$S/users.before" "$S/users.after"); do
    u="${e%%:*}"; id="${e##*:}"
    if was_there "$S/users.before" "$u"; then
        echo "FATAL: user $u was there before the run and its id changed ($id now); left alone" >&2; rc=1; continue
    fi
    [ "$(getent passwd "$u" | cut -d: -f3)" = "$id" ] && userdel "$u" && echo "removed user $u (uid $id), added by the run"
done
for e in $(comm -13 "$S/groups.before" "$S/groups.after"); do
    g="${e%%:*}"; id="${e##*:}"
    if was_there "$S/groups.before" "$g"; then
        echo "FATAL: group $g was there before the run and its id changed ($id now); left alone" >&2; rc=1; continue
    fi
    [ "$(getent group "$g" | cut -d: -f3)" = "$id" ] && groupdel "$g" && echo "removed group $g (gid $id), added by the run"
done
# Units and network namespaces: reported, never stopped or deleted here (a
# real job's look the same); the tests clean up their own.
for u in $(comm -13 "$S/units.before" "$S/units.after"); do echo "FATAL: unit $u appeared during the run and is still loaded; check it and stop it by hand" >&2; rc=1; done
for n in $(comm -13 "$S/netns.before" "$S/netns.after"); do echo "FATAL: network namespace $n appeared during the run; check it and delete it by hand" >&2; rc=1; done
# K2's AppArmor profile for --userns units (loaded by root on a restricting
# kernel): unloaded when the run loaded it, before its file goes.
if [ ! -s "$S/aaprofile.before" ] && [ -s "$S/aaprofile.after" ]; then
    apparmor_parser -R /etc/apparmor.d/k2-job-userns && echo "unloaded AppArmor profile k2-job-userns"
fi
echo "kernel.apparmor_restrict_unprivileged_userns: $(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null || echo absent)"
# Paths: only the exact ones the run added (listed above by test name).
for p in $(comm -13 "$S/paths.before" "$S/paths.after"); do rm -rf -- "$p" && echo "removed $p"; done
added="$(comm -13 "$S/packages.before" "$S/packages.after" | tr '\n' ' ')"
if [ -n "${added// /}" ]; then
    # shellcheck disable=SC2086 # one word per package
    DEBIAN_FRONTEND=noninteractive apt-get purge -y -q $added >/dev/null && echo "removed packages: $added"
fi
snapshot restored
for k in users groups maxns units netns paths packages aaprofile; do
    if ! cmp -s "$S/$k.before" "$S/$k.restored"; then
        echo "FATAL: $k differs from before the run:" >&2
        diff "$S/$k.before" "$S/$k.restored" >&2
        rc=1
    fi
done
cmp -s "$S/maxns.before" "$S/maxns.after" || { echo "FATAL: the machine's max_user_namespaces changed during the run" >&2; rc=1; }
echo "machine max_user_namespaces: $(cat "$S/maxns.before") before, $(cat "$S/maxns.after") after the tests"
exit $rc
REMOTE_SH
scp -q "$tmp/remote.sh" "$tmp/preflight.sh" "$HOST:$REMOTE/"
echo "== run on $HOST (root)"
rc=0
ssh "$HOST" "sudo bash $REMOTE/remote.sh $SKIP_TENANT" || rc=$?
ssh "$HOST" "sudo rm -rf $REMOTE" || { echo "FATAL: couldn't remove $REMOTE on $HOST" >&2; rc=1; }
exit $rc
