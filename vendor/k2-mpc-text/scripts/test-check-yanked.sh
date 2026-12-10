#!/bin/sh
# check-yanked.sh's self-test, on a copy of ROOT's tracked files (never ROOT itself): the copy as
# it is must pass (the control), and the plant, one lock pinned to a yanked version by cargo's own
# `cargo update --precise`, must fail with exactly that one finding (caught alone). The plant is
# the first of PLANTS (a crate and a version its registry has yanked, each a drop-in for the
# current one: no other line of the lock moves) that a tracked lock holds. The lock's diff is
# checked to be that crate's version and checksum only. The folders beside ROOT (a pack's kit at
# ../k2-mpc-base) are linked beside the copy, so its path dependencies resolve. The same file in
# the kit (tools/) and in every pack (scripts/): keep them the same. Needs cargo, cargo-deny and
# the registry's index.
#
#   test-check-yanked.sh [ROOT]       (default: the repo root, this script's folder's parent)
#
# Exit 0: the control passed and the plant was caught alone; 1 otherwise.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "${1:-$HERE/..}" && pwd)
CHECK=$HERE/check-yanked.sh
# the plants, in order: pin-project-lite 0.2.17 (the yank that reached a release); roxmltree
# 0.21.0 for a tree without the first (its dependencies are 0.21.x's, so only its lines move)
PLANTS="pin-project-lite 0.2.17
roxmltree 0.21.0"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
base=$(basename "$ROOT"); C=$T/$base
mkdir "$C"
# the copy: ROOT's tracked files as they are on disk
( cd "$ROOT" && git ls-files -z | tr '\0' '\n' | while IFS= read -r f; do [ -f "$f" ] && printf '%s\n' "$f"; done ) > "$T/files"
( cd "$ROOT" && tar -cf - -T "$T/files" ) | ( cd "$C" && tar -xf - )
for s in "$ROOT"/../*; do
  [ -d "$s" ] || continue; n=$(basename "$s"); [ "$n" = "$base" ] && continue
  ln -s "$(cd "$s" && pwd)" "$T/$n"
done
echo "test-check-yanked: copy of $(wc -l < "$T/files" | tr -d ' ') files"
fails=0
# the control: the copy as committed passes
r=0; sh "$CHECK" "$C" > "$T/control.out" 2>&1 || r=$?
sed 's/^/  [control] /' "$T/control.out"
if [ "$r" -eq 0 ] && grep -q '^check-yanked: ok (no yanked crate in ' "$T/control.out"; then
  echo "test-check-yanked: control: GREEN"
else
  echo "test-check-yanked: control: RED (exit $r, want 0)"; fails=1
fi
# the plant: the first of PLANTS a tracked lock holds (the first such lock), moved to its yanked
# version by cargo
lock=; NAME=; YANKED=
LOCKS=$(cd "$C" && find . -name Cargo.lock -type f | sed 's|^\./||' | sort)
while read -r pn pv; do
  for l in $LOCKS; do
    grep -qxF "name = \"$pn\"" "$C/$l" && { lock=$l; NAME=$pn; YANKED=$pv; break; }
  done
  [ -z "$lock" ] || break
done <<EOF
$PLANTS
EOF
if [ -z "$lock" ]; then
  echo "test-check-yanked: SETUP FAILED: no lock holds a plant crate ($(echo $PLANTS))"; exit 1
fi
cp "$C/$lock" "$T/before.lock"
r=0; cargo update -q -p "$NAME" --precise "$YANKED" --manifest-path "$C/$(dirname "$lock")/Cargo.toml" > "$T/upd.out" 2>&1 || r=$?
if [ "$r" -ne 0 ]; then
  sed 's/^/  [update] /' "$T/upd.out"; echo "test-check-yanked: SETUP FAILED: cargo update --precise $YANKED exited $r"; exit 1
fi
# the plant's diff: the crate's version and checksum lines, nothing else
diff "$T/before.lock" "$C/$lock" > "$T/lock.diff" || true
sed 's/^/  [plant diff] /' "$T/lock.diff"
changed=$(grep -c '^[<>]' "$T/lock.diff" || true)
if [ "$changed" -ne 4 ] || ! grep -qxF "> version = \"$YANKED\"" "$T/lock.diff" || [ "$(grep '^[<>]' "$T/lock.diff" | grep -vc '^[<>] \(version\|checksum\) = ')" -ne 0 ]; then
  echo "test-check-yanked: SETUP FAILED: the plant changed $changed line(s) of $lock, want its version and checksum (4)"; exit 1
fi
r=0; sh "$CHECK" "$C" > "$T/plant.out" 2>&1 || r=$?
sed 's/^/  [plant] /' "$T/plant.out"
found=$(grep -c '^check-yanked: YANKED: ' "$T/plant.out" || true)
if [ "$r" -eq 1 ] && [ "$found" -eq 1 ] && grep -qxF "check-yanked: YANKED: $lock: $NAME $YANKED" "$T/plant.out"; then
  echo "test-check-yanked: plant $NAME $YANKED in $lock: CAUGHT alone"
else
  echo "test-check-yanked: plant $NAME $YANKED in $lock: NOT CAUGHT as expected (exit $r, want 1; $found finding(s), want exactly 1)"; fails=1
fi
[ "$fails" -eq 0 ] || { echo "test-check-yanked: FAILED"; exit 1; }
echo "test-check-yanked: ok"
