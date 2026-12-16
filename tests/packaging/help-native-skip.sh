#!/usr/bin/env bash
# Offline regression tests for tests/cli/help_native.sh's HELP_NATIVE_BASE_SHA
# skip logic, shallow-clone refusal, and HELP_NATIVE_JOBS validation.
# Works on both macOS (bash 3.2) and Linux (bash 4.1+): uses a stub python3
# so full-run paths terminate immediately without tracing cli/k2.
set -euo pipefail
unset HELP_NATIVE_JOBS HELP_NATIVE_BASE_SHA HELP_NATIVE_CAPTURED HELP_NATIVE_DUMP HELP_NATIVE_WHY K2_JOB_CPUS || true

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

TMP="$(mktemp -d "${TMPDIR:-/tmp}/k2-help-native-skip.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# Stub python3 that exits 42 with a clear marker when help_native.sh proceeds
# past skip/validation into its full Python trace harness (Linux / bash 4.1+).
mkdir -p "$TMP/bin"
cat > "$TMP/bin/python3" <<'SH'
#!/bin/sh
echo "HELP_NATIVE_RAN_FULL"
exit 42
SH
chmod +x "$TMP/bin/python3"

make_repo() {
    local d="$1"
    mkdir -p "$d/tests/cli" "$d/brand/k2" "$d/cli/src" "$d/cli/text/help" "$d/cli/text/study" "$d/cli/text/bridge" \
        "$d/scripts/brand" "$d/scripts/garden" "$d/crates/k5-cli/src" "$d/crates/k5-cli/tests/data"
    cp "$ROOT/tests/cli/help_native.sh" "$d/tests/cli/help_native.sh"
    cat > "$d/tests/cli/_cli_under_test.sh" <<'SH'
CLI_BASH_SOURCE="$ROOT/cli/k2"
SH
    printf 'name = "k2"\nlogin = "k2.dev"\n' > "$d/brand/k2/brand.toml"
    printf 'help page\n' > "$d/cli/text/help/a.txt"
    printf 'bridge text\n' > "$d/cli/text/bridge/b.txt"
    printf '#!/bin/sh\n' > "$d/cli/k2"
    printf 'readme\n' > "$d/README.md"
    git -C "$d" init -q
    git -C "$d" config user.email t@example.com
    git -C "$d" config user.name test
    git -C "$d" add .
    git -C "$d" commit -q -m base
}

run_hn() {
    local repo="$1"; shift
    local out_file="$TMP/last.out"
    local rc=0
    (
        cd "$repo"
        PATH="$TMP/bin:$PATH" "$@" bash "$repo/tests/cli/help_native.sh"
    ) >"$out_file" 2>&1 || rc=$?
    LAST_RC="$rc"
    LAST_OUT="$(cat "$out_file")"
}

expect_ran_full() {
    local label="$1"
    if [ "$LAST_RC" = 0 ] || [[ "$LAST_OUT" == *"help_native: SKIP:"* ]]; then
        bad "$label" "expected full run, got skip/rc=0: $LAST_OUT"
        return
    fi
    if [ "${BASH_VERSINFO[0]:-0}" -ge 5 ] || { [ "${BASH_VERSINFO[0]:-0}" -eq 4 ] && [ "${BASH_VERSINFO[1]:-0}" -ge 1 ]; }; then
        if [ "$LAST_RC" = 42 ] && [[ "$LAST_OUT" == *"HELP_NATIVE_RAN_FULL"* ]]; then
            ok "$label"
        else
            bad "$label" "expected stub full run (rc=42), got rc=$LAST_RC: $LAST_OUT"
        fi
    else
        # macOS bash 3.2 reaches the bash 4.1+ guard right after the skip check.
        if [ "$LAST_RC" = 2 ] && [[ "$LAST_OUT" == *"needs bash 4.1+"* ]]; then
            ok "$label"
        else
            bad "$label" "expected fall-through to bash 4.1+ guard, got rc=$LAST_RC: $LAST_OUT"
        fi
    fi
}

echo "help_native.sh skip & validation:"

REPO="$TMP/repo"
make_repo "$REPO"
BASE_SHA="$(git -C "$REPO" rev-parse HEAD)"

# 1. Invalid HELP_NATIVE_JOBS values refused loudly (including leading zeros)
for bad_jobs in "0" "00" "08" "09" "abc" "-1"; do
    run_hn "$REPO" env HELP_NATIVE_JOBS="$bad_jobs" HELP_NATIVE_BASE_SHA="$BASE_SHA"
    if [ "$LAST_RC" = 2 ] && [[ "$LAST_OUT" == *"HELP_NATIVE_JOBS must be a positive integer"* ]]; then
        ok "refuses HELP_NATIVE_JOBS=$bad_jobs (exit 2)"
    else
        bad "HELP_NATIVE_JOBS=$bad_jobs" "rc=$LAST_RC out=$LAST_OUT"
    fi
