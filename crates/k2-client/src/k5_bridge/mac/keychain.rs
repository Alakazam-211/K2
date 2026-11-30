//! The login keychain for the handover (PRD 6.7, M3; v2.1 V1, V3).
//!
//! - Reads go straight into the locked buffer, with the authentication UI
//!   set to fail (a read that would prompt fails instead).
//! - Existence checks read attributes only, never data: no prompt.
//! - `put_checked`: delete, add in this process (the item then trusts only
//!   this program and carries only our team's partition), read the access
//!   back, and refuse `keychain-item-squatted` unless it is exactly that.
//! - `access_is_ours`: the "decrypt" access lists name exactly one program,
//!   this one, and the partition list is exactly `teamid:<our team>`. A
//!   build with no team (an unsigned or ad hoc build) can't confirm that,
//!   so it is never "ours".
//!
//! The read-back APIs are the legacy access-list calls (rig row R2 proves
//! they report the list and partition on the partition-aware login
//! keychain). Pending a Mac run.

use std::ffi::c_void;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};

use security_framework_sys::base::{SecAccessRef, SecKeychainItemRef};

use crate::k5_bridge::keychain::{KcError, Keychain};
use crate::k5_bridge::peer::TEAM_ID;
use crate::k5_bridge::secret_buf::SecretBuf;

type OSStatus = i32;
const NOT_FOUND: OSStatus = -25300;
const INTERACTION_NOT_ALLOWED: OSStatus = -25308;
const AUTH_FAILED: OSStatus = -25293;

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecClass: CFStringRef;
    static kSecClassGenericPassword: CFStringRef;
    static kSecAttrService: CFStringRef;
    static kSecAttrAccount: CFStringRef;
    static kSecValueData: CFStringRef;
    static kSecReturnData: CFStringRef;
    static kSecReturnAttributes: CFStringRef;
    static kSecReturnRef: CFStringRef;
    static kSecMatchLimit: CFStringRef;
    static kSecMatchLimitOne: CFStringRef;
    static kSecMatchLimitAll: CFStringRef;
    static kSecUseAuthenticationUI: CFStringRef;
    static kSecUseAuthenticationUIFail: CFStringRef;
    static kSecACLAuthorizationDecrypt: CFStringRef;
    fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
    fn SecItemAdd(attrs: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
    fn SecItemDelete(query: CFDictionaryRef) -> OSStatus;
    fn SecKeychainItemCopyAccess(item: SecKeychainItemRef, access: *mut SecAccessRef) -> i32;
    fn SecAccessCopyMatchingACLList(access: SecAccessRef, authorization_tag: CFTypeRef) -> CFArrayRef;
    fn SecACLCopyContents(acl: CFTypeRef, apps: *mut CFArrayRef, desc: *mut CFStringRef, prompt: *mut u16) -> OSStatus;
    fn SecTrustedApplicationCreateFromPath(path: *const libc::c_char, app: *mut CFTypeRef) -> OSStatus;
    fn SecTrustedApplicationCopyData(app: CFTypeRef, data: *mut CFDataRef) -> OSStatus;
    fn SecCodeCopySelf(flags: u32, code: *mut CFTypeRef) -> OSStatus;
    fn SecCodeCopySigningInformation(code: CFTypeRef, flags: u32, info: *mut CFDictionaryRef) -> OSStatus;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
}

struct Owned(CFTypeRef);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference.
            unsafe { core_foundation::base::CFRelease(self.0) }
        }
    }
}

fn s(r: CFStringRef) -> CFType {
    // SAFETY: Security's constants are static CFStrings.
    unsafe { CFString::wrap_under_get_rule(r) }.as_CFType()
}

fn query(service: &str, account: Option<&str>, extra: &[(CFStringRef, CFType)]) -> CFDictionary<CFType, CFType> {
    let mut pairs: Vec<(CFType, CFType)> = unsafe {
        vec![
            (s(kSecClass), s(kSecClassGenericPassword)),
            (s(kSecAttrService), CFString::new(service).as_CFType()),
            (s(kSecUseAuthenticationUI), s(kSecUseAuthenticationUIFail)),
        ]
    };
    if let Some(a) = account {
        pairs.push((unsafe { s(kSecAttrAccount) }, CFString::new(a).as_CFType()));
    }
    for (k, v) in extra {
        pairs.push((s(*k), v.clone()));
    }
    CFDictionary::from_CFType_pairs(&pairs)
}

fn err(code: &'static str, what: &str, st: OSStatus) -> KcError {
    KcError::new(code, format!("{what} ({st})"))
}

fn status_err(what: &str, st: OSStatus) -> KcError {
    match st {
        INTERACTION_NOT_ALLOWED | AUTH_FAILED => err("keychain-would-prompt", what, st),
        _ => err("keychain-error", what, st),
    }
}

