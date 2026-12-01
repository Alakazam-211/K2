#!/usr/bin/env bash
# 0.46.20 password resets: the bites. Each one breaks one rule (the root
# owner reset's caller, socket and attestation checks, the reset links'
# who-for-whom, presence, single use, expiry and cancel), runs the tests
# that pin it and expects them to FAIL; then the file is put back. Run on a
# compute node from a clean checkout:
#   bash scripts/test/password-resets-bites.sh
# BITES=<word> runs only the bites whose name holds it.
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
TMP="$(mktemp -d "${TMPDIR:-/tmp}/pwreset-bites.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# bite <name> <file> <old> <new> <package> <test filter words…>
bite() {
    local name="$1" file="$2" old="$3" new="$4" pkg="$5"; shift 5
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
    if cargo test --locked -p "$pkg" --lib -- "$@" >"$TMP/bite.log" 2>&1; then
        echo "BITE $name: NOT caught (the tests still pass)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$TMP/bite.log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$TMP/bite.log" | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "^test .* FAILED$" "$TMP/bite.log" | sed 's/^/    /'; pass=$((pass + 1))
    fi
    cp "$TMP/bite.bak" "$file"
}

P=crates/k2-root-proto/src/owner_reset.rs
H=crates/k2-root-helper/src/owner_reset.rs
D=crates/k2-daemon/src/owner_reset_door.rs
C=crates/k2-core/src/login_reset_links.rs
R=crates/k2-daemon/src/login_reset_routes.rs

# (1) the root owner reset: the helper's entry.
bite "helper caller: the daemon user's sudo rule (or any non-root caller) gets through" "$H" \
    "if who.uid.is_none() || who.uid == Some(daemon_uid) {" "if false && who.uid == Some(daemon_uid) {" \
    k2-root-helper the_daemon_users_sudo_rule_never_reaches_it
bite "helper agents: a root process inside the agents' slice gets through" "$P" \
    'if cg == top || cg.starts_with(&format!("{top}/")) {' 'if false && cg == top {' \
    k2-root-helper any_ancestor_inside_the_agents_slice_or_the_daemon_unit_is_refused
bite "helper agents: a root process inside the daemon's unit gets through" "$P" \
    'if cg == unit || cg.starts_with(&format!("{unit}/")) {' 'if false && cg == unit {' \
    k2-root-helper any_ancestor_inside_the_agents_slice_or_the_daemon_unit_is_refused
bite "helper socket: the password goes to a listener that isn't the daemon" "$H" \
    "Ok((pid, uid)) if pid == main && uid == daemon_uid => {}" "Ok(_) => {}" \
    k2-root-helper a_listener_that_isnt_the_reset_socket_gets_nothing
bite "helper stdin: more than the cap is taken" "$H" \
    "if buf.len() > PASSWORD_CAP {" "if false && buf.len() > PASSWORD_CAP {" \
    k2-root-helper the_password_is_stdin_only_one_line_capped
bite "helper stdin: a second line is taken" "$H" \
    "if buf.iter().any(|b| matches!(b, b'\n' | b'\r' | 0)) {" "if false {" \
    k2-root-helper the_password_is_stdin_only_one_line_capped
bite "helper catalog: the entry is reached through the verb catalog's checks instead of its own" crates/k2-root-helper/src/lib.rs \
    "if k2_root_proto::owner_reset::is_root_entry(args) {" "if false && k2_root_proto::owner_reset::is_root_entry(args) {" \
    k2-root-helper the_daemon_users_sudo_rule_never_reaches_it
bite "attestation: an expired one is taken" "$P" \
    "if now >= a.expires_at {" "if false && now >= a.expires_at {" \
    k2-root-proto an_attestation_is_short_lived_bound_and_for_root

# (1) the daemon's socket.
bite "daemon peer: a peer that isn't root is admitted" "$D" \
    "if peer.uid != 0 {" "if false && peer.uid != 0 {" \
    k2-daemon owner_reset_door::tests::the_peer_must_be_root_outside_the_agents
bite "daemon peer: an agent's root process is admitted" "$D" \
    "if in_agent_cgroup(cg, judge) || cgroup_outside_agents(cg, unit).is_err() {" "if false {" \
    k2-daemon owner_reset_door::tests::the_peer_must_be_root_outside_the_agents
