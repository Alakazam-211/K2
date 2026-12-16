#!/usr/bin/env bash
# release.sh pre-8.9 bump/brand leftover cleanup and preflight guard.
#
# Asserts:
#  - static wiring in scripts/release.sh:
#      * RELEASE_BUMP_FILES is RELEASE_COMMIT_FILES minus WHATS_NEW.md;
#      * RELEASE_BRAND_GENERATED_FILES names brand.generated.ts, hosts.generated.ts, Info.plist;
#      * k2_release_leftovers_preflight runs inside SKIP_BUILD block 0 before
#        k2rg_submit_all and before k2sa_open_session;
#      * k2_release_restore_leftovers runs inside k2_arch_gate_on_exit (EXIT trap);
#      * K2_RELEASE_COMMITTED_89=1 is set in Step 8.9 after commit;
#  - behavioral tests (using the exact functions extracted from release.sh on a
#    scratch git repo):
#      * clean checkout and hand-edited WHATS_NEW.md pass preflight;
#      * exact bump/brand leftovers are refused by default with a clear message;
#      * K2_RELEASE_CLEAN_LEFTOVERS=1 cleans exact leftovers (including staged)
#        while preserving hand-edited WHATS_NEW.md;
#      * mixed leftovers + unrelated edits are refused even with
#        K2_RELEASE_CLEAN_LEFTOVERS=1, leaving every file untouched;
#      * pre-8.9 exit restores Step 1 bump files, brand-generated files, and
#        whatsnew-built WHATS_NEW.md (when clean at start), while preserving
#        a pre-existing hand-edited WHATS_NEW.md;
#      * post-8.9 exit leaves committed bump files alone and still restores
#        brand-generated files back to HEAD;
#      * K2_RELEASE_DRY=1 skips restore (scratch tree left intact).
#
# Run with: bash tests/packaging/release-leftovers.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d -t k2-release-leftovers-test)"
trap 'rm -rf "$tmp"' EXIT

echo "== Static wiring in scripts/release.sh =="
python3 -I - "$REL" <<'PY' && pass "release.sh wiring: preflight before submit/approval, restore in EXIT trap, committed flag in 8.9" || fail "release.sh wiring"
import re, sys
s = open(sys.argv[1]).read()
def at(needle):
    assert s.count(needle) == 1, (needle, s.count(needle))
    return s.index(needle)

pre = at('k2_release_leftovers_preflight || exit 1')
submit = at('k2rg_submit_all || k2rg_submit_rc=$?')
approve = at('k2sa_open_session "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1')
opens = [m.start() for m in re.finditer(r'^if \[ "\$SKIP_BUILD" = 0 \]; then$', s, re.M)]
closes = [m.start() for m in re.finditer(r'^fi # SKIP_BUILD\b', s, re.M)]
assert len(opens) == len(closes) == 2
assert opens[0] < pre < submit < closes[0] < approve, (opens, pre, submit, closes, approve)

trap_m = re.search(r'^k2_arch_gate_on_exit\(\) \{.*?^\}', s, re.M | re.S)
assert trap_m and 'k2_release_restore_leftovers || true' in trap_m.group(0), "EXIT trap missing restore"
assert s.count('K2_RELEASE_COMMITTED_89=1') == 2, "Step 8.9 should set K2_RELEASE_COMMITTED_89=1 in both commit/already-committed paths"
assert 'src/renderer/lib/brand.generated.ts' in s
assert 'src/renderer/lib/hosts.generated.ts' in s
assert 'src-tauri/Info.plist' in s

def parse_array(name):
    m = re.search(r'^' + name + r'=\((.*?)\n\)', s, re.M | re.S)
    assert m, name
    return m.group(1).split()

