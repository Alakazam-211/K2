#!/usr/bin/env bash
# Offline self-test for scripts/ci/affected-targets.sh. Zero cargo.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="$ROOT/scripts/ci/affected-targets.sh"

pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || echo "        $2" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export PYTHONDONTWRITEBYTECODE=1

[ -x "$SCRIPT" ] && pass "affected-targets.sh is executable" || fail "executable" "$SCRIPT is not +x"

# Build a synthetic git repository fixture mirroring the workspace layout.
fx="$tmp/repo"
mkdir -p \
    "$fx/crates/k2-brand/src" \
    "$fx/crates/k2-core/src" \
    "$fx/crates/k2-daemon/src" \
    "$fx/crates/k2-daemon/tests/it_compute" \
    "$fx/crates/k5-cli/src" \
    "$fx/crates/k5-cli/tests/common" \
    "$fx/brand/k5" \
    "$fx/cli/src" \
    "$fx/src/renderer/components" \
    "$fx/tests/packaging"

cat > "$fx/Cargo.toml" <<'EOF'
[workspace]
resolver = "2"
members = [
    "crates/k2-brand",
    "crates/k2-core",
    "crates/k2-daemon",
    "crates/k5-cli",
]
EOF
for c in k2-brand k2-core k2-daemon k5-cli; do
    printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n' "$c" > "$fx/crates/$c/Cargo.toml"
    printf 'pub fn ping() {}\n' > "$fx/crates/$c/src/lib.rs"
done
printf 'mod compute_integration;\n' > "$fx/crates/k2-daemon/tests/it_compute/main.rs"
printf '#[test]\nfn ok() {}\n' > "$fx/crates/k2-daemon/tests/it_compute/compute_integration.rs"
printf 'pub fn helper() {}\n' > "$fx/crates/k5-cli/tests/common/mod.rs"
printf '#[test]\nfn ok() {}\n' > "$fx/crates/k5-cli/tests/msg_parity.rs"
printf 'schema = 1\n' > "$fx/brand/k5/brand.toml"
printf '#!/usr/bin/env bash\n' > "$fx/cli/src/prelude.sh"
printf 'export const x = 1;\n' > "$fx/src/renderer/components/Foo.tsx"
printf 'test("foo", () => {});\n' > "$fx/src/renderer/components/Foo.test.tsx"
printf '#!/usr/bin/env bash\nexit 0\n' > "$fx/tests/packaging/sample.sh"

git -C "$fx" init -q
git -C "$fx" add .
git -C "$fx" -c user.email=test@example.com -c user.name=test commit -q -m "base"
BASE="$(git -C "$fx" rev-parse HEAD)"

echo "error handling:"
rc=0
out="$(bash "$SCRIPT" --root "$fx" nonexistent-sha 2>&1)" || rc=$?
if [ "$rc" -eq 2 ] && [[ "$out" == *"invalid base-sha"* ]]; then
    pass "invalid base-sha fails loudly with exit 2"
else
    fail "invalid base-sha" "rc=$rc $out"
fi

rc=0
out="$(bash "$SCRIPT" --root "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 2 ] && [[ "$out" == *"usage:"* ]]; then
    pass "missing base-sha prints usage and exits 2"
else
    fail "missing base-sha" "rc=$rc $out"
fi

echo "crate, integration test, grouped test, vitest sibling, cli and brand detection:"
printf '// edit\n' >> "$fx/crates/k2-daemon/tests/it_compute/compute_integration.rs"
printf '// edit\n' >> "$fx/crates/k5-cli/tests/msg_parity.rs"
printf '// edit\n' >> "$fx/crates/k5-cli/tests/common/mod.rs"
printf '// edit\n' >> "$fx/src/renderer/components/Foo.tsx"
printf '# edit\n' >> "$fx/cli/src/prelude.sh"
printf '# edit\n' >> "$fx/brand/k5/brand.toml"
printf '# edit\n' >> "$fx/tests/packaging/sample.sh"
git -C "$fx" add -A
git -C "$fx" -c user.email=test@example.com -c user.name=test commit -q -m "changes"

