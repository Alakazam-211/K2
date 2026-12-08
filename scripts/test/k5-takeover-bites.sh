#!/usr/bin/env bash
# K5's takeover (0.47.0 lane "takeover"): the bites for the Steward's
# receiver-review rules. Each one takes away one rule, runs the test that
# pins it, and expects it to FAIL; then the file is put back. Run on a
# compute node from a clean checkout of the branch, brand k5:
#   K2_BRAND_DIR=$PWD/brand/k5 bash scripts/test/k5-takeover-bites.sh
#   (BITES='<words>|<words>': only the bites whose names hold one of them)
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
bak="$(mktemp)"; log="$(mktemp)"

# bite <name> <file> <old> <new> <crate> <cargo test args...>
bite() {
    local name="$1" file="$2" old="$3" new="$4" crate="$5"; shift 5
    local want=0 pat
    IFS='|' read -ra pats <<< "${BITES:-}"
    [ "${#pats[@]}" -eq 0 ] && want=1
    for pat in "${pats[@]}"; do case "$name" in *"$pat"*) want=1 ;; esac; done
    [ "$want" = 1 ] || return
    cp "$file" "$bak"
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
}

M=crates/k2-client/src/takeover_marker.rs
D=crates/k2-daemon/src/k5_takeover.rs
H=crates/k2-client/src/takeover/handover_hooks.rs

# The commit marker is written exactly once: its bytes are the commit id.
bite "marker: the writer replaces one that is there" "$M" \
    "    if std::fs::symlink_metadata(&dest).is_ok() {
        return Ok(false);
    }
    let body = marker_body(rec)?;
    let tmp = write_tmp(real_home, &body)?;
    let linked = std::fs::hard_link(&tmp, &dest);" "    let body = marker_body(rec)?;
    let tmp = write_tmp(real_home, &body)?;
    let linked = std::fs::rename(&tmp, &dest);" \
    k2-client --lib -- the_commit_marker_is_written_once
bite "marker: K5's daemon rewrites it on a resume" "$D" \
    "    if std::fs::symlink_metadata(real_home.join(k2_core::takeover_marker::MARKER_FILE)).is_ok() {
        return Ok(false);
    }" "    let _ = k2_core::takeover_marker::remove_marker(real_home);" \
    k2-daemon --lib -- the_commit_marker_is_written_once
# The undo's sweep reads committed_in(real_home) at the delete.
bite "sweep: committed not read at the delete" "$H" \
    "    let committed = crate::k5_bridge::receive::committed_in(real_home);" "    let committed = { let _ = real_home; false };" \
    k2-client --lib -- the_sweep_reads_committed_in_at_the_delete

E=crates/k2-client/src/takeover/mod.rs
# M1: the veto before any undo step; the facts decided under it; the
# re-check once K5's daemon is gone; the daemon's commit only under the
# gate; the home undo refused after the commit.
bite "M1: no veto before the undo" "$E" \
    "        if let Err(e) = self.os.veto_commit(&self.plan.journal_dir()) {" "        if let Err(e) = Ok::<(), String>(()) {" \
    k2-client --lib -- m1_a_commit_landing_as_the_undo_begins
bite "M1: the facts not read before the undo steps" "$E" \
    "        if self.committed() {
            return UndoEnd::Committed(j);
        }" "" \
    k2-client --lib -- m1_a_commit_landing_as_the_undo_begins
bite "M1: no re-check once K5's daemon stopped" "$E" \
    "        if self.committed() {
            return Err(COMMITTED_DURING_UNDO.into());
        }" "" \
    k2-client --lib -- m1_a_commit_seen_once_k5s_daemon_stops
