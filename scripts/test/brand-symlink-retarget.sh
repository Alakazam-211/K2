#!/usr/bin/env bash
# Two-build incremental Cargo proof for symlinked K2_BRAND_DIR and brand.toml
# retargeting (including retargeting to a file with an older mtime).
#
# Reuses ONE CARGO_TARGET_DIR and ONE constant K2_BRAND_DIR selector across
# incremental builds to verify Cargo always re-runs k2-brand and
# k2-release-keys build scripts when a symlink is repointed:
#   1. Build 1: symlink -> brand/k5 (ours) -> builds & passes as k5.
#   2. Build 2: repoint symlink -> partner dir carrying K5 ceremony keys with
#      an OLDER mtime (2020-01-01) -> k2-release-keys MUST fail loudly.
#   3. Build 3: repoint symlink -> valid partner dir (copy of brand/xy) with
#      an OLDER mtime (2020-01-01) -> k2-brand & k2-release-keys rebuild and
#      pass as partner brand xy (non-ours, partner keys).
#   4. Build 4: real directory containing symlinked brand.toml -> repoint from
#      valid partner to invalid partner (older mtime) -> MUST fail loudly.
#
# Runs cargo: execute on K2 Compute (Linux) only, never on a developer Mac.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-brand-symlink-retarget.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

TARGET_DIR="${CARGO_TARGET_DIR:-$WORK/target}"
export CARGO_TARGET_DIR="$TARGET_DIR"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_INCREMENTAL=0

run_tests() {
    if command -v cargo-nextest >/dev/null 2>&1; then
        cargo nextest run --locked "$@"
    else
        cargo test --locked "$@"
    fi
}

# Prepare partner fixtures outside the repo with intentionally OLD timestamps.
mkdir -p "$WORK/bad-partner"
cp "$ROOT/brand/k5/brand.toml" "$WORK/bad-partner/brand.toml"
touch -t 202001010000 "$WORK/bad-partner/brand.toml"

cp -R "$ROOT/brand/xy" "$WORK/good-partner"
touch -t 202001010000 "$WORK/good-partner/brand.toml"

LINK="$WORK/current"
rm -f "$LINK"
ln -s "$ROOT/brand/k5" "$LINK"

echo "== Build 1: K2_BRAND_DIR=$LINK -> brand/k5 =="
K2_BRAND_DIR="$LINK" run_tests -p k2-brand -p k2-release-keys

echo "== Build 2: repoint $LINK -> bad-partner (older mtime, ceremony keys) =="
rm -f "$LINK"
ln -s "$WORK/bad-partner" "$LINK"
if K2_BRAND_DIR="$LINK" cargo check --locked -p k2-release-keys >"$WORK/build2.log" 2>&1; then
    echo "FAIL: Build 2 unexpectedly succeeded with stale k5 updater keys!" >&2
    cat "$WORK/build2.log" >&2
    exit 1
fi
if ! grep -q "carries the ceremony's update key" "$WORK/build2.log"; then
    echo "FAIL: Build 2 failed for an unexpected reason:" >&2
    cat "$WORK/build2.log" >&2
    exit 1
fi
echo "PASS: Build 2 re-evaluated build.rs and refused ceremony keys in external partner dir"

echo "== Build 3: repoint $LINK -> good-partner (older mtime, valid partner xy) =="
rm -f "$LINK"
ln -s "$WORK/good-partner" "$LINK"
K2_BRAND_DIR="$LINK" run_tests -p k2-brand -p k2-release-keys
# Confirm the generated OUT_DIR/brand.rs actually switched to partner id "xy".
latest_brand_rs="$(find "$TARGET_DIR/debug/build" -path '*/k2-brand-*/out/brand.rs' -print0 \
    | xargs -0 ls -t 2>/dev/null | head -n 1)"
if [ -z "$latest_brand_rs" ] || ! grep -q 'pub const BRAND_ID: &str = "xy";' "$latest_brand_rs"; then
    echo "FAIL: Build 3 did not update OUT_DIR/brand.rs to partner brand xy ($latest_brand_rs)" >&2
    exit 1
fi
echo "PASS: Build 3 re-evaluated build.rs and switched compiled brand to xy ($latest_brand_rs)"

echo "== Build 4: real dir with symlinked brand.toml repointed to older-mtime bad-partner =="
REAL_DIR="$WORK/real-brand-dir"
mkdir -p "$REAL_DIR"
ln -sfn "$WORK/good-partner/brand.toml" "$REAL_DIR/brand.toml"
ln -sfn "$WORK/good-partner/assets" "$REAL_DIR/assets"
K2_BRAND_DIR="$REAL_DIR" cargo check --locked -p k2-brand -p k2-release-keys

rm -f "$REAL_DIR/brand.toml"
ln -s "$WORK/bad-partner/brand.toml" "$REAL_DIR/brand.toml"
if K2_BRAND_DIR="$REAL_DIR" cargo check --locked -p k2-release-keys >"$WORK/build4.log" 2>&1; then
    echo "FAIL: Build 4 unexpectedly succeeded after retargeting symlinked brand.toml!" >&2
    cat "$WORK/build4.log" >&2
    exit 1
fi
if ! grep -q "carries the ceremony's update key" "$WORK/build4.log"; then
    echo "FAIL: Build 4 failed for an unexpected reason:" >&2
    cat "$WORK/build4.log" >&2
    exit 1
fi
echo "PASS: Build 4 re-evaluated build.rs after symlinked brand.toml retarget"

echo "BRAND_SYMLINK_RETARGET=PASS"
