#!/usr/bin/env bash
# packaging/linux-brand.py tauri-linux: the Linux-only overlay
# build-linux-app.sh gives `tauri build` (deb, rpm, AppImage).
#
#   - brand k2: nothing at all (today's packages, /usr/bin/k2 and all);
#   - brand k5: its program is [package] gui_binary (mainBinaryName k5-app:
#     /usr/bin/k5-app, the icon k5-app.png, the desktop file's Exec and
#     Icon), the deb's Maintainer is the brand's company and support address
#     (bundle.publisher; tauri's default is the bundle id's second part,
#     "k5"), and the deb/rpm provide, replace and conflict k2;
#   - a partner brand (brand/xy): its own program and Maintainer, and it only
#     conflicts with k2.
# Bites: each value is read from the brand file, so a brand file with
# another gui_binary or company changes it.
#
# Run with: bash tests/packaging/linux-brand-tauri.sh
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
# The scratch folder first, in a form GNU and BSD mktemp both take; a
# failed mktemp stops here (never an empty $work, so never a write to /brand).
work="$(mktemp -d "${TMPDIR:-/tmp}/k2-linux-brand-tauri.XXXXXX")" || { echo "FAIL: mktemp" >&2; exit 1; }
[ -n "$work" ] && [ -d "$work" ] || { echo "FAIL: no scratch folder" >&2; exit 1; }
trap 'rm -rf "$work"' EXIT
pass=0 fail=0
ok() { pass=$((pass + 1)); echo "  PASS: $1"; }
bad() { fail=$((fail + 1)); echo "  FAIL: $1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; }

overlay() { (cd "$ROOT" && K2_BRAND_DIR="$1" python3 -I packaging/linux-brand.py tauri-linux); }
field() { # <json> <python expression on j>
    python3 -I -c 'import json,sys; j=json.loads(sys.argv[1]); print(eval(sys.argv[2]))' "$1" "$2"
}

echo "Brand k2:"
o="$(overlay brand/k2)"
if [ "$(field "$o" 'j == {}')" = True ]; then ok "no overlay (today's packages exactly)"; else bad "k2 overlay" "$o"; fi

echo "Brand k5:"
o="$(overlay brand/k5)"
if [ "$(field "$o" 'j["mainBinaryName"]')" = k5-app ]; then ok "the program is k5-app (brand/k5 gui_binary)"; else bad "k5 mainBinaryName" "$o"; fi
if [ "$(field "$o" 'j["bundle"]["publisher"]')" = "Alakazam Labs <hello@alakazamlabs.com>" ]; then
    ok "Maintainer: Alakazam Labs <hello@alakazamlabs.com> (names.company, links.support_email)"
else
    bad "k5 publisher" "$o"
fi
if [ "$(field "$o" '[j["bundle"]["linux"]["deb"][k] for k in ("provides", "replaces", "conflicts")] + [j["bundle"]["linux"]["rpm"][k] for k in ("provides", "obsoletes", "conflicts")]')" = "[['k2'], ['k2'], ['k2'], ['k2'], ['k2'], ['k2']]" ]; then
    ok "deb provides/replaces/conflicts k2, rpm provides/obsoletes/conflicts k2"
else
    bad "k5 relations" "$o"
fi

echo "A partner brand (brand/xy):"
o="$(overlay brand/xy)"
want_bin="$(sed -n 's/^gui_binary = "\(.*\)"$/\1/p' "$ROOT/brand/xy/brand.toml")"
want_co="$(sed -n 's/^company = "\(.*\)"$/\1/p' "$ROOT/brand/xy/brand.toml")"
want_mail="$(sed -n 's/^support_email = "\(.*\)"$/\1/p' "$ROOT/brand/xy/brand.toml")"
if [ -n "$want_bin" ] && [ "$(field "$o" 'j["mainBinaryName"]')" = "$want_bin" ]; then ok "its own program ($want_bin)"; else bad "xy mainBinaryName" "$o"; fi
if [ -n "$want_co" ] && [ "$(field "$o" 'j["bundle"]["publisher"]')" = "$want_co <$want_mail>" ]; then ok "its own Maintainer ($want_co)"; else bad "xy publisher" "$o"; fi
if [ "$(field "$o" 'sorted(j["bundle"]["linux"]["deb"])')" = "['conflicts']" ]; then ok "only conflicts with k2 (never replaces it)"; else bad "xy relations" "$o"; fi

echo "Read from the brand file (bite):"
mkdir -p "$work/brand/zz"
sed -e 's/^gui_binary = .*/gui_binary = "zz-desk"/' -e 's/^company = .*/company = "Zed Works"/' \
    "$ROOT/brand/xy/brand.toml" > "$work/brand/zz/brand.toml"
o="$(overlay "$work/brand/zz")"
if [ "$(field "$o" 'j["mainBinaryName"]')" = zz-desk ] && [ "$(field "$o" 'j["bundle"]["publisher"]')" = "Zed Works <$want_mail>" ]; then
    ok "another gui_binary and company come through"
else
    bad "brand file values" "$o"
fi

echo "The GUI program never takes a command's name (/usr/bin/<cli>, /usr/bin/k2):"
k5cli="$(sed -n '/^\[cli\]/,/^\[/s/^name = "\(.*\)"$/\1/p' "$ROOT/brand/k5/brand.toml" | head -1)"
if [ -n "$k5cli" ] && [ "$(field "$(overlay brand/k5)" 'j["mainBinaryName"]')" != "$k5cli" ]; then
    ok "brand k5: the GUI program (k5-app) and the command ($k5cli) differ"
else
    bad "k5 GUI vs command" "cli=$k5cli"
fi
for clash in "$k5cli" k2; do
    mkdir -p "$work/brand/c$clash"
    sed -e "s/^gui_binary = .*/gui_binary = \"$clash\"/" "$ROOT/brand/k5/brand.toml" > "$work/brand/c$clash/brand.toml"
    if out="$(overlay "$work/brand/c$clash" 2>&1)"; then
        bad "gui_binary = $clash taken" "$out"
    elif printf '%s' "$out" | grep -qF "is a command's name (/usr/bin/$clash)"; then
        ok "gui_binary = $clash: refused"
    else
        bad "gui_binary = $clash: wrong refusal" "$out"
    fi
done

echo "Package text (scripts/lib/pkg-text-no-k2.py, the build's check of the deb control and rpm description):"
notext() { python3 -I "$ROOT/scripts/lib/pkg-text-no-k2.py" test "$@" > "$work/nt.out" 2>&1; }
k5long="$(cd "$ROOT" && bun scripts/brand-values.mjs tauri --brand brand/k5 | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["bundle"]["longDescription"])')"
printf 'Package: k5\nProvides: k2\nReplaces: k2\nConflicts: k2\nMaintainer: Alakazam Labs <hello@alakazamlabs.com>\nDescription: AI workspace orchestration by Alakazam Labs\n %s\n' "$k5long" > "$work/control-k5"
if notext "$work/control-k5"; then ok "brand k5's control text (its own longDescription; Provides/Conflicts k2 in lowercase): passes"; else bad "k5 control" "$(cat "$work/nt.out")"; fi
python3 -I -c 'import json,sys; print("description: " + json.load(open(sys.argv[1]))["bundle"]["longDescription"])' "$ROOT/src-tauri/tauri.conf.json" > "$work/rpm-k2text"
if ! notext "$work/rpm-k2text" && grep -q "FATAL: test names K2" "$work/nt.out"; then
    ok "bite: tauri.conf.json's own longDescription (what K5 carried without the overlay): refused"
else
    bad "bite: K2's text" "$(cat "$work/nt.out")"
fi
for t in "K2's daemon" "the K2 Connect service" "(K2)" "the K2-daemon"; do
    printf 'x %s y\n' "$t" > "$work/t"
    if ! notext "$work/t"; then ok "'$t': refused"; else bad "'$t' taken" "$(cat "$work/nt.out")"; fi
done
for t in "k2-daemon" "Conflicts: k2" "K2SO-notarize" "MK2 board"; do
    printf 'x %s y\n' "$t" > "$work/t"
    if notext "$work/t"; then ok "'$t': not the word K2, passes"; else bad "'$t' refused" "$(cat "$work/nt.out")"; fi
done

echo ""
echo "linux-brand-tauri: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
