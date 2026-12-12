//! The root owner reset (protocol 24, `namespaces.ownerreset`,
//! [`k2_root_proto::owner_reset`]): a person on the server runs
//! `sudo /usr/local/libexec/k2-root-helper reset-owner-password <login>`
//! to set a new password for one of its Owner logins when no Owner can
//! sign in.
//!
//! Not a catalog verb. [`crate::run`] checks for it before
//! [`k2_root_proto::verbs::Verb::parse`], so no class in the catalog (and
//! so not the daemon's own sudo rule for this helper) reaches it, and it
//! reads stdin itself. In order:
//!
//! 1. the argv is exactly `reset-owner-password <login>`;
//! 2. the helper runs as root, and its own file and folder are root's and
//!    writable by no one else (root runs only root's code: never the
//!    server user's `k2` CLI, which an agent could have changed);
//! 3. the first process above it that isn't `sudo` (the person's shell)
//!    is not the daemon user: an agent using the daemon's sudo rule for
//!    the helper is refused;
//! 4. every process above it up to pid 1, and the helper itself, is
//!    outside the agents' slice and the daemon's own unit
//!    (`cgroup_outside_agents`): a root process an agent started is
//!    refused, whatever sudo rule it used;
//! 5. the new password: stdin only, at most
//!    [`k2_root_proto::owner_reset::PASSWORD_CAP`] bytes, one line (on a
//!    terminal the helper asks twice itself, nothing echoed);
//! 6. the socket in the daemon user's K2 home: before anything is sent,
//!    its listener (`SO_PEERCRED`) must be the daemon unit's main process,
//!    running as the daemon user, and it must have written the daemon's
//!    greeting. Then one request: the attestation (a fresh nonce, this
//!    login, 60 s; not signed, see the protocol module) and the password.
//!    Every copy of the password is wiped once sent.
//!
//! One audit line names the login, the caller and the outcome, never the
//! password.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use k2_root_proto::owner_reset::{
    cgroup_outside_agents, daemon_unit_of, home_of, parse_argv, socket_in_home, Attestation, Reply, Request, GREETING, PASSWORD_CAP, REPLY_CAP,
    TTL_SECS, WIRE_V,
};
use k2_root_proto::verbs::exit;
use serde_json::json;

use crate::agents::cgroup_line;
use crate::creds::wipe;
use crate::ctx::Ctx;
use crate::Outcome;

/// The daemon's socket, as the helper reaches it (a fake in tests).
pub trait Door {
    fn connect(&self, path: &Path) -> io::Result<Box<dyn Conn>>;
}

/// One connection to the daemon's socket.
pub trait Conn {
    /// The listener's `(pid, uid)` (`SO_PEERCRED`).
    fn peer(&self) -> io::Result<(i32, u32)>;
    /// The first `len` bytes the listener writes (its greeting).
    fn greeting(&mut self, len: usize) -> io::Result<Vec<u8>>;
    /// Send `req`, close the sending half, read the answer (at most `cap`).
    fn exchange(&mut self, req: &[u8], cap: usize) -> io::Result<Vec<u8>>;
}

/// The real socket.
pub struct RealDoor;

struct RealConn(std::os::unix::net::UnixStream);

impl Door for RealDoor {
    fn connect(&self, path: &Path) -> io::Result<Box<dyn Conn>> {
        let s = std::os::unix::net::UnixStream::connect(path)?;
        // The daemon hashes the password (argon2) before it answers.
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
        s.set_write_timeout(Some(Duration::from_secs(10)))?;
        Ok(Box::new(RealConn(s)))
    }
}

impl Conn for RealConn {
    #[cfg(target_os = "linux")]
    fn peer(&self) -> io::Result<(i32, u32)> {
        use std::os::fd::AsRawFd;
        let mut c = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: a valid fd and a sized out-param.
        let rc = unsafe { libc::getsockopt(self.0.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut c as *mut _ as *mut libc::c_void, &mut len) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((c.pid, c.uid))
    }
    #[cfg(not(target_os = "linux"))]
    fn peer(&self) -> io::Result<(i32, u32)> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "SO_PEERCRED is Linux only"))
    }
    fn greeting(&mut self, len: usize) -> io::Result<Vec<u8>> {
        self.0.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut buf = vec![0u8; len];
        self.0.read_exact(&mut buf)?;
        self.0.set_read_timeout(Some(Duration::from_secs(30)))?;
        Ok(buf)
    }
    fn exchange(&mut self, req: &[u8], cap: usize) -> io::Result<Vec<u8>> {
        self.0.write_all(req)?;
        self.0.shutdown(std::net::Shutdown::Write)?;
        let mut out = Vec::new();
        (&mut self.0).take(cap as u64 + 1).read_to_end(&mut out)?;
        if out.len() > cap {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "answer too large"));
        }
        Ok(out)
    }
}

