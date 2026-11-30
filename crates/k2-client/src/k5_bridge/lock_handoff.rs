//! The takeover's hand-off of `daemon.lock` to K5's daemon (PRD 11.3,
//! v2.1 V2). Shared code for K5's takeover engine; built into brand k5
//! (and tests), never into a K2 or partner release.
//!
//! The open lock file is the right to be this home's daemon: whoever holds
//! it could start a second daemon of any version through a hand-off. So:
//! - the engine's copy is opened close-on-exec ([`open_lock`]), so no child
//!   (the handover helper, a retire run) inherits it and keeps it alive;
//! - before the fd is sent, the receiving peer is checked: K5's daemon
//!   (Developer ID, `dev.k5.app.daemon`, CS_VALID and CS_RUNTIME, not
//!   debugged, no `get-task-allow`, brand mark `k5`, same user). Anyone
//!   else gets nothing, and the engine keeps the lock and runs its undo.

use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;

use super::peer::{check, Identity, PeerInspector, Refusal};

/// Open (or make, 0600) the lock file for the engine: read-write,
/// close-on-exec, then take the exclusive `flock` (waiting for K2's daemon
/// to let it go).
pub fn open_lock(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC)
        .open(path)?;
    // std opens with O_CLOEXEC already; make sure of it, whatever opened it.
    set_cloexec(&f)?;
    // SAFETY: a valid fd for the call.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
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

/// Check the peer on `stream` is K5's daemon, then send it `lock`'s fd
/// (`SCM_RIGHTS`, one byte of payload). On a refusal nothing is sent.
pub fn send_lock(stream: &UnixStream, lock: &File, inspector: &dyn PeerInspector, own_uid: u32) -> Result<(), Refusal> {
    let mut peer = inspector.capture(stream).map_err(|e| Refusal { code: "peer-check:capture", detail: e })?;
    let who = Identity::K5Daemon;
    let facts = peer.facts(&who).map_err(|e| Refusal { code: "peer-check:read", detail: e })?;
    check(&who, &facts, own_uid)?;
    peer.recheck(&who).map_err(|e| Refusal { code: "peer-check:recheck", detail: e })?;
    send_fd(stream, lock.as_raw_fd()).map_err(|e| Refusal { code: "lock-send", detail: e.to_string() })
}