/// This program's team id, from its own signature (`None` unsigned / ad hoc).
fn own_team() -> Option<String> {
    let mut code: CFTypeRef = std::ptr::null();
    // SAFETY: out pointer.
    if unsafe { SecCodeCopySelf(0, &mut code) } != 0 || code.is_null() {
        return None;
    }
    let code = Owned(code);
    let mut info: CFDictionaryRef = std::ptr::null();
    // SAFETY: live code; kSecCSSigningInformation.
    if unsafe { SecCodeCopySigningInformation(code.0, 1 << 1, &mut info) } != 0 || info.is_null() {
        return None;
    }
    // SAFETY: +1 dictionary.
    let d: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_create_rule(info) };
    let k = unsafe { CFString::wrap_under_get_rule(kSecCodeInfoTeamIdentifier) };
    d.find(&k).and_then(|v| (*v).clone().downcast::<CFString>()).map(|t| t.to_string())
}

/// The trusted-application data for this program.
fn own_app_data() -> Option<Vec<u8>> {
    let mut app: CFTypeRef = std::ptr::null();
    // SAFETY: a NULL path means "the calling program".
    if unsafe { SecTrustedApplicationCreateFromPath(std::ptr::null(), &mut app) } != 0 || app.is_null() {
        return None;
    }
    let app = Owned(app);
    app_data(app.0)
}

fn app_data(app: CFTypeRef) -> Option<Vec<u8>> {
    let mut data: CFDataRef = std::ptr::null();
    // SAFETY: live trusted application; out pointer.
    if unsafe { SecTrustedApplicationCopyData(app, &mut data) } != 0 || data.is_null() {
        return None;
    }
    // SAFETY: +1 data.
    Some(unsafe { CFData::wrap_under_create_rule(data) }.bytes().to_vec())
}

/// The partition ids in an access's partition entry: its description is
/// the hex of an XML plist `{Partitions = (...)}`.
fn partitions(access: CFTypeRef) -> Result<Vec<String>, KcError> {
    let tag = CFString::new("ACLAuthorizationPartitionID");
    // SAFETY: live access; tag lives for the call.
    let list = unsafe { SecAccessCopyMatchingACLList(access as SecAccessRef, tag.as_CFTypeRef()) };
    if list.is_null() {
        return Ok(Vec::new());
    }
    let list: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(list) };
    let mut out = Vec::new();
    for acl in list.iter() {
        let (mut apps, mut desc, mut prompt): (CFArrayRef, CFStringRef, u16) = (std::ptr::null(), std::ptr::null(), 0);
        // SAFETY: live ACL; out pointers.
        let st = unsafe { SecACLCopyContents(acl.as_CFTypeRef(), &mut apps, &mut desc, &mut prompt) };
        if st != 0 {
            return Err(err("keychain-error", "read the partition list", st));
        }
        let _apps = (!apps.is_null()).then(|| unsafe { CFArray::<CFType>::wrap_under_create_rule(apps) });
        if desc.is_null() {
            continue;
        }
        let hex = unsafe { CFString::wrap_under_create_rule(desc) }.to_string();
        let bytes: Option<Vec<u8>> = (0..hex.len() / 2).map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect();
        let text = bytes.and_then(|b| String::from_utf8(b).ok()).ok_or_else(|| KcError::new("keychain-error", "a partition list that isn't hex"))?;
        // <array><string>teamid:XXXX</string>...</array>
        for part in text.split("<string>").skip(1) {
            if let Some(v) = part.split("</string>").next() {
                out.push(v.to_string());
            }
        }
    }
    Ok(out)
}

/// The real keychain.
pub struct MacKeychain;

impl MacKeychain {
    fn item_ref(service: &str, account: &str) -> Result<Option<Owned>, KcError> {
        let q = query(
            service,
            Some(account),
            &unsafe { [(kSecReturnRef, CFBoolean::true_value().as_CFType()), (kSecMatchLimit, s(kSecMatchLimitOne))] },
        );
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: q lives for the call; out is an out pointer.
        match unsafe { SecItemCopyMatching(q.as_concrete_TypeRef(), &mut out) } {
            0 if !out.is_null() => Ok(Some(Owned(out))),
            NOT_FOUND => Ok(None),
            st => Err(status_err("find the item", st)),
        }
    }
}

impl Keychain for MacKeychain {
    fn read_into(&self, service: &str, account: &str, buf: &mut SecretBuf) -> Result<bool, KcError> {
        let q = query(
            service,
            Some(account),
            &unsafe { [(kSecReturnData, CFBoolean::true_value().as_CFType()), (kSecMatchLimit, s(kSecMatchLimitOne))] },
        );
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: as above.
        match unsafe { SecItemCopyMatching(q.as_concrete_TypeRef(), &mut out) } {
            0 if !out.is_null() => {
                // SAFETY: +1 CFData. Its bytes go straight into the locked
                // buffer; the CFData is released at once.
                let data = unsafe { CFData::wrap_under_create_rule(out as CFDataRef) };
                buf.push(data.bytes()).map_err(|e| KcError::new("keychain-error", e.to_string()))?;
                Ok(true)
            }
            NOT_FOUND => Ok(false),
            st => Err(status_err(&format!("read {service}/{account}"), st)),
        }
    }