done

# 2. Bad HELP_NATIVE_BASE_SHA fails loudly (exit 2)
run_hn "$REPO" env HELP_NATIVE_BASE_SHA="deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
if [ "$LAST_RC" = 2 ] && [[ "$LAST_OUT" == *"does not resolve to a commit"* ]]; then
    ok "bad HELP_NATIVE_BASE_SHA fails loudly (exit 2)"
else
    bad "bad SHA" "rc=$LAST_RC out=$LAST_OUT"
fi

# 3. Unrelated commit skips cleanly
printf 'unrelated edit\n' >> "$REPO/README.md"
git -C "$REPO" commit -q -am unrelated
UNREL_SHA="$(git -C "$REPO" rev-parse HEAD)"
run_hn "$REPO" env HELP_NATIVE_BASE_SHA="$BASE_SHA"
if [ "$LAST_RC" = 0 ] && [[ "$LAST_OUT" == *"help_native: SKIP:"* ]]; then
    ok "unrelated commit skips cleanly (exit 0)"
else
    bad "unrelated skip" "rc=$LAST_RC out=$LAST_OUT"
fi

# 4. HELP_NATIVE_CAPTURED, HELP_NATIVE_DUMP, HELP_NATIVE_WHY never skip
run_hn "$REPO" env HELP_NATIVE_BASE_SHA="$BASE_SHA" HELP_NATIVE_CAPTURED="$TMP/cap.txt"
expect_ran_full "HELP_NATIVE_CAPTURED disables skip"

run_hn "$REPO" env HELP_NATIVE_BASE_SHA="$BASE_SHA" HELP_NATIVE_DUMP="$TMP/dump.json"
expect_ran_full "HELP_NATIVE_DUMP disables skip"

run_hn "$REPO" env HELP_NATIVE_BASE_SHA="$BASE_SHA" HELP_NATIVE_WHY=1
expect_ran_full "HELP_NATIVE_WHY disables skip"

# 5. Untracked file under cli/text/help runs even when status.showUntrackedFiles=no
git -C "$REPO" config status.showUntrackedFiles no
printf 'new help\n' > "$REPO/cli/text/help/new_untracked.txt"
run_hn "$REPO" env HELP_NATIVE_BASE_SHA="$BASE_SHA"
expect_ran_full "untracked file under cli/text/help defeats skip even with showUntrackedFiles=no"
rm -f "$REPO/cli/text/help/new_untracked.txt"
git -C "$REPO" config --unset status.showUntrackedFiles

# 6. brand/k2/brand.toml change runs full
printf 'login = "changed.example"\n' >> "$REPO/brand/k2/brand.toml"
git -C "$REPO" commit -q -am brand-change
BRAND_SHA="$(git -C "$REPO" rev-parse HEAD)"
run_hn "$REPO" env HELP_NATIVE_BASE_SHA="$UNREL_SHA"
expect_ran_full "brand/k2/brand.toml change does not skip"

# 7. Two-dot tree diff: HEAD is ancestor of BASE where BASE changed a watched file
git -C "$REPO" checkout -q "$UNREL_SHA"
run_hn "$REPO" env HELP_NATIVE_BASE_SHA="$BRAND_SHA"
expect_ran_full "HEAD ancestor of BASE with watched diff in BASE does not skip (two-arg git diff)"
git -C "$REPO" checkout -q -

# 8. cli/text/bridge change runs full
printf 'updated bridge\n' >> "$REPO/cli/text/bridge/b.txt"
git -C "$REPO" commit -q -am bridge-change
run_hn "$REPO" env HELP_NATIVE_BASE_SHA="$BRAND_SHA"
expect_ran_full "cli/text/bridge change does not skip"

# 9. Shallow clone fails loudly (exit 2)
SHALLOW="$TMP/shallow"
git clone -q --depth 1 "file://$REPO" "$SHALLOW"
SHALLOW_HEAD="$(git -C "$SHALLOW" rev-parse HEAD)"
run_hn "$SHALLOW" env HELP_NATIVE_BASE_SHA="$SHALLOW_HEAD"
if [ "$LAST_RC" = 2 ] && [[ "$LAST_OUT" == *"shallow"* ]]; then
    ok "shallow repository fails loudly (exit 2)"
else
    bad "shallow repo" "rc=$LAST_RC out=$LAST_OUT"
fi

# 10. Backlog queue size set on stub HTTP/Unix servers
if [ "$(grep -c 'request_queue_size = 64' "$ROOT/tests/cli/help_native.sh")" = 2 ]; then
    ok "UnixServer and TCPServer set request_queue_size = 64"
else
    bad "request_queue_size" "expected 2 occurrences in tests/cli/help_native.sh"
fi

echo ""
echo "help-native-skip: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
