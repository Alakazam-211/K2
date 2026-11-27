//! The `k2-vmm-worker` launch checks that touch the system: the worker's
//! fixed environment, its launch socket's maker, the request read, the
//! cell uid lease, and the bind sources opened without following a link.
//! The pure rules (request format, bounds, shapes, the daemon match) are
//! `k2_root_proto::vmm`.
//!
//! The `k2-vmm-worker` binary includes this file with `#[path]`; the daemon
//! library builds it too (Linux), and its tests run there (the worker
//! binary links libkrun). Only std, libc and k2-root-proto are used.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use k2_root_proto::caller::{DaemonEntry, SystemdQuery};
use k2_root_proto::vmm;

use crate::held_dir::HeldDir;

/// How long the worker waits for the daemon's request.
pub const REQUEST_WAIT: Duration = Duration::from_secs(30);

/// The worker's whole environment. Nothing from the caller's is kept.
pub fn worker_env(_caller: &[(OsString, OsString)]) -> Vec<(OsString, OsString)> {
    [("PATH", vmm::WORKER_PATH), ("LD_LIBRARY_PATH", vmm::LIBKRUN_LIBDIR)]
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

/// Clear the caller's environment and set [`worker_env`]. Called first in
/// the worker's `main`, while it is single-threaded.
pub fn scrub_env() {
    let caller: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    // SAFETY: single-threaded at the top of main; clearenv only drops the
    // process's own environment.
    unsafe { libc::clearenv() };
    for (k, v) in worker_env(&caller) {
        std::env::set_var(k, v);
    }
}

/// The launch socket's descriptor from the worker's argv: exactly
/// `--launch-fd <n>`, `n` above 2. A locator only: what it names is checked
/// by [`admit`].
pub fn launch_fd(args: &[String]) -> Result<RawFd, String> {
    match args {
        [flag, n] if flag == vmm::LAUNCH_FD_FLAG => n
            .parse::<RawFd>()
            .ok()
            .filter(|fd| *fd > 2)
            .ok_or_else(|| format!("{} needs a descriptor number above 2", vmm::LAUNCH_FD_FLAG)),
        _ => Err(format!("the only argument is {} <n>", vmm::LAUNCH_FD_FLAG)),
    }
}

/// Who made a launch socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub pid: i32,
    pub uid: u32,
}

fn sockopt_int(fd: RawFd, opt: libc::c_int) -> io::Result<libc::c_int> {
    let mut v: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `v`/`len` are valid out-buffers of the stated size.
    let rc = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, opt, (&mut v as *mut libc::c_int).cast(), &mut len) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(v)
}

/// `fd` is one end of a Unix stream socketpair, and its `SO_PEERCRED`.
/// Both ends of a socketpair are unnamed: a socket connected to a listener
/// has a named peer, and the end a listener accepted has a name of its own.
pub fn launch_peer(fd: RawFd) -> Result<Peer, String> {
    let ty = sockopt_int(fd, libc::SO_TYPE).map_err(|e| format!("the launch descriptor is not a socket: {e}"))?;
    let domain = sockopt_int(fd, libc::SO_DOMAIN).map_err(|e| format!("the launch descriptor is not a socket: {e}"))?;
    if ty != libc::SOCK_STREAM || domain != libc::AF_UNIX {
        return Err("the launch descriptor is not a Unix stream socket".into());
    }
    // SAFETY: a zeroed sockaddr_un is a valid out-buffer of the stated size.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let mut alen = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    if unsafe { libc::getpeername(fd, (&mut addr as *mut libc::sockaddr_un).cast(), &mut alen) } != 0 {
        return Err(format!("the launch socket has no peer: {}", io::Error::last_os_error()));
    }
    if alen as usize != std::mem::size_of::<libc::sa_family_t>() {
        return Err("the launch socket's peer has a name: it is not the daemon's socketpair".into());
    }
    // SAFETY: a zeroed sockaddr_un is a valid out-buffer of the stated size.
    let mut own: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let mut olen = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    if unsafe { libc::getsockname(fd, (&mut own as *mut libc::sockaddr_un).cast(), &mut olen) } != 0 {
        return Err(format!("the launch socket's own name is unknown: {}", io::Error::last_os_error()));
    }
    if olen as usize != std::mem::size_of::<libc::sa_family_t>() {
        return Err("the launch socket has a name of its own: it is an accepted connection, not the daemon's socketpair".into());
    }
    // SAFETY: a zeroed ucred is a valid out-buffer of the stated size.
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut clen = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut clen)
    };
    if rc != 0 || clen as usize != std::mem::size_of::<libc::ucred>() || cred.pid <= 0 {
        return Err(format!("the launch socket's maker is unknown: {}", io::Error::last_os_error()));
    }
    Ok(Peer { pid: cred.pid, uid: cred.uid })
}

