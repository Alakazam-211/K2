//! The root owner reset's entry (protocol 24, `crate::owner_reset`): a
//! child of `tests` (its fake box). No real socket, no real root.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use k2_root_proto::owner_reset::{Reply, Request, GREETING, TTL_SECS};

use super::*;
use crate::owner_reset::{run_with, Conn, Door};
use k2_root_proto::verbs::Verb;

const SSHD: i32 = 900;
const PERSON_SHELL: i32 = 7000;
const PERSON_SUDO: i32 = 7001;
const PERSON_UID: u32 = 1000;
const NOW: u64 = 1_800_000_000;
const UNIT: &str = "/system.slice/k2-daemon.service";
const PERSON_CG: &str = "/user.slice/user-1000.slice/session-3.scope";
const AGENT_SCOPE: &str = "/k2agents.slice/k2agents-open.slice/k2-agent-ws1:0123456789abcdef.scope";

#[derive(Default)]
struct Seen {
    connected: Cell<bool>,
    path: RefCell<Option<PathBuf>>,
    sent: RefCell<Vec<Vec<u8>>>,
}

struct FakeDoor {
    peer: (i32, u32),
    greeting: Vec<u8>,
    connect_error: Option<io::ErrorKind>,
    reply: Reply,
    seen: Rc<Seen>,
}

struct FakeConn {
    peer: (i32, u32),
    greeting: Vec<u8>,
    reply: Reply,
    seen: Rc<Seen>,
}

impl Door for FakeDoor {
    fn connect(&self, path: &Path) -> io::Result<Box<dyn Conn>> {
        if let Some(k) = self.connect_error {
            return Err(io::Error::new(k, "fake"));
        }
        self.seen.connected.set(true);
        *self.seen.path.borrow_mut() = Some(path.to_path_buf());
        Ok(Box::new(FakeConn { peer: self.peer, greeting: self.greeting.clone(), reply: self.reply.clone(), seen: self.seen.clone() }))
    }
}

impl Conn for FakeConn {
    fn peer(&self) -> io::Result<(i32, u32)> {
        Ok(self.peer)
    }
    fn greeting(&mut self, len: usize) -> io::Result<Vec<u8>> {
        Ok(self.greeting.iter().copied().take(len).collect())
    }
    fn exchange(&mut self, req: &[u8], _cap: usize) -> io::Result<Vec<u8>> {
        self.seen.sent.borrow_mut().push(req.to_vec());
        Ok(serde_json::to_vec(&self.reply).expect("reply"))
    }
}

fn ok_reply() -> Reply {
    Reply { ok: true, login: Some("rosa".into()), must_change_password: Some(true), sessions_ended: Some(2), ..Reply::default() }
}

fn door_with(peer: (i32, u32), greeting: &[u8], reply: Reply) -> (FakeDoor, Rc<Seen>) {
    let seen = Rc::new(Seen::default());
    (FakeDoor { peer, greeting: greeting.to_vec(), connect_error: None, reply, seen: seen.clone() }, seen)
}

fn door(peer: (i32, u32), reply: Reply) -> (FakeDoor, Rc<Seen>) {
    door_with(peer, GREETING, reply)
}

fn cgroup(t: &T, pid: &str, cg: &str) {
    std::fs::create_dir_all(t.p(&format!("/proc/{pid}"))).unwrap();
    std::fs::write(t.p(&format!("/proc/{pid}/cgroup")), format!("0::{cg}\n")).unwrap();
}

