//! The root owner reset's entry (protocol 24, `crate::owner_reset`): a
//! child of `tests` (its fake box). No real socket, no real root.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use k2_root_proto::owner_reset::{Reply, Request, TTL_SECS};

use super::*;
use k2_root_proto::verbs::Verb;
use crate::owner_reset::{run_with, Conn, Door};

const ROOT_SHELL: i32 = 7000;
const NOW: u64 = 1_800_000_000;
const UNIT: &str = "/system.slice/k2-daemon.service";
const PERSON_CG: &str = "/user.slice/user-0.slice/session-3.scope";
const AGENT_SCOPE: &str = "/k2agents.slice/k2agents-open.slice/k2-agent-ws1:0123456789abcdef.scope";

#[derive(Default)]
struct Seen {
    connected: Cell<bool>,
    path: RefCell<Option<PathBuf>>,
    sent: RefCell<Vec<Vec<u8>>>,
}

struct FakeDoor {
    peer: (i32, u32),
    reply: Reply,
    seen: Rc<Seen>,
}

struct FakeConn {
    peer: (i32, u32),
    reply: Reply,
    seen: Rc<Seen>,
}

impl Door for FakeDoor {
    fn connect(&self, path: &Path) -> io::Result<Box<dyn Conn>> {
        self.seen.connected.set(true);
        *self.seen.path.borrow_mut() = Some(path.to_path_buf());
        Ok(Box::new(FakeConn { peer: self.peer, reply: self.reply.clone(), seen: self.seen.clone() }))
    }
}

impl Conn for FakeConn {
    fn peer(&self) -> io::Result<(i32, u32)> {
        Ok(self.peer)
    }
    fn exchange(&mut self, req: &[u8], _cap: usize) -> io::Result<Vec<u8>> {
        self.seen.sent.borrow_mut().push(req.to_vec());
        Ok(serde_json::to_vec(&self.reply).expect("reply"))
    }
}

fn ok_reply() -> Reply {
    Reply { ok: true, login: Some("rosa".into()), must_change_password: Some(true), sessions_ended: Some(2), ..Reply::default() }
}

fn door(peer: (i32, u32), reply: Reply) -> (FakeDoor, Rc<Seen>) {
    let seen = Rc::new(Seen::default());
    (FakeDoor { peer, reply, seen: seen.clone() }, seen)
}

fn cgroup(t: &T, pid: &str, cg: &str) {
    std::fs::create_dir_all(t.p(&format!("/proc/{pid}"))).unwrap();
    std::fs::write(t.p(&format!("/proc/{pid}/cgroup")), format!("0::{cg}\n")).unwrap();
}

/// The fake box with a person's root shell (pid 7000, real uid 0, an SSH
/// session's cgroup) as the helper's parent, and the daemon running in
/// its unit. `ctx.root_uid` is 0 here: nothing on this path reads a real
/// file's owner, and it keeps the root shell apart from the daemon user
/// whatever uid runs the tests.
fn person_box() -> T {
    let mut t = box_root();
    t.ctx.root_uid = 0;
    {
        let mut p = t.procs.0.borrow_mut();
        p.procs.insert(ROOT_SHELL, P { exe: "/usr/bin/bash".into(), exe_owner: 0, ppid: 900, ruid: 0, sid: 900 });
        p.parent = ROOT_SHELL;
    }
    cgroup(&t, &DAEMON_PID.to_string(), &format!("{UNIT}/daemon"));
    cgroup(&t, &ROOT_SHELL.to_string(), PERSON_CG);
    cgroup(&t, "self", PERSON_CG);
    std::fs::write(t.p("/etc/passwd"), "root:x:0:0:root:/root:/bin/bash\nk2:x:1001:1001::/home/k2:/bin/bash\n").unwrap();
    t
}

fn reset(t: &T, args: &[&str], stdin: &[u8], d: &FakeDoor) -> crate::Outcome {
    run_with(&t.ctx, args, stdin, d, NOW)
}

const ARGS: [&str; 3] = ["owner-reset", "password", "rosa"];