    fn accounts(&self, service: &str) -> Result<Vec<String>, KcError> {
        let q = query(
            service,
            None,
            &unsafe { [(kSecReturnAttributes, CFBoolean::true_value().as_CFType()), (kSecMatchLimit, s(kSecMatchLimitAll))] },
        );
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: as above.
        match unsafe { SecItemCopyMatching(q.as_concrete_TypeRef(), &mut out) } {
            0 if !out.is_null() => {
                let items: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(out as CFArrayRef) };
                let key = unsafe { CFString::wrap_under_get_rule(kSecAttrAccount) };
                let mut accounts = Vec::new();
                for item in items.iter() {
                    let Some(d) = (*item).clone().downcast::<CFDictionary>() else { continue };
                    let d: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_get_rule(d.as_concrete_TypeRef()) };
                    let a = d.find(&key).and_then(|v| (*v).clone().downcast::<CFString>()).map(|s| s.to_string()).unwrap_or_default();
                    accounts.push(a);
                }
                Ok(accounts)
            }
            NOT_FOUND => Ok(Vec::new()),
            st => Err(status_err(&format!("list {service}"), st)),
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<bool, KcError> {
        let q = query(service, Some(account), &[]);
        // SAFETY: q lives for the call.
        match unsafe { SecItemDelete(q.as_concrete_TypeRef()) } {
            0 => Ok(true),
            NOT_FOUND => Ok(false),
            st => Err(status_err(&format!("delete {service}/{account}"), st)),
        }
    }

    fn put_checked(&self, service: &str, account: &str, data: &[u8]) -> Result<(), KcError> {
        // 1. Delete whatever is there (it may have an open access list).
        self.delete(service, account)?;
        // 2. Add it as this program's own item.
        let value = CFData::from_buffer(data);
        let q = query(service, Some(account), &unsafe { [(kSecValueData, value.as_CFType())] });
        // SAFETY: q lives for the call; no result wanted.
        let st = unsafe { SecItemAdd(q.as_concrete_TypeRef(), std::ptr::null_mut()) };
        if st != 0 {
            return Err(status_err(&format!("add {service}/{account}"), st));
        }
        // 3. Read the access back.
        match self.access_is_ours(service, account) {
            Ok(true) => Ok(()),
            Ok(false) => {
                let _ = self.delete(service, account);
                Err(KcError::squatted(service, account))
            }
            Err(e) => {
                let _ = self.delete(service, account);
                Err(e)
            }
        }
    }

    fn access_is_ours(&self, service: &str, account: &str) -> Result<bool, KcError> {
        let Some(team) = own_team() else { return Ok(false) };
        let Some(me) = own_app_data() else { return Ok(false) };
        let Some(item) = Self::item_ref(service, account)? else { return Ok(false) };
        let mut access: CFTypeRef = std::ptr::null();
        // SAFETY: a live keychain item; out pointer.
        let st = unsafe { SecKeychainItemCopyAccess(item.0 as SecKeychainItemRef, &mut access as *mut CFTypeRef as *mut SecAccessRef) };
        if st != 0 || access.is_null() {
            return Err(err("keychain-error", "read the item's access", st));
        }
        let access = Owned(access);
        // Every access list that can decrypt names exactly this program.
        // SAFETY: live access; Security's constant tag.
        let list = unsafe { SecAccessCopyMatchingACLList(access.0 as SecAccessRef, kSecACLAuthorizationDecrypt as *const c_void) };
        if list.is_null() {
            return Ok(false);
        }
        let list: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(list) };
        if list.is_empty() {
            return Ok(false);
        }
        for acl in list.iter() {
            let (mut apps, mut desc, mut prompt): (CFArrayRef, CFStringRef, u16) = (std::ptr::null(), std::ptr::null(), 0);
            // SAFETY: live ACL; out pointers.
            let st = unsafe { SecACLCopyContents(acl.as_CFTypeRef(), &mut apps, &mut desc, &mut prompt) };
            if !desc.is_null() {
                drop(unsafe { CFString::wrap_under_create_rule(desc) });
            }
            if st != 0 {
                return Err(err("keychain-error", "read the access list", st));
            }
            // No list at all means "any application".
            if apps.is_null() {
                return Ok(false);
            }
            let apps: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(apps) };
            if apps.len() != 1 {
                return Ok(false);
            }
            let only = apps.get(0).map(|a| app_data(a.as_CFTypeRef()));
            if only.flatten().as_deref() != Some(me.as_slice()) {
                return Ok(false);
            }
        }
        let want = format!("teamid:{team}");
        Ok(team == TEAM_ID && partitions(access.0)? == vec![want])
    }
}
