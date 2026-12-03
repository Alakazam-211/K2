//! Run one of K2's programs only as the very code that was checked (K5's
//! retire step, PRD 7.4): the child is started suspended, its running code
//! is checked by its pid (our child, unreaped, so the pid can't be reused):
//! the Developer ID requirement for its identifier, valid and not
//! debugged, a signed version at or above the floor read from the code
//! that runs (cdhash match). Only then does it get the secret on stdin and
//! run. Anything else is killed before it reads a byte.

use std::ffi::{c_void, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};

use crate::k5_bridge::peer::developer_id_requirement;
use crate::k5_bridge::version::{meets_floor, Version};

type OSStatus = i32;

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecGuestAttributePid: CFStringRef;
    static kSecCodeInfoPList: CFStringRef;
    static kSecCodeInfoUnique: CFStringRef;
    fn SecCodeCopyGuestWithAttributes(host: *const c_void, attrs: CFDictionaryRef, flags: u32, guest: *mut *const c_void) -> OSStatus;
    fn SecCodeCheckValidity(code: *const c_void, flags: u32, req: *const c_void) -> OSStatus;
    fn SecCodeCopyStaticCode(code: *const c_void, flags: u32, out: *mut *const c_void) -> OSStatus;
    fn SecCodeCopySigningInformation(code: *const c_void, flags: u32, info: *mut CFDictionaryRef) -> OSStatus;
    fn SecRequirementCreateWithString(text: CFStringRef, flags: u32, req: *mut *const c_void) -> OSStatus;
}

extern "C" {
    fn csops(pid: libc::pid_t, ops: u32, useraddr: *mut c_void, usersize: usize) -> libc::c_int;
}

const STRICT: u32 = 1 << 4;
const STATIC_INFO: u32 = (1 << 1) | (1 << 2);
const CS_OPS_STATUS: u32 = 0;
const CS_OPS_CDHASH: u32 = 5;

struct Owned(CFTypeRef);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: one owned reference.
            unsafe { core_foundation::base::CFRelease(self.0) }
        }
    }
}

/// What a program must be to get the secret.
pub struct Want<'a> {
    pub identifier: &'a str,
    pub floor: &'a Version,
}

