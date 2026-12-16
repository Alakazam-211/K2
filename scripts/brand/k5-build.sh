#!/usr/bin/env bash
# The k5 build: brand k5 (our second zone, k5.dev) built and checked, the
# way scripts/brand/xy-build.sh builds brand/xy, for the K5 rehearsal.
#
#   bash scripts/brand/k5-build.sh
#
# 0. The name policy on brand/k5 (scripts/brand.sh lint), and the renderer
#    values it makes (box zone k5.dev, sign-in edge app.k5.dev).
# 1. cargo check of the workspace's crates (xy-build's list) with
#    K2_BRAND_DIR=brand/k5, every target, -D warnings.
# 2. The tests that say what a k5 box is: k2-brand's; k2-client's hosts and
#    brand tests and its host golden (names, cert SANs and the platform
#    zone under k5.dev; the update feeds on dl.k5.dev); k2-core's and the
#    daemon's `brand_rule_` tests (the cert request names zone k5.dev, TURN
#    is asked with the label and uses the host the relay returns, `GET /`
#    goes to <label>.app.k5.dev), the
#    daemon's sign-in redirect and App engine tests, the host goldens of
#    k2-node and the daemon, and k5's update family (its own feed, never
#    GitHub).
# 3. cargo build of every program a brand's Linux build ships
#    (scripts/brand/shipped-bins-linux.txt), the marked ones carrying the k5
#    brand mark (scripts/brand/check-brand-mark.py), and k5's update family
#    naming dl.k5.dev, never GitHub (scripts/brand/check-update-output.sh).
#    No program holds a test-rig or debug marker, and k5's shell carries no
#    K2 guard against K5's home (cli/src/prelude.sh's k5-bridge section is
#    brand k2's; tests/packaging/bridge-release-strings.sh --also).
#
# A build meant to ship carries no placeholder key
# (scripts/brand/check-no-placeholder-key.sh, at the start and again before
# any artifact is handed over; it stays for good). brand/k5 holds the two
# relays' real keys, so a plain run passes it. K5_REHEARSAL=1: a rehearsal
# build, let through with one loud "REHEARSAL BUILD: NOT FOR ANYONE" line
# even with a placeholder; release.sh and the signer refuse K5_REHEARSAL.
#
# K5_BUILD_OUT=<folder>: also copy the built programs there (the rehearsal's
# artifacts; a compute job keeps them with --artifact). With K5_WEB=1 too
# (needs node and the repo's node_modules: bun install --frozen-lockfile),
# the K5 web client: `vite build --config vite.config.web.ts` with
# K2_BRAND_DIR=brand/k5 (its brand-values hook writes the renderer's
# brand.generated.ts and hosts.generated.ts for k5 first), packed as
# k5-web.tgz from out/web; the committed brand/k2 modules are written back
# after.
#
# The target folder is this run's own, under $TMPDIR, removed on every way
# out (K5_MIN_FREE_GB, default 40, is checked first). Runs cargo: on K2
# Compute (Linux) only.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
STEP_N=0 STEP_NAME="" STEP_AT=$SECONDS
step_done() { [ "$STEP_N" = 0 ] || echo "M k5 step $STEP_N=$1 ($(( (SECONDS - STEP_AT) / 60 )) min): $STEP_NAME"; }
step() { step_done 0; STEP_N=$((STEP_N + 1)) STEP_NAME="$*" STEP_AT=$SECONDS; echo ""; echo "── k5 build: $* ──"; }

export RUSTFLAGS="${RUSTFLAGS:--D warnings}"
export K2_BRAND_DIR=brand/k5
K5_MIN_FREE_GB="${K5_MIN_FREE_GB:-40}"

step "brand/k5's names pass the name policy, its renderer values, and no placeholder key (unless K5_REHEARSAL=1)"
bash scripts/brand.sh lint brand/k5
# A build meant to ship carries no placeholder edge key; K5_REHEARSAL=1
# lets a rehearsal build through with one loud line.
bash scripts/brand/check-no-placeholder-key.sh brand/k5
hosts="$(node scripts/brand-values.mjs hosts --print --brand brand/k5)"
printf '%s\n' "$hosts" | grep -qx "export const BOX_ZONE: string = 'k5.dev'" \
    || { echo "k5 build: brand/k5's box zone is not k5.dev" >&2; exit 1; }
printf '%s\n' "$hosts" | grep -qx "export const APP_ZONE: string = 'app.k5.dev'" \
    || { echo "k5 build: brand/k5's sign-in edge is not app.k5.dev" >&2; exit 1; }

K5_PARENT="${TMPDIR:-/tmp}"
free_gb="$(df -Pk "$K5_PARENT" | awk 'NR == 2 { print int($4 / 1048576) }')"
echo "M k5 target: ${free_gb:-unknown} GB free under $K5_PARENT (want $K5_MIN_FREE_GB)"
if [ -z "$free_gb" ] || [ "$free_gb" -lt "$K5_MIN_FREE_GB" ]; then
    echo "M k5 build=1 failed: [disk: ${free_gb:-unknown} GB free under $K5_PARENT, want $K5_MIN_FREE_GB; nothing was built]"
    exit 1