json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
python3 - "$json" <<'PY' && pass "JSON output classifies crates, grouped + standalone tests, vitest sibling, cli/brand flags, and clippy hygiene" || fail "JSON assertions" "$json"
import json, sys
d = json.loads(sys.argv[1])
assert d["crates"] == ["k2-daemon", "k5-cli"], d["crates"]
assert d["integration_tests"] == [
    {"crate": "k2-daemon", "test": "it_compute"},
    {"crate": "k5-cli", "test": "msg_parity"},
], d["integration_tests"]
assert d["shared_test_harness_crates"] == ["k5-cli"], d["shared_test_harness_crates"]
assert d["vitest_files"] == ["src/renderer/components/Foo.test.tsx"], d["vitest_files"]
assert d["shell_tests"] == ["tests/packaging/sample.sh"], d["shell_tests"]
f = d["flags"]
assert f["cli_changed"] is True, f
assert f["brand_changed"] is True, f
assert f["dual_brand_needed"] is True, f
assert f["help_native_needed"] is True, f
assert f["web_typecheck"] is True, f
assert f["workspace_wide"] is False, f
cmds = d["commands"]
assert "cargo check --locked -p k2-daemon --lib --test it_compute" in cmds["cargo_check"], cmds["cargo_check"]
assert "cargo clippy --locked -p k2-daemon --lib --test it_compute --no-deps -- -D warnings" in cmds["cargo_clippy"], cmds["cargo_clippy"]
assert "cargo clippy --locked -p k5-cli --all-targets --no-deps -- -D warnings" in cmds["cargo_clippy"], cmds["cargo_clippy"]
assert all("RUSTFLAGS=" not in c for c in cmds["cargo_clippy"]), cmds["cargo_clippy"]
assert "cargo nextest run --locked -p k2-daemon --lib --test it_compute" in cmds["cargo_nextest"], cmds["cargo_nextest"]
assert "cargo nextest run --locked -p k5-cli --lib --test msg_parity" in cmds["cargo_nextest"], cmds["cargo_nextest"]
assert "bash tests/cli/help_native.sh" in cmds["shell_tests"], cmds["shell_tests"]
assert not any("--test help_native" in c for c in cmds["cargo_nextest"]), cmds["cargo_nextest"]
assert cmds["vitest"] == "npx vitest run src/renderer/components/Foo.test.tsx", cmds["vitest"]
assert cmds["typecheck"] == "npx tsc -p tsconfig.web.json --noEmit", cmds["typecheck"]
PY

human="$(bash "$SCRIPT" --root "$fx" "$BASE")"
if [[ "$human" == *"Crates: k2-daemon, k5-cli"* ]] \
    && [[ "$human" == *"Integration tests: k2-daemon:it_compute, k5-cli:msg_parity"* ]] \
    && [[ "$human" == *"Dual-brand check recommended"* ]]; then
    pass "human-readable summary lists crates, integration tests, and dual-brand note"
else
    fail "human output" "$human"
fi

echo "--working-tree includes unstaged and untracked files:"
HEAD_NOW="$(git -C "$fx" rev-parse HEAD)"
printf '// unstaged\n' >> "$fx/crates/k2-core/src/lib.rs"
printf 'test("new", () => {});\n' > "$fx/src/renderer/components/Bar.test.ts"

j_committed="$(bash "$SCRIPT" --root "$fx" --json "$HEAD_NOW")"
j_wt="$(bash "$SCRIPT" --root "$fx" --working-tree --json "$HEAD_NOW")"
python3 - "$j_committed" "$j_wt" <<'PY' && pass "default ignores working tree; --working-tree picks up unstaged and untracked changes" || fail "working-tree" "$j_wt"
import json, sys
c = json.loads(sys.argv[1])
w = json.loads(sys.argv[2])
assert c["changed_files"] == [], c
assert w["crates"] == ["k2-core"], w
assert w["vitest_files"] == ["src/renderer/components/Bar.test.ts"], w
PY

echo "real repository smoke:"
real_json="$(bash "$SCRIPT" --json HEAD~1)"
python3 - "$real_json" <<'PY' && pass "real repository HEAD~1 produces valid JSON" || fail "real repo" "$real_json"
import json, sys
d = json.loads(sys.argv[1])
assert "base" in d and "commands" in d and "flags" in d, d
PY

echo ""
echo "affected-targets: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
