#!/usr/bin/env bash
# The 0.47.3 Linux brand work, without cargo:
#
#  - scripts/brand/check-brand-mark.py --tree: every marked program in an
#    app or unpacked package is the release brand; a K2-marked one in a K5
#    app is refused; a folder with no marked program is refused;
#  - scripts/lib/brand-mark-gate.sh: which brand a release's binaries must
#    carry (K2_BRAND_DIR's; brand k2 at 0.47.0+ refused with the fix; K2's own
#    releases below 0.47.0 not gated), and the staging gate (apps + files);
#  - scripts/ci/brand-env.sh: BUILD_BRAND_DIR becomes K2_BRAND_DIR,
#    BUILD_BRAND_TREE must be the folder's tree at the commit (git, or
#    scripts/lib/git-tree-hash.py without git), anything else refused;
#  - scripts/lib/git-tree-hash.py names every brand folder as git does;
#  - sign-root-helper.sh signs a K5 release's helpers only when they carry
#    K5_BRAND_MARK=k5 (throwaway minisign key, shimmed gh and security);
#  - the wiring: build-linux-bins.sh honours BUILD_BRAND_DIR and checks its
#    five binaries; compute-release.sh sends the brand to every job;
#    release.sh gates the app (Step 5) and every shipped binary (Step 9a)
#    before the tag; the sign-* scripts check before they sign;
#    daemon-binaries.yml builds 0.47.0+ as brand/k5 and checks the marks;
#    arch-package.yml checks its package; the release pre-flight names
#    every unpinned release node with its root ceremony.
# Never touches ~/.k2, the keychain, GitHub or a daemon. No skips.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
pass=0
fails=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; [ -n "${2:-}" ] && echo "        $2" >&2; fails=$((fails + 1)); }
C="$HERE/scripts/brand/check-brand-mark.py"

# plist <X.app> <executable>: the app's Contents/Info.plist.
plist() {
    mkdir -p "$1/Contents"
    python3 -I -c 'import plistlib, sys; plistlib.dump({"CFBundleExecutable": sys.argv[2]}, open(sys.argv[1], "wb"))' "$1/Contents/Info.plist" "$2"
}
# prog <file> <magic: elf|macho|fat|text> [mark]: a program as the build makes it.
prog() {
    mkdir -p "$(dirname "$1")"
    python3 -I - "$@" <<'PY'
import os, sys
out, kind = sys.argv[1], sys.argv[2]
magic = {"elf": b"\x7fELF", "macho": b"\xcf\xfa\xed\xfe", "fat": b"\xca\xfe\xba\xbe", "text": b"#!/b"}[kind]
body = magic + os.urandom(256).replace(b"K", b"x")
if len(sys.argv) > 3:
    m = b"K5_BRAND_MARK=" + sys.argv[3].encode()
    body += m + b"\0" * (32 - len(m)) + os.urandom(32).replace(b"K", b"x")
open(out, "wb").write(body)
PY
}

echo "== check-brand-mark.py --tree (an app, an unpacked package) =="
A="$T/K5.app/Contents"
prog "$A/MacOS/k5-app" macho k5
prog "$A/MacOS/k5-cli" fat k5
prog "$A/MacOS/frpc" macho
prog "$A/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon" macho k5
prog "$A/Helpers/K5 Daemon.app/Contents/MacOS/k2-ptyd" macho k5
prog "$A/Resources/cli/k2" text k2
rc=0; out="$(python3 -I "$C" --brand k5 --tree "$T/K5.app" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"K5.app: 4 marked programs, all k5 (1 without a mark)"* ]] \
    && ok "an all-k5 app passes; an unmarked program (frpc) and a non-program file are fine" || bad "k5 app" "$rc $out"
prog "$A/Helpers/K5 Daemon.app/Contents/MacOS/k2-ptyd" macho k2
rc=0; out="$(python3 -I "$C" --brand k5 --tree "$T/K5.app" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"k2-ptyd: found K5_BRAND_MARK=k2, a k2 build (want K5_BRAND_MARK=k5)"* ]] && [[ "$out" == *"REFUSED"* ]] \
    && ok "one K2-marked nested helper in a K5 app: refused, named" || bad "k2 helper" "$rc $out"
