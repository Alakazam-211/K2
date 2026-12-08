//! Record mode (protocol 26) over the temp root and the fake kernel side:
//! `agents scope … open record [sid=]`, `agents badge record-on`, the
//! root-only `agents-record-off`, the record counters in status, and the
//! hook socket check. A record enrolment never refuses a scope and never
//! unloads the checks for a failure of its own; `k2b_dev` is never left on
//! a record scope without its entry. The fenced (enforcing) path is
//! unchanged (the protocol-23 rows beside this file).

use super::*;
use k2_root_proto::agent_badge::progs::FLAG_RECORD;

const OPEN_SCOPE_DIR: &str = "/sys/fs/cgroup/k2agents.slice/k2agents-open.slice/k2-agent-ws-scope-test:0123456789abcdef.scope";

fn record_argv(extra: &[&str]) -> Vec<String> {
    let mut v = vec!["record"];
    v.extend_from_slice(extra);
    scope_argv("open", &v)
}

/// The exec helper back in the daemon's unit (a placement moves it into
/// its scope; the next placement takes it from the unit again).
fn back_in_unit(t: &T) {
    std::fs::write(t.p(&format!("/proc/{EXEC_PID}/cgroup")), format!("0::{UNIT}/daemon\n")).unwrap();
}

/// An open scope placed in record mode: the answer (always a placed scope).
fn place_record(t: &T, extra: &[&str]) -> serde_json::Value {
    back_in_unit(t);
    let o = call_v(t, &record_argv(extra));
    ok(&o);
    let v = json_of(&o);
    assert_eq!((v["kind"].clone(), v["scope"].clone()), ("open".into(), SCOPE.into()), "a placed open scope: {v}");
    assert!(v.get("devices").is_none(), "an open scope gets no terminal device rule: {v}");
    v
}

fn scope_ino(t: &T) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(t.p(OPEN_SCOPE_DIR)).unwrap().ino()
}

fn root_shell(t: &T) {
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    let mut p = t.procs.0.borrow_mut();
    p.procs.insert(9000, P { exe: "/usr/bin/bash".into(), exe_owner: 0, ppid: 1, ruid: me, sid: 9000 });
    p.procs.get_mut(&SUDO_PID).unwrap().ppid = 9000;
}

#[test]
fn a_record_scope_is_enrolled_with_the_record_flag_and_its_own_pty_tagged() {
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    let v = place_record(&t, &[]);
    assert_eq!(v["badge"], "added", "{v}");
    assert!(v.get("hook").is_none(), "no session id, no hook check: {v}");
    let ino = scope_ino(&t);
    {
        let b = badge(&t);
        assert_eq!(b.scope_agent.get(&ino), Some(&16), "{:?}", b.scope_agent);
        assert_eq!(b.scope_flags.get(&ino), Some(&(FLAG_RECORD as u32)), "the record flag");
        assert_eq!(b.tags.get(&7), Some(&16), "the session's own pty, for its agent");
        assert!(b.dev_on.contains(&ino), "k2b_dev on the scope (it counts device opens)");
    }
    let c = calls(&t);
    assert!(!c.iter().any(|x| x == "session rows" || x.starts_with("own terminal")), "record mode runs no enforcing session rows: {c:?}");
    assert!(attached(&t).is_empty(), "no terminal device rule on an open scope");
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!((st["recordEnrolled"].clone(), st["enrolled"].clone()), (1.into(), 0.into()), "{st}");
    let s = read_state(&t.ctx);
    assert_eq!(s.record_scopes.get(&format!("{WS}:{SID}")), Some(&ino));
    assert!(s.scopes.is_empty(), "the enforcing record is untouched");
}

