//! Agent walls W-B3 (`plan-0471-agent-walls`; ships with the walls in
//! 0.47.2): the owner token used from inside an agent's session,
//! **recorded, never refused**.
//!
//! **Held back like record mode.** Nothing is recorded unless the daemon's
//! environment has `K2_AGENT_WALLS_RECORD=1` (W-B1's switch,
//! [`crate::agent_walls_record::ENV_RECORD`]) and the walls aren't off
//! (`agent_walls::mode()` record or enforce; the owner's off wins). Without
//! the switch no lookup runs at all ([`worth_checking`] is false), so a
//! customer server pays nothing and nothing changes there.
//!
//! **How.** For a request that carries the owner token over loopback TCP,
//! the daemon reads the client socket's cgroup from the kernel
//! (`sock_diag`, `INET_DIAG_CGROUP_ID` of the client end: the cgroup the
//! socket was made in) and matches it against the agent cgroups and scopes
//! by inode (a cgroup v2 id is its directory's inode). Where the kernel
//! doesn't say (before Linux 5.7, or a socket that names the root cgroup,
//! as a cgroup v1 classid does), the fallback is the `apps/attribution.rs`
//! walk: the socket's inode from `/proc/net/tcp{,6}`, then the processes
//! listed in the agent cgroups (only those) that hold it. One lookup per
//! connection ([`conn_scope`]); each is bounded ([`LOOKUP_BUDGET`],
//! [`WALK_MAX`], [`PROC_PIDS_MAX`]). A hit in an agent's cgroup or scope
//! writes one [`k2_core::agent_walls`] entry and the call goes on exactly
//! as before.
//!
//! **The cell socket** takes passports only, so the owner token presented
//! there is already refused ("Invalid or missing auth token"); that
//! presentation is recorded too, and the refusal stands. (The vault socket
//! takes no token; its scope wall is W-B1's `vault_person`.)
//!
//! **What an entry holds** (pinned by a test): the agent's workspace id, the
//! kind (`owner_token`), the time (the store's `at`/`hour`), and `what` =
//! `<channel> <METHOD> <path>` ([`what_of`]): the channel (`tcp` or
//! `cell-socket`), the method and the route path without its query or
//! fragment (the store also folds id-like segments). Never a header, a
//! query, a body, or the token, its hash or a prefix; the owner token in a
//! path (should one ever carry it) is replaced by `redacted`.
//!
//! **macOS:** not available. There are no cgroups, so nothing labels an
//! agent's process in the kernel; the peer of a loopback TCP connection can
//! be found (libproc), but tying it to an agent would rest on the process
//! tree and the session's environment, which the agent controls. Status
//! says so.

use std::cell::RefCell;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use k2_core::agent_cgroup::{Avail, PeerAgent};
use k2_core::agent_walls::{Kind, Mode, Seen};

/// How deep below an agents' root the cgroup walk goes (a scope's own
/// sub-cgroups included).
const WALK_DEPTH: usize = 5;
/// At most this many cgroup directories per walk.
pub const WALK_MAX: usize = 4096;
/// The `/proc` fallback reads at most this many processes' fd tables.
pub const PROC_PIDS_MAX: usize = 1024;
/// One lookup (both ways together) stops after this long and records
/// nothing (counted as `overBudget`).
pub const LOOKUP_BUDGET: Duration = Duration::from_millis(50);
/// What the owner token is replaced with in a route that contains it
/// (only `[A-Za-z0-9…]` survive the store's sanitizer).
pub const REDACTED: &str = "redacted";

/// Where a request came from, as far as the walls care.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// In agent `ws`'s cgroup or scope.
    Agent(String),
    /// Not in an agent cgroup (a person's shell, the desktop app, the
    /// daemon itself, another unit), or not found within the budget.
    NotAgent,
    /// In the agents' area but not one agent's (the shared leaf): nothing
    /// to name, counted in status only.
    Unattributed,
}

