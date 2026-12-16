//! Join links, daemon side (prd-compute-join-links-v1): the script, the
//! line, what a card may ask for, and who may approve what.

use super::*;
use k2_core::compute::proto::pairing;

#[test]
fn the_script_names_this_server_and_holds_no_secret() {
    let s = script_for("https://acme.k2.dev");
    assert!(s.starts_with("#!/bin/sh\n"), "a POSIX sh script");
    assert!(s.contains("SERVER='https://acme.k2.dev'"), "this server's address is baked in, single-quoted");
    assert!(s.contains("curl -fsS --proto '=https' \"$SERVER/cli/compute/join/node"), "the build lookup is https only");
    assert!(s.contains("curl -fsSL --proto '=https' -o"), "the download is https only");
    assert!(!s.contains("@@"), "every placeholder is filled: {}", s.lines().filter(|l| l.contains("@@")).collect::<Vec<_>>().join("\n"));
    assert!(s.contains("/cli/compute/join/node?os=$OS&arch=$ARCH"), "asks this server which build");
    assert!(s.contains("didn't match the server's checksum, so nothing was installed"), "refuses a download whose SHA-256 differs");
    assert!(s.contains("--enroll - --name") && s.contains("< \"$TMP/code\""), "the code reaches k2-node on stdin only");
    assert!(s.contains("--label \"join.os=$OS\"") && s.contains("join.tools_missing"), "the machine's own facts ride as join.* labels");
    // The served script carries no code shape at all, only the pattern it checks.
    assert!(!regex_like_code(&s), "no join code in the script");
}

/// A literal `XXXXX-XXXXX.<16 hex>` anywhere but the usage examples.
fn regex_like_code(s: &str) -> bool {
    s.lines().filter(|l| !l.trim_start().starts_with('#')).any(|l| {
        l.split(|c: char| c.is_whitespace() || c == '"').any(|w| {
            k2_core::compute::proto::pairing::EnrollString::parse(w).is_some() && !w.contains("XXXXX")
        })
    })
}

/// The line holds no code (Steward M1): never in a URL, an argv
/// (`/proc/<pid>/cmdline`), sudo's log or the shell's history. The script
/// asks for it on the terminal.
#[test]
fn the_line_holds_no_code() {
    let l = line_for("https://acme.k2.dev", jl::Home::Private);
    assert_eq!(l, "curl -fsSL --proto '=https' 'https://acme.k2.dev/cli/compute/join.sh' | sudo sh");
    let l = line_for("https://acme.k2.dev", jl::Home::Leave);
    assert_eq!(l, "curl -fsSL --proto '=https' 'https://acme.k2.dev/cli/compute/join.sh' | sudo sh -s -- --leave-homes");
    for w in l.split_whitespace() {
        assert!(k2_core::compute::proto::pairing::EnrollString::parse(w.trim_matches('\'')).is_none(), "no code in the line: {w}");
    }
}

