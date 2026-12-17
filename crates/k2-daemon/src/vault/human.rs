//! The vault socket `~/.k2/vault.sock` and the person check (VS2).
//!
//! The socket serves people only. Every route refuses, with one fixed 403
//! and a hint (an audit row names the reason's category, never shown to
//! the caller), a peer that:
//! - isn't this user, or can't be pinned and read (the kernel's facts only);
//! - runs with `NoNewPrivs: 1` (the folder fence always sets it; a person's
//!   shell, the desktop app and the `k2` CLI don't), unless the daemon
//!   itself runs with it (a sandboxed unit or a CI job: then it tells nothing
//!   apart; see below);
//! - is in an agent's cgroup or scope, or the agents' shared leaf;
//! - has the daemon or k2-ptyd among its ancestors (or a `k2-ptyd` copy),
//!   or runs in the daemon's own unit;
//! - carries a K2 session's variables (a refusal only: their absence proves
//!   nothing).
//!
//! What the caller sends never makes it a person: the `X-K2-Tty` header can
//! only narrow the terminal channel (`Channel::Tty`), which also needs the
//! peer to have a controlling terminal (the kernel's word).
//!
//! The facts are read for the process that connected: through a pidfd
//! (`SO_PEERPIDFD`; `pidfd_open` only where the kernel has no
//! `SO_PEERPIDFD`) checked still alive after the reads, and a start time no
//! later than the connection's (a reused process number starts later).
//! Anything that can't be read refuses.
//!
//! Where it holds: for folder-fenced agents on Linux where the Unix-socket
//! block enforces. It does not hold for an agent without the fence, for any
//! agent on macOS, or for a fenced agent on a server where the block can't
//! run or only records: such an agent can start a program outside K2 that
//! the socket takes for you. Steps that need the vault confirm still need
//! the person to approve them.
//!
//! A daemon that runs with `NoNewPrivs: 1` itself relies on agent identity
//! (each agent's cgroup or scope) to tell agents apart. Without identity it
//! serves no step only a person may take ([`Person::person_steps`]), and the
//! layout status shows it in red.

#[cfg(unix)]
use std::collections::HashMap;
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(unix)]
use tokio::net::UnixStream;

#[cfg(unix)]
use super::actor::{Channel, VaultCaller};
use k2_core::product_name;

pub const SOCKET_NAME: &str = "vault.sock";
#[cfg(unix)]
const MAX_HEAD: usize = 16 * 1024;
#[cfg(unix)]
const MAX_BODY: usize = 256 * 1024;

/// Env names that mark a K2 session (passport sockets and tokens).
const K2_SESSION_MARKERS: &[&str] = &["K2_HOOK_SOCK=", "K2_HOOK_TOKEN=", "K2SO_HOOK_SOCK=", "K2SO_HOOK_TOKEN=", "K2_CELL=", k2_core::agent_fence::ENV_SPEC];

/// The one answer every refused peer gets, whatever the reason.
pub const REFUSED_STATUS: &str = "403 Forbidden";
pub const REFUSED_BODY: &str = concat!(
    r#"{"error":{"code":"forbidden","hint":"this program was started by "#,
    product_name!(),
    r#" or runs sandboxed; open a terminal outside "#,
    product_name!(),
    r#""}}"#
);

pub fn socket_path(home: &Path) -> PathBuf {
    home.join(SOCKET_NAME)
}

/// Why a peer is or isn't a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerVerdict {
    pub person: bool,
    pub reason: &'static str,
}

fn verdict(person: bool, reason: &'static str) -> PeerVerdict {
    PeerVerdict { person, reason }
}

/// Why the vault socket refused a peer: a category for the audit row and
/// the daemon's log, never sent to the peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Its process couldn't be pinned or read.
    Unidentified,
    /// Another user.
    OtherUser,
    /// Its process ended, or its number was reused, while it was checked.
    Changed,
    /// `NoNewPrivs: 1` (the folder fence sets it).
    NoNewPrivs,
    /// In an agent's cgroup or scope, or the agents' shared leaf.
    AgentCgroup,
    /// The daemon or k2-ptyd is an ancestor.
    InsideK2,
    /// In the daemon's own cgroup.
    DaemonCgroup,
    /// Carries a K2 session's variables.
    SessionEnv,
}

impl Refusal {
    pub fn category(self) -> &'static str {
        match self {
            Refusal::Unidentified => "unidentified",
            Refusal::OtherUser => "other_user",
            Refusal::Changed => "process_changed",
            Refusal::NoNewPrivs => "no_new_privs",
            Refusal::AgentCgroup => "agent_cgroup",
            Refusal::InsideK2 => "inside_k2",
            Refusal::DaemonCgroup => "daemon_cgroup",
            Refusal::SessionEnv => "session_env",
        }
    }
}

