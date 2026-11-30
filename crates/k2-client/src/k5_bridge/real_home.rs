//! The real home folder, from the user's record, never from the
//! environment (PRD 7.4 and 11.2, v2.1 V1 and V2).
//!
//! The pending refusal, the retire modes and Restore look at this home
//! only. `HOME`, `K2_HOME`, `K5_HOME` and every other variable are ignored:
//! a program running as the same user can set any of them.
//!
//! - Unix: `getpwuid_r(getuid())`'s home directory.
//! - Windows: the profile folder from the shell's known-folder call
//!   (`dirs::home_dir`, which reads no variable there).
//!
//! `None` when the system has no record for this user (a container with an
//! arbitrary uid): no K5 app ever ran a switch on such a home.

use std::path::PathBuf;

/// This user's home folder from the system's user record.
#[cfg(unix)]
pub fn real_user_home() -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let mut size = 4096usize;
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        // SAFETY: zeroed passwd; buf is size bytes; result is an out pointer.
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut result) };
        if rc == libc::ERANGE && size < 1 << 20 {
            size *= 4;
            continue;
        }
        if rc != 0 || result.is_null() || pw.pw_dir.is_null() {
            return None;
        }
        // SAFETY: pw_dir points into buf, NUL-terminated, while buf lives.
        let dir = unsafe { CStr::from_ptr(pw.pw_dir) };
        let bytes = dir.to_bytes();
        if bytes.is_empty() || bytes[0] != b'/' {
            return None;
        }
        return Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)));
    }
}

/// This user's home folder from the system's user record.
#[cfg(windows)]
pub fn real_user_home() -> Option<PathBuf> {
    dirs::home_dir().filter(|p| p.is_absolute())
}

/// The real home's K2 folder (`<home>/.k2` by the brand's name).
pub fn real_k2_home() -> Option<PathBuf> {
    real_user_home().map(crate::paths::k2_home_in)
}

/// The real home's K5 folder (`<home>/.k5`).
pub fn real_k5_home() -> Option<PathBuf> {
    real_user_home().map(crate::paths::k5_home_in)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const CHILD: &str = "K2_TEST_REAL_HOME_CHILD";

    /// Prints the real home when run as the child of the test below.
    #[test]
    fn print_real_home_for_the_parent() {
        if std::env::var_os(CHILD).is_some() {
            println!("REAL_HOME={:?}", real_user_home());
        }
    }

    /// A same-user program can set any of these; none of them moves it.
    /// Checked in a child process, so this test binary's own environment
    /// is never changed under other tests.
    #[test]
    fn the_real_home_ignores_the_environment() {
        let here = format!("REAL_HOME={:?}", real_user_home());
        let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", "k5_bridge::real_home::tests::print_real_home_for_the_parent", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env("HOME", "/tmp/not-the-home")
            .env("K2_HOME", "/tmp/not-the-home/.k2")
            .env("K5_HOME", "/tmp/not-the-home/.k5")
            .env("USER", "nobody-else")
            .output()
            .expect("run the child");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{text}");
        // The harness may print the test's name on the same line first.
        let line = text.lines().find_map(|l| l.find("REAL_HOME=").map(|i| &l[i..])).unwrap_or_else(|| panic!("no line in {text}"));
        assert_eq!(line, here);
        assert!(!line.contains("not-the-home"));
    }
}