mkdir -p "$T/plain"; prog "$T/plain/usr/bin/x" elf
rc=0; out="$(python3 -I "$C" --brand k5 --tree "$T/plain" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"found no marked program"* ]] && ok "a package with no marked program: refused (never a silent pass)" || bad "no marked" "$rc $out"
prog "$T/two/usr/bin/x" elf
python3 -I -c 'import sys; f = open(sys.argv[1], "ab"); [f.write(b"K5_BRAND_MARK=" + i + b"\0" * (18 - len(i))) for i in (b"k5", b"k2")]' "$T/two/usr/bin/x"
rc=0; out="$(python3 -I "$C" --brand k5 --tree "$T/two" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"found 2 brand marks"* ]] && ok "a program with two brands' marks: refused" || bad "two marks" "$rc $out"
rc=0; out="$(python3 -I "$C" --brand k5 --tree "$T/nope" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"not a folder"* ]] && ok "a missing folder: refused" || bad "missing tree" "$rc $out"
for args in "--brand k5" "--brand k5 --tree" "--brand k5 --what x"; do
    rc=0; out="$(python3 -I "$C" $args 2>&1)" || rc=$?
    [ "$rc" = 2 ] && [[ "$out" == usage:* ]] || bad "usage '$args'" "$rc $out"
