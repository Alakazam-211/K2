#!/bin/sh
# The fuzz targets' seeds, generated (never committed): `sh fuzz/seeds.sh <out root>` from the repo
# root writes <out root>/<target>/ for each target it seeds. The kit's fuzz night (main-only tooling)
# runs it before fuzzing and adds the files to each target's corpus.
# The scenes come from `examples/fuzz_seeds` (the reader, writer and index targets share them),
# the triangulator's polygons from `fuzzing::triangulate_seeds`.
set -eu
OUT=${1:?usage: sh fuzz/seeds.sh <out root>}
mkdir -p "$OUT/blend_read" "$OUT/blend_write" "$OUT/blend_index" "$OUT/blend_triangulate"
cargo run -q --locked -p k2-mpc-blend --example fuzz_seeds --features testgen,fuzzing -- \
  "$OUT/blend_read" "$OUT/blend_triangulate"
cp "$OUT/blend_read"/* "$OUT/blend_write/"
cp "$OUT/blend_read"/* "$OUT/blend_index/"
