#!/usr/bin/env bash
# scripts/lib/release-names.sh: the names a release gives the Mac app and
# its files, read from the brand file.
#
# Asserts:
#  - brand k2 (the default, and K2_BRAND_DIR=brand/k2) gives exactly the
#    names release.sh spelled out before: K2.app, K2.app.tar.gz,
#    K2_<v>_aarch64.dmg, K2_<v>_x64-setup.exe, K2_<v>.zip, latest.json,
#    dev.k2.app and its helpers, dev.k2.app.k5-cli;
#  - a K5 brand with its own id gives K5's (dev.k5.app.cli for the CLI);
#  - brand xy's product with a space gives GitHub's file name (a dot);
#  - a product, bundle id or feed that can't name a release file, and a
#    brand folder that isn't there, are refused, naming the field;
#  - k2rn_release_check: k2 always passes; another brand with K2's id never
#    does; a real (not dry) run needs K2_RELEASE_ALLOW_BRAND=<id> and
#    K2_SKIP_WINDOWS_NSIS=1;
#  - k2rn_check_app refuses an app whose folder or bundle id isn't the brand's.
# Needs bun (the brand reader) and macOS's PlistBuddy (k2rn_check_app).
# Run with: bash tests/packaging/release-names.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
work="$(mktemp -d -t k2-release-names)"
trap 'rm -rf "$work"' EXIT

# names <out> [env...]: k2rn_load for version 1.2.3, then every name.
names() {
    local out="$1"
    shift
    env "$@" bash -c 'source "$1/scripts/lib/release-names.sh" && k2rn_load "$1" 1.2.3 && k2rn_print' sh "$ROOT" > "$out" 2> "$out.err"
}
expect_names() { # <label> <want> [env...]
    local label="$1" want="$2"
    shift 2
    if names "$work/got" "$@" && [ "$(cat "$work/got")" = "$want" ]; then
        pass "$label"
    else
        fail "$label" "$(diff <(printf '%s\n' "$want") "$work/got"; cat "$work/got.err")"
    fi
}
refused() { # <label> <text> [env...]
    local label="$1" text="$2"
    shift 2
    if ! names "$work/got" "$@" && grep -qF -- "$text" "$work/got.err" && [ ! -s "$work/got" ]; then
        pass "$label"
    else
        fail "$label" "stdout: $(cat "$work/got"); stderr: $(cat "$work/got.err")"
    fi
}

K2_WANT='K2RN_BRAND_ID=k2
K2RN_BRAND_DIR=brand/k2
K2RN_PRODUCT=K2
K2RN_STEM=K2
K2RN_BUNDLE_ID=dev.k2.app
K2RN_APP=K2.app
K2RN_APP_TARBALL=K2.app.tar.gz
K2RN_DMG=K2_1.2.3_aarch64.dmg
K2RN_SETUP_EXE=K2_1.2.3_x64-setup.exe
K2RN_NOTARY_ZIP=K2_1.2.3.zip
K2RN_APP_MANIFEST=latest.json
K2RN_DAEMON_APP=K2 Daemon.app
K2RN_SCREEN_APP=K2 Screen.app
K2RN_ID_DAEMON=dev.k2.app.daemon
K2RN_ID_SCREEN=dev.k2.app.screen
K2RN_ID_PTYD=dev.k2.app.ptyd
K2RN_ID_EXPORT=dev.k2.app.export
K2RN_ID_DECKRENDER=dev.k2.app.deckrender
K2RN_ID_SCENERENDER=dev.k2.app.scenerender
K2RN_ID_CLI=dev.k2.app.k5-cli'
echo "Brand k2 (the default):"
expect_names "no K2_BRAND_DIR: today's names, every one" "$K2_WANT"
expect_names "K2_BRAND_DIR=brand/k2: the same" "$K2_WANT" K2_BRAND_DIR=brand/k2
# Each name as release.sh spelled it before this file (the bite: a name made
# any other way differs here).
for n in 'K2RN_APP=K2.app' 'K2RN_APP_TARBALL=K2.app.tar.gz' 'K2RN_DMG=K2_1.2.3_aarch64.dmg' 'K2RN_ID_CLI=dev.k2.app.k5-cli'; do
    if grep -qx "$n" "$work/got"; then pass "brand k2: $n"; else fail "brand k2: $n" "$(cat "$work/got")"; fi
