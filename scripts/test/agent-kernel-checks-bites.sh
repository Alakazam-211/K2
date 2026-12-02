#!/usr/bin/env bash
# Agent Isolation kernel checks (root helper protocol 23; on by default where
# the server supports them and the folder fence is on): the bites. Each one
# breaks one piece of wiring, runs the tests that pin it, and expects them to
# FAIL; then the file is put back.
# Run on a Linux compute node from a clean checkout:
#   bash scripts/test/agent-kernel-checks-bites.sh
# BITES=<regex> runs only the bites whose name matches it (grep -E: "^proto",
# "^root", "^daemon (T-S5|T-S13)", "^core", "^(root|daemon) default:").
# The log's first and last lines name the commit (git, or K2_BITES_COMMIT
# where the checkout has no .git).
# A bite's <old> may hold several edits, separated by a line "|||" in both
# <old> and <new>, applied in order (each must be found exactly once).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
commit="$(git rev-parse HEAD 2>/dev/null || true)"
[ -n "$commit" ] || commit="${K2_BITES_COMMIT:-unknown: no git checkout and no K2_BITES_COMMIT}"
echo "kernel checks bites at commit $commit${BITES:+ (only: $BITES)}"
pass=0; fail=0
TMP="$(mktemp -d "${TMPDIR:-/tmp}/kernel-checks-bites.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# bite <name> <file> <old> <new> <test filter regex> <package>
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5" pkg="$6"
    if [ -n "${BITES:-}" ] && ! printf '%s\n' "$name" | grep -qE -- "$BITES"; then return; fi
    cp "$file" "$TMP/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
olds, news = old.split("\n|||\n"), new.split("\n|||\n")
if len(olds) != len(news):
    sys.exit(1)
for o, n in zip(olds, news):
    if s.count(o) != 1:
        sys.exit(1)
    s = s.replace(o, n, 1)
open(p, "w").write(s)
PY
    then
        echo "BITE $name: the line to break wasn't found once (stale bite)"; fail=$((fail + 1)); cp "$TMP/bite.bak" "$file"; return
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

P=crates/k2-root-proto/src/agent_badge/progs.rs
O=crates/k2-root-proto/src/agent_badge/objects.rs
M=crates/k2-root-proto/src/agent_badge.rs
H=crates/k2-root-helper/src/agents_badge.rs
S=crates/k2-root-helper/src/agents_scope.rs

bite "proto B-K7: the outside path refuses" "$P" \
    '    a.mark(outside_done);
    a.mov_k(R0, 0, "r0 = 0");' \
    '    a.mark(outside_done);
    a.mov_k(R0, ECONNREFUSED_NEG, "r0 = 0");' \
    "the_outside_path_returns_0_on_every_exit|an_outside_caller_is_never_refused" k2-root-proto