/// The kernel's facts about a peer, read once ([`peer_facts`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerFacts {
    pub pid: u32,
    /// The socket's peer is this daemon's user.
    pub same_user: bool,
    /// The process read is the one that connected (alive through the
    /// reads, started no later than the connection).
    pub same_process: bool,
    /// `NoNewPrivs` from `/proc/<pid>/status` (Linux); `None` where the
    /// kernel has no such flag (macOS).
    pub no_new_privs: Option<bool>,
    /// pid → … → (not 1).
    pub ancestry: Vec<u32>,
    /// An ancestor runs a `k2-ptyd` copy.
    pub ptyd_ancestor: bool,
    pub env: Vec<String>,
    /// Its cgroup v2 path (Linux).
    pub cgroup: Option<String>,
    /// It has a controlling terminal.
    pub ctty: bool,
}

/// What the daemon compares a peer against.
#[derive(Debug, Clone, Default)]
pub struct Judge {
    /// The daemon's pid and k2-ptyd's.
    pub k2_pids: Vec<u32>,
    /// The daemon's own cgroup, and its unit's (the parent of a
    /// `.../daemon` leaf: a sibling of the daemon in its unit is refused).
    pub daemon_cgroup: Option<String>,
    /// The daemon itself runs with `NoNewPrivs: 1`.
    pub daemon_no_new_privs: bool,
    /// The agents' leaf (identity on), relative to the cgroup root.
    pub agents_rel: Option<String>,
    /// The daemon unit's old agents' leaf (scope mode).
    pub old_agents_rel: Option<String>,
}

/// The person check over a peer's facts: `Ok(())` for a person, else the
/// first reason it isn't. In record mode (0.47.1 walls) a peer refused only
/// for its agent scope is recorded and taken as before ([`judge_peer_in`]).
pub fn judge_peer(f: &PeerFacts, j: &Judge) -> Result<(), Refusal> {
    match judge_peer_in(f, j, k2_core::agent_walls::recording()) {
        Judged::Person => Ok(()),
        Judged::Recorded { ws } => {
            let _ = k2_core::agent_walls::record(k2_core::agent_walls::Seen { ws: &ws, kind: k2_core::agent_walls::Kind::VaultPerson, what: "the vault socket" });
            Ok(())
        }
        Judged::Refused(r) => Err(r),
    }
}

/// What [`judge_peer_in`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Judged {
    Person,
    /// Record mode: refused only because it is in an agent's scope (no
    /// session in its environment, not below K2): recorded for agent `ws`,
    /// taken as a person, as before record mode placed it in a scope.
    Recorded { ws: String },
    Refused(Refusal),
}

/// Pure: [`judge_peer`] with record mode passed in. Record mode refuses
/// nothing it didn't refuse before the scopes: the agent-scope reason gives
/// way to the checks after it, and only when those take the peer is it
/// recorded instead of refused. Off and enforce: as before.
pub fn judge_peer_in(f: &PeerFacts, j: &Judge, recording: bool) -> Judged {
    // Only an agent scope (what record mode places) gives way: a peer in an
    // older layout's agents' leaf was refused before record mode too.
    let scope = f.cgroup.as_deref().and_then(k2_core::agent_scope::classify_scope);
    match judge_peer_strict(f, j) {
        Err(Refusal::AgentCgroup) if recording && scope.is_some() => {
            let unit = j.daemon_cgroup.as_deref().map(daemon_unit);
            let v = judge_with(&j.k2_pids, f.ptyd_ancestor, &f.ancestry, &f.env, f.cgroup.as_deref(), unit);
            if !v.person {
                return Judged::Refused(match v.reason {
                    REASON_SESSION_ENV => Refusal::SessionEnv,
                    REASON_DAEMON_CGROUP => Refusal::DaemonCgroup,
                    _ => Refusal::InsideK2,
                });
            }
            Judged::Recorded { ws: scope.map(|c| c.0).unwrap_or_default() }
        }
        Err(r) => Judged::Refused(r),
        Ok(()) => Judged::Person,
    }
}

/// The person check as it enforces (off and enforce).
fn judge_peer_strict(f: &PeerFacts, j: &Judge) -> Result<(), Refusal> {
    if !f.same_user {
        return Err(Refusal::OtherUser);
    }
    if !f.same_process {
        return Err(Refusal::Changed);
    }
    if f.no_new_privs == Some(true) && !j.daemon_no_new_privs {
        return Err(Refusal::NoNewPrivs);
    }
    // A box with cgroup v2 (the daemon's own is read): the peer's too.
    if f.cgroup.is_none() && j.daemon_cgroup.is_some() {
        return Err(Refusal::Unidentified);
    }
    if let Some(cg) = f.cgroup.as_deref() {
        if in_agent_cgroup(cg, j) {
            return Err(Refusal::AgentCgroup);
        }
    }
    let unit = j.daemon_cgroup.as_deref().map(daemon_unit);
    let v = judge_with(&j.k2_pids, f.ptyd_ancestor, &f.ancestry, &f.env, f.cgroup.as_deref(), unit);
    if v.person {
        return Ok(());
    }
    Err(match v.reason {
        REASON_SESSION_ENV => Refusal::SessionEnv,
        REASON_DAEMON_CGROUP => Refusal::DaemonCgroup,
        _ => Refusal::InsideK2,
    })
}

/// The daemon's unit from its own cgroup: the parent of a `daemon` leaf
/// (`DelegateSubgroup=daemon`), else the cgroup itself.
pub fn daemon_unit(cg: &str) -> &str {
    match cg.trim_end_matches('/').rsplit_once('/') {
        Some((parent, "daemon")) if !parent.is_empty() => parent,
        _ => cg,
    }
}

