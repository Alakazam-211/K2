#!/usr/bin/env bash
# Each brand's bundle carries its own brand's copy of the shell CLI.
#
# - scripts/brand/shell-copy.sh (the Arch package's): brand k2's copy is
#   cli/k2 byte for byte; brand k5's is `build-cli.sh --brand k5`'s (no
#   k5-bridge section, K2's feeds refused); brand xy (cli.no_bash) gets
#   none: refused, nothing written.
# - The app bundle (Mac app, its update .tar.gz, the deb and AppImage, all
#   made by `tauri build` from tauri.conf.json and the brand's overlay,
#   scripts/brand-values.mjs tauri): the resources are placed the way
#   tauri-utils places them (a list entry at its own path with `..` as
#   `_up_`; a map entry's file at its value, a glob's matches under its
#   value), after the overlay's beforeBuildCommand's first step has run.
#   The file at `_up_/cli/k2` must be the brand's copy, and every other
#   place must hold the same file as brand k2's bundle.
#
# Hermetic: a temp folder for the copies, no network, and each brand named
# here (a K2_BRAND_DIR in the caller's environment is not read). Needs node and
# python3. Loud. The k5 copy's own behaviour (it refuses K2's feeds) is
# tests/cli/k5_shell_refuses_k2_feeds.sh's.
# Run with: bash tests/packaging/brand-shell-copy.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/brand-shell-copy.XXXXXX")"
# The overlay's command writes under target/brand-shell/<id>/: this run's
# copies are removed after, and any that were there before are put back.
SAVED="$WORK/saved-brand-shell"
[ ! -d target/brand-shell ] || cp -Rp target/brand-shell "$SAVED"
cleanup() {
    rm -rf target/brand-shell
    [ ! -d "$SAVED" ] || { mkdir -p target && cp -Rp "$SAVED" target/brand-shell; }
    rm -rf "$WORK"
}
trap cleanup EXIT
STAND_IN='_k5_home_guard() { return 0; }; _k2_feed_guard() { echo "Use the k5 command'

bash scripts/build-cli.sh --check >/dev/null || { echo "cli/k2 is not current: run scripts/build-cli.sh" >&2; exit 1; }
env -u K2_BRAND_DIR bash scripts/build-cli.sh --brand k5 --out "$WORK/want-k5" >/dev/null

echo "── shell-copy.sh, per brand ──"
env -u K2_BRAND_DIR bash scripts/brand/shell-copy.sh "$WORK/copy-k2" >/dev/null
if cmp -s "$WORK/copy-k2" cli/k2; then ok "brand k2's copy is cli/k2 byte for byte"; else bad "brand k2's copy is not cli/k2"; fi
[ -x "$WORK/copy-k2" ] && ok "brand k2's copy is runnable" || bad "brand k2's copy is not runnable"
K2_BRAND_DIR=brand/k5 bash scripts/brand/shell-copy.sh "$WORK/copy-k5" >/dev/null
if cmp -s "$WORK/copy-k5" "$WORK/want-k5"; then ok "brand k5's copy is build-cli --brand k5's"; else bad "brand k5's copy is not build-cli --brand k5's"; fi
if cmp -s "$WORK/copy-k5" cli/k2; then bad "brand k5's copy is cli/k2"; else ok "brand k5's copy is not cli/k2"; fi
grep -q "^$STAND_IN" "$WORK/copy-k5" && ok "brand k5's copy refuses K2's feeds (the stand-in)" || bad "brand k5's copy has no stand-in"
grep -q '^# >>> k5-bridge' "$WORK/copy-k5" && bad "brand k5's copy has the k5-bridge section" || ok "brand k5's copy has no k5-bridge section"
grep -q "^$STAND_IN" "$WORK/copy-k2" && bad "brand k2's copy refuses K2's feeds" || ok "brand k2's copy keeps K2's feeds"
set +e
xy_err="$(K2_BRAND_DIR=brand/xy bash scripts/brand/shell-copy.sh "$WORK/copy-xy" 2>&1 >/dev/null)"
xy_rc=$?
set -e
[ "$xy_rc" = 1 ] && ok "brand xy (no_bash) is refused, exit 1" || bad "brand xy: exit $xy_rc, want 1"
[ ! -e "$WORK/copy-xy" ] && ok "brand xy: nothing written" || bad "brand xy: a copy was written"
[ "$xy_err" = "shell-copy: brand xy carries no shell CLI (cli.no_bash)" ] && ok "brand xy: one line says why" || bad "brand xy said: $xy_err"

