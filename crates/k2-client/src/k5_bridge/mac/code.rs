//! Code-signature facts for the process on the other end of a Unix socket
//! (PRD 6.4), from its audit token (`LOCAL_PEERTOKEN`; never
//! `LOCAL_PEERPID`, so pid reuse and exec-after-connect fail).
//!
//! The token and `SecCodeCopyGuestWithAttributes` calls follow deskd's
//! (`k2-deskd/src/mac/peer.rs`), not its flags (0) or its debug-build
//! requirement. On the `SecCode` for that exact process:
//! 1. `SecCodeCheckValidity` (strict) against the identity's Developer ID
//!    requirement, and the static code taken from it (the running
//!    architecture's slice, Rosetta included) checked strictly too;
//! 2. the dynamic signing information: status flags, entitlements, the
//!    running cdhash;
//! 3. the static code's signed `Info.plist` `CFBundleVersion` and cdhash;
//! 4. the main executable's path, its brand mark, and translocation.
//!
//! `recheck` runs (1) again on the same `SecCode` right before a write.

use std::ffi::c_void;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::{CFURLRef, CFURL};

use crate::k5_bridge::peer::{brand_mark_in, CapturedPeer, CodeCheck, Identity, PeerFacts, PeerInspector};

type OSStatus = i32;
type SecCodeRef = *const c_void;
type SecStaticCodeRef = *const c_void;
type SecRequirementRef = *const c_void;

const SOL_LOCAL: libc::c_int = 0;
const LOCAL_PEERTOKEN: libc::c_int = 0x006;

/// `kSecCSSigningInformation | kSecCSRequirementInformation |
/// kSecCSDynamicInformation`.
const SIGNING_INFO: u32 = (1 << 1) | (1 << 2) | (1 << 3);
/// The static-code part only.
const STATIC_INFO: u32 = (1 << 1) | (1 << 2);
/// `kSecCSStrictValidate`.
const STRICT: u32 = 1 << 4;
/// errSecCSReqFailed, errSecCSUnsigned: not ours (not an error).
const NOT_SATISFIED: [OSStatus; 2] = [-67050, -67062];

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecGuestAttributeAudit: CFStringRef;
    static kSecCodeInfoStatus: CFStringRef;
    static kSecCodeInfoEntitlementsDict: CFStringRef;
    static kSecCodeInfoUnique: CFStringRef;
    static kSecCodeInfoPList: CFStringRef;
    static kSecCodeInfoIdentifier: CFStringRef;
    static kSecCodeInfoMainExecutable: CFStringRef;
    fn SecCodeCopyGuestWithAttributes(host: SecCodeRef, attrs: CFDictionaryRef, flags: u32, guest: *mut SecCodeRef) -> OSStatus;
    fn SecCodeCheckValidity(code: SecCodeRef, flags: u32, req: SecRequirementRef) -> OSStatus;
    fn SecCodeCopyStaticCode(code: SecCodeRef, flags: u32, out: *mut SecStaticCodeRef) -> OSStatus;
    fn SecCodeCopySigningInformation(code: SecStaticCodeRef, flags: u32, info: *mut CFDictionaryRef) -> OSStatus;
    fn SecStaticCodeCreateWithPath(path: CFURLRef, flags: u32, out: *mut SecStaticCodeRef) -> OSStatus;
    fn SecStaticCodeCheckValidity(code: SecStaticCodeRef, flags: u32, req: SecRequirementRef) -> OSStatus;
    fn SecRequirementCreateWithString(text: CFStringRef, flags: u32, req: *mut SecRequirementRef) -> OSStatus;
    fn SecTranslocateIsTranslocatedURL(path: CFURLRef, translocated: *mut bool, error: *mut CFTypeRef) -> u8;
}

extern "C" {
    /// The kernel's code-signing ops for the exact process an audit token
    /// names (pid and pid version; <sys/codesign.h>).
    fn csops_audittoken(pid: libc::pid_t, ops: u32, useraddr: *mut c_void, usersize: usize, token: *const AuditToken) -> libc::c_int;
}

/// `CS_OPS_STATUS`: the process's code-signing flags, as the kernel holds them.
const CS_OPS_STATUS: u32 = 0;
/// `CS_OPS_CDHASH`: the cdhash of the code the kernel validated for the
/// process (20 bytes).
const CS_OPS_CDHASH: u32 = 5;

/// The kernel's status flags for the process `tok` names; fails when that
/// process (pid and pid version) is gone.
fn kernel_status(tok: &AuditToken) -> Result<u32, String> {
    let mut status: u32 = 0;
    // SAFETY: a 4-byte out buffer; the token is plain data.
    let rc = unsafe { csops_audittoken(tok.val[5] as libc::pid_t, CS_OPS_STATUS, (&mut status as *mut u32).cast(), 4, tok) };
    if rc != 0 {
        return Err(format!("csops status: {}", std::io::Error::last_os_error()));
    }
    Ok(status)
}