bite "proto M1 (T-K12): any caller in a scope judged, not only enrolled ones" "$P" \
    '    a.jmp_k(JEQ_K, R0, 0, outside, OUTSIDE_COMMENT);
    a.ldx_w(R7, R0, 0, "r7 = the caller'"'"'s agent id");' \
    '    a.jmp_k(JEQ_K, R9, 0, outside, OUTSIDE_COMMENT);
    a.mov_k(R7, 99, "r7 = the caller'"'"'s agent id");' \
    "an_outside_caller_is_never_refused" k2-root-proto
bite "proto round 4: the caller judged by where its socket was made" "$P" \
    '    caller_scope(&mut a);
    a.mov_x(R9, R0, "r9 = the caller'"'"'s scope id");' \
    '    let own_done = a.label();
    a.ldx_dw(R9, R1, 0, "the caller'"'"'s own socket (1st argument)");
    sock_scope_id(&mut a, R9, R9, R7, own_done);
    a.mark(own_done);' \
    "the_caller_is_judged_by_its_task_not_where_its_socket_was_made" k2-root-proto
bite "proto B1 (T-C3): the pty number read as 8 bits" "$P" \
    '    a.ldx_w(R7, R1, DEV_MINOR, "r7 = minor (all 32 bits: a pty'"'"'s whole number)");' \
    '    a.ldx_w(R7, R1, DEV_MINOR, "r7 = minor (all 32 bits: a pty'"'"'s whole number)");
    a.and32_k(R7, 0xff, "low 8 bits");' \
    "dev_matches_the_whole_pty_number_past_256_and_1024" k2-root-proto
bite "proto B2 (T-C3): the pty number read as 10 bits" "$P" \
    '    a.ldx_w(R7, R1, DEV_MINOR, "r7 = minor (all 32 bits: a pty'"'"'s whole number)");' \
    '    a.ldx_w(R7, R1, DEV_MINOR, "r7 = minor (all 32 bits: a pty'"'"'s whole number)");
    a.and32_k(R7, 0x3ff, "low 10 bits");' \
    "dev_matches_the_whole_pty_number_past_256_and_1024" k2-root-proto
bite "proto T-C13: k2b_dev's compares accept 0" "$P" \
    '    a.jmp_k(JEQ_K, R8, 0, deny, "tag 0 (nobody'"'"'s): refuse");
|||
    a.jmp_k(JEQ_K, R1, 0, deny, "agent id 0: refuse");' \
    '
|||
' \
    "dev_never_matches_tag_0_or_an_unenrolled_scope" k2-root-proto
bite "proto T-C13: k2b_unix takes agent 0 as enrolled" "$P" \
    '    a.jmp_k(JEQ_K, R7, 0, outside, "agent id 0: count only");' \
    '' \
    "unix_never_matches_agent_0" k2-root-proto
bite "proto T-C14: the caller's own cgroup instead of its scope" "$P" \
    '    a.call(HELPER_CURRENT_ANCESTOR_CGROUP_ID, "r0 = the caller'"'"'s cgroup at the scope level (0 above it)");' \
    '    a.call(80, "r0 = the caller'"'"'s own cgroup");' \
    "a_child_cgroup_of_a_scope_tags_for_the_scopes_agent|dev_opens_a_pty_only_for_the_agent_that_made_it|unix_allows_own_scope" k2-root-proto
bite "proto T-C11: pty_new without the host devpts check" "$P" \
    '"r7 = index, the new pty'"'"'s number (2nd argument)");
    host_devpts(&mut a, out);' \
    '"r7 = index, the new pty'"'"'s number (2nd argument)");' \
    "a_private_devpts_never_tags_or_clears_host_numbers" k2-root-proto
bite "proto T-C11: pty_kill without the host devpts check" "$P" \
    '"r7 = idx, the freed pty'"'"'s number (2nd argument)");
    host_devpts(&mut a, out);' \
    '"r7 = idx, the freed pty'"'"'s number (2nd argument)");' \
    "a_private_devpts_never_tags_or_clears_host_numbers" k2-root-proto
bite "proto T-K13: no disagreement counted" "$P" \
    '    count(&mut a, -36, COUNT_DISAGREE, refused, "a disagreement");' \
    '' \
    "unix_allows_own_scope_own_agent_and_listed_inodes_and_refuses_the_rest" k2-root-proto
bite "proto T-S17: the load-time test's agents counted" "$P" \
    '    a.jmp_k(JLT_K, R7, FIRST_AGENT_ID as i32, refused, "a load-time test agent: not counted");' \
    '' \
    "a_load_time_test_agents_refusals_are_not_counted" k2-root-proto
bite "proto T-S18: the patch sites unchecked" "$O" \
    '        if i.code != s.code {
            return Err(bad("the opcode differs from the table"));
        }
|||
                if i.code != ADD64_K || i.src() != 0 || i.off != 0 {' \
    '
|||
                if false {' \
    "every_site_is_checked_before_anything_is_written" k2-root-proto
bite "proto T-K15: st_dev used as the kernel's dev_t" "$M" \
    '    Some(((major as u32) << 20) | minor as u32)' \
    '    Some(st_dev as u32)' \
    "st_dev_converts_to_the_kernels_encoding" k2-root-proto

bite "root B-S3: load without the off check" "$H" \
    'fn load(ctx: &Ctx, mut s: State) -> HResult<J> {
    if !s.on {
        return Err(badge_off());
    }' \
    'fn load(ctx: &Ctx, mut s: State) -> HResult<J> {' \
    "off_means_nothing_loads_and_the_verbs_answer_badge_off" k2-root-helper
bite "root B-S13a: enable without the marker check" "$H" \
    'fn enable(ctx: &Ctx, mut s: State) -> HResult<J> {
    marker(ctx).map_err(not_available)?;' \
    'fn enable(ctx: &Ctx, mut s: State) -> HResult<J> {' \
    "without_the_marker_it_is_not_available_and_disable_still_works" k2-root-helper
bite "root B-S13b: the marker's folder unchecked" "$H" \
    '    if crate::creds::root_only(ctx, &d, "x").is_err() {
        return Err(Reason::MarkerDirNotRootOnly);
    }' \
    '' \
    "without_the_marker_it_is_not_available_and_disable_still_works" k2-root-helper
bite "root B-S13c: disable gated on the marker" "$H" \
    'fn disable(ctx: &Ctx, mut s: State) -> HResult<J> {' \
    'fn disable(ctx: &Ctx, mut s: State) -> HResult<J> {
    marker(ctx).map_err(not_available)?;' \
    "without_the_marker_it_is_not_available_and_disable_still_works" k2-root-helper
bite "root B-S11: the badge flag refuses the scope" "$S" \
    '        out["badge"] = answer.into();' \
    '        if answer.starts_with("off") {
            return Err(Fail::state("badge_off"));
        }
        out["badge"] = answer.into();' \
    "the_badge_flag_never_refuses_a_scope" k2-root-helper
bite "root T-P1: placement opens before it stats" "$H" \
    '    let Some(st) = ctx.badge.fd0(ctx, pid) else { return off("no terminal") };' \
    '    let _early = ctx.badge.open_fd0(ctx, pid);
    let Some(st) = ctx.badge.fd0(ctx, pid) else { return off("no terminal") };' \
    "placement_stats_first_and_opens_only_a_host_pty" k2-root-helper
bite "root round 4: no session-start rows at enrolment" "$H" \
    '    if let Err(o) = ctx.badge.session_check(ctx) {
        return fail(&mut s, o);
    }' \
    '' \
    "the_badge_flag_never_refuses_a_scope" k2-root-helper
bite "root M3: no own-terminal check at enrolment" "$H" \
    '    if let Err(o) = ctx.badge.own_terminal_check(ctx, cgroup, minor) {
        ctx.badge.unenrol(ctx, scope, Some(minor));
        return fail(&mut s, o);
    }' \
    '' \
    "the_badge_flag_never_refuses_a_scope" k2-root-helper
bite "root T-C11: placement without the host devpts check" "$H" \
    '    if !st.is_char || major != 136 || host != Some(st.dev) {' \
    '    if !st.is_char || major != 136 || host.is_none() {' \
    "placement_stats_first_and_opens_only_a_host_pty" k2-root-helper
bite "root T-S19: the socket hooks dropped from the tick" "$H" \
    '    for (name, at_load) in &l.misses {' \
    '    for (name, at_load) in l.misses.iter().filter(|(n, _)| n.starts_with("k2b_pty")) {' \
    "health_faults_unload_and_disagreements_only_count" k2-root-helper
bite "root V2-M3: a disagreement unloads" "$H" \
    '    if h.counters.0 > l.baseline.0 {' \
    '    if h.counters.1 > l.baseline.1 {
        return Some(Off::new(Reason::TaggerFault, "a disagreement"));
    }
    if h.counters.0 > l.baseline.0 {' \
    "health_faults_unload_and_disagreements_only_count" k2-root-helper
bite "root T-K11: allow keeps the old entry" "$H" \
    '    let remove: Vec<[u8; 16]> = old.iter().filter(|k| !keys.contains(k)).copied().collect();' \
    '    let remove: Vec<[u8; 16]> = Vec::new();' \
    "allow_lists_the_hook_socket_and_a_rebind_replaces_the_old_entry" k2-root-helper
bite "root T-S16: badge-unload without the uid check" "$H" \
    '    if ctx.euid != 0 || who.uid != Some(ctx.root_uid) {' \
    '    if ctx.euid != 0 {' \
    "badge_unload_runs_only_from_a_root_shell_and_only_unloads" k2-root-helper
bite "root T-S12: a rollback without the unload" crates/k2-root-helper/src/core.rs \
    '    let kernel_checks = crate::agents_badge::unload_for_rollback(ctx);' \
    '    let kernel_checks = "none";' \
    "a_rollback_unloads_the_checks_first_and_proceeds" k2-root-helper
bite "root: helper version without namespaces.agentbadge" crates/k2-root-helper/src/core.rs \
    ', "agentbadge": crate::agents_badge::announces()});' \
    '});' \
    "version_announces_agentbadge_at_protocol_23_or_later" k2-root-helper
bite "root MUST-1a: a failed state write after enrolment only unenrols" "$H" \
    "        return fail(&mut s, Off::new(Reason::Unloaded, \"the helper's state can't be written\"));" \
    "        ctx.badge.unenrol(ctx, scope, Some(minor));
        return off(\"the helper's state can't be written\");" \
    "a_state_write_failing_after_enrolment_unloads" k2-root-helper
bite "root MUST-1b: a listing that isn't whole drops live scopes" "$H" \
    '    let listed = match live_scope_ids(ctx) {' \
    '    let listed = match Some(live_scope_ids(ctx).unwrap_or_default()) {' \
    "a_check_drops_only_scopes_confirmed_gone" k2-root-helper
bite "root S1: badge-unload without the lock" "$H" \
    '    let lock = crate::take_lock(ctx, "agents");' \
    '    let lock: Result<(), ()> = Ok(());' \
    "badge_unload_takes_the_agents_lock" k2-root-helper
bite "root S2: status loaded from the record alone" "$H" \
    '    let loaded = s.loaded.is_some() && ctx.badge.pinned(ctx);' \
    '    let loaded = s.loaded.is_some();' \
    "status_says_loaded_only_while_pinned" k2-root-helper
bite "root S4: ended sessions keep their listed sockets" "$H" \
    '    let ended = drop_ended_sessions(ctx, &mut s);' \
    '    let ended = 0u64;' \
    "a_check_drops_the_listed_sockets_of_ended_sessions" k2-root-helper

bite "root MUST-1c: empty forgets a scope with members in it" crates/k2-root-helper/src/agents_scope.rs \
    '    if matches!(&r, Ok(j) if j["empty"] == true) {' \
    '    if r.is_ok() {' \
    "a_scope_keeps_its_entry_until_it_is_empty_or_gone" k2-root-helper
bite "root MUST-1c: stop forgets a scope still stopping" crates/k2-root-helper/src/agents_scope.rs \
    '    if matches!(&r, Ok(j) if j["gone"] == true) {' \
    '    if r.is_ok() {' \
    "a_scope_keeps_its_entry_until_it_is_empty_or_gone" k2-root-helper
bite "root F1: a record of a load with nothing pinned answers already" "$H" \
    '    } else if s.on && s.loaded.is_some() && !pinned {' \
    '    } else if false {' \
    "a_record_of_a_load_with_nothing_pinned_loads_again" k2-root-helper
bite "root F2: release keeps the map entries" "$H" \
    '        if let Err(why) = ctx.badge.set_allow(ctx, &keys, &[]) {' \
    '        if let Err(why) = ctx.badge.set_allow(ctx, &[], &[]) {' \
    "release_drops_a_sessions_listed_sockets|a_long_run_of_sessions_never_fills_the_map" k2-root-helper
bite "root F2: a long record reads as off" "$H" \
    '            if b.len() as u64 > STATE_READ_MAX {' \
    '            if false {' \
    "a_record_past_the_read_limit_is_on_with_a_reason_never_off" k2-root-helper
bite "root F2: a record written past the read limit" "$H" \
    '    if bytes.len() as u64 > STATE_READ_MAX {' \
    '    if false {' \
    "a_record_past_the_read_limit_is_on_with_a_reason_never_off" k2-root-helper

K=crates/k2-daemon/src/agent_isolation_kernel.rs
bite "daemon T-S5: off without the person check" "$K" \
    '    if let Err(r) = owner_check(who, token, ingress) {' \
    '    if let Err(r) = if mode == Mode::On { owner_check(who, token, ingress) } else { Ok(()) } {' \
    "on_and_off_both_need_the_check" k2-daemon
bite "daemon T-S5: an admin turns it on or off" "$K" \
    '        Who::Owner | Who::OwnerLogin(_) => {}' \
    '        Who::Owner | Who::OwnerLogin(_) | Who::Admin(_) => {}' \
    "admins_and_passports_are_refused" k2-daemon
bite "daemon T-S13: on without the marker" "$K" \
    '    if st["available"].as_bool() != Some(true) {' \
    '    if false && st["available"].as_bool() != Some(true) {' \
    "without_the_marker_or_a_23_helper" k2-daemon
bite "daemon T-S6: the number alone, without namespaces.agentbadge" "$K" \
    '    if st.usable(k2_root_proto::agent_badge::MIN_PROTOCOL) && ns {' \
    '    if st.usable(k2_root_proto::agent_badge::MIN_PROTOCOL) && (ns || true) {' \
    "the_helper_must_be_23_with_its_flag" k2-daemon
bite "daemon T-S14: no load at boot" "$K" \
    '    if last["available"].as_bool() == Some(true) && host.scopes_on() && last["loaded"].as_bool() != Some(true) {' \
    '    if false {' \
    "boot_follows_the_root_helper_not_the_setting_file" k2-daemon
bite "daemon T-K13: no log line for a disagreement" "$K" \
    '(grew > 0).then(|| format!(' \
    '(grew > 999_999).then(|| format!(' \
    "a_disagreement_is_one_log_line" k2-daemon
bite "daemon T-S7: a fixed sentence" "$K" \
    '"message": format!("{ROW}: {on}; adds checks."), "lines": lines })' \
    '"message": format!("{ROW}: {on}; adds checks."), "lines": ["the checks run for every fenced session"] })' \
    "the_row_names_exactly_the_state" k2-daemon
bite "daemon T-K11 (M8): a hook socket bind not listed" crates/k2-daemon/src/cell_uds.rs \
    '        crate::agent_isolation_kernel::allow_session_hook(&session_id.to_string());' \
    '' \
    "every_hook_socket_bind_lists_it_for_the_checks" k2-daemon
bite "daemon owner reset: the number alone, without namespaces.ownerreset" crates/k2-daemon/src/owner_reset_door.rs \
    '        && st.version_json.as_ref().and_then(|v| v.get("namespaces")).and_then(|n| n.get(NAMESPACE)).and_then(serde_json::Value::as_bool) == Some(true)' \
    '        && true' \
    "the_flag_is_checked_never_the_number_alone" k2-daemon
bite "core T-S9: the flag skips the device rule" crates/k2-core/src/terminal/daemon_pty.rs \
    '                p.devices = true;' \
    '                p.devices = !badge;' \
    "nothing_skips_the_device_rule_or_the_block" k2-daemon
bite "core M6: the flag without the enforcing block" crates/k2-core/src/agent_kernel_checks.rs \
    '    spec["terminals"]["mode"] == device && spec["sockblock"]["mode"] == enforce' \
    '    spec["terminals"]["mode"] == device' \
    "the_flag_needs_the_device_mode_and_the_enforcing_block" k2-core
bite "daemon F4: boot follows the setting file" "$K" \
    '    if st["on"].as_bool() != Some(true) {' \
    '    if !file_on {' \
    "boot_follows_the_root_helper_not_the_setting_file" k2-daemon
bite "daemon F4: the tick follows the setting file" "$K" \
    '    kc::set_asking(loaded);' \
    '    kc::set_asking(loaded && kc::owner_on());' \
    "the_tick_follows_the_helper_not_the_setting_file" k2-daemon
bite "daemon F4: the tick asks root while the helper says off" "$K" \
    '    if heard_off() {' \
    '    if false && heard_off() {' \
    "the_tick_follows_the_helper_not_the_setting_file" k2-daemon
bite "daemon F2: an unload is silent" "$K" \
    '    (was && !now).then(|| format!("[agents] WARN kernel checks: unloaded: {why}; new sessions start without them ({CLI_NAME} agent isolation kernel status)"))' \
    '    (false && !now).then(|| format!("[agents] WARN kernel checks: unloaded: {why}; new sessions start without them ({CLI_NAME} agent isolation kernel status)"))' \
    "an_unload_is_one_warn_line" k2-daemon
bite "daemon F2: badge_off after a load is silent" "$K" \
    '        Err(e) if e.contains("badge_off") => {' \
    '        Err(e) if e.contains("badge_off") && false => {' \
    "a_disagreement_is_one_log_line" k2-daemon
bite "daemon F4: a failed disable changes the setting" "$K" \
    '            Ok(()) => host.badge("disable").map(drop),' \
    '            Ok(()) => host.badge("disable").map(drop).or(Ok::<(), String>(())),' \
    "a_failed_disable_changes_nothing" k2-daemon
bite "daemon F2: a session end releases nothing" crates/k2-daemon/src/session_token.rs \
    '        crate::agent_isolation_kernel::release_hook_for(&ws, &sid);' \
    '        let _ = (&ws, &sid);' \
    "a_session_end_releases_its_listed_sockets" k2-daemon

# The default (0.46.20): on where the marker is, agent scopes are placed and
# an agent's folder fence is on; the owner's off (the helper's ownerOff) wins.
bite "root default: disable doesn't record the owner's off" "$H" \
    '    s.owner_off = true;
    s.reason = None;
    write_state(ctx, &s)?;' \
    '    s.reason = None;
    write_state(ctx, &s)?;' \
    "the_owners_off_is_recorded_and_the_owners_on_clears_it" k2-root-helper
bite "root default: enable keeps the owner's off" "$H" \
    '    s.on = true;
    s.owner_off = false;' \
    '    s.on = true;' \
    "the_owners_off_is_recorded_and_the_owners_on_clears_it" k2-root-helper
bite "root default: badge-unload doesn't record the owner's off" "$H" \
    '    s.owner_off = true;
    s.reason = None;
    let written = write_state(ctx, &s);' \
    '    s.reason = None;
    let written = write_state(ctx, &s);' \
    "the_owners_off_is_recorded_and_the_owners_on_clears_it" k2-root-helper
bite "root default: status doesn't say the owner's off" "$H" \
    '        owner_off: s.owner_off,' \
    '        owner_off: false,' \
    "the_owners_off_is_recorded_and_the_owners_on_clears_it" k2-root-helper
bite "root default: the owner's off left out of the answer" "$M" \
    '    #[serde(default)]
    pub owner_off: bool,' \
    '    #[serde(default, skip)]
    pub owner_off: bool,' \
    "status_always_says_the_owners_off" k2-root-proto
bite "daemon default: the default ignores the marker" "$K" \
    '    let available = st["available"].as_bool() == Some(true);' \
    '    let available = true;' \
    "without_the_marker_the_default_enables_nothing" k2-daemon
bite "daemon default: the owner's off doesn't win" "$K" \
    '    let not_owner_off = st["ownerOff"].as_bool() == Some(false);' \
    '    let not_owner_off = true;' \
    "the_owners_off_wins_over_the_default" k2-daemon
bite "daemon default: no agent scopes needed" "$K" \
    '    if !(default_allowed(st) && host.scopes_on() && host.fenced_agents()) {' \
    '    if !(default_allowed(st) && host.fenced_agents()) {' \
    "without_agent_scopes_or_a_fenced_agent_there_is_no_default" k2-daemon
bite "daemon default: no fenced agent needed" "$K" \
    '    if !(default_allowed(st) && host.scopes_on() && host.fenced_agents()) {' \
    '    if !(default_allowed(st) && host.scopes_on()) {' \
    "without_agent_scopes_or_a_fenced_agent_there_is_no_default" k2-daemon
bite "daemon default: boot never applies it" "$K" \
    '    let st = default_enable(host, &st).unwrap_or(st);' \
    '' \
    "the_default_turns_the_checks_on_where_the_marker_scopes_and_a_fence_are" k2-daemon
bite "daemon default: the layout or a fence's on enables without loading" "$K" \
    '    let loaded = host.badge("load");' \
    '    let loaded: Result<Value, String> = Err("not asked".into());' \
    "the_layout_or_a_fence_turning_on_applies_the_default" k2-daemon
bite "daemon default: the notice on every boot" "$K" \
    '    if !r.on_by_default || r.notice_sent_at.is_some() {' \
    '    if !r.on_by_default {' \
    "the_owner_notice_goes_once_per_server" k2-daemon
bite "daemon default: the notice before a load passes" "$K" \
    '    if last["loaded"].as_bool() != Some(true) || last["on"].as_bool() != Some(true) {' \
    '    if last["on"].as_bool() != Some(true) {' \
    "a_failed_load_time_test_after_the_default_leaves_the_reason_and_no_notice" k2-daemon
bite "daemon default: the row never says on by default" "$K" \
    '    let on = if f.by_default { "on by default" } else { "on" };' \
    '    let on = "on";' \
    "the_default_turns_the_checks_on_where_the_marker_scopes_and_a_fence_are|a_failed_load_time_test_after_the_default" k2-daemon
bite "daemon default: the owner's on stays the default's" "$K" \
    "    // The owner's on: the checks are the owner's now, not the default's.
    mark_default(false);" \
    '' \
    "the_owners_off_wins_over_the_default_and_the_owners_on_clears_it" k2-daemon
bite "daemon default: the owner's off row says plain off" "$K" \
    "            Some(st) if st.owner_off => format!(\"{ROW}: off (the owner turned them off).\")," \
    '' \
    "the_owners_off_wins_over_the_default" k2-daemon
bite "daemon default: the layout's on doesn't apply it" crates/k2-daemon/src/agent_isolation_layout.rs \
    '        crate::agent_isolation_kernel::default_on_change();' \
    '' \
    "the_layout_or_a_fence_turning_on_applies_the_default" k2-daemon
bite "daemon default: a fence's on doesn't apply it" crates/k2-daemon/src/sidecar_routes.rs \
    '        crate::agent_isolation_kernel::default_on_change();' \
    '' \
    "the_layout_or_a_fence_turning_on_applies_the_default" k2-daemon

echo "kernel checks bites: $pass caught, $fail not (commit $commit)"
[ "$fail" -eq 0 ]
