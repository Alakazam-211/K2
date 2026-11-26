# The live GNU parity check: the golden corpus's `gnu: same` cases against the real
# GNU tools (`mpc-tools gnu-parity`). Ships: tools/mpc-tools.sh tools/mpc-tools
# crates/base/tests/golden. Needs Rust (the tools binary is built here), GNU coreutils, grep,
# sed, diffutils and patch.
for t in cat head tail wc grep sed diff patch cargo; do printf '%s: ' "$t"; command -v $t || echo MISSING; done
sed --version | head -1; grep --version | head -1; diff --version | head -1; patch --version | head -1
timed gnu-parity env LC_ALL=C.UTF-8 sh tools/mpc-tools.sh gnu-parity
