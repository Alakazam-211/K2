#!/bin/sh
# Repo checks: formatting, lints, the docs (no rustdoc warning), tests (the mutant rows too),
# licences and advisories at their locked versions, the licence files, no internal hostnames.
# The public corpus, saved-file and round-trip rows and the measurements are #[ignore]d here
# (scripts/public-corpus.sh, PROVENANCE.md, scripts/roundtrip.sh and scripts/measure.sh run
# them). When a change lands (CHECK_TARGETS_LANDING=1), the program's headless round trip must
# run too (scripts/roundtrip.sh, the gate's round-trip part), on the build node that holds its
# folder (BLEND_ROUNDTRIP_DIR). The fuzz crate is checked (every tag carries it): a missing one
# fails.
set -eu
cd "$(dirname "$0")/.."
# every test target, feature and #[ignore] accounted for, and the scan's self-test (text only;
# CHECK_TARGETS_LANDING=1, the mode for landing a change, refuses pending rows)
sh scripts/check-targets.sh
sh scripts/test-check-targets.sh
# the round-trip part's self-test (text and shell only: a stand-in cargo, the program never runs)
sh scripts/test-roundtrip.sh
# Our package only: `--all` would also format the kit, a path dependency with its own formatting.
cargo fmt -p k2-mpc-blend -- --check
cargo fmt --manifest-path fuzz/Cargo.toml -- --check
cargo clippy -q --locked -p k2-mpc-blend --all-targets -- -D warnings
cargo clippy -q --locked -p k2-mpc-blend --all-targets --all-features -- -D warnings
cargo clippy -q --locked --manifest-path fuzz/Cargo.toml --all-targets -- -D warnings
# the docs build with no warning, as a host builds them (default features) and with every
# feature: every rustdoc link resolves to one item, nothing public undocumented
RUSTDOCFLAGS="-D warnings" cargo doc -q --locked --no-deps -p k2-mpc-blend
RUSTDOCFLAGS="-D warnings" cargo doc -q --locked --no-deps -p k2-mpc-blend --all-features
cargo test -q --locked -p k2-mpc-blend --all-targets
# the planted bugs, each caught by its own leg
cargo test -q --locked -p k2-mpc-blend --features mutants --test mutants
# the corpus checker is its own workspace (tools/corpus-expected/Cargo.toml); it needs the fetched
# corpus to compare with crates/blend/tests/corpus/expected.tsv, so scripts/public-corpus.sh runs
# that (--check): here, its format, lints and own tests
cargo fmt --manifest-path tools/corpus-expected/Cargo.toml -- --check
cargo clippy -q --locked --manifest-path tools/corpus-expected/Cargo.toml --all-targets -- -D warnings
cargo test -q --locked --manifest-path tools/corpus-expected/Cargo.toml
sh scripts/check-licences.sh
# advisories: every locked crate against the RustSec database (cargo-deny; deny.toml)
sh scripts/check-advisories.sh
sh scripts/oss-check.sh
sh scripts/check-private.sh
# the yanked check's self-test (check-advisories.sh above denies yanked crates already): its
# control runs scripts/check-yanked.sh on a copy of the tree, its plant must be caught alone
sh scripts/test-check-yanked.sh
sh scripts/check-labels.sh
# the label check's commit-ref rule, planted in a copy of the tree (text and shell only)
sh scripts/test-check-labels.sh
# the gate's round-trip part: required when a change lands, so a landing can't skip it
if [ "${CHECK_TARGETS_LANDING:-0}" = 1 ]; then
  sh scripts/roundtrip.sh
else
  echo "round trip: not run here (it runs when a change lands: CHECK_TARGETS_LANDING=1, BLEND_ROUNDTRIP_DIR)"
fi
echo "repo checks: ok"
