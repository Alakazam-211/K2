#!/usr/bin/env bash
# build-macos-intel-unsigned.sh — cross-build the Intel (x86_64-apple-darwin)
# macOS app + helpers UNSIGNED on a macOS K2 Compute node (e.g. k2n1-m4, 12 GB
# cap, 7 CPUs) in parallel with the Apple Silicon build on the release Mac.
#
# No signing keys or notarization credentials ever touch the compute node.
# The release Mac fetches dist-intel-unsigned/<App>.tar.gz + SHA256SUMS.txt,
# verifies the sha256 against the signed compute receipt, and performs Developer
# ID signing, Rosetta launch check, notarization, and DMG packaging in Step 7.2.
#
# Usage (from repo root on a macOS compute node):
#   bash scripts/ci/build-macos-intel-unsigned.sh <version>
set -euo pipefail

VERSION="${1:-}"
VERSION="${VERSION#v}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] \
    || { echo "FATAL: usage: build-macos-intel-unsigned.sh <x.y.z>" >&2; exit 1; }

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

# Never accept or touch signing credentials on the compute node.
unset APPLE_SIGNING_IDENTITY APPLE_TEAM_ID ASC_API_KEY_P8 ASC_API_KEY_ID ASC_API_ISSUER

# Brand selection passed via BUILD_BRAND_DIR + BUILD_BRAND_TREE (same helper as
# build-linux-bins.sh and build-linux-app.sh).
# shellcheck source=scripts/ci/brand-env.sh
source "$ROOT/scripts/ci/brand-env.sh"
k2_ci_brand_env "$ROOT" || exit 1

# Vault-injected OAuth secrets (exact BUILD_* -> K2_* mapping + validation as
# scripts/ci/build-linux-bins.sh).
for v in GMAIL_CLIENT_ID GMAIL_CLIENT_SECRET MICROSOFT_CLIENT_ID; do
    src="BUILD_$v" dst="K2_$v"
    if [ -n "${!src:-}" ] && [ -z "${!dst:-}" ]; then
        export "$dst=${!src}"
    fi
done
# shellcheck source=scripts/require-mail-oauth-build-env.sh
source "$ROOT/scripts/require-mail-oauth-build-env.sh"
require_mail_oauth_build_env

# Partner zone list (cross-brand sign-in): vault secret VITE_K2_SERVED_ZONES
# checked against the plan's BUILD_SERVED_ZONES_SHA256, never a plain env value
# (exact same check as scripts/ci/build-linux-app.sh).
k2_zones_sha256() {
    VITE_K2_SERVED_ZONES="${VITE_K2_SERVED_ZONES:-}" python3 -I -c 'import hashlib, os; print(hashlib.sha256(os.environ["VITE_K2_SERVED_ZONES"].encode()).hexdigest())'
}
if [ -n "${BUILD_SERVED_ZONES_SHA256:-}" ]; then
    if [ -z "${VITE_K2_SERVED_ZONES:-}" ]; then
        echo "FATAL: the plan names a partner zone list (BUILD_SERVED_ZONES_SHA256) but the job has no VITE_K2_SERVED_ZONES secret (a person grants it: k2 vault grant <name> --to compute:<ws>/<node> --as env --env-name VITE_K2_SERVED_ZONES)" >&2
        exit 1
    fi
    if [ "$(k2_zones_sha256)" != "$BUILD_SERVED_ZONES_SHA256" ]; then
        echo "FATAL: the vault's VITE_K2_SERVED_ZONES is not the release Mac's (their sha256 differ); update the vault entry, then build again" >&2
        exit 1
    fi
fi

# shellcheck source=scripts/lib/release-names.sh
source "$ROOT/scripts/lib/release-names.sh"
# shellcheck source=scripts/lib/build-binaries.sh
source "$ROOT/scripts/lib/build-binaries.sh"
# shellcheck source=scripts/lib/brand-mark-gate.sh
source "$ROOT/scripts/lib/brand-mark-gate.sh"

k2rn_load "$ROOT" "$VERSION" || exit 1
[ "${K2RN_MAC_X64:-0}" = 1 ] || { echo "FATAL: brand ${K2RN_BRAND_ID} does not ship an Intel Mac app for ${VERSION}" >&2; exit 1; }

if ! rustup target list --installed | grep -qx x86_64-apple-darwin; then
    echo "Adding x86_64-apple-darwin target..."
    rustup target add x86_64-apple-darwin
fi

echo "Installing frontend dependencies (bun install --frozen-lockfile)..."
bun install --frozen-lockfile

# Keep peak RSS comfortably inside the 12 GB macOS mini cap (measured 9.0G / 12.0G
# with today's fat LTO and CARGO_BUILD_JOBS=4, sequential tauri + sidecars).
APP_REL="target/x86_64-apple-darwin/release/bundle/macos/${K2RN_APP}"
export K2_MAC_TARGET="x86_64-apple-darwin"
export K2_MAC_BUILD_PARALLEL=0
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
# Use checkout-local target/ so k2_build_mac_binaries' $out paths match.
unset CARGO_TARGET_DIR

echo "Cross-building unsigned Intel Mac app (${K2RN_APP}, x86_64-apple-darwin, fat LTO, ${CARGO_BUILD_JOBS} jobs)..."
k2_build_mac_binaries "$APP_REL" || { echo "FATAL: unsigned Intel Mac build failed" >&2; exit 1; }
k2_assert_mac_app_arch "$APP_REL" x86_64 || exit 1
k2_assert_no_build_paths "$APP_REL" || exit 1

BRAND="$(k2bm_release_brand "$VERSION")" || exit 1
if [ -n "$BRAND" ]; then
    k2bm_check_app "$BRAND" "${K2RN_APP}" "$APP_REL" || exit 1
fi

OUT="$ROOT/dist-intel-unsigned"
rm -rf "$OUT"
mkdir -p "$OUT"
ARCHIVE="${K2RN_APP}.tar.gz"
COPYFILE_DISABLE=1 tar -czf "$OUT/$ARCHIVE" -C "$(dirname "$APP_REL")" "$K2RN_APP"
( cd "$OUT" && shasum -a 256 "$ARCHIVE" > SHA256SUMS.txt )
echo "Unsigned Intel Mac bundle ready: $OUT/$ARCHIVE ($(shasum -a 256 "$OUT/$ARCHIVE" | awk '{print $1}'))"
