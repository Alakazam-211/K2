#!/usr/bin/env bash
# Self-test for scripts/ci/release-profile-gate.py (Fat LTO only where it ships).
# Verifies the real checkout passes (even without git) and that synthetic
# fixture trees fail loudly on undocumented release-profile cargo builds
# while passing documented, allowlisted, and non-cargo cases. No cargo.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
GATE="$ROOT/scripts/ci/release-profile-gate.py"

pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export PYTHONDONTWRITEBYTECODE=1

echo "real repository:"
mkdir -p "$tmp/nogit"
printf '#!/bin/sh\necho "fatal: detected dubious ownership in repository" >&2\nexit 128\n' > "$tmp/nogit/git"
chmod +x "$tmp/nogit/git"
rc=0
out="$(cd / && PATH="$tmp/nogit:$PATH" python3 -B "$GATE" --root "$ROOT" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"release-profile-gate: OK"* ]]; then
    pass "real repo passes without git ($out)"
else
    fail "real repo check" "rc=$rc $out"
fi

# Verify the cleaned Linux harness scripts no longer use Fat LTO for unit tests or k2-app-engine.
if ! grep -q "cargo test --release" "$ROOT/tests/linux/run_root_helper_it.sh" "$ROOT/tests/linux/run_apps_box_it.sh"; then
    pass "run_root_helper_it.sh and run_apps_box_it.sh drop --release from cargo test"
else
    fail "unit-test release build" "cargo test --release still present"
fi
if grep -q 'target/debug/k2-app-engine' "$ROOT/tests/linux/run_apps_guarded_vm.sh" \
    && grep -q 'CARGO_TARGET_DIR/debug/k2-app-engine' "$ROOT/tests/linux/run_apps_podman5_lima.sh" \
    && ! grep -q -- '--release.*k2-app-engine' "$ROOT/tests/linux/run_apps_guarded_vm.sh" "$ROOT/tests/linux/run_apps_podman5_lima.sh"; then
    pass "run_apps_guarded_vm.sh and run_apps_podman5_lima.sh build k2-app-engine in debug"
else
    fail "k2-app-engine profile" "expected debug build in both VM harnesses"
fi

new_fixture() {
    local d="$tmp/fx-$1"
    rm -rf "$d"
    mkdir -p "$d/.github/workflows" "$d/scripts/ci" "$d/scripts/test" "$d/tests/linux" "$d/tests/cli"
    echo "$d"
}

run_gate() {
    local d="$1"
    python3 -B "$GATE" --root "$d" 2>&1
}

echo "undocumented release builds fail loudly:"
fx="$(new_fixture bad-sh)"
cat > "$fx/tests/linux/bad.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
cargo test --release -p k2-root-helper
EOF
rc=0; out="$(run_gate "$fx")" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"tests/linux/bad.sh:3:"* ]] && [[ "$out" == *"--release"* ]] && [[ "$out" == *"# release-why:"* ]]; then
    pass "undocumented cargo test --release in tests/linux fails with file, line, and guidance"
else
    fail "bad-sh" "rc=$rc $out"
fi

fx="$(new_fixture bad-profile)"
cat > "$fx/scripts/ci/bad.sh" <<'EOF'
#!/usr/bin/env bash
cargo build --profile release -p k2-daemon
cargo test --profile=release -p k2-core
cargo nextest run --cargo-profile=release -p k2-core
EOF
rc=0; out="$(run_gate "$fx")" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"scripts/ci/bad.sh:2:"* ]] && [[ "$out" == *"scripts/ci/bad.sh:3:"* ]] && [[ "$out" == *"scripts/ci/bad.sh:4:"* ]]; then
    pass "--profile release, --profile=release, and --cargo-profile=release all fail"
else
    fail "bad-profile" "rc=$rc $out"
fi

fx="$(new_fixture bad-yml)"
cat > "$fx/.github/workflows/checks.yml" <<'EOF'
name: checks
jobs:
  rust:
    steps:
      - name: Inline bad
        run: cargo check --release -p k2-core
      - name: Block bad
        run: |
          cargo build \
            --release -p k2-daemon
EOF
rc=0; out="$(run_gate "$fx")" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *".github/workflows/checks.yml:6:"* ]] && [[ "$out" == *".github/workflows/checks.yml:9:"* ]]; then
    pass "checks.yml inline and multiline block --release invocations fail"
else
    fail "bad-yml" "rc=$rc $out"
fi

fx="$(new_fixture bad-nested)"
cat > "$fx/tests/cli/nested.sh" <<'EOF'
#!/usr/bin/env bash
build() {
    cargo build "$@"
}
sh -c 'cargo build --release -p k2-core'
build engine --release -p k2-app-engine
EOF
rc=0; out="$(run_gate "$fx")" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"tests/cli/nested.sh:5:"* ]] && [[ "$out" == *"tests/cli/nested.sh:6:"* ]]; then
    pass "sh -c and cargo-wrapper function --release invocations fail"
else
    fail "bad-nested" "rc=$rc $out"
fi

fx="$(new_fixture bad-why)"
cat > "$fx/scripts/test/bad-why.sh" <<'EOF'
#!/usr/bin/env bash
# release-why:
cargo build --release -p k2-core

# release-why: stale reason separated by a blank line

cargo build --release -p k2-daemon
EOF
rc=0; out="$(run_gate "$fx")" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"scripts/test/bad-why.sh:3:"* ]] && [[ "$out" == *"scripts/test/bad-why.sh:7:"* ]]; then
    pass "empty # release-why: and blank-line-separated comment are rejected"
else
    fail "bad-why" "rc=$rc $out"
fi

echo "documented, comment-only, non-cargo, and allowlisted cases pass:"
fx="$(new_fixture good)"
cat > "$fx/.github/workflows/checks.yml" <<'EOF'
name: checks
jobs:
  rust:
    steps:
      - name: Normal nextest ci profile
        run: cargo nextest run --profile ci -p k2-core
      - name: Commented release example
        run: |
          # cargo build --release -p k2-daemon
          cargo check -p k2-core
      - name: Documented release check
        # release-why: verifies stripped binary size limit
        run: cargo build --release -p k2-root-helper
EOF
cat > "$fx/tests/linux/good.sh" <<'EOF'
#!/usr/bin/env bash
# cargo build --release -p k2-daemon
# Preceding comment block with extra context:
# release-why: self-update test checks stripped release binary size
# and bytes.
cargo build --release -p k2-root-helper
cargo build --profile=release -p k2-root-helper # release-why: inline reason works too
sh -c '# cargo build --release -p k2-core'
EOF
cat > "$fx/tests/cli/good.sh" <<'EOF'
#!/usr/bin/env bash
k2 env --release
cli agent doc claim --release shared.md
cargo run -p k5-cli -- env --release
fail "hint: cargo build --release -p k2-root-helper"
EOF
cat > "$fx/scripts/ci/build-linux-bins.sh" <<'EOF'
#!/usr/bin/env bash
cargo build --release --bin k2-daemon
EOF
cat > "$fx/scripts/ci/build-linux-app.sh" <<'EOF'
#!/usr/bin/env bash
cargo build --release -p k2
EOF
cat > "$fx/scripts/test/deskd-checks.sh" <<'EOF'
#!/usr/bin/env bash
cargo test --release -p k2-deskd --features mac-live
EOF
rc=0; out="$(run_gate "$fx")" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"release-profile-gate: OK"* ]]; then
    pass "documented, comment-only, non-cargo, quoted-error, shipped-builder, and allowlisted cases pass"
else
    fail "good fixture" "rc=$rc $out"
fi

echo ""
echo "release-profile-gate: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
