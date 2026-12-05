//! The person's step for confirming the switch, Restore and Move back, on
//! every system (the Steward's V3 mark: a way back from every screen where
//! K2 refuses to start, gated by the person at this computer). Rosson
//! 12-05: one confirm, and every system offers a password, never only
//! biometrics, and never the vault password:
//! - macOS: Touch ID or the login password (LocalAuthentication's
//!   `deviceOwnerAuthentication`, whose sheet always offers the password);
//! - Windows: Windows Hello or the Windows password (the credential
//!   prompt), through K2's daemon binary's `--k5-person-check` mode (its
//!   tested `vault::windows_presence`), which the app runs from its own
//!   bundle: Hello when it is set up, and the password prompt when it
//!   isn't or when the person closes Hello's prompt ([`windows_step`]);
//! - Linux: the person's login password, checked by the system's own
//!   `unix_chkpwd` (PAM's helper for a user checking their own password),
//!   never stored.
//!
//! The cleanup of K2's old copies has no person step (Rosson 12-05): it
//! runs by itself once K5's arrival checks pass (`retire`).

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
        "move-back" => Some(MOVE_BACK_REASON),
        _ => None,
    }
}

/// What Windows Hello answered (`UserConsentVerificationResult`, folded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelloAnswer {
    /// Hello isn't set up for this user, or no device can answer.
    NotSetUp,
    Verified,
    /// The person closed Hello's prompt.
    Closed,
    /// Hello refused (too many attempts, disabled by policy, busy).
    Refused,
}

/// The next step on Windows after Hello's answer: approved, the Windows
/// password prompt, or declined. Hello not set up, or its prompt closed,
/// goes to the password prompt (Rosson 12-05: Windows Hello OR the
/// Windows password), so a person who confirms with Hello sees one prompt
/// and a person who would rather type the password closes Hello's prompt
/// and gets the password prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsStep {
    Approved,
    AskPassword,
    Declined,
}

pub fn windows_step(hello: HelloAnswer) -> WindowsStep {
    match hello {
        HelloAnswer::Verified => WindowsStep::Approved,
        HelloAnswer::NotSetUp | HelloAnswer::Closed => WindowsStep::AskPassword,
        HelloAnswer::Refused => WindowsStep::Declined,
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
    let user = user_name().ok_or("this user has no user record")?;
    check_password_with(&CHKPWD, &user, password)
}

/// [`check_login_password`] over explicit helpers and user (tests pass a
/// fake helper that checks what it is given).
#[cfg(target_os = "linux")]
pub fn check_password_with(helpers: &[&str], user: &str, password: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::process::Stdio;
    let helper = helpers.iter().find(|p| std::path::Path::new(p).is_file()).ok_or("this system has no unix_chkpwd to check the password with")?;
    if password.is_empty() || password.contains(&0) {
        return Err("not confirmed".into());
    }
    let mut child = crate::bg_proc::command(helper)
        .args([user, "nonull"])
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

#[cfg(test)]
mod step_tests {
    use super::*;

    /// Windows: Hello OR the Windows password. Hello's yes is the one
    /// prompt; Hello not set up or closed goes to the password prompt;
    /// Hello refusing is no.
    #[test]
    fn windows_offers_the_password_whenever_hello_isnt_the_answer() {
        assert_eq!(windows_step(HelloAnswer::Verified), WindowsStep::Approved);
        assert_eq!(windows_step(HelloAnswer::NotSetUp), WindowsStep::AskPassword);
        assert_eq!(windows_step(HelloAnswer::Closed), WindowsStep::AskPassword);
        assert_eq!(windows_step(HelloAnswer::Refused), WindowsStep::Declined);
    }

    /// No person check names the vault password, and the cleanup has none.
    #[test]
    fn no_person_check_for_the_cleanup_and_none_names_the_vault() {
        assert_eq!(reason("cleanup"), None);
        for id in ["restore", "move-back"] {
            let w = reason(id).expect(id);
            assert!(!w.to_lowercase().contains("vault password"), "{w}");
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// The Linux password path: the helper gets `<user> nonull` and the
    /// password on stdin with one NUL after it (as PAM sends it); its exit
    /// 0 is a yes, anything else a no. A fake helper stands in for
    /// `unix_chkpwd` (a right password is the person's own).
    #[test]
    fn the_login_password_goes_to_the_helper_as_pam_sends_it() {
        let d = std::env::temp_dir().join(format!("k5-chkpwd-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let want = d.join("want");
        std::fs::write(&want, b"right horse\0").unwrap();
        let helper = d.join("unix_chkpwd");
        std::fs::write(
            &helper,
            format!("#!/bin/sh\n[ \"$#\" = 2 ] && [ \"$1\" = alice ] && [ \"$2\" = nonull ] || exit 9\nexec /usr/bin/cmp -s - '{}'\n", want.display()),
        )
        .unwrap();
        std::fs::set_permissions(&helper, <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755)).unwrap();
        let h = helper.to_str().unwrap();
        let ok = check_password_with(&[h], "alice", b"right horse");
        let wrong = check_password_with(&[h], "alice", b"wrong horse");
        let other_user = check_password_with(&[h], "bob", b"right horse");
        let none = check_password_with(&["/nonexistent/unix_chkpwd"], "alice", b"right horse");
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(ok, Ok(()));
        assert!(wrong.is_err() && other_user.is_err());
        assert!(none.unwrap_err().contains("no unix_chkpwd"));
    }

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