done

echo "A K5 brand with its own id, and brand xy:"
mkdir -p "$work/k5"
sed 's/^bundle_id = "dev.k2.app"$/bundle_id = "dev.k5.app"/' "$ROOT/brand/k5/brand.toml" > "$work/k5/brand.toml"
names "$work/k5.names" K2_BRAND_DIR="$work/k5" || fail "the K5 test brand loads" "$(cat "$work/k5.names.err")"
for n in 'K2RN_BRAND_ID=k5' 'K2RN_APP=K5.app' 'K2RN_APP_TARBALL=K5.app.tar.gz' 'K2RN_DMG=K5_1.2.3_aarch64.dmg' \
    'K2RN_SETUP_EXE=K5_1.2.3_x64-setup.exe' 'K2RN_NOTARY_ZIP=K5_1.2.3.zip' 'K2RN_BUNDLE_ID=dev.k5.app' \
    'K2RN_DAEMON_APP=K5 Daemon.app' 'K2RN_SCREEN_APP=K5 Screen.app' 'K2RN_ID_DAEMON=dev.k5.app.daemon' \
    'K2RN_ID_SCREEN=dev.k5.app.screen' 'K2RN_ID_PTYD=dev.k5.app.ptyd' 'K2RN_ID_CLI=dev.k5.app.cli'; do
    if grep -qx "$n" "$work/k5.names"; then pass "brand k5: $n"; else fail "brand k5: $n" "$(cat "$work/k5.names")"; fi
done
names "$work/xy.names" K2_BRAND_DIR=brand/xy || fail "brand xy loads" "$(cat "$work/xy.names.err")"
for n in 'K2RN_APP=Globex Desk.app' 'K2RN_STEM=Globex.Desk' 'K2RN_APP_TARBALL=Globex.Desk.app.tar.gz' \
    'K2RN_DMG=Globex.Desk_1.2.3_aarch64.dmg' 'K2RN_ID_CLI=example.globex.desk.cli'; do
    if grep -qx "$n" "$work/xy.names"; then pass "brand xy: $n"; else fail "brand xy: $n" "$(cat "$work/xy.names")"; fi
done

echo "What is refused:"
bad() { # <name> <sed expr>: brand/k5 with dev.k5.app, changed by the expr
    mkdir -p "$work/$1"
    sed -e 's/^bundle_id = "dev.k2.app"$/bundle_id = "dev.k5.app"/' -e "$2" "$ROOT/brand/k5/brand.toml" > "$work/$1/brand.toml"
}
bad slash 's|^product = "K5"$|product = "K5/x"|'
refused "a product name with a / can't name a release file" "can't name a release file" K2_BRAND_DIR="$work/slash"
bad caps 's|^bundle_id = "dev.k5.app"$|bundle_id = "Dev.K5.App"|'
refused "a bundle id not in lower case (the brand reader refuses it)" "must be a reverse-DNS id" K2_BRAND_DIR="$work/caps"
bad feed 's|^update_feed = .*$|update_feed = "https://dl.k5.dev/releases/latest"|'
refused "an update feed that is not a .json file" "does not end in a .json file name" K2_BRAND_DIR="$work/feed"
refused "a brand folder that isn't there" "can't be read" K2_BRAND_DIR="$work/none"
bad keyed 's|^id = "k5"$|id = "k9"|'
refused "a brand other than k2/k5 that carries our update keys (the brand reader's own check)" "can't be read" K2_BRAND_DIR="$work/keyed"