commit_files = parse_array('RELEASE_COMMIT_FILES')
bump_files = parse_array('RELEASE_BUMP_FILES')
brand_files = parse_array('RELEASE_BRAND_GENERATED_FILES')
assert bump_files == [f for f in commit_files if f != 'WHATS_NEW.md'], (bump_files, commit_files)
assert set(brand_files) == {
    'src/renderer/lib/brand.generated.ts',
    'src/renderer/lib/hosts.generated.ts',
    'src-tauri/Info.plist',
}, brand_files
PY

# Extract the exact definitions from scripts/release.sh.
awk '/^RELEASE_COMMIT_FILES=\(/{on=1} /^# A commit object for the release commit/{if (on) exit} on{print}' "$REL" > "$tmp/leftovers-lib.sh"
bash -n "$tmp/leftovers-lib.sh" && pass "extracted leftover helpers parse cleanly (bash -n)" || fail "bash -n extracted helpers"

# Build a scratch git repo with tracked bump, brand, WHATS_NEW, and regular source files.
repo="$tmp/repo"
mkdir -p "$repo/src-tauri" "$repo/cli/src" \
    "$repo/crates/k2-core" "$repo/crates/k2-daemon/src" "$repo/crates/k2-menubar" "$repo/crates/k2-client" \
    "$repo/resources" "$repo/src/renderer/lib"
printf '{"version":"0.47.3"}\n' > "$repo/package.json"
printf '{"version":"0.47.3"}\n' > "$repo/src-tauri/tauri.conf.json"
printf 'K2_CLI_VERSION="0.47.3"\n' > "$repo/cli/src/prelude.sh"
cp "$repo/cli/src/prelude.sh" "$repo/cli/k2"
printf '# lock\n' > "$repo/Cargo.lock"
for c in src-tauri crates/k2-core crates/k2-daemon crates/k2-menubar crates/k2-client; do
    printf '[package]\nversion = "0.47.3"\n' > "$repo/$c/Cargo.toml"
done
printf '## 0.47.3 — Previous\n\nDone.\n' > "$repo/WHATS_NEW.md"
printf 'notice v0.47.3\n' > "$repo/NOTICE.md"
printf 'third-party v0.47.3\n' > "$repo/resources/THIRD-PARTY-NOTICES.md"
printf '// brand k2\nexport const BRAND = "K2";\n' > "$repo/src/renderer/lib/brand.generated.ts"
printf '// hosts k2\nexport const HOST = "k2.dev";\n' > "$repo/src/renderer/lib/hosts.generated.ts"
printf '<plist>k2</plist>\n' > "$repo/src-tauri/Info.plist"
printf 'fn main() {}\n' > "$repo/crates/k2-daemon/src/main.rs"
git -C "$repo" init -q -b main
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.invalid
git -C "$repo" add -A
git -C "$repo" commit -qm "base"

