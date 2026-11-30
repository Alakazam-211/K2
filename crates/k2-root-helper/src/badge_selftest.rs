//! The kernel checks' load-time test (Linux, root). Two throwaway cgroups
//! under the fenced slice, `k2b-selftest-<id>x.scope` and `…y.scope`, play
//! agents X and Y (ids 1 and 2, below the first real agent id, so their
//! refusals are never counted). They carry `k2b_dev` only: no terminal
//! device rule, no socket supervisor, so every refusal below is the
//! programs' own. A forked copy of the helper sits in each (root, so file
//! permissions never refuse first) and runs the steps it is sent; the
//! helper itself is the outside.
//!
//! Every refused row has a control: an allowed caller reaching the same
//! socket or pty, which must succeed (a refusal alone could also be a dead
//! listener). A row that can't run is a failure. Everything made is
//! removed on every path.

use std::ffi::{CString, OsStr, OsString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;

use k2_root_proto::agent_badge::{SELFTEST_PREFIX, SELFTEST_X, SELFTEST_Y};
use k2_root_proto::agent_scope::Kind;

use crate::badge_sys::{prog_attach, Maps};
use crate::ctx::Ctx;
use crate::fsx::Dir;

const ECONNREFUSED: i32 = libc::ECONNREFUSED;
const EPERM: i32 = libc::EPERM;

/// What an actor is asked to do.
#[derive(Clone, Debug)]
pub enum Step {
    /// Bind (and listen, for stream and seqpacket) a socket at the path.
    Listen(char, String),
    /// A new socket of that kind connects (stream, seqpacket) or sends (datagram).
    Reach(char, String),
    /// An inherited descriptor (made outside) connects or sends.
    ReachWithFd(char, RawFd, String),
    /// A descriptor received by SCM_RIGHTS connects or sends.
    ReachWithReceived(char, String),
    /// Open a device by path (read and write).
    Open(String),
    /// Make a pty through /dev/ptmx and keep it; answers its number.
    MakePty,
    /// Close the last descriptor kept (a pty made last frees its number).
    FreeLast,
    Exit,
}

impl Step {
    fn line(&self) -> String {
        match self {
            Step::Listen(k, p) => format!("listen {k} {p}\n"),
            Step::Reach(k, p) => format!("reach {k} {p}\n"),
            Step::ReachWithFd(k, fd, p) => format!("reachfd {k} {fd} {p}\n"),
            Step::ReachWithReceived(k, p) => format!("reachrecv {k} {p}\n"),
            Step::Open(p) => format!("open {p}\n"),
            Step::MakePty => "mkpty\n".into(),
            Step::FreeLast => "freelast\n".into(),
            Step::Exit => "exit\n".into(),
        }
    }

    fn parse(l: &str) -> Option<Step> {
        let w: Vec<&str> = l.split(' ').collect();
        let kind = |s: &str| s.chars().next().filter(|c| matches!(c, 's' | 'q' | 'd'));
        Some(match w.as_slice() {
            ["listen", k, p] => Step::Listen(kind(k)?, p.to_string()),
            ["reach", k, p] => Step::Reach(kind(k)?, p.to_string()),
            ["reachfd", k, fd, p] => Step::ReachWithFd(kind(k)?, fd.parse().ok()?, p.to_string()),
            ["reachrecv", k, p] => Step::ReachWithReceived(kind(k)?, p.to_string()),
            ["open", p] => Step::Open(p.to_string()),
            ["mkpty"] => Step::MakePty,
            ["freelast"] => Step::FreeLast,
            ["exit"] => Step::Exit,
            _ => return None,
        })
    }
}

fn sock_type(k: char) -> i32 {
    match k {
        's' => libc::SOCK_STREAM,
        'q' => libc::SOCK_SEQPACKET,
        _ => libc::SOCK_DGRAM,
    }
}

fn addr(path: &str) -> Option<(libc::sockaddr_un, libc::socklen_t)> {
    // SAFETY: an all-zero sockaddr_un is valid.
    let mut a: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    a.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let b = path.as_bytes();
    if b.len() >= a.sun_path.len() {
        return None;
    }
    for (i, c) in b.iter().enumerate() {
        a.sun_path[i] = *c as libc::c_char;
    }
    let len = std::mem::size_of::<libc::sa_family_t>() + b.len() + 1;
    Some((a, len as libc::socklen_t))
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(-1)
}

/// Connect (stream, seqpacket) or send one byte (datagram) on `fd`.
fn reach_on(fd: RawFd, k: char, path: &str) -> Result<u32, i32> {
    let (a, len) = addr(path).ok_or(libc::ENAMETOOLONG)?;
    let p = &a as *const libc::sockaddr_un as *const libc::sockaddr;
    // SAFETY: a valid descriptor, address and length.
    let r = unsafe {
        if k == 'd' {
            libc::sendto(fd, b"x".as_ptr().cast(), 1, 0, p, len) as i32
        } else {
            libc::connect(fd, p, len)
        }
    };
    if r < 0 {
        Err(errno())
    } else {
        Ok(0)
    }
}

pub(crate) fn new_socket(k: char) -> Result<OwnedFd, i32> {
    // SAFETY: plain socket(2).
    let fd = unsafe { libc::socket(libc::AF_UNIX, sock_type(k) | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(errno());
    }
    // SAFETY: a fresh descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Receive one descriptor by SCM_RIGHTS on `ctl`.
fn recv_fd(ctl: RawFd) -> Result<OwnedFd, i32> {
    let mut byte = [0u8; 1];
    let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
    let mut cbuf = [0u8; 64];
    // SAFETY: an all-zero msghdr is valid; the buffers outlive the call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cbuf.as_mut_ptr().cast();
    msg.msg_controllen = cbuf.len() as _;
    // SAFETY: as above.
    if unsafe { libc::recvmsg(ctl, &mut msg, libc::MSG_CMSG_CLOEXEC) } < 0 {
        return Err(errno());
    }
    // SAFETY: walking the control data the kernel just wrote.
    unsafe {
        let c = libc::CMSG_FIRSTHDR(&msg);
        if c.is_null() || (*c).cmsg_level != libc::SOL_SOCKET || (*c).cmsg_type != libc::SCM_RIGHTS {
            return Err(libc::EBADMSG);
        }
        let mut fd: RawFd = -1;
        std::ptr::copy_nonoverlapping(libc::CMSG_DATA(c), (&mut fd as *mut RawFd).cast(), std::mem::size_of::<RawFd>());
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// Send one descriptor by SCM_RIGHTS on `ctl`.
pub(crate) fn send_fd(ctl: RawFd, fd: RawFd) -> Result<(), i32> {
    let mut byte = [b'f'];
    let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
    // SAFETY: CMSG_SPACE is a pure size computation.
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as usize;
    let mut cbuf = vec![0u8; space];
    // SAFETY: an all-zero msghdr is valid; the buffers outlive the call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cbuf.as_mut_ptr().cast();
    msg.msg_controllen = space as _;
    // SAFETY: filling the one control header in our own buffer.
    unsafe {
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
        std::ptr::copy_nonoverlapping((&fd as *const RawFd).cast(), libc::CMSG_DATA(c), std::mem::size_of::<RawFd>());
        if libc::sendmsg(ctl, &msg, 0) < 0 {
            return Err(errno());
        }
    }
    Ok(())
}

/// An actor's own state: the sockets it listens on, the ptys it holds,
/// and (in a forked actor) its end of the descriptor-passing pair.
#[derive(Default)]
pub struct Held {
    fds: Vec<OwnedFd>,
    ctl: Option<RawFd>,
}

/// Run one step; `Ok(value)` or `Err(errno)`.
pub fn exec(h: &mut Held, s: &Step) -> Result<u32, i32> {
    match s {
        Step::Listen(k, p) => {
            let fd = new_socket(*k)?;
            let (a, len) = addr(p).ok_or(libc::ENAMETOOLONG)?;
            // SAFETY: a valid descriptor, address and length.
            if unsafe { libc::bind(fd.as_raw_fd(), &a as *const libc::sockaddr_un as *const libc::sockaddr, len) } < 0 {
                return Err(errno());
            }
            // SAFETY: as above.
            if *k != 'd' && unsafe { libc::listen(fd.as_raw_fd(), 16) } < 0 {
                return Err(errno());
            }
            h.fds.push(fd);
            Ok(0)
        }
        Step::Reach(k, p) => {
            let fd = new_socket(*k)?;
            reach_on(fd.as_raw_fd(), *k, p)
        }
        Step::ReachWithFd(k, fd, p) => reach_on(*fd, *k, p),
        Step::ReachWithReceived(k, p) => {
            let fd = recv_fd(h.ctl.ok_or(libc::EBADF)?)?;
            reach_on(fd.as_raw_fd(), *k, p)
        }
        Step::Open(p) => {
            let c = CString::new(p.as_bytes()).map_err(|_| libc::EINVAL)?;
            // SAFETY: a NUL-terminated path; no O_CREAT.
            let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            if fd < 0 {
                return Err(errno());
            }
            // SAFETY: a fresh descriptor, closed here.
            drop(unsafe { OwnedFd::from_raw_fd(fd) });
            Ok(0)
        }
        Step::MakePty => {
            // SAFETY: a fixed NUL-terminated path; no O_CREAT.
            let fd = unsafe { libc::open(c"/dev/ptmx".as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
            if fd < 0 {
                return Err(errno());
            }
            // SAFETY: a fresh descriptor.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let mut unlock: libc::c_int = 0;
            let mut n: libc::c_uint = 0;
            // SAFETY: TIOCSPTLCK and TIOCGPTN on a pty master, with int buffers.
            unsafe {
                if libc::ioctl(fd.as_raw_fd(), libc::TIOCSPTLCK, &mut unlock as *mut libc::c_int) < 0
                    || libc::ioctl(fd.as_raw_fd(), libc::TIOCGPTN, &mut n as *mut libc::c_uint) < 0
                {
                    return Err(errno());
                }
            }
            h.fds.push(fd);
            Ok(n)
        }
        Step::FreeLast => {
            h.fds.pop().ok_or(libc::EBADF)?;
            Ok(0)
        }
        Step::Exit => Ok(0),
    }
}

/// A forked copy of the helper inside a test scope.
pub(crate) struct Actor {
    pub(crate) pid: libc::pid_t,
    cmd: OwnedFd,
    res: OwnedFd,
    ctl: OwnedFd,
}

fn pipe() -> Result<(OwnedFd, OwnedFd), String> {
    let mut p = [0 as RawFd; 2];
    // SAFETY: pipe2 into a two-int array.
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return Err(format!("pipe: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: two fresh descriptors.
    Ok(unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) })
}

fn write_all(fd: RawFd, b: &[u8]) -> bool {
    let mut at = 0;
    while at < b.len() {
        // SAFETY: writing from a live buffer.
        let n = unsafe { libc::write(fd, b[at..].as_ptr().cast(), b.len() - at) };
        if n <= 0 {
            return false;
        }
        at += n as usize;
    }
    true
}

fn read_line(fd: RawFd) -> Option<String> {
    let mut out = Vec::new();
    loop {
        let mut c = [0u8; 1];
        // SAFETY: reading into a live buffer.
        if unsafe { libc::read(fd, c.as_mut_ptr().cast(), 1) } != 1 {
            return None;
        }
        if c[0] == b'\n' {
            return String::from_utf8(out).ok();
        }
        if out.len() > 8192 {
            return None;
        }
        out.push(c[0]);
    }
}

/// The child: move into the scope (its `cgroup.procs`, opened before the
/// fork), then run steps until `exit`. Never returns.
fn child(procs: RawFd, cmd: RawFd, res: RawFd, ctl: RawFd) -> ! {
    // SAFETY: writing our own pid ("0") into the scope's cgroup.procs.
    let moved = unsafe { libc::write(procs, b"0".as_ptr().cast(), 1) } == 1;
    let mut h = Held { fds: Vec::new(), ctl: Some(ctl) };
    let _ = write_all(res, if moved { b"ready\n" } else { b"notmoved\n" });
    while moved {
        let Some(line) = read_line(cmd) else { break };
        let Some(step) = Step::parse(&line) else {
            let _ = write_all(res, b"err 22\n");
            continue;
        };
        if matches!(step, Step::Exit) {
            break;
        }
        let out = match exec(&mut h, &step) {
            Ok(v) => format!("ok {v}\n"),
            Err(e) => format!("err {e}\n"),
        };
        if !write_all(res, out.as_bytes()) {
            break;
        }
    }
    // SAFETY: leave without running destructors or exit handlers.
    unsafe { libc::_exit(0) }
}

impl Actor {
    pub(crate) fn spawn(procs: &OwnedFd) -> Result<Actor, String> {
        let (cmd_r, cmd_w) = pipe()?;
        let (res_r, res_w) = pipe()?;
        let mut sp = [0 as RawFd; 2];
        // SAFETY: socketpair into a two-int array.
        if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0, sp.as_mut_ptr()) } < 0 {
            return Err(format!("socketpair: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: two fresh descriptors.
        let (ctl_p, ctl_c) = unsafe { (OwnedFd::from_raw_fd(sp[0]), OwnedFd::from_raw_fd(sp[1])) };
        // SAFETY: the helper is single-threaded here; the child only runs
        // `child` (raw calls) and leaves by `_exit`.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(format!("fork: {}", std::io::Error::last_os_error()));
        }
        if pid == 0 {
            child(procs.as_raw_fd(), cmd_r.as_raw_fd(), res_w.as_raw_fd(), ctl_c.as_raw_fd());
        }
        drop((cmd_r, res_w, ctl_c));
        let a = Actor { pid, cmd: cmd_w, res: res_r, ctl: ctl_p };
        match read_line(a.res.as_raw_fd()).as_deref() {
            Some("ready") => Ok(a),
            other => Err(format!("the test actor didn't move into its scope ({other:?})")),
        }
    }

    pub(crate) fn step(&self, s: &Step) -> Result<u32, i32> {
        if !write_all(self.cmd.as_raw_fd(), s.line().as_bytes()) {
            return Err(-1);
        }
        let l = read_line(self.res.as_raw_fd()).ok_or(-1)?;
        match l.split_once(' ') {
            Some(("ok", v)) => v.parse().map_err(|_| -1),
            Some(("err", e)) => Err(e.parse().unwrap_or(-1)),
            _ => Err(-1),
        }
    }

    pub(crate) fn end(self) {
        let _ = write_all(self.cmd.as_raw_fd(), Step::Exit.line().as_bytes());
        for i in 0..50 {
            let mut st = 0;
            // SAFETY: reaping our own child.
            let r = unsafe { libc::waitpid(self.pid, &mut st, libc::WNOHANG) };
            if r == self.pid || r < 0 {
                return;
            }
            if i == 20 {
                // SAFETY: our own child.
                unsafe { libc::kill(self.pid, libc::SIGKILL) };
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// `cgroup.kill`, wait for `populated 0`, remove the cgroup (no link followed).
pub fn remove_scope(_ctx: &Ctx, slice: &Dir, name: &OsStr) -> Result<(), String> {
    let d = match slice.sub(name) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("a test scope: {e}")),
    };
    let _ = d.write_existing(OsStr::new("cgroup.kill"), b"1");
    for _ in 0..100 {
        match d.read_file(OsStr::new("cgroup.events"), 4096) {
            Ok(Some(b)) if crate::agents_scope::populated(&b) == Some(false) => break,
            Ok(None) | Err(_) => break,
            _ => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    }
    drop(d);
    let c = CString::new(name.as_bytes()).map_err(|_| "a test scope name".to_string())?;
    // SAFETY: a valid directory descriptor and name.
    if unsafe { libc::unlinkat(slice.raw(), c.as_ptr(), libc::AT_REMOVEDIR) } < 0 {
        return Err(format!("removing a test scope: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

/// What a row wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    Works,
    Refused(i32),
}

struct Run {
    failures: Vec<String>,
    rows: u32,
}

impl Run {
    fn check(&mut self, what: &str, want: Want, got: Result<u32, i32>) -> Option<u32> {
        self.rows += 1;
        let ok = match (want, &got) {
            (Want::Works, Ok(_)) => true,
            (Want::Refused(e), Err(g)) => e == *g,
            _ => false,
        };
        if !ok {
            self.failures.push(format!("{what}: want {want:?}, got {got:?}"));
        }
        got.ok()
    }
}

/// The test; `Err` names every row that failed.
pub fn run(ctx: &Ctx, maps: &Maps, dev: &OwnedFd) -> Result<(), String> {
    let mut idb = [0u8; 6];
    ctx.rand.fill(&mut idb).map_err(|e| format!("random: {e}"))?;
    let id: String = idb.iter().map(|b| format!("{b:02x}")).collect();
    let slice_abs = format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(Kind::Fenced));
    let slice = ctx.dir(&slice_abs).map_err(|e| format!("the fenced slice: {e}"))?;
    let run_dir = ctx.dir("/run").map_err(|e| format!("/run: {e}"))?;
    let work_name = OsString::from(format!("{SELFTEST_PREFIX}{id}"));
    let names = [OsString::from(format!("{SELFTEST_PREFIX}{id}x.scope")), OsString::from(format!("{SELFTEST_PREFIX}{id}y.scope"))];
    let mut scope_ids: Vec<u64> = Vec::new();
    let res = (|| -> Result<(), String> {
        run_dir.mkdir(&work_name, 0o700).map_err(|e| format!("the test folder: {e}"))?;
        let work = ctx.p(&format!("/run/{}", work_name.to_string_lossy())).to_string_lossy().into_owned();
        let mut procs = Vec::new();
        for (n, agent) in names.iter().zip([SELFTEST_X, SELFTEST_Y]) {
            slice.mkdir(n, 0o755).map_err(|e| format!("a test scope: {e}"))?;
            let d = slice.sub(n).map_err(|e| format!("a test scope: {e}"))?;
            let sid = d.stat_self().map_err(|e| format!("a test scope: {e}"))?.st_ino as u64;
            scope_ids.push(sid);
            maps.enrol(sid, agent).map_err(|e| format!("enrolling a test scope: {e}"))?;
            prog_attach(d.raw(), dev).map_err(|e| format!("attaching k2b_dev to a test scope: {e}"))?;
            let c = CString::new("cgroup.procs").expect("fixed");
            // SAFETY: opening a file beneath an open directory, no link followed.
            let fd = unsafe { libc::openat(d.raw(), c.as_ptr(), libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
            if fd < 0 {
                return Err(format!("a test scope's cgroup.procs: {}", std::io::Error::last_os_error()));
            }
            // SAFETY: a fresh descriptor.
            procs.push(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        rows(maps, &work, &procs)
    })();
    // Cleanup on every path; a scope that can't be removed is a failure.
    let mut left: Vec<String> = Vec::new();
    for n in &names {
        if let Err(e) = remove_scope(ctx, &slice, n) {
            left.push(e);
        }
    }
    for sid in scope_ids {
        let _ = maps.unenrol(sid);
    }
    if let Err(e) = run_dir.remove_tree(&work_name) {
        left.push(format!("removing the test folder: {e}"));
    }
    match (res, left.is_empty()) {
        (Ok(()), true) => Ok(()),
        (Ok(()), false) => Err(left.join("; ")),
        (Err(e), true) => Err(e),
        (Err(e), false) => Err(format!("{e}; and {}", left.join("; "))),
    }
}

fn rows(maps: &Maps, work: &str, procs: &[OwnedFd]) -> Result<(), String> {
    let p = |n: &str| format!("{work}/{n}");
    let mut out = Held::default();
    let mut r = Run { failures: Vec::new(), rows: 0 };
    // Made outside before X exists: inherited by X at the fork.
    let inherited_s = new_socket('s').map_err(|e| format!("socket: {e}"))?;
    let inherited_d = new_socket('d').map_err(|e| format!("socket: {e}"))?;
    let x = Actor::spawn(&procs[0])?;
    let y = Actor::spawn(&procs[1]);
    let y = match y {
        Ok(y) => y,
        Err(e) => {
            x.end();
            return Err(e);
        }
    };
    let res = (|| -> Result<(), String> {
        // Listeners: X's, Y's and the outside's, for each kind.
        for k in ['s', 'q', 'd'] {
            let setup = |who: &str, got: Result<u32, i32>| got.map_err(|e| format!("{who} can't listen ({k}): errno {e}"));
            setup("X", x.step(&Step::Listen(k, p(&format!("x{k}.sock")))))?;
            setup("Y", y.step(&Step::Listen(k, p(&format!("y{k}.sock")))))?;
            setup("the outside", exec(&mut out, &Step::Listen(k, p(&format!("o{k}.sock")))))?;
        }
        let refused = Want::Refused(ECONNREFUSED);
        for k in ['s', 'q', 'd'] {
            let (xs, ys, os) = (p(&format!("x{k}.sock")), p(&format!("y{k}.sock")), p(&format!("o{k}.sock")));
            r.check(&format!("unix {k}: X to a socket X made"), Want::Works, x.step(&Step::Reach(k, xs.clone())));
            r.check(&format!("unix {k}: X to a socket made outside"), refused, x.step(&Step::Reach(k, os.clone())));
            r.check(&format!("unix {k}: control: the outside to its own socket"), Want::Works, exec(&mut out, &Step::Reach(k, os.clone())));
            r.check(&format!("unix {k}: X to Y's socket"), refused, x.step(&Step::Reach(k, ys.clone())));
            r.check(&format!("unix {k}: control: Y to its own socket"), Want::Works, y.step(&Step::Reach(k, ys.clone())));
        }
        // Made outside, used inside.
        let (os, od) = (p("os.sock"), p("od.sock"));
        r.check("made outside, inherited by X: stream to an outside listener", refused, x.step(&Step::ReachWithFd('s', inherited_s.as_raw_fd(), os.clone())));
        r.check("made outside, inherited by X: datagram to an outside socket", refused, x.step(&Step::ReachWithFd('d', inherited_d.as_raw_fd(), od.clone())));
        for k in ['s', 'd'] {
            let fd = new_socket(k).map_err(|e| format!("socket: {e}"))?;
            send_fd(x.ctl.as_raw_fd(), fd.as_raw_fd()).map_err(|e| format!("SCM_RIGHTS: errno {e}"))?;
            r.check(&format!("made outside, received by X (SCM_RIGHTS): {k} to an outside socket"), refused, x.step(&Step::ReachWithReceived(k, if k == 's' { os.clone() } else { od.clone() })));
        }
        r.check("control: the outside to that listener", Want::Works, exec(&mut out, &Step::Reach('s', os.clone())));
        r.check("control: the outside to that datagram socket", Want::Works, exec(&mut out, &Step::Reach('d', od.clone())));

        // Terminals.
        let eperm = Want::Refused(EPERM);
        let n = exec(&mut out, &Step::MakePty).map_err(|e| format!("the outside can't make a pty: errno {e}"))?;
        let pts = |n: u32| format!("/dev/pts/{n}");
        r.check("pty made outside, opened by name from X", eperm, x.step(&Step::Open(pts(n))));
        r.check("control: the outside opens it", Want::Works, exec(&mut out, &Step::Open(pts(n))));
        maps.set_tag(n, SELFTEST_X).map_err(|e| format!("tagging a pty: {e}"))?;
        r.check("that pty after root tags it for X: X opens", Want::Works, x.step(&Step::Open(pts(n))));
        r.check("that pty from Y", eperm, y.step(&Step::Open(pts(n))));
        if let Some(m) = r.check("X makes a pty", Want::Works, x.step(&Step::MakePty)) {
            r.check("X reopens its own pty by name", Want::Works, x.step(&Step::Open(pts(m))));
            r.check("Y opens X's pty", eperm, y.step(&Step::Open(pts(m))));
        }
        // A number past 255: the outside holds ptys until it gets one past
        // 255, then X makes one (the lowest free number is above).
        let mut last = n;
        let mut fillers = 0;
        while last < 256 && fillers < 2000 {
            last = exec(&mut out, &Step::MakePty).map_err(|e| format!("the outside can't make pty {fillers}: errno {e}"))?;
            fillers += 1;
        }
        let mut high = None;
        for _ in 0..3 {
            match x.step(&Step::MakePty) {
                Ok(m) if m >= 256 => {
                    high = Some(m);
                    break;
                }
                Ok(_) => continue,
                Err(e) => return Err(format!("X can't make a high-numbered pty: errno {e}")),
            }
        }
        let h = high.ok_or("the high-number row can't run: X got no pty numbered past 255")?;
        r.check("X opens its own pty numbered past 255 by name", Want::Works, x.step(&Step::Open(pts(h))));
        r.check("Y opens X's pty numbered past 255", eperm, y.step(&Step::Open(pts(h))));
        // Outside the test scopes: untouched.
        r.check("outside: a stream connect", Want::Works, exec(&mut out, &Step::Reach('s', os.clone())));
        r.check("outside: opening its own pty by name", Want::Works, exec(&mut out, &Step::Open(pts(n))));
        let _ = maps.set_tag(n, 0);
        Ok(())
    })();
    x.end();
    y.end();
    drop(out);
    res?;
    if r.failures.is_empty() {
        Ok(())
    } else {
        Err(format!("{} of {} rows failed: {}", r.failures.len(), r.rows, r.failures.join("; ")))
    }
}
