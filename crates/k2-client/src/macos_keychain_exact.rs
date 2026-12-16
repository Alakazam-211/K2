//! macOS [`ExactItems`]: items created IN PROCESS with an initial access
//! list (`SecAccessCreate` over `SecTrustedApplicationCreateFromPath`, so
//! each application is named by its designated requirement), and the list
//! read back from the item (`SecKeychainItemCopyAccess`). An item this
//! process creates also carries this process's partition (`teamid:…` on
//! the signed build), so `/usr/bin/security` (`apple-tool:`) can't read it
//! without a dialog.
//!
//! Every call runs with keychain dialogs off ([`NoUi`]). The real-keychain
//! proof runs on a Mac (`macos_keychain_exact_tests` in k2-core, ignored
//! by default: it writes a throwaway keychain).

use std::ffi::CString;
use std::os::raw::c_void;
use std::path::PathBuf;
use std::ptr;

use core_foundation::array::{CFArray, CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
use core_foundation::base::{CFTypeRef, TCFType};
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::string::{CFString, CFStringRef};
use security_framework_sys::base::{errSecSuccess, SecAccessRef, SecKeychainAttribute, SecKeychainAttributeList, SecKeychainItemRef, SecKeychainRef};

use crate::keychain_exact::{AclEntry, ExactError, ExactItems, TrustedApp};
use crate::macos_keychain::{self as mk, KeychainError, NoUi, Owned};

// The same shape k5_bridge::mac::keychain declares these calls with (one
// signature per symbol in the crate).
type SecTrustedApplicationRef = CFTypeRef;
type SecRequirementRef = *mut c_void;
type SecACLRef = CFTypeRef;

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecTrustedApplicationCreateFromPath(path: *const std::os::raw::c_char, app: *mut SecTrustedApplicationRef) -> i32;
    fn SecTrustedApplicationCopyRequirement(app: SecTrustedApplicationRef, requirement: *mut SecRequirementRef) -> i32;
    fn SecTrustedApplicationCopyData(app: SecTrustedApplicationRef, data: *mut CFDataRef) -> i32;
    fn SecRequirementCopyString(requirement: SecRequirementRef, flags: u32, text: *mut CFStringRef) -> i32;
    // The same shape k5_bridge::mac::code declares it with.
    fn SecRequirementCreateWithString(text: CFStringRef, flags: u32, requirement: *mut *const c_void) -> i32;
    fn SecAccessCreate(descriptor: CFStringRef, trusted_list: CFArrayRef, access: *mut SecAccessRef) -> i32;
    // The same shapes k5_bridge::mac::code declares them with.
    fn SecStaticCodeCreateWithPath(path: core_foundation::url::CFURLRef, flags: u32, out: *mut *const c_void) -> i32;
    fn SecStaticCodeCheckValidity(code: *const c_void, flags: u32, req: *const c_void) -> i32;
    fn SecAccessCopyACLList(access: SecAccessRef, acl_list: *mut CFArrayRef) -> i32;
    fn SecACLCopyAuthorizations(acl: SecACLRef) -> CFArrayRef;
    fn SecACLCopyContents(acl: SecACLRef, application_list: *mut CFArrayRef, description: *mut CFStringRef, prompt_selector: *mut u16) -> i32;
    fn SecKeychainItemCopyAccess(item: SecKeychainItemRef, access: *mut SecAccessRef) -> i32;
    fn SecKeychainItemCopyContent(
        item: SecKeychainItemRef,
        item_class: *mut u32,
        attr_list: *mut SecKeychainAttributeList,
        length: *mut u32,
        out_data: *mut *mut c_void,
    ) -> i32;
    fn SecKeychainItemCreateFromContent(
        item_class: u32,
        attr_list: *mut SecKeychainAttributeList,
        length: u32,
        data: *const c_void,
        keychain: SecKeychainRef,
        initial_access: SecAccessRef,
        item: *mut SecKeychainItemRef,
    ) -> i32;
}

/// `kSecGenericPasswordItemClass` ('genp').
const GENERIC_PASSWORD: u32 = u32::from_be_bytes(*b"genp");
const ATTR_SERVICE: u32 = u32::from_be_bytes(*b"svce");
const ATTR_ACCOUNT: u32 = u32::from_be_bytes(*b"acct");
/// `kSecLabelItemAttr`.
const ATTR_LABEL: u32 = 7;
const ERR_DUPLICATE: i32 = -25299;
const ERR_NOT_FOUND: i32 = -25300;

fn status(op: &'static str, st: i32) -> ExactError {
    ExactError::Status { op, status: st }
}

