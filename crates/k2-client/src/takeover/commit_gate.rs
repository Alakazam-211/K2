//! The commit and the undo never cross (the Steward's M1, 12-03): K5's
//! daemon writes the commit marker only while it holds `commit.lock` in
//! K5's journal folder and no undo has begun (`undo-begun` absent); the
//! engine, before it undoes anything, takes the same lock and writes
//! `undo-begun`. So once [`veto`] returns, a marker is either there already
//! (the engine's facts see it and it finishes instead of undoing) or never
//! written by this takeover. A new run clears the veto ([`clear`]) before
//! it starts K5's daemon.
//!
//! The lock is `flock` on a 0600 file opened `O_NOFOLLOW`, in the journal
//! folder (0700, outside both homes, so D3's open-file check never sees
//! it). A daemon that dies holding it lets it go with its process.

use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::time::{Duration, Instant};

/// The lock both sides take.
pub const LOCK_FILE: &str = "commit.lock";
/// The engine's "an undo has begun: no commit".
pub const VETO_FILE: &str = "undo-begun";
/// How long either side waits for the other to let the lock go.
pub const WAIT: Duration = Duration::from_secs(30);

/// Held `commit.lock`; let go on drop.
pub struct Held(std::fs::File);

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: the fd is this File's own and open.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// Take `commit.lock` in `dir`, waiting up to `wait`.
pub fn take(dir: &Path, wait: Duration) -> io::Result<Held> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir.join(LOCK_FILE))?;
    let until = Instant::now() + wait;
    loop {
        // SAFETY: the fd is open for the life of `f`.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Held(f));
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EWOULDBLOCK) {
            return Err(e);
        }
        if Instant::now() >= until {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{} is held", dir.join(LOCK_FILE).display())));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn vetoed(dir: &Path) -> bool {
    // Anything at the name counts (fail closed).
    !matches!(std::fs::symlink_metadata(dir.join(VETO_FILE)), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// The engine, before any undo step: no commit from here on.
pub fn veto(dir: &Path) -> io::Result<()> {
    let _held = take(dir, WAIT)?;
    if vetoed(dir) {
        return Ok(());
    }
    let tmp = dir.join(format!(".{VETO_FILE}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&tmp)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, dir.join(VETO_FILE))?;
    std::fs::File::open(dir)?.sync_all()
}

/// The engine, starting a new run (nothing of an earlier run is left to
/// undo): K5's daemon may commit again.
pub fn clear(dir: &Path) -> io::Result<()> {
    let _held = take(dir, WAIT)?;
    match std::fs::remove_file(dir.join(VETO_FILE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// K5's daemon: run `write` (the marker) under the lock, only if no undo
/// has begun. A veto refuses: no commit, the engine undoes.
pub fn commit_if_allowed<T>(dir: &Path, write: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let _held = take(dir, WAIT)?;
    if vetoed(dir) {
        return Err(io::Error::other("no commit: K5's takeover is being undone (the engine began its undo)"));
    }
    write()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("k5-commit-gate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The real file layer: a commit before the veto lands; after it,
    /// none does; a new run's clear lets the next commit through.
    #[test]
    fn a_commit_after_the_veto_is_refused() {
        let d = dir();
        assert_eq!(commit_if_allowed(&d, || Ok(1)).unwrap(), 1);
        veto(&d).unwrap();
        veto(&d).unwrap();
        let wrote = std::cell::Cell::new(false);
        let e = commit_if_allowed(&d, || {
            wrote.set(true);
            Ok(())
        })
        .unwrap_err();
        assert!(e.to_string().contains("being undone"), "{e}");
        assert!(!wrote.get(), "nothing written under a veto");
        clear(&d).unwrap();
        commit_if_allowed(&d, || Ok(())).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The two never cross: a commit in flight (holding the lock) finishes
    /// before the veto returns, so whoever reads after the veto sees it.
    #[test]
    fn the_veto_waits_for_a_commit_in_flight() {
        let d = dir();
        let marker = d.join("takeover.json");
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let t = {
            let (d, marker) = (d.clone(), marker.clone());
            std::thread::spawn(move || {
                commit_if_allowed(&d, || {
                    started_tx.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(300));
                    std::fs::write(&marker, b"{}")
                })
            })
        };
        started_rx.recv().unwrap();
        veto(&d).unwrap();
        assert!(marker.exists(), "the veto returned before the commit in flight finished");
        t.join().unwrap().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Anything at the veto's name counts; a link isn't followed for the lock.
    #[test]
    fn the_veto_fails_closed() {
        let d = dir();
        std::fs::create_dir(d.join(VETO_FILE)).unwrap();
        assert!(commit_if_allowed(&d, || Ok(())).is_err());
        let other = dir();
        let d2 = dir();
        std::os::unix::fs::symlink(other.join("elsewhere"), d2.join(LOCK_FILE)).unwrap();
        assert!(take(&d2, Duration::from_millis(10)).is_err(), "the lock file is never a link");
        for x in [d, other, d2] {
            std::fs::remove_dir_all(x).unwrap();
        }
    }
}
