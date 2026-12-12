//! `agents badge` and the `badge` flag on `agents scope` (protocol 23, the
//! kernel checks) over the temp root and
//! the fake kernel side (`FakeBadge`): what is refused when off or not
//! available, that `disable` never is, that failures unload and record a
//! reason, the health checks, `allow`'s replacement, and that the flag
//! never refuses a scope. The kernel's own rows are the root tests.

use super::*;
use crate::agents_badge::{read_state, write_state, Fd0, Loaded, Off, State};
use k2_root_proto::agent_badge::{kernel_dev, sock_key, Reason, MARKER, STATE_FILE};
use std::collections::BTreeMap;

fn badge(t: &T) -> std::cell::RefMut<'_, BadgeLog> {
    t.badge.0.borrow_mut()
}

fn calls(t: &T) -> Vec<String> {
    t.badge.0.borrow().calls.clone()
}

fn marker_on(t: &T) {
    std::fs::write(t.p(MARKER), b"").unwrap();
    std::fs::set_permissions(t.p(MARKER), std::fs::Permissions::from_mode(0o644)).unwrap();
}

fn rec() -> Loaded {
    let mut links = BTreeMap::new();
    let mut misses = BTreeMap::new();
    for (n, name) in ["k2b_pty_new", "k2b_pty_kill", "k2b_unix_conn", "k2b_unix_send"].iter().enumerate() {
        links.insert(name.to_string(), (n as u32 + 1, n as u32 + 11));
        misses.insert(name.to_string(), 0);
    }
    Loaded { links, dev_tag: "a1b2c3d4e5f60708".into(), misses, num_tags: 5120, ..Loaded::default() }
}

fn badge_argv(rest: &[&str]) -> Vec<String> {
    let mut v = sv(&["agents", "badge"]);
    v.extend(sv(rest));
    v
}

/// The scope box with the marker, the checks enabled and loaded.
fn loaded_box() -> T {
    let t = scope_box(true);
    marker_on(&t);
    badge(&t).rec = rec();
    ok(&call_v(&t, &badge_argv(&["enable"])));
    let o = call_v(&t, &badge_argv(&["load"]));
    ok(&o);
    assert_eq!(json_of(&o)["loaded"], true, "{}", String::from_utf8_lossy(&o.stdout));
    t
}

fn refused_with(o: &crate::Outcome, words: &str) {
    assert_eq!(o.code, exit::STATE, "stdout {} stderr {}", String::from_utf8_lossy(&o.stdout), o.stderr);
    assert!(o.stderr.contains(words), "{}", o.stderr);
}

// ── off means nothing ───────────────────────────────────────────────────

/// T-S3: with the checks off nothing loads, every verb but enable,
/// disable and status answers badge_off, and the fake kernel saw no load.
#[test]
fn off_means_nothing_loads_and_the_verbs_answer_badge_off() {
    let t = scope_box(true);
    marker_on(&t);
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!((st["on"].clone(), st["loaded"].clone(), st["available"].clone()), (false.into(), false.into(), true.into()), "{st}");
    for v in [vec!["load"], vec!["check"], vec!["allow", WS, "s1"]] {
        refused_with(&call_v(&t, &badge_argv(&v)), "badge_off");
    }
    ok(&call_v(&t, &badge_argv(&["disable"])));
    let c = calls(&t);
    assert!(!c.iter().any(|x| x == "load" || x == "preflight"), "{c:?}");
    assert!(!badge(&t).pinned);
}

/// T-S13: no marker means not available: enable, load and allow refused
/// with the words; disable still works; a group-writable
/// `/etc/k2-root-helper` counts as no marker.
#[test]
fn without_the_marker_it_is_not_available_and_disable_still_works() {
    let t = scope_box(true);
    refused_with(&call_v(&t, &badge_argv(&["enable"])), "not available on this server");
    // A state written on by hand (an old box): still refused.
    write_state(&t.ctx, &State { on: true, ..State::default() }).unwrap();
    refused_with(&call_v(&t, &badge_argv(&["load"])), "not available on this server");
    refused_with(&call_v(&t, &badge_argv(&["allow", WS, "s1"])), "not available on this server");
    let o = call_v(&t, &badge_argv(&["disable"]));
    ok(&o);
    assert_eq!(json_of(&o)["on"], false);
    assert!(!calls(&t).iter().any(|x| x == "load"));
    // The marker in a folder anyone in its group can write: not available.
    marker_on(&t);
    std::fs::set_permissions(t.p("/etc/k2-root-helper"), std::fs::Permissions::from_mode(0o775)).unwrap();
    refused_with(&call_v(&t, &badge_argv(&["enable"])), "not root's alone");
    std::fs::set_permissions(t.p("/etc/k2-root-helper"), std::fs::Permissions::from_mode(0o755)).unwrap();
    ok(&call_v(&t, &badge_argv(&["enable"])));
    // Status always answers.
    std::fs::remove_file(t.p(MARKER)).unwrap();
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!(st["available"], false, "{st}");
}

/// T-S13: the marker removed while loaded: the next check unloads and
/// says why.
#[test]
fn a_marker_removed_while_loaded_unloads_at_the_next_check() {
    let t = loaded_box();
    std::fs::remove_file(t.p(MARKER)).unwrap();
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["loaded"], false, "{v}");
    assert_eq!(v["reason"], Reason::MarkerRemoved.key(), "{v}");
    assert!(calls(&t).iter().any(|c| c.starts_with("unload")));
    ok(&call_v(&t, &badge_argv(&["disable"])));
}