/// `helper version`'s `namespaces.ownerreset`.
pub fn announces() -> bool {
    true
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The entry [`crate::run`] takes for `reset-owner-password …`. On a
/// terminal the password is asked for (twice, not echoed) only once every
/// check before it has passed.
pub fn run(ctx: &Ctx, args: &[&str], stdin: impl Read) -> Outcome {
    // SAFETY: isatty has no preconditions.
    if unsafe { libc::isatty(0) } == 1 {
        let login = parse_argv(args).unwrap_or("").to_string();
        run_with(ctx, args, TtyPrompt { login, done: None }, &RealDoor, now_secs())
    } else {
        run_with(ctx, args, stdin, &RealDoor, now_secs())
    }
}

const USAGE: &str = "usage: sudo /usr/local/libexec/k2-root-helper reset-owner-password <login> (the new password is asked for, or read from stdin)";

/// [`run`] with the socket and the clock given (tests).
pub fn run_with(ctx: &Ctx, args: &[&str], stdin: impl Read, door: &dyn Door, now: u64) -> Outcome {
    let mut line = json!({ "ns": "owner-reset", "verb": "reset-owner-password", "class": "root" });
    let out = reset(ctx, args, stdin, door, now, &mut line);
    line["code"] = json!(out.code);
    ctx.audit.line(&line.to_string());
    out
}

fn refuse(code: i32, msg: impl Into<String>) -> Outcome {
    Outcome { code, stdout: Vec::new(), stderr: msg.into() }
}

fn read_cgroup(ctx: &Ctx, pid: &str) -> Option<String> {
    std::fs::read(ctx.p(&format!("/proc/{pid}/cgroup"))).ok().and_then(|b| cgroup_line(&String::from_utf8_lossy(&b)))
}

/// The helper's own file and its folder: owned by root (`ctx.root_uid`)
/// and writable by no one else. Root runs only root's code.
fn own_binary_is_roots(ctx: &Ctx) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let exe = &ctx.self_exe;
    let dir = exe.parent().ok_or("the helper's folder can't be read")?;
    for p in [exe.as_path(), dir] {
        let m = std::fs::symlink_metadata(p).map_err(|_| format!("{} can't be read", p.display()))?;
        if m.file_type().is_symlink() || m.uid() != ctx.root_uid || m.mode() & 0o022 != 0 {
            return Err(format!("{} isn't root's alone (owner, or group/other write)", p.display()));
        }
    }
    Ok(())
}

/// Every process above the helper, from its parent up to (not counting)
/// pid 1, at most 64 steps.
fn ancestors(ctx: &Ctx) -> Vec<i32> {
    let mut out = Vec::new();
    let mut p = ctx.procs.parent_pid();
    for _ in 0..64 {
        if p <= 1 {
            break;
        }
        out.push(p);
        match ctx.procs.ppid_of(p) {
            Some(pp) if pp != p => p = pp,
            _ => break,
        }
    }
    out
}

/// The password from stdin: at most the cap, one line (one trailing `\n`
/// or `\r\n` dropped), not empty, UTF-8. The buffer is wiped on every
/// refusal.
fn read_password(mut stdin: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut buf = Vec::with_capacity(PASSWORD_CAP + 1);
    if (&mut stdin).take(PASSWORD_CAP as u64 + 1).read_to_end(&mut buf).is_err() {
        wipe(&mut buf);
        return Err("reset-owner-password: no password was read");
    }
    let bad = |buf: &mut Vec<u8>, why: &'static str| {
        wipe(buf);
        Err(why)
    };
    if buf.len() > PASSWORD_CAP {
        return bad(&mut buf, "reset-owner-password: the password on stdin is longer than 1024 bytes");
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
    }
    if buf.is_empty() {
        return bad(&mut buf, "reset-owner-password: no password (it is asked for, or read from stdin; never argv or the environment)");
    }
    if buf.iter().any(|b| matches!(b, b'\n' | b'\r' | 0)) {
        return bad(&mut buf, "reset-owner-password: the password is one line");
    }
    if std::str::from_utf8(&buf).is_err() {
        return bad(&mut buf, "reset-owner-password: the password is not UTF-8");
    }
    Ok(buf)
}