#[derive(Default)]
struct Counters {
    checked: AtomicU64,
    lookups: AtomicU64,
    sock_diag: AtomicU64,
    proc_fallback: AtomicU64,
    over_budget: AtomicU64,
    recorded: AtomicU64,
    unattributed: AtomicU64,
    record_errors: AtomicU64,
}

fn counters() -> &'static Counters {
    static C: OnceLock<Counters> = OnceLock::new();
    C.get_or_init(Counters::default)
}

/// On this box: `"on"` on Linux; elsewhere it says it isn't available.
pub const fn availability() -> &'static str {
    if cfg!(target_os = "linux") {
        "on"
    } else if cfg!(target_os = "macos") {
        "not available on macOS"
    } else {
        "not available on this OS (Linux only)"
    }
}

/// Said beside [`availability`] where it's off.
pub const UNAVAILABLE_NOTE: &str = "owner-token use from agent sessions is recorded on Linux only: macOS has no cgroups, \
so nothing in the kernel says which agent a process belongs to";

// ── the gate ────────────────────────────────────────────────────────────

/// W-B1's switch in the daemon's environment.
pub fn switch_on() -> bool {
    crate::agent_walls_record::record_switch_on(std::env::var(crate::agent_walls_record::ENV_RECORD).ok().as_deref())
}

/// Pure: whether anything is recorded: the switch on and the walls not off.
pub fn gate_on(switch: bool, mode: Mode) -> bool {
    switch && mode != Mode::Off
}

fn recording_now() -> bool {
    gate_on(switch_on(), k2_core::agent_walls::mode())
}

/// The status block (`k5 agent isolation status`): whether it runs, and
/// how lookups went since the daemon started.
pub fn status_json() -> serde_json::Value {
    let c = counters();
    let mode = k2_core::agent_walls::mode();
    let identity = k2_core::agent_cgroup::availability();
    let switch = switch_on();
    let running = cfg!(target_os = "linux") && gate_on(switch, mode) && identity.is_ok();
    let mut v = serde_json::json!({
        "availability": availability(),
        "recording": running,
        "refuses": false,
        "checked": c.checked.load(Ordering::Relaxed),
        "lookups": c.lookups.load(Ordering::Relaxed),
        "bySockDiag": c.sock_diag.load(Ordering::Relaxed),
        "byProcFallback": c.proc_fallback.load(Ordering::Relaxed),
        "overBudget": c.over_budget.load(Ordering::Relaxed),
        "recorded": c.recorded.load(Ordering::Relaxed),
        "unattributed": c.unattributed.load(Ordering::Relaxed),
        "recordErrors": c.record_errors.load(Ordering::Relaxed),
    });
    if !cfg!(target_os = "linux") {
        v["note"] = serde_json::json!(UNAVAILABLE_NOTE);
    } else if !running {
        v["whyNot"] = serde_json::json!(if !switch {
            format!("not in this release ({}=1 turns it on for a test box)", crate::agent_walls_record::ENV_RECORD)
        } else if mode == Mode::Off {
            k2_core::agent_walls::why_off().unwrap_or_else(|| "the walls are off".into())
        } else {
            identity.err().unwrap_or_default()
        });
    }
    v
}

/// Cheap, non-blocking: could this owner-token call be recorded at all?
/// False without the switch, with the walls off, off loopback, or without
/// agent identity on this box (macOS; a Linux box with no agent cgroups or
/// scopes). The dispatcher calls it only for an owner-token request on the
/// loopback listener that isn't a cookie login.
pub fn worth_checking(peer: SocketAddr) -> bool {
    #[cfg(test)]
    {
        if test_peer(peer.port()).is_some() {
            return switch_on();
        }
    }
    worth_checking_from(recording_now(), peer, || k2_core::agent_cgroup::availability().is_ok())
}

/// Pure: [`worth_checking`]'s rule (identity read last, only when needed).
pub fn worth_checking_from(recording: bool, peer: SocketAddr, identity: impl FnOnce() -> bool) -> bool {
    recording && peer.ip().is_loopback() && identity()
}

