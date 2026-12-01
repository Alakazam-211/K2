//! Windows: whether a folder is this user's and closed to other users'
//! writes (the Windows half of "this user's, not writable by the group or
//! others": PRD 12.3.5 (i), the handoff file's folder, the moved-home
//! facts). The Steward's ruling (v2.4):
//!
//! - **Owner:** exactly this process's user (`TokenUser`),
//!   `BUILTIN\Administrators` (`S-1-5-32-544`) or LocalSystem
//!   (`S-1-5-18`), by those SIDs, elevated or not: an elevated run's new
//!   folders are owned by Administrators, and a later normal run accepts
//!   them. Any other owner is refused.
//! - **Access list, an allow list:** a write bit (write or append data,
//!   delete-child, write attributes, DELETE, WRITE_DAC, WRITE_OWNER,
//!   GENERIC_ALL, GENERIC_WRITE) may be granted only to this user,
//!   Administrators or SYSTEM, and to CREATOR OWNER only in an
//!   inherit-only entry. Any other SID with a write bit (an open group,
//!   another user, a custom group) is refused, and so is an allow entry of
//!   a kind K2 doesn't read. A missing access list is refused.
//!
//! The rules ([`decide`]) work on SID bytes, so they are tested on every
//! system; only reading the folder and the token is Windows code.

/// Access bits that let a holder change the folder or what is in it.
pub const WRITE_BITS: u32 = 0x0002 // FILE_WRITE_DATA / FILE_ADD_FILE
    | 0x0004 // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
    | 0x0040 // FILE_DELETE_CHILD
    | 0x0100 // FILE_WRITE_ATTRIBUTES
    | 0x0001_0000 // DELETE
    | 0x0004_0000 // WRITE_DAC
    | 0x0008_0000 // WRITE_OWNER
    | 0x1000_0000 // GENERIC_ALL
    | 0x4000_0000; // GENERIC_WRITE

/// `ACCESS_ALLOWED_ACE_TYPE`.
pub const ACCESS_ALLOWED: u8 = 0;
/// The other allow kinds (compound, object, callback, callback object):
/// not read by K2, so refused.
pub const OTHER_ALLOW_KINDS: [u8; 4] = [4, 5, 9, 11];
/// `INHERIT_ONLY_ACE`.
pub const INHERIT_ONLY: u8 = 0x08;

/// `BUILTIN\Administrators` (`S-1-5-32-544`), as SID bytes.
pub const ADMINISTRATORS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 0x02, 0, 0];
/// LocalSystem (`S-1-5-18`).
pub const LOCAL_SYSTEM: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
/// CREATOR OWNER (`S-1-3-0`).
pub const CREATOR_OWNER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0];

/// What the token says, as SID bytes.
#[derive(Debug, Clone, Default)]
pub struct Token {
    pub user: Vec<u8>,
}

/// One entry of the folder's access list.
#[derive(Debug, Clone)]
pub struct Ace {
    pub kind: u8,
    pub flags: u8,
    pub mask: u32,
    pub sid: Vec<u8>,
}

/// The SIDs trusted as owner and with write: this user, Administrators,
/// SYSTEM.
fn trusted(sid: &[u8], t: &Token) -> bool {
    sid == t.user.as_slice() || sid == ADMINISTRATORS.as_slice() || sid == LOCAL_SYSTEM.as_slice()
}

/// Whether `owner` is accepted.
pub fn owner_accepted(owner: &[u8], t: &Token) -> bool {
    trusted(owner, t)
}

/// The rules over what was read: `owner` (none: refused), `dacl` (none:
/// anyone can write, refused).
pub fn decide(dir: &str, owner: Option<&[u8]>, dacl: Option<&[Ace]>, t: &Token) -> Result<(), String> {
    if !owner.is_some_and(|o| owner_accepted(o, t)) {
        return Err(format!("{dir} isn't this user's"));
    }
    let Some(aces) = dacl else { return Err(format!("{dir} has no access list (anyone can write it)")) };
    for a in aces {
        if OTHER_ALLOW_KINDS.contains(&a.kind) {
            return Err(format!("{dir} has an access entry of a kind this check doesn't read (kind {})", a.kind));
        }
        if a.kind != ACCESS_ALLOWED || a.mask & WRITE_BITS == 0 {
            continue;
        }
        if trusted(&a.sid, t) || (a.sid.as_slice() == CREATOR_OWNER.as_slice() && a.flags & INHERIT_ONLY != 0) {
            continue;
        }
        return Err(format!("{dir} can be written by another user or group"));
    }
    Ok(())
}