echo "k2rn_release_check:"
check_rc() { # <label> <want rc> <text or ''> [env...]
    local label="$1" want="$2" text="$3" rc=0
    shift 3
    env "$@" bash -c 'source "$1/scripts/lib/release-names.sh" && k2rn_load "$1" 1.2.3 && k2rn_release_check' sh "$ROOT" > "$work/rc.out" 2>&1 || rc=$?
    if [ "$rc" = "$want" ] && { [ -z "$text" ] || grep -qF -- "$text" "$work/rc.out"; }; then pass "$label"; else fail "$label" "rc=$rc: $(cat "$work/rc.out")"; fi
}
check_rc "brand k2: always fine (no switch, Windows on)" 0 ""
check_rc "brand/k5 as committed (dev.k2.app): refused, even rehearsed" 1 "has K2's bundle id dev.k2.app" K2_BRAND_DIR=brand/k5 K2_RELEASE_DRY=1 K2_SKIP_WINDOWS_NSIS=1
check_rc "K5: a rehearsal with Windows left out is fine" 0 "" K2_BRAND_DIR="$work/k5" K2_RELEASE_DRY=1 K2_SKIP_WINDOWS_NSIS=1
check_rc "K5: a real run without the switch is refused" 1 "is dark until the K5 debut lanes land" K2_BRAND_DIR="$work/k5" K2_SKIP_WINDOWS_NSIS=1
check_rc "K5: the switch must name the brand" 1 "K2_RELEASE_ALLOW_BRAND=k5" K2_BRAND_DIR="$work/k5" K2_SKIP_WINDOWS_NSIS=1 K2_RELEASE_ALLOW_BRAND=k2
check_rc "K5: Windows on is refused" 1 "the Windows build still names" K2_BRAND_DIR="$work/k5" K2_RELEASE_ALLOW_BRAND=k5
check_rc "K5: the switch and Windows off" 0 "" K2_BRAND_DIR="$work/k5" K2_RELEASE_ALLOW_BRAND=k5 K2_SKIP_WINDOWS_NSIS=1

echo "k2rn_check_app:"
mkapp() { # <dir> <id>
    mkdir -p "$1/Contents"
    printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>%s</string></dict></plist>\n' "$2" > "$1/Contents/Info.plist"
}
mkapp "$work/a/K2.app" dev.k2.app
mkapp "$work/b/K5.app" dev.k2.app
mkapp "$work/c/K2.app" dev.k5.app
mkdir -p "$work/d/K2.app"
app_rc() { # <label> <want rc> <text> <app> [env...]
    local label="$1" want="$2" text="$3" app="$4" rc=0
    shift 4
    env "$@" bash -c 'source "$1/scripts/lib/release-names.sh" && k2rn_load "$1" 1.2.3 && k2rn_check_app "$2"' sh "$ROOT" "$app" > "$work/app.out" 2>&1 || rc=$?
    if [ "$rc" = "$want" ] && grep -qF -- "$text" "$work/app.out"; then pass "$label"; else fail "$label" "rc=$rc: $(cat "$work/app.out")"; fi
}
app_rc "K2.app as dev.k2.app passes" 0 "K2.app is dev.k2.app (brand k2); notarizing it as K2_1.2.3.zip." "$work/a/K2.app"
app_rc "K2.app as dev.k5.app is refused under k2" 1 "is dev.k5.app, but brand k2 (brand/k2) is dev.k2.app" "$work/c/K2.app"
app_rc "K5.app carrying dev.k2.app is refused under K5" 1 "is dev.k2.app, but brand k5" "$work/b/K5.app" K2_BRAND_DIR="$work/k5"
app_rc "a K2.app folder offered under K5 is refused" 1 "is not K5.app" "$work/a/K2.app" K2_BRAND_DIR="$work/k5"
app_rc "an app without an Info.plist is refused" 1 "has no readable Contents/Info.plist" "$work/d/K2.app"

echo ""
echo "release-names: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