fn send_fd(stream: &UnixStream, fd: libc::c_int) -> std::io::Result<()> {
    let payload = *b"L";
    let mut iov = libc::iovec { iov_base: payload.as_ptr() as *mut libc::c_void, iov_len: 1 };
    // SAFETY: CMSG_SPACE is a pure size computation.
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as u32) } as usize;
    let mut cbuf = vec![0u8; space];
    // SAFETY: msg and cbuf are valid for the call; the cmsg header is
    // written inside cbuf by the CMSG macros.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<libc::c_int>() as u32) as _;
        std::ptr::copy_nonoverlapping(&fd as *const libc::c_int as *const u8, libc::CMSG_DATA(cmsg), std::mem::size_of::<libc::c_int>());
        if libc::sendmsg(stream.as_raw_fd(), &msg, 0) != 1 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Receive one fd sent by [`send_lock`] (K5's daemon side; and tests).
/// `Ok(None)` when the message carried no fd.
pub fn recv_fd(stream: &UnixStream) -> std::io::Result<Option<File>> {
    use std::os::unix::io::FromRawFd;
    let mut payload = [0u8; 1];
    let mut iov = libc::iovec { iov_base: payload.as_mut_ptr().cast(), iov_len: 1 };
    // SAFETY: as in send_fd.
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as u32) } as usize;
    let mut cbuf = vec![0u8; space];
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        #[cfg(target_os = "linux")]
        let flags = libc::MSG_CMSG_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let flags = 0;
        let n = libc::recvmsg(stream.as_raw_fd(), &mut msg, flags);
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        if n == 0 || cmsg.is_null() || (*cmsg).cmsg_type != libc::SCM_RIGHTS {
            return Ok(None);
        }
        let mut fd: libc::c_int = -1;
        std::ptr::copy_nonoverlapping(libc::CMSG_DATA(cmsg), &mut fd as *mut libc::c_int as *mut u8, std::mem::size_of::<libc::c_int>());
        if fd < 0 {
            return Ok(None);
        }
        let f = File::from_raw_fd(fd);
        set_cloexec(&f)?;
        Ok(Some(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::k5_bridge::peer::{cs, CapturedPeer, PeerFacts, DISABLE_LIBRARY_VALIDATION, K2_DAEMON_ID, K5_DAEMON_ID};

    struct FakePeer(PeerFacts);
    impl CapturedPeer for FakePeer {
        fn facts(&mut self, _who: &Identity) -> Result<PeerFacts, String> {
            Ok(self.0.clone())
        }
        fn recheck(&self, _who: &Identity) -> Result<(), String> {
            Ok(())
        }
    }
    struct Fake(PeerFacts);
    impl PeerInspector for Fake {
        fn capture(&self, _s: &UnixStream) -> Result<Box<dyn CapturedPeer>, String> {
            Ok(Box::new(FakePeer(self.0.clone())))
        }
    }

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    fn k5_daemon() -> PeerFacts {
        PeerFacts {
            uid: uid(),
            satisfies_requirement: true,
            identifier: Some(K5_DAEMON_ID.into()),
            cs_status: cs::VALID | cs::RUNTIME,
            entitlements: vec![DISABLE_LIBRARY_VALIDATION.into()],
            brand_mark: Some("k5".into()),
            ..Default::default()
        }
    }

    fn lock_file() -> (std::path::PathBuf, File) {
        let p = std::env::temp_dir().join(format!("k5-lock-{}", uuid::Uuid::new_v4()));
        let f = open_lock(&p).unwrap();
        (p, f)
    }

    /// T46: the engine's copy is close-on-exec, and a child doesn't hold it.
    #[test]
    fn t46_the_lock_is_close_on_exec_and_no_child_holds_it() {
        let (p, f) = lock_file();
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
    }

    /// T45: only K5's daemon receives the fd.
    #[test]
    fn t45_the_lock_goes_only_to_k5s_daemon() {
        let mut k2 = k5_daemon();
        k2.identifier = Some(K2_DAEMON_ID.into());
        k2.brand_mark = Some("k2".into());
        let mut ad_hoc = k5_daemon();
        ad_hoc.satisfies_requirement = false;
        let mut app = k5_daemon();
        app.identifier = Some("dev.k5.app".into());
        let mut debugged = k5_daemon();
        debugged.cs_status |= cs::DEBUGGED;
        for (name, facts) in [("a K2 daemon", k2), ("an ad-hoc binary", ad_hoc), ("K5's app", app), ("a debug-attached daemon", debugged)] {
            let (_p, lock) = lock_file();
            let (a, b) = UnixStream::pair().unwrap();
            assert!(send_lock(&a, &lock, &Fake(facts), uid()).is_err(), "{name}");
            drop(a);
            assert!(recv_fd(&b).unwrap().is_none(), "{name}: nothing was sent");
        }
        // K5's daemon gets it, and holds the same lock.
        let (p, lock) = lock_file();
        let (a, b) = UnixStream::pair().unwrap();
        send_lock(&a, &lock, &Fake(k5_daemon()), uid()).unwrap();
        let got = recv_fd(&b).unwrap().expect("an fd");
        assert!(is_cloexec(&got));
        drop(lock);
        // The engine closed its copy; the receiver's copy still holds it.
        let other = std::fs::File::open(&p).unwrap();
        assert_ne!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        drop(got);
        // Free once the last copy closes. Another test in this binary may be
        // starting a child at this moment (its fork holds every fd until its
        // exec closes the close-on-exec ones), so allow it a moment.
        let free = (0..100).any(|_| {
            let ok = unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
            if !ok {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            ok
        });
        assert!(free, "the lock stays held after both copies closed");
    }
}
