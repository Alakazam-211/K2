//! The per-VM frame worker (`k2-node vm-worker`; pool PRD S2, the
//! Steward's option a, 12-03). It is the only process that parses a
//! guest's bytes. Root starts it in a `k2vmw-<key>` unit (step 8e2) as a
//! uid of its own (a sibling of the VM's, from root's per-VM lease):
//! `setpriv` drops to the lease's uid and gid, then execs exactly
//! `k2-node vm-worker <uid> <gid>`. Its fds:
//! - fd 0 ([`GUEST_FD`]): the guest's vsock stream, accepted by root;
//! - fd 1 ([`NODE_FD`]): its channel to k2-node;
//! - fd 2: stderr, the journal (setup errors only).
//!
//! Guest to node: every byte goes through [`Relay`]: k5-guest-proto's
//! bounded [`Decoder`] and [`GuestSession`] (order, caps, names, nothing
//! after `Exit`). Only re-encoded, checked frames go on, so the node never
//! sees the guest's raw bytes. k2-node checks the same stream again with
//! its own caps, so a hijacked worker still can't exceed one job's caps.
//!
//! Node to guest: bytes are relayed as they come, unparsed (the guest
//! parses them; the node is the more trusted side). They pass through one
//! fixed buffer that is wiped after every write, so the job's secrets
//! frame is never in a buffer that grows, moves or outlives the write.
//!
//! The sandbox, set up by [`worker_main`] before it reads a byte. Any
//! check that fails means exit [`EXIT_SETUP`] with the guest's stream
//! untouched, and one line on stderr saying which:
//! - no core and not dumpable ([`no_dumps`]), first;
//! - root's exact invocation: argv `k2-node vm-worker <uid> <gid>`, and no
//!   environment name but [`ENV_ALLOWED`] (the unit unsets the rest of
//!   systemd's; any `LD_*`, `CREDENTIALS_DIRECTORY`, `NOTIFY_SOCKET` or
//!   `LISTEN_FDS` is refused like any other name);
//! - nothing open above fd 2 (it refuses rather than closes), and 0 and 1
//!   are sockets;
//! - the drop took, read from `/proc/self/status` ([`check_status`]): real,
//!   effective, saved and fs uid and gid are exactly argv's, the groups
//!   exactly `[gid]`, every capability set (inheritable, permitted,
//!   effective, bounding, ambient) empty, and `NoNewPrivs` 1 already (the
//!   Steward's conditions for the `setpriv` launch, 12-03);
//! - `NoNewPrivileges`, then a seccomp allowlist ([`filter_program`]):
//!   read, write, poll/ppoll, memory (`mmap` never executable), signal
//!   return, the clock, exit. Anything else kills the process. With no
//!   open, socket, exec or ioctl, it can't reach a file or the network
//!   even before root's unit adds its own walls. The status is read again
//!   once the filter is on (a fd opened before it), and `Seccomp: 2` is
//!   required before the first byte from the guest.
//!
//! It holds one job's secrets for as long as they take to pass through,
//! then they're gone.

use std::io::{ErrorKind, Read, Write};

use k5_guest_proto::{Caps, Decoder, GuestFrame, GuestSession, ProtoError, PUSH_MAX};

/// The guest's vsock stream (the unit's stdin).
pub const GUEST_FD: i32 = 0;
/// The channel to k2-node (the unit's stdout).
pub const NODE_FD: i32 = 1;

/// The only environment name the worker may start with. Root's unit sets
/// `SetLoginEnvironment=no` and `MemoryPressureWatch=off` and unsets the
/// rest of what systemd passes (`PATH LANG INVOCATION_ID SYSTEMD_EXEC_PID
/// JOURNAL_STREAM USER LOGNAME HOME SHELL`); this one systemd 255 adds after
/// that (seen on a pool host, 12-03). The worker never reads it.
pub const ENV_ALLOWED: &[&str] = &["MEMORY_PRESSURE_WATCH"];

/// Is this environment root's: every name on [`ENV_ALLOWED`], none twice?
pub fn env_ok<I, K>(names: I) -> Result<(), String>
where
    I: IntoIterator<Item = K>,
    K: AsRef<std::ffi::OsStr>,
{
    let mut seen: Vec<&str> = Vec::new();
    for n in names {
        let n = n.as_ref();
        match n.to_str().and_then(|t| ENV_ALLOWED.iter().find(|a| **a == t)) {
            Some(a) if !seen.contains(a) => seen.push(a),
            // A name only (a value could be anything).
            _ => return Err(format!("environment name {:?} is not root's", n.to_string_lossy())),
        }
    }
    Ok(())
}