/// The same process through every read: still alive (its pidfd, where
/// there is one), the same start time after the reads, and started no
/// later than the connection was accepted.
pub fn same_process(alive: bool, start: u64, start_after: Option<u64>, at: Option<u64>) -> bool {
    alive && start_after == Some(start) && at.is_some_and(|a| start <= a)
}

/// The terminal channel: the kernel says the peer has a controlling
/// terminal, and the CLI says its own stdin/stdout are one (the header
/// alone never makes it).
pub fn terminal_channel(ctty: bool, says_tty: bool) -> bool {
    ctty && says_tty
}

/// An agent's scope, an agent's cgroup (or its moved-aside survivors'),
/// or the agents' shared leaf, by the cgroup path alone.
pub fn in_agent_cgroup(cg: &str, j: &Judge) -> bool {
    use k2_core::agent_cgroup::{classify, PeerAgent};
    if k2_core::agent_scope::classify_scope(cg).is_some() {
        return true;
    }
    [j.agents_rel.as_deref(), j.old_agents_rel.as_deref()]
        .into_iter()
        .flatten()
        .any(|leaf| matches!(classify(leaf, cg), PeerAgent::Agent { .. } | PeerAgent::Leaf { .. }))
}

/// Pure part of the check, for tests: the peer's ancestry (pid → … → 1),
/// its environment, and (Linux) the two cgroup paths.
pub fn judge(daemon_pid: u32, ancestry: &[u32], env: &[String], peer_cgroup: Option<&str>, daemon_cgroup: Option<&str>) -> PeerVerdict {
    judge_with(&[daemon_pid], false, ancestry, env, peer_cgroup, daemon_cgroup)
}

const REASON_SESSION_ENV: &str = concat!("carries a ", product_name!(), " session (a ", product_name!(), " terminal or agent)");
const REASON_DAEMON_CGROUP: &str = concat!("runs in ", product_name!(), "'s own service group");

/// [`judge`] with every K2 process that can be an agent's ancestor.
///
/// k2-ptyd (PRD prd-k2-ptyd-v1 §8 S-10, P74, review V2): an agent hosted
/// by k2-ptyd is ptyd's child, not the daemon's — and after a daemon
/// restart its ancestry is agent → ptyd → launchd/init, with no daemon
/// pid at all. So `k2_pids` carries ptyd's pid next to the daemon's, and
/// `ptyd_ancestor` says an ancestor's executable is a `k2-ptyd` copy
/// (covers a ptyd this daemon hasn't connected to). Either one means
/// "inside K2": the person check never gets weaker on macOS, which has no
/// cgroup belt.
pub fn judge_with(
    k2_pids: &[u32],
    ptyd_ancestor: bool,
    ancestry: &[u32],
    env: &[String],
    peer_cgroup: Option<&str>,
    daemon_cgroup: Option<&str>,
) -> PeerVerdict {
    if ancestry.iter().any(|a| k2_pids.contains(a)) || ptyd_ancestor {
        return verdict(false, concat!("runs inside ", product_name!(), " (a ", product_name!(), " terminal or agent)"));
    }
    if env.iter().any(|e| K2_SESSION_MARKERS.iter().any(|m| e.starts_with(m))) {
        return verdict(false, REASON_SESSION_ENV);
    }
    if let (Some(p), Some(d)) = (peer_cgroup, daemon_cgroup) {
        let d = d.trim_end_matches('/');
        if !d.is_empty() && d != "/" && (p == d || p.starts_with(&format!("{d}/"))) {
            return verdict(false, REASON_DAEMON_CGROUP);
        }
    }
    verdict(true, concat!("a terminal outside ", product_name!()))
}

