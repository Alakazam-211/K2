//! Ctrl-C, a closed terminal and a polite kill while the move writes: none
//! of them ends it between two steps. A closed terminal (an ssh connection
//! that drops) is ignored: the move goes on to its end. Ctrl-C and TERM are
//! noted: the backup stops and is deleted, the swap goes on to the restart
//! (stopping there would leave a half-moved server), and the wait for the
//! daemon ends early.

use std::sync::atomic::{AtomicBool, Ordering};

static ASKED: AtomicBool = AtomicBool::new(false);

extern "C" fn note(_: libc::c_int) {
    // Async-signal-safe: one atomic store.
    ASKED.store(true, Ordering::SeqCst);
}

/// From here to the end of the program. Programs the move runs start with
/// the usual actions for INT and TERM (a caught signal isn't inherited),
/// in sessions of their own.
pub(super) fn hold() {
    let f: extern "C" fn(libc::c_int) = note;
    // SAFETY: `note` only stores to an atomic; the numbers are valid.
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, f as libc::sighandler_t);
        libc::signal(libc::SIGTERM, f as libc::sighandler_t);
    }
}

/// Someone asked the move to stop.
pub(super) fn asked() -> bool {
    ASKED.load(Ordering::SeqCst)
}

/// The same as an error, for a place where the move may stop.
pub(super) fn check() -> Result<(), String> {
    if asked() {
        Err("it was told to stop (Ctrl-C, or a kill)".to_string())
    } else {
        Ok(())
    }
}
