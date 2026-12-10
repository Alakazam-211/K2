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
#  - for every folder under brand/, brand-values' shell prints only
#    BRAND_<capitals and _> names (k2rn_load refuses others), and k2rn_load
#    takes it, K2RN_UPDATES 0 exactly when its update_feed is "";
#  - a preview brand (update_feed "", as brand/k5-preview) loads with no
#    update bundle and no manifest, says so on stderr, and release.sh's
#    check refuses it; a helper id brand-values makes differently is refused;
#  - a product, bundle id or feed that can't name a release file, and a
#    brand folder that isn't there, are refused, naming the field;
#  - k2rn_release_check: k2 always passes; another brand with K2's id never
#    does; a real (not dry) run needs K2_RELEASE_ALLOW_BRAND=<id> (Windows
#    builds under the brand since E1);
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
K2RN_CLI=k2
K2RN_APP_TARBALL=K2.app.tar.gz
K2RN_DMG=K2_1.2.3_aarch64.dmg
K2RN_SETUP_EXE=K2_1.2.3_x64-setup.exe
K2RN_NOTARY_ZIP=K2_1.2.3.zip
K2RN_APP_MANIFEST=latest.json
K2RN_UPDATES=1
K2RN_DAEMON_APP=K2 Daemon.app
K2RN_SCREEN_APP=K2 Screen.app
K2RN_ID_DAEMON=dev.k2.app.daemon
K2RN_ID_SCREEN=dev.k2.app.screen
K2RN_ID_PTYD=dev.k2.app.ptyd
K2RN_ID_EXPORT=dev.k2.app.export
K2RN_ID_DECKRENDER=dev.k2.app.deckrender
K2RN_ID_SCENERENDER=dev.k2.app.scenerender
K2RN_ID_CLI=dev.k2.app.k5-cli
K2RN_MAC_X64=0
K2RN_APP_TARBALL_X64=
K2RN_DMG_X64=
K2RN_NOTARY_ZIP_X64=
K2RN_INTEL_DEFERRED=0
K2RN_LINUX_DEFERRED=0'
echo "Brand k2 (the default):"
expect_names "no K2_BRAND_DIR: today's names, every one" "$K2_WANT"
expect_names "K2_BRAND_DIR=brand/k2: the same" "$K2_WANT" K2_BRAND_DIR=brand/k2
# Each name as release.sh spelled it before this file (the bite: a name made
# any other way differs here).
for n in 'K2RN_APP=K2.app' 'K2RN_APP_TARBALL=K2.app.tar.gz' 'K2RN_DMG=K2_1.2.3_aarch64.dmg' 'K2RN_ID_CLI=dev.k2.app.k5-cli'; do
    if grep -qx "$n" "$work/got"; then pass "brand k2: $n"; else fail "brand k2: $n" "$(cat "$work/got")"; fi
done

echo "Brand k5 (its own id, dev.k5.app, as committed), and brand xy:"
# brand/k5 itself: a copy in another folder is not ours (crates/k2-brand
# ours.rs), and the brand reader holds it to a partner's rules.
names "$work/k5.names" K2_BRAND_DIR=brand/k5 || fail "brand k5 loads" "$(cat "$work/k5.names.err")"
for n in 'K2RN_BRAND_ID=k5' 'K2RN_APP=K5.app' 'K2RN_APP_TARBALL=K5.app.tar.gz' 'K2RN_DMG=K5_1.2.3_aarch64.dmg' \
    'K2RN_SETUP_EXE=K5_1.2.3_x64-setup.exe' 'K2RN_NOTARY_ZIP=K5_1.2.3.zip' 'K2RN_BUNDLE_ID=dev.k5.app' \
    'K2RN_DAEMON_APP=K5 Daemon.app' 'K2RN_SCREEN_APP=K5 Screen.app' 'K2RN_ID_DAEMON=dev.k5.app.daemon' \
    'K2RN_ID_SCREEN=dev.k5.app.screen' 'K2RN_ID_PTYD=dev.k5.app.ptyd' 'K2RN_ID_CLI=dev.k5.app.cli' \
    'K2RN_MAC_X64=1' 'K2RN_APP_TARBALL_X64=K5_x64.app.tar.gz' 'K2RN_DMG_X64=K5_1.2.3_x64.dmg' 'K2RN_NOTARY_ZIP_X64=K5_1.2.3_x64.zip'; do
    if grep -qx "$n" "$work/k5.names"; then pass "brand k5: $n"; else fail "brand k5: $n" "$(cat "$work/k5.names")"; fi