bite "daemon flag: an old helper's reset is taken" "$D" \
    "if !helper_ok {" "if false && !helper_ok {" \
    k2-daemon owner_reset_door::tests::a_helper_without_the_flag_is_too_old
bite "daemon flag: the protocol number alone" "$D" \
    "st.usable(k2_root_proto::version::OWNER_RESET_MIN_PROTOCOL)
        && st.version_json" "st.usable(k2_root_proto::version::OWNER_RESET_MIN_PROTOCOL)
        || st.version_json" \
    k2-daemon owner_reset_door::tests::the_flag_is_checked_never_the_number_alone
bite "daemon nonce: an attestation is taken twice" "$D" \
    "if !nonces.take(&a.nonce, a.expires_at, now) {" "if false && !nonces.take(&a.nonce, a.expires_at, now) {" \
    k2-daemon owner_reset_door::tests::an_attestation_is_short_lived_and_works_once
bite "daemon owners only: an Admin's password is reset by root" "$D" \
    "|r, _disabled| r == k2_core::connect_users::Role::Owner, NOT_OWNER)" "|_, _| true, NOT_OWNER)" \
    k2-daemon owner_reset_door::tests::only_owner_logins_and_the_password_rules

# (2) reset links.
bite "links: an Admin makes one for an Admin" "$C" \
    "(Role::Admin, Role::Member | Role::VoiceChat)" "(Role::Admin, Role::Member | Role::VoiceChat | Role::Admin)" \
    k2-daemon login_reset_routes::tests::no_link_for_an_owner_and_no_admin_for_an_admin
bite "links: an Owner login gets one" "$C" \
    "(Role::Owner, Role::Admin | Role::Member | Role::VoiceChat)" "(Role::Owner, _)" \
    k2-daemon login_reset_routes::tests::no_link_for_an_owner_and_no_admin_for_an_admin
bite "links: an agent makes one" "$R" \
    'Who::Agent { .. } | Who::Shell { .. } => Err(refusal(' 'Who::Agent { .. } | Who::Shell { .. } => Ok(Maker { label: "agent".into(), role: Role::Owner, login: None }), Who::Wrong if false => Err(refusal(' \
    k2-daemon login_reset_routes::tests::only_a_person_who_is_an_owner_or_admin_makes_one
bite "links: the owner token makes one without this computer's check" "$R" \
    'if let Err(r) = crate::connect_users_routes::owner_login_gate("reset-link", &target, req.confirm_token.as_deref()) {' 'if let Err(r) = Ok::<(), CliResponse>(()) {' \
    k2-daemon login_reset_routes::tests::making_one_needs_the_makers_presence
bite "links: a login makes one without its password" "$R" \
    "match cu::check_and_record(login, pw) {" "match cu::LoginOutcome::Ok {" \
    k2-daemon login_reset_routes::tests::making_one_needs_the_makers_presence
bite "links: a link works twice" "$C" \
    "let found = s.links.iter().position(|l| l.hash == hash).map(|i| s.links.remove(i));" "let found = s.links.iter().position(|l| l.hash == hash).map(|i| s.links[i].clone());" \
    k2-daemon login_reset_routes::tests::a_link_works_once_and_signs_the_login_out
bite "links: an expired link works" "$C" \
    "Some(l) if l.expires_at > now => Taken::Live(l)," "Some(l) => Taken::Live(l)," \
    k2-daemon login_reset_routes::tests::expired_and_cancelled_links_are_refused
bite "links: a new link leaves the older one working" "$C" \
    "    s.links.retain(|l| l.login != login);" "" \
    k2-daemon login_reset_routes::tests::expired_and_cancelled_links_are_refused
bite "links: the rules aren't checked again when it is used" "$R" \
    "|r, disabled| !disabled && links::may_make(maker_role, r), NOT_NOW)" "|r, _disabled| links::may_make(maker_role, r) || true, NOT_NOW)" \
    k2-daemon login_reset_routes::tests::the_rules_are_checked_again_when_the_link_is_used
