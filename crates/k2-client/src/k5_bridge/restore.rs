//! A switch left half done (PRD 12.3, S3, v2.1 V3): what K2's
//! "interrupted" screen offers, decided from facts, never from the flag or
//! K5's journal.
//!
//! - **K5 is finishing** when something holds `daemon.lock` (K5's takeover
//!   or K5's daemon: K2 0.46.20 never starts while the flag is up). The
//!   screen offers Open K5 only, never Restore.
//! - Otherwise the switch was **interrupted**. Open K5 when K5 is
//!   installed, Download K5 when it isn't (the download's checks, no arm),
//!   and Restore K2 only when all of these hold:
//!   1. the home hasn't moved to K5 (`moved::decide`: a marker alone,
//!      forged or stray, doesn't count);
//!   2. no holder of `daemon.lock` (a non-blocking `flock` test);
//!   3. `~/.k2` is a real folder, not a link (no home move began, or it was
//!      undone);
//!   4. no `dev.k5.vault` item under any account, from attributes only (no
//!      prompt). `kek.next` can hold the live key part-way through K5's
//!      vault step, so any item at all blocks Restore.
//!
//! With fact 4, no copy of the vault key outside K2's exists, so restoring
//! K2 never leaves two live keys. A fact that can't be read blocks Restore.
//! Restore itself is a person's step (Touch ID or the login password),
//! checked again right before it acts.
//!
//! **K2's serve record and K5's handoff file (PRD 12.3.4, v2.4) steer the
//! words only.** Restore is decided by the facts above whether or not K2
//! served, and whatever the handoff file says (a process of this user can
//! write it: a forged "aborted" never lifts fact 4). When K2 served (or its
//! record is gone while a handoff file exists) and the file says
//! "serving", the screen says "K5 stopped mid-switch" and Restore asks a
//! second time ([`Offer::Interrupted::mid_switch`]).

use std::path::{Path, PathBuf};

use super::keychain::Keychain;

/// K5's vault service (`dev.k5.vault`: K5's bundle prefix and `.vault`).
pub const K5_VAULT_SERVICE: &str = "dev.k5.vault";

/// The facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The home moved to K5 and the facts agree (`moved::decide`): a
    /// marker alone, in K2's own folder or naming any other program, isn't
    /// one (Steward L3 M1).
    pub marker: Result<bool, String>,
    /// Something holds `daemon.lock`.
    pub lock_held: Result<bool, String>,
    /// `~/.k2` is a real folder.
    pub k2_real_folder: Result<bool, String>,
    /// How many `dev.k5.vault` items exist.
    pub k5_vault_items: Result<usize, String>,
    /// The words: K2's serve record and K5's handoff file
    /// ([`super::handoff::wording`]). Never part of the decision.
    pub wording: super::handoff::Wording,
}

/// What the screen offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// K5 holds the lock: "K5 is finishing the switch. K2 can't open while
    /// it runs." [Open K5].
    K5Finishing,
    /// "The switch to K5 was interrupted. Open K5 to finish or undo it."
    Interrupted {
        /// [Open K5] (K5 installed) or [Download K5] (it isn't).
        k5_installed: bool,
        /// [Restore K2].
        restore: bool,
        /// Why Restore isn't offered (for the log and support), empty when
        /// it is.
        why_not: Vec<String>,
        /// "K5 stopped mid-switch": Restore asks the person a second time
        /// ("K5 was still bringing things over when it stopped. Restore K2
        /// anyway?") after the person check.
        mid_switch: bool,
    },
}

/// Whether some process holds `lock` (a `flock` test that takes and drops
/// the lock at once when it is free). A missing file is free. The file is
/// opened read-only and never made.
#[cfg(unix)]
pub fn lock_held(lock: &Path) -> Result<bool, String> {
    use std::os::unix::io::AsRawFd;
    let f = match std::fs::File::open(lock) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("can't open {} ({e})", lock.display())),
    };
    // SAFETY: a valid fd for the call.
    let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN) };
        return Ok(false);
    }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(true)
    } else {
        Err(format!("can't test {} ({e})", lock.display()))
    }
}