/// A job or a service has no terminal: enrolled without a tag. A fd 0
/// that is not the host's pty is never opened.
#[test]
fn a_record_scope_without_a_terminal_is_enrolled_without_a_tag() {
    let t = loaded_box();
    assert_eq!(place_record(&t, &[])["badge"], "added");
    let c = calls(&t);
    assert!(c.iter().any(|x| x == "enrol 16 flags 1 pty None"), "{c:?}");
    assert!(!c.iter().any(|x| x.starts_with("open fd0")), "{c:?}");
    assert!(badge(&t).tags.is_empty());
    // A serial port on fd 0: stat only, never opened, no tag.
    let t = loaded_box();
    tty(&t, 4, 64, 5);
    assert_eq!(place_record(&t, &[])["badge"], "added");
    assert!(!calls(&t).iter().any(|x| x.starts_with("open fd0")));
    assert!(badge(&t).tags.is_empty());
}

/// The record flag never refuses the scope: off, not available, not
/// loaded, the owner's record off and a failed enrolment all place it,
/// with the reason in `badge`. A failure of its own never unloads.
#[test]
fn the_record_flag_never_refuses_a_scope_and_its_failures_never_unload() {
    // The checks off.
    let t = scope_box(true);
    assert_eq!(place_record(&t, &[])["badge"], "off: the kernel checks are off");
    // On, not loaded.
    let t = scope_box(true);
    marker_on(&t);
    ok(&call_v(&t, &badge_argv(&["enable"])));
    assert!(place_record(&t, &[])["badge"].as_str().unwrap().starts_with("off: "));
    // The marker gone.
    let t = loaded_box();
    std::fs::remove_file(t.p(MARKER)).unwrap();
    assert_eq!(place_record(&t, &[])["badge"], "off: not available on this server");
    // The enrolment fails (the attach): this scope only; the checks stay
    // loaded, k2b_dev off the scope before its entry goes.
    let t = loaded_box();
    badge(&t).enrol_fail = Some("attaching k2b_dev: EPERM".into());
    assert_eq!(place_record(&t, &[])["badge"], format!("off: {}", Reason::AttachFailed.text()));
    let c = calls(&t);
    assert!(!c.iter().any(|x| x.starts_with("unload")), "a record failure never unloads: {c:?}");
    let at = |w: &str| c.iter().position(|x| x.starts_with(w)).unwrap_or_else(|| panic!("{w}: {c:?}"));
    assert!(at("detach dev") < at("unenrol"), "the program before the entry: {c:?}");
    {
        let b = badge(&t);
        assert!(b.pinned && b.scope_agent.is_empty() && b.entry_dropped_under_dev.is_empty());
    }
    let s = read_state(&t.ctx);
    assert!(s.loaded.is_some() && s.reason.is_none() && s.record_scopes.is_empty());
    assert!(t.audit.0.borrow().iter().any(|l| l.contains("record_enrol_failed")));
    // A full map: the same, with its own words.
    let t = loaded_box();
    badge(&t).enrol_fail = Some("scope_agent full: E2BIG".into());
    assert_eq!(place_record(&t, &[])["badge"], format!("off: {}", Reason::MapFull.text()));
    assert!(read_state(&t.ctx).loaded.is_some());
    // The detach itself fails: the entry stays (an entry-less k2b_dev
    // would refuse), and still no unload.
    let t = loaded_box();
    badge(&t).enrol_fail = Some("attaching k2b_dev: EPERM".into());
    badge(&t).detach_fail = Some("EBUSY".into());
    assert!(place_record(&t, &[])["badge"].as_str().unwrap().starts_with("off: "));
    assert!(!calls(&t).iter().any(|x| x.starts_with("unenrol") || x.starts_with("unload")));
    assert!(badge(&t).entry_dropped_under_dev.is_empty());
}

/// The state can't be written after a record enrolment: the program comes
/// off the scope, then its entry; the checks stay loaded for everyone else.
#[test]
fn a_state_write_failing_after_a_record_enrolment_takes_it_off_cleanly() {
    let t = loaded_box();
    badge(&t).state_breaks_at_fd0 = true;
    let v = place_record(&t, &[]);
    assert_eq!(v["badge"], "off: the helper's state can't be written", "{v}");
    let c = calls(&t);
    assert!(!c.iter().any(|x| x.starts_with("unload")), "{c:?}");
    let b = badge(&t);
    assert!(b.pinned, "still loaded");
    assert!(b.scope_agent.is_empty() && b.dev_on.is_empty(), "nothing left on the scope");
    assert!(b.entry_dropped_under_dev.is_empty(), "the program came off first");
}

