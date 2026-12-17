#!/usr/bin/env bash
# build-macos-intel-unsigned.sh — cross-build the Intel (x86_64-apple-darwin)
# macOS app + helpers UNSIGNED on the pinned macOS K2 Compute node (K2_INTEL_MAC_NODE, 12 GB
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
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$ ]] \
    || { echo "FATAL: usage: build-macos-intel-unsigned.sh <x.y.z|x.y.z-rc.N>" >&2; exit 1; }

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
# The helper-app scripts (macos-daemon-helper-app.sh, macos-screen-helper-app.sh)
# read PROJECT_DIR, as release.sh and build-local.sh set it; under set -u an
# unset one stops the bundling step.
PROJECT_DIR="$ROOT"
export PROJECT_DIR

# Never accept or touch signing credentials on the compute node.
unset APPLE_SIGNING_IDENTITY APPLE_TEAM_ID ASC_API_KEY_P8 ASC_API_KEY_ID ASC_API_ISSUER

# This build's own cargo home and bun cache, new and empty, in the job's own
# temporary folder (K2 deletes it with the job): every crate and package is
# downloaded here and checked against Cargo.lock and bun.lock. The node's
# CARGO_HOME and BUN_INSTALL_CACHE_DIR belong to the workspace, so any job of
# it may write there, as it may into the node's target and sccache folders:
# cargo builds in the checkout's own target/ (k2_build_mac_binaries' $out
# paths are there too), with no compiler wrapper.
JOB_OWN="$(mktemp -d "${TMPDIR:-/tmp}/k2-intel-own.XXXXXX")"
JOB_OWN="$(cd "$JOB_OWN" && pwd -P)"
mkdir "$JOB_OWN/cargo-home" "$JOB_OWN/bun-cache"
export CARGO_HOME="$JOB_OWN/cargo-home" BUN_INSTALL_CACHE_DIR="$JOB_OWN/bun-cache"
export CARGO_NET_RETRY=10
unset CARGO_TARGET_DIR SCCACHE_DIR
unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_BUILD_RUSTC_WRAPPER CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER
echo "Own cargo home and bun cache: $JOB_OWN"

# cargo, bun and node also read settings from the folders above the
# checkout. On a node those folders aren't this job's: none may hold any.
if [ -n "${K2_COMPUTE_JOB:-}" ]; then
    above="$ROOT"
    while [ "$above" != / ]; do
        above="$(dirname "$above")"
        for name in .cargo node_modules package.json bunfig.toml .bunfig.toml .npmrc .env .env.local .env.production \
            .env.production.local tsconfig.json .browserslistrc browserslist .postcssrc postcss.config.js postcss.config.mjs postcss.config.cjs; do
            if [ -e "${above%/}/$name" ] || [ -L "${above%/}/$name" ]; then
                echo "FATAL: ${above%/}/$name is above the checkout and would change this build; remove it on the node" >&2
                exit 1
            fi
        done
    done
    # The checkout's .git leads into the node's git mirror, which other jobs
    # may write. Nothing here needs git: the brand's tree id is computed from
    # its files, the commit and tree come from BUILD_COMMIT and BUILD_TREE.
    rm -rf "${ROOT:?}/.git"
fi

# Brand selection passed via BUILD_BRAND_DIR + BUILD_BRAND_TREE (same helper as
# build-linux-bins.sh and build-linux-app.sh).
# shellcheck source=scripts/ci/brand-env.sh
source "$ROOT/scripts/ci/brand-env.sh"
k2_ci_brand_env "$ROOT" || exit 1

# Mail OAuth values as job env BUILD_* (a macOS node takes no --secret; they
# ship inside every released binary anyway: scripts/lib/release-intel-compute.sh),
# with the same BUILD_* -> K2_* mapping + validation as build-linux-bins.sh.
for v in GMAIL_CLIENT_ID GMAIL_CLIENT_SECRET MICROSOFT_CLIENT_ID; do
    src="BUILD_$v" dst="K2_$v"
    if [ -n "${!src:-}" ] && [ -z "${!dst:-}" ]; then
        export "$dst=${!src}"
    fi