#[cfg(target_os = "linux")]
mod os {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    pub fn peer(fd: i32) -> Option<(u32, u32)> {
        let mut c = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: valid fd, sized out-param.
        let rc = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, &mut c as *mut _ as *mut libc::c_void, &mut len) };
        (rc == 0).then_some((c.pid as u32, c.uid))
    }

    pub fn parent(pid: u32) -> Option<u32> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // comm may contain spaces/parens: ppid is the 2nd field after ')'.
        let rest = &s[s.rfind(')')? + 1..];
        rest.split_whitespace().nth(1)?.parse().ok()
    }

    /// `None`: unreadable (refused by the caller).
    pub fn env(pid: u32) -> Option<Vec<String>> {
        std::fs::read(format!("/proc/{pid}/environ"))
            .ok()
            .map(|b| b.split(|&c| c == 0).filter(|x| !x.is_empty()).map(|x| String::from_utf8_lossy(x).into_owned()).collect())
    }

    pub fn cgroup(pid: &str) -> Option<String> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
        s.lines().find_map(|l| l.strip_prefix("0::").map(str::to_string))
    }

    /// `NoNewPrivs` of `pid` (`self` for the daemon).
    pub fn no_new_privs(pid: &str) -> Option<bool> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        s.lines().find_map(|l| l.strip_prefix("NoNewPrivs:")).map(|v| v.trim() == "1")
    }

    /// `(start time in clock ticks since boot, has a controlling terminal)`
    /// from `/proc/<pid>/stat` (fields 22 and 7).
    pub fn start_and_tty(pid: u32) -> Option<(u64, bool)> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let f: Vec<&str> = s[s.rfind(')')? + 1..].split_whitespace().collect();
        // After ')': state(3) ppid(4) pgrp(5) session(6) tty_nr(7) … starttime(22).
        let tty: i64 = f.get(4)?.parse().ok()?;
        let start: u64 = f.get(19)?.parse().ok()?;
        Some((start, tty != 0))
    }

    /// Now, in the clock ticks `/proc/<pid>/stat` counts start times in.
    pub fn now_ticks() -> Option<u64> {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: valid out-param.
        if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } != 0 {
            return None;
        }
        // SAFETY: no preconditions.
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if hz <= 0 {
            return None;
        }
        let hz = hz as u64;
        Some(ts.tv_sec as u64 * hz + ts.tv_nsec as u64 * hz / 1_000_000_000)
    }

    /// The connecting process, pinned: `SO_PEERPIDFD` (6.5+). Only where
    /// the kernel has no `SO_PEERPIDFD`: the peer pid and `pidfd_open`
    /// (5.3+), and only where it has no pidfds at all, the pid alone. Any
    /// other failure (the peer gone) refuses.
    pub fn pin(fd: i32) -> Option<(u32, u32, Option<OwnedFd>)> {
        let (cred_pid, uid) = peer(fd)?;
        const SO_PEERPIDFD: libc::c_int = 77;
        let mut pidfd: libc::c_int = -1;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: sized out-param on the caller's socket.
        let rc = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, SO_PEERPIDFD, &mut pidfd as *mut _ as *mut libc::c_void, &mut len) };
        if rc != 0 && !matches!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ENOPROTOOPT | libc::EINVAL)) {
            return None;
        }
        if rc == 0 && pidfd >= 0 {
            // SAFETY: the kernel handed us this fd.
            let pidfd = unsafe { OwnedFd::from_raw_fd(pidfd) };
            let pid = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", pidfd.as_raw_fd()))
                .ok()
                .and_then(|t| t.lines().find_map(|l| l.strip_prefix("Pid:")).and_then(|v| v.trim().parse::<i64>().ok()))
                .filter(|p| *p > 0)? as u32;
            return Some((pid, uid, Some(pidfd)));
        }
        if cred_pid == 0 {
            return None;
        }
        if rc == 0 {
            return None;
        }
        // SAFETY: plain syscall with integer arguments.
        let r = unsafe { libc::syscall(libc::SYS_pidfd_open, cred_pid as libc::c_int, 0u32) };
        if r < 0 {
            // No pidfds on this kernel: the pid alone (the start-time bound).
            return (std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSYS)).then_some((cred_pid, uid, None));
        }
        // SAFETY: the kernel handed us this fd.
        Some((cred_pid, uid, Some(unsafe { OwnedFd::from_raw_fd(r as i32) })))
    }

    /// The pinned process is still alive (so its number wasn't reused).
    pub fn alive(pidfd: &OwnedFd) -> bool {
        // SAFETY: signal 0 to a pidfd we own only checks liveness.
        unsafe { libc::syscall(libc::SYS_pidfd_send_signal, pidfd.as_raw_fd(), 0, std::ptr::null::<u8>(), 0u32) == 0 }
    }
}

#[cfg(target_os = "macos")]
mod os {
    /// `PROC_FLAG_CONTROLT` (`<sys/proc_info.h>`): it has a controlling terminal.
    const PROC_FLAG_CONTROLT: u32 = 0x20;

    pub fn peer(fd: i32) -> Option<(u32, u32)> {
        let mut pid: libc::pid_t = 0;
        let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        // SAFETY: valid fd, sized out-param. SOL_LOCAL = 0, LOCAL_PEERPID = 2.
        let rc = unsafe { libc::getsockopt(fd, 0, 0x002, &mut pid as *mut _ as *mut libc::c_void, &mut len) };
        if rc != 0 {
            return None;
        }
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        // SAFETY: valid fd.
        if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
            return None;
        }
        Some((pid as u32, uid))
    }

    fn info(pid: u32) -> Option<libc::proc_bsdinfo> {
        // SAFETY: a zeroed plain C struct.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: sized out-param.
        let n = unsafe {
            libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut libc::c_void, size)
        };
        (n == size).then_some(info)
    }

    pub fn parent(pid: u32) -> Option<u32> {
        info(pid).map(|i| i.pbi_ppid)
    }

    /// `(start time in microseconds since the epoch, has a controlling terminal)`.
    pub fn start_and_tty(pid: u32) -> Option<(u64, bool)> {
        let i = info(pid)?;
        Some((i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec, i.pbi_flags & PROC_FLAG_CONTROLT != 0 && i.e_tdev != u32::MAX))
    }

    /// Now, in [`start_and_tty`]'s unit.
    pub fn now_ticks() -> Option<u64> {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_micros() as u64)
    }

    pub fn env(pid: u32) -> Vec<String> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let mut size: libc::size_t = 0;
        // SAFETY: size query.
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 {
            return vec![];
        }
        let mut buf = vec![0u8; size];
        // SAFETY: buffer of `size` bytes.
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr() as *mut libc::c_void, &mut size, std::ptr::null_mut(), 0) } != 0 {
            return vec![];
        }
        buf.truncate(size);
        if buf.len() < 4 {
            return vec![];
        }
        let argc = i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]).max(0) as usize;
        // exec path, NUL padding, argv[argc], then env.
        let parts: Vec<&[u8]> = buf[4..].split(|&c| c == 0).filter(|p| !p.is_empty()).collect();
        parts.iter().skip(1 + argc).map(|p| String::from_utf8_lossy(p).into_owned()).collect()
    }

    pub fn cgroup(_pid: &str) -> Option<String> {
        None
    }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
