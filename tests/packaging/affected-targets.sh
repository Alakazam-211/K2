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

# Build a synthetic git repository fixture mirroring the workspace layout:
# - dual lib+bin crate (k2-daemon, with test=false shim bin + normal bin + grouped tests)
# - lib+bin crate (k5-cli, with tests/common harness + standalone tests)
# - lib-only crates (k2-brand, k2-release-keys, k2-client, k2-core)
# - bin-only crate (k5-handover, no src/lib.rs)
fx="$tmp/repo"
mkdir -p \
    "$fx/crates/k2-brand/src" \
    "$fx/crates/k2-release-keys/src" \
    "$fx/crates/k2-client/src" \
    "$fx/crates/k2-core/src" \
    "$fx/crates/k2-root-helper/src" \
    "$fx/crates/k2-daemon/src/bin" \
    "$fx/crates/k2-daemon/tests/it_compute" \
    "$fx/crates/k5-cli/src" \
    "$fx/crates/k5-cli/tests/common" \
    "$fx/crates/k5-handover/src" \
    "$fx/crates/k5-handover/tests" \
    "$fx/.config" \
    "$fx/brand/k5" \
    "$fx/cli/src" \
    "$fx/src/renderer/components" \
    "$fx/tests/packaging" \
    "$fx/.github/workflows"

cat > "$fx/Cargo.toml" <<'EOF'
[workspace]
resolver = "2"
members = [
    "crates/k2-brand",
    "crates/k2-release-keys",
    "crates/k2-client",
    "crates/k2-core",
    "crates/k2-root-helper",
    "crates/k2-daemon",
    "crates/k5-cli",
    "crates/k5-handover",
]
EOF

for c in k2-brand k2-release-keys k2-client k2-core k2-root-helper; do
    printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n' "$c" > "$fx/crates/$c/Cargo.toml"
    printf 'pub fn ping() {}\n' > "$fx/crates/$c/src/lib.rs"
done
printf 'pub fn move_me() {}\n' > "$fx/crates/k2-core/src/move_me.rs"

cat > "$fx/crates/k2-daemon/Cargo.toml" <<'EOF'
[package]
name = "k2-daemon"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "k2-daemon"
path = "src/main.rs"
test = false

[[bin]]
name = "k2-extra-bin"
path = "src/bin/k2-extra-bin.rs"

[[bin]]
name = "k2-vmm-worker"
path = "src/bin/k2-vmm-worker.rs"
required-features = ["sandbox-microvm"]
EOF
printf 'pub fn lib_entry() {}\n' > "$fx/crates/k2-daemon/src/lib.rs"
printf 'fn main() {}\n' > "$fx/crates/k2-daemon/src/main.rs"
printf 'fn main() {}\n' > "$fx/crates/k2-daemon/src/bin/k2-extra-bin.rs"
printf 'fn main() {}\n' > "$fx/crates/k2-daemon/src/bin/k2-vmm-worker.rs"
printf 'mod compute_integration;\n' > "$fx/crates/k2-daemon/tests/it_compute/main.rs"
printf '#[test]\nfn ok() {}\n' > "$fx/crates/k2-daemon/tests/it_compute/compute_integration.rs"

cat > "$fx/crates/k5-cli/Cargo.toml" <<'EOF'
[package]
name = "k5-cli"
version = "0.1.0"
edition = "2021"
EOF
printf 'pub fn lib_entry() {}\n' > "$fx/crates/k5-cli/src/lib.rs"
printf 'fn main() {}\n' > "$fx/crates/k5-cli/src/main.rs"
printf 'pub fn helper() {}\n' > "$fx/crates/k5-cli/tests/common/mod.rs"
printf '#[test]\nfn ok() {}\n' > "$fx/crates/k5-cli/tests/msg_parity.rs"
printf '#[test]\nfn ok() {}\n' > "$fx/crates/k5-cli/tests/old_parity.rs"

# Bin-only crate: NO src/lib.rs; integration tests live in tests/brand_mark.rs.
cat > "$fx/crates/k5-handover/Cargo.toml" <<'EOF'
[package]
name = "k5-handover"
version = "0.1.0"
edition = "2021"
EOF
printf 'fn main() {}\n' > "$fx/crates/k5-handover/src/main.rs"
printf '#[test]\nfn brand_mark() {}\n' > "$fx/crates/k5-handover/tests/brand_mark.rs"
printf '[profile.default]\nretries = 0\n' > "$fx/.config/nextest.toml"