/// Windows: the daemon holds an exclusive `LockFileEx` lock on the file.
#[cfg(windows)]
pub fn lock_held(lock: &Path) -> Result<bool, String> {
    let f = match std::fs::OpenOptions::new().read(true).write(true).open(lock) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        // Opened by a holder that shares nothing: held.
        Err(e) if e.raw_os_error() == Some(32) => return Ok(true),
        Err(e) => return Err(format!("can't open {} ({e})", lock.display())),
    };
    match f.try_lock() {
        Ok(()) => {
            let _ = f.unlock();
            Ok(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("can't test {} ({e})", lock.display())),
    }
}

/// Take `daemon.lock` for Restore (the Steward's V3 round 3, MUST 1):
/// non-blocking and exclusive, made 0600 if it isn't there, held for as
/// long as the returned file lives. Restore holds it from its last fact
/// check through the flag removal, so K5's takeover can't take the lock in
/// between (and K5's engine, once it has the lock, re-reads the flag).
/// `Err` when something else holds it.
pub fn hold_lock(lock: &Path) -> Result<std::fs::File, String> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Never through a link at the lock's name (the Steward's v2.4 nit).
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let f = opts.open(lock).map_err(|e| format!("can't open {} ({e})", lock.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: a valid fd for the call.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("something holds daemon.lock (K5 may be finishing the switch)".into());
        }
    }
    #[cfg(windows)]
    f.try_lock().map_err(|_| "something holds daemon.lock (K5 may be finishing the switch)".to_string())?;
    Ok(f)
}

/// The facts while Restore itself holds `daemon.lock` ([`hold_lock`]): the
/// lock fact is Restore's own, so it reads as free.
pub fn facts_holding_lock(real_home: &Path, keychain: &dyn Keychain, _held: &std::fs::File) -> Facts {
    let mut f = facts(real_home, keychain);
    f.lock_held = Ok(false);
    f
}

/// Gather the facts for a real home.
pub fn facts(real_home: &Path, keychain: &dyn Keychain) -> Facts {
    let k2 = crate::paths::k2_home_in(real_home);
    let marker = Ok(matches!(super::moved::decide(real_home, super::moved::code_check(), super::moved::own_uid()), super::moved::Home::Moved { .. }));
    let lock_held = lock_held(&k2.join("daemon.lock"));
    let k2_real_folder = match std::fs::symlink_metadata(&k2) {
        Ok(m) => Ok(m.is_dir() && !m.file_type().is_symlink()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("can't look at {} ({e})", k2.display())),
    };
    let k5_vault_items = keychain.accounts(K5_VAULT_SERVICE).map(|a| a.len()).map_err(|e| e.to_string());
    let serve = super::records::read_serve_record(&k2);
    let wording = super::handoff::wording(&serve, &super::handoff::read(real_home, super::moved::own_uid()));
    Facts { marker, lock_held, k2_real_folder, k5_vault_items, wording }
}

/// The screen's offer from the facts.
pub fn offer(f: &Facts, k5_installed: bool) -> Offer {
    if matches!(f.lock_held, Ok(true)) {
        return Offer::K5Finishing;
    }
    let mut why_not = Vec::new();
    match &f.marker {
        Ok(false) => {}
        Ok(true) => why_not.push("the home moved to K5".to_string()),
        Err(e) => why_not.push(e.clone()),
    }
    match &f.lock_held {
        Ok(false) => {}
        Ok(true) => unreachable!("handled above"),
        Err(e) => why_not.push(e.clone()),
    }
    match &f.k2_real_folder {
        Ok(true) => {}
        Ok(false) => why_not.push("~/.k2 isn't a real folder (the home move began)".to_string()),
        Err(e) => why_not.push(e.clone()),
    }
    match &f.k5_vault_items {
        Ok(0) => {}
        Ok(n) => why_not.push(format!("{n} item(s) of {K5_VAULT_SERVICE} exist")),
        Err(e) => why_not.push(format!("can't list {K5_VAULT_SERVICE} ({e})")),
    }
    let mid_switch = f.wording == super::handoff::Wording::MidSwitch;
    Offer::Interrupted { k5_installed, restore: why_not.is_empty(), why_not, mid_switch }
}