mod os {
    pub fn peer(_fd: i32) -> Option<(u32, u32)> {
        None
    }
    pub fn parent(_pid: u32) -> Option<u32> {
        None
    }
    pub fn env(_pid: u32) -> Vec<String> {
        vec![]
    }
    pub fn cgroup(_pid: &str) -> Option<String> {
        None
    }
    pub fn start_and_tty(_pid: u32) -> Option<(u64, bool)> {
        None
    }
    pub fn now_ticks() -> Option<u64> {
        None
    }
}

/// pid → … (stops before 1).
#[cfg(unix)]
fn ancestry_of(pid: u32) -> Vec<u32> {
    let mut ancestry = vec![pid];
    let mut cur = pid;
    for _ in 0..64 {
        match os::parent(cur) {
            Some(p) if p > 1 && p != cur => {
                ancestry.push(p);
                cur = p;
            }
            _ => break,
        }
    }
    ancestry
}

/// The facts of the process on the other end of `fd`, read for the one
/// that connected; `at`: [`os::now_ticks`] taken when the connection was
/// accepted. `None`: it couldn't be pinned or read (refused).
#[cfg(target_os = "linux")]
pub fn peer_facts(fd: i32, at: Option<u64>) -> Option<PeerFacts> {
    let (pid, uid, pidfd) = os::pin(fd)?;
    let (start, ctty) = os::start_and_tty(pid)?;
    let no_new_privs = os::no_new_privs(&pid.to_string())?;
    let ancestry = ancestry_of(pid);
    let ptyd_ancestor = ancestry.iter().skip(1).any(|a| is_ptyd_exe(*a));
    let env = os::env(pid)?;
    let cgroup = os::cgroup(&pid.to_string());
    // The same process all through: still alive (its pidfd), and started no
    // later than the connection was accepted (a reused number starts later).
    let alive = pidfd.as_ref().is_none_or(os::alive);
    let start_after = os::start_and_tty(pid).map(|(s, _)| s);
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    Some(PeerFacts {
        pid,
        same_user: uid == me,
        same_process: same_process(alive, start, start_after, at),
        no_new_privs: Some(no_new_privs),
        ancestry,
        ptyd_ancestor,
        env,
        cgroup,
        ctty,
    })
}

/// macOS: no pidfd; the start time read before and after, no later than
/// the connection.
#[cfg(all(unix, not(target_os = "linux")))]
pub fn peer_facts(fd: i32, at: Option<u64>) -> Option<PeerFacts> {
    let (pid, uid) = os::peer(fd)?;
    if pid == 0 {
        return None;
    }
    let (start, ctty) = os::start_and_tty(pid)?;
    let ancestry = ancestry_of(pid);
    let ptyd_ancestor = ancestry.iter().skip(1).any(|a| is_ptyd_exe(*a));
    let env = os::env(pid);
    let start_after = os::start_and_tty(pid).map(|(s, _)| s);
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    Some(PeerFacts {
        pid,
        same_user: uid == me,
        same_process: same_process(true, start, start_after, at),
        no_new_privs: None,
        ancestry,
        ptyd_ancestor,
        env,
        cgroup: os::cgroup(&pid.to_string()),
        ctty,
    })
}

/// This daemon's [`Judge`]: its own pid and k2-ptyd's, its cgroup, its own
/// `NoNewPrivs`, and the agents' leaf where identity is on.
#[cfg(unix)]
pub fn this_judge() -> Judge {
    let mut k2_pids = vec![std::process::id()];
    // P74: k2-ptyd hosts agents too (it is their parent).
    if let Some(p) = k2_core::terminal::ptyd::client::global().ptyd_pid().and_then(|p| u32::try_from(p).ok()) {
        k2_pids.push(p);
    }
    let (agents_rel, old_agents_rel) = match k2_core::agent_cgroup::availability() {
        Ok(a) => (Some(a.agents_rel), a.old_agents_rel),
        Err(_) => (None, None),
    };
    Judge { k2_pids, daemon_cgroup: os::cgroup("self"), daemon_no_new_privs: daemon_no_new_privs(), agents_rel, old_agents_rel }
}