printf 'schema = 1\n' > "$fx/brand/k5/brand.toml"
printf '#!/usr/bin/env bash\n' > "$fx/cli/src/prelude.sh"
printf 'export const x = 1;\n' > "$fx/src/renderer/components/Foo.tsx"
printf 'test("foo", () => {});\n' > "$fx/src/renderer/components/Foo.test.tsx"
printf '#!/usr/bin/env bash\nexit 0\n' > "$fx/tests/packaging/sample.sh"
printf 'name: ci\n' > "$fx/.github/workflows/ci.yml"

git -C "$fx" init -q
git -C "$fx" add .
git -C "$fx" -c user.email=test@example.com -c user.name=test commit -q -m "base"
BASE="$(git -C "$fx" rev-parse HEAD)"

commit_case() {
    local msg="$1"
    git -C "$fx" add -A
    git -C "$fx" -c user.email=test@example.com -c user.name=test commit -q -m "$msg"
}

reset_to_base() {
    git -C "$fx" reset --hard -q "$BASE"
    git -C "$fx" clean -fdq
}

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

echo "bin-only crate, dual lib+bin edits, --no-tests=pass, and required-features:"
printf '// edit\n' >> "$fx/crates/k5-handover/src/main.rs"
printf '// edit\n' >> "$fx/crates/k5-cli/src/main.rs"
printf '// edit\n' >> "$fx/crates/k2-daemon/src/bin/k2-extra-bin.rs"
printf '// edit\n' >> "$fx/crates/k2-daemon/src/main.rs"
printf '// edit\n' >> "$fx/crates/k2-daemon/src/bin/k2-vmm-worker.rs"
commit_case "bin-only and dual bin edits"
json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
python3 - "$json" <<'PY' && pass "bin-only crate runs --all-targets --no-tests=pass (never --lib); dual bin edits emit --no-tests=pass, include --lib in nextest, respect test=false and required-features" || fail "bin targets" "$json"
import json, sys
d = json.loads(sys.argv[1])
cmds = d["commands"]
assert "cargo check --locked -p k5-handover --bins" in cmds["cargo_check"], cmds["cargo_check"]
assert "cargo clippy --locked -p k5-handover --bins --no-deps -- -D warnings" in cmds["cargo_clippy"], cmds["cargo_clippy"]
assert "cargo nextest run --locked -p k5-handover --all-targets --no-tests=pass" in cmds["cargo_nextest"], cmds["cargo_nextest"]
assert not any("-p k5-handover --lib" in c for c in cmds["cargo_check"] + cmds["cargo_clippy"] + cmds["cargo_nextest"]), cmds
assert "cargo check --locked -p k5-cli --bin k5-cli" in cmds["cargo_check"], cmds["cargo_check"]
assert "cargo nextest run --locked -p k5-cli --lib --bin k5-cli --no-tests=pass" in cmds["cargo_nextest"], cmds["cargo_nextest"]
assert "cargo check --locked -p k2-daemon --bin k2-daemon --bin k2-extra-bin --bin k2-vmm-worker --features sandbox-microvm" in cmds["cargo_check"], cmds["cargo_check"]
assert "cargo clippy --locked -p k2-daemon --bin k2-daemon --bin k2-extra-bin --bin k2-vmm-worker --features sandbox-microvm --no-deps -- -D warnings" in cmds["cargo_clippy"], cmds["cargo_clippy"]
# k2-daemon bin has test = false, so nextest skips --bin k2-daemon, includes --lib, and carries --features + --no-tests=pass.
assert "cargo nextest run --locked -p k2-daemon --lib --bin k2-extra-bin --bin k2-vmm-worker --features sandbox-microvm --no-tests=pass" in cmds["cargo_nextest"], cmds["cargo_nextest"]
PY

