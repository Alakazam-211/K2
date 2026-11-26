#!/usr/bin/env bash
# DRAFT (sign-off: signing). Build, sign and notarize the K5 preview app
# (brand/k5-preview) on the release Mac, for the owner to try the rebrand as it
# lands (k5-debut-readiness section 5). Not run by any lane: K2 routes it to
# the Kessel Steward first, and it runs on the release Mac from a local GUI terminal
# (iTerm/Terminal, never plain SSH: codesign fails with
# errSecInternalComponent there), after a release that lands rebrand steps.
#
#   K5_PREVIEW_BUILD_GO=1 K5_PREVIEW_RELEASE_HOST=<host> \
#     bash scripts/brand/k5-preview-build.sh <commit> [<out dir>]
#
# K5_PREVIEW_RELEASE_HOST: the release Mac's LocalHostName. The script runs
# only on the host it names (machine names are kept out of the repo).
#
# What it makes: "K5 Preview.app" (bundle dev.k5.preview.app, helpers
# dev.k5.preview.app.daemon/.screen/.ptyd/.export/.deckrender/.scenerender,
# URL scheme k5preview://, home ~/.k5-preview, fixed ports +100), signed
# with the same Developer ID team as K2, notarized, stapled, zipped into
# <out dir> (default ~/K5-preview-builds/<commit>). Nothing is published:
# no update feed, no GitHub release, no update signatures (no k2sign: the
# preview signs no update files). Hand it over privately.
#
# It never touches this Mac's K2: it builds in a throwaway worktree of
# <commit> (its own target/), writes the brand's Tauri overlay and
# Info.plist only there, and installs nothing. The preview is installed by
# hand on the test Mac (a mini), beside K2.
#
# Known gaps before the first real run (each fails loudly below, never
# silently builds a K2):
#   - scripts/lib/build-binaries.sh and the helper checks still look for
#     "K2.app" (C8, lane L8: the release path from the brand). Until that
#     lands the bundle check below stops the build, naming the app it found.
#   - k5-cli is signed as K2RN_ID_CLI (dev.k5.preview.app.cli here; the helper
#     script's default stays dev.k2.app.k5-cli for K2, pinned by
#     tests/packaging/k5_cli_signing_pins.sh). A sign-off item.
#   - The bundle ids must be registered under our Apple team (the owner).
set -euo pipefail

die() { echo "k5-preview-build: $*" >&2; exit 1; }

[ "${K5_PREVIEW_BUILD_GO:-}" = 1 ] || die "a draft: set K5_PREVIEW_BUILD_GO=1 after the Steward's sign-off (and only on the release Mac)"
[ "$(uname -s)" = Darwin ] || die "builds on macOS only (the release Mac)"
release_host="${K5_PREVIEW_RELEASE_HOST:-}"
[ -n "$release_host" ] || die "set K5_PREVIEW_RELEASE_HOST to the release Mac's LocalHostName"
host="$(scutil --get LocalHostName 2>/dev/null || hostname -s)"
[ "$host" = "$release_host" ] || die "runs on the release Mac ($release_host) only; this is $host"
[ -z "${SSH_CONNECTION:-}" ] || die "run from a local GUI terminal, not SSH (codesign needs the GUI session's keychain)"

COMMIT="${1:-}"
[ -n "$COMMIT" ] || die "usage: K5_PREVIEW_BUILD_GO=1 $0 <commit> [<out dir>]"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SHA="$(git -C "$ROOT" rev-parse --verify "$COMMIT^{commit}")" || die "no commit $COMMIT"
OUT="${2:-$HOME/K5-preview-builds/${SHA:0:12}}"
SIGNING_IDENTITY="${SIGNING_IDENTITY:-Developer ID Application: LZTEK, LLC (36B8R93HXV)}"
TEAM_ID="36B8R93HXV"

WT="$(mktemp -d "${TMPDIR:-/tmp}/k5-preview-build.XXXXXX")/src"
cleanup() { git -C "$ROOT" worktree remove --force "$WT" >/dev/null 2>&1 || true; }
trap cleanup EXIT
git -C "$ROOT" worktree add --detach "$WT" "$SHA" >/dev/null
cd "$WT"

