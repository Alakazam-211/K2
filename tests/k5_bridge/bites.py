#!/usr/bin/env python3
"""The K2 side of the switch to K5: the bites. Run at the repo root
(tests/k5_bridge/bites.py B1 B2 ...; no names = all). Each bite: apply one break,
run the test that must catch it, expect a FAILURE, restore the file.
Exit 0 only when every bite was caught."""
import subprocess, sys

C = "crates/k2-client/src/k5_bridge/"
D = "crates/k2-daemon/src/"
BITES = [
    ("B1 floor lowered by an older block", C + "version.rs",
     "        Some(v) if v > now => {", "        Some(v) if v != now => {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::version::tests::t48_a_floor_only_rises"]),
    ("B2 versions compared as strings", C + "version.rs",
     "                            (Ident::Num(x), Ident::Num(y)) => x.cmp(y),", "                            (Ident::Num(x), Ident::Num(y)) => x.to_string().cmp(&y.to_string()),",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::version::tests::t48_compare_table"]),
    ("B3 an odd pending flag ignored", C + "pending.rs",
     "            Ok(true) => {\n                let (record, why) = read_record(&path);\n                return Pending::Yes { path, record, why };",
     "            Ok(true) => {\n                let (record, why) = read_record(&path);\n                if record.is_none() { continue; }\n                return Pending::Yes { path, record, why };",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::pending::tests::every_odd_flag_still_stops"]),
    ("B4 hard/kill flags not checked", C + "peer.rs",
     "            if s & cs::HARD == 0 || s & cs::KILL == 0 {", "            if false {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ("B5 entitlements not checked", C + "peer.rs",
     "            if let Some(e) = LOOSENING_ENTITLEMENTS.iter().find(|e| has(e)) {", "            if let Some(e) = LOOSENING_ENTITLEMENTS.iter().find(|e| has(e)).filter(|_| false) {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ("B6 floor not checked", C + "peer.rs",
     "            if !meets_floor(version, floor) {", "            if !meets_floor(version, floor) && false {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ("B7 cdhash compare skipped", C + "peer.rs",
     "                (Some(a), Some(b)) if !a.is_empty() && a == b => {}", "                _ if true => {}",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2b_cdhash_mismatch_is_refused"]),
    ("B8 app-set accepted from any checked peer", C + "serve.rs",
     "            let who = Identity::K2App;\n            if let Err(r) = hold_to(&mut peer, &who, deps) {",
     "            let who = Identity::K2App;\n            if let Err(r) = hold_to(&mut peer, &who, deps).map(|_| ()).or_else(|_| hold_to(&mut peer, &Identity::Receiver { floor: deps.floor.clone(), k5_app: deps.k5_app.clone() }, deps).map(|_| ())) {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::serve::tests::t50_t30b_each_verb_has_its_one_identity"]),
    ("B9 the app sends to any listener", C + "serve.rs",
     "    check(&who, &facts, own_uid).map_err(|r| format!(\"the handover socket isn't K2's daemon ({r})\"))?;",
     "    let _ = check(&who, &facts, own_uid);",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::serve::tests::the_app_sends_only_to_k2s_own_daemon"]),
    ("B10 the recheck before the write skipped", C + "serve.rs",
     "    if let Err(e) = peer.recheck(who) {", "    if let Err(e) = peer.recheck(who).and(Err::<(), String>(String::new())).or(Ok::<(), String>(())) {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::serve::tests::a_helper_below_the_floor_or_that_changed_gets_nothing"]),
    ("B11 the freeze ignores which session", C + "records.rs",
     "        !lifted && frozen.eq_ignore_ascii_case(session_sha256)", "        !lifted && (frozen.eq_ignore_ascii_case(session_sha256) || !session_sha256.is_empty())",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::records::tests::t38_the_freeze_survives_a_restart_until_the_ack_lifts_it"]),
    ("B12 the freeze kept in memory only (record ignored)", C + "records.rs",
     "        Ok(Some(r)) => r.freezes(session_sha256),", "        Ok(Some(_)) => false,",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::records::tests::t38_the_freeze_survives_a_restart_until_the_ack_lifts_it"]),
    ("B13 retire without the positive vault check", C + "retire.rs",
     "    if h.vault_id != anchor_id {", "    if h.vault_id != anchor_id && false {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::retire::tests::t43_every_faked_precondition_deletes_nothing"]),
    ("B14 retire trusts a hash item it didn't make", C + "retire.rs",
     "        Ok(false) => return no(\"retire-hash-not-ours\", format!(\"{service}/{account} isn't this program's own item\")),", "        Ok(false) => {}",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::retire::tests::t43_every_faked_precondition_deletes_nothing"]),
    ("B15 retire skips the pending check", C + "retire.rs",
     "    check_vault(ctx, probe, home)?;\n    check_not_pending(home)", "    check_vault(ctx, probe, home)",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::retire::tests::t43_every_faked_precondition_deletes_nothing"]),
    ("B16 retire takes the secret from argv", C + "retire.rs",
     "        [m] if m == mode => Ok(false),", "        [m] if m == mode => Ok(false),\n        [m, _] if m == mode => Ok(false),",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::retire::tests::t43_stdin_only"]),
    ("B17 Restore checks only kek", C + "restore.rs",
     "    let k5_vault_items = keychain.accounts(K5_VAULT_SERVICE).map(|a| a.len()).map_err(|e| e.to_string());",
     "    let k5_vault_items = keychain.accounts(K5_VAULT_SERVICE).map(|a| a.iter().filter(|x| *x == \"kek\").count()).map_err(|e| e.to_string());",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::restore::tests::t47_restore_when_the_facts_hold_even_with_an_unreadable_flag"]),
    ("B18 Restore offered while K5 holds the lock", C + "restore.rs",
     "    if matches!(f.lock_held, Ok(true)) {\n        return Offer::K5Finishing;\n    }",
     "    if matches!(f.lock_held, Ok(true)) && false {\n        return Offer::K5Finishing;\n    }",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::restore::tests::design_k5_holding_the_lock_is_finishing_and_never_restore"]),
    ("B19 the lock fd inherited by children", C + "lock_handoff.rs",
     "    set_cloexec(&f)?;\n    // SAFETY: a valid fd for the call.\n    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {",
     "    unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETFD, 0) };\n    // SAFETY: a valid fd for the call.\n    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::lock_handoff::tests::t46_the_lock_is_close_on_exec_and_no_child_holds_it"]),
    ("B20 the lock sent without the peer check", C + "lock_handoff.rs",
     "    check(&who, &facts, own_uid)?;\n    peer.recheck(&who)", "    let _ = check(&who, &facts, own_uid);\n    peer.recheck(&who)",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::lock_handoff::tests::t45_the_lock_goes_only_to_k5s_daemon"]),
    ("B21 the socket folder may be a link", C + "run_dir.rs",
     "    if meta.file_type().is_symlink() {\n        return Err(format!(\"{} is a link, not a folder\", dir.display()));\n    }",
     "",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::run_dir::tests::t5b_only_a_private_real_folder"]),
    ("B22 arm without the person's step", D + "k5_handover/arm.rs",
     "    let answer = env.person.ask(ARM_REASON);", "    let answer = Person::Confirmed;",
     ["cargo", "test", "--locked", "-p", "k2-daemon", "--lib", "k5_handover::arm::tests::t32_a_cancel_or_no_answer_serves_nothing"]),
    ("B23 the first check after the hand-off receive", D + "daemon_main.rs",
     "    #[cfg(k2_bridge_serve)]\n    crate::k5_handover::boot::first(&raw_args);\n    if raw_args",
     "    if raw_args",
     ["cargo", "test", "--locked", "-p", "k2-daemon", "--lib", "k5_handover::boot::tests::t44_the_check_runs_before_the_handoff_and_the_lock"]),
    ('B24 uid not checked', C + "peer.rs",
     '    if facts.uid != own_uid {', '    if facts.uid != own_uid && false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B25 requirement not checked', C + "peer.rs",
     '    if !facts.satisfies_requirement {', '    if !facts.satisfies_requirement && false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B26 identifier not compared', C + "peer.rs",
     '    if facts.identifier.as_deref() != Some(who.identifier()) {', '    if facts.identifier.as_deref() != Some(who.identifier()) && false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B27 CS_VALID not checked', C + "peer.rs",
     '    if s & cs::VALID == 0 {', '    if false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B28 CS_RUNTIME not checked', C + "peer.rs",
     '    if s & cs::RUNTIME == 0 {', '    if false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B29 CS_DEBUGGED not checked', C + "peer.rs",
     '    if s & cs::DEBUGGED != 0 {', '    if false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B30 the get-task-allow flag not checked', C + "peer.rs",
     '    if s & cs::GET_TASK_ALLOW != 0 {', '    if false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ("B31 K2's app may carry get-task-allow", C + "peer.rs",
     '                return refuse("peer-check:entitlement", "the app carries get-task-allow");', '                let _ = ();',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::get_task_allow_is_refused_for_every_identity"]),
    ('B32 a daemon may carry get-task-allow', C + "peer.rs",
     '                return refuse("peer-check:entitlement", "the daemon carries get-task-allow");', '                let _ = ();',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::get_task_allow_is_refused_for_every_identity"]),
    ('B33 get-task-allow entitlement dropped from the list', C + "peer.rs",
     '    "com.apple.security.get-task-allow",\n', '    "x.get-task-allow",\n',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B34 allow-dyld-environment-variables dropped', C + "peer.rs",
     '    "com.apple.security.cs.allow-dyld-environment-variables",\n', '    "x.allow-dyld-environment-variables",\n',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B35 disable-library-validation dropped', C + "peer.rs",
     '    "com.apple.security.cs.disable-library-validation",\n', '    "x.disable-library-validation",\n',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B36 allow-unsigned-executable-memory dropped', C + "peer.rs",
     '    "com.apple.security.cs.allow-unsigned-executable-memory",\n', '    "x.allow-unsigned-executable-memory",\n',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ("B37 the helper's brand mark not checked", C + "peer.rs",
     '            if !mark_ok(K5_MARK) {', '            if false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ("B38 the app's brand mark not checked", C + "peer.rs",
     '            if !mark_ok(K2_MARK) {', '            if false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t30b_t50_each_verb_has_one_identity"]),
    ("B39 a daemon's brand mark not checked", C + "peer.rs",
     '            if !mark_ok(want) {', '            if false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::get_task_allow_is_refused_for_every_identity"]),
    ('B40 translocation not checked', C + "peer.rs",
     '            if facts.translocated {', '            if false {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B41 the inside-K5.app path not checked', C + "peer.rs",
     '                Some(exe) if inside_receiver_bundle(exe, k5_app) => {}', '                Some(_) => {}',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::peer::tests::t2_receiver_refusals"]),
    ('B42 the serve recorded before the re-check', C + "serve.rs",
     '    // Right before writing: the same code, checked again.\n', '    (deps.record)(Event::Ack { result: "early".into(), reason: None });\n    // Right before writing: the same code, checked again.\n',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::serve::tests::a_helper_below_the_floor_or_that_changed_gets_nothing"]),
    ("B43 the marker's owner not checked", C + "moved.rs",
     '        Ok(false) => Home::Unconfirmed { why: format!("the marker\'s owner {} isn\'t K5\'s daemon", marker.owner_binary) },', '        Ok(false) => Home::Moved { marker },',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::moved::tests::an_unconfirmed_owner_is_never_moved"]),
    ('B44 a marker in a real ~/.k2 not ignored', C + "moved.rs",
     '    if !k2_meta.file_type().is_symlink() {', '    if !k2_meta.file_type().is_symlink() && std::fs::symlink_metadata(k2.join(MARKER_FILE)).is_err() {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::moved::tests::a_marker_in_a_real_k2_folder_is_ignored"]),
    ("B45 K5's folder may be shared", C + "moved.rs",
     '    if let Err(why) = private_folder(&k5, uid) {', '    if let Err(why) = private_folder(&k5, uid).and(Err::<(), String>(String::new())).or(Ok::<(), String>(())) {',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::moved::tests::a_shared_k5_folder_is_unconfirmed"]),
    ('B46 no ~/.k2 beside ~/.k5 adopted (M3)', C + "moved.rs",
     '            if k5_is_folder {\n                return Home::Unconfirmed', '            if false {\n                return Home::Unconfirmed',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::moved::tests::no_k2_beside_k5_is_never_adopted"]),
    ('B47 the marker read follows a link', C + "../takeover_marker.rs",
     'libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC', 'libc::O_NONBLOCK | libc::O_CLOEXEC',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "takeover_marker::tests::the_reader_takes_only_a_small_regular_file"]),
    ('B48 a stray marker blocks Restore', C + "restore.rs",
     'super::moved::Home::Moved { .. })', '_)',
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::restore::tests::t47_a_stray_marker_never_blocks_restore"]),
    ('B49 K2 stops for good on a floor row', "crates/k2-core/src/db/mod.rs",
     '    #[cfg(k2_bridge_serve)]\n    let floor: Option<&String> = None;', '    #[cfg(k2_bridge_serve)]\n    let floor = unknown.iter().find(|n| is_floor_migration(n));',
     ["cargo", "test", "--locked", "-p", "k2-core", "--lib", "db::migration_floor_tests::k2_reports_a_floor_migration_and_opens"]),
    ("B50 Linux takes any login password", C + "person.rs",
     "    let status = child.wait().map_err(|e| e.to_string())?;\n    if status.success() {",
     "    let status = child.wait().map_err(|e| e.to_string())?;\n    if status.success() || true {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::person::tests::a_wrong_password_is_refused"]),
    ("B51 the person-check helper takes any words", D + "k5_handover/boot.rs",
     "    let Some(words) = reason(id) else { return Some(2) };",
     "    let Some(words) = reason(id).or(Some(\"anything\")) else { return Some(2) };",
     ["cargo", "test", "--locked", "-p", "k2-daemon", "--lib", "k5_handover::boot::tests::the_person_check_takes_only_fixed_reasons"]),
    ("B52 Restore doesn't hold daemon.lock", C + "restore.rs",
     "        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {",
     "        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN) } != 0 {",
     ["cargo", "test", "--locked", "-p", "k2-client", "--lib", "k5_bridge::restore::tests::restore_holds_the_lock_through_its_last_check"]),
]

caught, missed = [], []
only = set(sys.argv[1:])
for name, path, old, new, cmd in BITES:
    if only and name.split()[0] not in only:
        continue
    src = open(path).read()
    if src.count(old) != 1:
        missed.append(f"{name}: the break's text isn't in {path} exactly once")
        print(f"=== BITE {name}: SETUP FAILED", flush=True)
        continue
    open(path, "w").write(src.replace(old, new, 1))
    try:
        r = subprocess.run(cmd, capture_output=True, text=True)
    finally:
        open(path, "w").write(src)
    out = r.stdout + r.stderr
    tail = "\n".join(l for l in out.splitlines() if "test result" in l or "panicked" in l or l.startswith("error"))[-600:]
    # Caught only when the named test itself failed (not a link error or a
    # missing tool): the Steward's round-3 SHOULD.
    if r.returncode != 0 and "error[E" not in out and ("FAILED" in out or "panicked" in out):
        caught.append(name)
        print(f"=== BITE {name}: CAUGHT (the test failed)\n{tail}", flush=True)
    elif "error[E" in out:
        missed.append(f"{name}: the break didn't compile")
        print(f"=== BITE {name}: DID NOT COMPILE\n{tail}", flush=True)
    else:
        missed.append(name)
        print(f"=== BITE {name}: MISSED (the test passed)\n{tail}", flush=True)
print(f"=== bites caught {len(caught)}, missed {len(missed)}")
for m in missed:
    print("  missed:", m)
sys.exit(1 if missed else 0)