/// Whether this daemon runs with `NoNewPrivs: 1` (read once).
pub fn daemon_no_new_privs() -> bool {
    #[cfg(target_os = "linux")]
    {
        static NNP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *NNP.get_or_init(|| os::no_new_privs("self").unwrap_or(false))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// The layout status's line while the daemon runs with `NoNewPrivs: 1`:
/// `(red, text)`. Red without agent identity (then the vault socket serves
/// no step only a person may take).
pub fn daemon_no_new_privs_warning() -> Option<(bool, String)> {
    let identity = k2_core::agent_cgroup::availability().is_ok() && !k2_core::agent_cgroup::switch_off();
    daemon_no_new_privs().then(|| nnp_warning(identity))
}

/// [`daemon_no_new_privs_warning`] for a box with or without agent identity.
pub fn nnp_warning(identity: bool) -> (bool, String) {
    let p = k2_core::brand::PRODUCT_NAME;
    if identity {
        (false, format!("the {p} daemon runs with no-new-privileges (a sandboxed unit): the vault socket tells agents apart by their cgroup and ancestry"))
    } else {
        (
            true,
            format!("the {p} daemon runs with no-new-privileges and agent identity is off: the vault socket can't tell an agent from you, so it refuses every step only a person may take (recovery, the confirm, reveal, exports). Run the daemon without no-new-privileges, or turn agent identity on"),
        )
    }
}

/// A person on the socket: whether it has a controlling terminal, and
/// whether it may take the steps only a person may take (not while the
/// daemon runs with `NoNewPrivs: 1` and agent identity is off).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Person {
    pub pid: u32,
    pub ctty: bool,
    pub person_steps: bool,
}

/// The asker's words for this computer's prompt and the phone card while
/// person steps are off: only what K2 knows.
pub const FROM_THIS_COMPUTER: &str = "a request from this computer";

/// The vault socket's routes that are steps only a person may take (reveal,
/// the key operations, rollback, systemd credentials, the box move's steps:
/// an export moves every secret): refused outright while person steps are
/// off ([`Person::person_steps`]). Not the confirm itself (0.47.0): it takes
/// the person's own sign-in password, a proof whatever the socket can
/// tell; and not the first vault password (a sign-in is enough).
pub fn person_step_route(path: &str) -> bool {
    use crate::migrate_secrets_routes as m;
    use crate::vault_routes as v;
    use crate::vault_systemd_routes as sd;
    use crate::vault_use_routes as u;
    [
        v::REVEAL,
        v::RECOVERY_SHOW_ONCE,
        v::RECOVERY_CONFIRM,
        v::RECOVERY_ROTATE,
        v::KEK_ROTATE,
        v::REKEY,
        v::ROLLBACK,
        v::RESTORE,
        u::BACKUP,
        u::BACKUP_RECIPIENT,
        u::CARRY_EXPORT,
        sd::SYSTEMD_CRED,
        sd::SYSTEMD_CRED_REMOVE,
        m::BEGIN,
        m::EXPORT,
        m::APPROVE,
        m::IMPORT,
        m::UNDO,
        m::UNFREEZE,
    ]
    .contains(&path)
}

/// The answer to a person step while person steps are off.
pub fn no_person_steps_body() -> String {
    serde_json::json!({ "error": { "code": "person_required", "hint": NO_PERSON_STEPS } }).to_string()
}

/// The terminal channel for a request from `person` with this request
/// head: a person step is allowed, the kernel says the peer has a
/// controlling terminal, and the CLI says its own stdin/stdout are one
/// (`X-K2-Tty: 1`; output piped away never gets the recovery words).
pub fn channel_for(person: &Person, head: &str) -> bool {
    let says_tty = head.lines().any(|l| l.split_once(':').is_some_and(|(n, v)| n.trim().eq_ignore_ascii_case("x-k2-tty") && v.trim() == "1"));
    person.person_steps && terminal_channel(person.ctty, says_tty)
}

/// Why a peer on the socket takes no person step ([`Person::person_steps`]).
pub const NO_PERSON_STEPS: &str = "the daemon runs with no-new-privileges and agent identity is off, so the vault socket can't tell an agent from you";

/// Judge the peer of a connected socket, accepted at `at`
/// ([`accepted_now`]), against `j`.
#[cfg(unix)]
pub fn check_peer_at(stream: &UnixStream, at: Option<u64>, j: &Judge) -> Result<Person, Refusal> {
    let f = peer_facts(stream.as_raw_fd(), at).ok_or(Refusal::Unidentified)?;
    judge_peer(&f, j)?;
    Ok(Person { pid: f.pid, ctty: f.ctty, person_steps: person_steps(j) })
}

/// The exception's condition: a daemon with `NoNewPrivs: 1` takes person
/// steps only with agent identity on.
pub fn person_steps(j: &Judge) -> bool {
    !(j.daemon_no_new_privs && j.agents_rel.is_none())
}

/// The time a connection is accepted, as [`check_peer_at`] takes it.
#[cfg(unix)]
pub fn accepted_now() -> Option<u64> {
    os::now_ticks()
}

/// Judge the peer of a connected socket now, as this daemon.
#[cfg(unix)]
pub fn check_peer(stream: &UnixStream) -> Result<Person, Refusal> {
    check_peer_at(stream, accepted_now(), &this_judge())
}

/// The request peer for a vault-socket call: bound to the caller's Unix
/// session (a check made from one terminal is spent from that terminal),
/// and named for this computer's prompt.
#[cfg(unix)]
pub fn request_peer(p: &Person, tty: bool) -> super::request_peer::Peer {
    let bind = match libc::pid_t::try_from(p.pid) {
        // SAFETY: getsid only reads the process table.
        Ok(pid) => match unsafe { libc::getsid(pid) } {
            sid if sid > 0 => format!("@sid:{sid}"),
            _ => "@sid:unknown".to_string(),
        },
        Err(_) => "@sid:unknown".to_string(),
    };
    let asker = if p.person_steps { asker_words(true, tty, Vec::new()) } else { FROM_THIS_COMPUTER.to_string() };
    super::request_peer::Peer { bind, asker: Some(asker) }
}
/// Who asks, in words, from the peer check and its environment (the
/// environment names an agent; only people reach the vault socket now).
pub fn asker_words(person: bool, tty: bool, env: Vec<String>) -> String {
    if !person {
        let name = env.iter().find_map(|e| e.strip_prefix("K2_AGENT_NAME=")).and_then(super::request_peer::shown_name);
        return match name {
            Some(n) => format!("agent {n} in a {} terminal", k2_core::brand::PRODUCT_NAME),
            None => format!("a {} terminal or agent", k2_core::brand::PRODUCT_NAME),
        };
    }
    if tty { "a terminal on this computer".to_string() } else { "a program on this computer with no terminal".to_string() }
}

/// Is `pid` running a `k2-ptyd` binary (any copy: versioned, bundled)?
#[cfg(unix)]
fn is_ptyd_exe(pid: u32) -> bool {
    let Ok(p) = i32::try_from(pid) else { return false };
    k2_core::terminal::ptyd::client::exe_of(p)
        .and_then(|e| e.file_name().map(|n| n == k2_core::terminal::ptyd::client::PTYD_BINARY_NAME))
        .unwrap_or(false)
}

/// Windows: no person channel from a terminal yet (pending: the vault
/// person check over a named pipe, Windows parity). The person steps take a
/// Connect login there until then.
#[cfg(not(unix))]
pub fn serve(_home: &Path) {
    k2_core::log_debug!("[vault] no terminal person channel on Windows yet; person steps need a Connect login");
}

/// Bind `~/.k2/vault.sock` (0600) and serve vault routes on it.
#[cfg(unix)]
pub fn serve(home: &Path) {
    serve_at(&socket_path(home), None);
}

/// [`serve`] at `path`; `judge`: what peers are judged against (`None`:
/// this daemon, read per connection; tests pass their own).
#[cfg(unix)]
pub fn serve_at(path: &Path, judge: Option<std::sync::Arc<Judge>>) {
    let path = path.to_path_buf();
    let _ = std::fs::remove_file(&path);
    let listener = match std::os::unix::net::UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            k2_core::log_debug!("[vault] vault.sock bind failed: {e}");
            return;
        }
    };
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
            k2_core::log_debug!("[vault] vault.sock chmod failed: {e}");
            return;
        }
    }
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    let l = match tokio::net::UnixListener::from_std(listener) {
        Ok(l) => l,
        Err(_) => return,
    };
    tokio::spawn(async move {
        let mut backoff = k2_core::accept_backoff::AcceptBackoff::new("[vault] vault.sock");
        loop {
            match l.accept().await {
                Ok((s, _)) => {
                    backoff.on_accept();
                    tokio::spawn(handle_conn(s, accepted_now(), judge.clone()));
                }
                Err(e) => {
                    if let Some(pause) = backoff.on_error(&e) {
                        tokio::time::sleep(pause).await;
                        continue;
                    }
                    k2_core::log_debug!("[vault] vault.sock accept: {e}");
                    break;
                }
            }
        }
    });
}

