#!/usr/bin/env bash
# A brand's web bundle with its own Help explorer catalog:
#
#   bash scripts/brand/partner-web-build.sh <brand folder> [--strict]
#
# 1. k5-cli and k2-node built for the brand (cargo, K2_BRAND_DIR, a target
#    folder of its own under $TMPDIR, removed on every way out): the
#    commands whose pages the explorer shows, as that brand's build prints
#    them (crates/k5-cli/build.rs rewrites them).
# 2. Their catalog (scripts/gen-cli-explorer-catalog.mjs --cli --node),
#    kept as out/partner-web/cli-catalog.json.
# 3. The web build (vite.config.web.ts) with K2_BRAND_DIR and
#    K2_CLI_CATALOG: out/web/app/<version>/.
# 4. The leak scan (scripts/brand/renderer-leaks.mjs) on that bundle, its
#    list in out/partner-web/leaks.txt. It reports; --strict fails on a new
#    leak or a stale row (tests/garden/renderer-partner-leaks.sh runs
#    brand/xy that way: the allow file's rows are xy's).
# Then brand/k2's renderer modules are written back, as committed.
#
# Runs cargo: on K2 Compute (Linux), never on the M5. Needs node and the
# repo's node_modules (bun install).
set -euo pipefail
[ $# -ge 1 ] && [ $# -le 2 ] || { echo "usage: partner-web-build.sh <brand folder> [--strict]" >&2; exit 2; }
BRAND="$1"
STRICT=0
[ "${2:-}" = "" ] || [ "$2" = --strict ] || { echo "partner-web-build: the second argument is --strict" >&2; exit 2; }
[ "${2:-}" = --strict ] && STRICT=1
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
[ -f "$BRAND/brand.toml" ] || { echo "partner-web-build: no $BRAND/brand.toml" >&2; exit 2; }
BRAND="$(cd "$BRAND" && pwd)"
OUT="$ROOT/out/partner-web"
rm -rf "$OUT"
mkdir -p "$OUT"
T="$(mktemp -d "${TMPDIR:-/tmp}/k2-partner-web.XXXXXX")"
cleanup() {
    local rc=$?
    node scripts/brand-values.mjs renderer > /dev/null || rc=1
    rm -rf "$T"
    exit "$rc"
}
trap cleanup EXIT

echo "── partner web build: k5-cli and k2-node for $(basename "$BRAND") ──"
K2_BRAND_DIR="$BRAND" CARGO_TARGET_DIR="$T/target" cargo build --locked -p k5-cli --bin k5-cli -p k2-node --bin k2-node
echo "── partner web build: the Help explorer's catalog ──"
node scripts/gen-cli-explorer-catalog.mjs --cli "$T/target/debug/k5-cli" --node "$T/target/debug/k2-node" --out "$OUT/cli-catalog.json"
echo "── partner web build: the web bundle ──"
V="$(node -p "require('./package.json').version")"
K2_BRAND_DIR="$BRAND" K2_CLI_CATALOG="$OUT/cli-catalog.json" NODE_OPTIONS="${NODE_OPTIONS:---max-old-space-size=6144}" \
    npx vite build --config vite.config.web.ts > "$OUT/vite.log" 2>&1 || { tail -40 "$OUT/vite.log"; echo "partner-web-build: the web build failed"; exit 1; }
echo "partner web build: out/web/app/$V"
echo "── partner web build: the leak scan ──"
rc=0
node scripts/brand/renderer-leaks.mjs "out/web/app/$V" --list > "$OUT/leaks.txt" 2>&1 || rc=$?
tail -1 "$OUT/leaks.txt"
if [ "$STRICT" = 1 ] && [ "$rc" != 0 ]; then
    grep -E '^(leak|stale):' "$OUT/leaks.txt" | head -40
    echo "partner-web-build: the leak scan failed (--strict)"
    exit 1
fi
echo "partner web build: done"