/// Root refuses `record` on a fenced scope (a fenced session is never in
/// record mode) before anything is started.
#[test]
fn a_fenced_scope_is_never_placed_in_record_mode() {
    let t = loaded_box();
    for extra in [&["record"][..], &["devices", "record"], &["devices", "badge", "record"]] {
        let o = call_v(&t, &scope_argv("fenced", extra));
        assert_eq!(o.code, exit::ARGV, "{extra:?}: {}", o.stderr);
    }
    assert!(busctl_calls(&t).iter().all(|c| !c.iter().any(|x| x == "StartTransientUnit")), "nothing started");
    assert!(badge(&t).scope_agent.is_empty());
}

/// The fenced path is unchanged beside record scopes: an enforcing
/// enrolment still runs its session rows and own-terminal check, and its
/// entry has no record flag.
#[test]
fn an_enforcing_enrolment_is_unchanged_beside_a_record_one() {
    let t = loaded_box();
    assert_eq!(place_record(&t, &[])["badge"], "added");
    tty(&t, 136, 9, HOST_PTS);
    back_in_unit(&t);
    let o = call_v(&t, &scope_argv("fenced", &["devices", "badge"]));
    ok(&o);
    assert_eq!(json_of(&o)["badge"], "added");
    let c = calls(&t);
    assert!(c.iter().any(|x| x == "session rows") && c.iter().any(|x| x == "own terminal 9") && c.iter().any(|x| x == "enrol 16 9"), "{c:?}");
    let b = badge(&t);
    let flags: Vec<u32> = b.scope_flags.values().copied().collect();
    assert_eq!(flags.iter().filter(|f| **f == 0).count(), 1, "the enforcing entry: no flag ({flags:?})");
    assert_eq!(flags.iter().filter(|f| **f == FLAG_RECORD as u32).count(), 1, "the record entry ({flags:?})");
}

#[test]
fn status_reports_the_record_counters_as_numbers() {
    let t = loaded_box();
    badge(&t).recorded = [3, 1, 4, 1];
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!(st["recorded"], serde_json::json!({ "unix_conn": 3, "unix_send": 1, "pty_open": 4, "dev": 1 }), "{st}");
    assert_eq!(st["ownerRecordOff"], false, "{st}");
    // Not loaded: zeros, still written.
    let t = scope_box(true);
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!(st["recorded"]["unix_conn"], 0, "{st}");
}

/// A record scope keeps its entry while its scope lives (the check lists
/// the open slice too) and loses it once the scope is gone.
#[test]
fn a_check_keeps_live_record_scopes_and_drops_gone_ones() {
    let t = loaded_box();
    assert_eq!(place_record(&t, &[])["badge"], "added");
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!((v["dropped"].clone(), v["scopesListed"].clone()), (0.into(), true.into()), "{v}");
    assert_eq!(badge(&t).scope_agent.len(), 1, "a live open scope keeps its entry");
    std::fs::remove_dir_all(t.p(OPEN_SCOPE_DIR)).unwrap();
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["dropped"], 1, "{v}");
    assert!(badge(&t).scope_agent.is_empty() && read_state(&t.ctx).record_scopes.is_empty());
    // A stop that finds it gone drops it too.
    let t = loaded_box();
    assert_eq!(place_record(&t, &[])["badge"], "added");
    systemd_stops(&t);
    ok(&call_v(&t, &sv(&["agents", "stop", WS, SID])));
    let _ = std::fs::remove_dir_all(t.p(OPEN_SCOPE_DIR));
    ok(&call_v(&t, &sv(&["agents", "stop", WS, SID])));
    assert!(read_state(&t.ctx).record_scopes.is_empty());
}

// ── the session id: the hook socket's own connect, counted ──────────────

