#!/usr/bin/env bash
# The shell CLI as this build's brand ships it, written to OUT:
#
#   bash scripts/brand/shell-copy.sh OUT
#
# The brand is K2_BRAND_DIR's (unset: brand/k2), as scripts/brand-values.mjs
# reads it. Brand k2's copy is cli/k2 byte for byte. Every other brand's is
# `scripts/build-cli.sh --brand <id>`'s: the k5-bridge section (K2's own
# home guard and the shell's install and update from K2's feeds) is swapped
# for its stand-in, the rule the k5 program's and the daemon's copies follow
# (k2_brand::bridge::shell_for). A brand with cli.no_bash ships no shell
# CLI: refused, exit 1, nothing written.
#
# A package that installs the script by hand uses this (packaging/arch's
# PKGBUILD); the app bundle gets the same copy from the Tauri overlay
# (scripts/brand-values.mjs tauri). tests/packaging/brand-shell-copy.sh
# runs both brands.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ "$#" = 1 ] && [ -n "$1" ] || { echo "usage: shell-copy.sh OUT" >&2; exit 2; }
OUT="$1"
values="$(cd "$ROOT" && node scripts/brand-values.mjs shell)"
BRAND_ID="" BRAND_NO_BASH=""
eval "$(printf '%s\n' "$values" | grep -E '^BRAND_(ID|NO_BASH)=')"
[ -n "$BRAND_ID" ] || { echo "shell-copy: the brand has no id" >&2; exit 2; }
if [ "$BRAND_NO_BASH" = 1 ]; then
    echo "shell-copy: brand $BRAND_ID carries no shell CLI (cli.no_bash)" >&2
    exit 1
fi
if [ "$BRAND_ID" = k2 ]; then
    cp "$ROOT/cli/k2" "$OUT"
    chmod +x "$OUT"
    echo "shell-copy: wrote brand k2's copy (cli/k2) to $OUT"
else
    bash "$ROOT/scripts/build-cli.sh" --brand "$BRAND_ID" --out "$OUT"
fi