/// argv after `vm-worker`: the lease's uid and gid, plain decimal, not 0.
pub fn ids_arg(args: &[std::ffi::OsString]) -> Result<(u32, u32), String> {
    let id = |a: &std::ffi::OsString| -> Option<u32> {
        let t = a.to_str()?;
        let canonical = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) && !t.starts_with('0');
        canonical.then(|| t.parse().ok()).flatten()
    };
    match args {
        [u, g] => match (id(u), id(g)) {
            (Some(u), Some(g)) => Ok((u, g)),
            _ => Err("argv is not `k2-node vm-worker <uid> <gid>` (decimal, not 0)".into()),
        },
        _ => Err("argv is not exactly `k2-node vm-worker <uid> <gid>`".into()),
    }
}

/// The one line `key` of a `/proc/<pid>/status` text (exactly one).
fn status_line<'a>(status: &'a str, key: &str) -> Result<&'a str, String> {
    let mut it = status
        .lines()
        .filter_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(':')))
        .map(str::trim);
    match (it.next(), it.next()) {
        (Some(v), None) => Ok(v),
        _ => Err(format!("status has no single {key} line")),
    }
}

/// The drop took (see the module doc): `status` is `/proc/self/status`
/// before the filter.
pub fn check_status(status: &str, uid: u32, gid: u32) -> Result<(), String> {
    for (key, want) in [("Uid", uid), ("Gid", gid)] {
        let v = status_line(status, key)?;
        let ids: Vec<&str> = v.split_whitespace().collect();
        if ids.len() != 4 || ids.iter().any(|i| i.parse::<u32>().ok() != Some(want)) {
            return Err(format!("{key} is {v:?}, not {want} four times (real, effective, saved, fs)"));
        }
    }
    let groups = status_line(status, "Groups")?;
    if groups.split_whitespace().collect::<Vec<_>>() != [gid.to_string().as_str()] {
        return Err(format!("Groups is {groups:?}, not exactly [{gid}]"));
    }
    for key in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
        let v = status_line(status, key)?;
        if u64::from_str_radix(v, 16).ok() != Some(0) {
            return Err(format!("{key} is {v}, not empty"));
        }
    }
    if status_line(status, "NoNewPrivs")? != "1" {
        return Err("NoNewPrivs is not 1 (root's unit sets it)".into());
    }
    Ok(())
}

/// After the filter: `Seccomp: 2` (filter mode) in the status read then.
pub fn check_filtered(status: &str) -> Result<(), String> {
    match status_line(status, "Seccomp")? {
        "2" => Ok(()),
        v => Err(format!("Seccomp is {v} after the filter, not 2")),
    }
}

/// The guest sent `Exit` or `Fail` and the node has every frame.
pub const EXIT_OK: u8 = 0;
/// The guest broke the protocol (bad frame, order, a cap).
pub const EXIT_GUEST_PROTOCOL: u8 = 3;
/// The guest's stream ended before `Exit` or `Fail`.
pub const EXIT_GUEST_TRUNCATED: u8 = 4;
/// The node closed its channel (the job is being stopped).
pub const EXIT_NODE_GONE: u8 = 5;
/// The sandbox couldn't be set up; nothing was read.
pub const EXIT_SETUP: u8 = 6;
/// An I/O error on either fd.
pub const EXIT_IO: u8 = 7;

/// One read from either side.
pub const READ_MAX: usize = 64 * 1024;
/// The worker stops reading the guest while this much waits for the node.
pub const TO_NODE_HIGH: usize = PUSH_MAX;

/// Guest bytes in, checked and re-encoded frames out. Pure (no I/O).
pub struct Relay {
    dec: Decoder<GuestFrame>,
    session: GuestSession,
    to_node: Vec<u8>,
}

impl Relay {
    pub fn new(caps: Caps) -> Self {
        Relay {
            dec: Decoder::new(),
            session: GuestSession::new(caps),
            to_node: Vec::new(),
        }
    }

    /// Take bytes from the guest. An error is final: the worker stops.
    pub fn on_guest(&mut self, bytes: &[u8]) -> Result<(), ProtoError> {
        self.dec.push(bytes)?;
        while let Some(f) = self.dec.next()? {
            // Encode first (`feed` takes the frame); a frame the session
            // refuses is never queued.
            let wire = f.encode()?;
            self.session.feed(f)?;
            self.to_node.extend_from_slice(&wire);
        }
        Ok(())
    }

    /// The guest's stream ended: fine only after `Exit` or `Fail`.
    pub fn on_guest_eof(&mut self) -> Result<(), ProtoError> {
        self.dec.finish()?;
        if self.session.ended() {
            Ok(())
        } else {
            Err(ProtoError::Truncated)
        }
    }

    /// The guest sent its last frame.
    pub fn ended(&self) -> bool {
        self.session.ended()
    }

    /// Bytes waiting for the node.
    pub fn to_node(&self) -> &[u8] {
        &self.to_node
    }

    /// `n` bytes went to the node.
    pub fn sent(&mut self, n: usize) {
        self.to_node.drain(..n.min(self.to_node.len()));
    }
}

