#!/bin/sh
# check-advisories.sh's self-test, on copies of ROOT's tracked files (never ROOT itself): the copy
# as it is must pass (the control), and each plant, on a fresh copy, must fail with exactly its
# own finding (caught alone):
#   - advised-version: one lock moved by cargo's own `cargo update --precise` to a version the
#     advisory database names (the first of PLANTS a tracked lock holds, each a drop-in for the
#     current one: the lock's diff is checked to be that crate's version and checksum only): RED,
#     naming exactly that plant's advisories, in that lock;
#   - stale-ignore: an ignore entry that matches no advisory added to the copy's ignore list: RED,
#     naming exactly that entry.
# The folders beside ROOT (a pack's kit at ../k2-mpc-base) are linked beside each copy, so its
# path dependencies resolve. The same file in the kit (tools/) and in every pack (scripts/): keep
# them the same. Needs cargo, cargo-deny, the advisory database and the registry's index.
#
#   test-check-advisories.sh [ROOT]       (default: the repo root, this script's folder's parent)
#
# Exit 0: the control passed and every plant was caught alone; 1 otherwise.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "${1:-$HERE/..}" && pwd)
REL=${HERE#"$(cd "$HERE/.." && pwd)"/}
# the plants: a crate, a version the database names, and the advisories it must name
PLANTS="serde_json 1.0.154 RUSTSEC-2026-0649 RUSTSEC-2026-0650 RUSTSEC-2026-0659"
STALE=RUSTSEC-0000-0000
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
base=$(basename "$ROOT")
( cd "$ROOT" && git ls-files -z | tr '\0' '\n' | while IFS= read -r f; do [ -f "$f" ] && printf '%s\n' "$f"; done ) > "$T/files"
# copy CASE: a fresh copy of ROOT's tracked files at $T/CASE/<base>, its siblings linked beside it
copy() {
  mkdir -p "$T/$1/$base"
  ( cd "$ROOT" && tar -cf - -T "$T/files" ) | ( cd "$T/$1/$base" && tar -xf - )
  for s in "$ROOT"/../*; do
    [ -d "$s" ] || continue; n=$(basename "$s"); [ "$n" = "$base" ] && continue
    ln -s "$(cd "$s" && pwd)" "$T/$1/$n"
  done
  C=$T/$1/$base
}
echo "test-check-advisories: copies of $(wc -l < "$T/files" | tr -d ' ') files"
fails=0
# the control: the copy as committed passes
copy control
r=0; sh "$C/$REL/check-advisories.sh" "$C" > "$T/control.out" 2>&1 || r=$?
sed 's/^/  [control] /' "$T/control.out"
if [ "$r" -eq 0 ] && grep -q '^check-advisories: ok (' "$T/control.out"; then
  echo "test-check-advisories: control: GREEN"
else
  echo "test-check-advisories: control: RED (exit $r, want 0)"; fails=1
fi
# advised-version: the first of PLANTS a tracked lock holds, in the first such lock
copy advised
lock=; NAME=; VER=; IDS=
LOCKS=$(cd "$C" && find . -name Cargo.lock -type f | sed 's|^\./||' | sort)
while read -r pn pv pids; do
  for l in $LOCKS; do
    grep -qxF "name = \"$pn\"" "$C/$l" && { lock=$l; NAME=$pn; VER=$pv; IDS=$pids; break; }
  done
  [ -z "$lock" ] || break
done <<EOF
$PLANTS
EOF
if [ -z "$lock" ]; then
  echo "test-check-advisories: SETUP FAILED: no lock holds a plant crate"; exit 1
fi
cp "$C/$lock" "$T/before.lock"
r=0; cargo update -q -p "$NAME" --precise "$VER" --manifest-path "$C/$(dirname "$lock")/Cargo.toml" > "$T/upd.out" 2>&1 || r=$?
if [ "$r" -ne 0 ]; then
  sed 's/^/  [update] /' "$T/upd.out"; echo "test-check-advisories: SETUP FAILED: cargo update --precise $VER exited $r"; exit 1
fi
diff "$T/before.lock" "$C/$lock" > "$T/lock.diff" || true
sed 's/^/  [plant diff] /' "$T/lock.diff"
changed=$(grep -c '^[<>]' "$T/lock.diff" || true)
if [ "$changed" -ne 4 ] || ! grep -qxF "> version = \"$VER\"" "$T/lock.diff" || [ "$(grep '^[<>]' "$T/lock.diff" | grep -vc '^[<>] \(version\|checksum\) = ')" -ne 0 ]; then
  echo "test-check-advisories: SETUP FAILED: the plant changed $changed line(s) of $lock, want its version and checksum (4)"; exit 1
fi
r=0; sh "$C/$REL/check-advisories.sh" "$C" > "$T/advised.out" 2>&1 || r=$?
sed 's/^/  [advised-version] /' "$T/advised.out"
grep '^check-advisories: ADVISORY: ' "$T/advised.out" | sort > "$T/got" || true
for id in $IDS; do printf 'check-advisories: ADVISORY: %s: %s (vulnerability) %s %s\n' "$lock" "$id" "$NAME" "$VER"; done | sort > "$T/want"
if [ "$r" -eq 1 ] && cmp -s "$T/got" "$T/want" && ! grep -q '^check-advisories: STALE IGNORE' "$T/advised.out"; then
  echo "test-check-advisories: plant advised-version ($NAME $VER in $lock): CAUGHT alone ($(echo $IDS))"
else
  echo "test-check-advisories: plant advised-version ($NAME $VER in $lock): NOT CAUGHT as expected (exit $r, want 1; findings:)"
  sed 's/^/    got: /' "$T/got"; sed 's/^/    want: /' "$T/want"; fails=1
fi
# stale-ignore: an entry no advisory matches
copy stale
printf '%s %s\n' "$STALE" "the self-test's plant: an entry that matches no advisory" >> "$C/$REL/advisories-ignore.txt"
r=0; sh "$C/$REL/check-advisories.sh" "$C" > "$T/stale.out" 2>&1 || r=$?
sed 's/^/  [stale-ignore] /' "$T/stale.out"
st=$(grep -c '^check-advisories: STALE IGNORE: ' "$T/stale.out" || true)
ad=$(grep -c '^check-advisories: ADVISORY: ' "$T/stale.out" || true)
if [ "$r" -eq 1 ] && [ "$st" -eq 1 ] && [ "$ad" -eq 0 ] && grep -q "^check-advisories: STALE IGNORE: $STALE " "$T/stale.out"; then
  echo "test-check-advisories: plant stale-ignore ($STALE): CAUGHT alone"
else
  echo "test-check-advisories: plant stale-ignore ($STALE): NOT CAUGHT as expected (exit $r, want 1; $st stale, want 1; $ad advisories, want 0)"; fails=1
fi
[ "$fails" -eq 0 ] || { echo "test-check-advisories: FAILED"; exit 1; }
echo "test-check-advisories: ok"
