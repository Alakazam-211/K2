#!/usr/bin/env bash
# R3e/R3f: unit tests for:
#  1. Memoized spctl --assess across the 6 *_verify_shipped* helpers (6x -> 1x/arch)
#  2. Memoized tar -tvzf across the 6 *_verify_tarball* helpers (6x -> 1x/arch)
#  3. Parallel Step 7.9c k2 compute fetch in scripts/lib/compute-release.sh
#  4. --from-dir argument validation & flag-order edge cases on sign-*.sh
#
# Run with: bash tests/packaging/release-r3-scans-and-fetch.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
work="$(mktemp -d -t k2-r3-scans-fetch-test)"
trap 'rm -rf "$work"' EXIT

# ── 1 & 2: Memoized spctl --assess and tar -tvzf scans ─────────────────
echo "== Memoized spctl --assess and tar -tvzf scans =="
stub="$work/stub"
mkdir -p "$stub"
REAL_TAR="$(command -v tar)"

cat > "$stub/codesign" <<'EOF'
#!/usr/bin/env bash
case "$1" in
    --verify) exit 0 ;;
    -dv)
        case "$2" in
            *k2-ptyd) echo "Identifier=dev.k2.app.ptyd" >&2 ;;
            *k2-export) echo "Identifier=dev.k2.app.export" >&2 ;;
            *k2-deckrender) echo "Identifier=dev.k2.app.deckrender" >&2 ;;
            *k2-scenerender) echo "Identifier=dev.k2.app.scenerender" >&2 ;;
            *"K2 Screen.app") echo "Identifier=dev.k2.app.screen" >&2 ;;
            *k5-cli) echo "Identifier=dev.k2.app.k5-cli" >&2 ;;
            *k2-daemon) echo "Identifier=dev.k2.app.daemon" >&2 ;;
            *) echo "Identifier=dev.k2.app" >&2 ;;
        esac
        echo "flags=0x10000(runtime)" >&2
        echo "TeamIdentifier=TEAMTEST12" >&2
        exit 0 ;;
    -d)
        # --entitlements - : no <key> entries
        exit 0 ;;
esac
exit 1
EOF

cat > "$stub/spctl" <<'EOF'
#!/usr/bin/env bash
echo "spctl $*" >> "$SPCTL_LOG"
[ "${STUB_SPCTL_FAIL:-0}" = "1" ] && exit 1
exit 0
EOF

cat > "$stub/tar" <<EOF
#!/usr/bin/env bash
echo "tar \$*" >> "\$TAR_LOG"
exec "$REAL_TAR" "\$@"
EOF
chmod +x "$stub/codesign" "$stub/spctl" "$stub/tar"

make_app() {
    local app="$1"
    local ddir="$app/Contents/Helpers/K2 Daemon.app/Contents/MacOS"
    local sdir="$app/Contents/Helpers/K2 Screen.app/Contents/MacOS"
    local mdir="$app/Contents/MacOS"
    mkdir -p "$ddir" "$sdir" "$mdir" "$app/Contents/_CodeSignature"
    printf '<plist/>\n' > "$app/Contents/Info.plist"
    printf 'v1\n' > "$app/Contents/_CodeSignature/CodeResources"
    for b in "$ddir/k2-daemon" "$ddir/k2-ptyd" "$ddir/k2-export" "$ddir/k2-deckrender" "$ddir/k2-scenerender" "$sdir/k2-deskd" "$mdir/k5-cli"; do
        printf '#!/bin/sh\nexit 0\n' > "$b"
        chmod 0755 "$b"
    done
}

app1="$work/arm/K2.app"
app2="$work/x64/K2.app"
make_app "$app1"
make_app "$app2"
COPYFILE_DISABLE=1 tar -czf "$work/arm.tar.gz" -C "$work/arm" K2.app
COPYFILE_DISABLE=1 tar -czf "$work/x64.tar.gz" -C "$work/x64" K2.app

# Missing-member tarball (no k2-export) for negative check on cached listing.
app_miss="$work/miss/K2.app"
make_app "$app_miss"
rm -f "$app_miss/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-export"
COPYFILE_DISABLE=1 tar -czf "$work/miss.tar.gz" -C "$work/miss" K2.app

