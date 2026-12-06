//! macOS KeyStore: the vault's box key in the login Keychain, created and
//! read by the daemon itself through Security.framework (KV5), never
//! through `/usr/bin/security`. The anchor (`{vault_id, gen, audit_head}`)
//! is a second item.
//!
//! Items (service `dev.k2.vault`): account `kek`, `kek.next` (rotation),
//! `anchor` (JSON).
//!
//! Every key write deletes any item at the name, adds a new item that
//! trusts only the daemon (by its designated requirement), and reads the
//! item's access list and data back ([`k2_core::keychain_exact`]). An item
//! at the name is never updated in place (an update keeps that item's
//! access list), and a list other than the one set refuses the write: a
//! key change then stops and the vault keeps its key.
//!
//! The store runs against [`ExactItems`], so its logic is tested on every
//! platform with the fake; the real Keychain is used only on macOS
//! (`KeychainKeyStore::new`). Verified on the signed build per the smoke
//! list (§22.6 #1); tests never touch a real keychain.

use std::path::PathBuf;
use std::sync::Arc;

use k2_core::brand::CLI_NAME;
use k2_core::keychain_exact::{self, ExactError, ExactItems};
use k2_vault::keystore::{Anchor, KeyHome, KeyStore};
use k2_vault::{Key32, VaultError};
use zeroize::Zeroize;

/// The brand's vault service (`dev.k2.vault` in brand/k2): a side-by-side
/// brand keeps its box key in its own item.
pub const SERVICE: &str = k2_core::brand::ids::KEYCHAIN_VAULT;
const KEK: &str = "kek";
const NEXT: &str = "kek.next";
const ANCHOR: &str = "anchor";

/// errSecUserCanceled (Cancel on the unlock or access dialog) and
/// errSecAuthFailed (Deny, or a wrong password at the prompt).
const USER_SAID_NO: [i32; 2] = [-128, -25293];

pub struct KeychainKeyStore {
    items: Arc<dyn ExactItems>,
    /// The applications the key items trust: the daemon only.
    trusted: Vec<PathBuf>,
    /// macOS: key reads go through `get_generic_password`, which may show
    /// the unlock or access dialog as before (a boot after an update).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    dialog_reads: bool,
}

impl KeychainKeyStore {
    #[cfg(target_os = "macos")]
    pub fn new() -> KeychainKeyStore {
        let exe = std::env::current_exe().map(|e| std::fs::canonicalize(&e).unwrap_or(e)).into_iter().collect();
        KeychainKeyStore { items: Arc::new(k2_core::macos_keychain_exact::MacItems::default()), trusted: exe, dialog_reads: true }
    }

    /// A store over `items`, trusting `trusted` (tests: the fake).
    pub fn with(items: Arc<dyn ExactItems>, trusted: Vec<PathBuf>) -> KeychainKeyStore {
        KeychainKeyStore { items, trusted, dialog_reads: false }
    }

    fn read(&self, account: &str) -> Result<Option<Vec<u8>>, VaultError> {
        #[cfg(target_os = "macos")]
        if self.dialog_reads {
            return Self::read_with_dialogs(account);
        }
        self.items.read(SERVICE, account).map_err(|e| Self::read_error(&e))
    }

