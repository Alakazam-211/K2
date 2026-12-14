//! Process-wide "this daemon has handed off" flag (runtime stage H).
//!
//! When a daemon hands its listening sockets to a successor
//! (`k2-daemon/src/handoff`), it stays alive only to pump the connections
//! it already spliced. From that moment it must start nothing: no agent
//! PTY (the successor resumes those — two would double-resume a session on
//! the same tree), no frpc (the successor adopts the running one), no
//! published service. The spawn choke points in k2-core
//! ([`crate::terminal::daemon_pty::DaemonPtySession::spawn`], the tunnel
//! connector) check [`draining`] and refuse.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static DRAINING: AtomicBool = AtomicBool::new(false);

/// The refusal text every guarded spawn returns.
pub const REFUSAL: &str = "this daemon has handed off to its successor and only drains live \
     connections — refusing to start anything new";

/// Enter drain-only mode. One-way: a daemon never leaves it.
pub fn set_draining() {
    DRAINING.store(true, Ordering::SeqCst);
}

/// True once [`set_draining`] ran.
pub fn draining() -> bool {
    DRAINING.load(Ordering::SeqCst)
}

/// `Err(REFUSAL)` while draining.
pub fn guard() -> Result<(), String> {
    if draining() {
        Err(REFUSAL.to_string())
    } else {
        Ok(())
    }
}

static PREDECESSOR: AtomicU32 = AtomicU32::new(0);

/// The daemon `pid` handed its sockets to this one.
pub fn set_predecessor(pid: u32) {
    PREDECESSOR.store(pid, Ordering::SeqCst);
}

/// The pid of the daemon this one took over from, when it booted from a
/// hand-off.
pub fn predecessor_pid() -> Option<u32> {
    match PREDECESSOR.load(Ordering::SeqCst) {
        0 | 1 => None,
        p => Some(p),
    }
}

/// The predecessor still runs: it pumps the connections it had, and may
/// hold a port or a file until it ends.
pub fn predecessor_alive() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill with signal 0 only checks the pid.
        predecessor_pid().is_some_and(|p| unsafe { libc::kill(p as i32, 0) } == 0)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Test-only: leave drain mode so later tests in the binary start clean.
#[doc(hidden)]
pub fn reset_for_tests() {
    DRAINING.store(false, Ordering::SeqCst);
}
