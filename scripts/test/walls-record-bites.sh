#!/usr/bin/env bash
# 0.47.1 agent walls, record mode (W-B1): the bites. Each one takes away
# one rule, runs the tests that pin it, and expects them to FAIL; then the
# file is put back from its copy and checked by hash. Run on a Linux
# compute node from a clean checkout of the branch:
#   bash scripts/test/walls-record-bites.sh
#   (BITES='<words>|<words>': only the bites whose names hold one of them)
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
bak="$(mktemp)"; log="$(mktemp)"

# bite <name> <file> <old> <new> <crate> <cargo test args...>
bite() {
    local name="$1" file="$2" old="$3" new="$4" crate="$5"; shift 5
    local want=0 pat sum
    IFS='|' read -ra pats <<< "${BITES:-}"
    [ "${#pats[@]}" -eq 0 ] && want=1
    for pat in "${pats[@]}"; do case "$name" in *"$pat"*) want=1 ;; esac; done
    [ "$want" = 1 ] || return
    cp "$file" "$bak"
    sum="$(sha256sum "$file" | cut -d' ' -f1)"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found once (stale bite)"; fail=$((fail + 1)); cp "$bak" "$file"; return
    fi
    if cargo test -p "$crate" "$@" >"$log" 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$log" | head -20; fail=$((fail + 1))
    elif ! grep -q "test result: FAILED" "$log"; then
        echo "BITE $name: no test failed (filter?)"; tail -15 "$log"; fail=$((fail + 1))
    else
        echo "BITE $name: caught ($(grep -c ' FAILED$' "$log") failing)"; pass=$((pass + 1))
    fi
    cp "$bak" "$file"
    if [ "$(sha256sum "$file" | cut -d' ' -f1)" != "$sum" ]; then
        echo "BITE $name: $file did NOT come back to its hash"; fail=$((fail + 1))
    fi
}

R=crates/k2-daemon/src/agent_walls_record.rs
I=crates/k2-daemon/src/agent_isolation.rs
W=crates/k2-core/src/agent_walls.rs
F=crates/k2-core/src/agent_fence.rs

# The never-refuse rule: record mode keeps the refusal.
bite "never-refuse: record mode refuses" "$R" \
    "            record();
            None" \
    "            record();
            Some(refusal)" \
    k2-daemon --lib -- agent_walls_record::tests::record_mode_refuses_nothing_and_records_each

# A passport wall that skips the gate (the session socket's peer check).
bite "gate: the socket peer check skips would_refuse" "$I" \
    "            crate::agent_walls_record::would_refuse(bound, k2_core::agent_walls::Kind::PassportPeer, \"the session socket\", ())?;" \
    "" \
    k2-daemon --lib -- agent_walls_record::tests::every_passport_wall_goes_through_the_gate

# The same for the TCP wall.
bite "gate: the TCP wall skips would_refuse" "$I" \
    "        crate::agent_walls_record::would_refuse(&ws, k2_core::agent_walls::Kind::PassportTcp, route, ())?;" \
    "" \
    k2-daemon --lib -- agent_walls_record::tests::every_passport_wall_goes_through_the_gate

# The marker gate: record mode on a self-hosted server.
bite "marker: record mode without the marker" "$R" \
    "    if st[\"available\"].as_bool() != Some(true) {" \
    "    if false {" \
    k2-daemon --lib -- agent_walls_record::tests::record_mode_by_default_only_with_the_marker_and_nothing_else_deciding

# The root shell's off ignored.
bite "root off: ownerRecordOff ignored" "$R" \
    "    if st[\"ownerRecordOff\"].as_bool() != Some(false) {" \
    "    if false {" \
    k2-daemon --lib -- agent_walls_record::tests::record_mode_by_default_only_with_the_marker_and_nothing_else_deciding

# The owner's choice ignored (the owner's off still starts record mode).
bite "owner off: record mode after the owner's off" "$R" \
    "        OwnerChoice::Off => return Err(\"the owner turned agent scopes off\".into())," \
    "        OwnerChoice::Off => {}" \
    k2-daemon --lib -- agent_walls_record::tests::record_mode_by_default_only_with_the_marker_and_nothing_else_deciding

# Record mode running the full setup (the bus policy, the drop-in).
bite "setup: the full setup in record mode" "$R" \
    "    host.agents(&[\"setup\", \"record\"])" \
    "    host.agents(&[\"setup\"])" \
    k2-daemon --lib -- agent_walls_record::tests::start_sets_up_the_record_slices_then_reads_the_layout

# Record mode's scopes bringing the nft table, the kernel default and the
# device mode on.
bite "enforcing: record scopes count as the owner's" "$W" \
    "    placing && mode != Mode::Record" \
    "    placing" \
    k2-core --lib -- agent_walls::tests::record_mode_scopes_never_bring_the_enforcing_rules_on

# A token reaching the record file.
bite "token: no id folding" "$W" \
    "        if id_like { \"<id>\".to_string() } else { w.to_string() }" \
    "        if id_like { w.to_string() } else { w.to_string() }" \
    k2-core --lib -- agent_walls::tests::the_file_never_holds_the_token_it_was_handed

# Degrading beside the terminal device rule.
bite "degrade: beside the device rule" "$F" \
    "    if spec.terminals.is_some_and(|t| t.mode == crate::agent_terminals::Mode::Device) {" \
    "    if false {" \
    k2-core --lib -- agent_walls::degrade_tests::a_degrade_file_only_where_the_session_can_run_unplaced

# The vault socket refusing the scope-only case in record mode.
V=crates/k2-daemon/src/vault/human.rs
bite "vault: record mode refuses the scope-only case" "$V" \
    "        Err(Refusal::AgentCgroup) if recording && scope.is_some() => {" \
    "        Err(Refusal::AgentCgroup) if false => {" \
    k2-daemon --lib -- vault::human::record_tests::record_mode_records_the_scope_only_case_and_takes_it

# ... or taking an older layout's leaf too (refused before record mode).
bite "vault: record mode takes an agents' leaf" "$V" \
    "        Err(Refusal::AgentCgroup) if recording && scope.is_some() => {" \
    "        Err(Refusal::AgentCgroup) if recording => {" \
    k2-daemon --lib -- vault::human::record_tests::record_mode_still_refuses_what_it_refused_before_the_scopes

# The owner notice filed on a sentinel project.
bite "notice: a sentinel project" "$R" \
    ".find(|s| !s.is_empty() && !s.starts_with('_'))" \
    ".find(|s| !s.is_empty())" \
    k2-daemon --lib -- agent_walls_record::tests::the_notice_goes_to_kessel_or_the_oldest_workspace_never_a_sentinel

# Record mode on without the switch (held back in this release).
bite "switch: record mode without K2_AGENT_WALLS_RECORD" "$R" \
    "    if !f.switch {" \
    "    if false {" \
    k2-daemon --lib -- agent_walls_record::tests::record_mode_waits_for_the_switch_and_asks_root_nothing_without_it

# The earlier-helper answer read as enrolled (no owner line).
bite "earlier helper: read as enrolled" "$W" \
    "        Some(b) if b.starts_with(EARLIER_HELPER_ANSWER) => RecordEnrol::HelperUpdated," \
    "        Some(b) if b.starts_with(EARLIER_HELPER_ANSWER) => RecordEnrol::Added," \
    k2-core --lib -- agent_walls::tests::a_record_enrolments_answer_reads_as_the_owners_line

echo "walls-record bites: $pass caught, $fail not"
rm -f "$bak" "$log"
[ "$fail" = 0 ]
