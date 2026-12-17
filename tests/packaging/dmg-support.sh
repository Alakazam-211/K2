#!/usr/bin/env bash
# The Mac disk image gets its picture: scripts/lib/dmg/bundle_dmg.sh finds its
# support files, and a release that falls back to a plain image says so in red.
#
#   1. Every file scripts/lib/dmg/UPSTREAM.txt lists is there, with the sha256
#      it says, and nothing else is in the folder.
#   2. bundle_dmg.sh, as the release calls it, gets past its support folder to
#      its first hdiutil call. Bites: without the marker file it stops at
#      "Cannot find support/ directory"; without the template part 1 fails.
#   3. The release never passes --eula (its template is left out on purpose).
#   4. k2_mac_make_dmg: bundle_dmg.sh failing makes a plain image, exit 0, a red
#      line then and in the summary; a styled one after it clears both.
#   5. release.sh's Step 6 and its final summary use the same functions.
#
# No disk image is made and the Finder is never asked: hdiutil, ditto, codesign
# and sw_vers are stand-ins, and hdiutil fails at `create`, so bundle_dmg.sh
# stops long before it would run osascript.
# Run with: bash tests/packaging/dmg-support.sh
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DMG="$ROOT/scripts/lib/dmg"
PASS=0 FAIL=0
pass() { echo "  PASS: $1"; PASS=$((PASS + 1)); }
fail() { echo "  FAIL: $1${2:+ ($2)}" >&2; FAIL=$((FAIL + 1)); }
check() { if eval "$1"; then pass "$2"; else fail "$2" "${3:-}"; fi; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
RED=$'\033[1;31m'

# listed <folder>: prints what is missing, changed or not listed there.
listed() {
    python3 -I - "$1" <<'PY'
import hashlib, os, sys
root = sys.argv[1]
want = {}
for line in open(os.path.join(root, "UPSTREAM.txt"), encoding="utf-8"):
    line = line.rstrip("\n")
    if line and not line.startswith("#"):
        sha, path, _ = line.split("\t")
        want[path] = sha
if not want:
    print("UPSTREAM.txt lists nothing")
for path, sha in sorted(want.items()):
    try:
        got = hashlib.sha256(open(os.path.join(root, path), "rb").read()).hexdigest()
    except FileNotFoundError:
        print("missing: " + path)
        continue
    if got != sha:
        print("changed: " + path)
for d, _, names in os.walk(root):
    for n in names:
        rel = os.path.relpath(os.path.join(d, n), root)
        if rel not in want and rel not in ("UPSTREAM.txt", ".DS_Store"):
            print("not listed: " + rel)
PY
}

echo "== the files are there, as released =="
got="$(listed "$DMG" 2>&1)"
check '[ -z "$got" ]' "scripts/lib/dmg holds exactly the files UPSTREAM.txt lists" "$got"
for f in .this-is-the-create-dmg-repo support/template.applescript; do
    rm -rf "$tmp/cut" && cp -R "$DMG" "$tmp/cut" && rm "$tmp/cut/$f"
    got="$(listed "$tmp/cut" 2>&1)"
    check '[ "$got" = "missing: $f" ]' "bite: $f taken away is seen" "$got"
done

echo "== bundle_dmg.sh finds them =="
mkdir -p "$tmp/bin" "$tmp/stage/K5.app" "$tmp/out"
printf '#!/bin/bash\nprintf "ProductName: macOS\\nProductVersion: 15.0\\nBuildVersion: X\\n"\n' > "$tmp/bin/sw_vers"
cat > "$tmp/bin/hdiutil" <<'EOF'
#!/bin/bash
# Logs; `create -format UDRW` (bundle_dmg.sh's first call) fails, so it stops there.
echo "hdiutil $*" >> "$T_HD"
case " $* " in *" UDRW "*) exit 7 ;; esac
for last; do :; done
echo "plain" > "$last"
EOF
printf '#!/bin/bash\ncp -R "$1" "$2"\n' > "$tmp/bin/ditto"
printf '#!/bin/bash\nexit 0\n' > "$tmp/bin/codesign"
chmod +x "$tmp/bin"/*
export T_HD="$tmp/hdiutil.log"
bundle() { # <folder holding bundle_dmg.sh>
    : > "$T_HD"
    PATH="$tmp/bin:$PATH" bash "$1/bundle_dmg.sh" --volname K5 --background "$ROOT/src-tauri/icons/dmg-background.png" \
        --window-size 660 400 --icon-size 100 --icon K5.app 180 170 --app-drop-link 480 170 --hide-extension K5.app \
        "$tmp/out/K5.dmg" "$tmp/stage" 2>&1
}
out="$(bundle "$DMG")"
check '[[ "$out" != *"Cannot find support/"* ]] && grep -q "^hdiutil create .*-format UDRW" "$T_HD"' "it reads support/ beside itself and reaches its first hdiutil call" "$out"
rm -rf "$tmp/cut" && cp -R "$DMG" "$tmp/cut" && rm "$tmp/cut/.this-is-the-create-dmg-repo"
out="$(bundle "$tmp/cut")"
check '[[ "$out" == *"Cannot find support/ directory"* ]] && [ ! -s "$T_HD" ]' "bite: without the marker it stops before it" "$out"
check '! grep -nE -- "--eula" "$ROOT/scripts/release.sh" "$ROOT/scripts/lib/release-mac.sh"' "the release never passes --eula"

echo "== a plain image is said in red =="
printf '#!/bin/bash\nexit 1\n' > "$tmp/fails.sh"
printf '#!/bin/bash\nfor a; do case "$a" in *.dmg) echo styled > "$a" ;; esac; done\n' > "$tmp/works.sh"
chmod +x "$tmp/fails.sh" "$tmp/works.sh"
mac() { # <bash code>, with release-mac.sh loaded
    (cd "$ROOT" && env -u K2_BRAND_DIR PATH="$tmp/bin:$PATH" PROJECT_DIR="$tmp/proj" ROOT="$ROOT" T="$tmp" \
        K2RN_APP=K5.app K2RN_PRODUCT=K5 SIGNING_IDENTITY=test \
        bash -c 'set -euo pipefail; source "$ROOT/scripts/lib/release-mac.sh"; '"$1" 2>&1)
}
arm=K5_9.9.9_aarch64.dmg x64=K5_9.9.9_x64.dmg
out="$(mac 'k2_mac_make_dmg "$T/stage/K5.app" "$T/out/'"$arm"'" "$T/fails.sh"')"; rc=$?
check '[ "$rc" = 0 ] && [ "$(cat "$tmp/out/$arm")" = plain ]' "bundle_dmg.sh fails: a plain image, and the release goes on" "rc=$rc $out"
check '[[ "$out" == *"$RED"*"$arm HAS NO PICTURE"* ]]' "it says so in red when it happens" "$out"
out="$(mac "k2_dmg_plain_summary $arm $x64")"; rc=$?
check '[ "$rc" = 0 ] && [ "$(grep -c "HAS NO PICTURE" <<<"$out")" = 1 ] && [[ "$out" == *"$RED"*"THE MAC INSTALLER $arm HAS NO PICTURE"* ]]' "and once in red in the summary, from another shell, for that image only" "rc=$rc $out"
out="$(mac 'k2_mac_make_dmg "$T/stage/K5.app" "$T/out/'"$x64"'" "$T/missing.sh" >/dev/null; k2_dmg_plain_summary '"$arm $x64")"
check '[ "$(grep -c "HAS NO PICTURE" <<<"$out")" = 2 ]' "a missing bundle_dmg.sh too: both images are named" "$out"
out="$(mac "k2_dmg_plain_summary K5_9.9.8_aarch64.dmg ''")"; rc=$?
check '[ "$rc" = 0 ] && [ -z "$out" ]' "another version's images, or no Intel one, say nothing" "rc=$rc $out"
out="$(mac 'k2_mac_make_dmg "$T/stage/K5.app" "$T/out/'"$arm"'" "$T/works.sh"; k2_mac_make_dmg "$T/stage/K5.app" "$T/out/'"$x64"'" "$T/works.sh"; k2_dmg_plain_summary '"$arm $x64")"; rc=$?
check '[ "$rc" = 0 ] && [ "$(cat "$tmp/out/$arm")" = styled ] && [[ "$out" != *"HAS NO PICTURE"* ]] && [ ! -e "$tmp/proj/target/release/dmg-plain.txt" ]' "made again with its picture: nothing left to say" "rc=$rc $out"

echo "== release.sh uses them =="
got="$(python3 -I - "$ROOT/scripts/release.sh" <<'PY'
import sys
s = open(sys.argv[1], encoding="utf-8").read()
step6 = s[s.index('BUNDLE_DMG="${K2_BUNDLE_DMG:-'):s.index("# ── Step 7: Notarize DMG")]
for want in ('k2_dmg_styled "$DMG_OUT"\nelse\n    k2_dmg_plain "$DMG_OUT"\n',):
    if want not in step6:
        print("Step 6 does not mark a plain image")
end = s[s.index('[ -n "$VERIFY_FAILED" ] && echo "  ⚠  UPDATER MANIFEST CHECK FAILED'):]
if '\nk2_dmg_plain_summary "${K2RN_DMG}" "${K2RN_DMG_X64:-}"\n' not in end:
    print("the final summary does not call k2_dmg_plain_summary")
PY
)"
check '[ -z "$got" ]' "Step 6 marks a plain image and the final summary repeats it" "$got"

echo ""
echo "dmg-support: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
