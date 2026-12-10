#!/usr/bin/env bash
# linux-switch-parts-check.sh — a built Linux package's shell CLI where the
# switch from K2 looks, and in brand k5 the switch's own lookup run in the
# unpacked package (0.47.1; K5 0.47.0's switch looked for an app bundle's
# _up_/cli/k5 and so found nothing on any Linux desktop).
#
#   bash scripts/lib/linux-switch-parts-check.sh <kind> <unpacked root>
#
# kind arch (packaging/arch): <root>/usr/bin/k2 is this release's script
#   and <root>/usr/bin/k2-daemon a file; brand k5 (unless K2_SWITCH_PARTS_STATIC=1):
#   <root>/usr/lib/k2/k2-gui --check-switch-parts must name exactly those
#   two, exit 0 (k2_client::bundled_script::linux_install_for_exe).
# kind deb | rpm (the app's, `tauri build`): <root>/usr/lib/<product>/
#   + BUNDLE_SCRIPT_PLACE is this release's script. The app's deb carries no
#   daemon (that is the daemon deb's /usr/bin/k2-daemon), so its lookup isn't
#   run here: the Rust tests hold the layout.
# A brand with cli.no_bash: nothing to check (says so).
#
# Reads only. The brand is K2_BRAND_DIR's. One PASS line or FATAL lines and
# exit 1. Its self-test: tests/packaging/bundled-script-place.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ $# -eq 2 ] || { echo "usage: linux-switch-parts-check.sh <arch|deb|rpm> <unpacked root>" >&2; exit 2; }
KIND="$1"
R="$(cd "$2" && pwd -P)"
fail() { echo "  FATAL: the $KIND package: $*" >&2; exit 1; }

PLACE="$(sed -n 's/^pub const BUNDLE_SCRIPT_PLACE: &str = "\(.*\)";$/\1/p' "$ROOT/crates/k2-client/src/bundled_script.rs")"
FILE="$(sed -n 's/^pub const SCRIPT_FILE: &str = "\(.*\)";$/\1/p' "$ROOT/crates/k2-client/src/bundled_script.rs")"
[ -n "$PLACE" ] && [ -n "$FILE" ] || fail "can't read BUNDLE_SCRIPT_PLACE / SCRIPT_FILE from crates/k2-client/src/bundled_script.rs"
# node, or bun where node isn't installed: the release's Linux app job
# (scripts/ci/build-linux-app.sh on K2 Compute, --needs bun@1.2) has only bun
# (0.47.4 L3: "node: command not found" failed the rpm check).
JS_RUN="$(command -v node || command -v bun)" || fail "needs node or bun to read the brand (scripts/brand-values.mjs)"
SHELL_VALUES="$("$JS_RUN" "$ROOT/scripts/brand-values.mjs" shell)" || fail "can't read the brand (scripts/brand-values.mjs shell)"
brand_value() { printf '%s\n' "$SHELL_VALUES" | sed -n "s/^$1='\\(.*\\)'\$/\\1/p"; }
BRAND_ID="$(brand_value BRAND_ID)"
PRODUCT="$(brand_value BRAND_PRODUCT)"
NO_BASH="$(brand_value BRAND_NO_BASH)"
[ -n "$BRAND_ID" ] && [ -n "$PRODUCT" ] && [ -n "$NO_BASH" ] || fail "the brand's values have no BRAND_ID, BRAND_PRODUCT or BRAND_NO_BASH"
if [ "$NO_BASH" = 1 ]; then
    echo "  PASS: brand $BRAND_ID's $KIND package: no shell CLI (cli.no_bash), nothing to find"
    exit 0
fi
VERSION="$(grep -m1 '"version"' "$ROOT/src-tauri/tauri.conf.json" | sed 's/.*: *"\([^"]*\)".*/\1/')"
is_script() { # <file>: this release's shell CLI
    [ -f "$1" ] && [ -x "$1" ] && head -n 1 "$1" | grep -q '^#!' && head -n 41 "$1" | grep -qx "K2_CLI_VERSION=\"$VERSION\""
}

case "$KIND" in
    arch)
        SCRIPT="$R/usr/bin/$FILE"
        DAEMON="$R/usr/bin/k2-daemon"
        GUI="$R/usr/lib/k2/k2-gui"
        is_script "$SCRIPT" || fail "no shell CLI ($VERSION) at /usr/bin/$FILE"
        [ -f "$DAEMON" ] || fail "no /usr/bin/k2-daemon"
        if [ "$BRAND_ID" != k5 ] || [ "${K2_SWITCH_PARTS_STATIC:-0}" = 1 ]; then
            echo "  PASS: brand $BRAND_ID's arch package has its shell CLI ($VERSION) at /usr/bin/$FILE"
            exit 0
        fi
        [ -x "$GUI" ] || fail "no /usr/lib/k2/k2-gui"
        set +e
        OUT="$(env -u APPIMAGE "$GUI" --check-switch-parts 2>&1)"
        RC=$?
        set -e
        [ "$RC" = 0 ] || fail "the app's own switch lookup failed (exit $RC): $OUT"
        GOT_CLI="$(printf '%s\n' "$OUT" | sed -n 's/^cli	//p')"
        GOT_DAEMON="$(printf '%s\n' "$OUT" | sed -n 's/^daemon	//p')"
        [ "$GOT_CLI" = "$SCRIPT" ] || fail "the switch's command is '$GOT_CLI', not $SCRIPT"
        [ "$GOT_DAEMON" = "$DAEMON" ] || fail "the switch's daemon is '$GOT_DAEMON', not $DAEMON"
        echo "  PASS: brand $BRAND_ID's arch package: its switch finds /usr/bin/$FILE ($VERSION) and /usr/bin/k2-daemon"
        ;;
    deb | rpm)
        SCRIPT="$R/usr/lib/$PRODUCT/$PLACE"
        is_script "$SCRIPT" || fail "no shell CLI ($VERSION) at /usr/lib/$PRODUCT/$PLACE, where the switch looks"
        echo "  PASS: brand $BRAND_ID's $KIND package has its shell CLI ($VERSION) at /usr/lib/$PRODUCT/$PLACE"
        ;;
    *) fail "unknown kind (arch, deb or rpm)" ;;
esac
