#!/usr/bin/env bash
# Fenced sessions' terminal devices (root helper protocol 22, k2-ptyd
# 0.3.0): the bites. Each one breaks one line, runs the tests that pin it,
# and expects them to FAIL; then the file is put back. Run on a Linux
# compute node from a clean checkout (the ptyd tests read /dev/pts):
#   bash scripts/test/agent-terminal-devices-bites.sh
# BITES=<word> runs only the bites whose name holds it (root, daemon, core,
# ptyd).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
TMP="$(mktemp -d "${TMPDIR:-/tmp}/terminal-devices-bites.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# bite <name> <file> <old> <new> <nextest filter regex> <package> [test target: lib (default) or an integration test's name]
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5" pkg="$6" target="${7:-lib}"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "$TMP/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found once (stale bite)"; fail=$((fail + 1)); cp "$TMP/bite.bak" "$file"; return
    fi
    local sel=(--lib)
    [ "$target" = lib ] || sel=(--test "$target")
    if cargo nextest run -p "$pkg" "${sel[@]}" --no-fail-fast -E "test(/$filter/)" >"$TMP/bite.log" 2>&1; then
        echo "BITE $name: NOT caught (the tests still pass)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$TMP/bite.log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$TMP/bite.log" | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "^\s+FAIL " "$TMP/bite.log" | sed 's/^/    /'; pass=$((pass + 1))
    fi
    cp "$TMP/bite.bak" "$file"
}

H=crates/k2-root-helper/src/agents_scope.rs
bite "root: a fenced scope gets no device program" "$H" \
    "if let Err(why) = attach_devices(ctx, &want, own) {" "if let Err(why) = Ok::<(), String>(()) {" \
    "a_fenced_scope_gets_the_device_program_for_its_own_pty" k2-root-helper
bite "root: an open scope gets the device program too" "$H" \
    "if kind == Kind::Open {" "if false && kind == Kind::Open {" \
    "an_open_scope_gets_no_device_program" k2-root-helper
bite "root: a failed attach leaves the scope running" "$H" \
    "        let _ = stop_no_block(ctx, &name);
        return Err(Fail::state(format!(\"agents scope refused: the terminal device rule:" \
    "        return Err(Fail::state(format!(\"agents scope refused: the terminal device rule:" \
    "a_failed_attach_stops_the_scope_and_refuses" k2-root-helper
bite "root: agents empty kills nothing" "$H" \
    "d.write_existing(OsStr::new(\"cgroup.kill\"), b\"1\")" "Ok::<(), std::io::Error>(())" \
    "agents_empty_kills_the_scope_and_answers_empty_on_populated_0" k2-root-helper
bite "root: agents empty answers empty without populated 0" "$H" \
    "Ok(Some(b)) if populated(&b) == Some(false) =>" "Ok(Some(_)) =>" \
    "agents_empty_answers_not_empty_while_the_scope_is_populated" k2-root-helper
bite "root: a pty number read as its low 8 bits" "$H" \
    "let minor = (rdev & 0xff) | ((rdev >> 12) & 0xffff_ff00);" "let minor = rdev & 0xff;" \
    "pty_numbers_past_255_are_read_and_matched_in_full|this_kernel_numbers_ptys_past_255_under_major_136" k2-root-helper
bite "root: the own pty made from the number's low 8 bits" "$H" \
    "        own_pty(major, minor)
    });" "        own_pty(major, minor & 0xff)
    });" \
    "pty_numbers_past_255_are_read_and_matched_in_full" k2-root-helper
bite "root: helper version without namespaces.agentttys" crates/k2-root-helper/src/core.rs \
    "\"compliance\": true, \"agentttys\": true}" "\"compliance\": true}" \
    "version_announces_agentttys_at_protocol_22" k2-root-helper
bite "root: the helper answers 21" crates/k2-root-proto/src/version.rs \
    "pub const PROTOCOL: u32 = 22;" "pub const PROTOCOL: u32 = 21;" \
    "version_announces_agentttys_at_protocol_22|compliance_rides_protocol_21_never_20" k2-root-helper

