#!/usr/bin/env bash
# K5 Handover.app's brand mark: the test, then its bite. The bite takes
# `k2_brand::mark::keep();` out of the helper's main, runs the mark tests
# and expects them to FAIL; then the file is put back. Run on a compute
# node from a clean checkout (brand k5: K2_BRAND_DIR=$PWD/brand/k5):
#   bash scripts/test/k5-handover-mark-bite.sh
# It reports whether the built binary still carried the mark without the
# call (the linker may keep it through another reference): the source
# check fails either way.
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
main=crates/k5-handover/src/main.rs
log="$(mktemp)"; bak="$(mktemp)"
st=0

echo "== the mark tests, as built"
if cargo test -p k5-handover --test brand_mark >"$log" 2>&1; then
    echo "PASS"
else
    echo "FAIL: the mark tests fail as built"; tail -30 "$log"; st=1
fi

echo "== bite: main without k2_brand::mark::keep()"
cp "$main" "$bak"
if [ "$(grep -c '^    k2_brand::mark::keep();$' "$main")" != 1 ]; then
    echo "BITE stale: the call isn't in main once"; st=1
else
    grep -v '^    k2_brand::mark::keep();$' "$bak" > "$main"
    if cargo test -p k5-handover --test brand_mark >"$log" 2>&1; then
        echo "BITE FAILED: the mark tests still pass without the call"; st=1
    else
        echo "BITE OK: the mark tests fail without the call"
        grep -E '^test .* (ok|FAILED)$' "$log"
    fi
fi
cp "$bak" "$main"
rm -f "$bak" "$log"
exit $st