/// Pure: the route as it may be kept: the path without its query or
/// fragment, the owner token (should a path ever carry it) replaced by
/// [`REDACTED`].
pub fn route_what(path: &str, owner_token: &str) -> String {
    let p = path.split(['?', '#']).next().unwrap_or("");
    if owner_token.is_empty() {
        return p.to_string();
    }
    p.replace(owner_token, REDACTED)
}

/// Pure: an entry's `what`: `<channel> <METHOD> <path>` (a method that
/// isn't a plain word is kept as `-`).
pub fn what_of(channel: &str, method: &str, path: &str, owner_token: &str) -> String {
    let m = if !method.is_empty() && method.len() <= 16 && method.bytes().all(|b| b.is_ascii_alphabetic()) { method.to_ascii_uppercase() } else { "-".into() };
    format!("{channel} {m} {}", route_what(path, owner_token))
}

// ── one lookup per connection ───────────────────────────────────────────

tokio::task_local! {
    static CONN: RefCell<Option<Found>>;
}

/// Run one TCP connection with its own answer slot (the dispatcher's
/// loop): the first owner-token request on it looks the peer up, the rest
/// reuse that answer. Not an `async fn` (see `slow_request::scope`).
pub fn conn_scope<F: std::future::Future>(f: F) -> impl std::future::Future<Output = F::Output> {
    CONN.scope(RefCell::new(None), f)
}

/// The dispatcher's hook for an owner-token request that
/// [`worth_checking`] let through: find the peer (once per connection,
/// off the async threads) and record a hit. Refuses nothing, returns
/// nothing.
pub async fn on_owner_token_call(peer: SocketAddr, local: SocketAddr, method: &str, path: &str, owner_token: &str) {
    let what = what_of("tcp", method, path, owner_token);
    let found = match CONN.try_with(|c| c.borrow().clone()) {
        Ok(Some(f)) => f,
        kept => {
            let f = crate::rt::spawn_blocking(move || lookup(peer, local)).await.unwrap_or(Found::NotAgent);
            if kept.is_ok() {
                let _ = CONN.try_with(|c| *c.borrow_mut() = Some(f.clone()));
            }
            f
        }
    };
    let on = recording_now();
    // Tests name a peer and stand in for the walls' mode, never the switch.
    #[cfg(test)]
    let on = on || (switch_on() && test_peer(peer.port()).is_some());
    if on {
        note(&found, &what);
    }
}

/// Blocking (netlink, `/proc`): who is on the other end of this loopback
/// connection, as far as the walls care.
pub fn lookup(peer: SocketAddr, local: SocketAddr) -> Found {
    if !peer.ip().is_loopback() {
        return Found::NotAgent;
    }
    #[cfg(test)]
    {
        if let Some(found) = test_peer_looked_up(peer.port()) {
            return found;
        }
    }
    let Ok(avail) = k2_core::agent_cgroup::availability() else { return Found::NotAgent };
    counters().lookups.fetch_add(1, Ordering::Relaxed);
    let probe = Probe { fs_root: Path::new(k2_core::agent_cgroup::CGROUP_FS), avail: &avail, sock_id: &os::sock_cgroup_id, proc_scan: &os::proc_scan };
    find(&probe, peer, local, Instant::now() + LOOKUP_BUDGET)
}

/// Write the entry for a hit. Never refuses; a write that fails is counted
/// (and logged by the store).
fn note(found: &Found, what: &str) {
    counters().checked.fetch_add(1, Ordering::Relaxed);
    match found {
        Found::Agent(ws) => match k2_core::agent_walls::record(Seen { ws, kind: Kind::OwnerToken, what }) {
            Ok(_) => {
                counters().recorded.fetch_add(1, Ordering::Relaxed);
            }
            Err(_) => {
                counters().record_errors.fetch_add(1, Ordering::Relaxed);
            }
        },
        Found::Unattributed => {
            counters().unattributed.fetch_add(1, Ordering::Relaxed);
        }
        Found::NotAgent => {}
    }
}

// ── the lookup (pure over its inputs, for tests) ────────────────────────

