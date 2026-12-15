#!/bin/sh
# Every gate the crate standard asks for before a publish, in one place:
# fmt, clippy (default and no default features), tests (both feature sets),
# docs with warnings as errors, the example, the MSRV build of the library,
# and the package's file list.
# Usage, from the repository root: sh crates/osc-5377/scripts/check-all.sh
# MSRV=0 skips the MSRV build (it needs rustup and the 1.81 toolchain).
set -eu
echo "== fmt"
cargo fmt -p osc-5377 --check
echo "== clippy"
cargo clippy -p osc-5377 --all-targets -- -D warnings
cargo clippy -p osc-5377 --all-targets --no-default-features -- -D warnings
echo "== tests"
cargo test -p osc-5377
cargo test -p osc-5377 --no-default-features
echo "== docs"
RUSTDOCFLAGS="-D warnings" cargo doc -p osc-5377 --no-deps
RUSTDOCFLAGS="-D warnings" cargo doc -p osc-5377 --no-deps --no-default-features
echo "== example"
cargo run -p osc-5377 --example host_scan
if [ "${MSRV:-1}" != 0 ]; then
    echo "== MSRV (library)"
    cargo +1.81 check -p osc-5377 --lib
    cargo +1.81 check -p osc-5377 --lib --no-default-features
fi
echo "== package"
cargo package -p osc-5377 --list --allow-dirty
echo "== every check passed"
