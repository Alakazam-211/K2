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
    "if kind == Kind::Open || !devices {" "if false && kind == Kind::Open {" \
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
    "pub const PROTOCOL: u32 = 24;" "pub const PROTOCOL: u32 = 21;" \
    "version_announces_agentttys_at_protocol_22|compliance_rides_protocol_21_never_20" k2-root-helper

D=crates/k2-daemon/src/agent_isolation.rs
bite "daemon: the number alone turns the device mode on" "$D" \
    "st.usable(k2_root_proto::agent_devices::MIN_PROTOCOL) && ns" "st.usable(k2_root_proto::agent_devices::MIN_PROTOCOL) && (ns || true)" \
    "terminal_devices_need_protocol_22_its_flag_and_scope_placement" k2-daemon
bite "daemon: a 21 helper is taken for 22" "$D" \
    "st.usable(k2_root_proto::agent_devices::MIN_PROTOCOL) && ns" "st.usable(21) && ns" \
    "terminal_devices_need_protocol_22_its_flag_and_scope_placement|a_21_helper_turns_agents_empty_and_the_device_rule_off" k2-daemon
bite "daemon: the device mode without scopes placed" "$D" \
    "(served, served && placing && loads)" "(served, served && loads)" \
    "terminal_devices_need_protocol_22_its_flag_and_scope_placement" k2-daemon
bite "daemon: the shared mode reads as the device rule" "$D" \
    "    let mut v = if f.device {" "    let mut v = if f.device || true {" \
    "status_has_a_terminals_row" k2-daemon
bite "daemon MUST 2: EndAgents shuts ptyd down without emptying the held scopes" crates/k2-daemon/src/daemon_stop.rs \
    "    match k2_core::terminal::ptyd::empty_held_before_shutdown(owner) {" "    match Ok::<usize, String>(0) {" \
    "every_ptyd_shutdown_empties_the_held_scopes_first" k2-daemon
bite "daemon MUST 3: no boot sweep" crates/k2-daemon/src/daemon_main.rs \
    "    crate::agent_isolation::sweep_terminal_scopes_at_boot();" "" \
    "the_terminal_scope_sweep_runs_after_adoption_and_before_ready" k2-daemon
bite "daemon MUST 4: fenced sessions without the rule not counted" "$D" \
    "s[\"kind\"] == \"fenced\" && s[\"devices\"].as_u64() == Some(0)" "s[\"kind\"] == \"fenced\" && s[\"devices\"].as_u64() == Some(99)" \
    "the_terminals_row_counts_fenced_sessions_without_the_rule" k2-daemon
bite "daemon MUST 5: no kernel qualifier below Landlock ABI 6" "$D" \
    "if f.landlock_abi.is_none_or(|a| a < SIGNAL_SCOPE_ABI) {" "if false && f.landlock_abi.is_none_or(|a| a < SIGNAL_SCOPE_ABI) {" \
    "below_landlock_abi_6_the_row_says_the_rule_needs_the_daemon_and_ptyd_running" k2-daemon
bite "daemon SHOULD 8: a failed probe still gives the device mode" "$D" \
    "(served, served && placing && loads)" "(served, served && placing)" \
    "terminal_devices_need_protocol_22_its_flag_and_scope_placement" k2-daemon
bite "core MUST 1: the device mode in the daemon or on an older ptyd" crates/k2-core/src/agent_pty_hold.rs \
    "ptyd_version.is_some_and(k2_ptyd::proto::holds_pty)" "ptyd_version.is_none() || ptyd_version.is_some()" \
    "the_device_mode_needs_a_ptyd_that_holds_the_terminal" k2-core
bite "core MUST 1: the ptyd minimum left below the hold" crates/k2-core/src/terminal/ptyd/mod.rs \
    "pub const MIN_PTYD_VERSION: &str = \"0.3.0\";" "pub const MIN_PTYD_VERSION: &str = \"0.1.0\";" \
    "upgrade_only_when_needed_and_newer_and_never_down" k2-core