/// T-S13: no helper code writes the marker. Only provisioning does.
#[test]
fn no_helper_code_writes_the_marker() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let path = MARKER.rsplit('/').next().unwrap();
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains(path), "{name} names the marker's path");
        // The identifier alone (not BUILD_MARKER, HOSTED_CLAIM_MARKER, ...).
        let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let uses = text
            .match_indices("MARKER")
            .filter(|(i, _)| !word(text[..*i].chars().last()) && !word(text[i + 6..].chars().next()))
            .count();
        if name == "agents_badge.rs" {
            // The import, and the one read in `marker`.
            assert_eq!(uses, 2, "agents_badge.rs only reads the marker");
            let body = &text[text.find("pub fn marker").unwrap()..];
            let body = &body[..body.find("\n}\n").unwrap()];
            for w in ["write", "create", "mkdir", "rename", "link"] {
                assert!(!body.contains(w), "marker() {w}s");
            }
        } else {
            // Other files may have markers of their own (podman's); none
            // names the kernel checks' one.
            let _ = uses;
            assert!(!text.contains("agent_badge::MARKER"), "{name} uses the kernel checks' marker");
            for l in text.lines().filter(|l| l.contains("agent_badge::")) {
                assert!(!l.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| w == "MARKER"), "{name}: {l}");
            }
        }
    }
}

// ── load, check, failures ───────────────────────────────────────────────

#[test]
fn a_good_load_records_and_status_counts_from_the_baseline() {
    let t = scope_box(true);
    marker_on(&t);
    badge(&t).rec = rec();
    // Counts the load-time test left behind (T-S17): the baseline.
    badge(&t).counters = (0, 7, 3);
    ok(&call_v(&t, &badge_argv(&["enable"])));
    let v = json_of(&call_v(&t, &badge_argv(&["load"])));
    assert_eq!((v["loaded"].clone(), v["disagreements"].clone(), v["inbound"].clone()), (true.into(), 0.into(), 0.into()), "{v}");
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["loaded"], true, "the first check after a green test keeps it loaded: {v}");
    assert_eq!(read_state(&t.ctx).loaded.unwrap().dev_tag, "a1b2c3d4e5f60708");
    // A second load while loaded changes nothing.
    let v = json_of(&call_v(&t, &badge_argv(&["load"])));
    assert_eq!(v["already"], true);
    assert_eq!(calls(&t).iter().filter(|c| *c == "load").count(), 1);
}

/// T-S1 / T-S4: any load failure leaves nothing loaded, records the reason,
/// and keeps the owner's on.
#[test]
fn a_failed_load_unloads_and_records_why() {
    for (stage, r) in [("preflight", Reason::NoBtf), ("preflight", Reason::Lockdown), ("preflight", Reason::AttachPointOnlyClone), ("load", Reason::LoadTimeTestFailed), ("load", Reason::PatchTable), ("load", Reason::HashMismatch)] {
        let t = scope_box(true);
        marker_on(&t);
        ok(&call_v(&t, &badge_argv(&["enable"])));
        let off = Off::new(r, "test");
        if stage == "preflight" {
            badge(&t).preflight_fail = Some(off);
        } else {
            badge(&t).load_fail = Some(off);
        }
        let v = json_of(&call_v(&t, &badge_argv(&["load"])));
        assert_eq!((v["on"].clone(), v["loaded"].clone(), v["reason"].clone()), (true.into(), false.into(), r.key().into()), "{v}");
        assert!(calls(&t).iter().any(|c| c.starts_with("unload")), "{r:?}: the cleanup runs");
        assert!(!badge(&t).pinned);
    }
    // Scopes off: the same, before the kernel is touched.
    let t = box_root();
    marker_on(&t);
    ok(&call_v(&t, &badge_argv(&["enable"])));
    let v = json_of(&call_v(&t, &badge_argv(&["load"])));
    assert_eq!(v["reason"], Reason::ScopesOff.key());
    assert!(!calls(&t).iter().any(|c| c == "preflight"));
}

#[test]
fn health_faults_unload_and_disagreements_only_count() {
    // A tagger link missing.
    let t = loaded_box();
    let mut l = rec().links;
    l.remove("k2b_pty_kill");
    badge(&t).health_links = Some(l);
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!((v["loaded"].clone(), v["reason"].clone()), (false.into(), Reason::TaggerFault.key().into()), "{v}");

    // T-S19: a recursion miss on the socket hook.
    let t = loaded_box();
    let mut m = rec().misses;
    m.insert("k2b_unix_conn".into(), 1);
    badge(&t).health_misses = Some(m);
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!(st["recursionMisses"], 1, "status shows the misses since the load: {st}");
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!((v["loaded"].clone(), v["reason"].clone()), (false.into(), Reason::RecursionMiss.key().into()), "{v}");

    // A number past the end of the tags.
    let t = loaded_box();
    badge(&t).counters.0 += 1;
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["reason"], Reason::TaggerFault.key(), "{v}");

    // A read that fails.
    let t = loaded_box();
    badge(&t).health_fail = Some(Off::new(Reason::TaggerFault, "read"));
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["loaded"], false, "{v}");

    // T-K13: disagreements and inbound connects are counted; never a fault.
    let t = loaded_box();
    badge(&t).counters.1 += 4;
    badge(&t).counters.2 += 9;
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!((v["loaded"].clone(), v["disagreements"].clone(), v["inbound"].clone()), (true.into(), 4.into(), 9.into()), "{v}");
    assert!(!calls(&t).iter().any(|c| c.starts_with("unload")));
}

/// S7: the state off with something pinned is cleaned up by the next verb.
#[test]
fn a_verb_cleans_up_pins_left_with_the_state_off() {
    let t = scope_box(true);
    marker_on(&t);
    badge(&t).pinned = true;
    refused_with(&call_v(&t, &badge_argv(&["check"])), "badge_off");
    assert!(calls(&t).iter().any(|c| c.starts_with("unload")));
    assert!(!badge(&t).pinned);
}