/// The fallback's shape: the cgroup (relative to the fs root, `/…`) of an
/// agent process holding the client socket, searching under the roots
/// only, by the deadline.
pub(crate) type ProcScan = dyn Fn(SocketAddr, SocketAddr, &Path, &[PathBuf], Instant) -> Option<String>;

/// What a lookup reads: where cgroupfs is, the agents' layout, and the two
/// ways to the client socket's cgroup.
pub(crate) struct Probe<'a> {
    pub fs_root: &'a Path,
    pub avail: &'a Avail,
    /// The client socket's cgroup id (`sock_diag`).
    pub sock_id: &'a dyn Fn(SocketAddr, SocketAddr) -> Result<u64, String>,
    pub proc_scan: &'a ProcScan,
}

/// The agents' roots under `fs_root`: the agents' dir (or `k2agents.slice`
/// in scope mode) and, in scope mode, the unit's old agents' leaf.
pub(crate) fn roots(fs_root: &Path, a: &Avail) -> Vec<PathBuf> {
    [Some(a.agents_rel.as_str()), a.old_agents_rel.as_deref()]
        .into_iter()
        .flatten()
        .map(|rel| fs_root.join(rel.trim_start_matches('/')))
        .collect()
}

#[cfg(unix)]
fn inode(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).ok().filter(|m| m.is_dir()).map(|m| m.ino())
}

#[cfg(not(unix))]
fn inode(_p: &Path) -> Option<u64> {
    None
}

/// Every cgroup directory under `roots` (the roots included), breadth
/// first, bounded by [`WALK_DEPTH`], [`WALK_MAX`] and the deadline (past
/// either, what was found so far, counted as `overBudget`). Links aren't
/// followed.
pub(crate) fn walk(roots: &[PathBuf], deadline: Instant) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut level: Vec<PathBuf> = roots.iter().filter(|r| inode(r).is_some()).cloned().collect();
    for _ in 0..=WALK_DEPTH {
        let mut next = Vec::new();
        for d in level {
            if out.len() >= WALK_MAX || Instant::now() >= deadline {
                counters().over_budget.fetch_add(1, Ordering::Relaxed);
                return out;
            }
            if let Ok(rd) = std::fs::read_dir(&d) {
                next.extend(rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()));
            }
            out.push(d);
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    out
}

/// `/…` for a directory under `fs_root`.
fn rel_of(fs_root: &Path, dir: &Path) -> Option<String> {
    dir.strip_prefix(fs_root).ok().map(|r| format!("/{}", r.to_string_lossy().trim_matches('/')))
}

/// The cgroup (relative, `/…`) under `roots` whose directory's inode is
/// `id`.
pub(crate) fn cgroup_by_id(fs_root: &Path, roots: &[PathBuf], id: u64, deadline: Instant) -> Option<String> {
    walk(roots, deadline).into_iter().find(|d| inode(d) == Some(id)).and_then(|d| rel_of(fs_root, &d))
}

fn classify(a: &Avail, rel: &str) -> Found {
    match a.classify(rel) {
        PeerAgent::Agent { ws, .. } => Found::Agent(ws),
        PeerAgent::Leaf { .. } => Found::Unattributed,
        _ => Found::NotAgent,
    }
}

/// Where the call came from: the socket's cgroup id first; the `/proc`
/// walk when the kernel doesn't say (or names the root cgroup, which a
/// cgroup v1 classid on the socket does).
pub(crate) fn find(p: &Probe<'_>, peer: SocketAddr, local: SocketAddr, deadline: Instant) -> Found {
    let roots = roots(p.fs_root, p.avail);
    if let Ok(id) = (p.sock_id)(peer, local) {
        if Some(id) != inode(p.fs_root) {
            counters().sock_diag.fetch_add(1, Ordering::Relaxed);
            return match cgroup_by_id(p.fs_root, &roots, id, deadline) {
                Some(rel) => classify(p.avail, &rel),
                None => Found::NotAgent,
            };
        }
    }
    counters().proc_fallback.fetch_add(1, Ordering::Relaxed);
    match (p.proc_scan)(peer, local, p.fs_root, &roots, deadline) {
        Some(rel) => classify(p.avail, &rel),
        None => Found::NotAgent,
    }
}

