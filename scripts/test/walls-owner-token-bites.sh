#!/usr/bin/env bash
# Agent walls W-B3 (owner-token use from agent sessions, recorded): the
# bites. Each one takes away one rule, runs the tests that pin it, and
# expects them to FAIL; then the file is put back from its copy and checked
# by hash. Run on a Linux compute node from a clean checkout of the branch:
#   bash scripts/test/walls-owner-token-bites.sh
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
    if cargo test --locked -p "$crate" "$@" >"$log" 2>&1; then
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

M=crates/k2-daemon/src/agent_walls_owner_token.rs
T=agent_walls_owner_token::tests

# The switch: record without K2_AGENT_WALLS_RECORD=1.
bite "gate: records without the switch" "$M" \
    "    switch && mode != Mode::Off" \
    "    mode != Mode::Off" \
    k2-daemon --lib -- "$T::the_gate_needs_the_switch_and_the_walls_on"

# The switch, end to end: worth_checking lets a test peer through without it.
bite "gate: the dispatcher looks up without the switch" "$M" \
    "        if test_peer(peer.port()).is_some() {
            return switch_on();" \
    "        if test_peer(peer.port()).is_some() {
            return true;" \
    k2-daemon --lib -- "$T::held_back_without_the_switch_and_recorded_with_it"

# One lookup per connection: the answer isn't kept.
bite "cost: a lookup per request" "$M" \
    "                let _ = CONN.try_with(|c| *c.borrow_mut() = Some(f.clone()));" \
    "                let _ = f.clone();" \
    k2-daemon --lib -- "$T::held_back_without_the_switch_and_recorded_with_it"

# The time bound: the walk ignores its deadline.
bite "cost: the walk ignores its deadline" "$M" \
    "            if out.len() >= WALK_MAX || Instant::now() >= deadline {" \
    "            if out.len() >= WALK_MAX {" \
    k2-daemon --lib -- "$T::a_lookup_past_its_deadline_names_no_agent"

# The count bound: the /proc walk reads every listed process.
bite "cost: the proc walk has no cap" "$M" \
    "                if read >= super::PROC_PIDS_MAX || Instant::now() >= deadline {" \
    "                if Instant::now() >= deadline {" \
    k2-daemon --lib -- "$T::the_proc_walk_reads_at_most_its_cap_of_processes"

# Classify skipped: any cgroup the id names counts as an agent.
bite "lookup: classify skipped" "$M" \
    "            return match cgroup_by_id(p.fs_root, &roots, id, deadline) {
                Some(rel) => classify(p.avail, &rel)," \
    "            return match cgroup_by_id(p.fs_root, &roots, id, deadline) {
                Some(_) => Found::Agent(\"wsA\".into())," \
    k2-daemon --lib -- "$T::the_sockets_cgroup_id_names_the_agent_and_nothing_else"

# The row: the query kept in the route.
bite "row: the query kept" "$M" \
    "    let p = path.split(['?', '#']).next().unwrap_or(\"\");" \
    "    let p = path;" \
    k2-daemon --lib -- "$T::what_is_channel_method_and_path_only"

# The row: the method dropped.
bite "row: the method dropped" "$M" \
    "    format!(\"{channel} {m} {}\", route_what(path, owner_token))" \
    "    let _ = m;
    format!(\"{channel} {}\", route_what(path, owner_token))" \
    k2-daemon --lib -- "$T::a_record_row_holds_only_agent_kind_time_channel_method_and_path"

# The row: the token kept in a path.
bite "row: the token kept in a path" "$M" \
    "    p.replace(owner_token, REDACTED)" \
    "    p.to_string()" \
    k2-daemon --lib -- "$T::a_route_with_the_token_in_it_is_kept_without_it"

rm -f "$bak" "$log"
echo "BITES: $pass caught, $fail not"
[ "$fail" -eq 0 ]
