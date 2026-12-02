//! `k2-daemon --k5-move-back` (PRD 12.3.5, v2.4): Move back, run by K2's
//! daemon binary because the stored paths K5's move rewrote include
//! `docs.redb`, which only the daemon's code opens. K2's app starts it from
//! the unconfirmed-move screen. Headless: no window, no network; one JSON
//! line out.
//!
//! The person's step is this binary's own: Touch ID or the login password
//! on a Mac (it asks itself), Windows Hello on Windows, the login password
//! on Linux (the app passes it on stdin, never in argv or the
//! environment). Then `k5_bridge::move_back::run`: the facts under
//! `daemon.lock`, K5's stored-path journal rolled back, no stored row left
//! under `~/.k5`, and the three renames.
//!
//! Exit 0 done, 2 usage, 3 not confirmed, 5 refused (the line says why).

use std::path::Path;

use k2_core::k5_bridge::move_back::{self, Deps, Done, Journal, Refusal, StoredPaths};

/// The mode's argument.
pub const MOVE_BACK_ARG: &str = "--k5-move-back";
/// Exit codes.
pub const EXIT_DONE: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_NOT_CONFIRMED: i32 = 3;
pub const EXIT_REFUSED: i32 = 5;

/// K2's stored paths through K5's stored-path code (dark in K2 0.46.20).
pub struct Stored;

impl StoredPaths for Stored {
    fn rollback(&self, k5: &Path) -> Journal {
        match std::fs::symlink_metadata(k2_core::home_rewrite::journal::path(k5)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Journal::NoJournal,
            Err(e) => return Journal::Unreadable(e.to_string()),
            Ok(_) => {}
        }
        match k2_core::home_rewrite::rollback(k5, &[&crate::docs::home_move::DocsStore]) {
            Ok(_) => Journal::RolledBack,
            Err(e) => Journal::Unreadable(e),
        }
    }

    fn rows_under_k5(&self, k5: &Path) -> Result<usize, String> {
        let user_home = k5.parent().ok_or("the K5 folder has no parent")?;
        let k5_name = k5.file_name().and_then(|n| n.to_str()).ok_or("the K5 folder has no name")?;
        k2_core::home_rewrite::rows_under(k5, user_home, k5_name, k2_core::paths::HOME_DIR_NAME)
    }
}

/// Whether argv asks for the mode.
pub fn asked(raw_args: &[std::ffi::OsString]) -> bool {
    raw_args.get(1).is_some_and(|a| a == MOVE_BACK_ARG)
}

/// Run the mode; the exit code.
pub fn run(raw_args: &[std::ffi::OsString]) -> i32 {
    if raw_args.len() != 2 {
        println!("{}", line(false, "usage", "k2-daemon --k5-move-back takes no other argument"));
        return EXIT_USAGE;
    }
    let (code, out) = outcome();
    println!("{out}");
    code
}

fn line(ok: bool, code: &str, detail: &str) -> String {
    serde_json::json!({ "mode": &MOVE_BACK_ARG[2..], "ok": ok, "code": code, "detail": detail }).to_string()
}

fn outcome() -> (i32, String) {
    use k2_core::k5_bridge::real_home::real_user_home;
    let Some(home) = real_user_home() else { return (EXIT_REFUSED, line(false, "no-home", "this user has no home in the user record")) };
    let keychain = keychain();
    let confirm = person_confirm;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let deps = Deps {
        real_home: &home,
        uid: k2_core::k5_bridge::moved::own_uid(),
        code: k2_core::k5_bridge::moved::code_check(),
        keychain: &keychain,
        stored: &Stored,
        confirm: &confirm,
        crash: &move_back::NoCrash,
        now,
    };
    match move_back::run(&deps) {
        Ok(Done::MovedBack) => (EXIT_DONE, line(true, "moved-back", "")),
        Ok(Done::Resumed) => (EXIT_DONE, line(true, "resumed", "")),
        Ok(Done::Cleaned(n)) => (EXIT_DONE, line(true, "cleaned", &format!("{n} leftover link file(s) removed"))),
        Err(Refusal::NotConfirmed(why)) => (EXIT_NOT_CONFIRMED, line(false, "not-confirmed", &why)),
        Err(Refusal::Held) => (EXIT_REFUSED, line(false, "k5-running", "K5 is running on this computer. Open K5.")),
        Err(Refusal::Busy) => (EXIT_REFUSED, line(false, "busy", "A home move or a starting daemon is using this home. Try again in a moment.")),
        Err(Refusal::MoveLock(why)) => (EXIT_REFUSED, line(false, "move-lock", &why)),
        Err(Refusal::Facts(why)) => (EXIT_REFUSED, line(false, "facts", &why.join("; "))),
        Err(Refusal::StoredPaths(why)) => (EXIT_REFUSED, line(false, "stored-paths", &why)),
        Err(Refusal::Step(why)) => (EXIT_REFUSED, line(false, "step", &why)),
    }
}

#[cfg(target_os = "macos")]
fn keychain() -> k2_core::k5_bridge::mac::keychain::MacKeychain {
    k2_core::k5_bridge::mac::keychain::MacKeychain
}

/// Windows and Linux never hold a K5 vault copy in a keychain (PRD 15.1).
#[cfg(not(target_os = "macos"))]
fn keychain() -> k2_core::k5_bridge::keychain::MemKeychain {
    k2_core::k5_bridge::keychain::MemKeychain::new()
}

#[cfg(target_os = "macos")]
fn person_confirm() -> Result<(), String> {
    crate::vault::local_auth::confirm(k2_core::k5_bridge::person::MOVE_BACK_REASON)
}

#[cfg(windows)]
fn person_confirm() -> Result<(), String> {
    match crate::vault::windows_presence::confirm(k2_core::k5_bridge::person::MOVE_BACK_REASON) {
        crate::vault::windows_presence::Answer::Approved => Ok(()),
        _ => Err("Not confirmed, so nothing was changed.".into()),
    }
}

/// Linux: the login password on stdin (at most 4096 bytes), checked by the
/// system's helper, then cleared.
#[cfg(target_os = "linux")]
fn person_confirm() -> Result<(), String> {
    use std::io::Read;
    let mut pw = zeroize::Zeroizing::new(Vec::with_capacity(4097));
    std::io::stdin().lock().take(4097).read_to_end(&mut pw).map_err(|e| e.to_string())?;
    if pw.is_empty() || pw.len() > 4096 {
        return Err("your login password is needed".into());
    }
    k2_core::k5_bridge::person::check_login_password(&pw).map_err(|_| "Not confirmed, so nothing was changed.".to_string())
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn person_confirm() -> Result<(), String> {
    Err("no person check on this system".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_takes_no_other_argument() {
        let a = |v: &[&str]| v.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert!(asked(&a(&["k2-daemon", "--k5-move-back"])));
        assert!(!asked(&a(&["k2-daemon"])));
        assert_eq!(run(&a(&["k2-daemon", "--k5-move-back", "--yes"])), EXIT_USAGE);
    }
}
