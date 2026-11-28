#!/usr/bin/env bash
# Tests for the placeholder-key refusal: scripts/brand.sh lint --ship and
# scripts/brand/check-no-placeholder-key.sh (the check scripts/brand/k5-build.sh
# runs). brand/k5's edge key is a placeholder until K2 Web sends the relays'
# keys: the plain lint passes it (a rehearsal build still lints), a build to
# ship refuses it, K5_REHEARSAL=1 passes it with one loud line, and a made-up
# program that carries the kid is refused. The bites: the same check with
# its refusal taken out lets the placeholder through, so the refusal is what
# stops it. Offline: no cargo, no network.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
CHECK="$HERE/scripts/brand/check-no-placeholder-key.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
unset K5_REHEARSAL
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }
run() { rc=0; out="$("$@" 2>&1)" || rc=$?; }

# brand/k5 holds the placeholder today (this test fails once the real keys
# land, on purpose: drop the placeholder rows then, keep the rest).
grep -q 'kid = "k5-edge-app-placeholder"' "$HERE/brand/k5/brand.toml" || die "brand/k5 no longer holds the placeholder kid"; ok

# The lint: plain passes, --ship refuses, naming the field and the kid.
run bash "$HERE/scripts/brand.sh" lint "$HERE/brand/k5"
[ "$rc" = 0 ] || die "plain lint of brand/k5: $out"; ok
run bash "$HERE/scripts/brand.sh" lint "$HERE/brand/k5" --ship
[ "$rc" = 1 ] && [[ "$out" == *"zones.edge_keys: placeholder: holds the placeholder kid 'k5-edge-app-placeholder'"* ]] \
    || die "lint --ship of brand/k5 (rc $rc): $out"; ok
for b in k2 xy; do
    run bash "$HERE/scripts/brand.sh" lint "$HERE/brand/$b" --ship
    [ "$rc" = 0 ] && [[ "$out" == *"no placeholder key"* ]] || die "lint --ship of brand/$b: $out"; ok
done
run bash "$HERE/scripts/brand.sh" lint --name q7 --ship
[ "$rc" = 2 ] || die "--ship with --name is a usage error (rc $rc): $out"; ok

# The check: brand/k5 is refused; K5_REHEARSAL=1 passes, loudly; brand/k2 passes.
run bash "$CHECK" "$HERE/brand/k5"
[ "$rc" = 1 ] && [[ "$out" == *"placeholder kid 'k5-edge-app-placeholder'"* ]] || die "check of brand/k5 (rc $rc): $out"; ok
run env K5_REHEARSAL=1 bash "$CHECK" "$HERE/brand/k5"
[ "$rc" = 0 ] && [[ "$out" == *"REHEARSAL BUILD: NOT FOR ANYONE"* ]] || die "check of brand/k5 with K5_REHEARSAL=1 (rc $rc): $out"; ok
run env K5_REHEARSAL=yes bash "$CHECK" "$HERE/brand/k5"
[ "$rc" = 1 ] || die "only K5_REHEARSAL=1 is a rehearsal (rc $rc): $out"; ok
printf 'clean\0bytes\n' > "$T/clean-bin"
printf 'x\0kid k5-edge-app-placeholder \0y\n' > "$T/k5-bin"
printf 'x\0xy-edge-app-placeholder\0y\n' > "$T/other-bin"
run bash "$CHECK" "$HERE/brand/k2" "$T/clean-bin"
[ "$rc" = 0 ] && [[ "$out" == *"1 program(s) carry no placeholder key"* ]] || die "brand/k2 and a clean program: $out"; ok
run bash "$CHECK" "$HERE/brand/k2" "$T/clean-bin" "$T/k5-bin"
[ "$rc" = 1 ] && [[ "$out" == *"$T/k5-bin carries the placeholder kid -edge-app-placeholder"* ]] || die "a program with the kid (rc $rc): $out"; ok
run bash "$CHECK" "$HERE/brand/k2" "$T/other-bin"
[ "$rc" = 1 ] || die "any *-edge-app-placeholder kid is refused (rc $rc): $out"; ok
run bash "$CHECK" "$HERE/brand/k2" "$T/missing-bin"
[ "$rc" = 2 ] || die "a missing program is a usage error (rc $rc): $out"; ok

# k5-build.sh runs the check at the start and again before it hands over
# artifacts.
[ "$(grep -c '^ *bash scripts/brand/check-no-placeholder-key.sh brand/k5' "$HERE/scripts/brand/k5-build.sh")" = 2 ] \
    || die "k5-build.sh does not run the check twice (start, packaging)"; ok

# The bites: a copy of the lint without its --ship rule, and a copy of the
# check without its program scan, each let the placeholder through.
BR="$T/bite-root"
mkdir -p "$BR/scripts/brand"
cp "$HERE/scripts/brand.sh" "$BR/scripts/brand.sh"
cp "$HERE/scripts/brand/lint.py" "$HERE/scripts/brand/check-no-placeholder-key.sh" "$BR/scripts/brand/"
for d in brand cli crates src tests templates; do [ -e "$HERE/$d" ] && ln -s "$HERE/$d" "$BR/$d"; done
python3 - "$BR/scripts/brand/lint.py" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
old = "    if ship:\n        for field, rule, why in placeholder_findings(read_doc(folder)):\n"
assert s.count(old) == 1, "the --ship rule is not where the bite looks for it"
open(p, "w").write(s.replace(old, "    if False:\n        for field, rule, why in placeholder_findings(read_doc(folder)):\n"))
PY
run bash "$BR/scripts/brand.sh" lint "$HERE/brand/k5" --ship
[ "$rc" = 0 ] || die "bite: the lint without its rule still refused (rc $rc): $out"; ok
run bash "$BR/scripts/brand/check-no-placeholder-key.sh" "$HERE/brand/k5"
[ "$rc" = 0 ] || die "bite: the check without the lint's rule still refused brand/k5 (rc $rc): $out"; ok
sed 's/^        if printf .%s\\n. "\$kid" | grep -aF -q -f - "\$bin"; then$/        if false; then/' "$CHECK" > "$BR/scripts/brand/check-no-placeholder-key.sh"
grep -q '^        if false; then$' "$BR/scripts/brand/check-no-placeholder-key.sh" || die "bite: no program scan line to take out"
run bash "$BR/scripts/brand/check-no-placeholder-key.sh" "$HERE/brand/k2" "$T/k5-bin"
[ "$rc" = 0 ] || die "bite: the check without its scan still refused the program (rc $rc): $out"; ok

echo "no-placeholder-key tests: $pass passed"