// ── the two sockets ─────────────────────────────────────────────────────

#[cfg(unix)]
fn ct_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// The owner token as the daemon wrote it at boot (`~/.k2/daemon.token`).
#[cfg(unix)]
fn disk_owner_token() -> Option<String> {
    std::fs::read_to_string(k2_core::paths::k2_home().join("daemon.token")).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// The cell socket refused a credential (it takes passports only): when
/// that credential is the owner token, record it for the session's agent
/// (the peer's agent cgroup on Linux, else the workspace the socket's
/// session belongs to). The refusal stands.
#[cfg(unix)]
pub fn cell_socket_presented(fd: std::os::fd::RawFd, presented: &str, session_id: &str, method: &str, path: &str) {
    if presented.is_empty() || !recording_now() {
        return;
    }
    let Some(owner) = disk_owner_token() else { return };
    if !ct_eq(presented, &owner) {
        return;
    }
    let found = match peer_agent(fd) {
        Found::NotAgent => crate::session_token::workspace_for_session(session_id).map(Found::Agent).unwrap_or(Found::Unattributed),
        f => f,
    };
    note(&found, &what_of("cell-socket", method, path, &owner));
}

/// The agent on the other end of a Unix socket, by its cgroup (Linux).
#[cfg(unix)]
fn peer_agent(fd: std::os::fd::RawFd) -> Found {
    let Ok(a) = k2_core::agent_cgroup::availability() else { return Found::NotAgent };
    #[cfg(target_os = "linux")]
    {
        match k2_core::agent_cgroup::peer_of_socket(fd, &a).0 {
            PeerAgent::Agent { ws, .. } => Found::Agent(ws),
            PeerAgent::Leaf { .. } => Found::Unattributed,
            _ => Found::NotAgent,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (fd, a);
        Found::NotAgent
    }
}

// ── sock_diag (Linux) ───────────────────────────────────────────────────

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// `SOCK_DIAG_BY_FAMILY`.
pub(crate) const SOCK_DIAG_BY_FAMILY: u16 = 20;
/// `INET_DIAG_CGROUP_ID` (Linux 5.7+).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const INET_DIAG_CGROUP_ID: u16 = 21;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const NLMSG_ERROR: u16 = 2;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const NLM_F_REQUEST: u16 = 1;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const NLMSG_HDR: usize = 16;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const REQ_V2: usize = 56;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const MSG: usize = 72;

/// Pure: the request for one TCP socket by its exact 4-tuple (`src` is the
/// socket's own end). IPv4 addresses (and v4-mapped v6) ask `AF_INET`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn diag_request(src: SocketAddr, dst: SocketAddr, seq: u32) -> Vec<u8> {
    let v4 = |a: SocketAddr| match a.ip() {
        std::net::IpAddr::V4(v) => Some(v),
        std::net::IpAddr::V6(v) => v.to_ipv4_mapped(),
    };
    let (family, s, d): (u8, [u8; 16], [u8; 16]) = match (v4(src), v4(dst)) {
        (Some(s4), Some(d4)) => {
            let (mut s, mut d) = ([0u8; 16], [0u8; 16]);
            s[..4].copy_from_slice(&s4.octets());
            d[..4].copy_from_slice(&d4.octets());
            (2, s, d)
        }
        _ => {
            let o = |a: SocketAddr| match a.ip() {
                std::net::IpAddr::V6(v) => v.octets(),
                std::net::IpAddr::V4(v) => v.to_ipv6_mapped().octets(),
            };
            (10, o(src), o(dst))
        }
    };
    let len = (NLMSG_HDR + REQ_V2) as u32;
    let mut b = Vec::with_capacity(len as usize);
    b.extend_from_slice(&len.to_ne_bytes());
    b.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    b.extend_from_slice(&NLM_F_REQUEST.to_ne_bytes());
    b.extend_from_slice(&seq.to_ne_bytes());
    b.extend_from_slice(&0u32.to_ne_bytes());
    // inet_diag_req_v2: family, protocol (TCP), ext, pad, states.
    b.extend_from_slice(&[family, 6, 0, 0]);
    b.extend_from_slice(&u32::MAX.to_ne_bytes());
    // inet_diag_sockid: ports big-endian, addresses in network order.
    b.extend_from_slice(&src.port().to_be_bytes());
    b.extend_from_slice(&dst.port().to_be_bytes());
    b.extend_from_slice(&s);
    b.extend_from_slice(&d);
    b.extend_from_slice(&0u32.to_ne_bytes());
    // No cookie (INET_DIAG_NOCOOKIE).
    b.extend_from_slice(&u32::MAX.to_ne_bytes());
    b.extend_from_slice(&u32::MAX.to_ne_bytes());
    b
}

/// Pure: the cgroup id in a reply to [`diag_request`], checking it is the
/// socket asked for (its ports).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn diag_cgroup_id(reply: &[u8], src_port: u16, dst_port: u16) -> Result<u64, String> {
    let u16_at = |o: usize| reply.get(o..o + 2).map(|b| u16::from_ne_bytes([b[0], b[1]]));
    let u32_at = |o: usize| reply.get(o..o + 4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
    let len = u32_at(0).ok_or("short reply")? as usize;
    let ty = u16_at(4).ok_or("short reply")?;
    if len < NLMSG_HDR || len > reply.len() {
        return Err(format!("bad reply length {len}"));
    }
    if ty == NLMSG_ERROR {
        let code = u32_at(NLMSG_HDR).map(|c| c as i32).unwrap_or(0);
        return Err(format!("sock_diag error {}", -code));
    }
    if ty != SOCK_DIAG_BY_FAMILY || len < NLMSG_HDR + MSG {
        return Err(format!("unexpected reply type {ty}"));
    }
    let m = NLMSG_HDR;
    let sport = reply.get(m + 4..m + 6).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let dport = reply.get(m + 6..m + 8).map(|b| u16::from_be_bytes([b[0], b[1]]));
    if sport != Some(src_port) || dport != Some(dst_port) {
        return Err("the reply is for another socket".into());
    }
    let mut o = m + MSG;
    while o + 4 <= len {
        let alen = u16_at(o).ok_or("short attribute")? as usize;
        let aty = u16_at(o + 2).ok_or("short attribute")? & 0x3fff;
        if alen < 4 || o + alen > len {
            return Err("bad attribute length".into());
        }
        if aty == INET_DIAG_CGROUP_ID && alen >= 12 {
            let b = &reply[o + 4..o + 12];
            return Ok(u64::from_ne_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]));
        }
        o += (alen + 3) & !3;
    }
    Err("no cgroup id in the reply (Linux before 5.7)".into())
}

