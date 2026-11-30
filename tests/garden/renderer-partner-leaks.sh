#!/usr/bin/env bash
# A partner brand's web bundle names that brand only: brand/xy's web build
# (vite.config.web.ts, K2_BRAND_DIR=brand/xy), scanned by
# scripts/brand/renderer-leaks.mjs. No string a person can read holds
# k2.dev, Kessel or a bare K2, beyond the reviewed rows of
# scripts/brand/renderer-leaks-allow.txt (licence notices, code, and the
# listed debt), and no row is stale. Then brand/k2's modules are written
# back, as committed.
#
# Builds the renderer: on K2 Compute (Linux), not on the M5. Needs node
# and the repo's node_modules (bun install).
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$HERE"
restore() { node scripts/brand-values.mjs renderer > /dev/null; }
trap restore EXIT
V="$(node -p "require('./package.json').version")"
O="out/web/app/$V"
LOG="$(mktemp)"
K2_BRAND_DIR=brand/xy npx vite build --config vite.config.web.ts > "$LOG" 2>&1 || { tail -40 "$LOG"; echo "FAIL: brand/xy's web build"; exit 1; }
grep -q "export const BRAND_ID: string = 'xy'" src/renderer/lib/brand.generated.ts || { echo "FAIL: the build did not write brand/xy's module"; exit 1; }
node scripts/brand/renderer-leaks.mjs "$O"
echo "renderer partner leaks: brand/xy's bundle passed"