    #[cfg(target_os = "macos")]
    fn read_with_dialogs(account: &str) -> Result<Option<Vec<u8>>, VaultError> {
        // One Security call at a time across K2's keychain code (the
        // interaction setting the other calls switch off is process-wide).
        // Held on purpose while a Keychain dialog is up: another call that
        // switched dialogs off in between would make this read fail
        // instead of asking. Other Keychain calls wait for the answer.
        let _one = k2_core::macos_keychain::fw_lock();
        match security_framework::passwords::get_generic_password(SERVICE, account) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.code() == -25300 => Ok(None),
            Err(e) => Err(Self::read_error(&ExactError::Status { op: "read", status: e.code() })),
        }
    }

    fn read_error(e: &ExactError) -> VaultError {
        match e {
            // The person cancelled or denied the prompt: a code of its own,
            // so the boot retry stops asking (it would prompt again).
            ExactError::Status { status, .. } if USER_SAID_NO.contains(status) => VaultError::new(
                "user_cancelled",
                500,
                format!("the Keychain prompt for the vault key was cancelled ({status}); the vault stays closed until `{CLI_NAME} vault open`"),
            ),
            ExactError::Status { status, .. } => {
                VaultError::new("keychain_error", 500, format!("the Keychain refused the vault key ({status}); the vault stays closed"))
            }
            other => VaultError::new("keychain_error", 500, format!("the Keychain refused the vault key ({other}); the vault stays closed")),
        }
    }

    /// A key item: delete, add trusting only the daemon, read the access
    /// list and the data back.
    fn write_key(&self, account: &str, bytes: &[u8]) -> Result<(), VaultError> {
        keychain_exact::write_exact(self.items.as_ref(), SERVICE, account, None, bytes, &self.trusted).map_err(|e| match e {
            ExactError::AccessMismatch(why) => VaultError::new(
                "keychain_access_mismatch",
                500,
                format!("the Keychain item for the vault key isn't limited to {} ({why}); nothing was changed and the vault keeps its key", k2_core::brand::PRODUCT_NAME),
            ),
            ExactError::Exists => VaultError::new(
                "keychain_item_held",
                500,
                "another program keeps a Keychain item at the vault key's name; nothing was changed and the vault keeps its key",
            ),
            other => VaultError::new("keychain_error", 500, format!("couldn't save the vault key to the Keychain ({other})")),
        })
    }

    /// The anchor isn't secret, but it guards against rollback: the same
    /// delete, add, check as a key (its access list checked too).
    fn write_anchor_item(&self, bytes: &[u8]) -> Result<(), VaultError> {
        keychain_exact::write_exact(self.items.as_ref(), SERVICE, ANCHOR, None, bytes, &self.trusted)
            .map_err(|e| VaultError::new("keychain_error", 500, format!("couldn't save the vault anchor to the Keychain ({e})")))
    }

    /// Whether the item at `account` is exactly as this store writes it.
    fn exact(&self, account: &str) -> Result<Option<bool>, VaultError> {
        keychain_exact::is_exact(self.items.as_ref(), SERVICE, account, &self.trusted)
            .map_err(|e| VaultError::new("keychain_error", 500, format!("couldn't read the vault key's access list ({e})")))
    }

    fn delete(&self, account: &str) -> Result<(), VaultError> {
        self.items
            .delete(SERVICE, account)
            .map_err(|e| VaultError::new("keychain_error", 500, format!("couldn't delete from the Keychain ({e})")))
    }

    fn key_from(mut v: Vec<u8>) -> Result<Key32, VaultError> {
        if v.len() != 32 {
            v.zeroize();
            return Err(VaultError::tamper("the Keychain's vault key has the wrong length"));
        }
        let mut a = [0u8; 32];
        a.copy_from_slice(&v);
        v.zeroize();
        let k = Key32::from_array(a);
        a.zeroize();
        Ok(k)
    }
}

#[cfg(target_os = "macos")]
impl Default for KeychainKeyStore {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyStore for KeychainKeyStore {
    fn kind(&self) -> KeyHome {
        KeyHome::Keychain
    }

    fn load(&self) -> Result<Option<Key32>, VaultError> {
        match self.read(KEK)? {
            Some(v) => Ok(Some(Self::key_from(v)?)),
            None => Ok(None),
        }
    }

    fn init(&self) -> Result<Key32, VaultError> {
        if self.read(KEK)?.is_some() {
            return Err(VaultError::conflict("kek_exists", "a box key already exists"));
        }
        let k = Key32::random();
        self.write_key(KEK, k.as_bytes())?;
        Ok(k)
    }

    fn supports_anchor(&self) -> bool {
        true
    }

    fn anchor(&self) -> Result<Option<Anchor>, VaultError> {
        match self.read(ANCHOR)? {
            Some(v) => serde_json::from_slice(&v)
                .map(Some)
                .map_err(|_| VaultError::tamper("the Keychain's vault anchor is unreadable")),
            None => Ok(None),
        }
    }

    fn set_anchor(&self, a: &Anchor) -> Result<(), VaultError> {
        let j = serde_json::to_vec(a).map_err(|_| VaultError::internal("anchor json"))?;
        self.write_anchor_item(&j)
    }

    fn stage_next(&self) -> Result<Key32, VaultError> {
        let k = Key32::random();
        self.write_key(NEXT, k.as_bytes())?;
        Ok(k)
    }

    fn commit_next(&self, expected: &Key32) -> Result<(), VaultError> {
        let n = self.read(NEXT)?.ok_or_else(|| VaultError::conflict("no_staged_kek", "nothing staged"))?;
        let k = Self::key_from(n)?;
        k2_vault::keystore::check_staged(Some(k.duplicate()), expected)?;
        self.write_key(KEK, k.as_bytes())?;
        self.delete(NEXT)
    }

