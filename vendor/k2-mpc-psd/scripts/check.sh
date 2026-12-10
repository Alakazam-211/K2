#!/bin/sh
# Repo checks: every test target accounted for, formatting (with each crate's own config; the
# vendored crate keeps upstream's), lints, tests, the doc examples, licences, no internal hostnames.
# The public corpus tests are #[ignore]d here (scripts/public-corpus.sh runs them), as is the
# counts-only corpus row (scripts/private-corpus.sh). The fuzz crate is checked, and built under
# the fuzzing cfg; only a release's public cut (scripts/release-cut.sh, which writes PUBLIC-CUT)
# leaves it out.
set -eu
cd "$(dirname "$0")/.."
# The fuzz crate is missing only from a public cut, which the PUBLIC-CUT marker names: missing
# without the marker fails (at its first line below), and the marker beside the fuzz crate fails
# here (a cut's marker on a tree that isn't a cut).
FUZZ=1
if [ -f PUBLIC-CUT ]; then
  if [ -f fuzz/Cargo.toml ]; then
    echo "check: PUBLIC-CUT and fuzz/Cargo.toml are both here: the marker belongs to a release cut only" >&2
    exit 1
  fi
  echo "SKIPPED: fuzz/Cargo.toml: a release cut leaves the fuzz crate out"
  FUZZ=0
fi
# every test target, feature and #[ignore] accounted for, and the scan's self-test (text only;
# CHECK_TARGETS_LANDING=1, the mode for landing a change, refuses pending rows)
sh scripts/check-targets.sh
sh scripts/test-check-targets.sh
# Our packages only: `--all` would also check the kit, a path dependency with its own formatting.
cargo fmt -p k2-mpc-psd -p photocraft-psd -- --check
[ "$FUZZ" = 0 ] || cargo fmt --manifest-path fuzz/Cargo.toml -- --check
cargo clippy -q --locked -p k2-mpc-psd --all-targets -- -D warnings
cargo clippy -q --locked -p photocraft-psd --all-targets -- -D warnings
cargo test -q --locked --workspace --all-targets
cargo test -q --locked --workspace --doc   # the doc examples: --all-targets leaves them out
# The fuzz crate's lib and targets under the fuzzing cfg, at its locked dependencies: type errors
# in code built only for fuzzing. A target dir of its own: the flags differ.
if [ "$FUZZ" = 1 ]; then
  RUSTFLAGS="--cfg fuzzing" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/fuzz-check" cargo check -q --locked --manifest-path fuzz/Cargo.toml --lib --bins
fi
sh scripts/check-licences.sh
sh scripts/oss-check.sh
sh scripts/check-private.sh
# no yanked crate in any tracked lock (cargo-deny's yanked rule; needs cargo-deny), and its self-test's plant
sh scripts/check-yanked.sh
sh scripts/test-check-yanked.sh
# no RustSec advisory in any tracked lock but the ones scripts/advisories-ignore.txt names
# (cargo-deny, every rule; needs cargo-deny and the advisory database), and its self-test's plants
sh scripts/check-advisories.sh
sh scripts/test-check-advisories.sh
sh scripts/check-labels.sh
echo "repo checks: ok"