done
ok "usage errors (no files, --tree without a folder, an unknown flag)"
prog "$T/pv" elf k5-preview
python3 -I "$C" --brand k5-preview "$T/pv" >/dev/null && ok "a hyphenated brand id (k5-preview) is read, as crates/k2-brand allows" || bad "k5-preview" ""
# The real published 0.47.2 Linux binaries carry K5_BRAND_MARK=k2 (the bug);
# the same shape here: an ELF with a k2 mark in a k5 release.
prog "$T/rh" elf k2
rc=0; out="$(python3 -I "$C" --brand k5 "$T/rh" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"a k2 build (want K5_BRAND_MARK=k5)"* ]] && ok "a K2-marked Linux binary in a k5 release fails (0.47.0-0.47.2's bug)" || bad "k2 in k5" "$rc $out"
prog "$T/rh5" elf k5
python3 -I "$C" --brand k5 "$T/rh5" >/dev/null && ok "...and a K5-marked one passes" || bad "k5 passes" ""

echo "== check-brand-mark.py --app: the programs an app ships carry the brand, by name =="
X="$T/K5x.app"; XC="$X/Contents"
mkapp() {
    rm -rf "$X"; plist "$X" k5-app
    prog "$XC/MacOS/k5-app" macho k5; prog "$XC/MacOS/k5-cli" fat k5; prog "$XC/MacOS/k2-node" macho k5; prog "$XC/MacOS/frpc" macho
    D="$XC/Helpers/K5 Daemon.app/Contents/MacOS"
    prog "$D/k2-daemon" macho k5; prog "$D/k2-ptyd" macho k5
    prog "$D/k2-export" macho; prog "$D/k2-deckrender" macho; prog "$D/k2-scenerender" macho
    prog "$XC/Helpers/K5 Screen.app/Contents/MacOS/k2-deskd" macho k5
    prog "$XC/Helpers/K5 Handover.app/Contents/MacOS/k5-handover" macho k5
    prog "$XC/Resources/cli/k2" text
}
mkapp
rc=0; out="$(python3 -I "$C" --brand k5 --app "$X" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [[ "$out" == *"7 programs carry k5 (k2-daemon, k2-deskd, k2-node, k2-ptyd, k5-app, k5-cli, k5-handover); unmarked by name: frpc, k2-deckrender, k2-export, k2-scenerender"* ]] \
    && ok "a K5 app: the executable and every helper carry k5; frpc, k2-export, k2-deckrender, k2-scenerender pass by name" || bad "app ok" "$rc $out"
mkapp; prog "$XC/Helpers/K5 Daemon.app/Contents/MacOS/k2-ptyd" macho
rc=0; out="$(python3 -I "$C" --brand k5 --app "$X" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"k2-ptyd: found no brand mark (want K5_BRAND_MARK=k5) (a program the app ships must carry its brand's mark)"* ]] \
    && ok "a helper that lost its mark (k2-ptyd) is refused, not passed as unmarked" || bad "app lost mark" "$rc $out"
mkapp; prog "$XC/MacOS/k5-app" macho
rc=0; out="$(python3 -I "$C" --brand k5 --app "$X" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"MacOS/k5-app: found no brand mark"* ]] && ok "the app's own executable without a mark: refused" || bad "app exe" "$rc $out"
mkapp; prog "$XC/Helpers/K5 Daemon.app/Contents/MacOS/k2-export" macho k2
rc=0; out="$(python3 -I "$C" --brand k5 --app "$X" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"k2-export: found K5_BRAND_MARK=k2"* ]] && ok "an unmarked-by-name program that carries K2's mark: refused" || bad "app export k2" "$rc $out"
mkapp; prog "$XC/MacOS/k2-menubar" macho
rc=0; out="$(python3 -I "$C" --brand k5 --app "$X" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"k2-menubar: found no brand mark"* ]] && ok "a program the list doesn't name as unmarked must carry the mark" || bad "app new prog" "$rc $out"
mkapp; rm "$XC/Info.plist"
rc=0; out="$(python3 -I "$C" --brand k5 --app "$X" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"can't read Contents/Info.plist"* ]] && ok "no Info.plist: refused" || bad "app plist" "$rc $out"
mkapp; plist "$X" other-exe
rc=0; out="$(python3 -I "$C" --brand k5 --app "$X" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"the app's executable (other-exe) is missing"* ]] && ok "an Info.plist naming a missing executable: refused" || bad "app exe missing" "$rc $out"
mkapp; prog "$XC/Frameworks/x.dylib" macho k2
rc=0; out="$(python3 -I "$C" --brand k5 --app "$X" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"x.dylib: found K5_BRAND_MARK=k2"* ]] && ok "any other marked program in the bundle must be the brand too" || bad "app other" "$rc $out"
grep -q 'UNMARKED = frozenset({"frpc", "k2-export", "k2-deckrender", "k2-scenerender"})' "$C" && ok "the unmarked-by-name list is exactly frpc, k2-export, k2-deckrender, k2-scenerender" || bad "unmarked list" ""

echo "== scripts/lib/brand-mark-gate.sh =="
G="$HERE/scripts/lib/brand-mark-gate.sh"
gate() { rc=0; out="$(bash -c 'source "$1"; shift; "$@"' _ "$G" "$@" 2>&1)" || rc=$?; }
gate env -u K2_BRAND_DIR bash -c 'source "$0"; k2bm_brand_id' "$G"
[ "$rc" = 0 ] && [ "$out" = k2 ] && ok "no K2_BRAND_DIR: brand k2" || bad "default brand" "$rc $out"
gate env K2_BRAND_DIR=brand/k5 bash -c 'source "$0"; k2bm_brand_id' "$G"
[ "$rc" = 0 ] && [ "$out" = k5 ] && ok "K2_BRAND_DIR=brand/k5: k5 (from its brand.toml)" || bad "k5 brand" "$rc $out"
gate env K2_BRAND_DIR="$HERE/brand/k5/" bash -c 'source "$0"; k2bm_brand_id' "$G"
[ "$rc" = 0 ] && [ "$out" = k5 ] && ok "an absolute K2_BRAND_DIR with a trailing slash: k5" || bad "abs brand" "$rc $out"
gate env K2_BRAND_DIR=brand/nope bash -c 'source "$0"; k2bm_brand_id' "$G"
[ "$rc" != 0 ] && [[ "$out" == *"no brand.toml"* ]] && ok "a brand folder that isn't there: refused" || bad "no folder" "$rc $out"
gate env -u K2_BRAND_DIR bash -c 'source "$0"; k2bm_release_brand 0.46.99' "$G"
[ "$rc" = 0 ] && [ -z "$out" ] && ok "K2 below 0.47.0: not gated (its binaries predate a mark on each)" || bad "0.46.99 k2" "$rc $out"
gate env -u K2_BRAND_DIR bash -c 'source "$0"; k2bm_release_brand 0.47.3' "$G"
[ "$rc" != 0 ] && [[ "$out" == *"0.47.3 is K5 (0.47.0 and above), but this run's brand is k2: run it with K2_BRAND_DIR=brand/k5"* ]] && [[ "$out" == *"NOT SIGNED, NOT UPLOADED"* ]] \
    && ok "brand k2 at 0.47.3: refused, with the fix" || bad "0.47.3 k2" "$rc $out"
gate env K2_BRAND_DIR=brand/k5 bash -c 'source "$0"; k2bm_release_brand v0.47.3' "$G"
[ "$rc" = 0 ] && [ "$out" = k5 ] && ok "0.47.3 as brand/k5: every binary must be k5" || bad "0.47.3 k5" "$rc $out"
gate env K2_BRAND_DIR=brand/xy bash -c 'source "$0"; k2bm_release_brand 0.46.99' "$G"
[ "$rc" = 0 ] && [ "$out" = xy ] && ok "any other brand is gated at every version" || bad "xy" "$rc $out"
gate env -u K2_BRAND_DIR bash -c 'source "$0"; k2bm_release_brand 0.47' "$G"
[ "$rc" != 0 ] && ok "not a version: refused" || bad "bad version" "$rc $out"
mkdir -p "$T/stage"; prog "$T/stage/k2-daemon-linux-x86_64" elf k5; prog "$T/stage/k2-root-helper-linux-x86_64" elf k5
prog "$T/K5ok.app/Contents/MacOS/k5-app" macho k5
plist "$T/K5ok.app" k5-app
plist "$T/K5.app" k5-app
gate k2bm_release_gate k5 "$T/K5ok.app" -- "$T/stage/k2-daemon-linux-x86_64" "$T/stage/k2-root-helper-linux-x86_64"
[ "$rc" = 0 ] && ok "the staging gate: a k5 app and k5 Linux files pass" || bad "gate pass" "$rc $out"
prog "$T/stage/k2-root-helper-linux-x86_64" elf k2
gate k2bm_release_gate k5 "$T/K5ok.app" -- "$T/stage/k2-daemon-linux-x86_64" "$T/stage/k2-root-helper-linux-x86_64"
[ "$rc" = 1 ] && [[ "$out" == *"k2-root-helper-linux-x86_64: found K5_BRAND_MARK=k2"* ]] && [[ "$out" == *"the standalone binaries: not every binary carries K5_BRAND_MARK=k5"* ]] \
    && ok "the staging gate: a K2-marked root helper fails the release" || bad "gate rh" "$rc $out"
gate k2bm_release_gate k5 "$T/K5.app" --
[ "$rc" = 1 ] && [[ "$out" == *"the Mac app: a program it ships is not brand k5"* ]] && ok "the staging gate: a K2-marked helper inside the app fails it" || bad "gate app" "$rc $out"
gate k2bm_release_gate k5 --
[ "$rc" = 1 ] && [[ "$out" == *"nothing to check"* ]] && ok "the staging gate with nothing to check: refused" || bad "gate empty" "$rc $out"

echo "== scripts/lib/git-tree-hash.py (the brand folder's id without git) =="
for b in k2 k5 k5-preview xy; do
    want="$(git -C "$HERE" rev-parse "HEAD:brand/$b")"
    got="$(python3 -I "$HERE/scripts/lib/git-tree-hash.py" "$HERE/brand/$b")"
    [ "$got" = "$want" ] && ok "brand/$b: $got (= git rev-parse HEAD:brand/$b)" || bad "tree $b" "$got vs $want"
done

echo "== scripts/ci/brand-env.sh (BUILD_BRAND_DIR → K2_BRAND_DIR) =="
E="$HERE/scripts/ci/brand-env.sh"
K5TREE="$(git -C "$HERE" rev-parse HEAD:brand/k5)"
benv() { # <root> [VAR=value…]: prints K2_BRAND_DIR id dir tree
    local root="$1"; shift
    rc=0; out="$(env -u K2_BRAND_DIR -u BUILD_BRAND_DIR -u BUILD_BRAND_TREE "$@" bash -c 'source "$1"; k2_ci_brand_env "$2" || exit 1; echo "${K2_BRAND_DIR:-} $K2CB_BRAND_ID $K2CB_BRAND_DIR $K2CB_BRAND_TREE"' _ "$E" "$root" 2>&1)" || rc=$?
}
benv "$HERE"
[ "$rc" = 0 ] && [ "$out" = " k2  " ] && ok "neither set: brand k2, as before" || bad "none" "$rc [$out]"
benv "$HERE" BUILD_BRAND_DIR=brand/k5
[ "$rc" = 0 ] && [ "$out" = "brand/k5 k5 brand/k5 " ] && ok "BUILD_BRAND_DIR=brand/k5 → K2_BRAND_DIR=brand/k5 (every crate builds K5)" || bad "dir" "$rc [$out]"
benv "$HERE" BUILD_BRAND_DIR=brand/k5 BUILD_BRAND_TREE="$K5TREE"
[ "$rc" = 0 ] && [ "$out" = "brand/k5 k5 brand/k5 $K5TREE" ] && ok "with BUILD_BRAND_TREE = the folder's tree at HEAD: accepted, recorded" || bad "tree" "$rc [$out]"
benv "$HERE" BUILD_BRAND_DIR=brand/k5 BUILD_BRAND_TREE="$(git -C "$HERE" rev-parse HEAD:brand/k2)"
[ "$rc" != 0 ] && [[ "$out" == *"not the tagged brand folder"* ]] && ok "a BUILD_BRAND_TREE that differs from the folder here: refused" || bad "tree differs" "$rc [$out]"
benv "$HERE" BUILD_BRAND_TREE="$K5TREE"
[ "$rc" != 0 ] && [[ "$out" == *"BUILD_BRAND_TREE without BUILD_BRAND_DIR"* ]] && ok "a tree without a folder: refused" || bad "tree alone" "$rc [$out]"
for d in ../etc brand/../brand/k5 brand/nope /abs/brand/k5 brand/K5; do
    benv "$HERE" BUILD_BRAND_DIR="$d"
    [ "$rc" != 0 ] && [[ "$out" == *"not one of this repo's brand folders"* ]] || bad "dir $d" "$rc [$out]"
done
ok "folders that aren't this repo's brand/<id>: refused (../etc, brand/.., brand/nope, absolute, upper case)"
benv "$HERE" BUILD_BRAND_DIR=brand/k5 K2_BRAND_DIR=brand/xy
[ "$rc" != 0 ] && [[ "$out" == *"pick one"* ]] && ok "BUILD_BRAND_DIR beside a different K2_BRAND_DIR: refused" || bad "conflict" "$rc [$out]"
benv "$HERE" K2_BRAND_DIR=brand/k5
[ "$rc" = 0 ] && [ "$out" = "brand/k5 k5 brand/k5 " ] && ok "a by-hand K2_BRAND_DIR is kept" || bad "by hand" "$rc [$out]"
# A checkout without git (the fallback): the folder hashed by git-tree-hash.py.
mkdir -p "$T/nogit/brand" "$T/nogit/scripts/lib"
cp -R "$HERE/brand/k5" "$T/nogit/brand/"
cp "$HERE/scripts/lib/git-tree-hash.py" "$T/nogit/scripts/lib/"
benv "$T/nogit" BUILD_BRAND_DIR=brand/k5 BUILD_BRAND_TREE="$K5TREE"
[ "$rc" = 0 ] && [ "$out" = "brand/k5 k5 brand/k5 $K5TREE" ] && ok "no git in the checkout: the folder's id from git-tree-hash.py, accepted" || bad "no git" "$rc [$out]"
printf 'x\n' >> "$T/nogit/brand/k5/brand.toml"
benv "$T/nogit" BUILD_BRAND_DIR=brand/k5 BUILD_BRAND_TREE="$K5TREE"
[ "$rc" != 0 ] && [[ "$out" == *"not the tagged brand folder"* ]] && ok "no git, an edited brand.toml: refused" || bad "no git edited" "$rc [$out]"

echo "== build-linux-bins.sh and build-linux-app.sh honour BUILD_BRAND_DIR (wiring; cargo runs on K2 Compute) =="
B="$HERE/scripts/ci/build-linux-bins.sh"
python3 -I - "$B" "$HERE/scripts/ci/build-linux-app.sh" <<'PY' && ok "build-linux-bins.sh maps the brand before any cargo build, checks all five binaries for its mark before their sha256 files, records it in build-info.json; build-linux-app.sh shares the mapping and checks each package" || bad "bins wiring" ""
import sys
s = open(sys.argv[1]).read()
env = s.index('k2_ci_brand_env "$ROOT" || exit 1')
assert s.index('source "$ROOT/scripts/ci/brand-env.sh"') < env
assert env < s.index("cargo build --release"), "brand after a build"
assert env < s.index("k2_ptyd_build_for_embed"), "brand after the embed builds"
chk = s.index('python3 -I scripts/brand/check-brand-mark.py --brand "$K2CB_BRAND_ID"')
blk = s[chk:chk + 400]
for v in ("$DAEMON", "$NODE", "$HELPER", "$ENGINE", "$K5CLI"):
    assert '"$OUT/%s"' % v in blk, v
assert chk < s.index('sha256sum "$f" > "$f.sha256"')
assert '"brand": {"id": os.environ["K2_BI_BRAND_ID"]' in s
a = open(sys.argv[2]).read()
assert 'k2_ci_brand_env "$ROOT" || exit 1' in a and 'BUILD_BRAND_DIR=$BUILD_BRAND_DIR is not one' not in a
assert 'check-brand-mark.py" --brand "$K2LN_BRAND_ID" --tree "$r"' in a
PY

echo "== compute-release.sh: every job gets the brand =="
R="$T/repo"; mkdir -p "$R"; git -C "$R" init -q
mkdir -p "$R/brand/k5"; cp "$HERE/brand/k5/brand.toml" "$R/brand/k5/"
git -C "$R" add -A; git -C "$R" -c user.email=t@t -c user.name=t commit -q -m brand
RC="$(git -C "$R" rev-parse HEAD)"; RT="$(git -C "$R" rev-parse HEAD:brand/k5)"
cr() { rc=0; out="$(cd "$R" && env "$@" bash -c 'source "$1"; K2CR_COMMIT="$2" k2cr_brand_args' _ "$HERE/scripts/lib/compute-release.sh" "$RC" 2>&1)" || rc=$?; }
cr K2_BRAND_DIR=brand/k5
[ "$rc" = 0 ] && [ "$out" = "$(printf -- '--env\nBUILD_BRAND_DIR=brand/k5\n--env\nBUILD_BRAND_TREE=%s' "$RT")" ] \
    && ok "brand/k5: --env BUILD_BRAND_DIR=brand/k5 --env BUILD_BRAND_TREE=<its tree at the release commit>" || bad "brand args" "$rc [$out]"
cr K2_BRAND_DIR="$R/brand/k5/"
[ "$rc" = 0 ] && [[ "$out" == *"BUILD_BRAND_DIR=brand/k5"* ]] && ok "an absolute K2_BRAND_DIR inside the checkout: made relative" || bad "abs args" "$rc [$out]"
cr K2_BRAND_DIR=brand/k2
[ "$rc" = 0 ] && [ -z "$out" ] && ok "brand k2: nothing (its jobs exactly as before)" || bad "k2 args" "$rc [$out]"
cr K2_BRAND_DIR=brand/xy
[ "$rc" != 0 ] && [[ "$out" == *"brand/xy is not a folder at"* ]] && ok "a brand folder the release commit doesn't have: refused, nothing submitted" || bad "missing args" "$rc [$out]"
cr K2_BRAND_DIR=/elsewhere/brand/k5
[ "$rc" != 0 ] && [[ "$out" == *"one of this repo's brand folders"* ]] && ok "a brand folder outside the checkout: refused" || bad "outside" "$rc [$out]"
python3 -I - "$HERE/scripts/lib/compute-release.sh" <<'PY' && ok "k2cr_submit adds the brand to every job (no linux-app-only case left)" || bad "submit wiring" ""
import sys
s = open(sys.argv[1]).read()
sub = s[s.index("k2cr_submit() {"):s.index("\n}\n", s.index("k2cr_submit() {"))]
assert 'brand_out="$(k2cr_brand_args)" || {' in sub
assert '[ "$kind" = linux-app ] && args+=(--env "BUILD_BRAND_DIR' not in sub
PY

echo "== k2cr_pins_report: every unpinned release node, with its root ceremony =="
pins() { rc=0; out="$(env K2_COMPUTE_ARM=compute bash -c 'source "$1"; k2cr_pins_report "$2"' _ "$HERE/scripts/lib/compute-release.sh" "$1" 2>&1)" || rc=$?; }
pins '{"controller": "3360f8ba", "nodes": []}'
[ "$rc" = 1 ] && [[ "$out" == *"has NOT pinned 4 release node(s): k2n7-vin (L1), k2n9-vin (V1), k2n10-vin (L2), k2n12-vin (V2)"* ]] \
    && [[ "$out" == *'sudo /usr/local/libexec/k2sign/k2sign-admin pin-compute-node k2n7-vin "$HOME/k2-pins/k2n7-vin.pem" <k2n7-vin'"'"'s node_fp>'* ]] \
    && [[ "$out" == *"/var/lib/k2node/run/status.json"* ]] && [[ "$out" == *"compute/V2/receipt.json > ~/k2-pins/k2n12-vin.pem"* ]] \
    && ok "no node pinned: all four named at once (the aarch64 ones too), each with node_fp, pem and the pin command" || bad "pins none" "$rc $out"
pins '{"controller": "3360f8ba", "nodes": [{"name": "k2n7-vin"}, {"name": "k2n9-vin"}, {"name": "k2n10-vin"}]}'
[ "$rc" = 1 ] && [[ "$out" == *"has NOT pinned 1 release node(s): k2n12-vin (V2)"* ]] && ok "one missing: only it is named" || bad "pins one" "$rc $out"
pins '{"controller": "3360f8ba", "nodes": [{"name": "k2n7-vin"}, {"name": "k2n9-vin"}, {"name": "k2n10-vin"}, {"name": "k2n12-vin"}]}'
[ "$rc" = 0 ] && [[ "$out" == *"every release node is pinned"* ]] && ok "all pinned: says so" || bad "pins all" "$rc $out"
pins '{"controller": null, "nodes": [{"name": "k2n7-vin"}, {"name": "k2n9-vin"}, {"name": "k2n10-vin"}, {"name": "k2n12-vin"}]}'
[ "$rc" = 1 ] && [[ "$out" == *"pins no controller"* ]] && ok "no controller: named" || bad "pins ctl" "$rc $out"
python3 -I - "$HERE/scripts/release.sh" <<'PY' && ok "release.sh's pre-flight prints it before any build, for the nodes the run asked for" || bad "pins wiring" ""
import sys
s = open(sys.argv[1]).read()
pf = s[s.index("k2_linux_builds_preflight() {"):]
pf = pf[:pf.index("\n}\n")]
call = pf.index('K2_COMPUTE_ARM="$_arm_asked" k2cr_pins_report "$_pins" || true')
assert pf.index('local _arm_asked="$K2_COMPUTE_ARM"') < pf.index("k2_compute_ready x86_64") < call
PY

echo "== release.sh: the gates before the update key signs and before the tag =="
python3 -I - "$HERE/scripts/release.sh" <<'PY' && ok "the brand is decided in the pre-flight (before any compute job or Mac build); Step 5 checks the app (--app) before the tarball is made and signed; Step 9a checks the apps, standalone macOS daemons and k2-node, and every staged Linux binary, before Step 8.9 tags; the signer pre-flight wants the brand folder" || bad "release wiring" ""
import sys
s = open(sys.argv[1]).read()
s5 = s.index('echo "Step 5: Creating update bundle..."')
g5 = s.index('k2bm_check_app "$K2BM_BRAND" "${K2RN_APP}" "target/release/bundle/macos/${K2RN_APP}"', s5)
pre = s.index('K2BM_PREFLIGHT_BRAND="$(k2bm_release_brand "$VERSION")"')
assert s.index("k2rn_release_check || exit 1") < pre < s.index("k2_linux_builds_preflight\n") < s5, "the brand is decided before any build"
assert pre < s.index('echo "Step 0.5: Pre-flight gates')
assert g5 < s.index('COPYFILE_DISABLE=1 tar -czf "target/release/bundle/macos/${K2RN_APP_TARBALL}"', s5)
fn = s.index("k2_brand_mark_gate() {")
call = s.index("if ! k2_brand_mark_gate; then")
assert fn < call < s.index('echo "Step 8.9: Committing version bump + pushing tag ${TAG}..."')
# S1 (sign last): every k2u_sign call in release.sh runs AFTER k2_brand_mark_gate,
# VM smoke (Step 7.5), and Linux Compute collect (Step 7.9c).
first_sign = s.index('k2u_sign ')
assert s.index('vm-newuser-pair-smoke.sh') < s.index('\nk2_shadow_collect\n') < call < first_sign < s.index('echo "Step 8.9: Committing version bump + pushing tag ${TAG}..."'), (
    "S1: all pre-tag k2u_sign calls must run after VM smoke, Linux collect, and k2_brand_mark_gate"
)
body = s[fn:call]
for n in ("k2-daemon-linux-aarch64", "k5-cli-linux-x86_64", "k2-node-linux-aarch64", "k2-root-helper-linux-x86_64",
          "k2-app-engine-linux-aarch64", "${MAC_ASSET}", "${NODE_MAC_ASSET}", "${MAC_X64_ASSET}", "${NODE_MAC_X64_ASSET}", "k2_intel_app"):
    assert n in body, n
assert 'k2bm_release_gate "$brand" "${apps[@]}" -- "${files[@]}"' in body
assert 'bad.append("the signing user doesn\'t take compute builds of %s' in s
PY

echo "== the sign-* scripts check the mark before they sign =="
python3 -I - "$HERE" <<'PY' && ok "sign-daemon (daemon, k5-cli, engine), sign-root-helper, sign-k2-node and sign-app-engine: k2bm_check before the first signature" || bad "sign wiring" ""
import sys
root = sys.argv[1]
M = '| minisign -S -s "$KEY"'
for f, sign in (("sign-root-helper.sh", M), ("sign-k2-node.sh", M), ("sign-app-engine.sh", M),
                ("sign-daemon.sh", 'K2U_SIGN_VIA="$VIA" k2u_sign u1')):
    s = open(root + "/scripts/" + f).read()
    assert 'source "$ROOT/scripts/lib/brand-mark-gate.sh"' in s, f
    assert 'BRAND="$(k2bm_release_brand "$VERSION")"' in s, f
    assert s.index('k2bm_check "$BRAND"') < s.index(sign), f
PY

echo "== sign-root-helper.sh: a K5 release's helpers carry K5_BRAND_MARK=k5 =="
command -v minisign >/dev/null 2>&1 || { bad "minisign is required (brew install minisign)" ""; echo "brand-mark-gate: $pass passed, $fails failed"; exit 1; }
W="$T/rh-run"; mkdir -p "$W/shims" "$W/rel" "$W/up" "$W/key"
minisign -G -W -p "$W/key/k.pub" -s "$W/key/k.key" >/dev/null
printf 'pub const RELEASE_KEYS: &[TrustedKey] = &[\n    TrustedKey { role: "primary", key_id: "X", public_key_b64: "%s" },\n];\n' "$(sed -n 2p "$W/key/k.pub")" > "$W/keys.rs"
printf '#!/bin/sh\ntrap "" PIPE\necho "dummy-password" 2>/dev/null\nexit 0\n' > "$W/shims/security"
cat > "$W/shims/gh" <<EOF
#!/usr/bin/env bash
set -euo pipefail
[ "\$1" = release ] || exit 2
case "\$2" in
view) ls "$W/rel" ;;
download) shift 3; dir=""; pats=()
    while [ \$# -gt 0 ]; do case "\$1" in -R) shift 2 ;; -p) pats+=("\$2"); shift 2 ;; -D) dir="\$2"; shift 2 ;; *) shift ;; esac; done
    for p in "\${pats[@]}"; do cp "$W/rel/\$p" "\$dir/\$p"; done ;;
upload) shift 3
    while [ \$# -gt 0 ]; do case "\$1" in -R) shift 2 ;; --clobber) shift ;; *) cp "\$1" "$W/up/"; shift ;; esac; done ;;
*) exit 2 ;;
esac
EOF
chmod +x "$W/shims"/*
helper() { # <arch> <version> <mark|none>
    local a="$2" v="$1" m="$3" f="$W/rel/k2-root-helper-linux-$2"
    python3 -I - "$f" "$a" "$v" "$m" <<'PY'
import os, struct, sys
out, arch, version, mark = sys.argv[1:5]
h = bytearray(64); h[0:4] = b"\x7fELF"; h[4] = 2; h[5] = 1; h[6] = 1
struct.pack_into("<H", h, 18, {"x86_64": 62, "aarch64": 183}[arch])
body = bytes(h) + os.urandom(512).replace(b"K", b"x") + b"\0K2_ROOT_HELPER_BUILD v=%s proto=10 arch=%s;\0" % (version.encode(), arch.encode())
if mark != "none":
    m = b"K5_BRAND_MARK=" + mark.encode()
    body += m + b"\0" * (32 - len(m))
open(out, "wb").write(body)
PY
    (cd "$W/rel" && shasum -a 256 "k2-root-helper-linux-$a" > "k2-root-helper-linux-$a.sha256")
}
rhsign() { rc=0; out="$(env PATH="$W/shims:$PATH" K2_ROOT_HELPER_KEY="$W/key/k.key" K2_ROOT_HELPER_PUB="$W/key/k.pub" \
    K2_RELEASE_KEYS_RS="$W/keys.rs" K2_SIGN_WAIT_MIN=0 "$@" bash "$HERE/scripts/sign-root-helper.sh" 0.47.3 2>&1)" || rc=$?; }
helper 0.47.3 x86_64 k5; helper 0.47.3 aarch64 k5
rhsign K2_BRAND_DIR=brand/k5
[ "$rc" = 0 ] && [ -s "$W/up/k2-root-helper-linux-x86_64.sig" ] && [ -s "$W/up/k2-root-helper-linux-aarch64.sig" ] \
    && minisign -V -m "$W/rel/k2-root-helper-linux-aarch64" -p "$W/key/k.pub" -x "$W/up/k2-root-helper-linux-aarch64.sig" -Q >/dev/null \
    && ok "K5_BRAND_MARK=k5 helpers in a k5 release: both signed, the signatures verify" || bad "rh k5" "$rc $out"
rm -f "$W/up"/*
helper 0.47.3 aarch64 k2
rhsign K2_BRAND_DIR=brand/k5
[ "$rc" != 0 ] && [[ "$out" == *"k2-root-helper-linux-aarch64: found K5_BRAND_MARK=k2, a k2 build (want K5_BRAND_MARK=k5)"* ]] \
    && [[ "$out" == *"is not a k5 build (above) — not signing"* ]] && [ ! -e "$W/up/k2-root-helper-linux-aarch64.sig" ] \
    && ok "a K2-marked helper (what 0.47.0-0.47.2 shipped) in a k5 release: refused, not signed" || bad "rh k2" "$rc $out"
rm -f "$W/up"/*
helper 0.47.3 aarch64 k5
rhsign
[ "$rc" != 0 ] && [[ "$out" == *"run it with K2_BRAND_DIR=brand/k5"* ]] && [ -z "$(ls "$W/up")" ] \
    && ok "0.47.3 signed without K2_BRAND_DIR: refused before anything is signed" || bad "rh no brand" "$rc $out"

echo "== the GitHub Linux workflows =="
python3 -I - "$HERE/.github/workflows" <<'PY' && ok "daemon-binaries.yml: 0.47.0+ builds as brand/k5 and checks all five binaries' marks before attesting and uploading; app-linux.yml refuses 0.47.0+ (K5 is built on compute); arch-package.yml checks its package" || bad "workflows" ""
import sys
d = sys.argv[1]
s = open(d + "/daemon-binaries.yml").read()
b = s.index("- name: Release brand")
assert 'echo "K2_BRAND_DIR=brand/k5" >> "$GITHUB_ENV"' in s[b:b + 1500]
assert "v >= (0, 47, 0)" in s[b:b + 1500]
assert b < s.index("cargo build --release")
chk = s.index('python3 -I scripts/brand/check-brand-mark.py --brand "$RELEASE_BRAND_ID"')
for k in ("matrix.asset", "matrix.node_asset", "matrix.root_asset", "matrix.engine_asset", "matrix.cli_asset"):
    assert k in s[chk:chk + 400], k
assert chk < s.index("- name: Attest daemon build provenance") < s.index("- name: Upload to release")
assert "if: github.event_name != 'push' || vars.LINUX_BUILDS != 'compute-all'" in s or "vars.LINUX_BUILDS != 'compute-all'" in s
a = open(d + "/app-linux.yml").read()
assert "never by this K2 fallback" in a and "exit 1" in a
assert "python3 -c " not in s, "daemon-binaries.yml runs python3 -I -c"
p = open(d + "/arch-package.yml").read()
assert 'check-brand-mark.py --brand "$K2LN_BRAND_ID" --tree "$PKX"' in p
assert p.index("export K2_BRAND_DIR=brand/k5") < p.index('check-brand-mark.py --brand "$K2LN_BRAND_ID"')
PY

echo ""
echo "brand-mark-gate: $pass passed, $fails failed"
[ "$fails" -eq 0 ]