echo "P1-3 (1): shared test harness upgrades nextest to --all-targets:"
reset_to_base
printf '// edit\n' >> "$fx/crates/k5-cli/tests/common/mod.rs"
commit_case "shared test harness"
json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
python3 - "$json" <<'PY' && pass "shared test harness emits --all-targets for check, clippy, and nextest" || fail "P1-3 shared harness" "$json"
import json, sys
d = json.loads(sys.argv[1])
cmds = d["commands"]
assert d["shared_test_harness_crates"] == ["k5-cli"], d
assert "cargo check --locked -p k5-cli --all-targets" in cmds["cargo_check"], cmds["cargo_check"]
assert "cargo clippy --locked -p k5-cli --all-targets --no-deps -- -D warnings" in cmds["cargo_clippy"], cmds["cargo_clippy"]
assert "cargo nextest run --locked -p k5-cli --all-targets" in cmds["cargo_nextest"], cmds["cargo_nextest"]
PY

echo "P1-3 (2): workspace_wide keeps full workspace clippy and nextest:"
reset_to_base
printf '# root edit\n' >> "$fx/Cargo.toml"
printf '// crate edit\n' >> "$fx/crates/k2-core/src/lib.rs"
commit_case "workspace wide plus crate"
json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
python3 - "$json" <<'PY' && pass "workspace_wide keeps --workspace --exclude k2 for check, clippy, and nextest even when a single crate is also touched" || fail "P1-3 workspace_wide" "$json"
import json, sys
d = json.loads(sys.argv[1])
assert d["flags"]["workspace_wide"] is True, d["flags"]
cmds = d["commands"]
assert cmds["cargo_check"] == ["cargo check --locked --workspace --exclude k2 --all-targets"], cmds["cargo_check"]
assert cmds["cargo_clippy"] == ["cargo clippy --locked --workspace --exclude k2 --all-targets --no-deps -- -D warnings"], cmds["cargo_clippy"]
assert cmds["cargo_nextest"] == ["cargo nextest run --locked --workspace --exclude k2"], cmds["cargo_nextest"]
PY

echo "P1-3 (2b): .config/nextest.toml edit triggers workspace_wide:"
reset_to_base
printf '# nextest tweak\n' >> "$fx/.config/nextest.toml"
commit_case "nextest config edit"
json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
python3 - "$json" <<'PY' && pass ".config/nextest.toml triggers workspace_wide" || fail "P1-3 nextest.toml" "$json"
import json, sys
d = json.loads(sys.argv[1])
assert d["flags"]["workspace_wide"] is True, d["flags"]
assert d["unclassified_files"] == [], d["unclassified_files"]
assert d["commands"]["cargo_nextest"] == ["cargo nextest run --locked --workspace --exclude k2"], d["commands"]
PY

echo "P1-3 (3): brand/*-only edit maps to brand embedder crates:"
reset_to_base
printf '# brand edit\n' >> "$fx/brand/k5/brand.toml"
commit_case "brand only"
json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
python3 - "$json" <<'PY' && pass "brand/*-only edit maps to k2-brand, k2-client, k2-core, k2-release-keys, k2-root-helper, k5-cli" || fail "P1-3 brand" "$json"
import json, sys
d = json.loads(sys.argv[1])
assert d["flags"]["brand_changed"] is True and d["flags"]["dual_brand_needed"] is True, d["flags"]
assert d["crates"] == ["k2-brand", "k2-client", "k2-core", "k2-release-keys", "k2-root-helper", "k5-cli"], d["crates"]
assert len(d["commands"]["cargo_check"]) == 6, d["commands"]["cargo_check"]
assert len(d["commands"]["cargo_nextest"]) == 6, d["commands"]["cargo_nextest"]
PY

