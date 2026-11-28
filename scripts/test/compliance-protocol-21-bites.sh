#!/usr/bin/env bash
# Report card B-11, root helper protocol 21: the bites. `compliance
# nft-input-policy` is protocol 21, on top of 20 (the hosted-claim marker
# and the agents table). Each bite lets the op ride below 21 (or on the
# number alone), runs the tests that pin it, and expects them to FAIL; then
# the file is put back. Run on a compute node from a clean checkout:
#   bash scripts/test/compliance-protocol-21-bites.sh
# BITES=<word> runs only the bites whose name holds it (client, number,
# proto, helper, hosted).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
TMP="$(mktemp -d "${TMPDIR:-/tmp}/compliance-bites.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# bite <name> <file> <python replace: old> <new> <nextest filter regex> [package]
# (the package's library tests; k2-core by default)
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5" pkg="${6:-k2-core}"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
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
    elif grep -q "error\[E" "$TMP/bite.log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$TMP/bite.log" | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "^\s+FAIL " "$TMP/bite.log" | sed 's/^/    /'; pass=$((pass + 1))
    fi
    cp "$TMP/bite.bak" "$file"
}

bite "client: the daemon asks a protocol-20 helper for the op" crates/k2-core/src/compliance/collectors/os_reads.rs \
    "pub const COMPLIANCE_MIN_PROTOCOL: u32 = 21;" "pub const COMPLIANCE_MIN_PROTOCOL: u32 = 20;" \
    "the_helper_client_gates_on_protocol_and_flag"
bite "number: the daemon asks on the protocol number alone, without namespaces.compliance" crates/k2-core/src/compliance/collectors/os_reads.rs \
    "protocol >= u64::from(COMPLIANCE_MIN_PROTOCOL) && flag" "protocol >= u64::from(COMPLIANCE_MIN_PROTOCOL) || flag && false" \
    "the_helper_client_gates_on_protocol_and_flag"
bite "proto: the protocol crate puts the op at 20" crates/k2-root-proto/src/version.rs \
    "pub const COMPLIANCE_MIN_PROTOCOL: u32 = 21;" "pub const COMPLIANCE_MIN_PROTOCOL: u32 = 20;" \
    "protocol_numbers_follow_ar38" k2-root-proto
bite "helper: the helper serves the op while it answers protocol 20" crates/k2-root-proto/src/version.rs \
    "pub const PROTOCOL: u32 = 21;" "pub const PROTOCOL: u32 = 20;" \
    "compliance_rides_protocol_21_never_20|version_announces_the_compliance_namespace" k2-root-helper

bite "hosted: owner_mode ignores the claim record (M1)" crates/k2-daemon/src/compliance_routes.rs \
    "    owner_mode_from(marker, claimed)" "    owner_mode_from(marker, claimed && false)" \
    "compliance_owner_mode_is_the_marker_or_the_claim_record|compliance_claimed_server_with_the_marker_removed_reads_hosted|compliance_partner_claim_record_without_a_marker_reads_hosted" k2-daemon

echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