/// Check the running child `pid` against `want`.
fn check_child(pid: libc::pid_t, want: &Want) -> Result<(), String> {
    let n = CFNumber::from(pid);
    // SAFETY: Security's constant.
    let key = unsafe { CFString::wrap_under_get_rule(kSecGuestAttributePid) };
    let attrs = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), n.as_CFType())]);
    let mut code: *const c_void = std::ptr::null();
    // SAFETY: attrs lives for the call; code is an out pointer.
    let st = unsafe { SecCodeCopyGuestWithAttributes(std::ptr::null(), attrs.as_concrete_TypeRef(), 0, &mut code) };
    if st != 0 || code.is_null() {
        return Err(format!("no code for the child ({st})"));
    }
    let code = Owned(code);
    let text = CFString::new(&developer_id_requirement(want.identifier));
    let mut req: *const c_void = std::ptr::null();
    // SAFETY: text lives for the call.
    if unsafe { SecRequirementCreateWithString(text.as_concrete_TypeRef(), 0, &mut req) } != 0 || req.is_null() {
        return Err("the requirement didn't compile".into());
    }
    let req = Owned(req);
    // SAFETY: live code and requirement.
    let st = unsafe { SecCodeCheckValidity(code.0, STRICT, req.0) };
    if st != 0 {
        return Err(format!("the child isn't {} of our team ({st})", want.identifier));
    }
    let mut status: u32 = 0;
    // SAFETY: a 4-byte out buffer for our own child.
    if unsafe { csops(pid, CS_OPS_STATUS, (&mut status as *mut u32).cast(), 4) } != 0 {
        return Err("the child's status can't be read".into());
    }
    if status & crate::k5_bridge::peer::cs::VALID == 0 || status & crate::k5_bridge::peer::cs::DEBUGGED != 0 {
        return Err("the child isn't valid code now".into());
    }
    let mut running = [0u8; 20];
    // SAFETY: a 20-byte out buffer for our own child.
    if unsafe { csops(pid, CS_OPS_CDHASH, running.as_mut_ptr().cast(), running.len()) } != 0 {
        return Err("the child's cdhash can't be read".into());
    }
    let mut stat: *const c_void = std::ptr::null();
    // SAFETY: live code; out pointer.
    if unsafe { SecCodeCopyStaticCode(code.0, 0, &mut stat) } != 0 || stat.is_null() {
        return Err("no static code for the child".into());
    }
    let stat = Owned(stat);
    let mut info: CFDictionaryRef = std::ptr::null();
    // SAFETY: live static code; out pointer.
    if unsafe { SecCodeCopySigningInformation(stat.0, STATIC_INFO, &mut info) } != 0 || info.is_null() {
        return Err("the child's signing information can't be read".into());
    }
    // SAFETY: a +1 dictionary.
    let info: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_create_rule(info) };
    let get = |k: CFStringRef| {
        // SAFETY: a Security constant.
        let k = unsafe { CFString::wrap_under_get_rule(k) };
        info.find(&k).map(|v| (*v).clone())
    };
    // SAFETY: Security's constants.
    let unique = get(unsafe { kSecCodeInfoUnique }).and_then(|v| v.downcast::<CFData>()).map(|d| d.bytes().to_vec());
    if unique.as_deref() != Some(&running[..]) {
        return Err("the running child isn't the code its version was read from".into());
    }
    let version = get(unsafe { kSecCodeInfoPList })
        .and_then(|v| v.downcast::<CFDictionary>())
        .and_then(|p| {
            // SAFETY: an Info.plist has string keys.
            let p: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_get_rule(p.as_concrete_TypeRef()) };
            p.find(CFString::new("CFBundleVersion")).and_then(|v| (*v).clone().downcast::<CFString>()).map(|s| s.to_string())
        })
        .ok_or("the child's signed version can't be read")?;
    if !meets_floor(&version, want.floor) {
        return Err(format!("the child is {version}, below {}", want.floor));
    }
    Ok(())
}