/// The fake box with a person's own login (uid 1000, an SSH session) that
/// ran `sudo /usr/local/libexec/k2-root-helper reset-owner-password …`:
/// helper → sudo (7001) → the person's shell (7000) → sshd (900) → init.
/// The helper's file and folder are the test runner's, which is `root_uid`
/// here.
fn person_box() -> T {
    let t = box_root();
    {
        let mut p = t.procs.0.borrow_mut();
        p.procs.insert(SSHD, P { exe: "/usr/sbin/sshd".into(), exe_owner: 0, ppid: 1, ruid: 0, sid: SSHD });
        p.procs.insert(PERSON_SHELL, P { exe: "/usr/bin/bash".into(), exe_owner: 0, ppid: SSHD, ruid: PERSON_UID, sid: PERSON_SHELL });
        p.procs.insert(PERSON_SUDO, P { exe: "/usr/bin/sudo".into(), exe_owner: 0, ppid: PERSON_SHELL, ruid: PERSON_UID, sid: PERSON_SHELL });
        p.parent = PERSON_SUDO;
    }
    cgroup(&t, &DAEMON_PID.to_string(), &format!("{UNIT}/daemon"));
    cgroup(&t, &SSHD.to_string(), "/system.slice/ssh.service");
    for pid in [PERSON_SHELL.to_string(), PERSON_SUDO.to_string(), "self".to_string()] {
        cgroup(&t, &pid, PERSON_CG);
    }
    std::fs::write(t.p("/etc/passwd"), "root:x:0:0:root:/root:/bin/bash\nk2:x:1001:1001::/home/k2:/bin/bash\n").unwrap();
    t
}

fn reset(t: &T, args: &[&str], stdin: &[u8], d: &FakeDoor) -> crate::Outcome {
    run_with(&t.ctx, args, stdin, d, NOW)
}

const ARGS: [&str; 2] = ["reset-owner-password", "rosa"];

fn sent_last(seen: &Seen) -> Vec<u8> {
    seen.sent.borrow().last().cloned().expect("a request")
}

/// A person's own login, through sudo, outside the agents: one request on
/// the daemon's socket, after its listener proved to be the daemon's main
/// process and wrote the greeting; the attestation is bound to the login,
/// fresh, 60 s; the audit line never holds the password.
#[test]
fn a_person_outside_the_agents_resets_through_the_daemon_socket() {
    let t = person_box();
    let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
    let o = reset(&t, &ARGS, b"correct-horse-9\n", &d);
    ok(&o);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("Password reset for owner login rosa") && out.contains("temporary"), "{out}");
    assert_eq!(seen.path.borrow().clone(), Some(t.p("/home/k2/.k2/owner-reset.sock")));
    assert_eq!(seen.sent.borrow().len(), 1, "one request");
    let first = sent_last(&seen);
    let req: Request = serde_json::from_slice(first.strip_suffix(b"\n").expect("one line")).expect("request");
    assert_eq!(req.password, "correct-horse-9", "the trailing newline is dropped");
    let a = &req.attestation;
    assert_eq!((a.login.as_str(), a.caller_uid, a.caller_pid), ("rosa", 0, PERSON_SHELL as u32));
    assert_eq!((a.issued_at, a.expires_at), (NOW, NOW + TTL_SECS));
    assert_eq!(a.caller_cgroup, PERSON_CG);
    assert!(k2_root_proto::owner_reset::nonce_ok(&a.nonce), "{}", a.nonce);
    assert_eq!(k2_root_proto::owner_reset::check_attestation(a, NOW), Ok(()));
    let audit = t.audit.0.borrow().join("\n");
    assert!(audit.contains("\"verb\":\"reset-owner-password\"") && audit.contains("\"login\":\"rosa\"") && audit.contains("\"class\":\"root\""), "{audit}");
    assert!(!audit.contains("correct-horse-9"), "{audit}");
    // A root shell outside the agents is a person too.
    t.procs.0.borrow_mut().procs.get_mut(&PERSON_SHELL).unwrap().ruid = 0;
    ok(&reset(&t, &ARGS, b"correct-horse-9", &d));
    let second: Request = serde_json::from_slice(sent_last(&seen).strip_suffix(b"\n").unwrap()).unwrap();
    assert_ne!(second.attestation.nonce, a.nonce, "each run makes a new nonce");
}