# ── The brand ──────────────────────────────────────────────────────────
export K2_BRAND_DIR=brand/k5-preview
node scripts/brand-values.mjs update-keys >/dev/null || die "brand/k5-preview's update keys are refused"
eval "$(node scripts/brand-values.mjs shell)"
# The names the helper scripts take (scripts/lib/release-names.sh's, lane
# L8). Its k2rn_load refuses a brand with no update feed, so the preview
# sets them here from the same reader.
# TODO(L8): once lane L8's k2rn_load accepts an empty update feed (asked
# 2026-11-24, with its no-digits check on brand-values names kept), replace
# this block with: source scripts/lib/release-names.sh; k2rn_load "$WT" <version>
# and drop the K2RN_* lines below (one loader for the brand's names).
export K2RN_DAEMON_APP="$BRAND_PRODUCT Daemon.app" K2RN_SCREEN_APP="$BRAND_PRODUCT Screen.app" \
    K2RN_ID_DAEMON="$BRAND_HELPER_ID_DAEMON" K2RN_ID_SCREEN="$BRAND_HELPER_ID_SCREEN" \
    K2RN_ID_PTYD="$BRAND_HELPER_ID_PTYD" K2RN_ID_EXPORT="$BRAND_HELPER_ID_EXPORT" \
    K2RN_ID_DECKRENDER="$BRAND_HELPER_ID_DECKRENDER" K2RN_ID_SCENERENDER="$BRAND_HELPER_ID_SCENERENDER" \
    K2RN_ID_CLI="$BRAND_HELPER_ID_CLI"
[ "$BRAND_ID" = k5-preview ] || die "brand is $BRAND_ID, not k5-preview"
[ "$BRAND_BUNDLE_ID" = dev.k5.preview.app ] || die "bundle id is $BRAND_BUNDLE_ID"
[ "$BRAND_UPDATE_FEED" = "" ] || die "the preview has an update feed ($BRAND_UPDATE_FEED); it must have none"
[ "$BRAND_HOME" = .k5-preview ] || die "home is $BRAND_HOME"
case "$BRAND_ID_PREFIX" in dev.k2|dev.k2.*) die "the preview's ids start with dev.k2 ($BRAND_ID_PREFIX)" ;; esac

# The app's config and Info.plist from the brand, in this worktree only.
node scripts/brand-values.mjs tauri --out target/brand/tauri.overlay.json
node scripts/brand-values.mjs info-plist --out src-tauri/Info.plist
TAURI_CONFIG="$(cat target/brand/tauri.overlay.json)"
export TAURI_CONFIG
node scripts/brand-values.mjs renderer >/dev/null

# ── Build (the release build step, the preview's brand) ───────────────
export APPLE_SIGNING_IDENTITY="$SIGNING_IDENTITY"
# shellcheck source=scripts/lib/build-binaries.sh
source scripts/lib/build-binaries.sh
# shellcheck source=scripts/require-mail-oauth-build-env.sh
source scripts/require-mail-oauth-build-env.sh
k2_mac_build_env
k2_build_mac_binaries || die "the build failed"

APP_NAME="$BRAND_PRODUCT.app"
APP="target/release/bundle/macos/$APP_NAME"
if [ ! -d "$APP" ]; then
    found="$(ls -d target/release/bundle/macos/*.app 2>/dev/null | head -1)"
    die "no $APP after the build (found ${found:-nothing}): the build path still names K2.app (C8, lane L8)"
fi
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Contents/Info.plist")" = "$BRAND_BUNDLE_ID" ] \
    || die "$APP is not $BRAND_BUNDLE_ID"
if /usr/libexec/PlistBuddy -c 'Print :CFBundleURLTypes' "$APP/Contents/Info.plist" 2>/dev/null | grep -q '\bk2\b'; then
    die "$APP registers k2:// (the preview's scheme is $BRAND_URL_SCHEME)"
fi

# ── Sign (helpers first, then the app; no --deep) ──────────────────────
k2_screen_helper_sign "$APP" "$SIGNING_IDENTITY"
k2_daemon_helper_sign "$APP" "$SIGNING_IDENTITY"
k2_k5_cli_sign "$APP" "$SIGNING_IDENTITY"
codesign --force --options runtime --timestamp \
    --entitlements src-tauri/entitlements.plist \
    --sign "$SIGNING_IDENTITY" "$APP"
codesign --verify --strict --verbose=2 "$APP"
info="$(codesign -dv "$APP" 2>&1)"
grep -q "^Identifier=$BRAND_BUNDLE_ID\$" <<<"$info" || die "the app is not signed as $BRAND_BUNDLE_ID"
grep -q "^TeamIdentifier=$TEAM_ID\$" <<<"$info" || die "the app is not signed by team $TEAM_ID"
k2_daemon_helper_verify_signed "$APP"
k2_screen_helper_verify_signed "$APP"

# ── Notarize, staple, hand over ────────────────────────────────────────
# shellcheck source=scripts/lib/notary.sh
source scripts/lib/notary.sh
notary_auth_args() { printf '%s\n' --keychain-profile K2SO-notarize; }
mkdir -p "$OUT"
ZIP="$OUT/K5-Preview-${SHA:0:12}.zip"
ditto -c -k --keepParent "$APP" "$ZIP"
id="$(k2_notary_submit_nowait "$ZIP")"
k2_notary_wait_accepted "$id" "K5 Preview"
xcrun stapler staple "$APP"
spctl --assess --type execute --verbose=2 "$APP"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
shasum -a 256 "$ZIP" | tee "$ZIP.sha256"
echo "k5-preview-build: $ZIP (bundle $BRAND_BUNDLE_ID, commit $SHA). Hand it over privately; install by hand on the test Mac."
