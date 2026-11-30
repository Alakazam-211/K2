//! The lowest K5 handover helper K2 serves (PRD 6.4, v2.1 V5):
//! `max(0.47.0, the highest minReceiver accepted)`.
//!
//! On a Mac the accepted floor lives in an item K2's daemon creates
//! (`dev.k2.vault` / `k5-receiver-floor`, delete-add-check), so another
//! program can't edit it down without a prompt; and even a deleted item
//! leaves the built-in 0.47.0. Elsewhere (no serve exists there) a file in
//! the K2 home's `update/` folder.

use k2_core::k5_bridge::version::{self, FloorStore, Version};

/// The item's account (in the vault's service).
pub const ACCOUNT: &str = "k5-receiver-floor";

#[cfg(target_os = "macos")]
struct Store;

#[cfg(target_os = "macos")]
impl FloorStore for Store {
    fn load(&self) -> Result<Option<String>, String> {
        use k2_core::k5_bridge::keychain::Keychain;
        let kc = k2_core::k5_bridge::mac::keychain::MacKeychain;
        let mut buf = k2_core::k5_bridge::secret_buf::SecretBuf::with_capacity(256).map_err(|e| e.to_string())?;
        match kc.read_into(k2_core::brand::ids::KEYCHAIN_VAULT, ACCOUNT, &mut buf) {
            Ok(false) => Ok(None),
            Ok(true) => std::str::from_utf8(buf.get(0..buf.len())).map(|s| Some(s.trim().to_string())).map_err(|_| "the stored K5 floor isn't text".to_string()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn store(&self, v: &str) -> Result<(), String> {
        use k2_core::k5_bridge::keychain::Keychain;
        k2_core::k5_bridge::mac::keychain::MacKeychain.put_checked(k2_core::brand::ids::KEYCHAIN_VAULT, ACCOUNT, v.as_bytes()).map_err(|e| e.to_string())
    }
}

#[cfg(not(target_os = "macos"))]
struct Store;

#[cfg(not(target_os = "macos"))]
impl FloorStore for Store {
    fn load(&self) -> Result<Option<String>, String> {
        match std::fs::read_to_string(path()) {
            Ok(s) => Ok(Some(s.trim().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn store(&self, v: &str) -> Result<(), String> {
        let p = path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(p, v).map_err(|e| e.to_string())
    }
}

#[cfg(not(target_os = "macos"))]
fn path() -> std::path::PathBuf {
    k2_core::paths::k2_home().join("update").join(ACCOUNT)
}

/// The floor now.
pub fn current() -> Result<Version, String> {
    version::current_floor(&Store)
}

/// A verified successor block named `min_receiver`: raise the floor when
/// it is higher, never lower it. The floor afterwards.
pub fn accept(min_receiver: &str) -> Result<Version, String> {
    version::accept_min_receiver(&Store, min_receiver)
}