/// Disable unloads first, then writes off; never refused.
#[test]
fn disable_unloads_then_writes_off() {
    let t = loaded_box();
    let v = json_of(&call_v(&t, &badge_argv(&["disable"])));
    assert_eq!((v["on"].clone(), v["loaded"].clone()), (false.into(), false.into()), "{v}");
    assert!(calls(&t).iter().any(|c| c == "unload a1b2c3d4e5f60708"), "{:?}", calls(&t));
    let s = read_state(&t.ctx);
    assert!(!s.on && s.loaded.is_none() && s.dev_tags == vec!["a1b2c3d4e5f60708".to_string()], "the tag stays known for later walks");
    // The state file is root's 0600.
    let mode = std::fs::metadata(t.p(STATE_FILE)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

// ── allow ───────────────────────────────────────────────────────────────

/// The daemon's user is the test runner (so the hook socket it binds is
/// "the K2 user's"); its home has the cells folder.
fn allow_box() -> T {
    let t = loaded_box();
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    {
        let mut p = t.procs.0.borrow_mut();
        p.users.insert("k2".into(), me);
        p.procs.get_mut(&DAEMON_PID).unwrap().ruid = me;
        p.procs.get_mut(&SUDO_PID).unwrap().ruid = me;
    }
    mkdirs(&t.root, &["/home/k2/.k2/run/cells"]);
    badge(&t).home = Some("/home/k2".into());
    badge(&t).fs_magic = Some(0xef53);
    t
}

/// A listening socket at `abs` under the temp root, bound in place. Only
/// where its path doesn't fit `sun_path` (the temp root under macOS's
/// per-user temp folder; 104 bytes there, 108 on Linux) is it bound in a
/// short folder of its own under /tmp, on the same volume on macOS, then
/// renamed into place (the same inode, still a socket, still listening; the
/// code under test only reads its type, owner, inode and device), and the
/// folder goes.
fn bind(t: &T, abs: &str) -> std::os::unix::net::UnixListener {
    let target = t.p(abs);
    let _ = std::fs::remove_file(&target);
    match std::os::unix::net::UnixListener::bind(&target) {
        Ok(l) => return l,
        // Rust refuses a path longer than sun_path before any syscall.
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {}
        Err(e) => panic!("bind a test socket at {}: {e}", target.display()),
    }
    let short = tempfile::Builder::new().prefix("k2b").tempdir_in("/tmp").expect("a short folder for a test socket");
    let at = short.path().join("s");
    let l = std::os::unix::net::UnixListener::bind(&at).unwrap_or_else(|e| panic!("bind a test socket at {}: {e}", at.display()));
    std::fs::rename(&at, &target).unwrap_or_else(|e| panic!("move the test socket to {abs}: {e}"));
    l
}

fn key_of(t: &T, abs: &str, agent: u32) -> [u8; 16] {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(t.p(abs)).unwrap();
    sock_key(agent, kernel_dev(m.dev()).unwrap(), m.ino())
}

/// T-K11 (the helper's half, V2-M2): a rebound hook socket replaces the
/// session's old entry; the old (dev, inode) is gone.
#[test]
fn allow_lists_the_hook_socket_and_a_rebind_replaces_the_old_entry() {
    let t = allow_box();
    let hook = "/home/k2/.k2/run/cells/s1.sock";
    let _l1 = bind(&t, hook);
    let first = key_of(&t, hook, 16);
    let v = json_of(&call_v(&t, &badge_argv(&["allow", WS, "s1"])));
    assert_eq!(v["allow"], "listed", "{v}");
    assert_eq!(badge(&t).allow.iter().copied().collect::<Vec<_>>(), vec![first]);
    // Rebound: a new inode (keep the first file's inode busy so it differs).
    let keep = t.p("/home/k2/keep");
    std::fs::rename(t.p(hook), &keep).unwrap();
    let _l2 = bind(&t, hook);
    let second = key_of(&t, hook, 16);
    assert_ne!(first, second);
    let v = json_of(&call_v(&t, &badge_argv(&["allow", WS, "s1"])));
    assert_eq!((v["allow"].clone(), v["replaced"].clone()), ("listed".into(), 1.into()), "{v}");
    assert_eq!(badge(&t).allow.iter().copied().collect::<Vec<_>>(), vec![second], "the old entry is gone");
    // Extra sockets on stdin, one a line.
    let _l3 = bind(&t, "/home/k2/other.sock");
    // (Paths are the box's; this root is the test's.)
    let o = t.call_in(&["agents", "badge", "allow", WS, "s1"], b"/home/k2/other.sock\n");
    ok(&o);
    assert_eq!(badge(&t).allow.len(), 2);
    // A second workspace gets the next agent id.
    let _l4 = bind(&t, "/home/k2/.k2/run/cells/s2.sock");
    ok(&call_v(&t, &badge_argv(&["allow", "ws-other", "s2"])));
    assert!(badge(&t).allow.contains(&key_of(&t, "/home/k2/.k2/run/cells/s2.sock", 17)));
}

/// K5's home is ~/.k5: on a computer that never had K2 (with the ~/.k2 link
/// K5 makes) and after a move from K2. The hook socket there is listed and
/// the checks stay on; naming ~/.k2 only, the first session turned them off
/// for every agent.
#[test]
fn allow_finds_the_hook_socket_in_k5s_home() {
    for link in [None, Some(".k5"), Some("/home/k2/.k5")] {
        let t = allow_box();
        std::fs::rename(t.p("/home/k2/.k2"), t.p("/home/k2/.k5")).unwrap();
        if let Some(to) = link {
            std::os::unix::fs::symlink(to, t.p("/home/k2/.k2")).unwrap();
        }
        let hook = "/home/k2/.k5/run/cells/s1.sock";
        let _l = bind(&t, hook);
        let v = json_of(&call_v(&t, &badge_argv(&["allow", WS, "s1"])));
        assert_eq!((v["allow"].clone(), v["loaded"].clone()), ("listed".into(), true.into()), "{link:?}: {v}");
        assert_eq!(badge(&t).allow.iter().copied().collect::<Vec<_>>(), vec![key_of(&t, hook, 16)], "{link:?}");
        let v = json_of(&call_v(&t, &badge_argv(&["check"])));
        assert_eq!((v["loaded"].clone(), v["sessionsDropped"].clone()), (true.into(), 0.into()), "{link:?}: still on at the next check: {v}");
    }
}

/// A server on ~/.k2 answers the same, byte for byte, whatever appears at
/// ~/.k5 beside it: one `mkdir` must not turn its checks off.
#[test]
fn a_stray_k5_beside_a_k2_server_changes_nothing() {
    let answer = |beside: &dyn Fn(&T)| {
        let t = allow_box();
        beside(&t);
        let _l = bind(&t, "/home/k2/.k2/run/cells/s1.sock");
        let mut out = Vec::new();
        for args in [vec!["allow", WS, "s1"], vec!["allow", WS, "gone"], vec!["status"]] {
            let mut v = json_of(&call_v(&t, &badge_argv(&args)));
            v.as_object_mut().unwrap().remove("at");
            out.push(v.to_string());
        }
        let listed = badge(&t).allow.len();
        (out, listed)
    };
    let before = answer(&|_| {});
    assert!(before.0[0].contains("\"allow\":\"listed\""), "{before:?}");
    let k5 = |t: &T| t.p("/home/k2/.k5");
    let strays: [(&str, &dyn Fn(&T)); 4] = [
        ("a folder K5 ran in", &|t| {
            mkdirs(&t.root, &["/home/k2/.k5/run/cells"]);
            std::fs::write(k5(t).join("k2.db"), b"db").unwrap();
        }),
        ("a file", &|t| std::fs::write(k5(t), b"").unwrap()),
        ("a link to ~/.k2", &|t| std::os::unix::fs::symlink(".k2", k5(t)).unwrap()),
        ("a dangling link", &|t| std::os::unix::fs::symlink("gone", k5(t)).unwrap()),
    ];
    for (what, stray) in strays {
        assert_eq!(answer(stray), before, "{what}");
    }
}

/// A session that ended (its hook socket gone, or another socket at its
/// path) has its listed sockets dropped at the next check; a live one
/// keeps them.
#[test]
fn a_check_drops_the_listed_sockets_of_ended_sessions() {
    let t = allow_box();
    let hook = "/home/k2/.k2/run/cells/s1.sock";
    let _l1 = bind(&t, hook);
    let _l2 = bind(&t, "/home/k2/.k2/run/cells/s2.sock");
    let _l3 = bind(&t, "/home/k2/other.sock");
    ok(&t.call_in(&["agents", "badge", "allow", WS, "s1"], b"/home/k2/other.sock\n"));
    ok(&call_v(&t, &badge_argv(&["allow", WS, "s2"])));
    assert_eq!(badge(&t).allow.len(), 3);
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["sessionsDropped"], 0, "{v}");
    assert_eq!(badge(&t).allow.len(), 3, "live sessions keep their entries");
    // s1 ends: its hook socket is unlinked.
    std::fs::remove_file(t.p(hook)).unwrap();
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["sessionsDropped"], 1, "{v}");
    assert_eq!(badge(&t).allow.iter().copied().collect::<Vec<_>>(), vec![key_of(&t, "/home/k2/.k2/run/cells/s2.sock", 16)], "s1's hook and listed socket are gone; s2's stays");
    let s = read_state(&t.ctx);
    assert_eq!(s.sessions.keys().cloned().collect::<Vec<_>>(), vec![format!("{WS}:s2")]);
    assert_eq!(s.session_hooks.len(), 1);
    // s2's path now names another socket: dropped too.
    let keep = t.p("/home/k2/keep2");
    std::fs::rename(t.p("/home/k2/.k2/run/cells/s2.sock"), &keep).unwrap();
    let _l4 = bind(&t, "/home/k2/.k2/run/cells/s2.sock");
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["sessionsDropped"], 1, "{v}");
    assert!(badge(&t).allow.is_empty());
}