/// The reset finds K5's own home (the folder is the daemon user's), and a
/// server on ~/.k2 keeps its socket whatever is beside it. The fake box's
/// daemon user is user 1001, mostly not the one running the test, whose
/// folders these are: then ~/.k5 is another user's and is never used.
#[test]
fn the_reset_finds_k5s_own_home() {
    // SAFETY: getuid has no preconditions.
    let ours = unsafe { libc::getuid() } == K2_UID;
    let goes_to = |make: &dyn Fn(&T)| {
        let t = person_box();
        std::fs::create_dir_all(t.p("/home/k2")).unwrap();
        make(&t);
        let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        ok(&reset(&t, &ARGS, b"correct-horse-9\n", &d));
        let p = seen.path.borrow().clone().expect("a socket");
        p.strip_prefix(t.p("/home/k2")).unwrap().to_str().unwrap().to_string()
    };
    let k5 = if ours { ".k5/owner-reset.sock" } else { ".k2/owner-reset.sock" };
    assert_eq!(goes_to(&|t| std::fs::create_dir(t.p("/home/k2/.k5")).unwrap()), k5);
    assert_eq!(goes_to(&|t| { std::fs::create_dir(t.p("/home/k2/.k5")).unwrap(); std::os::unix::fs::symlink(".k5", t.p("/home/k2/.k2")).unwrap(); }), k5);
    assert_eq!(goes_to(&|t| { std::fs::create_dir(t.p("/home/k2/.k2")).unwrap(); std::fs::create_dir(t.p("/home/k2/.k5")).unwrap(); }), ".k2/owner-reset.sock");
}

/// The daemon user through its own sudo rule for the helper (the default
/// fake box: the helper's parent is sudo, whose parent is the daemon or an
/// agent): refused before stdin is read or the socket is touched. Through
/// the binary's own entry too (`crate::run`): the root-only entry answers,
/// never the catalog's argv refusal.
#[test]
fn the_daemon_users_sudo_rule_never_reaches_it() {
    for as_agent in [false, true] {
        let t = box_root();
        cgroup(&t, &DAEMON_PID.to_string(), &format!("{UNIT}/daemon"));
        if as_agent {
            t.as_agent();
        }
        let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
        assert_eq!(o.code, exit::STATE, "{}", o.stderr);
        assert!(o.stderr.contains("server's own user"), "{}", o.stderr);
        assert!(!seen.connected.get(), "nothing reached the socket");
        assert!(t.audit.0.borrow().join("\n").contains("caller_is_daemon_user"));
    }
    let t = box_root();
    let o = t.call_in(&ARGS, b"correct-horse-9\n");
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("server's own user"), "{}", o.stderr);
    let audit = t.audit.0.borrow().join("\n");
    assert!(audit.contains("\"ns\":\"owner-reset\"") && audit.contains("caller_is_daemon_user"), "{audit}");
}

/// Root runs only root's code: the helper refuses when its own file or its
/// folder isn't root's, or is group/other writable.
#[test]
fn the_helper_runs_only_as_roots_own_file() {
    let mut t = person_box();
    t.ctx.root_uid = t.ctx.root_uid.wrapping_add(1);
    let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
    let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("isn't root's alone"), "{}", o.stderr);
    assert!(!seen.connected.get());
    for (path, mode) in [(HELPER_PATH, 0o775), ("/usr/local/libexec", 0o777)] {
        let t = person_box();
        std::fs::set_permissions(t.p(path), std::fs::Permissions::from_mode(mode)).unwrap();
        let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
        assert_eq!(o.code, exit::STATE, "{path}: {}", o.stderr);
        assert!(o.stderr.contains("isn't root's alone"), "{}", o.stderr);
        assert!(!seen.connected.get());
        assert!(t.audit.0.borrow().join("\n").contains("helper_not_roots"));
    }
}

