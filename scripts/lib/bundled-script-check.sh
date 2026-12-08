#!/usr/bin/env bash
# bundled-script-check.sh — the release's check of a built Mac app's shell
# CLI (0.47.1). K5 0.47.0 shipped its script at Resources/_up_/cli/k2 while
# its switch from K2 looked for _up_/cli/k5, so the switch stopped at "this
# app's command isn't beside it". This fails a build whose app doesn't have
# the script where the code looks, and runs the code's own lookup in the
# built app.
#
#   bash scripts/lib/bundled-script-check.sh <app> [--static] [runner...]
#
# 1. Where the code looks: k2_client::bundled_script::BUNDLE_SCRIPT_PLACE,
#    read from crates/k2-client/src/bundled_script.rs (one line).
# 2. A brand with cli.no_bash: nothing there. Any other: a regular,
#    executable file there, `#!` on its first line and this release's
#    K2_CLI_VERSION (tauri.conf.json's version) near the top: what
#    k2_client::cli_install::is_k2_cli_script accepts.
# 3. Brand k5 (the switch from K2): the handover helper's program, an
#    executable file at Contents/Helpers/K5 Handover.app/Contents/MacOS/
#    k5-handover, where the takeover derives it from the bundle (0.47.2).
# 4. Brand k5, unless --static: the app's program run with
#    --check-switch-parts (before anything starts, as --version) must name
#    the bundle itself as the app (0.47.1 named its program, so the helper's
#    path never existed), the daemon (a file), that same script and that
#    same helper, exit 0. The runner runs it (the Intel app on an Apple
#    silicon Mac: /usr/bin/arch -x86_64).
#
# Reads only; prints one PASS line or FATAL lines and exits 1. The brand is
# K2_BRAND_DIR's, as every build step reads it (scripts/brand-values.mjs).
# Its self-test: tests/packaging/bundled-script-place.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ $# -ge 1 ] || { echo "usage: bundled-script-check.sh <app> [--static] [runner...]" >&2; exit 2; }
APP="$1"
shift
STATIC=0
if [ "${1:-}" = --static ]; then
    STATIC=1
    shift
fi
fail() { echo "  FATAL: $*" >&2; exit 1; }

[ -d "$APP/Contents" ] || fail "$APP is not an app bundle"
PLACE="$(sed -n 's/^pub const BUNDLE_SCRIPT_PLACE: &str = "\(.*\)";$/\1/p' "$ROOT/crates/k2-client/src/bundled_script.rs")"
[ -n "$PLACE" ] || fail "can't read BUNDLE_SCRIPT_PLACE from crates/k2-client/src/bundled_script.rs"
SHELL_VALUES="$(node "$ROOT/scripts/brand-values.mjs" shell)" || fail "can't read the brand (scripts/brand-values.mjs shell)"
brand_value() { printf '%s\n' "$SHELL_VALUES" | sed -n "s/^$1='\\(.*\\)'\$/\\1/p"; }
BRAND_ID="$(brand_value BRAND_ID)"
NO_BASH="$(brand_value BRAND_NO_BASH)"
[ -n "$BRAND_ID" ] && [ -n "$NO_BASH" ] || fail "the brand's values have no BRAND_ID or BRAND_NO_BASH"
SCRIPT="$APP/Contents/Resources/$PLACE"

if [ "$NO_BASH" = 1 ]; then
    [ ! -e "$SCRIPT" ] && [ ! -L "$SCRIPT" ] || fail "brand $BRAND_ID has no shell CLI, but $SCRIPT is there"
    echo "  PASS: brand $BRAND_ID's app carries no shell CLI (cli.no_bash)"
    exit 0
fi