/// The kernel's cdhash for the process `tok` names (what it runs, not what
/// is on disk now).
fn kernel_cdhash(tok: &AuditToken) -> Result<Vec<u8>, String> {
    let mut hash = [0u8; 20];
    // SAFETY: a 20-byte out buffer; the token is plain data.
    let rc = unsafe { csops_audittoken(tok.val[5] as libc::pid_t, CS_OPS_CDHASH, hash.as_mut_ptr().cast(), hash.len(), tok) };
    if rc != 0 {
        return Err(format!("csops cdhash: {}", std::io::Error::last_os_error()));
    }
    Ok(hash.to_vec())
}

/// An owned CF object (released on drop).
struct Owned(CFTypeRef);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference.
            unsafe { core_foundation::base::CFRelease(self.0) }
        }
    }
}
// SAFETY: Security's code objects are thread-safe CF types; one owner.
unsafe impl Send for Owned {}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AuditToken {
    val: [u32; 8],
}

fn peer_token(sock: &UnixStream) -> Result<AuditToken, String> {
    let mut tok = AuditToken::default();
    let mut len = std::mem::size_of::<AuditToken>() as libc::socklen_t;
    // SAFETY: tok is a correctly sized out buffer.
    let rc = unsafe { libc::getsockopt(sock.as_raw_fd(), SOL_LOCAL, LOCAL_PEERTOKEN, (&mut tok as *mut AuditToken).cast(), &mut len) };
    if rc != 0 {
        return Err(format!("LOCAL_PEERTOKEN: {}", std::io::Error::last_os_error()));
    }
    if len as usize != std::mem::size_of::<AuditToken>() {
        return Err(format!("LOCAL_PEERTOKEN gave {len} bytes"));
    }
    Ok(tok)
}

fn requirement(text: &str) -> Result<Owned, String> {
    let s = CFString::new(text);
    let mut req: SecRequirementRef = std::ptr::null();
    // SAFETY: s lives for the call; req is an out pointer.
    let st = unsafe { SecRequirementCreateWithString(s.as_concrete_TypeRef(), 0, &mut req) };
    if st != 0 || req.is_null() {
        return Err(format!("the code requirement didn't parse ({st})"));
    }
    Ok(Owned(req))
}

fn signing_info(code: CFTypeRef, flags: u32) -> Result<CFDictionary<CFString, CFType>, String> {
    let mut info: CFDictionaryRef = std::ptr::null();
    // SAFETY: code is a live SecCode/SecStaticCode; info is an out pointer.
    let st = unsafe { SecCodeCopySigningInformation(code, flags, &mut info) };
    if st != 0 || info.is_null() {
        return Err(format!("SecCodeCopySigningInformation ({st})"));
    }
    // SAFETY: a +1 dictionary from a Copy call.
    Ok(unsafe { CFDictionary::wrap_under_create_rule(info) })
}

fn get(d: &CFDictionary<CFString, CFType>, key: CFStringRef) -> Option<CFType> {
    // SAFETY: the key is a Security constant (a static CFString).
    let k = unsafe { CFString::wrap_under_get_rule(key) };
    d.find(&k).map(|v| (*v).clone())
}

fn data_of(v: Option<CFType>) -> Option<Vec<u8>> {
    v.and_then(|v| v.downcast::<CFData>()).map(|d| d.bytes().to_vec())
}

fn string_of(v: Option<CFType>) -> Option<String> {
    v.and_then(|v| v.downcast::<CFString>()).map(|s| s.to_string())
}

/// Entitlement keys whose value isn't `false`.
fn entitlements_of(v: Option<CFType>) -> Vec<String> {
    let Some(d) = v.and_then(|v| v.downcast::<CFDictionary>()) else { return Vec::new() };
    // SAFETY: an entitlements dictionary has string keys.
    let d: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_get_rule(d.as_concrete_TypeRef()) };
    let (keys, values) = d.get_keys_and_values();
    let mut out = Vec::new();
    for (k, v) in keys.into_iter().zip(values) {
        // SAFETY: keys are CFStrings, values CF objects of the dictionary.
        let k = unsafe { CFString::wrap_under_get_rule(k as CFStringRef) }.to_string();
        let v = unsafe { CFType::wrap_under_get_rule(v) };
        let off = v.downcast::<CFBoolean>().is_some_and(|b| !bool::from(b));
        if !off {
            out.push(k);
        }
    }
    out
}

fn path_of(v: Option<CFType>) -> Option<PathBuf> {
    v.and_then(|v| v.downcast::<CFURL>()).and_then(|u| u.to_path())
}

