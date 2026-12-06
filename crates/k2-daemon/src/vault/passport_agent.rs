//! The passport agent (vault-ssh-passport, Rosson 12-06): one ssh-agent
//! socket for every agent on this daemon, so an agent uses its own ssh
//! keys from the vault the way it would use a key file: plain `ssh`,
//! `scp`, `rsync`, `git` and ProxyJump, in any of its sessions and any of
//! its `k2 job` runs, with no per-job grant and no wrapper.
//!
//! - **Which keys.** Per connection, the agent works out whose process is
//!   connecting ([`Roots::resolve`]): the connecting pid (`SO_PEERCRED` /
//!   `LOCAL_PEERPID`, taken at accept) and its parents, up to the nearest
//!   process the daemon started as a session or a job run, checked by its
//!   kernel start key (a reused pid never counts). That session or run is
//!   the connection's identity:
//!   - a session lists every ssh key it holds at `agent` or above: its
//!     workspace's own keys at their default delivery, and keys granted to
//!     its workspace or to it ([`k2_vault::LocalVault::agent_identities_at_least`]);
//!   - a job run lists its own `job:` grants and, too, its workspace's own
//!     keys and keys granted to its workspace (Rosson 12-06: "no per-job
//!     grant for its own keys"; the per-run socket still has only grants).
//!   A process that isn't inside any agent's session or run (a person's own
//!   terminal, a daemonized process that left its session) lists nothing
//!   and signs nothing.
//! - **Another agent's keys.** A connection from agent B's process lists
//!   B's keys only; a signature asked with A's key blob is refused
//!   (`deny:not_granted`) whatever socket path it used. The boundary is the
//!   process tree, not the socket: every agent on one Unix user can open
//!   any socket of that user, so separate sockets per agent would add
//!   nothing a path check could hold.
//! - **Everything else is the per-session agent's** ([`super::ssh_agent`]):
//!   same-uid peers only, the private key never leaves the vault, each
//!   signature re-checks the grant and the per-secret settings, the
//!   per-(session, secret) rate limit, one rolled-up `sign` audit entry per
//!   signature naming the session or job run, the queue instead of
//!   refusals ([`super::ssh_agent::MAX_CONNS`] served, then queued).
//! - **Where.** `<runtime dir>/k2-ssh-<ns>/agent.sock` (Linux: the
//!   daemon's runtime dir, the parent of the secrets root; macOS:
//!   `$TMPDIR`), else `$TMPDIR/k2a-<ns>/agent.sock` or
//!   `/tmp/k2a-<uid>-<ns>/agent.sock` for a path too long; `<ns>` is this
//!   vault's namespace, so a test or smoke daemon never takes production's.
//!   One stable path per K2 home: the managed ssh config names it, and
//!   sessions that were already running use it without a restart. Started
//!   at vault boot, re-made on the minute tick if it went.
//!
//! - **Who it trusts, and when.** The connecting pid and its kernel start
//!   key are taken at accept; the walk counts only if that same process
//!   (same pid, same start key) is still there after it
//!   ([`super::ssh_agent::confirm_peer`]), else the connection has no
//!   identity (`deny:peer_gone`, audited). A process that left its
//!   session's tree (a tmux or screen server, a `nohup` or `setsid`
//!   daemon, anything re-parented to init) has no identity either: fail
//!   closed. Run ssh from the session itself, or as a `k2 job`.
//!
//! Honest line: a process of the same Unix user can reach into another's
//! processes and files, so the process-tree check holds agents apart from
//! each other's mistakes and from a prompt that tells one to use another's
//! keys; it isn't a wall against an agent that attacks the OS. Per-agent Unix users (Agent
//! Isolation) are that wall. A fenced session (Agent Isolation, Linux)
//! can't reach this socket yet: the fence drops `SSH_AUTH_SOCK` and blocks
//! Unix sockets outside its rule.

use std::collections::HashMap;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use k2_vault::{LocalVault, Requester};
use parking_lot::Mutex;

use super::ssh_agent::{self, Deadlines, Handle, Peer, PeerResolver, Serves, Tuning};
use crate::session_liveness::ProcessKey;

/// The socket's name.
pub const SOCK_NAME: &str = "agent.sock";
/// The audit label of a connection from a process that is no agent's.
pub use super::ssh_agent::NO_IDENTITY;
/// Parents walked from the connecting process before giving up.
pub const MAX_DEPTH: usize = 64;