/// A session's end releases what allow listed for it (its hook socket and
/// any extra path); another session's entries stay; a second release is
/// "none".
#[test]
fn release_drops_a_sessions_listed_sockets() {
    let t = allow_box();
    let _l1 = bind(&t, "/home/k2/.k2/run/cells/s1.sock");
    let _l2 = bind(&t, "/home/k2/.k2/run/cells/s2.sock");
    let _l3 = bind(&t, "/home/k2/other.sock");
    ok(&t.call_in(&["agents", "badge", "allow", WS, "s1"], b"/home/k2/other.sock\n"));
    ok(&call_v(&t, &badge_argv(&["allow", WS, "s2"])));
    assert_eq!(badge(&t).allow.len(), 3);
    let v = json_of(&call_v(&t, &badge_argv(&["release", WS, "s1"])));
    assert_eq!((v["release"].clone(), v["removed"].clone()), ("dropped".into(), 2.into()), "{v}");
    assert_eq!(badge(&t).allow.iter().copied().collect::<Vec<_>>(), vec![key_of(&t, "/home/k2/.k2/run/cells/s2.sock", 16)]);
    assert!(!read_state(&t.ctx).sessions.contains_key(&format!("{WS}:s1")));
    assert_eq!(json_of(&call_v(&t, &badge_argv(&["release", WS, "s1"])))["release"], "none");
    // With the checks off: answered, nothing to do.
    let t = scope_box(true);
    assert_eq!(json_of(&call_v(&t, &badge_argv(&["release", WS, "s1"])))["release"], "none");
}