fn translocated(path: &Path) -> bool {
    if path.to_string_lossy().contains("/AppTranslocation/") {
        return true;
    }
    let Some(url) = CFURL::from_path(path, false) else { return true };
    let mut t = false;
    // SAFETY: url lives for the call; t is an out bool; no error wanted.
    let ok = unsafe { SecTranslocateIsTranslocatedURL(url.as_concrete_TypeRef(), &mut t, std::ptr::null_mut()) };
    ok == 0 || t
}

struct MacPeer {
    code: Owned,
    uid: u32,
    token: AuditToken,
}

impl MacPeer {
    fn validity(&self, who: &Identity) -> Result<bool, String> {
        let req = requirement(&who.requirement())?;
        // SAFETY: live code and requirement.
        let st = unsafe { SecCodeCheckValidity(self.code.0, STRICT, req.0) };
        if NOT_SATISFIED.contains(&st) {
            return Ok(false);
        }
        if st != 0 {
            return Err(format!("SecCodeCheckValidity ({st})"));
        }
        let mut stat: SecStaticCodeRef = std::ptr::null();
        // SAFETY: live code; stat is an out pointer.
        let st = unsafe { SecCodeCopyStaticCode(self.code.0, 0, &mut stat) };
        if st != 0 || stat.is_null() {
            return Err(format!("SecCodeCopyStaticCode ({st})"));
        }
        let stat = Owned(stat);
        // SAFETY: live static code and requirement.
        let st = unsafe { SecStaticCodeCheckValidity(stat.0, STRICT, req.0) };
        if NOT_SATISFIED.contains(&st) {
            return Ok(false);
        }
        if st != 0 {
            return Err(format!("SecStaticCodeCheckValidity ({st})"));
        }
        Ok(true)
    }
}

impl CapturedPeer for MacPeer {
    fn facts(&mut self, who: &Identity) -> Result<PeerFacts, String> {
        let satisfies = self.validity(who)?;
        let dynamic = signing_info(self.code.0, SIGNING_INFO)?;
        let status = get(&dynamic, unsafe { kSecCodeInfoStatus })
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_i64())
            .ok_or("the peer's status flags can't be read")? as u32;
        let mut stat: SecStaticCodeRef = std::ptr::null();
        // SAFETY: live code; stat is an out pointer.
        let st = unsafe { SecCodeCopyStaticCode(self.code.0, 0, &mut stat) };
        if st != 0 || stat.is_null() {
            return Err(format!("SecCodeCopyStaticCode ({st})"));
        }
        let stat = Owned(stat);
        let fixed = signing_info(stat.0, STATIC_INFO)?;
        let plist = get(&fixed, unsafe { kSecCodeInfoPList }).and_then(|v| v.downcast::<CFDictionary>());
        let signed_version = plist.and_then(|p| {
            // SAFETY: an Info.plist dictionary has string keys.
            let p: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_get_rule(p.as_concrete_TypeRef()) };
            string_of(p.find(CFString::new("CFBundleVersion")).map(|v| (*v).clone()))
        });
        let executable = path_of(get(&fixed, unsafe { kSecCodeInfoMainExecutable }));
        let brand_mark = executable.as_deref().and_then(|p| std::fs::read(p).ok()).and_then(|b| brand_mark_in(&b));
        Ok(PeerFacts {
            uid: self.uid,
            satisfies_requirement: satisfies,
            identifier: string_of(get(&dynamic, unsafe { kSecCodeInfoIdentifier })),
            cs_status: status | kernel_status(&self.token)?,
            entitlements: entitlements_of(get(&dynamic, unsafe { kSecCodeInfoEntitlementsDict })),
            signed_version,
            // The kernel's cdhash of the running process; the static
            // code's is from what is on disk (Steward M1 SHOULD 1).
            running_cdhash: Some(kernel_cdhash(&self.token)?),
            static_cdhash: data_of(get(&fixed, unsafe { kSecCodeInfoUnique })),
            translocated: executable.as_deref().is_none_or(translocated),
            brand_mark,
            executable,
        })
    }

    fn recheck(&self, who: &Identity) -> Result<(), String> {
        if !self.validity(who)? {
            return Err("the peer no longer satisfies its requirement".into());
        }
        // The flags again, from the kernel: still valid, no debugger.
        let s = kernel_status(&self.token)?;
        if s & crate::k5_bridge::peer::cs::VALID == 0 || s & crate::k5_bridge::peer::cs::DEBUGGED != 0 {
            return Err("the peer's code-signing status changed".into());
        }
        Ok(())
    }

    /// The kernel answers for the exact process the token names (pid and
    /// pid version): ESRCH once it is gone, even when its pid was reused.
    fn running(&self) -> Result<bool, String> {
        let mut status: u32 = 0;
        // SAFETY: a 4-byte out buffer; the token is plain data.
        let rc = unsafe { csops_audittoken(self.token.val[5] as libc::pid_t, CS_OPS_STATUS, (&mut status as *mut u32).cast(), 4, &self.token) };
        if rc == 0 {
            return Ok(true);
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::ESRCH) => Ok(false),
            _ => Err(format!("csops status: {e}")),
        }
    }
}