bite "core MUST 2: a shutdown with a scope not confirmed empty" crates/k2-core/src/agent_pty_hold.rs \
    "    if !not.is_empty() {
        return Err(not.join(\"; \"));" "    if false && !not.is_empty() {
        return Err(not.join(\"; \"));" \
    "a_ptyd_shutdown_needs_every_held_scope_empty_first" k2-core
bite "core MUST 3: the boot sweep skips unclaimed scopes" crates/k2-core/src/agent_pty_hold.rs \
    "for k in recorded.iter().filter(|k| !claimed.contains(k)) {" "for k in recorded.iter().filter(|k| !claimed.contains(k) && false) {" \
    "the_boot_sweep_empties_every_unclaimed_recorded_scope" k2-core
bite "core MUST 3: a lost ptyd leaves nothing unsettled" crates/k2-core/src/agent_pty_hold.rs \
    "terminal is free before its scope is empty\", k.ws, k.id);
        mark_unsettled(k);" "terminal is free before its scope is empty\", k.ws, k.id);
        let _ = k;" \
    "a_lost_ptyd_unsettles_the_scope_until_the_spawn_gate_empties_it" k2-core
bite "ptyd MUST 2: a plain shutdown frees a held terminal" crates/kessel-pty/src/server.rs \
    "if !end_sessions && holding > 0 {" "if false && !end_sessions && holding > 0 {" \
    "a_plain_shutdown_is_refused_while_a_terminal_is_held" k2-ptyd ptyd
bite "root MUST 4: layout reports no device programs" "$H" \
    "\"devices\": devices," "\"devices\": devices.map(|_| 0u32)," \
    "agents_layout_counts_each_scopes_device_programs_and_probes_a_load" k2-root-helper
bite "root SHOULD 8: layout says the program loads where it doesn't" "$H" \
    "\"devicesProbe\": match ctx.devices.probe() { Ok(()) => \"ok\".to_string(), Err(e) => e }," "\"devicesProbe\": \"ok\"," \
    "agents_layout_counts_each_scopes_device_programs_and_probes_a_load" k2-root-helper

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

P=crates/kessel-pty/src/server.rs
bite "ptyd: the master closes at the exit with hold_pty" "$P" \
    "        if s.hold_pty {
            self.held.insert(" "        if false && s.hold_pty {
            self.held.insert(" \
    "hold_pty_keeps_the_master_after_the_child_exits_until_release_pty" k2-ptyd ptyd
bite "ptyd: release_pty releases nothing" "$P" \
    "if self.held.remove(&proto::held_pty_name(&sid)).is_some() {" "if self.held.get(&proto::held_pty_name(&sid)).is_some() {" \
    "hold_pty_keeps_the_master_after_the_child_exits_until_release_pty" k2-ptyd ptyd
bite "ptyd: the hold lost in a self-upgrade" crates/kessel-pty/src/server/upgrade.rs \
    "hold_pty: rec.hold_pty," "hold_pty: false," \
    "a_hold_survives_ptyds_self_upgrade" k2-ptyd ptyd
bite "ptyd: an older ptyd taken for one that holds" crates/kessel-pty/src/proto.rs \
    "pub const HOLD_PTY_SINCE: &str = \"0.3.0\";" "pub const HOLD_PTY_SINCE: &str = \"0.2.0\";" \
    "only_a_ptyd_from_hold_pty_since_holds_a_pty" kessel-pty

AD=crates/k2-root-proto/src/agent_devices.rs
bite "proto SHOULD 1: hvc consoles open" "$AD" \
    "pub const REFUSED_MAJORS: [u32; 6] = [2, 3, 4, 7, 204, 229];" "pub const REFUSED_MAJORS: [u32; 6] = [2, 3, 4, 7, 204, 4];" \
    "hvc_and_low_density_serial_consoles_are_refused|the_programs_exact_bytes" k2-root-proto
bite "proto SHOULD 2: the program changes unseen" "$AD" \
    "    p.push(I::J(JGT_K, 3, *PTS_MAJORS.end() as i32, To::Allow));" "    p.push(I::J(JGT_K, 3, 144, To::Allow));" \
    "the_programs_exact_bytes" k2-root-proto

bite "root SHOULD 7: the program attached without the daemon asking" "$H" \
    "if kind == Kind::Open || !devices {" "if kind == Kind::Open {" \
    "a_fenced_scope_gets_the_program_only_when_the_daemon_asks" k2-root-helper
bite "ptyd N1: the orphan timeout frees a held terminal" crates/kessel-pty/src/server.rs \
    "                    self.keep_holds = true;
" "" \
    "the_orphan_timeout_keeps_a_held_terminal_until_an_owner_releases_it" k2-ptyd ptyd
bite "core N2: the gate lets a terminal start with an unsettled number free" "$C" \
    "        return Err(format!(
            \"a fenced session's scope" "        if true { continue; }
        return Err(format!(
            \"a fenced session's scope" \
    "the_spawn_gate_refuses_while_a_scope_with_no_known_number_is_unsettled" k2-core
bite "core N2: an unsettled number not kept out of use" "$C" \
    "        lock(&BURNED).insert(k.clone(), fd);" "        drop(fd);" \
    "an_unsettled_scopes_number_is_kept_out_of_use_until_its_scope_is_empty" k2-core
bite "core N2: a burned number never comes back" "$C" \
    "    if lock(&BURNED).remove(key).is_some() {" "    if lock(&BURNED).get(key).is_some() {" \
    "an_unsettled_scopes_number_is_kept_out_of_use_until_its_scope_is_empty" k2-core
bite "daemon N2: numbers kept out of use not counted in the row" "$D" \
    "    if f.burned > 0 {" "    if f.burned > 99 {" \
    "the_terminals_row_counts_numbers_kept_out_of_use" k2-daemon
bite "core wiring: no spawn gate" crates/k2-core/src/terminal/daemon_pty.rs \
    "        crate::agent_pty_hold::settle_before_spawn().map_err(io::Error::other)?;" "" \
    "the_spawn_path_and_ptyd_loss_are_wired" k2-core
bite "core wiring: a lost ptyd unsettles nothing" crates/k2-core/src/terminal/ptyd/client.rs \
    "                crate::agent_pty_hold::ptyd_gone();" "" \
    "the_spawn_path_and_ptyd_loss_are_wired" k2-core
bite "core wiring: the device decision doesn't reach the wrap" crates/k2-core/src/terminal/daemon_pty.rs \
    "crate::agent_cgroup::wrap_with(iso, program, args, &program_env, device_ok)" "crate::agent_cgroup::wrap_with(iso, program, args, &program_env, true)" \
    "the_spawn_path_and_ptyd_loss_are_wired" k2-core

bite "daemon NEW-1: the boot sweep claims no exited session that still holds its terminal" "$D" \
    "    v.extend(exited.iter().filter_map(|s| k2_core::agent_pty_hold::from_meta(&s.meta)));" "    let _ = exited;" \
    "an_exited_ptyd_session_that_still_holds_its_terminal_claims_its_scope" k2-daemon
bite "daemon NEW-1: the boot sweep reads only running sessions" "$D" \
    "    let claimed = claimed_keys(&k2_core::terminal::ptyd::adopt::running(), &k2_core::terminal::ptyd::adopt::exited(), &k2_core::agent_scope::scope_of_pid);" \
    "    let claimed = claimed_keys(&k2_core::terminal::ptyd::adopt::running(), &[], &k2_core::agent_scope::scope_of_pid);" \
    "the_terminal_scope_sweep_runs_after_adoption_and_before_ready" k2-daemon
bite "core NEW-2: a lost ptyd misses the holds a sweep has out" "$C" \
    "        keys.extend(lock(&SWEEPING).iter().cloned());" "" \
    "a_ptyd_lost_during_a_sweep_unsettles_the_scopes_the_sweep_has_out" k2-core
bite "core NEW-2: a sweep keeps no note of the holds it has out" "$C" \
    "        *lock(&SWEEPING) = g.iter().map(|h| h.key.clone()).collect();" "" \
    "a_ptyd_lost_during_a_sweep_unsettles_the_scopes_the_sweep_has_out" k2-core
bite "core NEW-3: the spawn gate doesn't try again to keep a number out of use" "$C" \
    "            if kept || matches!(try_burn(&k), Ok(Some(_))) {" "            if kept {" \
    "the_spawn_gate_keeps_a_number_out_of_use_once_it_is_free" k2-core
bite "core NEW-3: the sweeper doesn't try again to keep a number out of use" "$C" \
    "            match try_burn(&k) {
                Ok(Some(n)) =>" "            match Ok::<Option<u32>, String>(None) {
                Ok(Some(n)) =>" \
    "the_sweeper_keeps_a_number_out_of_use_once_it_is_free" k2-core
bite "core NEW-3: a number taken after its scope settled stays kept" "$C" \
    "    if unsettled.contains(k) {
        lock(&BURNED).insert(k.clone(), fd);" "    if true || unsettled.contains(k) {
        lock(&BURNED).insert(k.clone(), fd);" \
    "a_number_taken_as_its_scope_settles_goes_back" k2-core
bite "core nit: place keeps no ownPty" crates/k2-core/src/agent_scope.rs \
    "        crate::agent_pty_hold::note_own_pty(&crate::agent_pty_hold::HoldKey { ws: ws.to_string(), id: plan.id.clone() }, major, n);" "        let _ = (major, n);" \
    "place_records_the_sessions_own_pty_number" k2-core
bite "core nit: an own pty of any major recorded" "$C" \
    "    if major != PTS_MAJOR {" "    if false && major != PTS_MAJOR {" \
    "place_records_the_sessions_own_pty_number" k2-core
bite "core wiring: a session's lost ptyd unsettles nothing" crates/k2-core/src/terminal/ptyd/io.rs \
    "            crate::agent_pty_hold::ptyd_lost(&self.sid);" "" \
    "the_spawn_path_and_ptyd_loss_are_wired" k2-core
bite "core wiring: a device-mode session isn't recorded" crates/k2-core/src/terminal/daemon_pty.rs \
    "                    crate::agent_pty_hold::record(k);" "                    let _ = k;" \
    "the_spawn_path_and_ptyd_loss_are_wired" k2-core
bite "daemon nit: the row doesn't say new terminals are refused" "$D" \
    "    if f.refusing > 0 {" "    if f.refusing > 99 {" \
    "the_terminals_row_says_new_terminals_are_refused_while_a_number_is_not_kept" k2-daemon

echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
