#!/usr/bin/env bash
# 0.46.20 a K2 shell tab is its workspace's agent; a new shell tab needs an
# Admin or Owner login: the bites. Each one gives a shell tab back one
# person-level right (or a Member back the shell tab), runs the test that
# pins it, and expects it to FAIL; then the file is put back. Run on a
# compute node from a clean checkout of the branch:
#   bash scripts/test/shell-tab-agent-level-bites.sh
# BITES=<word> runs only the bites whose name holds it (A: to D: are the
# groups); BITE_RANGE=FROM-TO runs bites FROM..TO (1-based, file order).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0; idx=0

# bite <name> <file> <python replace: old> <new> <nextest filter>
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5"
    idx=$((idx + 1))
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    # BITE_RANGE=FROM-TO: only bites FROM..TO (1-based, in file order), so
    # the set splits across jobs (each bite rebuilds the daemon's tests).
    if [ -n "${BITE_RANGE:-}" ]; then
        local from="${BITE_RANGE%-*}" to="${BITE_RANGE#*-}"
        if [ "$idx" -lt "$from" ] || [ "$idx" -gt "$to" ]; then return; fi
    fi
    cp "$file" "/tmp/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to change wasn't found once (stale bite)"; fail=$((fail + 1)); cp /tmp/bite.bak "$file"; return
    fi
    if [ -n "${BITE_DRY:-}" ]; then
        # BITE_DRY=1: only check that each change applies (no build).
        echo "BITE $name: applies"; pass=$((pass + 1)); cp /tmp/bite.bak "$file"; return
    fi
    if cargo nextest run -p k2-daemon --lib --profile ci -E "test(/$filter/)" >/tmp/bite.log 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" /tmp/bite.log; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" /tmp/bite.log | head -20; fail=$((fail + 1))
    elif ! grep -qE "FAIL .*$filter" /tmp/bite.log; then
        echo "BITE $name: failed, but not in $filter"; tail -20 /tmp/bite.log; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; pass=$((pass + 1))
    fi
    cp /tmp/bite.bak "$file"
}

S=crates/k2-daemon/src
SH='matches!(who, Who::Shell { .. })'

