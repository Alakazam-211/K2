//! Where factor secrets live: the seam, and the names the entries use.
//!
//! The daemon keeps them in the vault, engine `auth-factors`
//! (`k2_daemon::vault::auth_factors::VaultFactorSecrets`): each entry is a
//! `system` secret in scope `engine:auth-factors`, kind `hmac_key`, delivery
//! `none` (no route and no consumer can read one), the same pattern as the
//! chat-pass keyring. k2-core does not link the vault: it talks only to
//! [`FactorSecrets`].
//!
//! | Name | Holds |
//! |---|---|
//! | `totp.<factor id>` | a TOTP seed (20 bytes) |
//! | `recovery-key` | the key recovery-code digests are made with (32 bytes); its id ([`super::recovery::key_id`]) is stored with each digest |
//!
//! A store that can't be read (the vault isn't open) answers
//! [`FactorError::VaultLocked`] from every call, and the factor logic then
//! fails closed. Nothing is cached in memory, so a check never passes on a
//! seed read before the vault closed.

use zeroize::Zeroizing;

use super::FactorError;

/// Vault engine scope for factor secrets.
pub const ENGINE: &str = "auth-factors";
/// Name prefix of a TOTP seed entry.
pub const TOTP_PREFIX: &str = "totp.";
/// Name of the recovery-code key entry.
pub const RECOVERY_KEY: &str = "recovery-key";

/// The secret store the factor logic talks to.
pub trait FactorSecrets {
    /// Store `value` under `name`; fails if the name is taken.
    fn put_new(&self, name: &str, value: &[u8]) -> Result<(), FactorError>;
    /// The value under `name`, `None` when there is none (or it was
    /// destroyed).
    fn get(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, FactorError>;
    /// Destroy `name`; a name that isn't there is not an error.
    fn destroy(&self, name: &str) -> Result<(), FactorError>;
}

/// An in-memory [`FactorSecrets`] for tests, with a lock switch: while
/// locked every call answers [`FactorError::VaultLocked`], as the vault
/// does when it isn't open.
#[cfg(test)]
#[derive(Default)]
pub struct MemSecrets {
    map: parking_lot::Mutex<std::collections::HashMap<String, Zeroizing<Vec<u8>>>>,
    locked: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl MemSecrets {
    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, std::sync::atomic::Ordering::SeqCst);
    }

    fn open(&self) -> Result<(), FactorError> {
        if self.locked.load(std::sync::atomic::Ordering::SeqCst) {
            Err(FactorError::VaultLocked)
        } else {
            Ok(())
        }
    }

    /// The names held (tests look for leftovers).
    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.map.lock().keys().cloned().collect();
        v.sort();
        v
    }
}

#[cfg(test)]
impl FactorSecrets for MemSecrets {
    fn put_new(&self, name: &str, value: &[u8]) -> Result<(), FactorError> {
        self.open()?;
        let mut m = self.map.lock();
        if m.contains_key(name) {
            return Err(FactorError::Store("vault write: secret_exists".into()));
        }
        m.insert(name.to_string(), Zeroizing::new(value.to_vec()));
        Ok(())
    }

    fn get(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, FactorError> {
        self.open()?;
        Ok(self.map.lock().get(name).cloned())
    }

    fn destroy(&self, name: &str) -> Result<(), FactorError> {
        self.open()?;
        self.map.lock().remove(name);
        Ok(())
    }
}
