#!/usr/bin/env bash
# A partner brand's web bundle names that brand only: brand/xy's web build
# with its own Help explorer catalog (scripts/brand/partner-web-build.sh,
# which builds xy's k5 and k2-node for it), scanned by
# scripts/brand/renderer-leaks.mjs. No string a person can read holds
# k2.dev, Kessel or a bare K2, beyond the reviewed rows of
# scripts/brand/renderer-leaks-allow.txt (licence notices, code, and the
# listed debt), and no row is stale. Then: a partner web build without its
# own catalog is refused.
#
# Runs cargo and the renderer build: on K2 Compute (Linux), not on the M5
# (scripts/ci/checks.sh brand-xy). Needs node and the repo's node_modules.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$HERE"
bash scripts/brand/partner-web-build.sh brand/xy --strict
grep -q '"usage": *"xy ' out/partner-web/cli-catalog.json || { echo "FAIL: xy's catalog does not use its own command"; exit 1; }
LOG="$(mktemp)"
trap 'rm -f "$LOG"; node scripts/brand-values.mjs renderer > /dev/null' EXIT
if K2_BRAND_DIR=brand/xy npx vite build --config vite.config.web.ts > "$LOG" 2>&1; then
    echo "FAIL: a partner web build with no catalog of its own went through"; exit 1
fi
grep -q "needs its own CLI catalog" "$LOG" || { tail -20 "$LOG"; echo "FAIL: the refusal does not say why"; exit 1; }
echo "renderer partner leaks: brand/xy's bundle passed; a build without its catalog is refused"
