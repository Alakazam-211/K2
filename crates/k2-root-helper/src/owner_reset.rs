//! The root owner reset (protocol 24, `namespaces.ownerreset`,
//! [`k2_root_proto::owner_reset`]): `owner-reset password <login>`, a
//! person's root shell setting a new password for one of the server's
//! Owner logins when no Owner can sign in.
//!
//! Not a catalog verb. [`crate::run`] checks for it before
//! [`k2_root_proto::verbs::Verb::parse`], so no class in the catalog (and
//! so not the daemon's own sudo rule for this helper) reaches it, and it
//! reads stdin itself. In order:
//!
//! 1. the argv is exactly `owner-reset password <login>`;
//! 2. the helper runs as root, and the first process above it that isn't
//!    `sudo` runs with real uid 0 (a person's root shell, or the `k2` CLI
//!    run with `sudo`); a process of the daemon user that uses its sudo
//!    rule for the helper is refused here;
//! 3. that caller's cgroup and the helper's own are outside the agents'
//!    slice and the daemon's own unit (`cgroup_outside_agents`): a root
//!    process an agent started is refused, whatever sudo rule it used;
//! 4. the new password: stdin only, at most
//!    [`k2_root_proto::owner_reset::PASSWORD_CAP`] bytes, one line;
//! 5. the socket in the daemon user's K2 home: before anything is sent,
//!    its listener (`SO_PEERCRED`) must be the daemon unit's main process,
//!    running as the daemon user. Then one request: the attestation (a
//!    fresh nonce, this login, 60 s) and the password. Every copy of the
//!    password is wiped once sent.
//!
//! One audit line names the login, the caller and the outcome, never the
//! password.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use k2_root_proto::owner_reset::{
    cgroup_outside_agents, daemon_unit_of, home_of, parse_argv, socket_in_home, Attestation, Reply, Request, PASSWORD_CAP, REPLY_CAP, TTL_SECS,
    WIRE_V,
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

/// The entry [`crate::run`] takes for `owner-reset …`.
pub fn run(ctx: &Ctx, args: &[&str], stdin: impl Read) -> Outcome {
    run_with(ctx, args, stdin, &RealDoor, now_secs())
}

const USAGE: &str = "owner-reset: usage: owner-reset password <login>, the new password on stdin";

/// [`run`] with the socket and the clock given (tests).
pub fn run_with(ctx: &Ctx, args: &[&str], stdin: impl Read, door: &dyn Door, now: u64) -> Outcome {
    let mut line = json!({ "ns": "owner-reset", "verb": "password", "class": "root" });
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

/// The password from stdin: at most the cap, one line (one trailing `\n`
/// or `\r\n` dropped), not empty, UTF-8. The buffer is wiped on every
/// refusal.
fn read_password(mut stdin: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut buf = Vec::with_capacity(PASSWORD_CAP + 1);
    if (&mut stdin).take(PASSWORD_CAP as u64 + 1).read_to_end(&mut buf).is_err() {
        wipe(&mut buf);
        return Err("owner-reset: stdin can't be read");
    }
    let bad = |buf: &mut Vec<u8>, why: &'static str| {
        wipe(buf);
        Err(why)
    };
    if buf.len() > PASSWORD_CAP {
        return bad(&mut buf, "owner-reset: the password on stdin is longer than 1024 bytes");
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
    }
    if buf.is_empty() {
        return bad(&mut buf, "owner-reset: no password on stdin (it is read from stdin only, never argv or the environment)");
    }
    if buf.iter().any(|b| matches!(b, b'\n' | b'\r' | 0)) {
        return bad(&mut buf, "owner-reset: the password is one line on stdin");
    }
    if std::str::from_utf8(&buf).is_err() {
        return bad(&mut buf, "owner-reset: the password on stdin is not UTF-8");
    }
    Ok(buf)
}