done
names "$work/xy.names" K2_BRAND_DIR=brand/xy || fail "brand xy loads" "$(cat "$work/xy.names.err")"
for n in 'K2RN_APP=Globex Desk.app' 'K2RN_STEM=Globex.Desk' 'K2RN_APP_TARBALL=Globex.Desk.app.tar.gz' \
    'K2RN_DMG=Globex.Desk_1.2.3_aarch64.dmg' 'K2RN_ID_CLI=example.globex.desk.cli'; do
    if grep -qx "$n" "$work/xy.names"; then pass "brand xy: $n"; else fail "brand xy: $n" "$(cat "$work/xy.names")"; fi
done

echo "The Intel Mac's app (0.47.0):"
# Its names never equal the Apple silicon app's (one release holds both).
for n in K2RN_APP_TARBALL K2RN_DMG K2RN_NOTARY_ZIP; do
    a="$(sed -n "s/^$n=//p" "$work/k5.names")"; x="$(sed -n "s/^${n}_X64=//p" "$work/k5.names")"
    if [ -n "$a" ] && [ -n "$x" ] && [ "$a" != "$x" ]; then pass "brand k5: $n and ${n}_X64 differ ($a, $x)"; else fail "brand k5: $n vs ${n}_X64" "'$a' '$x'"; fi
done
for n in 'K2RN_INTEL_DEFERRED=0' 'K2RN_LINUX_DEFERRED=0'; do
    if grep -qx "$n" "$work/k5.names"; then pass "brand k5, 1.2.3 (no exception row): $n"; else fail "brand k5, 1.2.3: $n" "$(cat "$work/k5.names")"; fi
done
# The Intel leg is left out only by the committed exception file's row for
# the version (scripts/release-exceptions.tsv: 0.47.3, intel-mac and linux
# deferred), never by an environment variable (Kessel Steward 12-09).
names47() { # <out> [env...]: as names, for version 0.47.3
    local out="$1"
    shift
    env "$@" bash -c 'source "$1/scripts/lib/release-names.sh" && k2rn_load "$1" 0.47.3 && k2rn_print' sh "$ROOT" > "$out" 2> "$out.err"
}
names47 "$work/k5-473.names" K2_BRAND_DIR=brand/k5 || fail "brand k5, 0.47.3 loads" "$(cat "$work/k5-473.names.err")"
for n in 'K2RN_MAC_X64=0' 'K2RN_INTEL_DEFERRED=1' 'K2RN_LINUX_DEFERRED=1' 'K2RN_APP_TARBALL_X64=' 'K2RN_DMG_X64=' 'K2RN_NOTARY_ZIP_X64=' 'K2RN_DMG=K5_0.47.3_aarch64.dmg'; do
    if grep -qx "$n" "$work/k5-473.names"; then pass "brand k5, 0.47.3 (listed, deferred): $n"; else fail "brand k5, 0.47.3: $n" "$(cat "$work/k5-473.names")"; fi
done
names "$work/k5-env0.names" K2_BRAND_DIR=brand/k5 K2_RELEASE_MAC_X64=0 || true
if [ ! -s "$work/k5-env0.names" ] && grep -qF "an environment variable can't leave out the Intel Mac app" "$work/k5-env0.names.err"; then
    pass "brand k5, 1.2.3 (not listed), K2_RELEASE_MAC_X64=0: FATAL (an env var alone can't drop Intel)"
else fail "brand k5, K2_RELEASE_MAC_X64=0 at an unlisted version" "$(cat "$work/k5-env0.names" "$work/k5-env0.names.err")"; fi
names47 "$work/k5-473-env0.names" K2_BRAND_DIR=brand/k5 K2_RELEASE_MAC_X64=0 || true
if [ ! -s "$work/k5-473-env0.names" ] && grep -qF "an environment variable can't leave out the Intel Mac app" "$work/k5-473-env0.names.err"; then
    pass "brand k5, 0.47.3, K2_RELEASE_MAC_X64=0: still FATAL (no env path at all)"