#[cfg(target_os = "linux")]
pub(crate) mod os {
    use std::net::SocketAddr;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    /// The client socket's cgroup id, from the kernel (`sock_diag`).
    pub(crate) fn sock_cgroup_id(peer: SocketAddr, local: SocketAddr) -> Result<u64, String> {
        // SAFETY: plain socket(2); the fd is owned below.
        let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::NETLINK_SOCK_DIAG) };
        if fd < 0 {
            return Err(format!("netlink socket: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: the kernel just handed us this fd.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let tv = libc::timeval { tv_sec: 0, tv_usec: 100_000 };
        // SAFETY: sized in-param.
        unsafe { libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, &tv as *const _ as *const libc::c_void, std::mem::size_of::<libc::timeval>() as libc::socklen_t) };
        let req = super::diag_request(peer, local, 1);
        // SAFETY: a zeroed sockaddr_nl addressed to the kernel (pid 0).
        let mut sa: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        sa.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        // SAFETY: buffer and address are valid for the call.
        let n = unsafe {
            libc::sendto(fd.as_raw_fd(), req.as_ptr() as *const libc::c_void, req.len(), 0, &sa as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t)
        };
        if n < 0 {
            return Err(format!("netlink send: {}", std::io::Error::last_os_error()));
        }
        let mut buf = vec![0u8; 8192];
        // SAFETY: buf is valid for its length.
        let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
        if n < 0 {
            return Err(format!("netlink recv: {}", std::io::Error::last_os_error()));
        }
        buf.truncate(n as usize);
        super::diag_cgroup_id(&buf, peer.port(), local.port())
    }

    fn holds_inode(pid: &str, needle: &str) -> bool {
        let Ok(rd) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
        rd.flatten().any(|e| std::fs::read_link(e.path()).is_ok_and(|l| l.as_os_str() == needle))
    }

    /// The fallback: the client socket's inode from `/proc/net/tcp{,6}`,
    /// then a process listed in one of the agent cgroups (under `roots`
    /// only) that holds it; the cgroup it's listed in.
    pub(crate) fn proc_scan(peer: SocketAddr, local: SocketAddr, fs_root: &Path, roots: &[PathBuf], deadline: Instant) -> Option<String> {
        let inode = ["/proc/net/tcp", "/proc/net/tcp6"]
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .find_map(|t| crate::apps::attribution::client_inode(&t, peer.port(), local.port()))?;
        let needle = format!("socket:[{inode}]");
        let mut read = 0usize;
        for dir in super::walk(roots, deadline) {
            let Ok(procs) = std::fs::read_to_string(dir.join("cgroup.procs")) else { continue };
            for pid in procs.split_whitespace().filter(|p| p.bytes().all(|b| b.is_ascii_digit())) {
                if read >= super::PROC_PIDS_MAX || Instant::now() >= deadline {
                    super::counters().over_budget.fetch_add(1, Ordering::Relaxed);
                    return None;
                }
                read += 1;
                if holds_inode(pid, &needle) {
                    return super::rel_of(fs_root, &dir);
                }
            }
        }
        None
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) mod os {
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};

    pub(crate) fn sock_cgroup_id(_peer: SocketAddr, _local: SocketAddr) -> Result<u64, String> {
        Err("no cgroups on this OS".into())
    }

    pub(crate) fn proc_scan(_peer: SocketAddr, _local: SocketAddr, _fs_root: &Path, _roots: &[PathBuf], _deadline: std::time::Instant) -> Option<String> {
        None
    }
}