VERSION="$(grep -m1 '"version"' "$ROOT/src-tauri/tauri.conf.json" | sed 's/.*: *"\([^"]*\)".*/\1/')"
[ -n "$VERSION" ] || fail "can't read the version from src-tauri/tauri.conf.json"
[ -f "$SCRIPT" ] && [ ! -L "$SCRIPT" ] || fail "brand $BRAND_ID's app has no shell CLI at Contents/Resources/$PLACE, where the switch and the command links look"
[ -x "$SCRIPT" ] || fail "$SCRIPT is not executable"
head -n 1 "$SCRIPT" | grep -q '^#!' || fail "$SCRIPT is not a script (no #! line)"
head -n 41 "$SCRIPT" | grep -qx "K2_CLI_VERSION=\"$VERSION\"" || fail "$SCRIPT is not this release's (no K2_CLI_VERSION=\"$VERSION\" near the top)"

if [ "$BRAND_ID" != k5 ]; then
    echo "  PASS: brand $BRAND_ID's app has its shell CLI ($VERSION) at Contents/Resources/$PLACE"
    exit 0
fi

# Brand k5: the handover helper's program where the takeover derives it
# from the bundle (0.47.2; k2_client::takeover::entry::handover_helper_in:
# Contents/Helpers/<RECEIVER_BUNDLE>/Contents/MacOS/<HANDOVER_EXE>). 0.47.1
# derived it from the program instead, so it never started.
RECEIVER_BUNDLE="$(sed -n 's/^pub const RECEIVER_BUNDLE: &str = "\(.*\)";$/\1/p' "$ROOT/crates/k2-client/src/k5_bridge/peer.rs")"
HANDOVER_EXE="$(sed -n 's/^pub const HANDOVER_EXE: &str = "\(.*\)";$/\1/p' "$ROOT/crates/k2-client/src/takeover/entry.rs")"
[ -n "$RECEIVER_BUNDLE" ] && [ -n "$HANDOVER_EXE" ] || fail "can't read RECEIVER_BUNDLE (k5_bridge/peer.rs) or HANDOVER_EXE (takeover/entry.rs)"
HELPER_PLACE="Contents/Helpers/$RECEIVER_BUNDLE/Contents/MacOS/$HANDOVER_EXE"
[ -f "$APP/$HELPER_PLACE" ] && [ ! -L "$APP/$HELPER_PLACE" ] || fail "brand $BRAND_ID's app has no handover helper at $HELPER_PLACE, where the switch starts it"
[ -x "$APP/$HELPER_PLACE" ] || fail "$APP/$HELPER_PLACE is not executable"

if [ "$STATIC" = 1 ]; then
    echo "  PASS: brand $BRAND_ID's app has its shell CLI ($VERSION) at Contents/Resources/$PLACE and its handover helper at $HELPER_PLACE"
    exit 0
fi

# The switch's own lookup, in the built app.
APP_ABS="$(cd "$APP" && pwd -P)"
set +e
OUT="$("$@" "$APP_ABS/Contents/MacOS/k2" --check-switch-parts 2>&1)"
RC=$?
set -e
[ "$RC" = 0 ] || fail "the app's own switch lookup failed (exit $RC): $OUT"
part() { printf '%s\n' "$OUT" | sed -n "s/^$1	//p"; }
GOT_APP="$(part app)"
GOT_CLI="$(part cli)"
GOT_DAEMON="$(part daemon)"
GOT_HELPER="$(part helper)"
[ "$GOT_APP" = "$APP_ABS" ] || fail "the switch's app is '$GOT_APP', not the bundle $APP_ABS (the takeover derives the helper from it)"
[ "$GOT_CLI" = "$APP_ABS/Contents/Resources/$PLACE" ] || fail "the switch's command is '$GOT_CLI', not $APP_ABS/Contents/Resources/$PLACE"
[ -n "$GOT_DAEMON" ] && [ -f "$GOT_DAEMON" ] || fail "the switch's daemon '$GOT_DAEMON' is not a file"
case "$GOT_DAEMON" in "$APP_ABS"/*) ;; *) fail "the switch's daemon $GOT_DAEMON is not inside the app" ;; esac
[ "$GOT_HELPER" = "$APP_ABS/$HELPER_PLACE" ] || fail "the switch's handover helper is '$GOT_HELPER', not $APP_ABS/$HELPER_PLACE"
[ -f "$GOT_HELPER" ] && [ -x "$GOT_HELPER" ] || fail "the switch's handover helper $GOT_HELPER is not an executable file"
echo "  PASS: brand $BRAND_ID's app has its shell CLI ($VERSION) at Contents/Resources/$PLACE, and its switch finds it, its daemon and its handover helper, with the bundle as the app"