(
    export PATH="$stub:$PATH"
    export SPCTL_LOG="$work/spctl.log"
    export TAR_LOG="$work/tar.log"
    : > "$SPCTL_LOG"
    : > "$TAR_LOG"
    # shellcheck source=scripts/macos-daemon-helper-app.sh
    source "$ROOT/scripts/macos-daemon-helper-app.sh"

    # All 6 verify_shipped calls on app1 -> spctl invoked once.
    k2_daemon_helper_verify_shipped_ptyd "$app1" >/dev/null
    k2_daemon_helper_verify_shipped_export "$app1" >/dev/null
    k2_daemon_helper_verify_shipped_deckrender "$app1" >/dev/null
    k2_daemon_helper_verify_shipped_scenerender "$app1" >/dev/null
    k2_screen_helper_verify_shipped "$app1" >/dev/null
    k2_k5_cli_verify_shipped "$app1" >/dev/null
    n1="$(wc -l < "$SPCTL_LOG" | tr -d ' ')"
    [ "$n1" = "1" ] || { echo "expected 1 spctl call for 6 verify_shipped, got $n1" >&2; exit 1; }

    # Modifying CodeResources invalidates cache -> spctl runs again.
    printf 'v2-changed-size\n' > "$app1/Contents/_CodeSignature/CodeResources"
    k2_daemon_helper_verify_shipped_ptyd "$app1" >/dev/null
    n2="$(wc -l < "$SPCTL_LOG" | tr -d ' ')"
    [ "$n2" = "2" ] || { echo "expected 2 spctl calls after CodeResources change, got $n2" >&2; exit 1; }

    # Different app path (Intel app) invalidates cache -> spctl runs again, once for all 6.
    k2_daemon_helper_verify_shipped_ptyd "$app2" >/dev/null
    k2_daemon_helper_verify_shipped_export "$app2" >/dev/null
    k2_daemon_helper_verify_shipped_deckrender "$app2" >/dev/null
    k2_daemon_helper_verify_shipped_scenerender "$app2" >/dev/null
    k2_screen_helper_verify_shipped "$app2" >/dev/null
    k2_k5_cli_verify_shipped "$app2" >/dev/null
    n3="$(wc -l < "$SPCTL_LOG" | tr -d ' ')"
    [ "$n3" = "3" ] || { echo "expected 3 spctl calls after second app, got $n3" >&2; exit 1; }

    # Failures are never cached.
    _K2_SPCTL_CACHE_KEY=""
    if STUB_SPCTL_FAIL=1 k2_daemon_helper_verify_shipped_ptyd "$app2" >/dev/null 2>&1; then
        echo "expected spctl failure 1" >&2; exit 1
    fi
    if STUB_SPCTL_FAIL=1 k2_daemon_helper_verify_shipped_export "$app2" >/dev/null 2>&1; then
        echo "expected spctl failure 2" >&2; exit 1
    fi
    n4="$(wc -l < "$SPCTL_LOG" | tr -d ' ')"
    [ "$n4" = "5" ] || { echo "expected 5 spctl calls (failures never cached), got $n4" >&2; exit 1; }

    # K2_NO_SCAN_CACHE=1 forces all 6 calls to invoke spctl.
    : > "$SPCTL_LOG"
    K2_NO_SCAN_CACHE=1 k2_daemon_helper_verify_shipped_ptyd "$app1" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_daemon_helper_verify_shipped_export "$app1" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_daemon_helper_verify_shipped_deckrender "$app1" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_daemon_helper_verify_shipped_scenerender "$app1" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_screen_helper_verify_shipped "$app1" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_k5_cli_verify_shipped "$app1" >/dev/null
    n5="$(wc -l < "$SPCTL_LOG" | tr -d ' ')"
    [ "$n5" = "6" ] || { echo "expected 6 spctl calls with K2_NO_SCAN_CACHE=1, got $n5" >&2; exit 1; }

    # All 6 verify_tarball calls on arm.tar.gz -> tar -tvzf runs ONCE, tar -xzf runs ONCE (for k5-cli sig).
    k2_daemon_helper_verify_tarball_ptyd "$work/arm.tar.gz" >/dev/null
    k2_daemon_helper_verify_tarball_export "$work/arm.tar.gz" >/dev/null
    k2_daemon_helper_verify_tarball_deckrender "$work/arm.tar.gz" >/dev/null
    k2_daemon_helper_verify_tarball_scenerender "$work/arm.tar.gz" >/dev/null
    k2_screen_helper_verify_tarball "$work/arm.tar.gz" >/dev/null
    k2_k5_cli_verify_tarball "$work/arm.tar.gz" >/dev/null
    tlist1="$(grep -c '^tar -tvzf ' "$TAR_LOG")"
    txzf1="$(grep -c '^tar -xzf ' "$TAR_LOG")"
    [ "$tlist1" = "1" ] || { echo "expected 1 tar -tvzf call for 6 verify_tarball, got $tlist1" >&2; exit 1; }
    [ "$txzf1" = "1" ] || { echo "expected 1 tar -xzf call for k5-cli sig check, got $txzf1" >&2; exit 1; }
    grep -q '^tar -xzf .* K2\.app/Contents/MacOS/k5-cli K2\.app/Contents/Helpers/K2 Daemon\.app/Contents/MacOS/k2-daemon$' "$TAR_LOG" \
        || { echo "expected targeted tar -xzf of k5-cli and k2-daemon only, got: $(grep '^tar -xzf ' "$TAR_LOG")" >&2; exit 1; }

    # Second tarball (x64.tar.gz) invalidates cache -> tar -tvzf runs once more.
    k2_daemon_helper_verify_tarball_ptyd "$work/x64.tar.gz" >/dev/null
    k2_daemon_helper_verify_tarball_export "$work/x64.tar.gz" >/dev/null
    k2_daemon_helper_verify_tarball_deckrender "$work/x64.tar.gz" >/dev/null
    k2_daemon_helper_verify_tarball_scenerender "$work/x64.tar.gz" >/dev/null
    k2_screen_helper_verify_tarball "$work/x64.tar.gz" >/dev/null
    k2_k5_cli_verify_tarball "$work/x64.tar.gz" >/dev/null
    tlist2="$(grep -c '^tar -tvzf ' "$TAR_LOG")"
    [ "$tlist2" = "2" ] || { echo "expected 2 tar -tvzf calls across 2 tarballs, got $tlist2" >&2; exit 1; }

    # Replacing arm.tar.gz with different bytes invalidates cache -> runs again.
    cp "$work/miss.tar.gz" "$work/arm.tar.gz"
    k2_daemon_helper_verify_tarball_ptyd "$work/arm.tar.gz" >/dev/null
    tlist3="$(grep -c '^tar -tvzf ' "$TAR_LOG")"
    [ "$tlist3" = "3" ] || { echo "expected 3 tar -tvzf calls after replacing arm.tar.gz, got $tlist3" >&2; exit 1; }
    # Missing k2-export still fails loudly on the cached listing!
    if k2_daemon_helper_verify_tarball_export "$work/arm.tar.gz" >/dev/null 2>&1; then
        echo "expected missing k2-export to fail on cached listing" >&2; exit 1
    fi
    tlist4="$(grep -c '^tar -tvzf ' "$TAR_LOG")"
    [ "$tlist4" = "3" ] || { echo "expected cache hit (still 3 tar -tvzf calls) when catching missing k2-export, got $tlist4" >&2; exit 1; }

    # K2_NO_SCAN_CACHE=1 forces all 6 tarball checks to call tar -tvzf.
    : > "$TAR_LOG"
    K2_NO_SCAN_CACHE=1 k2_daemon_helper_verify_tarball_ptyd "$work/x64.tar.gz" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_daemon_helper_verify_tarball_export "$work/x64.tar.gz" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_daemon_helper_verify_tarball_deckrender "$work/x64.tar.gz" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_daemon_helper_verify_tarball_scenerender "$work/x64.tar.gz" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_screen_helper_verify_tarball "$work/x64.tar.gz" >/dev/null
    K2_NO_SCAN_CACHE=1 k2_k5_cli_verify_tarball "$work/x64.tar.gz" >/dev/null
    tlist5="$(grep -c '^tar -tvzf ' "$TAR_LOG")"
    [ "$tlist5" = "6" ] || { echo "expected 6 tar -tvzf calls with K2_NO_SCAN_CACHE=1, got $tlist5" >&2; exit 1; }
) && pass "spctl --assess and tar -tvzf memoize 6x -> 1x/arch, invalidate on change, never cache failures, honor K2_NO_SCAN_CACHE=1" \
  || fail "scan memoization behavioral checks"