/// A long run of sessions (each listed at its start, released at its end)
/// never fills the map: the checks stay loaded with a map of 8 entries
/// across 300 sessions, and the record stays small.
#[test]
fn a_long_run_of_sessions_never_fills_the_map() {
    let t = allow_box();
    badge(&t).allow_cap = Some(8);
    for i in 0..300 {
        let sid = format!("s{i}");
        let path = format!("/home/k2/.k2/run/cells/{sid}.sock");
        let l = bind(&t, &path);
        let v = json_of(&call_v(&t, &badge_argv(&["allow", WS, &sid])));
        assert_eq!(v["allow"], "listed", "session {i}: {v}");
        let v = json_of(&call_v(&t, &badge_argv(&["release", WS, &sid])));
        assert_eq!(v["release"], "dropped", "session {i}: {v}");
        drop(l);
        let _ = std::fs::remove_file(t.p(&path));
    }
    let v = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!(v["loaded"], true, "{v}");
    assert!(badge(&t).allow.is_empty());
    let s = read_state(&t.ctx);
    assert!(s.sessions.is_empty() && s.session_hooks.is_empty());
    assert!(std::fs::metadata(t.p(STATE_FILE)).unwrap().len() < 16 * 1024, "the record stays small");
}

/// A full map is never silent: the checks unload with map_full, said in
/// status and in the audit line.
#[test]
fn a_full_map_unloads_with_the_reason_said() {
    let t = allow_box();
    badge(&t).allow_cap = Some(1);
    let _l1 = bind(&t, "/home/k2/.k2/run/cells/s1.sock");
    let _l2 = bind(&t, "/home/k2/.k2/run/cells/s2.sock");
    ok(&call_v(&t, &badge_argv(&["allow", WS, "s1"])));
    let v = json_of(&call_v(&t, &badge_argv(&["allow", WS, "s2"])));
    assert_eq!((v["loaded"].clone(), v["reason"].clone()), (false.into(), Reason::MapFull.key().into()), "{v}");
    assert!(t.audit.0.borrow().iter().any(|l| l.contains("kernel_checks_unloaded") && l.contains(Reason::MapFull.key())), "an audit line names it");
}

/// T-K15 (the helper's half): a socket on a filesystem the checks don't
/// list sockets on (btrfs here) turns the checks off with the reason.
#[test]
fn allow_on_an_unlisted_filesystem_unloads_with_the_reason() {
    let t = allow_box();
    let _l = bind(&t, "/home/k2/.k2/run/cells/s1.sock");
    badge(&t).fs_magic = Some(0x9123_683e);
    let v = json_of(&call_v(&t, &badge_argv(&["allow", WS, "s1"])));
    assert_eq!((v["loaded"].clone(), v["reason"].clone()), (false.into(), Reason::AllowFailed.key().into()), "{v}");
    assert!(v["allow"].as_str().unwrap().starts_with("off: "));
    // A missing hook socket: the same, never a refused call.
    let t = allow_box();
    let o = call_v(&t, &badge_argv(&["allow", WS, "nosuch"]));
    ok(&o);
    assert_eq!(json_of(&o)["reason"], Reason::AllowFailed.key());
}

// ── the badge flag on agents scope ─────────────────────────────────────

const HOST_PTS: u64 = 25;

fn tty(t: &T, major: u64, minor: u64, dev: u64) {
    fd0_is(t, rdev(major, minor));
    badge(t).fd0.insert(EXEC_PID as u32, Fd0 { is_char: true, rdev: rdev(major, minor), dev, ino: 1000 + minor });
    badge(t).host_pts = Some(HOST_PTS);
}

fn place_badge(t: &T) -> serde_json::Value {
    let o = call_v(t, &scope_argv("fenced", &["devices", "badge"]));
    ok(&o);
    let v = json_of(&o);
    assert_eq!(v["devices"], "attached", "the device rule is on whatever the checks do: {v}");
    v
}

/// T-S11: the flag never refuses a scope: off, not available, not loaded
/// and failing all start the scope with the device rule only.
#[test]
fn the_badge_flag_never_refuses_a_scope() {
    // Off.
    let t = scope_box(true);
    tty(&t, 136, 7, HOST_PTS);
    assert_eq!(place_badge(&t)["badge"], "off: the kernel checks are off");
    // On, not loaded.
    let t = scope_box(true);
    marker_on(&t);
    tty(&t, 136, 7, HOST_PTS);
    ok(&call_v(&t, &badge_argv(&["enable"])));
    assert!(place_badge(&t)["badge"].as_str().unwrap().starts_with("off: "));
    // Loaded, then the marker gone.
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    std::fs::remove_file(t.p(MARKER)).unwrap();
    assert_eq!(place_badge(&t)["badge"], "off: not available on this server");
    // Loaded, and the enrol fails: the checks unload, the scope runs.
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    badge(&t).enrol_fail = Some("attaching k2b_dev: EPERM".into());
    assert_eq!(place_badge(&t)["badge"], format!("off: {}", Reason::AttachFailed.text()));
    assert!(calls(&t).iter().any(|c| c.starts_with("unload")));
    assert!(systemctl_calls(&t).is_empty(), "nothing stopped");
    // Loaded, and the session-start rows fail (round 4's tier 2): off, the
    // scope runs with the device rule.
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    badge(&t).session_fail = Some(Off::new(Reason::SessionCheckFailed, "caller-keyed row"));
    assert_eq!(place_badge(&t)["badge"], format!("off: {}", Reason::SessionCheckFailed.text()));
    assert!(badge(&t).scope_agent.is_empty() && !badge(&t).pinned);
    assert_eq!(read_state(&t.ctx).reason.as_deref(), Some(Reason::SessionCheckFailed.key()));
    // Loaded, and the session's own terminal doesn't open from inside its
    // scope: off, nothing left enrolled.
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    badge(&t).own_fail = Some(Off::new(Reason::SessionCheckFailed, "the session's own terminal: refused"));
    assert_eq!(place_badge(&t)["badge"], format!("off: {}", Reason::SessionCheckFailed.text()));
    assert!(badge(&t).scope_agent.is_empty() && !badge(&t).pinned);
    // Passing: counted in status as sessionChecksPassed.
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    assert_eq!(place_badge(&t)["badge"], "added");
    assert!(calls(&t).iter().any(|c| c == "own terminal 7"));
    assert_eq!(json_of(&call_v(&t, &badge_argv(&["status"])))["sessionChecksPassed"], 1);
    // Loaded and healthy: enrolled.
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    assert_eq!(place_badge(&t)["badge"], "added");
    assert_eq!(badge(&t).scope_agent.values().copied().collect::<Vec<_>>(), vec![16]);
    assert_eq!(badge(&t).tags.get(&7), Some(&16), "the session's own pty is tagged for its agent");
    assert_eq!(attached(&t).len(), 1, "the device rule too");
    // The scope's stop: kept while stopping; the entry goes once the scope
    // is gone (the check).
    systemd_stops(&t);
    ok(&call_v(&t, &sv(&["agents", "stop", WS, SID])));
    let scope_dir = t.p(&format!("{FENCED_DIR}/{SCOPE}"));
    if scope_dir.exists() {
        std::fs::remove_dir_all(&scope_dir).unwrap();
    }
    ok(&call_v(&t, &badge_argv(&["check"])));
    assert!(badge(&t).scope_agent.is_empty());
    assert!(read_state(&t.ctx).scopes.is_empty());
}