run_lib() {
    local code="$1"; shift
    (
        set -euo pipefail
        export PROJECT_DIR="$repo"
        if [ $# -gt 0 ]; then export "$@"; fi
        # shellcheck disable=SC1090
        source "$tmp/leftovers-lib.sh"
        eval "$code"
    )
}

echo "== Preflight behavior =="
if out="$(run_lib 'k2_release_leftovers_preflight' 2>&1)"; then
    pass "clean checkout passes preflight"
else
    fail "clean checkout" "$out"
fi

printf '\n## 0.47.4 — Draft\n\nHand-written.\n' >> "$repo/WHATS_NEW.md"
if out="$(run_lib 'k2_release_leftovers_preflight' 2>&1)" && grep -q "Hand-written." "$repo/WHATS_NEW.md"; then
    pass "hand-edited WHATS_NEW.md alone passes preflight and stays untouched"
else
    fail "hand-edited WHATS_NEW.md" "$out"
fi

# Introduce exact bump + brand leftovers (including a staged file).
printf '{"version":"0.47.4"}\n' > "$repo/package.json"
printf '[package]\nversion = "0.47.4"\n' > "$repo/crates/k2-daemon/Cargo.toml"
printf '// brand k5\nexport const BRAND = "K5";\n' > "$repo/src/renderer/lib/brand.generated.ts"
printf '// hosts k5\nexport const HOST = "k5.dev";\n' > "$repo/src/renderer/lib/hosts.generated.ts"
git -C "$repo" add package.json

if out="$(run_lib 'k2_release_leftovers_preflight' 2>&1)"; then
    fail "leftovers default refuse: unexpectedly passed" "$out"
else
    if grep -q "FATAL: checkout has 4 uncommitted release bump/brand leftover file(s)" <<<"$out" \
        && grep -q "brand.generated.ts" <<<"$out" \
        && grep -q "hosts.generated.ts" <<<"$out" \
        && grep -q "K2_RELEASE_CLEAN_LEFTOVERS=1" <<<"$out"; then
        pass "exact bump/brand leftovers refused by default with clear message and recovery hint"
    else
        fail "leftovers default refuse message" "$out"
    fi
fi

# Mix in an unrelated code edit: BOTH default and K2_RELEASE_CLEAN_LEFTOVERS=1 must refuse and leave files untouched.
printf 'fn main() { println!("wip"); }\n' > "$repo/crates/k2-daemon/src/main.rs"
if out="$(run_lib 'k2_release_leftovers_preflight' 2>&1)"; then
    fail "mixed default refuse: passed" "$out"
elif grep -q "other uncommitted tracked file" <<<"$out" && ! grep -q "K2_RELEASE_CLEAN_LEFTOVERS=1" <<<"$out"; then
    pass "mixed leftovers + code edit: default refuses without suggesting auto-clean"
else
    fail "mixed default message" "$out"
fi

if out="$(run_lib 'k2_release_leftovers_preflight' K2_RELEASE_CLEAN_LEFTOVERS=1 2>&1)"; then
    fail "mixed auto-clean refuse: passed" "$out"
elif grep -q "K2_RELEASE_CLEAN_LEFTOVERS=1 refused" <<<"$out" \
    && grep -q "wip" "$repo/crates/k2-daemon/src/main.rs" \
    && grep -q '"K5"' "$repo/src/renderer/lib/brand.generated.ts"; then
    pass "mixed leftovers + code edit: K2_RELEASE_CLEAN_LEFTOVERS=1 refuses and touches nothing"
else
    fail "mixed auto-clean refuse" "$out"
fi

# Revert unrelated code edit; now K2_RELEASE_CLEAN_LEFTOVERS=1 should clean the exact 4 leftovers and keep WHATS_NEW.md.
git -C "$repo" checkout -- crates/k2-daemon/src/main.rs
if out="$(run_lib 'k2_release_leftovers_preflight' K2_RELEASE_CLEAN_LEFTOVERS=1 2>&1)" \
    && grep -q "Cleaned 4 release bump/brand leftover file(s)" <<<"$out" \
    && git -C "$repo" diff --quiet HEAD -- package.json crates/k2-daemon/Cargo.toml src/renderer/lib/brand.generated.ts src/renderer/lib/hosts.generated.ts \
    && grep -q "Hand-written." "$repo/WHATS_NEW.md"; then
    pass "exact leftovers + hand-edited WHATS_NEW.md: K2_RELEASE_CLEAN_LEFTOVERS=1 restores leftovers (incl. staged) and preserves WHATS_NEW.md"
else
    fail "exact leftovers clean" "$out"
fi

echo "== Pre-8.9 EXIT restore behavior =="
# 1. Pre-8.9 exit with hand-edited WHATS_NEW.md: restores bump + brand files, preserves hand-edited WHATS_NEW.md.
out="$(run_lib '
    k2_release_leftovers_preflight
    K2_RELEASE_TOUCHED_BUMP=1
    printf "{\"version\":\"0.47.4\"}\n" > "$PROJECT_DIR/package.json"
    printf "[package]\nversion = \"0.47.4\"\n" > "$PROJECT_DIR/crates/k2-daemon/Cargo.toml"
    printf "// brand k5\n" > "$PROJECT_DIR/src/renderer/lib/brand.generated.ts"
    printf "// hosts k5\n" > "$PROJECT_DIR/src/renderer/lib/hosts.generated.ts"
    k2_release_restore_leftovers
' 2>&1)"
if grep -q "Restored 4 release bump/brand file(s)" <<<"$out" \
    && git -C "$repo" diff --quiet HEAD -- package.json crates/k2-daemon/Cargo.toml src/renderer/lib/brand.generated.ts src/renderer/lib/hosts.generated.ts \
    && grep -q "Hand-written." "$repo/WHATS_NEW.md"; then
    pass "pre-8.9 exit restores bump + brand files and preserves pre-existing hand-edited WHATS_NEW.md"
else
    fail "pre-8.9 restore (hand-edited whatsnew)" "$out"
fi

# 2. Pre-8.9 exit when WHATS_NEW.md started CLEAN and Step 1.5 ran whatsnew.sh build: restores WHATS_NEW.md too.
git -C "$repo" checkout -- WHATS_NEW.md
out="$(run_lib '
    k2_release_leftovers_preflight
    K2_RELEASE_TOUCHED_BUMP=1
    K2_RELEASE_TOUCHED_WHATSNEW=1
    printf "{\"version\":\"0.47.4\"}\n" > "$PROJECT_DIR/package.json"
    printf "\n## 0.47.4 — Built\n" >> "$PROJECT_DIR/WHATS_NEW.md"
    printf "// brand k5\n" > "$PROJECT_DIR/src/renderer/lib/brand.generated.ts"
    k2_release_restore_leftovers
' 2>&1)"
if grep -q "Restored 3 release bump/brand file(s)" <<<"$out" \
    && git -C "$repo" diff --quiet HEAD; then
    pass "pre-8.9 exit restores clean-at-start WHATS_NEW.md built by Step 1.5, leaving checkout 100% clean"
else
    fail "pre-8.9 restore (built whatsnew)" "$out; diff=$(git -C "$repo" status -s)"
fi

# 3. Post-8.9 exit (K2_RELEASE_COMMITTED_89=1): keeps bump commit intact, still restores brand-generated files.
out="$(run_lib '
    k2_release_leftovers_preflight
    K2_RELEASE_TOUCHED_BUMP=1
    printf "{\"version\":\"0.47.4\"}\n" > "$PROJECT_DIR/package.json"
    git -C "$PROJECT_DIR" add package.json
    git -C "$PROJECT_DIR" commit -qm "chore(release): v0.47.4"
    K2_RELEASE_COMMITTED_89=1
    printf "// brand k5\n" > "$PROJECT_DIR/src/renderer/lib/brand.generated.ts"
    printf "// hosts k5\n" > "$PROJECT_DIR/src/renderer/lib/hosts.generated.ts"
    k2_release_restore_leftovers
' 2>&1)"
if grep -q "Restored 2 release bump/brand file(s)" <<<"$out" \
    && git -C "$repo" diff --quiet HEAD \
    && grep -q '"0.47.4"' "$repo/package.json" \
    && grep -q '"K2"' "$repo/src/renderer/lib/brand.generated.ts"; then
    pass "post-8.9 exit keeps committed bump and still restores brand.generated.ts + hosts.generated.ts"
else
    fail "post-8.9 restore" "$out"
fi

# 4. Dry-run (K2_RELEASE_DRY=1): leaves scratch tree untouched.
out="$(run_lib '
    k2_release_leftovers_preflight
    K2_RELEASE_TOUCHED_BUMP=1
    printf "{\"version\":\"0.47.5\"}\n" > "$PROJECT_DIR/package.json"
    k2_release_restore_leftovers
' K2_RELEASE_DRY=1 2>&1)"
if [ -z "$out" ] && grep -q '"0.47.5"' "$repo/package.json"; then
    pass "K2_RELEASE_DRY=1 skips restore (scratch tree preserved for dry-run inspection)"
else
    fail "dry-run skip" "$out"
fi

echo ""
echo "release-leftovers: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