#[cfg(unix)]
async fn read_request(s: &mut UnixStream) -> Result<(String, Vec<u8>), &'static str> {
    let mut buf: Vec<u8> = Vec::with_capacity(2048);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > MAX_HEAD {
            return Err("431 Request Header Fields Too Large");
        }
        match s.read(&mut chunk).await {
            Ok(0) | Err(_) => return Err("400 Bad Request"),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    if crate::routes::http::request_is_chunked(&head) {
        return Err("400 Bad Request");
    }
    let len = head
        .lines()
        .find_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    if len > MAX_BODY {
        return Err("413 Payload Too Large");
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        match s.read(&mut chunk).await {
            Ok(0) | Err(_) => return Err("400 Bad Request"),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(len);
    Ok((head, body))
}

#[cfg(unix)]
async fn write(s: &mut UnixStream, status: &str, ctype: &str, body: &str) {
    let r = format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = s.write_all(r.as_bytes()).await;
}


/// At most one refusal audit row per category in this many seconds; the
/// rows between are counted into the next one.
pub const REFUSAL_AUDIT_EVERY_SECS: u64 = 10;

/// Whether a refusal of `category` at `now` writes an audit row, and how
/// many were folded in since the last one (pure over `seen`).
pub fn refusal_audit_due(seen: &mut std::collections::HashMap<&'static str, (u64, u32)>, category: &'static str, now: u64) -> Option<u32> {
    match seen.get_mut(category) {
        Some((last, folded)) if now < *last + REFUSAL_AUDIT_EVERY_SECS => {
            *folded += 1;
            None
        }
        Some((last, folded)) => {
            let n = *folded;
            *last = now;
            *folded = 0;
            Some(n)
        }
        None => {
            seen.insert(category, (now, 0));
            Some(0)
        }
    }
}

/// The fixed refusal: one answer for every reason, written before the
/// request is read; the reason audited (rate-limited). The request is then
/// read and dropped, so the caller gets the answer rather than a reset.
#[cfg(unix)]
static REFUSAL_SEEN: std::sync::Mutex<Option<HashMap<&'static str, (u64, u32)>>> = std::sync::Mutex::new(None);

/// Tests: forget which refusals were audited lately, so a test that reads
/// the audit isn't folded into another test's refusal in the same process.
#[cfg(all(unix, test))]
pub(crate) fn reset_refusal_audit_for_test() {
    *REFUSAL_SEEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(unix)]
async fn refuse_peer(s: &mut UnixStream, r: Refusal) {
    let category = r.category();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let due = {
        let mut g = REFUSAL_SEEN.lock().unwrap_or_else(|e| e.into_inner());
        refusal_audit_due(g.get_or_insert_with(HashMap::new), category, now)
    };
    if let Some(folded) = due {
        k2_core::log_debug!("[vault] vault.sock refused a caller ({category})");
        let more = if folded > 0 { format!(" (+{folded} more)") } else { String::new() };
        let _ = tokio::task::spawn_blocking(move || {
            crate::vault::auth_audit("vault-sock", "-", &format!("refused {category}{more}"), SOCKET_NAME);
        })
        .await;
    }
    write(s, REFUSED_STATUS, "application/json", REFUSED_BODY).await;
    let _ = s.shutdown().await;
    // At most this long in all, however the peer trickles.
    let drain = async {
        let mut sink = [0u8; 4096];
        let mut left = MAX_HEAD + MAX_BODY;
        while left > 0 {
            match s.read(&mut sink).await {
                Ok(n) if n > 0 => left = left.saturating_sub(n),
                _ => break,
            }
        }
    };
    let _ = tokio::time::timeout(REFUSAL_DRAIN, drain).await;
}

/// How long a refused peer's request is read and dropped, in all.
pub const REFUSAL_DRAIN: std::time::Duration = std::time::Duration::from_secs(2);
/// How long a served peer has to send its whole request.
pub const REQUEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(unix)]
async fn handle_conn(mut s: UnixStream, at: Option<u64>, judge: Option<std::sync::Arc<Judge>>) {
    let peer = match judge {
        Some(j) => check_peer_at(&s, at, &j),
        None => check_peer_at(&s, at, &this_judge()),
    };
    // Every route, before the request is read: people only.
    let person = match peer {
        Ok(p) => p,
        Err(r) => {
            refuse_peer(&mut s, r).await;
            return;
        }
    };
    let read = match tokio::time::timeout(REQUEST_DEADLINE, read_request(&mut s)).await {
        Ok(r) => r,
        Err(_) => Err("408 Request Timeout"),
    };
    let (head, body) = match read {
        Ok(x) => x,
        Err(st) => {
            write(&mut s, st, "application/json", r#"{"error":{"code":"bad_request"}}"#).await;
            return;
        }
    };
    let first = head.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.clone(), String::new()),
    };
    if !crate::vault_routes::is_route(&path) {
        write(&mut s, "404 Not Found", "application/json", r#"{"error":{"code":"not_found","hint":"vault.sock serves /cli/vault/* and /cli/migrate/secrets/* only"}}"#).await;
        return;
    }
    let is_post = method.eq_ignore_ascii_case("POST");
    if crate::vault_routes::is_post_route(&path) && !is_post {
        write(&mut s, "405 Method Not Allowed", "application/json", r#"{"error":{"code":"post_required"}}"#).await;
        return;
    }
    // No person step while the daemon can't tell an agent from you: not the
    // steps, and not the confirm that leads to them.
    if !person.person_steps && person_step_route(&path) {
        write(&mut s, "403 Forbidden", "application/json", &no_person_steps_body()).await;
        return;
    }
    let tty = channel_for(&person, &head);
    let not_person = (!person.person_steps).then_some(NO_PERSON_STEPS);
    let channel = if tty { Channel::Tty } else { Channel::Plain };
    let caller = Ok(VaultCaller { actor: k2_vault::Actor::Owner, channel, session_id: None });
    let params: HashMap<String, String> = crate::routes::http::parse_params(&target, &query);
    let peer = request_peer(&person, tty);
    let r = tokio::task::spawn_blocking(move || {
        super::request_peer::scoped(peer, || crate::vault_routes::handle_with_peer(&path, caller, &body, &params, SOCKET_NAME, not_person))
    })
        .await
        .unwrap_or_else(|e| crate::cli_response::CliResponse::internal_error(format!("worker join: {e}")));
    write(&mut s, r.status, r.content_type, &r.body).await;
}

#[cfg(test)]
#[path = "human_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "human_record_tests.rs"]
mod record_tests;
