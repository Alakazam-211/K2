#!/usr/bin/env bash
# Report card follow-ups for 0.46.20: the bites. Each bite breaks one rule,
# runs the tests that pin it, and expects them to FAIL; then the file is put
# back. Run on a compute node from a clean checkout:
#   bash scripts/test/compliance-r0-followups-bites.sh
# BITES=<word> runs only the bites whose name holds it
# (pathlist stuckrun stuckread missingself nonote).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
TMP="$(mktemp -d "${TMPDIR:-/tmp}/compliance-followup-bites.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# BITES="<word> <word>": only the bites whose name holds one of the words.
wanted() {
    [ -z "${BITES:-}" ] && return 0
    for w in $BITES; do case "$1" in *"$w"*) return 0 ;; esac; done
    return 1
}

# bite <name> <file> <python replace: old> <new> <nextest filter regex> [package]
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5" pkg="${6:-k2-core}"
    wanted "$name" || return 0
    cp "$file" "$TMP/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if old not in s:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found (stale bite)"; fail=$((fail + 1)); cp "$TMP/bite.bak" "$file"; return
    fi
    if cargo nextest run -p "$pkg" --lib --no-fail-fast -E "test(/$filter/)" >"$TMP/bite.log" 2>&1; then
        echo "BITE $name: NOT caught (the tests still pass)"; fail=$((fail + 1))
    elif ! grep -qE "^[[:space:]]+FAIL \[" "$TMP/bite.log"; then
        # Caught only by a named test that ran and failed: a build that
        # didn't compile (any error, not only error[E...]) or a filter that
        # ran nothing never counts.
        echo "BITE $name: NOT caught (no test failed: it didn't compile, or the filter ran nothing)"
        grep -E -A6 "^error" "$TMP/bite.log" | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "^\s+FAIL " "$TMP/bite.log" | sed 's/^/    /'
        pass=$((pass + 1))
    fi
    cp "$TMP/bite.bak" "$file"
}

# (a) The shard listed by its path again after the open.
bite "pathlist: the shard is listed by its path, not the folder it opened" crates/k2-core/src/compliance/store.rs \
    "    for name in names_in(&dir) {" \
    "    for name in std::fs::read_dir(shard).into_iter().flatten().flatten().map(|f| f.file_name()) {" \
    "compliance::tests::blob_sweep::the_sweep_lists_the_shard_it_opened"

# (b) A run left running stays the current run until a restart's run.
bite "stuckrun: the next run leaves a stuck row running" crates/k2-core/src/compliance/runner.rs \
    "            s.mark_interrupted(started)?;" \
    "            let _ = started;" \
    "compliance::tests::blob_sweep::a_run_left_running_by_a_failed_final_write"
bite "stuckread: a read after a restart leaves a stuck row running" crates/k2-core/src/compliance/runner.rs \
    "        if let Some(s) = &store {
            if !self.swept.swap(true, Ordering::SeqCst) {
                s.mark_interrupted((self.env.now)())?;
            }
        }" \
    "" \
    "compliance::tests::blob_sweep::a_run_left_running_by_a_failed_final_write"

# (c) A missing claim store reads as never claimed (self-hosted), or the
# card stops saying why it reads hosted.
bite "missingself: a missing claim store reads as never claimed" crates/k2-daemon/src/compliance_routes.rs \
    "    if !k2_core::connect_users::store_present() {
        return ClaimRead::StoreMissing;
    }" \
    "" \
    "compliance_a_missing_claim_store|compliance_owner_mode_is_the_marker" k2-daemon
bite "missingrule: the rule lets a missing store through as self-hosted" crates/k2-daemon/src/compliance_routes.rs \
    "    if !marker && claim == ClaimRead::Unclaimed {" \
    "    if !marker && matches!(claim, ClaimRead::Unclaimed | ClaimRead::StoreMissing) {" \
    "compliance_a_missing_claim_store|compliance_owner_mode_is_the_marker" k2-daemon
bite "nonote: the card stops saying the claim store is missing" crates/k2-daemon/src/compliance_routes.rs \
    "        \"ownerSplitNote\": split.note," \
    "        \"ownerSplitNote\": Option::<&str>::None," \
    "compliance_a_missing_claim_store" k2-daemon

echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