/// What a root process was started as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootKind {
    Session { session_id: String },
    Job { run: String, job_id: String, name: String },
}

/// A process the daemon started as an agent's session or job run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub workspace_id: String,
    pub kind: RootKind,
    pub process: ProcessKey,
}

impl Root {
    /// The session id or job run id.
    pub fn tag(&self) -> &str {
        match &self.kind {
            RootKind::Session { session_id } => session_id,
            RootKind::Job { run, .. } => run,
        }
    }

    /// Whom a connection from inside this root lists and signs for.
    pub fn peer(&self) -> Peer {
        let ws = self.workspace_id.clone();
        match &self.kind {
            RootKind::Session { session_id } => {
                let who = Requester::Session { workspace_id: ws, session_id: Some(session_id.clone()) };
                Peer { label: who.label(), who: vec![who], tag: session_id.clone(), at_least: true }
            }
            RootKind::Job { run, job_id, name } => {
                let job = Requester::Job { workspace_id: ws.clone(), job_id: job_id.clone(), name: name.clone() };
                let own = Requester::Session { workspace_id: ws, session_id: None };
                Peer { label: job.label(), who: vec![job, own], tag: run.clone(), at_least: true }
            }
        }
    }
}

/// The peer of a process that is no agent's: lists nothing, signs nothing.
pub fn no_identity() -> Peer {
    Peer::nobody()
}

/// Live roots by pid.
#[derive(Debug, Default)]
pub struct Roots {
    by_pid: HashMap<i64, Root>,
}

impl Roots {
    /// Record a root (one per tag: a re-noted session moves to its new
    /// process).
    pub fn note(&mut self, r: Root) {
        let tag = r.tag().to_string();
        self.by_pid.retain(|_, x| x.tag() != tag);
        self.by_pid.insert(r.process.pid, r);
    }

    /// Forget the root of a session or job run.
    pub fn forget(&mut self, tag: &str) {
        self.by_pid.retain(|_, x| x.tag() != tag);
    }

    pub fn len(&self) -> usize {
        self.by_pid.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_pid.is_empty()
    }

    /// The nearest root at or above `pid` (`alive`: is that recorded
    /// process still the one running at its pid; `parent`: a pid's
    /// parent). A recorded root whose process is gone (its pid reused) is
    /// passed over, never trusted. No root within [`MAX_DEPTH`] parents, or
    /// the walk reaches pid 1: [`no_identity`].
    pub fn resolve(&self, pid: Option<i64>, alive: impl Fn(&ProcessKey) -> bool, parent: impl Fn(i64) -> Option<i64>) -> Peer {
        let Some(mut p) = pid.filter(|p| *p > 1) else { return no_identity() };
        for _ in 0..MAX_DEPTH {
            if let Some(r) = self.by_pid.get(&p) {
                if alive(&r.process) {
                    return r.peer();
                }
            }
            match parent(p) {
                Some(pp) if pp > 1 && pp != p => p = pp,
                _ => break,
            }
        }
        no_identity()
    }
}

/// A pid's parent (`None`: gone, or the OS didn't say).
#[cfg(target_os = "linux")]
pub fn parent_pid(pid: i64) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    // After the name: field 3 (state), field 4 (ppid).
    rest.split_whitespace().nth(1)?.parse::<i64>().ok()
}

