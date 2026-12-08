#!/usr/bin/env bash
# The app's shell CLI is where the code looks, in every brand (0.47.1).
#
# K5 0.47.0 shipped its script at Resources/_up_/cli/k2 (scripts/brand-values.mjs
# tauri, the brand's copy at the script's place) while its switch from K2
# looked for _up_/cli/k5 (the command's name), so the switch stopped at
# "this app's command isn't beside it". Two halves, held to one line:
#
# 1. For each brand folder: the Tauri config the build uses (tauri.conf.json
#    with `brand-values.mjs tauri`'s overlay merged over it, as
#    `tauri build --config` does) places the shell CLI at exactly
#    k2_client::bundled_script::BUNDLE_SCRIPT_PLACE (read from
#    crates/k2-client/src/bundled_script.rs), the way tauri-utils places a
#    resource; a brand with cli.no_bash places none. The Rust side's own
#    test (bundled_script_tests.rs) finds the script at that place.
# 2. scripts/lib/bundled-script-check.sh, release.sh's Step 3 check, on fake
#    apps: a good one passes; the 0.47.0 mismatch the other way round (the
#    script only at _up_/cli/k5), another release's script, a link, and in
#    brand k5 a switch lookup that refuses or names another file, each fail.
#
# Hermetic: temp folders, no network, each brand named here (a
# K2_BRAND_DIR in the caller's environment is not read). Needs node and
# python3. Loud.
# Run with: bash tests/packaging/bundled-script-place.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/bundled-script-place.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

PLACE="$(sed -n 's/^pub const BUNDLE_SCRIPT_PLACE: &str = "\(.*\)";$/\1/p' crates/k2-client/src/bundled_script.rs)"
FILE="$(sed -n 's/^pub const SCRIPT_FILE: &str = "\(.*\)";$/\1/p' crates/k2-client/src/bundled_script.rs)"
[ -n "$PLACE" ] && [ -n "$FILE" ] || { echo "can't read BUNDLE_SCRIPT_PLACE / SCRIPT_FILE" >&2; exit 1; }
[ "${PLACE##*/}" = "$FILE" ] && ok "the place ($PLACE) ends in the script's file ($FILE)" || bad "the place $PLACE doesn't end in $FILE"