/// A person's root shell outside the agents: one request on the daemon's
/// socket, after its listener proved to be the daemon's main process; the
/// attestation is bound to the login, fresh, 60 s, for root; the audit
/// line never holds the password.
#[test]
fn a_root_shell_outside_the_agents_resets_through_the_daemon_socket() {
    let t = person_box();
    let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
    let o = reset(&t, &ARGS, b"correct-horse-9\n", &d);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("json");
    assert_eq!(v["login"], "rosa", "{v}");
    assert_eq!(v["mustChangePassword"], true, "{v}");
    assert_eq!(seen.path.borrow().clone(), Some(t.p("/home/k2/.k2/owner-reset.sock")));
    assert_eq!(seen.sent.borrow().len(), 1, "one request");
    let first = sent_last(&seen);
    let req: Request = serde_json::from_slice(first.strip_suffix(b"\n").expect("one line")).expect("request");
    assert_eq!(req.password, "correct-horse-9", "the trailing newline is dropped");
    let a = &req.attestation;
    assert_eq!((a.login.as_str(), a.caller_uid, a.caller_pid), ("rosa", 0, ROOT_SHELL as u32));
    assert_eq!((a.issued_at, a.expires_at), (NOW, NOW + TTL_SECS));
    assert_eq!(a.caller_cgroup, PERSON_CG);
    assert!(k2_root_proto::owner_reset::nonce_ok(&a.nonce), "{}", a.nonce);
    assert_eq!(k2_root_proto::owner_reset::check_attestation(a, NOW), Ok(()));
    let audit = t.audit.0.borrow().join("\n");
    assert!(audit.contains("\"verb\":\"password\"") && audit.contains("\"login\":\"rosa\"") && audit.contains("\"class\":\"root\""), "{audit}");
    assert!(!audit.contains("correct-horse-9"), "{audit}");
    // Each run makes a new nonce.
    let o2 = reset(&t, &ARGS, b"correct-horse-9", &d);
    ok(&o2);
    let second: Request = serde_json::from_slice(sent_last(&seen).strip_suffix(b"\n").unwrap()).unwrap();
    assert_ne!(second.attestation.nonce, a.nonce);
}

fn sent_last(seen: &Seen) -> Vec<u8> {
    seen.sent.borrow().last().cloned().expect("a request")
}

/// The daemon user through its own sudo rule for the helper (the default
/// fake box: the helper's parent is sudo, whose parent is the daemon or an
/// agent): refused before stdin is read or the socket is touched.
#[test]
fn the_daemon_users_sudo_rule_never_reaches_it() {
    for as_agent in [false, true] {
        let mut t = box_root();
        t.ctx.root_uid = 0;
        cgroup(&t, &DAEMON_PID.to_string(), &format!("{UNIT}/daemon"));
        if as_agent {
            t.as_agent();
        }
        let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
        assert_eq!(o.code, exit::STATE, "{}", o.stderr);
        assert!(o.stderr.contains("must itself run as root"), "{}", o.stderr);
        assert!(!seen.connected.get(), "nothing reached the socket");
        assert!(t.audit.0.borrow().join("\n").contains("caller_not_root"));
    }
    // Through the binary's own entry (`crate::run`), as the daemon's sudo
    // rule calls it: the root-only entry answers (never the catalog's
    // argv refusal), and refuses the caller.
    let mut t = box_root();
    t.ctx.root_uid = 0;
    let o = t.call_in(&ARGS, b"correct-horse-9\n");
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("must itself run as root"), "{}", o.stderr);
    let audit = t.audit.0.borrow().join("\n");
    assert!(audit.contains("\"ns\":\"owner-reset\"") && audit.contains("caller_not_root"), "{audit}");
}

/// Root, but started by an agent: its cgroup (inherited across sudo and
/// exec) is in the agents' slice, or in the daemon's own unit (an agent
/// without a scope, its leaf, the daemon's leaf). The helper's own cgroup
/// counts too. Refused before stdin is read.
#[test]
fn root_inside_the_agents_slice_or_the_daemon_unit_is_refused() {
    let cases: [(&str, &str); 6] = [
        (AGENT_SCOPE, PERSON_CG),
        ("/k2agents.slice/k2agents-fenced.slice/k2-agent-ws1:0123456789abcdef.scope/sub", PERSON_CG),
        ("/system.slice/k2-daemon.service/agents/a-ws1", PERSON_CG),
        ("/system.slice/k2-daemon.service/agents", PERSON_CG),
        ("/system.slice/k2-daemon.service/daemon", PERSON_CG),
        (PERSON_CG, AGENT_SCOPE),
    ];
    for (caller, own) in cases {
        let t = person_box();
        cgroup(&t, &ROOT_SHELL.to_string(), caller);
        cgroup(&t, "self", own);
        let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
        assert_eq!(o.code, exit::STATE, "{caller} / {own}: {}", o.stderr);
        assert!(o.stderr.contains("not from an agent"), "{}", o.stderr);
        assert!(!seen.connected.get(), "{caller}: nothing reached the socket");
    }
    // An unreadable cgroup refuses too (never an allow).
    let t = person_box();
    std::fs::remove_file(t.p(&format!("/proc/{ROOT_SHELL}/cgroup"))).unwrap();
    let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
    let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(!seen.connected.get());
}

