#!/usr/bin/env bash
# audit-build-guard.sh — the RUSTSEC-2026-0620 ignore stays honest
# (scripts/ci/audit-ignores.py BUILD_GUARDS, Steward 11-30).
#
# The ignore rests on "curve25519-dalek 4.x's AVX-512 backend is never
# picked": every K2 build is stable Rust with no AVX-512 flags. These cases
# prove the check turns red when that stops being true: a nightly
# toolchain or any channel that isn't a pinned stable version (stable,
# beta), RUSTUP_TOOLCHAIN=nightly, -C target-cpu=native, an avx512 target
# feature or a nightly cfg (--cfg nightly, a build.rs's rustc-cfg=nightly)
# in any RUSTFLAGS variable, a .cargo/config(.toml), a build.rs or a
# release script, and a `cargo +nightly`.
# And the real tree passes, but goes red with RUSTFLAGS=-C target-cpu=native.
# Offline, no cargo, temp dirs only. No skips.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CHECK="$ROOT/scripts/ci/audit-ignores.py"

pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# A run with no Rust build env from the caller (a compute job or a dev shell
# may carry RUSTFLAGS=-D warnings; that is fine, but keep the cases exact).
clean_env=(env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS -u CARGO_BUILD_RUSTFLAGS -u RUSTUP_TOOLCHAIN)

R="curve25519-dalek 4.1.3 only; the AVX-512 backend is picked only in a nightly build"
ledger() { # <dir> <id> : osv/cargo/deny files that ignore <id>
    printf '[[IgnoredVulns]]\nid = "%s"\nignoreUntil = 2027-02-15T00:00:00Z\nreason = "%s"\n' "$2" "$R" > "$1/osv.toml"
    printf '[advisories]\nignore = ["%s"]\n' "$2" > "$1/audit.toml"
    printf '[advisories]\nignore = [{ id = "%s", reason = "%s" }]\n' "$2" "$R" > "$1/deny.toml"
}
tree() { # <name> : a stable, clean tree that ignores RUSTSEC-2026-0620
    local d="$tmp/$1"
    mkdir -p "$d/root/.cargo" "$d/root/crates/a" "$d/root/scripts/ci" "$d/root/.github/workflows"
    printf '[toolchain]\nchannel = "1.99.1"\n' > "$d/root/rust-toolchain.toml"
    printf '[env]\nCMAKE_POLICY_VERSION_MINIMUM = "3.5"\n' > "$d/root/.cargo/config.toml"
    printf 'fn main() { println!("cargo:rerun-if-changed=build.rs"); }\n' > "$d/root/crates/a/build.rs"
    printf '#!/usr/bin/env bash\ncargo build --release\n' > "$d/root/scripts/release.sh"
    ledger "$d" RUSTSEC-2026-0620
    echo "$d"
}
run() { # <dir> [env assignments...] : the check on <dir>'s tree
    local d="$1"; shift
    "${clean_env[@]}" "$@" python3 "$CHECK" check --today 2026-11-30 \
        --osv "$d/osv.toml" --cargo "$d/audit.toml" --deny "$d/deny.toml" --root "$d/root" 2>&1
}
green() { local name="$1"; shift; local rc=0 out; out="$(run "$@")" || rc=$?
    [ "$rc" = 0 ] && pass "$name" || fail "$name" "rc=$rc $out"; }
red() { local name="$1" want="$2"; shift 2; local rc=0 out; out="$(run "$@")" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"RUSTSEC-2026-0620 is allowed because"* ]] && [[ "$out" == *"$want"* ]] \
        && pass "$name turns it red" || fail "$name not red" "rc=$rc want=$want $out"; }

echo "a clean tree:"
d="$(tree clean)"; green "stable, no AVX-512 flags passes" "$d"
green "RUSTFLAGS=-D warnings (the checks' own) passes" "$d" RUSTFLAGS="-D warnings"