/// The allow box, with the exec helper the daemon user's (this runner).
fn hook_box() -> T {
    let t = allow_box();
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    t.procs.0.borrow_mut().procs.get_mut(&EXEC_PID).unwrap().ruid = me;
    t
}

#[test]
fn a_session_id_checks_its_hook_socket_is_listed_and_counts_it() {
    let t = hook_box();
    let hook = "/home/k2/.k2/run/cells/s1.sock";
    let _l1 = bind(&t, hook);
    ok(&call_v(&t, &badge_argv(&["allow", WS, "s1"])));
    let v = place_record(&t, &["sid=s1"]);
    assert_eq!((v["badge"].clone(), v["hook"].clone()), ("added".into(), "listed".into()), "{v}");
    // A session whose hook socket was never listed: missing, still placed and enrolled.
    let _l2 = bind(&t, "/home/k2/.k2/run/cells/s2.sock");
    let v = place_record(&t, &["sid=s2"]);
    assert_eq!((v["badge"].clone(), v["hook"].clone()), ("added".into(), "missing".into()), "{v}");
    // Listed, then rebound at a new inode the listing doesn't have: missing.
    let keep = t.p("/home/k2/keep");
    std::fs::rename(t.p(hook), &keep).unwrap();
    let _l3 = bind(&t, hook);
    let v = place_record(&t, &["sid=s1"]);
    assert_eq!(v["hook"], "missing", "{v}");
    // No socket at all: missing.
    let v = place_record(&t, &["sid=nosuch"]);
    assert_eq!(v["hook"], "missing", "{v}");
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!((st["hookChecksPassed"].clone(), st["hookChecksMissing"].clone()), (1.into(), 3.into()), "{st}");
    assert_eq!(st["loaded"], true, "a missing hook never unloads: {st}");
    // The enforcing mode counts it the same way.
    tty(&t, 136, 7, HOST_PTS);
    let _l4 = bind(&t, "/home/k2/.k2/run/cells/s4.sock");
    ok(&call_v(&t, &badge_argv(&["allow", WS, "s4"])));
    back_in_unit(&t);
    let o = call_v(&t, &scope_argv("fenced", &["devices", "badge", "sid=s4"]));
    ok(&o);
    let v = json_of(&o);
    assert_eq!((v["badge"].clone(), v["hook"].clone()), ("added".into(), "listed".into()), "{v}");
    assert_eq!(json_of(&call_v(&t, &badge_argv(&["status"])))["hookChecksPassed"], 2);
}

// ── the owner's record off: root shell only; record-on clears it ────────

#[test]
fn agents_record_off_runs_only_from_a_root_shell() {
    let t = loaded_box();
    assert_eq!(place_record(&t, &[])["badge"], "added");
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    t.procs.0.borrow_mut().procs.get_mut(&DAEMON_PID).unwrap().ruid = me.wrapping_add(1);
    let o = t.call(&["agents-record-off"]);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("root shell"), "{}", o.stderr);
    assert!(!read_state(&t.ctx).owner_record_off, "nothing recorded");
    assert_eq!(badge(&t).scope_agent.len(), 1, "nothing taken off");
    // Not a catalog verb either: the daemon's sudo rule has no form of it.
    let o = t.call(&["agents", "record-off"]);
    assert_eq!(o.code, exit::ARGV, "{}", o.stderr);
}