# ── A: push and pairing ──────────────────────────────────────────────
P=$S/app_push/owner_routes.rs
bite "A: push devices list takes a shell tab" "$P" \
    'let t = push_target(who, params.get("app").map(String::as_str))?;
    if !admin_human(who) {' \
    "let t = push_target(who, params.get(\"app\").map(String::as_str))?;
    if !admin_human(who) && !$SH {" \
    "shell_tab_push_devices_are_refused"
bite "A: push device remove takes a shell tab" "$P" \
    'let t = push_target(who, s(&v, "app"))?;
    if !admin_human(who) {' \
    "let t = push_target(who, s(&v, \"app\"))?;
    if !admin_human(who) && !$SH {" \
    "shell_tab_push_devices_are_refused"
bite "A: push status takes a shell tab" "$P" \
    'if !admin_human(who) && !app_agent_at(who, &t, crate::apps::access::Level::Build) {
        return Err(no("forbidden", 403, for_caller(who, "push status' \
    "if !admin_human(who) && !$SH && !app_agent_at(who, &t, crate::apps::access::Level::Build) {
        return Err(no(\"forbidden\", 403, for_caller(who, \"push status" \
    "shell_tab_push_status_and_log_need_its_switch"
bite "A: push log takes a shell tab" "$P" \
    'if !admin_human(who) && !app_agent_at(who, &t, crate::apps::access::Level::Build) {
        return Err(no("forbidden", 403, for_caller(who, "the send log' \
    "if !admin_human(who) && !$SH && !app_agent_at(who, &t, crate::apps::access::Level::Build) {
        return Err(no(\"forbidden\", 403, for_caller(who, \"the send log" \
    "shell_tab_push_status_and_log_need_its_switch"
bite "A: push ceiling takes a shell tab" "$P" \
    '} else if max_devices.is_some() && !admin_human(who) {' \
    "} else if max_devices.is_some() && !admin_human(who) && !$SH {" \
    "shell_tab_push_set_is_refused"
bite "A: push off takes a shell tab" "$P" \
    'if enabled == Some(false) && !admin_human(who) &&' \
    "if enabled == Some(false) && !admin_human(who) && !$SH &&" \
    "shell_tab_push_set_is_refused"
bite "A: push switches take a shell tab" "$P" \
    'server_only.is_some()) && !admin_human(who) &&' \
    "server_only.is_some()) && !admin_human(who) && !$SH &&" \
    "shell_tab_push_set_is_refused"
bite "A: push send takes a shell tab" "$P" \
    'if admin_human(who) || app_agent_at(who, t, crate::apps::access::Level::Full) {' \
    "if admin_human(who) || $SH || app_agent_at(who, t, crate::apps::access::Level::Full) {" \
    "shell_tab_push_send_is_refused"
bite "A: push check takes a shell tab" "$P" \
    'if !owner_in_person(who) {
        return Err(no("owner_only", 403, for_caller(who, concat!("checking an App'"'"'s push keys' \
    "if !owner_in_person(who) && !$SH {
        return Err(no(\"owner_only\", 403, for_caller(who, concat!(\"checking an App's push keys" \
    "shell_tab_push_check_is_refused"
Q=$S/app_pairing/owner_routes.rs
bite "A: pairing status takes a shell tab" "$Q" \
    'if !admin_human(who) && !app_agent_at(who, &t, crate::apps::access::Level::Build) {
        return Err(no("forbidden", 403, for_caller(who, "pairing status' \
    "if !admin_human(who) && !$SH && !app_agent_at(who, &t, crate::apps::access::Level::Build) {
        return Err(no(\"forbidden\", 403, for_caller(who, \"pairing status" \
    "shell_tab_pairing_status_is_refused"
bite "A: pairing off takes a shell tab" "$Q" \
    'if !admin_human(who) && !app_agent_at(who, &t, crate::apps::access::Level::Build) {
        return Err(no("forbidden", 403, for_caller(who, "turning phone pairing off' \
    "if !admin_human(who) && !$SH && !app_agent_at(who, &t, crate::apps::access::Level::Build) {
        return Err(no(\"forbidden\", 403, for_caller(who, \"turning phone pairing off" \
    "shell_tab_pairing_off_is_refused"
bite "A: pairing log takes a shell tab" "$Q" \
    'if !admin_human(who) && !agent_reads_log(who, &t) {' \
    "if !admin_human(who) && !$SH && !agent_reads_log(who, &t) {" \
    "shell_tab_pairing_log_is_refused"
bite "A: pairing check takes a shell tab" "$Q" \
    'if !owner_in_person(who) {
        return Err(no("owner_only", 403, for_caller(who, concat!("checking an App'"'"'s phone link files' \
    "if !owner_in_person(who) && !$SH {
        return Err(no(\"owner_only\", 403, for_caller(who, concat!(\"checking an App's phone link files" \
    "shell_tab_pairing_check_is_refused"

# ── B: App routes ────────────────────────────────────────────────────
A=$S/apps
bite "B: App sign-in door takes a shell tab" "$A/auth_routes.rs" \
    'if admin_human(who) || app_agent_at(who, t, super::access::Level::Build) {' \
    "if admin_human(who) || $SH || app_agent_at(who, t, super::access::Level::Build) {" \
    "shell_tab_app_door_is_refused"
bite "B: server sign-in door takes a shell tab" "$A/auth_routes.rs" \
    '        if !owner_in_person(who) {' \
    "        if !owner_in_person(who) && !$SH {" \
    "shell_tab_box_door_is_refused"
bite "B: link files take a shell tab" "$A/link_files.rs" \
    'if admin_human(who) || app_agent_at(who, t, super::access::Level::Build) {' \
    "if admin_human(who) || $SH || app_agent_at(who, t, super::access::Level::Build) {" \
    "shell_tab_links_set_is_refused"
bite "B: link check takes a shell tab" "$A/link_files.rs" \
    'if !owner_in_person(who) {
        return Err(no(
            "owner_only",
            403,
            super::routes::for_caller(who, concat!("checking an App'"'"'s link files' \
    "if !owner_in_person(who) && !$SH {
        return Err(no(
            \"owner_only\",
            403,
            super::routes::for_caller(who, concat!(\"checking an App's link files" \
    "shell_tab_links_check_is_refused"
bite "B: chat key narrowing takes a shell tab" "$A/chat_key_routes.rs" \
    'if !admin_human(who) && !app_agent_at(who, &t, super::access::Level::Build) {
        let r = owner_only(concat!("gives' \
    "if !admin_human(who) && !$SH && !app_agent_at(who, &t, super::access::Level::Build) {
        let r = owner_only(concat!(\"gives" \
    "shell_tab_chat_key_narrow_and_revoke_are_refused"
bite "B: chat key revoke takes a shell tab" "$A/chat_key_routes.rs" \
    'if !admin_human(who) && !app_agent_at(who, &t, super::access::Level::Build) {
        let r = owner_only("revokes' \
    "if !admin_human(who) && !$SH && !app_agent_at(who, &t, super::access::Level::Build) {
        let r = owner_only(\"revokes" \
    "shell_tab_chat_key_narrow_and_revoke_are_refused"
bite "B: recording settings take a shell tab" "$A/recording_routes.rs" \
    'if !admin_human(who) && !own_agent {' \
    "if !admin_human(who) && !$SH && !own_agent {" \
    "shell_tab_recording_set_is_refused"
bite "B: a shell tab acts as the owner on owner-class ops (owner_human)" "$A/access.rs" \
    'matches!(who, Who::Owner | Who::Login { role: Role::Owner, .. })
}

/// An agent that applies' \
    'matches!(who, Who::Owner | Who::Shell { .. } | Who::Login { role: Role::Owner, .. })
}

/// An agent that applies' \
    "shell_tab_owner_class_raise_is_held"
bite "B: quota raises take a shell tab" "$A/quotas.rs" \
    'let owner = super::access::owner_human(who) || super::access::self_widens(who);' \
    "let owner = super::access::owner_human(who) || $SH || super::access::self_widens(who);" \
    "shell_tab_owner_class_raise_is_held"
bite "B: owner-class config takes a shell tab" "$A/access.rs" \
    'Class::Owner if owner_human(who) || self_widens(who) => Ok(()),' \
    "Class::Owner if owner_human(who) || $SH || self_widens(who) => Ok(())," \
    "shell_tab_switch_matrix_is_the_agents"
bite "B: seal rotate takes a shell tab" "$A/seal.rs" \
    'if !(super::access::owner_human(who) || super::access::self_widens(who)) {' \
    "if !(super::access::owner_human(who) || $SH || super::access::self_widens(who)) {" \
    "shell_tab_seal_rotate_is_refused"
bite "B: clean mode off takes a shell tab" "$A/grace.rs" \
    'fn widens(who: &Who) -> bool {
    is_owner(who)
}' \
    "fn widens(who: &Who) -> bool {
    is_owner(who) || $SH
}" \
    "shell_tab_clean_mode_off_is_held"
bite "B: a shell tab skips its workspace's switches (agent_ws)" "$A/routes.rs" \
    'Who::Agent { project_id, .. } | Who::Shell { project_id, .. } => Some(project_id.as_str()),
        _ => None,
    }
}

/// Appended' \
    'Who::Agent { project_id, .. } => Some(project_id.as_str()),
        _ => None,
    }
}

/// Appended' \
    "shell_tab_build_needs_its_switch"
bite "B: exec takes a shell tab" "$A/exec.rs" \
    'Who::Agent { .. } | Who::Shell { .. } => need_build(who),' \
    'Who::Shell { .. } => Ok(()),
        Who::Agent { .. } => need_build(who),' \
    "shell_tab_build_needs_its_switch"
bite "B: guest rooms take a shell tab as the owner" "$A/guest_rooms.rs" \
    'matches!(who, Who::Owner | Who::Login { role: Role::Owner, .. })' \
    'matches!(who, Who::Owner | Who::Login { role: Role::Owner, .. } | Who::Shell { .. })' \
    "shell_tab_guest_grant_is_held"
bite "B: user import takes a shell tab as the owner" "$A/user_import.rs" \
    'Who::Owner | Who::Login { role: k2_core::connect_users::Role::Owner, .. } => None,' \
    'Who::Owner | Who::Shell { .. } | Who::Login { role: k2_core::connect_users::Role::Owner, .. } => None,' \
    "shell_tab_user_import_is_refused"
bite "B: a catalog job counts a shell tab as a person" "$A/catalog_job.rs" \
    'matches!(w, Who::Owner | Who::Login { .. })' \
    'matches!(w, Who::Owner | Who::Login { .. } | Who::Shell { .. })' \
    "shell_tab_is_not_a_person"
bite "B: the move plan shows a shell tab box-login names" "$A/move_plan.rs" \
    '        Who::Owner => true,
        Who::Login { role, .. } => matches!(role, k2_core::connect_users::Role::Owner | k2_core::connect_users::Role::Admin),
        Who::Agent { project_id, .. } | Who::Shell' \
    '        Who::Owner | Who::Shell { .. } => true,
        Who::Login { role, .. } => matches!(role, k2_core::connect_users::Role::Owner | k2_core::connect_users::Role::Admin),
        Who::Agent { project_id, .. } | Who::Shell' \
    "shell_tab_sees_box_login_names_only_as_its_agent"

# ── C: App user records, identity, root helper, chat refresh, spawn ──
bite "C: account deletion reads take a shell tab" "$S/app_account_deletion.rs" \
    '        Who::Owner | Who::Login { .. } => Ok(()),' \
    '        Who::Owner | Who::Shell { .. } | Who::Login { .. } => Ok(()),' \
    "shell_tab_account_deletion_read_is_its_agents"
bite "C: account deletion changes take a shell tab" "$S/app_account_deletion.rs" \
    '        Who::Owner | Who::Login { role: Role::Owner | Role::Admin, .. } => Ok(()),' \
    '        Who::Owner | Who::Shell { .. } | Who::Login { role: Role::Owner | Role::Admin, .. } => Ok(()),' \
    "shell_tab_account_deletion_change_is_refused"
bite "C: profile settings take a shell tab as a person" "$S/app_profile_routes.rs" \
    '        Who::Owner | Who::Login { role: Role::Owner | Role::Admin, .. } => Ok(false),' \
    '        Who::Owner | Who::Shell { .. } | Who::Login { role: Role::Owner | Role::Admin, .. } => Ok(false),' \
    "shell_tab_profile_settings_are_the_agents"
bite "C: client logs take a shell tab" "$S/app_client_logs.rs" \
    '        Who::Owner | Who::Login { .. } => Ok(()),' \
    '        Who::Owner | Who::Shell { .. } | Who::Login { .. } => Ok(()),' \
    "shell_tab_client_logs_are_its_agents"
bite "C: discovery listing takes a shell tab" "$S/app_mobile_routes.rs" \
    '        Who::Owner | Who::Login { role: k2_core::connect_users::Role::Owner, .. } => true,' \
    '        Who::Owner | Who::Shell { .. } | Who::Login { role: k2_core::connect_users::Role::Owner, .. } => true,' \
    "shell_tab_discovery_listing_is_refused"
bite "C: agent identity takes a shell tab as the owner" "$S/agent_identity_routes.rs" \
    'S::Shell { project_id } => Ok(Caller::Agent { project_id, session_id: session_id.to_string() }),' \
    'S::Shell { project_id } => Ok(Caller::Owner { actor: format!("shell:{project_id}") }),' \
    "passport_classes"
bite "C: root helper status gives a shell tab the Admin view" "$S/root_helper_routes.rs" \
    '        Caller::Owner => true,' \
    '        Caller::Owner | Caller::Shell { .. } => true,' \
    "the_status_carries_hosted_claim_for_the_admin_floor_only"
bite "C: chat refresh takes a shell tab" "$S/chat_refresh.rs" \
    '        Caller::Shell { .. } => {
            audit(caller, "refused:shell_tab", ingress);
            return refused("403 Forbidden", MAIN_ONLY, SHELL_TAB_REFUSED);
        }' \
    '        Caller::Shell { .. } => {
            let _ = SHELL_TAB_REFUSED;
        }' \
    "a_shell_tab_is_refused_at_the_route_and_its_ask_is_refused"
bite "C: a shell tab asks to refresh the chat" "$S/permission/actions/chat_refresh.rs" \
    '        crate::sidecar_routes::Caller::Agent(a) => crate::chat_refresh::is_main_session(&a, workspace_id),' \
    '        crate::sidecar_routes::Caller::Agent(a) => crate::chat_refresh::is_main_session(&a, workspace_id),
        crate::sidecar_routes::Caller::Shell { .. } => true,' \
    "a_shell_tab_is_refused_at_the_route_and_its_ask_is_refused"
bite "C: a Member opens a new shell (the Member floor on v2 spawn)" "$S/v2_spawn.rs" \
    '        if !crate::session_origin::member_may_start(cfg.program.as_deref(), false) {' \
    '        if false && !crate::session_origin::member_may_start(cfg.program.as_deref(), false) {' \
    "shell_tab_needs_an_admin_and_a_live_one_keeps_running"

# ── D: the Member floor on the terminal doors, and the Steward's list ─
O=$S/session_origin.rs
bite "D: terminal spawn starts a shell for a Member" "$O" \
    '            member_may_start(param("command"), true) && !param("agent")' \
    '            true && !param("agent")' \
    "shell_floor_terminal_spawn_needs_an_admin_for_a_shell"
bite "D: terminal create starts a shell for a Member" "$O" \
    '    (!(fresh && member_may_start(command, false))).then(refuse)' \
    '    (!fresh).then(refuse)' \
    "shell_floor_terminal_create_needs_an_admin_for_a_shell"
bite "D: a Member writes into an Admin's shell tab (terminal write)" "$O" \
    '        "/cli/terminal/write" => param("id").and_then(SessionId::parse).is_some_and(|id| owns(&user, &id)),' \
    '        "/cli/terminal/write" => true,' \
    "shell_floor_a_member_cant_write_into_an_admins_shell_tab"
bite "D: a Member writes into an Admin's terminal (lifecycle write)" "$O" \
    '("/cli/terminal/lifecycle-write", Some(id)) => SessionId::parse(id.trim()).is_some_and(|id| owns(&user, &id)),' \
    '("/cli/terminal/lifecycle-write", Some(_id)) => true,' \
    "shell_floor_a_member_cant_write_into_an_admins_shell_tab"
bite "D: a Member sends a message into an Admin's shell tab" "$O" \
    '        member_may_type(&user, &id, program.as_deref())
    });
    (!ok).then(refuse)' \
    '        member_may_type(&user, &id, program.as_deref())
    });
    (false && !ok).then(refuse)' \
    "shell_floor_a_member_cant_write_into_an_admins_shell_tab"
bite "D: a Member types into an Admin's shell tab (grid)" "$O" \
    '    if of(id) == Some(SessionOrigin::PersonShellTab) {
        return false;' \
    '    if of(id) == Some(SessionOrigin::PersonShellTab) {
        return true;' \
    "shell_floor_a_member_types_into_its_chat_but_not_anothers_shell"
bite "D: a Member claims a session by its id (create)" "$O" \
    '    (!(fresh && member_may_start(command, false))).then(refuse)' \
    '    (!member_may_start(command, false)).then(refuse)' \
    "shell_floor_a_member_cant_claim_an_admins_shell_tab_after_a_restart"
bite "D: any door's opener owns a shell tab" "$O" \
    'of(id) != Some(SessionOrigin::PersonShellTab) || door == Door::V2Spawn,' \
    'of(id) != Some(SessionOrigin::PersonShellTab) || door != Door::V2Spawn || true,' \
    "shell_floor_a_member_cant_claim_an_admins_shell_tab_after_a_restart"
bite "D: a Member starts an agent CLI from any folder" "$O" \
    '        if named.is_none() || named != k2s {
            return false;
        }' \
    '        let _ = (named, k2s);' \
    "shell_floor_a_member_starts_an_agent_cli_only_by_its_bare_name"
bite "D: agents launch starts a shell for a Member" "$O" \
    '        "/cli/agents/launch" => param("command").is_none_or(|c| member_may_start(Some(c), true)),' \
    '        "/cli/agents/launch" => true,' \
    "shell_floor_agents_launch_and_terminal_spawn_records"
bite "D: a Member's own terminal spawn isn't recorded" "$O" \
    '["sessionId", "session_id", "terminalId", "id"]' \
    '["sessionId", "session_id", "id"]' \
    "shell_floor_agents_launch_and_terminal_spawn_records"
bite "D: a Member reads another's shell (one-session GETs)" "$O" \
    '        _ => param("id").is_some_and(|id| member_may_use_named(&user, id)),' \
    '        _ => true,' \
    "shell_floor_a_member_cant_read_or_disrupt_anothers_shell"
bite "D: a Member disrupts another's shell (kill, resize, close…)" "$O" \
    '            (_, Some(n)) => member_may_use_named(&user, &n),' \
    '            (_, Some(_n)) => true,' \
    "shell_floor_a_member_cant_read_or_disrupt_anothers_shell"
bite "D: a Member watches another's shell (grid and byte streams)" "$O" \
    '    (!member_may_use(&user, session)).then(refuse)' \
    '    None::<()>.map(|_| refuse())' \
    "shell_floor_a_member_cant_read_or_disrupt_anothers_shell"
bite "D: listings show a Member others' shells" "$O" \
    '                items.retain(|item| key(item, k).is_some_and(|id| member_may_use(&user, &id)));' \
    '                items.retain(|_| true);' \
    "shell_floor_a_member_cant_read_or_disrupt_anothers_shell"
bite "D: compose history shows a Member others' lines" "$O" \
    '        items.retain(|i| i.get("author").and_then(serde_json::Value::as_str) == Some(user));' \
    '        items.retain(|_| true);' \
    "shell_floor_a_member_cant_read_or_disrupt_anothers_shell"
bite "D: the firewall takes a shell tab as the owner" "$S/firewall/routes.rs" \
    '        Who::Agent { .. } | Who::Shell { .. } => Ok(Caller::Agent),' \
    '        Who::Shell { .. } => Ok(Caller::Person { actor: "shell".into(), owner: true }),
        Who::Agent { .. } => Ok(Caller::Agent),' \
    "front_takes_the_firewalls_people"
bite "D: a shell tab acts on another workspace (sidecars, sessions)" "$S/sidecar_routes.rs" \
    '                if !same && matches!(caller, Caller::Shell { .. }) {' \
    '                if !same && matches!(caller, Caller::Shell { .. }) {
                    return other.ok_or_else(|| err("workspace_not_found", 404, format!("no workspace '"'"'{req}'"'"'")));
                }
                if false {' \
    "shell_tab_acts_only_on_its_own_workspace"
bite "D: the box backup takes a shell tab" "$S/sew/s32.rs" \
    '        Who::Owner | Who::Login { role: Role::Owner, .. } => Ok(()),
        Who::Agent { .. } | Who::Shell { .. } => Err(no(' \
    '        Who::Owner | Who::Login { role: Role::Owner, .. } | Who::Shell { .. } => Ok(()),
        Who::Agent { .. } => Err(no(' \
    "ship_box_backup_is_the_owners_only"
bite "D: the home client takes a shell tab" "$S/sew/home.rs" \
    '        Who::Owner | Who::Login { role: Role::Owner, .. } => Ok(()),
        Who::Agent { .. } | Who::Shell { .. } => Err(agent_refusal("the home client")),' \
    '        Who::Owner | Who::Login { role: Role::Owner, .. } | Who::Shell { .. } => Ok(()),
        Who::Agent { .. } => Err(agent_refusal("the home client")),' \
    "only_the_owner_sets_or_clears_the_home_client_ag21"
bite "D: App-only off takes a shell tab" "$S/sew/home.rs" \
    '        Who::Owner | Who::Login { role: Role::Owner | Role::Admin, .. } => Ok(()),
        Who::Agent { .. } | Who::Shell { .. } => Err(agent_refusal("turning an App'"'"'s App-only mark off")),' \
    '        Who::Owner | Who::Login { role: Role::Owner | Role::Admin, .. } | Who::Shell { .. } => Ok(()),
        Who::Agent { .. } => Err(agent_refusal("turning an App'"'"'s App-only mark off")),' \
    "only_the_owner_sets_or_clears_the_home_client_ag21"
bite "D: the org chart takes a shell tab as the owner" "$S/org_chart/caller.rs" \
    '        Who::Agent { project_id, session_id } | Who::Shell { project_id, session_id } if' \
    '        Who::Shell { .. } => Ok(OrgCaller::Person { label: "owner".into(), admin: true }),
        Who::Agent { project_id, session_id } if' \
    "shell_tab_is_its_workspaces_agent_on_the_org_chart"
bite "D: mobile devices take a shell tab as a person" "$S/sim_routes.rs" \
    '        Caller::Shell { project_id } => {
            Caller::Agent(crate::sidecar_routes::AgentCaller { project_id, map_key: None, args: Vec::new(), sandboxed: false })
        }
        c => c,' \
    '        c => c,' \
    "sim_routes_end_to_end_on_a_fake_lane"
bite "D: a shell tab takes a mobile device's controls" "$S/sim_routes.rs" \
    '        Caller::Owner => true,' \
    '        Caller::Owner | Caller::Shell { .. } => true,' \
    "sim_routes_end_to_end_on_a_fake_lane"
bite "D: live docs take a shell tab as the owner" "$S/docs/caller.rs" \
    '        Caller::Shell { project_id } => Ok(DocCaller::Agent { project_id, session: Some(session_id.to_string()) }),' \
    '        Caller::Shell { .. } => Ok(DocCaller::Person { key: k2_core::notify_prefs::OWNER.to_string(), via: VIA_TERMINAL }),' \
    "shell_tab_is_its_workspaces_agent_on_docs"
bite "D: focus groups take a shell tab as a person" "$S/focus_group_routes.rs" \
    '        Caller::Owner | Caller::Login { .. } => crate::db_routes::dispatch_unit4_post(path, body),' \
    '        Caller::Owner | Caller::Login { .. } | Caller::Shell { .. } => crate::db_routes::dispatch_unit4_post(path, body),' \
    "shell_tab_focus_group_change_is_refused"
bite "D: a shell tab reads another project's chat" "$S/project_group_routes.rs" \
    '        Caller::Owner | Caller::Login { .. } => None,' \
    '        Caller::Owner | Caller::Login { .. } | Caller::Shell { .. } => None,' \
    "project_chat_is_for_member_agents_only"
bite "D: a shell tab posts in another project as the owner" "$S/project_group_routes.rs" \
    '    let caller = match caller {
        Caller::Shell { project_id } => {' \
    '    let caller = match caller {
        Caller::Shell { project_id } if project_id.is_empty() => {' \
    "project_chat_is_for_member_agents_only"

# ── E: the Steward's 2nd round (N1–N4) and the end-to-end call sites ──
D=$S/routes/dispatcher.rs
STREAM_TAIL='{
                let _ = stream.read(&mut buf).await;
                super::http::send_response(&mut *stream, r.status, r.content_type, &r.body).await;
                return DispatchOutcome::Done;
            }
            crate::sessions_'
bite "E: v2 close and refresh act on the wrong key" "$O" \
    '"/cli/sessions/v2/close" | "/cli/sessions/v2/refresh" => "agent_name",' \
    '"/cli/sessions/v2/close" | "/cli/sessions/v2/refresh" => "id",' \
    "shell_floor_body_routes_check_the_key_they_act_on"
bite "E: a body naming two sessions passes" "$O" \
    '    let one_session = resolved.len() == 1;' \
    '    let one_session = !resolved.is_empty();' \
    "shell_floor_body_routes_check_the_key_they_act_on"
bite "E: a Member's v2 spawn replaces a live session it may not use" "$S/v2_spawn.rs" \
    '    if may_use && may_replace {' \
    '    if may_use || may_replace || true {' \
    "e2e_group_create_and_spawn"
bite "E: a Member names a terminal key" "$O" \
    ' && !param("agent").is_some_and(|a| a.trim().starts_with("terminal-"))' \
    '' \
    "shell_floor_caller_keys_and_resize_label"
bite "E: resize and label check one key only" "$O" \
    '!named.is_empty() && named.iter().all(|n| member_may_use_named(&user, n))' \
    '!named.is_empty() && named.iter().any(|n| member_may_use_named(&user, n))' \
    "shell_floor_caller_keys_and_resize_label"
bite "E: events show a Member another's session" "$O" \
    '            let ok = member_may_use(user, session_id);' \
    '            let ok = { let _ = member_may_use(user, session_id); true };' \
    "shell_floor_events_and_more_listings_leave_others_out"
bite "E: events show a Member a hidden session's removal" "$O" \
    '        SessionEvent::SessionRemoved { agent_name, .. } => !hidden.remove(agent_name),' \
    '        SessionEvent::SessionRemoved { agent_name, .. } => { let _ = hidden.remove(agent_name); true }' \
    "shell_floor_events_and_more_listings_leave_others_out"
bite "E: the companion and agents/running lists aren't filtered" "$O" \
    ' | "/cli/companion/sessions" | "/cli/agents/running") {' \
    ') {' \
    "shell_floor_events_and_more_listings_leave_others_out"
bite "E: cursor counts as an agent tab" "$O" \
    '    if name.eq_ignore_ascii_case("cursor") {' \
    '    if false {' \
    "shell_floor_cursor_is_not_an_agent_tab"
bite "E: a Member's env reaches its agent tab" "$S/v2_spawn.rs" \
    '        cfg.env = canonical_resolved.as_ref().and_then(|r| r.env.clone()).map(|m| m.into_iter().collect()).unwrap_or_default();' \
    '        let _ = &canonical_resolved;' \
    "a_members_env_never_reaches_its_agent_tab"
# The dispatcher call sites (N4): each loses its token, so its gate never fires.
bite "E: dispatcher v2 spawn names no Member" "$D" \
    'crate::v2_spawn::handle_v2_spawn_login(&body_bytes, owner_set_env, crate::session_origin::below_admin_login(super::http::extract_token(&query)))' \
    'crate::v2_spawn::handle_v2_spawn_login(&body_bytes, owner_set_env, None)' \
    "e2e_group_create_and_spawn"
bite "E: dispatcher create gate" "$D" \
    'crate::session_origin::create_gate(super::http::extract_token(&query), &body_bytes)' \
    'crate::session_origin::create_gate(None, &body_bytes)' \
    "e2e_group_create_and_spawn"
bite "E: dispatcher generic gate (terminal spawn, resize, label)" "$D" \
    '            // and reads, describes and lists only sessions it may use.
            if let Some(r) = crate::session_origin::terminal_gate(p, super::http::extract_token(&query), &params) {' \
    '            // and reads, describes and lists only sessions it may use.
            if let Some(r) = crate::session_origin::terminal_gate(p, None, &params) {' \
    "e2e_group_(create_and_spawn|close_refresh_pin_resize_label)"
bite "E: dispatcher write gate" "$D" \
    '            // 0.46.20: a login below Admin types only into its own sessions.
            if let Some(r) = crate::session_origin::terminal_gate(p, super::http::extract_token(&query), &params) {' \
    '            // 0.46.20: a login below Admin types only into its own sessions.
            if let Some(r) = crate::session_origin::terminal_gate(p, None, &params) {' \
    "e2e_group_write_send_grid"
bite "E: dispatcher send-message gate" "$D" \
    'crate::session_origin::send_message_gate(super::http::extract_token(&query), &session_id)' \
    'crate::session_origin::send_message_gate(None, &session_id)' \
    "e2e_group_write_send_grid"
bite "E: dispatcher grid gate" "$D" \
    "crate::session_origin::stream_gate_params(super::http::extract_token(&query), &params) $STREAM_TAIL""grid_ws" \
    "crate::session_origin::stream_gate_params(None, &params) $STREAM_TAIL""grid_ws" \
    "e2e_group_write_send_grid"
bite "E: dispatcher read gate" "$D" \
    '                if let Some(r) = crate::session_origin::terminal_gate(p, super::http::extract_token(&query), &params) {' \
    '                if let Some(r) = crate::session_origin::terminal_gate(p, None, &params) {' \
    "e2e_group_read_subscribe_events"
bite "E: dispatcher subscribe gate" "$D" \
    "crate::session_origin::stream_gate_params(super::http::extract_token(&query), &params) $STREAM_TAIL""ws::" \
    "crate::session_origin::stream_gate_params(None, &params) $STREAM_TAIL""ws::" \
    "e2e_group_read_subscribe_events"
bite "E: dispatcher bytes gate" "$D" \
    "crate::session_origin::stream_gate_params(super::http::extract_token(&query), &params) $STREAM_TAIL""bytes_ws" \
    "crate::session_origin::stream_gate_params(None, &params) $STREAM_TAIL""bytes_ws" \
    "e2e_group_read_subscribe_events"
bite "E: the events socket doesn't filter" "$S/session_events_ws.rs" \
    '                        if let Some(user) = member.as_deref() {' \
    '                        if let Some(user) = member.as_deref().filter(|_| false) {' \
    "e2e_group_read_subscribe_events"
bite "E: dispatcher close gate" "$D" \
    'crate::session_origin::body_session_gate("/cli/sessions/v2/close", super::http::extract_token(&query),' \
    'crate::session_origin::body_session_gate("/cli/sessions/v2/close", None,' \
    "e2e_group_close_refresh_pin_resize_label"
bite "E: dispatcher refresh gate" "$D" \
    'crate::session_origin::body_session_gate("/cli/sessions/v2/refresh", super::http::extract_token(&query),' \
    'crate::session_origin::body_session_gate("/cli/sessions/v2/refresh", None,' \
    "e2e_group_close_refresh_pin_resize_label"
bite "E: dispatcher pin-size gate" "$D" \
    'crate::session_origin::body_session_gate("/cli/terminal/pin-size", super::http::extract_token(&query),' \
    'crate::session_origin::body_session_gate("/cli/terminal/pin-size", None,' \
    "e2e_group_close_refresh_pin_resize_label"
bite "E: dispatcher listing filter" "$D" \
    'let resp = crate::session_origin::filter_listing(p, super::http::extract_token(&query), resp);' \
    'let resp = crate::session_origin::filter_listing(p, None, resp);' \
    "e2e_group_listings"


# ── F: round 3 (workspace/msg, attach_only, publish cmd, body routes,
# compose history, tab titles, status and activity frames, harness switch) ──
bite "F: a Member's message is typed into another's shell (the delivery check)" "$S/workspace_msg.rs" \
    '    if !crate::session_origin::member_may_deliver(&live.session_id(), live.0.program.as_deref()) {' \
    '    if !crate::session_origin::member_may_deliver(&live.session_id(), live.0.program.as_deref()) && false {' \
    "e2e_group_write_send_grid"
bite "F: a Member's workspace/msg takes any command line" "$O" \
    '        Ok(None) => {
            params.remove("command");
        }
        Err(_) => return Err(refuse()),' \
    '        Ok(None) => {
            params.remove("command");
        }
        Err(_) => {}' \
    "shell_floor_workspace_msg_command_and_delivery"
bite "F: dispatcher workspace/msg POST floor" "$D" \
    'let member = match crate::session_origin::workspace_msg_floor(&[bearer_token.as_deref(), super::http::extract_token(&query)], &mut params) {' \
    'let member = match crate::session_origin::workspace_msg_floor(&[None], &mut params) {' \
    "e2e_group_write_send_grid"
bite "F: dispatcher workspace/msg POST delivery" "$D" \
    'crate::session_origin::with_member_delivery(member, || {
                    crate::caller_workspace::with_request_principal(scoped_principal, || crate::cli::dispatch(&p_owned, &params))' \
    'crate::session_origin::with_member_delivery(member.filter(|_| false), || {
                    crate::caller_workspace::with_request_principal(scoped_principal, || crate::cli::dispatch(&p_owned, &params))' \
    "e2e_group_write_send_grid"
bite "F: v2 spawn attach_only hands a Member another's session" "$S/v2_spawn.rs" \
    '        if !crate::session_origin::member_may_type(user, &existing.session_id, existing.program.as_deref()) {
            return shell_tab_needs_admin();' \
    '        if !crate::session_origin::member_may_type(user, &existing.session_id, existing.program.as_deref()) && false {
            return shell_tab_needs_admin();' \
    "e2e_group_create_and_spawn"
bite "F: publish run takes a Member's command line" "$S/publish_routes.rs" \
    'if matches!(who, crate::compute_routes::Who::Login { .. }) && !who.is_admin() && !cmd.trim().is_empty() {' \
    'if matches!(who, crate::compute_routes::Who::Login { .. }) && !who.is_admin() && !cmd.trim().is_empty() && false {' \
    "e2e_group_publish_cmd"
bite "F: a Member's shell request stops a live agent first" "$S/v2_spawn.rs" \
    '    let may_replace = matches || crate::session_origin::member_may_start(requested, false);' \
    '    let may_replace = matches || requested.is_some() || true;' \
    "a_members_harness_switch_respawns_and_a_shell_never_replaces"
bite "F: a Member's harness switch is refused (the over-block)" "$S/v2_spawn.rs" \
    '    let may_replace = matches || crate::session_origin::member_may_start(requested, false);' \
    '    let may_replace = matches || (requested.is_some() && crate::session_origin::owns(user, &existing.session_id));' \
    "a_members_harness_switch_respawns_and_a_shell_never_replaces"
bite "F: dispatcher kill gate" "$D" \
    'crate::session_origin::body_session_gate("/cli/terminal/kill", super::http::extract_token(&query), &body_bytes)' \
    'crate::session_origin::body_session_gate("/cli/terminal/kill", None, &body_bytes)' \
    "e2e_group_body_routes_history_titles"
bite "F: dispatcher resize gate" "$D" \
    'crate::session_origin::body_session_gate("/cli/terminal/resize", super::http::extract_token(&query), &body_bytes)' \
    'crate::session_origin::body_session_gate("/cli/terminal/resize", None, &body_bytes)' \
    "e2e_group_body_routes_history_titles"
bite "F: dispatcher kill-foreground gate" "$D" \
    'crate::session_origin::body_session_gate("/cli/terminal/kill-foreground", super::http::extract_token(&query), &body_bytes)' \
    'crate::session_origin::body_session_gate("/cli/terminal/kill-foreground", None, &body_bytes)' \
    "e2e_group_body_routes_history_titles"
bite "F: dispatcher scroll gate" "$D" \
    'crate::session_origin::body_session_gate("/cli/terminal/scroll", super::http::extract_token(&query), &body_bytes)' \
    'crate::session_origin::body_session_gate("/cli/terminal/scroll", None, &body_bytes)' \
    "e2e_group_body_routes_history_titles"
bite "F: dispatcher set-focus gate" "$D" \
    'crate::session_origin::body_session_gate("/cli/terminal/set-focus", super::http::extract_token(&query), &body_bytes)' \
    'crate::session_origin::body_session_gate("/cli/terminal/set-focus", None, &body_bytes)' \
    "e2e_group_body_routes_history_titles"
bite "F: dispatcher lifecycle-write gate" "$D" \
    'crate::session_origin::lifecycle_write_gate(super::http::extract_token(&query), &body_bytes)' \
    'crate::session_origin::lifecycle_write_gate(None, &body_bytes)' \
    "e2e_group_body_routes_history_titles"
bite "F: dispatcher compose-history filter" "$D" \
    'Some(user) => crate::session_origin::filter_compose_history(body, &user),' \
    'Some(_) => body,' \
    "e2e_group_body_routes_history_titles"
bite "F: tab titles show a Member another's shell tab" "$O" \
    '            let hidden = hidden_tabs(&user);' \
    '            let hidden = std::collections::HashSet::<String>::new();' \
    "e2e_group_body_routes_history_titles"
bite "F: dispatcher set-tab-title gate" "$D" \
    'crate::session_origin::tab_title_gate(super::http::extract_token(&query), &body_bytes)' \
    'crate::session_origin::tab_title_gate(None, &body_bytes)' \
    "e2e_group_body_routes_history_titles"
bite "F: events show a Member another's tab title" "$O" \
    '        SessionEvent::TabTitleChanged { tab_id, .. } => member_may_see_tab(user, tab_id),' \
    '        SessionEvent::TabTitleChanged { tab_id, .. } => member_may_see_tab(user, tab_id) || true,' \
    "e2e_group_read_subscribe_events"
bite "F: events show a Member another's activity" "$O" \
    '        SessionEvent::SessionActivityChanged { agent_name, .. } => !hidden.contains(agent_name) && live_named_visible(user, agent_name),' \
    '        SessionEvent::SessionActivityChanged { agent_name, .. } => !hidden.contains(agent_name) || live_named_visible(user, agent_name) || true,' \
    "shell_floor_events_and_more_listings_leave_others_out"
bite "F: events show a Member another's status" "$O" \
    '        SessionEvent::AgentStatusChanged { pane_id, .. } => !hidden.contains(pane_id) && live_id_visible(user, pane_id),' \
    '        SessionEvent::AgentStatusChanged { pane_id, .. } => !hidden.contains(pane_id) || live_id_visible(user, pane_id) || true,' \
    "shell_floor_events_and_more_listings_leave_others_out"


# ── G: the session writer itself (a write for a login below Admin) ──
bite "G: the session writer lets any login type (write_floor)" "crates/k2-core/src/terminal/write_floor.rs" \
    '        Some(user) => CHECK.get().is_some_and(|check| check(&user, id, program)),' \
    '        Some(user) => CHECK.get().is_some_and(|check| check(&user, id, program)) || true,' \
    "the_session_writer_refuses_a_members_bytes_into_anothers_shell"
bite "G: a session lets any login type (may_write)" "crates/k2-core/src/terminal/daemon_pty.rs" \
    '        super::write_floor::may_write(&self.session_id, self.program.as_deref())' \
    '        super::write_floor::may_write(&self.session_id, self.program.as_deref()) || true' \
    "e2e_group_write_send_grid"
bite "G: the session writer skips its check" "crates/k2-core/src/terminal/daemon_pty.rs" \
    '        if !self.may_write() {
            log_debug!(' \
    '        if !self.may_write() && false {
            log_debug!(' \
    "the_session_writer_refuses_a_members_bytes_into_anothers_shell"
bite "G: the legacy terminal writer skips its check" "crates/k2-core/src/terminal/alacritty_backend.rs" \
    '            Some(sid) => super::write_floor::may_write(&sid, None),' \
    '            Some(sid) => super::write_floor::may_write(&sid, None) || true,' \
    "shell_floor_the_legacy_writer_refuses_a_member"
bite "G: dispatcher names no login for the request (awareness publish)" "$D" \
    'crate::session_origin::name_request(&[bearer_token.as_deref(), super::http::extract_token(&query)]);' \
    'crate::session_origin::name_request(&[None]);' \
    "e2e_group_write_send_grid"
bite "G: a live session write reports success when refused" "$S/session_lookup.rs" \
    '        if !self.0.may_write() {
            return Err(' \
    '        if !self.0.may_write() && false {
            return Err(' \
    "e2e_group_write_send_grid"


# ── H: threads a request starts carry its login ──
bite "H: a thread a request starts drops its login (carry_acting)" "$S/rt.rs" \
    '
    move || k2_core::terminal::write_floor::with_acting(acting, f)
}' \
    '
    move || k2_core::terminal::write_floor::with_acting(acting.filter(|_| false), f)
}' \
    "carry_acting_hands_the_login_to_another_thread"
bite "H: the dispatcher blocking work drops the login" "$S/rt.rs" \
    'tokio::task::spawn_blocking(move || k2_core::terminal::write_floor::with_acting(acting, f))' \
    'tokio::task::spawn_blocking(move || k2_core::terminal::write_floor::with_acting(acting.filter(|_| false), f))' \
    "spawn_blocking_carries_the_request_login"
bite "H: a Thread delivery job forgets the login it was queued for" "$S/overlay_routes.rs" \
    '            first: None,
            acting: k2_core::terminal::write_floor::acting(),' \
    '            first: None,
            acting: None,' \
    "a_thread_job_keeps_and_acts_for_its_login"
bite "H: a Thread delivery runs with no login" "$S/overlay_routes.rs" \
    '        k2_core::terminal::write_floor::with_acting(acting, || self.run_as())
    }

    fn run_as(self) -> ThreadDelivery {' \
    '        k2_core::terminal::write_floor::with_acting(acting.filter(|_| false), || self.run_as())
    }

    fn run_as(self) -> ThreadDelivery {' \
    "a_thread_job_keeps_and_acts_for_its_login"
bite "H: a Member's awareness signal is queued for a session" "$S/providers.rs" \
    '        if k2_core::terminal::write_floor::acting().is_some() {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,' \
    '        if k2_core::terminal::write_floor::acting().is_some() && false {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,' \
    "a_members_signal_is_never_queued_for_a_session"

bite "H: a dismiss or deny reason is typed in uncleaned" "$S/permission/inject.rs" \
    '    crate::overlay_routes::strip_untrusted_controls(&crate::workspace_msg::sanitize_inject_text(&one_line)).trim().to_string()' \
    '    reason.trim().to_string()' \
    "a_reason_is_typed_in_clean"


# ── I: a person's or guest's words are typed in clean ──
bite "I: the cleaner keeps control characters" "$S/workspace_msg.rs" \
    'no_esc.split('\''\t'\'').map(crate::overlay_routes::strip_untrusted_controls)' \
    'no_esc.split('\''\t'\'').map(str::to_string)' \
    "a_named_message_is_typed_in_clean"
bite "I: a named message is typed in uncleaned" "$S/workspace_msg.rs" \
    'let sender = stamp_name(from, "external");
    let text = &quote_stamp_lines(&clean_person_text(text));' \
    'let sender = stamp_name(from, "external");
    let text = &quote_stamp_lines(text);' \
    "a_named_message_is_typed_in_clean"
bite "I: a composer message is typed in uncleaned" "$S/workspace_msg.rs" \
    'let sender = stamp_name(from, "owner");
    let text = &quote_stamp_lines(&clean_person_text(text));' \
    'let sender = stamp_name(from, "owner");
    let text = &quote_stamp_lines(text);' \
    "a_composer_message_is_typed_in_clean"
bite "I: a guest's words are typed in uncleaned" "$S/workspace_msg.rs" \
    'Sender::Guest(label) => format!("[{label}] {}", clean_person_text(text)),' \
    'Sender::Guest(label) => format!("[{label}] {}", text),' \
    "a_guests_words_are_typed_in_clean"
bite "I: a notice is typed in uncleaned" "$S/workspace_msg.rs" \
    'pub(crate) fn notice_payload(line: &str) -> String {
    clean_inline(line)' \
    'pub(crate) fn notice_payload(line: &str) -> String {
    line.to_string()' \
    "a_notice_is_typed_in_as_one_clean_line"

bite "I: the one-line cleaner keeps line breaks" "$S/workspace_msg.rs" \
    '    let one_line: String = text.chars().map(|c| if matches!(c, '"'"'\n'"'"' | '"'"'\r'"'"' | '"'"'\u{2028}'"'"' | '"'"'\u{2029}'"'"') { '"'"' '"'"' } else { c }).collect();
    clean_person_text(&one_line)' \
    '    let one_line: String = text.to_string();
    clean_person_text(&one_line)' \
    "an_approval_device_name_is_one_clean_line"

echo "bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
