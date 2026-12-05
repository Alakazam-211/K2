#!/bin/bash
# windows-patch-latest-json.sh — minisign the Windows NSIS setup and merge
# `platforms.windows-x86_64` into the GitHub release's latest.json.
#
# Why: release.sh Step 8 publishes latest.json with darwin-aarch64 only
# (Mac build finishes first). Windows "Check for Updates" uses
# @tauri-apps/plugin-updater which requires platforms["windows-x86_64"].
# Without it: "None of the fallback platforms `["windows-x86_64"]` were
# found in the response 'platforms' object" (0.40.95).
#
# Usage (after setup.exe is on the release or local):
#   scripts/windows-patch-latest-json.sh <version> [path-to-setup.exe]
#   ... <version> <setup.exe> --sign-only     make the update signatures, stop
#   ... <version> <setup.exe> --from-signed   patch latest.json with those signatures
# release.sh signs first, so that a signer's refusal leaves nothing on the release.
#
# Signs through scripts/lib/sign-updater.sh (key file + keychain password,
# read only for the signature; never exported, never on argv). Optional env:
# K2_RELEASE_REPO.
set -euo pipefail

VERSION="${1:-}"
SETUP="${2:-}"
STAGE_MODE="${3:-}"
case "$STAGE_MODE" in
    ""|--sign-only|--from-signed) ;;
    *) echo "Usage: $0 <version> [setup.exe] [--sign-only|--from-signed]" >&2; exit 2 ;;
esac
TAG="v${VERSION}"
PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=lib/release-repo.sh
source "$PROJECT_DIR/scripts/lib/release-repo.sh"
RELEASE_REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"

if [ -z "$VERSION" ]; then
    echo "Usage: $0 <version> [setup.exe path]" >&2
    exit 1
fi

# The setup's name from the brand (K2_<v>_x64-setup.exe for k2, K5_... for k5):
# release.sh exports K2RN_SETUP_EXE; run by hand, the brand file says it.
if [ -z "${K2RN_SETUP_EXE:-}" ]; then
    # shellcheck source=lib/release-names.sh
    source "$PROJECT_DIR/scripts/lib/release-names.sh"
    k2rn_load "$PROJECT_DIR" "$VERSION" || exit 1
fi
if [ -z "$SETUP" ]; then
    SETUP="$PROJECT_DIR/dist-windows/$K2RN_SETUP_EXE"
fi
if [ ! -f "$SETUP" ]; then
    echo "ERROR: setup not found: $SETUP" >&2
    exit 1
fi

# shellcheck source=lib/sign-updater.sh
source "$PROJECT_DIR/scripts/lib/sign-updater.sh"
k2u_env_guard

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/k2-win-latest.XXXXXX")"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

cp "$SETUP" "$STAGE/setup.exe"
WIN_ASSET="$K2RN_SETUP_EXE"
SIGNED_DIR="$PROJECT_DIR/dist-windows/.signed-$VERSION"
if [ "$STAGE_MODE" = --from-signed ]; then
    # The signatures --sign-only made, for exactly these bytes.
    [ "$(cat "$SIGNED_DIR/setup.sha256" 2>/dev/null)" = "$(shasum -a 256 "$SETUP" | awk '{print $1}')" ] \
        || { echo "ERROR: $SIGNED_DIR has no signatures for these setup bytes; run --sign-only first" >&2; exit 1; }
    cp "$SIGNED_DIR/setup.exe.sig" "$SIGNED_DIR/setup.exe.sig2" "$STAGE/"
else
echo "Signing $(basename "$SETUP") for updater..."
# Base64-wrapped minisig (b64), as the tauri signer wrote it and the Tauri
# updater reads it; trusted comment file:setup.exe as before.
k2u_sign u1 "$STAGE/setup.exe" setup.exe "$VERSION" "$STAGE/setup.exe.sig" b64
# U2 (SS4/SS5): `k2_signatures`, the only signature 0.46.6+ apps read. The
# asset name is the URL's file name (what the app checks).
k2u_sign u2 "$STAGE/setup.exe" "$WIN_ASSET" "$VERSION" "$STAGE/setup.exe.sig2" raw
fi
if [ "$STAGE_MODE" = --sign-only ]; then
    mkdir -p "$SIGNED_DIR"
    cp "$STAGE/setup.exe.sig" "$STAGE/setup.exe.sig2" "$SIGNED_DIR/"
    shasum -a 256 "$SETUP" | awk '{print $1}' > "$SIGNED_DIR/setup.sha256"
    echo "OK: update signatures made for $(basename "$SETUP"); nothing published yet."
    exit 0
fi
U2_KEY_ID="$(k2u_slot_key_id u2)"
SIG2_B64="$(k2u_b64 "$STAGE/setup.exe.sig2")"
if [ ! -f "$STAGE/setup.exe.sig" ]; then
    echo "ERROR: signer did not write setup.exe.sig" >&2
    ls -la "$STAGE" >&2
    exit 1
fi
SIG_CONTENT="$(tr -d '\n\r' < "$STAGE/setup.exe.sig")"
SETUP_URL="https://github.com/${RELEASE_REPO}/releases/download/${TAG}/${WIN_ASSET}"

# This release's own latest.json, never the `latest` alias: patching some
# other release's manifest and stamping this version on it would publish a
# mismatched manifest (security review). Missing → stop.
echo "Fetching ${TAG}'s latest.json..."
curl -fsSL "https://github.com/${RELEASE_REPO}/releases/download/${TAG}/latest.json" \
    -o "$STAGE/latest.json" \
    || { echo "ERROR: ${TAG} has no latest.json to patch (release.sh Step 9 publishes it); not falling back to another release" >&2; exit 1; }

python3 -I - "$STAGE/latest.json" "$SIG_CONTENT" "$SETUP_URL" "$VERSION" "$U2_KEY_ID" "$SIG2_B64" <<'PY'
import json, sys
path, sig, url, ver, u2_id, sig2 = sys.argv[1:7]
with open(path) as f:
    data = json.load(f)
if data.get("version") != ver:
    sys.exit("ERROR: the fetched latest.json is for %r, not %s; refusing to patch it" % (data.get("version"), ver))
plats = data.setdefault("platforms", {})
plats["windows-x86_64"] = {"signature": sig, "url": url, "k2_signatures": {u2_id: sig2}}
with open(path, "w") as f:
    json.dump(data, f, indent=2)
    f.write("\n")
print("platforms:", ", ".join(sorted(plats.keys())))
PY

echo "Uploading patched latest.json..."
gh release upload "$TAG" "$STAGE/latest.json" \
    --repo "$RELEASE_REPO" --clobber

# Also keep a local copy next to the setup for auditing
mkdir -p "$PROJECT_DIR/dist-windows"
cp "$STAGE/latest.json" "$PROJECT_DIR/dist-windows/latest.json"
cp "$STAGE/setup.exe.sig" "$PROJECT_DIR/dist-windows/${WIN_ASSET}.sig"

echo "OK: latest.json now includes windows-x86_64 → $SETUP_URL"
