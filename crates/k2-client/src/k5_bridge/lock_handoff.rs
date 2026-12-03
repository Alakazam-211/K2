//! The takeover engine's own copy of K2's `daemon.lock`, and the takeover
//! socket K5's engine and K5's daemon check each other on (PRD 11.3, as
//! ruled 2026-12-02, shape A: "the engine gives"). Shared code for K5's
//! takeover engine (in K5's app) and K5's daemon; built into brand k5 (and
//! tests), never into a K2 or partner release.
//!
//! **No lock is passed.** v2.1 handed the engine's `daemon.lock` fd to K5's
//! daemon; the ruling replaced that: on Windows an open handle inside
//! `~/.k2` is exactly what stops the home's rename, and K5's move must take
//! `daemon.lock` itself to prove no daemon runs. So:
//! - the engine opens its copy close-on-exec ([`open_lock`]), so no child
//!   (the handover helper, a retire run) inherits it, and holds it from
//!   `stop-old` until it releases the home;
//! - before it starts K5's daemon it closes that copy and every other
//!   handle it holds under the home (`takeover::Os::open_handles_under`
//!   proves none is left);
//! - K5's daemon never accepts a lock: nothing here sends or receives a
//!   file descriptor, and its move opens `daemon.lock` itself
//!   (`home_move::lock_daemon_file`).
//!
//! **The socket** (`<K5's journal folder>/takeover.sock`, 0600, the folder
//! checked as in 6.3) carries one exchange: K5's daemon, finding the
//! pending flag at boot, says hello; the engine checks that peer is K5's
//! daemon and answers `go` (or refuses, and runs its undo); K5's daemon
//! checks the listener is K5's app before it trusts the answer. Only then
//! does K5's daemon move the home. The socket is in K5's journal folder,
//! not in `~/.k5`: the home hasn't moved yet when K5's daemon connects,
//! and a `~/.k5` made early would make the move refuse (both homes real).

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::peer::Refusal;

/// The socket's name in K5's journal folder.
pub const SOCKET_NAME: &str = "takeover.sock";
/// What K5's daemon says.
pub const HELLO: &str = "k5-daemon-hello";
/// The largest line either side reads.
const MAX_LINE: u64 = 512;

/// Open (or make, 0600) the lock file for the engine: read-write,
/// close-on-exec, never through a link at its name, then take the
/// exclusive `flock` (waiting for K2's daemon to let it go).
pub fn open_lock(path: &Path) -> std::io::Result<File> {
    let f = open_lock_file(path)?;
    // SAFETY: a valid fd for the call.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(f)
}