echo "── 1. each brand's Tauri config places the shell CLI where the code looks ──"
brands=0
for dir in brand/*/; do
    b="$(basename "$dir")"
    [ -f "$dir/brand.toml" ] || continue
    brands=$((brands + 1))
    env -u K2_BRAND_DIR node scripts/brand-values.mjs tauri --brand "brand/$b" --out "$WORK/overlay-$b.json" >/dev/null
    no_bash="$(env -u K2_BRAND_DIR node scripts/brand-values.mjs shell --brand "brand/$b" | sed -n "s/^BRAND_NO_BASH='\(.*\)'\$/\1/p")"
    # The shell CLI's place(s): the base list's ../cli/k2 (brand k2: the
    # overlay leaves the list alone), or the map entry whose source is the
    # brand's own copy (target/brand-shell/<id>/k2).
    got="$(python3 -I - "$ROOT/src-tauri/tauri.conf.json" "$WORK/overlay-$b.json" "$b" <<'PY'
import json, sys
base = json.load(open(sys.argv[1]))
over = json.load(open(sys.argv[2]))
brand = sys.argv[3]
res = over.get("bundle", {}).get("resources", base["bundle"]["resources"])
def place(entry):
    return "/".join("_up_" if p == ".." else p for p in entry.split("/") if p not in ("", "."))
out = []
if isinstance(res, list):
    out = [place(r) for r in res if r == "../cli/k2"]
else:
    out = [v for k, v in res.items() if k in ("../cli/k2", "../target/brand-shell/%s/k2" % brand)]
print(" ".join(out))
PY
)"
    if [ "$no_bash" = 1 ]; then
        [ -z "$got" ] && ok "brand $b (no_bash) places no shell CLI" || bad "brand $b (no_bash) places a shell CLI at $got"
    elif [ "$no_bash" = 0 ]; then
        [ "$got" = "$PLACE" ] && ok "brand $b places its shell CLI at $PLACE" || bad "brand $b places its shell CLI at '$got', not $PLACE"
    else
        bad "brand $b: no BRAND_NO_BASH"
    fi
done
[ "$brands" -ge 3 ] && ok "$brands brand folders read" || bad "only $brands brand folders"

echo "── 2. the release check on fake apps ──"
VERSION="$(grep -m1 '"version"' src-tauri/tauri.conf.json | sed 's/.*: *"\([^"]*\)".*/\1/')"
# make_app <dir> <brand-id>: an app as tauri builds it, the script at PLACE.
make_app() {
    local app="$1"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/${PLACE%/*}" "$app/Contents/Helpers/X Daemon.app/Contents/MacOS"
    printf '#!/bin/bash\n# CLI\nK2_CLI_VERSION="%s"\n' "$VERSION" > "$app/Contents/Resources/$PLACE"
    chmod 755 "$app/Contents/Resources/$PLACE"
    printf 'daemon\n' > "$app/Contents/Helpers/X Daemon.app/Contents/MacOS/k2-daemon"
}
# fake_lookup <app> <mode>: the app's program, answering --check-switch-parts
# as the switch's lookup would (good), refusing (refused), or naming another
# file (elsewhere).
fake_lookup() {
    local app="$1" mode="$2"
    cat > "$app/Contents/MacOS/k2" <<EOF
#!/bin/bash
[ "\$1" = --check-switch-parts ] || exit 9
here="\$(cd "\$(dirname "\$0")/.." && pwd -P)"
case "$mode" in
    good) printf 'app\t%s\ndaemon\t%s\ncli\t%s\n' "\$here/MacOS/k2" "\$here/Helpers/X Daemon.app/Contents/MacOS/k2-daemon" "\$here/Resources/$PLACE" ;;
    elsewhere) printf 'app\t%s\ndaemon\t%s\ncli\t%s\n' "\$here/MacOS/k2" "\$here/Helpers/X Daemon.app/Contents/MacOS/k2-daemon" "\$here/Resources/_up_/cli/k5" ;;
    refused) printf "refused\tGet the latest K5 from k5.dev and try again. (this app's command isn't beside it)\n"; exit 1 ;;
esac
EOF
    chmod 755 "$app/Contents/MacOS/k2"
}
check() { # <brand> <app> [args...]: the check's exit code
    local b="$1"
    shift
    set +e
    K2_BRAND_DIR="brand/$b" bash scripts/lib/bundled-script-check.sh "$@" > "$WORK/check.out" 2>&1
    local rc=$?
    set -e
    return $rc
}

for b in k2 k5; do
    make_app "$WORK/good-$b.app"
    fake_lookup "$WORK/good-$b.app" good
    check "$b" "$WORK/good-$b.app" && ok "brand $b: a good app passes" || bad "brand $b: a good app fails: $(cat "$WORK/check.out")"
done
grep -q "its switch finds it and its daemon" "$WORK/check.out" && ok "brand k5's check ran the switch's lookup" || bad "brand k5's check didn't run the lookup: $(cat "$WORK/check.out")"

# 0.47.0 the other way round: the script only under the command's name.
make_app "$WORK/k5name.app"
mv "$WORK/k5name.app/Contents/Resources/$PLACE" "$WORK/k5name.app/Contents/Resources/${PLACE%/*}/k5"
if check k5 "$WORK/k5name.app" --static; then bad "a script only at _up_/cli/k5 passes"; else
    grep -q "has no shell CLI at Contents/Resources/$PLACE" "$WORK/check.out" && ok "a script only at _up_/cli/k5 fails, naming the place" || bad "wrong reason: $(cat "$WORK/check.out")"
fi
make_app "$WORK/none.app"
rm "$WORK/none.app/Contents/Resources/$PLACE"
check k2 "$WORK/none.app" && bad "an app with no script passes (brand k2)" || ok "an app with no script fails (brand k2)"

make_app "$WORK/old.app"
printf '#!/bin/bash\nK2_CLI_VERSION="0.0.1"\n' > "$WORK/old.app/Contents/Resources/$PLACE"
check k5 "$WORK/old.app" --static && bad "another release's script passes" || ok "another release's script fails"

make_app "$WORK/link.app"
mv "$WORK/link.app/Contents/Resources/$PLACE" "$WORK/link.app/script"
ln -s ../../../script "$WORK/link.app/Contents/Resources/$PLACE"
check k5 "$WORK/link.app" --static && bad "a link at the place passes" || ok "a link at the place fails"

make_app "$WORK/noexec.app"
chmod 644 "$WORK/noexec.app/Contents/Resources/$PLACE"
check k5 "$WORK/noexec.app" --static && bad "a script that isn't executable passes" || ok "a script that isn't executable fails"

make_app "$WORK/refused.app"
fake_lookup "$WORK/refused.app" refused
if check k5 "$WORK/refused.app"; then bad "a refusing switch lookup passes"; else
    grep -q "the app's own switch lookup failed (exit 1)" "$WORK/check.out" && ok "a refusing switch lookup fails, with its reason" || bad "wrong reason: $(cat "$WORK/check.out")"
fi
check k5 "$WORK/refused.app" --static && ok "--static doesn't run the lookup (the Intel app without Rosetta)" || bad "--static ran the lookup"
check k2 "$WORK/refused.app" && ok "brand k2 has no switch to run" || bad "brand k2 ran the switch's lookup"

make_app "$WORK/elsewhere.app"
fake_lookup "$WORK/elsewhere.app" elsewhere
check k5 "$WORK/elsewhere.app" && bad "a lookup naming another file passes" || ok "a lookup naming another file fails"

make_app "$WORK/xy.app"
check xy "$WORK/xy.app" && bad "a no_bash brand's app with a script passes" || ok "a no_bash brand's app with a script fails"
rm "$WORK/xy.app/Contents/Resources/$PLACE"
check xy "$WORK/xy.app" && ok "a no_bash brand's app without one passes" || bad "a no_bash brand's app without one fails: $(cat "$WORK/check.out")"

echo "── 3. the Linux packages' check on fake unpacked packages ──"
lcheck() { # <brand> <kind> <root>: the check's exit code
    local b="$1"
    shift
    set +e
    K2_BRAND_DIR="brand/$b" bash scripts/lib/linux-switch-parts-check.sh "$@" > "$WORK/lcheck.out" 2>&1
    local rc=$?
    set -e
    return $rc
}
script_at() { mkdir -p "${1%/*}"; printf '#!/bin/bash\nK2_CLI_VERSION="%s"\n' "$VERSION" > "$1"; chmod 755 "$1"; }
# The Arch package as k5-0.47.0-x86_64.pkg.tar.zst lays it out, its GUI
# answering --check-switch-parts as linux_install_for_exe does (good) or
# naming another script (elsewhere).
arch_root() { # <root> <mode>
    local r="$1" mode="$2"
    script_at "$r/usr/bin/k2"
    printf 'daemon\n' > "$r/usr/bin/k2-daemon"
    mkdir -p "$r/usr/lib/k2"
    cat > "$r/usr/lib/k2/k2-gui" <<GUI
#!/bin/bash
[ "\$1" = --check-switch-parts ] || exit 9
prefix="\$(cd "\$(dirname "\$0")/../.." && pwd -P)"
case "$mode" in
    good) printf 'app\t%s\ndaemon\t%s\ncli\t%s\n' "\$prefix/lib/k2/k2-gui" "\$prefix/bin/k2-daemon" "\$prefix/bin/k2" ;;
    elsewhere) printf 'app\t%s\ndaemon\t%s\ncli\t%s\n' "\$prefix/lib/k2/k2-gui" "\$prefix/bin/k2-daemon" "\$prefix/lib/K5/_up_/cli/k2" ;;
esac
GUI
    chmod 755 "$r/usr/lib/k2/k2-gui"
}
arch_root "$WORK/arch-good" good
if lcheck k5 arch "$WORK/arch-good" && grep -q "its switch finds /usr/bin/k2" "$WORK/lcheck.out"; then
    ok "brand k5's Arch package: the switch's lookup finds /usr/bin/k2 and /usr/bin/k2-daemon"
else
    bad "brand k5's Arch package: $(cat "$WORK/lcheck.out")"
fi
lcheck k2 arch "$WORK/arch-good" && ok "brand k2's Arch package: the script is there" || bad "brand k2's Arch package: $(cat "$WORK/lcheck.out")"
arch_root "$WORK/arch-else" elsewhere
lcheck k5 arch "$WORK/arch-else" && bad "an Arch lookup naming another script passes" || ok "an Arch lookup naming another script fails"
arch_root "$WORK/arch-nodaemon" good
rm "$WORK/arch-nodaemon/usr/bin/k2-daemon"
lcheck k5 arch "$WORK/arch-nodaemon" && bad "an Arch package without its daemon passes" || ok "an Arch package without its daemon fails"
arch_root "$WORK/arch-old" good
printf '#!/bin/bash\nK2_CLI_VERSION="0.0.1"\n' > "$WORK/arch-old/usr/bin/k2"
lcheck k5 arch "$WORK/arch-old" && bad "an Arch package with another release's script passes" || ok "an Arch package with another release's script fails"
# The app's deb and rpm: /usr/lib/<product>/ + the place.
script_at "$WORK/deb-k5/usr/lib/K5/$PLACE"
lcheck k5 deb "$WORK/deb-k5" && ok "brand k5's deb has its script at /usr/lib/K5/$PLACE" || bad "brand k5's deb: $(cat "$WORK/lcheck.out")"
lcheck k2 rpm "$WORK/deb-k5" && bad "brand k2's rpm passes with K5's folder" || ok "brand k2's rpm needs /usr/lib/K2/$PLACE"
script_at "$WORK/deb-k5-name/usr/lib/K5/_up_/cli/k5"
lcheck k5 deb "$WORK/deb-k5-name" && bad "a deb with the script only at _up_/cli/k5 passes" || ok "a deb with the script only at _up_/cli/k5 fails"
lcheck xy deb "$WORK/deb-k5-name" && ok "a no_bash brand's deb has nothing to check" || bad "a no_bash brand's deb: $(cat "$WORK/lcheck.out")"

echo ""
echo "bundled-script-place: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