fn from_kc(e: KeychainError) -> ExactError {
    match e {
        KeychainError::Status { op, status: Some(s), .. } => ExactError::Status { op, status: s },
        other => ExactError::Verify(other.to_string()),
    }
}

/// Mach-O magic numbers (thin and fat, both byte orders): a trusted path
/// must be a binary, never a script.
fn is_mach_o(path: &std::path::Path) -> bool {
    use std::io::Read as _;
    let mut m = [0u8; 4];
    let ok = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut m)).is_ok();
    ok && matches!(u32::from_be_bytes(m), 0xfeedface | 0xfeedfacf | 0xcefaedfe | 0xcffaedfe | 0xcafebabe | 0xbebafeca | 0xcafebabf | 0xbfbafeca)
}

/// The identity an ACL keeps for a trusted application: its designated
/// requirement as text, else (unsigned code) its recorded path.
unsafe fn app_identity(app: SecTrustedApplicationRef) -> Result<String, ExactError> {
    let mut req: SecRequirementRef = ptr::null_mut();
    if SecTrustedApplicationCopyRequirement(app, &mut req) == errSecSuccess && !req.is_null() {
        let req = Owned(req as CFTypeRef);
        let mut text: CFStringRef = ptr::null();
        let st = SecRequirementCopyString(req.0 as SecRequirementRef, 0, &mut text);
        if st == errSecSuccess && !text.is_null() {
            return Ok(CFString::wrap_under_create_rule(text).to_string());
        }
    }
    let mut data: CFDataRef = ptr::null();
    let st = SecTrustedApplicationCopyData(app, &mut data);
    if st != errSecSuccess || data.is_null() {
        return Err(status("read a trusted application's identity", st));
    }
    let data = CFData::wrap_under_create_rule(data);
    let bytes: Vec<u8> = data.bytes().iter().copied().take_while(|b| *b != 0).collect();
    Ok(format!("path:{}", String::from_utf8_lossy(&bytes)))
}

/// Trusted-application refs for `paths` (owned) and their identities.
fn trusted_refs(paths: &[PathBuf]) -> Result<(Vec<Owned>, Vec<TrustedApp>), ExactError> {
    let mut refs = Vec::new();
    let mut apps = Vec::new();
    for p in paths {
        if !is_mach_o(p) {
            return Err(ExactError::NoIdentity(format!("{} is not an application binary", p.display())));
        }
        let c = CString::new(p.to_string_lossy().as_bytes()).map_err(|_| ExactError::NoIdentity(p.display().to_string()))?;
        let mut app: SecTrustedApplicationRef = ptr::null();
        let st = unsafe { SecTrustedApplicationCreateFromPath(c.as_ptr(), &mut app) };
        if st != errSecSuccess || app.is_null() {
            return Err(status("name a trusted application", st));
        }
        let owned = Owned(app as CFTypeRef);
        let requirement = unsafe { app_identity(owned.0 as SecTrustedApplicationRef)? };
        apps.push(TrustedApp { path: p.to_string_lossy().to_string(), requirement });
        refs.push(owned);
    }
    Ok((refs, apps))
}

/// A keychain through Security.framework, in this process: the user's
/// default keychain (the login keychain), or `keychain` (tests: a
/// throwaway file).
#[derive(Default)]
pub struct MacItems {
    pub keychain: Option<PathBuf>,
}