bite "links: the login's sessions outlive the reset" crates/k2-core/src/connect_users.rs \
    "        user.token_epoch = user.token_epoch.wrapping_add(1);
        user.must_change_password = temporary;
        if temporary {
            user.fixed_password = false;
        }
        Ok(())
    })?;
    let ended = revoke_user_sessions(&username) + revoke_user_device_sessions(&username);" "        user.must_change_password = temporary;
        if temporary {
            user.fixed_password = false;
        }
        Ok(())
    })?;
    let ended = 1usize;" \
    k2-daemon login_reset_routes::tests::a_link_works_once_and_signs_the_login_out

# 0.46.20 review: root runs only root's code; every ancestor; the greeting;
# the phone told; disabled logins; a demoted or removed maker.
bite "helper own file: the helper runs though its file or folder isn't root's alone" "$H" \
    "if let Err(why) = own_binary_is_roots(ctx) {" "if let Err(why) = Ok::<(), String>(()) {" \
    k2-root-helper the_helper_runs_only_as_roots_own_file
bite "helper ancestors: only the person's shell is checked, not every process above" "$H" \
    "    checked.extend(ancestors(ctx).iter().map(i32::to_string));" "    checked.push(who.pid.to_string()); let _ = ancestors;" \
    k2-root-helper any_ancestor_inside_the_agents_slice_or_the_daemon_unit_is_refused
bite "helper greeting: the password goes to a daemon socket that isn't the reset socket" "$H" \
    "Ok(g) if g == GREETING => {}" "Ok(_) => {}" \
    k2-root-helper a_listener_that_isnt_the_reset_socket_gets_nothing
bite "daemon phone: the owner's phones are read after the reset ended them" "$D" \
    "    let phones = notices.phones(login);
    let res = k2_core::connect_users::reset_password_vouched(login, &req.password, true, |r, _disabled| r == k2_core::connect_users::Role::Owner, NOT_OWNER);" "    let res = k2_core::connect_users::reset_password_vouched(login, &req.password, true, |r, _disabled| r == k2_core::connect_users::Role::Owner, NOT_OWNER);
    let phones = notices.phones(login);" \
    k2-daemon owner_reset_door::tests::an_owner_login_is_reset_signed_out_audited_and_noticed_on_its_phone
bite "links phone: the login's phones are read after the reset ended them" "$R" \
    "    let phones = notices.phones(&link.login);
    match cu::reset_password_vouched(" "    let phones: crate::reset_notice::Phones = Vec::new();
    match cu::reset_password_vouched(" \
    k2-daemon login_reset_routes::tests::a_link_works_once_and_signs_the_login_out
bite "links disabled: a turned-off login gets a link" "$R" \
    "if cu::list_users().unwrap_or_default().iter().any(|u| u.username == target && u.disabled) {" "if false {" \
    k2-daemon login_reset_routes::tests::a_disabled_login_gets_no_link_and_a_link_dies_when_it_is_disabled
bite "links disabled: a link works on a login turned off after it was made" "$R" \
    "|r, disabled| !disabled && links::may_make(maker_role, r), NOT_NOW)" "|r, _disabled| links::may_make(maker_role, r), NOT_NOW)" \
    k2-daemon login_reset_routes::tests::a_disabled_login_gets_no_link_and_a_link_dies_when_it_is_disabled
bite "links maker: a link outlives its maker's demotion or removal" "$R" \
    "    cu::list_users().ok()?.into_iter().find(|u| u.username == login && !u.disabled).map(|u| u.role)" "    let _ = login;
    Some(Role::Admin)" \
    k2-daemon login_reset_routes::tests::a_maker_demoted_or_removed_after_making_the_link_kills_it

# The link door: its own per-client table and anonymous ceiling.
bite "throttle bucket: link uses share the App reset table" crates/k2-daemon/src/login_throttle.rs \
    '        Door::LoginLink => format!("{LOGIN_LINK_KEY_PREFIX}{}", if ip.is_empty() { "-" } else { ip }),' '        Door::LoginLink => reset_ip_key(ip),' \
    k2-daemon routes::dispatcher::reset_door_tests::reset_links_and_app_resets_have_separate_doors
bite "throttle ceiling: link uses share the App reset ceiling" crates/k2-daemon/src/login_throttle.rs \
    "            Door::LoginLink => &mut self.login_link_fails," "            Door::LoginLink => &mut self.reset_fails," \
    k2-daemon routes::dispatcher::reset_door_tests::reset_links_and_app_resets_have_separate_doors

echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