D=crates/k2-daemon/src/agent_isolation.rs
bite "daemon: the number alone turns the device mode on" "$D" \
    "st.usable(k2_root_proto::agent_devices::MIN_PROTOCOL) && ns" "st.usable(k2_root_proto::agent_devices::MIN_PROTOCOL) && (ns || true)" \
    "terminal_devices_need_protocol_22_its_flag_and_scope_placement" k2-daemon
bite "daemon: a 21 helper is taken for 22" "$D" \
    "st.usable(k2_root_proto::agent_devices::MIN_PROTOCOL) && ns" "st.usable(21) && ns" \
    "terminal_devices_need_protocol_22_its_flag_and_scope_placement|a_21_helper_turns_agents_empty_and_the_device_rule_off" k2-daemon
bite "daemon: the device mode without scopes placed" "$D" \
    "(served, served && placing)" "(served, served)" \
    "terminal_devices_need_protocol_22_its_flag_and_scope_placement" k2-daemon
bite "daemon: the shared mode reads as the device rule" "$D" \
    "\"state\": \"shared\"," "\"state\": \"device\"," \
    "status_has_a_terminals_row" k2-daemon

C=crates/k2-core/src/agent_pty_hold.rs
bite "core: agents empty sent to a helper that doesn't serve it" crates/k2-core/src/agent_scope.rs \
    "    if !served {" "    if false && !served {" \
    "agents_empty_is_sent_only_where_the_helper_serves_it" k2-core
bite "core: released on any answer" "$C" \
    "            Ok(true) => {
                let r = h.release.take()" "            Ok(_) => {
                let r = h.release.take()" \
    "a_held_pty_is_released_only_on_a_confirmed_empty|exited_then_empty_then_release_and_not_empty_keeps_it_held" k2-core
bite "core: a held ptyd session acked at its exit" "$C" \
    "    match key {
        // Already with the sweeper" "    match key.filter(|_| false) {
        // Already with the sweeper" \
    "exited_then_empty_then_release_and_not_empty_keeps_it_held" k2-core
bite "core: a kill after the exit acks a held ptyd session" "$C" \
    "None if lock(&PTYD_PENDING).contains(sid) => {}" "None if false && lock(&PTYD_PENDING).contains(sid) => {}" \
    "exited_then_empty_then_release_and_not_empty_keeps_it_held" k2-core
bite "core: an in-process master closed at the session's end" "$C" \
    "if let Some((key, fd)) = taken {" "if let Some((key, fd)) = taken.filter(|_| false) {" \
    "an_in_process_master_is_closed_only_after_a_confirmed_empty" k2-core
bite "core: no hold in the device mode" "$C" \
    "(iso.fence && spec[\"terminals\"][\"mode\"] == mode)" "(false && iso.fence && spec[\"terminals\"][\"mode\"] == mode)" \
    "hold_key_needs_the_device_mode_and_a_fenced_scope" k2-core

P=crates/k2-ptyd/src/server.rs
bite "ptyd: the master closes at the exit with hold_pty" "$P" \
    "        if s.hold_pty {
            self.held.insert(" "        if false && s.hold_pty {
            self.held.insert(" \
    "hold_pty_keeps_the_master_after_the_child_exits_until_release_pty" k2-ptyd ptyd
bite "ptyd: release_pty releases nothing" "$P" \
    "if self.held.remove(&proto::held_pty_name(&sid)).is_some() {" "if self.held.get(&proto::held_pty_name(&sid)).is_some() {" \
    "hold_pty_keeps_the_master_after_the_child_exits_until_release_pty" k2-ptyd ptyd
bite "ptyd: the hold lost in a self-upgrade" crates/k2-ptyd/src/server/upgrade.rs \
    "hold_pty: rec.hold_pty," "hold_pty: false," \
    "a_hold_survives_ptyds_self_upgrade" k2-ptyd ptyd
bite "ptyd: an older ptyd taken for one that holds" crates/k2-ptyd/src/proto.rs \
    "pub const HOLD_PTY_SINCE: &str = \"0.3.0\";" "pub const HOLD_PTY_SINCE: &str = \"0.2.0\";" \
    "only_a_ptyd_from_hold_pty_since_holds_a_pty" k2-ptyd

echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