echo "P1-3 (4): cli/*-only edit maps to k2-core, k2-daemon, k2-root-helper, k5-cli plus help_native.sh:"
reset_to_base
printf '# cli edit\n' >> "$fx/cli/src/prelude.sh"
commit_case "cli only"
json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
python3 - "$json" <<'PY' && pass "cli/*-only edit maps to k2-core, k2-daemon, k2-root-helper, k5-cli plus bash tests/cli/help_native.sh" || fail "P1-3 cli" "$json"
import json, sys
d = json.loads(sys.argv[1])
assert d["flags"]["cli_changed"] is True and d["flags"]["help_native_needed"] is True, d["flags"]
assert d["crates"] == ["k2-core", "k2-daemon", "k2-root-helper", "k5-cli"], d["crates"]
assert "bash tests/cli/help_native.sh" in d["commands"]["shell_tests"], d["commands"]["shell_tests"]
assert any("-p k5-cli --lib" in c for c in d["commands"]["cargo_nextest"]), d["commands"]["cargo_nextest"]
assert any("-p k2-daemon --lib" in c for c in d["commands"]["cargo_nextest"]), d["commands"]["cargo_nextest"]
assert any("-p k2-core --lib" in c for c in d["commands"]["cargo_nextest"]), d["commands"]["cargo_nextest"]
assert any("-p k2-root-helper --lib" in c for c in d["commands"]["cargo_nextest"]), d["commands"]["cargo_nextest"]
PY

echo "P1-3 (5): unclassified files reported with fallback notice:"
reset_to_base
printf '# workflow edit\n' >> "$fx/.github/workflows/ci.yml"
commit_case "unclassified workflow"
json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
human="$(bash "$SCRIPT" --root "$fx" "$BASE")"
python3 - "$json" <<'PY' && [[ "$human" == *"Unclassified files: .github/workflows/ci.yml"* ]] && [[ "$human" == *"Unclassified file(s) changed"* ]] \
    && pass "unmapped files appear in unclassified_files and human fallback notice" || fail "P1-3 unclassified" "$json\n$human"
import json, sys
d = json.loads(sys.argv[1])
assert d["unclassified_files"] == [".github/workflows/ci.yml"], d["unclassified_files"]
PY

echo "P1-4 + P2-6: deleted standalone test, cross-crate rename, non-ASCII and space-quoted paths:"
reset_to_base
rm "$fx/crates/k5-cli/tests/old_parity.rs"
git -C "$fx" mv crates/k2-core/src/move_me.rs crates/k2-daemon/src/move_me.rs
printf 'test("cafe", () => {});\n' > "$fx/src/renderer/components/café view.test.tsx"
printf '#!/usr/bin/env bash\nexit 0\n' > "$fx/tests/packaging/my test.sh"
printf '// edit\n' >> "$fx/crates/k2-daemon/tests/it_compute/compute_integration.rs"
printf '// edit\n' >> "$fx/src/renderer/components/Foo.tsx"
commit_case "delete test, cross-crate mv, non-ascii, spaces"
json="$(bash "$SCRIPT" --root "$fx" --json "$BASE")"
python3 - "$json" <<'PY' && pass "deleted test omitted from --test, cross-crate git mv hits both crates, non-ASCII decoded, paths shell-quoted" || fail "P1-4/P2-6" "$json"
import json, sys
d = json.loads(sys.argv[1])
assert "k2-core" in d["crates"] and "k2-daemon" in d["crates"] and "k5-cli" in d["crates"], d["crates"]
assert {"crate": "k5-cli", "test": "old_parity"} not in d["integration_tests"], d["integration_tests"]
assert {"crate": "k2-daemon", "test": "it_compute"} in d["integration_tests"], d["integration_tests"]
all_cmds = d["commands"]["cargo_check"] + d["commands"]["cargo_clippy"] + d["commands"]["cargo_nextest"]
assert not any("old_parity" in c for c in all_cmds), all_cmds
assert "src/renderer/components/café view.test.tsx" in d["vitest_files"], d["vitest_files"]
assert "src/renderer/components/Foo.test.tsx" in d["vitest_files"], d["vitest_files"]
assert "'src/renderer/components/café view.test.tsx'" in d["commands"]["vitest"], d["commands"]["vitest"]
assert "bash 'tests/packaging/my test.sh'" in d["commands"]["shell_tests"], d["commands"]["shell_tests"]
assert all("RUSTFLAGS=" not in c for c in d["commands"]["cargo_clippy"]), d["commands"]["cargo_clippy"]
PY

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
python3 - "$real_json" <<'PY' && pass "real repository HEAD~1 produces valid JSON with unclassified_files key" || fail "real repo" "$real_json"
import json, sys
d = json.loads(sys.argv[1])
assert "base" in d and "commands" in d and "flags" in d and "unclassified_files" in d, d
PY

echo ""
echo "affected-targets: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
