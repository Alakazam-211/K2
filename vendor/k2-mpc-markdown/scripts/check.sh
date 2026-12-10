#!/bin/sh
# Pack checks: formatting (this crate), lints, tests, licences, no yanked crate in a lock, and the engine-free rule from the kit's pack template.
# Expects k2-mpc-base checked out beside this repo.
set -eu
cd "$(dirname "$0")/.."
# every test target, feature and #[ignore] accounted for, and the scan's self-test (text only;
# CHECK_TARGETS_LANDING=1, the mode for landing a change, refuses pending rows)
sh scripts/check-targets.sh
sh scripts/test-check-targets.sh
cargo fmt -p k2-mpc-markdown -- --check   # own crate only: path deps (the kit, its vendored model) keep their own style
cargo clippy -q --locked --all-targets -- -D warnings
cargo test -q --locked --all-targets
./scripts/check-licences.sh
sh scripts/check-private.sh
# no yanked crate in any tracked lock (cargo-deny's yanked rule; needs cargo-deny), and its self-test's plant
sh scripts/check-yanked.sh
sh scripts/test-check-yanked.sh
# no RustSec advisory in any tracked lock but the ones scripts/advisories-ignore.txt names
# (cargo-deny, every rule; needs cargo-deny and the advisory database), and its self-test's plants
sh scripts/check-advisories.sh
sh scripts/test-check-advisories.sh
sh scripts/check-labels.sh
sh scripts/test-windows-names.sh
sh scripts/check-windows-names.sh
../k2-mpc-base/scripts/pack-checks/engine-free.sh .
echo "pack checks: ok"