echo "── the app bundle, per brand ──"
# The places tauri gives the resources: "<place>\t<source file>" lines,
# from tauri.conf.json merged with the brand's overlay.
places() {
    local brand="$1" overlay="$WORK/overlay-$2.json"
    if [ -n "$brand" ]; then
        env -u K2_BRAND_DIR node scripts/brand-values.mjs tauri --brand "$brand" --out "$overlay" >/dev/null
    else
        env -u K2_BRAND_DIR node scripts/brand-values.mjs tauri --out "$overlay" >/dev/null
    fi
    python3 -I - "$ROOT" "$overlay" <<'PY'
import glob, json, os, sys
root, overlay = sys.argv[1], sys.argv[2]
base = json.load(open(os.path.join(root, "src-tauri/tauri.conf.json")))
over = json.load(open(overlay))
res = over.get("bundle", {}).get("resources", base["bundle"]["resources"])
cmd = over.get("build", {}).get("beforeBuildCommand", base["build"]["beforeBuildCommand"])
print("#cmd\t" + cmd)
src = os.path.join(root, "src-tauri")
def relpath(p):
    out = []
    for c in p.split("/"):
        if c in ("", "."):
            continue
        out.append("_up_" if c == ".." else c)
    return "/".join(out)
def files(pattern):
    full = os.path.normpath(os.path.join(src, pattern))
    if "*" in pattern:
        return [(f, os.path.relpath(f, src)) for f in sorted(glob.glob(full)) if os.path.isfile(f)]
    return [(full, pattern)]
if isinstance(res, list):
    for r in res:
        for f, rel in files(r):
            print(relpath(rel) + "\t" + f)
else:
    for r, dest in res.items():
        for f, rel in files(r):
            place = relpath(dest) + "/" + os.path.basename(f) if "*" in r else relpath(dest)
            print(place + "\t" + f)
PY
}
for b in k2 k5 xy; do
    case "$b" in k2) dir="" ;; *) dir="brand/$b" ;; esac
    places "$dir" "$b" > "$WORK/places-$b"
    cmd="$(grep '^#cmd' "$WORK/places-$b" | cut -f2)"
    want_prefix="bash scripts/build-cli.sh --brand $b --out target/brand-shell/$b/k2 && "
    if [ "$b" = k5 ]; then
        case "$cmd" in "$want_prefix"*) ok "brand k5's build writes its copy first" ;; *) bad "brand k5's beforeBuildCommand: $cmd" ;; esac
        # The build's first step, as tauri runs it (from the repo root).
        env -u K2_BRAND_DIR bash -c "${want_prefix% && }" >/dev/null
    else
        case "$cmd" in *build-cli.sh*) bad "brand $b's build writes a shell copy: $cmd" ;; *) ok "brand $b's build writes no shell copy" ;; esac
    fi
    grep -v '^#cmd' "$WORK/places-$b" | sort > "$WORK/sorted-$b"
done
at() { awk -F'\t' -v p="$2" '$1 == p { print $2 }' "$WORK/sorted-$1"; }
for b in k2 k5; do
    n="$(at "$b" _up_/cli/k2 | wc -l | tr -d ' ')"
    [ "$n" = 1 ] && ok "brand $b's bundle has one file at _up_/cli/k2" || bad "brand $b's bundle has $n files at _up_/cli/k2"
done
if cmp -s "$(at k2 _up_/cli/k2)" cli/k2; then ok "brand k2's bundle carries cli/k2 byte for byte"; else bad "brand k2's bundle does not carry cli/k2"; fi
[ "$(at k2 _up_/cli/k2)" = "$ROOT/cli/k2" ] && ok "brand k2's bundle reads cli/k2 itself" || bad "brand k2's bundle reads $(at k2 _up_/cli/k2)"
k5file="$(at k5 _up_/cli/k2)"
if [ -f "$k5file" ] && cmp -s "$k5file" "$WORK/want-k5"; then ok "brand k5's bundle carries brand k5's copy"; else bad "brand k5's bundle carries ${k5file:-nothing}, not brand k5's copy"; fi
[ -z "$(at xy _up_/cli/k2)" ] && ok "brand xy's bundle carries no shell CLI" || bad "brand xy's bundle carries $(at xy _up_/cli/k2)"
# Every other place: the same file in brand k2's and brand k5's bundle.
if diff <(grep -v '^_up_/cli/k2	' "$WORK/sorted-k2") <(grep -v '^_up_/cli/k2	' "$WORK/sorted-k5") >"$WORK/rest.diff"; then
    ok "brand k5's bundle has every other file where brand k2's has it"
else
    bad "brand k5's other resources differ from brand k2's:"; sed 's/^/      | /' "$WORK/rest.diff" >&2
fi
[ "$(wc -l < "$WORK/sorted-k2" | tr -d ' ')" -gt 20 ] && ok "the bundle lists its resources ($(wc -l < "$WORK/sorted-k2" | tr -d ' '))" || bad "too few resources listed"

echo ""
echo "brand-shell-copy: $pass passed, $fail failed"
[ "$fail" = 0 ]