    fn abort_next(&self) -> Result<(), VaultError> {
        self.delete(NEXT)
    }

    fn remove(&self) -> Result<(), VaultError> {
        self.delete(KEK)?;
        self.delete(&keychain_exact::backup_account(KEK))?;
        self.delete(NEXT)
    }

    fn rotation_pending(&self) -> Result<bool, VaultError> {
        // Whether the item exists: its access list, never its key.
        Ok(self.items.access(SERVICE, NEXT).map_err(|e| Self::read_error(&e))?.is_some())
    }

    fn load_next(&self) -> Result<Option<Key32>, VaultError> {
        match self.read(NEXT)? {
            Some(v) => Ok(Some(Self::key_from(v)?)),
            None => Ok(None),
        }
    }

    /// The narrowing's backup item (`kek.backup`), read in process (it is
    /// written trusting only this daemon). One of the wrong length is no key.
    fn load_backup(&self) -> Result<Option<Key32>, VaultError> {
        match self.items.read(SERVICE, &keychain_exact::backup_account(KEK)).map_err(|e| Self::read_error(&e))? {
            Some(v) => Ok(Self::key_from(v).ok()),
            None => Ok(None),
        }
    }

    fn restore_backup(&self, k: &Key32) -> Result<(), VaultError> {
        self.write_key(KEK, k.as_bytes())?;
        self.delete(&keychain_exact::backup_account(KEK))
    }

    /// The staged item must be exactly this store's (an item another
    /// program made, with a vault.db made to match, is never promoted).
    fn vouch_staged(&self) -> Result<(), VaultError> {
        match self.exact(NEXT)? {
            Some(true) => Ok(()),
            Some(false) => Err(VaultError::tamper("the staged vault key isn't this program's own Keychain item; it is not made current")),
            None => Err(VaultError::internal("the staged vault key is gone")),
        }
    }

    /// After the open checked vault.db against the key: a key item that
    /// isn't exactly this store's (written before 0.46.20, or with a wider
    /// list) is written again with the daemon-only list.
    ///
    /// The bytes in hand (the key that just opened vault.db) are the
    /// fallback: a probe item proves a narrow write works here first, and
    /// if the rewrite's add or check fails the same bytes go back at the
    /// name, so the only box key is never lost.
    fn tighten_access(&self) -> Result<(), VaultError> {
        let backup = keychain_exact::backup_account(KEK);
        match self.exact(KEK)? {
            // No item: nothing to narrow (an open that used the backup
            // and couldn't put it back keeps the backup).
            None => return Ok(()),
            // vault.db just opened with the item's key: a backup left by a
            // stop after the rewrite checked out is a stale copy.
            Some(true) => return self.delete(&backup),
            Some(false) => {}
        }
        let Some(mut v) = self.read(KEK)? else { return Ok(()) };
        let k = Self::key_from(std::mem::take(&mut v))?;
        let held = zeroize::Zeroizing::new(k.as_bytes().to_vec());
        let read_old = || -> Result<Option<Vec<u8>>, ExactError> { Ok(Some(held.to_vec())) };
        match keychain_exact::move_to_exact(self.items.as_ref(), SERVICE, KEK, None, &self.trusted, &read_old) {
            Ok(keychain_exact::Moved::Moved(mut b)) | Ok(keychain_exact::Moved::AlreadyExact(mut b)) => {
                b.zeroize();
                Ok(())
            }
            Ok(keychain_exact::Moved::NotMoved(mut b, why)) => {
                b.zeroize();
                Err(VaultError::new("keychain_access_mismatch", 500, format!("the vault key's Keychain item wasn't narrowed to {}'s daemon ({why}); it keeps its key", k2_core::brand::PRODUCT_NAME)))
            }
            // The item is gone; the backup holds the key. One more write
            // while the key is in hand, then the open's backup path.
            Ok(keychain_exact::Moved::Lost(mut b, why)) => {
                let again = self.write_key(KEK, &held);
                b.zeroize();
                match again {
                    Ok(()) => self.delete(&backup),
                    Err(e) => Err(VaultError::new(k2_vault::keystore::KEY_HELD_IN_BACKUP, 500, format!("{why}; written again: {}", e.hint))),
                }
            }
            Ok(keychain_exact::Moved::Missing) => Err(VaultError::internal("the vault key's Keychain item went away while it was narrowed")),
            Err(e) => Err(VaultError::new("keychain_error", 500, format!("couldn't narrow the vault key's Keychain item ({e})"))),
        }
    }
}

#[cfg(test)]
#[path = "keychain_tests.rs"]
mod tests;