done
# shellcheck source=scripts/require-mail-oauth-build-env.sh
source "$ROOT/scripts/require-mail-oauth-build-env.sh"
require_mail_oauth_build_env

# Partner zone list (cross-brand sign-in): VITE_K2_SERVED_ZONES (job env from
# the release Mac's preset, with K2_INTEL_COMPUTE_ZONES=env) checked against
# the plan's BUILD_SERVED_ZONES_SHA256 (same check as build-linux-app.sh).
k2_zones_sha256() {
    VITE_K2_SERVED_ZONES="${VITE_K2_SERVED_ZONES:-}" python3 -I -c 'import hashlib, os; print(hashlib.sha256(os.environ["VITE_K2_SERVED_ZONES"].encode()).hexdigest())'
}
if [ -n "${BUILD_SERVED_ZONES_SHA256:-}" ]; then
    if [ -z "${VITE_K2_SERVED_ZONES:-}" ]; then
        echo "FATAL: the plan names a partner zone list (BUILD_SERVED_ZONES_SHA256) but the job has no VITE_K2_SERVED_ZONES (release.sh sends it in its preset with K2_INTEL_COMPUTE_ZONES=env)" >&2
        exit 1
    fi
    if [ "$(k2_zones_sha256)" != "$BUILD_SERVED_ZONES_SHA256" ]; then
        echo "FATAL: the job's VITE_K2_SERVED_ZONES is not the release Mac's (their sha256 differ); build again" >&2
        exit 1
    fi
fi

# The brand's names first, then the build libraries: macos-daemon-helper-app.sh
# and macos-screen-helper-app.sh (sourced by build-binaries.sh) read K2RN_*
# once, when sourced, as release.sh does it (k2rn_load, then the libraries).
# In the other order (0.47.5-rc.5) the job's K5.app held brand k2's helpers
# (K2 Daemon.app, K2 Screen.app, dev.k2.app.* ids), and the release Mac's
# check, looking for K5 Daemon.app's daemon, found none and built Intel itself.
# shellcheck source=scripts/lib/release-names.sh
source "$ROOT/scripts/lib/release-names.sh"
k2rn_load "$ROOT" "$VERSION" || exit 1
[ "${K2RN_MAC_X64:-0}" = 1 ] || { echo "FATAL: brand ${K2RN_BRAND_ID} does not ship an Intel Mac app for ${VERSION}" >&2; exit 1; }

# shellcheck source=scripts/lib/build-binaries.sh
source "$ROOT/scripts/lib/build-binaries.sh"
# shellcheck source=scripts/lib/brand-mark-gate.sh
source "$ROOT/scripts/lib/brand-mark-gate.sh"

# The app's and its helpers' names are this brand's, as the release Mac
# checks and signs them (it reads the same K2RN_* through k2rn_load).
for pair in "K2_MAC_APP_NAME=$K2RN_APP" "K2_DAEMON_HELPER_APP=$K2RN_DAEMON_APP" \
    "K2_DAEMON_HELPER_BUNDLE_ID=$K2RN_ID_DAEMON" "K2_SCREEN_HELPER_APP=$K2RN_SCREEN_APP"; do
    name="${pair%%=*}" want="${pair#*=}"
    [ -n "$want" ] && [ "${!name:-}" = "$want" ] \
        || { echo "FATAL: $name is '${!name:-}', brand ${K2RN_BRAND_ID} says '$want': the helper libraries were sourced before k2rn_load" >&2; exit 1; }
done
echo "Names: ${K2RN_APP} with ${K2RN_DAEMON_APP} and ${K2RN_SCREEN_APP} (brand ${K2RN_BRAND_ID})."