# Standalone sourcing of macos-screen-helper-app.sh still works without macos-daemon-helper-app.sh.
(
    export PATH="$stub:$PATH"
    export SPCTL_LOG="$work/spctl-standalone.log"
    export TAR_LOG="$work/tar-standalone.log"
    : > "$SPCTL_LOG"
    : > "$TAR_LOG"
    # shellcheck source=scripts/macos-screen-helper-app.sh
    source "$ROOT/scripts/macos-screen-helper-app.sh"
    k2_screen_helper_verify_shipped "$app1" >/dev/null
    k2_screen_helper_verify_tarball "$work/x64.tar.gz" >/dev/null
    [ "$(wc -l < "$SPCTL_LOG" | tr -d ' ')" = "1" ]
    [ "$(grep -c '^tar -tvzf ' "$TAR_LOG")" = "1" ]
) && pass "macos-screen-helper-app.sh still works when sourced standalone" \
  || fail "macos-screen-helper-app.sh standalone fallback"

# ── 3: Parallel Step 7.9c k2cr_collect ─────────────────────────────────
echo "== Parallel Step 7.9c k2cr_collect =="
crepo="$work/crepo"
mkdir -p "$crepo"
git -C "$crepo" init -q
printf '[toolchain]\nchannel = "1.99.1"\n' > "$crepo/rust-toolchain.toml"
git -C "$crepo" add rust-toolchain.toml
git -C "$crepo" -c user.email=t@t -c user.name=t commit -q -m rel
CCOMMIT="$(git -C "$crepo" rev-parse HEAD)"
CTREE="$(git -C "$crepo" rev-parse 'HEAD^{tree}')"

