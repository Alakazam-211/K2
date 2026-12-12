#!/bin/sh
# Repo checks: formatting (the fuzz crate too), lints (the mutants feature too), tests (unit,
# read, index, session, pass-through, refusals, carry, merge, structure, verbs, the merge matrix,
# doc), the mutants, the licence gate at the locks' exact versions, the licence files,
# and no internal hostnames. Run on a build node, with the package layer (k2-mpc-ooxml) and the
# kit (k2-mpc-base) checked out beside this repo; only a release's public cut (scripts/release-cut.sh,
# which writes PUBLIC-CUT) leaves the fuzz crate out. The rust_xlsxwriter corpus test runs only with
# XLSX_XLSXWRITER_CORPUS set (scripts/fetch-corpus.sh fetches it).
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
# Our package only: `--all` would also check the path dependencies, which keep their own formatting.
cargo fmt -p k2-mpc-xlsx -- --check
[ "$FUZZ" = 0 ] || cargo fmt --manifest-path fuzz/Cargo.toml -- --check
cargo clippy -q --locked -p k2-mpc-xlsx --all-targets -- -D warnings
cargo clippy -q --locked -p k2-mpc-xlsx --features mutants --all-targets -- -D warnings
[ "$FUZZ" = 0 ] || cargo check -q --locked --manifest-path fuzz/Cargo.toml --bins
cargo test -q --locked -p k2-mpc-xlsx --all-targets
cargo test -q --locked -p k2-mpc-xlsx --doc
cargo test -q --locked -p k2-mpc-xlsx --features mutants --test mutants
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
