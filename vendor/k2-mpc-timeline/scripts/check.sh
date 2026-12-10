#!/bin/sh
# Repo checks: formatting, lints, tests (the planted bugs too), licences at their locked
# versions, the licence files, no internal hostnames, no internal labels in public text. The
# public corpus tests are #[ignore]d here: scripts/public-corpus.sh fetches the files and runs
# them. The fuzz crate is checked (every tag carries it): a missing one fails.
set -eu
cd "$(dirname "$0")/.."
# every test target, feature and #[ignore] accounted for, and the scan's self-test (text only;
# CHECK_TARGETS_LANDING=1, the mode for landing a change, refuses pending rows)
sh scripts/check-targets.sh
sh scripts/test-check-targets.sh
# Our package only: `--all` would also format the kit, a path dependency with its own formatting.
cargo fmt -p k2-mpc-timeline -- --check
cargo fmt --manifest-path fuzz/Cargo.toml -- --check
cargo clippy -q --locked -p k2-mpc-timeline --all-targets -- -D warnings
cargo clippy -q --locked -p k2-mpc-timeline --all-targets --all-features -- -D warnings
cargo clippy -q --locked --manifest-path fuzz/Cargo.toml --all-targets -- -D warnings
cargo test -q --locked -p k2-mpc-timeline --all-targets
# the planted bugs, each caught by its row
cargo test -q --locked -p k2-mpc-timeline --features mutants --test mutants
# the corpus checker is its own workspace (tools/corpus-expected/Cargo.toml); it needs the fetched
# corpus to compare with crates/timeline/tests/corpus/expected.tsv, so scripts/public-corpus.sh
# runs that (--check): here, its format, lints and own tests
cargo fmt --manifest-path tools/corpus-expected/Cargo.toml -- --check
cargo clippy -q --locked --manifest-path tools/corpus-expected/Cargo.toml --all-targets -- -D warnings
cargo test -q --locked --manifest-path tools/corpus-expected/Cargo.toml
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