cstub="$work/cstub"
mkdir -p "$cstub" "$work/barrier"
cat > "$cstub/k2" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[ "$1" = "compute" ] || exit 2
verb="$2"; job="$3"; shift 3
case "$verb" in
    get)
        [ "${FAIL_GET_JOB:-}" = "$job" ] && { echo "simulated get failure" >&2; exit 1; }
        printf '{"job":"%s","state":"done","ok":true,"exit":0,"commit":"%s","tree":"%s","receipt":{"verified":true}}\n' "$job" "$CCOMMIT" "$CTREE"
        ;;
    receipt)
        [ "${FAIL_RECEIPT_JOB:-}" = "$job" ] && { echo "simulated receipt failure" >&2; exit 1; }
        printf '{"job":"%s","verified":true,"receipt":{"node_fp":"fp-%s","artifacts":[]}}\n' "$job" "$job"
        ;;
    fetch)
        out=""
        while [ $# -gt 0 ]; do case "$1" in --out) out="$2"; shift 2 ;; *) shift ;; esac; done
        [ "${FAIL_FETCH_JOB:-}" = "$job" ] && { echo "simulated fetch failure" >&2; exit 1; }
        mkdir -p "$out"
        if [ -n "${BARRIER_DIR:-}" ]; then
            : > "$BARRIER_DIR/$job"
            other=""
            case "$job" in
                job-L1) other="job-L3" ;;
                job-L3) other="job-L1" ;;
            esac
            if [ -n "$other" ]; then
                i=0
                while [ ! -e "$BARRIER_DIR/$other" ]; do
                    i=$((i + 1))
                    if [ "$i" -ge 50 ]; then
                        echo "barrier timeout waiting for $other (fetches were serial!)" >&2
                        exit 1
                    fi
                    sleep 0.1
                done
            fi
        fi
        printf '{"job":"%s","files":[]}\n' "$job"
        ;;
    *) exit 2 ;;
esac
EOF
chmod +x "$cstub/k2"

# Minimal stub compute_release.py that records check-job order and succeeds.
cat > "$work/stub_cr.py" <<'PY'
import json, sys
cmd = sys.argv[1]
if cmd == "check-job":
    label = sys.argv[sys.argv.index("--label") + 1]
    print(json.dumps({"ok": True, "label": label, "node": "n-" + label, "node_fp": "fp-" + label, "problems": []}))
    sys.exit(0)
elif cmd in ("dual-nodes", "same-files"):
    print(cmd + " ok")
    sys.exit(0)
sys.exit(1)
PY