/// The flags Restore removes: both places the pending flag can be.
pub fn pending_flags(real_home: &Path) -> [PathBuf; 2] {
    super::pending::flag_paths(real_home)
}

/// Remove the pending flag in both places (Restore's last file step; a
/// flag already gone is fine).
pub fn remove_pending_flags(real_home: &Path) -> std::io::Result<()> {
    for p in pending_flags(real_home) {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p)?,
            Ok(_) => std::fs::remove_file(&p)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// What a Restore call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// K2 is restored: the flag is gone and the lock released (the caller
    /// installs K2's daemon afresh).
    Done,
    /// "K5 stopped mid-switch": the person confirmed; Restore holds
    /// daemon.lock and waits for the second confirm.
    SecondConfirm,
}

/// A Restore that waits for the second confirm: daemon.lock, held, until
/// the next call takes it, [`Waiter::cancel`], or the timeout drops it
/// (the Steward's v2.4 SHOULD: not only on the next call or quit).
pub struct Waiter {
    slot: std::sync::Mutex<Option<(u64, std::fs::File)>>,
    next: std::sync::atomic::AtomicU64,
}

impl Default for Waiter {
    fn default() -> Self {
        Waiter::new()
    }
}

impl Waiter {
    pub const fn new() -> Waiter {
        Waiter { slot: std::sync::Mutex::new(None), next: std::sync::atomic::AtomicU64::new(1) }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<(u64, std::fs::File)>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hold `lock` for at most `timeout`.
    fn park(&'static self, lock: std::fs::File, timeout: std::time::Duration) {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.slot() = Some((id, lock));
        std::thread::spawn(move || {
            std::thread::sleep(timeout);
            let mut s = self.slot();
            if s.as_ref().is_some_and(|(held, _)| *held == id) {
                *s = None;
            }
        });
    }

    fn take(&self) -> Option<std::fs::File> {
        self.slot().take().map(|(_, f)| f)
    }

    /// Drop a waiting Restore (the person said no).
    pub fn cancel(&self) {
        self.slot().take();
    }

    /// Whether a Restore waits.
    pub fn waiting(&self) -> bool {
        self.slot().is_some()
    }
}

/// Restore's steps (PRD 12.3.4, 12.3.6), for the app on every system:
/// the facts; the person (`confirm`); daemon.lock taken; every fact again
/// under the lock; "K5 stopped mid-switch" parks the lock in `waiter` for
/// the second confirm (at most `timeout`); the pending flags removed; the
/// lock released. `second_confirm` answers a parked Restore: without one
/// waiting (none, cancelled, or timed out) it changes nothing.
pub fn restore_now(
    real_home: &Path,
    keychain: &dyn Keychain,
    confirm: &dyn Fn() -> Result<(), String>,
    second_confirm: bool,
    waiter: &'static Waiter,
    timeout: std::time::Duration,
) -> Result<Step, String> {
    let allowed = |f: &Facts| matches!(offer(f, true), Offer::Interrupted { restore: true, .. });
    let held = if second_confirm {
        waiter.take().ok_or("Restore wasn't confirmed in time, so nothing was changed. Try again.")?
    } else {
        waiter.cancel();
        if !allowed(&facts(real_home, keychain)) {
            return Err("K2 can't be restored now: something of K5's is in place. Open K5 to finish or undo the switch.".into());
        }
        confirm()?;
        hold_lock(&crate::paths::k2_home_in(real_home).join("daemon.lock"))?
    };
    let f = facts_holding_lock(real_home, keychain, &held);
    if !allowed(&f) {
        return Err("K2 can't be restored now: something of K5's is in place.".into());
    }
    if !second_confirm && matches!(offer(&f, true), Offer::Interrupted { mid_switch: true, .. }) {
        waiter.park(held, timeout);
        return Ok(Step::SecondConfirm);
    }
    remove_pending_flags(real_home).map_err(|e| format!("couldn't remove the switch's flag ({e})"))?;
    drop(held);
    Ok(Step::Done)
}

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;
