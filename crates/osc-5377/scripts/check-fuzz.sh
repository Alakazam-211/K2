#!/bin/sh
# Build osc-5377's cargo-fuzz targets and run each for a while: `scanner`
# (arbitrary bytes in arbitrary reads, with liveness and gaps) and `parse`
# (arbitrary frame bodies). Needs a nightly toolchain (cargo-fuzz's
# sanitizers); installs cargo-fuzz when it is missing. SECONDS_EACH
# (default 120) sets each target's run.
# Usage, from the repository root, on Linux or macOS:
#   RUSTUP_TOOLCHAIN=nightly sh crates/osc-5377/scripts/check-fuzz.sh [target...]
set -eu
[ $# -gt 0 ] || set -- scanner parse
seconds=${SECONDS_EACH:-120}
command -v cargo-fuzz >/dev/null 2>&1 || cargo install --locked cargo-fuzz
cd crates/osc-5377/fuzz
for target in "$@"; do
    echo "== build $target"
    cargo fuzz build "$target"
done
for target in "$@"; do
    echo "== run $target for ${seconds}s"
    cargo fuzz run "$target" -- -max_total_time="$seconds" -rss_limit_mb=4096
done
echo "== every fuzz target ran clean"
