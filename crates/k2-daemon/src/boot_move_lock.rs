//! The move lock at the daemon's boot (the Steward's shape A, 12-02).
//!
//! A home move (K5's, its undo, K2's Move back) holds
//! `<user home>/.k2-move.lock` (`k2_core::home_move::MOVE_LOCK_NAME`)
//! across its renames, and closes `daemon.lock` before it renames anything
//! (Windows can't rename a folder with a file open inside it). So every
//! daemon takes the move lock at boot, before it reads the home's layout,
//! opens `daemon.lock` or anything in the home, and lets it go only once it
//! holds `daemon.lock`: a daemon never starts on a half-moved home, and a
//! mover that finds `daemon.lock` free knows no daemon is starting either.
//!
//! A daemon that finds a move in progress waits for it ([`WAIT`]: Move back
//! waits on the person's answer, which Windows Hello gives up on after two
//! minutes), then stops with [`EXIT_MOVE_IN_PROGRESS`] so its supervisor
//! starts it again later.
//!
//! K2 0.46.19 and older never take this lock. They never move a home
//! either: the mover is always the newer program (K5's move runs inside
//! K5's daemon after K5's takeover stopped K2; Move back is K2 0.46.20's).
//!
//! Skipped when the home override is set: the daemon's home is then not in
//! the user home, and no mover touches it (rigs and tests run many daemons
//! that way at once).

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use k2_core::home_move::{lock_move, MoveLock};

/// How long a starting daemon waits for a move in progress.
pub const WAIT: Duration = Duration::from_secs(150);

/// The exit when a move still holds the lock after [`WAIT`]: "busy, start
/// me again later" (the Windows supervisor's lock-held code; launchd and
/// systemd start it again).
pub const EXIT_MOVE_IN_PROGRESS: i32 = crate::keep_alive::EXIT_ALREADY_RUNNING;

static HELD: Mutex<Vec<MoveLock>> = Mutex::new(Vec::new());

/// The user homes a mover may act on: the user record's (K2's Move back,
/// the bridge's checks) and the one the home resolver names (K5's move);
/// normally one folder.
fn homes() -> Vec<PathBuf> {
    if k2_core::paths::home_override().is_some() {
        return Vec::new();
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for h in [k2_core::k5_bridge::real_home::real_user_home(), k2_core::paths::home_dir()].into_iter().flatten() {
        let c = dunce::canonicalize(&h).unwrap_or_else(|_| h.clone());
        if !out.iter().any(|o| dunce::canonicalize(o).unwrap_or_else(|_| o.clone()) == c) {
            out.push(h);
        }
    }
    out
}

/// Take the move lock for this process, waiting up to `wait`.
pub fn take(wait: Duration) -> Result<(), String> {
    let mut held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    for home in homes() {
        held.push(lock_move(&home, wait)?);
    }
    Ok(())
}

/// [`take`] with [`WAIT`]; a move still in progress after that stops this
/// process with [`EXIT_MOVE_IN_PROGRESS`].
pub fn take_or_exit() {
    if let Err(e) = take(WAIT) {
        eprintln!("[daemon/boot] a home move is in progress ({e}): not starting now; start again later");
        std::process::exit(EXIT_MOVE_IN_PROGRESS);
    }
}

/// Let the move lock go: once `daemon.lock` is held, or before this
/// process becomes something other than the daemon (a helper, the
/// supervisor).
pub fn release() {
    HELD.lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// Whether this process holds it (tests).
pub fn held() -> bool {
    !HELD.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
}

#[cfg(test)]
mod tests {
    /// The order, as a property of the sources (the Steward's bite: a boot
    /// that ignores the move lock): K2's first check takes the move lock
    /// right after its two helper modes and before it reads the home; a
    /// K5 build takes it right after where the first check would be; the
    /// daemon lets it go only after `daemon.lock` is held, and before it
    /// becomes a helper or the supervisor.
    #[test]
    fn the_boot_takes_the_move_lock_before_the_home_and_daemon_lock() {
        let boot = include_str!("k5_handover/boot.rs");
        let first = &boot[boot.find("pub fn first(").expect("first()")..];
        let first = &first[..first.find("\n}\n").expect("end of first()")];
        let take = first.find("crate::boot_move_lock::take_or_exit()").expect("the first check takes the move lock");
        for before in ["person_check(raw_args)", "move_back_mode::asked(raw_args)"] {
            assert!(first.find(before).expect(before) < take, "{before} runs before the move lock");
        }
        for after in ["decide(real_user_home()", "first_check()", "clean_stray("] {
            assert!(take < first.find(after).expect(after), "{after} runs before the move lock is taken");
        }

        let main = include_str!("daemon_main.rs");
        let run = &main[main.find("pub fn run()").expect("run()")..];
        let first_call = run.find("crate::k5_handover::boot::first(&raw_args);").expect("first()");
        let k5_take = run.find("crate::boot_move_lock::take_or_exit();").expect("a K5 build takes the move lock in run()");
        assert!(first_call < k5_take);
        assert_eq!(run[..k5_take].trim_end().lines().last().map(str::trim), Some("#[cfg(k2_bridge_receive)]"), "the K5 take is compiled only into a build without the first check");
        for helper in ["vault::run::run_from_args", "agent_fence::run_from_args", "skin_gateway::run_from_args", "keep_alive::run()"] {
            let at = run.find(helper).unwrap_or_else(|| panic!("{helper}"));
            let release = run[..at].rfind("release_boot_move_lock();").unwrap_or_else(|| panic!("no release before {helper}"));
            assert!(k5_take < release && !run[release..at].contains("\n    if "), "the release before {helper} must be in its own branch");
        }
        let lock = main.find("if let Err(e) = acquire_daemon_singleton(&k2_dir, inherited_lock)").expect("the singleton lock");
        let release = main[lock..].find("release_boot_move_lock();").expect("released after daemon.lock is held");
        let migrate = main.find("k2_core::migration_home::migrate_home_dir()").expect("the K2SO move");
        assert!(migrate < lock + release, "the K2SO home move runs under the move lock");
    }
}

#[cfg(all(test, windows))]
#[path = "boot_move_lock_win_tests.rs"]
mod win_tests;
