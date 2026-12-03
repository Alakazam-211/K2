//! Where the box key (KEK) lives (§7.2, KV23, KV26, VS7, VS8).
//!
//! | Mode | KeyStore | Anchor (rollback guard) |
//! |---|---|---|
//! | macOS desktop | Keychain via Security.framework (daemon side) | yes |
//! | Windows desktop | DPAPI-sealed file (`dpapi`) | no |
//! | Linux box with the root helper (protocol ≥ 4) | keeper | gen only |
//! | Linux, no helper (0.45.2 default) | file `~/.k2/vault/key/kek` | no |
//! | tests | fake | yes |
//!
//! The anchor is `{vault_id, gen, audit_head}` (VS7/VS8): a vault.db older
//! than the anchor, or with another vault id, fails closed.

#[cfg(windows)]
pub mod dpapi;
#[cfg(any(test, feature = "test-util"))]
pub mod fake;
pub mod file;
pub mod keeper;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::secret::Key32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyHome {
    Keychain,
    SecretService,
    Keeper,
    KeeperTpm,
    SystemdCreds,
    File,
    Fake,
    /// Windows: the key sealed by the user's DPAPI key.
    Dpapi,
}

impl KeyHome {
    pub fn as_str(&self) -> &'static str {
        match self {
            KeyHome::Keychain => "keychain",
            KeyHome::SecretService => "secret-service",
            KeyHome::Keeper => "keeper",
            KeyHome::KeeperTpm => "keeper+tpm",
            KeyHome::SystemdCreds => "systemd-creds",
            KeyHome::File => "file",
            KeyHome::Fake => "fake",
            KeyHome::Dpapi => "dpapi",
        }
    }

    /// Plain words for Settings / status.
    pub fn describe(&self) -> &'static str {
        match self {
            KeyHome::Keychain => "Your Mac's Keychain",
            KeyHome::SecretService => "Your desktop's keyring",
            KeyHome::Keeper | KeyHome::KeeperTpm => "This server's root helper",
            KeyHome::SystemdCreds => "This server's system credential store",
            KeyHome::File => "A file on this server",
            KeyHome::Fake => "Test key store",
            KeyHome::Dpapi => "Your Windows account's protected storage",
        }
    }
}

/// Rollback/substitution anchor kept outside vault.db.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Anchor {
    #[serde(rename = "vaultId", default, skip_serializing_if = "Option::is_none")]
    pub vault_id: Option<String>,
    pub gen: u64,
    #[serde(rename = "auditSeq", default, skip_serializing_if = "Option::is_none")]
    pub audit_seq: Option<u64>,
    #[serde(rename = "auditMac", default, skip_serializing_if = "Option::is_none")]
    pub audit_mac: Option<String>,
}

pub trait KeyStore: Send + Sync {
    fn kind(&self) -> KeyHome;

    /// The current KEK, or `None` when none was created yet.
    fn load(&self) -> Result<Option<Key32>>;

    /// Create a new KEK. Refuses when one exists.
    fn init(&self) -> Result<Key32>;

    fn load_or_init(&self) -> Result<Key32> {
        match self.load()? {
            Some(k) => Ok(k),
            None => self.init(),
        }
    }

    /// Does this store keep an anchor (rollback guard)?
    fn supports_anchor(&self) -> bool;

    /// The stored anchor (`None` = unsupported or never written).
    fn anchor(&self) -> Result<Option<Anchor>>;

    /// Write the anchor. Stores that keep only a counter keep `gen`.
    fn set_anchor(&self, a: &Anchor) -> Result<()>;

    /// KEK rotation, phase 1: make the next KEK (not yet current).
    fn stage_next(&self) -> Result<Key32>;

    /// Phase 2: the staged KEK becomes current (after the caller re-wrapped
    /// and verified the vault). `expected` is the key this change staged:
    /// a store whose staged key is anything else commits nothing and
    /// answers [`next_changed`] (another change staged over it; making that
    /// one current would leave vault.db on a key that exists nowhere).
    fn commit_next(&self, expected: &Key32) -> Result<()>;