fn reset(ctx: &Ctx, args: &[&str], stdin: impl Read, door: &dyn Door, now: u64, line: &mut serde_json::Value) -> Outcome {
    // 1. The argv.
    let Some(login) = parse_argv(args) else {
        return refuse(exit::ARGV, USAGE);
    };
    line["login"] = json!(login);
    // 2. Root, running root's own file.
    if ctx.euid != 0 {
        return refuse(exit::STATE, format!("reset-owner-password: run it with sudo ({USAGE})"));
    }
    if let Err(why) = own_binary_is_roots(ctx) {
        line["refused"] = json!("helper_not_roots");
        return refuse(exit::STATE, format!("reset-owner-password refused: {why}; reinstall the root helper"));
    }
    // 3. Not the daemon user.
    let daemons = match crate::caller::load_daemons(ctx) {
        Ok(d) => d,
        Err(e) => return refuse(exit::STATE, format!("reset-owner-password refused: {e}")),
    };
    let [d] = daemons.as_slice() else {
        return refuse(exit::STATE, "reset-owner-password refused: this box runs more than one daemon (daemon.toml); a reset names one, which this helper doesn't yet");
    };
    let Some(daemon_uid) = ctx.procs.uid_of_user(&d.user) else {
        return refuse(exit::STATE, "reset-owner-password refused: the daemon user is unknown");
    };
    let who = crate::caller::identify(ctx, false);
    line["callerPid"] = json!(who.pid);
    line["callerUid"] = json!(who.uid);
    if who.uid.is_none() || who.uid == Some(daemon_uid) {
        line["refused"] = json!("caller_is_daemon_user");
        return refuse(
            exit::STATE,
            "reset-owner-password refused: it was asked for by the server's own user (agents run as it); run it from your own login, with sudo",
        );
    }
    let Some(held) = ctx.procs.hold(who.pid) else {
        line["refused"] = json!("caller_gone");
        return refuse(exit::STATE, "reset-owner-password refused: the calling process can't be held");
    };
    // 4. Outside the agents: every process above, and the helper itself.
    let Some(main) = crate::caller::main_pid(ctx, d) else {
        return refuse(exit::STATE, "reset-owner-password refused: the server's daemon isn't running (start it, then run this again)");
    };
    let Some(unit) = read_cgroup(ctx, &main.to_string()).as_deref().and_then(daemon_unit_of) else {
        return refuse(exit::STATE, "reset-owner-password refused: the daemon's unit can't be read from its cgroup");
    };
    let mut caller_cg = String::new();
    let mut checked = vec!["self".to_string()];
    checked.extend(ancestors(ctx).iter().map(i32::to_string));
    for pid in &checked {
        let Some(cg) = read_cgroup(ctx, pid) else {
            line["refused"] = json!("cgroup_unreadable");
            return refuse(exit::STATE, "reset-owner-password refused: a calling process's cgroup can't be read");
        };
        if let Err(why) = cgroup_outside_agents(&cg, Some(unit.as_str())) {
            line["refused"] = json!("agents");
            line["agentsAncestor"] = json!(pid);
            return refuse(
                exit::STATE,
                format!("reset-owner-password refused: {why}. Run it from your own shell (SSH or the console), not from an agent or a terminal the daemon opened."),
            );
        }
        if *pid == who.pid.to_string() {
            caller_cg = cg;
        }
    }
    if caller_cg.is_empty() || !held.alive() {
        line["refused"] = json!("caller_gone");
        return refuse(exit::STATE, "reset-owner-password refused: the calling process ended while it was checked");
    }
    line["callerCgroup"] = json!(caller_cg);
    // 5. The password, stdin only (or asked for on the terminal).
    let mut password = match read_password(stdin) {
        Ok(p) => p,
        Err(why) => return refuse(exit::ARGV, why),
    };
    // 6. The daemon's socket: its listener and its greeting checked
    //    before a byte is sent.
    let sent = send(ctx, d, daemon_uid, main, &unit, login, &who, &caller_cg, &password, door, now, line);
    wipe(&mut password);
    sent
}