else fail "brand k5, 0.47.3, K2_RELEASE_MAC_X64=0" "$(cat "$work/k5-473-env0.names.err")"; fi
names47 "$work/k5-473-env1.names" K2_BRAND_DIR=brand/k5 K2_RELEASE_MAC_X64=1 || true
if [ ! -s "$work/k5-473-env1.names" ] && grep -qF "defers 0.47.3's Intel Mac app: the file decides" "$work/k5-473-env1.names.err"; then
    pass "brand k5, 0.47.3, K2_RELEASE_MAC_X64=1 against the deferring row: FATAL"
else fail "brand k5, 0.47.3, K2_RELEASE_MAC_X64=1" "$(cat "$work/k5-473-env1.names.err")"; fi
refused "K2_RELEASE_MAC_X64=1 under brand k2 (K2 is Apple silicon only)" "K2 ships Apple silicon only" K2_RELEASE_MAC_X64=1
refused "K2_RELEASE_MAC_X64 other than unset/1" "must be unset or 1" K2_BRAND_DIR=brand/k5 K2_RELEASE_MAC_X64=yes
expect_names "brand k2, K2_RELEASE_MAC_X64=0: today's names" "$K2_WANT" K2_RELEASE_MAC_X64=0

echo "Every brand folder: brand-values' shell names, and k2rn_load:"
# k2rn_load refuses a value name with anything but capitals and _ in it, so
# brand-values must never print one (lane L1 named BRAND_HELPER_ID_CLI so).
# Every folder under brand/, whatever lanes add (brand/k5-preview).
for bdir in "$ROOT"/brand/*/; do
    bdir="${bdir%/}"
    b="$(basename "$bdir")"
    if (cd "$ROOT" && K2_BRAND_DIR="$bdir" bun scripts/brand-values.mjs shell) > "$work/shell.$b" 2> "$work/shell.$b.err"; then
        bad="$(grep -v '^$' "$work/shell.$b" | grep -vE "^BRAND_[A-Z_]+='[^']*'\$" || true)"
        if [ -z "$bad" ] && grep -q '^BRAND_ID=' "$work/shell.$b"; then pass "$b: every name brand-values prints is BRAND_ plus capitals and _"; else fail "$b: brand-values names" "$bad"; fi
    else
        fail "$b: brand-values shell" "$(cat "$work/shell.$b.err")"
        continue
    fi
    # The loader takes every brand, and K2RN_UPDATES is 0 exactly when its
    # update_feed is "".
    want_updates=1
    grep -qE '^update_feed = ""' "$bdir/brand.toml" && want_updates=0
    if names "$work/load.$b" K2_BRAND_DIR="$bdir" && grep -qx "K2RN_UPDATES=$want_updates" "$work/load.$b"; then
        pass "$b: k2rn_load takes it (K2RN_UPDATES=$want_updates)"
    else
        fail "$b: k2rn_load" "$(cat "$work/load.$b" "$work/load.$b.err")"
    fi
done

echo "A preview brand (update_feed \"\", as brand/k5-preview):"
# brand-values as lane L1's prints brand/k5-preview (its own [package]
# keys and helper ids); this branch's brand-values refuses an empty feed,
# so the loader is fed that output here. After the merge with
# k5-l1-app-identity the loop above loads the real brand/k5-preview too.
fake_reader() { # <dir> <helper cli id>
    mkdir -p "$1/scripts"
    # k2rn_load reads the project's committed leg exceptions too.
    cp "$ROOT/scripts/release-exceptions.py" "$ROOT/scripts/release-exceptions.tsv" "$1/scripts/"
    cat > "$1/scripts/brand-values.mjs" <<EOF
for (const l of [
  "BRAND_ID='k5-preview'", "BRAND_PRODUCT='K5 Preview'", "BRAND_CLI='k5p'", "BRAND_CLI_ALIASES=''",
  "BRAND_BUNDLE_ID='dev.k5.preview'", "BRAND_UPDATE_FEED=''", "BRAND_DESKTOP_ID='k5-preview'", "BRAND_GUI_BINARY='k5-preview'",
  "BRAND_UPDATE_PUBKEYS='RWRpK+630xTKdopKvlpWVqvnEwqyK1CZ+F5deeRjpGA2ywyWS8NnOrpv RWQlqbL30xZY/fU1urbKBchhtcGIDz2d8bT1Ptd5kNeiJ4PJ/Zlkoc8d RWSkAlEaeKUBUZhQA52GoMLa0rt8KLdEoto26gLHRpm9QIC5ColsvG/Y'", "BRAND_ID_PREFIX='dev.k5.preview'",
  "BRAND_HELPER_ID_DAEMON='dev.k5.preview.daemon'", "BRAND_HELPER_ID_SCREEN='dev.k5.preview.screen'",
  "BRAND_HELPER_ID_PTYD='dev.k5.preview.ptyd'", "BRAND_HELPER_ID_EXPORT='dev.k5.preview.export'",
  "BRAND_HELPER_ID_DECKRENDER='dev.k5.preview.deckrender'", "BRAND_HELPER_ID_SCENERENDER='dev.k5.preview.scenerender'",
  "BRAND_HELPER_ID_CLI='$2'", "BRAND_LAUNCHD_CLAUDE_AUTH='dev.k5.preview.claude-auth'", "BRAND_URL_SCHEME='k5preview'",
  "BRAND_HOME='.k5-preview'",
]) console.log(l)
EOF
}
fake_reader "$work/preview" dev.k5.preview.cli
preview() { # <out> <project dir> [env...]
    local out="$1" proj="$2"
    shift 2
    env "$@" bash -c 'source "$1/scripts/lib/release-names.sh" && k2rn_load "$2" 1.2.3 && k2rn_print' sh "$ROOT" "$proj" > "$out" 2> "$out.err"
}
if preview "$work/pv" "$work/preview"; then pass "the preview brand loads"; else fail "the preview brand loads" "$(cat "$work/pv.err")"; fi
for n in 'K2RN_BRAND_ID=k5-preview' 'K2RN_UPDATES=0' 'K2RN_APP_TARBALL=' 'K2RN_APP_MANIFEST=' 'K2RN_APP=K5 Preview.app' \
    'K2RN_STEM=K5.Preview' 'K2RN_DMG=K5.Preview_1.2.3_aarch64.dmg' 'K2RN_BUNDLE_ID=dev.k5.preview' \
    'K2RN_DAEMON_APP=K5 Preview Daemon.app' 'K2RN_ID_DAEMON=dev.k5.preview.daemon' 'K2RN_ID_CLI=dev.k5.preview.cli'; do
    if grep -qxF -- "$n" "$work/pv"; then pass "preview: $n"; else fail "preview: $n" "$(cat "$work/pv")"; fi
done
if grep -qF "brand k5-preview" "$work/pv.err" && grep -qF "has no update feed" "$work/pv.err" && grep -qF "update signing steps are skipped" "$work/pv.err"; then
    pass "preview: it says, on stderr, that there are no update files and the update steps are skipped"
else
    fail "preview: the no-feed line" "$(cat "$work/pv.err")"
fi
if grep -q 'has no update feed' "$work/load.k2.err" 2>/dev/null; then fail "brand k2 prints no no-feed line" "$(cat "$work/load.k2.err")"; else pass "brand k2 prints no no-feed line"; fi
if env bash -c 'source "$1/scripts/lib/release-names.sh" && k2rn_load "$2" 1.2.3 && k2rn_release_check' sh "$ROOT" "$work/preview" > "$work/pv.rc" 2>&1; then
    fail "release.sh refuses a brand that can't update" "$(cat "$work/pv.rc")"
elif grep -qF "has no update feed: release.sh publishes app updates" "$work/pv.rc"; then
    pass "release.sh refuses a brand that can't update (a preview is built by its own script)"
else
    fail "release.sh refuses a brand that can't update" "$(cat "$work/pv.rc")"
fi
fake_reader "$work/preview-bad" dev.k5.preview.k5-cli
if ! preview "$work/pvb" "$work/preview-bad" && grep -qF "brand-values makes BRAND_HELPER_ID_CLI=dev.k5.preview.k5-cli, release-names dev.k5.preview.cli" "$work/pvb.err"; then
    pass "a helper id brand-values makes differently from release-names is refused"
else
    fail "helper id disagreement" "$(cat "$work/pvb" "$work/pvb.err")"
fi

echo "What is refused:"
# A copy of a partner brand (brand/xy: a copy of one of ours would be
# refused as not ours before the check under test), changed by the expr.
bad() { # <name> <sed expr> [source brand, default xy]
    mkdir -p "$work/$1"
    sed -e "$2" "$ROOT/brand/${3:-xy}/brand.toml" > "$work/$1/brand.toml"
    if cmp -s "$ROOT/brand/${3:-xy}/brand.toml" "$work/$1/brand.toml"; then fail "bad $1: the expr changed nothing" "$2"; fi
}
bad slash 's|^product = "Globex Desk"$|product = "Globex/Desk"|'
refused "a product name with a / can't name a release file" "can't name a release file" K2_BRAND_DIR="$work/slash"
bad caps 's|^bundle_id = "example.globex.desk"$|bundle_id = "Example.Globex.Desk"|'
refused "a bundle id not in lower case (the brand reader refuses it)" "must be a reverse-DNS id" K2_BRAND_DIR="$work/caps"
bad feed 's|^update_feed = .*$|update_feed = "https://updates.example.invalid/latest"|'
refused "an update feed that is not a .json file" "does not end in a .json file name" K2_BRAND_DIR="$work/feed"
refused "a brand folder that isn't there" "can't be read" K2_BRAND_DIR="$work/none"
bad keyed 's|^id = "k5"$|id = "k9"|' k5
refused "a brand other than k2/k5 that carries our update keys (the brand reader's own check)" "can't be read" K2_BRAND_DIR="$work/keyed"
bad k2id 's|^bundle_id = "example.globex.desk"$|bundle_id = "dev.k2.app"|' 

echo "k2rn_release_check:"
check_rc() { # <label> <want rc> <text or ''> [env...]
    local label="$1" want="$2" text="$3" rc=0
    shift 3
    env "$@" bash -c 'source "$1/scripts/lib/release-names.sh" && k2rn_load "$1" 1.2.3 && k2rn_release_check' sh "$ROOT" > "$work/rc.out" 2>&1 || rc=$?
    if [ "$rc" = "$want" ] && { [ -z "$text" ] || grep -qF -- "$text" "$work/rc.out"; }; then pass "$label"; else fail "$label" "rc=$rc: $(cat "$work/rc.out")"; fi
}
check_rc "brand k2: always fine (no switch, Windows on)" 0 ""
check_rc "a brand carrying K2's bundle id dev.k2.app: refused, even rehearsed" 1 "has K2's bundle id dev.k2.app" K2_BRAND_DIR="$work/k2id" K2_RELEASE_DRY=1 K2_SKIP_WINDOWS_NSIS=1
check_rc "K5: a rehearsal with Windows left out is fine" 0 "" K2_BRAND_DIR=brand/k5 K2_RELEASE_DRY=1 K2_SKIP_WINDOWS_NSIS=1
check_rc "K5: a real run without the switch is refused" 1 "is dark until the K5 debut lanes land" K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1
check_rc "K5: the switch must name the brand" 1 "K2_RELEASE_ALLOW_BRAND=k5" K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 K2_RELEASE_ALLOW_BRAND=k2
check_rc "K5: Windows on is allowed (the Windows build names the brand's setup: E1)" 0 "" K2_BRAND_DIR=brand/k5 K2_RELEASE_ALLOW_BRAND=k5
check_rc "K5: the switch and Windows off" 0 "" K2_BRAND_DIR=brand/k5 K2_RELEASE_ALLOW_BRAND=k5 K2_SKIP_WINDOWS_NSIS=1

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
app_rc "K5.app carrying dev.k2.app is refused under K5" 1 "is dev.k2.app, but brand k5" "$work/b/K5.app" K2_BRAND_DIR=brand/k5
app_rc "a K2.app folder offered under K5 is refused" 1 "is not K5.app" "$work/a/K2.app" K2_BRAND_DIR=brand/k5
app_rc "an app without an Info.plist is refused" 1 "has no readable Contents/Info.plist" "$work/d/K2.app"

echo ""
echo "release-names: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
