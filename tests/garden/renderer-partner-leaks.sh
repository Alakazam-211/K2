#!/usr/bin/env bash
# Compute only: this suite builds with cargo. Run it on K2 Compute, never on a
# developer's machine (see tests/README.md, "Garden suites that build").
#
# A partner brand's web bundle names that brand only: brand/xy's web build
# with its own Help explorer catalog (scripts/brand/partner-web-build.sh,
# which builds xy's k5 and k2-node for it), scanned by
# scripts/brand/renderer-leaks.mjs. No string a person can read holds
# k2.dev, Kessel or a bare K2, beyond the reviewed rows of
# scripts/brand/renderer-leaks-allow.txt (licence notices, code, and the
# listed debt), and no row is stale. Then: a partner web build without its
# own catalog is refused. Last, the App gateway's bundled pages the daemon
# serves (the App sign-in page, reset, Thread and set-password) built for
# brand/xy show no K2 where a person reads them, with xy's terms above the
# password field, and the pages as written do (the bite):
# crates/k2-daemon/src/skin_gateway/brand_pages.rs's tests, run for xy.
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
T="$(mktemp -d "${TMPDIR:-/tmp}/k2-partner-pages.XXXXXX")"
trap 'rm -f "$LOG"; rm -rf "$T"; node scripts/brand-values.mjs renderer > /dev/null' EXIT
K2_BRAND_DIR=brand/xy CARGO_TARGET_DIR="$T" cargo test --locked -p k2-daemon --lib skin_gateway::brand_pages > "$T/pages.log" 2>&1 \
    || { grep -E "FAILED|panicked|error" "$T/pages.log" | head -40; echo "FAIL: brand/xy's App gateway pages"; exit 1; }
grep -q "this_builds_pages_follow_its_brand_file ... ok" "$T/pages.log" || { tail -20 "$T/pages.log"; echo "FAIL: the xy pages test did not run"; exit 1; }
grep -q "a_partners_pages_name_its_own_product ... ok" "$T/pages.log" || { tail -20 "$T/pages.log"; echo "FAIL: the pages bite did not run"; exit 1; }
echo "renderer partner leaks: brand/xy's bundle passed; a build without its catalog is refused; its App gateway pages name it only"
