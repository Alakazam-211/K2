#!/usr/bin/env bash
# Report card S-1 (the vault chain's pass waits for the vault's own full
# check): the bites. Each one breaks one rule in the source, runs the tests
# that pin it, and expects them to FAIL; then the file is put back. Run on a
# compute node from a clean checkout of the branch:
#   bash scripts/test/vault-chain-s1-bites.sh
# BITES=<word> runs only the bites whose name holds it (before, nowait,
# promote).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0

# bite <name> <file> <python replace: old> <new> <nextest filter regex>
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "/tmp/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if old not in s:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found (stale bite)"; fail=$((fail + 1)); cp /tmp/bite.bak "$file"; return
    fi
    if cargo nextest run -p k2-core --lib --no-fail-fast -E "test(/$filter/)" >/tmp/bite.log 2>&1; then
        echo "BITE $name: NOT caught (the tests still pass)"; fail=$((fail + 1))
    elif grep -q "error\[E" /tmp/bite.log; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" /tmp/bite.log | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "^\s+FAIL " /tmp/bite.log | sed 's/^/    /'; pass=$((pass + 1))
    fi
    cp /tmp/bite.bak "$file"
}

C=crates/k2-core/src/compliance
bite "before: a vault check that started before the walk counts" "$C/vault.rs" \
    "Some(c) if c.started > walk_finished =>" "Some(c) =>" \
    "a_vault_check_started_before_the_walk_doesnt_count|only_a_full_check_started_after_the_walk_confirms_it"
bite "nowait: the walk's ok is stored as a pass without waiting" "$C/collectors/logging.rs" \
    "confirmed_vault_item(id, rows, &confirm)" "CheckResult::item(id, store(\"vault\", \"Vault audit record\"), Status::Pass, format!(\"{rows} {confirm}\"))" \
    "a_walk_waits_for_the_vault_check_and_asks_for_a_follow_up"
bite "promote: exhausted follow-ups store a pass" "$C/collectors/logging.rs" \
    "Some(\"unconfirmed\") => CheckResult::item(id, subject, Status::Unknown, UNCONFIRMED_REASON)," \
    "Some(\"unconfirmed\") => CheckResult::item(id, subject, Status::Pass, UNCONFIRMED_REASON)," \
    "exhausted_follow_ups_never_store_a_pass"

echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