# On a node the job's --needs brought it (scripts/lib/release-intel-compute.sh).
if ! rustup target list --installed | grep -qx x86_64-apple-darwin; then
    echo "Adding x86_64-apple-darwin target..."
    rustup target add x86_64-apple-darwin
fi

echo "Installing frontend dependencies (bun install --frozen-lockfile)..."
bun install --frozen-lockfile

# Keep peak RSS inside the 12 GB macOS mini cap: sequential tauri + sidecars, few jobs.
APP_REL="target/x86_64-apple-darwin/release/bundle/macos/${K2RN_APP}"
export K2_MAC_TARGET="x86_64-apple-darwin"
export K2_MAC_BUILD_PARALLEL=0
# Whatever K2's hint says (the job's --cpus, 7 here): at the end several
# programs link at once with fat LTO, and 4 of them took 12.1 GB (61bb2df0).
export CARGO_BUILD_JOBS=2
# k2-node sets CI=1 for every job; `tauri build` accepts only true/false
# (as build-linux-app.sh).
export CI=true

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

# build-info.json (as build-linux-bins.sh): what this build baked. The mail
# OAuth values are always baked here: require_mail_oauth_build_env passed
# and k2_build_mac_binaries checked the daemon for them (never a value in
# this file). The release Mac checks it against the signed receipt.
OAUTH_MS=false
_k2_oauth_is_placeholder "${K2_MICROSOFT_CLIENT_ID:-}" || OAUTH_MS=true
K2_BI_OUT="$OUT" K2_BI_VERSION="$VERSION" K2_BI_ARCHIVE="$ARCHIVE" K2_BI_OAUTH_MS="$OAUTH_MS" \
K2_BI_COMMIT="$(git -c safe.directory='*' rev-parse HEAD 2>/dev/null || printf '%s' "${BUILD_COMMIT:-unknown}")" \
K2_BI_TREE="$(git -c safe.directory='*' rev-parse 'HEAD^{tree}' 2>/dev/null || printf '%s' "${BUILD_TREE:-unknown}")" \
K2_BI_RUSTC="$(rustc -vV)" K2_BI_ZONES_SHA="${BUILD_SERVED_ZONES_SHA256:-}" \
K2_BI_BRAND_ID="$K2CB_BRAND_ID" K2_BI_BRAND_DIR="${K2CB_BRAND_DIR:-brand/k2}" K2_BI_BRAND_TREE="$K2CB_BRAND_TREE" \
python3 -I - <<'PY'
import hashlib, json, os
out = os.environ["K2_BI_OUT"]
archive = os.environ["K2_BI_ARCHIVE"]
info = {
    "kind": "macos-intel-app",
    "version": os.environ["K2_BI_VERSION"],
    "arch": "x86_64",
    "target": "x86_64-apple-darwin",
    "commit": os.environ["K2_BI_COMMIT"],
    "tree": os.environ["K2_BI_TREE"],
    "oauth": "baked",
    "oauth_microsoft": os.environ["K2_BI_OAUTH_MS"] == "true",
    "served_zones_sha256": os.environ["K2_BI_ZONES_SHA"] or None,
    "rustc": os.environ["K2_BI_RUSTC"],
    "brand": {"id": os.environ["K2_BI_BRAND_ID"], "dir": os.environ["K2_BI_BRAND_DIR"],
              "tree": os.environ["K2_BI_BRAND_TREE"] or None},
    "archive": archive,
    "archive_sha256": hashlib.sha256(open(os.path.join(out, archive), "rb").read()).hexdigest(),
}
json.dump(info, open(os.path.join(out, "build-info.json"), "w"), indent=2, sort_keys=True)
print(json.dumps({k: info[k] for k in ("version", "arch", "commit", "oauth", "oauth_microsoft")}))
PY
( cd "$OUT" && shasum -a 256 "$ARCHIVE" build-info.json > SHA256SUMS.txt )
echo "Unsigned Intel Mac bundle ready: $OUT/$ARCHIVE ($(shasum -a 256 "$OUT/$ARCHIVE" | awk '{print $1}'))"