/// Hold the socket's maker with `SO_PEERPIDFD`: the exact process that made
/// the socket, never a pid reused since. Linux 6.5 or later; without it the
/// launch is refused (no `pidfd_open(pid)` fallback).
fn peer_pidfd(fd: RawFd) -> Result<OwnedFd, String> {
    const SO_PEERPIDFD: libc::c_int = 77;
    let mut pfd: libc::c_int = -1;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: valid fd, out-pointer sized for an int.
    let r = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, SO_PEERPIDFD, (&mut pfd as *mut libc::c_int).cast(), &mut len) };
    let err = io::Error::last_os_error();
    peer_pidfd_result(r, pfd, err)
}

/// The rule of [`peer_pidfd`] over the `getsockopt` result.
fn peer_pidfd_result(r: libc::c_int, pfd: libc::c_int, err: io::Error) -> Result<OwnedFd, String> {
    if r == 0 && pfd >= 0 {
        // SAFETY: the kernel just gave us this fd.
        return Ok(unsafe { OwnedFd::from_raw_fd(pfd) });
    }
    Err(format!(
        "the launch check needs SO_PEERPIDFD (Linux 6.5 or later), which this kernel did not give ({err}); refusing"
    ))
}

/// A pidfd polls readable once its process has exited.
fn pidfd_alive(pfd: &OwnedFd) -> bool {
    let mut p = libc::pollfd { fd: pfd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd, zero timeout.
    unsafe { libc::poll(&mut p, 1, 0) == 0 }
}

/// The caller check: the launch socket `fd` was made by the main process
/// of a system-scope daemon unit named in `daemons`, and `real_uid` (the
/// worker's `getuid()`) is that daemon's user. The maker is held with a
/// pidfd across the systemd lookup, so a pid reused meanwhile is refused.
pub fn admit(fd: RawFd, real_uid: u32, q: &dyn SystemdQuery, daemons: &[DaemonEntry]) -> Result<DaemonEntry, String> {
    let peer = launch_peer(fd)?;
    let held = peer_pidfd(fd)?;
    let d = vmm::admit_launch(q, daemons, real_uid, peer.pid, peer.uid)?;
    if !pidfd_alive(&held) {
        return Err("the daemon process changed during the check".into());
    }
    Ok(d)
}

/// Read the daemon's request from the launch socket (taking it over and
/// closing it), at most [`vmm::REQUEST_MAX`] bytes, waiting at most
/// [`REQUEST_WAIT`].
pub fn read_request(fd: RawFd) -> Result<vmm::Request, String> {
    // SAFETY: the worker owns the launch descriptor from here on.
    let sock = unsafe { UnixStream::from_raw_fd(fd) };
    sock.set_read_timeout(Some(REQUEST_WAIT))
        .map_err(|e| format!("launch socket timeout: {e}"))?;
    let mut buf = Vec::new();
    (&sock)
        .take(vmm::REQUEST_MAX as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("reading the launch request: {e}"))?;
    drop(sock);
    vmm::decode(&buf)
}

/// A user from the passwd database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswdEntry {
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

pub fn passwd_entry(user: &str) -> Option<PasswdEntry> {
    let name = CString::new(user).ok()?;
    // SAFETY: zeroed passwd + a caller-owned buffer are valid getpwnam_r
    // out-arguments; `out` points into them on success.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe { libc::getpwnam_r(name.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    // SAFETY: getpwnam_r filled `pw_dir` with a NUL-terminated string in `buf`.
    let home = unsafe { CStr::from_ptr(pw.pw_dir) }.to_bytes();
    Some(PasswdEntry { uid: pw.pw_uid, gid: pw.pw_gid, home: PathBuf::from(OsStr::from_bytes(home)) })
}

/// Systemd as the worker asks it: absolute programs, env cleared,
/// `LC_ALL=C`, run by `run`; no `runuser` (user-scope daemons are refused).
pub struct WorkerQuery<F: Fn(&str, &[String]) -> Option<(i32, Vec<u8>)>> {
    pub run: F,
}

impl<F: Fn(&str, &[String]) -> Option<(i32, Vec<u8>)>> SystemdQuery for WorkerQuery<F> {
    fn run(&self, prog: &str, args: &[String]) -> Option<(i32, Vec<u8>)> {
        if !prog.starts_with('/') {
            return None;
        }
        (self.run)(prog, args)
    }
    fn uid_of_user(&self, user: &str) -> Option<u32> {
        passwd_entry(user).map(|p| p.uid)
    }
    fn can_runuser(&self) -> bool {
        false
    }
}

fn fstat(fd: RawFd) -> io::Result<libc::stat> {
    // SAFETY: a zeroed stat is a valid out-buffer; `fd` is live.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

fn openat(dir: RawFd, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<OwnedFd> {
    // SAFETY: `dir` is a live fd we hold; `name` is NUL-terminated.
    let fd = unsafe { libc::openat(dir, name.as_ptr(), flags, mode) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat just returned this fd to us.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn cstring(s: &OsStr) -> Result<CString, String> {
    CString::new(s.as_bytes()).map_err(|_| "a name holds NUL".to_string())
}

/// A cell uid held for one cell's life: `uid-<n>.lease` in the worker's
/// lease folder, locked (`flock`) while this value lives. The worker keeps
/// it in the supervisor; the jailed child closes its copy before the drop.
pub struct Lease {
    fd: OwnedFd,
}

impl Lease {
    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

/// Take the lease on `uid` in `parent/dir_name`, a 0700 folder owned by
/// the worker's effective uid (root), made here when missing. A uid
/// another live cell holds is refused.
pub fn take_lease(parent: &Path, dir_name: &str, uid: u32) -> Result<Lease, String> {
    // SAFETY: geteuid has no preconditions.
    let owner = unsafe { libc::geteuid() };
    let held = HeldDir::open(parent).map_err(|e| format!("lease folder: {e}"))?;
    let dname = cstring(OsStr::new(dir_name))?;
    // SAFETY: `held` is a live folder fd; `dname` is NUL-terminated.
    if unsafe { libc::mkdirat(held.raw_fd(), dname.as_ptr(), 0o700) } != 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EEXIST) {
            return Err(format!("lease folder: {e}"));
        }
    }
    let dir = openat(held.raw_fd(), &dname, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0)
        .map_err(|e| format!("lease folder {dir_name}: {e} (a link is not followed)"))?;
    let st = fstat(dir.as_raw_fd()).map_err(|e| format!("lease folder: {e}"))?;
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR || st.st_uid != owner || st.st_mode & 0o777 != 0o700 {
        return Err(format!("the lease folder {dir_name} must be a 0700 folder owned by uid {owner}"));
    }
    let fname = cstring(OsStr::new(&format!("uid-{uid}.lease")))?;
    let fd = openat(
        dir.as_raw_fd(),
        &fname,
        libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0o600,
    )
    .map_err(|e| format!("lease for cell uid {uid}: {e}"))?;
    let st = fstat(fd.as_raw_fd()).map_err(|e| format!("lease for cell uid {uid}: {e}"))?;
    if st.st_mode & libc::S_IFMT != libc::S_IFREG || st.st_uid != owner {
        return Err(format!("the lease for cell uid {uid} must be a file owned by uid {owner}"));
    }
    // SAFETY: `fd` is a live fd we hold.
    if unsafe { libc::flock(fd.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = io::Error::last_os_error();
        return Err(if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            format!("cell uid {uid} is held by a live cell")
        } else {
            format!("lease for cell uid {uid}: {e}")
        });
    }
    Ok(Lease { fd })
}

fn owner_ok(st: &libc::stat, allowed: &[u32]) -> Result<(), String> {
    if allowed.contains(&st.st_uid) {
        Ok(())
    } else {
        Err(format!("a part is owned by uid {}, not root, the daemon or the cell", st.st_uid))
    }
}

/// Open a bind source folder from `/` without following a link, every part
/// owned by one of `allowed` (root, the daemon user, the cell uid).
pub fn open_source(path: &Path, allowed: &[u32]) -> Result<HeldDir, String> {
    HeldDir::open_checked(path, &|st| owner_ok(st, allowed)).map_err(|e| e.to_string())
}

/// A socket opened without following a link (`O_PATH`), held so a bind
/// mount takes exactly it.
pub struct HeldSocket {
    fd: OwnedFd,
}

impl HeldSocket {
    pub fn mount_source(&self) -> String {
        format!("/proc/self/fd/{}", self.fd.as_raw_fd())
    }
}

/// Open the cell's hook socket: its folder as [`open_source`], then the
/// socket itself without following a link; it must be a socket owned by one
/// of `allowed`.
pub fn open_socket(path: &Path, allowed: &[u32]) -> Result<HeldSocket, String> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(format!("{}: not a socket path", path.display()));
    };
    let dir = open_source(parent, allowed)?;
    let fd = openat(dir.raw_fd(), &cstring(name)?, libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let st = fstat(fd.as_raw_fd()).map_err(|e| format!("{}: {e}", path.display()))?;
    if st.st_mode & libc::S_IFMT != libc::S_IFSOCK {
        return Err(format!("{}: not a socket (a link is not followed)", path.display()));
    }
    owner_ok(&st, allowed).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(HeldSocket { fd })
}

/// A file opened without following a link (`O_PATH`), held so a bind mount
/// takes exactly it.
pub struct HeldFile {
    fd: OwnedFd,
}

impl HeldFile {
    pub fn mount_source(&self) -> String {
        format!("/proc/self/fd/{}", self.fd.as_raw_fd())
    }
}

fn lstat_at(dir: RawFd, name: &CStr) -> io::Result<libc::stat> {
    // SAFETY: a zeroed stat is a valid out-buffer; `dir` is live; `name` is NUL-terminated.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

fn readlink_at(dir: RawFd, name: &CStr) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; 4096];
    // SAFETY: `buf` is a valid out-buffer of the stated size.
    let n = unsafe { libc::readlinkat(dir, name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    buf.truncate(n as usize);
    Ok(buf)
}

/// A link in the libkrun folder may only name another entry of the same
/// folder: one plain part, no `/`, not a dot name.
fn in_folder_name(target: &[u8]) -> bool {
    !target.is_empty() && target.len() <= 255 && target[0] != b'.' && !target.contains(&b'/') && !target.contains(&0)
}

/// Every `libkrun*` entry of the held libkrun folder: a regular file owned
/// by one of `owners` and not writable by group or other, or a link owned
/// by one of `owners` naming another entry of the same folder. There must
/// be a `libkrun.so*` and a `libkrunfw.so*`. The folder itself is checked
/// by [`open_owned_folder`].
pub fn check_libkrun_entries(held: &HeldDir, owners: &[u32]) -> Result<(), String> {
    let mut saw_krun = false;
    let mut saw_fw = false;
    let rd = std::fs::read_dir(held.mount_source()).map_err(|e| format!("libkrun folder: {e}"))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("libkrun folder: {e}"))?;
        let name = entry.file_name();
        let b = name.as_bytes();
        if !b.starts_with(b"libkrun") {
            continue;
        }
        saw_krun |= b.starts_with(b"libkrun.so");
        saw_fw |= b.starts_with(b"libkrunfw.so");
        let c = cstring(&name)?;
        let st = lstat_at(held.raw_fd(), &c).map_err(|e| format!("libkrun folder entry {}: {e}", name.to_string_lossy()))?;
        let label = name.to_string_lossy();
        if !owners.contains(&st.st_uid) {
            return Err(format!("libkrun folder entry {label} is owned by uid {}, not root", st.st_uid));
        }
        match st.st_mode & libc::S_IFMT {
            libc::S_IFREG if st.st_mode & 0o022 == 0 => {}
            libc::S_IFREG => return Err(format!("libkrun folder entry {label} is writable by group or other")),
            libc::S_IFLNK => {
                let t = readlink_at(held.raw_fd(), &c).map_err(|e| format!("libkrun folder entry {label}: {e}"))?;
                if !in_folder_name(&t) {
                    return Err(format!("libkrun folder entry {label} links outside its folder"));
                }
            }
            _ => return Err(format!("libkrun folder entry {label} is not a file or a link")),
        }
    }
    if !saw_krun || !saw_fw {
        return Err("the libkrun folder has no libkrun.so or no libkrunfw.so".into());
    }
    Ok(())
}

/// Open the real `libkrunfw.so` file in the held libkrun folder: follow
/// links by name inside the folder only (at most 8), then open the regular
/// file without following a link.
pub fn open_libkrunfw(held: &HeldDir) -> Result<HeldFile, String> {
    let mut name: Vec<u8> = b"libkrunfw.so".to_vec();
    for _ in 0..8 {
        let c = cstring(OsStr::from_bytes(&name))?;
        let st = lstat_at(held.raw_fd(), &c).map_err(|e| format!("libkrunfw: {e}"))?;
        match st.st_mode & libc::S_IFMT {
            libc::S_IFLNK => {
                let t = readlink_at(held.raw_fd(), &c).map_err(|e| format!("libkrunfw: {e}"))?;
                if !in_folder_name(&t) {
                    return Err("libkrunfw links outside its folder".into());
                }
                name = t;
            }
            libc::S_IFREG => {
                let fd = openat(held.raw_fd(), &c, libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0)
                    .map_err(|e| format!("libkrunfw: {e}"))?;
                let st = fstat(fd.as_raw_fd()).map_err(|e| format!("libkrunfw: {e}"))?;
                if st.st_mode & libc::S_IFMT != libc::S_IFREG {
                    return Err("libkrunfw changed while it was opened".into());
                }
                return Ok(HeldFile { fd });
            }
            _ => return Err("libkrunfw is not a file".into()),
        }
    }
    Err("libkrunfw: too many links".into())
}

/// Open a folder whose every part is owned by `owner` (root) and not
/// writable by group or other: the guest image.
pub fn open_owned_folder(path: &Path, owner: u32) -> Result<HeldDir, String> {
    HeldDir::open_checked(path, &|st| {
        if st.st_uid != owner {
            Err(format!("a part is owned by uid {}, not uid {owner}", st.st_uid))
        } else if st.st_mode & 0o022 != 0 {
            Err("a part is writable by group or other".to_string())
        } else {
            Ok(())
        }
    })
    .map_err(|e| e.to_string())
}

/// Read the worker settings at `path`: missing means the defaults; else a
/// regular file (never through a link) owned by `owner` (root), not
/// writable by group or other.
pub fn load_settings(path: &Path, owner: u32) -> Result<vmm::Settings, String> {
    let c = cstring(path.as_os_str())?;
    let f = match openat(libc::AT_FDCWD, &c, libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0) {
        Ok(fd) => std::fs::File::from(fd),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(vmm::Settings::default()),
        Err(e) => return Err(format!("{}: {e} (a link is not followed)", path.display())),
    };
    let st = fstat(f.as_raw_fd()).map_err(|e| format!("{}: {e}", path.display()))?;
    if st.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(format!("{}: not a regular file", path.display()));
    }
    if st.st_uid != owner || st.st_mode & 0o022 != 0 {
        return Err(format!("{}: must be owned by uid {owner} and not group/other-writable", path.display()));
    }
    let mut buf = Vec::new();
    f.take(vmm::CONFIG_MAX as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if buf.len() > vmm::CONFIG_MAX {
        return Err(format!("{}: too large", path.display()));
    }
    let text = std::str::from_utf8(&buf).map_err(|_| format!("{}: not UTF-8", path.display()))?;
    vmm::parse_settings(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn base(tag: &str) -> PathBuf {
        let p = k2_core::test_env::unique_temp_path(&format!("vmm-launch-{tag}"));
        std::fs::create_dir_all(&p).expect("make test folder");
        std::fs::canonicalize(&p).expect("resolve test folder")
    }

    /// The owner of every folder from `/` down to `p` (and `p`): the test
    /// temp folders' ancestors may belong to another uid than the test's.
    fn owners_on_path(p: &Path) -> Vec<u32> {
        use std::os::unix::fs::MetadataExt;
        let mut v: Vec<u32> = p
            .ancestors()
            .map(|a| std::fs::symlink_metadata(a).unwrap_or_else(|e| panic!("{}: {e}", a.display())).uid())
            .collect();
        v.reverse();
        v
    }

    /// A short folder directly under /tmp for a test that binds a Unix
    /// socket: `<folder>/s.sock` stays far under the 108-byte sun_path limit
    /// whatever the node's TMPDIR is.
    fn socket_base() -> PathBuf {
        let name = format!("vl{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let p = k2_core::test_env::short_tmp(name);
        std::fs::create_dir_all(&p).expect("make short test folder");
        let p = std::fs::canonicalize(&p).expect("resolve short test folder");
        let len = p.join("s.sock").as_os_str().len();
        assert!(len < 100, "socket path {} is {len} bytes", p.display());
        p
    }

    fn me() -> (i32, u32) {
        // SAFETY: getpid/getuid have no preconditions.
        unsafe { (libc::getpid(), libc::getuid()) }
    }

    struct Q {
        main_pid: i32,
        uid: u32,
    }

    impl SystemdQuery for Q {
        fn run(&self, _prog: &str, args: &[String]) -> Option<(i32, Vec<u8>)> {
            (args.last()? == "k2-daemon.service").then(|| (0, format!("{}\n", self.main_pid).into_bytes()))
        }
        fn uid_of_user(&self, user: &str) -> Option<u32> {
            (user == "zoe").then_some(self.uid)
        }
        fn can_runuser(&self) -> bool {
            false
        }
    }

    fn daemons() -> Vec<DaemonEntry> {
        k2_root_proto::caller::parse_daemon_toml(
            "[[daemon]]\nuser = \"zoe\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n",
        )
        .unwrap()
    }

    #[test]
    fn the_daemons_launch_socketpair_is_admitted() {
        let (pid, uid) = me();
        let (worker_end, _daemon_end) = UnixStream::pair().unwrap();
        let d = admit(worker_end.as_raw_fd(), uid, &Q { main_pid: pid, uid }, &daemons()).unwrap();
        assert_eq!(d.user, "zoe");
    }

    #[test]
    fn another_real_uid_is_refused() {
        let (pid, uid) = me();
        let (worker_end, _daemon_end) = UnixStream::pair().unwrap();
        let e = admit(worker_end.as_raw_fd(), uid.wrapping_add(1), &Q { main_pid: pid, uid }, &daemons()).unwrap_err();
        assert_eq!(e, format!("real uid {} is not a daemon user", uid.wrapping_add(1)));
    }

    #[test]
    fn a_socket_not_made_by_the_daemons_main_process_is_refused() {
        let (pid, uid) = me();
        let (worker_end, _daemon_end) = UnixStream::pair().unwrap();
        // The daemon unit's main process is someone else (another daemon
        // child made this socketpair, or a hand-off moved the main pid).
        let e = admit(worker_end.as_raw_fd(), uid, &Q { main_pid: pid + 1, uid }, &daemons()).unwrap_err();
        assert!(e.contains("which is not the daemon unit's main process"), "{e}");
    }

    #[test]
    fn a_connection_to_a_listener_is_not_a_launch_socket() {
        let (pid, uid) = me();
        let b = socket_base();
        let path = b.join("s.sock");
        let _l = UnixListener::bind(&path).unwrap();
        let client = UnixStream::connect(&path).unwrap();
        let e = admit(client.as_raw_fd(), uid, &Q { main_pid: pid, uid }, &daemons()).unwrap_err();
        assert_eq!(e, "the launch socket's peer has a name: it is not the daemon's socketpair");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn an_accepted_connection_is_not_a_launch_socket() {
        let (pid, uid) = me();
        let b = socket_base();
        let path = b.join("s.sock");
        let l = UnixListener::bind(&path).unwrap();
        let _client = UnixStream::connect(&path).unwrap();
        let (accepted, _) = l.accept().unwrap();
        let e = admit(accepted.as_raw_fd(), uid, &Q { main_pid: pid, uid }, &daemons()).unwrap_err();
        assert_eq!(e, "the launch socket has a name of its own: it is an accepted connection, not the daemon's socketpair");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_kernel_without_so_peerpidfd_is_refused() {
        let e = peer_pidfd_result(-1, -1, io::Error::from_raw_os_error(libc::ENOPROTOOPT)).err().expect("refused");
        assert!(e.starts_with("the launch check needs SO_PEERPIDFD (Linux 6.5 or later)"), "{e}");
        let e = peer_pidfd_result(0, -1, io::Error::from_raw_os_error(0)).err().expect("no fd is refused");
        assert!(e.contains("Linux 6.5"), "{e}");
    }

    fn krun_folder(tag: &str) -> PathBuf {
        let b = base(tag);
        std::fs::write(b.join("libkrun.so.1.18.0"), b"x").unwrap();
        std::os::unix::fs::symlink("libkrun.so.1.18.0", b.join("libkrun.so")).unwrap();
        std::fs::write(b.join("libkrunfw.so.5.1.0"), b"fw").unwrap();
        std::os::unix::fs::symlink("libkrunfw.so.5.1.0", b.join("libkrunfw.so.5")).unwrap();
        std::os::unix::fs::symlink("libkrunfw.so.5", b.join("libkrunfw.so")).unwrap();
        std::fs::write(b.join("other.so"), b"y").unwrap();
        b
    }

    #[test]
    fn the_libkrun_folder_entries_must_be_closed_files_or_in_folder_links() {
        use std::os::unix::fs::PermissionsExt;
        let (_, uid) = me();
        let b = krun_folder("krun");
        for f in ["libkrun.so.1.18.0", "libkrunfw.so.5.1.0"] {
            std::fs::set_permissions(b.join(f), std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let held = HeldDir::open(&b).unwrap();
        check_libkrun_entries(&held, &[uid]).expect("closed files and in-folder links pass");
        if uid != 0 {
            let e = check_libkrun_entries(&held, &[0]).err().expect("another owner is refused");
            assert!(e.contains(&format!("is owned by uid {uid}, not root")), "{e}");
        }
        std::fs::set_permissions(b.join("libkrunfw.so.5.1.0"), std::fs::Permissions::from_mode(0o664)).unwrap();
        let e = check_libkrun_entries(&held, &[uid]).err().expect("a group-writable file is refused");
        assert_eq!(e, "libkrun folder entry libkrunfw.so.5.1.0 is writable by group or other");
        std::fs::set_permissions(b.join("libkrunfw.so.5.1.0"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::remove_file(b.join("libkrunfw.so.5")).unwrap();
        std::os::unix::fs::symlink("/tmp/acme/libkrunfw.so", b.join("libkrunfw.so.5")).unwrap();
        let e = check_libkrun_entries(&held, &[uid]).err().expect("a link out of the folder is refused");
        assert_eq!(e, "libkrun folder entry libkrunfw.so.5 links outside its folder");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn libkrunfw_is_opened_inside_its_folder() {
        let b = krun_folder("krunfw");
        let held = HeldDir::open(&b).unwrap();
        let fw = open_libkrunfw(&held).expect("the chain resolves inside the folder");
        assert_eq!(std::fs::read_link(fw.mount_source()).unwrap(), b.join("libkrunfw.so.5.1.0"));
        std::fs::remove_file(b.join("libkrunfw.so.5")).unwrap();
        std::os::unix::fs::symlink("../libkrunfw.so.5.1.0", b.join("libkrunfw.so.5")).unwrap();
        assert_eq!(open_libkrunfw(&held).err().expect("refused"), "libkrunfw links outside its folder");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn no_socket_is_not_a_launch_socket() {
        let (pid, uid) = me();
        let mut fds = [0; 2];
        // SAFETY: a valid 2-int buffer.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: pipe just made these.
        let (r, _w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let e = admit(r.as_raw_fd(), uid, &Q { main_pid: pid, uid }, &daemons()).unwrap_err();
        assert!(e.starts_with("the launch descriptor is not a socket"), "{e}");
    }

    #[test]
    fn the_only_argument_is_the_launch_fd() {
        assert_eq!(launch_fd(&["--launch-fd".into(), "7".into()]).unwrap(), 7);
        for bad in [
            vec![],
            vec!["--launch-fd".to_string()],
            vec!["--launch-fd".into(), "2".into()],
            vec!["--launch-fd".into(), "x".into()],
            vec!["--launch-fd".into(), "7".into(), "--cell-uid".into()],
            vec!["--workspace-root".into(), "/".into()],
        ] {
            assert!(launch_fd(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_request_is_read_from_the_launch_socket() {
        let (worker_end, mut daemon_end) = UnixStream::pair().unwrap();
        let req = k2_root_proto::vmm::Request {
            vcpus: 1,
            ram_mib: 1024,
            cols: 80,
            rows: 24,
            drain_on_exit: false,
            session_id: "sid".into(),
            cell_uid: 60001,
            workspace_root: None,
            mirror: None,
            cell_socket: None,
            cwd: None,
            program: "bash".into(),
            args: vec![],
            guest_env: vec![],
        };
        std::io::Write::write_all(&mut daemon_end, &vmm::encode(&req).unwrap()).unwrap();
        daemon_end.shutdown(std::net::Shutdown::Write).unwrap();
        let fd = std::os::fd::IntoRawFd::into_raw_fd(worker_end);
        assert_eq!(read_request(fd).unwrap(), req);
    }

    #[test]
    fn a_caller_environment_is_never_kept() {
        let caller: Vec<(OsString, OsString)> = [
            ("LD_LIBRARY_PATH", "/tmp/acme"),
            ("LD_PRELOAD", "/tmp/acme.so"),
            ("K2_SANDBOX_GUEST_BASE", "/tmp/acme-root"),
            ("K2_SANDBOX_GUEST_INIT", "/bin/sh"),
            ("K2_SANDBOX_TMPFS_INODES", "1"),
            ("K2_GUEST_ENV_FD", "3"),
            ("PATH", "/tmp/acme-bin"),
            ("HOME", "/tmp"),
            ("LANG", "xx"),
        ]
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
        let env = worker_env(&caller);
        let want: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), "/usr/sbin:/usr/bin:/sbin:/bin".into()),
            ("LD_LIBRARY_PATH".into(), "/usr/local/lib64".into()),
        ];
        assert_eq!(env, want);
    }

    #[test]
    fn a_cell_uid_held_by_a_live_cell_is_refused() {
        let b = base("lease");
        let first = take_lease(&b, "leases", 60001).expect("first lease");
        let e = take_lease(&b, "leases", 60001).err().expect("a second lease on a held uid is refused");
        assert_eq!(e, "cell uid 60001 is held by a live cell");
        take_lease(&b, "leases", 60002).expect("another uid is free");
        drop(first);
        take_lease(&b, "leases", 60001).expect("free again once the cell ends");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_lease_folder_that_is_a_link_or_open_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let b = base("lease-bad");
        std::fs::create_dir(b.join("wide")).unwrap();
        std::fs::set_permissions(b.join("wide"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(take_lease(&b, "wide", 60001).err().expect("0755 refused").contains("must be a 0700 folder"));
        std::fs::create_dir(b.join("real")).unwrap();
        std::os::unix::fs::symlink(b.join("real"), b.join("link")).unwrap();
        assert!(take_lease(&b, "link", 60001).is_err(), "a link is not followed");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_source_with_a_part_of_another_owner_is_refused() {
        // The rule itself, with injected owners.
        // SAFETY: a zeroed stat is a valid value; only st_uid is read.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        st.st_uid = 61234;
        assert_eq!(
            owner_ok(&st, &[0, 1001, 60001]).unwrap_err(),
            "a part is owned by uid 61234, not root, the daemon or the cell"
        );
        assert!(owner_ok(&st, &[0, 61234]).is_ok());
        // The walk checks every part: with the owners of every folder on the
        // path allowed it opens; with none allowed, `/` itself is refused.
        let b = base("owners");
        std::fs::create_dir_all(b.join("ws")).unwrap();
        let owners = owners_on_path(&b.join("ws"));
        let ok = open_source(&b.join("ws"), &owners);
        assert!(ok.is_ok(), "{:?}", ok.err());
        let root_owner = owners_on_path(Path::new("/"))[0];
        let e = open_source(&b.join("ws"), &[]).err().expect("no owner allowed is refused");
        assert!(e.contains(&format!("a part is owned by uid {root_owner}")), "{e}");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn a_link_in_a_source_is_refused() {
        let b = base("links");
        std::fs::create_dir_all(b.join("outside/ws")).unwrap();
        std::os::unix::fs::symlink(b.join("outside"), b.join("home")).unwrap();
        let owners = owners_on_path(&b.join("outside/ws"));
        assert!(open_source(&b.join("outside/ws"), &owners).is_ok(), "the real path opens");
        let e = open_source(&b.join("home/ws"), &owners).err().expect("a link part is refused");
        assert!(e.contains("is a link or not a folder"), "{e}");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn the_hook_socket_must_be_a_socket_not_a_link() {
        let b = socket_base();
        let sock = b.join("s.sock");
        let _l = UnixListener::bind(&sock).unwrap();
        let owners = owners_on_path(&sock);
        let held = open_socket(&sock, &owners).expect("a real socket opens");
        assert!(held.mount_source().starts_with("/proc/self/fd/"));
        std::os::unix::fs::symlink(&sock, b.join("l.sock")).unwrap();
        let e = open_socket(&b.join("l.sock"), &owners).err().expect("a link is refused");
        assert!(e.contains("not a socket (a link is not followed)"), "{e}");
        std::fs::write(b.join("f.sock"), b"x").unwrap();
        assert!(open_socket(&b.join("f.sock"), &owners).is_err(), "a file is refused");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn the_guest_image_must_be_roots_and_closed() {
        // /usr exists on every Linux node, root-owned 0755 all the way.
        assert!(open_owned_folder(Path::new("/usr"), 0).is_ok());
        let (_, uid) = me();
        if uid != 0 {
            let b = base("guest");
            let e = open_owned_folder(&b, 0).err().expect("a folder of ours is refused");
            assert!(e.contains("not uid 0") || e.contains("writable by group or other"), "{e}");
            let _ = std::fs::remove_dir_all(&b);
        }
    }

    #[test]
    fn settings_come_only_from_a_closed_file_of_the_owner() {
        use std::os::unix::fs::PermissionsExt;
        let (_, uid) = me();
        let b = base("settings");
        assert_eq!(load_settings(&b.join("missing.toml"), uid).unwrap(), vmm::Settings::default());
        let f = b.join("w.toml");
        std::fs::write(&f, "guest_base = \"/opt/k2/guest-base-v2\"\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(load_settings(&f, uid).unwrap().guest_base, PathBuf::from("/opt/k2/guest-base-v2"));
        assert!(load_settings(&f, uid.wrapping_add(1)).is_err(), "another owner is refused");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(load_settings(&f, uid).is_err(), "group/other-writable is refused");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::os::unix::fs::symlink(&f, b.join("l.toml")).unwrap();
        assert!(load_settings(&b.join("l.toml"), uid).is_err(), "a link is refused");
        let _ = std::fs::remove_dir_all(&b);
    }

    /// The launch design relies on std's socketpairs being CLOEXEC from the
    /// start: the daemon's end of every launch socket, the worker end outside
    /// its lock, and the daemon's other socketpair (the hand-off's).
    #[test]
    fn std_socketpair_ends_are_cloexec() {
        let (a, b) = UnixStream::pair().unwrap();
        for fd in [a.as_raw_fd(), b.as_raw_fd()] {
            // SAFETY: fcntl on a socket this test owns.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0, "fd {fd}: flags {flags}");
        }
    }

    #[test]
    fn passwd_entry_reads_the_user_database() {
        let root = passwd_entry("root").expect("root is in passwd");
        assert_eq!(root.uid, 0);
        assert!(passwd_entry("no-such-user-acme").is_none());
    }

    #[test]
    fn worker_query_runs_only_absolute_programs() {
        let q = WorkerQuery { run: |_p: &str, _a: &[String]| Some((0, b"1\n".to_vec())) };
        assert!(q.run("systemctl", &[]).is_none());
        assert_eq!(q.run("/usr/bin/systemctl", &[]), Some((0, b"1\n".to_vec())));
        assert!(!q.can_runuser());
    }

    /// The worker's `main` clears the environment first, and refuses before
    /// it acts on anything: the caller check runs before the request is read,
    /// and both before any mount, cgroup, passt or clone.
    #[test]
    fn the_worker_checks_its_caller_before_acting() {
        let src = include_str!("bin/k2-vmm-worker.rs");
        let body = |name: &str| -> &str {
            let at = src.find(name).unwrap_or_else(|| panic!("{name} in the worker"));
            &src[at..]
        };
        let main = body("    pub fn main() {");
        let first = main.lines().nth(1).expect("main has a body").trim();
        assert_eq!(first, "crate::vmm_launch::scrub_env();", "the env is cleared first");
        let pos = |hay: &str, needle: &str| hay.find(needle).unwrap_or_else(|| panic!("{needle} in the worker"));
        let launch = pos(main, "launch(&args)");
        for later in ["preflight(&mut cfg)", "cgroup_create_and_join(&cfg)", "launch_cell_passt(&cfg)", "clone(cb"] {
            assert!(launch < pos(main, later), "the launch check runs before {later}");
        }
        let launch_fn = body("    fn launch(args: &[String])");
        let admit = pos(launch_fn, "crate::vmm_launch::admit(");
        assert!(admit < pos(launch_fn, "crate::vmm_launch::read_request("), "the caller is checked before the request is read");
        assert!(admit < pos(launch_fn, "check_shapes("));
        assert!(!src.contains("env::var("), "the worker reads no environment variable");
        assert!(!src.contains("env::var_os("), "the worker reads no environment variable");
    }
}
