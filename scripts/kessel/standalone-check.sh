#!/usr/bin/env bash
# Check Kessel crates on their own, the way an outside user gets them:
# copied out of this repository into a fresh workspace with no [patch]
# section (so registry crates only, vte included) and no other K5 crate.
#
#   scripts/kessel/standalone-check.sh <crate-folder>...
#       e.g. scripts/kessel/standalone-check.sh kessel-grid kessel-wire
#   scripts/kessel/standalone-check.sh --msrv <crate-folder>...
#       build and test only, on the toolchain the job runs (pin it to the
#       crates' rust-version, e.g. a compute job with --needs rust@1.85);
#       dependencies resolve to versions that support that rust-version
#   scripts/kessel/standalone-check.sh --deny <cargo-deny> <crate-folder>...
#       also run cargo-deny (advisories, licenses, bans, sources) with each
#       crate's own deny.toml on the copied tree; a listed crate without a
#       deny.toml fails. CI passes the pinned cargo-deny
#       (scripts/ci/cargo-deny.sh install).
#
# Every crate a listed crate depends on by path must be listed too. Checks,
# in order (any failure stops the run with a non-zero exit):
#   1. dependencies: no k2-* or k5-* crate in the tree (normal, build and
#      dev), and no path dependency outside the listed crates;
#   2. no product names in the crates' sources: K2_/K5_ variables, .k2/.k5
#      paths, k2_/k5_ crate paths;
#   3. cargo fmt --check;
#   4. cargo clippy --all-targets -D warnings;
#   5. cargo test (unit, integration and doc tests);
#   6. cargo doc with RUSTDOCFLAGS=-D warnings;
#   7. with --deny: cargo-deny on each crate with its own deny.toml;
#   8. cargo package --list for each crate (printed), then cargo package
#      for all of them together (each .crate builds on its own). The copies
#      drop `publish = false`, so they package as they would for publishing.
#
# Needs network access to crates.io. Writes only to a temporary folder.
set -euo pipefail

msrv=0
deny=""
while [ $# -gt 0 ]; do
    case "$1" in
        --msrv) msrv=1; shift ;;
        --deny)
            [ -n "${2:-}" ] || { echo "standalone: --deny needs the cargo-deny binary" >&2; exit 2; }
            deny="$(cd "$(dirname "$2")" && pwd)/$(basename "$2")"
            [ -x "$deny" ] || { echo "standalone: $2 is not an executable cargo-deny" >&2; exit 2; }
            shift 2 ;;
        --*) echo "standalone: unknown option $1" >&2; exit 2 ;;
        *) break ;;
    esac
done
if [ $# -eq 0 ]; then
    awk 'NR > 1 && /^set -euo/ { exit } NR > 1' "$0" >&2
    exit 2
fi

root="$(cd "$(dirname "$0")/../.." && pwd)"
# The real path: cargo prints canonical paths (on macOS /var is /private/var).
work="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/kessel-standalone.XXXXXX")" && pwd -P)"
trap 'rm -rf "$work"' EXIT
export CARGO_TARGET_DIR="$work/target"

step() { printf '\n=== standalone: %s\n' "$*"; }
fail() { printf 'standalone: FAIL: %s\n' "$*" >&2; exit 1; }

members=""
for c in "$@"; do
    case "$c" in
        kessel-*|osc-5377) ;;
        *) fail "$c is not a Kessel crate folder" ;;
    esac
    [ -f "$root/crates/$c/Cargo.toml" ] || fail "no crates/$c/Cargo.toml"
    mkdir -p "$work/ws/$c"
    # The crate's own files only (no build output).
    (cd "$root/crates/$c" && tar --exclude=./target -cf - .) | (cd "$work/ws/$c" && tar -xf -)
    # Packaged as if for publishing (the copy only).
    grep -v '^publish = false$' "$work/ws/$c/Cargo.toml" > "$work/ws/$c/Cargo.toml.tmp"
    mv "$work/ws/$c/Cargo.toml.tmp" "$work/ws/$c/Cargo.toml"
    members="$members\"$c\", "
done
# The repository's compiler with fmt and clippy (rustup installs what is
# missing), but not its extra cross targets; except for --msrv, where the
# job's toolchain, pinned to the crates' rust-version, must win.
if [ "$msrv" = 0 ]; then
    channel="$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$root/rust-toolchain.toml")"
    [ -n "$channel" ] || fail "no channel in rust-toolchain.toml"
    printf '[toolchain]\nchannel = "%s"\ncomponents = ["rustfmt", "clippy"]\nprofile = "minimal"\n' \
        "$channel" > "$work/ws/rust-toolchain.toml"
fi

# resolver 3 picks dependency versions that support the members'
# rust-version, as an outside user on that compiler would get.
cat > "$work/ws/Cargo.toml" <<EOF
[workspace]
resolver = "3"
members = [${members%, }]
EOF
cd "$work/ws"

step "dependencies"
cargo generate-lockfile --quiet
tree="$(cargo tree --workspace -e normal,build,dev --prefix none --format '{p}' | sort -u)"
if bad="$(printf '%s\n' "$tree" | grep -E '^(k2|k5)[-_]')"; then
    fail "a K5 crate in the dependency tree: $bad"
fi
# A path dependency shows its folder in {p}; only the listed crates may.
while IFS= read -r line; do
    case "$line" in
        *"($work/ws/"*) ;;
        *"(/"*) fail "a path dependency outside the listed crates: $line" ;;
    esac
done <<< "$tree"
printf '%s\n' "$tree" | grep -c . | sed 's/^/crates in the tree: /'

step "no product names in the sources"
for c in "$@"; do
    if hits="$(grep -rnE '\bK[25]_[A-Z]|\.k[25]/|\bk[25]_[a-z]|\bk[25]-(core|daemon|client|brand|ptyd)\b' "$c/src" "$c/Cargo.toml")"; then
        fail "product names in $c: $hits"
    fi
done
echo ok

if [ "$msrv" = 1 ]; then
    step "build and test on $(rustc --version)"
    cargo test --workspace --locked
    step "pass (msrv)"
    exit 0
fi

step "cargo fmt --check"
cargo fmt --all --check

step "cargo clippy --all-targets -D warnings"
cargo clippy --workspace --all-targets --locked -- -D warnings

step "cargo test"
cargo test --workspace --locked

step "cargo doc -D warnings"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked

if [ -n "$deny" ]; then
    step "cargo deny (each crate's own deny.toml)"
    for c in "$@"; do
        [ -f "$c/deny.toml" ] || fail "$c has no deny.toml"
        echo "--- $c"
        "$deny" --manifest-path "$c/Cargo.toml" --config "$work/ws/$c/deny.toml" \
            check advisories licenses bans sources
    done
fi

step "cargo package"
for c in "$@"; do
    echo "--- $c: cargo package --list"
    cargo package --list -p "$c" --allow-dirty
done
packages=()
for c in "$@"; do packages+=(-p "$c"); done
cargo package "${packages[@]}" --allow-dirty
ls -l "$CARGO_TARGET_DIR/package/"*.crate

step "pass"