/// Run the served script under `sh` with `env` and `args` (no root, so a
/// code it accepts stops at "Run it with sudo"). `(status, stderr)`.
#[cfg(unix)]
fn run_script(env: &[(&str, &str)], args: &[&str]) -> (bool, String) {
    let script = script_for("https://acme.k2.dev");
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c").arg(&script).arg("sh").args(args).stdin(std::process::Stdio::null());
    cmd.env_remove("K2_JOIN_CODE").env_remove("K2_JOIN_CODE_FILE");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run sh");
    (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The script takes the code from a private file or the hidden prompt,
/// never from its arguments or the environment (Steward r2 Q3:
/// `sudo K2_JOIN_CODE=… sh` would put it in sudo's argv and log); a file
/// others can read is refused.
#[cfg(unix)]
#[test]
fn the_script_never_takes_the_code_from_argv() {
    assert!(!is_root(), "these checks need a non-root test user (the script stops at the root check)");
    let code = "ABCDE-FGHJK.0123456789abcdef";
    let (ok, err) = run_script(&[], &[code]);
    assert!(!ok && err.contains("doesn't go on the command line"), "{err}");
    let (ok, err) = run_script(&[], &["--leave-homes", code]);
    assert!(!ok && err.contains("Unknown option"), "{err}");
    // The code in the environment: refused outright, even set but empty,
    // and even beside a good file.
    for v in [code, "nope", ""] {
        let (ok, err) = run_script(&[("K2_JOIN_CODE", v)], &[]);
        assert!(!ok && err.contains("K2_JOIN_CODE isn't read"), "K2_JOIN_CODE={v:?}: {err}");
    }
    // A file: 0600 accepted, readable by others refused.
    let dir = std::env::temp_dir().join(format!("k2-join-code-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("join-code");
    std::fs::write(&f, format!("{code}\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (ok, err) = run_script(&[("K2_JOIN_CODE_FILE", f.to_str().unwrap())], &[]);
    assert!(!ok && err.contains("chmod 600"), "{err}");
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
    let (ok, err) = run_script(&[("K2_JOIN_CODE_FILE", f.to_str().unwrap())], &[]);
    assert!(!ok && err.contains("chmod 600"), "group-readable too: {err}");
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (ok, err) = run_script(&[("K2_JOIN_CODE_FILE", f.to_str().unwrap())], &[]);
    assert!(!ok && err.contains("Run it with sudo"), "{err}");
    let (ok, err) = run_script(&[("K2_JOIN_CODE_FILE", f.to_str().unwrap()), ("K2_JOIN_CODE", code)], &[]);
    assert!(!ok && err.contains("K2_JOIN_CODE isn't read"), "the env var is refused even beside a good file: {err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Ctrl-C at the hidden prompt gives the terminal its echo back (Steward
/// r2 nit): the script runs on a real pty, turns echo off for the code,
/// takes SIGINT from the terminal and must leave echo on as it exits.
#[cfg(unix)]
#[test]
fn an_interrupted_prompt_gives_the_echo_back() {
    use std::ffi::CStr;
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};
    fn echo_on(fd: libc::c_int) -> bool {
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(fd, &mut t) }, 0, "tcgetattr on the pty");
        t.c_lflag & libc::ECHO != 0
    }
    fn read_some(fd: libc::c_int, into: &mut Vec<u8>) -> bool {
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut p, 1, 50) } <= 0 {
            return true;
        }
        let mut b = [0u8; 1024];
        let n = unsafe { libc::read(fd, b.as_mut_ptr().cast(), b.len()) };
        if n <= 0 {
            return false;
        }
        into.extend_from_slice(&b[..n as usize]);
        true
    }
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    assert!(master >= 0, "posix_openpt");
    assert_eq!(unsafe { libc::grantpt(master) }, 0, "grantpt");
    assert_eq!(unsafe { libc::unlockpt(master) }, 0, "unlockpt");
    let slave_name = unsafe { CStr::from_ptr(libc::ptsname(master)) }.to_owned();
    let script = script_for("https://acme.k2.dev");
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c").arg(&script).arg("sh");
    cmd.env_remove("K2_JOIN_CODE").env_remove("K2_JOIN_CODE_FILE");
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let name = slave_name.clone();
    unsafe {
        cmd.pre_exec(move || {
            // A session of its own with the pty as its controlling terminal,
            // so /dev/tty is the pty and ^C reaches the script.
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let fd = libc::open(name.as_ptr(), libc::O_RDWR);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(fd, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().expect("run the script on a pty");
    let mut out = Vec::new();
    let start = Instant::now();
    while !String::from_utf8_lossy(&out).contains("Join code") {
        assert!(start.elapsed() < Duration::from_secs(20), "no prompt on the pty: {:?}", String::from_utf8_lossy(&out));
        assert!(read_some(master, &mut out), "the pty closed before the prompt: {:?}", String::from_utf8_lossy(&out));
    }
    // The prompt is printed just before `stty -echo`: wait for echo to go off.
    let start = Instant::now();
    while echo_on(master) {
        assert!(start.elapsed() < Duration::from_secs(10), "echo never went off at the prompt");
        read_some(master, &mut out);
    }
    assert_eq!(unsafe { libc::write(master, b"\x03".as_ptr().cast(), 1) }, 1, "send ^C");
    let start = Instant::now();
    let status = loop {
        // Keep reading: an exiting process waits for its pty output to drain.
        let _ = read_some(master, &mut out);
        if let Some(st) = child.try_wait().expect("try_wait") {
            break st;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the script didn't end after ^C: {:?}", String::from_utf8_lossy(&out));
    };
    assert_eq!(status.code(), Some(130), "the interrupt ends the script (130): {status:?}");
    assert!(echo_on(master), "echo is back on after ^C at the hidden prompt");
    unsafe { libc::close(master) };
}

#[cfg(unix)]
fn is_root() -> bool {
    std::process::Command::new("id").arg("-u").output().map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0").unwrap_or(false)
}

#[test]
fn what_a_link_may_ask_for() {
    let n = new_link_from(&json!({}), true).unwrap();
    assert_eq!((n.uses, n.ttl_secs, n.pre_approve, n.home), (jl::DEFAULT_USES, jl::DEFAULT_TTL_SECS, false, jl::Home::Private), "defaults: 10 uses, 7 days, approval on");
    let n = new_link_from(&json!({"uses": 3, "expires": "24h", "label": "ryzen pool", "os": "linux", "home": "leave", "preApprove": true}), true).unwrap();
    assert_eq!((n.uses, n.ttl_secs, n.label.as_deref(), n.os.as_deref(), n.home, n.pre_approve), (3, 86_400, Some("ryzen pool"), Some("linux"), jl::Home::Leave, true));
    let n = new_link_from(&json!({"uses": 5, "preApprove": true, "autoApproveMax": 2}), true).unwrap();
    assert_eq!((n.pre_approve, n.auto_approve_max), (true, Some(2)), "an optional cap on automatic approval");
    assert_eq!(new_link_from(&json!({"preApprove": true, "autoApproveMax": null}), true).unwrap().auto_approve_max, None, "off by default");
    let e = new_link_from(&json!({"autoApproveMax": 2}), true).unwrap_err();
    assert!(e.hint.contains("needs automatic approval"), "{}", e.hint);
    let e = new_link_from(&json!({"uses": 3, "preApprove": true, "autoApproveMax": 4}), true).unwrap_err();
    assert!(e.hint.contains("1 to the link's uses (3)"), "{}", e.hint);
    let e = new_link_from(&json!({"preApprove": true}), false).unwrap_err();
    assert_eq!((e.code, e.status), (codes::BAD_REQUEST, 400));
    assert!(e.hint.contains("never on a card"), "{}", e.hint);
    for (body, want) in [
        (json!({"uses": 0}), "uses is 1 to 100"),
        (json!({"uses": -1}), "uses is a number"),
        (json!({"expires": "forever"}), "e.g. 30m, 24h or 7d"),
        (json!({"expires": "31d"}), "10 minutes to 30 days"),
        (json!({"home": "open"}), "private or leave"),
        (json!({"os": "windows"}), "linux or macos"),
    ] {
        let e = new_link_from(&body, true).unwrap_err();
        assert!(e.hint.contains(want), "{body}: {}", e.hint);
    }
}

fn node(state: &str, enrolled_by: &str) -> store::NodeRow {
    let _db = k2_core::db::scoped_for_test();
    let db = k2_core::db::shared();
    let c = db.lock();
    store::insert_pending_node(&c, "n1", "box-1", "fp", "pem", &Default::default(), enrolled_by, "123456", 1).unwrap();
    if state == "active" {
        store::confirm_node(&c, "n1", "owner", 2).unwrap();
    }
    store::node_by_id(&c, "n1").unwrap()
}

/// `join.sh` names the machine by the server's own rule: its
/// `node_name()` (run under `sh`, as `curl … | sudo sh` does) and
/// `k2_node_proto::names::from_hostname` agree on real hostnames.
#[test]
fn the_script_names_machines_by_the_servers_rule() {
    let start = SCRIPT_TEXT.find("# BEGIN node_name").expect("join.sh marks node_name()");
    let end = SCRIPT_TEXT.find("# END node_name").expect("join.sh marks node_name()'s end");
    let func = &SCRIPT_TEXT[start..end];
    let hosts = [
        "Box_A",
        "Box_A.local",
        "build-01.corp.example.com",
        ".local",
        "Alexs-MacBook_Pro.local",
        "DESKTOP-AB12CD",
        "Alex's MacBook Pro",
        "  build07--vin.  ",
        "café-01",
        "_.-",
        "!!!",
        "日本",
        &"a".repeat(40),
        &format!("{}_b", "a".repeat(31)),
    ];
    for h in hosts {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{func}\nprintf %s \"$(node_name \"$1\")\""))
            .arg("sh")
            .arg(h)
            .output()
            .expect("run sh");
        assert!(out.status.success(), "{h:?}: {}", String::from_utf8_lossy(&out.stderr));
        let got = String::from_utf8(out.stdout).unwrap();
        assert_eq!(got, k2_node_proto::names::from_hostname(h), "join.sh and the server differ on {h:?}");
    }
    assert_eq!(k2_node_proto::names::from_hostname("Box_A"), "box-a");
    assert_eq!(k2_node_proto::names::from_hostname("Box_A.local"), "box-a");
}

/// The approve card shows the name the server made next to the hostname
/// the machine reported; after a rename the card shows the new name.
#[test]
fn the_approve_card_shows_the_name_beside_the_reported_hostname() {
    let _db = k2_core::db::scoped_for_test();
    let db = k2_core::db::shared();
    let c = db.lock();
    let (_, link) = jl::create(&c, b"test-pepper", &NewLink::default(), "owner", 100).unwrap();
    let name = jl::pick_name("Alexs-MacBook_Pro", "abcdef0123456789", |_| false).unwrap();
    assert_eq!(name, "alexs-macbook-pro");
    store::insert_pending_node_via(&c, "n1", &name, "fp", "pem", &Default::default(), &format!("link:{}", link.id), "123456", 101, "code").unwrap();
    let facts: std::collections::BTreeMap<String, String> =
        [("hostname", "Alexs-MacBook_Pro.local"), ("os", "macos"), ("cpus", "10")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    jl::record_use(&c, &link.id, "n1", &name, &facts, "lan", "0.47.1", 101).unwrap();
    let n = store::node_by_id(&c, "n1").unwrap();
    let line = crate::permission::actions::compute_join_links::says_line(&c, &n);
    assert!(line.starts_with("from hostname Alexs-MacBook_Pro.local · says: macos"), "{line}");
    // The owner renames it (the card's Rename is the same call).
    store::rename_node(&c, "n1", "alex-mbp").unwrap();
    let n = store::node_by_id(&c, "n1").unwrap();
    assert_eq!(n.name, "alex-mbp");
    assert!(crate::permission::actions::compute_join_links::says_line(&c, &n).starts_with("from hostname Alexs-MacBook_Pro.local"));
    // A hostname that is already the name isn't repeated.
    store::rename_node(&c, "n1", "Alexs-MacBook_Pro.local").unwrap();
    let n = store::node_by_id(&c, "n1").unwrap();
    assert!(crate::permission::actions::compute_join_links::says_line(&c, &n).starts_with("says: "));
}

#[test]
fn only_machines_that_joined_by_link_and_wait_are_approvable() {
    assert_eq!(not_approvable(&node("pending", "link:jl-1")), None);
    let why = not_approvable(&node("pending", "owner")).unwrap();
    assert!(why.contains("one-time code") && why.contains("compute node confirm box-1"), "{why}");
    let why = not_approvable(&node("active", "link:jl-1")).unwrap();
    assert!(why.contains("approved already"), "{why}");
    // The code clients read, beside the words.
    assert_eq!(skip_reason(&node("pending", "owner")), "one_time_code");
    assert_eq!(skip_reason(&node("active", "link:jl-1")), "approved");
    let mut gone = node("pending", "link:jl-1");
    gone.state = "revoked".into();
    assert_eq!(skip_reason(&gone), "removed");
    // A pre-approved link's machine: approving it is the owner's confirm.
    let mut limited = node("active", "link:jl-1");
    limited.confirmed_by = Some("link:jl-1 (pre-approved)".into());
    assert!(limited.awaits_owner_confirm());
    assert_eq!(not_approvable(&limited), None);
    assert_eq!(skip_reason(&limited), "unconfirmed");
}

/// A manager agent never confirms a machine that joined by a link, digits
/// or not (prd §5.2); a one-time code's machine stays the manager's to
/// confirm.
#[test]
fn a_managing_agent_never_confirms_a_link_machine() {
    let mgr = Manager { project_id: "p".into(), session_id: "s".into(), label: "agent:ops".into(), handle: "ops".into() };
    let r = confirm_refusal(&node("pending", "link:jl-1"), Some(&mgr)).expect("refused");
    assert_eq!((r.code, r.status), (codes::OWNER_ONLY, 403));
    assert!(confirm_refusal(&node("pending", "link:jl-1"), None).is_none(), "the owner (no manager) confirms");
    assert!(confirm_refusal(&node("pending", "owner"), Some(&mgr)).is_none(), "a one-time code's machine");
}

fn pending_link_node(c: &rusqlite::Connection, id: &str, link: &str, at: i64) {
    store::insert_pending_node_via(c, id, id, &format!("fp-{id}"), "pem", &Default::default(), &format!("link:{link}"), "123456", at, "code").unwrap();
}

/// `approve --all` approves only what joined by the time the person looked
/// (Steward S5): `joinedBefore` is required, and a later join waits.
#[test]
fn approve_all_is_bound_to_what_the_person_saw() {
    let _db = k2_core::db::scoped_for_test();
    {
        let db = k2_core::db::shared();
        let c = db.lock();
        pending_link_node(&c, "m-early", "jl-1", 100);
        pending_link_node(&c, "m-late", "jl-1", 200);
        pending_link_node(&c, "m-code", "x", 50);
        c.execute("UPDATE compute_nodes SET enrolled_by = 'owner' WHERE id = 'm-code'", []).unwrap();
    }
    let e = asked_nodes(&json!({"all": true})).unwrap_err();
    assert_eq!(e.status, 400);
    assert!(e.hint.contains("joinedBefore"), "{}", e.hint);
    let got: Vec<String> = asked_nodes(&json!({"all": true, "joinedBefore": 150})).unwrap().into_iter().map(|n| n.id).collect();
    assert_eq!(got, vec!["m-early".to_string()], "the later join waits");
    let got: Vec<String> = asked_nodes(&json!({"all": true, "joinedBefore": 200})).unwrap().into_iter().map(|n| n.id).collect();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(!got.contains(&"m-code".to_string()), "never a one-time code's machine");
}

/// The waiting cap holds for every link (pre-approved too) and for joins
/// in flight: checked and taken under the database lock.
#[test]
fn the_waiting_cap_counts_every_link_and_joins_in_flight() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let pepper = jl::pepper().expect("pepper");
    let (code_plain, code_pre) = {
        let db = k2_core::db::shared();
        let c = db.lock();
        for i in 0..(jl::MAX_PENDING_BY_LINK - 1) {
            pending_link_node(&c, &format!("w{i:02}"), "jl-old", 10 + i as i64);
        }
        let (a, _) = jl::create(&c, &pepper, &NewLink { uses: 5, ..NewLink::default() }, "owner", compute::now()).unwrap();
        let (b, _) = jl::create(&c, &pepper, &NewLink { uses: 5, pre_approve: true, ..NewLink::default() }, "owner", compute::now()).unwrap();
        (a, b)
    };
    let b = |code: &str| pairing::code_binding(&pairing::normalize_code(code).unwrap());
    let labels = BTreeMap::new();
    // 49 waiting: one more may join, and holds its place while in flight.
    let first = take_for_enroll(&b(&code_plain), "box-a", "fp-a", &labels);
    let LinkJoin::Taken { slot, .. } = first else { panic!("the 50th place is free") };
    let refused = |j: LinkJoin| match j {
        LinkJoin::Refused(code, _, _) => code,
        LinkJoin::Taken { .. } => "taken",
        LinkJoin::NotALink => "not_a_link",
    };
    assert_eq!(refused(take_for_enroll(&b(&code_plain), "box-b", "fp-b", &labels)), "join_pending_full", "the one in flight counts");
    assert_eq!(refused(take_for_enroll(&b(&code_pre), "box-c", "fp-c", &labels)), "join_pending_full", "a pre-approved link counts too");
    drop(slot);
    assert_eq!(refused(take_for_enroll(&b(&code_pre), "box-d", "fp-d", &labels)), "taken", "its place is free again");
}

/// The public build lookup answers only while a live link exists, and
/// checks a build once per (version, OS, CPU) (Steward S3).
#[test]
fn the_build_lookup_needs_a_live_link_and_checks_once() {
    let _db = k2_core::db::scoped_for_test();
    forget_checked_builds();
    let q = |os: &str, arch: &str| HashMap::from([("os".to_string(), os.to_string()), ("arch".to_string(), arch.to_string())]);
    let e = node_build(&q("linux", "x86_64")).unwrap_err();
    assert_eq!((e.code, e.status), ("join_no_link", 409), "{}", e.hint);
    let id = {
        let db = k2_core::db::shared();
        let c = db.lock();
        jl::create(&c, b"test-pepper", &NewLink::default(), "owner", compute::now()).unwrap().1.id
    };
    let sha = "ab".repeat(32);
    remember_checked_build("linux", "x86_64", "0.47.1-test", &sha);
    let v = node_build(&q("linux", "x86_64")).unwrap();
    assert_eq!((v["sha256"].as_str(), v["version"].as_str(), v["asset"].as_str()), (Some(sha.as_str()), Some("0.47.1-test"), Some("k2-node-linux-x86_64")), "the checked build, not checked again: {v}");
    assert_eq!(node_build(&q("macos", "x86_64")).unwrap_err().code, "join_no_build", "Intel Macs");
    {
        let db = k2_core::db::shared();
        let c = db.lock();
        jl::revoke(&c, &id, "owner", compute::now()).unwrap();
    }
    assert_eq!(node_build(&q("linux", "x86_64")).unwrap_err().code, "join_no_link", "no live link: nothing public");
    forget_checked_builds();
}

/// A reject can turn off the link the machine joined with (the line
/// probably got out).
#[test]
fn reject_can_revoke_the_link_too() {
    let _db = k2_core::db::scoped_for_test();
    let id = {
        let db = k2_core::db::shared();
        let c = db.lock();
        let id = jl::create(&c, b"test-pepper", &NewLink::default(), "owner", compute::now()).unwrap().1.id;
        pending_link_node(&c, "r1", &id, 100);
        pending_link_node(&c, "r2", &id, 101);
        id
    };
    let v = reject(&Who::Owner, br#"{"nodes":["r1"]}"#, None).unwrap();
    assert_eq!(v["revokedLinks"], json!([]), "only when asked");
    let v = reject(&Who::Owner, br#"{"nodes":["r2"],"revokeLink":true}"#, None).unwrap();
    assert_eq!(v["rejected"], json!(["r2"]));
    assert_eq!(v["revokedLinks"], json!([id]));
    let db = k2_core::db::shared();
    let c = db.lock();
    assert!(jl::get(&c, &id).unwrap().revoked_at.is_some(), "the link is off");
}

/// The owner's approve on a pre-approved link's machine is its confirm:
/// its limits lift.
#[test]
fn approving_a_pre_approved_machine_confirms_it() {
    let _db = k2_core::db::scoped_for_test();
    {
        let db = k2_core::db::shared();
        let c = db.lock();
        pending_link_node(&c, "p1", "jl-9", 100);
        store::confirm_node(&c, "p1", "link:jl-9 (pre-approved)", 101).unwrap();
    }
    let v = approve(&Who::Owner, br#"{"nodes":["p1"]}"#).unwrap();
    assert_eq!(v["approved"], json!(["p1"]), "{v}");
    let db = k2_core::db::shared();
    let c = db.lock();
    let n = store::node_by_id(&c, "p1").unwrap();
    assert_eq!(n.confirmed_by.as_deref(), Some("owner"));
    assert!(!n.awaits_owner_confirm() && n.covered_by_star());
}

#[test]
fn approving_and_making_links_are_the_owners_alone() {
    let agent = Who::Agent { project_id: "p".into(), session_id: "s".into() };
    let shell = Who::Shell { project_id: "p".into(), session_id: "s".into() };
    let admin = Who::Login { username: "ann".into(), role: k2_core::connect_users::Role::Admin };
    for who in [&agent, &shell, &admin] {
        assert_eq!(approve(who, br#"{"all":true}"#).unwrap_err().code, codes::OWNER_ONLY, "{who:?} approves");
        assert_eq!(create(who, b"{}").unwrap_err().code, codes::OWNER_ONLY, "{who:?} makes a link");
        assert_eq!(approve_card(who, &[], "agent:x").unwrap_err().code, codes::OWNER_ONLY, "{who:?} on the card");
        assert_eq!(create_card(who, b"{}", "agent:x").unwrap_err().code, codes::OWNER_ONLY, "{who:?} on the card");
    }
    assert_eq!(approve(&Who::Invalid, b"{}").unwrap_err().code, "forbidden");
}