// ── tests: a peer port the test names (the dispatcher path, end to end) ──

/// Tests: client port → (who it is, how many lookups it took).
#[cfg(test)]
type TestPeers = std::collections::HashMap<u16, (Found, u32)>;

#[cfg(test)]
static TEST_PEERS: parking_lot::Mutex<Option<TestPeers>> = parking_lot::const_mutex(None);

/// Tests: requests from client port `port` are taken as from `found`, the
/// walls' mode and identity taken as on (never the switch).
#[cfg(test)]
pub(crate) fn set_test_peer(port: u16, found: Found) {
    TEST_PEERS.lock().get_or_insert_with(Default::default).insert(port, (found, 0));
}

/// Tests: forget `port`; how many lookups it took.
#[cfg(test)]
pub(crate) fn clear_test_peer(port: u16) -> u32 {
    TEST_PEERS.lock().as_mut().and_then(|m| m.remove(&port)).map(|(_, n)| n).unwrap_or(0)
}

#[cfg(test)]
fn test_peer(port: u16) -> Option<Found> {
    TEST_PEERS.lock().as_ref().and_then(|m| m.get(&port).map(|(f, _)| f.clone()))
}

#[cfg(test)]
fn test_peer_looked_up(port: u16) -> Option<Found> {
    TEST_PEERS.lock().as_mut().and_then(|m| m.get_mut(&port)).map(|(f, n)| {
        *n += 1;
        f.clone()
    })
}

#[cfg(test)]
#[path = "agent_walls_owner_token_tests.rs"]
mod tests;