/// The badge never breaks a session (c): `agents empty` with members still
/// in the scope keeps its entry (they still open their own terminal); an
/// empty scope's entry goes. `agents stop` keeps it while the scope is
/// stopping; the check drops it once the scope is gone.
#[test]
fn a_scope_keeps_its_entry_until_it_is_empty_or_gone() {
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    assert_eq!(place_badge(&t)["badge"], "added");
    let d = format!("{FENCED_DIR}/{SCOPE}");
    std::fs::write(t.p(&format!("{d}/cgroup.kill")), "").unwrap();
    std::fs::write(t.p(&format!("{d}/cgroup.events")), "populated 1\n").unwrap();
    let v = json_of(&t.call(&["agents", "empty", WS, SID]));
    assert_eq!(v["empty"], false, "{v}");
    {
        let b = badge(&t);
        assert_eq!((b.scope_agent.len(), b.dev_on.len()), (1, 1), "members still there keep the entry");
    }
    assert_eq!(read_state(&t.ctx).scopes.len(), 1);
    std::fs::write(t.p(&format!("{d}/cgroup.events")), "populated 0\n").unwrap();
    let v = json_of(&t.call(&["agents", "empty", WS, SID]));
    assert_eq!(v["empty"], true, "{v}");
    assert!(badge(&t).scope_agent.is_empty() && read_state(&t.ctx).scopes.is_empty(), "an empty scope's entry goes");
    // Stop: kept while the scope is stopping.
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    assert_eq!(place_badge(&t)["badge"], "added");
    let o = call_v(&t, &sv(&["agents", "stop", WS, SID]));
    ok(&o);
    assert_eq!(json_of(&o)["stopping"], true);
    assert_eq!(badge(&t).scope_agent.len(), 1, "a stopping scope keeps its entry");
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["dropped"], 0, "still there: {v}");
    std::fs::remove_dir_all(t.p(&d)).unwrap();
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["dropped"], 1, "gone: {v}");
    assert!(badge(&t).scope_agent.is_empty());
}

/// After a restart (pins gone, the record still says loaded): status says
/// not loaded, and the next load loads again instead of answering
/// "already".
#[test]
fn a_record_of_a_load_with_nothing_pinned_loads_again() {
    let t = loaded_box();
    // The server restarted: nothing pinned, the maps empty.
    {
        let mut b = badge(&t);
        b.pinned = false;
        b.scope_agent.clear();
        b.dev_on.clear();
    }
    assert!(read_state(&t.ctx).loaded.is_some(), "the record still says loaded");
    assert_eq!(json_of(&call_v(&t, &badge_argv(&["status"])))["loaded"], false);
    let v = json_of(&call_v(&t, &badge_argv(&["load"])));
    assert_eq!(v["loaded"], true, "{v}");
    assert!(v.get("already").is_none(), "loaded again, not 'already': {v}");
    assert_eq!(calls(&t).iter().filter(|c| *c == "load").count(), 2, "{:?}", calls(&t));
    assert!(badge(&t).pinned);
}

/// A record longer than the helper reads never reads as off: on, nothing
/// loaded, map_full; and the helper never writes one that long.
#[test]
fn a_record_past_the_read_limit_is_on_with_a_reason_never_off() {
    let t = loaded_box();
    let big = vec![b' '; (crate::agents_badge::STATE_READ_MAX + 10) as usize];
    std::fs::write(t.p(STATE_FILE), &big).unwrap();
    let s = read_state(&t.ctx);
    assert!(s.on && s.loaded.is_none(), "on, nothing loaded");
    assert_eq!(s.reason.as_deref(), Some(Reason::MapFull.key()));
    // The helper's own writes stay under the limit.
    let mut s = read_state(&t.ctx);
    for i in 0..20_000 {
        s.sessions.insert(format!("ws-1:s{i}"), vec!["00".repeat(16); 4]);
    }
    assert!(write_state(&t.ctx, &s).is_err(), "too long to write");
}

/// The badge never breaks a session (a): the state can't be written after
/// the enrolment (a full /var). The checks unload, so no scope keeps
/// `k2b_dev` without its entry; the scope runs with the device rule.
#[test]
fn a_state_write_failing_after_enrolment_unloads() {
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    badge(&t).state_breaks_at_own = true;
    let v = place_badge(&t);
    assert!(v["badge"].as_str().unwrap().starts_with("off: "), "{v}");
    assert!(calls(&t).iter().any(|c| c.starts_with("unload")), "{:?}", calls(&t));
    let b = badge(&t);
    assert!(!b.pinned && b.scope_agent.is_empty(), "nothing loaded");
    assert!(b.dev_on.is_empty(), "k2b_dev is on no scope: {:?}", b.dev_on);
}