/// Every process above the helper (not only the person's shell) and the
/// helper itself must be outside the agents' slice and the daemon's unit:
/// a root process an agent started is refused, whatever sudo did with its
/// session. Refused before stdin is read.
#[test]
fn any_ancestor_inside_the_agents_slice_or_the_daemon_unit_is_refused() {
    let unit_daemon = format!("{UNIT}/daemon");
    let cases: Vec<(String, &str)> = vec![
        (PERSON_SHELL.to_string(), AGENT_SCOPE),
        (PERSON_SHELL.to_string(), "/k2agents.slice/k2agents-fenced.slice/k2-agent-ws1:0123456789abcdef.scope/sub"),
        (PERSON_SHELL.to_string(), "/system.slice/k2-daemon.service/agents/a-ws1"),
        (PERSON_SHELL.to_string(), "/system.slice/k2-daemon.service/agents"),
        (PERSON_SHELL.to_string(), &unit_daemon),
        // sudo moved the session, but its parent was an agent's.
        (SSHD.to_string(), AGENT_SCOPE),
        (PERSON_SUDO.to_string(), AGENT_SCOPE),
        ("self".to_string(), AGENT_SCOPE),
    ];
    for (pid, cg) in cases {
        let t = person_box();
        cgroup(&t, &pid, cg);
        let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
        assert_eq!(o.code, exit::STATE, "{pid} in {cg}: {}", o.stderr);
        assert!(o.stderr.contains("not from an agent"), "{}", o.stderr);
        assert!(!seen.connected.get(), "{pid}: nothing reached the socket");
    }
    // A root shell an agent opened (uid 0, in the agent's scope).
    let t = person_box();
    t.procs.0.borrow_mut().procs.get_mut(&PERSON_SHELL).unwrap().ruid = 0;
    cgroup(&t, &PERSON_SHELL.to_string(), AGENT_SCOPE);
    let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
    assert_eq!(run_with(&t.ctx, &ARGS, NoRead, &d, NOW).code, exit::STATE);
    assert!(!seen.connected.get());
    // An unreadable cgroup anywhere above refuses too (never an allow).
    let t = person_box();
    std::fs::remove_file(t.p(&format!("/proc/{SSHD}/cgroup"))).unwrap();
    let (d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
    let o = run_with(&t.ctx, &ARGS, NoRead, &d, NOW);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(!seen.connected.get());
}

/// A socket whose listener isn't the daemon's main process, runs as
/// another user, or doesn't write the greeting (one of the daemon's other
/// sockets linked over the path): nothing is sent. A missing socket says
/// to restart the daemon.
#[test]
fn a_listener_that_isnt_the_reset_socket_gets_nothing() {
    for (peer, greeting) in [
        ((AGENT_PID, K2_UID), GREETING.to_vec()),
        ((DAEMON_PID, 0), GREETING.to_vec()),
        ((DAEMON_PID, K2_UID + 1), GREETING.to_vec()),
        ((DAEMON_PID, K2_UID), Vec::new()),
        ((DAEMON_PID, K2_UID), b"HTTP/1.1 400 Bad Req".to_vec()),
    ] {
        let t = person_box();
        let (d, seen) = door_with(peer, &greeting, ok_reply());
        let o = reset(&t, &ARGS, b"correct-horse-9\n", &d);
        assert_eq!(o.code, exit::STATE, "{peer:?}: {}", o.stderr);
        assert!(o.stderr.contains("Nothing was sent"), "{}", o.stderr);
        assert!(seen.connected.get() && seen.sent.borrow().is_empty(), "{peer:?}");
    }
    for kind in [io::ErrorKind::NotFound, io::ErrorKind::ConnectionRefused] {
        let t = person_box();
        let (mut d, seen) = door((DAEMON_PID, K2_UID), ok_reply());
        d.connect_error = Some(kind);
        let o = reset(&t, &ARGS, b"correct-horse-9\n", &d);
        assert_eq!(o.code, exit::STATE);
        assert!(o.stderr.contains("restart the daemon (systemctl restart k2-daemon.service)"), "{}", o.stderr);
        assert!(seen.sent.borrow().is_empty());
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
        &["reset-owner-password", "rosa", "correct-horse-9"][..],
        &["reset-owner-password", "rosa", "--password", "x"],
        &["reset-owner-password", "--password=x"],
        &["reset-owner-password"],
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
    assert!(catalog().iter().all(|v| v.argv().first().map(String::as_str) != Some("reset-owner-password")));
}

/// `helper version` announces the namespace at protocol 24.
#[test]
fn version_announces_ownerreset_at_protocol_24() {
    let t = box_root();
    let o = t.call(&["helper", "version"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["protocol"], 26, "{v}");
    assert_eq!(v["namespaces"]["ownerreset"], true, "{v}");
    assert_eq!(k2_root_proto::version::OWNER_RESET_MIN_PROTOCOL, 24);
    assert!(crate::BUILD_MARKER.contains(" proto=26 "), "{}", crate::BUILD_MARKER);
}