echo "the bites:"
d="$(tree nightly)"; printf '[toolchain]\nchannel = "nightly-2026-11-01"\n' > "$d/root/rust-toolchain.toml"
red "rust-toolchain.toml channel nightly" "channel 'nightly-2026-11-01' is nightly" "$d"
d="$(tree stable)"; printf '[toolchain]\nchannel = "stable"\n' > "$d/root/rust-toolchain.toml"
red "rust-toolchain.toml channel stable (not pinned)" "channel 'stable' is not a pinned stable version" "$d"
d="$(tree beta)"; printf '[toolchain]\nchannel = "beta"\n' > "$d/root/rust-toolchain.toml"
red "rust-toolchain.toml channel beta" "channel 'beta' is not a pinned stable version" "$d"
d="$(tree legacy)"; rm "$d/root/rust-toolchain.toml"; echo nightly > "$d/root/rust-toolchain"
red "a legacy rust-toolchain naming nightly" "rust-toolchain: names nightly" "$d"
d="$(tree clean)"
red "RUSTUP_TOOLCHAIN=nightly" "RUSTUP_TOOLCHAIN='nightly' is nightly" "$d" RUSTUP_TOOLCHAIN=nightly
red "RUSTFLAGS=-C target-cpu=native" "RUSTFLAGS names target-cpu=native" "$d" RUSTFLAGS="-C target-cpu=native"
red "CARGO_ENCODED_RUSTFLAGS with +avx512f" "CARGO_ENCODED_RUSTFLAGS names avx512" "$d" CARGO_ENCODED_RUSTFLAGS="$(printf -- '-C\037target-feature=+avx512f')"
red "CARGO_TARGET_<triple>_RUSTFLAGS forcing the backend" "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS names curve25519_dalek_backend" "$d" \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS='--cfg curve25519_dalek_backend="unstable_avx512"'
red "RUSTFLAGS=--cfg nightly" "RUSTFLAGS names --cfg nightly" "$d" RUSTFLAGS="--cfg nightly"
d="$(tree buildnightly)"; printf 'fn main() { println!("cargo:rustc-cfg=nightly"); }\n' > "$d/root/crates/a/build.rs"
red "a build.rs setting the nightly cfg" "crates/a/build.rs:1 names --cfg nightly" "$d"
d="$(tree cfg)"; printf '[build]\nrustflags = ["-C", "target-cpu = native"]\n' >> "$d/root/.cargo/config.toml"
red ".cargo/config.toml target-cpu = native" ".cargo/config.toml:4 names target-cpu=native" "$d"
d="$(tree cfgold)"; mkdir -p "$d/root/vendor/x/.cargo"; printf '[build]\nrustflags = ["-Ctarget-feature=+avx512ifma"]\n' > "$d/root/vendor/x/.cargo/config"
red "a vendored .cargo/config with an avx512 feature" "vendor/x/.cargo/config:2 names avx512" "$d"
d="$(tree buildrs)"; printf 'fn main() { println!("cargo:rustc-cfg=curve25519_dalek_backend=\\"simd\\""); }\n' > "$d/root/crates/a/build.rs"
red "a build.rs setting curve25519_dalek_backend" "crates/a/build.rs:1 names curve25519_dalek_backend" "$d"
d="$(tree release)"; printf '#!/usr/bin/env bash\ncargo +nightly build --release\n' > "$d/root/scripts/release.sh"
red "release.sh running cargo +nightly" "scripts/release.sh:2 names +nightly" "$d"
d="$(tree ci)"; printf 'RUSTFLAGS="-C target-cpu=native" cargo build\n' > "$d/root/scripts/ci/build-linux-bins.sh"
red "a CI build script with target-cpu=native" "scripts/ci/build-linux-bins.sh:1 names target-cpu=native" "$d"
d="$(tree wf)"; printf 'env:\n  RUSTFLAGS: -C target-feature=+avx512f\n' > "$d/root/.github/workflows/release.yml"
red "a workflow with an avx512 feature" ".github/workflows/release.yml:2 names avx512" "$d"

echo "scoped to the ignore:"
d="$(tree other)"; ledger "$d" RUSTSEC-2026-0001; printf '[toolchain]\nchannel = "nightly"\n' > "$d/root/rust-toolchain.toml"
green "a nightly tree that doesn't ignore RUSTSEC-2026-0620 is not this guard's business" "$d"

echo "the real tree:"
rc=0; out="$("${clean_env[@]}" python3 "$CHECK" check 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "this checkout passes" || fail "this checkout" "rc=$rc $out"
rc=0; out="$("${clean_env[@]}" RUSTFLAGS="-C target-cpu=native" python3 "$CHECK" check 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"RUSTSEC-2026-0620 is allowed because"*"RUSTFLAGS names target-cpu=native"* ]] \
    && pass "this checkout with RUSTFLAGS=-C target-cpu=native turns red" || fail "this checkout + native" "rc=$rc $out"

echo ""
echo "audit-build-guard: $pass passed, $fail failed"
[ "$fail" = 0 ]
