//! Windows: whether a folder is this user's and closed to other users'
//! writes (the Windows half of "this user's, not writable by the group or
//! others": PRD 12.3.5 (i), the handoff file's folder, the moved-home
//! facts).
//!
//! - The folder's owner SID (`GetNamedSecurityInfoW`) must equal this
//!   process's user SID (the token's `TokenUser`).
//! - Its DACL must exist and grant no write to Everyone (`S-1-1-0`), Users
//!   (`S-1-5-32-545`) or Authenticated Users (`S-1-5-11`). An inherit-only
//!   entry applies to children only and isn't counted.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::{ConvertStringSidToSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    EqualSid, GetAce, GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Access bits that let a holder change the folder or what is in it.
const WRITE_BITS: u32 = 0x0002 // FILE_WRITE_DATA / FILE_ADD_FILE
    | 0x0004 // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
    | 0x0040 // FILE_DELETE_CHILD
    | 0x0100 // FILE_WRITE_ATTRIBUTES
    | 0x0001_0000 // DELETE
    | 0x0004_0000 // WRITE_DAC
    | 0x0008_0000 // WRITE_OWNER
    | 0x1000_0000 // GENERIC_ALL
    | 0x4000_0000; // GENERIC_WRITE

/// The groups whose write access makes a folder not private.
const OPEN_GROUPS: [&str; 3] = ["S-1-1-0", "S-1-5-32-545", "S-1-5-11"];

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// A SID from its string form, freed on drop.
struct OwnedSid(PSID);
impl OwnedSid {
    fn parse(s: &str) -> Result<OwnedSid, String> {
        let w = wide(std::ffi::OsStr::new(s));
        let mut sid: PSID = std::ptr::null_mut();
        // SAFETY: a NUL-terminated wide string and an out pointer.
        if unsafe { ConvertStringSidToSidW(w.as_ptr(), &mut sid) } == 0 {
            return Err(format!("can't parse {s} ({})", std::io::Error::last_os_error()));
        }
        Ok(OwnedSid(sid))
    }
}
impl Drop for OwnedSid {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSidToSidW (LocalAlloc).
        unsafe { LocalFree(self.0) };
    }
}

/// This process's user SID (bytes kept alive in the returned buffer).
fn own_user_sid() -> Result<(Vec<u64>, PSID), String> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the current process pseudo-handle and an out pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(format!("can't open this process's token ({})", std::io::Error::last_os_error()));
    }
    let mut len = 0u32;
    // SAFETY: a size query (null buffer, zero length).
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len) };
    // u64 words keep the buffer aligned for TOKEN_USER.
    let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
    // SAFETY: a buffer of at least `len` bytes.
    let ok = unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len) };
    // SAFETY: the token handle opened above.
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return Err(format!("can't read this process's user ({})", std::io::Error::last_os_error()));
    }
    // SAFETY: GetTokenInformation(TokenUser) filled a TOKEN_USER at the start.
    let sid = unsafe { (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid };
    Ok((buf, sid))
}

/// `Ok(())` when `dir` is owned by this user and no open group may write it.
pub fn private_to_this_user(dir: &Path) -> Result<(), String> {
    let name = wide(dir.as_os_str());
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: a NUL-terminated path and out pointers; `sd` owns what the
    // others point into and is freed below.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != 0 {
        return Err(format!("can't read who owns {} (error {rc})", dir.display()));
    }
    let r = check(dir, owner, dacl);
    // SAFETY: allocated by GetNamedSecurityInfoW (LocalAlloc).
    unsafe { LocalFree(sd) };
    r
}

fn check(dir: &Path, owner: PSID, dacl: *mut ACL) -> Result<(), String> {
    let (_keep, me) = own_user_sid()?;
    // SAFETY: two valid SIDs.
    if owner.is_null() || unsafe { EqualSid(owner, me) } == 0 {
        return Err(format!("{} isn't this user's", dir.display()));
    }
    // A missing DACL grants everyone everything.
    if dacl.is_null() {
        return Err(format!("{} has no access list (anyone can write it)", dir.display()));
    }
    let open: Vec<OwnedSid> = OPEN_GROUPS.iter().map(|s| OwnedSid::parse(s)).collect::<Result<_, _>>()?;
    // SAFETY: a valid ACL from GetNamedSecurityInfoW.
    let count = unsafe { (*dacl).AceCount };
    for i in 0..u32::from(count) {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: an index below AceCount and an out pointer.
        if unsafe { GetAce(dacl, i, &mut ace) } == 0 || ace.is_null() {
            return Err(format!("can't read {}'s access list", dir.display()));
        }
        // SAFETY: every ACE starts with an ACE_HEADER.
        let header = unsafe { *(ace as *const ACE_HEADER) };
        if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE || u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        // SAFETY: an access-allowed ACE: its mask, then its SID at SidStart.
        let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        if allowed.Mask & WRITE_BITS == 0 {
            continue;
        }
        let sid = std::ptr::addr_of!(allowed.SidStart) as PSID;
        // SAFETY: valid SIDs.
        if open.iter().any(|g| unsafe { EqualSid(sid, g.0) } != 0) {
            return Err(format!("{} can be written by other users", dir.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder this test makes is this user's and, under a user profile,
    /// closed to the open groups.
    #[test]
    fn a_new_folder_in_the_profile_is_private() {
        let base = dirs::data_local_dir().expect("Local AppData");
        let d = base.join(format!("k5-acl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let r = private_to_this_user(&d);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(r, Ok(()));
    }

    /// A folder anyone can write (the Public profile's) isn't private.
    #[test]
    fn a_shared_folder_is_not_private() {
        let public = std::path::PathBuf::from(r"C:\Users\Public");
        assert!(private_to_this_user(&public).is_err());
    }
}