run_collect_case() {
    local name="$1"; shift
    local st="$work/cstate-$name" fl="$work/cfiles-$name"
    mkdir -p "$st" "$fl"
    (
        cd "$crepo"
        export PATH="$cstub:$PATH" CCOMMIT CTREE
        for kv in "$@"; do export "${kv?}"; done
        # shellcheck source=scripts/lib/compute-release.sh
        source "$ROOT/scripts/lib/compute-release.sh"
        K2CR_PY="$work/stub_cr.py"
        k2cr_init "0.47.6" "$CCOMMIT" "$st" "$fl"
        printf 'L1\tjob-L1\tnode-a\tlinux-bins\tx86_64\t["bash"]\n' > "$st/jobs.tsv"
        printf 'L3\tjob-L3\tnode-b\tlinux-app\tx86_64\t["bash"]\n' >> "$st/jobs.tsv"
        printf 'V1\tjob-V1\tnode-c\tlinux-bins\tx86_64\t["bash"]\n' >> "$st/jobs.tsv"
        k2cr_collect
    ) > "$work/c-$name.out" 2>&1
}

rm -f "$work/barrier"/*
if run_collect_case parallel "BARRIER_DIR=$work/barrier"; then
    order="$(grep 'verified (job' "$work/cstate-parallel/summary.txt" | awk '{print $2}' | tr '\n' ',')"
    if [ "$order" = "L1,L3,V1," ]; then
        pass "k2cr_collect fetches L1/L3/V1 concurrently (rendezvous barrier passed) and logs verdicts in deterministic jobs.tsv order"
    else
        fail "k2cr_collect verdict order" "got $order"
    fi
else
    fail "k2cr_collect parallel rendezvous" "$(cat "$work/c-parallel.out")"
fi

# Failure propagation: fetch failure on L3 fails k2cr_collect loudly while still verifying L1 and V1.
if run_collect_case fail-fetch "FAIL_FETCH_JOB=job-L3"; then
    fail "k2cr_collect should fail when L3 fetch fails" "$(cat "$work/c-fail-fetch.out")"
elif grep -q 'L3: fetch failed: simulated fetch failure' "$work/c-fail-fetch.out" \
    && grep -q '✓ L1 verified' "$work/c-fail-fetch.out" \
    && grep -q '✓ V1 verified' "$work/c-fail-fetch.out"; then
    pass "k2cr_collect reports fetch failure loudly without dropping sibling jobs"
else
    fail "k2cr_collect fetch failure output" "$(cat "$work/c-fail-fetch.out")"
fi

if run_collect_case fail-receipt "FAIL_RECEIPT_JOB=job-V1"; then
    fail "k2cr_collect should fail when V1 receipt fails" "$(cat "$work/c-fail-receipt.out")"
elif grep -q 'V1: no receipt: simulated receipt failure' "$work/c-fail-receipt.out"; then
    pass "k2cr_collect reports receipt failure loudly"
else
    fail "k2cr_collect receipt failure output" "$(cat "$work/c-fail-receipt.out")"
fi

if run_collect_case fail-get "FAIL_GET_JOB=job-L1"; then
    fail "k2cr_collect should fail when L1 get fails" "$(cat "$work/c-fail-get.out")"
elif grep -q 'L1: k2 compute get failed: simulated get failure' "$work/c-fail-get.out"; then
    pass "k2cr_collect reports get failure loudly"
else
    fail "k2cr_collect get failure output" "$(cat "$work/c-fail-get.out")"
fi

# ── 4: --from-dir argument validation on sign-*.sh ─────────────────────
echo "== --from-dir argument validation on sign-root-helper, sign-k2-node, sign-app-engine =="
for s in sign-root-helper.sh sign-k2-node.sh sign-app-engine.sh; do
    if out="$(bash "$ROOT/scripts/$s" 0.46.99 --from-dir "$work/no-such-dir" 2>&1)"; then
        fail "$s should reject missing --from-dir" "$out"
    elif grep -q -- "--from-dir is not a directory" <<<"$out"; then
        pass "$s rejects non-existent --from-dir loudly before preflight"
    else
        fail "$s missing --from-dir error" "$out"
    fi
done

# ── 5: Rank #7 Web SPA pre-build overlap wiring & lifecycle ────────────
echo "== Rank #7 Web SPA pre-build during Step 4/7 Apple notary waits =="
python3 -I - "$ROOT/scripts/release.sh" <<'PY' && pass "release.sh runs k2_web_prebuild_start after Step 2 and joins k2_web_prebuild_wait strictly before Step 7.2 (and kills in EXIT trap)" || fail "Rank #7 wiring"
import re, sys
s = open(sys.argv[1]).read()
step2 = s.index('k2_build_mac_binaries "target/release/bundle/macos/${K2RN_APP}"')
start = s.index('\nk2_web_prebuild_start\n')
app_notary = s.index('xcrun notarytool submit "/tmp/${K2RN_NOTARY_ZIP}"')
wait_web = s.index('\nk2_web_prebuild_wait\n')
step72 = s.index('# ── Step 7.2: the Intel Mac')
assert step2 < start < app_notary < wait_web < step72, (step2, start, app_notary, wait_web, step72)
assert re.search(r'^k2_arch_gate_on_exit\(\) \{.*?k2_web_prebuild_kill \|\| true.*?k2_release_restore_leftovers', s, re.M | re.S)
PY

# Behavioral test of k2_web_prebuild_start / wait / kill extracted from release.sh.
awk '/^# ── Web SPA pre-build/{on=1} /^# EXIT trap:/{if (on) exit} on{print}' "$ROOT/scripts/release.sh" > "$work/web-prebuild.sh"
mkdir -p "$work/wp/scripts" "$work/wp/target/release"
cat > "$work/wp/scripts/publish-web-bundles.sh" <<'EOF'
#!/usr/bin/env bash
echo "publish-web $*" >> "$WP_LOG"
sleep "${WP_SLEEP:-0}"
exit "${WP_RC:-0}"
EOF
chmod +x "$work/wp/scripts/publish-web-bundles.sh"

run_wp() {
    local code="$1"; shift
    (
        set -euo pipefail
        export PROJECT_DIR="$work/wp" VERSION="0.47.6" WP_LOG="$work/wp.log"
        : > "$WP_LOG"
        if [ $# -gt 0 ]; then export "$@"; fi
        k2dry_on() { [ "${TEST_DRY:-0}" = 1 ]; }
        k2rl_skip_web() { [ "${TEST_SKIP:-0}" = 1 ]; }
        k2_kill_tree() { kill "$1" 2>/dev/null || true; }
        # shellcheck disable=SC1090
        source "$work/web-prebuild.sh"
        eval "$code"
    )
}

if out="$(run_wp 'k2_web_prebuild_start; k2_web_prebuild_wait' 2>&1)" \
    && grep -qx 'publish-web 0.47.6 --build-only' "$work/wp.log" \
    && grep -q 'Web SPA pre-build finished' <<<"$out"; then
    pass "k2_web_prebuild_start/wait runs publish-web-bundles.sh --build-only (no upload)"
else
    fail "web prebuild happy path" "$out; log=$(cat "$work/wp.log")"
fi

if out="$(run_wp 'k2_web_prebuild_start; k2_web_prebuild_wait' TEST_DRY=1 2>&1)" \
    && [ ! -s "$work/wp.log" ]; then
    pass "k2_web_prebuild_start skips under --dry-run"
else
    fail "web prebuild dry-run" "$out; log=$(cat "$work/wp.log")"
fi

if out="$(run_wp 'k2_web_prebuild_start; k2_web_prebuild_wait' TEST_SKIP=1 2>&1)" \
    && [ ! -s "$work/wp.log" ]; then
    pass "k2_web_prebuild_start skips when k2rl_skip_web is true"
else
    fail "web prebuild skip-web" "$out; log=$(cat "$work/wp.log")"
fi

if out="$(run_wp 'k2_web_prebuild_start; k2_web_prebuild_wait' WP_RC=1 2>&1)" \
    && grep -q 'WARNING: background web SPA pre-build exited rc=1' <<<"$out"; then
    pass "failed background web prebuild warns and lets Step 8.6 retry/gate"
else
    fail "web prebuild failure warning" "$out"
fi

if out="$(run_wp 'k2_web_prebuild_start; pid="$K2_WEB_PREBUILD_PID"; k2_web_prebuild_kill; ! kill -0 "$pid" 2>/dev/null' WP_SLEEP=30 2>&1)"; then
    pass "k2_web_prebuild_kill stops an in-flight pre-build on abort"
else
    fail "web prebuild kill" "$out"
fi

echo ""
echo "release-r3-scans-and-fetch: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