fi
K5_TARGET="$(mktemp -d "$K5_PARENT/k2-k5-build.XXXXXX")"
cleanup() {
    local rc=$?
    step_done "$rc"
    echo "M k5 target size: $(du -sh "$K5_TARGET" 2>/dev/null | awk '{ print $1 }')"
    rm -rf "$K5_TARGET"
    echo "M k5 target removed: $([ -e "$K5_TARGET" ] && echo no || echo yes)"
    exit "$rc"
}
trap cleanup EXIT
export CARGO_TARGET_DIR="$K5_TARGET"
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"

step "cargo check, K2_BRAND_DIR=brand/k5"
cargo check --locked -p k2-core -p k2-client -p k2-daemon -p k2-node-proto -p k2-node \
    -p k2-root-proto -p k2-root-helper -p k2-app-engine -p k2-ptyd -p k2-release-keys -p k2-export \
    -p k2-deskd-proto -p k2-deskd -p k2-deckrender -p k2-scenerender -p k2-brand -p k5-cli --all-targets

step "what a k5 box is: names, certs, sign-in, updates (tests), K2_BRAND_DIR=brand/k5"
cargo test --locked -p k2-brand
cargo test --locked -p k2-client --lib -- hosts:: brand::
cargo test --locked -p k2-client --test brand_hosts
cargo test --locked -p k2-core --lib -- brand_rule_ cert_broker:: tunnel::tls::csr_
cargo test --locked -p k2-daemon --lib -- brand_rule_ app_web_root_location_tests engine_install::tests
cargo test --locked -p k2-node --test brand_hosts
cargo test --locked -p k2-node --lib -- enroll
cargo test --locked -p k2-daemon --test it_misc -- brand_hosts::
# A server that kept <label>.k2.dev: the real daemon answers in that zone.
cargo test --locked -p k2-daemon --test kept_zone_names_integration
cargo test --locked -p k5-cli --lib -- families::update::

LIST=scripts/brand/shipped-bins-linux.txt
SHIPPED="$(sed -e 's/#.*//' "$LIST" | awk 'NF { print $1 }')"
MARKED="$(sed -e 's/#.*//' "$LIST" | awk '$2 == "marked" { print $1 }')"
[ -n "$SHIPPED" ] || { echo "k5 build: $LIST names no program" >&2; exit 1; }
step "cargo build of every program the brand ships ($(echo $SHIPPED)), K2_BRAND_DIR=brand/k5"
for b in $SHIPPED; do
    cargo build --locked -p "$b" --bin "$b"
done
step "the marked programs carry the k5 brand mark, and only it ($(echo $MARKED))"
python3 scripts/brand/check-brand-mark.py --brand k5 $(for b in $MARKED; do printf '%s ' "$K5_TARGET/debug/$b"; done)

step "no rig or debug marker in any program, and no K2 home guard in k5's shell (PRD bridge 6.4, 18)"
bash tests/packaging/bridge-release-strings.sh --brand k5 $(for b in $SHIPPED; do printf '%s ' "$K5_TARGET/debug/$b"; done)
bash tests/packaging/bridge-release-strings.sh --brand k5 --also k5-home-takeover --also "This computer runs K5 now" "$K5_TARGET/debug/k5-cli"

step "k5's update family names dl.k5.dev, never GitHub"
bash scripts/brand/check-update-output.sh "$K5_TARGET/debug/k5-cli" brand/k5

if [ -n "${K5_BUILD_OUT:-}" ]; then
    step "the artifacts, into $K5_BUILD_OUT"
    # The packaging step's own check: no program it hands over carries a
    # placeholder key (K5_REHEARSAL=1 says so, loudly, and goes on).
    bash scripts/brand/check-no-placeholder-key.sh brand/k5 $(for b in $SHIPPED; do printf '%s ' "$K5_TARGET/debug/$b"; done)
    mkdir -p "$K5_BUILD_OUT"
    for b in $SHIPPED; do cp "$K5_TARGET/debug/$b" "$K5_BUILD_OUT/"; done
    if [ "${K5_WEB:-0}" = 1 ]; then
        rm -rf out/web
        npx vite build --config vite.config.web.ts
        grep -rqF "app.k5.dev" out/web || { echo "k5 build: the web client names no app.k5.dev" >&2; exit 1; }
        tar -C out -czf "$K5_BUILD_OUT/k5-web.tgz" web
        K2_BRAND_DIR= node scripts/brand-values.mjs renderer
    fi
    ls -l "$K5_BUILD_OUT"
fi

step_done 0
STEP_N=0
echo ""
echo "k5 build: passed"
