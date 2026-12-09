#!/bin/sh
# The kit memory rows' large-paste case (tools/perf/src/pastemem.rs: the ceilings and their
# arithmetic), on Linux: tools/perf built in release with the native engine and its counting
# allocator (the kit's Cargo.lock copied in, as tools/perf/pair.sh copies it; cargo may add only
# the harness's own package to it: any other change fails), then
# four arms, one process each: a 1 MiB paste and a 1 MiB outside save (write --base), on a
# native doc and on a Yrs doc. A native arm whose counted peak is over its ceiling fails
# (13.25 B/char for the paste, 14.75 for the outside save); the Yrs arms print beside them. Then
# the plant: the ceiling lowered to 6.90 (under the engine's own 7.00) on the native paste must
# fail, at the ceiling and nowhere else. Run from the repo root:
#
#   sh tools/tests/paste-rows.sh
#
# The last line is `=== RESULT paste rows: GREEN|RED`; exit 0 only when GREEN.
set -u
ROOT=$(pwd)
[ -f "$ROOT/tools/perf/Cargo.toml" ] || { echo "paste-rows: run from the repo root"; exit 2; }
T=$(mktemp -d)
trap 'rm -rf "$T"; rm -f "$ROOT/tools/perf/Cargo.lock"' EXIT
RC=0
# the repo's own cargo flags (tools/perf is nested: given explicitly, as pair.sh does)
export RUSTFLAGS="--cfg k2_mpc_untrusted_wire_ack"
TD=${CARGO_TARGET_DIR:-$ROOT/target}/paste-rows
cp "$ROOT/Cargo.lock" "$ROOT/tools/perf/Cargo.lock"
(cd "$ROOT/tools/perf" && CARGO_TARGET_DIR="$TD" cargo build -q --release --features native) > "$T/build.txt" 2>&1
r=$?
echo "=== paste-rows build (release, features native, the kit's lock) rc $r"
if [ "$r" -ne 0 ]; then tail -30 "$T/build.txt"; echo "=== RESULT paste rows: RED"; exit 1; fi
# the lock cargo resolved: every package (name and version) is one the kit's lock holds, but the
# harness's own (cargo drops the kit's packages tools/perf doesn't use, so only additions count)
pairs() { awk '/^name = /{n=$3} /^version = /{if (n != "") print n, $3}' "$1" | sort -u; }
pairs "$ROOT/Cargo.lock" > "$T/kit.pairs"; pairs "$ROOT/tools/perf/Cargo.lock" > "$T/perf.pairs"
comm -13 "$T/kit.pairs" "$T/perf.pairs" > "$T/new.pairs"
if [ "$(cat "$T/new.pairs")" != '"k2-mpc-perf" "0.0.0"' ]; then
  sed 's/^/  [lock] new: /' "$T/new.pairs" | head -20
  echo "=== paste-rows: the build's lock holds a package or version the kit's doesn't (beyond the harness's own)"
  echo "=== RESULT paste rows: RED"; exit 1
fi
echo "=== paste-rows lock: $(wc -l < "$T/perf.pairs" | tr -d ' ') packages, every one in the kit's lock at its version but the harness's own"
BIN=$TD/release/k2-mpc-perf
for engine in native yrs; do
  for case in paste outside; do
    "$BIN" pastemem --engine "$engine" --case "$case" --mib 1 --work "$T/w-$engine-$case" > "$T/o" 2> "$T/e"
    r=$?
    cat "$T/o"
    sed 's/^/  [stderr] /' "$T/e" | head -5
    echo "=== paste-rows arm $engine $case rc $r"
    [ "$r" -eq 0 ] || RC=1
    if [ "$engine" = native ] && ! grep -q "^PASTEMEM-CEILING GREEN engine=native case=$case:" "$T/o"; then
      echo "=== paste-rows arm $engine $case: no ceiling line"; RC=1
    fi
  done
done
# the plant: the native paste under a ceiling of 6.90
"$BIN" pastemem --engine native --case paste --mib 1 --plant ceiling --work "$T/w-plant" > "$T/o" 2> "$T/e"
r=$?
cat "$T/o"
sed 's/^/  [stderr] /' "$T/e" | head -5
if [ "$r" -eq 1 ] && grep -q '^PASTEMEM-CEILING RED engine=native case=paste: .*over the ceiling 6.90 (plant ceiling)$' "$T/e" \
   && ! grep -q 'PASTEMEM-CEILING GREEN' "$T/o"; then
  echo "=== paste-rows plant ceiling: RED alone at the ceiling (exit 1), as it must"
else
  echo "=== paste-rows plant ceiling: NOT red at the ceiling (exit $r)"; RC=1
fi
if [ "$RC" -eq 0 ]; then echo "=== RESULT paste rows: GREEN"; else echo "=== RESULT paste rows: RED"; fi
exit "$RC"