/// The badge never breaks a session (b): a check whose listing of the
/// fenced scopes isn't whole drops nothing; a scope confirmed gone is
/// dropped.
#[test]
fn a_check_drops_only_scopes_confirmed_gone() {
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    assert_eq!(place_badge(&t)["badge"], "added");
    let held = |t: &T| {
        let b = badge(t);
        (b.scope_agent.len(), b.dev_on.len())
    };
    assert_eq!(held(&t), (1, 1));
    // The fenced slice can't be listed (a file in its place here).
    let slice = t.p(&format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(k2_root_proto::agent_scope::Kind::Fenced)));
    let aside = slice.with_extension("aside");
    std::fs::rename(&slice, &aside).unwrap();
    std::fs::write(&slice, b"").unwrap();
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!((v["dropped"].clone(), v["scopesListed"].clone(), v["loaded"].clone()), (0.into(), false.into(), true.into()), "{v}");
    assert_eq!(held(&t), (1, 1), "the live scope keeps its entry");
    assert_eq!(read_state(&t.ctx).scopes.len(), 1);
    // Listed again with the scope there: kept.
    std::fs::remove_file(&slice).unwrap();
    std::fs::rename(&aside, &slice).unwrap();
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!((v["dropped"].clone(), v["scopesListed"].clone()), (0.into(), true.into()), "{v}");
    assert_eq!(held(&t).0, 1);
    // The scope gone: dropped.
    for e in std::fs::read_dir(&slice).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            std::fs::remove_dir_all(p).unwrap();
        }
    }
    let v = json_of(&call_v(&t, &badge_argv(&["check"])));
    assert_eq!(v["dropped"], 1, "{v}");
    assert!(badge(&t).scope_agent.is_empty() && read_state(&t.ctx).scopes.is_empty());
}

/// Status says loaded only while the programs are pinned: a record left
/// behind (a state write that failed after an unload) says unloaded.
#[test]
fn status_says_loaded_only_while_pinned() {
    let t = loaded_box();
    badge(&t).pinned = false;
    let v = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!((v["loaded"].clone(), v["reason"].clone()), (false.into(), Reason::Unloaded.key().into()), "{v}");
}

/// T-P1 and T-C11 (placement): stat first; anything but a pty slave on the
/// host's devpts is never opened.
#[test]
fn placement_stats_first_and_opens_only_a_host_pty() {
    for (what, major, minor, dev, is_char) in [
        ("a FIFO", 0u64, 0u64, HOST_PTS, false),
        ("/dev/null", 1, 3, 5, true),
        ("a serial port", 4, 64, 5, true),
        ("a pty of a private devpts", 136, 7, 99, true),
    ] {
        let t = loaded_box();
        tty(&t, major, minor, dev);
        badge(&t).fd0.get_mut(&(EXEC_PID as u32)).unwrap().is_char = is_char;
        assert_eq!(place_badge(&t)["badge"], "off: no terminal", "{what}");
        let c = calls(&t);
        assert!(c.iter().any(|x| x.starts_with("stat fd0")), "{what}: {c:?}");
        assert!(!c.iter().any(|x| x.starts_with("open fd0")), "{what}: root opened it: {c:?}");
        assert!(badge(&t).scope_agent.is_empty());
    }
    // A pty that changed between the stat and the open.
    let t = loaded_box();
    tty(&t, 136, 7, HOST_PTS);
    badge(&t).fstat = Some(Fd0 { is_char: true, rdev: rdev(136, 7), dev: HOST_PTS, ino: 1 });
    assert_eq!(place_badge(&t)["badge"], "off: terminal changed");
    assert!(badge(&t).scope_agent.is_empty());
    // The order on a good one: stat, then open.
    let t = loaded_box();
    tty(&t, 136, 300, HOST_PTS);
    assert_eq!(place_badge(&t)["badge"], "added");
    let c = calls(&t);
    let at = |w: &str| c.iter().position(|x| x.starts_with(w)).unwrap();
    assert!(at("stat fd0") < at("open fd0") && at("open fd0") < at("enrol"), "{c:?}");
    assert_eq!(badge(&t).tags.get(&300), Some(&16), "a number past 255, whole");
}

// ── root's own unload ──────────────────────────────────────────────────