#[allow(clippy::too_many_arguments)]
fn send(
    ctx: &Ctx,
    d: &crate::caller::DaemonEntry,
    daemon_uid: u32,
    main: i32,
    unit: &str,
    login: &str,
    who: &crate::caller::Caller,
    caller_cg: &str,
    password: &[u8],
    door: &dyn Door,
    now: u64,
    line: &mut serde_json::Value,
) -> Outcome {
    let passwd = std::fs::read(ctx.p("/etc/passwd")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let Some(home) = home_of(&passwd, &d.user) else {
        return refuse(exit::STATE, "reset-owner-password refused: the daemon user's home isn't in /etc/passwd");
    };
    let sock = socket_in_home(&home, crate::server_home::name_in(ctx, &home, daemon_uid));
    let restart = format!("restart the daemon (systemctl restart {}), then run this again", unit.rsplit('/').next().unwrap_or("its unit"));
    let mut conn = match door.connect(&ctx.p(&sock)) {
        Ok(c) => c,
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
            line["refused"] = json!("socket_missing");
            return refuse(exit::STATE, format!("reset-owner-password: the daemon's reset socket ({sock}) is missing or dead: {restart}. Nothing was sent."));
        }
        Err(_) => return refuse(exit::STATE, format!("reset-owner-password: the daemon's reset socket can't be reached: {restart}. Nothing was sent.")),
    };
    match conn.peer() {
        Ok((pid, uid)) if pid == main && uid == daemon_uid => {}
        _ => {
            line["refused"] = json!("socket_not_the_daemon");
            return refuse(exit::STATE, format!("reset-owner-password refused: the reset socket isn't the daemon's own: {restart}. Nothing was sent."));
        }
    }
    match conn.greeting(GREETING.len()) {
        Ok(g) if g == GREETING => {}
        _ => {
            line["refused"] = json!("no_greeting");
            return refuse(exit::STATE, format!("reset-owner-password refused: the socket at the reset path isn't the reset socket: {restart}. Nothing was sent."));
        }
    }
    let mut nonce = [0u8; 32];
    if ctx.rand.fill(&mut nonce).is_err() {
        return refuse(exit::IO, "reset-owner-password: no random bytes");
    }
    let nonce: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    line["attestation"] = json!(&nonce[..8]);
    let attestation = Attestation {
        login: login.to_string(),
        nonce,
        issued_at: now,
        expires_at: now + TTL_SECS,
        caller_pid: who.pid as u32,
        caller_uid: 0,
        caller_cgroup: caller_cg.to_string(),
    };
    // The password went through read_password's UTF-8 check.
    let mut req = Request { v: WIRE_V, attestation, password: String::from_utf8_lossy(password).into_owned() };
    let mut bytes = serde_json::to_vec(&req).unwrap_or_default();
    // SAFETY: zeroes in place; the String stays valid UTF-8.
    wipe(unsafe { req.password.as_bytes_mut() });
    bytes.push(b'\n');
    let answer = conn.exchange(&bytes, REPLY_CAP);
    wipe(&mut bytes);
    let answer = match answer {
        Ok(a) => a,
        Err(_) => return refuse(exit::IO, "reset-owner-password: the daemon didn't answer; list the users to see whether it took the reset"),
    };
    let Ok(reply) = serde_json::from_slice::<Reply>(&answer) else {
        return refuse(exit::IO, "reset-owner-password: the daemon's answer can't be read");
    };
    line["outcome"] = json!(if reply.ok { "ok".to_string() } else { reply.code.clone().unwrap_or_default() });
    if !reply.ok {
        return refuse(exit::STATE, format!("reset-owner-password refused by the daemon: {}", reply.hint.as_deref().unwrap_or("no reason given")));
    }
    let n = reply.sessions_ended.unwrap_or(0);
    let shown = format!(
        "Password reset for owner login {login}. It is temporary: {login} chooses a new one at the next sign-in. Signed out everywhere ({n} sessions and paired phones). {login} sees a notice in the app and on a paired phone.\n"
    );
    Outcome { code: exit::OK, stdout: shown.into_bytes(), stderr: String::new() }
}

/// The password from the terminal (fd 0): asked twice with echo off, on
/// the first read, which comes after every check before it.
struct TtyPrompt {
    login: String,
    done: Option<io::Cursor<Vec<u8>>>,
}

impl TtyPrompt {
    fn ask(prompt: &str) -> io::Result<Vec<u8>> {
        let mut err = io::stderr();
        let _ = err.write_all(prompt.as_bytes());
        let _ = err.flush();
        // SAFETY: termios is plain data; tcgetattr fills it for fd 0.
        let mut old: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(0, &mut old) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut quiet = old;
        quiet.c_lflag &= !libc::ECHO;
        // SAFETY: a valid termios for fd 0.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &quiet) };
        let mut line = Vec::new();
        let mut b = [0u8; 1];
        let res = loop {
            // SAFETY: one byte into a valid buffer.
            let n = unsafe { libc::read(0, b.as_mut_ptr() as *mut libc::c_void, 1) };
            if n < 0 {
                break Err(io::Error::last_os_error());
            }
            if n == 0 || b[0] == b'\n' || line.len() > PASSWORD_CAP {
                break Ok(());
            }
            line.push(b[0]);
        };
        // SAFETY: puts back what tcgetattr read.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &old) };
        let _ = err.write_all(b"\n");
        res.map(|()| line)
    }
}

impl Read for TtyPrompt {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.done.is_none() {
            let mut a = Self::ask(&format!("New password for owner login {}: ", self.login))?;
            let mut b = Self::ask("The same password again: ")?;
            let same = a == b;
            wipe(&mut b);
            if !same {
                wipe(&mut a);
                a = Vec::new();
                let _ = io::stderr().write_all(b"The two passwords are not the same.\n");
            }
            self.done = Some(io::Cursor::new(a));
        }
        self.done.as_mut().map(|c| c.read(buf)).unwrap_or(Ok(0))
    }
}

impl Drop for TtyPrompt {
    fn drop(&mut self) {
        if let Some(c) = self.done.as_mut() {
            wipe(c.get_mut());
        }
    }
}
