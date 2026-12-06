#!/usr/bin/env bash
# The Mac helper apps' icon (scripts/macos-daemon-helper-app.sh and
# scripts/macos-screen-helper-app.sh, k2_helper_icon_src): brand k2 (no
# K2_BRAND_DIR) carries src-tauri/icons/icon.icns as K2.icns, as always;
# brand k5 (K2_BRAND_DIR=brand/k5, release-names' K2RN_STEM=K5) carries
# brand/k5/icons/icon.icns as K5.icns ([look] icons); a brand whose icons
# folder is short of its .icns stops the assembly. macOS only (plutil).
# Assembles into a scratch app with stand-in programs; never signs.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ "$(uname -s)" = Darwin ] || { echo "FAIL: this test runs on macOS (plutil)" >&2; exit 1; }
work="$(mktemp -d "${TMPDIR:-/tmp}/k2-helper-icon.XXXXXX")" || { echo "FAIL: mktemp" >&2; exit 1; }
[ -n "$work" ] && [ -d "$work" ] || { echo "FAIL: no scratch folder" >&2; exit 1; }
trap 'rm -rf "$work"' EXIT
pass=0 fail=0
ok() { pass=$((pass + 1)); echo "  PASS: $1"; }
bad() { fail=$((fail + 1)); echo "  FAIL: $1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; }

for p in k2-daemon k2-ptyd k2-export k2-deckrender k2-scenerender k2-deskd; do
    printf '#!/bin/sh\necho %s\n' "$p" > "$work/$p"
    chmod 0755 "$work/$p"
done

# assemble <name> [VAR=value ...]: both helpers into $work/<name>/X.app,
# in a fresh shell with only the given variables set.
assemble() {
    local name="$1"; shift
    mkdir -p "$work/$name/X.app/Contents/MacOS"
    env -u K2_BRAND_DIR -u K2RN_STEM -u K2RN_DAEMON_APP -u K2RN_SCREEN_APP "$@" PROJECT_DIR="$ROOT" W="$work" A="$work/$name/X.app" \
        bash -c 'source "$PROJECT_DIR/scripts/macos-daemon-helper-app.sh" \
            && k2_daemon_helper_assemble "$A" "$W/k2-daemon" "$W/k2-ptyd" "$W/k2-export" "$W/k2-deckrender" "$W/k2-scenerender" \
            && k2_screen_helper_assemble "$A" "$W/k2-deskd"' > "$work/$name.log" 2>&1
}
# icon_of <app> <helper folder>: the CFBundleIconFile, and its file.
icon_of() { /usr/libexec/PlistBuddy -c "Print :CFBundleIconFile" "$1/Contents/Helpers/$2/Contents/Info.plist" 2>/dev/null; }

echo "Brand k2 (no K2_BRAND_DIR):"
if assemble k2; then ok "both helpers assemble"; else bad "k2 assemble" "$(cat "$work/k2.log")"; fi
for h in "K2 Daemon.app" "K2 Screen.app"; do
    f="$work/k2/X.app/Contents/Helpers/$h/Contents/Resources/K2.icns"
    if [ "$(icon_of "$work/k2/X.app" "$h")" = K2.icns ] && cmp -s "$f" "$ROOT/src-tauri/icons/icon.icns"; then
        ok "$h: K2.icns is src-tauri/icons/icon.icns"
    else
        bad "$h's icon" "$(icon_of "$work/k2/X.app" "$h"); $(ls "$work/k2/X.app/Contents/Helpers/$h/Contents/Resources" 2>&1)"
    fi
done

echo "Brand k5 (K2_BRAND_DIR=brand/k5, K2RN_STEM=K5):"
if assemble k5 K2_BRAND_DIR=brand/k5 K2RN_STEM=K5 "K2RN_DAEMON_APP=K5 Daemon.app" "K2RN_SCREEN_APP=K5 Screen.app"; then
    ok "both helpers assemble"
else
    bad "k5 assemble" "$(cat "$work/k5.log")"
fi
for h in "K5 Daemon.app" "K5 Screen.app"; do
    f="$work/k5/X.app/Contents/Helpers/$h/Contents/Resources/K5.icns"
    if [ "$(icon_of "$work/k5/X.app" "$h")" = K5.icns ] && cmp -s "$f" "$ROOT/brand/k5/icons/icon.icns"; then
        ok "$h: K5.icns is brand/k5/icons/icon.icns"
    else
        bad "$h's icon" "$(icon_of "$work/k5/X.app" "$h"); $(ls "$work/k5/X.app/Contents/Helpers/$h/Contents/Resources" 2>&1)"
    fi
    if cmp -s "$f" "$ROOT/src-tauri/icons/icon.icns"; then bad "$h carries K2's icon"; else ok "$h: not K2's icon"; fi
done

echo "A brand whose icons folder has no icon.icns:"
mkdir -p "$work/short/icons"
sed 's/^id = "xy"$/id = "xz"/' "$ROOT/brand/xy/brand.toml" | sed 's#^icons = "assets/icons"$#icons = "icons"#' > "$work/short/brand.toml"
cp "$ROOT"/brand/xy/assets/icons/* "$work/short/icons/"
rm "$work/short/icons/icon.icns"
if assemble short "K2_BRAND_DIR=$work/short"; then
    bad "a brand with no icon.icns assembled" "$(cat "$work/short.log")"
elif grep -q 'look.icons icons/icon.icns is not a file' "$work/short.log"; then
    ok "refused, naming the missing icon.icns"
else
    bad "refused for another reason" "$(cat "$work/short.log")"
fi

echo ""
echo "helper-app-icon: $pass passed, $fail failed"
[ "$fail" = 0 ]