#[cfg(windows)]
pub use sys::private_to_this_user;

#[cfg(windows)]
mod sys {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        GetAce, GetLengthSid, GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{decide, Ace, Token};

    fn sid_bytes(sid: PSID) -> Vec<u8> {
        if sid.is_null() {
            return Vec::new();
        }
        // SAFETY: a valid SID; GetLengthSid gives its size.
        let len = unsafe { GetLengthSid(sid) } as usize;
        // SAFETY: `len` bytes from a valid SID.
        unsafe { std::slice::from_raw_parts(sid as *const u8, len) }.to_vec()
    }

    /// One token information class, in a buffer aligned for its struct.
    fn token_info(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<u64>, String> {
        let mut len = 0u32;
        // SAFETY: a size query (null buffer, zero length).
        unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut len) };
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: a buffer of at least `len` bytes.
        if unsafe { GetTokenInformation(token, class, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len) } == 0 {
            return Err(format!("can't read this process's token ({})", std::io::Error::last_os_error()));
        }
        Ok(buf)
    }

    fn this_token() -> Result<Token, String> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the current process pseudo-handle and an out pointer.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(format!("can't open this process's token ({})", std::io::Error::last_os_error()));
        }
        let r = token_info(token, TokenUser);
        // SAFETY: the token handle opened above.
        unsafe { CloseHandle(token) };
        let user = r?;
        // SAFETY: the buffer holds a TOKEN_USER.
        Ok(Token { user: sid_bytes(unsafe { (*(user.as_ptr() as *const TOKEN_USER)).User.Sid }) })
    }

    /// `Ok(())` when `dir` passes [`decide`] for this process's token.
    pub fn private_to_this_user(dir: &Path) -> Result<(), String> {
        let name: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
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
        let read = || -> Result<(Vec<u8>, Option<Vec<Ace>>), String> {
            let owner = sid_bytes(owner);
            if dacl.is_null() {
                return Ok((owner, None));
            }
            // SAFETY: a valid ACL from GetNamedSecurityInfoW.
            let count = unsafe { (*dacl).AceCount };
            let mut aces = Vec::with_capacity(count as usize);
            for i in 0..u32::from(count) {
                let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
                // SAFETY: an index below AceCount and an out pointer.
                if unsafe { GetAce(dacl, i, &mut ace) } == 0 || ace.is_null() {
                    return Err(format!("can't read {}'s access list", dir.display()));
                }
                // SAFETY: every ACE starts with an ACE_HEADER.
                let h = unsafe { *(ace as *const ACE_HEADER) };
                if h.AceType != super::ACCESS_ALLOWED {
                    aces.push(Ace { kind: h.AceType, flags: h.AceFlags, mask: 0, sid: Vec::new() });
                    continue;
                }
                // SAFETY: an access-allowed ACE: its mask, then its SID at SidStart.
                let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
                let sid = sid_bytes(std::ptr::addr_of!(allowed.SidStart) as PSID);
                aces.push(Ace { kind: h.AceType, flags: h.AceFlags, mask: allowed.Mask, sid });
            }
            Ok((owner, Some(aces)))
        };
        let r = read();
        // SAFETY: allocated by GetNamedSecurityInfoW (LocalAlloc).
        unsafe { LocalFree(sd) };
        let (owner, aces) = r?;
        let token = this_token()?;
        decide(&dir.display().to_string(), (!owner.is_empty()).then_some(owner.as_slice()), aces.as_deref(), &token)
    }
}

#[cfg(test)]
#[path = "win_acl_tests.rs"]
mod tests;