fn reset(ctx: &Ctx, args: &[&str], stdin: impl Read, door: &dyn Door, now: u64, line: &mut serde_json::Value) -> Outcome {
    // 1. The argv.
    let Some(login) = parse_argv(args) else {
        return refuse(exit::ARGV, USAGE);
    };
    line["login"] = json!(login);
    // 2. Root, called by root (never the daemon user's sudo rule).
    if ctx.euid != 0 {
        return refuse(exit::STATE, "owner-reset: run it as root (the CLI's users reset-owner-password, run with sudo)");
    }
    let who = crate::caller::identify(ctx, false);
    line["callerPid"] = json!(who.pid);
    line["callerUid"] = json!(who.uid);
    if who.uid != Some(ctx.root_uid) {
        line["refused"] = json!("caller_not_root");
        return refuse(
            exit::STATE,
            "owner-reset refused: the program that runs the helper must itself run as root (the CLI's users reset-owner-password, run with sudo); a sudo rule for the helper alone is not enough",
        );
    }
    let Some(held) = ctx.procs.hold(who.pid) else {
        line["refused"] = json!("caller_gone");
        return refuse(exit::STATE, "owner-reset refused: the calling process can't be held");
    };
    // 3. Outside the agents: the caller's cgroup and the helper's own.
    let daemons = match crate::caller::load_daemons(ctx) {
        Ok(d) => d,
        Err(e) => return refuse(exit::STATE, format!("owner-reset refused: {e}")),
    };
    let [d] = daemons.as_slice() else {
        return refuse(exit::STATE, "owner-reset refused: this box runs more than one daemon (daemon.toml); a reset names one, which this helper doesn't yet");
    };
    let Some(main) = crate::caller::main_pid(ctx, d) else {
        return refuse(exit::STATE, "owner-reset refused: the server's daemon isn't running (start it, then run this again)");
    };
    let Some(unit) = read_cgroup(ctx, &main.to_string()).as_deref().and_then(daemon_unit_of) else {
        return refuse(exit::STATE, "owner-reset refused: the server's daemon's unit can't be read from its cgroup");
    };
    let (Some(caller_cg), Some(own_cg)) = (read_cgroup(ctx, &who.pid.to_string()), read_cgroup(ctx, "self")) else {
        line["refused"] = json!("cgroup_unreadable");
        return refuse(exit::STATE, "owner-reset refused: the caller's cgroup can't be read");
    };
    line["callerCgroup"] = json!(caller_cg);
    for cg in [&caller_cg, &own_cg] {
        if let Err(why) = cgroup_outside_agents(cg, Some(unit.as_str())) {
            line["refused"] = json!("agents");
            return refuse(
                exit::STATE,
                format!("owner-reset refused: {why}. Run it from your own root shell (SSH or the console), not from an agent or a terminal the daemon opened."),
            );
        }
    }
    if !held.alive() {
        line["refused"] = json!("caller_gone");
        return refuse(exit::STATE, "owner-reset refused: the calling process ended while it was checked");
    }
    // 4. The password, stdin only.
    let mut password = match read_password(stdin) {
        Ok(p) => p,
        Err(why) => return refuse(exit::ARGV, why),
    };
    // 5. The daemon's socket, its listener checked before a byte is sent.
    let sent = send(ctx, d, main, login, &who, &caller_cg, &password, door, now, line);
    wipe(&mut password);
    sent
}

#[allow(clippy::too_many_arguments)]
fn send(
    ctx: &Ctx,
    d: &crate::caller::DaemonEntry,
    main: i32,
    login: &str,
    who: &crate::caller::Caller,
    caller_cg: &str,
    password: &[u8],
    door: &dyn Door,
    now: u64,
    line: &mut serde_json::Value,
) -> Outcome {
    let Some(daemon_uid) = ctx.procs.uid_of_user(&d.user) else {
        return refuse(exit::STATE, "owner-reset refused: the daemon user is unknown");
    };
    let passwd = std::fs::read(ctx.p("/etc/passwd")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let Some(home) = home_of(&passwd, &d.user) else {
        return refuse(exit::STATE, "owner-reset refused: the daemon user's home isn't in /etc/passwd");
    };
    let sock = socket_in_home(&home);
    let mut conn = match door.connect(&ctx.p(&sock)) {
        Ok(c) => c,
        Err(_) => {
            return refuse(
                exit::STATE,
                "owner-reset: the server's daemon doesn't take an owner reset (is it running, and as new as this helper?); nothing was sent",
            )
        }
    };
    match conn.peer() {
        Ok((pid, uid)) if pid == main && uid == daemon_uid => {}
        _ => {
            line["refused"] = json!("socket_not_the_daemon");
            return refuse(exit::STATE, "owner-reset refused: the reset socket isn't the server's daemon's own; nothing was sent");
        }
    }
    let mut nonce = [0u8; 32];
    if ctx.rand.fill(&mut nonce).is_err() {
        return refuse(exit::IO, "owner-reset: no random bytes");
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
        Err(_) => return refuse(exit::IO, "owner-reset: the server's daemon didn't answer; list the users to see whether it took the reset"),
    };
    let Ok(reply) = serde_json::from_slice::<Reply>(&answer) else {
        return refuse(exit::IO, "owner-reset: the server's daemon's answer can't be read");
    };
    line["outcome"] = json!(if reply.ok { "ok".to_string() } else { reply.code.clone().unwrap_or_default() });
    if !reply.ok {
        return refuse(exit::STATE, format!("owner-reset refused by the server's daemon: {}", reply.hint.as_deref().unwrap_or("no reason given")));
    }
    let shown = json!({
        "ok": true,
        "login": reply.login,
        "mustChangePassword": reply.must_change_password,
        "sessionsEnded": reply.sessions_ended,
    });
    Outcome { code: exit::OK, stdout: format!("{shown}\n").into_bytes(), stderr: String::new() }
}