/// Start `program arg` suspended, check it, then give it `stdin` and let it
/// run; its stdout (at most 64 KiB) within `limit`.
pub fn run_checked(program: &Path, arg: &str, stdin: &[u8], home: Option<&Path>, want: &Want, limit: Duration) -> Result<Vec<u8>, String> {
    let c = |s: &[u8]| CString::new(s).map_err(|_| "a NUL in an argument".to_string());
    let prog = c(program.as_os_str().as_bytes())?;
    let a1 = c(arg.as_bytes())?;
    let argv = [prog.as_ptr(), a1.as_ptr(), std::ptr::null()];
    let mut envs = vec![c(b"PATH=/usr/bin:/bin")?];
    if let Some(h) = home {
        envs.push(c(&[b"HOME=".as_slice(), h.as_os_str().as_bytes()].concat())?);
    }
    let mut envp: Vec<*const libc::c_char> = envs.iter().map(|e| e.as_ptr()).collect();
    envp.push(std::ptr::null());
    let (mut inp, mut out) = ([0i32; 2], [0i32; 2]);
    // SAFETY: two-int out arrays.
    if unsafe { libc::pipe(inp.as_mut_ptr()) } != 0 || unsafe { libc::pipe(out.as_mut_ptr()) } != 0 {
        return Err(format!("pipe: {}", std::io::Error::last_os_error()));
    }
    // Close-on-exec at once (macOS has no pipe2): a program another thread
    // starts never inherits the secret's pipe. The spawn below sets its own
    // two by dup2, and POSIX_SPAWN_CLOEXEC_DEFAULT closes the rest there.
    for fd in [inp[0], inp[1], out[0], out[1]] {
        // SAFETY: our own descriptor.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            let e = std::io::Error::last_os_error();
            for fd in [inp[0], inp[1], out[0], out[1]] {
                // SAFETY: our own descriptor.
                unsafe { libc::close(fd) };
            }
            return Err(format!("close-on-exec: {e}"));
        }
    }
    let close = |fd: i32| {
        // SAFETY: our own descriptor.
        unsafe { libc::close(fd) };
    };
    let mut pid: libc::pid_t = 0;
    // SAFETY: the spawn attributes and file actions are initialised, used
    // and destroyed here; argv and envp are NUL-terminated arrays of live
    // C strings.
    let rc = unsafe {
        let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
        let mut fa: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
        libc::posix_spawnattr_init(&mut attr);
        libc::posix_spawnattr_setflags(&mut attr, (libc::POSIX_SPAWN_START_SUSPENDED | libc::POSIX_SPAWN_CLOEXEC_DEFAULT) as libc::c_short);
        libc::posix_spawn_file_actions_init(&mut fa);
        libc::posix_spawn_file_actions_adddup2(&mut fa, inp[0], 0);
        libc::posix_spawn_file_actions_adddup2(&mut fa, out[1], 1);
        libc::posix_spawn_file_actions_addopen(&mut fa, 2, c"/dev/null".as_ptr(), libc::O_WRONLY, 0);
        let rc = libc::posix_spawn(&mut pid, prog.as_ptr(), &fa, &attr, argv.as_ptr() as *const *mut libc::c_char, envp.as_ptr() as *const *mut libc::c_char);
        libc::posix_spawn_file_actions_destroy(&mut fa);
        libc::posix_spawnattr_destroy(&mut attr);
        rc
    };
    close(inp[0]);
    close(out[1]);
    if rc != 0 {
        close(inp[1]);
        close(out[0]);
        return Err(format!("start {}: {}", program.display(), std::io::Error::from_raw_os_error(rc)));
    }
    let reap = |sig: i32| {
        // SAFETY: our own child.
        unsafe {
            libc::kill(pid, sig);
            let mut s = 0;
            libc::waitpid(pid, &mut s, 0);
        }
    };
    if let Err(e) = check_child(pid, want) {
        close(inp[1]);
        close(out[0]);
        reap(libc::SIGKILL);
        return Err(format!("{} wasn't run: {e}", program.display()));
    }
    // Checked: give it the secret, then let it run.
    {
        use std::io::Write;
        use std::os::fd::FromRawFd;
        // SAFETY: we own inp[1]; the File closes it.
        let mut w = unsafe { std::fs::File::from_raw_fd(inp[1]) };
        if let Err(e) = w.write_all(stdin) {
            drop(w);
            close(out[0]);
            reap(libc::SIGKILL);
            return Err(format!("stdin: {e}"));
        }
    }
    // Its output is read while it runs (a full pipe would stop it): all
    // of it, the first MAX_OUT bytes kept.
    let (tx, rx) = std::sync::mpsc::channel();
    {
        use std::io::Read;
        use std::os::fd::FromRawFd;
        // SAFETY: we own out[0]; the File closes it.
        let mut r = unsafe { std::fs::File::from_raw_fd(out[0]) };
        std::thread::spawn(move || {
            let (mut keep, mut chunk) = (Vec::new(), [0u8; 8192]);
            loop {
                let n = match r.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let room = MAX_OUT.saturating_sub(keep.len());
                keep.extend_from_slice(&chunk[..n.min(room)]);
            }
            let _ = tx.send(keep);
        });
    }
    // SAFETY: our own child.
    unsafe { libc::kill(pid, libc::SIGCONT) };
    let started = Instant::now();
    let mut status = 0;
    loop {
        // SAFETY: our own child.
        let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if r == pid {
            break;
        }
        if started.elapsed() > limit {
            reap(libc::SIGKILL);
            return Err(format!("{} didn't finish in {}s", program.display(), limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| format!("{}'s output didn't end", program.display()))
}

/// The most of a checked program's output kept.
const MAX_OUT: usize = 64 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that isn't the one wanted is killed before it reads a
    /// byte (`/bin/cat` would echo its stdin back).
    #[test]
    fn a_program_that_isnt_ours_never_gets_the_bytes() {
        let floor = Version::parse("0.46.20").unwrap();
        let want = Want { identifier: crate::k5_bridge::peer::K2_DAEMON_ID, floor: &floor };
        let e = run_checked(Path::new("/bin/cat"), "-u", b"the secret", None, &want, Duration::from_secs(10)).unwrap_err();
        assert!(e.contains("wasn't run"), "{e}");
    }
}