/// [`open_lock`], giving up after `wait` (`Ok(None)`: still held).
pub fn open_lock_within(path: &Path, wait: Duration) -> std::io::Result<Option<File>> {
    let f = open_lock_file(path)?;
    let deadline = Instant::now() + wait;
    loop {
        // SAFETY: a valid fd for the call.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(f));
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EWOULDBLOCK) {
            return Err(e);
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn open_lock_file(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)?;
    // std opens with O_CLOEXEC already; make sure of it, whatever opened it.
    set_cloexec(&f)?;
    Ok(f)
}

/// Set close-on-exec on `f`.
pub fn set_cloexec(f: &File) -> std::io::Result<()> {
    // SAFETY: fcntl on a valid fd.
    unsafe {
        let flags = libc::fcntl(f.as_raw_fd(), libc::F_GETFD);
        if flags < 0 || libc::fcntl(f.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Whether `f` is close-on-exec.
pub fn is_cloexec(f: &File) -> bool {
    // SAFETY: fcntl on a valid fd.
    let flags = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETFD) };
    flags >= 0 && flags & libc::FD_CLOEXEC != 0
}

/// Whether `dir` is a real folder (not a link) of `uid`, mode 0700 (no
/// group or other bits at all), as 6.3 asks of the socket's folder.
pub fn socket_dir_ok(dir: &Path, uid: u32) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if m.file_type().is_symlink() || !m.is_dir() {
        return Err(format!("{} is not a real folder", dir.display()));
    }
    if m.uid() != uid {
        return Err(format!("{} belongs to uid {}, not {uid}", dir.display(), m.uid()));
    }
    if m.mode() & 0o077 != 0 {
        return Err(format!("{} is mode {:o}, not 0700", dir.display(), m.mode() & 0o777));
    }
    Ok(())
}

/// Who the other end of a connection is, decided by the caller: K5's
/// daemon for the engine, K5's app for the daemon (the code-signature
/// rules on a Mac, `peer::check`; the user and the program elsewhere).
pub type PeerRule<'a> = &'a dyn Fn(&UnixStream) -> Result<(), Refusal>;

/// The engine's end, bound in K5's journal folder.
pub struct Listener {
    path: PathBuf,
    inner: UnixListener,
}

impl Listener {
    /// Bind `<dir>/takeover.sock`. The folder must pass [`socket_dir_ok`];
    /// a stale socket file is unlinked first; the socket is made 0600.
    pub fn bind(dir: &Path, uid: u32) -> Result<Listener, String> {
        socket_dir_ok(dir, uid)?;
        let path = dir.join(SOCKET_NAME);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() || m.is_dir() => {
                return Err(format!("{} is not a socket", path.display()));
            }
            Ok(_) => std::fs::remove_file(&path).map_err(|e| format!("remove the stale {}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
        let inner = UnixListener::bind(&path).map_err(|e| format!("bind {}: {e}", path.display()))?;
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("chmod {}: {e}", path.display()))?;
        }
        inner.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(Listener { path, inner })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Wait up to `wait` for K5's daemon. Each connection says hello; its
    /// peer is held to `rule`; a peer that fails is told no, its refusal
    /// kept in `refused`, and the wait goes on (a same-user process that
    /// connects first can't win, only cost a refusal). The one that passes
    /// is told `go`.
    pub fn await_daemon(&self, rule: PeerRule<'_>, wait: Duration, refused: &mut Vec<String>) -> Result<(), String> {
        let deadline = Instant::now() + wait;
        loop {
            match self.inner.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let left = deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(200));
                    let _ = stream.set_read_timeout(Some(left.min(Duration::from_secs(5))));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    let line = read_line(&stream).unwrap_or_default();
                    if !is_hello(&line) {
                        refused.push("not a hello".into());
                        let _ = reply(&stream, false, "hello");
                        continue;
                    }
                    match rule(&stream) {
                        Ok(()) => {
                            reply(&stream, true, "").map_err(|e| format!("answer K5's daemon: {e}"))?;
                            return Ok(());
                        }
                        Err(r) => {
                            let _ = reply(&stream, false, r.code);
                            refused.push(r.to_string());
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(format!("K5's daemon didn't check in on {} within {} s", self.path.display(), wait.as_secs()));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(format!("accept on {}: {e}", self.path.display())),
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn read_line(stream: &UnixStream) -> std::io::Result<String> {
    let mut line = String::new();
    BufReader::new(stream.take(MAX_LINE)).read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn is_hello(line: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(line)
        .ok()
        .is_some_and(|v| v.get("v").and_then(|x| x.as_u64()) == Some(1) && v.get("hello").and_then(|x| x.as_str()) == Some(HELLO))
}

fn reply(mut stream: &UnixStream, go: bool, why: &str) -> std::io::Result<()> {
    let body = if go { serde_json::json!({"v": 1, "go": true}) } else { serde_json::json!({"v": 1, "go": false, "why": why}) };
    stream.write_all(format!("{body}\n").as_bytes())?;
    stream.flush()
}

/// K5's daemon's end: connect to `path`, say hello, hold the listener to
/// `rule`, then read the engine's answer. `Ok(())` only for `go` from a
/// listener that passed. The folder is checked first ([`socket_dir_ok`]).
pub fn ask_engine(path: &Path, uid: u32, rule: PeerRule<'_>, wait: Duration) -> Result<(), String> {
    let dir = path.parent().ok_or("no folder")?;
    socket_dir_ok(dir, uid)?;
    let stream = UnixStream::connect(path).map_err(|e| format!("no takeover engine at {} ({e})", path.display()))?;
    let _ = stream.set_read_timeout(Some(wait));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    // The listener first: nothing is said to a process that isn't K5's app.
    rule(&stream).map_err(|r| format!("the takeover socket's listener: {r}"))?;
    let hello = serde_json::json!({"v": 1, "hello": HELLO, "pid": std::process::id()});
    (&stream).write_all(format!("{hello}\n").as_bytes()).map_err(|e| format!("say hello: {e}"))?;
    let line = read_line(&stream).map_err(|e| format!("no answer from the takeover engine: {e}"))?;
    let v: serde_json::Value = serde_json::from_str(&line).map_err(|_| "the takeover engine's answer isn't JSON".to_string())?;
    if v.get("go").and_then(|g| g.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(format!("the takeover engine said no ({})", v.get("why").and_then(|w| w.as_str()).unwrap_or("no reason")))
    }
}

/// The user and program on the other end of a connection, from the kernel
/// (Linux: `SO_PEERCRED` and `/proc/<pid>/exe`). The rule on Linux, where
/// there is no code signature: the same user, running the program named.
#[cfg(target_os = "linux")]
pub fn linux_peer(stream: &UnixStream) -> Result<(u32, PathBuf), String> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt into a ucred of the right size.
    let rc = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len)
    };
    if rc != 0 {
        return Err(format!("SO_PEERCRED: {}", std::io::Error::last_os_error()));
    }
    let exe = std::fs::read_link(format!("/proc/{}/exe", cred.pid)).map_err(|e| format!("the peer's program: {e}"))?;
    Ok((cred.uid, exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    fn private_dir() -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        // Short: a socket path has a ~100-byte limit.
        let d = PathBuf::from(format!("/tmp/k5t-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        d
    }

    fn pass(_: &UnixStream) -> Result<(), Refusal> {
        Ok(())
    }
    fn fail(_: &UnixStream) -> Result<(), Refusal> {
        Err(Refusal { code: "peer-check:identifier", detail: "not K5's daemon".into() })
    }

    /// T46: the engine's copy is close-on-exec, and a child doesn't hold it.
    #[test]
    fn t46_the_lock_is_close_on_exec_and_no_child_holds_it() {
        let p = std::env::temp_dir().join(format!("k5-lock-{}", uuid::Uuid::new_v4()));
        let f = open_lock(&p).unwrap();
        assert!(is_cloexec(&f));
        let fd = f.as_raw_fd();
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("if [ -e /dev/fd/{fd} ]; then echo held; else echo free; fi")])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "free");
        // And the lock is really held: another open can't take it.
        let other = std::fs::File::open(&p).unwrap();
        assert_ne!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        // D6: the lock file is the user's alone.
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        drop(f);
        let _ = std::fs::remove_file(&p);
    }

    /// A link at the lock's name is never followed.
    #[test]
    fn the_engine_never_opens_the_lock_through_a_link() {
        let d = private_dir();
        std::fs::write(d.join("elsewhere"), b"").unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("daemon.lock")).unwrap();
        assert!(open_lock_within(&d.join("daemon.lock"), Duration::from_millis(10)).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The bounded wait gives up while another open file holds the lock.
    #[test]
    fn the_bounded_wait_gives_up_on_a_held_lock() {
        let d = private_dir();
        let held = open_lock(&d.join("daemon.lock")).unwrap();
        assert!(open_lock_within(&d.join("daemon.lock"), Duration::from_millis(250)).unwrap().is_none());
        drop(held);
        assert!(open_lock_within(&d.join("daemon.lock"), Duration::from_millis(250)).unwrap().is_some());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// T45 (12-02 form): the engine says go only to a peer that passes the
    /// rule; a peer that fails is told no, and the engine keeps waiting
    /// (the next, right one gets go). No fd ever crosses the socket.
    #[test]
    fn t45_go_only_to_k5s_daemon_and_no_fd_crosses() {
        let d = private_dir();
        let l = Listener::bind(&d, uid()).unwrap();
        let path = l.path().to_path_buf();
        // An impostor first: refused by the engine's rule.
        let p1 = path.clone();
        let impostor = std::thread::spawn(move || ask_engine(&p1, uid(), &pass, Duration::from_secs(5)));
        let mut refused = Vec::new();
        let first = l.await_daemon(&fail, Duration::from_secs(1), &mut refused);
        assert!(first.is_err(), "no peer passed, so the wait ends without a go");
        let answer = impostor.join().unwrap();
        assert!(answer.unwrap_err().contains("said no"));
        assert_eq!(refused.len(), 1, "{refused:?}");
        // Then K5's daemon: go.
        let p2 = path.clone();
        let daemon = std::thread::spawn(move || ask_engine(&p2, uid(), &pass, Duration::from_secs(5)));
        l.await_daemon(&pass, Duration::from_secs(5), &mut refused).unwrap();
        daemon.join().unwrap().unwrap();
        drop(l);
        assert!(std::fs::symlink_metadata(&path).is_err(), "the socket goes with the listener");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// K5's daemon holds the listener to its rule before it says anything:
    /// a squatter's socket gets no hello and its "go" means nothing.
    #[test]
    fn the_daemon_trusts_no_listener_that_fails_its_rule() {
        let d = private_dir();
        let l = Listener::bind(&d, uid()).unwrap();
        let path = l.path().to_path_buf();
        let got = std::thread::spawn(move || ask_engine(&path, uid(), &fail, Duration::from_secs(2)));
        let mut refused = Vec::new();
        let engine = l.await_daemon(&pass, Duration::from_secs(2), &mut refused);
        assert!(got.join().unwrap().unwrap_err().contains("listener"));
        assert!(engine.is_err(), "the engine saw no hello");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 6.3's folder rules: a link, a folder another user could write, or a
    /// group/other bit refuses the bind and the connect.
    #[test]
    fn the_socket_folder_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = private_dir();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o750)).unwrap();
        assert!(Listener::bind(&d, uid()).is_err());
        assert!(ask_engine(&d.join(SOCKET_NAME), uid(), &pass, Duration::from_millis(50)).is_err());
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let link = PathBuf::from(format!("{}-link", d.display()));
        std::os::unix::fs::symlink(&d, &link).unwrap();
        assert!(Listener::bind(&link, uid()).is_err(), "a link to a good folder");
        assert!(Listener::bind(&d, uid() + 1).is_err(), "another user's folder");
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The engine never passes a lock: this module has no fd-passing code
    /// (the 12-02 ruling; the bite is putting `SCM_RIGHTS` back).
    #[test]
    fn no_fd_passing_code_is_left() {
        let src = include_str!("lock_handoff.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        for word in ["SCM_RIGHTS", "sendmsg", "recvmsg", "CMSG_"] {
            assert!(!code.contains(word), "{word} is back in the takeover's lock code");
        }
    }
}