/// From a root shell: the owner's record off is recorded, every record
/// scope's program comes off before its entry, enforcing scopes and the
/// checks stay, record enrolments answer off until `record-on`.
#[test]
fn agents_record_off_takes_record_scopes_out_and_record_on_clears_it() {
    let t = loaded_box();
    assert_eq!(place_record(&t, &[])["badge"], "added");
    // An enforcing scope beside it (another workspace).
    let fenced_ws = "ws-fenced";
    exec_proc(&t, 7100, K2_UID, &format!("{UNIT}/daemon"));
    let fenced_argv: Vec<String> = sv(&["agents", "scope", fenced_ws, "fedcba9876543210", "7100", &START.to_string(), "fenced", "devices", "badge"]);
    badge(&t).fd0.insert(7100, Fd0 { is_char: true, rdev: rdev(136, 9), dev: HOST_PTS, ino: 1009 });
    badge(&t).host_pts = Some(HOST_PTS);
    t.devices.0.borrow_mut().rdev.insert(t.p("/proc/7100/fd/0"), rdev(136, 9));
    let o = call_v(&t, &fenced_argv);
    ok(&o);
    assert_eq!(json_of(&o)["badge"], "added");
    assert_eq!(badge(&t).scope_agent.len(), 2);
    root_shell(&t);
    let o = t.call(&["agents-record-off"]);
    assert_eq!(o.code, 0, "{} {}", String::from_utf8_lossy(&o.stdout), o.stderr);
    let v = json_of(&o);
    assert_eq!((v["ok"].clone(), v["ownerRecordOff"].clone(), v["recordEnrolled"].clone(), v["dropped"].clone()), (true.into(), true.into(), 0.into(), 1.into()), "{v}");
    {
        let b = badge(&t);
        assert!(b.entry_dropped_under_dev.is_empty(), "every program came off before its entry");
        assert_eq!(b.scope_agent.values().copied().collect::<Vec<_>>(), vec![17], "the enforcing scope stays enrolled");
        assert!(b.pinned, "the checks stay loaded");
    }
    let s = read_state(&t.ctx);
    assert!(s.owner_record_off && s.on && s.loaded.is_some() && s.record_scopes.is_empty() && s.scopes.len() == 1);
    assert!(t.audit.0.borrow().iter().any(|l| l.contains("agents_record_off")));
    // No load or enrol path in it.
    let text = include_str!("agents_badge.rs");
    for f in ["pub fn root_record_off", "pub fn record_off_now"] {
        let body = &text[text.find(f).unwrap()..];
        let body = &body[body.find('\n').unwrap()..body.find("\n}\n").unwrap()];
        for w in ["load(", "preflight", "enable(", ".enrol(", "s.on = true", "owner_record_off = false"] {
            assert!(!body.contains(w), "{f} has {w}");
        }
    }
}

#[test]
fn record_enrolments_answer_off_while_the_owners_record_off_holds() {
    let t = loaded_box();
    root_shell(&t);
    assert_eq!(t.call(&["agents-record-off"]).code, 0);
    // The daemon calls again (the caller is the daemon's sudo once more).
    t.procs.0.borrow_mut().procs.get_mut(&SUDO_PID).unwrap().ppid = DAEMON_PID;
    assert_eq!(place_record(&t, &[])["badge"], "off: the owner turned record mode off");
    assert!(badge(&t).scope_agent.is_empty());
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!(st["ownerRecordOff"], true, "{st}");
    // It survives the checks' own off and on (only record-on clears it).
    ok(&call_v(&t, &badge_argv(&["disable"])));
    ok(&call_v(&t, &badge_argv(&["enable"])));
    assert!(read_state(&t.ctx).owner_record_off);
    // The owner's on.
    let v = json_of(&call_v(&t, &badge_argv(&["record-on"])));
    assert_eq!((v["recordOn"].clone(), v["was"].clone(), v["ownerRecordOff"].clone()), (true.into(), "off".into(), false.into()), "{v}");
    ok(&call_v(&t, &badge_argv(&["load"])));
    assert_eq!(place_record(&t, &[])["badge"], "added");
}

#[test]
fn version_announces_record_mode_at_protocol_26() {
    let t = box_root();
    let v = json_of(&t.call(&["helper", "version"]));
    assert_eq!(v["protocol"], 26, "{v}");
    assert_eq!(v["namespaces"][k2_root_proto::agent_badge::RECORD_NAMESPACE], true, "{v}");
    assert_eq!(v["namespaces"][k2_root_proto::version::AGENTSCOPE_RECORD_NAMESPACE], true, "{v}");
    assert_eq!(v["namespaces"][k2_root_proto::agent_badge::NAMESPACE], true, "additive");
    assert!(crate::BUILD_MARKER.contains(" proto=26 "), "{}", crate::BUILD_MARKER);
}