fn wipe(b: &mut [u8]) {
    zeroize::Zeroize::zeroize(b);
}

fn proto_exit(e: &ProtoError) -> u8 {
    if matches!(e, ProtoError::Truncated) {
        EXIT_GUEST_TRUNCATED
    } else {
        EXIT_GUEST_PROTOCOL
    }
}

/// Relay between the two streams until the guest's last frame reaches the
/// node, or something ends it; returns the exit code. Both streams must
/// be non-blocking. No sandbox here ([`worker_main`] adds it), so it runs
/// in tests too.
pub fn relay_loop<G, N>(guest: &mut G, node: &mut N, caps: Caps) -> u8
where
    G: Read + Write + std::os::fd::AsRawFd,
    N: Read + Write + std::os::fd::AsRawFd,
{
    let mut relay = Relay::new(caps);
    let mut rbuf = vec![0u8; READ_MAX];
    // Node bytes on their way to the guest: one fixed buffer, wiped after
    // each write.
    let mut down = vec![0u8; READ_MAX];
    let (mut down_lo, mut down_hi) = (0usize, 0usize);
    let mut guest_open = true;
    let code = loop {
        if relay.ended() && relay.to_node().is_empty() {
            break EXIT_OK;
        }
        let mut g_ev: libc::c_short = 0;
        let mut n_ev: libc::c_short = 0;
        if guest_open && !relay.ended() && relay.to_node().len() < TO_NODE_HIGH {
            g_ev |= libc::POLLIN;
        }
        if guest_open && down_lo < down_hi {
            g_ev |= libc::POLLOUT;
        }
        if down_lo == down_hi {
            n_ev |= libc::POLLIN;
        }
        if !relay.to_node().is_empty() {
            n_ev |= libc::POLLOUT;
        }
        // A side with nothing to wait for is left out (fd -1), so a hung-up
        // peer can't make poll return at once forever.
        let fd_or_skip = |fd: i32, ev: libc::c_short| if ev == 0 { -1 } else { fd };
        let mut fds = [
            libc::pollfd {
                fd: fd_or_skip(guest.as_raw_fd(), g_ev),
                events: g_ev,
                revents: 0,
            },
            libc::pollfd {
                fd: fd_or_skip(node.as_raw_fd(), n_ev),
                events: n_ev,
                revents: 0,
            },
        ];
        // SAFETY: `fds` is a live array of two pollfds for the call.
        let r = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if r < 0 {
            if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                continue;
            }
            break EXIT_IO;
        }
        let (g_re, n_re) = (fds[0].revents, fds[1].revents);
        let bad = libc::POLLERR | libc::POLLNVAL;

        // Node → guest.
        if n_re & (libc::POLLIN | libc::POLLHUP | bad) != 0 && down_lo == down_hi {
            match node.read(&mut down) {
                Ok(0) => break EXIT_NODE_GONE,
                Ok(n) => (down_lo, down_hi) = (0, n),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => break EXIT_NODE_GONE,
            }
        }
        if guest_open && down_lo < down_hi && g_re & (libc::POLLOUT | libc::POLLHUP | bad) != 0 {
            match guest.write(&down[down_lo..down_hi]) {
                Ok(n) => {
                    down_lo += n;
                    if down_lo == down_hi {
                        wipe(&mut down[..down_hi]);
                        (down_lo, down_hi) = (0, 0);
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                // The guest went away (its read side says how): drop what
                // was meant for it.
                Err(_) => {
                    wipe(&mut down[..down_hi]);
                    (down_lo, down_hi) = (0, 0);
                }
            }
        }

        // Guest → node.
        if guest_open && g_ev & libc::POLLIN != 0 && g_re & (libc::POLLIN | libc::POLLHUP | bad) != 0 {
            match guest.read(&mut rbuf) {
                Ok(0) => {
                    guest_open = false;
                    if let Err(e) = relay.on_guest_eof() {
                        break proto_exit(&e);
                    }
                }
                Ok(n) => {
                    if let Err(e) = relay.on_guest(&rbuf[..n]) {
                        break proto_exit(&e);
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => {
                    guest_open = false;
                    if let Err(e) = relay.on_guest_eof() {
                        break proto_exit(&e);
                    }
                }
            }
        }
        if !relay.to_node().is_empty() && n_re & (libc::POLLOUT | bad) != 0 {
            match node.write(relay.to_node()) {
                Ok(n) => relay.sent(n),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => break EXIT_NODE_GONE,
            }
        }
    };
    // Every way out of the loop comes here: nothing of the job stays in
    // the worker's buffers.
    wipe(&mut down);
    wipe(&mut rbuf);
    code
}

/// Set `O_NONBLOCK` on a fd.
pub fn set_nonblocking(fd: i32) -> std::io::Result<()> {
    // SAFETY: fcntl with integer arguments on a fd we were given.
    let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if fl < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: as above.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub use linux::{fds_above_stderr, filter_program, install_filter, no_dumps, worker_main, Word, Words};

#[cfg(target_os = "linux")]
mod linux {
    use std::os::fd::{FromRawFd, OwnedFd};

    use super::*;

    // The assembler and constants are jobsec's (one to review); the
    // policy is here.
    use crate::jobsec::filter::{assemble, Ins, OFF_ARCH, OFF_ARG0_LO, OFF_NR, RET_ALLOW, RET_KILL_PROCESS, X32_SYSCALL_BIT};

    /// `mmap`'s third argument (`prot`), its low half.
    const OFF_ARG2_LO: u32 = OFF_ARG0_LO + 2 * 8;

    #[cfg(target_arch = "x86_64")]
    const AUDIT_ARCH: u32 = crate::jobsec::filter::AUDIT_ARCH_X86_64;
    #[cfg(target_arch = "aarch64")]
    const AUDIT_ARCH: u32 = crate::jobsec::filter::AUDIT_ARCH_AARCH64;

    /// The syscalls the worker may make once it has read its first byte.
    pub fn allowed() -> Vec<(&'static str, i64)> {
        let mut v: Vec<(&'static str, i64)> = vec![
            ("read", libc::SYS_read),
            ("write", libc::SYS_write),
            ("ppoll", libc::SYS_ppoll),
            ("munmap", libc::SYS_munmap),
            ("mremap", libc::SYS_mremap),
            ("brk", libc::SYS_brk),
            ("madvise", libc::SYS_madvise),
            ("rt_sigreturn", libc::SYS_rt_sigreturn),
            ("clock_gettime", libc::SYS_clock_gettime),
            ("exit", libc::SYS_exit),
            ("exit_group", libc::SYS_exit_group),
        ];
        #[cfg(target_arch = "x86_64")]
        v.push(("poll", libc::SYS_poll));
        v
    }

    /// One `sock_filter` (code, jt, jf, k).
    pub type Word = (u16, u8, u8, u32);
    pub type Words = Vec<Word>;

    const L_ALLOW: usize = 0;
    const L_KILL: usize = 1;
    const L_MMAP: usize = 2;

    /// The allowlist as `sock_filter` words. The wrong ABI (i386, or x32 on
    /// x86_64) is killed too.
    pub fn filter_program() -> Result<Words, String> {
        let mut p = vec![Ins::Ld(OFF_ARCH), Ins::Jeq(AUDIT_ARCH, None, Some(L_KILL)), Ins::Ld(OFF_NR)];
        if cfg!(target_arch = "x86_64") {
            p.push(Ins::Jge(X32_SYSCALL_BIT, Some(L_KILL), None));
        }
        for (_, nr) in allowed() {
            p.push(Ins::Jeq(nr as u32, Some(L_ALLOW), None));
        }
        p.push(Ins::Jeq(libc::SYS_mmap as u32, Some(L_MMAP), Some(L_KILL)));
        p.push(Ins::Label(L_MMAP));
        p.push(Ins::Ld(OFF_ARG2_LO));
        p.push(Ins::Jset(libc::PROT_EXEC as u32, Some(L_KILL), Some(L_ALLOW)));
        p.push(Ins::Label(L_ALLOW));
        p.push(Ins::Ret(RET_ALLOW));
        p.push(Ins::Label(L_KILL));
        p.push(Ins::Ret(RET_KILL_PROCESS));
        assemble(&p)
    }

    /// `NoNewPrivileges`, then the allowlist, on this process (every
    /// thread). The words are built by the caller first, so nothing after
    /// the filter allocates for it.
    pub fn install_filter(words: &[Word]) -> Result<(), String> {
        let mut f: Vec<libc::sock_filter> = words.iter().map(|&(code, jt, jf, k)| libc::sock_filter { code, jt, jf, k }).collect();
        let prog = libc::sock_fprog {
            len: u16::try_from(f.len()).map_err(|_| "filter too long".to_string())?,
            filter: f.as_mut_ptr(),
        };
        // SAFETY: plain prctl with integer arguments.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return Err(format!("no_new_privs: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: `prog` points at `f`, alive for the call; the kernel copies it.
        let r = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                libc::SECCOMP_FILTER_FLAG_TSYNC,
                &prog as *const libc::sock_fprog,
            )
        };
        if r != 0 {
            return Err(format!("seccomp: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn is_socket(fd: i32) -> bool {
        // SAFETY: fstat into a zeroed stat we own.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        (unsafe { libc::fstat(fd, &mut st) } == 0) && (st.st_mode & libc::S_IFMT) == libc::S_IFSOCK
    }

    /// No core file and not dumpable (Steward, 12-03): a filter kill or a
    /// panic never writes the job's secrets to disk, and no process of the
    /// same uid can ptrace it or read its /proc files.
    pub fn no_dumps() -> Result<(), String> {
        let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: setrlimit from a struct we own.
        if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &zero) } != 0 {
            return Err(format!("RLIMIT_CORE: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: plain prctl with integer arguments.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
            return Err(format!("PR_SET_DUMPABLE: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    /// Root starts the worker with exactly `k2-node vm-worker <uid> <gid>`
    /// and no environment name but [`ENV_ALLOWED`] (Steward, 12-03):
    /// nothing of k2-node's, root's or the job's carries in. Anything else
    /// and it sets nothing up.
    fn check_invocation() -> Result<(u32, u32), String> {
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(2).collect();
        let ids = ids_arg(&args)?;
        env_ok(std::env::vars_os().map(|(k, _)| k))?;
        Ok(ids)
    }

    /// The fds open above stderr, from `/proc/self/fd` (a process can
    /// always list its own, dumpable or not), the listing's own fd left
    /// out: how many, the first 16 in `out`. Allocation-free, so a forked
    /// test child can call it. Unreadable is an error (the caller refuses).
    pub fn fds_above_stderr(out: &mut [i32; 16]) -> Result<usize, i32> {
        let err = || std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        // SAFETY: opening a directory by a constant path.
        let dfd = unsafe { libc::open(c"/proc/self/fd".as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        if dfd < 0 {
            return Err(err());
        }
        let mut n = 0usize;
        let mut buf = [0u8; 4096];
        let r = loop {
            // SAFETY: getdents64 into a buffer we own.
            let got = unsafe { libc::syscall(libc::SYS_getdents64, dfd, buf.as_mut_ptr(), buf.len()) };
            if got < 0 {
                break Err(err());
            }
            if got == 0 {
                break Ok(n);
            }
            let mut off = 0usize;
            while off < got as usize {
                // linux_dirent64: u64 ino, i64 off, u16 reclen, u8 type, name.
                let reclen = u16::from_ne_bytes([buf[off + 16], buf[off + 17]]) as usize;
                let name = &buf[off + 19..off + reclen];
                let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
                let fd = (!name.is_empty() && name.iter().all(u8::is_ascii_digit))
                    .then(|| name.iter().try_fold(0i32, |a, &b| a.checked_mul(10)?.checked_add((b - b'0') as i32)))
                    .flatten();
                if let Some(fd) = fd.filter(|&fd| fd > 2 && fd != dfd) {
                    if n < out.len() {
                        out[n] = fd;
                    }
                    n += 1;
                }
                off += reclen;
            }
        };
        // SAFETY: our own fd.
        unsafe { libc::close(dfd) };
        r
    }

    /// The setup's last step, with the filter on: the status fd opened
    /// before it is read once (read is on the list; open isn't).
    fn read_filtered_status(fd: &mut std::fs::File) -> Result<(), String> {
        let mut buf = [0u8; 4096];
        let mut n = 0;
        loop {
            match fd.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("status after the filter: {e}")),
            }
            if n == buf.len() {
                return Err("status after the filter is over 4 KiB".into());
            }
        }
        check_filtered(std::str::from_utf8(&buf[..n]).map_err(|_| "status is not UTF-8".to_string())?)
    }

    struct Ready {
        guest: OwnedFd,
        node: OwnedFd,
        status: std::fs::File,
        words: Words,
    }

    fn setup() -> Result<Ready, String> {
        no_dumps()?;
        let (uid, gid) = check_invocation()?;
        // Exactly fds 0-2: anything more was not root's doing, so refuse.
        let mut extra = [0i32; 16];
        let n = fds_above_stderr(&mut extra).map_err(|e| format!("/proc/self/fd: errno {e}"))?;
        if n > 0 {
            return Err(format!("{n} fds open past stderr: {:?}", &extra[..n.min(extra.len())]));
        }
        let status = std::fs::read_to_string("/proc/self/status").map_err(|e| format!("/proc/self/status: {e}"))?;
        check_status(&status, uid, gid)?;
        for fd in [GUEST_FD, NODE_FD] {
            if !is_socket(fd) {
                return Err(format!("fd {fd} is not a socket"));
            }
            set_nonblocking(fd).map_err(|e| format!("fd {fd}: {e}"))?;
        }
        let words = filter_program()?;
        // Opened now, read once the filter is on.
        let status = std::fs::File::open("/proc/self/status").map_err(|e| format!("/proc/self/status: {e}"))?;
        // SAFETY: 0 and 1 are open sockets (checked above) that only we own.
        let (guest, node) = unsafe { (OwnedFd::from_raw_fd(GUEST_FD), OwnedFd::from_raw_fd(NODE_FD)) };
        Ok(Ready { guest, node, status, words })
    }

    /// `k2-node vm-worker`: sandbox, relay, then `_exit` (no atexit work
    /// under the filter). Never returns.
    pub fn worker_main() -> ! {
        let code = match setup() {
            Err(e) => {
                eprintln!("k2-node vm-worker: {e}");
                EXIT_SETUP
            }
            Ok(r) => {
                let mut guest = std::fs::File::from(r.guest);
                let mut node = std::fs::File::from(r.node);
                let mut status = r.status;
                let code = match install_filter(&r.words) {
                    Err(e) => {
                        eprintln!("k2-node vm-worker: {e}");
                        EXIT_SETUP
                    }
                    Ok(()) => match read_filtered_status(&mut status) {
                        // write(2) is on the list.
                        Err(e) => {
                            eprintln!("k2-node vm-worker: {e}");
                            EXIT_SETUP
                        }
                        Ok(()) => relay_loop(&mut guest, &mut node, Caps::default()),
                    },
                };
                // `close` isn't on the list: the fds go with the process.
                std::mem::forget(guest);
                std::mem::forget(node);
                std::mem::forget(status);
                code
            }
        };
        // SAFETY: _exit ends the process at once (exit_group).
        unsafe { libc::_exit(code as i32) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k5_guest_proto::{ArtifactStart, Exit, Ready, Stats, PROTO};
    use std::os::unix::net::UnixStream;

    fn job() -> Vec<u8> {
        let mut b = Vec::new();
        for f in [
            GuestFrame::Ready(Ready {
                proto: PROTO,
                guest_version: "0.1.0".into(),
            }),
            GuestFrame::Out(k5_guest_proto::STDOUT, b"hello\n".to_vec()),
            GuestFrame::Stats(Stats {
                cpu_ms: Some(5),
                peak_rss_bytes: None,
                disk_used_bytes: None,
            }),
            GuestFrame::ArtifactStart(ArtifactStart {
                name: "out/a.txt".into(),
                size: 3,
            }),
            GuestFrame::ArtifactChunk(b"abc".to_vec()),
            GuestFrame::ArtifactEnd,
            GuestFrame::Exit(Exit {
                code: Some(0),
                signal: None,
                oom_in_guest: false,
                timed_out: false,
            }),
        ] {
            b.extend(f.encode().unwrap());
        }
        b
    }

    #[test]
    fn the_relay_passes_a_whole_job_unchanged() {
        let mut r = Relay::new(Caps::default());
        let j = job();
        for c in j.chunks(7) {
            r.on_guest(c).unwrap();
        }
        assert!(r.ended());
        r.on_guest_eof().unwrap();
        assert_eq!(r.to_node(), &j[..], "canonical frames re-encode byte for byte");
    }

    #[test]
    fn only_root_s_environment_names_pass() {
        assert!(env_ok(Vec::<&str>::new()).is_ok());
        assert!(env_ok(["MEMORY_PRESSURE_WATCH"]).is_ok());
        for bad in [
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "CREDENTIALS_DIRECTORY",
            "NOTIFY_SOCKET",
            "LISTEN_FDS",
            "PATH",
            "K2_ANYTHING",
            "memory_pressure_watch",
        ] {
            assert!(env_ok(["MEMORY_PRESSURE_WATCH", bad]).is_err(), "{bad}");
        }
        assert!(env_ok(["MEMORY_PRESSURE_WATCH", "MEMORY_PRESSURE_WATCH"]).is_err(), "twice");
    }

    #[test]
    fn the_ids_come_from_argv_exactly() {
        let a = |v: &[&str]| v.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(ids_arg(&a(&["2000000002", "2000000000"])), Ok((2_000_000_002, 2_000_000_000)));
        let bad: [&[&str]; 10] = [
            &[],
            &["1"],
            &["1", "2", "3"],
            &["0", "2"],
            &["1", "0"],
            &["01", "2"],
            &["+1", "2"],
            &["1 ", "2"],
            &["", "2"],
            &["4294967296", "2"],
        ];
        for b in bad {
            assert!(ids_arg(&a(b)).is_err(), "{b:?}");
        }
    }

    /// `/proc/self/status` as setpriv leaves it (seen on a pool host, 12-03).
    const GOOD: &str = "Name:\tk2-node\nUmask:\t0022\nUid:\t2000000002\t2000000002\t2000000002\t2000000002\n\
Gid:\t2000000000\t2000000000\t2000000000\t2000000000\nGroups:\t2000000000 \nNoNewPrivs:\t1\nSeccomp:\t0\n\
CapInh:\t0000000000000000\nCapPrm:\t0000000000000000\nCapEff:\t0000000000000000\n\
CapBnd:\t0000000000000000\nCapAmb:\t0000000000000000\n";

    #[test]
    fn the_status_must_show_the_exact_drop() {
        let (u, g) = (2_000_000_002, 2_000_000_000);
        check_status(GOOD, u, g).unwrap();
        // A planted wrong uid or gid in argv: refused.
        assert!(check_status(GOOD, u + 1, g).is_err());
        assert!(check_status(GOOD, u, g + 1).is_err());
        let swap = |from: &str, to: &str| {
            assert_eq!(GOOD.matches(from).count(), 1, "{from}");
            GOOD.replacen(from, to, 1)
        };
        for (from, to) in [
            ("Uid:\t2000000002\t2000000002", "Uid:\t0\t2000000002"),
            ("2000000002\t2000000002\n", "2000000002\t0\n"),
            ("Gid:\t2000000000\t2000000000", "Gid:\t2000000000\t0"),
            ("Groups:\t2000000000 ", "Groups:\t "),
            ("Groups:\t2000000000 ", "Groups:\t2000000000 27 "),
            ("CapInh:\t0000000000000000", "CapInh:\t0000000000200100"),
            ("CapPrm:\t0000000000000000", "CapPrm:\t0000000000000001"),
            ("CapEff:\t0000000000000000", "CapEff:\t0000000000000001"),
            ("CapBnd:\t0000000000000000", "CapBnd:\t000001ffffffffff"),
            ("CapAmb:\t0000000000000000", "CapAmb:\t0000000000000400"),
            ("NoNewPrivs:\t1", "NoNewPrivs:\t0"),
            ("NoNewPrivs:\t1\n", ""),
            ("Umask:\t0022", "Uid:\t1\t1\t1\t1"),
        ] {
            assert!(check_status(&swap(from, to), u, g).is_err(), "{from} -> {to}");
        }
        assert!(check_filtered(GOOD).is_err(), "Seccomp 0 is not filtered");
        check_filtered(&GOOD.replace("Seccomp:\t0", "Seccomp:\t2")).unwrap();
    }

    #[test]
    fn the_relay_queues_nothing_it_refused() {
        let mut r = Relay::new(Caps::default());
        // Out before Ready: an order error; nothing reaches the node.
        let f = GuestFrame::Out(k5_guest_proto::STDOUT, b"x".to_vec()).encode().unwrap();
        assert!(r.on_guest(&f).is_err());
        assert!(r.to_node().is_empty());
        // And it stays spent.
        assert!(r.on_guest(&job()).is_err());
    }

    #[test]
    fn eof_before_exit_is_truncated() {
        let mut r = Relay::new(Caps::default());
        let j = job();
        r.on_guest(&j[..j.len() / 2]).unwrap();
        assert!(matches!(r.on_guest_eof(), Err(ProtoError::Truncated)));
    }

    fn pair() -> (UnixStream, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        (a, b)
    }

    /// The loop over real sockets: the guest's job reaches the node
    /// unchanged, the node's bytes reach the guest, and it ends OK.
    #[test]
    fn the_loop_relays_both_ways() {
        let (mut g_w, mut g_far) = pair();
        let (mut n_w, mut n_far) = pair();
        let t = std::thread::spawn(move || relay_loop(&mut g_w, &mut n_w, Caps::default()));
        let down = b"host frames, unparsed".to_vec();
        n_far.write_all(&down).unwrap();
        let mut got = vec![0u8; down.len()];
        g_far.read_exact(&mut got).unwrap();
        assert_eq!(got, down);
        g_far.write_all(&job()).unwrap();
        let mut up = vec![0u8; job().len()];
        n_far.read_exact(&mut up).unwrap();
        assert_eq!(up, job());
        assert_eq!(t.join().unwrap(), EXIT_OK);
    }

    #[test]
    fn the_loop_stops_on_a_bad_guest_and_a_short_one() {
        let (mut g_w, mut g_far) = pair();
        let (mut n_w, n_far) = pair();
        let t = std::thread::spawn(move || relay_loop(&mut g_w, &mut n_w, Caps::default()));
        g_far.write_all(&(u32::MAX).to_be_bytes()).unwrap();
        g_far.write_all(&[0x42]).unwrap();
        assert_eq!(t.join().unwrap(), EXIT_GUEST_PROTOCOL);
        drop(n_far);

        let (mut g_w, mut g_far) = pair();
        let (mut n_w, mut n_far) = pair();
        let t = std::thread::spawn(move || relay_loop(&mut g_w, &mut n_w, Caps::default()));
        let j = job();
        g_far.write_all(&j[..20]).unwrap();
        drop(g_far);
        assert_eq!(t.join().unwrap(), EXIT_GUEST_TRUNCATED);
        let mut rest = Vec::new();
        n_far.set_nonblocking(true).unwrap();
        let _ = n_far.read_to_end(&mut rest);
        assert!(rest.len() <= 20);
    }

    #[test]
    fn the_loop_ends_when_the_node_goes() {
        let (mut g_w, _g_far) = pair();
        let (mut n_w, n_far) = pair();
        let t = std::thread::spawn(move || relay_loop(&mut g_w, &mut n_w, Caps::default()));
        drop(n_far);
        assert_eq!(t.join().unwrap(), EXIT_NODE_GONE);
    }

    #[cfg(target_os = "linux")]
    mod filter {
        use super::super::*;

        fn child_status(words: &[Word], what: i32) -> i32 {
            // Built before the fork: the child only makes syscalls.
            let path = c"/etc/hostname";
            // SAFETY: the child calls only async-signal-safe syscalls, then _exit.
            let pid = unsafe { libc::fork() };
            assert!(pid >= 0);
            if pid == 0 {
                if no_dumps().is_err() || install_filter(words).is_err() {
                    unsafe { libc::_exit(90) };
                }
                unsafe {
                    match what {
                        0 => {
                            libc::write(2, b"".as_ptr().cast(), 0);
                        }
                        1 => {
                            libc::openat(libc::AT_FDCWD, path.as_ptr(), libc::O_RDONLY);
                        }
                        2 => {
                            libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
                        }
                        3 => {
                            libc::mmap(
                                std::ptr::null_mut(),
                                4096,
                                libc::PROT_READ | libc::PROT_EXEC,
                                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                                -1,
                                0,
                            );
                        }
                        4 => {
                            libc::mmap(
                                std::ptr::null_mut(),
                                4096,
                                libc::PROT_READ | libc::PROT_WRITE,
                                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                                -1,
                                0,
                            );
                        }
                        _ => {
                            libc::syscall(libc::SYS_getpid);
                        }
                    }
                    libc::_exit(0)
                }
            }
            let mut st = 0;
            // SAFETY: waiting for our own child.
            unsafe { libc::waitpid(pid, &mut st, 0) };
            st
        }

        #[test]
        fn no_dumps_takes() {
            // SAFETY: the child calls only setrlimit, prctl, getrlimit and _exit.
            let pid = unsafe { libc::fork() };
            assert!(pid >= 0);
            if pid == 0 {
                unsafe {
                    if no_dumps().is_err() {
                        libc::_exit(80);
                    }
                    if libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) != 0 {
                        libc::_exit(81);
                    }
                    let mut l = libc::rlimit { rlim_cur: 1, rlim_max: 1 };
                    if libc::getrlimit(libc::RLIMIT_CORE, &mut l) != 0 || l.rlim_cur != 0 || l.rlim_max != 0 {
                        libc::_exit(82);
                    }
                    libc::_exit(0)
                }
            }
            let mut st = 0;
            // SAFETY: waiting for our own child.
            unsafe { libc::waitpid(pid, &mut st, 0) };
            assert!(libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0, "status {st}");
        }

        /// The fd check sees what a parent left open (a forked child, so
        /// the test's own fds don't count).
        #[test]
        fn an_fd_past_stderr_is_seen() {
            // SAFETY: the child calls only close_range, open, getdents64,
            // close, dup2 and _exit.
            let pid = unsafe { libc::fork() };
            assert!(pid >= 0);
            if pid == 0 {
                unsafe {
                    if libc::syscall(libc::SYS_close_range, 3 as libc::c_uint, libc::c_uint::MAX, 0 as libc::c_uint) != 0 {
                        libc::_exit(80);
                    }
                    let mut out = [0i32; 16];
                    if fds_above_stderr(&mut out) != Ok(0) {
                        libc::_exit(81);
                    }
                    if libc::dup2(2, 9) < 0 || libc::dup2(2, 40) < 0 {
                        libc::_exit(82);
                    }
                    if fds_above_stderr(&mut out) != Ok(2) || !(out[..2] == [9, 40] || out[..2] == [40, 9]) {
                        libc::_exit(83);
                    }
                    libc::_exit(0)
                }
            }
            let mut st = 0;
            // SAFETY: waiting for our own child.
            unsafe { libc::waitpid(pid, &mut st, 0) };
            assert!(libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0, "status {st}");
        }

        #[test]
        fn the_worker_filter_allows_its_list_and_kills_the_rest() {
            let w = filter_program().unwrap();
            let ok = |st: i32| libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0;
            // Killed by the filter, and no core written (no_dumps).
            let killed = |st: i32| libc::WIFSIGNALED(st) && libc::WTERMSIG(st) == libc::SIGSYS && !libc::WCOREDUMP(st);
            assert!(ok(child_status(&w, 0)), "write is allowed");
            assert!(ok(child_status(&w, 4)), "mmap without exec is allowed");
            assert!(killed(child_status(&w, 1)), "openat kills");
            assert!(killed(child_status(&w, 2)), "socket kills");
            assert!(killed(child_status(&w, 3)), "executable mmap kills");
            assert!(killed(child_status(&w, 5)), "getpid kills (not on the list)");
        }
    }
}
