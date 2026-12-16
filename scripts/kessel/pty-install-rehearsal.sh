#!/bin/bash
# kessel-pty's external install rehearsal: what someone outside this
# repository gets from the packaged crate.
#
#   scripts/kessel/pty-install-rehearsal.sh
#
# 1. `cargo package --list` for kessel-pty, checked against what the
#    package may hold (sources, examples, README, CHANGELOG, licences,
#    Cargo.toml/lock; no tests, fixtures or scripts).
# 2. `cargo package` (the manifest's `publish = false` is lifted in a copy
#    for this step only; the crate is not published here), and the .crate
#    unpacked in a temp dir.
# 3. `cargo install --path <unpacked> --locked`: the host binary as a user
#    installs it.
# 4. A fresh consumer crate outside the workspace depends on the unpacked
#    package by path, copies the package's own examples (the restart proof
#    and the typed client) as its programs, and runs them against the
#    installed `kessel-ptyd`: a controller killed and replaced resumes the
#    same child at its offset, a wrapped ring is an exact gap, an in-place
#    upgrade keeps the child, a lost host is reported as lost.
#
# Needs only cargo and a network for crates.io dependencies. Reads this
# checkout, writes only its temp dir. Linux and macOS.
set -euo pipefail
cd "$(dirname "$0")/../.."
root="$PWD"
work="$(mktemp -d "${TMPDIR:-/tmp}/kpty-rehearsal-XXXXXX")"
trap 'rm -rf "$work"' EXIT

# Package from a copy of the crate (this checkout is never edited): the
# copy is its own workspace with the repository's lock, and `publish =
# false` lifted for this step only.
crate="$work/crate"
cp -R "$root/crates/kessel-pty" "$crate"
rm -rf "$crate/target"
cp "$root/Cargo.lock" "$crate/Cargo.lock"
printf '\n[workspace]\n' >> "$crate/Cargo.toml"
sed -i.bak 's/^publish = false$/publish = true/' "$crate/Cargo.toml" && rm -f "$crate/Cargo.toml.bak"
version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' "$crate/Cargo.toml" | head -1)
export CARGO_TARGET_DIR="$work/package-target"

echo "== kessel-pty $version: package list"
cargo package --manifest-path "$crate/Cargo.toml" --list --allow-dirty | sort > "$work/list"
cat "$work/list"
bad=$(grep -v -E '^(src/.*\.rs|examples/.*\.rs|Cargo\.toml|Cargo\.toml\.orig|Cargo\.lock|README\.md|CHANGELOG\.md|LICENSE-APACHE|LICENSE-MIT|\.cargo_vcs_info\.json)$' "$work/list" || true)
[ -z "$bad" ] || { echo "FAIL: files that don't belong in the package:" >&2; echo "$bad" >&2; exit 1; }
for need in README.md CHANGELOG.md LICENSE-APACHE LICENSE-MIT src/lib.rs src/main.rs examples/restart.rs examples/typed.rs; do
    grep -qx "$need" "$work/list" || { echo "FAIL: the package lacks $need" >&2; exit 1; }
done

echo "== package"
cargo package --manifest-path "$crate/Cargo.toml" --allow-dirty --no-verify
pkgfile="$CARGO_TARGET_DIR/package/kessel-pty-$version.crate"
mkdir -p "$work/pkg"
tar -xzf "$pkgfile" -C "$work/pkg"
pkg="$work/pkg/kessel-pty-$version"
echo "   $(du -k "$pkgfile" | cut -f1) KiB, $(tar -tzf "$pkgfile" | wc -l | tr -d ' ') files"

echo "== cargo install from the package"
locked=()
[ -f "$pkg/Cargo.lock" ] && locked=(--locked)
# A debug build, as the proof's tests use (the host is the same code).
CARGO_TARGET_DIR="$work/install-target" cargo install --path "$pkg" --root "$work/inst" --debug ${locked[@]+"${locked[@]}"}
host="$work/inst/bin/kessel-ptyd"
"$host" --version
env -i "$host" --help > /dev/null

echo "== a consumer crate outside the workspace"
mkdir -p "$work/consumer/src/bin"
cat > "$work/consumer/Cargo.toml" <<TOML
[package]
name = "kpty-consumer"
version = "0.0.0"
edition = "2021"
publish = false

[dependencies]
kessel-pty = { path = "$pkg" }

[workspace]
TOML
cp "$pkg/examples/restart.rs" "$work/consumer/src/bin/restart.rs"
cp "$pkg/examples/typed.rs" "$work/consumer/src/bin/typed.rs"
[ -f "$pkg/Cargo.lock" ] && cp "$pkg/Cargo.lock" "$work/consumer/Cargo.lock"
export CARGO_TARGET_DIR="$work/consumer-target"
cargo build --manifest-path "$work/consumer/Cargo.toml" --bins
echo "-- the restart proof, from the package, against the installed host"
"$CARGO_TARGET_DIR/debug/restart" "$host"
echo "-- the typed client, from the package, against the installed host"
"$CARGO_TARGET_DIR/debug/typed" "$host"
echo "== ok: kessel-pty $version installs and runs from its package"