/// T-S16: `badge-unload` from the daemon (through its sudo) is refused;
/// from a root shell it unloads and writes off; it has no load path.
#[test]
fn badge_unload_runs_only_from_a_root_shell_and_only_unloads() {
    let t = loaded_box();
    // The daemon's user is never this runner's (root's in this test).
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    t.procs.0.borrow_mut().procs.get_mut(&DAEMON_PID).unwrap().ruid = me.wrapping_add(1);
    let o = t.call(&["badge-unload"]);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("root shell"));
    assert!(read_state(&t.ctx).loaded.is_some(), "nothing unloaded");
    // A root shell under sudo.
    {
        let mut p = t.procs.0.borrow_mut();
        p.procs.insert(9000, P { exe: "/usr/bin/bash".into(), exe_owner: 0, ppid: 1, ruid: me, sid: 9000 });
        p.procs.get_mut(&SUDO_PID).unwrap().ppid = 9000;
    }
    let o = t.call(&["badge-unload"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let s = read_state(&t.ctx);
    assert!(!s.on && s.loaded.is_none());
    assert!(calls(&t).iter().any(|c| c.starts_with("unload")));
    // No load path in it.
    let text = include_str!("agents_badge.rs");
    let body = &text[text.find("pub fn root_unload").unwrap()..];
    // From the line after the signature (its own name ends in "load(").
    let body = &body[body.find('\n').unwrap()..body.find("\n}\n").unwrap()];
    for w in ["load(", "preflight", "enable(", ".enrol(", "s.on = true"] {
        assert!(!body.contains(w), "root_unload has {w}");
    }
}

/// badge-unload takes the agents lock; when another call holds it past
/// its wait, it unloads anyway and says so (never refused for it).
#[test]
fn badge_unload_takes_the_agents_lock_and_goes_ahead_when_busy() {
    let t = loaded_box();
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    {
        let mut p = t.procs.0.borrow_mut();
        p.procs.insert(9000, P { exe: "/usr/bin/bash".into(), exe_owner: 0, ppid: 1, ruid: me, sid: 9000 });
        p.procs.get_mut(&SUDO_PID).unwrap().ppid = 9000;
    }
    let held = crate::take_lock(&t.ctx, "agents").expect("the agents lock");
    let o = t.call(&["badge-unload"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let v = json_of(&o);
    assert_eq!(v["lock"], "busy", "{v}");
    assert!(read_state(&t.ctx).loaded.is_none() && !badge(&t).pinned, "unloaded anyway");
    drop(held);
    let o = t.call(&["badge-unload"]);
    assert_eq!(json_of(&o)["lock"], "held");
}

/// T-S12 (the helper's half): a rollback unloads first and goes ahead.
#[test]
fn a_rollback_unloads_the_checks_first_and_proceeds() {
    let t = loaded_box();
    std::fs::write(t.p("/usr/local/libexec/k2-root-helper.prev"), b"previous helper").unwrap();
    let o = t.call(&["helper", "self-rollback"]);
    ok(&o);
    assert_eq!(json_of(&o)["kernelChecks"], "unloaded");
    assert!(calls(&t).iter().any(|c| c.starts_with("unload")));
    let s = read_state(&t.ctx);
    assert!(s.on && s.loaded.is_none(), "the owner's setting stays on; nothing loaded");
    // Nothing loaded: nothing to do, and the rollback still runs.
    let t = box_root();
    std::fs::write(t.p("/usr/local/libexec/k2-root-helper.prev"), b"previous helper").unwrap();
    let o = t.call(&["helper", "self-rollback"]);
    ok(&o);
    assert_eq!(json_of(&o)["kernelChecks"], "none");
}

#[test]
fn version_announces_agentbadge_at_protocol_23_or_later() {
    let t = box_root();
    let v = json_of(&t.call(&["helper", "version"]));
    assert!(v["protocol"].as_u64() >= Some(u64::from(k2_root_proto::agent_badge::MIN_PROTOCOL)), "{v}");
    assert_eq!(v["namespaces"][k2_root_proto::agent_badge::NAMESPACE], true, "{v}");
    assert_eq!(v["namespaces"]["agentttys"], true, "additive");
}

// ── the owner's off (the daemon's default never overrides it) ──────────

/// The owner's off is recorded: `disable` and `badge-unload` from a root
/// shell set `ownerOff`, `enable` clears it, and status always says it
/// (a fresh box: false, so the daemon's default may enable there). A
/// failed load-time test leaves the checks on, not loaded, with the
/// reason, and never sets the owner's off.
#[test]
fn the_owners_off_is_recorded_and_the_owners_on_clears_it() {
    let t = scope_box(true);
    marker_on(&t);
    let st = json_of(&call_v(&t, &badge_argv(&["status"])));
    assert_eq!((st["on"].clone(), st["ownerOff"].clone()), (false.into(), false.into()), "a fresh box says it: {st}");

    // A failed load-time test: on, not loaded, the reason; not the owner's off.
    ok(&call_v(&t, &badge_argv(&["enable"])));
    badge(&t).load_fail = Some(Off::new(Reason::LoadTimeTestFailed, "test"));
    let v = json_of(&call_v(&t, &badge_argv(&["load"])));
    assert_eq!(
        (v["on"].clone(), v["loaded"].clone(), v["reason"].clone(), v["ownerOff"].clone()),
        (true.into(), false.into(), Reason::LoadTimeTestFailed.key().into(), false.into()),
        "{v}"
    );
    badge(&t).load_fail = None;

    // The owner's off.
    let v = json_of(&call_v(&t, &badge_argv(&["disable"])));
    assert_eq!((v["on"].clone(), v["ownerOff"].clone()), (false.into(), true.into()), "{v}");
    assert!(read_state(&t.ctx).owner_off);
    assert_eq!(json_of(&call_v(&t, &badge_argv(&["status"])))["ownerOff"], true);

    // The owner's on clears it.
    let v = json_of(&call_v(&t, &badge_argv(&["enable"])));
    assert_eq!((v["on"].clone(), v["ownerOff"].clone()), (true.into(), false.into()), "{v}");
    assert!(!read_state(&t.ctx).owner_off);

    // A root shell's off is the owner's off too.
    let t = loaded_box();
    assert!(!read_state(&t.ctx).owner_off, "loaded by enable and load: not the owner's off");
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    {
        let mut p = t.procs.0.borrow_mut();
        p.procs.insert(9000, P { exe: "/usr/bin/bash".into(), exe_owner: 0, ppid: 1, ruid: me, sid: 9000 });
        p.procs.get_mut(&SUDO_PID).unwrap().ppid = 9000;
    }
    let o = t.call(&["badge-unload"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let s = read_state(&t.ctx);
    assert!(!s.on && s.owner_off, "a root shell's off is recorded as the owner's off");
    // (The caller is a root shell now, not the daemon: status from the record.)
    assert!(crate::agents_badge::status_of(&t.ctx, &s).owner_off, "status says the owner's off");
}

// Record mode (protocol 26), same doubles and boxes.
#[path = "agents_badge_record_tests.rs"]
mod record;