/// A socket whose listener isn't the daemon's main process, or runs as
/// another user (an agent's own listener put where the daemon's was):
/// nothing is sent, the password never leaves.
#[test]
fn a_listener_that_isnt_the_daemon_gets_nothing() {
    for peer in [(AGENT_PID, K2_UID), (DAEMON_PID, 0), (DAEMON_PID, K2_UID + 1)] {
        let t = person_box();
        let (d, seen) = door(peer, ok_reply());
        let o = reset(&t, &ARGS, b"correct-horse-9\n", &d);
        assert_eq!(o.code, exit::STATE, "{peer:?}: {}", o.stderr);
        assert!(o.stderr.contains("nothing was sent"), "{}", o.stderr);
        assert!(seen.connected.get() && seen.sent.borrow().is_empty(), "{peer:?}");
    }
}

/// The password comes on stdin only: an empty stdin, a second line, a NUL
/// or more than the cap is refused before the socket; a password on argv
/// is a usage error (the argv is exact).
#[test]
fn the_password_is_stdin_only_one_line_capped() {
    for bad in [&b""[..], b"\n", b"two\nlines", b"nul\0inside", &vec![b'a'; 1025][..], b"\xff\xfe"] {
        let t = person_box();
        let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        let o = reset(&t, &ARGS, bad, &d);
        assert_eq!(o.code, exit::ARGV, "{:?}: {}", String::from_utf8_lossy(bad), o.stderr);
        assert!(!seen.connected.get());
    }
    for argv in [
        &["owner-reset", "password", "rosa", "correct-horse-9"][..],
        &["owner-reset", "password", "rosa", "--password", "x"],
        &["owner-reset", "password", "--password=x"],
        &["owner-reset", "password"],
        &["owner-reset"],
    ] {
        let t = person_box();
        let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        let o = run_with(&t.ctx, argv, NoRead, &d, NOW);
        assert_eq!(o.code, exit::ARGV, "{argv:?}");
        assert!(!seen.connected.get());
    }
    // 1024 bytes exactly is fine.
    let t = person_box();
    let (d, _) = door((DAEMON_PID, K2_UID), ok_reply());
    ok(&reset(&t, &ARGS, &vec![b'a'; 1024], &d));
}

/// Not running as root: refused; and the daemon's own refusal is shown.
#[test]
fn it_needs_root_and_shows_the_daemons_refusal() {
    let mut t = person_box();
    t.ctx.euid = 1001;
    let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
    let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
    assert_eq!(o.code, exit::STATE);
    assert!(!seen.connected.get());
    let t = person_box();
    let (d, _) = door((DAEMON_PID, K2_UID), Reply::refused("not_an_owner", "rosa is not an Owner login"));
    let o = reset(&t, &ARGS, b"correct-horse-9", &d);
    assert_eq!(o.code, exit::STATE);
    assert!(o.stderr.contains("rosa is not an Owner login"), "{}", o.stderr);
}

/// The entry is checked before the verb catalog: no catalog verb has its
/// argv, so no class (and not the daemon's sudo rule) can reach it.
#[test]
fn the_entry_is_not_a_catalog_verb() {
    assert!(Verb::parse(&ARGS).is_err());
    assert!(catalog().iter().all(|v| v.argv().first().map(String::as_str) != Some("owner-reset")));
}

/// `helper version` announces the namespace at protocol 24.
#[test]
fn version_announces_ownerreset_at_protocol_24() {
    let t = box_root();
    let o = t.call(&["helper", "version"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["protocol"], 24, "{v}");
    assert_eq!(v["namespaces"]["ownerreset"], true, "{v}");
    assert_eq!(k2_root_proto::version::OWNER_RESET_MIN_PROTOCOL, 24);
    assert!(crate::BUILD_MARKER.contains(" proto=24 "), "{}", crate::BUILD_MARKER);
}
