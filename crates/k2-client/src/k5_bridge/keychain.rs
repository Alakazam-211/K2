//! The keychain calls the handover makes, behind a trait (the macOS
//! version is `mac::keychain`; tests use [`MemKeychain`]).
//!
//! Every write of a secret or a secret's hash is **delete, add, check**
//! (PRD 6.7, M3): delete any item with that service and account (another
//! program may have made one with an open access list), add a new one in
//! this process (so it trusts only this program and carries only our
//! team's partition), read its access back, and refuse with
//! `keychain-item-squatted` unless it is exactly that. A reader of such an
//! item (the retire modes) runs the same access check before it trusts it.
//!
//! Lookups that only ask whether items exist read attributes, never data,
//! so they never show a prompt.

use super::secret_buf::SecretBuf;

/// A keychain error: a short code and what happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KcError {
    pub code: &'static str,
    pub detail: String,
}

impl std::fmt::Display for KcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl KcError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> KcError {
        KcError { code, detail: detail.into() }
    }
    /// The access read back isn't exactly this program and our partition.
    pub fn squatted(service: &str, account: &str) -> KcError {
        KcError::new("keychain-item-squatted", format!("{service}/{account}"))
    }
}

/// What the handover needs from the keychain.
pub trait Keychain: Send + Sync {
    /// Read the item's data straight into `buf`, with interaction off (a
    /// read that would prompt fails). `Ok(false)` when there is no item.
    fn read_into(&self, service: &str, account: &str, buf: &mut SecretBuf) -> Result<bool, KcError>;
    /// The accounts of every item of `service`, from attributes only.
    fn accounts(&self, service: &str) -> Result<Vec<String>, KcError>;
    /// Delete the item; `Ok(false)` when there was none.
    fn delete(&self, service: &str, account: &str) -> Result<bool, KcError>;
    /// Delete, add `data` as this program's own item, read its access back.
    fn put_checked(&self, service: &str, account: &str, data: &[u8]) -> Result<(), KcError>;
    /// Whether the item's access is exactly this program and our team's
    /// partition (what [`Keychain::put_checked`] leaves).
    fn access_is_ours(&self, service: &str, account: &str) -> Result<bool, KcError>;
}

/// A keychain in memory, for tests. `foreign` items stand in for items
/// another program made (open access); their access isn't ours.
/// (service, account) -> (data, made by this program).
type Items = std::collections::BTreeMap<(String, String), (Vec<u8>, bool)>;

#[derive(Default)]
pub struct MemKeychain {
    items: std::sync::Mutex<Items>,
}

impl MemKeychain {
    pub fn new() -> MemKeychain {
        MemKeychain::default()
    }
    /// An item this program made.
    pub fn put_own(&self, service: &str, account: &str, data: &[u8]) {
        self.items.lock().unwrap().insert((service.into(), account.into()), (data.to_vec(), true));
    }
    /// An item another program made, with an open access list.
    pub fn put_foreign(&self, service: &str, account: &str, data: &[u8]) {
        self.items.lock().unwrap().insert((service.into(), account.into()), (data.to_vec(), false));
    }
    pub fn get(&self, service: &str, account: &str) -> Option<Vec<u8>> {
        self.items.lock().unwrap().get(&(service.into(), account.into())).map(|v| v.0.clone())
    }
    pub fn has(&self, service: &str, account: &str) -> bool {
        self.get(service, account).is_some()
    }
    pub fn len(&self) -> usize {
        self.items.lock().unwrap().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Keychain for MemKeychain {
    fn read_into(&self, service: &str, account: &str, buf: &mut SecretBuf) -> Result<bool, KcError> {
        match self.get(service, account) {
            None => Ok(false),
            Some(v) => {
                buf.push(&v).map_err(|e| KcError::new("keychain-error", e.to_string()))?;
                Ok(true)
            }
        }
    }
    fn accounts(&self, service: &str) -> Result<Vec<String>, KcError> {
        Ok(self.items.lock().unwrap().keys().filter(|(s, _)| s == service).map(|(_, a)| a.clone()).collect())
    }
    fn delete(&self, service: &str, account: &str) -> Result<bool, KcError> {
        Ok(self.items.lock().unwrap().remove(&(service.into(), account.into())).is_some())
    }
    fn put_checked(&self, service: &str, account: &str, data: &[u8]) -> Result<(), KcError> {
        self.delete(service, account)?;
        self.put_own(service, account, data);
        if !self.access_is_ours(service, account)? {
            self.delete(service, account)?;
            return Err(KcError::squatted(service, account));
        }
        Ok(())
    }
    fn access_is_ours(&self, service: &str, account: &str) -> Result<bool, KcError> {
        Ok(self.items.lock().unwrap().get(&(service.into(), account.into())).is_some_and(|v| v.1))
    }
}