#[cfg(target_os = "macos")]
pub fn parent_pid(pid: i64) -> Option<i64> {
    ssh_agent::bsd_info(pid).map(|i| i64::from(i.pbi_ppid))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn parent_pid(_pid: i64) -> Option<i64> {
    None
}

/// This daemon's roots.
static ROOTS: std::sync::LazyLock<Mutex<Roots>> = std::sync::LazyLock::new(|| Mutex::new(Roots::default()));

/// The running socket.
static SERVER: Mutex<Option<(PathBuf, Handle)>> = Mutex::new(None);

fn note(ws: &str, kind: RootKind, pid: i64) {
    let ws = ws.trim();
    if ws.is_empty() {
        return;
    }
    let Some(process) = crate::session_liveness::process_key(pid) else { return };
    ROOTS.lock().note(Root { workspace_id: ws.to_string(), kind, process });
}

/// Session `session_id` of workspace `ws` runs as `pid` (its first
/// process: the one k2-ptyd or the terminal started).
pub fn note_session(session_id: &str, ws: &str, pid: i64) {
    note(ws, RootKind::Session { session_id: session_id.to_string() }, pid);
}

pub fn forget_session(session_id: &str) {
    ROOTS.lock().forget(session_id);
}

/// Job run `run` (of job `job_id`, named `name`) of workspace `ws` runs
/// as `pid`.
pub fn note_job(run: &str, ws: &str, job_id: &str, name: &str, pid: i64) {
    note(ws, RootKind::Job { run: run.to_string(), job_id: job_id.to_string(), name: name.to_string() }, pid);
}

pub fn forget_job(run: &str) {
    ROOTS.lock().forget(run);
}

/// The resolver over this daemon's roots and the OS's process table.
fn daemon_resolver() -> PeerResolver {
    Arc::new(|pid| ROOTS.lock().resolve(pid, |k| crate::session_liveness::process_alive(k.pid, k.start), parent_pid))
}

/// Where the socket goes for namespace `ns`, in order (see the module
/// doc); the first whose path fits and whose parent exists.
pub fn sock_path(ns: &str) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = vec![];
    if let Some(rt) = super::spawn::secrets_root().as_deref().and_then(Path::parent) {
        roots.push(rt.join(format!("k2-ssh-{ns}")));
    }
    roots.extend(ssh_agent::fallback_roots(ns));
    roots.into_iter().map(|r| r.join(SOCK_NAME)).find(|p| {
        p.as_os_str().len() <= ssh_agent::MAX_SOCK_PATH && p.parent().and_then(Path::parent).is_some_and(Path::is_dir)
    })
}

/// Bind `sock` (its dir made 0700 and ours; an old socket of ours there is
/// replaced, anything else refuses) and serve it with `resolver`.
pub fn start_at(sock: &Path, resolver: PeerResolver, tuning: Tuning) -> std::io::Result<Handle> {
    let dir = sock.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no socket dir"))?;
    ssh_agent::ensure_private(dir)?;
    if let Ok(m) = std::fs::symlink_metadata(sock) {
        if !m.file_type().is_socket() || m.uid() != unsafe { libc::geteuid() } {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "not our agent socket"));
        }
        std::fs::remove_file(sock)?;
    }
    let l = UnixListener::bind(sock)?;
    std::fs::set_permissions(sock, std::fs::Permissions::from_mode(0o600))?;
    Ok(ssh_agent::serve(l, "passport-agent".into(), Serves::ByProcess(resolver), Deadlines::default(), tuning))
}

/// Is the socket at `sock` still ours and served?
fn healthy(sock: &Path, h: &Handle) -> bool {
    !h.stopped()
        && std::fs::symlink_metadata(sock).is_ok_and(|m| m.file_type().is_socket() && m.uid() == unsafe { libc::geteuid() })
}

/// Start the daemon's passport agent (vault boot), or re-make it when its
/// socket went or the path changed (the minute tick). Returns its path.
pub fn ensure(vault: &LocalVault) -> Option<PathBuf> {
    let want = sock_path(&ssh_agent::namespace(vault))?;
    let mut g = SERVER.lock();
    if let Some((p, h)) = g.as_ref() {
        if *p == want && healthy(p, h) {
            return Some(p.clone());
        }
        h.stop();
    }
    match start_at(&want, daemon_resolver(), Tuning::default()) {
        Ok(h) => {
            k2_core::log_debug!("[vault] passport agent at {}", want.display());
            *g = Some((want.clone(), h));
            Some(want)
        }
        Err(e) => {
            k2_core::log_debug!("[vault] passport agent NOT started at {}: {}", want.display(), e.kind());
            *g = None;
            None
        }
    }
}

/// The running socket's path (status, the managed ssh config).
pub fn socket_path() -> Option<PathBuf> {
    SERVER.lock().as_ref().filter(|(_, h)| !h.stopped()).map(|(p, _)| p.clone())
}

/// How many roots the daemon knows (status).
pub fn root_count() -> usize {
    ROOTS.lock().len()
}

#[cfg(test)]
#[path = "passport_agent_tests.rs"]
mod tests;