/// The real inspector.
pub struct MacInspector;

impl PeerInspector for MacInspector {
    fn capture(&self, stream: &UnixStream) -> Result<Box<dyn CapturedPeer>, String> {
        let tok = peer_token(stream)?;
        // The audit token's second word is the effective uid (bsm's
        // audit_token_to_euid); check it against the socket's own answer.
        let mut euid: libc::uid_t = 0;
        let mut egid: libc::gid_t = 0;
        // SAFETY: out pointers for a connected socket.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut euid, &mut egid) } != 0 || euid != tok.val[1] {
            return Err("the peer's user can't be confirmed".into());
        }
        let data = CFData::from_buffer(
            // SAFETY: the token is plain old data.
            unsafe { std::slice::from_raw_parts((&tok as *const AuditToken).cast::<u8>(), std::mem::size_of::<AuditToken>()) },
        );
        // SAFETY: the key is Security's constant.
        let key = unsafe { CFString::wrap_under_get_rule(kSecGuestAttributeAudit) };
        let attrs = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), data.as_CFType())]);
        let mut code: SecCodeRef = std::ptr::null();
        // SAFETY: attrs lives for the call; code is an out pointer.
        let st = unsafe { SecCodeCopyGuestWithAttributes(std::ptr::null(), attrs.as_concrete_TypeRef(), 0, &mut code) };
        if st != 0 || code.is_null() {
            return Err(format!("SecCodeCopyGuestWithAttributes ({st})"));
        }
        Ok(Box::new(MacPeer { code: Owned(code), uid: tok.val[1], token: tok }))
    }
}

/// Static checks of a program on disk (the marker's owner).
pub struct MacCode;

impl CodeCheck for MacCode {
    fn satisfies(&self, path: &Path, requirement_text: &str) -> Result<bool, String> {
        let url = CFURL::from_path(path, path.is_dir()).ok_or("not a path")?;
        let mut code: SecStaticCodeRef = std::ptr::null();
        // SAFETY: url lives for the call; code is an out pointer.
        let st = unsafe { SecStaticCodeCreateWithPath(url.as_concrete_TypeRef(), 0, &mut code) };
        if st != 0 || code.is_null() {
            return Ok(false);
        }
        let code = Owned(code);
        let req = requirement(requirement_text)?;
        // SAFETY: live code and requirement.
        match unsafe { SecStaticCodeCheckValidity(code.0, STRICT, req.0) } {
            0 => Ok(true),
            st if NOT_SATISFIED.contains(&st) => Ok(false),
            st => Err(format!("check the signature of {} ({st})", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::k5_bridge::peer::{check, Identity};

    /// The test binary is ad hoc signed: valid code that fails every
    /// identity's Developer ID requirement. (The signed rows are pending a
    /// Mac run with K2's and K5's release builds.)
    #[test]
    fn a_test_process_fails_every_identity() {
        let (a, _b) = UnixStream::pair().unwrap();
        let mut peer = MacInspector.capture(&a).expect("capture this process");
        let uid = unsafe { libc::getuid() };
        for who in [Identity::K2App, Identity::K5Daemon, Identity::K5App, Identity::K2Bridge { floor: crate::k5_bridge::version::Version::parse("0.46.20").unwrap() }] {
            let facts = peer.facts(&who).expect("facts");
            assert_eq!(facts.uid, uid);
            assert!(!facts.satisfies_requirement);
            assert!(check(&who, &facts, uid).is_err());
            assert!(peer.recheck(&who).is_err());
        }
        // This very process runs.
        assert_eq!(peer.running(), Ok(true));
    }

    /// A child captured while it runs is gone once it exited and was
    /// reaped: the token's pid version, not the pid, decides.
    #[test]
    fn a_captured_child_reads_as_gone_after_it_exits() {
        use std::os::unix::net::UnixListener;
        let dir = std::path::PathBuf::from("/tmp").join(format!("k5-run-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("p.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        // A child that connects and then waits for its stdin to close.
        let mut child = std::process::Command::new("/usr/bin/nc")
            .args(["-U", sock.to_str().unwrap()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("nc runs");
        let (conn, _) = listener.accept().unwrap();
        let peer = MacInspector.capture(&conn).expect("capture the child");
        assert_eq!(peer.running(), Ok(true), "the child runs");
        drop(child.stdin.take());
        let _ = child.kill();
        child.wait().unwrap();
        assert_eq!(peer.running(), Ok(false), "the child is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
