//! The person's step for Restore and the cleanup, on every system (the
//! Steward's V3 mark: a way back from every screen where K2 refuses to
//! start, gated by the person at this computer):
//! - macOS: Touch ID or the login password (`mac::person`, in the app);
//! - Windows: Windows Hello or the Windows credential prompt, through K2's
//!   daemon binary's `--k5-person-check` mode (its tested
//!   `vault::windows_presence`), which the app runs from its own bundle;
//! - Linux: the person's login password, checked by the system's own
//!   `unix_chkpwd` (PAM's helper for a user checking their own password),
//!   never stored.

/// The daemon binary's person-check mode (Windows).
pub const PERSON_CHECK_ARG: &str = "--k5-person-check";
/// Its exit codes: approved, declined, nobody can answer here.
pub const PERSON_OK: i32 = 0;
pub const PERSON_DECLINED: i32 = 3;
pub const PERSON_UNAVAILABLE: i32 = 4;

/// Move back's words (PRD 12.3.2: the reason names what happens).
pub const MOVE_BACK_REASON: &str = "move this computer’s server back to K2 and start K2 again";

/// The fixed words for each person check (K2 Design: macOS and Windows
/// show "<app> is trying to <reason>"). The daemon's helper mode takes only
/// these ids, never words from its caller.
pub fn reason(id: &str) -> Option<&'static str> {
    match id {
        "restore" => Some("cancel the switch to K5 and start K2 again on this computer"),
        "cleanup" => Some(super::retire::STATE5_REASON),
        "move-back" => Some(MOVE_BACK_REASON),
        _ => None,
    }
}

/// The system's own helper for checking a user's own password.
#[cfg(target_os = "linux")]
const CHKPWD: [&str; 3] = ["/usr/sbin/unix_chkpwd", "/sbin/unix_chkpwd", "/usr/bin/unix_chkpwd"];

/// Linux: check `password` as this user's login password with
/// `unix_chkpwd <user> nonull` (the password on its stdin, NUL-ended, as
/// PAM sends it). The user is the user record's, never `$USER`.
#[cfg(target_os = "linux")]
pub fn check_login_password(password: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::process::Stdio;
    let user = user_name().ok_or("this user has no user record")?;
    let helper = CHKPWD.iter().find(|p| std::path::Path::new(p).is_file()).ok_or("this system has no unix_chkpwd to check the password with")?;
    if password.is_empty() || password.contains(&0) {
        return Err("not confirmed".into());
    }
    let mut child = crate::bg_proc::command(helper)
        .args([user.as_str(), "nonull"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't run {helper} ({e})"))?;
    {
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        stdin.write_all(password).and_then(|_| stdin.write_all(&[0])).map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("not confirmed".into())
    }
}

/// This user's login name from the user record.
#[cfg(target_os = "linux")]
fn user_name() -> Option<String> {
    use std::ffi::CStr;
    // SAFETY: getuid has no preconditions; getpwuid_r with a sized buffer.
    let uid = unsafe { libc::getuid() };
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if rc != 0 || out.is_null() || pw.pw_name.is_null() {
        return None;
    }
    // SAFETY: NUL-terminated inside buf.
    let name = unsafe { CStr::from_ptr(pw.pw_name) }.to_str().ok()?.to_string();
    (!name.is_empty() && !name.starts_with('-')).then_some(name)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A wrong password (and an empty one, or one with a NUL) is refused.
    /// (A right one is the person's: pending a desktop run.)
    #[test]
    fn a_wrong_password_is_refused() {
        if CHKPWD.iter().all(|p| !std::path::Path::new(p).is_file()) {
            // No PAM helper on this machine: the check refuses, it never passes.
            assert!(check_login_password(b"anything").is_err());
            return;
        }
        assert!(check_login_password(b"definitely-not-the-password-\x01").is_err());
        assert!(check_login_password(b"").is_err());
        assert!(check_login_password(b"a\0b").is_err());
    }
}