impl ExactItems for MacItems {
    fn read(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, ExactError> {
        mk::read_in_process(service, account, self.keychain.as_deref()).map_err(from_kc)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), ExactError> {
        mk::delete(service, account, self.keychain.as_deref()).map_err(from_kc)
    }

    fn add(&self, service: &str, account: &str, label: Option<&str>, data: &[u8], trusted: &[TrustedApp]) -> Result<(), ExactError> {
        let paths: Vec<PathBuf> = trusted.iter().map(|t| PathBuf::from(&t.path)).collect();
        let (refs, now) = trusted_refs(&paths)?;
        // The binaries at these paths are the ones that were checked.
        if now.iter().map(|a| &a.requirement).ne(trusted.iter().map(|a| &a.requirement)) {
            return Err(ExactError::AccessMismatch("a trusted application changed on disk".into()));
        }
        let _ui = NoUi::enter();
        let kc = self.keychain.as_deref().map(mk::open_keychain).transpose().map_err(from_kc)?;
        let kc_ref: SecKeychainRef = kc.as_ref().map(|k| k.0 as SecKeychainRef).unwrap_or(ptr::null_mut());
        let list = CFArray::from_copyable(&refs.iter().map(|r| r.0).collect::<Vec<CFTypeRef>>());
        let descriptor = CFString::new(label.unwrap_or(service));
        let mut access: SecAccessRef = ptr::null_mut();
        let st = unsafe { SecAccessCreate(descriptor.as_concrete_TypeRef(), list.as_concrete_TypeRef(), &mut access) };
        if st != errSecSuccess || access.is_null() {
            return Err(status("make the item's access list", st));
        }
        let access = Owned(access as CFTypeRef);
        let mut svc = service.as_bytes().to_vec();
        let mut acct = account.as_bytes().to_vec();
        let mut lbl = label.unwrap_or("").as_bytes().to_vec();
        let mut attrs = vec![
            SecKeychainAttribute { tag: ATTR_SERVICE, length: svc.len() as u32, data: svc.as_mut_ptr().cast() },
            SecKeychainAttribute { tag: ATTR_ACCOUNT, length: acct.len() as u32, data: acct.as_mut_ptr().cast() },
        ];
        if label.is_some() {
            attrs.push(SecKeychainAttribute { tag: ATTR_LABEL, length: lbl.len() as u32, data: lbl.as_mut_ptr().cast() });
        }
        let mut list = SecKeychainAttributeList { count: attrs.len() as u32, attr: attrs.as_mut_ptr() };
        let mut item: SecKeychainItemRef = ptr::null_mut();
        let st = unsafe {
            SecKeychainItemCreateFromContent(
                GENERIC_PASSWORD,
                &mut list,
                data.len() as u32,
                data.as_ptr().cast(),
                kc_ref,
                access.0 as SecAccessRef,
                &mut item,
            )
        };
        let _item = Owned(item as CFTypeRef);
        match st {
            0 => Ok(()),
            ERR_DUPLICATE => Err(ExactError::Exists),
            _ => Err(status("add the item", st)),
        }
    }

    fn access(&self, service: &str, account: &str) -> Result<Option<Vec<AclEntry>>, ExactError> {
        let _ui = NoUi::enter();
        let kc = self.keychain.as_deref().map(mk::open_keychain).transpose().map_err(from_kc)?;
        let Some(item) = mk::find_item(kc.as_ref(), service, account).map_err(from_kc)? else {
            return Ok(None);
        };
        let mut access: SecAccessRef = ptr::null_mut();
        let st = unsafe { SecKeychainItemCopyAccess(item.0 as SecKeychainItemRef, &mut access) };
        if st == ERR_NOT_FOUND {
            return Ok(None);
        }
        if st != errSecSuccess || access.is_null() {
            return Err(status("read the item's access list", st));
        }
        let access = Owned(access as CFTypeRef);
        let mut acls: CFArrayRef = ptr::null();
        let st = unsafe { SecAccessCopyACLList(access.0 as SecAccessRef, &mut acls) };
        if st != errSecSuccess || acls.is_null() {
            return Err(status("read the item's access list", st));
        }
        let acls = Owned(acls as CFTypeRef);
        let mut out = Vec::new();
        let n = unsafe { CFArrayGetCount(acls.0 as CFArrayRef) };
        for i in 0..n {
            let acl = unsafe { CFArrayGetValueAtIndex(acls.0 as CFArrayRef, i) } as SecACLRef;
            let auths = unsafe { SecACLCopyAuthorizations(acl) };
            let mut authorizations = Vec::new();
            if !auths.is_null() {
                let auths = Owned(auths as CFTypeRef);
                let m = unsafe { CFArrayGetCount(auths.0 as CFArrayRef) };
                for j in 0..m {
                    let s = unsafe { CFArrayGetValueAtIndex(auths.0 as CFArrayRef, j) } as CFStringRef;
                    if !s.is_null() {
                        authorizations.push(unsafe { CFString::wrap_under_get_rule(s) }.to_string());
                    }
                }
            }
            let mut apps: CFArrayRef = ptr::null();
            let mut desc: CFStringRef = ptr::null();
            let mut prompt: u16 = 0;
            let st = unsafe { SecACLCopyContents(acl, &mut apps, &mut desc, &mut prompt) };
            if st != errSecSuccess {
                return Err(status("read an access list entry", st));
            }
            let desc = (!desc.is_null()).then(|| unsafe { CFString::wrap_under_create_rule(desc) }.to_string());
            let partitions = if authorizations.iter().any(|a| a == "ACLAuthorizationPartitionID") {
                let d = desc.as_deref().unwrap_or("");
                Some(mk::parse_partition_description(d).ok_or_else(|| ExactError::Verify("could not parse the item's partition list".into()))?)
            } else {
                None
            };
            let apps = if apps.is_null() {
                None
            } else {
                let apps = Owned(apps as CFTypeRef);
                let m = unsafe { CFArrayGetCount(apps.0 as CFArrayRef) };
                let mut ids = Vec::new();
                for j in 0..m {
                    let a = unsafe { CFArrayGetValueAtIndex(apps.0 as CFArrayRef, j) } as SecTrustedApplicationRef;
                    ids.push(unsafe { app_identity(a)? });
                }
                Some(ids)
            };
            out.push(AclEntry { authorizations, apps, partitions });
        }
        Ok(Some(out))
    }

    fn label(&self, service: &str, account: &str) -> Result<Option<String>, ExactError> {
        let _ui = NoUi::enter();
        let kc = self.keychain.as_deref().map(mk::open_keychain).transpose().map_err(from_kc)?;
        let Some(item) = mk::find_item(kc.as_ref(), service, account).map_err(from_kc)? else {
            return Ok(None);
        };
        let mut attr = SecKeychainAttribute { tag: ATTR_LABEL, length: 0, data: ptr::null_mut() };
        let mut list = SecKeychainAttributeList { count: 1, attr: ptr::addr_of_mut!(attr) };
        // The attributes only, no data pointer: nothing is decrypted, so
        // the item's access list isn't asked.
        let st = unsafe { SecKeychainItemCopyContent(item.0 as SecKeychainItemRef, ptr::null_mut(), &mut list, ptr::null_mut(), ptr::null_mut()) };
        if st == ERR_NOT_FOUND {
            return Ok(None);
        }
        if st != errSecSuccess {
            return Err(status("read the item's label", st));
        }
        // SAFETY: the call filled the one attribute the list holds.
        let got = unsafe { &*list.attr };
        let text = if got.data.is_null() || got.length == 0 {
            String::new()
        } else {
            // SAFETY: `length` bytes at `data`, owned by the list until freed below.
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(got.data as *const u8, got.length as usize) }).into_owned()
        };
        unsafe { security_framework_sys::keychain_item::SecKeychainItemFreeContent(&mut list, ptr::null_mut()) };
        Ok(Some(text))
    }

    fn trusted(&self, paths: &[PathBuf]) -> Result<Vec<TrustedApp>, ExactError> {
        trusted_refs(paths).map(|(_, apps)| apps)
    }

    fn check_signature(&self, path: &std::path::Path, requirement: &str) -> Result<(), ExactError> {
        /// `kSecCSCheckAllArchitectures | kSecCSCheckNestedCode |
        /// kSecCSStrictValidate`: every architecture, every nested helper.
        const FLAGS: u32 = (1 << 0) | (1 << 3) | (1 << 4);
        let url = core_foundation::url::CFURL::from_path(path, false).ok_or_else(|| ExactError::NoIdentity(format!("{}: not a path", path.display())))?;
        let mut code: *const c_void = ptr::null();
        // SAFETY: url lives for the call; code is an out pointer.
        let st = unsafe { SecStaticCodeCreateWithPath(url.as_concrete_TypeRef(), 0, &mut code) };
        if st != errSecSuccess || code.is_null() {
            return Err(ExactError::NoIdentity(format!("{}: no code signature ({st})", path.display())));
        }
        let code = Owned(code as CFTypeRef);
        let t = CFString::new(requirement);
        let mut req: *const c_void = ptr::null();
        // SAFETY: t lives for the call; req is an out pointer.
        let st = unsafe { SecRequirementCreateWithString(t.as_concrete_TypeRef(), 0, &mut req) };
        if st != errSecSuccess || req.is_null() {
            return Err(status("compile a code requirement", st));
        }
        let req = Owned(req as CFTypeRef);
        // SAFETY: live static code and requirement.
        let st = unsafe { SecStaticCodeCheckValidity(code.0 as *const c_void, FLAGS, req.0 as *const c_void) };
        if st != errSecSuccess {
            return Err(ExactError::NoIdentity(format!("{}: the signature doesn't check against its pin ({st})", path.display())));
        }
        Ok(())
    }

    fn canonical_requirement(&self, text: &str) -> Result<String, ExactError> {
        let t = CFString::new(text);
        let mut req: *const c_void = ptr::null();
        let st = unsafe { SecRequirementCreateWithString(t.as_concrete_TypeRef(), 0, &mut req) };
        if st != errSecSuccess || req.is_null() {
            return Err(status("compile a code requirement", st));
        }
        let req = Owned(req as CFTypeRef);
        let mut out: CFStringRef = ptr::null();
        let st = unsafe { SecRequirementCopyString(req.0 as SecRequirementRef, 0, &mut out) };
        if st != errSecSuccess || out.is_null() {
            return Err(status("print a code requirement", st));
        }
        Ok(unsafe { CFString::wrap_under_create_rule(out) }.to_string())
    }
}