bite "M1: the facts fail open on an unreadable record" "$E" \
    "                Some(Some(v)) if v.get(\"result\").and_then(Value::as_str) != Some(crate::k5_bridge::records::ACK_STORED) => {}
                Some(_) => return true," "                Some(Some(v)) if v.get(\"result\").and_then(Value::as_str) != Some(crate::k5_bridge::records::ACK_STORED) => {}
                Some(None) => {}
                Some(_) => return true," \
    k2-client --lib -- m1_the_commit_facts_fail_closed
bite "M1: K5's daemon commits past the veto" "$D" \
    "    k2_core::takeover::commit_gate::commit_if_allowed(dir, || write_commit_marker(real_home, record))" "    let _ = dir;
    write_commit_marker(real_home, record)" \
    k2-daemon --lib -- m1_no_commit_once_the_undo_began
bite "M1: the home undo after a done move" "$D" \
    "            Ok(Some(r)) if r.phase == k2_core::home_move::Phase::Done => {" "            Ok(Some(r)) if false && r.phase == k2_core::home_move::Phase::Done => {" \
    k2-daemon --lib -- m1_the_home_undo_refuses_after_the_commit
# M2: no engine's go with a switch pending stops K5's daemon.
bite "M2: the daemon boots on K2's home with a switch pending" "$D" \
    "                Err(e) => Gate::Stop(e)," "                Err(e) => Gate::Hold(e)," \
    k2-daemon --lib -- m2_a_pending_switch_without_the_engines_go
# After the engine's go, K5 never runs on ~/.k2: a move that didn't land
# stops the daemon (the coordinator's ruling, 12-03).
bite "go: a refused move goes on" "$D" \
    "        Ok(BootMove::Refused(r)) => return Some(format!(\"the home move refused ({r})\"))," "        Ok(BootMove::Refused(_)) => return None," \
    k2-daemon --lib -- a_go_whose_move_refuses_stops_the_daemon
bite "go: a real ~/.k2 after the move goes on" "$D" \
    "        Ok(_) => Some(format!(\"{} is still K2's home after the move\", k2.display()))," "        Ok(_) => None," \
    k2-daemon --lib -- a_go_stops_unless_k2_is_the_moves_link
bite "go: the boot doesn't check the move" crates/k2-daemon/src/daemon_main.rs \
    "        if let Some(why) = crate::k5_takeover::after_go(user_home.as_deref(), &k5_moved) {" "        if let Some(why) = { let _ = (&user_home, &k5_moved); None::<String> } {" \
    k2-daemon --lib -- the_boot_stops_after_a_go_whose_move_didnt_land
# Brand k2's pin (rule 6): the home-move call carries its own receive gate
# on the line above it. Brand k2 only, so this bite runs under brand k2.
K2_BRAND_DIR="$PWD/brand/k2" bite "gate: the move call's own receive gate changed" crates/k2-daemon/src/daemon_main.rs \
    "    #[cfg(k2_bridge_receive)]
    let k5_moved = k2_core::home_rewrite::at_boot(" "    #[cfg(any(k2_bridge_receive, k2_never))]
    let k5_moved = k2_core::home_rewrite::at_boot(" \
    k2-daemon --lib -- brand_k2_has_no_home_move_boot_call
bite "M2: no recovery at the app's launch" src-tauri/src/lib.rs \
    "    commands::k5_takeover::recover_at_launch();" "" \
    k2-client --lib -- m2_the_app_recovers_before_anything_reads_a_home
# M3: only a link into ~/.k5 is K5's.
bite "M3: any link counts as K5's" crates/k2-client/src/k5_bridge/home_choice.rs \
    "            Ok(m) if m.file_type().is_symlink() && k2_links_to_k5(user_home) => HomeChoice::K2Name," "            Ok(m) if m.file_type().is_symlink() && (true || k2_links_to_k5(user_home)) => HomeChoice::K2Name," \
    k2-client --lib -- m3_only_a_link_into_k5_is_k5s
# SHOULDs and NITs.
bite "run lock: none" "$E" \
    "        if self.os.kind(&self.plan.journal_dir()) == Kind::Dir {
            self.os.run_lock(&self.plan.journal_dir()).map(Some)" "        if false {
            self.os.run_lock(&self.plan.journal_dir()).map(Some)" \
    k2-client --lib -- takeover::tests::review::one_run_at_a_time
bite "run lock: none on the real layer" crates/k2-client/src/takeover/real_os.rs \
    "    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {" "    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0 {" \
    k2-client --lib -- one_run_at_a_time_on_the_real_layer
bite "guard: any link is taken over" crates/k2-client/src/takeover/os.rs \
    "            Ok(!taken_over)" "            Ok(!taken_over && false)" \
    k2-client --lib -- the_guard_reads_homes_and_fails_closed
bite "relink undo: any path the journal names" "$E" \
    "            if !self.plan.cli_links.iter().any(|l| l.link == link) {
                continue;
            }" "" \
    k2-client --lib -- the_link_undo_touches_only_the_plans_links
bite "trash: the preflight's guard only" "$E" \
    "        match self.os.other_users_with_k2() {
            Ok(v) if v.is_empty() => {}" "        match Ok::<Vec<OtherUser>, String>(Vec::new()) {
            Ok(v) if v.is_empty() => {}" \
    k2-client --lib -- the_trash_asks_the_guard_again
bite "pin: any K5 daemon program" crates/k2-client/src/takeover/real_os.rs \
    "    if got != want {" "    if false && got != want {" \
    k2-client --lib -- the_daemon_checked_in_is_the_planned_program

# The Steward's round 2 (12-03): two fail-open fixes and N1-N3.
R2=takeover::tests::review2
bite "r2 fix1: the marker's stat error reads as missing" "$E" \
    "        match self.os.kind_checked(&real.join(marker::FILE_NAME)) {" "        match Ok::<Kind, String>(self.os.kind(&real.join(marker::FILE_NAME))) {" \
    k2-client --lib -- $R2::r2_a_stat_error
bite "r2 fix1: a journal or record stat error reads as missing" "$E" \
    "            match self.os.kind_checked(p) {" "            match Ok::<Kind, String>(self.os.kind(p)) {" \
    k2-client --lib -- $R2::r2_a_stat_error_counts_as_committed
bite "r2 fix1: the real layer maps errors to missing" crates/k2-client/src/takeover/real_os.rs \
    "            Err(e) => Err(format!(\"can't look at {}: {e}\", path.display()))," "            Err(_) => Ok(Kind::Missing)," \
    k2-client --lib -- a_stat_error_counts_as_committed_on_the_real_layer
bite "r2 fix1: a journal that can't be looked at is nothing" "$E" \
    "            Err(e) => return Some(Outcome::Refused(e)),
        }
        let _held" "            Err(_) => return None,
        }
        let _held" \
    k2-client --lib -- $R2::r2_a_journal_that_cant_be_looked_at_is_refused
bite "r2 fix2: any outcome goes on" crates/k2-client/src/takeover/entry.rs \
    "        Some(other) => return Some(format!(\"the recovery didn't finish: {other:?}\"))," "        Some(_) => {}" \
    k2-client --lib -- $R2::r2_the_app_holds_unless_recovery_finished
bite "r2 fix2: the flag is ignored" crates/k2-client/src/takeover/entry.rs \
    "    match flag {
        crate::k5_bridge::pending::Pending::No => None," "    match &crate::k5_bridge::pending::Pending::No {
        crate::k5_bridge::pending::Pending::No => None," \
    k2-client --lib -- $R2::r2_the_app_holds_unless_recovery_finished
bite "r2 fix2: the hold doesn't hold the writers" crates/k2-client/src/k5_bridge/home_choice.rs \
    "    unfinished || (crate::paths::home_override().is_none() && writes_held_in(user_home))" "    let _ = unfinished;
    crate::paths::home_override().is_none() && writes_held_in(user_home)" \
    k2-client --lib -- $R2::r2_an_unfinished_switch_holds_every_home_write
bite "r2 fix2: the app's launch never holds" src-tauri/src/commands/k5_takeover.rs \
    "        k2_client::k5_bridge::home_choice::hold_unfinished_switch(&why);" "        let _ = why;" \
    k2-client --lib -- $R2::r2_the_app_holds_after_an_unfinished_recovery
bite "r2 fix2: the hold doesn't stop the app" src-tauri/src/lib.rs \
    "    if k5_home_held() {
        K5_BRIDGE_STOP.store(true, std::sync::atomic::Ordering::SeqCst);" "    if k5_home_held() {" \
    k2-client --lib -- $R2::r2_the_app_holds_after_an_unfinished_recovery
bite "r2 N1: a linked ~/.k5 counts" crates/k2-client/src/k5_bridge/home_choice.rs \
    "    if !std::fs::symlink_metadata(&k5).is_ok_and(|m| m.is_dir()) {" "    if false {" \
    k2-client --lib -- $R2::r2_n1_a_k5_that_is_itself_a_link_is_never_k5s
bite "r2 N2: any flag stat error skips the gate" "$D" \
    "        Err(e) => e.kind() != std::io::ErrorKind::NotFound," "        Err(_) => false," \
    k2-daemon --lib -- n2_a_flag_that_cant_be_looked_at_is_a_takeover
bite "r2 N3: anything at the marker's name is a commit" "$D" \
    "            Err(e) => return Err(format!(\"{} can't be read as K5's marker: {e}\", marker.display()))," "            Err(_) => return Ok(true)," \
    k2-daemon --lib -- n3_only_a_readable_commit_counts_and_a_stat_error_stops
bite "r2 N3: a stat error is no takeover" "$D" \
    "        Err(e) if pending.is_pending() => return Gate::Stop(e)," "        Err(_) if pending.is_pending() => return Gate::NoTakeover," \
    k2-daemon --lib -- n3_only_a_readable_commit_counts_and_a_stat_error_stops

# Rosson 12-05: one confirm, an automatic cleanup, a password on every system.
R1205=crates/k2-client/src/k5_bridge
bite "1205: the Linux switch runs unconfirmed" crates/k2-client/src/takeover/entry.rs \
    "    check(password).map_err(|_| NOT_CONFIRMED.to_string())?;" "    let _ = check;" \
    k2-client --lib -- the_linux_switch_is_confirmed_once_with_the_login_password
bite "1205: the app's Linux start skips the confirm" src-tauri/src/commands/k5_takeover.rs \
    "    let report = k2_client::takeover::entry::confirmed(password, &k2_client::k5_bridge::person::check_login_password, || {
        k2_client::takeover::entry::run_on_linux(&ctx, &unit)
    })?;" "    let _ = password;
    let report = k2_client::takeover::entry::run_on_linux(&ctx, &unit);" \
    k2-client --lib -- the_apps_linux_start_confirms_before_the_engine
bite "1205: Windows Hello only" "$R1205/person.rs" \
    "        HelloAnswer::NotSetUp | HelloAnswer::Closed => WindowsStep::AskPassword," "        HelloAnswer::NotSetUp => WindowsStep::AskPassword,
        HelloAnswer::Closed => WindowsStep::Declined," \
    k2-client --lib -- windows_offers_the_password_whenever_hello_isnt_the_answer
bite "1205: the Linux password reaches the helper without its NUL" "$R1205/person.rs" \
    "stdin.write_all(password).and_then(|_| stdin.write_all(&[0]))" "stdin.write_all(password)" \
    k2-client --lib -- the_login_password_goes_to_the_helper_as_pam_sends_it
bite "1205: K5's cleanup says nothing when it couldn't" "$R1205/import_record.rs" \
    "    if rec.k2_copies != copies::LEFT {
        return None;" "    if true {
        return None;" \
    k2-client --lib -- rosson_1205_the_cleanup_asks_nobody_and_says_plainly
K2_BRAND_DIR="$PWD/brand/k2" bite "1205: K2's daemon asks before the cleanup" crates/k2-daemon/src/k5_handover/retire_mode.rs \
    "    if confirm_here {
        return run_vault(&ctx, &Probe, &Proof::ArrivalChecked);" "    if confirm_here {
        let _ = crate::vault::local_auth::confirm(\"x\");
        return run_vault(&ctx, &Probe, &Proof::ArrivalChecked);" \
    k2-client --lib -- the_cleanup_asks_nobody
K2_BRAND_DIR="$PWD/brand/k2" bite "1205: the automatic cleanup skips the vault check" "$R1205/retire.rs" \
    "    check_marker(ctx, home)?;
    check_vault(ctx, probe, home)?;" "    check_marker(ctx, home)?;" \
    k2-client --lib -- t43b_the_automatic_cleanup_deletes_nothing_until_arrival_is_confirmed
K2_BRAND_DIR="$PWD/brand/k2" bite "1205: Windows' prompt drops the password" crates/k2-daemon/src/vault/windows_presence.rs \
    "                WindowsStep::AskPassword => credentials(reason)," "                WindowsStep::AskPassword => Answer::Declined(\"no\".into())," \
    k2-daemon --lib -- rosson_1205_confirm_the_switch_is_the_one_prompt

# 0.47.2: on a Mac this_app is the .app bundle, never its program.
E=crates/k2-client/src/takeover/entry.rs
B=takeover::bundle_tests
bite "0472: this_app is the program again (0.47.1)" "$E" \
    "pub fn mac_app_bundle(exe: &Path) -> Result<PathBuf, String> {
" "pub fn mac_app_bundle(exe: &Path) -> Result<PathBuf, String> {
    if !exe.as_os_str().is_empty() {
        return Ok(exe.to_path_buf());
    }
" \
    k2-client --lib -- $B
bite "0472: the helper is derived from somewhere else" "$E" \
    "    let exe = ctx.handover_helper();" "    let exe = handover_helper_in(ctx.this_daemon);" \
    k2-client --lib -- $B::the_apps_mac_sites_take_the_bundle
bite "0472: a bundle without the helper passes" "$E" \
    "        if helper.is_file() {" "        if true {" \
    k2-client --lib -- $B::a_bundle_without_the_helper_is_refused
bite "0472: the relink guard ignores this bundle" crates/k2-client/src/takeover/mod.rs \
    "        !abs.starts_with(&self.plan.new_app) && crate::cli_install::is_k2_cli_target(&abs)" "        crate::cli_install::is_k2_cli_target(&abs)" \
    k2-client --lib -- $B::the_relink_guard_leaves_links_into_this_bundle
bite "0472: no same-bundle check" crates/k2-client/src/takeover/mod.rs \
    "        if p.old_app.as_deref() == Some(p.new_app.as_path()) {" "        if p.old_app.is_none() && p.old_app.as_deref() == Some(p.new_app.as_path()) {" \
    k2-client --lib -- $B::preflight_refuses_when_this_app_is_k2s_bundle
bite "0472: the app's Mac this_install takes the program" src-tauri/src/commands/k5_takeover.rs \
    "    Ok((p.app, p.daemon, p.cli))" "    Ok((std::env::current_exe().map_err(|e| e.to_string())?, p.daemon, p.cli))" \
    k2-client --lib -- $B::the_apps_mac_sites_take_the_bundle
bite "0472: the switch's error file is readable by others" crates/k2-client/src/takeover/switch_error.rs \
    ".mode(0o600).custom_flags" ".mode(0o644).custom_flags" \
    k2-client --lib -- takeover::switch_error::tests::a_rollback_is_written_to_the_support_folder
bite "0472: a rollback writes no error file" crates/k2-client/src/takeover/switch_error.rs \
    "            Outcome::RolledBack { step, why } => SwitchError {" "            Outcome::RolledBack { .. } => return None,
            #[allow(unreachable_patterns)]
            Outcome::RolledBack { step, why } => SwitchError {" \
    k2-client --lib -- takeover::switch_error::tests::a_rollback_is_written_to_the_support_folder

echo "k5-takeover-bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