    /// Drop a staged KEK.
    fn abort_next(&self) -> Result<()>;

    /// Remove the KEK entirely (after an in-place move to a better store).
    fn remove(&self) -> Result<()>;

    /// A KEK rotation is half done (a staged next key is present). The box
    /// move export refuses then (BM-A8): the vault may already be wrapped
    /// to the staged key. Every store answers for itself (no default): the
    /// vault's open settles a half-done rotation from this.
    fn rotation_pending(&self) -> Result<bool>;

    /// The staged KEK as the store keeps it (`None` when none is staged).
    /// A store that can't hand it back answers [`NEXT_UNREADABLE`] (the
    /// root helper has no verb for it): a rotation then checks the key
    /// `stage_next` returned, and the open settles by committing and
    /// checking the result.
    fn load_next(&self) -> Result<Option<Key32>>;

    /// Drop the key a finished rotation retired, once vault.db is known to
    /// open with the current key and no change is pending (the vault calls
    /// it after a rotation and from the open's settle). Only the root
    /// helper keeps one (`kek.prev`); every other store has none.
    fn retire_prev(&self) -> Result<()> {
        Ok(())
    }

    /// The open's settle, for a store that can't hand its staged key back
    /// ([`NEXT_UNREADABLE`]): make it current with no expected key. Only at
    /// open, before the vault exists, so no change of this process can be
    /// staging. Stores that can hand the key back never need it.
    fn commit_staged_at_open(&self) -> Result<()> {
        Err(crate::error::VaultError::internal("this key store hands its staged key back; commit it by its bytes"))
    }

    /// Before the open rolls a stopped change forward to the staged key:
    /// `Err` (tamper) when the store can tell the staged key isn't its own
    /// (the macOS Keychain: an item another program made). Stores that
    /// can't tell answer `Ok`.
    fn vouch_staged(&self) -> Result<()> {
        Ok(())
    }

    /// After the open checked vault.db against the current key: a store
    /// that can narrow who may read its key item (the macOS Keychain: an
    /// item written before 0.46.20) does it now. Others answer `Ok`.
    fn tighten_access(&self) -> Result<()> {
        Ok(())
    }

    /// The key a stopped narrowing left in its backup item (`None`: none).
    /// The open uses it only when the current key is missing and vault.db's
    /// header verifies under it (a planted one is never used).
    fn load_backup(&self) -> Result<Option<Key32>> {
        Ok(None)
    }

    /// Make the backup's key current again (it opened vault.db), then drop
    /// the backup item. Only stores with [`Self::load_backup`] get here.
    fn restore_backup(&self, _k: &Key32) -> Result<()> {
        Err(crate::error::VaultError::internal("this key store keeps no backup item"))
    }
}

/// The error code a store gives when it keeps a staged KEK it can't hand
/// back (see [`KeyStore::load_next`]).
pub const NEXT_UNREADABLE: &str = "keystore_next_unreadable";

/// The code a store gives from [`KeyStore::tighten_access`] when its key
/// item is gone and only its backup item holds the key.
pub const KEY_HELD_IN_BACKUP: &str = "keystore_key_held_in_backup";

/// The code of [`next_changed`].
pub const NEXT_CHANGED: &str = "kek_next_changed";

/// A commit refused because the staged key isn't the one expected.
pub fn next_changed() -> crate::error::VaultError {
    crate::error::VaultError::conflict(NEXT_CHANGED, "the staged box key isn't the one this change made; nothing was committed")
}

/// Check a store's staged key against the one a change staged: `Ok` only
/// when they are the same bytes.
pub fn check_staged(staged: Option<Key32>, expected: &Key32) -> Result<()> {
    match staged {
        Some(k) if k == *expected => Ok(()),
        Some(_) => Err(next_changed()),
        None => Err(crate::error::VaultError::conflict("no_staged_kek", "nothing staged")),
    }
}
